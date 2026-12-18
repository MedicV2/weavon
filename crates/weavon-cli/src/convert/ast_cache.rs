//! The persistent cache of parsed documents. It holds the cache key, the
//! cached read and the record of the files that the reader reads.

use super::*;

/// Paths and byte digests read from the host during a tracked reader invocation.
pub(crate) struct RecordedReads {
    pub(crate) paths: Vec<String>,
    pub(crate) read_digests: std::collections::BTreeMap<String, weavon::ReadDigest>,
    pub(crate) untrackable: bool,
}

/// Builds dependency digests purely from the bytes actually returned by the
/// host during conversion, avoiding a second disk read on cache miss and
/// refusing to cache whenever any dependency was unread, failed, oversized,
/// untrackable, or disagreed across two reads. An included file that was
/// read through its canonical path, as the include root policy reads it, is
/// found through the canonical path that `host` gives.
pub(crate) fn finalize_recorded_deps(
    recorded: &RecordedReads,
    included_files: &[String],
    host: &mut dyn weavon::Host,
) -> Option<Vec<weavon::cache::DepDigest>> {
    if recorded.untrackable {
        return None;
    }
    let mut dep_paths: Vec<String> =
        Vec::with_capacity(recorded.paths.len() + included_files.len());
    dep_paths.extend(recorded.paths.iter().cloned());
    dep_paths.extend(included_files.iter().map(|file| {
        if recorded.read_digests.contains_key(file) {
            return file.clone();
        }
        host.canonical_path(file)
            .map_or_else(|_| file.clone(), weavon::ast::Text::into_string)
    }));
    dep_paths.sort_cold();
    dep_paths.dedup();
    let mut deps = Vec::with_capacity(dep_paths.len());
    for dep_path in dep_paths {
        match recorded.read_digests.get(&dep_path) {
            Some(weavon::ReadDigest::Consistent { sha256, bytes }) => {
                let digest =
                    weavon::cache::DepDigest::from_recorded(dep_path, sha256.clone(), *bytes)?;
                deps.push(digest);
            }
            Some(weavon::ReadDigest::Inconsistent) | None => return None,
        }
    }
    Some(deps)
}

/// Temporarily wraps `context`'s host in a [`weavon::RecordingHost`] to record
/// all reader-level filesystem dependencies (such as AsciiDoc `include::`,
/// LaTeX `\input`, RST `.. include::`, and Org `#+INCLUDE:`), restoring the
/// original host before returning.
pub(crate) fn record_host_reads<T>(
    context: &mut Context,
    f: impl FnOnce(&mut Context) -> T,
) -> (T, RecordedReads) {
    let mut dep_log = None;
    let out = context.with_host_layer(
        |lent| {
            let (recording, log) = weavon::RecordingHost::new(lent);
            dep_log = Some(log);
            Box::new(recording)
        },
        f,
    );
    let dep_log = dep_log.unwrap_or_default();
    (
        out,
        RecordedReads {
            paths: dep_log.paths(),
            read_digests: dep_log.read_digests(),
            untrackable: dep_log.untrackable(),
        },
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "AST cache key folds format, reader options, metadata layers, settings, inputs, and build deps"
)]
fn ast_cache_key(
    from_name: &str,
    reader_options: &ReaderOptions,
    settings: &Settings,
    data_dir: &str,
    apply_east_asian: bool,
    file_meta_json: &str,
    cli_meta_json: &str,
    raw: &[RawInput],
    build_dep_hash: Option<&str>,
) -> String {
    let mut exts = String::new();
    for ext in reader_options.extensions.iter() {
        if !exts.is_empty() {
            exts.push(',');
        }
        exts.push_str(ext.name());
    }
    let track_changes = match reader_options.track_changes {
        weavon::TrackChanges::AcceptChanges => "accept",
        weavon::TrackChanges::RejectChanges => "reject",
        weavon::TrackChanges::AllChanges => "all",
    };
    let ipynb_output = match reader_options.ipynb_output {
        weavon::IpynbOutput::Best => "best",
        weavon::IpynbOutput::All => "all",
        weavon::IpynbOutput::None => "none",
    };
    let mut builder = weavon::cache::CacheKeyBuilder::new("ast")
        .field_str("from", from_name)
        .field_str("data_dir", data_dir)
        .field_str("extensions", &exts)
        .field_bool("standalone", reader_options.standalone)
        .field("columns", &reader_options.columns.to_le_bytes())
        .field("tab_stop", &reader_options.tab_stop.to_le_bytes())
        .field_bool("preserve_tabs", settings.preserve_tabs)
        .field_bool("file_scope", settings.file_scope)
        .field_bool("strip_comments", reader_options.strip_comments)
        .field_bool("native_features", reader_options.native_features)
        .field_bool("preserve_yaml_types", reader_options.preserve_yaml_types)
        .field_bool("main_content", settings.native.main_content)
        .field_bool("apply_east_asian", apply_east_asian)
        .field_str("track_changes", track_changes)
        .field_str("ipynb_output", ipynb_output)
        .field_str(
            "default_image_extension",
            &reader_options.default_image_extension,
        )
        .field_str(
            "output_format",
            reader_options.output_format.as_deref().unwrap_or(""),
        )
        .field_str(
            "reader_language",
            reader_language(settings).as_deref().unwrap_or(""),
        )
        .field_str(
            "include_root",
            settings.native.include_root.as_deref().unwrap_or(""),
        )
        .field_bool(
            "allow_include_outside",
            settings.native.allow_include_outside,
        )
        .field_str("file_meta_json", file_meta_json)
        .field_str("cli_meta_json", cli_meta_json)
        .field_u64(
            "indented_code_classes_len",
            reader_options.indented_code_classes.len() as u64,
        );
    for cls in &reader_options.indented_code_classes {
        builder = builder.field_str("indented_code_class", cls);
    }
    builder = builder.field_u64("typst_inputs_len", reader_options.typst_inputs.len() as u64);
    for (k, v) in &reader_options.typst_inputs {
        builder = builder
            .field_str("typst_input_key", k)
            .field_str("typst_input_val", v);
    }
    builder = builder.field_u64("resource_path_len", settings.resource_path.len() as u64);
    for dir in &settings.resource_path {
        builder = builder.field_str("resource_path", dir);
    }
    for abbr in reader_options.abbreviations.iter() {
        builder = builder.field_str("abbreviations", abbr);
    }
    if let Some(dep_hash) = build_dep_hash {
        builder = builder.field_str("build_deps", dep_hash);
    }
    for item in raw {
        builder = builder
            .field_str("input_name", &item.name)
            .field("input_bytes", &item.bytes);
    }
    builder.finish()
}

