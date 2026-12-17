//! Tests of the document calls of the C ABI.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use std::ffi::{CStr, CString, c_char};
use std::ptr;

use weavon::document_tools::DEFAULT_TOKENS;
use weavon_ast::json::{JsonKind, JsonValue, parse_value};
use weavon_c::{
    WEAVON_ERR_CANCELLED, WEAVON_ERR_INVALID_ARG, WEAVON_ERR_TIMEOUT, WEAVON_OK, WeavonCancelToken,
    WeavonDocumentOptions, WeavonResult, weavon_cancel_token_cancel, weavon_cancel_token_free,
    weavon_cancel_token_new, weavon_check, weavon_chunk, weavon_chunk_ex, weavon_convert,
    weavon_diff, weavon_diff_ex, weavon_document_options_default, weavon_extract, weavon_inspect,
    weavon_result_free,
};

const DOC: &[u8] = b"# Title\n\nSome text.\n\n- item\n";
const DOC_SHA256: &str = "390d5a7f4740a03dae9bfce653f603c14b3ba89f091d98feb9eba3d74c8be139";

#[derive(Debug)]
struct Taken {
    status: i32,
    data: String,
    error: String,
}

impl Taken {
    fn ok(self) -> String {
        assert_eq!(self.status, WEAVON_OK, "{}", self.error);
        self.data
    }
}

#[allow(unsafe_code, reason = "reads and releases a result of the C ABI")]
fn take(mut result: WeavonResult) -> Taken {
    let data = if result.data.is_null() {
        String::new()
    } else {
        // SAFETY: a result with data holds `len` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(result.data, result.len) };
        String::from_utf8_lossy(bytes).into_owned()
    };
    let error = if result.error.is_null() {
        String::new()
    } else {
        // SAFETY: the error of a result is a C string of this library.
        unsafe { CStr::from_ptr(result.error) }
            .to_string_lossy()
            .into_owned()
    };
    let status = result.status;
    // SAFETY: the result came from this library and is released once.
    unsafe { weavon_result_free(&raw mut result) };
    Taken {
        status,
        data,
        error,
    }
}

struct Options {
    from: Option<CString>,
    source: Option<CString>,
    timeout_ms: u64,
    cancel_token: *const WeavonCancelToken,
}

impl Options {
    fn new(from: Option<&str>, source: Option<&str>) -> Self {
        Options {
            from: from.map(|from| CString::new(from).unwrap()),
            source: source.map(|source| CString::new(source).unwrap()),
            timeout_ms: 0,
            cancel_token: ptr::null(),
        }
    }

    fn markdown() -> Self {
        Options::new(Some("markdown"), Some("notes.md"))
    }

    fn raw(&self) -> WeavonDocumentOptions {
        let mut options = weavon_document_options_default();
        options.from = text_ptr(self.from.as_ref());
        options.source = text_ptr(self.source.as_ref());
        options.timeout_ms = self.timeout_ms;
        options.cancel_token = self.cancel_token;
        options
    }
}

fn text_ptr(text: Option<&CString>) -> *const c_char {
    text.map_or(ptr::null(), |text| text.as_ptr())
}

#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn inspect(input: &[u8], options: &Options) -> Taken {
    let raw = options.raw();
    // SAFETY: the pointers come from a live slice and live options.
    take(unsafe { weavon_inspect(input.as_ptr(), input.len(), &raw) })
}

#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn extract(
    input: &[u8],
    address: Option<&str>,
    tokens: usize,
    envelope: bool,
    options: &Options,
) -> Taken {
    let raw = options.raw();
    let address = address.map(|address| CString::new(address).unwrap());
    // SAFETY: the pointers come from a live slice, a live C string and live options.
    take(unsafe {
        weavon_extract(
            input.as_ptr(),
            input.len(),
            text_ptr(address.as_ref()),
            tokens,
            i32::from(envelope),
            &raw,
        )
    })
}

#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn check(input: &[u8], options: &Options) -> Taken {
    let raw = options.raw();
    // SAFETY: the pointers come from a live slice and live options.
    take(unsafe { weavon_check(input.as_ptr(), input.len(), &raw) })
}

#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn chunk_ex(input: &[u8], max_tokens: usize, overlap: usize, options: &Options) -> Taken {
    let raw = options.raw();
    // SAFETY: the pointers come from a live slice and live options.
    take(unsafe { weavon_chunk_ex(input.as_ptr(), input.len(), max_tokens, overlap, &raw) })
}

