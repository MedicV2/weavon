#![forbid(unsafe_code)]

use std::time::Instant;

use weavon::WEAVON_VERSION;
use weavon::document_tools::{AddressedDocument, ExtractError};
use weavon::formats;
use weavon::lint::{LintOptions, lint_document, try_lint_document};
use weavon::pipeline::{PipelineOptions, PipelineResult, ReadDocument, convert_bytes, read_bytes};
use weavon::rag::{
    ChunkOptions, chunk_document, chunks_to_jsonl, clean_ast_for_llm, resolve_relative_urls,
};
use weavon_ast::Pandoc;
use weavon_ast::diff::{DiffOptions, diff_documents_with_check, render_criticmarkup_diff};
use weavon_ast::drop_deep;
use weavon_core::{
    CancelToken, CompatMode, Context, DiagnosticFormat, Error, Extension, FORMAT_EXTENSIONS,
    FormatId, HtmlMathMethod, Output, PANDOC_VERSION, WriterOptions, compile_default_template,
    render_human, render_json, render_sarif, templates::Val,
};

use crate::call::{Failure, sandboxed_context};

/// Returns the supported input format names for `mode` as newline-terminated
/// UTF-8 lines, derived dynamically from the authoritative format registry.
pub(super) fn list_input_formats(mode: CompatMode) -> Vec<u8> {
    let mut names: Vec<&'static str> = FORMAT_EXTENSIONS
        .iter()
        .map(|entry| entry.format)
        .filter(|name| formats::reader_with_mode(name, mode).is_some())
        .collect();
    if mode.is_native() {
        names.extend(
            formats::native_reader_names()
                .iter()
                .copied()
                .filter(|name| formats::reader_with_mode(name, mode).is_some()),
        );
    }
    names.sort_unstable();
    names.dedup();
    format_lines(&names)
}

/// Returns the supported output format names for `mode` as newline-terminated
/// UTF-8 lines, derived dynamically from the authoritative format registry.
pub(super) fn list_output_formats(mode: CompatMode) -> Vec<u8> {
    let mut names: Vec<&'static str> = FORMAT_EXTENSIONS
        .iter()
        .map(|entry| entry.format)
        .filter(|name| formats::writer_with_mode(name, mode).is_some())
        .collect();
    if mode.is_native() {
        names.extend(
            formats::native_writer_names()
                .iter()
                .copied()
                .filter(|name| formats::writer_with_mode(name, mode).is_some()),
        );
        // Native mode writes PDF 1.7 with the built-in engine in `convert_pdf`.
        names.push("pdf");
    }
    names.sort_unstable();
    names.dedup();
    format_lines(&names)
}

fn format_lines(names: &[&str]) -> Vec<u8> {
    let capacity = names.iter().map(|name| name.len() + 1).sum();
    let mut bytes = Vec::with_capacity(capacity);
    for name in names {
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(b'\n');
    }
    bytes
}

/// The settings of [`convert`].
pub(super) struct ConvertRequest<'a> {
    pub(super) from: Option<&'a str>,
    pub(super) to: &'a str,
    pub(super) mode: CompatMode,
    pub(super) main_content: bool,
    pub(super) clean: bool,
    pub(super) base_url: Option<&'a str>,
    pub(super) control: Control,
    pub(super) standalone: bool,
    pub(super) math_method: Option<&'a str>,
    pub(super) table_of_contents: bool,
    pub(super) reference_doc: Option<&'a [u8]>,
}

#[derive(Default)]
pub(super) struct Control {
    pub(super) deadline: Option<Instant>,
    pub(super) cancel_token: Option<CancelToken>,
}

impl Control {
    fn context(&self, mode: CompatMode) -> Context {
        let mut context = sandboxed_context(mode);
        context.set_cancel_token(self.cancel_token.clone());
        context.set_deadline(self.deadline);
        context
    }
}

pub(super) fn check_control(context: &Context) -> Result<(), Failure> {
    context
        .check_deadline()
        .map_err(|error| map_convert_error(error, context))
}

