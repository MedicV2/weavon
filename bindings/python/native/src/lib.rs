//! Zero-copy PyO3 native extension for Weavon (`weavon._native`).

mod ast_bridge;
mod engine;

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{
    PyAnyMethods, PyBool, PyByteArray, PyByteArrayMethods, PyBytes, PyDict, PyInt, PyList,
    PyString, PyStringMethods, PyTuple,
};

use weavon_ast::{Pandoc, drop_deep, json};
use weavon_core::{CompatMode, Limits, Output};

use crate::ast_bridge::{
    chunks_to_py, diagnostics_to_py, json_value_to_py, meta_to_py, walk_document_py,
};
use crate::engine::{
    ContextConfig, ConvertOpts, EngineError, LintOutput, ParseOpts, build_context, check_no_nul,
    check_progress_error, chunk_direct, chunk_doc, convert_direct, diff_direct, lint_direct,
    lint_doc, list_input_formats as engine_list_input_formats,
    list_output_formats as engine_list_output_formats, parse_compat, parse_document, parse_math,
    render_document, render_pdf, to_py_err,
};

const DOC_BUSY_MSG: &str = "Document is busy (active operation or walk in progress)";
const MAX_TIMEOUT_MS: u64 = 100 * 365 * 24 * 60 * 60 * 1_000;

fn panic_payload_message(payload: &(dyn Any + Send)) -> String {
    let detail = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unexpected internal panic");
    format!("Weavon stopped on an internal error: {detail}")
}

fn catch_py_panic<T>(py: Python<'_>, f: impl FnOnce() -> PyResult<T>) -> PyResult<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(res) => res,
        Err(payload) => Err(to_py_err(
            py,
            EngineError::Panic(panic_payload_message(payload.as_ref())),
        )),
    }
}

fn detach_engine<T: Send>(
    py: Python<'_>,
    f: impl FnOnce() -> Result<T, EngineError> + Send,
) -> PyResult<T> {
    let res = py.detach(move || match catch_unwind(AssertUnwindSafe(f)) {
        Ok(inner) => inner,
        Err(payload) => Err(EngineError::Panic(panic_payload_message(payload.as_ref()))),
    });
    res.map_err(|err| to_py_err(py, err))
}

/// RAII checkout guard that briefly locks `Document`'s slot, takes ownership of the
/// `Pandoc` AST, releases the mutex immediately, and restores the AST on drop (even on
/// error or unwind). Ensures the mutex is NEVER held across Python callbacks or GIL switches.
struct DocCheckout {
    slot: Arc<Mutex<Option<Pandoc>>>,
    doc: Pandoc,
}

impl DocCheckout {
    fn acquire(slot: &Arc<Mutex<Option<Pandoc>>>) -> Result<Self, EngineError> {
        let mut guard = slot
            .lock()
            .map_err(|_| EngineError::Convert("document lock was poisoned".to_owned()))?;
        let doc = guard
            .take()
            .ok_or_else(|| EngineError::Convert(DOC_BUSY_MSG.to_owned()))?;
        drop(guard);
        Ok(Self {
            slot: Arc::clone(slot),
            doc,
        })
    }

    fn doc(&self) -> &Pandoc {
        &self.doc
    }

    fn replace(&mut self, updated: Pandoc) {
        let old = std::mem::replace(&mut self.doc, updated);
        drop_deep(old);
    }
}

impl Drop for DocCheckout {
    fn drop(&mut self) {
        let doc = std::mem::take(&mut self.doc);
        if Arc::strong_count(&self.slot) == 1 {
            drop_deep(doc);
            return;
        }
        match self.slot.lock() {
            Ok(mut guard) => {
                *guard = Some(doc);
            }
            Err(mut poisoned) => {
                **poisoned.get_mut() = Some(doc);
            }
        }
    }
}

/// Cooperative cancellation token for in-flight Weavon conversions.
#[pyclass(subclass)]
#[derive(Clone)]
pub struct CancelToken {
    inner: weavon_core::CancelToken,
}

#[pymethods]
impl CancelToken {
    #[new]
    fn new() -> Self {
        Self {
            inner: weavon_core::CancelToken::new(),
        }
    }

    /// Signals cancellation. All operations sharing this token stop at their next checkpoint.
    fn cancel(&self) {
        self.inner.cancel();
    }

    /// Returns `True` after `cancel()` has been called.
    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
}

/// In-memory Weavon document holding the Rust `Pandoc` AST directly (`Arc<Mutex<Option<Pandoc>>>`).
#[pyclass]
pub struct Document {
    inner: Arc<Mutex<Option<Pandoc>>>,
}

impl Drop for Document {
    fn drop(&mut self) {
        if let Some(mutex) = Arc::get_mut(&mut self.inner)
            && let Ok(slot) = mutex.get_mut()
            && let Some(doc) = slot.take()
        {
            drop_deep(doc);
        }
    }
}