#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn diff_ex(
    old: &[u8],
    new: &[u8],
    to: &str,
    timeout_ms: u64,
    token: *const WeavonCancelToken,
) -> Taken {
    let (from, to) = (CString::new("markdown").unwrap(), CString::new(to).unwrap());
    // SAFETY: the pointers come from live slices, live C strings and a live
    // or null token.
    take(unsafe {
        weavon_diff_ex(
            old.as_ptr(),
            old.len(),
            from.as_ptr(),
            new.as_ptr(),
            new.len(),
            from.as_ptr(),
            to.as_ptr(),
            ptr::null(),
            timeout_ms,
            token,
        )
    })
}

fn at(json: &str, path: &[&str]) -> Option<String> {
    let tape = parse_value(json, 64).unwrap();
    let mut value: JsonValue<'_> = tape.root();
    for step in path {
        value = match step.parse::<usize>() {
            Ok(index) => value.items().nth(index)?,
            Err(_) => value.lookup(step)?,
        };
    }
    Some(match value.kind() {
        JsonKind::String(text) | JsonKind::Number(text) => text.to_owned(),
        JsonKind::Bool(flag) => flag.to_string(),
        JsonKind::Null => "null".to_owned(),
        JsonKind::Array | JsonKind::Object => value.len().to_string(),
    })
}

fn analysis_id() -> String {
    format!("weavon-{}/blocks", weavon::WEAVON_VERSION)
}

fn revision(source: &str, sha256: &str) -> String {
    format!(
        r#""revision":{{"source":"{source}","source_sha256":"{sha256}","analysis_id":"{}"}}"#,
        analysis_id()
    )
}

fn large_markdown() -> Vec<u8> {
    let mut text = String::with_capacity(2_100_000);
    let mut index = 0;
    while text.len() < 2_000_000 {
        text.push_str(&format!(
            "## Part {index}\n\nParagraph {index} has *emphasis*, **strong text** and `code`.\n\n"
        ));
        index += 1;
    }
    text.into_bytes()
}

#[test]
fn inspect_gives_each_top_level_block_an_address() {
    let json = inspect(DOC, &Options::markdown()).ok();
    let expected = format!(
        concat!(
            r#"{{"format":"markdown","blocks":3,"metadata":[],"#,
            r#""outline":[{{"level":1,"id":"title","text":"Title","address":"notes.md#b1"}}],"#,
            r#"{},"#,
            r#""parts":[{{"kind":"Header","address":"notes.md#b1"}},"#,
            r#"{{"kind":"Para","address":"notes.md#b2"}},"#,
            r#"{{"kind":"BulletList","address":"notes.md#b3"}}]}}"#
        ),
        revision("notes.md", DOC_SHA256)
    );
    assert_eq!(json, expected);
}

#[test]
fn a_document_with_no_source_name_has_the_source_dash() {
    let json = inspect(DOC, &Options::new(Some("markdown"), None)).ok();
    assert_eq!(at(&json, &["revision", "source"]).unwrap(), "-");
    assert_eq!(at(&json, &["parts", "1", "address"]).unwrap(), "-#b2");
}

#[test]
fn the_source_name_and_the_bytes_give_the_format() {
    let html = b"<html><body><h1>Title</h1><p>Text.</p></body></html>";
    let json = inspect(html, &Options::new(None, Some("page.html"))).ok();
    assert_eq!(at(&json, &["format"]).unwrap(), "html");
    assert_eq!(
        at(&json, &["parts", "0", "address"]).unwrap(),
        "page.html#b1"
    );
}

#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn pdf() -> Vec<u8> {
    let (from, to) = (
        CString::new("markdown").unwrap(),
        CString::new("pdf").unwrap(),
    );
    // SAFETY: the pointers come from a live slice and live C strings.
    let mut result =
        unsafe { weavon_convert(DOC.as_ptr(), DOC.len(), from.as_ptr(), to.as_ptr(), 0) };
    assert_eq!(result.status, WEAVON_OK);
    // SAFETY: a successful result holds `len` bytes.
    let bytes = unsafe { std::slice::from_raw_parts(result.data, result.len) }.to_vec();
    // SAFETY: the result came from this library and is released once.
    unsafe { weavon_result_free(&raw mut result) };
    bytes
}

#[test]
fn a_pdf_has_no_block_addresses() {
    let pdf = pdf();
    let options = Options::new(None, Some("notes.pdf"));
    let json = inspect(&pdf, &options).ok();
    assert_eq!(at(&json, &["format"]).unwrap(), "pdf");
    assert!(!json.contains("\"address\""), "{json}");
    let whole = extract(&pdf, None, DEFAULT_TOKENS, false, &options).ok();
    assert!(
        at(&whole, &["text"]).unwrap().contains("Some text."),
        "{whole}"
    );
    let block = extract(&pdf, Some("b1"), DEFAULT_TOKENS, false, &options);
    assert_eq!(block.status, WEAVON_ERR_INVALID_ARG);
    assert_eq!(
        block.error,
        "a pdf document has no block addresses; read it with no `address`"
    );
}

