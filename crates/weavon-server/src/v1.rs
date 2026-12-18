//! The native `/v1/` routes (ADR 34, wishlist item 8).
//!
//! Only a server in native mode serves these routes. Each route takes the
//! raw request body, with no JSON wrapper and no Base64, and gives the raw
//! output bytes. Each conversion uses a sandboxed in-memory host, the
//! restricted limits, the request deadline and the cancel token of the job.
//!
//! | Route             | Body              | Response                     |
//! |-------------------|-------------------|------------------------------|
//! | `POST /v1/convert`| the input bytes   | the output bytes             |
//! | `POST /v1/diff`   | a JSON object     | the marked new document      |
//! | `POST /v1/chunk`  | the input bytes   | JSON Lines chunks            |
//! | `POST /v1/lint`   | the input bytes   | SARIF, JSON or text findings |
//!
//! With `to=pdf` (convert) or `"to": "pdf"` (diff), the embedded engine of
//! `weavon-pdf` writes PDF 1.7 in the process. It runs no program.
//!
//! `POST /v1/convert` takes `math=mathml|plain|svg` for HTML output. The
//! default is `mathml`. In native mode, `svg` converts TeX math to inline
//! SVG during the conversion (ADR 31), so the page needs no script.
//!
//! In native mode, `POST /v1/convert` accepts one Lua filter. Use
//! `lua_filter=<name>` for a registered filter or `X-Weavon-Lua-Filter`
//! for inline source when the server permits it. A request with both forms
//! or a repeated filter parameter or header gives 400. The filter runs on
//! the parsed document before cleaning, URL resolution and writing.
//!
//! An error has a JSON body `{"error":"..."}`. A response that is larger
//! than the response byte limit gives 400, because the request input causes
//! it.

use std::borrow::Cow;
use std::time::Instant;
use weavon_ast::slicing::SliceExt as _;

use weavon::ast::diff::{DiffOptions, diff_documents_with_check, render_criticmarkup_diff};
use weavon::ast::json::{JsonKind, JsonWriter, parse_value};
use weavon::formats;
use weavon::lint::{LintOptions, lint_document, render_lint_sarif};
use weavon::pipeline::{PipelineOptions, ReadDocument, convert_bytes, read_bytes};
use weavon::rag::{
    ChunkOptions, chunk_document, chunks_to_jsonl, clean_ast_for_llm, resolve_relative_urls,
};
use weavon_core::{
    CompatMode, Context, Error, Extension, FormatId, HtmlMathMethod, Output, PureHost, Reader,
    WriterOptions, default_extensions, render_human, render_json, sniff_format,
};

use crate::convert::{
    compile_native_default_template, compile_template, conversion_limits, file_budget,
    fill_empty_html_title,
};
use crate::http::{Request, Response};
use crate::routes::{Scope, decode_path, percent_decode};

mod lua;

pub(crate) use lua::lua_limits;

/// The response header fields that a browser client can read.
pub(crate) const EXPOSED_HEADERS: &str = "X-Weavon-Detected-Format, X-Weavon-Duration-Ms";

const JSON: &str = "application/json; charset=utf-8";
const PLAIN: &str = "text/plain; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";
const MARKDOWN: &str = "text/markdown; charset=utf-8";
const NDJSON: &str = "application/x-ndjson; charset=utf-8";
const SARIF: &str = "application/sarif+json; charset=utf-8";
const BINARY: &str = "application/octet-stream";
const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const PPTX: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
const ODT: &str = "application/vnd.oasis.opendocument.text";
const EPUB: &str = "application/epub+zip";
const PDF: &str = "application/pdf";
const LUA_SOURCE_TOO_LARGE: &str = "The Lua filter exceeds the source byte limit.";

/// Returns `true` when `target` names a `/v1/` route.
pub(crate) fn handles(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or_default();
    let path = percent_decode(path, false);
    path == "/v1" || path.starts_with("/v1/")
}

pub(crate) fn is_convert_target(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or_default();
    decode_path(path) == "/v1/convert"
}

