//! Cancellation of large conversions and document calls through the C ABI.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use std::ffi::{CStr, CString};
use std::fmt::Write as _;
use std::ptr;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use weavon_c::{
    WEAVON_ERR_CANCELLED, WEAVON_OK, WeavonCancelToken, WeavonResult, weavon_cancel_token_cancel,
    weavon_cancel_token_free, weavon_cancel_token_new, weavon_check, weavon_chunk_ex,
    weavon_convert_ex, weavon_convert_options_default, weavon_diff_ex,
    weavon_document_options_default, weavon_extract, weavon_inspect, weavon_result_free,
};

const MAX_LATENCY: Duration = Duration::from_millis(50);
const CANCEL_DELAY: Duration = Duration::from_millis(5);
const MIN_CANCEL_DELAY: Duration = Duration::from_millis(1);
const TIMED_RUNS: u32 = 5;
const MARKDOWN_BYTES: usize = 5_000_000;
const DOCX_PARAGRAPHS: usize = 1_000;
const PDF_PAGES: usize = 200;

static ONE_TIMED_TEST_AT_A_TIME: Mutex<()> = Mutex::new(());

type Outcome = Result<Vec<u8>, (i32, String)>;

#[allow(unsafe_code, reason = "reads and releases a result of the C ABI")]
fn into_outcome(mut result: WeavonResult) -> Outcome {
    let outcome = if result.status == WEAVON_OK {
        assert!(result.error.is_null());
        // SAFETY: a successful result holds `len` output bytes.
        Ok(unsafe { std::slice::from_raw_parts(result.data, result.len) }.to_vec())
    } else {
        assert!(result.data.is_null() && result.len == 0 && !result.error.is_null());
        // SAFETY: a failed result holds an error message made from a `CString`.
        let message = unsafe { CStr::from_ptr(result.error) }.to_str().unwrap();
        Err((result.status, message.to_owned()))
    };
    // SAFETY: the result came from this library and is released once.
    unsafe { weavon_result_free(&raw mut result) };
    assert!(result.data.is_null() && result.error.is_null());
    outcome
}

#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn call(input: &[u8], from: &str, to: &str, token: *const WeavonCancelToken) -> WeavonResult {
    let (from, to) = (CString::new(from).unwrap(), CString::new(to).unwrap());
    let mut options = weavon_convert_options_default();
    options.cancel_token = token;
    // SAFETY: the pointers come from a live slice, live C strings, and a live
    // or null token.
    unsafe {
        weavon_convert_ex(
            input.as_ptr(),
            input.len(),
            from.as_ptr(),
            to.as_ptr(),
            &options,
        )
    }
}

fn convert(input: &[u8], from: &str, to: &str) -> Vec<u8> {
    into_outcome(call(input, from, to, ptr::null())).unwrap()
}

type Call<'a> = &'a dyn Fn(*const WeavonCancelToken) -> WeavonResult;

#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn cancel_latency(call: Call<'_>, mut delay: Duration) -> Duration {
    loop {
        let token = weavon_cancel_token_new();
        assert!(!token.is_null());
        let address = token as usize;
        let canceller = thread::spawn(move || {
            thread::sleep(delay);
            let cancelled_at = Instant::now();
            // SAFETY: the token stays live until the join below.
            unsafe { weavon_cancel_token_cancel(address as *mut WeavonCancelToken) };
            cancelled_at
        });
        let result = call(token);
        let returned_at = Instant::now();
        let cancelled_at = canceller.join().unwrap();
        // SAFETY: both threads are done with the token.
        unsafe { weavon_cancel_token_free(token) };
        match into_outcome(result) {
            Ok(_) if delay > MIN_CANCEL_DELAY => delay /= 2,
            outcome => {
                let (status, message) = outcome.map(|output| output.len()).unwrap_err();
                assert_eq!(status, WEAVON_ERR_CANCELLED, "{message}");
                assert_eq!(message, "The conversion was cancelled.");
                return returned_at.saturating_duration_since(cancelled_at);
            }
        }
    }
}

