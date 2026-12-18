//! The pipeline of one conversion. It resolves the formats, prepares the
//! writer, reads the document, changes it and writes it.

use super::*;
use weavon::shared::IntoText;

mod read;
mod transform;

use read::{
    ReadAudit, ReadDocument, ReadOutcome, ReadRequest, expand_document, read_document,
    resolve_document,
};
pub(crate) use transform::apply_filters;
use transform::{audit_loss, finish_document, run_filters, set_writer_options};

/// The inputs and the flags of one conversion, as the caller gives them.
struct Job<'a> {
    settings: &'a Settings,
    inputs: &'a [String],
    data_dir: &'a str,
    process_exits: bool,
    can_stream_json: bool,
    active_cache: Option<&'a weavon::cache::PersistentCache>,
    build_dep_hash: Option<&'a str>,
}

/// The formats and the PDF route of one conversion.
struct FormatPlan<'a> {
    output: Option<&'a str>,
    pdf_output: bool,
    standalone: bool,
    mode: weavon::CompatMode,
    embedded_pdf: bool,
    from_spec: weavon::FormatSpec,
    /// For PDF output, the intermediate writer of the engine.
    to_spec: weavon::FormatSpec,
    pdf_plan: Option<weavon_pdf::PdfPlan>,
    east_asian_line_breaks: bool,
    /// The embedded engine lays out a Word source with its layout model.
    /// The AST cache keeps no layout model, so this conversion reads the
    /// source each time.
    needs_source_layout: bool,
}

impl FormatPlan<'_> {
    fn preserves_office_shadow(&self) -> bool {
        self.mode.is_native()
            && self.from_spec.name == self.to_spec.name
            && matches!(
                FormatId::from_name(&self.from_spec.name),
                Some(FormatId::Docx | FormatId::Pptx)
            )
    }
}

/// The reader of one conversion and the input that `resolve_formats` read
/// before the reader phase.
struct ReaderSetup {
    from: String,
    reader: InputReader,
    reader_options: ReaderOptions,
    clipped_page: Option<clipper::ClippedPage>,
    stdin_bytes: Option<Vec<u8>>,
}

/// The writer of one conversion and the files that `prepare_writer` read
/// for it.
struct WriterSetup {
    writer: OutputWriter,
    writer_options: WriterOptions,
    template: Option<weavon_templates::Template>,
    template_refs: crate::template::TemplateRefs,
    syntax_definitions: Vec<weavon::LoadedFile>,
    highlight_theme: Option<weavon::LoadedFile>,
    includes: Includes,
    file_metadata: Option<weavon::ast::Meta>,
    word_fonts: Option<weavon_docx::WordFonts>,
    citeproc_enabled: bool,
}

#[derive(Clone, PartialEq)]
struct ReadKey {
    options: ReaderOptions,
    east_asian_line_breaks: bool,
}

fn read_key(
    format: &FormatPlan<'_>,
    reader: &InputReader,
    options: &ReaderOptions,
    east_asian_line_breaks: bool,
) -> Option<ReadKey> {
    let from = FormatId::from_name(&format.from_spec.name);
    if format.needs_source_layout || format.preserves_office_shadow() || from == Some(FormatId::T2t)
    {
        return None;
    }
    let mut options = options.clone();
    let reads_included_files = options.extensions.contains(Extension::XInclude);
    if !reads_included_files {
        if from != Some(FormatId::Ipynb) {
            options.output_format = None;
        }
        if reader.is_builtin() && from != Some(FormatId::Rst) {
            options.standalone = false;
        }
    }
    Some(ReadKey {
        options,
        east_asian_line_breaks,
    })
}

#[derive(Clone)]
struct KeptRead {
    key: ReadKey,
    doc: Pandoc,
    media: weavon::MediaBag,
    log: Vec<LogMessage>,
}

pub(super) struct SharedRead {
    pub(super) from: Option<String>,
    pub(super) last: bool,
    pub(super) staged: Vec<StagedMedia>,
    log_start: usize,
    replayed: Option<std::ops::Range<usize>>,
    kept: Option<KeptRead>,
}

impl SharedRead {
    pub(super) fn new(context: &Context) -> Self {
        Self {
            from: None,
            last: false,
            staged: Vec::new(),
            log_start: context.log().len(),
            replayed: None,
            kept: None,
        }
    }

