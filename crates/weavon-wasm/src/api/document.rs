use serde::Deserialize;
use weavon::document_tools::{AddressedDocument, DEFAULT_TOKENS, ExtractError};
use weavon::formats;
use weavon::lint::{LintOptions, lint_document};
use weavon::pipeline::{ReadDocument, read_bytes};
use weavon::rag::{ChunkOptions, chunk_document, chunks_to_jsonl};
use weavon_ast::diff::{DiffOptions, diff_documents, render_criticmarkup_diff};
use weavon_ast::drop_deep;
use weavon_core::{
    CompatMode, Context, DiagnosticFormat, Extension, FormatId, Output, WriterOptions,
    render_human, render_json, render_sarif,
};

use super::pipeline::{input_bytes, pdf_available, write_pdf};
use super::{
    Failure, MAX_CHUNK_TOKENS, WasmOutput, check_input, finish, format_name, invalid, parse,
    sandboxed_context,
};

/// One input document and its format. `None` sniffs the bytes.
struct Document<'a> {
    input: &'a [u8],
    from: Option<&'a str>,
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
) -> Result<ReadDocument, Failure> {
    Ok(read_bytes(
        document.input,
        source.unwrap_or(SOURCE_NAME),
        document.from,
        main_content,
        clean,
        context,
    )?)
}

// ---------------------------------------------------------------------------
// diff

/// The request of [`diff`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiffRequest {
    old: String,
    new: String,
    from: Option<String>,
    to: Option<String>,
    author: Option<String>,
    date: Option<String>,
    source_date_epoch: Option<i64>,
}

/// Compares two documents in native mode.
///
/// The request fields are: `old`, `new`, `from` (default: sniff each
/// input), `to` (`criticmarkup` (the default), `html`, `markdown`, `json`,
/// `docx` with the `office` feature, or `pdf` with the `pdf` feature),
/// `author`, `date` and `source_date_epoch`.
pub fn diff(request: &[u8]) -> WasmOutput {
    finish(parse(request).and_then(diff_request))
}

fn diff_request(request: DiffRequest) -> Result<Vec<u8>, Failure> {
    check_input("old", request.old.as_bytes())?;
    check_input("new", request.new.as_bytes())?;
    let to = request.to.as_deref().unwrap_or("criticmarkup");
    let (writer, extra) = match (FormatId::from_name(to), to) {
        (_, "criticmarkup") => (None, None),
        (Some(FormatId::Html | FormatId::Html5), _) => (Some("html"), None),
        (Some(FormatId::Markdown), _) | (_, "md") => {
            (Some("markdown"), Some(Extension::XCriticmarkup))
        }
        (Some(FormatId::Docx), _) => (Some("docx"), None),
        (Some(FormatId::Json), _) => (Some("json"), None),
        (Some(FormatId::Pdf), _) => {
            pdf_available()?;
            (Some("pdf"), None)
        }
        _ => {
            return Err(invalid(format!(
                "unknown diff format \"{to}\". The formats are criticmarkup, html, markdown, docx, json and pdf."
            )));
        }
    };
    let from = format_name(request.from.as_deref());
    let mut context = sandboxed_context(CompatMode::Native, request.source_date_epoch);
    let old = Document {
        input: request.old.as_bytes(),
        from,
    };
    let new = Document {
        input: request.new.as_bytes(),
        from,
    };
    let old = read(&old, None, false, false, &mut context)?.document;
    let new = match read(&new, None, false, false, &mut context) {
        Ok(read) => read.document,
        Err(failure) => {
            drop_deep(old);
            return Err(failure);
        }
    };
    let options = DiffOptions {
        author: request.author.map(Into::into),
        date: request.date.map(Into::into),
        ..DiffOptions::default()
    };
    let document = diff_documents(&old, &new, &options).document;
    drop_deep(old);
    drop_deep(new);
    // The embedded engine draws the `insertion` and `deletion` marks as
    // colored, underlined and struck-through text.
    let output = match writer {
        None => Ok(Output::Text(render_criticmarkup_diff(&document).into())),
        Some(name) if name == FormatId::Pdf => {
            let mut options = WriterOptions::default();
            options.native_features = true;
            write_pdf(&document, &options, &mut context).map(Output::Binary)
        }
        Some(name) => {
            formats::write_native(&document, name, extra, &mut context).map_err(Failure::from)
        }
    };
    drop_deep(document);
    Ok(match output? {
        Output::Binary(bytes) => bytes,
        Output::Text(mut text) => {
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.into_string().into_bytes()
        }
    })
}

// ---------------------------------------------------------------------------
// chunk

/// The request of [`chunk`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChunkRequest {
    input: Option<String>,
    input_base64: Option<String>,
    from: Option<String>,
    source: Option<String>,
    max_tokens: Option<usize>,
    overlap_tokens: Option<usize>,
    #[serde(default)]
    main_content: bool,
    #[serde(default)]
    clean: bool,
}

/// Splits a document into chunks for retrieval, as JSON Lines.
///
/// The request fields are: `input` or `input_base64`, `from`, `source` (the
/// file name of the input), `max_tokens` (default 512, at most
/// [`MAX_CHUNK_TOKENS`]), `overlap_tokens` (default 64, less than
/// `max_tokens`), `main_content` and `clean`. The chunks together have at
/// most [`MAX_OUTPUT_BYTES`](super::MAX_OUTPUT_BYTES) bytes.
pub fn chunk(request: &[u8]) -> WasmOutput {
    finish(parse(request).and_then(chunk_request))
}