fn assert_cancel_stops(input: &[u8], from: &str, to: &str) {
    assert_call_stops(&format!("{from} to {to}"), &|token| {
        call(input, from, to, token)
    });
}

fn assert_call_stops(name: &str, call: Call<'_>) {
    cancel_latency(call, CANCEL_DELAY);
    if std::env::var_os("WEAVON_TIMING").is_some() {
        let _alone = ONE_TIMED_TEST_AT_A_TIME
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let started = Instant::now();
        into_outcome(call(ptr::null())).unwrap();
        let full = started.elapsed();
        let mut latencies = Vec::new();
        let mut worst = Duration::ZERO;
        for point in 1..=TIMED_RUNS {
            let latency = cancel_latency(call, full * point / (TIMED_RUNS + 1));
            latencies.push(latency);
            worst = worst.max(latency);
        }
        latencies.sort();
        eprintln!(
            "cancel-latency {name}: full {full:.1?}, latency median {:.1?}, min {:.1?}, max {:.1?}, runs {latencies:.1?}",
            latencies[latencies.len() / 2],
            latencies[0],
            worst,
        );
        assert!(
            worst <= MAX_LATENCY,
            "{name} returned {worst:?} after the cancel"
        );
    }
}

fn push_paragraph(text: &mut String, index: usize) {
    for sentence in 0..3 {
        write!(
            text,
            "Paragraph {index} sentence {sentence} has *emphasis*, **strong text**, \
             `code {sentence}` and a [link](https://example.com/{index}). "
        )
        .unwrap();
    }
    text.push_str("\n\n");
}

fn paragraphs(count: usize) -> String {
    let mut text = String::new();
    for index in 0..count {
        if index % 10 == 0 {
            writeln!(text, "## Part {index}\n").unwrap();
        }
        push_paragraph(&mut text, index);
    }
    text
}

fn markdown_sections(tables: bool) -> Vec<u8> {
    let mut text = String::with_capacity(MARKDOWN_BYTES + 2_000);
    let mut index = 0;
    while text.len() < MARKDOWN_BYTES {
        writeln!(text, "# Section {index}\n").unwrap();
        push_paragraph(&mut text, index);
        write!(
            text,
            "- item with *emphasis*\n- item with `code`\n  - nested item {index}\n\n\
             1. first\n2. second\n\n> A quote with **strong** text in section {index}.\n\n\
             ```rust\nfn section_{index}() -> usize {{\n    {index}\n}}\n```\n\n"
        )
        .unwrap();
        if tables {
            writeln!(
                text,
                "| Name | Value | Note |\n|------|------:|------|\n| a | {index} | *x* |\n| b | 2 | `y` |\n"
            )
            .unwrap();
        }
        index += 1;
    }
    text.into_bytes()
}

fn markdown_5mb() -> &'static [u8] {
    static INPUT: OnceLock<Vec<u8>> = OnceLock::new();
    INPUT.get_or_init(|| markdown_sections(true))
}

fn markdown_5mb_under_the_cell_limit() -> &'static [u8] {
    static INPUT: OnceLock<Vec<u8>> = OnceLock::new();
    INPUT.get_or_init(|| markdown_sections(false))
}

fn pdf_source() -> &'static [u8] {
    static INPUT: OnceLock<Vec<u8>> = OnceLock::new();
    INPUT.get_or_init(|| paragraphs(PDF_PAGES * 12).into_bytes())
}

fn docx_1000_paragraphs() -> &'static [u8] {
    static INPUT: OnceLock<Vec<u8>> = OnceLock::new();
    INPUT.get_or_init(|| convert(paragraphs(DOCX_PARAGRAPHS).as_bytes(), "markdown", "docx"))
}

fn pdf_200_pages() -> &'static [u8] {
    static INPUT: OnceLock<Vec<u8>> = OnceLock::new();
    INPUT.get_or_init(|| {
        let pdf = convert(pdf_source(), "markdown", "pdf");
        let marker = b"/Type /Page /Parent";
        let pages = pdf.windows(marker.len()).filter(|w| w == marker).count();
        assert!(pages >= PDF_PAGES, "the PDF has {pages} pages");
        pdf
    })
}