fn check_input_len(py: Python<'_>, len: usize, name: &str) -> PyResult<()> {
    let limit = Limits::restricted().max_input_size;
    if len as u64 > limit {
        return Err(to_py_err(
            py,
            EngineError::InvalidArg(format!("{name} is larger than the limit of {limit} bytes.")),
        ));
    }
    Ok(())
}

fn extract_source_bytes(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    name: &str,
) -> PyResult<Vec<u8>> {
    if let Ok(s) = source.cast::<PyString>() {
        check_input_len(py, s.len()?, name)?;
        return match s.to_cow() {
            Ok(text) => {
                check_input_len(py, text.len(), name)?;
                Ok(text.as_bytes().to_vec())
            }
            Err(err) => Err(to_py_err(
                py,
                EngineError::Utf8(format!("{name} is not valid UTF-8: {err}")),
            )),
        };
    }
    if let Ok(b) = source.cast::<PyBytes>() {
        let slice = b.as_bytes();
        check_input_len(py, slice.len(), name)?;
        return Ok(slice.to_vec());
    }
    if let Ok(ba) = source.cast::<PyByteArray>() {
        check_input_len(py, ba.len(), name)?;
        return Ok(ba.to_vec());
    }
    // Support memoryview and other buffer objects cleanly under abi3-py39.
    if source.get_type().name().is_ok_and(|n| n == "memoryview") {
        if let Ok(nbytes_obj) = source.getattr("nbytes")
            && let Ok(nbytes) = nbytes_obj.extract::<usize>()
        {
            check_input_len(py, nbytes, name)?;
        }
        if let Ok(tobytes) = source.call_method0("tobytes")
            && let Ok(b) = tobytes.cast::<PyBytes>()
        {
            let slice = b.as_bytes();
            check_input_len(py, slice.len(), name)?;
            return Ok(slice.to_vec());
        }
    }
    let ty = source
        .get_type()
        .name()
        .map(|n| n.to_string())
        .unwrap_or_else(|_| "unknown".to_owned());
    Err(to_py_err(
        py,
        EngineError::InvalidArg(format!("{name} must be str or bytes, not {ty}.")),
    ))
}

fn extract_opt_string(
    py: Python<'_>,
    obj: Option<&Bound<'_, PyAny>>,
    name: &str,
) -> PyResult<Option<String>> {
    let Some(obj) = obj else {
        return Ok(None);
    };
    if obj.is_none() {
        return Ok(None);
    }
    let Ok(s) = obj.cast::<PyString>() else {
        let ty = obj
            .get_type()
            .name()
            .map(|n| n.to_string())
            .unwrap_or_else(|_| "unknown".to_owned());
        return Err(to_py_err(
            py,
            EngineError::InvalidArg(format!("{name} must be str or None, not {ty}.")),
        ));
    };
    let text = match s.to_cow() {
        Ok(t) => t,
        Err(err) => {
            return Err(to_py_err(
                py,
                EngineError::Utf8(format!("{name} is not valid UTF-8: {err}")),
            ));
        }
    };
    check_no_nul(text.as_ref(), name).map_err(|e| to_py_err(py, e))?;
    Ok(Some(text.into_owned()))
}

fn extract_req_string(py: Python<'_>, obj: &Bound<'_, PyAny>, name: &str) -> PyResult<String> {
    extract_opt_string(py, Some(obj), name)?.ok_or_else(|| {
        to_py_err(
            py,
            EngineError::InvalidArg(format!("{name} must not be None.")),
        )
    })
}

fn extract_compat_arg(py: Python<'_>, obj: Option<&Bound<'_, PyAny>>) -> PyResult<CompatMode> {
    let Some(obj) = obj else {
        return Ok(CompatMode::Native);
    };
    if obj.is_none() {
        return Ok(CompatMode::Native);
    }
    if let Ok(s) = obj.cast::<PyString>() {
        let text = s.to_cow().map_err(|err| {
            to_py_err(
                py,
                EngineError::Utf8(format!("compat is not valid UTF-8: {err}")),
            )
        })?;
        return parse_compat(Some(text.as_ref())).map_err(|e| to_py_err(py, e));
    }
    if !obj.is_instance_of::<PyBool>()
        && let Ok(code) = obj.extract::<i32>()
    {
        return match code {
            0 => Ok(CompatMode::Native),
            1 => Ok(CompatMode::Pandoc3_14),
            other => Err(to_py_err(
                py,
                EngineError::InvalidArg(format!(
                    "unknown mode {other}. The modes are 0 (native) and 1 (Pandoc 3.14)."
                )),
            )),
        };
    }
    Err(to_py_err(
        py,
        EngineError::InvalidArg("compat must be \"native\" or \"pandoc-3.14\".".to_owned()),
    ))
}