fn chunk_request(request: ChunkRequest) -> Result<Vec<u8>, Failure> {
    let input = input_bytes(request.input, request.input_base64.as_deref())?;
    let defaults = ChunkOptions::default();
    let max_tokens = request
        .max_tokens
        .unwrap_or(defaults.max_tokens)
        .clamp(1, MAX_CHUNK_TOKENS);
    let overlap_tokens = request
        .overlap_tokens
        .unwrap_or(defaults.overlap_tokens)
        .min(max_tokens - 1);
    let options = ChunkOptions {
        max_tokens,
        overlap_tokens,
        ..defaults
    };
    let document = Document {
        input: &input,
        from: format_name(request.from.as_deref()),
    };
    let mut context = sandboxed_context(CompatMode::Native, None);
    let loaded = read(
        &document,
        request.source.as_deref(),
        request.main_content,
        request.clean,
        &mut context,
    )?;
    let chunks = chunk_document(&loaded.document, &options, &mut context);
    drop_deep(loaded.document);
    Ok(chunks_to_jsonl(&chunks?).into_bytes())
}

// ---------------------------------------------------------------------------
// lint

/// The request of [`lint`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LintRequest {
    input: String,
    from: Option<String>,
    format: Option<String>,
}

/// Checks a document in native mode.
///
/// The request fields are: `input`, `from` and `format` (`json` (the
/// default), `sarif` or `human`).
pub fn lint(request: &[u8]) -> WasmOutput {
    finish(parse(request).and_then(lint_request))
}

fn lint_request(request: LintRequest) -> Result<Vec<u8>, Failure> {
    check_input("input", request.input.as_bytes())?;
    let name = request.format.as_deref().unwrap_or("json");
    let format = DiagnosticFormat::parse(name).ok_or_else(|| {
        invalid(format!(
            "unknown lint format \"{name}\". The formats are json, sarif and human."
        ))
    })?;
    let document = Document {
        input: request.input.as_bytes(),
        from: format_name(request.from.as_deref()),
    };
    let mut context = sandboxed_context(CompatMode::Native, None);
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
        DiagnosticFormat::Sarif => render_sarif(&findings, sources, weavon::WEAVON_VERSION),
    };
    Ok(text.into_bytes())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolRequest {
    input: Option<String>,
    input_base64: Option<String>,
    from: Option<String>,
    source: Option<String>,
    #[serde(default)]
    main_content: bool,
    #[serde(default)]
    clean: bool,
}

/// Serde does not apply `deny_unknown_fields` to a flattened struct, so this
/// struct repeats the fields of [`ToolRequest`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExtractRequest {
    input: Option<String>,
    input_base64: Option<String>,
    from: Option<String>,
    source: Option<String>,
    #[serde(default)]
    main_content: bool,
    #[serde(default)]
    clean: bool,
    address: Option<String>,
    tokens: Option<usize>,
    #[serde(default)]
    envelope: bool,
}

fn parse_tool_input(
    request: ToolRequest,
    context: &mut Context,
) -> Result<AddressedDocument, Failure> {
    let input = input_bytes(request.input, request.input_base64.as_deref())?;
    Ok(AddressedDocument::read(
        &input,
        request.source.as_deref(),
        format_name(request.from.as_deref()),
        request.main_content,
        request.clean,
        context,
    )?)
}

/// Returns the format, the metadata keys, the outline and the address of
/// each top-level block, as JSON.
///
/// The request has the fields `input` or `input_base64`, `from`, `source`
/// (the source name of the addresses, default `-`), `main_content` and
/// `clean`.
pub fn inspect(request: &[u8]) -> WasmOutput {
    finish(parse(request).and_then(|request| {
        let mut context = sandboxed_context(CompatMode::Native, None);
        Ok(parse_tool_input(request, &mut context)?
            .inspect()
            .into_bytes())
    }))
}

/// Returns the text of the document, or of one block, as JSON.
///
/// The request fields are the fields of [`inspect`], `address` (for example
/// `b2` or `notes.md#b2`, default the whole document), `tokens` (default
/// 4000) and `envelope` (put the text in an untrusted-content envelope).
pub fn extract(request: &[u8]) -> WasmOutput {
    finish(parse(request).and_then(|request: ExtractRequest| {
        let mut context = sandboxed_context(CompatMode::Native, None);
        let document = ToolRequest {
            input: request.input,
            input_base64: request.input_base64,
            from: request.from,
            source: request.source,
            main_content: request.main_content,
            clean: request.clean,
        };
        let json = parse_tool_input(document, &mut context)?
            .extract(
                request.address.as_deref(),
                request.tokens.unwrap_or(DEFAULT_TOKENS),
                request.envelope,
                &mut context,
            )
            .map_err(|error| match error {
                ExtractError::Address(message) => Failure::InvalidArg(message),
                ExtractError::Write(error) => Failure::from(error),
            })?;
        Ok(json.into_bytes())
    }))
}

/// Checks the document and returns each finding with its address, as JSON.
/// The checks do not read linked files.
///
/// The request fields are the fields of [`inspect`].
pub fn check(request: &[u8]) -> WasmOutput {
    finish(parse(request).and_then(|request| {
        let mut context = sandboxed_context(CompatMode::Native, None);
        let document = parse_tool_input(request, &mut context)?;
        let diagnostics = lint_document(
            document.document(),
            document.text(),
            &LintOptions::default(),
            &mut context,
        );
        Ok(document
            .check(&diagnostics, context.source_map())
            .into_bytes())
    }))
}