    pub(super) fn single(context: &Context) -> Self {
        Self {
            last: true,
            ..Self::new(context)
        }
    }

    fn reuse(&mut self, key: Option<&ReadKey>, context: &mut Context) -> Option<Pandoc> {
        let kept = self.kept.as_ref().filter(|kept| Some(&kept.key) == key)?;
        let kept = if self.last {
            self.kept.take()?
        } else {
            kept.clone()
        };
        let start = context.log().len();
        context.append_log(kept.log);
        self.replayed = Some(start..context.log().len());
        context.media = kept.media;
        Some(kept.doc)
    }

    fn keep(&mut self, key: Option<ReadKey>, doc: &Pandoc, read_start: usize, context: &Context) {
        if let Some(key) = key
            && self.kept.is_none()
            && !self.last
        {
            self.kept = Some(KeptRead {
                key,
                doc: doc.clone(),
                media: context.media.clone(),
                log: context.log().at(read_start..).to_vec(),
            });
        }
    }

    pub(super) fn take_log(&mut self, context: &mut Context) -> Vec<LogMessage> {
        let mut after_replay = Vec::new();
        if let Some(replayed) = self.replayed.take() {
            after_replay = context.take_log_from(replayed.end);
            context.take_log_from(replayed.start);
        }
        let mut log = context.take_log_from(self.log_start);
        log.append(&mut after_replay);
        log
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "conversion pipeline receives settings, inputs, context, capture hooks, and optional build cache"
)]
pub(super) fn convert_with_cache(
    settings: &Settings,
    inputs: &[String],
    data_dir: &str,
    context: &mut Context,
    captures: Captures<'_>,
    post_process: Option<PostProcessHook<'_>>,
    process_exits: bool,
    can_stream_json: bool,
    persistent_cache: Option<&weavon::cache::PersistentCache>,
    build_dep_hash: Option<&str>,
) -> Result<Converted> {
    let Captures {
        doc: capture,
        loss,
        mut shared,
        input_digest,
    } = captures;
    let mut loss = loss;
    let mode = settings.native.mode;
    // Standalone `--pdf-check`: when the caller passes a PDF input without `-o` or `-t`,
    // validate that PDF directly instead of converting it to HTML.
    if mode.is_native()
        && let Some(standard) = settings.native.pdf_check
        && settings.output_file.is_none()
        && settings.to.is_none()
        && inputs.len() == 1
        && inputs[0] != "-"
        && inputs[0].to_ascii_lowercase().ends_with(".pdf")
    {
        if input_digest.is_some() {
            return Err(crate::opt_err(
                "weavon: --envelope needs a conversion, not the --pdf-check of a PDF file.",
            ));
        }
        return run_standalone_pdf_check(&inputs[0], standard, settings, context);
    }
    let job = Job {
        settings,
        inputs,
        data_dir,
        process_exits,
        can_stream_json,
        active_cache: persistent_cache
            .filter(|_| !settings.sandbox && mode.is_native() && loss.is_none()),
        build_dep_hash,
    };
    let (format, reader_setup) = resolve_formats(&job, context)?;
    let ReaderSetup {
        from,
        mut reader,
        mut reader_options,
        clipped_page,
        stdin_bytes,
    } = reader_setup;
    let mut setup = prepare_writer(&job, &format, &mut reader_options, context)?;
    configure_run(settings, &format, loss.as_deref_mut(), context)?;
    let apply_east_asian = format.east_asian_line_breaks
        && !(setup
            .writer_options
            .extensions
            .contains(Extension::EastAsianLineBreaks)
            && settings.wrap == WrapOption::WrapPreserve);
    let key = shared
        .as_ref()
        .and_then(|_| read_key(&format, &reader, &reader_options, apply_east_asian));
    let later_output = shared
        .as_deref_mut()
        .is_some_and(|shared| shared.from.replace(from).is_some());
    let reused = shared
        .as_deref_mut()
        .and_then(|shared| shared.reuse(key.as_ref(), context));
    let (mut doc, read_blocks, include_deps, audit) = match reused {
        Some(doc) => {
            context.hold_messages();
            load_translations(
                reader_language(settings).as_deref(),
                Phase::Reader,
                data_dir,
                context,
            );
            context.release_messages();
            (doc, None, Vec::new(), ReadAudit::default())
        }
        None => {
            let streamed = inputs.is_empty()
                || inputs
                    .iter()
                    .any(|input| input == "-" || is_http_url(input));
            if later_output && streamed {
                return Err(crate::opt_err(
                    "weavon: these outputs need separate reads of the input, but standard input and a URL are read one time only. Give the input as a file.",
                ));
            }
            let request = ReadRequest {
                reader: &mut reader,
                reader_options: &reader_options,
                setup: &mut setup,
                clipped_page,
                stdin_bytes,
                apply_east_asian,
                json_passthrough: shared.as_ref().is_none_or(|shared| shared.last),
                input_digest,
            };
            context.report_progress(&ProgressEvent::new(Stage::Read));
            let read_start = context.log().len();
            let ReadDocument {
                mut doc,
                cached,
                audit,
            } = match read_document(
                &job,
                &format,
                request,
                &capture,
                &loss,
                &post_process,
                context,
            )? {
                ReadOutcome::Document(read) => read,
                ReadOutcome::Finished(converted) => return Ok(converted),
            };
            let read_blocks = (!context.span_table().is_empty()).then(|| doc.blocks.clone());
            resolve_document(
                &job,
                &mut doc,
                &cached,
                &mut setup.file_metadata,
                &reader_options,
                context,
            )?;
            if let Some(shared) = shared.as_deref_mut() {
                shared.keep(key, &doc, read_start, context);
            }
            (doc, read_blocks, cached.include_deps, audit)
        }
    };
    expand_document(
        &job,
        &format,
        &mut doc,
        &include_deps,
        &reader_options,
        context,
    )?;
    tracks::select(&mut doc, &settings.native.map)?;
    let has_lua_filter = settings
        .filters
        .iter()
        .any(|filter| matches!(filter, Filter::Lua(_)));
    set_writer_options(&job, &format, &mut setup, has_lua_filter, context)?;
    let mut doc = run_filters(
        &job,
        &format,
        doc,
        &mut reader_options,
        &setup.writer_options,
        has_lua_filter,
        context,
    )?;
    let stream_json = can_stream_json
        && matches!(setup.writer, OutputWriter::Builtin(_))
        && format.to_spec.name == FormatId::Json;
    finish_document(&job, &format, &mut doc, stream_json, post_process, context)?;
    if let Some(read_blocks) = read_blocks {
        context.span_table_mut().follow(&read_blocks, &doc.blocks);
    }
    if let Some(slot) = capture {
        *slot = Some(doc.clone());
    }
    audit_loss(
        &job,
        loss.as_deref_mut(),
        &doc,
        &setup.writer_options,
        audit,
        setup.citeproc_enabled,
        context,
    );
    let staged = shared.map(|shared| &mut shared.staged);
    write_document(
        &job,
        &format,
        doc,
        &mut setup,
        stream_json,
        loss,
        staged,
        context,
    )
}

