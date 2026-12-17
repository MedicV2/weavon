//! The linear-memory boundary of the WebAssembly module.
//!
//! A host (for example `js/weavon.mjs`) calls the functions in this order:
//!
//! 1. [`weavon_wasm_alloc`] gets a buffer in linear memory, and the host
//!    copies the request bytes into it.
//! 2. An operation, for example [`weavon_wasm_convert`], reads the buffer
//!    and returns a pointer to a [`WasmResult`]. The operation does not
//!    keep or free the request buffer.
//! 3. [`weavon_wasm_dealloc`] frees the request buffer.
//! 4. [`weavon_wasm_result_code`], [`weavon_wasm_result_ptr`] and
//!    [`weavon_wasm_result_len`] read the result, and the host copies the
//!    bytes out.
//! 5. [`weavon_wasm_result_free`] frees the result.
//!
//! Each operation catches each panic and returns [`CODE_PANIC`], so no
//! unwind crosses the boundary. On `wasm32-unknown-unknown` the Rust
//! standard library aborts on a panic. Then the module stops with a trap,
//! and the host must make a new instance.
//!
//! Only this module has `unsafe` code. The work is in [`crate::api`].

use std::alloc::{Layout, alloc, dealloc};
use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use crate::api::{self, CODE_INVALID_ARG, CODE_PANIC, WasmOutput};

/// The largest buffer in bytes that [`weavon_wasm_alloc`] gives and that an
/// operation reads (matches [`crate::api::MAX_REQUEST_BYTES`]).
pub const MAX_ALLOC_BYTES: usize = crate::api::MAX_REQUEST_BYTES;

/// The result of an operation. Release it with [`weavon_wasm_result_free`].
#[derive(Debug)]
pub struct WasmResult {
    code: i32,
    data: Box<[u8]>,
}

/// Returns the layout of a buffer of `len` bytes, or `None` when `len` is 0
/// or larger than [`MAX_ALLOC_BYTES`].
fn buffer_layout(len: usize) -> Option<Layout> {
    if len == 0 || len > MAX_ALLOC_BYTES {
        return None;
    }
    Layout::from_size_align(len, 1).ok()
}

/// Allocates `len` bytes in linear memory. Returns null when `len` is 0,
/// larger than [`MAX_ALLOC_BYTES`], or when there is no memory.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol for the JavaScript host and calls the global allocator"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub extern "C" fn weavon_wasm_alloc(len: usize) -> *mut u8 {
    match buffer_layout(len) {
        // SAFETY: the layout has a size that is not 0.
        Some(layout) => unsafe { alloc(layout) },
        None => ptr::null_mut(),
    }
}

/// Frees a buffer from [`weavon_wasm_alloc`]. A null `ptr`, a `len` of 0 and
/// a `len` larger than [`MAX_ALLOC_BYTES`] do nothing.
///
/// # Safety
///
/// A non-null `ptr` came from `weavon_wasm_alloc(len)` with the same `len`,
/// and the caller frees it one time.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    if let Some(layout) = buffer_layout(len) {
        // SAFETY: the caller guarantees that `alloc` gave `ptr` with this
        // layout, because `buffer_layout` is a function of `len` only.
        unsafe { dealloc(ptr, layout) }
    }
}

/// Returns the code of a result: [`api::CODE_OK`] or an error code. A null
/// `res` gives -1.
///
/// # Safety
///
/// `res` is null or a result from this module that the caller did not free.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_result_code(res: *const WasmResult) -> i32 {
    // SAFETY: the caller guarantees a null or valid pointer.
    unsafe { res.as_ref() }.map_or(-1, |res| res.code)
}

/// Returns a pointer to the bytes of a result. A null `res` or an empty
/// result gives null.
///
/// # Safety
///
/// `res` is null or a result from this module that the caller did not free.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_result_ptr(res: *const WasmResult) -> *const u8 {
    // SAFETY: the caller guarantees a null or valid pointer.
    match unsafe { res.as_ref() } {
        Some(res) if !res.data.is_empty() => res.data.as_ptr(),
        _ => ptr::null(),
    }
}

