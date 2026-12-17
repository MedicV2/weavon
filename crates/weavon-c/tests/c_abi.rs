//! Tests of the C ABI through the exported functions, and a C99 build of
//! `weavon.h`.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;

use weavon_c::{
    WEAVON_ERR_CANCELLED, WEAVON_ERR_CONVERT, WEAVON_ERR_INVALID_ARG, WEAVON_ERR_TIMEOUT,
    WEAVON_ERR_UTF8, WEAVON_MODE_COMPAT_PANDOC_3_13, WEAVON_MODE_NATIVE, WEAVON_OK, WeavonResult,
    weavon_cancel_token_cancel, weavon_cancel_token_free, weavon_cancel_token_is_cancelled,
    weavon_cancel_token_new, weavon_chunk, weavon_convert, weavon_convert_ex,
    weavon_convert_options_default, weavon_convert_with_options, weavon_diff, weavon_lint,
    weavon_list_input_formats, weavon_list_output_formats, weavon_result_free, weavon_version,
};

/// The parts of a result, copied before the result is released.
#[derive(Debug)]
struct Taken {
    status: i32,
    data: Vec<u8>,
    error: Option<String>,
}

impl Taken {
    fn text(&self) -> String {
        assert_eq!(self.status, WEAVON_OK, "error: {:?}", self.error);
        String::from_utf8(self.data.clone()).unwrap()
    }
}

/// Copies a result, checks its invariants and releases it.
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn take(mut result: WeavonResult) -> Taken {
    let data = if result.data.is_null() {
        Vec::new()
    } else {
        // SAFETY: a result with data holds `len + 1` bytes from `success`.
        let bytes = unsafe { std::slice::from_raw_parts(result.data, result.len + 1) };
        assert_eq!(bytes[result.len], 0, "data[len] must be 0");
        bytes[..result.len].to_vec()
    };
    let error = (!result.error.is_null()).then(|| {
        // SAFETY: `failure` made the error from a `CString`.
        unsafe { CStr::from_ptr(result.error) }
            .to_str()
            .unwrap()
            .to_owned()
    });
    let status = result.status;
    if status == WEAVON_OK {
        assert!(!result.data.is_null() && error.is_none());
    } else {
        assert!(result.data.is_null() && result.len == 0 && error.is_some());
    }
    // SAFETY: the result came from this library.
    unsafe { weavon_result_free(&raw mut result) };
    assert!(result.data.is_null() && result.len == 0 && result.error.is_null());
    Taken {
        status,
        data,
        error,
    }
}

fn c(text: &str) -> CString {
    CString::new(text).unwrap()
}

fn opt(text: &Option<CString>) -> *const c_char {
    text.as_ref().map_or(ptr::null(), |text| text.as_ptr())
}

#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn convert(input: &[u8], from: Option<&str>, to: &str, mode: i32) -> Taken {
    let (from, to) = (from.map(c), c(to));
    // SAFETY: the pointers come from live slices and C strings.
    take(unsafe { weavon_convert(input.as_ptr(), input.len(), opt(&from), to.as_ptr(), mode) })
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn version_matches_the_crate_version() {
    // SAFETY: `weavon_version` returns a static C string.
    let version = unsafe { CStr::from_ptr(weavon_version()) };
    assert_eq!(version.to_str().unwrap(), weavon::WEAVON_VERSION);
    assert_eq!(weavon_version(), weavon_version());
}

#[test]
fn markdown_becomes_html() {
    let taken = convert(b"# Title\n\nSome *text*.\n", Some("markdown"), "html", 0);
    let html = taken.text();
    assert!(html.contains("<h1 id=\"title\">Title</h1>"), "{html}");
    assert!(html.contains("<em>text</em>"), "{html}");
}