#[test]
fn extract_gives_the_source_text_of_the_whole_document() {
    let json = extract(DOC, None, DEFAULT_TOKENS, false, &Options::markdown()).ok();
    assert_eq!(
        at(&json, &["text"]).unwrap(),
        std::str::from_utf8(DOC).unwrap()
    );
    assert_eq!(at(&json, &["address"]).unwrap(), "notes.md");
    assert_eq!(at(&json, &["truncated"]).unwrap(), "false");
    assert!(json.contains(&revision("notes.md", DOC_SHA256)), "{json}");
}

#[test]
fn extract_gives_the_text_of_one_block() {
    for address in ["b2", "notes.md#b2"] {
        let json = extract(
            DOC,
            Some(address),
            DEFAULT_TOKENS,
            false,
            &Options::markdown(),
        )
        .ok();
        assert_eq!(at(&json, &["text"]).unwrap(), "Some text.");
        assert_eq!(at(&json, &["address"]).unwrap(), "notes.md#b2");
    }
}

#[test]
fn extract_rejects_an_address_that_it_cannot_resolve() {
    let options = Options::markdown();
    let cases = [
        (
            "other.md#b2",
            "the address `other.md#b2` names another file",
        ),
        (
            "b99",
            "the document has no block b99; its blocks are b1 to b3",
        ),
    ];
    for (address, message) in cases {
        let taken = extract(DOC, Some(address), DEFAULT_TOKENS, false, &options);
        assert_eq!(taken.status, WEAVON_ERR_INVALID_ARG, "{address}");
        assert_eq!(taken.error, message);
    }
}

#[test]
fn extract_caps_the_text_at_the_token_limit() {
    let long = "word ".repeat(400);
    let json = extract(long.as_bytes(), None, 20, false, &Options::markdown()).ok();
    assert_eq!(at(&json, &["truncated"]).unwrap(), "true");
    let tokens: usize = at(&json, &["tokens"]).unwrap().parse().unwrap();
    assert!(tokens <= 20, "{json}");
    let text = at(&json, &["text"]).unwrap();
    assert!(
        text.starts_with("word word") && text.len() < long.len(),
        "{text}"
    );
}

#[test]
fn extract_with_a_cap_of_0_tokens_gives_an_empty_text() {
    let json = extract(DOC, None, 0, false, &Options::markdown()).ok();
    assert_eq!(at(&json, &["text"]).unwrap(), "");
    assert_eq!(at(&json, &["tokens"]).unwrap(), "0");
    assert_eq!(at(&json, &["truncated"]).unwrap(), "true");
}

#[test]
fn extract_can_put_the_text_in_an_untrusted_content_envelope() {
    let json = extract(DOC, Some("b2"), DEFAULT_TOKENS, true, &Options::markdown()).ok();
    let text = at(&json, &["text"]).unwrap();
    let first = text.lines().next().unwrap();
    assert!(first.starts_with("<<<"), "{text}");
    assert!(first.contains(" source=\"notes.md\""), "{text}");
    assert!(
        first.contains(&format!(" sha256=\"{DOC_SHA256}\"")),
        "{text}"
    );
    assert_eq!(text.lines().nth(1).unwrap(), "Some text.");
    assert!(
        text.lines().last().unwrap().starts_with("<<<END_"),
        "{text}"
    );
    let again = extract(DOC, Some("b2"), DEFAULT_TOKENS, true, &Options::markdown()).ok();
    assert_eq!(again, json);
}

