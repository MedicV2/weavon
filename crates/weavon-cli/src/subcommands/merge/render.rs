//! The rendering and the write of the document of each row.

use super::rows::{PlannedRow, RowPlan, RowResult, handle_missing_placeholders};
use super::*;
use crate::CliResult;
use weavon::ast::slicing::SliceExt as _;
use weavon::shared::IntoText;

/// Shared immutable inputs passed to worker threads.
pub(super) struct RenderShared<'a> {
    pub(super) template_name: &'a str,
    pub(super) compiled_doc: &'a CompiledTemplate,
    pub(super) defaults: Option<&'a MergeRow>,
    pub(super) approved_output_root: &'a Path,
    pub(super) from: Option<&'a str>,
    pub(super) pdf_engine: &'a str,
    pub(super) pdf_preset: Option<&'a str>,
    pub(super) pdf_standard: Option<&'a str>,
    pub(super) custom_layout_template: Option<&'a weavon_templates::Template>,
    pub(super) css: &'a [String],
    pub(super) standalone: bool,
    pub(super) strict: bool,
    pub(super) sandbox: bool,
    pub(super) offline: bool,
    pub(super) cache: &'a Arc<BatchCache>,
}

/// Sensitive metadata/variable keys that are never auto-populated from untrusted
/// dataset rows when `--sandbox` is active.
const SANDBOX_BLOCKED_ROW_KEYS: &str = "bibliography cjkmainfont csl css header-includes include-after-body include-before-body include-in-header mainfont monofont pdf-css pdf-max-image-mib pdf-max-pages reference-doc sansfont";

/// Compiles the custom layout template once for all workers. The template
/// can use only the partials of the data files.
pub(super) fn compile_layout_template(
    path: &str,
    load_ctx: &mut Context,
) -> CliResult<weavon_templates::Template> {
    let bytes = read_local_file(
        path,
        usize::try_from(load_ctx.limits.max_input_size).unwrap_or(usize::MAX),
        load_ctx,
    )?;
    crate::convert::check_utf8(path, &bytes)?;
    let text = String::from_utf8_lossy(&crate::convert::clean_template(bytes)).into_owned();
    let mut no_partials = |partial: &str| -> Result<String> {
        let data_key =
            weavon::ast::join_text!("templates/", partial.rsplit('/').next().unwrap_or(partial));
        weavon_data::data_file(&data_key)
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .ok_or_else(|| crate::data_file_err(&data_key))
    };
    weavon_templates::Template::compile(path, &text, crate::CLI_MAX_NESTING_DEPTH, &mut no_partials)
        .map_err(|err| match err {
            weavon_templates::CompileError::Partial(inner) => inner,
            other => crate::parse_err_fmt(format_args!("weavon merge: template '{path}': {other}")),
        })
        .map_err(Into::into)
}

/// Renders and writes the rows on `--jobs` worker threads. Without
/// `--keep-going` the first failed row stops the other workers.
pub(super) fn render_rows(
    planned_rows: &[PlannedRow],
    rows: &[MergeRow],
    shared: &RenderShared<'_>,
    jobs: Option<usize>,
    keep_going: bool,
) -> Vec<RowResult> {
    let worker_count = jobs
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map_or(1, std::num::NonZeroUsize::get)
                .min(MAX_DEFAULT_JOBS)
        })
        .clamp(1, planned_rows.len().max(1));

    let next_index = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let slots: Vec<Mutex<Option<RowResult>>> =
        planned_rows.iter().map(|_| Mutex::new(None)).collect();

    let run_worker = || {
        loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let idx = next_index.fetch_add(1, Ordering::Relaxed);
            let Some(planned) = planned_rows.get(idx) else {
                return;
            };
            let row_result = match planned {
                PlannedRow::Failed(result) => result.clone(),
                PlannedRow::Ready(plan) => {
                    let Some(row) = rows.get(plan.index) else {
                        return;
                    };
                    match render_and_write_row(plan, row, rows.len(), shared) {
                        Ok(written_bytes) => plan.result(written_bytes, None),
                        Err(err) => {
                            if !keep_going {
                                stop.store(true, Ordering::Relaxed);
                            }
                            plan.result(0, Some(err.to_string()))
                        }
                    }
                }
            };
            if let Ok(mut guard) = slots.at(idx).lock() {
                *guard = Some(row_result);
            }
        }
    };

    let mut worker_panicked = false;
    if worker_count == 1 {
        run_worker();
    } else {
        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(worker_count);
            for _ in 0..worker_count {
                if let Ok(handle) = std::thread::Builder::new()
                    .stack_size(crate::CONVERSION_STACK_BYTES)
                    .spawn_scoped(scope, run_worker)
                {
                    handles.push(handle);
                }
            }
            if handles.is_empty() {
                run_worker();
            } else {
                for handle in handles {
                    if handle.join().is_err() {
                        worker_panicked = true;
                    }
                }
            }
        });
    }

    collect_worker_results(
        planned_rows,
        slots,
        stop.load(Ordering::Relaxed),
        worker_panicked,
    )
}