/// Serves a `/v1/` route. Returns `None` for each other path.
pub(crate) fn route(request: &Request, path: &str, query: &str, scope: &Scope) -> Option<Response> {
    let endpoint: fn(&Request, &str, &Scope) -> Outcome = match path {
        "/v1/convert" => convert,
        "/v1/diff" => diff,
        "/v1/chunk" => chunk,
        "/v1/lint" => lint,
        "/v1" => return Some(Failure::new(404, "The route does not exist.").response()),
        _ if path.starts_with("/v1/") => {
            return Some(Failure::new(404, "The route does not exist.").response());
        }
        _ => return None,
    };
    if request.method != "POST" {
        let mut response = Failure::new(405, "The route accepts only POST.").response();
        response.headers.push(("Allow".into(), "POST".into()));
        return Some(response);
    }
    let started = Instant::now();
    Some(match endpoint(request, query, scope) {
        Ok(mut response) => {
            let elapsed = started.elapsed().as_millis().to_string();
            response
                .headers
                .push(("X-Weavon-Duration-Ms".into(), elapsed.into()));
            response
        }
        Err(failure) => failure.response(),
    })
}

/// The JSON error response for a request that the server could not read.
pub(crate) fn read_error(status: u16) -> Response {
    if status == 503 {
        return busy();
    }
    let message = match status {
        400 => "The request is not valid HTTP.",
        413 => "The request body exceeds the byte limit.",
        417 => "The server supports only the Expect value 100-continue.",
        431 => "The request header exceeds the size limit.",
        500 => "The conversion failed.",
        504 => "The server could not complete the request in time.",
        _ => "The request failed.",
    };
    Failure::new(status, message).response()
}

/// The JSON error response when a server queue or concurrency limit is full.
pub(crate) fn busy() -> Response {
    let mut response = Failure::new(503, "The server is busy. Retry later.").response();
    response.headers.push(("Retry-After".into(), "1".into()));
    response
}

pub(crate) fn memory_stop(message: String) -> Response {
    Failure::new(413, message).response()
}

/// The JSON error response for a request that passed its deadline.
pub(crate) fn timed_out() -> Response {
    read_error(504)
}

pub(crate) fn lua_header_too_large() -> Response {
    Failure::bad(LUA_SOURCE_TOO_LARGE).response()
}

pub(crate) fn forbidden_origin() -> Response {
    Failure::new(403, "The request origin is not allowed.").response()
}

pub(crate) fn forbidden_host() -> Response {
    Failure::new(403, "The request host is not a loopback name or address.").response()
}

type Outcome = Result<Response, Failure>;

/// An error response: a status and a message for the client.
#[derive(Debug)]
struct Failure {
    status: u16,
    message: Cow<'static, str>,
}

impl Failure {
    #[cold]
    #[inline(never)]
    fn from_cow(status: u16, message: Cow<'static, str>) -> Self {
        Self { status, message }
    }

    fn new(status: u16, message: impl Into<Cow<'static, str>>) -> Self {
        Self::from_cow(status, message.into())
    }

    fn bad(message: impl Into<Cow<'static, str>>) -> Self {
        Self::from_cow(400, message.into())
    }

    /// Maps a conversion error. A timeout or a cancel gives 504. An error of
    /// the server or its host gives 500 with a fixed message, so that no
    /// host detail goes to the client. Each other error is an input error.
    fn from_error(error: Error, scope: &Scope) -> Self {
        if scope.cancel.is_cancelled() || scope.deadline.remaining().is_zero() {
            return Self::new(504, "The server could not complete the request in time.");
        }
        match error {
            Error::Cancelled => Self::new(504, "The conversion was cancelled."),
            Error::Timeout => Self::new(
                504,
                "The conversion deadline passed. Raise it with --timeout.",
            ),
            Error::Io(_)
            | Error::ShouldNeverHappen(_)
            | Error::PdfProgramNotFound(_)
            | Error::Http { .. }
            | Error::Filter { .. }
            | Error::Lua(_)
            | Error::NoScriptingEngine
            | Error::Pdf(_)
            | Error::MakePdf(_)
            | Error::SyntaxMap(_) => Self::new(500, "The conversion failed."),
            other => Self::bad(other.to_string()),
        }
    }

    fn response(self) -> Response {
        let mut writer = JsonWriter::new();
        writer.object(|w| {
            w.field_str("error", &self.message);
        });
        Response::with_body(self.status, JSON, writer.into_string())
    }
}

/// Makes a response if the body fits the response limit.
fn reply(content_type: &'static str, body: Vec<u8>, scope: &Scope) -> Outcome {
    if body.len() > scope.limits.max_response_bytes {
        return Err(Failure::bad(weavon_ast::join_text!(
            "The response exceeds the response byte limit of ",
            scope.limits.max_response_bytes,
            " bytes."
        )));
    }
    Ok(Response::with_body(200, content_type, body))
}

