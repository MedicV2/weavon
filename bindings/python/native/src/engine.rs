//! Shared conversion, parsing, rendering, PDF, diff, chunk, and lint engine
//! for the PyO3 native extension.

use std::io;
use std::sync::{Arc, Mutex};

use pyo3::exceptions::PyFileNotFoundError;
use pyo3::prelude::*;
use pyo3::types::{
    PyAnyMethods, PyByteArray, PyByteArrayMethods, PyBytes, PyDict, PyDictMethods, PyString,
    PyStringMethods, PyTuple,
};

use weavon::crossref::{CrossrefOptions, chapters_from_meta, resolve_crossrefs};
use weavon::formats;
use weavon::include::{IncludeOptions, expand_includes};
use weavon::lint::{LintOptions, lint_document};
use weavon::pipeline::{PipelineOptions, PipelineResult, convert_bytes, read_bytes};
use weavon::rag::{
    ChunkOptions, DocChunk, chunk_document, clean_ast_for_llm, resolve_relative_urls,
};
use weavon::templates::{CompileError, Template};
use weavon_ast::diff::{DiffOptions, diff_documents, render_criticmarkup_diff};
use weavon_ast::{Pandoc, Text, drop_deep};
use weavon_core::{
    CancelToken, CompatMode, Context, ConversionLimits, Diagnostic, DiagnosticFormat, Error,
    Extension, FORMAT_EXTENSIONS, FetchRequest, FetchResponse, Host, HtmlMathMethod, Limits,
    Output, ProgressEvent, ProgressSink, PureHost, Reader, ReaderOptions, Source, SourceMap,
    Sources, Stage, WriterOptions, default_extensions, render_human, render_sarif, sniff_format,
    templates::Val,
};
use weavon_pdf::{EmbeddedPdfOptions, PdfPreset, PdfStandard, write_embedded_pdf};

/// Maximum nesting depth safe on default host thread stacks (matching `ast_bridge::MAX_DEPTH`).
pub const MAX_NESTING_DEPTH: usize = 256;

/// Structured engine failure mapped to `weavon._errors` exception classes.
#[derive(Debug)]
pub enum EngineError {
    InvalidArg(String),
    Utf8(String),
    Convert(String),
    Cancelled(String),
    Timeout(String),
    Panic(String),
}

impl From<Error> for EngineError {
    fn from(error: Error) -> Self {
        match error {
            Error::Utf8Decoding {
                source,
                offset,
                byte,
            } => {
                let message = if source.is_empty() {
                    format!(
                        "UTF-8 decoding error at byte offset {offset} ({byte:02x}).\n\
                         The input must be a UTF-8 encoded text."
                    )
                } else {
                    format!(
                        "UTF-8 decoding error in {source} at byte offset {offset} ({byte:02x}).\n\
                         The input must be a UTF-8 encoded text."
                    )
                };
                EngineError::Utf8(message)
            }
            Error::Cancelled => EngineError::Cancelled(error.to_string()),
            Error::Timeout => EngineError::Timeout(error.to_string()),
            _ => EngineError::Convert(error.to_string()),
        }
    }
}

/// Converts an `EngineError` into the matching `weavon._errors` Python exception.
pub fn to_py_err(py: Python<'_>, err: EngineError) -> PyErr {
    let (cls_name, status, message): (&str, i32, String) = match err {
        EngineError::InvalidArg(m) => ("WeavonInvalidArgError", 1, m),
        EngineError::Convert(m) => ("WeavonConvertError", 2, m),
        EngineError::Panic(m) => ("WeavonPanicError", 3, m),
        EngineError::Utf8(m) => ("WeavonUtf8Error", 4, m),
        EngineError::Cancelled(m) => ("WeavonCancelledError", 5, m),
        EngineError::Timeout(m) => ("WeavonTimeoutError", 6, m),
    };
    if let Ok(errors_mod) = py.import("weavon._errors")
        && let Ok(cls) = errors_mod.getattr(cls_name)
        && let Ok(exc) = cls.call1((message.as_str(), status))
    {
        return PyErr::from_value(exc);
    }
    match status {
        1 => pyo3::exceptions::PyValueError::new_err(message),
        _ => pyo3::exceptions::PyRuntimeError::new_err(message),
    }
}

/// Rejects embedded NUL bytes in format/option strings for C-ABI parity.
pub fn check_no_nul(value: &str, name: &str) -> Result<(), EngineError> {
    if value.contains('\0') {
        return Err(EngineError::InvalidArg(format!(
            "{name} contains a NUL character."
        )));
    }
    Ok(())
}