fn render_and_write_row(
    plan: &RowPlan,
    row: &MergeRow,
    total: usize,
    shared: &RenderShared<'_>,
) -> CliResult<usize> {
    let (rendered_source, missing) = shared.compiled_doc.render_tracking(
        RowContext {
            row,
            defaults: shared.defaults,
            index: plan.index,
            total,
        },
        MAX_RENDERED_BYTES,
    )?;
    handle_missing_placeholders(plan.index, &missing, shared.strict)?;

    let mut ctx = make_worker_context(shared.sandbox, shared.offline, shared.cache);

    // Determine and run input reader.
    let from_raw = match shared.from {
        Some(spec) => spec.to_owned(),
        None => formats::native_input_format(shared.template_name, rendered_source.as_bytes())?
            .to_owned(),
    };
    let from_spec = parse_format_spec(&from_raw)?;
    let reader_extensions = from_spec.extensions_with_mode(CompatMode::Native)?;
    let reader = formats::reader_with_mode(&from_spec.name, CompatMode::Native)
        .ok_or_else(|| crate::unknown_reader_err(&from_spec.name))?;
    let mut reader_options = ReaderOptions::default();
    reader_options.extensions = reader_extensions;
    reader_options.native_features = true;
    if shared.sandbox {
        reader_options.extensions.disable(Extension::XInclude);
    }

    let mut doc = match reader {
        Reader::Text(text_reader) => {
            let sources = Sources(vec![Source {
                name: shared.template_name.into_text(),
                text: rendered_source.as_str().into_text(),
            }]);
            *ctx.source_map_mut() = SourceMap::from_sources(&sources);
            text_reader.read(&sources, &reader_options, &mut ctx)?
        }
        Reader::Binary(bin_reader) => {
            bin_reader.read(rendered_source.as_bytes(), &reader_options, &mut ctx)?
        }
    };

    if !shared.sandbox && reader_options.extensions.contains(Extension::XInclude) {
        let include = IncludeOptions {
            source_file: (shared.template_name != "-").then(|| shared.template_name.to_owned()),
            reader_options: reader_options.clone(),
            ..IncludeOptions::default()
        };
        expand_includes(&mut doc, &include, &mut ctx)?;
    }
    if reader_options.extensions.contains(Extension::XCrossref) {
        let crossref = CrossrefOptions {
            chapters: chapters_from_meta(&doc.meta),
            ..CrossrefOptions::default()
        };
        resolve_crossrefs(&mut doc, &crossref, &mut ctx)?;
    }

    let target_spec = parse_format_spec(&plan.target_format)?;
    if let Some(diag_out) = DiagramOutput::for_writer(&target_spec.name) {
        let diag_opts = DiagramOptions {
            output: diag_out,
            ..DiagramOptions::default()
        };
        expand_diagrams(&mut doc, &diag_opts, &mut ctx)?;
    }

    // Expose top-level row scalar fields (plus shared wrapper defaults) as
    // document metadata and template variables without clobbering explicit
    // document front matter.
    let mut row_vars = weavon_templates::Context::new();
    apply_row_metadata_and_variables(
        &mut doc,
        &mut row_vars,
        row,
        shared.defaults,
        shared.sandbox,
    );

    let bytes = write_target_document(&doc, &target_spec, &plan.stem, row_vars, shared, &mut ctx)?;

    // Defense-in-depth: re-verify parent directory and target confinement right
    // before creating missing subdirectories and writing atomically.
    let target_path =
        verify_output_confinement(shared.approved_output_root, &plan.relative, plan.index)?;
    if let Some(parent) = target_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|err| {
            weavon::error::io_error(&parent.to_string_lossy(), "createDirectory", &err)
        })?;
    }
    let target_path =
        verify_output_confinement(shared.approved_output_root, &plan.relative, plan.index)?;
    if target_path != plan.output_path {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon merge: row {}: output path '{}' changed during execution.",
            plan.index + 1,
            plan.relative
        ))
        .into());
    }
    write_bytes_atomic(&target_path, &bytes)?;
    Ok(bytes.len())
}