pub(super) fn map_convert_error(error: Error, context: &Context) -> Failure {
    if matches!(error, Error::Cancelled) || context.is_cancelled() {
        return Failure::Cancelled(Error::Cancelled.to_string());
    }
    if matches!(error, Error::Timeout)
        || context
            .deadline()
            .is_some_and(|deadline| Instant::now() >= deadline)
    {
        return Failure::Timeout(Error::Timeout.to_string());
    }
    Failure::from(error)
}

fn parse_math_method(name: &str, mode: CompatMode) -> Result<HtmlMathMethod, Failure> {
    let url = |default: &str| HtmlMathMethod::default_url(name).unwrap_or(default).into();
    match name {
        "mathml" => Ok(HtmlMathMethod::MathMl),
        "plain" => Ok(HtmlMathMethod::PlainMath),
        "svg" if mode.is_native() => Ok(HtmlMathMethod::MathSvg),
        "svg" => Err(Failure::InvalidArg(
            "math_method 'svg' is only supported in native mode.".to_owned(),
        )),
        "mathjax" => Ok(HtmlMathMethod::MathJax(url(""))),
        "katex" => Ok(HtmlMathMethod::KaTex(url(""))),
        other => Err(Failure::InvalidArg(format!(
            "unknown math_method '{other}'. Expected mathml, plain, svg, mathjax, or katex."
        ))),
    }
}

pub(super) fn convert(input: &[u8], request: &ConvertRequest<'_>) -> Result<Vec<u8>, Failure> {
    // PDF is a native output. In compat mode, `pdf` is an unknown writer.
    if request.mode.is_native()
        && formats::format_spec_with_mode(request.to, CompatMode::Native).name == FormatId::Pdf
    {
        return convert_pdf(input, request);
    }
    let mut context = request.control.context(request.mode);
    check_control(&context)?;
    let mut options = PipelineOptions::new(request.mode, request.to);
    options.from = request.from.map(str::to_owned);
    options.main_content = request.main_content;
    options.clean = request.clean;
    options.base_url = request.base_url.map(str::to_owned);
    options.writer_options.table_of_contents = request.table_of_contents;
    if let Some(reference) = request.reference_doc {
        context
            .host()
            .write_file("reference", reference)
            .map_err(|err| Failure::Convert(err.to_string()))?;
        options.writer_options.reference_doc = Some("reference".into());
    }
    if let Some(math_name) = request.math_method {
        options.writer_options.html_math_method = parse_math_method(math_name, request.mode)?;
    }
    let mut rewrite_native_html_generator = false;
    if request.standalone {
        let to_spec = formats::format_spec_with_mode(request.to, request.mode);
        options.reader_options.standalone = true;
        let renders = formats::writer_with_mode(&to_spec.name, request.mode)
            .is_some_and(|writer| writer.renders_template());
        if renders {
            let template_fmt = match (
                FormatId::from_name(to_spec.name.as_str()),
                to_spec.name.as_str(),
            ) {
                (Some(FormatId::Html), _) => "html5",
                (Some(FormatId::Epub), _) => "epub3",
                (Some(FormatId::Docbook), _) => "docbook4",
                (Some(FormatId::Jats), _) => "jats_archiving",
                (_, other) => other,
            };
            options.writer_options.template =
                compile_default_template(template_fmt, context.limits.max_nesting_depth)
                    .map_err(|error| map_convert_error(error, &context))?;
            if options
                .writer_options
                .variables
                .get("pandoc-version")
                .is_none()
            {
                options
                    .writer_options
                    .variables
                    .insert("pandoc-version", Val::text(PANDOC_VERSION));
            }
            rewrite_native_html_generator = request.mode.is_native()
                && matches!(
                    FormatId::from_name(to_spec.name.as_str()),
                    Some(FormatId::Html | FormatId::Html5 | FormatId::Html4)
                );
        }
    }
    let PipelineResult {
        output, document, ..
    } = convert_bytes(input, None, &options, &mut context)
        .map_err(|error| map_convert_error(error, &context))?;
    drop_deep(document);
    check_control(&context)?;
    Ok(match output {
        Output::Binary(bytes) => bytes,
        Output::Text(text) => {
            let mut text = text.into_string();
            if rewrite_native_html_generator {
                let pandoc_meta =
                    format!("  <meta name=\"generator\" content=\"pandoc {PANDOC_VERSION}\" />\n");
                let weavon_meta =
                    format!("  <meta name=\"generator\" content=\"weavon {WEAVON_VERSION}\" />\n");
                text = text.replacen(&pandoc_meta, &weavon_meta, 1);
            }
            if !request.standalone && !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.into_bytes()
        }
    })
}