#[cold]
#[inline(never)]
#[allow(
    clippy::too_many_arguments,
    reason = "the function passes each input and each part of the conversion state as a separate argument"
)]
pub(super) fn read_cached_document(
    pc: &weavon::cache::PersistentCache,
    inputs: &[String],
    from_name: &str,
    settings: &Settings,
    data_dir: &str,
    reader: &mut InputReader,
    reader_options: &ReaderOptions,
    apply_east_asian: bool,
    file_metadata: &mut Option<weavon::ast::Meta>,
    build_dep_hash: Option<&str>,
    already_expanded_include: &mut bool,
    already_applied_metadata: &mut bool,
    include_deps: &mut Vec<weavon::cache::DepDigest>,
    context: &mut Context,
) -> Result<Pandoc> {
    let raw = read_inputs(inputs, None, context)?;
    let file_meta_json = weavon::ast::json::to_json(&Pandoc {
        meta: file_metadata.clone().unwrap_or_default(),
        blocks: Vec::new(),
    });
    let mut cli_meta_doc = Pandoc::default();
    apply_metadata(&mut cli_meta_doc, weavon::ast::Meta::default(), settings);
    add_citation_metadata(&mut cli_meta_doc, settings);
    native_steps::apply_native_metadata(&mut cli_meta_doc, &settings.native);
    let cli_meta_json = weavon::ast::json::to_json(&cli_meta_doc);
    let ast_key = ast_cache_key(
        from_name,
        reader_options,
        settings,
        data_dir,
        apply_east_asian,
        &file_meta_json,
        &cli_meta_json,
        &raw,
        build_dep_hash,
    );
    if let Some(cached) = pc.get_ast(&ast_key) {
        *already_expanded_include = true;
        *already_applied_metadata = true;
        *include_deps = cached.deps;
        return Ok(cached.document);
    }
    read_sandbox_named_files(settings, context)?;
    let log_len_before = context.log().len();
    let diag_len_before = context.diagnostics().len();
    let resource_path_len_before = context.state.resource_path.len();
    let (parsed_and_included, recorded) = record_host_reads(context, |ctx| {
        load_translations(
            reader_language(settings).as_deref(),
            Phase::Reader,
            data_dir,
            ctx,
        );
        let mut parsed = reader.read(from_name, settings, raw, reader_options, ctx)?;
        if apply_east_asian {
            remove_east_asian_line_breaks(&mut parsed);
        }
        apply_metadata(
            &mut parsed,
            file_metadata.take().unwrap_or_default(),
            settings,
        );
        add_citation_metadata(&mut parsed, settings);
        native_steps::apply_native_metadata(&mut parsed, &settings.native);
        let mut included_files = Vec::new();
        if reader_options.extensions.contains(Extension::XInclude) {
            let include = weavon::include::IncludeOptions {
                source_file: inputs.first().filter(|input| *input != "-").cloned(),
                reader_options: reader_options.clone(),
                root: settings.native.include_root.clone(),
                allow_outside_root: settings.native.allow_include_outside,
                ..weavon::include::IncludeOptions::default()
            };
            included_files = weavon::include::expand_includes(&mut parsed, &include, ctx)?;
        }
        Ok::<_, weavon::Error>((parsed, included_files))
    });
    let (parsed, included_files) = parsed_and_included?;
    *already_applied_metadata = true;
    if reader_options.extensions.contains(Extension::XInclude) {
        *already_expanded_include = true;
    }
    let deps_opt = finalize_recorded_deps(&recorded, &included_files, context.host());
    let reader_changed_context = !context.media.is_empty()
        || context.office_shadow.is_some()
        || context.state.resource_path.len() != resource_path_len_before;
    let has_warning_or_error = context
        .log()
        .at(log_len_before..)
        .iter()
        .any(|message| message.level() <= Verbosity::Warning)
        || context.diagnostics().at(diag_len_before..).iter().any(|d| {
            matches!(
                d.severity,
                weavon::Severity::Warning | weavon::Severity::Error
            )
        });
    if let Some(deps) = deps_opt {
        if !reader_changed_context && !has_warning_or_error {
            let _ = pc.put_ast_borrowed(&ast_key, &parsed, &included_files, &deps);
        }
        *include_deps = deps;
    }
    Ok(parsed)
}
