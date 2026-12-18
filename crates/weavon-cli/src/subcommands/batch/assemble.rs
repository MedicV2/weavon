//! The assembly of the chapters of a book into one document.

use super::*;
use crate::CliResult;
use weavon::shared::IntoText;

pub(super) fn book_context_with_user_data(
    project_dir: &str,
    canonical_project_root: &Path,
    user_data_dir: String,
    sandboxed: bool,
    offline: bool,
    cache: &Arc<BatchCache>,
) -> Context {
    let network = weavon::NetworkPolicy::for_mode(CompatMode::Native, offline);
    let mut policy = weavon::CapabilityPolicy::deny_all()
        .allow_read_root(canonical_project_root.to_string_lossy().as_ref());
    policy.sandboxed = sandboxed;
    let allow_user_data = !sandboxed && Path::new(&user_data_dir).is_dir();
    if allow_user_data {
        policy = policy.allow_read_root(user_data_dir.as_str());
    }
    let jailed = weavon::PolicyHost::new(weavon::ConfiguredNativeHost::new(network), policy);
    let mut ctx = Context::new(Box::new(CachedHost::new(jailed, Arc::clone(cache))));
    ctx.set_compat_mode(CompatMode::Native);
    if !sandboxed {
        let epoch = std::env::var("SOURCE_DATE_EPOCH")
            .ok()
            .and_then(|value| value.trim().parse().ok());
        ctx.set_source_date_epoch(epoch);
    }
    ctx.limits.max_nesting_depth = crate::CLI_MAX_NESTING_DEPTH;
    if allow_user_data {
        ctx.state.user_data_dir = Some(user_data_dir.into_text());
    }
    ctx.state.resource_path = vec![project_dir.into_text(), ".".into_text()];
    ctx
}

pub(super) fn book_context(
    project_dir: &str,
    canonical_project_root: &Path,
    sandboxed: bool,
    offline: bool,
    cache: &Arc<BatchCache>,
) -> Context {
    book_context_with_user_data(
        project_dir,
        canonical_project_root,
        crate::default_user_data_dir(),
        sandboxed,
        offline,
        cache,
    )
}

/// Resolved HTML heading anchors for one chapter in an assembled book.
pub(super) struct ChapterAnchor {
    /// Normalized lowercase relative path key of the chapter file.
    pub(super) key: String,
    /// Globally deduplicated anchor of the chapter's first heading (or `chapter-N`).
    pub(super) anchor: String,
    /// `(original_id_lowercase, deduplicated_html_id)` for headings in this chapter.
    pub(super) heading_ids: Vec<(String, String)>,
}

type AssembledBook = (Pandoc, Extensions, weavon::MediaBag, Vec<ChapterAnchor>);