/// The conversion context: a sandboxed in-memory host with no files, the
/// restricted limits with the server byte limits, the request deadline and
/// the cancel token of the job.
fn context(scope: &Scope, mode: CompatMode) -> Context {
    let mut context = Context::new(Box::new(PureHost::sandboxed()));
    context.set_conversion_limits(conversion_limits(
        scope.limits.max_body_bytes,
        scope.limits.max_response_bytes,
    ));
    context.set_deadline(scope.deadline.instant());
    context.set_cancel_token(Some(scope.cancel.clone()));
    context.set_compat_mode(mode);
    context
}

/// Returns a check that is `true` while the request has time and no cancel.
fn running<'a>(scope: &'a Scope<'_>) -> impl FnMut() -> bool + 'a {
    || !scope.cancel.is_cancelled() && !scope.deadline.remaining().is_zero()
}

/// The decoded query parameters of a request.
struct Query(Vec<(String, String)>);

impl Query {
    /// Decodes `query`. An unknown name, a repeated name, or an invalid
    /// percent-encoding gives 400. A name with no `=` has an empty value.
    fn parse(query: &str, known: &[&str]) -> Result<Self, Failure> {
        let mut values: Vec<(String, String)> = Vec::new();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            let name = form_decode(name)?;
            if !known.contains(&name.as_str()) {
                return Err(Failure::bad(format!(
                    "Unknown query parameter '{name}'. The parameters are {}.",
                    known.join(", ")
                )));
            }
            let value = form_decode(value)?;
            if values.iter().any(|(k, _)| k == &name) {
                return Err(Failure::bad(weavon_ast::join_text!(
                    "The query parameter '",
                    name,
                    "' occurs more than once."
                )));
            }
            values.push((name, value));
        }
        Ok(Self(values))
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// Reads a Boolean value. A name with no value is `true`.
    fn flag(&self, name: &str) -> Result<bool, Failure> {
        match self.get(name) {
            None | Some("false" | "0") => Ok(false),
            Some("" | "true" | "1") => Ok(true),
            Some(_) => Err(Failure::bad(weavon_ast::join_text!(
                "The query parameter '",
                name,
                "' must be true or false."
            ))),
        }
    }

    /// Reads a whole number that is `min` or more.
    fn number(&self, name: &str, default: usize, min: usize) -> Result<usize, Failure> {
        let Some(value) = self.get(name) else {
            return Ok(default);
        };
        value
            .parse::<usize>()
            .ok()
            .filter(|number| *number >= min)
            .ok_or_else(|| {
                Failure::bad(weavon_ast::join_text!(
                    "The query parameter '",
                    name,
                    "' must be a whole number of ",
                    min,
                    " or more."
                ))
            })
    }
}

/// Decodes a form value: `+` is a space and `%XX` is a byte. The bytes must
/// be UTF-8.
fn form_decode(text: &str) -> Result<String, Failure> {
    let invalid = || Failure::bad("The query has an invalid percent-encoding.");
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        match byte {
            b'+' => bytes.push(b' '),
            b'%' => {
                let digits = tail.get(..2).ok_or_else(invalid)?;
                let text = std::str::from_utf8(digits).map_err(|_| invalid())?;
                bytes.push(u8::from_str_radix(text, 16).map_err(|_| invalid())?);
                rest = tail.at(2..);
            }
            _ => bytes.push(byte),
        }
    }
    String::from_utf8(bytes).map_err(|_| Failure::bad("The query is not valid UTF-8."))
}

/// Checks that `from` names an input format in `mode`.
fn check_reader(from: Option<&str>, mode: CompatMode) -> Result<(), Failure> {
    let Some(from) = from else {
        return Ok(());
    };
    let name = formats::format_spec_with_mode(from, mode).name;
    if formats::reader_with_mode(&name, mode).is_none() {
        return Err(Failure::bad(weavon_data::concat3(
            "Unknown input format '",
            &name,
            "'.",
        )));
    }
    Ok(())
}

/// Returns the writer name of `to` without extension changes.
fn writer_name(to: &str, mode: CompatMode) -> Result<String, Failure> {
    let name = formats::format_spec_with_mode(to, mode).name;
    if formats::writer_with_mode(&name, mode).is_none() {
        return Err(Failure::bad(weavon_data::concat3(
            "Unknown output format '",
            &name,
            "'.",
        )));
    }
    Ok(name.into_string())
}