/// Parses compat mode string (`"native"` or `"pandoc-3.14"`, with `"pandoc-3.13"` as an alias).
pub fn parse_compat(value: Option<&str>) -> Result<CompatMode, EngineError> {
    match value {
        None | Some("native") => Ok(CompatMode::Native),
        Some("pandoc-3.14" | "pandoc-3.13") => Ok(CompatMode::Pandoc3_14),
        Some(other) => {
            check_no_nul(other, "compat")?;
            CompatMode::parse(other).ok_or_else(|| {
                EngineError::InvalidArg("compat must be \"native\" or \"pandoc-3.14\".".to_owned())
            })
        }
    }
}

/// Parses HTML math method (`"mathml"`, `"plain"`, `"mathjax"`, `"katex"`, or `"svg"` in native mode).
pub fn parse_math(value: Option<&str>, mode: CompatMode) -> Result<HtmlMathMethod, EngineError> {
    let url = |name: &str| HtmlMathMethod::default_url(name).unwrap_or("").into();
    match value {
        None | Some("mathml") => Ok(HtmlMathMethod::MathMl),
        Some("plain") => Ok(HtmlMathMethod::PlainMath),
        Some("mathjax") => Ok(HtmlMathMethod::MathJax(url("mathjax"))),
        Some("katex") => Ok(HtmlMathMethod::KaTex(url("katex"))),
        Some("svg") if mode.is_native() => Ok(HtmlMathMethod::MathSvg),
        Some("svg") => Err(EngineError::InvalidArg(
            "math \"svg\" needs native mode. Remove compat or set it to \"native\".".to_owned(),
        )),
        Some(other) => {
            check_no_nul(other, "math")?;
            Err(EngineError::InvalidArg(
                "math must be \"mathml\", \"plain\", \"svg\", \"mathjax\" or \"katex\".".to_owned(),
            ))
        }
    }
}

/// Returns sorted input format names supported for `mode`.
pub fn list_input_formats(mode: CompatMode) -> Vec<&'static str> {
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
    names
}

/// Returns sorted output format names supported for `mode`.
pub fn list_output_formats(mode: CompatMode) -> Vec<&'static str> {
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
        names.push("pdf");
    }
    names.sort_unstable();
    names.dedup();
    names
}

/// Progress sink that delivers Rust `ProgressEvent`s to a Python callable.
pub struct PyProgressSink {
    callback: Py<PyAny>,
    error: Arc<Mutex<Option<String>>>,
}

impl PyProgressSink {
    pub fn new(callback: Py<PyAny>) -> (Arc<Self>, Arc<Mutex<Option<String>>>) {
        let error = Arc::new(Mutex::new(None));
        (
            Arc::new(Self {
                callback,
                error: Arc::clone(&error),
            }),
            error,
        )
    }
}

impl ProgressSink for PyProgressSink {
    fn on_progress(&self, event: &ProgressEvent) {
        Python::attach(|py| {
            let dict = PyDict::new(py);
            let _ = dict.set_item("stage", event.stage.as_str());
            let _ = dict.set_item("file_index", event.file_index);
            let _ = dict.set_item("file_total", event.file_total);
            let _ = dict.set_item("message", event.message.as_deref());
            if let Err(err) = self.callback.call1(py, (dict,))
                && let Ok(mut guard) = self.error.lock()
                && guard.is_none()
            {
                *guard = Some(err.to_string());
            }
        });
    }
}

/// Sandboxed host optionally delegating `read_file` and `fetch` to Python callables.
pub struct PyVirtualHost {
    inner: PureHost,
    read_file: Option<Py<PyAny>>,
    fetch: Option<Py<PyAny>>,
    max_read_bytes: usize,
}

impl PyVirtualHost {
    pub fn new(read_file: Option<Py<PyAny>>, fetch: Option<Py<PyAny>>) -> Self {
        let max_read_bytes =
            usize::try_from(Limits::restricted().max_resource_size).unwrap_or(usize::MAX);
        Self {
            inner: PureHost::sandboxed(),
            read_file,
            fetch,
            max_read_bytes,
        }
    }
}

enum ExtractBytesError {
    TooLarge(usize),
    Other(String),
}

fn is_http_url(url: &str) -> bool {
    url.get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
        || url
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
}