#[test]
fn markdown_5mb_to_html_stops_on_cancel() {
    assert_cancel_stops(markdown_5mb(), "markdown", "html");
}

#[test]
fn markdown_5mb_to_markdown_stops_on_cancel() {
    assert_cancel_stops(markdown_5mb(), "markdown", "markdown");
}

#[test]
fn markdown_5mb_to_docx_stops_on_cancel() {
    assert_cancel_stops(markdown_5mb_under_the_cell_limit(), "markdown", "docx");
}

#[test]
fn docx_1000_paragraphs_to_markdown_stops_on_cancel() {
    assert_cancel_stops(docx_1000_paragraphs(), "docx", "markdown");
}

#[test]
fn docx_1000_paragraphs_to_html_stops_on_cancel() {
    assert_cancel_stops(docx_1000_paragraphs(), "docx", "html");
}

#[test]
fn docx_1000_paragraphs_to_pdf_stops_on_cancel() {
    assert_cancel_stops(docx_1000_paragraphs(), "docx", "pdf");
}

#[test]
fn markdown_1000_paragraphs_to_docx_stops_on_cancel() {
    assert_cancel_stops(paragraphs(DOCX_PARAGRAPHS).as_bytes(), "markdown", "docx");
}

#[test]
fn pdf_200_pages_to_markdown_stops_on_cancel() {
    assert_cancel_stops(pdf_200_pages(), "pdf", "markdown");
}

#[test]
fn markdown_to_pdf_200_pages_stops_on_cancel() {
    assert_cancel_stops(pdf_source(), "markdown", "pdf");
}

fn document_options(token: *const WeavonCancelToken) -> weavon_c::WeavonDocumentOptions {
    let mut options = weavon_document_options_default();
    options.from = c"markdown".as_ptr();
    options.cancel_token = token;
    options
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn inspect_markdown_5mb_stops_on_cancel() {
    let input = markdown_5mb();
    cancel_latency(
        &|token| {
            // SAFETY: the pointers come from a live slice and live options.
            unsafe { weavon_inspect(input.as_ptr(), input.len(), &document_options(token)) }
        },
        CANCEL_DELAY,
    );
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn extract_markdown_5mb_stops_on_cancel() {
    let input = markdown_5mb();
    cancel_latency(
        &|token| {
            // SAFETY: the pointers come from a live slice and live options.
            unsafe {
                weavon_extract(
                    input.as_ptr(),
                    input.len(),
                    ptr::null(),
                    usize::MAX,
                    0,
                    &document_options(token),
                )
            }
        },
        CANCEL_DELAY,
    );
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn check_markdown_5mb_stops_on_cancel() {
    let input = markdown_5mb();
    cancel_latency(
        &|token| {
            // SAFETY: the pointers come from a live slice and live options.
            unsafe { weavon_check(input.as_ptr(), input.len(), &document_options(token)) }
        },
        CANCEL_DELAY,
    );
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn chunk_markdown_5mb_stops_on_cancel() {
    let input = markdown_5mb();
    assert_call_stops("chunk markdown", &|token| {
        // SAFETY: the pointers come from a live slice and live options.
        unsafe {
            weavon_chunk_ex(
                input.as_ptr(),
                input.len(),
                500,
                50,
                &document_options(token),
            )
        }
    });
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn diff_markdown_1000_paragraphs_stops_on_cancel() {
    let old = paragraphs(DOCX_PARAGRAPHS);
    let new = old.replace("sentence 1", "line 1");
    assert_call_stops("diff markdown", &|token| {
        // SAFETY: the pointers come from live slices, live C strings and a
        // live or null token.
        unsafe {
            weavon_diff_ex(
                old.as_ptr(),
                old.len(),
                c"markdown".as_ptr(),
                new.as_ptr(),
                new.len(),
                c"markdown".as_ptr(),
                c"criticmarkup".as_ptr(),
                ptr::null(),
                0,
                token,
            )
        }
    });
}