/// Returns the media type of the output of a writer.
fn output_type(writer: &str, binary: bool) -> &'static str {
    match FormatId::from_name(writer) {
        Some(FormatId::Docx) => DOCX,
        Some(FormatId::Pptx) => PPTX,
        Some(FormatId::Odt) => ODT,
        Some(FormatId::Epub | FormatId::Epub2 | FormatId::Epub3) => EPUB,
        _ if binary => BINARY,
        Some(
            FormatId::Html
            | FormatId::Html4
            | FormatId::Html5
            | FormatId::Revealjs
            | FormatId::S5
            | FormatId::Slidy
            | FormatId::Slideous
            | FormatId::Dzslides,
        ) => HTML,
        Some(FormatId::Json) => JSON,
        Some(FormatId::Commonmark | FormatId::CommonmarkX | FormatId::Gfm | FormatId::Markua) => {
            MARKDOWN
        }
        _ if writer.contains("markdown") || writer.contains("md") => MARKDOWN,
        _ => PLAIN,
    }
}

/// `POST /v1/convert`: converts the body with the shared pipeline.
fn convert(request: &Request, query: &str, scope: &Scope) -> Outcome {
    let query = Query::parse(
        query,
        &[
            "from",
            "to",
            "standalone",
            "clean",
            "main_content",
            "base_url",
            "compat",
            "math",
            "lua_filter",
        ],
    )?;
    let mode = match query.get("compat") {
        None => CompatMode::Native,
        Some(value) => CompatMode::parse(value).ok_or_else(|| {
            Failure::bad("The query parameter 'compat' must be native or pandoc-3.14.")
        })?,
    };
    let lua = lua::source(request, &query, scope, mode)?;
    let math = math_method(query.get("math"), mode)?;
    let from = query.get("from").filter(|from| !from.is_empty());
    check_reader(from, mode)?;
    let bytes = if mode.is_native() {
        native_text_bytes(&request.body, from)?
    } else {
        Cow::Borrowed(request.body.as_slice())
    };
    let to = query.get("to").unwrap_or("html");
    // PDF is a native output. In compat mode, `pdf` is an unknown writer.
    if mode.is_native() && formats::format_spec_with_mode(to, mode).name == FormatId::Pdf {
        return convert_pdf(&bytes, &query, from, lua.as_deref(), scope);
    }
    let writer = writer_name(to, mode)?;
    let standalone = query.flag("standalone")?;
    let mut options = PipelineOptions::new(mode, to);
    options.writer_options.html_math_method = math;
    options.from = from.map(str::to_owned);
    options.clean = query.flag("clean")?;
    options.main_content = query.flag("main_content")?;
    options.base_url = query
        .get("base_url")
        .filter(|base| !base.is_empty())
        .map(str::to_owned);

    let mut context = context(scope, mode);
    let fail = |error| Failure::from_error(error, scope);
    if standalone {
        options.reader_options.standalone = true;
        let renders = formats::writer_with_mode(&writer, mode)
            .is_some_and(|writer| writer.renders_template());
        if renders {
            options.writer_options.template = if mode.is_native() {
                compile_native_default_template(&writer, &mut file_budget(), &mut context)
            } else {
                compile_template(None, &writer, &mut file_budget(), &mut context)
            }
            .map_err(fail)?;
        }
        if options
            .writer_options
            .variables
            .get("pandoc-version")
            .is_none()
        {
            options.writer_options.variables.insert(
                "pandoc-version",
                weavon::templates::Val::text(weavon::PANDOC_VERSION),
            );
        }
    }
    let (output, detected) = match lua.as_deref() {
        #[cfg(feature = "lua")]
        Some(source) => lua::convert(&bytes, &options, source, &mut context, scope)?,
        _ => {
            let result = convert_bytes(&bytes, None, &options, &mut context).map_err(fail)?;
            (result.output, result.resolved_from)
        }
    };
    let (body, binary) = match output {
        Output::Binary(bytes) => (bytes, true),
        Output::Text(text) => {
            let mut text = text.into_string();
            if standalone
                && (matches!(
                    FormatId::from_name(writer.as_str()),
                    Some(FormatId::Html | FormatId::Html4 | FormatId::Html5)
                ) || writer.as_str() == "xhtml")
            {
                text = fill_empty_html_title(text);
            }
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            (text.into_bytes(), false)
        }
    };
    let mut response = reply(output_type(&writer, binary), body, scope)?;
    response
        .headers
        .push(("X-Weavon-Detected-Format".into(), detected.into()));
    Ok(response)
}