/// Checks the Python buffer/string length against `max_bytes` BEFORE copying into a Rust `Vec<u8>`.
fn extract_py_bytes_limited(
    obj: &Bound<'_, PyAny>,
    what: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ExtractBytesError> {
    if let Ok(b) = obj.cast::<PyBytes>() {
        let slice = b.as_bytes();
        if slice.len() > max_bytes {
            return Err(ExtractBytesError::TooLarge(max_bytes));
        }
        return Ok(slice.to_vec());
    }
    if let Ok(ba) = obj.cast::<PyByteArray>() {
        if ba.len() > max_bytes {
            return Err(ExtractBytesError::TooLarge(max_bytes));
        }
        return Ok(ba.to_vec());
    }
    if let Ok(s) = obj.cast::<PyString>() {
        // Every Unicode scalar encodes to at least 1 UTF-8 byte, so char count > max_bytes
        // immediately guarantees the UTF-8 byte length exceeds `max_bytes`.
        let char_len = s
            .len()
            .map_err(|err| ExtractBytesError::Other(err.to_string()))?;
        if char_len > max_bytes {
            return Err(ExtractBytesError::TooLarge(max_bytes));
        }
        let cow = s.to_cow().map_err(|err| {
            ExtractBytesError::Other(format!("{what} returned invalid UTF-8: {err}"))
        })?;
        if cow.len() > max_bytes {
            return Err(ExtractBytesError::TooLarge(max_bytes));
        }
        return Ok(cow.as_bytes().to_vec());
    }
    if obj.get_type().name().is_ok_and(|n| n == "memoryview") {
        if let Ok(nbytes_obj) = obj.getattr("nbytes")
            && let Ok(nbytes) = nbytes_obj.extract::<usize>()
            && nbytes > max_bytes
        {
            return Err(ExtractBytesError::TooLarge(max_bytes));
        }
        if let Ok(tobytes) = obj.call_method0("tobytes")
            && let Ok(b) = tobytes.cast::<PyBytes>()
        {
            let slice = b.as_bytes();
            if slice.len() > max_bytes {
                return Err(ExtractBytesError::TooLarge(max_bytes));
            }
            return Ok(slice.to_vec());
        }
    }
    Err(ExtractBytesError::Other(format!(
        "{what} callback must return bytes, bytearray, memoryview, or str"
    )))
}

fn map_fetch_extract_err(url: &str, err: ExtractBytesError) -> Error {
    match err {
        ExtractBytesError::TooLarge(limit) => Error::Http {
            url: Text::from(url),
            message: Text::from(format!("the response exceeds {limit} bytes")),
        },
        ExtractBytesError::Other(msg) => Error::Http {
            url: Text::from(url),
            message: Text::from(msg),
        },
    }
}

impl Host for PyVirtualHost {
    fn is_sandboxed(&self) -> bool {
        self.fetch.is_none()
    }

    fn write_file(&mut self, path: &str, contents: &[u8]) -> io::Result<()> {
        self.inner.write_file(path, contents)
    }

    fn read_file(&mut self, path: &str) -> io::Result<Vec<u8>> {
        self.read_file_limited(path, self.max_read_bytes)
    }

    fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        if self.inner.file_exists(path) {
            return self.inner.read_file_limited(path, max_bytes);
        }
        let Some(ref cb) = self.read_file else {
            return self.inner.read_file_limited(path, max_bytes);
        };
        let limit = max_bytes.min(self.max_read_bytes);
        Python::attach(|py| {
            let result = match cb.call1(py, (path,)) {
                Ok(val) => val,
                Err(err) => {
                    if err.is_instance_of::<PyFileNotFoundError>(py) {
                        return Err(io::Error::new(
                            io::ErrorKind::NotFound,
                            format!("{path}: does not exist"),
                        ));
                    }
                    return Err(io::Error::other(format!("{path}: {err}")));
                }
            };
            let bound = result.bind(py);
            if bound.is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{path}: does not exist"),
                ));
            }
            extract_py_bytes_limited(bound, "read_file", limit).map_err(|err| match err {
                ExtractBytesError::TooLarge(max) => io::Error::new(
                    io::ErrorKind::FileTooLarge,
                    format!("the file is larger than {max} bytes"),
                ),
                ExtractBytesError::Other(msg) => io::Error::other(msg),
            })
        })
    }

    fn file_exists(&mut self, path: &str) -> bool {
        if self.inner.file_exists(path) {
            return true;
        }
        let Some(ref cb) = self.read_file else {
            return self.inner.file_exists(path);
        };
        Python::attach(|py| match cb.call1(py, (path,)) {
            Ok(val) => !val.bind(py).is_none(),
            Err(_) => false,
        })
    }

    fn fetch(&mut self, request: &FetchRequest<'_>) -> weavon_core::Result<FetchResponse> {
        let Some(ref cb) = self.fetch else {
            return self.inner.fetch(request);
        };
        if !is_http_url(request.url) {
            return Err(Error::Http {
                url: Text::from(request.url),
                message: Text::from("only http and https URLs are permitted"),
            });
        }
        let max_bytes = usize::try_from(request.max_bytes)
            .unwrap_or(usize::MAX)
            .min(self.max_read_bytes);
        let (body, content_type) =
            Python::attach(|py| -> weavon_core::Result<(Vec<u8>, Option<Text>)> {
                let result = cb.call1(py, (request.url,)).map_err(|err| Error::Http {
                    url: Text::from(request.url),
                    message: Text::from(err.to_string()),
                })?;
                let bound = result.bind(py);
                if let Ok(tuple) = bound.cast::<PyTuple>()
                    && tuple.len() == 2
                {
                    let first = tuple.get_item(0).map_err(|err| Error::Http {
                        url: Text::from(request.url),
                        message: Text::from(err.to_string()),
                    })?;
                    let second = tuple.get_item(1).map_err(|err| Error::Http {
                        url: Text::from(request.url),
                        message: Text::from(err.to_string()),
                    })?;
                    let body = extract_py_bytes_limited(&first, "fetch", max_bytes)
                        .map_err(|err| map_fetch_extract_err(request.url, err))?;
                    let content_type: Option<String> =
                        second
                            .extract::<Option<String>>()
                            .map_err(|err| Error::Http {
                                url: Text::from(request.url),
                                message: Text::from(err.to_string()),
                            })?;
                    return Ok((body, content_type.map(Text::from)));
                }
                if let Ok(dict) = bound.cast::<PyDict>()
                    && let Ok(Some(body_val)) = dict.get_item("body")
                {
                    let body = extract_py_bytes_limited(&body_val, "fetch", max_bytes)
                        .map_err(|err| map_fetch_extract_err(request.url, err))?;
                    let content_type: Option<String> = dict
                        .get_item("content_type")
                        .ok()
                        .flatten()
                        .and_then(|v| v.extract().ok());
                    return Ok((body, content_type.map(Text::from)));
                }
                let body = extract_py_bytes_limited(bound, "fetch", max_bytes)
                    .map_err(|err| map_fetch_extract_err(request.url, err))?;
                Ok((body, None))
            })?;
        Ok(FetchResponse {
            status: 200,
            body,
            content_type,
            final_url: Text::from(request.url),
            location: None,
        })
    }

    fn fetch_url(
        &mut self,
        url: &str,
        headers: &[(Text, Text)],
    ) -> weavon_core::Result<(Vec<u8>, Option<Text>)> {
        if self.fetch.is_none() {
            return self.inner.fetch_url(url, headers);
        }
        let mut req = FetchRequest::new(url, headers);
        req.max_bytes = self.max_read_bytes as u64;
        let resp = self.fetch(&req)?;
        Ok((resp.body, resp.content_type))
    }
}

