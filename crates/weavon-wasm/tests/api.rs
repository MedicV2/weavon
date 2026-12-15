//! Host tests of the safe operations of `weavon-wasm`.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use serde_json::{Value, json};
use weavon_wasm::api::{
    self, CODE_CONVERT, CODE_INVALID_ARG, CODE_OK, CODE_UTF8, MAX_INPUT_BYTES, WasmOutput,
};

/// A PNG image of 1 x 1 pixel.
const PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn request(value: Value) -> Vec<u8> {
    value.to_string().into_bytes()
}

fn text(output: &WasmOutput) -> String {
    String::from_utf8(output.data.clone()).unwrap()
}

/// Asserts that an operation failed with `code` and returns the message.
fn error(output: &WasmOutput, code: i32) -> String {
    assert_eq!(output.code, code, "{}", text(output));
    let value: Value = serde_json::from_slice(&output.data).unwrap();
    value["error"].as_str().unwrap().to_owned()
}

fn convert(value: Value) -> WasmOutput {
    api::convert(&request(value))
}

fn convert_with_log(value: Value) -> WasmOutput {
    api::convert_with_log(&request(value))
}

fn convert_with_log_json(value: Value) -> Value {
    let output = convert_with_log(value);
    assert!(output.is_ok(), "{}", text(&output));
    serde_json::from_slice(&output.data).unwrap()
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for group in bytes.chunks(3) {
        let n = group
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=group.len() {
            out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
        }
    }
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

#[test]
fn version_lists_the_versions_and_features() {
    let output = api::version();
    assert!(output.is_ok());
    let value: Value = serde_json::from_slice(&output.data).unwrap();
    assert_eq!(value["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(value["pandoc_version"], "3.14");
    let features: Vec<&str> = value["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|feature| feature.as_str().unwrap())
        .collect();
    assert!(features.contains(&"markdown"));
    assert!(features.contains(&"html"));
    assert_eq!(features.contains(&"pdf"), cfg!(feature = "pdf"));
}

#[test]
fn sniff_format_finds_text_and_zip_formats() {
    let format = |bytes: &[u8]| -> Value {
        let output = api::sniff_format(bytes);
        assert!(output.is_ok());
        serde_json::from_slice::<Value>(&output.data).unwrap()["format"].clone()
    };
    assert_eq!(format(b"<!DOCTYPE html><html><body></body></html>"), "html");
    assert_eq!(format(b"\\documentclass{article}\n"), "latex");
    assert_eq!(format(b""), Value::Null);
    assert_eq!(format(b"plain words"), Value::Null);
    // A ZIP archive with one stored entry `word/document.xml` is a DOCX file.
    let name = b"word/document.xml";
    let mut zip = b"PK\x03\x04\x14\x00\x00\x00\x00\x00".to_vec();
    zip.extend_from_slice(&[0; 16]);
    zip.extend_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
    zip.extend_from_slice(&[0, 0]);
    zip.extend_from_slice(name);
    assert_eq!(format(&zip), "docx");
    // PDF has a signature at byte 0. Text that mentions it is not PDF.
    assert_eq!(format(b"%PDF-1.7\n1 0 obj\n"), "pdf");
    assert_eq!(format(b"Explain %PDF-1.7\n"), Value::Null);
}

#[test]
fn converts_markdown_to_html_in_each_mode() {
    let output = convert(json!({ "input": "*hi*", "to": "html" }));
    assert_eq!(text(&output), "<p><em>hi</em></p>\n");
    let output = convert(json!({ "input": "*hi*", "to": "html", "compat": "pandoc-3.14" }));
    assert_eq!(text(&output), "<p><em>hi</em></p>\n");
    let output = convert(json!({ "input": "# T\n\nx", "to": "markdown", "from": "markdown" }));
    assert_eq!(text(&output), "# T\n\nx\n");
}

#[test]
fn standalone_output_uses_the_default_template() {
    let output = convert(json!({
        "input": "---\ntitle: Doc\n---\n\nBody",
        "to": "html",
        "standalone": true,
    }));
    assert!(output.is_ok(), "{}", text(&output));
    let html = text(&output);
    assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
    assert!(html.contains("<title>Doc</title>"), "{html}");
    assert!(
        html.contains(&format!(
            "<meta name=\"generator\" content=\"weavon {}\" />",
            weavon::WEAVON_VERSION
        )),
        "{html}"
    );
    assert!(!html.contains("content=\"pandoc \""), "{html}");

    let compat_output = convert(json!({
        "input": "---\ntitle: Doc\n---\n\nBody",
        "to": "html",
        "standalone": true,
        "compat": "pandoc-3.14",
    }));
    assert!(compat_output.is_ok(), "{}", text(&compat_output));
    let compat_html = text(&compat_output);
    assert!(
        compat_html.contains(&format!(
            "<meta name=\"generator\" content=\"pandoc {}\" />",
            weavon::PANDOC_VERSION
        )),
        "{compat_html}"
    );
}

#[test]
fn svg_math_is_a_native_feature() {
    let output = convert(json!({ "input": "$x^2$", "to": "html", "math": "svg" }));
    assert!(output.is_ok(), "{}", text(&output));
    assert!(text(&output).contains("<svg"));
    let output = convert(json!({
        "input": "$x^2$", "to": "html", "math": "svg", "compat": "pandoc-3.14",
    }));
    assert!(error(&output, CODE_INVALID_ARG).contains("native mode"));
    let output = convert(json!({ "input": "$x$", "to": "html", "math": "unknown-math" }));
    error(&output, CODE_INVALID_ARG);
}

#[test]
fn convert_with_log_returns_empty_log_on_clean_input() {
    let legacy = convert(json!({ "input": "*hi*", "to": "html" }));
    assert_eq!(text(&legacy), "<p><em>hi</em></p>\n");

    let payload = convert_with_log_json(json!({ "input": "*hi*", "to": "html" }));
    assert_eq!(payload["output"], "<p><em>hi</em></p>\n");
    assert!(payload.get("output_base64").is_none());
    assert_eq!(payload["log"], json!([]));
}

#[test]
fn convert_with_log_writes_a_node_that_is_not_rendered_as_pandoc_json() {
    let payload = convert_with_log_json(json!({
        "input": "a \\foo{x} b\n\n\\begin{tabular}x\\end{tabular}\n",
        "from": "markdown",
        "to": "html",
    }));
    let log = payload["log"].as_array().unwrap();
    assert_eq!(log.len(), 2, "unexpected log: {log:?}");
    assert_eq!(log[0]["type"], "InlineNotRendered");
    assert_eq!(
        log[0]["contents"],
        json!({ "t": "RawInline", "c": ["tex", "\\foo{x}"] })
    );
    assert_eq!(log[1]["type"], "BlockNotRendered");
    assert_eq!(
        log[1]["contents"],
        json!({ "t": "RawBlock", "c": ["tex", "\\begin{tabular}x\\end{tabular}"] })
    );
}

#[test]
fn convert_with_log_reports_structured_pandoc_warnings() {
    // 1. Duplicate link reference warning in Markdown
    let dup_link = convert_with_log_json(json!({
        "input": "[a]: https://one.example\n[a]: https://two.example\n\n[a]\n",
        "from": "markdown",
        "to": "html",
    }));
    let dup_html = dup_link["output"].as_str().unwrap();
    assert!(
        dup_html.contains("one.example") || dup_html.contains("two.example"),
        "unexpected html: {dup_html}"
    );
    let log = dup_link["log"].as_array().unwrap();
    assert!(
        log.iter().any(|entry| {
            entry["type"] == "DuplicateLinkReference"
                && entry["verbosity"] == "WARNING"
                && entry["contents"] == "[a]"
                && entry["line"] == 2
                && entry["column"] == 1
                && entry["pretty"]
                    .as_str()
                    .unwrap()
                    .contains("Duplicate link reference '[a]'")
        }),
        "unexpected log: {log:?}"
    );

    // 2. Unused footnote warning
    let unused_note = convert_with_log_json(json!({
        "input": "Hello.\n\n[^orphan]: Never referenced.\n",
        "from": "markdown",
        "to": "html",
    }));
    let log = unused_note["log"].as_array().unwrap();
    assert!(
        log.iter().any(|entry| {
            entry["type"] == "NoteDefinedButNotUsed"
                && entry["verbosity"] == "WARNING"
                && entry["key"] == "orphan"
                && entry["pretty"].as_str().unwrap().contains("defined at")
        }),
        "unexpected log: {log:?}"
    );

    // 3. Deprecated format alias warning
    let deprecated = convert_with_log_json(json!({
        "input": "Hello",
        "from": "markdown_github",
        "to": "html",
    }));
    let log = deprecated["log"].as_array().unwrap();
    assert!(
        log.iter().any(|entry| {
            entry["type"] == "Deprecated"
                && entry["verbosity"] == "WARNING"
                && entry["thing"] == "markdown_github"
                && entry["message"].is_string()
                && entry["pretty"].as_str().unwrap().contains("Deprecated")
        }),
        "unexpected log: {log:?}"
    );

    // 4. Unconvertible TeX math warning in MathML mode
    let bad_math = convert_with_log_json(json!({
        "input": "$\\big\\less$",
        "from": "markdown",
        "to": "html",
        "html_math_method": "mathml",
    }));
    let log = bad_math["log"].as_array().unwrap();
    assert!(
        log.iter().any(|entry| {
            entry["type"] == "CouldNotConvertTeXMath"
                && entry["verbosity"] == "WARNING"
                && entry["contents"].is_string()
                && entry["message"].is_string()
                && entry["pretty"]
                    .as_str()
                    .unwrap()
                    .contains("Could not convert TeX math")
        }),
        "unexpected log: {log:?}"
    );
}

#[test]
fn html_math_methods_produce_expected_markup() {
    let plain = convert(json!({ "input": "$x^2$", "to": "html", "html_math_method": "plain" }));
    assert!(plain.is_ok(), "{}", text(&plain));
    assert!(text(&plain).contains("<sup>2</sup>"), "{}", text(&plain));

    let mathml = convert(json!({ "input": "$x^2$", "to": "html", "html_math_method": "mathml" }));
    assert!(text(&mathml).contains("<math"), "{}", text(&mathml));

    let mathjax = convert(json!({
        "input": "$x^2$",
        "to": "html",
        "standalone": true,
        "html_math_method": "mathjax:https://cdn.example/mathjax.js",
    }));
    let mathjax_html = text(&mathjax);
    assert!(mathjax_html.contains("\\(x^2\\)"), "{mathjax_html}");
    assert!(
        mathjax_html.contains("https://cdn.example/mathjax.js"),
        "{mathjax_html}"
    );

    let katex = convert(json!({
        "input": "$x^2$",
        "to": "html",
        "standalone": true,
        "html_math_method": "katex:https://cdn.example/katex/",
    }));
    let katex_html = text(&katex);
    assert!(katex_html.contains("class=\"math inline\""), "{katex_html}");
    assert!(
        katex_html.contains("https://cdn.example/katex/"),
        "{katex_html}"
    );

    let webtex = convert(json!({
        "input": "$x^2$",
        "to": "html",
        "html_math_method": "webtex:https://img.example/?",
    }));
    assert!(
        text(&webtex).contains("https://img.example/?"),
        "{}",
        text(&webtex)
    );

    let gladtex = convert(json!({
        "input": "$x^2$",
        "to": "html",
        "html_math_method": "gladtex",
    }));
    assert!(text(&gladtex).contains("<eq"), "{}", text(&gladtex));

    let mathsvg = convert(json!({
        "input": "$x^2$",
        "to": "html",
        "html_math_method": "mathsvg",
    }));
    assert!(text(&mathsvg).contains("<svg"), "{}", text(&mathsvg));

    // Giving both `math` and `html_math_method` is an argument error.
    let conflict = convert(json!({
        "input": "$x$",
        "to": "html",
        "math": "plain",
        "html_math_method": "katex",
    }));
    assert!(error(&conflict, CODE_INVALID_ARG).contains("not both"));
}

#[test]
fn toc_number_sections_and_shift_heading_level_change_output() {
    let doc = "# One\n\n## Two\n\n### Three\n\nBody.\n";

    let toc_d1 = convert(json!({
        "input": doc,
        "to": "html",
        "standalone": true,
        "toc": true,
        "toc_depth": 1,
    }));
    let html_d1 = text(&toc_d1);
    assert!(html_d1.contains("id=\"TOC\""), "{html_d1}");
    assert!(html_d1.contains("href=\"#one\""), "{html_d1}");
    assert!(!html_d1.contains("href=\"#two\""), "{html_d1}");

    let toc_d2 = convert(json!({
        "input": doc,
        "to": "html",
        "standalone": true,
        "table_of_contents": true,
        "toc_depth": 2,
    }));
    let html_d2 = text(&toc_d2);
    assert!(html_d2.contains("href=\"#two\""), "{html_d2}");
    assert!(!html_d2.contains("href=\"#three\""), "{html_d2}");

    let numbered = convert(json!({
        "input": doc,
        "to": "html",
        "number_sections": true,
        "number_offset": [3],
    }));
    let numbered_html = text(&numbered);
    assert!(
        numbered_html.contains("data-number=\"4\""),
        "{numbered_html}"
    );
    assert!(
        numbered_html.contains("data-number=\"4.1\""),
        "{numbered_html}"
    );

    let shifted_up = convert(json!({
        "input": "# Top\n\n## Sub\n",
        "to": "html",
        "shift_heading_level_by": 1,
    }));
    let up_html = text(&shifted_up);
    assert!(up_html.contains("<h2 id=\"top\">Top</h2>"), "{up_html}");
    assert!(up_html.contains("<h3 id=\"sub\">Sub</h3>"), "{up_html}");

    let shifted_down = convert(json!({
        "input": "# Doc Title\n\n## Chapter\n",
        "to": "html",
        "standalone": true,
        "shift_heading_level_by": -1,
    }));
    let down_html = text(&shifted_down);
    assert!(
        down_html.contains("<title>Doc Title</title>"),
        "{down_html}"
    );
    assert!(
        down_html.contains("<h1 id=\"chapter\">Chapter</h1>"),
        "{down_html}"
    );
}

#[test]
fn wrap_columns_tabs_strip_comments_and_ascii_change_output() {
    let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa.\n";
    let wrapped = convert(json!({
        "input": long,
        "from": "markdown",
        "to": "markdown",
        "wrap": "auto",
        "columns": 20,
    }));
    assert!(
        text(&wrapped).trim_end().contains('\n'),
        "{}",
        text(&wrapped)
    );

    let unwrapped = convert(json!({
        "input": long,
        "from": "markdown",
        "to": "markdown",
        "wrap": "none",
        "columns": 20,
    }));
    assert!(
        !text(&unwrapped).trim_end().contains('\n'),
        "{}",
        text(&unwrapped)
    );

    let preserved = convert(json!({
        "input": "one two\nthree four\n",
        "from": "markdown",
        "to": "markdown",
        "wrap": "preserve",
        "columns": 80,
    }));
    assert_eq!(text(&preserved), "one two\nthree four\n");

    // tab_stop and preserve_tabs
    let tabbed = "```\n\thi\n```\n";
    let expanded_2 = convert(json!({
        "input": tabbed,
        "from": "markdown",
        "to": "html",
        "tab_stop": 2,
    }));
    assert!(
        text(&expanded_2).contains("<code>  hi"),
        "{}",
        text(&expanded_2)
    );

    let preserved_tabs = convert(json!({
        "input": tabbed,
        "from": "markdown",
        "to": "html",
        "preserve_tabs": true,
    }));
    assert!(
        text(&preserved_tabs).contains("<code>\thi"),
        "{}",
        text(&preserved_tabs)
    );

    // strip_comments
    let with_comment = convert(json!({
        "input": "a <!-- secret --> b\n",
        "from": "markdown",
        "to": "html",
    }));
    assert!(
        text(&with_comment).contains("secret"),
        "{}",
        text(&with_comment)
    );
    let stripped = convert(json!({
        "input": "a <!-- secret --> b\n",
        "from": "markdown",
        "to": "html",
        "strip_comments": true,
    }));
    assert!(!text(&stripped).contains("secret"), "{}", text(&stripped));

    // ascii
    let utf8 = convert(json!({
        "input": "café",
        "from": "markdown",
        "to": "html",
    }));
    assert!(text(&utf8).contains("café"), "{}", text(&utf8));
    let ascii = convert(json!({
        "input": "café",
        "from": "markdown",
        "to": "html",
        "ascii": true,
    }));
    assert!(!text(&ascii).contains("café"), "{}", text(&ascii));
    assert!(text(&ascii).contains("&#"), "{}", text(&ascii));
}

#[test]
fn metadata_variables_highlighting_and_html_markdown_writer_options_change_output() {
    // metadata + variables + title_prefix
    let meta_out = convert(json!({
        "input": "Body.\n",
        "to": "html",
        "metadata": { "title": "Meta Title", "author": ["Ada", "Grace"] },
        "variables": { "lang": "fr" },
        "title_prefix": "Site",
    }));
    let meta_html = text(&meta_out);
    assert!(meta_html.starts_with("<!DOCTYPE html>"), "{meta_html}");
    assert!(meta_html.contains("lang=\"fr\""), "{meta_html}");
    assert!(
        meta_html.contains("<title>Site – Meta Title</title>"),
        "{meta_html}"
    );
    assert!(meta_html.contains("Ada"), "{meta_html}");
    assert!(meta_html.contains("Grace"), "{meta_html}");

    // highlight_style / syntax_highlighting / listings
    let code_md = "```rust\nlet x = 1;\n```\n";
    let highlighted = convert(json!({
        "input": code_md,
        "to": "html",
        "standalone": true,
        "highlight_style": "pygments",
    }));
    let zenburn = convert(json!({
        "input": code_md,
        "to": "html",
        "standalone": true,
        "syntax_highlighting": "zenburn",
    }));
    let no_hl = convert(json!({
        "input": code_md,
        "to": "html",
        "syntax_highlighting": "none",
    }));
    assert_ne!(text(&highlighted), text(&zenburn));
    assert!(text(&highlighted).contains("class=\"sourceCode rust\""));
    assert!(!text(&no_hl).contains("class=\"sourceCode"));

    let with_listings = convert(json!({
        "input": code_md,
        "to": "html",
        "listings": true,
    }));
    assert!(!text(&with_listings).contains("class=\"sourceCode"));

    // default_image_extension, section_divs, id_prefix, email_obfuscation, html_q_tags
    let html_opts = convert(json!({
        "input": "# Heading\n\n![](pic) <user@example.com> \"quoted\"\n",
        "from": "markdown+smart",
        "to": "html",
        "default_image_extension": ".svg",
        "section_divs": true,
        "id_prefix": "doc-",
        "email_obfuscation": "references",
        "html_q_tags": true,
    }));
    let html = text(&html_opts);
    assert!(html.contains("<section id=\"doc-heading\""), "{html}");
    assert!(html.contains("src=\"pic.svg\""), "{html}");
    assert!(!html.contains("mailto:user@example.com"), "{html}");
    assert!(html.contains("<q>quoted</q>"), "{html}");

    let js_obf = convert(json!({
        "input": "<user@example.com>\n",
        "to": "html",
        "email_obfuscation": "javascript",
    }));
    assert!(text(&js_obf).contains("<script"), "{}", text(&js_obf));

    // reference_links, reference_location, setext_headers
    let md_opts = convert(json!({
        "input": "# Title\n\nSee [site](https://example.com).\n\nSecond paragraph.\n",
        "from": "markdown",
        "to": "markdown",
        "reference_links": true,
        "reference_location": "block",
        "setext_headers": true,
    }));
    let md = text(&md_opts);
    assert!(md.contains("Title\n====="), "{md}");
    assert!(md.contains("[site]: https://example.com"), "{md}");
    let def_pos = md.find("[site]: https://example.com").unwrap();
    let second_pos = md.find("Second paragraph.").unwrap();
    assert!(
        def_pos < second_pos,
        "reference_location=block should place ref before next block: {md}"
    );

    // indented_code_classes
    let indented = convert(json!({
        "input": "    let x = 1;\n",
        "from": "markdown",
        "to": "html",
        "indented_code_classes": ["rust"],
    }));
    assert!(text(&indented).contains("rust"), "{}", text(&indented));

    // incremental + slide_level on revealjs (part of format-html)
    let slides = convert(json!({
        "input": "# Deck\n\n## Slide\n\n- a\n- b\n",
        "to": "revealjs",
        "incremental": true,
        "slide_level": 2,
    }));
    assert!(
        text(&slides).contains("class=\"fragment\""),
        "{}",
        text(&slides)
    );

    // compat_mode alias + dpi + top_level_division + other validated options
    let compat_alias = convert(json!({
        "input": "*hi*",
        "to": "html",
        "compat_mode": "pandoc-3.14",
        "dpi": 144,
        "top_level_division": "chapter",
        "track_changes": "accept",
        "cite_method": "natbib",
        "list_of_figures": true,
        "list_of_tables": true,
        "list_tables": true,
        "figure_caption_position": "above",
        "table_caption_position": "below",
    }));
    assert_eq!(text(&compat_alias), "<p><em>hi</em></p>\n");
}

#[test]
fn invalid_and_conflicting_pandoc_options_return_invalid_arg() {
    for bad in [
        json!({ "input": "a", "to": "html", "compat": "native", "compat_mode": "native" }),
        json!({ "input": "a", "to": "html", "toc": true, "table_of_contents": true }),
        json!({ "input": "a", "to": "html", "toc_depth": 0 }),
        json!({ "input": "a", "to": "html", "toc_depth": 7 }),
        json!({ "input": "a", "to": "html", "columns": 0 }),
        json!({ "input": "a", "to": "html", "tab_stop": 0 }),
        json!({ "input": "a", "to": "html", "dpi": 0 }),
        json!({ "input": "a", "to": "html", "slide_level": 7 }),
        json!({ "input": "a", "to": "html", "wrap": "bogus" }),
        json!({ "input": "a", "to": "html", "email_obfuscation": "bogus" }),
        json!({ "input": "a", "to": "html", "top_level_division": "bogus" }),
        json!({ "input": "a", "to": "html", "reference_location": "bogus" }),
        json!({ "input": "a", "to": "html", "track_changes": "bogus" }),
        json!({ "input": "a", "to": "html", "cite_method": "bogus" }),
        json!({ "input": "a", "to": "html", "figure_caption_position": "side" }),
        json!({ "input": "a", "to": "html", "table_caption_position": "side" }),
        json!({ "input": "a", "to": "html", "highlight_style": "not-a-theme" }),
        json!({ "input": "a", "to": "html", "highlight_style": "pygments", "syntax_highlighting": "kate" }),
        json!({ "input": "a", "to": "html", "id_prefix": "a-", "identifier_prefix": "b-" }),
    ] {
        error(&convert(bad), CODE_INVALID_ARG);
    }
}

#[test]
fn compat_mode_refuses_native_read_options() {
    for field in ["main_content", "clean"] {
        let output = convert(json!({
            "input": "a", "to": "html", "compat": "pandoc-3.14", field: true,
        }));
        assert!(
            error(&output, CODE_INVALID_ARG).contains("native mode"),
            "{field}"
        );
    }
    let output = convert(json!({
        "input": "a", "to": "html", "compat": "pandoc-3.14", "base_url": "https://x.org/",
    }));
    assert!(error(&output, CODE_INVALID_ARG).contains("native mode"));
    let output = convert(json!({ "input": "a", "to": "html", "clean": true }));
    assert_eq!(text(&output), "<p>a</p>\n");
}

#[test]
fn input_comes_from_text_or_base64_and_not_both() {
    let output = convert(json!({ "input_base64": base64(b"*hi*"), "to": "html" }));
    assert_eq!(text(&output), "<p><em>hi</em></p>\n");
    let output = convert(json!({ "input": "a", "input_base64": "YQ==", "to": "html" }));
    assert!(error(&output, CODE_INVALID_ARG).contains("not both"));
    let output = convert(json!({ "to": "html" }));
    error(&output, CODE_INVALID_ARG);
    let output = convert(json!({ "input_base64": "!!!", "to": "html" }));
    assert!(error(&output, CODE_INVALID_ARG).contains("input_base64"));
    // Text input that is not UTF-8 is a UTF-8 error without double space when source is empty.
    let output =
        convert(json!({ "input_base64": base64(b"a\xffb"), "from": "markdown", "to": "html" }));
    let utf8_err = error(&output, CODE_UTF8);
    assert!(!utf8_err.contains("in  at"), "{utf8_err}");
    assert!(
        utf8_err.starts_with("UTF-8 decoding error at byte offset 1 (ff)."),
        "{utf8_err}"
    );
}

#[test]
fn requests_that_are_not_valid_give_clean_errors() {
    error(&api::convert(b"{not json"), CODE_INVALID_ARG);
    error(&api::convert(b"\xff"), CODE_UTF8);
    let output = convert(json!({ "input": "a", "to": "html", "standlone": true }));
    assert!(error(&output, CODE_INVALID_ARG).contains("standlone"));
    let output = convert(json!({ "input": "a", "to": "no-such-format" }));
    error(&output, CODE_CONVERT);
    let output = convert(json!({ "input": "a", "from": "no-such-format", "to": "html" }));
    error(&output, CODE_CONVERT);
    let output = convert(json!({ "input": "a", "to": "html", "compat": "pandoc-2" }));
    error(&output, CODE_INVALID_ARG);
}

#[test]
fn an_input_above_the_limit_is_an_argument_error() {
    let big = "a".repeat(MAX_INPUT_BYTES + 1);
    let output = convert(json!({ "input": big, "to": "html" }));
    assert!(error(&output, CODE_INVALID_ARG).contains("limit"));
}

#[test]
fn pdf_requests_are_checked() {
    let output = convert(json!({ "input": "a", "to": "html", "pdf_engine": "embedded" }));
    assert!(error(&output, CODE_INVALID_ARG).contains("pdf_engine"));
    let output = convert(json!({ "input": "a", "to": "pdf", "compat": "pandoc-3.14" }));
    assert!(error(&output, CODE_INVALID_ARG).contains("native mode"));
    let output = convert(json!({ "input": "a", "to": "pdf", "pdf_engine": "lualatex" }));
    assert!(error(&output, CODE_INVALID_ARG).contains("embedded"));
    if !cfg!(feature = "pdf") {
        let output = convert(json!({ "input": "a", "to": "pdf" }));
        assert!(error(&output, CODE_INVALID_ARG).contains("feature"));
    }
}

#[test]
fn media_paths_must_be_safe_and_relative() {
    for path in [
        "../secret.png",
        "/etc/passwd",
        "a/../b.png",
        "a//b.png",
        "C:x.png",
        "a\\b.png",
        "",
        "NUL.png",
        "dir/",
    ] {
        let output = convert(json!({
            "input": "![](a.png)", "to": "html", "media": { path: PNG_BASE64 },
        }));
        assert!(
            error(&output, CODE_INVALID_ARG).contains("safe"),
            "path {path:?}"
        );
    }
    let output = convert(json!({
        "input": "![](img/a.png)", "to": "html", "media": { "img/a.png": PNG_BASE64 },
    }));
    assert!(output.is_ok(), "{}", text(&output));
    let output = convert(json!({
        "input": "x", "to": "html", "media": { "a.png": "%%%" },
    }));
    assert!(error(&output, CODE_INVALID_ARG).contains("a.png"));
}

#[test]
fn deep_input_does_not_overflow_the_stack() {
    // Match `build.rs`'s 8 MiB WebAssembly stack (`-zstack-size=8388608`), since
    // host debug test threads default to 2 MiB and have much larger unoptimized
    // stack frames than optimized wasm32 builds.
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(|| {
            let html = format!("{}<p>deep</p>{}", "<div>".repeat(80), "</div>".repeat(80));
            let ok = convert(json!({ "input": html, "from": "html", "to": "markdown" }));
            assert!(ok.is_ok(), "{}", text(&ok));
            assert!(text(&ok).contains("deep"));

            let deep = format!("{}x", "> ".repeat(5_000));
            let output = convert(json!({ "input": deep, "to": "html" }));
            assert!(output.code == CODE_OK || output.code == CODE_CONVERT);
            let deep = format!("{}x{}", "[".repeat(20_000), "]".repeat(20_000));
            let output = convert(json!({ "input": deep, "to": "json" }));
            assert!(output.code == CODE_OK || output.code == CODE_CONVERT);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn diff_marks_the_changes() {
    let output = api::diff(&request(
        json!({ "old": "one two\n", "new": "one three\n" }),
    ));
    assert!(output.is_ok(), "{}", text(&output));
    let marked = text(&output);
    assert!(
        marked.contains("{--two--}") || marked.contains("{~~two~>three~~}"),
        "{marked}"
    );
    let output = api::diff(&request(json!({
        "old": "a\n", "new": "b\n", "to": "html", "author": "Ann", "date": "2026-01-01",
    })));
    assert!(output.is_ok(), "{}", text(&output));
    assert!(text(&output).contains("Ann"));
    let output = api::diff(&request(json!({ "old": "a", "new": "b", "to": "odt" })));
    error(&output, CODE_INVALID_ARG);
}

#[test]
fn chunk_writes_json_lines_and_clamps_the_token_counts() {
    let input = "# One\n\nAlpha beta.\n\n# Two\n\nGamma delta.\n";
    let output = api::chunk(&request(json!({ "input": input, "max_tokens": 64 })));
    assert!(output.is_ok(), "{}", text(&output));
    let lines: Vec<Value> = text(&output)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(lines.len() >= 2);
    let output = api::chunk(&request(json!({
        "input": input, "max_tokens": 0, "overlap_tokens": 1_000_000_000_u64,
    })));
    assert!(output.is_ok(), "{}", text(&output));
}

#[test]
fn lint_writes_each_format() {
    let input = "# A\n\n### C\n\n[x](#missing)\n";
    let output = api::lint(&request(json!({ "input": input })));
    assert!(output.is_ok(), "{}", text(&output));
    let _: Value = serde_json::from_slice(&output.data).unwrap();
    let output = api::lint(&request(json!({ "input": input, "format": "sarif" })));
    let sarif: Value = serde_json::from_slice(&output.data).unwrap();
    assert_eq!(sarif["version"], "2.1.0");
    let output = api::lint(&request(json!({ "input": input, "format": "human" })));
    assert!(output.is_ok());
    let output = api::lint(&request(json!({ "input": input, "format": "xml" })));
    error(&output, CODE_INVALID_ARG);
}

/// A build without the `pdf` feature does not know the `pdf` reader. A
/// test run of several packages can turn on `weavon/reader-pdf` through
/// another package, so the test asks the registry which case applies.
#[cfg(not(feature = "pdf"))]
#[test]
fn pdf_input_needs_the_pdf_reader() {
    let compiled = weavon::formats::reader_with_mode("pdf", weavon::CompatMode::Native).is_some();
    let input = base64(b"%PDF-1.7\n%%EOF\n");
    for from in [json!("pdf"), Value::Null] {
        let output = convert(json!({ "input_base64": input, "from": from, "to": "markdown" }));
        let message = error(&output, CODE_CONVERT);
        assert_eq!(
            !message.starts_with("Unknown input format 'pdf'"),
            compiled,
            "{message}"
        );
    }
}

#[cfg(feature = "pdf")]
mod pdf {
    use super::*;

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[test]
    fn writes_tagged_pdf_with_an_inline_image() {
        let input = format!("# Title\n\nText.\n\n![A dot](data:image/png;base64,{PNG_BASE64})\n");
        let output = convert(json!({ "input": input, "to": "pdf", "source_date_epoch": 0 }));
        assert!(output.is_ok(), "{}", text(&output));
        let pdf = &output.data;
        assert!(pdf.starts_with(b"%PDF-1.7"));
        for marker in [&b"/Subtype /Image"[..], b"/MarkInfo", b"/StructTreeRoot"] {
            assert!(contains(pdf, marker), "{}", String::from_utf8_lossy(marker));
        }
        let again = convert(json!({ "input": input, "to": "pdf", "source_date_epoch": 0 }));
        assert_eq!(output.data, again.data);
    }

    #[test]
    fn reads_images_from_the_media_map() {
        let output = convert(json!({
            "input": "![A dot](img/dot.png)\n",
            "to": "pdf",
            "pdf_engine": "embedded",
            "media": { "img/dot.png": PNG_BASE64 },
        }));
        assert!(output.is_ok(), "{}", text(&output));
        assert!(contains(&output.data, b"/Subtype /Image"));
    }

    #[test]
    fn diff_writes_pdf() {
        let output = api::diff(&request(json!({ "old": "a\n", "new": "b\n", "to": "pdf" })));
        assert!(output.is_ok(), "{}", text(&output));
        assert!(output.data.starts_with(b"%PDF-1.7"));
    }

    #[test]
    fn reads_pdf_input_in_native_mode_only() {
        let source = "# Title\n\nHello *world* paragraph.\n\n- one\n- two\n";
        let pdf = convert(json!({ "input": source, "to": "pdf" }));
        assert!(output_is_pdf(&pdf));
        let input = base64(&pdf.data);
        for from in [json!("pdf"), Value::Null] {
            let output = convert(json!({ "input_base64": input, "from": from, "to": "markdown" }));
            assert_eq!(text(&output), source, "{from}");
        }
        let output = convert(json!({
            "input_base64": input, "from": "pdf", "to": "markdown", "compat": "pandoc-3.14",
        }));
        assert_eq!(
            error(&output, CODE_CONVERT),
            "Unknown input format 'pdf'\nPandoc can convert to PDF, but not from PDF."
        );
    }

    #[test]
    fn convert_with_log_handles_binary_pdf_output_and_warnings() {
        let payload = convert_with_log_json(json!({
            "input": "[dup]: https://a.example\n[dup]: https://b.example\n\n# PDF Title\n\nBody.\n",
            "to": "pdf",
            "source_date_epoch": 0,
        }));
        assert!(payload.get("output").is_none());
        let encoded = payload["output_base64"].as_str().unwrap();
        let legacy = convert(json!({
            "input": "[dup]: https://a.example\n[dup]: https://b.example\n\n# PDF Title\n\nBody.\n",
            "to": "pdf",
            "source_date_epoch": 0,
        }));
        assert!(legacy.is_ok());
        assert_eq!(encoded, base64(&legacy.data));
        let log = payload["log"].as_array().unwrap();
        assert!(
            log.iter()
                .any(|entry| entry["type"] == "DuplicateLinkReference"),
            "expected DuplicateLinkReference in log: {log:?}"
        );
    }

    #[test]
    fn convert_with_log_reports_missing_pdf_glyphs() {
        let payload = convert_with_log_json(json!({
            "input": "<p>你好</p>",
            "from": "html",
            "to": "pdf",
            "standalone": true,
        }));
        assert!(payload["output_base64"].as_str().is_some());
        assert_eq!(payload["log"], json!([]));
        assert!(
            payload["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| {
                    diagnostics.iter().any(|entry| {
                        entry["code"] == "W_PDF_GLYPH_MISSING" && entry["severity"] == "warning"
                    })
                }),
            "expected a missing-glyph diagnostic: {}",
            payload["diagnostics"]
        );
    }

    fn output_is_pdf(output: &WasmOutput) -> bool {
        output.is_ok() && output.data.starts_with(b"%PDF-1.7")
    }
}

#[cfg(feature = "office")]
#[test]
fn convert_with_log_handles_binary_docx_output() {
    let req = json!({
        "input": "# Docx Title\n\nHello *world*.\n",
        "to": "docx",
        "source_date_epoch": 0,
    });
    let legacy = convert(req.clone());
    assert!(legacy.is_ok());
    assert!(legacy.data.starts_with(b"PK\x03\x04"));
    let payload = convert_with_log_json(req);
    assert!(payload.get("output").is_none());
    assert_eq!(
        payload["output_base64"].as_str().unwrap(),
        base64(&legacy.data)
    );
    assert_eq!(payload["log"], json!([]));
}

#[cfg(feature = "epub")]
#[test]
fn convert_with_log_handles_binary_epub_output() {
    let req = json!({
        "input": "---\ntitle: Book\n---\n\n# Chapter 1\n\nHello.\n",
        "to": "epub",
        "source_date_epoch": 0,
    });
    let legacy = convert(req.clone());
    assert!(legacy.is_ok());
    assert!(legacy.data.starts_with(b"PK\x03\x04"));
    let payload = convert_with_log_json(req);
    assert!(payload.get("output").is_none());
    assert_eq!(
        payload["output_base64"].as_str().unwrap(),
        base64(&legacy.data)
    );
}

#[cfg(feature = "latex")]
#[test]
fn latex_listings_and_top_level_division_change_output() {
    let output = convert(json!({
        "input": "# Part One\n\n```rust\nlet x = 1;\n```\n",
        "to": "latex",
        "top_level_division": "chapter",
        "listings": true,
    }));
    let tex = text(&output);
    assert!(tex.contains("\\chapter{Part One}"), "{tex}");
    assert!(tex.contains("\\begin{lstlisting}"), "{tex}");
}
