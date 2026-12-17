//! The safe operations of the module.
//!
//! Each operation takes the bytes of a JSON request and returns a
//! [`WasmOutput`]. On success, `code` is [`CODE_OK`] and `data` holds the
//! output bytes. On failure, `code` is one of the other `CODE_` constants
//! and `data` holds the UTF-8 JSON object `{"error": "..."}`.
//!
//! Each operation:
//!
//! - runs on [`PureHost::sandboxed`] with the limits of
//!   [`ConversionLimits::restricted`], so it does not read or write host files, use
//!   the network or read the environment;
//! - sets no deadline, because `std::time::Instant::now` stops the module
//!   on `wasm32-unknown-unknown`;
//! - rejects an input larger than [`MAX_INPUT_BYTES`] and an output larger
//!   than [`MAX_OUTPUT_BYTES`];
//! - frees each document tree with [`drop_deep`](weavon_ast::drop_deep), so a deep tree does not
//!   overflow the small stack of a WebAssembly module.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use weavon::formats;
use weavon_ast::json::JsonWriter;
use weavon_core::{
    CompatMode, Context, ConversionLimits, Error, FormatId, PureHost, SniffConfidence,
    templates::Val,
};

use crate::base64;

mod document;
mod options;
mod pipeline;

pub use document::{check, chunk, diff, extract, inspect, lint};
use options::{
    convert_metadata_map, convert_variables_map, parse_request_options, reader_options,
    writer_options,
};
use pipeline::{
    add_media, check_pdf_request, default_template, input_bytes, run_conversion_pipeline,
};

/// The call succeeded.
pub const CODE_OK: i32 = 0;
/// An argument or a request field is not valid.
pub const CODE_INVALID_ARG: i32 = 1;
/// The conversion failed.
pub const CODE_CONVERT: i32 = 2;
/// Weavon stopped on an internal error.
pub const CODE_PANIC: i32 = 3;
/// The request or a text input is not valid UTF-8.
pub const CODE_UTF8: i32 = 4;

/// The largest input in bytes: the text or decoded bytes of the document
/// plus the decoded media files (16 MiB).
pub const MAX_INPUT_BYTES: usize = 16 << 20;
/// The largest serialized JSON request buffer in bytes (32 MiB, covering
/// base64 expansion of a 16 MiB binary input or two 16 MiB diff inputs).
pub const MAX_REQUEST_BYTES: usize = MAX_INPUT_BYTES * 2;
/// The largest output in bytes (32 MiB).
pub const MAX_OUTPUT_BYTES: usize = 32 << 20;
/// The maximum nesting depth accepted by WebAssembly calls (matching the C ABI).
pub const MAX_NESTING_DEPTH: usize = 512;
/// The largest number of media files in one request.
pub const MAX_MEDIA_FILES: usize = 256;
/// The largest token count of one chunk that [`chunk`] accepts. A larger
/// value becomes this value.
pub const MAX_CHUNK_TOKENS: usize = 1 << 20;

/// The result of an operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmOutput {
    /// [`CODE_OK`] or one of the error codes.
    pub code: i32,
    /// The output bytes, or the JSON error object.
    pub data: Vec<u8>,
}

impl WasmOutput {
    /// Returns a successful result.
    pub fn ok(data: Vec<u8>) -> Self {
        WasmOutput {
            code: CODE_OK,
            data,
        }
    }

    /// Returns a failed result with the JSON object `{"error": message}`.
    pub fn error(code: i32, message: &str) -> Self {
        let data = serde_json::json!({ "error": message }).to_string();
        WasmOutput {
            code,
            data: data.into_bytes(),
        }
    }

    /// Returns `true` when the operation succeeded.
    pub fn is_ok(&self) -> bool {
        self.code == CODE_OK
    }
}

/// Why an operation failed.
#[derive(Debug)]
enum Failure {
    InvalidArg(String),
    Utf8(String),
    Convert(String),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        match error {
            Error::Utf8Decoding {
                source,
                offset,
                byte,
            } => Failure::Utf8(format_utf8_error(&source, offset, byte)),
            _ => Failure::Convert(error.to_string()),
        }
    }
}

fn format_utf8_error(source: &str, offset: u64, byte: u8) -> String {
    if source.is_empty() {
        format!(
            "UTF-8 decoding error at byte offset {offset} ({byte:02x}).\n\
             The input must be a UTF-8 encoded text."
        )
    } else {
        format!(
            "UTF-8 decoding error in {source} at byte offset {offset} ({byte:02x}).\n\
             The input must be a UTF-8 encoded text."
        )
    }
}

fn invalid(message: impl Into<String>) -> Failure {
    Failure::InvalidArg(message.into())
}