/// Returns the number of bytes of a result. A null `res` gives 0.
///
/// # Safety
///
/// `res` is null or a result from this module that the caller did not free.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_result_len(res: *const WasmResult) -> usize {
    // SAFETY: the caller guarantees a null or valid pointer.
    unsafe { res.as_ref() }.map_or(0, |res| res.data.len())
}

/// Frees a result. A null `res` does nothing.
///
/// # Safety
///
/// `res` is null or a result from this module, and the caller frees it one
/// time and does not use it after the call.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_result_free(res: *mut WasmResult) {
    if res.is_null() {
        return;
    }
    // SAFETY: `into_raw` made `res` with `Box::into_raw`, and the caller
    // frees it one time.
    drop(unsafe { Box::from_raw(res) });
}

/// Returns the version and the features as JSON. See [`api::version`].
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol for the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub extern "C" fn weavon_wasm_version() -> *mut WasmResult {
    into_raw(guarded(api::version))
}

/// Returns the format of the input bytes as JSON. See [`api::sniff_format`].
///
/// # Safety
///
/// `ptr` is null with `len` 0, or points to `len` readable bytes that do not
/// change during the call.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_sniff_format(ptr: *const u8, len: usize) -> *mut WasmResult {
    // SAFETY: the caller keeps the contract of `request_bytes`.
    unsafe { call(ptr, len, api::sniff_format) }
}

/// Converts a document. See [`api::convert`].
///
/// # Safety
///
/// `ptr` is null with `len` 0, or points to `len` readable bytes that do not
/// change during the call.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_convert(ptr: *const u8, len: usize) -> *mut WasmResult {
    // SAFETY: the caller keeps the contract of `request_bytes`.
    unsafe { call(ptr, len, api::convert) }
}

/// Converts a document and returns the output, Pandoc-compatible log, and
/// Weavon diagnostics as JSON. See [`api::convert_with_log`].
///
/// # Safety
///
/// `ptr` is null with `len` 0, or points to `len` readable bytes that do not
/// change during the call.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_convert_with_log(
    ptr: *const u8,
    len: usize,
) -> *mut WasmResult {
    // SAFETY: the caller keeps the contract of `request_bytes`.
    unsafe { call(ptr, len, api::convert_with_log) }
}

/// Compares two documents. See [`api::diff`].
///
/// # Safety
///
/// `ptr` is null with `len` 0, or points to `len` readable bytes that do not
/// change during the call.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_diff(ptr: *const u8, len: usize) -> *mut WasmResult {
    // SAFETY: the caller keeps the contract of `request_bytes`.
    unsafe { call(ptr, len, api::diff) }
}

/// Splits a document into chunks. See [`api::chunk`].
///
/// # Safety
///
/// `ptr` is null with `len` 0, or points to `len` readable bytes that do not
/// change during the call.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_chunk(ptr: *const u8, len: usize) -> *mut WasmResult {
    // SAFETY: the caller keeps the contract of `request_bytes`.
    unsafe { call(ptr, len, api::chunk) }
}

/// Checks a document. See [`api::lint`].
///
/// # Safety
///
/// `ptr` is null with `len` 0, or points to `len` readable bytes that do not
/// change during the call.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_lint(ptr: *const u8, len: usize) -> *mut WasmResult {
    // SAFETY: the caller keeps the contract of `request_bytes`.
    unsafe { call(ptr, len, api::lint) }
}

/// Returns the format, the outline and the block addresses of a document. See
/// [`api::inspect`].
///
/// # Safety
///
/// `ptr` is null with `len` 0, or points to `len` readable bytes that do not
/// change during the call.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_inspect(ptr: *const u8, len: usize) -> *mut WasmResult {
    // SAFETY: the caller keeps the contract of `request_bytes`.
    unsafe { call(ptr, len, api::inspect) }
}

/// Returns the text of a document or of one block. See [`api::extract`].
///
/// # Safety
///
/// `ptr` is null with `len` 0, or points to `len` readable bytes that do not
/// change during the call.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_extract(ptr: *const u8, len: usize) -> *mut WasmResult {
    // SAFETY: the caller keeps the contract of `request_bytes`.
    unsafe { call(ptr, len, api::extract) }
}