fn extract_usize_strict(py: Python<'_>, obj: &Bound<'_, PyAny>, name: &str) -> PyResult<usize> {
    if obj.is_instance_of::<PyBool>() || !obj.is_instance_of::<PyInt>() {
        let ty = obj
            .get_type()
            .name()
            .map(|n| n.to_string())
            .unwrap_or_else(|_| "unknown".to_owned());
        return Err(to_py_err(
            py,
            EngineError::InvalidArg(format!("{name} must be int, not {ty}.")),
        ));
    }
    obj.extract::<usize>().map_err(|_| {
        to_py_err(
            py,
            EngineError::InvalidArg(format!("{name} must be from 0 to {}.", usize::MAX)),
        )
    })
}

fn extract_callable_opt(obj: Option<&Bound<'_, PyAny>>, name: &str) -> PyResult<Option<Py<PyAny>>> {
    let Some(obj) = obj else {
        return Ok(None);
    };
    if obj.is_none() {
        return Ok(None);
    }
    if !obj.is_callable() {
        return Err(PyTypeError::new_err(format!("{name} must be callable.")));
    }
    Ok(Some(obj.clone().unbind()))
}

fn extract_standards_opt(
    py: Python<'_>,
    obj: Option<&Bound<'_, PyAny>>,
) -> PyResult<Option<Vec<String>>> {
    let Some(obj) = obj else {
        return Ok(None);
    };
    if obj.is_none() {
        return Ok(None);
    }
    if let Ok(s) = obj.cast::<PyString>() {
        let text = s
            .to_cow()
            .map_err(|e| to_py_err(py, EngineError::Utf8(e.to_string())))?;
        return Ok(Some(vec![text.into_owned()]));
    }
    if let Ok(list) = obj.cast::<PyList>() {
        let mut out = Vec::with_capacity(list.len());
        for item in list.iter() {
            out.push(extract_req_string(py, &item, "standard")?);
        }
        return Ok(Some(out));
    }
    if let Ok(tuple) = obj.cast::<PyTuple>() {
        let mut out = Vec::with_capacity(tuple.len());
        for item in tuple.iter() {
            out.push(extract_req_string(py, &item, "standard")?);
        }
        return Ok(Some(out));
    }
    Err(to_py_err(
        py,
        EngineError::InvalidArg("standard must be str, list[str], or None.".to_owned()),
    ))
}

fn output_to_py(py: Python<'_>, output: Output) -> PyResult<Py<PyAny>> {
    match output {
        Output::Text(text) => Ok(text.as_str().into_pyobject(py)?.into_any().unbind()),
        Output::Binary(bytes) => Ok(PyBytes::new(py, &bytes).into_any().unbind()),
    }
}

fn lint_output_to_py(py: Python<'_>, out: LintOutput) -> PyResult<Py<PyAny>> {
    match out {
        LintOutput::Diagnostics(findings, sources) => {
            Ok(diagnostics_to_py(py, &findings, &sources)?
                .into_any()
                .unbind())
        }
        LintOutput::SarifJson(text) => {
            let val: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| to_py_err(py, EngineError::Convert(e.to_string())))?;
            Ok(json_value_to_py(py, &val)?.unbind())
        }
        LintOutput::Human(text) => Ok(text.into_pyobject(py)?.into_any().unbind()),
    }
}