/// Makes the result of an operation. An output larger than
/// [`MAX_OUTPUT_BYTES`] is a conversion error.
fn finish(result: Result<Vec<u8>, Failure>) -> WasmOutput {
    finish_with_limit(result, MAX_OUTPUT_BYTES)
}

fn finish_with_limit(result: Result<Vec<u8>, Failure>, max_bytes: usize) -> WasmOutput {
    match result {
        Ok(bytes) if bytes.len() > max_bytes => WasmOutput::error(
            CODE_CONVERT,
            &format!("the output is larger than the limit of {max_bytes} bytes."),
        ),
        Ok(bytes) => WasmOutput::ok(bytes),
        Err(Failure::InvalidArg(message)) => WasmOutput::error(CODE_INVALID_ARG, &message),
        Err(Failure::Utf8(message)) => WasmOutput::error(CODE_UTF8, &message),
        Err(Failure::Convert(message)) => WasmOutput::error(CODE_CONVERT, &message),
    }
}

/// Decodes a JSON request. An unknown field is an error, so a typing error
/// in a field name does not go unseen.
fn parse<T: DeserializeOwned>(request: &[u8]) -> Result<T, Failure> {
    if request.len() > MAX_REQUEST_BYTES {
        return Err(invalid(format!(
            "the request is larger than the limit of {MAX_REQUEST_BYTES} bytes."
        )));
    }
    let text = std::str::from_utf8(request)
        .map_err(|_| Failure::Utf8("the request is not valid UTF-8.".to_owned()))?;
    serde_json::from_str(text)
        .map_err(|error| invalid(format!("the request is not valid: {error}")))
}

/// Rejects a text input that is larger than [`MAX_INPUT_BYTES`].
fn check_input(name: &str, input: &[u8]) -> Result<(), Failure> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(invalid(format!(
            "{name} is larger than the limit of {MAX_INPUT_BYTES} bytes."
        )));
    }
    Ok(())
}

/// The limits of each operation: [`ConversionLimits::restricted`] with the
/// input and output limits of the module and lower limits for resources and
/// archives.
fn wasm_limits() -> ConversionLimits {
    let mut conversion = ConversionLimits::restricted();
    let limits = &mut conversion.limits;
    limits.max_input_size = MAX_INPUT_BYTES as u64;
    limits.max_output_size = MAX_OUTPUT_BYTES as u64;
    limits.max_resource_size = MAX_INPUT_BYTES as u64;
    limits.max_embedded_size = MAX_OUTPUT_BYTES as u64;
    limits.max_archive_size = limits.max_archive_size.min((MAX_OUTPUT_BYTES * 2) as u64);
    limits.max_nesting_depth = MAX_NESTING_DEPTH;
    conversion
}

/// Returns a context with no system access, the limits of the module and
/// no deadline.
fn sandboxed_context(mode: CompatMode, source_date_epoch: Option<i64>) -> Context {
    let mut context = Context::new(Box::new(PureHost::sandboxed()));
    context.set_conversion_limits(wasm_limits());
    context.set_compat_mode(mode);
    context.set_deadline(None);
    if source_date_epoch.is_some() {
        context.set_source_date_epoch(source_date_epoch);
    }
    context
}

/// Returns an optional format name. An empty name is no name.
fn format_name(from: Option<&str>) -> Option<&str> {
    from.filter(|name| !name.is_empty())
}

// ---------------------------------------------------------------------------
// version and sniff_format

/// The Cargo features of the module and whether each one is on.
fn features() -> Vec<&'static str> {
    let all = cfg!(feature = "all-formats");
    let epub = cfg!(feature = "epub") || all;
    let core = cfg!(feature = "core-bundle") || all;
    [
        ("markdown", core),
        ("html", core || epub),
        ("pdf", cfg!(feature = "pdf")),
        ("latex", cfg!(feature = "latex") || all),
        ("office", cfg!(feature = "office") || all),
        ("epub", epub),
        ("academic", cfg!(feature = "academic") || all),
        ("all-formats", all),
    ]
    .into_iter()
    .filter_map(|(name, on)| on.then_some(name))
    .collect()
}

/// Returns `{"version", "pandoc_version", "features"}` as JSON.
pub fn version() -> WasmOutput {
    let value = serde_json::json!({
        "version": weavon::WEAVON_VERSION,
        "pandoc_version": weavon::PANDOC_VERSION,
        "features": features(),
    });
    WasmOutput::ok(value.to_string().into_bytes())
}

/// Returns the input format of `bytes` as JSON: `{"format": "docx"}`, or
/// `{"format": null}` when no format signature matches.
pub fn sniff_format(bytes: &[u8]) -> WasmOutput {
    finish(check_input("input", bytes).map(|()| {
        let found = weavon_core::sniff_format(bytes);
        let format = (found.confidence != SniffConfidence::Fallback).then_some(found.format);
        serde_json::json!({ "format": format })
            .to_string()
            .into_bytes()
    }))
}