#[expect(
    clippy::too_many_arguments,
    reason = "book assembly takes config, roots, chapter list, trust/sandbox/offline flags, and caches"
)]
pub(super) fn assemble_book(
    config: &ResolvedConfig,
    project_dir: &str,
    canonical_project_root: &Path,
    chapters: &[String],
    trusted: bool,
    sandboxed: bool,
    offline: bool,
    cache: &Arc<BatchCache>,
    persistent_cache: Option<&PersistentCache>,
    book_dep_hash: &str,
) -> CliResult<AssembledBook> {
    let mut context = book_context(
        project_dir,
        canonical_project_root,
        sandboxed,
        offline,
        cache,
    );
    let (from_spec, extensions) = book_extensions(config, trusted)?;

    let mut assembled = Pandoc::default();
    let max_bytes = usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX);
    let mut all_include_deps: Vec<DepDigest> = Vec::new();
    let mut chapter_anchors: Vec<ChapterAnchor> = Vec::new();
    let mut used_heading_ids: HashSet<String> = HashSet::new();

    for (chapter_idx, chapter_path) in chapters.iter().enumerate() {
        let bytes = context
            .host()
            .read_file_limited(chapter_path, max_bytes)
            .map_err(|error| crate::native::hints::native_io_error(chapter_path, &error))?;
        let fmt = if config.from.is_some() {
            from_spec.name.to_string()
        } else {
            formats::native_extension_format(chapter_path)
                .unwrap_or("markdown")
                .to_owned()
        };
        let reader = formats::reader_with_mode(&fmt, CompatMode::Native)
            .ok_or_else(|| crate::unknown_reader_err(fmt.as_str()))?;
        let mut reader_opts = ReaderOptions::default();
        reader_opts.extensions = if fmt == from_spec.name.as_str() {
            extensions
        } else {
            default_extensions(&fmt)
        };
        reader_opts.native_features = true;

        let chapter_key = persistent_cache.map(|_| {
            let mut b = CacheKeyBuilder::new("ast")
                .field_str("mode", "book-chapter")
                .field_str("chapter_path", chapter_path)
                .field_str("from", &fmt);
            for ext in reader_opts.extensions.iter() {
                b = b.field_str("ext", ext.name());
            }
            b.field_bool("x_include", extensions.contains(Extension::XInclude))
                .field_str("book_deps", book_dep_hash)
                .field("bytes", &bytes)
                .finish()
        });

        let mut ch_doc = if let Some(image) = image_chapter(config, chapter_path) {
            image
        } else if let (Some(pc), Some(key)) = (persistent_cache, chapter_key.as_deref())
            && let Some(cached) = pc.get_ast(key)
        {
            all_include_deps.extend(cached.deps);
            cached.document
        } else {
            let parse_chapter = |ctx: &mut Context| -> Result<(Pandoc, Vec<String>)> {
                let mut ch_doc = match reader {
                    Reader::Binary(r) => r.read(&bytes, &reader_opts, ctx)?,
                    Reader::Text(r) => {
                        let text = crate::convert::decode(chapter_path, &bytes, ctx)?;
                        let sources = Sources(vec![Source {
                            name: chapter_path.as_str().into_text(),
                            text: text.into_text(),
                        }]);
                        r.read(&sources, &reader_opts, ctx)?
                    }
                };
                let mut included_files = Vec::new();
                if extensions.contains(Extension::XInclude) {
                    let include = IncludeOptions {
                        source_file: Some(chapter_path.clone()),
                        base_dir: Some(crate::native::config::parent_folder(chapter_path)),
                        root: Some(canonical_project_root.to_string_lossy().into_owned()),
                        allow_outside_root: false,
                        reader_options: reader_opts.clone(),
                        ..IncludeOptions::default()
                    };
                    included_files = expand_includes(&mut ch_doc, &include, ctx)?;
                }
                Ok((ch_doc, included_files))
            };
            if let (Some(pc), Some(key)) = (persistent_cache, chapter_key.as_deref()) {
                let saved_media = std::mem::take(&mut context.media);
                let log_len_before = context.log().len();
                let diag_len_before = context.diagnostics().len();
                let (parsed_res, recorded) =
                    crate::convert::record_host_reads(&mut context, parse_chapter);
                let chapter_media = std::mem::replace(&mut context.media, saved_media);
                let chapter_wrote_media = !chapter_media.is_empty();
                for (path, item) in chapter_media.iter() {
                    context.media.insert(path.clone(), item.clone());
                }
                let (ch_doc, included_files) = parsed_res?;
                let has_media_or_shadow = chapter_wrote_media || context.office_shadow.is_some();
                let has_warning_or_error = context.log()[log_len_before..]
                    .iter()
                    .any(|message| message.level() <= weavon::Verbosity::Warning)
                    || context.diagnostics().at(diag_len_before..).iter().any(|d| {
                        matches!(
                            d.severity,
                            weavon::Severity::Warning | weavon::Severity::Error
                        )
                    });
                if let Some(ch_deps) = crate::convert::finalize_recorded_deps(
                    &recorded,
                    &included_files,
                    context.host(),
                ) {
                    if !has_media_or_shadow && !has_warning_or_error {
                        let _ = pc.put_ast_borrowed(key, &ch_doc, &included_files, &ch_deps);
                    }
                    all_include_deps.extend(ch_deps);
                }
                ch_doc
            } else {
                let (ch_doc, _included_files) = parse_chapter(&mut context)?;
                ch_doc
            }
        };
        normalize_chapter_image_urls(&mut ch_doc, chapter_path, canonical_project_root);
        let chapter_anchor = collect_chapter_anchor(
            chapter_path,
            project_dir,
            chapter_idx,
            &ch_doc.blocks,
            &mut used_heading_ids,
        );
        chapter_anchors.push(chapter_anchor);
        for (k, v) in ch_doc.meta.0 {
            assembled.meta.0.entry(k).or_insert(v);
        }
        assembled.blocks.extend(ch_doc.blocks);
    }

    apply_project_metadata(&mut assembled, config);

    // Shared cross-chapter x_crossref numbering across all chapters and targets.
    if extensions.contains(Extension::XCrossref) {
        let crossref = CrossrefOptions {
            chapters: chapters_from_meta(&assembled.meta),
            number_sections: config.number_sections.unwrap_or(false),
        };
        resolve_crossrefs_with_cache(
            &mut assembled,
            &crossref,
            persistent_cache,
            Some(book_dep_hash),
            &all_include_deps,
            &mut context,
        )?;
    }

    // Shared citation processing using BatchCache for .bib/.yaml/.csl files.
    let run_cites = config.citeproc.unwrap_or(false)
        || !config.bibliography.is_empty()
        || assembled.meta.get("bibliography").is_some()
        || assembled.meta.get("references").is_some();
    if run_cites {
        run_cached_citeproc(
            &mut assembled,
            project_dir,
            canonical_project_root,
            cache,
            &mut context,
        )?;
    }

    note_diagnostics(&context);
    Ok((assembled, extensions, context.media, chapter_anchors))
}