#[pymethods]
impl Document {
    /// Parses text or binary data directly into an in-memory Rust `Pandoc` AST.
    ///
    /// Security note: if a custom `fetch` callback is supplied, Weavon validates that
    /// requested URLs use the `http` or `https` scheme before invoking it, and checks
    /// the returned payload length against resource limits before copying. Callers
    /// supplying `fetch` are responsible for enforcing their own network, host-allowlist,
    /// SSRF, timeout, and redirect policies.
    #[staticmethod]
    #[pyo3(signature = (
        data,
        from_format = None,
        *,
        compat = None,
        standalone = false,
        main_content = false,
        clean = false,
        base_url = None,
        cancel_token = None,
        progress = None,
        read_file = None,
        fetch = None,
    ))]
    #[allow(clippy::too_many_arguments)]
    fn parse(
        py: Python<'_>,
        data: &Bound<'_, PyAny>,
        from_format: Option<&Bound<'_, PyAny>>,
        compat: Option<&Bound<'_, PyAny>>,
        standalone: bool,
        main_content: bool,
        clean: bool,
        base_url: Option<&Bound<'_, PyAny>>,
        cancel_token: Option<&CancelToken>,
        progress: Option<&Bound<'_, PyAny>>,
        read_file: Option<&Bound<'_, PyAny>>,
        fetch: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        catch_py_panic(py, || {
            let input = extract_source_bytes(py, data, "data")?;
            let from = extract_opt_string(py, from_format, "from_format")?;
            let mode = extract_compat_arg(py, compat)?;
            let base_url = extract_opt_string(py, base_url, "base_url")?;
            let progress_cb = extract_callable_opt(progress, "progress")?;
            let read_file_cb = extract_callable_opt(read_file, "read_file")?;
            let fetch_cb = extract_callable_opt(fetch, "fetch")?;
            let enable_include = read_file_cb.is_some();
            let token = cancel_token.map(|t| t.inner.clone());

            let doc = detach_engine(py, move || {
                let (mut ctx, prog_err) = build_context(ContextConfig {
                    mode,
                    deadline: None,
                    cancel_token: token,
                    progress: progress_cb,
                    read_file: read_file_cb,
                    fetch: fetch_cb,
                });
                let opts = ParseOpts {
                    from,
                    compat: mode,
                    standalone,
                    main_content,
                    clean,
                    base_url,
                    enable_include,
                };
                let res = parse_document(&input, &opts, &mut ctx);
                check_progress_error(prog_err)?;
                res
            })?;

            Ok(Document {
                inner: Arc::new(Mutex::new(Some(doc))),
            })
        })
    }

    /// Renders this document directly from Rust memory into `to` format (`str` or `bytes`).
    #[pyo3(signature = (
        to,
        *,
        compat = None,
        standalone = false,
        math = None,
        toc = false,
        cancel_token = None,
        progress = None,
        read_file = None,
        fetch = None,
    ))]
    #[allow(clippy::too_many_arguments)]
    fn to_format(
        &self,
        py: Python<'_>,
        to: &Bound<'_, PyAny>,
        compat: Option<&Bound<'_, PyAny>>,
        standalone: bool,
        math: Option<&Bound<'_, PyAny>>,
        toc: bool,
        cancel_token: Option<&CancelToken>,
        progress: Option<&Bound<'_, PyAny>>,
        read_file: Option<&Bound<'_, PyAny>>,
        fetch: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        catch_py_panic(py, || {
            let to_fmt = extract_req_string(py, to, "to")?;
            let mode = extract_compat_arg(py, compat)?;
            let math_str = extract_opt_string(py, math, "math")?;
            let math_method =
                parse_math(math_str.as_deref(), mode).map_err(|e| to_py_err(py, e))?;
            let progress_cb = extract_callable_opt(progress, "progress")?;
            let read_file_cb = extract_callable_opt(read_file, "read_file")?;
            let fetch_cb = extract_callable_opt(fetch, "fetch")?;
            let token = cancel_token.map(|t| t.inner.clone());
            let checkout = DocCheckout::acquire(&self.inner).map_err(|e| to_py_err(py, e))?;

            let output = detach_engine(py, move || {
                let (mut ctx, prog_err) = build_context(ContextConfig {
                    mode,
                    deadline: None,
                    cancel_token: token,
                    progress: progress_cb,
                    read_file: read_file_cb,
                    fetch: fetch_cb,
                });
                let res = render_document(
                    checkout.doc(),
                    &to_fmt,
                    mode,
                    standalone,
                    math_method,
                    toc,
                    &mut ctx,
                );
                drop(checkout);
                check_progress_error(prog_err)?;
                res
            })?;

            output_to_py(py, output)
        })
    }

    /// Renders this document directly to PDF bytes using the embedded PDF engine.
    #[pyo3(signature = (
        *,
        preset = None,
        standard = None,
        css = None,
        cancel_token = None,
        progress = None,
        read_file = None,
        fetch = None,
    ))]
    #[allow(clippy::too_many_arguments)]
    fn to_pdf<'py>(
        &self,
        py: Python<'py>,
        preset: Option<&Bound<'_, PyAny>>,
        standard: Option<&Bound<'_, PyAny>>,
        css: Option<&Bound<'_, PyAny>>,
        cancel_token: Option<&CancelToken>,
        progress: Option<&Bound<'_, PyAny>>,
        read_file: Option<&Bound<'_, PyAny>>,
        fetch: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Bound<'py, PyBytes>> {
        catch_py_panic(py, || {
            let preset_str = extract_opt_string(py, preset, "preset")?;
            let standards = extract_standards_opt(py, standard)?;
            let css_str = extract_opt_string(py, css, "css")?;
            let progress_cb = extract_callable_opt(progress, "progress")?;
            let read_file_cb = extract_callable_opt(read_file, "read_file")?;
            let fetch_cb = extract_callable_opt(fetch, "fetch")?;
            let token = cancel_token.map(|t| t.inner.clone());
            let checkout = DocCheckout::acquire(&self.inner).map_err(|e| to_py_err(py, e))?;

            let bytes = detach_engine(py, move || {
                let (mut ctx, prog_err) = build_context(ContextConfig {
                    mode: CompatMode::Native,
                    deadline: None,
                    cancel_token: token,
                    progress: progress_cb,
                    read_file: read_file_cb,
                    fetch: fetch_cb,
                });
                let res = render_pdf(
                    checkout.doc(),
                    preset_str.as_deref(),
                    standards.as_deref(),
                    css_str,
                    &mut ctx,
                );
                drop(checkout);
                check_progress_error(prog_err)?;
                res
            })?;

            Ok(PyBytes::new(py, &bytes))
        })
    }

    /// Serializes this document to Pandoc JSON text.
    fn to_json(&self, py: Python<'_>) -> PyResult<String> {
        catch_py_panic(py, || {
            let checkout = DocCheckout::acquire(&self.inner).map_err(|e| to_py_err(py, e))?;
            detach_engine(py, move || {
                let out = json::to_json(checkout.doc());
                drop(checkout);
                Ok(out)
            })
        })
    }

    /// Returns the number of top-level blocks in the document.
    fn blocks_len(&self, py: Python<'_>) -> PyResult<usize> {
        catch_py_panic(py, || {
            let outcome = {
                match self.inner.lock() {
                    Ok(guard) => match guard.as_ref() {
                        Some(doc) => Ok(doc.blocks.len()),
                        None => Err(DOC_BUSY_MSG),
                    },
                    Err(_) => Err("document lock was poisoned"),
                }
            };
            outcome.map_err(|msg| to_py_err(py, EngineError::Convert(msg.to_owned())))
        })
    }

    /// Returns the document metadata as a Python `dict`.
    fn meta<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        catch_py_panic(py, || {
            let checkout = DocCheckout::acquire(&self.inner).map_err(|e| to_py_err(py, e))?;
            let result = meta_to_py(py, &checkout.doc().meta);
            drop(checkout);
            result
        })
    }

    /// Walks the Rust `Pandoc` AST in-process, converting ONLY matching node types
    /// from `callbacks` into lightweight Python dicts and applying edits atomically.
    ///
    /// No lock is held while callbacks execute; re-entrant operations on the same
    /// document fail immediately with a busy error. If any callback raises or returns
    /// invalid data, the document remains completely unchanged.
    fn walk(
        slf: PyRef<'_, Self>,
        py: Python<'_>,
        callbacks: &Bound<'_, PyDict>,
    ) -> PyResult<Py<Self>> {
        catch_py_panic(py, || {
            let mut checkout = DocCheckout::acquire(&slf.inner).map_err(|e| to_py_err(py, e))?;
            if let Some(updated) = walk_document_py(py, checkout.doc(), callbacks)? {
                checkout.replace(updated);
            }
            drop(checkout);
            Ok(slf.into())
        })
    }

    /// Splits this document into RAG chunks directly from the in-memory AST.
    #[pyo3(signature = (*, max_tokens = None, overlap = None, clean = false, cancel_token = None, progress = None))]
    fn chunks<'py>(
        &self,
        py: Python<'py>,
        max_tokens: Option<&Bound<'_, PyAny>>,
        overlap: Option<&Bound<'_, PyAny>>,
        clean: bool,
        cancel_token: Option<&CancelToken>,
        progress: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Bound<'py, PyList>> {
        catch_py_panic(py, || {
            let max_tok = match max_tokens {
                Some(v) if !v.is_none() => extract_usize_strict(py, v, "max_tokens")?,
                _ => 512,
            };
            let overlap_tok = match overlap {
                Some(v) if !v.is_none() => extract_usize_strict(py, v, "overlap")?,
                _ => 0,
            };
            let progress_cb = extract_callable_opt(progress, "progress")?;
            let token = cancel_token.map(|t| t.inner.clone());
            let checkout = DocCheckout::acquire(&self.inner).map_err(|e| to_py_err(py, e))?;

            let chunks = detach_engine(py, move || {
                let (mut ctx, prog_err) = build_context(ContextConfig {
                    mode: CompatMode::Native,
                    deadline: None,
                    cancel_token: token,
                    progress: progress_cb,
                    read_file: None,
                    fetch: None,
                });
                let res = chunk_doc(checkout.doc(), max_tok, overlap_tok, clean, &mut ctx);
                drop(checkout);
                check_progress_error(prog_err)?;
                res
            })?;

            chunks_to_py(py, &chunks)
        })
    }

    /// Lints this document directly from the in-memory AST.
    #[pyo3(signature = (*, format = None, cancel_token = None, progress = None))]
    fn lint(
        &self,
        py: Python<'_>,
        format: Option<&Bound<'_, PyAny>>,
        cancel_token: Option<&CancelToken>,
        progress: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        catch_py_panic(py, || {
            let fmt_str =
                extract_opt_string(py, format, "format")?.unwrap_or_else(|| "json".to_owned());
            let progress_cb = extract_callable_opt(progress, "progress")?;
            let token = cancel_token.map(|t| t.inner.clone());
            let checkout = DocCheckout::acquire(&self.inner).map_err(|e| to_py_err(py, e))?;

            let out = detach_engine(py, move || {
                let (mut ctx, prog_err) = build_context(ContextConfig {
                    mode: CompatMode::Native,
                    deadline: None,
                    cancel_token: token,
                    progress: progress_cb,
                    read_file: None,
                    fetch: None,
                });
                let res = lint_doc(checkout.doc(), None, &fmt_str, &mut ctx);
                drop(checkout);
                check_progress_error(prog_err)?;
                res
            })?;

            lint_output_to_py(py, out)
        })
    }
}