// ---------------------------------------------------------------------------
// convert

/// The request of [`convert`] and [`convert_with_log`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConvertRequest {
    input: Option<String>,
    input_base64: Option<String>,
    from: Option<String>,
    to: String,
    #[serde(default)]
    standalone: bool,
    compat: Option<String>,
    compat_mode: Option<String>,
    math: Option<String>,
    html_math_method: Option<String>,
    source_date_epoch: Option<i64>,
    pdf_engine: Option<String>,
    #[serde(default)]
    media: BTreeMap<String, String>,
    #[serde(default)]
    main_content: bool,
    #[serde(default)]
    clean: bool,
    base_url: Option<String>,
    toc: Option<bool>,
    table_of_contents: Option<bool>,
    toc_depth: Option<i64>,
    number_sections: Option<bool>,
    number_offset: Option<Vec<i64>>,
    shift_heading_level_by: Option<i64>,
    wrap: Option<String>,
    columns: Option<i64>,
    tab_stop: Option<i64>,
    #[serde(default)]
    strip_comments: bool,
    #[serde(default)]
    preserve_tabs: bool,
    #[serde(default)]
    ascii: bool,
    #[serde(default)]
    metadata: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    variables: BTreeMap<String, serde_json::Value>,
    highlight_style: Option<String>,
    syntax_highlighting: Option<String>,
    #[serde(default)]
    listings: bool,
    dpi: Option<i64>,
    default_image_extension: Option<String>,
    #[serde(default)]
    section_divs: bool,
    email_obfuscation: Option<String>,
    id_prefix: Option<String>,
    identifier_prefix: Option<String>,
    title_prefix: Option<String>,
    top_level_division: Option<String>,
    #[serde(default)]
    reference_links: bool,
    reference_location: Option<String>,
    #[serde(default)]
    setext_headers: bool,
    #[serde(default)]
    html_q_tags: bool,
    #[serde(default)]
    incremental: bool,
    slide_level: Option<i64>,
    #[serde(default)]
    list_of_figures: bool,
    #[serde(default)]
    list_of_tables: bool,
    track_changes: Option<String>,
    indented_code_classes: Option<Vec<String>>,
    cite_method: Option<String>,
    #[serde(default)]
    list_tables: bool,
    figure_caption_position: Option<String>,
    table_caption_position: Option<String>,
}

/// Converted output before wire framing.
enum ConvertedOutput {
    Text(String),
    Binary(Vec<u8>),
}

impl ConvertedOutput {
    fn byte_len(&self) -> usize {
        match self {
            ConvertedOutput::Text(text) => text.len(),
            ConvertedOutput::Binary(bytes) => bytes.len(),
        }
    }

    fn into_bytes(self) -> Vec<u8> {
        match self {
            ConvertedOutput::Text(text) => text.into_bytes(),
            ConvertedOutput::Binary(bytes) => bytes,
        }
    }
}

/// Converts a document.
///
/// Returns the raw output bytes on success. For the same conversion together
/// with the Pandoc-compatible structured warning log, see [`convert_with_log`].
///
/// The request fields include `input` (text) or `input_base64` (bytes), `from`
/// (`None` sniffs the bytes in native mode and uses `markdown` in compat
/// mode), `to`, `standalone`, `compat`/`compat_mode` (`native` or
/// `pandoc-3.14`), `math`/`html_math_method` (`plain`, `mathml`, `mathjax`,
/// `katex`, `webtex`, `gladtex`, or `svg`/`mathsvg` in native mode),
/// `source_date_epoch`, `pdf_engine` (`embedded`), `media`, `main_content`,
/// `clean`, `base_url`, and common Pandoc reader/writer options (`toc`,
/// `toc_depth`, `number_sections`, `number_offset`, `shift_heading_level_by`,
/// `wrap`, `columns`, `tab_stop`, `strip_comments`, `preserve_tabs`, `ascii`,
/// `metadata`, `variables`, `highlight_style`/`syntax_highlighting`,
/// `listings`, `dpi`, `default_image_extension`, `section_divs`,
/// `email_obfuscation`, `id_prefix`/`identifier_prefix`, `title_prefix`,
/// `top_level_division`, `reference_links`, `reference_location`,
/// `setext_headers`, `html_q_tags`, `incremental`, `slide_level`,
/// `list_of_figures`, `list_of_tables`, `track_changes`,
/// `indented_code_classes`, `cite_method`, `list_tables`,
/// `figure_caption_position`, `table_caption_position`).
pub fn convert(request: &[u8]) -> WasmOutput {
    finish(
        parse(request)
            .and_then(convert_request_with_context)
            .map(|(output, _)| output.into_bytes()),
    )
}