const IMAGE_CHAPTER_EXTENSIONS: [&str; 5] = ["svg", "png", "jpg", "jpeg", "gif"];

fn image_chapter(config: &ResolvedConfig, chapter_path: &str) -> Option<Pandoc> {
    if config.from.is_some() {
        return None;
    }
    let name = Path::new(chapter_path).file_name()?.to_str()?;
    let (stem, extension) = name.rsplit_once('.')?;
    let image = IMAGE_CHAPTER_EXTENSIONS
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known));
    image.then(|| Pandoc {
        blocks: vec![Block::Para(vec![Inline::image(
            weavon::ast::Attr::default(),
            vec![Inline::Str(stem.into_text())],
            weavon::ast::Target::new(name, ""),
        )])],
        ..Pandoc::default()
    })
}

/// The reader format of the chapters. The native book extensions are on
/// unless `from:` turns them off, and `x_charts` needs a trusted project.
fn book_extensions(config: &ResolvedConfig, trusted: bool) -> CliResult<(FormatSpec, Extensions)> {
    let default_from = if trusted {
        "markdown+x_include+x_crossref+x_diagrams+x_charts"
    } else {
        "markdown+x_include+x_crossref+x_diagrams"
    };
    let from_spec_str = config.from.as_ref().map_or(default_from, |f| f.as_str());
    let from_spec = formats::format_spec_with_mode(from_spec_str, CompatMode::Native);
    let mut extensions = from_spec.extensions_with_mode(CompatMode::Native)?;
    let explicitly_disabled = |ext: Extension| {
        from_spec
            .changes
            .iter()
            .rev()
            .find(|(_, name)| Extension::from_name_with_mode(name, CompatMode::Native) == Some(ext))
            .is_some_and(|(enable, _)| !*enable)
    };
    for ext in [
        Extension::XCrossref,
        Extension::XDiagrams,
        Extension::XInclude,
    ] {
        if !explicitly_disabled(ext) {
            extensions.enable(ext);
        }
    }
    if trusted && !explicitly_disabled(Extension::XCharts) {
        extensions.enable(Extension::XCharts);
    } else if !trusted {
        extensions.disable(Extension::XCharts);
    }
    Ok((from_spec, extensions))
}

