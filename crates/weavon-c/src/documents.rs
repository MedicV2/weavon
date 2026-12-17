use std::ffi::c_char;
use std::ptr;

use weavon::rag::ChunkOptions;

use crate::call::{Failure, check_input, guarded};
use crate::operations::{Control, Document, DocumentRequest, Tool, chunk, diff, run_tool};
use crate::{
    WeavonCancelToken, WeavonResult, bytes_arg, optional_cancel_token, optional_str,
    parse_timeout_deadline, read_options, required_str,
};

/// The read settings and the control of a document call.
///
/// Initialize it with [`weavon_document_options_default`], so that
/// `struct_size` is set. `struct_size` follows the rules of
/// `WeavonConvertOptions.struct_size`.
///
/// In a document call, `input` is null with a length of 0, or points to
/// `input_len` readable bytes. The options pointer is null or
/// points to options whose pointer fields are null or valid. The data does
/// not change during the call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct WeavonDocumentOptions {
    /// The size of this struct in bytes.
    pub struct_size: usize,
    /// The input format, for example `"markdown"`, or null to find the format
    /// from `source` and the input bytes.
    pub from: *const c_char,
    /// The source name in the addresses and the revision, for example
    /// `"report.md"`, or null for `"-"`.
    pub source: *const c_char,
    /// Non-zero: HTML input keeps only the main article.
    pub main_content: i32,
    /// Non-zero: cleans the document for a language model.
    pub clean: i32,
    /// The longest time of the call in milliseconds, or 0 for no limit.
    pub timeout_ms: u64,
    /// A token from [`crate::weavon_cancel_token_new`], or null.
    pub cancel_token: *const WeavonCancelToken,
}

/// Returns the default document options.
#[allow(unsafe_code, reason = "exports an unmangled C ABI symbol")]
// SAFETY: the symbol name is unique in this library, and the signature
// matches `weavon_document_options_default` in `weavon.h`.
#[unsafe(no_mangle)]
pub extern "C" fn weavon_document_options_default() -> WeavonDocumentOptions {
    WeavonDocumentOptions {
        struct_size: std::mem::size_of::<WeavonDocumentOptions>(),
        from: ptr::null(),
        source: ptr::null(),
        main_content: 0,
        clean: 0,
        timeout_ms: 0,
        cancel_token: ptr::null(),
    }
}

/// # Safety
///
/// `input` is null or points to `input_len` readable bytes. `options` is
/// null or points to a [`WeavonDocumentOptions`] whose pointer fields are
/// null or valid. The data does not change during the call.
#[allow(
    unsafe_code,
    reason = "is an unsafe function over raw pointers from the C caller"
)]
unsafe fn document_request<'a>(
    input: *const u8,
    input_len: usize,
    options: *const WeavonDocumentOptions,
) -> Result<DocumentRequest<'a>, Failure> {
    // SAFETY: the caller guarantees the pointer contract of each argument.
    let (opts, input) = unsafe {
        (
            read_options(
                options,
                "WeavonDocumentOptions",
                weavon_document_options_default(),
            )?,
            bytes_arg("input", input, input_len)?,
        )
    };
    // SAFETY: the caller guarantees that the pointer fields are null or valid.
    let (from, source, cancel_token) = unsafe {
        (
            optional_str("from", opts.from)?,
            optional_str("source", opts.source)?,
            optional_cancel_token(opts.cancel_token),
        )
    };
    check_input("input", input)?;
    Ok(DocumentRequest {
        document: Document { input, from },
        source,
        main_content: opts.main_content != 0,
        clean: opts.clean != 0,
        control: Control {
            deadline: parse_timeout_deadline(opts.timeout_ms)?,
            cancel_token,
        },
    })
}

/// Returns the format, the outline and the address of each top-level block
/// of a document, as JSON.
///
/// # Safety
///
/// The pointer rules of [`WeavonDocumentOptions`].
#[allow(
    unsafe_code,
    reason = "exports an unmangled C ABI symbol that takes raw pointers from the C caller"
)]
// SAFETY: the symbol name is unique in this library, and the signature
// matches `weavon_inspect` in `weavon.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_inspect(
    input: *const u8,
    input_len: usize,
    options: *const WeavonDocumentOptions,
) -> WeavonResult {
    guarded(
        // SAFETY: the caller keeps the contract of `document_request`.
        || unsafe { document_request(input, input_len, options) },
        |request| run_tool(&request, Tool::Inspect),
    )
}