/// Converts a document and returns the output, the Pandoc-compatible `log`,
/// and the Weavon `diagnostics` array.
///
/// The result contains `output` for text formats and `output_base64` for
/// binary formats such as `pdf`, `docx`, and `epub`.
pub fn convert_with_log(request: &[u8]) -> WasmOutput {
    let result = parse(request)
        .and_then(convert_request_with_context)
        .and_then(|(output, context)| {
            if output.byte_len() > MAX_OUTPUT_BYTES {
                return Err(Failure::Convert(format!(
                    "the output is larger than the limit of {MAX_OUTPUT_BYTES} bytes."
                )));
            }
            let capacity = match &output {
                ConvertedOutput::Text(text) => text.len() + 64,
                ConvertedOutput::Binary(bytes) => bytes.len().div_ceil(3) * 4 + 64,
            };
            let mut writer = JsonWriter::with_capacity(capacity);
            writer.object(|w| {
                match &output {
                    ConvertedOutput::Text(text) => {
                        w.field_str("output", text);
                    }
                    ConvertedOutput::Binary(bytes) => {
                        let encoded = base64::encode(bytes);
                        w.field_str("output_base64", &encoded);
                    }
                }
                w.field("log", |w| {
                    weavon::log_json::write_log_array(
                        w,
                        context.log(),
                        context.limits.max_nesting_depth,
                    );
                });
                w.field("diagnostics", |w| {
                    let diagnostics = weavon_core::diagnostics::render_json(
                        context.diagnostics(),
                        context.source_map(),
                    );
                    w.raw(diagnostics.trim_end());
                });
            });
            Ok(writer.into_string().into_bytes())
        });
    // Allow base64 + JSON framing overhead above the raw `MAX_OUTPUT_BYTES` check.
    finish_with_limit(result, MAX_OUTPUT_BYTES * 2)
}

fn convert_request_with_context(
    mut request: ConvertRequest,
) -> Result<(ConvertedOutput, Context), Failure> {
    let options = parse_request_options(&request)?;
    let mode = options.mode;
    let metadata_overrides = convert_metadata_map(&request.metadata)?;
    let variable_overrides = convert_variables_map(&request.variables)?;

    let standalone = request.standalone || request.title_prefix.is_some();
    let pdf = formats::format_spec_with_mode(&request.to, CompatMode::Native).name == FormatId::Pdf;
    check_pdf_request(pdf, mode, request.pdf_engine.as_deref())?;
    let input = input_bytes(request.input.take(), request.input_base64.as_deref())?;
    let budget = MAX_INPUT_BYTES - input.len();
    let mut context = sandboxed_context(mode, request.source_date_epoch);
    add_media(&request.media, budget, &mut context)?;

    let from_text = match format_name(request.from.as_deref()) {
        Some(from) => from.to_owned(),
        None if mode.is_native() => weavon_core::sniff_format(&input).format.to_owned(),
        None => "markdown".to_owned(),
    };
    let from_spec = formats::format_spec_with_mode(&from_text, mode);
    let to_spec = formats::format_spec_with_mode(&request.to, mode);

    let reader_options = reader_options(&request, &options, &from_spec, standalone)?;
    let mut writer_options = writer_options(&request, options, &to_spec, pdf)?;
    for (key, value) in variable_overrides {
        writer_options.variables.insert(key, value);
    }
    if let Some(title_prefix) = &request.title_prefix {
        writer_options
            .variables
            .insert("title-prefix", Val::text(title_prefix.as_str()));
    }
    if !pdf && standalone {
        let renders = formats::writer_with_mode(&to_spec.name, mode)
            .is_some_and(|writer| writer.renders_template());
        if renders {
            writer_options.template = default_template(&to_spec.name, mode, &context)?;
            if writer_options.variables.get("pandoc-version").is_none() {
                writer_options
                    .variables
                    .insert("pandoc-version", Val::text(weavon::PANDOC_VERSION));
            }
        }
    }

    let previous_shadow = context.preserve_office_shadow();
    if mode.is_native() {
        context.set_preserve_office_shadow(
            matches!(
                FormatId::from_name(from_spec.name.as_str()),
                Some(FormatId::Docx | FormatId::Pptx)
            ) && from_spec.name == to_spec.name,
        );
    }

    let result = run_conversion_pipeline(
        &input,
        mode,
        &from_spec,
        &to_spec,
        &request.to,
        pdf,
        standalone,
        request.preserve_tabs,
        request.main_content,
        request.clean,
        request.base_url.as_deref(),
        request.shift_heading_level_by.unwrap_or(0),
        metadata_overrides,
        reader_options,
        &writer_options,
        &mut context,
    );

    context.office_shadow = None;
    if mode.is_native() {
        context.set_preserve_office_shadow(previous_shadow);
    }

    result.map(|output| (output, context))
}