pub(super) fn make_worker_context(
    sandbox: bool,
    offline: bool,
    cache: &Arc<BatchCache>,
) -> Context {
    let mut ctx = if sandbox {
        Context::new(Box::new(PureHost::sandboxed()))
    } else {
        let guarded = GuardedNativeHost::for_mode(CompatMode::Native, offline, &[]);
        let host = CachedHost::new(guarded, Arc::clone(cache));
        Context::new(Box::new(host))
    };
    ctx.set_compat_mode(CompatMode::Native);
    ctx.limits.max_nesting_depth = crate::CLI_MAX_NESTING_DEPTH;
    ctx
}

fn apply_field_metadata_and_variable(
    doc: &mut Pandoc,
    variables: &mut weavon_templates::Context,
    key: &str,
    value: &MergeValue,
    sandbox: bool,
) {
    if key.is_empty() {
        return;
    }
    if sandbox
        && SANDBOX_BLOCKED_ROW_KEYS
            .split_ascii_whitespace()
            .any(|blocked| key.eq_ignore_ascii_case(blocked))
    {
        return;
    }
    // Keep explicit YAML front-matter metadata intact if the rendered
    // document already defined this key.
    if doc.meta.get(key).is_some() {
        return;
    }
    match value {
        MergeValue::Bool(b) => {
            doc.meta.insert(key, MetaValue::MetaBool(*b));
            variables.insert(key, Val::Bool(*b));
        }
        MergeValue::String(s) | MergeValue::Number(s) if !s.is_empty() => {
            doc.meta
                .insert(key, MetaValue::MetaString(s.as_str().into_text()));
            variables.insert(key, Val::text(s.as_str()));
        }
        _ => {}
    }
}

fn apply_row_metadata_and_variables(
    doc: &mut Pandoc,
    variables: &mut weavon_templates::Context,
    row: &MergeRow,
    defaults: Option<&MergeRow>,
    sandbox: bool,
) {
    for (key, value) in row {
        apply_field_metadata_and_variable(doc, variables, key, value, sandbox);
    }
    if let Some(defs) = defaults {
        for (key, value) in defs {
            if !row.contains_key(key) {
                apply_field_metadata_and_variable(doc, variables, key, value, sandbox);
            }
        }
    }
}

fn write_target_document(
    doc: &Pandoc,
    target_spec: &FormatSpec,
    stem: &str,
    row_vars: weavon_templates::Context,
    shared: &RenderShared<'_>,
    ctx: &mut Context,
) -> CliResult<Vec<u8>> {
    let mut row_vars = row_vars;
    // The default templates write `<meta name="generator" content="pandoc
    // $pandoc-version$">`, as a conversion of the command line does.
    if row_vars.get("pandoc-version").is_none() {
        row_vars.insert("pandoc-version", Val::text(weavon::PANDOC_VERSION));
    }
    if target_spec.name == FormatId::Pdf {
        return write_pdf_document(doc, row_vars, shared, ctx);
    }

    let writer = formats::writer_with_mode(&target_spec.name, CompatMode::Native)
        .ok_or_else(|| crate::unknown_writer_err(&target_spec.name))?;
    let mut opts = WriterOptions::default();
    opts.native_features = true;
    opts.extensions = target_spec.extensions_with_mode(CompatMode::Native)?;
    opts.variables = row_vars;

    let is_html = matches!(
        FormatId::from_name(target_spec.name.as_str()),
        Some(FormatId::Html | FormatId::Html5 | FormatId::Html4)
    );
    let is_epub = matches!(
        FormatId::from_name(target_spec.name.as_str()),
        Some(FormatId::Epub | FormatId::Epub2 | FormatId::Epub3)
    );
    let wants_standalone = shared.standalone || shared.custom_layout_template.is_some() || is_epub;

    if let Some(custom) = shared.custom_layout_template {
        opts.template = Some(custom.clone());
    } else if wants_standalone && writer.renders_template() {
        let tpl_fmt = crate::template::default_template_format(&target_spec.name);
        if weavon_data::default_template(tpl_fmt).is_some() {
            opts.template = Some(load_cached_default_template(
                tpl_fmt,
                shared.cache,
                ctx.limits.max_nesting_depth,
            )?);
        }
    }

    if is_html
        && opts.template.is_some()
        && doc.meta.get("title").is_none()
        && doc.meta.get("pagetitle").is_none()
        && opts.variables.get("pagetitle").is_none()
    {
        opts.variables.insert("pagetitle", Val::text(stem));
    }

    if !shared.css.is_empty() {
        let list = shared.css.iter().map(|c| Val::text(c.as_str())).collect();
        opts.variables.insert("css", Val::List(list));
    }

    Ok(writer.write(doc, &opts, ctx)?.into_bytes())
}