/// Returns the Weavon version string.
#[pyfunction]
fn version(py: Python<'_>) -> PyResult<&'static str> {
    catch_py_panic(py, || Ok(weavon::WEAVON_VERSION))
}

/// Returns the supported input format names for `compat` mode.
#[pyfunction]
#[pyo3(signature = (compat = None))]
fn list_input_formats(
    py: Python<'_>,
    compat: Option<&Bound<'_, PyAny>>,
) -> PyResult<Vec<&'static str>> {
    catch_py_panic(py, || {
        let mode = extract_compat_arg(py, compat)?;
        Ok(engine_list_input_formats(mode))
    })
}

/// Returns the supported output format names for `compat` mode.
#[pyfunction]
#[pyo3(signature = (compat = None))]
fn list_output_formats(
    py: Python<'_>,
    compat: Option<&Bound<'_, PyAny>>,
) -> PyResult<Vec<&'static str>> {
    catch_py_panic(py, || {
        let mode = extract_compat_arg(py, compat)?;
        Ok(engine_list_output_formats(mode))
    })
}

fn parse_deadline_py(py: Python<'_>, timeout_ms: u64) -> PyResult<Option<std::time::Instant>> {
    if timeout_ms == 0 {
        return Ok(None);
    }
    if timeout_ms > MAX_TIMEOUT_MS {
        return Err(to_py_err(
            py,
            EngineError::InvalidArg(format!(
                "timeout_ms {timeout_ms} exceeds maximum ({MAX_TIMEOUT_MS})"
            )),
        ));
    }
    std::time::Instant::now()
        .checked_add(std::time::Duration::from_millis(timeout_ms))
        .map(Some)
        .ok_or_else(|| {
            to_py_err(
                py,
                EngineError::InvalidArg(format!(
                    "timeout_ms {timeout_ms} exceeds representable deadline"
                )),
            )
        })
}