/// Checks a document and gives each finding its block address. See
/// [`api::check`].
///
/// # Safety
///
/// `ptr` is null with `len` 0, or points to `len` readable bytes that do not
/// change during the call.
#[allow(
    unsafe_code,
    reason = "exports an unmangled symbol that takes raw pointers into linear memory from the JavaScript host"
)]
// SAFETY: the symbol name is unique, and the signature matches the import
// in `js/weavon.mjs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_wasm_check(ptr: *const u8, len: usize) -> *mut WasmResult {
    // SAFETY: the caller keeps the contract of `request_bytes`.
    unsafe { call(ptr, len, api::check) }
}

/// Reads the request bytes and runs an operation on them.
///
/// # Safety
///
/// `ptr` is null with `len` 0, or points to `len` readable bytes that do not
/// change during the call.
#[allow(
    unsafe_code,
    reason = "is an unsafe function over a raw pointer into linear memory from the JavaScript host"
)]
unsafe fn call(ptr: *const u8, len: usize, operation: fn(&[u8]) -> WasmOutput) -> *mut WasmResult {
    // SAFETY: the caller keeps the contract of `request_bytes`.
    let output = match unsafe { request_bytes(ptr, len) } {
        Ok(bytes) => guarded(|| operation(bytes)),
        Err(output) => output,
    };
    into_raw(output)
}