/// Settings for creating a sandboxed conversion `Context`.
pub struct ContextConfig {
    pub mode: CompatMode,
    pub cancel_token: Option<CancelToken>,
    pub deadline: Option<std::time::Instant>,
    pub progress: Option<Py<PyAny>>,
    pub read_file: Option<Py<PyAny>>,
    pub fetch: Option<Py<PyAny>>,
}

/// Builds a restricted `Context` with optional virtual host, cancel token, and progress sink.
pub fn build_context(config: ContextConfig) -> (Context, Option<Arc<Mutex<Option<String>>>>) {
    let has_virtual = config.read_file.is_some() || config.fetch.is_some();
    let mut ctx = if has_virtual {
        Context::new(Box::new(PyVirtualHost::new(config.read_file, config.fetch)))
    } else {
        Context::new(Box::new(PureHost::sandboxed()))
    };
    ctx.set_conversion_limits(ConversionLimits::restricted());
    ctx.limits.max_nesting_depth = MAX_NESTING_DEPTH;
    ctx.set_compat_mode(config.mode);
    if let Some(token) = config.cancel_token {
        ctx.set_cancel_token(Some(token));
    }
    if let Some(deadline) = config.deadline {
        ctx.set_deadline(Some(deadline));
    }
    let progress_err = if let Some(cb) = config.progress {
        let (sink, err) = PyProgressSink::new(cb);
        ctx.set_progress_sink(Some(sink));
        Some(err)
    } else {
        None
    };
    (ctx, progress_err)
}

pub fn check_progress_error(
    progress_err: Option<Arc<Mutex<Option<String>>>>,
) -> Result<(), EngineError> {
    if let Some(err_arc) = progress_err
        && let Ok(mut guard) = err_arc.lock()
        && let Some(msg) = guard.take()
    {
        return Err(EngineError::Convert(format!(
            "progress callback failed: {msg}"
        )));
    }
    Ok(())
}

fn check_input_size(name: &str, input: &[u8]) -> Result<(), EngineError> {
    let limit = Limits::restricted().max_input_size;
    if input.len() as u64 > limit {
        return Err(EngineError::InvalidArg(format!(
            "{name} is larger than the limit of {limit} bytes."
        )));
    }
    Ok(())
}

fn check_output_size(bytes: &[u8]) -> Result<(), EngineError> {
    let limit = Limits::restricted().max_output_size;
    if bytes.len() as u64 > limit {
        return Err(EngineError::Convert(format!(
            "the output is larger than the limit of {limit} bytes."
        )));
    }
    Ok(())
}