/// Converts text with a UTF-16 byte order mark to UTF-8 for the shared readers.
fn native_text_bytes<'a>(bytes: &'a [u8], from: Option<&str>) -> Result<Cow<'a, [u8]>, Failure> {
    let (units, little_endian) = match bytes {
        [0xff, 0xfe, rest @ ..] => (rest, true),
        [0xfe, 0xff, rest @ ..] => (rest, false),
        _ => return Ok(Cow::Borrowed(bytes)),
    };
    let mode = CompatMode::Native;
    let input = from.unwrap_or_else(|| sniff_format(bytes).format);
    let spec = formats::format_spec_with_mode(input, mode);
    if matches!(
        formats::reader_with_mode(&spec.name, mode),
        Some(Reader::Binary(_))
    ) {
        return Ok(Cow::Borrowed(bytes));
    }
    let invalid = || Failure::bad("The input is not valid UTF-16.");
    let (pairs, remainder) = units.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(invalid());
    }
    let read_unit: fn([u8; 2]) -> u16 = if little_endian {
        u16::from_le_bytes
    } else {
        u16::from_be_bytes
    };
    let mut text = String::with_capacity(pairs.len());
    for c in char::decode_utf16(pairs.iter().copied().map(read_unit)) {
        text.push(c.map_err(|_| invalid())?);
    }
    Ok(Cow::Owned(text.into_bytes()))
}

/// Decodes the `math` query parameter of `POST /v1/convert`. SVG math is a
/// native feature, so compat mode refuses `svg`.
fn math_method(value: Option<&str>, mode: CompatMode) -> Result<HtmlMathMethod, Failure> {
    match value {
        None | Some("mathml") => Ok(HtmlMathMethod::MathMl),
        Some("plain") => Ok(HtmlMathMethod::PlainMath),
        Some("svg") if mode.is_native() => Ok(HtmlMathMethod::MathSvg),
        Some("svg") => Err(Failure::bad(
            "The query parameter 'math=svg' needs native mode.",
        )),
        Some(_) => Err(Failure::bad(
            "The query parameter 'math' must be mathml, plain or svg.",
        )),
    }
}

/// `POST /v1/convert?to=pdf`: reads the body in native mode and writes PDF
/// with the embedded engine.
fn convert_pdf(
    bytes: &[u8],
    query: &Query,
    from: Option<&str>,
    lua: Option<&str>,
    scope: &Scope,
) -> Outcome {
    // A PDF is always a complete document, so `standalone` changes nothing.
    query.flag("standalone")?;
    let clean = query.flag("clean")?;
    let main_content = query.flag("main_content")?;
    let base_url = query.get("base_url").filter(|base| !base.is_empty());
    let detected = formats::format_spec_with_mode(
        from.unwrap_or_else(|| sniff_format(bytes).format),
        CompatMode::Native,
    )
    .name
    .to_string();
    let mut context = context(scope, CompatMode::Native);
    let mut read = read_body(bytes, from, main_content, &mut context, scope)?;
    let body = render_pdf(
        &mut read.document,
        lua,
        clean,
        base_url,
        &mut context,
        scope,
    );
    weavon_ast::drop_deep(read.document);
    let mut response = reply(PDF, body?, scope)?;
    response
        .headers
        .push(("X-Weavon-Detected-Format".into(), detected.into()));
    Ok(response)
}

fn render_pdf(
    document: &mut weavon_ast::Pandoc,
    lua: Option<&str>,
    clean: bool,
    base_url: Option<&str>,
    context: &mut Context,
    scope: &Scope,
) -> Result<Vec<u8>, Failure> {
    #[cfg(feature = "lua")]
    if let Some(source) = lua {
        lua::apply(document, source, "pdf", context, scope)?;
    }
    #[cfg(not(feature = "lua"))]
    let _ = lua;
    clean_or_resolve(document, clean, base_url);
    write_pdf(document, context, scope)
}

fn clean_or_resolve(document: &mut weavon_ast::Pandoc, clean: bool, base_url: Option<&str>) {
    if clean {
        clean_ast_for_llm(document, base_url);
    } else if let Some(base) = base_url {
        resolve_relative_urls(document, base);
    }
}

/// Writes PDF with the embedded engine. The engine works in memory and its
/// messages have no host detail, so a PDF error, such as too many pages or
/// too many bytes, goes to the client as an input error.
fn write_pdf(
    document: &weavon::ast::Pandoc,
    context: &mut Context,
    scope: &Scope,
) -> Result<Vec<u8>, Failure> {
    let mut options = WriterOptions::default();
    options.native_features = true;
    weavon_pdf::write_embedded_pdf_from_writer_options(document, &options, context).map_err(
        |error| match error {
            Error::Pdf(message) if !scope.cancel.is_cancelled() => Failure::bad(message),
            other => Failure::from_error(other, scope),
        },
    )
}