/// Writes the metadata of `weavon.yaml` into the assembled book.
fn apply_project_metadata(doc: &mut Pandoc, config: &ResolvedConfig) {
    if let Some(title) = &config.title {
        doc.meta
            .insert("title", MetaValue::MetaInlines(text_words(title)));
    }
    if !config.author.is_empty() {
        let items = config
            .author
            .iter()
            .map(|a| MetaValue::MetaInlines(text_words(a)))
            .collect();
        doc.meta.insert("author", MetaValue::MetaList(items));
    }
    for (k, v) in &config.metadata {
        doc.meta
            .insert(k.as_str(), MetaValue::MetaString(v.as_str().into_text()));
    }
    if !config.bibliography.is_empty() {
        let items = config
            .bibliography
            .iter()
            .map(|b| MetaValue::MetaString(b.as_str().into_text()))
            .collect();
        doc.meta.insert("bibliography", MetaValue::MetaList(items));
    }
    if let Some(csl) = &config.csl {
        doc.meta
            .insert("csl", MetaValue::MetaString(csl.as_str().into_text()));
    }
    if doc.meta.get("lang").is_none() {
        doc.meta
            .insert("lang", MetaValue::MetaString("en".into_text()));
    }
}

fn run_cached_citeproc(
    doc: &mut Pandoc,
    project_dir: &str,
    canonical_project_root: &Path,
    cache: &Arc<BatchCache>,
    context: &mut Context,
) -> CliResult<()> {
    let resource_dirs = VecDeque::from([project_dir.to_owned(), ".".to_owned()]);
    let mut find = |ctx: &mut Context, name: &str| {
        crate::convert::resource_candidates(name, &resource_dirs)
            .into_iter()
            .find(|candidate| {
                resolve_real_path(Path::new(candidate))
                    .is_ok_and(|real| real.starts_with(canonical_project_root))
                    && ctx.host().file_exists(candidate)
            })
    };
    let mut md_opts = ReaderOptions::default();
    md_opts.extensions = default_extensions("markdown");
    md_opts.extensions.enable(Extension::YamlMetadataBlock);
    let mut yaml = |ctx: &mut Context, text: &str, path: &str| {
        let mode_str = if ctx.compat_mode().is_compat() {
            "compat"
        } else {
            "native"
        };
        let settings = format!(
            "yaml-bib:compat={mode_str}:depth={}",
            ctx.limits.max_nesting_depth
        );
        if Path::new(path).is_file() {
            cache
                .get_or_parse_keyed_with_context(path, &settings, ctx, |bytes, ctx| {
                    let decoded = crate::node::decode_text(bytes).map_err(|error| {
                        Error::Parse(
                            error
                                .report(Entrance::MetadataFile { name: path })
                                .into_text(),
                        )
                    })?;
                    crate::convert::yaml_references(&decoded, path, &md_opts, ctx)
                })
                .map(|arc| (*arc).clone())
        } else {
            crate::convert::yaml_references(text, path, &md_opts, ctx)
        }
    };
    let mut bib =
        |ctx: &mut Context, text: &str, path: &str, format: weavon_citeproc::filter::BibFormat| {
            if Path::new(path).is_file() {
                cache
                    .get_or_parse_references(path, format, ctx)
                    .map(|arc| (*arc).clone())
            } else {
                weavon_bibtex::references(ctx, text, path, format)
            }
        };
    let hooks = weavon_citeproc::filter::Hooks {
        find_resource: &mut find,
        yaml_references: &mut yaml,
        bib_references: Some(&mut bib),
    };
    weavon_citeproc::filter::process_citations(context, doc, hooks).map_err(Into::into)
}

/// Removes speaker notes divs (`::: {.notes}`) recursively from a slide deck
/// before rendering to embedded PDF.
pub(super) fn strip_speaker_notes(blocks: &mut Vec<Block>) {
    blocks.retain(|block| !matches!(block, Block::Div(b) if b.0.has_class("notes")));
    for block in blocks {
        match block {
            Block::Div(b) => strip_speaker_notes(&mut b.1),
            Block::BlockQuote(children) => strip_speaker_notes(children),
            Block::BulletList(items) => {
                for item in items {
                    strip_speaker_notes(item);
                }
            }
            Block::OrderedList(b) => {
                for item in &mut b.1 {
                    strip_speaker_notes(item);
                }
            }
            Block::Figure(b) => strip_speaker_notes(&mut b.2),
            _ => {}
        }
    }
}