/// Reads a pointer and length pair. A null pointer with length 0 is empty.
///
/// # Safety
///
/// A non-null `ptr` points to `len` readable bytes that do not change during
/// the call.
#[allow(
    unsafe_code,
    reason = "is an unsafe function over a raw pointer into linear memory from the JavaScript host"
)]
unsafe fn request_bytes<'a>(ptr: *const u8, len: usize) -> Result<&'a [u8], WasmOutput> {
    if len > MAX_ALLOC_BYTES {
        return Err(WasmOutput::error(
            CODE_INVALID_ARG,
            &format!("the request is larger than the limit of {MAX_ALLOC_BYTES} bytes."),
        ));
    }
    if ptr.is_null() {
        return match len {
            0 => Ok(&[]),
            _ => Err(WasmOutput::error(
                CODE_INVALID_ARG,
                &format!("the request pointer is null, but its length is {len}."),
            )),
        };
    }
    // SAFETY: `ptr` is not null, the caller guarantees `len` readable bytes
    // that do not change, and `len` is at most `MAX_ALLOC_BYTES`, which is
    // less than `isize::MAX`.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// Runs an operation and turns each panic into [`CODE_PANIC`].
fn guarded(operation: impl FnOnce() -> WasmOutput) -> WasmOutput {
    catch_unwind(AssertUnwindSafe(operation))
        .unwrap_or_else(|payload| WasmOutput::error(CODE_PANIC, &panic_message(payload.as_ref())))
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    let detail = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no message");
    format!("Weavon stopped on an internal error: {detail}")
}

fn into_raw(output: WasmOutput) -> *mut WasmResult {
    let result = WasmResult {
        code: output.code,
        data: output.data.into_boxed_slice(),
    };
    Box::into_raw(Box::new(result))
}

#[cfg(test)]
mod tests {
    #![allow(
        unsafe_code,
        reason = "the tests call the unsafe exports with raw pointers"
    )]

    use super::*;
    use crate::api::{CODE_OK, CODE_UTF8};

    /// Copies the code and the bytes of a result and frees it.
    fn take(res: *mut WasmResult) -> (i32, Vec<u8>) {
        // SAFETY: `res` came from an operation of this module.
        unsafe {
            let code = weavon_wasm_result_code(res);
            let ptr = weavon_wasm_result_ptr(res);
            let len = weavon_wasm_result_len(res);
            let bytes = if ptr.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(ptr, len).to_vec()
            };
            weavon_wasm_result_free(res);
            (code, bytes)
        }
    }

    /// Copies `request` into linear memory and runs an operation on it.
    fn run(
        operation: unsafe extern "C" fn(*const u8, usize) -> *mut WasmResult,
        request: &[u8],
    ) -> (i32, Vec<u8>) {
        let ptr = weavon_wasm_alloc(request.len());
        assert!(!ptr.is_null());
        // SAFETY: `ptr` has `request.len()` writable bytes.
        let res = unsafe {
            std::ptr::copy_nonoverlapping(request.as_ptr(), ptr, request.len());
            operation(ptr, request.len())
        };
        // SAFETY: `ptr` came from `weavon_wasm_alloc` with the same length.
        unsafe { weavon_wasm_dealloc(ptr, request.len()) };
        take(res)
    }

    fn error_text(bytes: &[u8]) -> String {
        let value: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        value["error"].as_str().unwrap().to_owned()
    }

    #[test]
    fn alloc_rejects_zero_and_oversize_lengths() {
        assert!(weavon_wasm_alloc(0).is_null());
        assert!(weavon_wasm_alloc(MAX_ALLOC_BYTES + 1).is_null());
        let ptr = weavon_wasm_alloc(MAX_ALLOC_BYTES);
        assert!(!ptr.is_null());
        // SAFETY: `ptr` came from `weavon_wasm_alloc` with the same length.
        unsafe { weavon_wasm_dealloc(ptr, MAX_ALLOC_BYTES) };
        // A null pointer and a length that `alloc` refuses do nothing.
        // SAFETY: the function does not read a null pointer.
        unsafe { weavon_wasm_dealloc(ptr::null_mut(), 8) };
    }

    #[test]
    fn result_accessors_accept_null() {
        // SAFETY: each function accepts a null pointer.
        unsafe {
            assert_eq!(weavon_wasm_result_code(ptr::null()), -1);
            assert!(weavon_wasm_result_ptr(ptr::null()).is_null());
            assert_eq!(weavon_wasm_result_len(ptr::null()), 0);
            weavon_wasm_result_free(ptr::null_mut());
        }
    }

    #[test]
    fn a_null_pointer_with_a_length_is_an_argument_error() {
        // SAFETY: the operation does not read a null pointer.
        let (code, bytes) = take(unsafe { weavon_wasm_convert(ptr::null(), 4) });
        assert_eq!(code, CODE_INVALID_ARG);
        assert!(error_text(&bytes).contains("null"));
        // A null pointer with length 0 is an empty request.
        // SAFETY: as above.
        let (code, _) = take(unsafe { weavon_wasm_sniff_format(ptr::null(), 0) });
        assert_eq!(code, CODE_OK);
    }

    #[test]
    fn an_oversize_length_is_an_argument_error() {
        let byte = 0u8;
        // SAFETY: the operation checks the length before it reads.
        let (code, bytes) = take(unsafe { weavon_wasm_lint(&raw const byte, MAX_ALLOC_BYTES + 1) });
        assert_eq!(code, CODE_INVALID_ARG);
        assert!(error_text(&bytes).contains("limit"));
    }

    #[test]
    fn a_request_that_is_not_utf8_is_a_utf8_error() {
        let (code, bytes) = run(weavon_wasm_convert, b"{\"to\":\"html\",\xff}");
        assert_eq!(code, CODE_UTF8);
        assert!(error_text(&bytes).contains("UTF-8"));
    }

    #[test]
    fn a_conversion_round_trips_through_linear_memory() {
        let (code, bytes) = run(weavon_wasm_convert, br#"{"input":"*hi*","to":"html"}"#);
        assert_eq!(code, CODE_OK);
        assert_eq!(bytes, b"<p><em>hi</em></p>\n");
        let (code, bytes) = run(
            weavon_wasm_convert_with_log,
            br#"{"input":"[x]: https://a.example\n[x]: https://b.example\n","to":"html"}"#,
        );
        assert_eq!(code, CODE_OK);
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["output"], "");
        let log = value["log"].as_array().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0]["type"], "DuplicateLinkReference");
        assert_eq!(log[0]["verbosity"], "WARNING");
        let (code, bytes) = take(weavon_wasm_version());
        assert_eq!(code, CODE_OK);
        assert!(
            String::from_utf8(bytes)
                .unwrap()
                .contains("\"pandoc_version\":\"3.14\"")
        );
    }

    #[test]
    fn a_panic_becomes_a_code_and_does_not_unwind() {
        let output = guarded(|| panic!("boom"));
        assert_eq!(output.code, CODE_PANIC);
        assert_eq!(
            error_text(&output.data),
            "Weavon stopped on an internal error: boom"
        );
    }
}