/// The body of `POST /v1/diff`.
struct DiffRequest {
    old: String,
    new: String,
    old_from: Option<String>,
    new_from: Option<String>,
    to: Option<String>,
    author: Option<String>,
    date: Option<String>,
}

impl DiffRequest {
    fn parse(bytes: &[u8]) -> Result<Self, Failure> {
        let invalid = |detail: &str| {
            Failure::bad(weavon_data::concat2("The JSON body is not valid: ", detail))
        };
        let text = std::str::from_utf8(bytes).map_err(|error| invalid(&error.to_string()))?;
        let tape = parse_value(text, 128).map_err(|error| invalid(&error.to_string()))?;
        let root = tape.root();
        let entries = root.as_object().ok_or_else(|| {
            invalid(&weavon_data::concat2(
                "expected Object, got ",
                root.type_name(),
            ))
        })?;
        let mut old: Option<String> = None;
        let mut new: Option<String> = None;
        let mut old_from: Option<Option<String>> = None;
        let mut new_from: Option<Option<String>> = None;
        let mut to: Option<Option<String>> = None;
        let mut author: Option<Option<String>> = None;
        let mut date: Option<Option<String>> = None;
        let opt_str = |key: &str, value: weavon::ast::json::JsonValue<'_>| match value.kind() {
            JsonKind::Null => Ok(None),
            JsonKind::String(s) => Ok(Some(s.to_owned())),
            _ => Err(invalid(&format!(
                "field `{key}` must be a string, got {}",
                value.type_name()
            ))),
        };
        let set_opt = |slot: &mut Option<Option<String>>,
                       key: &str,
                       value: weavon::ast::json::JsonValue<'_>|
         -> Result<(), Failure> {
            if slot.is_some() {
                return Err(invalid(&weavon_data::concat3(
                    "duplicate field `",
                    key,
                    "`",
                )));
            }
            *slot = Some(opt_str(key, value)?);
            Ok(())
        };
        for (key, value) in entries {
            weavon_ast::match_name! { key,
                "old" => {
                    if old.is_some() {
                        return Err(invalid("duplicate field `old`"));
                    }
                    old = Some(
                        value
                            .as_str()
                            .ok_or_else(|| {
                                invalid(&weavon_ast::join_text!(
                                    "field `old` must be a string, got ",
                                    value.type_name()
                                ))
                            })?
                            .to_owned(),
                    );
                },
                "new" => {
                    if new.is_some() {
                        return Err(invalid("duplicate field `new`"));
                    }
                    new = Some(
                        value
                            .as_str()
                            .ok_or_else(|| {
                                invalid(&weavon_ast::join_text!(
                                    "field `new` must be a string, got ",
                                    value.type_name()
                                ))
                            })?
                            .to_owned(),
                    );
                },
                "old_from" => set_opt(&mut old_from, key, value)?,
                "new_from" => set_opt(&mut new_from, key, value)?,
                "to" => set_opt(&mut to, key, value)?,
                "author" => set_opt(&mut author, key, value)?,
                "date" => set_opt(&mut date, key, value)?,
                other => {
                    return Err(invalid(&weavon_data::concat3(
                        "unknown field `",
                        other,
                        "`",
                    )));
                }
            }
        }
        Ok(Self {
            old: old.ok_or_else(|| invalid("missing field `old`"))?,
            new: new.ok_or_else(|| invalid("missing field `new`"))?,
            old_from: old_from.flatten(),
            new_from: new_from.flatten(),
            to: to.flatten(),
            author: author.flatten(),
            date: date.flatten(),
        })
    }
}