/// Converts a document and returns `str` for text formats or `bytes` for binary formats.
#[pyfunction]
#[pyo3(signature = (
    source,
    to_format,
    from_format = None,
    *,
    compat = None,
    standalone = false,
    math = None,
    toc = false,
    main_content = false,
    clean = false,
    base_url = None,
    timeout_ms = 0,
    cancel_token = None,
    progress = None,
    read_file = None,
    fetch = None,
))]
#[allow(clippy::too_many_arguments)]
fn convert(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    to_format: &Bound<'_, PyAny>,
    from_format: Option<&Bound<'_, PyAny>>,
    compat: Option<&Bound<'_, PyAny>>,
    standalone: bool,
    math: Option<&Bound<'_, PyAny>>,
    toc: bool,
    main_content: bool,
    clean: bool,
    base_url: Option<&Bound<'_, PyAny>>,
    timeout_ms: u64,
    cancel_token: Option<&CancelToken>,
    progress: Option<&Bound<'_, PyAny>>,
    read_file: Option<&Bound<'_, PyAny>>,
    fetch: Option<&Bound<'_, PyAny>>,
) -> PyResult<Py<PyAny>> {
    catch_py_panic(py, || {
        let input = extract_source_bytes(py, source, "source")?;
        let to = extract_req_string(py, to_format, "to_format")?;
        let from = extract_opt_string(py, from_format, "from_format")?;
        let mode = extract_compat_arg(py, compat)?;
        let math_str = extract_opt_string(py, math, "math")?;
        let math_method = parse_math(math_str.as_deref(), mode).map_err(|e| to_py_err(py, e))?;
        let base_url = extract_opt_string(py, base_url, "base_url")?;
        let deadline = parse_deadline_py(py, timeout_ms)?;
        let progress_cb = extract_callable_opt(progress, "progress")?;
        let read_file_cb = extract_callable_opt(read_file, "read_file")?;
        let fetch_cb = extract_callable_opt(fetch, "fetch")?;
        let enable_include = read_file_cb.is_some();
        let token = cancel_token.map(|t| t.inner.clone());

        let output = detach_engine(py, move || {
            let (mut ctx, prog_err) = build_context(ContextConfig {
                mode,
                cancel_token: token,
                deadline,
                progress: progress_cb,
                read_file: read_file_cb,
                fetch: fetch_cb,
            });
            let opts = ConvertOpts {
                from,
                to,
                compat: mode,
                standalone,
                math: math_method,
                toc,
                main_content,
                clean,
                base_url,
                enable_include,
                reference_doc: None,
            };
            let res = convert_direct(&input, &opts, &mut ctx);
            check_progress_error(prog_err)?;
            res
        })?;

        output_to_py(py, output)
    })
}