fn write_pdf_document(
    doc: &Pandoc,
    mut row_vars: weavon_templates::Context,
    shared: &RenderShared<'_>,
    ctx: &mut Context,
) -> CliResult<Vec<u8>> {
    if let Some(preset) = shared.pdf_preset {
        row_vars.insert("pdf-preset", Val::text(preset));
    }
    if let Some(standard) = shared.pdf_standard {
        row_vars.insert("pdf-standard", Val::text(standard));
    }
    if !shared.css.is_empty() {
        if shared.css.len() == 1 {
            row_vars.insert("pdf-css", Val::text(shared.css[0].as_str()));
        } else {
            let mut combined = String::new();
            for css_path in shared.css {
                if let Ok(bytes) = ctx.host().read_file_limited(css_path, 1 << 20) {
                    combined.push_str(&String::from_utf8_lossy(&bytes));
                    combined.push('\n');
                }
            }
            if !combined.is_empty() {
                row_vars.insert("pdf-css", Val::text(combined));
            }
        }
    }

    if shared.pdf_engine == weavon_pdf::EMBEDDED_ENGINE {
        let mut opts = WriterOptions::default();
        opts.native_features = true;
        opts.extensions = default_extensions("latex");
        opts.variables = row_vars;
        return weavon_pdf::write_embedded_pdf_from_writer_options(doc, &opts, ctx)
            .map_err(Into::into);
    }

    let plan = weavon_pdf::resolve_pdf_plan(Some("pdf"), Some(shared.pdf_engine))?;
    let writer_name = plan.writer();
    let writer = formats::writer_with_mode(writer_name, CompatMode::Native)
        .ok_or_else(|| crate::unknown_writer_err(writer_name))?;
    let mut opts = WriterOptions::default();
    opts.native_features = true;
    opts.extensions = default_extensions(writer_name);
    opts.variables = row_vars;
    opts.template = match shared.custom_layout_template {
        Some(tpl) => Some(tpl.clone()),
        None if writer.renders_template() => Some(load_cached_default_template(
            writer_name,
            shared.cache,
            ctx.limits.max_nesting_depth,
        )?),
        None => None,
    };

    let mut variables = std::collections::BTreeMap::new();
    for (name, value) in &opts.variables.0 {
        if let Val::Simple(text) = value {
            variables.insert(name.as_str().into_text(), text.render(None).into_text());
        }
    }
    weavon_pdf::make_pdf(
        &plan,
        doc,
        &opts,
        ctx,
        &mut weavon::NativeHost,
        weavon_pdf::PdfOptions {
            engine_arguments: &[],
            variables,
            stderr: Some(&mut crate::stderr::Child),
        },
        |doc, options, context| writer.write(doc, options, context),
    )
    .map_err(Into::into)
}

fn load_cached_default_template(
    format: &str,
    cache: &Arc<BatchCache>,
    max_depth: usize,
) -> CliResult<weavon_templates::Template> {
    let data_key = crate::info::template_name(format);
    let mut source = crate::template::bundled_template(&data_key, format, true)
        .ok_or_else(|| crate::data_file_err(&data_key))?;
    let cache_key = if matches!(
        FormatId::from_name(format),
        Some(FormatId::Html | FormatId::Html5 | FormatId::Html4)
    ) {
        source = source.replacen(
            "<meta name=\"generator\" content=\"pandoc $pandoc-version$\" />",
            &weavon::ast::join_text!(
                "<meta name=\"generator\" content=\"weavon ",
                weavon::WEAVON_VERSION,
                "\" />"
            ),
            1,
        );
        weavon_data::concat2(&data_key, "#native")
    } else {
        data_key
    };
    let mut load_partial = |name: &str| -> Result<String> {
        let partial_key =
            weavon_data::concat2("templates/", name.rsplit('/').next().unwrap_or(name));
        weavon_data::data_file(&partial_key)
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .ok_or_else(|| crate::data_file_err(&partial_key))
    };
    let compiled =
        cache.get_or_compile_template_source(&cache_key, &source, max_depth, &mut load_partial)?;
    Ok((*compiled).clone())
}

pub(super) fn collect_worker_results(
    planned_rows: &[PlannedRow],
    slots: Vec<Mutex<Option<RowResult>>>,
    stopped_early: bool,
    worker_panicked: bool,
) -> Vec<RowResult> {
    let mut results = Vec::with_capacity(planned_rows.len());
    for (planned, slot) in planned_rows.iter().zip(slots) {
        match slot.into_inner() {
            Ok(Some(res)) => results.push(res),
            Err(poisoned) => {
                if let Some(res) = poisoned.into_inner() {
                    results.push(res);
                } else {
                    results.push(
                        planned.error_result("worker lock poisoned before recording row result"),
                    );
                }
            }
            Ok(None) if worker_panicked || !stopped_early => {
                results.push(planned.error_result("worker failed to complete row"));
            }
            Ok(None) => {}
        }
    }
    results
}