/// `POST /v1/diff`: compares two documents and writes the new document
/// with change marks.
fn diff(request: &Request, query: &str, scope: &Scope) -> Outcome {
    Query::parse(query, &[])?;
    let body = DiffRequest::parse(&request.body)?;
    let format = body.to.as_deref().unwrap_or("criticmarkup");
    let (writer, content_type) = match (FormatId::from_name(format), format) {
        (_, "criticmarkup") => (None, MARKDOWN),
        (Some(FormatId::Html | FormatId::Html5), _) => (Some("html"), HTML),
        (Some(FormatId::Markdown), _) | (_, "md") => (Some("markdown"), MARKDOWN),
        (Some(FormatId::Docx), _) => (Some("docx"), DOCX),
        (Some(FormatId::Json), _) => (Some("json"), JSON),
        (Some(FormatId::Pdf), _) => (Some("pdf"), PDF),
        _ => {
            return Err(Failure::bad(
                "The field 'to' must be criticmarkup, html, markdown, docx, json or pdf.",
            ));
        }
    };
    let mode = CompatMode::Native;
    check_reader(body.old_from.as_deref(), mode)?;
    check_reader(body.new_from.as_deref(), mode)?;
    let mut context = context(scope, mode);
    let fail = |error| Failure::from_error(error, scope);
    let mut read = |text: &str, name: &str, from: Option<&str>| {
        read_bytes(text.as_bytes(), name, from, false, false, &mut context)
            .map(|read| read.document)
            .map_err(fail)
    };
    let old = read(&body.old, "old", body.old_from.as_deref())?;
    let new = read(&body.new, "new", body.new_from.as_deref())?;
    context.check_deadline().map_err(fail)?;
    let options = DiffOptions {
        author: body.author.map(Into::into),
        date: body.date.map(Into::into),
        ..DiffOptions::default()
    };
    let result = diff_documents_with_check(&old, &new, &options, &mut running(scope))
        .map_err(|_| Failure::new(504, "The server could not complete the request in time."))?;
    let Some(writer) = writer else {
        let mut text = render_criticmarkup_diff(&result.document);
        if !text.ends_with('\n') {
            text.push('\n');
        }
        return reply(content_type, text.into_bytes(), scope);
    };
    // The embedded engine draws the `insertion` and `deletion` marks as
    // colored, underlined and struck-through text.
    if writer == FormatId::Pdf {
        let body = write_pdf(&result.document, &mut context, scope)?;
        return reply(content_type, body, scope);
    }
    let mut options = WriterOptions::default();
    options.extensions = default_extensions(writer);
    options.native_features = true;
    if writer == FormatId::Markdown {
        options.extensions.enable(Extension::XCriticmarkup);
    }
    let output = formats::writer_with_mode(writer, mode)
        .ok_or_else(|| Failure::new(500, "The conversion failed."))?
        .write(&result.document, &options, &mut context)
        .map_err(fail)?;
    let body = match output {
        Output::Binary(bytes) => bytes,
        Output::Text(mut text) => {
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.into_string().into_bytes()
        }
    };
    reply(content_type, body, scope)
}

/// Reads the body in native mode.
fn read_body(
    bytes: &[u8],
    from: Option<&str>,
    main_content: bool,
    context: &mut Context,
    scope: &Scope,
) -> Result<ReadDocument, Failure> {
    check_reader(from, CompatMode::Native)?;
    read_bytes(bytes, "input", from, main_content, false, context)
        .map_err(|error| Failure::from_error(error, scope))
}

/// `POST /v1/chunk`: splits the document into JSON Lines chunks for
/// retrieval.
fn chunk(request: &Request, query: &str, scope: &Scope) -> Outcome {
    let query = Query::parse(
        query,
        &[
            "from",
            "max_tokens",
            "overlap",
            "main_content",
            "clean",
            "base_url",
        ],
    )?;
    let options = ChunkOptions {
        max_tokens: query.number("max_tokens", 512, 1)?,
        overlap_tokens: query.number("overlap", 64, 0)?,
        ..ChunkOptions::default()
    };
    let clean = query.flag("clean")?;
    let base_url = query.get("base_url").filter(|base| !base.is_empty());
    let from = query.get("from").filter(|from| !from.is_empty());
    let mut context = context(scope, CompatMode::Native);
    let mut read = read_body(
        &request.body,
        from,
        query.flag("main_content")?,
        &mut context,
        scope,
    )?;
    clean_or_resolve(&mut read.document, clean, base_url);
    let chunks = chunk_document(&read.document, &options, &mut context)
        .map_err(|error| Failure::from_error(error, scope))?;
    reply(NDJSON, chunks_to_jsonl(&chunks).into_bytes(), scope)
}