/// Reads the input in native mode and writes PDF with the embedded engine.
fn convert_pdf(input: &[u8], request: &ConvertRequest<'_>) -> Result<Vec<u8>, Failure> {
    let mut context = request.control.context(CompatMode::Native);
    check_control(&context)?;
    let document = Document {
        input,
        from: request.from,
    };
    let mut document = read(&document, None, request.main_content, false, &mut context)
        .map_err(|error| map_convert_error(error, &context))?
        .document;
    let pdf: Result<Vec<u8>, Failure> = (|| {
        check_control(&context)?;
        if request.clean {
            clean_ast_for_llm(&mut document, request.base_url);
        } else if let Some(base) = request.base_url {
            resolve_relative_urls(&mut document, base);
        }
        check_control(&context)?;
        let bytes = write_pdf(&document, request.table_of_contents, &mut context)
            .map_err(|error| map_convert_error(error, &context))?;
        Ok(bytes)
    })();
    drop_deep(document);
    let bytes = pdf?;
    check_control(&context)?;
    Ok(bytes)
}

/// Writes PDF 1.7 with the embedded engine. It runs no program.
fn write_pdf(
    doc: &Pandoc,
    table_of_contents: bool,
    context: &mut Context,
) -> Result<Vec<u8>, Error> {
    let mut options = WriterOptions::default();
    options.native_features = true;
    options.table_of_contents = table_of_contents;
    weavon_pdf::write_embedded_pdf_from_writer_options(doc, &options, context)
}

/// One input document and its format. `None` sniffs the bytes.
pub(super) struct Document<'a> {
    pub(super) input: &'a [u8],
    pub(super) from: Option<&'a str>,
}

/// The source name of an input in messages and lint output.
const SOURCE_NAME: &str = "input";

/// Reads a document in native mode, as the subcommands of the program do.
fn read(
    document: &Document<'_>,
    source: Option<&str>,
    main_content: bool,
    clean: bool,
    context: &mut Context,
) -> Result<ReadDocument, Error> {
    read_bytes(
        document.input,
        source.unwrap_or(SOURCE_NAME),
        document.from,
        main_content,
        clean,
        context,
    )
}

pub(super) fn diff(
    old: Document<'_>,
    new: Document<'_>,
    to: &str,
    author: Option<&str>,
    control: &Control,
) -> Result<Vec<u8>, Failure> {
    let (writer, extra) = match (FormatId::from_name(to), to) {
        (_, "criticmarkup") => (None, None),
        (Some(FormatId::Html | FormatId::Html5), _) => (Some("html"), None),
        (Some(FormatId::Markdown), _) | (_, "md") => {
            (Some("markdown"), Some(Extension::XCriticmarkup))
        }
        (Some(FormatId::Docx), _) => (Some("docx"), None),
        (Some(FormatId::Json), _) => (Some("json"), None),
        (Some(FormatId::Pdf), _) => (Some("pdf"), None),
        _ => {
            return Err(Failure::InvalidArg(format!(
                "unknown diff format '{to}'. The formats are criticmarkup, html, markdown, docx, json and pdf."
            )));
        }
    };
    let mut context = control.context(CompatMode::Native);
    check_control(&context)?;
    let old = read(&old, None, false, false, &mut context)
        .map_err(|error| map_convert_error(error, &context))?
        .document;
    let new = match read(&new, None, false, false, &mut context) {
        Ok(read) => read.document,
        Err(error) => {
            drop_deep(old);
            return Err(map_convert_error(error, &context));
        }
    };
    let options = DiffOptions {
        author: author.map(Into::into),
        ..DiffOptions::default()
    };
    let compared = diff_documents_with_check(&old, &new, &options, &mut || {
        context.check_deadline().is_ok()
    });
    drop_deep(old);
    drop_deep(new);
    let document = match compared {
        Ok(result) => result.document,
        Err(_) => return Err(stopped(&context)),
    };
    // The embedded engine draws the `insertion` and `deletion` marks as
    // colored, underlined and struck-through text.
    let output = match writer {
        None => Ok(Output::Text(render_criticmarkup_diff(&document).into())),
        Some(name) if name == FormatId::Pdf => write_pdf(&document, false, &mut context)
            .map(Output::Binary)
            .map_err(|error| map_convert_error(error, &context)),
        Some(name) => formats::write_native(&document, name, extra, &mut context)
            .map_err(|error| map_convert_error(error, &context)),
    };
    drop_deep(document);
    let output = output?;
    check_control(&context)?;
    Ok(match output {
        Output::Binary(bytes) => bytes,
        Output::Text(mut text) => {
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.into_string().into_bytes()
        }
    })
}