fn decode_utf8(bytes: &[u8], name: &str) -> Result<String, EngineError> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.to_owned()),
        Err(error) => {
            let offset = error.valid_up_to();
            Err(EngineError::from(Error::Utf8Decoding {
                source: name.into(),
                offset: offset as u64,
                byte: bytes.get(offset).copied().unwrap_or_default(),
            }))
        }
    }
}

/// Compiles the default template of a writer from embedded data.
fn default_template(
    writer: &str,
    mode: CompatMode,
    context: &Context,
) -> Result<Option<Template>, EngineError> {
    let Some(source) = weavon_data::default_template(writer) else {
        return Ok(None);
    };
    let owned;
    let source = if mode.is_native() && matches!(writer, "html" | "html5" | "html4") {
        owned = source.replacen(
            "<meta name=\"generator\" content=\"pandoc $pandoc-version$\" />",
            &format!(
                "<meta name=\"generator\" content=\"weavon {}\" />",
                weavon::WEAVON_VERSION
            ),
            1,
        );
        owned.as_str()
    } else {
        source
    };
    let mut load = |path: &str| -> weavon_core::Result<String> {
        let name = path.rsplit('/').next().unwrap_or(path);
        weavon_data::data_file(&format!("templates/{name}"))
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .map(str::to_owned)
            .ok_or_else(|| Error::CouldNotFindDataFile(path.into()))
    };
    let name = format!("templates/default.{writer}");
    let max_depth = context.limits.max_nesting_depth;
    Template::compile(&name, source, max_depth, &mut load)
        .map(Some)
        .map_err(|error| match error {
            CompileError::Partial(error) => EngineError::from(error),
            other => EngineError::Convert(format!("the template '{other}' is not valid.")),
        })
}

/// Options for parsing raw bytes directly into a Rust `Pandoc` AST.
pub struct ParseOpts {
    pub from: Option<String>,
    pub compat: CompatMode,
    pub standalone: bool,
    pub main_content: bool,
    pub clean: bool,
    pub base_url: Option<String>,
    pub enable_include: bool,
}

/// Parses input bytes directly into a `Pandoc` AST without any JSON round-trip.
pub fn parse_document(
    input: &[u8],
    opts: &ParseOpts,
    context: &mut Context,
) -> Result<Pandoc, EngineError> {
    check_input_size("input", input)?;
    let mode = opts.compat;
    context.set_compat_mode(mode);
    context.report_progress(&ProgressEvent::new(Stage::Read));
    context.check_deadline()?;

    let from_text = match &opts.from {
        Some(from) if !from.is_empty() => from.clone(),
        _ if mode.is_native() => sniff_format(input).format.to_owned(),
        _ => "markdown".to_owned(),
    };
    let from_spec = formats::format_spec_with_mode(&from_text, mode);
    let from = from_spec.name.to_string();
    let reader = formats::reader_with_mode(&from, mode)
        .ok_or_else(|| Error::UnknownReader(from.as_str().into()))?;

    let mut reader_options = ReaderOptions::default();
    reader_options.extensions = from_spec.extensions_with_mode(mode)?;
    reader_options.standalone = opts.standalone;
    reader_options.native_features = mode.is_native();
    reader_options.preserve_yaml_types &= mode.is_native();

    let mut doc = match reader {
        Reader::Binary(reader) => reader.read(input, &reader_options, context)?,
        Reader::Text(reader) => {
            let text = decode_utf8(input, "input")?;
            let sources = Sources(vec![Source {
                name: "input".into(),
                text: text.into(),
            }]);
            if mode.is_native() && context.source_map().is_empty() {
                *context.source_map_mut() = SourceMap::from_sources(&sources);
            }
            if mode.is_native() && opts.main_content && from == "html" {
                formats::read_html_main_content(&sources, &reader_options, context)?
            } else {
                reader.read(&sources, &reader_options, context)?
            }
        }
    };

    let run_native_steps = |doc: &mut Pandoc, context: &mut Context| -> Result<(), EngineError> {
        if mode.is_native() {
            let extensions = reader_options.extensions;
            if opts.enable_include || extensions.contains(Extension::XInclude) {
                context.check_deadline()?;
                let include = IncludeOptions {
                    reader_options: reader_options.clone(),
                    ..IncludeOptions::default()
                };
                expand_includes(doc, &include, context)?;
            }
            if extensions.contains(Extension::XCrossref) {
                context.check_deadline()?;
                let crossref = CrossrefOptions {
                    chapters: chapters_from_meta(&doc.meta),
                    number_sections: false,
                };
                resolve_crossrefs(doc, &crossref, context)?;
            }
            if opts.clean {
                clean_ast_for_llm(doc, opts.base_url.as_deref());
            } else if let Some(base) = &opts.base_url {
                resolve_relative_urls(doc, base);
            }
        }
        Ok(())
    };

    if let Err(err) = run_native_steps(&mut doc, context) {
        drop_deep(doc);
        return Err(err);
    }
    Ok(doc)
}