/// Resolves the input and the output formats, the reader and the PDF route.
fn resolve_formats<'a>(
    job: &Job<'a>,
    context: &mut Context,
) -> Result<(FormatPlan<'a>, ReaderSetup)> {
    let Job {
        settings,
        inputs,
        data_dir,
        ..
    } = *job;
    let output = settings.output_file.as_deref().filter(|path| *path != "-");
    let pdf_output = settings.to.as_deref() == Some(FormatId::Pdf.as_str())
        || output.and_then(format_from_extension) == Some(FormatId::Pdf.as_str());
    let standalone = settings.is_standalone() || pdf_output;
    let mode = settings.native.mode;
    if mode.is_native() && settings.native.pdf_check.is_some() && !pdf_output {
        return Err(Error::Option(
            "--pdf-check requires either PDF output (-o FILE.pdf or -t pdf) or a single .pdf input file."
                .into_text(),
        ));
    }
    let default_embedded_pdf = pdf_output
        && mode.is_native()
        && settings.pdf_engine.is_none()
        && settings.to.as_deref().is_none_or(|to| to == FormatId::Pdf);
    let embedded_pdf_selected = default_embedded_pdf
        || (pdf_output
            && mode.is_native()
            && settings.pdf_engine.as_deref() == Some(weavon_pdf::EMBEDDED_ENGINE));
    if mode.is_native() && has_pdf_assembly_options(&settings.native) && !embedded_pdf_selected {
        return Err(pdf_assembly_requires_embedded_err(true));
    }
    // Native mode clips a single http(s) URL with no `-f`, and reads standard
    // input with no `-f` first to sniff the format from its bytes (ADR 34 item 6).
    let mut clipped_page = None;
    let mut stdin_bytes = None;
    let from = match &settings.from {
        Some(from) => from.clone(),
        None if mode.is_native()
            && !settings.sandbox
            && inputs.len() == 1
            && is_http_url(&inputs[0]) =>
        {
            let page = clipper::fetch_page(&inputs[0], context)?;
            let format = page.format.clone();
            clipped_page = Some(page);
            format
        }
        None if mode.is_native() && (inputs.is_empty() || inputs == ["-"]) => {
            let bytes = input::read_stdin_limited(context.limits.max_input_size)?;
            let format = weavon::formats::native_input_format("", &bytes)?.to_owned();
            stdin_bytes = Some(bytes);
            format
        }
        None if mode.is_native()
            && inputs
                .iter()
                .all(|path| weavon::formats::native_extension_format(path).is_none()) =>
        {
            let limit = usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX);
            let first = inputs
                .iter()
                .find(|path| *path != "-" && !is_http_url(path))
                .filter(|path| std::fs::metadata(path).is_ok_and(|meta| meta.is_file()))
                .and_then(|path| {
                    let bytes = context.host().read_regular_file(path, Some(limit)).ok()?;
                    Some((path, bytes))
                });
            match first {
                Some((path, bytes)) => {
                    weavon::formats::native_input_format(path, &bytes)?.to_owned()
                }
                None => guess_format(inputs, "markdown", context),
            }
        }
        None => guess_format(inputs, "markdown", context),
    };
    if context.state.source_url.is_none()
        && let Some(first_url) = inputs.first().filter(|p| is_http_url(p))
    {
        context.state.source_url = Some(first_url.as_str().into_text());
    }
    let to = settings
        .to
        .clone()
        .unwrap_or_else(|| guess_output_format(output, &mut *context));
    let from_spec = input::format_spec_with_mode(&from, mode)?;
    // Pandoc loads a custom reader script before it checks the extensions.
    // The script gets the options of each read when it reads.
    let (reader, reader_extensions) = InputReader::select(&from_spec, settings, data_dir, context)?;
    let mut reader_options = reader_options(settings, reader_extensions, standalone);
    // The program applies `east_asian_line_breaks` after the reader; the
    // readers of Pandoc do not look at it.
    let east_asian_line_breaks = reader_options
        .extensions
        .contains(Extension::EastAsianLineBreaks);
    reader_options
        .extensions
        .disable(Extension::EastAsianLineBreaks);
    let to_spec = input::format_spec_with_mode(&to, mode)?;
    // The embedded engine writes the PDF from the document tree in this
    // process, so it needs no program and works in the sandbox. In native
    // mode, PDF output defaults to `embedded` when no `--pdf-engine` and no
    // intermediate `-t` format are requested; compat mode keeps `pdflatex`.
    let embedded_pdf = embedded_pdf_selected;
    let (to_spec, pdf_plan) = if embedded_pdf {
        if let Some(writer) = settings.to.as_deref().filter(|to| *to != FormatId::Pdf) {
            let base = format_spec(writer)?.name;
            return Err(Error::App(
                weavon_data::concat4(
                    "pdf-engine ",
                    weavon_pdf::EMBEDDED_ENGINE,
                    " is not compatible with output format ",
                    &base,
                )
                .into_text(),
            ));
        }
        (format_spec("latex")?, None)
    } else if pdf_output {
        if mode.is_native() && has_pdf_assembly_options(&settings.native) {
            return Err(pdf_assembly_requires_embedded_err(false));
        }
        let plan =
            weavon_pdf::resolve_pdf_plan(settings.to.as_deref(), settings.pdf_engine.as_deref())?;
        (format_spec(plan.writer())?, Some(plan))
    } else {
        (to_spec, None)
    };
    reader_options.output_format = Some(to_spec.name.clone());
    let needs_source_layout = embedded_pdf && from_spec.name == FormatId::Docx;
    let format = FormatPlan {
        output,
        pdf_output,
        standalone,
        mode,
        embedded_pdf,
        from_spec,
        to_spec,
        pdf_plan,
        east_asian_line_breaks,
        needs_source_layout,
    };
    let reader_setup = ReaderSetup {
        from,
        reader,
        reader_options,
        clipped_page,
        stdin_bytes,
    };
    Ok((format, reader_setup))
}