fn stopped(context: &Context) -> Failure {
    match check_control(context) {
        Err(failure) => failure,
        Ok(()) => Failure::Cancelled(Error::Cancelled.to_string()),
    }
}

pub(super) struct DocumentRequest<'a> {
    pub(super) document: Document<'a>,
    pub(super) source: Option<&'a str>,
    pub(super) main_content: bool,
    pub(super) clean: bool,
    pub(super) control: Control,
}

pub(super) fn chunk(
    request: &DocumentRequest<'_>,
    options: &ChunkOptions,
) -> Result<Vec<u8>, Failure> {
    let mut context = request.control.context(CompatMode::Native);
    check_control(&context)?;
    let loaded = read(
        &request.document,
        request.source,
        request.main_content,
        request.clean,
        &mut context,
    )
    .map_err(|error| map_convert_error(error, &context))?;
    let chunks = chunk_document(&loaded.document, options, &mut context);
    drop_deep(loaded.document);
    let chunks = chunks.map_err(|error| map_convert_error(error, &context))?;
    check_control(&context)?;
    Ok(chunks_to_jsonl(&chunks).into_bytes())
}

pub(super) fn lint(document: Document<'_>, format: DiagnosticFormat) -> Result<Vec<u8>, Failure> {
    let mut context = sandboxed_context(CompatMode::Native);
    let loaded = read(&document, None, false, false, &mut context)?;
    // The sandbox has no files, so the check of linked files stays off.
    let options = LintOptions::default();
    let findings = lint_document(
        &loaded.document,
        loaded.text.as_deref(),
        &options,
        &mut context,
    );
    drop_deep(loaded.document);
    let sources = context.source_map();
    let text = match format {
        DiagnosticFormat::Human => render_human(&findings, sources, false),
        DiagnosticFormat::Json => render_json(&findings, sources),
        DiagnosticFormat::Sarif => render_sarif(&findings, sources, WEAVON_VERSION),
    };
    Ok(text.into_bytes())
}

pub(super) enum Tool<'a> {
    Inspect,
    Extract {
        address: Option<&'a str>,
        tokens: usize,
        envelope: bool,
    },
    Check,
}

pub(super) fn run_tool(request: &DocumentRequest<'_>, tool: Tool<'_>) -> Result<Vec<u8>, Failure> {
    let mut context = request.control.context(CompatMode::Native);
    check_control(&context)?;
    let document = AddressedDocument::read(
        request.document.input,
        request.source,
        request.document.from,
        request.main_content,
        request.clean,
        &mut context,
    )
    .map_err(|error| map_convert_error(error, &context))?;
    check_control(&context)?;
    let json = match tool {
        Tool::Inspect => document.inspect(),
        Tool::Extract {
            address,
            tokens,
            envelope,
        } => document
            .extract(address, tokens, envelope, &mut context)
            .map_err(|error| match error {
                ExtractError::Address(message) => Failure::InvalidArg(message),
                ExtractError::Write(error) => map_convert_error(error, &context),
            })?,
        Tool::Check => {
            let diagnostics = try_lint_document(
                document.document(),
                document.text(),
                &LintOptions::default(),
                &mut context,
            )
            .map_err(|error| map_convert_error(error, &context))?;
            document.check(&diagnostics, context.source_map())
        }
    };
    drop(document);
    check_control(&context)?;
    Ok(json.into_bytes())
}