/// Renders an in-memory `Pandoc` AST directly to the requested format.
pub fn render_document(
    doc: &Pandoc,
    to: &str,
    compat: CompatMode,
    standalone: bool,
    math: HtmlMathMethod,
    toc: bool,
    context: &mut Context,
) -> Result<Output, EngineError> {
    check_no_nul(to, "to")?;
    context.set_compat_mode(compat);
    context.report_progress(&ProgressEvent::new(Stage::Write));
    context.check_deadline()?;

    let to_spec = formats::format_spec_with_mode(to, compat);
    if to_spec.name == "pdf" {
        if compat.is_compat() {
            return Err(EngineError::from(Error::UnknownWriter(to.into())));
        }
        let mut options = WriterOptions::default();
        options.native_features = true;
        options.table_of_contents = toc;
        let bytes = weavon_pdf::write_embedded_pdf_from_writer_options(doc, &options, context)?;
        check_output_size(&bytes)?;
        return Ok(Output::Binary(bytes));
    }

    let writer = formats::writer_with_mode(&to_spec.name, compat)
        .ok_or_else(|| Error::UnknownWriter(to.into()))?;
    let mut writer_options = WriterOptions::default();
    writer_options.extensions = to_spec.extensions_with_mode(compat)?;
    writer_options.native_features = compat.is_native();
    writer_options.html_math_method = math;
    writer_options.table_of_contents = toc;
    if standalone && writer.renders_template() {
        writer_options.template = default_template(&to_spec.name, compat, context)?;
        if writer_options.variables.get("pandoc-version").is_none() {
            writer_options
                .variables
                .insert("pandoc-version", Val::text(weavon::PANDOC_VERSION));
        }
    }
    let output = writer.write(doc, &writer_options, context)?;
    match &output {
        Output::Binary(bytes) => check_output_size(bytes)?,
        Output::Text(text) => check_output_size(text.as_bytes())?,
    }
    Ok(output)
}

/// Renders an in-memory `Pandoc` AST directly to PDF using the embedded engine.
pub fn render_pdf(
    doc: &Pandoc,
    preset: Option<&str>,
    standards: Option<&[String]>,
    css: Option<String>,
    context: &mut Context,
) -> Result<Vec<u8>, EngineError> {
    context.set_compat_mode(CompatMode::Native);
    context.report_progress(&ProgressEvent::new(Stage::Layout));
    context.check_deadline()?;

    let parsed_preset = match preset {
        Some(text) => {
            check_no_nul(text, "preset")?;
            Some(PdfPreset::parse(text).ok_or_else(|| {
                EngineError::InvalidArg(format!(
                    "unknown PDF preset '{text}'. Use article, report, book, letter, resume or slides."
                ))
            })?)
        }
        None => None,
    };
    let parsed_standards = match standards {
        Some(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                check_no_nul(item, "standard")?;
                for part in item.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let std = PdfStandard::parse(part).ok_or_else(|| {
                        EngineError::InvalidArg(format!(
                            "unknown PDF standard '{part}'. Use a-2b, a-2u or ua-1."
                        ))
                    })?;
                    out.push(std);
                }
            }
            Some(out)
        }
        None => None,
    };

    let options = EmbeddedPdfOptions {
        preset: parsed_preset,
        standards: parsed_standards,
        css,
        ..EmbeddedPdfOptions::default()
    };
    context.report_progress(&ProgressEvent::new(Stage::Write));
    context.check_deadline()?;
    let bytes = write_embedded_pdf(doc, &options, context)?;
    check_output_size(&bytes)?;
    Ok(bytes)
}

/// Options for one-shot conversion.
pub struct ConvertOpts {
    pub from: Option<String>,
    pub to: String,
    pub compat: CompatMode,
    pub standalone: bool,
    pub math: HtmlMathMethod,
    pub toc: bool,
    pub main_content: bool,
    pub clean: bool,
    pub base_url: Option<String>,
    pub enable_include: bool,
    pub reference_doc: Option<Vec<u8>>,
}