/// Selects the writer and reads the template, the theme, the include files,
/// the abbreviations and the metadata files.
fn prepare_writer(
    job: &Job<'_>,
    format: &FormatPlan<'_>,
    reader_options: &mut ReaderOptions,
    context: &mut Context,
) -> Result<WriterSetup> {
    let Job {
        settings, data_dir, ..
    } = *job;
    let FormatPlan {
        pdf_output,
        standalone,
        mode,
        ref from_spec,
        ref to_spec,
        ..
    } = *format;
    // Pandoc calls the `Template` function of a custom writer after it
    // loads the script, before the extension check; it compiles the text
    // only when it uses it.
    let mut script_template = None;
    let citeproc_enabled = settings.filters.contains(&Filter::Citeproc);
    let (writer, writer_extensions) = if formats::is_lua_script(&to_spec.name) {
        let defaults = (ReaderOptions::default(), WriterOptions::default());
        let script_options = crate::lua::Options {
            reader: &defaults.0,
            writer: &defaults.1,
        };
        let mut script =
            crate::lua::load_custom(&to_spec.name, settings, data_dir, script_options, context)?;
        let kind = script.writer_kind()?;
        if settings.native.envelope && matches!(kind, ScriptKind::Binary) {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon: --envelope needs text output, and {} output is not text.",
                to_spec.name
            )));
        }
        script_template = script.template(context)?;
        let (mut names, known) = script.extensions(to_spec)?;
        if citeproc_enabled {
            names.retain(|name| name != "citations");
        }
        (OutputWriter::Script(script, kind, names), known)
    } else {
        let writer = formats::writer_with_mode(&to_spec.name, mode)
            .ok_or(Error::UnknownWriter(to_spec.name.clone()))?;
        let replacement = match FormatId::from_name(to_spec.name.as_str()) {
            Some(FormatId::Asciidoctor) => Some("use asciidoc instead"),
            Some(FormatId::MarkdownGithub) => Some("Use gfm instead."),
            _ => None,
        };
        if let Some(message) = replacement {
            context.report(LogMessage::Deprecated(
                to_spec.name.clone(),
                message.into_text(),
            ));
        }
        (
            OutputWriter::Builtin(writer),
            to_spec.extensions_with_mode(mode)?,
        )
    };
    let mut writer_extensions = writer_extensions;
    // Pandoc disables citations for the writer even with an explicit +citations.
    if citeproc_enabled {
        writer_extensions.disable(Extension::Citations);
    }
    let mut writer_options = writer_options(settings, writer_extensions);
    if settings.output_file.is_none()
        && !pdf_output
        && is_binary_format(&to_spec.name)
        && std::io::stdout().is_terminal()
    {
        return Err(terminal_output_error(&to_spec.name));
    }
    writer_options.epub_metadata = settings
        .epub_metadata
        .as_deref()
        .map(|path| read_epub_metadata(path, context).map(Into::into))
        .transpose()?;
    let files = TemplateFiles::new(settings, data_dir);
    let compiled_template = match (&settings.template, &writer) {
        (Some(name), _) => Some(find_template(name, &to_spec.name, &files, context)?),
        // A custom writer gives its template in the global `Template`.
        (None, OutputWriter::Script(..)) if standalone => {
            let Some(text) = script_template else {
                return Err(Error::NoTemplate(to_spec.name.clone()));
            };
            let text = TemplateText {
                path: to_spec.name.to_string(),
                text,
                is_file: true,
            };
            Some(crate::template::compile_with_refs(&text, &files, context)?)
        }
        (None, _) if standalone => {
            let mut text = crate::template::default_template(&to_spec.name, &files, context)?;
            if mode.is_native()
                && !text.is_file
                && matches!(
                    FormatId::from_name(to_spec.name.as_str()),
                    Some(FormatId::Html | FormatId::Html5 | FormatId::Html4)
                )
            {
                text.text = text.text.replacen(
                    "<meta name=\"generator\" content=\"pandoc $pandoc-version$\" />",
                    &weavon_data::concat3(
                        "<meta name=\"generator\" content=\"weavon ",
                        weavon::WEAVON_VERSION,
                        "\" />",
                    ),
                    1,
                );
            }
            Some(crate::template::compile_with_refs(&text, &files, context)?)
        }
        (None, _) => None,
    };
    let (template, template_refs) = match compiled_template {
        Some((template, refs)) => (Some(template), refs),
        None => (None, crate::template::TemplateRefs::default()),
    };
    let syntax_definitions = read_syntax_definitions(settings, context)?;
    // Pandoc reads the template, then the theme file, then the include files.
    let style = settings.syntax_highlighting.as_str();
    let highlight_theme = if !weavon::ast::is_name!(style, "none" | "default" | "idiomatic") {
        load_highlight_theme(style, |path| {
            context
                .host()
                .read_file_limited(path, weavon_highlight::MAX_THEME_BYTES)
        })?
    } else {
        None
    };
    if standalone
        && !writer.renders_template()
        && weavon_data::default_template(&to_spec.name).is_some()
    {
        return Err(subsystem::missing(Subsystem::Templates));
    }
    // Pandoc reads the before-body files, then the after-body files, then the header files.
    let mut includes = Includes::default();
    for (paths, texts) in [
        (&settings.include_before_body, &mut includes.before),
        (&settings.include_after_body, &mut includes.after),
        (&settings.include_in_header, &mut includes.header),
    ] {
        for path in paths {
            let bytes = read_include(path, settings, context)?;
            check_utf8(path, &bytes)?;
            // Pandoc cleans an include file as a template.
            texts.push(String::from_utf8_lossy(&clean_template(bytes)).into_owned());
        }
    }
    reader_options.abbreviations = abbreviations(settings, data_dir, context)?;
    let file_metadata = Some(if settings.metadata_files.is_empty() {
        weavon::ast::Meta::default()
    } else {
        read_metadata_files(
            settings,
            data_dir,
            &metadata_options(reader_options, &from_spec.name),
            context,
        )?
    });
    Ok(WriterSetup {
        writer,
        writer_options,
        template,
        template_refs,
        syntax_definitions,
        highlight_theme,
        includes,
        file_metadata,
        word_fonts: None,
        citeproc_enabled,
    })
}