#[test]
fn callouts_are_asides_in_native_mode_and_divs_in_compat_mode() {
    let input = b"::: {.callout kind=warning}\nCareful.\n:::\n";
    let native = convert(input, Some("markdown"), "html", WEAVON_MODE_NATIVE).text();
    assert!(native.contains("<aside"), "{native}");
    let compat = convert(
        input,
        Some("markdown"),
        "html",
        WEAVON_MODE_COMPAT_PANDOC_3_13,
    )
    .text();
    assert!(compat.contains("<div class=\"callout\""), "{compat}");
    assert!(!compat.contains("<aside"), "{compat}");
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn a_null_input_with_length_zero_is_empty() {
    let to = c("html");
    for mode in [WEAVON_MODE_NATIVE, WEAVON_MODE_COMPAT_PANDOC_3_13] {
        // SAFETY: a null input with length 0 is permitted.
        let result = unsafe { weavon_convert(ptr::null(), 0, ptr::null(), to.as_ptr(), mode) };
        let taken = take(result);
        assert_eq!(taken.status, WEAVON_OK, "{:?}", taken.error);
        assert!(taken.data.is_empty());
    }
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn a_null_input_with_a_length_is_an_invalid_argument() {
    let to = c("html");
    // SAFETY: the function rejects the null input before it reads it.
    let result = unsafe { weavon_convert(ptr::null(), 5, ptr::null(), to.as_ptr(), 0) };
    let taken = take(result);
    assert_eq!(taken.status, WEAVON_ERR_INVALID_ARG);
    assert!(taken.error.unwrap().contains("input is NULL"));
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn a_null_to_and_an_unknown_mode_are_invalid_arguments() {
    let input = b"text";
    // SAFETY: the pointers come from a live slice, and `to` is null.
    let result =
        unsafe { weavon_convert(input.as_ptr(), input.len(), ptr::null(), ptr::null(), 0) };
    assert_eq!(take(result).status, WEAVON_ERR_INVALID_ARG);
    for mode in [-1, 2, i32::MAX] {
        assert_eq!(
            convert(input, None, "html", mode).status,
            WEAVON_ERR_INVALID_ARG
        );
    }
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn invalid_utf8_is_a_utf8_error() {
    let to = c("html");
    let from = [0xFF_u8, 0xFE, 0];
    let input = b"text";
    // SAFETY: `from` is a NUL-terminated byte string.
    let result = unsafe {
        weavon_convert(
            input.as_ptr(),
            input.len(),
            from.as_ptr().cast(),
            to.as_ptr(),
            0,
        )
    };
    let taken = take(result);
    assert_eq!(taken.status, WEAVON_ERR_UTF8);
    assert!(taken.error.unwrap().contains("from"));
    let bad_input = convert(b"caf\xE9\n", Some("markdown"), "html", 0);
    assert_eq!(bad_input.status, WEAVON_ERR_UTF8, "{:?}", bad_input.error);
    let err = bad_input.error.unwrap();
    assert!(
        !err.contains("in  at"),
        "double space in UTF-8 error: {err}"
    );
    assert!(
        err.starts_with("UTF-8 decoding error at byte offset 3 (e9)."),
        "{err}"
    );
}

#[test]
fn realistic_html_nesting_depth_succeeds_while_stack_bombs_stop_safely() {
    let html = format!("{}<p>deep</p>{}", "<div>".repeat(80), "</div>".repeat(80));
    let md = convert(
        html.as_bytes(),
        Some("html"),
        "markdown",
        WEAVON_MODE_NATIVE,
    )
    .text();
    assert!(md.contains("deep"), "{md}");
    let bomb = format!("{}x\n", "> ".repeat(1_000));
    let res = convert(
        bomb.as_bytes(),
        Some("markdown"),
        "html",
        WEAVON_MODE_NATIVE,
    );
    assert_ne!(res.status, weavon_c::WEAVON_ERR_PANIC, "{:?}", res.error);
}

#[test]
fn unknown_formats_are_conversion_errors() {
    let taken = convert(b"text", Some("no-such-reader"), "html", 0);
    assert_eq!(taken.status, WEAVON_ERR_CONVERT);
    assert!(!taken.error.unwrap().is_empty());
    assert_eq!(
        convert(b"text", Some("markdown"), "no-such-writer", 0).status,
        WEAVON_ERR_CONVERT
    );
}

#[test]
fn html_input_is_sniffed_in_native_mode() {
    let input = b"<!DOCTYPE html>\n<html><body><h2>Hello</h2><p>World</p></body></html>\n";
    let markdown = convert(input, None, "markdown", WEAVON_MODE_NATIVE).text();
    assert!(markdown.contains("## Hello"), "{markdown}");
    assert!(!markdown.contains("<h2>"), "{markdown}");
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn main_content_and_clean_give_llm_markdown() {
    let input = b"<html><body><nav><a href=\"/\">Home</a> <a href=\"/menu\">Menu</a></nav>\
        <main><h1>Article</h1><p>Body <a href=\"/doc\">text</a>.</p></main></body></html>";
    let (from, to, base) = (c("html"), c("llm-markdown"), c("https://example.com/a/"));
    // SAFETY: the pointers come from a live slice and C strings.
    let result = unsafe {
        weavon_convert_with_options(
            input.as_ptr(),
            input.len(),
            from.as_ptr(),
            to.as_ptr(),
            WEAVON_MODE_NATIVE,
            1,
            1,
            base.as_ptr(),
        )
    };
    let markdown = take(result).text();
    assert!(markdown.contains("# Article"), "{markdown}");
    assert!(markdown.contains("https://example.com/doc"), "{markdown}");
    assert!(!markdown.contains("Menu"), "{markdown}");
    assert!(!markdown.contains('<'), "{markdown}");
}

#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn diff(old: &[u8], new: &[u8], to: &str, author: Option<&str>) -> Taken {
    let (from, to, author) = (c("markdown"), c(to), author.map(c));
    // SAFETY: the pointers come from live slices and C strings.
    take(unsafe {
        weavon_diff(
            old.as_ptr(),
            old.len(),
            from.as_ptr(),
            new.as_ptr(),
            new.len(),
            from.as_ptr(),
            to.as_ptr(),
            opt(&author),
        )
    })
}

const OLD: &[u8] = b"# Plan\n\nThe quick brown fox.\n\nRemoved paragraph.\n";
const NEW: &[u8] = b"# Plan\n\nThe slow brown fox.\n";

#[test]
fn diff_gives_criticmarkup() {
    let text = diff(OLD, NEW, "criticmarkup", None).text();
    assert!(text.contains("The {~~quick~>slow~~} brown fox."), "{text}");
    assert!(text.contains("{--Removed paragraph.--}"), "{text}");
}

#[test]
fn diff_gives_docx_with_tracked_changes() {
    let taken = diff(OLD, NEW, "docx", Some("Ann"));
    assert_eq!(taken.status, WEAVON_OK, "{:?}", taken.error);
    assert!(taken.data.starts_with(b"PK\x03\x04"));
    let document = zip_entry(&taken.data, "word/document.xml");
    assert!(document.contains("<w:ins "), "{document}");
    assert!(document.contains("<w:del "), "{document}");
    assert!(document.contains("w:author=\"Ann\""), "{document}");
}

#[test]
fn diff_rejects_an_unknown_format() {
    assert_eq!(
        diff(OLD, NEW, "no-such-format", None).status,
        WEAVON_ERR_INVALID_ARG
    );
}

/// Checks the start and the end of a PDF 1.7 file.
fn assert_pdf(taken: &Taken) {
    assert_eq!(taken.status, WEAVON_OK, "{:?}", taken.error);
    assert!(taken.data.starts_with(b"%PDF-1.7"));
    assert!(taken.data.ends_with(b"%%EOF\n"));
    // The engine writes a tagged PDF (PDF/UA) with compressed page content.
    let text = String::from_utf8_lossy(&taken.data);
    assert!(
        text.contains("/MarkInfo << /Marked true >>"),
        "no /MarkInfo"
    );
    assert!(text.contains("/StructTreeRoot "), "no /StructTreeRoot");
    assert!(
        text.contains("/Filter /FlateDecode"),
        "no compressed stream"
    );
}

/// Extracts the text of an embedded PDF through the native C ABI reader.
fn pdf_text(pdf: &[u8]) -> String {
    convert(pdf, Some("pdf"), "markdown", WEAVON_MODE_NATIVE).text()
}

#[test]
fn native_mode_writes_pdf_with_the_embedded_engine() {
    let taken = convert(b"# Title\n\nHello PDF.\n", Some("markdown"), "pdf", 0);
    assert_pdf(&taken);
    assert!(pdf_text(&taken.data).contains("Hello PDF."));
    assert_pdf(&convert(
        b"<html><body><p>Sniffed.</p></body></html>",
        None,
        "pdf",
        0,
    ));
}

#[test]
fn compat_mode_does_not_know_the_pdf_writer() {
    let taken = convert(
        b"Hello\n",
        Some("markdown"),
        "pdf",
        WEAVON_MODE_COMPAT_PANDOC_3_13,
    );
    assert_eq!(taken.status, WEAVON_ERR_CONVERT);
    assert!(taken.error.unwrap().contains("pdf"));
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn native_mode_reads_pdf_input_and_compat_mode_rejects_it() {
    let source = b"# Title\n\nHello *world* paragraph.\n\n- one\n- two\n";
    let pdf = convert(source, Some("markdown"), "pdf", WEAVON_MODE_NATIVE);
    assert_pdf(&pdf);
    let expected = "# Title\n\nHello *world* paragraph.\n\n- one\n- two\n";
    for from in [Some("pdf"), None] {
        let markdown = convert(&pdf.data, from, "markdown", WEAVON_MODE_NATIVE).text();
        assert_eq!(markdown, expected, "{from:?}");
    }
    let from = c("pdf");
    // SAFETY: the pointers come from a live slice and a C string.
    let result = unsafe {
        weavon_chunk(
            pdf.data.as_ptr(),
            pdf.data.len(),
            from.as_ptr(),
            512,
            0,
            0,
            0,
        )
    };
    let chunks = take(result).text();
    assert!(chunks.contains("\"heading_path\":[\"Title\"]"), "{chunks}");
    let taken = convert(
        &pdf.data,
        Some("pdf"),
        "markdown",
        WEAVON_MODE_COMPAT_PANDOC_3_13,
    );
    assert_eq!(taken.status, WEAVON_ERR_CONVERT);
    assert_eq!(
        taken.error.as_deref(),
        Some("Unknown input format 'pdf'\nPandoc can convert to PDF, but not from PDF.")
    );
}

#[test]
fn diff_gives_a_redline_pdf() {
    let taken = diff(OLD, NEW, "pdf", Some("Ann"));
    assert_pdf(&taken);
    let text = pdf_text(&taken.data);
    assert!(text.contains("quick") && text.contains("slow"), "{text}");
}

/// Returns one entry of a ZIP archive as text.
fn zip_entry(bytes: &[u8], name: &str) -> String {
    let limits = weavon_archive::zip::ArchiveLimits::default();
    let mut archive = weavon_archive::zip::Archive::open(bytes, limits).unwrap();
    String::from_utf8(archive.read(name).unwrap().unwrap()).unwrap()
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn chunk_gives_json_lines() {
    let input = b"# One\n\nFirst section text.\n\n# Two\n\nSecond section text.\n";
    let from = c("markdown");
    // SAFETY: the pointers come from a live slice and a C string.
    let result = unsafe { weavon_chunk(input.as_ptr(), input.len(), from.as_ptr(), 512, 0, 0, 0) };
    let text = take(result).text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    for (line, heading) in lines.iter().zip(["One", "Two"]) {
        assert!(line.starts_with('{') && line.ends_with('}'), "{line}");
        assert!(
            line.contains(&format!("\"heading_path\":[\"{heading}\"]")),
            "{line}"
        );
    }
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn lint_gives_sarif() {
    let input = b"# Title\n\n### Skipped level\n\n![](image.png)\n";
    let (from, format) = (c("markdown"), c("sarif"));
    // SAFETY: the pointers come from a live slice and C strings.
    let result =
        unsafe { weavon_lint(input.as_ptr(), input.len(), from.as_ptr(), format.as_ptr()) };
    let sarif = take(result).text();
    assert!(
        sarif.starts_with('{') && sarif.trim_end().ends_with('}'),
        "{sarif}"
    );
    assert!(sarif.contains("\"version\":\"2.1.0\""), "{sarif}");
    assert!(sarif.contains("sarif-2.1.0.json"), "{sarif}");
    assert!(sarif.contains("\"ruleId\":\"W001\""), "{sarif}");
    assert!(sarif.contains("\"ruleId\":\"W002\""), "{sarif}");
    assert!(sarif.contains("\"uri\":\"input\""), "{sarif}");
    // SAFETY: as above, with an unknown format name.
    let bad = c("xml");
    let result = unsafe { weavon_lint(input.as_ptr(), input.len(), from.as_ptr(), bad.as_ptr()) };
    assert_eq!(take(result).status, WEAVON_ERR_INVALID_ARG);
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn free_accepts_a_zeroed_result_a_null_pointer_and_a_second_call() {
    let mut zeroed = WeavonResult {
        status: 0,
        data: ptr::null_mut(),
        len: 0,
        error: ptr::null_mut(),
    };
    // SAFETY: a result with null buffers and a null pointer are no-ops.
    unsafe {
        weavon_result_free(&raw mut zeroed);
        weavon_result_free(ptr::null_mut());
    }
    for status in [WEAVON_OK, WEAVON_ERR_CONVERT] {
        let to = c(if status == WEAVON_OK {
            "html"
        } else {
            "no-such-writer"
        });
        let input = b"# Hello\n";
        // SAFETY: the pointers come from a live slice and a C string.
        let mut result =
            unsafe { weavon_convert(input.as_ptr(), input.len(), ptr::null(), to.as_ptr(), 0) };
        assert_eq!(result.status, status);
        // SAFETY: the first call releases the buffers and clears the fields,
        // so the second call on the same result is a no-op.
        unsafe {
            weavon_result_free(&raw mut result);
            weavon_result_free(&raw mut result);
        }
        assert!(result.data.is_null() && result.len == 0 && result.error.is_null());
    }
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn each_entry_point_rejects_an_input_above_the_limit() {
    let limit = usize::try_from(weavon_core::Limits::restricted().max_input_size).unwrap();
    let large = vec![b'a'; limit + 1];
    let small = b"a\n";
    let (html, markdown, json) = (c("html"), c("markdown"), c("json"));
    // SAFETY: the pointers come from live slices and C strings.
    let results = unsafe {
        [
            weavon_convert(
                large.as_ptr(),
                large.len(),
                markdown.as_ptr(),
                html.as_ptr(),
                0,
            ),
            weavon_convert_ex(
                large.as_ptr(),
                large.len(),
                markdown.as_ptr(),
                html.as_ptr(),
                ptr::null(),
            ),
            weavon_diff(
                large.as_ptr(),
                large.len(),
                markdown.as_ptr(),
                small.as_ptr(),
                small.len(),
                markdown.as_ptr(),
                html.as_ptr(),
                ptr::null(),
            ),
            weavon_diff(
                small.as_ptr(),
                small.len(),
                markdown.as_ptr(),
                large.as_ptr(),
                large.len(),
                markdown.as_ptr(),
                html.as_ptr(),
                ptr::null(),
            ),
            weavon_chunk(large.as_ptr(), large.len(), markdown.as_ptr(), 100, 0, 0, 0),
            weavon_lint(
                large.as_ptr(),
                large.len(),
                markdown.as_ptr(),
                json.as_ptr(),
            ),
        ]
    };
    for result in results {
        let taken = take(result);
        assert_eq!(taken.status, WEAVON_ERR_INVALID_ARG, "{:?}", taken.error);
        assert!(taken.error.unwrap().contains("limit"));
    }
}

#[test]
fn a_call_from_a_small_stack_thread_does_not_overflow() {
    // A C host thread can have a stack of 256 KiB. The work runs on a
    // thread of its own, so a deep input does not overflow that stack.
    let nested = format!("{}x\n", "> ".repeat(64));
    let taken = std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(move || convert(nested.as_bytes(), Some("markdown"), "html", 0))
        .unwrap()
        .join()
        .unwrap();
    assert_ne!(
        taken.status,
        weavon_c::WEAVON_ERR_PANIC,
        "{:?}",
        taken.error
    );
    let shallow = std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(|| convert(b"> > x\n", Some("markdown"), "html", 0))
        .unwrap()
        .join()
        .unwrap();
    assert!(shallow.text().contains("<blockquote>"));
}

#[test]
fn an_empty_output_still_has_a_terminating_zero() {
    let taken = convert(b"", Some("markdown"), "markdown", WEAVON_MODE_NATIVE);
    assert_eq!(taken.status, WEAVON_OK);
    assert!(taken.data.is_empty());
}

#[test]
fn list_input_formats_matches_registry_per_mode() {
    let compat_text = take(weavon_list_input_formats(WEAVON_MODE_COMPAT_PANDOC_3_13)).text();
    assert!(compat_text.ends_with('\n'));
    let compat: Vec<&str> = compat_text.lines().collect();
    assert_eq!(compat.len(), 52, "{compat:?}");
    assert!(compat.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(compat.contains(&"markdown"));
    assert!(compat.contains(&"html"));
    assert!(compat.contains(&"docx"));
    assert!(!compat.contains(&"obsidian"));
    assert!(!compat.contains(&"pdf"));
    for name in &compat {
        assert!(
            weavon::formats::reader_with_mode(name, weavon::CompatMode::Pandoc3_14).is_some(),
            "missing compat reader for {name}"
        );
    }

    let native_text = take(weavon_list_input_formats(WEAVON_MODE_NATIVE)).text();
    assert!(native_text.ends_with('\n'));
    let native: Vec<&str> = native_text.lines().collect();
    assert!(native.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(native.contains(&"obsidian"));
    assert!(native.contains(&"pdf"));
    for name in &compat {
        assert!(native.contains(name), "native missing compat input {name}");
    }
    for name in &native {
        assert!(
            weavon::formats::reader_with_mode(name, weavon::CompatMode::Native).is_some(),
            "missing native reader for {name}"
        );
    }

    for mode in [-1, 2, i32::MAX] {
        let taken = take(weavon_list_input_formats(mode));
        assert_eq!(taken.status, WEAVON_ERR_INVALID_ARG);
    }
}

#[test]
fn list_output_formats_matches_registry_per_mode() {
    let compat_text = take(weavon_list_output_formats(WEAVON_MODE_COMPAT_PANDOC_3_13)).text();
    assert!(compat_text.ends_with('\n'));
    let compat: Vec<&str> = compat_text.lines().collect();
    // 77 <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> CLI output formats minus "pdf" (C ABI sandbox has no external PDF engine).
    assert_eq!(compat.len(), 76, "{compat:?}");
    assert!(compat.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(compat.contains(&"html"));
    assert!(compat.contains(&"docx"));
    assert!(compat.contains(&"markdown"));
    assert!(!compat.contains(&"pdf"));
    assert!(!compat.contains(&"llm-markdown"));
    for name in &compat {
        assert!(
            weavon::formats::writer_with_mode(name, weavon::CompatMode::Pandoc3_14).is_some(),
            "missing compat writer for {name}"
        );
    }

    let native_text = take(weavon_list_output_formats(WEAVON_MODE_NATIVE)).text();
    assert!(native_text.ends_with('\n'));
    let native: Vec<&str> = native_text.lines().collect();
    assert!(native.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(native.contains(&"pdf"));
    assert!(native.contains(&"llm-markdown"));
    assert!(native.contains(&"docusaurus-mdx"));
    for name in &compat {
        assert!(native.contains(name), "native missing compat output {name}");
    }
    for name in &native {
        assert!(
            *name == "pdf"
                || weavon::formats::writer_with_mode(name, weavon::CompatMode::Native).is_some(),
            "missing native writer for {name}"
        );
    }

    for mode in [-1, 2, i32::MAX] {
        let taken = take(weavon_list_output_formats(mode));
        assert_eq!(taken.status, WEAVON_ERR_INVALID_ARG);
    }
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn cancel_token_null_safety_and_lifecycle() {
    // SAFETY: null pointers are documented no-ops.
    unsafe {
        weavon_cancel_token_cancel(ptr::null_mut());
        assert_eq!(weavon_cancel_token_is_cancelled(ptr::null()), 0);
        weavon_cancel_token_free(ptr::null_mut());
    }

    let token = weavon_cancel_token_new();
    assert!(!token.is_null());
    // SAFETY: `token` came from `weavon_cancel_token_new` and is still live.
    unsafe {
        assert_eq!(weavon_cancel_token_is_cancelled(token), 0);
        weavon_cancel_token_cancel(token);
        assert_eq!(weavon_cancel_token_is_cancelled(token), 1);
        // Repeated cancellation is idempotent.
        weavon_cancel_token_cancel(token);
        assert_eq!(weavon_cancel_token_is_cancelled(token), 1);
        weavon_cancel_token_free(token);
    }
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn convert_ex_stops_when_pre_cancelled_or_with_active_token() {
    let input = b"# Title\n\nBody text.\n";
    let (from, to_html, to_pdf) = (c("markdown"), c("html"), c("pdf"));
    let token = weavon_cancel_token_new();
    assert!(!token.is_null());

    // Active token with generous timeout succeeds for both HTML and PDF.
    let mut active_opts = weavon_convert_options_default();
    active_opts.timeout_ms = 30_000;
    active_opts.cancel_token = token;
    // SAFETY: pointers come from live buffers, C strings, and a live token.
    let ok_html = take(unsafe {
        weavon_convert_ex(
            input.as_ptr(),
            input.len(),
            from.as_ptr(),
            to_html.as_ptr(),
            &active_opts,
        )
    });
    assert!(ok_html.text().contains("<h1 id=\"title\">Title</h1>"));

    // SAFETY: as above.
    let ok_pdf = take(unsafe {
        weavon_convert_ex(
            input.as_ptr(),
            input.len(),
            from.as_ptr(),
            to_pdf.as_ptr(),
            &active_opts,
        )
    });
    assert_pdf(&ok_pdf);

    // Pre-cancelled token stops immediately for HTML, PDF, and when combined with timeout_ms.
    // SAFETY: `token` is live.
    unsafe { weavon_cancel_token_cancel(token) };
    for (to, timeout_ms) in [(&to_html, 0), (&to_html, 1), (&to_pdf, 0)] {
        let mut opts = weavon_convert_options_default();
        opts.timeout_ms = timeout_ms;
        opts.cancel_token = token;
        // SAFETY: pointers come from live buffers, C strings, and a live token.
        let taken = take(unsafe {
            weavon_convert_ex(
                input.as_ptr(),
                input.len(),
                from.as_ptr(),
                to.as_ptr(),
                &opts,
            )
        });
        assert_eq!(taken.status, WEAVON_ERR_CANCELLED, "{:?}", taken.error);
        assert!(taken.error.unwrap().contains("cancelled"));
    }

    // Argument validation still runs before conversion when a token is passed.
    let mut bad_opts = weavon_convert_options_default();
    bad_opts.cancel_token = token;
    // SAFETY: `to` is null and rejected before reading.
    let bad = take(unsafe {
        weavon_convert_ex(
            input.as_ptr(),
            input.len(),
            from.as_ptr(),
            ptr::null(),
            &bad_opts,
        )
    });
    assert_eq!(bad.status, WEAVON_ERR_INVALID_ARG);

    // SAFETY: all calls using `token` have returned.
    unsafe { weavon_cancel_token_free(token) };
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn convert_ex_observes_timeout_and_cross_thread_cancel() {
    // A multi-page Markdown input takes long enough to render to embedded PDF
    // that a 1 ms timeout and a cross-thread cancel trigger reliably.
    let mut big = String::with_capacity(500_000);
    for i in 0..2_000 {
        big.push_str(&format!(
            "## Section {i}\n\nParagraph {i} with *emphasis*, **strong**, and `code` text.\n\n"
        ));
    }
    let input = big.as_bytes();
    let (from, to_pdf) = (c("markdown"), c("pdf"));

    let mut timeout_opts = weavon_convert_options_default();
    timeout_opts.timeout_ms = 1;
    // SAFETY: pointers come from live buffers and C strings.
    let timed_out = take(unsafe {
        weavon_convert_ex(
            input.as_ptr(),
            input.len(),
            from.as_ptr(),
            to_pdf.as_ptr(),
            &timeout_opts,
        )
    });
    assert_eq!(
        timed_out.status, WEAVON_ERR_TIMEOUT,
        "{:?}",
        timed_out.error
    );
    assert!(timed_out.error.unwrap().contains("deadline"));

    let token = weavon_cancel_token_new();
    assert!(!token.is_null());
    let token_addr = token as usize;
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1));
        // SAFETY: `token` remains alive until after `canceller.join()` below.
        unsafe { weavon_cancel_token_cancel(token_addr as *mut weavon_c::WeavonCancelToken) };
    });
    let mut cancel_opts = weavon_convert_options_default();
    cancel_opts.cancel_token = token;
    // SAFETY: pointers come from live buffers, C strings, and a live token.
    let cancelled = take(unsafe {
        weavon_convert_ex(
            input.as_ptr(),
            input.len(),
            from.as_ptr(),
            to_pdf.as_ptr(),
            &cancel_opts,
        )
    });
    canceller.join().unwrap();
    // SAFETY: both threads are done with `token`.
    unsafe { weavon_cancel_token_free(token) };
    assert_eq!(
        cancelled.status, WEAVON_ERR_CANCELLED,
        "{:?}",
        cancelled.error
    );
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn convert_ex_validates_struct_size_bounds() {
    let input = b"# Title\n";
    let (from, to) = (c("markdown"), c("html"));
    let full_size = std::mem::size_of::<weavon_c::WeavonConvertOptions>();
    let align = std::mem::align_of::<weavon_c::WeavonConvertOptions>();

    // Zero-initialized struct_size == 0 and exact full_size both succeed.
    for valid_size in [0, full_size] {
        let mut opts = weavon_convert_options_default();
        opts.struct_size = valid_size;
        // SAFETY: `opts` is a full `WeavonConvertOptions` buffer.
        let taken = take(unsafe {
            weavon_convert_ex(
                input.as_ptr(),
                input.len(),
                from.as_ptr(),
                to.as_ptr(),
                &opts,
            )
        });
        assert_eq!(
            taken.status, WEAVON_OK,
            "valid_size={valid_size}: {:?}",
            taken.error
        );
        assert!(taken.text().contains("<h1"));
    }

    // Forward-compatible larger aligned struct_size also succeeds.
    #[repr(C)]
    struct ExtendedOptions {
        base: weavon_c::WeavonConvertOptions,
        extra: usize,
    }
    let mut ext = ExtendedOptions {
        base: weavon_convert_options_default(),
        extra: 0,
    };
    ext.base.struct_size = std::mem::size_of::<ExtendedOptions>();
    // SAFETY: `ext` starts with `WeavonConvertOptions` and is larger and aligned.
    let taken_ext = take(unsafe {
        weavon_convert_ex(
            input.as_ptr(),
            input.len(),
            from.as_ptr(),
            to.as_ptr(),
            (&raw const ext).cast::<weavon_c::WeavonConvertOptions>(),
        )
    });
    assert_eq!(taken_ext.status, WEAVON_OK, "{:?}", taken_ext.error);

    // Partial smaller non-zero sizes (including 16) and misaligned/oversized sizes fail.
    for bad_size in [1, 8, 16, 24, 32, full_size - 1, full_size + 1, 4096 + align] {
        let mut opts = weavon_convert_options_default();
        opts.struct_size = bad_size;
        // SAFETY: `opts` is a full buffer, and invalid sizes are rejected before field reads.
        let taken = take(unsafe {
            weavon_convert_ex(
                input.as_ptr(),
                input.len(),
                from.as_ptr(),
                to.as_ptr(),
                &opts,
            )
        });
        assert_eq!(
            taken.status, WEAVON_ERR_INVALID_ARG,
            "expected invalid arg for bad_size={bad_size}, got {:?}",
            taken
        );
    }
}

/// Returns the folder of the build output, for example `target/debug`.
fn build_dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.parent().and_then(Path::parent).unwrap().to_path_buf()
}

fn cc_available() -> bool {
    Command::new("cc")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

const SMOKE_C: &str = r##"#include "weavon.h"

#include <stdio.h>
#include <string.h>

int main(void) {
    static const char input[] = "# Hello\n";
    WeavonResult zeroed;
    WeavonResult result;
    WeavonCancelToken *token;
    WeavonConvertOptions opts;
    WeavonDocumentOptions doc;
    memset(&zeroed, 0, sizeof zeroed);
    weavon_result_free(&zeroed);
    weavon_result_free(NULL);
    if (strlen(weavon_version()) == 0) {
        return 1;
    }
    result = weavon_list_input_formats(WEAVON_MODE_NATIVE);
    if (result.status != WEAVON_OK || result.error != NULL ||
        strstr((const char *)result.data, "markdown\n") == NULL ||
        strstr((const char *)result.data, "pdf\n") == NULL) {
        return 5;
    }
    weavon_result_free(&result);
    result = weavon_list_output_formats(WEAVON_MODE_NATIVE);
    if (result.status != WEAVON_OK || result.error != NULL ||
        strstr((const char *)result.data, "html\n") == NULL ||
        strstr((const char *)result.data, "pdf\n") == NULL) {
        return 6;
    }
    weavon_result_free(&result);
    token = weavon_cancel_token_new();
    if (token == NULL || weavon_cancel_token_is_cancelled(token) != 0) {
        return 7;
    }
    weavon_cancel_token_cancel(token);
    if (weavon_cancel_token_is_cancelled(token) != 1) {
        return 8;
    }
    opts = weavon_convert_options_default();
    opts.cancel_token = token;
    result = weavon_convert_ex((const uint8_t *)input, sizeof input - 1,
                               "markdown", "html", &opts);
    if (result.status != WEAVON_ERR_CANCELLED || result.data != NULL || result.error == NULL) {
        return 9;
    }
    weavon_result_free(&result);
    weavon_cancel_token_free(token);
    weavon_cancel_token_free(NULL);
    opts = weavon_convert_options_default();
    opts.standalone = 1;
    opts.table_of_contents = 1;
    result = weavon_convert_ex((const uint8_t *)input, sizeof input - 1,
                               "markdown", "html", &opts);
    if (result.status != WEAVON_OK || result.error != NULL ||
        strstr((const char *)result.data, "<!DOCTYPE html>") == NULL ||
        strstr((const char *)result.data, "content=\"weavon ") == NULL) {
        weavon_result_free(&result);
        return 10;
    }
    weavon_result_free(&result);
    result = weavon_convert((const uint8_t *)input, sizeof input - 1, "markdown", "html",
                            WEAVON_MODE_NATIVE);
    if (result.status != WEAVON_OK || result.error != NULL ||
        strstr((const char *)result.data, "<h1") == NULL ||
        strlen((const char *)result.data) != result.len) {
        return 2;
    }
    weavon_result_free(&result);
    /* A second call on the same result is a no-op. */
    weavon_result_free(&result);
    if (result.data != NULL || result.len != 0 || result.error != NULL) {
        return 4;
    }
    result = weavon_convert(NULL, 3, NULL, "html", WEAVON_MODE_NATIVE);
    if (result.status != WEAVON_ERR_INVALID_ARG || result.data != NULL || result.error == NULL) {
        return 3;
    }
    weavon_result_free(&result);
    doc = weavon_document_options_default();
    doc.from = "markdown";
    doc.source = "a.md";
    result = weavon_inspect((const uint8_t *)input, sizeof input - 1, &doc);
    if (result.status != WEAVON_OK ||
        strstr((const char *)result.data, "\"address\":\"a.md#b1\"") == NULL) {
        return 11;
    }
    weavon_result_free(&result);
    result = weavon_extract((const uint8_t *)input, sizeof input - 1, "b1", 4000, 0, &doc);
    if (result.status != WEAVON_OK ||
        strstr((const char *)result.data, "\"address\":\"a.md#b1\"") == NULL) {
        return 12;
    }
    weavon_result_free(&result);
    printf("ok %s\n", weavon_version());
    return 0;
}
"##;

/// Builds a C99 program against `weavon.h` with all warnings as errors, and
/// links and runs it against `libweavon_c.a`.
#[test]
fn the_header_compiles_as_strict_c99() {
    if !cc_available() {
        if cfg!(unix) {
            panic!("cc is not on PATH; a C compiler is required for the C99 check.");
        }
        eprintln!("cc is not on PATH: the C99 check did not run.");
        return;
    }
    let include = Path::new(env!("CARGO_MANIFEST_DIR")).join("include");
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("weavon-c-smoke");
    std::fs::create_dir_all(&work).unwrap();
    let source = work.join("smoke.c");
    std::fs::write(&source, SMOKE_C).unwrap();
    let object = work.join("smoke.o");
    let compile = Command::new("cc")
        .args(["-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-c"])
        .arg("-I")
        .arg(&include)
        .arg(&source)
        .arg("-o")
        .arg(&object)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    if cfg!(windows) {
        let msvc_lib = build_dir().join("weavon_c.lib");
        assert!(
            msvc_lib.is_file(),
            "{} does not exist; build the static library first with `cargo build -p weavon-c`.",
            msvc_lib.display()
        );
        return;
    }
    let library = build_dir().join("libweavon_c.a");
    assert!(
        library.is_file(),
        "{} does not exist; build the static library first with `cargo build -p weavon-c`.",
        library.display()
    );
    let program = work.join("smoke");
    let mut link = Command::new("cc");
    link.arg(&object).arg(&library).arg("-o").arg(&program);
    // The libraries of `cargo rustc -- --print native-static-libs`.
    if cfg!(target_os = "macos") {
        link.args(["-liconv", "-lm"]);
    } else {
        link.args(["-lgcc_s", "-lutil", "-lrt", "-lpthread", "-ldl", "-lm"]);
    }
    let linked = link.output().unwrap();
    assert!(
        linked.status.success(),
        "{}",
        String::from_utf8_lossy(&linked.stderr)
    );
    let run = Command::new(&program).output().unwrap();
    assert!(run.status.success(), "exit {:?}", run.status.code());
    let stdout = String::from_utf8(run.stdout).unwrap();
    assert_eq!(stdout, format!("ok {}\n", weavon::WEAVON_VERSION));
}

/// Extracts the C quick start from `crates/weavon-c/README.md`, compiles it
/// with strict C99 flags, links against `libweavon_c.a`, and verifies output.
#[test]
fn readme_quickstart_compiles_and_runs_as_strict_c99() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let readme = std::fs::read_to_string(manifest_dir.join("README.md")).unwrap();
    let start = readme
        .find("```c\n")
        .expect("crates/weavon-c/README.md must contain a ```c code block")
        + "```c\n".len();
    let end = readme[start..]
        .find("\n```")
        .expect("unterminated ```c code block")
        + start;
    let source_text = &readme[start..end];

    if !cc_available() {
        eprintln!("cc is not on PATH: the C99 quick start check did not run.");
        return;
    }
    let include = manifest_dir.join("include");
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("weavon-c-readme");
    std::fs::create_dir_all(&work).unwrap();
    let source = work.join("main.c");
    std::fs::write(&source, format!("{source_text}\n")).unwrap();
    let object = work.join("main.o");
    let compile = Command::new("cc")
        .args(["-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-c"])
        .arg("-I")
        .arg(&include)
        .arg(&source)
        .arg("-o")
        .arg(&object)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let library = build_dir().join("libweavon_c.a");
    if !library.is_file() {
        eprintln!(
            "{} does not exist: run `cargo build -p weavon-c` before `cargo test` to link and execute the C quick start.",
            library.display()
        );
        return;
    }
    let program = work.join("convert");
    let mut link = Command::new("cc");
    link.arg(&object).arg(&library).arg("-o").arg(&program);
    if cfg!(target_os = "macos") {
        link.args(["-liconv", "-lm"]);
    } else {
        link.args(["-lgcc_s", "-lutil", "-lrt", "-lpthread", "-ldl", "-lm"]);
    }
    let linked = link.output().unwrap();
    assert!(
        linked.status.success(),
        "{}",
        String::from_utf8_lossy(&linked.stderr)
    );
    let run = Command::new(&program).output().unwrap();
    assert!(
        run.status.success(),
        "exit {:?}: {}",
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8(run.stdout).unwrap();
    assert_eq!(stdout, "<h1 id=\"hello\">Hello</h1>\n");
}
