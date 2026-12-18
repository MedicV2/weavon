//! Google Docs HTML detection (SWAR hot path) and cold normalization re-exports.

use weavon_ast::slicing::SliceExt as _;
use weavon_html_reader_cold::gdocs::verify_google_docs_tokens;
pub use weavon_html_reader_cold::gdocs::{normalize_google_docs_html, unwrap_google_redirect};

/// Returns `true` when `input` carries real Google Docs HTML export or clipboard markers.
///
/// Ordinary HTML pages that merely contain a `google.com/url?q=` redirect link
/// or mention marker substrings in body text or HTML comments are NOT classified
/// as Google Docs HTML so their styles and markup stay intact.
pub fn is_google_docs_html(input: &str) -> bool {
    #[inline(always)]
    fn has_zero_byte_raw(x: u64) -> u64 {
        x.wrapping_sub(0x0101_0101_0101_0101) & !x
    }

    const DASH: u64 = u64::from_le_bytes([b'-'; 8]);
    const UNDERSCORE: u64 = u64::from_le_bytes([b'_'; 8]);
    const LT: u64 = u64::from_le_bytes([b'<'; 8]);
    const SEMI: u64 = u64::from_le_bytes([b';'; 8]);

    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut has_candidate = false;

    let check_at = |i: usize, has_candidate: &mut bool| -> bool {
        match bytes.copy_at(i) {
            b'-' => {
                if (i >= 13
                    && i + 6 <= len
                    && bytes.copy_at(i + 1) == b'g'
                    && bytes.at(i + 1..i + 6) == b"guid-"
                    && &bytes[i - 13..i] == b"docs-internal")
                    || (i >= 3
                        && i + 8 <= len
                        && &bytes[i - 3..i] == b"doc"
                        && bytes.at(i + 1..i + 8) == b"content")
                {
                    *has_candidate = true;
                    return true;
                }
            }
            b'_' => {
                if i >= 7 && bytes[i - 1] == b'x' && &bytes[i - 7..i] == b"lst-kix" {
                    *has_candidate = true;
                    return true;
                }
            }
            b'<' => {
                if i + 6 <= len
                    && (bytes.copy_at(i + 1) | 0x20) == b's'
                    && bytes.at(i + 1..i + 6).eq_ignore_ascii_case(b"style")
                {
                    *has_candidate = true;
                    return true;
                }
            }
            b';' if i >= 18
                && i + 16 <= len
                && bytes.copy_at(i + 1) == b' '
                && matches!(bytes[i - 10], b'"' | b'\'')
                && bytes.copy_at(i + 15) == bytes[i - 10]
                && bytes
                    .at(i + 1..i + 15)
                    .eq_ignore_ascii_case(b" charset=utf-8")
                && bytes[i - 9..i].eq_ignore_ascii_case(b"text/html")
                && bytes[i - 18..i - 10].eq_ignore_ascii_case(b"content=") =>
            {
                *has_candidate = true;
                return true;
            }
            _ => {}
        }
        false
    };

    let (chunks, tail) = bytes.as_chunks::<8>();
    let mut base = 0usize;
    'scan: for chunk in chunks {
        let w = u64::from_le_bytes(*chunk);
        let mut mask = (has_zero_byte_raw(w ^ DASH)
            | has_zero_byte_raw(w ^ UNDERSCORE)
            | has_zero_byte_raw(w ^ LT)
            | has_zero_byte_raw(w ^ SEMI))
            & 0x8080_8080_8080_8080;
        while mask != 0 {
            let offset = (mask.trailing_zeros() >> 3) as usize;
            if check_at(base + offset, &mut has_candidate) {
                break 'scan;
            }
            mask &= mask - 1;
        }
        base += 8;
    }
    if !has_candidate {
        for offset in 0..tail.len() {
            if check_at(base + offset, &mut has_candidate) {
                break;
            }
        }
    }
    if !has_candidate {
        return false;
    }
    verify_google_docs_tokens(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_google_redirect_urls_and_rejects_unsafe_schemes() {
        assert_eq!(
            unwrap_google_redirect(
                "https://www.google.com/url?q=https%3A%2F%2Fexample.com%2Fdocs%3Fa%3D1%26b%3D2&sa=D&source=editors&ust=1234&usg=AOvVaw123"
            ),
            "https://example.com/docs?a=1&b=2"
        );
        assert_eq!(
            unwrap_google_redirect("https://example.com/plain"),
            "https://example.com/plain"
        );
        // Never unwrap javascript: targets.
        let unsafe_url = "https://www.google.com/url?q=javascript%3Aalert(1)&sa=D";
        assert_eq!(unwrap_google_redirect(unsafe_url), unsafe_url);
    }

    #[test]
    fn detects_google_docs_markers_without_false_positives() {
        assert!(is_google_docs_html(
            r#"<b id="docs-internal-guid-abc123" style="font-weight:normal;"><p>Hi</p></b>"#
        ));
        assert!(is_google_docs_html(
            r#"<html><head><meta content="text/html; charset=UTF-8" http-equiv="content-type"><style type="text/css">.c0{font-weight:700}</style></head><body class="c1 doc-content"><h1 id="h.abc123" class="c0">Hi</h1></body></html>"#
        ));
        // Ordinary HTML containing a single google.com/url?q= link must NOT trigger full cleanup.
        assert!(!is_google_docs_html(
            r#"<html><head><style>.lead{color:#333}</style></head><body><p class="lead"><a href="https://www.google.com/url?q=https%3A%2F%2Fweavon.org&sa=D">Weavon</a></p></body></html>"#
        ));
        assert!(!is_google_docs_html(
            r#"<html><head><title>Plain</title></head><body><h1 id="intro">Hello</h1><p class="lead">World</p></body></html>"#
        ));
    }

    #[test]
    fn normalizes_spans_links_comments_and_heading_ids() {
        let html = r##"<html><head><meta content="text/html; charset=UTF-8" http-equiv="content-type"><style type="text/css">.c0{color:#000}.c1{font-weight:700}.c2{font-style:italic}.c3{text-decoration:line-through}.c4{font-family:"Courier New"}</style></head><body class="c0 doc-content"><h1 class="c0" id="h.30j0zll"><span class="c1">Overview</span></h1><h2 class="c0" id="h.dup1">Overview</h2><p class="c0"><a href="#h.30j0zll">Top</a> <a href="#h.dup1">Second</a> <span class="c1">Bold</span> <span class="c2">Italic</span> <span class="c2" style="font-style:normal">ResetItalic</span> <span class="c3">Strike</span> <span class="c3" style="text-decoration:none">ResetStrike</span> <span class="c4">code_fn()</span><sup class="c0"><a href="#cmnt1" id="cmnt_ref1">[a]</a></sup> <a class="c0" href="https://www.google.com/url?q=https%3A%2F%2Fexample.com%2Fguide&sa=D&ust=99">Guide</a></p></body></html>"##;
        let out = normalize_google_docs_html(html);
        assert!(out.contains("<h1><strong>Overview</strong></h1>"), "{out}");
        assert!(out.contains(r##"<a href="#overview">Top</a>"##), "{out}");
        assert!(
            out.contains(r##"<a href="#overview-1">Second</a>"##),
            "{out}"
        );
        assert!(out.contains("<strong>Bold</strong>"), "{out}");
        assert!(out.contains("<em>Italic</em>"), "{out}");
        assert!(
            !out.contains("<em>ResetItalic</em>") && out.contains("ResetItalic"),
            "inline font-style:normal must clear class italic: {out}"
        );
        assert!(out.contains("<del>Strike</del>"), "{out}");
        assert!(
            !out.contains("<del>ResetStrike</del>") && out.contains("ResetStrike"),
            "inline text-decoration:none must clear class strike: {out}"
        );
        assert!(out.contains("<code>code_fn()</code>"), "{out}");
        assert!(out.contains(r#"href="https://example.com/guide""#), "{out}");
        assert!(!out.contains("cmnt1"), "{out}");
        assert!(!out.contains("cmnt_ref1"), "{out}");
        assert!(!out.contains("class=\"c0\""), "{out}");
        assert!(!out.contains("h.30j0zll"), "{out}");
        assert!(!out.contains("h.dup1"), "{out}");
    }

    #[test]
    fn detects_and_normalizes_doc_content_body_without_style_tag() {
        let html = concat!(
            r#"<html><head><title>Notes</title></head>"#,
            r#"<body class="c0 doc-content"><p class="c1">"#,
            r#"<span style="font-weight:700">Bold</span> "#,
            r#"<a href="https://www.google.com/url?q=https%3A%2F%2Fexample.com%2Fdocs&amp;sa=D&amp;ust=1">Docs</a>"#,
            r#"</p></body></html>"#,
        );
        assert!(is_google_docs_html(html));
        let out = normalize_google_docs_html(html);
        assert!(out.contains("<strong>Bold</strong>"), "{out}");
        assert!(out.contains(r#"href="https://example.com/docs""#), "{out}");
        assert!(!out.contains("google.com/url"), "{out}");
        assert!(!out.contains("doc-content"), "{out}");
        assert!(!out.contains("class=\"c0\""), "{out}");
        // Plain div.doc-content without style or Google Docs markers must not false-positive.
        assert!(!is_google_docs_html(
            r#"<html><body><div class="doc-content"><p>Normal docs site</p></div></body></html>"#
        ));
        // Ordinary HTML with `<body class="doc-content">` (even with utf-8 meta or plain style)
        // must not trigger Google Docs normalization or strip span IDs.
        for plain in [
            r#"<html><head><meta content="text/html; charset=UTF-8" http-equiv="content-type"></head><body class="doc-content"><p><span id="keep">Text</span></p></body></html>"#,
            r#"<html><head><style>.doc-content{max-width:800px}</style></head><body class="doc-content"><p><span id="keep">Text</span></p></body></html>"#,
        ] {
            assert!(!is_google_docs_html(plain), "false positive on {plain}");
        }
    }
}