/// Converts a document and always returns output `bytes`.
#[pyfunction]
#[pyo3(signature = (
    source,
    to_format,
    from_format = None,
    *,
    compat = None,
    standalone = false,
    math = None,
    toc = false,
    main_content = false,
    clean = false,
    base_url = None,
    timeout_ms = 0,
    cancel_token = None,
    progress = None,
    read_file = None,
    fetch = None,
    reference_doc = None,
))]
#[allow(clippy::too_many_arguments)]
fn convert_bytes<'py>(
    py: Python<'py>,
    source: &Bound<'_, PyAny>,
    to_format: &Bound<'_, PyAny>,
    from_format: Option<&Bound<'_, PyAny>>,
    compat: Option<&Bound<'_, PyAny>>,
    standalone: bool,
    math: Option<&Bound<'_, PyAny>>,
    toc: bool,
    main_content: bool,
    clean: bool,
    base_url: Option<&Bound<'_, PyAny>>,
    timeout_ms: u64,
    cancel_token: Option<&CancelToken>,
    progress: Option<&Bound<'_, PyAny>>,
    read_file: Option<&Bound<'_, PyAny>>,
    fetch: Option<&Bound<'_, PyAny>>,
    reference_doc: Option<&Bound<'_, PyAny>>,
) -> PyResult<Bound<'py, PyBytes>> {
    catch_py_panic(py, || {
        let input = extract_source_bytes(py, source, "source")?;
        let reference_doc = reference_doc
            .map(|value| extract_source_bytes(py, value, "reference_doc"))
            .transpose()?;
        let to = extract_req_string(py, to_format, "to_format")?;
        let from = extract_opt_string(py, from_format, "from_format")?;
        let mode = extract_compat_arg(py, compat)?;
        let math_str = extract_opt_string(py, math, "math")?;
        let math_method = parse_math(math_str.as_deref(), mode).map_err(|e| to_py_err(py, e))?;
        let base_url = extract_opt_string(py, base_url, "base_url")?;
        let deadline = parse_deadline_py(py, timeout_ms)?;
        let progress_cb = extract_callable_opt(progress, "progress")?;
        let read_file_cb = extract_callable_opt(read_file, "read_file")?;
        let fetch_cb = extract_callable_opt(fetch, "fetch")?;
        let enable_include = read_file_cb.is_some();
        let token = cancel_token.map(|t| t.inner.clone());

        let output = detach_engine(py, move || {
            let (mut ctx, prog_err) = build_context(ContextConfig {
                mode,
                cancel_token: token,
                deadline,
                progress: progress_cb,
                read_file: read_file_cb,
                fetch: fetch_cb,
            });
            let opts = ConvertOpts {
                from,
                to,
                compat: mode,
                standalone,
                math: math_method,
                toc,
                main_content,
                clean,
                base_url,
                enable_include,
                reference_doc,
            };
            let res = convert_direct(&input, &opts, &mut ctx);
            check_progress_error(prog_err)?;
            res
        })?;

        Ok(PyBytes::new(py, &output.into_bytes()))
    })
}

/// Compares two documents block-by-block and word-by-word.
#[pyfunction]
#[pyo3(signature = (
    old,
    new,
    to_format = None,
    *,
    old_format = None,
    new_format = None,
    author = None,
    cancel_token = None,
    progress = None,
))]
#[allow(clippy::too_many_arguments)]
fn diff(
    py: Python<'_>,
    old: &Bound<'_, PyAny>,
    new: &Bound<'_, PyAny>,
    to_format: Option<&Bound<'_, PyAny>>,
    old_format: Option<&Bound<'_, PyAny>>,
    new_format: Option<&Bound<'_, PyAny>>,
    author: Option<&Bound<'_, PyAny>>,
    cancel_token: Option<&CancelToken>,
    progress: Option<&Bound<'_, PyAny>>,
) -> PyResult<Py<PyAny>> {
    catch_py_panic(py, || {
        let old_bytes = extract_source_bytes(py, old, "old")?;
        let new_bytes = extract_source_bytes(py, new, "new")?;
        let to = extract_opt_string(py, to_format, "to_format")?
            .unwrap_or_else(|| "criticmarkup".to_owned());
        let old_fmt = extract_opt_string(py, old_format, "old_format")?;
        let new_fmt = extract_opt_string(py, new_format, "new_format")?;
        let author_str = extract_opt_string(py, author, "author")?;
        let progress_cb = extract_callable_opt(progress, "progress")?;
        let token = cancel_token.map(|t| t.inner.clone());

        let output = detach_engine(py, move || {
            let (mut ctx, prog_err) = build_context(ContextConfig {
                mode: CompatMode::Native,
                deadline: None,
                cancel_token: token,
                progress: progress_cb,
                read_file: None,
                fetch: None,
            });
            let res = diff_direct(
                &old_bytes,
                old_fmt.as_deref(),
                &new_bytes,
                new_fmt.as_deref(),
                &to,
                author_str.as_deref(),
                &mut ctx,
            );
            check_progress_error(prog_err)?;
            res
        })?;

        output_to_py(py, output)
    })
}