/// Converts input bytes to target format, returning `Output` (Text or Binary).
pub fn convert_direct(
    input: &[u8],
    opts: &ConvertOpts,
    context: &mut Context,
) -> Result<Output, EngineError> {
    check_input_size("input", input)?;
    let mode = opts.compat;
    context.set_compat_mode(mode);

    if mode.is_native()
        && formats::format_spec_with_mode(&opts.to, CompatMode::Native).name == "pdf"
    {
        let parse_opts = ParseOpts {
            from: opts.from.clone(),
            compat: CompatMode::Native,
            standalone: opts.standalone,
            main_content: opts.main_content,
            clean: opts.clean,
            base_url: opts.base_url.clone(),
            enable_include: opts.enable_include,
        };
        let doc = parse_document(input, &parse_opts, context)?;
        let res = render_document(
            &doc,
            "pdf",
            CompatMode::Native,
            false,
            opts.math.clone(),
            opts.toc,
            context,
        );
        drop_deep(doc);
        return res;
    }

    let mut pipeline = PipelineOptions::new(mode, opts.to.as_str());
    pipeline.from = opts.from.clone();
    pipeline.main_content = opts.main_content;
    pipeline.clean = opts.clean;
    pipeline.base_url = opts.base_url.clone();
    pipeline.enable_include = opts.enable_include;
    pipeline.writer_options.html_math_method = opts.math.clone();
    pipeline.writer_options.table_of_contents = opts.toc;
    if let Some(reference) = &opts.reference_doc {
        check_input_size("reference_doc", reference)?;
        context
            .host()
            .write_file("reference", reference)
            .map_err(|err| EngineError::Convert(err.to_string()))?;
        pipeline.writer_options.reference_doc = Some("reference".into());
    }
    if opts.standalone {
        pipeline.reader_options.standalone = true;
        let writer_name = formats::format_spec_with_mode(&opts.to, mode).name;
        let renders = formats::writer_with_mode(&writer_name, mode)
            .is_some_and(|writer| writer.renders_template());
        if renders {
            pipeline.writer_options.template = default_template(&writer_name, mode, context)?;
            if pipeline
                .writer_options
                .variables
                .get("pandoc-version")
                .is_none()
            {
                pipeline
                    .writer_options
                    .variables
                    .insert("pandoc-version", Val::text(weavon::PANDOC_VERSION));
            }
        }
    }
    let PipelineResult {
        mut output,
        document,
        ..
    } = convert_bytes(input, None, &pipeline, context)?;
    drop_deep(document);
    if let Output::Text(text) = &mut output
        && !opts.standalone
        && !text.is_empty()
        && !text.ends_with('\n')
    {
        text.push('\n');
    }
    match &output {
        Output::Binary(bytes) => check_output_size(bytes)?,
        Output::Text(text) => check_output_size(text.as_bytes())?,
    }
    Ok(output)
}

/// Compares two documents in native mode.
pub fn diff_direct(
    old_input: &[u8],
    old_from: Option<&str>,
    new_input: &[u8],
    new_from: Option<&str>,
    to: &str,
    author: Option<&str>,
    context: &mut Context,
) -> Result<Output, EngineError> {
    check_input_size("old", old_input)?;
    check_input_size("new", new_input)?;
    check_no_nul(to, "to_format")?;
    if let Some(f) = old_from {
        check_no_nul(f, "old_format")?;
    }
    if let Some(f) = new_from {
        check_no_nul(f, "new_format")?;
    }
    if let Some(a) = author {
        check_no_nul(a, "author")?;
    }

    let to_lower = to.to_ascii_lowercase();
    let (writer, extra) = match to_lower.as_str() {
        "criticmarkup" => (None, None),
        "html" | "html5" => (Some("html"), None),
        "markdown" | "md" => (Some("markdown"), Some(Extension::XCriticmarkup)),
        "docx" => (Some("docx"), None),
        "json" => (Some("json"), None),
        "pdf" => (Some("pdf"), None),
        _ => {
            return Err(EngineError::InvalidArg(format!(
                "unknown diff format '{to}'. The formats are criticmarkup, html, markdown, docx, json and pdf."
            )));
        }
    };

    context.set_compat_mode(CompatMode::Native);
    context.report_progress(&ProgressEvent::new(Stage::Read));
    context.check_deadline()?;
    let old_doc = read_bytes(old_input, "old", old_from, false, false, context)?.document;
    let new_doc = match read_bytes(new_input, "new", new_from, false, false, context) {
        Ok(read) => read.document,
        Err(err) => {
            drop_deep(old_doc);
            return Err(EngineError::from(err));
        }
    };
    context.report_progress(&ProgressEvent::new(Stage::Diff));
    context.check_deadline()?;
    let diff_opts = DiffOptions {
        author: author.map(Into::into),
        ..DiffOptions::default()
    };
    let diffed = diff_documents(&old_doc, &new_doc, &diff_opts).document;
    drop_deep(old_doc);
    drop_deep(new_doc);

    context.report_progress(&ProgressEvent::new(Stage::Write));
    context.check_deadline()?;
    let output = match writer {
        None => Ok(Output::Text(render_criticmarkup_diff(&diffed).into())),
        Some("pdf") => {
            let mut options = WriterOptions::default();
            options.native_features = true;
            weavon_pdf::write_embedded_pdf_from_writer_options(&diffed, &options, context)
                .map(Output::Binary)
                .map_err(EngineError::from)
        }
        Some(name) => write_native(&diffed, name, extra, context),
    };
    drop_deep(diffed);
    let output = output?;
    Ok(match output {
        Output::Binary(bytes) => {
            check_output_size(&bytes)?;
            Output::Binary(bytes)
        }
        Output::Text(mut text) => {
            if !text.ends_with('\n') {
                text.push('\n');
            }
            check_output_size(text.as_bytes())?;
            Output::Text(text)
        }
    })
}