/// Sets the state of the context that the reader needs, and the names of
/// the formats in the loss capture.
fn configure_run(
    settings: &Settings,
    format: &FormatPlan<'_>,
    loss: Option<&mut LossCapture>,
    context: &mut Context,
) -> Result<()> {
    let FormatPlan {
        pdf_output,
        mode,
        embedded_pdf,
        needs_source_layout,
        ref from_spec,
        ref to_spec,
        ..
    } = *format;
    if pdf_output && settings.output_file.is_none() && std::io::stdout().is_terminal() {
        return Err(terminal_output_error("pdf"));
    }
    context.set_preserve_office_shadow(format.preserves_office_shadow());
    context.office_shadow = None;
    context.scene = None;
    context.set_capture_scene(needs_source_layout);
    if mode.is_native()
        && let Some(fallback) = &settings.native.pdf_fallback
    {
        context.set_trusted_pdf_fallback(Some(fallback.as_str().into_text()));
    }
    if let Some(loss) = loss {
        // The readers record the source span of each node, so that each
        // loss event has the exact range of its node.
        context.set_track_source_spans(true);
        loss.source = from_spec.name.to_string();
        loss.target = if pdf_output {
            "pdf".to_owned()
        } else {
            to_spec.name.to_string()
        };
        // For PDF output, `to_spec` is the intermediate writer of the engine.
        loss.writer = if embedded_pdf {
            "embedded".to_owned()
        } else {
            to_spec.name.to_string()
        };
    }
    Ok(())
}