/// Returns the text of a document, or of the block at `address`, as JSON.
///
/// `tokens` caps the text, and 0 gives an empty text. `envelope` not 0 puts
/// the text in an untrusted-content envelope.
///
/// # Safety
///
/// The pointer rules of [`WeavonDocumentOptions`]. `address` is null or a
/// NUL-terminated string that does not change during the call.
#[allow(
    unsafe_code,
    reason = "exports an unmangled C ABI symbol that takes raw pointers from the C caller"
)]
// SAFETY: the symbol name is unique in this library, and the signature
// matches `weavon_extract` in `weavon.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_extract(
    input: *const u8,
    input_len: usize,
    address: *const c_char,
    tokens: usize,
    envelope: i32,
    options: *const WeavonDocumentOptions,
) -> WeavonResult {
    guarded(
        || {
            // SAFETY: the caller keeps the contract of this function.
            unsafe {
                Ok((
                    document_request(input, input_len, options)?,
                    optional_str("address", address)?,
                ))
            }
        },
        |(request, address)| {
            let tool = Tool::Extract {
                address,
                tokens,
                envelope: envelope != 0,
            };
            run_tool(&request, tool)
        },
    )
}

/// Checks a document and returns each finding with its address, as JSON.
/// The checks do not read linked files.
///
/// # Safety
///
/// The pointer rules of [`WeavonDocumentOptions`].
#[allow(
    unsafe_code,
    reason = "exports an unmangled C ABI symbol that takes raw pointers from the C caller"
)]
// SAFETY: the symbol name is unique in this library, and the signature
// matches `weavon_check` in `weavon.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_check(
    input: *const u8,
    input_len: usize,
    options: *const WeavonDocumentOptions,
) -> WeavonResult {
    guarded(
        // SAFETY: the caller keeps the contract of `document_request`.
        || unsafe { document_request(input, input_len, options) },
        |request| run_tool(&request, Tool::Check),
    )
}

/// Splits a document into JSON Lines chunks, as `weavon_chunk` does, with
/// the read settings and the control of `options`.
///
/// # Safety
///
/// The pointer rules of [`WeavonDocumentOptions`].
#[allow(
    unsafe_code,
    reason = "exports an unmangled C ABI symbol that takes raw pointers from the C caller"
)]
// SAFETY: the symbol name is unique in this library, and the signature
// matches `weavon_chunk_ex` in `weavon.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_chunk_ex(
    input: *const u8,
    input_len: usize,
    max_tokens: usize,
    overlap_tokens: usize,
    options: *const WeavonDocumentOptions,
) -> WeavonResult {
    guarded(
        // SAFETY: the caller keeps the contract of `document_request`.
        || unsafe { document_request(input, input_len, options) },
        |request| {
            let options = ChunkOptions {
                max_tokens,
                overlap_tokens,
                ..ChunkOptions::default()
            };
            chunk(&request, &options)
        },
    )
}

/// Compares two documents, as `weavon_diff` does, and stops on `cancel_token`
/// or after `timeout_ms` milliseconds (0 is no limit).
///
/// # Safety
///
/// The contract of `weavon_diff`. `cancel_token` is null or a live token.
#[allow(
    unsafe_code,
    reason = "exports an unmangled C ABI symbol that takes raw pointers from the C caller"
)]
// SAFETY: the symbol name is unique in this library, and the signature
// matches `weavon_diff_ex` in `weavon.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn weavon_diff_ex(
    old_input: *const u8,
    old_len: usize,
    old_from: *const c_char,
    new_input: *const u8,
    new_len: usize,
    new_from: *const c_char,
    to: *const c_char,
    author: *const c_char,
    timeout_ms: u64,
    cancel_token: *const WeavonCancelToken,
) -> WeavonResult {
    guarded(
        || {
            // SAFETY: the caller guarantees the pointer contract of each argument.
            let (old_input, old_from, new_input, new_from, to, author, cancel_token) = unsafe {
                (
                    bytes_arg("old_input", old_input, old_len)?,
                    optional_str("old_from", old_from)?,
                    bytes_arg("new_input", new_input, new_len)?,
                    optional_str("new_from", new_from)?,
                    required_str("to", to)?,
                    optional_str("author", author)?,
                    optional_cancel_token(cancel_token),
                )
            };
            check_input("old_input", old_input)?;
            check_input("new_input", new_input)?;
            let control = Control {
                deadline: parse_timeout_deadline(timeout_ms)?,
                cancel_token,
            };
            let old = Document {
                input: old_input,
                from: old_from,
            };
            let new = Document {
                input: new_input,
                from: new_from,
            };
            Ok((old, new, to, author, control))
        },
        |(old, new, to, author, control)| diff(old, new, to, author, &control),
    )
}