fn write_native(
    doc: &Pandoc,
    name: &str,
    extra: Option<Extension>,
    context: &mut Context,
) -> Result<Output, EngineError> {
    let writer = formats::writer_with_mode(name, CompatMode::Native)
        .ok_or_else(|| Error::UnknownWriter(name.into()))?;
    let mut options = WriterOptions::default();
    options.extensions = default_extensions(name);
    options.native_features = true;
    if let Some(extension) = extra {
        options.extensions.enable(extension);
    }
    Ok(writer.write(doc, &options, context)?)
}

/// Chunks an already-parsed document in-process.
pub fn chunk_doc(
    doc: &Pandoc,
    max_tokens: usize,
    overlap_tokens: usize,
    clean: bool,
    context: &mut Context,
) -> Result<Vec<DocChunk>, EngineError> {
    context.set_compat_mode(CompatMode::Native);
    context.check_deadline()?;
    let options = ChunkOptions {
        max_tokens,
        overlap_tokens,
        ..ChunkOptions::default()
    };
    if clean {
        let mut cloned = doc.clone();
        clean_ast_for_llm(&mut cloned, None);
        let res = chunk_document(&cloned, &options, context);
        drop_deep(cloned);
        Ok(res?)
    } else {
        Ok(chunk_document(doc, &options, context)?)
    }
}

/// Parses and chunks input bytes in-process.
pub fn chunk_direct(
    input: &[u8],
    from: Option<&str>,
    max_tokens: usize,
    overlap_tokens: usize,
    main_content: bool,
    clean: bool,
    context: &mut Context,
) -> Result<Vec<DocChunk>, EngineError> {
    check_input_size("input", input)?;
    if let Some(f) = from {
        check_no_nul(f, "from_format")?;
    }
    context.set_compat_mode(CompatMode::Native);
    context.report_progress(&ProgressEvent::new(Stage::Read));
    context.check_deadline()?;
    let loaded = read_bytes(input, "input", from, main_content, clean, context)?;
    let options = ChunkOptions {
        max_tokens,
        overlap_tokens,
        ..ChunkOptions::default()
    };
    let chunks = chunk_document(&loaded.document, &options, context);
    drop_deep(loaded.document);
    Ok(chunks?)
}

/// Result of linting, supporting direct structured diagnostics, SARIF, or human text.
pub enum LintOutput {
    Diagnostics(Vec<Diagnostic>, SourceMap),
    SarifJson(String),
    Human(String),
}

/// Lints an in-memory document.
pub fn lint_doc(
    doc: &Pandoc,
    raw_source: Option<&str>,
    format: &str,
    context: &mut Context,
) -> Result<LintOutput, EngineError> {
    check_no_nul(format, "format")?;
    let diag_format = DiagnosticFormat::parse(format).ok_or_else(|| {
        EngineError::InvalidArg(format!(
            "unknown lint format '{format}'. The formats are human, json and sarif."
        ))
    })?;
    context.set_compat_mode(CompatMode::Native);
    context.check_deadline()?;
    let options = LintOptions::default();
    let findings = lint_document(doc, raw_source, &options, context);
    let sources = context.source_map().clone();
    match diag_format {
        DiagnosticFormat::Json => Ok(LintOutput::Diagnostics(findings, sources)),
        DiagnosticFormat::Sarif => Ok(LintOutput::SarifJson(render_sarif(
            &findings,
            &sources,
            weavon::WEAVON_VERSION,
        ))),
        DiagnosticFormat::Human => Ok(LintOutput::Human(render_human(&findings, &sources, false))),
    }
}

/// Parses and lints input bytes.
pub fn lint_direct(
    input: &[u8],
    from: Option<&str>,
    format: &str,
    context: &mut Context,
) -> Result<LintOutput, EngineError> {
    check_input_size("input", input)?;
    if let Some(f) = from {
        check_no_nul(f, "from_format")?;
    }
    check_no_nul(format, "format")?;
    // Validate format up front before parsing.
    let _ = DiagnosticFormat::parse(format).ok_or_else(|| {
        EngineError::InvalidArg(format!(
            "unknown lint format '{format}'. The formats are human, json and sarif."
        ))
    })?;
    context.set_compat_mode(CompatMode::Native);
    context.report_progress(&ProgressEvent::new(Stage::Read));
    context.check_deadline()?;
    let loaded = read_bytes(input, "input", from, false, false, context)?;
    let out = lint_doc(&loaded.document, loaded.text.as_deref(), format, context);
    drop_deep(loaded.document);
    out
}