/// Extracts the media, then writes the document as PDF, as streamed JSON
/// or as the bytes of the writer.
#[expect(
    clippy::too_many_arguments,
    reason = "the writer phase takes the plans, the document, the loss capture and the staged media"
)]
fn write_document(
    job: &Job<'_>,
    format: &FormatPlan<'_>,
    mut doc: Pandoc,
    setup: &mut WriterSetup,
    stream_json: bool,
    loss: Option<&mut LossCapture>,
    mut staged: Option<&mut Vec<StagedMedia>>,
    context: &mut Context,
) -> Result<Converted> {
    let Job {
        settings,
        process_exits,
        ..
    } = *job;
    let FormatPlan {
        output,
        standalone,
        mode,
        embedded_pdf,
        ref to_spec,
        ref pdf_plan,
        ..
    } = *format;
    let WriterSetup {
        writer,
        writer_options,
        template_refs,
        ..
    } = setup;
    let latex_media_output = mode.is_native()
        && matches!(
            FormatId::from_name(to_spec.name.as_str()),
            Some(FormatId::Latex | FormatId::Beamer)
        );
    if let Some(dir) = &settings.extract_media {
        extract_media(dir, &mut doc, settings, staged.as_deref_mut(), context)?;
        if latex_media_output && staged.is_none() {
            native_steps::alias_extracted_latex_svgs(dir, context);
        }
    }
    // Pandoc reports `NoLangSpecified` and `NoTitleElement` after the
    // messages of the writer and before `LoadedResource` of
    // `--embed-resources`. The checks run now because the template needs
    // `pagetitle`, so their messages wait until the writer is done.
    context.hold_messages();
    if is_html_format(&to_spec.name) && writer_options.template.is_some() {
        if template_refs.lang {
            crate::template::warn_missing_lang(&writer_options.variables, &doc, context);
        }
        if template_refs.pagetitle {
            crate::template::page_title_fallback(&mut writer_options.variables, &doc, context);
        }
    }
    let mut template_messages = context.release_messages();
    let mut report_template_messages = |context: &mut Context| {
        for message in template_messages.drain(..) {
            context.report(message);
        }
    };
    if embedded_pdf || pdf_plan.is_some() {
        context.report_progress(&ProgressEvent::new(Stage::Layout));
    } else {
        context.report_progress(&ProgressEvent::new(Stage::Write));
    }
    if embedded_pdf {
        apply_embedded_pdf_css(settings, writer_options, context)?;
        let word_pdf = setup
            .word_fonts
            .take()
            .map(|fonts| office_fonts::choose(fonts, &doc, writer_options, context));
        let converted = write_embedded_pdf_output(
            &doc,
            writer_options,
            settings,
            word_pdf.as_ref(),
            &mut template_messages,
            context,
        );
        if let Some(loss) = loss {
            loss.doc = Some(doc);
        }
        return converted;
    }
    if let Some(plan) = pdf_plan {
        return write_external_pdf_output(
            plan,
            &doc,
            writer,
            writer_options,
            settings,
            &mut template_messages,
            context,
        );
    }
    // Stream built-in `-t json` directly into a 64 KiB BufWriter so peak RSS
    // does not double while the Pandoc AST is still live.
    if stream_json {
        finalize_log_and_warnings(settings, context)?;
        stream_json_output(&doc, output, standalone, settings.eol)
            .map_err(|error| error.uncaught_io(mode))?;
        if mode.is_native() {
            native_steps::print_diagnostics(&settings.native, context, None);
        }
        if process_exits {
            std::mem::forget(doc);
        }
        return Ok(Converted::Streamed);
    }
    if process_exits && writer.lays_out_what_it_drops() {
        weavon_layout::keep_dropped_documents(KEPT_LAYOUT_BYTES);
    }
    let mut before_latex_media: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    if latex_media_output {
        for (k, _) in context.media.iter() {
            before_latex_media.insert(k.to_string());
        }
    }
    let written = writer.write(&doc, writer_options, context);
    report_template_messages(context);
    let written = written?;
    let bytes = match written {
        Output::Text(text) => {
            if latex_media_output {
                native_steps::write_latex_media_pngs(
                    &before_latex_media,
                    settings,
                    output,
                    staged,
                    context,
                )?;
            }
            let mut text = text.into_string();
            if settings.embed_resources && supports_embed_resources(&to_spec.name) {
                text = weavon_embed::embed_resources(&text, context)?;
            }
            let empty_bibliography = text.is_empty()
                && matches!(
                    FormatId::from_name(to_spec.name.as_str()),
                    Some(FormatId::Bibtex | FormatId::Biblatex)
                );
            if !standalone && !empty_bibliography && !text.ends_with('\n') {
                text.push('\n');
            }
            if settings.eol.is_crlf() {
                text = text.replace('\n', "\r\n");
            }
            text.into_bytes()
        }
        Output::Binary(bytes) => bytes,
    };
    if process_exits {
        std::mem::forget(doc);
    }
    if to_spec.name == FormatId::Chunkedhtml {
        return Ok(Converted::ChunkedHtml(bytes));
    }
    Ok(Converted::Bytes(bytes))
}