/// `POST /v1/lint`: checks the document. Rule `W006` is off, because the
/// sandbox has no files.
fn lint(request: &Request, query: &str, scope: &Scope) -> Outcome {
    let query = Query::parse(query, &["from", "format"])?;
    let format = query.get("format").unwrap_or("sarif");
    if !weavon_ast::is_name!(format, "sarif" | "json" | "human" | "text") {
        return Err(Failure::bad(
            "The query parameter 'format' must be sarif, json, human or text.",
        ));
    }
    let from = query.get("from").filter(|from| !from.is_empty());
    let mut context = context(scope, CompatMode::Native);
    let read = read_body(&request.body, from, false, &mut context, scope)?;
    let options = LintOptions {
        check_local_files: false,
        ..LintOptions::default()
    };
    let findings = lint_document(&read.document, read.text.as_deref(), &options, &mut context);
    context
        .check_deadline()
        .map_err(|error| Failure::from_error(error, scope))?;
    let sources = context.source_map();
    let (content_type, text) = weavon_ast::match_name! { format,
        "json" => (JSON, render_json(&findings, sources)),
        "human" | "text" => (PLAIN, render_human(&findings, sources, false)),
        _ => (
            SARIF,
            render_lint_sarif(&findings, sources, weavon::WEAVON_VERSION),
        ),
    };
    reply(content_type, text.into_bytes(), scope)
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn query_values_are_form_decoded_and_checked() {
        let query = Query::parse(
            "to=llm-markdown&base_url=https%3A%2F%2Fa.test%2Fx+y&clean",
            &["to", "base_url", "clean"],
        )
        .unwrap();
        assert_eq!(query.get("to"), Some("llm-markdown"));
        assert_eq!(query.get("base_url"), Some("https://a.test/x y"));
        assert!(query.flag("clean").unwrap());
        for bad in ["x=1", "to=a&to=b", "to=%zz", "to=%e9", "to=%4"] {
            let failure = Query::parse(bad, &["to"]).err().unwrap();
            assert_eq!(failure.status, 400, "{bad}");
        }
        let query = Query::parse("clean=yes&max_tokens=-1", &["clean", "max_tokens"]).unwrap();
        assert_eq!(query.flag("clean").err().unwrap().status, 400);
        assert_eq!(query.number("max_tokens", 1, 1).err().unwrap().status, 400);
    }

    #[test]
    fn each_writer_has_a_media_type() {
        assert_eq!(output_type("docx", true), DOCX);
        assert_eq!(output_type("html5", false), HTML);
        assert_eq!(output_type("llm-markdown", false), MARKDOWN);
        assert_eq!(output_type("markdown_mmd", false), MARKDOWN);
        assert_eq!(output_type("gfm", false), MARKDOWN);
        assert_eq!(output_type("json", false), JSON);
        assert_eq!(output_type("latex", false), PLAIN);
        assert_eq!(output_type("chunkedhtml", true), BINARY);
    }

    #[test]
    fn a_host_error_does_not_reach_the_client() {
        let scope = Scope {
            limits: crate::ServerLimits::default(),
            deadline: crate::http::Deadline::new(std::time::Duration::from_secs(5)),
            cancel: weavon_core::CancelToken::new(),
            config: &crate::ServerConfig::default().with_compat(CompatMode::Native),
        };
        let failure = Failure::from_error(Error::Io("/home/user/secret".into()), &scope);
        assert_eq!(failure.status, 500);
        assert!(!failure.message.contains("secret"));
        scope.cancel.cancel();
        let failure = Failure::from_error(Error::App("x".into()), &scope);
        assert_eq!(failure.status, 504);
    }

    #[test]
    fn a_cancel_stops_a_large_diff_at_once() {
        use weavon::ast::{Block, Inline, Pandoc};
        let document = |change: &str| Pandoc {
            meta: Default::default(),
            blocks: (0..3_000)
                .map(|index| {
                    let mut inlines = Vec::new();
                    for word in 0..60 {
                        inlines.push(Inline::Str(format!("w{index}x{word}").into()));
                        inlines.push(Inline::Space);
                    }
                    inlines.push(Inline::Str(change.into()));
                    Block::Para(inlines)
                })
                .collect(),
        };
        let (old, new) = (document("old"), document("new"));
        let scope = Scope {
            limits: crate::ServerLimits::default(),
            deadline: crate::http::Deadline::new(std::time::Duration::from_secs(60)),
            cancel: weavon_core::CancelToken::new(),
            config: &crate::ServerConfig::default().with_compat(CompatMode::Native),
        };
        scope.cancel.cancel();
        let started = Instant::now();
        let result =
            diff_documents_with_check(&old, &new, &DiffOptions::default(), &mut running(&scope));
        assert!(result.is_err());
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(started.elapsed().as_millis() < 500);
        }
    }
}