#[test]
fn check_gives_each_finding_its_block_address() {
    let input = b"# Intro\n\nSee [the start](#intor).\n";
    let json = check(input, &Options::markdown()).ok();
    assert_eq!(at(&json, &["findings"]).unwrap(), "1", "{json}");
    assert_eq!(at(&json, &["findings", "0", "code"]).unwrap(), "W005");
    assert_eq!(
        at(&json, &["findings", "0", "address"]).unwrap(),
        "notes.md#b2"
    );
    assert_eq!(
        at(&json, &["findings", "0", "location", "start_line"]).unwrap(),
        "3"
    );
    assert_eq!(
        at(&json, &["findings", "0", "fix", "replace"]).unwrap(),
        "#intro"
    );
    assert_eq!(at(&json, &["revision", "source"]).unwrap(), "notes.md");
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn chunk_ex_gives_the_chunks_of_weavon_chunk() {
    let input = large_markdown();
    let input = &input[..20_000];
    let from = CString::new("markdown").unwrap();
    // SAFETY: the pointers come from a live slice and a live C string.
    let plain =
        take(unsafe { weavon_chunk(input.as_ptr(), input.len(), from.as_ptr(), 200, 20, 0, 0) })
            .ok();
    let extended = chunk_ex(input, 200, 20, &Options::new(Some("markdown"), None)).ok();
    assert!(plain.lines().count() > 5, "{plain}");
    assert_eq!(extended, plain);
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn diff_ex_gives_the_output_of_weavon_diff() {
    let (old, new) = (
        b"Some old text.\n".as_slice(),
        b"Some new text.\n".as_slice(),
    );
    let (from, to) = (
        CString::new("markdown").unwrap(),
        CString::new("criticmarkup").unwrap(),
    );
    // SAFETY: the pointers come from live slices and live C strings.
    let plain = take(unsafe {
        weavon_diff(
            old.as_ptr(),
            old.len(),
            from.as_ptr(),
            new.as_ptr(),
            new.len(),
            from.as_ptr(),
            to.as_ptr(),
            ptr::null(),
        )
    })
    .ok();
    assert!(plain.contains("{~~old~>new~~}"), "{plain}");
    assert_eq!(
        diff_ex(old, new, "criticmarkup", 0, ptr::null()).ok(),
        plain
    );
}

fn each_call(
    input: &[u8],
    timeout_ms: u64,
    token: *const WeavonCancelToken,
) -> Vec<(&'static str, Taken)> {
    let mut options = Options::new(Some("markdown"), Some("big.md"));
    options.timeout_ms = timeout_ms;
    options.cancel_token = token;
    vec![
        ("inspect", inspect(input, &options)),
        (
            "extract",
            extract(input, None, DEFAULT_TOKENS, false, &options),
        ),
        ("check", check(input, &options)),
        ("chunk_ex", chunk_ex(input, 500, 0, &options)),
        (
            "diff_ex",
            diff_ex(input, input, "criticmarkup", timeout_ms, token),
        ),
    ]
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn each_document_call_stops_on_a_cancelled_token() {
    let token = weavon_cancel_token_new();
    // SAFETY: the token is live.
    unsafe { weavon_cancel_token_cancel(token) };
    for (name, taken) in each_call(DOC, 0, token) {
        assert_eq!(taken.status, WEAVON_ERR_CANCELLED, "{name}: {taken:?}");
        assert_eq!(taken.error, "The conversion was cancelled.", "{name}");
    }
    // SAFETY: no call uses the token now.
    unsafe { weavon_cancel_token_free(token) };
}

#[test]
fn each_document_call_stops_at_its_timeout() {
    let input = large_markdown();
    for (name, taken) in each_call(&input, 1, ptr::null()) {
        assert_eq!(taken.status, WEAVON_ERR_TIMEOUT, "{name}: {taken:?}");
    }
}

#[test]
#[allow(unsafe_code, reason = "calls the C ABI of `weavon-c`")]
fn document_options_with_a_bad_struct_size_are_rejected() {
    let full = std::mem::size_of::<WeavonDocumentOptions>();
    let align = std::mem::align_of::<WeavonDocumentOptions>();
    for size in [0, full, full + align] {
        let mut options = [weavon_document_options_default(); 2];
        options[0].struct_size = size;
        // SAFETY: the options buffer holds two structs, so a larger size is readable.
        let taken = take(unsafe { weavon_inspect(DOC.as_ptr(), DOC.len(), options.as_ptr()) });
        assert_eq!(taken.status, WEAVON_OK, "size {size}: {}", taken.error);
    }
    for size in [1, full - 1, full + 1, 4096 + align] {
        let mut options = weavon_document_options_default();
        options.struct_size = size;
        // SAFETY: a bad size is rejected before any other field is read.
        let taken = take(unsafe { weavon_inspect(DOC.as_ptr(), DOC.len(), &options) });
        assert_eq!(taken.status, WEAVON_ERR_INVALID_ARG, "size {size}");
        assert!(
            taken.error.contains("WeavonDocumentOptions.struct_size"),
            "{}",
            taken.error
        );
    }
    // SAFETY: null options select the defaults.
    let taken = take(unsafe { weavon_inspect(DOC.as_ptr(), DOC.len(), ptr::null()) });
    assert_eq!(at(&taken.ok(), &["revision", "source"]).unwrap(), "-");
}