/// Splits a document into RAG chunks.
#[pyfunction]
#[pyo3(signature = (
    source,
    from_format = None,
    *,
    max_tokens = None,
    overlap_tokens = None,
    overlap = None,
    main_content = false,
    clean = false,
    cancel_token = None,
    progress = None,
))]
#[allow(clippy::too_many_arguments)]
fn chunk<'py>(
    py: Python<'py>,
    source: &Bound<'_, PyAny>,
    from_format: Option<&Bound<'_, PyAny>>,
    max_tokens: Option<&Bound<'_, PyAny>>,
    overlap_tokens: Option<&Bound<'_, PyAny>>,
    overlap: Option<&Bound<'_, PyAny>>,
    main_content: bool,
    clean: bool,
    cancel_token: Option<&CancelToken>,
    progress: Option<&Bound<'_, PyAny>>,
) -> PyResult<Bound<'py, PyList>> {
    catch_py_panic(py, || {
        let input = extract_source_bytes(py, source, "source")?;
        let from = extract_opt_string(py, from_format, "from_format")?;
        let max_tok = match max_tokens {
            Some(v) if !v.is_none() => extract_usize_strict(py, v, "max_tokens")?,
            _ => 512,
        };
        let overlap_tok = match (overlap_tokens, overlap) {
            (Some(v), _) if !v.is_none() => extract_usize_strict(py, v, "overlap_tokens")?,
            (_, Some(v)) if !v.is_none() => extract_usize_strict(py, v, "overlap")?,
            _ => 64,
        };
        let progress_cb = extract_callable_opt(progress, "progress")?;
        let token = cancel_token.map(|t| t.inner.clone());

        let chunks = detach_engine(py, move || {
            let (mut ctx, prog_err) = build_context(ContextConfig {
                mode: CompatMode::Native,
                deadline: None,
                cancel_token: token,
                progress: progress_cb,
                read_file: None,
                fetch: None,
            });
            let res = chunk_direct(
                &input,
                from.as_deref(),
                max_tok,
                overlap_tok,
                main_content,
                clean,
                &mut ctx,
            );
            check_progress_error(prog_err)?;
            res
        })?;

        chunks_to_py(py, &chunks)
    })
}

/// Checks a document and returns lint diagnostics (`list[dict]`, SARIF `dict`, or human `str`).
#[pyfunction]
#[pyo3(signature = (
    source,
    from_format = None,
    *,
    format = None,
    cancel_token = None,
    progress = None,
))]
fn lint(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    from_format: Option<&Bound<'_, PyAny>>,
    format: Option<&Bound<'_, PyAny>>,
    cancel_token: Option<&CancelToken>,
    progress: Option<&Bound<'_, PyAny>>,
) -> PyResult<Py<PyAny>> {
    catch_py_panic(py, || {
        let input = extract_source_bytes(py, source, "source")?;
        let from = extract_opt_string(py, from_format, "from_format")?;
        let fmt_str =
            extract_opt_string(py, format, "format")?.unwrap_or_else(|| "json".to_owned());
        let progress_cb = extract_callable_opt(progress, "progress")?;
        let token = cancel_token.map(|t| t.inner.clone());

        let out = detach_engine(py, move || {
            let (mut ctx, prog_err) = build_context(ContextConfig {
                mode: CompatMode::Native,
                deadline: None,
                cancel_token: token,
                progress: progress_cb,
                read_file: None,
                fetch: None,
            });
            let res = lint_direct(&input, from.as_deref(), &fmt_str, &mut ctx);
            check_progress_error(prog_err)?;
            res
        })?;

        lint_output_to_py(py, out)
    })
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<CancelToken>()?;
    m.add_class::<Document>()?;
    m.add_function(wrap_pyfunction!(version, m)?)?;
    m.add_function(wrap_pyfunction!(list_input_formats, m)?)?;
    m.add_function(wrap_pyfunction!(list_output_formats, m)?)?;
    m.add_function(wrap_pyfunction!(convert, m)?)?;
    m.add_function(wrap_pyfunction!(convert_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(diff, m)?)?;
    m.add_function(wrap_pyfunction!(chunk, m)?)?;
    m.add_function(wrap_pyfunction!(lint, m)?)?;
    Ok(())
}
