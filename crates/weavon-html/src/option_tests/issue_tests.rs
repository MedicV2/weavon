use super::*;

#[test]
fn i_html_07_a_deep_heading_gets_a_long_number() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Header", "c": [200, ["", [], []], [{"t": "Str", "c": "b"}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "c"}]]}, {"t": "Header", "c": [150, ["", [], []], [{"t": "Str", "c": "d"}]]}]}"###;
    let expected = "<h1 data-number=\"1\"><span class=\"header-section-number\">1</span> a</h1>\n<p class=\"heading\"\ndata-number=\"1.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.1\"><span\nclass=\"header-section-number\">1.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.1</span>\nb</p>\n<h1 data-number=\"2\"><span class=\"header-section-number\">2</span> c</h1>\n<p class=\"heading\"\ndata-number=\"2.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.1\"><span\nclass=\"header-section-number\">2.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.1</span>\nd</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_07_a_deep_heading_counts_from_the_offsets() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    options.number_offset = vec![2, 0, -1];
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [300, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "b"}]]}]}"###;
    let expected = "<p class=\"heading\"><span\nclass=\"header-section-number\">2.0.-1.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.1</span>\na</p>\n<h2><span class=\"header-section-number\">2.1</span> b</h2>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn i_html_09_breaks_at_one_space_in_a_name() {
    let mut options = WriterOptions::default();
    options.columns = 1;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", [], [["a b", "v w"], [" c", "v"], ["d ", "v"], ["e  f g", "v"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><span\ndata-a\nb=\"v w\"\ndata-\nc=\"v\"\ndata-d\n=\"v\"\ndata-e  f\ng=\"v\">x</span></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_09_breaks_at_one_space_in_a_name_html4() {
    let mut options = WriterOptions::default();
    options.columns = 1;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", [], [["a b", "v w"], [" c", "v"], ["d ", "v"], ["e  f g", "v"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><span\na\nb=\"v w\"\nc=\"v\"\nd\n=\"v\"\ne  f\ng=\"v\">x</span></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn i_html_09_a_first_space_joins_the_space_before_the_name() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", [], [[" a", "v"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><span a=\"v\">x</span></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn i_html_09_breaks_in_a_heading_name() {
    let mut options = WriterOptions::default();
    options.columns = 1;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], [["a b", "v"]]], [{"t": "Str", "c": "h"}]]}]}"###;
    let expected = "<h1\ndata-a\nb=\"v\">h</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_12_csl_no_emph_style_in_a_link() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Span", "c": [["", ["csl-no-emph"], [["style", "s"]]], [{"t": "Str", "c": "x"}]]}], ["u", ""]]}]}]}"###;
    let expected = "<p><a href=\"u\"><span style=\"font-style:normal;\">x</span></a></p>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute style=\"s\".\n"];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_12_csl_no_strong_style_in_a_mark() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", ["mark"], []], [{"t": "Span", "c": [["", ["csl-no-strong"], [["style", "s"]]], [{"t": "Str", "c": "x"}]]}]]}]}]}"###;
    let expected = "<p><mark><span style=\"font-weight:normal;\">x</span></mark></p>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute style=\"s\".\n"];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_12_csl_no_smallcaps_style_in_small_caps() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "SmallCaps", "c": [{"t": "Span", "c": [["", ["csl-no-smallcaps"], [["style", "s"]]], [{"t": "Str", "c": "x"}]]}]}]}]}"###;
    let expected =
        "<p><span class=\"smallcaps\"><span\nstyle=\"font-variant:normal;\">x</span></span></p>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute style=\"s\".\n"];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_13_warnings_of_a_note_in_a_note() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Code", "c": [["", [], [["k", "1"], ["k", "2"]]], "c"]}]}]}]}]}]}]}"###;
    let expected = "<p><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></p>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a><a href=\"#fnref1\"\nclass=\"footnote-back\" role=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute k=\"2\".\n"];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_13_warnings_of_a_note_in_a_note_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Code", "c": [["", [], [["k", "1"], ["k", "2"]]], "c"]}]}]}]}]}]}]}"###;
    let expected = "<p><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"><sup>1</sup></a></p>\n<div class=\"footnotes footnotes-end-of-document\">\n<hr />\n<ol>\n<li id=\"fn1\"><p><a href=\"#fn1\" class=\"footnote-ref\"\nid=\"fnref1\"><sup>1</sup></a><a href=\"#fnref1\"\nclass=\"footnote-back\">↩\u{fe0e}</a></p></li>\n</ol>\n</div>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute k=\"2\".\n"];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn i_html_18_span_then_code() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", [], [["a", "1"], ["a", "2"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Code", "c": [["", [], [["b", "1"], ["b", "2"]]], "c"]}]}]}"###;
    let expected = "<p><span data-a=\"1\">x</span><code data-b=\"1\">c</code></p>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute a=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute b=\"2\".\n",
    ];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_18_span_in_a_link_then_span() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["", [], [["a", "1"], ["a", "2"]]], [{"t": "Span", "c": [["", [], [["b", "1"], ["b", "2"]]], [{"t": "Str", "c": "x"}]]}], ["u", ""]]}, {"t": "Span", "c": [["", [], [["c", "1"], ["c", "2"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><a href=\"u\" data-a=\"1\"><span data-b=\"1\">x</span></a><span\ndata-c=\"1\">x</span></p>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute b=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute a=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute c=\"2\".\n",
    ];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_18_image_then_span() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], [["a", "1"], ["a", "2"]]], [{"t": "Str", "c": "x"}], ["i.png", ""]]}, {"t": "Span", "c": [["", [], [["b", "1"], ["b", "2"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected =
        "<p><img src=\"i.png\" data-a=\"1\" alt=\"x\" /><span data-b=\"1\">x</span></p>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute a=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute b=\"2\".\n",
    ];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_18_note_then_span() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Span", "c": [["", [], [["a", "1"], ["a", "2"]]], [{"t": "Str", "c": "x"}]]}]}]}, {"t": "Span", "c": [["", [], [["b", "1"], ["b", "2"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a><span data-b=\"1\">x</span></p>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p><span data-a=\"1\">x</span><a href=\"#fnref1\"\nclass=\"footnote-back\" role=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute a=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute b=\"2\".\n",
    ];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_18_figure_warnings_come_before_the_content_warnings() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], [["style", "1"], ["style", "2"]]], [null, [{"t": "Plain", "c": [{"t": "Span", "c": [["", [], [["lang", "1"], ["lang", "2"]]], [{"t": "Str", "c": "c"}]]}]}]], [{"t": "CodeBlock", "c": [["", [], [["title", "1"], ["title", "2"]]], "x"]}]]}]}"###;
    let expected = "<figure style=\"1\">\n<pre title=\"1\"><code>x</code></pre>\n<figcaption><span lang=\"1\">c</span></figcaption>\n</figure>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute style=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute title=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute lang=\"2\".\n",
    ];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_18_wrapper_warnings_come_after_the_block_warnings() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["k"], [["wrapper", "1"], ["data-z", "1"], ["data-z", "2"]]], [{"t": "BlockQuote", "c": [{"t": "Para", "c": [{"t": "Span", "c": [["", [], [["title", "1"], ["title", "2"]]], [{"t": "Str", "c": "s"}]]}]}]}]]}]}"###;
    let expected =
        "<blockquote class=\"k\" data-z=\"1\">\n<p><span title=\"1\">s</span></p>\n</blockquote>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute title=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute data-z=\"2\".\n",
    ];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn i_html_18_warnings_of_nested_wrappers_come_from_the_inside_out() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", [], [["wrapper", "1"], ["data-a", "1"], ["data-a", "2"]]], [{"t": "Div", "c": [["", [], [["wrapper", "1"], ["data-b", "1"], ["data-b", "2"]]], [{"t": "CodeBlock", "c": [["", [], [["title", "1"], ["title", "2"]]], "x"]}]]}]]}]}"###;
    let expected = "<pre title=\"1\" data-b=\"1\" data-a=\"1\"><code>x</code></pre>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute title=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute data-b=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute data-a=\"2\".\n",
    ];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_18_cell_warnings_come_after_the_content_warnings() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], [["lang", "1"], ["lang", "2"]]], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Span", "c": [["", [], [["title", "1"], ["title", "2"]]], [{"t": "Str", "c": "s"}]]}]}]], [["", [], [["role", "1"], ["role", "2"]]], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Code", "c": [["", [], [["data-z", "1"], ["data-z", "2"]]], "c"]}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<tbody>\n<tr>\n<td lang=\"1\"><p><span title=\"1\">s</span></p></td>\n<td role=\"1\"><p><code data-z=\"1\">c</code></p></td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute title=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute lang=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute data-z=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute role=\"2\".\n",
    ];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_18_head_cell_warnings_come_after_the_content_warnings_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignCenter"}, {"t": "ColWidthDefault"}]], [["", [], []], [[["", [], [["data-r", "1"], ["data-r", "2"]]], [[["x", ["k"], [["lang", "1"], ["lang", "2"]]], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Span", "c": [["", [], [["title", "1"], ["title", "2"]]], [{"t": "Str", "c": "s"}]]}]}]]]]]], [[["", [], []], 0, [], []]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<thead>\n<tr data-r=\"1\">\n<th id=\"x\" class=\"k\" align=\"center\" lang=\"1\"><span\ntitle=\"1\">s</span></th>\n</tr>\n</thead>\n<tbody>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute title=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute lang=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute data-r=\"2\".\n",
    ];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn i_html_29_wrapper_attributes_on_formatting() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["w", ["c"], [["wrapper", "1"], ["data-k", "v"]]], [{"t": "Plain", "c": [{"t": "Emph", "c": [{"t": "Str", "c": "e"}]}, {"t": "Space"}, {"t": "Strong", "c": [{"t": "Str", "c": "s"}]}, {"t": "Underline", "c": [{"t": "Str", "c": "u"}]}, {"t": "Strikeout", "c": [{"t": "Str", "c": "d"}]}, {"t": "SoftBreak"}, {"t": "Superscript", "c": [{"t": "Str", "c": "p"}]}, {"t": "Subscript", "c": [{"t": "Str", "c": "b"}]}, {"t": "SmallCaps", "c": [{"t": "Str", "c": "c"}]}, {"t": "Str", "c": "t"}, {"t": "LineBreak"}, {"t": "RawInline", "c": ["html", "<b>"]}]}]]}]}"###;
    let expected = "<em id=\"w\" class=\"c\" data-k=\"v\">e</em> <strong id=\"w\" class=\"c\"\ndata-k=\"v\">s</strong><u id=\"w\" class=\"c\" data-k=\"v\">u</u><del id=\"w\"\nclass=\"c\" data-k=\"v\">d</del> <sup id=\"w\" class=\"c\"\ndata-k=\"v\">p</sup><sub id=\"w\" class=\"c\" data-k=\"v\">b</sub><span\nclass=\"smallcaps\" id=\"w\" class=\"c\" data-k=\"v\">c</span>t<br id=\"w\"\nclass=\"c\" data-k=\"v\" />\n<b>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_29_wrapper_attributes_on_code_and_math() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["w", ["c"], [["wrapper", "1"], ["data-k", "v"]]], [{"t": "Plain", "c": [{"t": "Code", "c": [["", ["x"], [["k", "1"], ["k", "2"]]], "c"]}, {"t": "Code", "c": [["", ["variable"], []], "v"]}, {"t": "Code", "c": [["", ["python"], []], "a = 1"]}, {"t": "Math", "c": [{"t": "InlineMath"}, "x"]}, {"t": "Math", "c": [{"t": "DisplayMath"}, "y"]}]}]]}]}"###;
    let expected = "<code class=\"x\" data-k=\"1\" id=\"w\" class=\"c\" data-k=\"v\">c</code><var\nid=\"w\" class=\"c\" data-k=\"v\">v</var><code class=\"sourceCode python\"\nid=\"w\" class=\"c\"\ndata-k=\"v\">a <span class=\"op\">=</span> <span class=\"dv\">1</span></code><math display=\"inline\" xmlns=\"http://www.w3.org/1998/Math/MathML\"><semantics><mi>x</mi><annotation encoding=\"application/x-tex\">x</annotation></semantics></math><math display=\"block\" xmlns=\"http://www.w3.org/1998/Math/MathML\"><semantics><mi>y</mi><annotation encoding=\"application/x-tex\">y</annotation></semantics></math>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute k=\"2\".\n"];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_29_wrapper_attributes_on_links_notes_and_media() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["w", ["c"], [["wrapper", "1"], ["data-k", "v"]]], [{"t": "Plain", "c": [{"t": "Link", "c": [["", [], [["k", "1"]]], [{"t": "Str", "c": "l"}], ["u", ""]]}, {"t": "Image", "c": [["", [], []], [{"t": "Str", "c": "i"}], ["i.png", ""]]}, {"t": "Image", "c": [["", [], [["k", "1"]]], [{"t": "Str", "c": "v"}], ["v.mp4", ""]]}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Emph", "c": [{"t": "Str", "c": "n"}]}]}]}]}]]}]}"###;
    let expected = "<a href=\"u\" data-k=\"1\" id=\"w\" class=\"c\" data-k=\"v\">l</a><img src=\"i.png\"\nalt=\"i\" id=\"w\" class=\"c\" data-k=\"v\" /><video src=\"v.mp4\" data-k=\"1\"\ncontrols=\"\" id=\"w\" class=\"c\" data-k=\"v\"><a href=\"v.mp4\">v</a></video><a\nhref=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\" role=\"doc-noteref\" id=\"w\"\nclass=\"c\" data-k=\"v\"><sup>1</sup></a>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p><em>n</em><a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_29_wrapper_attributes_on_spans_and_quotes() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["w", ["c"], [["wrapper", "1"], ["data-k", "v"]]], [{"t": "Plain", "c": [{"t": "Span", "c": [["", ["mark"], []], [{"t": "Str", "c": "m"}]]}, {"t": "Span", "c": [["", ["csl-no-emph"], []], [{"t": "Str", "c": "y"}]]}, {"t": "Span", "c": [["s", [], [["k", "1"]]], [{"t": "Str", "c": "z"}]]}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], [{"t": "Str", "c": "c"}]]}, {"t": "Quoted", "c": [{"t": "DoubleQuote"}, [{"t": "Emph", "c": [{"t": "Str", "c": "q"}]}, {"t": "Str", "c": "x"}, {"t": "Quoted", "c": [{"t": "SingleQuote"}, [{"t": "Strong", "c": [{"t": "Str", "c": "r"}]}]]}]]}]}]]}]}"###;
    let expected = "<mark id=\"w\" class=\"c\" data-k=\"v\">m</mark><span\nstyle=\"font-style:normal;\" id=\"w\" class=\"c\" data-k=\"v\">y</span><span\nid=\"s\" data-k=\"1\" id=\"w\" class=\"c\" data-k=\"v\">z</span><span\nclass=\"citation\" data-cites=\"k\" id=\"w\" class=\"c\" data-k=\"v\">c</span>“<em\nid=\"w\" class=\"c\" data-k=\"v\">q</em>x‘<strong id=\"w\" class=\"c\"\ndata-k=\"v\">r</strong>’”\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_29_wrapper_attributes_on_q_tags_and_references() {
    let mut options = WriterOptions::default();
    options.html_q_tags = true;
    options.email_obfuscation = ObfuscationMethod::ReferenceObfuscation;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["w", ["c"], [["wrapper", "1"], ["data-k", "v"]]], [{"t": "Plain", "c": [{"t": "Quoted", "c": [{"t": "DoubleQuote"}, [{"t": "Emph", "c": [{"t": "Str", "c": "q"}]}]]}, {"t": "Link", "c": [["", ["k"], []], [{"t": "Str", "c": "me@x.org"}], ["mailto:me@x.org", ""]]}]}]]}]}"###;
    let expected = "<q id=\"w\" class=\"c\" data-k=\"v\"><em>q</em></q><a\nhref=\"&#x6d;&#x61;&#x69;&#108;&#116;&#x6f;&#58;&#x6d;&#x65;&#64;&#120;&#46;&#x6f;&#114;&#x67;\"\nclass=\"email k\" id=\"w\" class=\"c\"\ndata-k=\"v\">&#x6d;&#x65;&#64;&#120;&#46;&#x6f;&#114;&#x67;</a>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_29_wrapper_attributes_on_mathjax() {
    let mut options = WriterOptions::default();
    options.html_math_method = HtmlMathMethod::MathJax(weavon_ast::Text::default());
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["w", ["c"], [["wrapper", "1"], ["data-k", "v"]]], [{"t": "Plain", "c": [{"t": "Math", "c": [{"t": "InlineMath"}, "x"]}]}]]}]}"###;
    let expected = "<span class=\"math inline\" id=\"w\" class=\"c\" data-k=\"v\">\\(x\\)</span>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_29_wrapper_attributes_on_katex() {
    let mut options = WriterOptions::default();
    options.html_math_method = HtmlMathMethod::KaTex(weavon_ast::Text::default());
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["w", ["c"], [["wrapper", "1"], ["data-k", "v"]]], [{"t": "Plain", "c": [{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}]}]]}]}"###;
    let expected = "<span class=\"math display\" id=\"w\" class=\"c\" data-k=\"v\">x</span>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_29_wrapper_attributes_on_webtex() {
    let mut options = WriterOptions::default();
    options.html_math_method =
        HtmlMathMethod::WebTex("https://latex.codecogs.com/png.latex?".into());
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["w", ["c"], [["wrapper", "1"], ["data-k", "v"]]], [{"t": "Plain", "c": [{"t": "Math", "c": [{"t": "InlineMath"}, "x"]}]}]]}]}"###;
    let expected = "<img style=\"vertical-align:middle\"\nsrc=\"https://latex.codecogs.com/png.latex?%5Ctextstyle%20x\" alt=\"x\"\ntitle=\"x\" class=\"math inline\" id=\"w\" class=\"c\" data-k=\"v\" />\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_29_wrapper_attributes_on_gladtex() {
    let mut options = WriterOptions::default();
    options.html_math_method = HtmlMathMethod::GladTex;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["w", ["c"], [["wrapper", "1"], ["data-k", "v"]]], [{"t": "Plain", "c": [{"t": "Math", "c": [{"t": "InlineMath"}, "x"]}]}]]}]}"###;
    let expected = "<eq env=\"math\" id=\"w\" class=\"c\" data-k=\"v\">x</eq>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_29_wrapper_attributes_on_formatting_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["w", ["c"], [["wrapper", "1"], ["data-k", "v"]]], [{"t": "Plain", "c": [{"t": "Emph", "c": [{"t": "Str", "c": "e"}]}, {"t": "Span", "c": [["", [], [["k", "1"]]], [{"t": "Str", "c": "s"}]]}, {"t": "LineBreak"}]}]]}]}"###;
    let expected = "<em id=\"w\" class=\"c\" data-k=\"v\">e</em><span k=\"1\" id=\"w\" class=\"c\"\ndata-k=\"v\">s</span><br id=\"w\" class=\"c\" data-k=\"v\" />\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn i_html_29_wrapper_attributes_on_a_csl_entry_paragraph() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["csl-entry"], []], [{"t": "Div", "c": [["w", ["c"], [["wrapper", "1"], ["data-k", "v"]]], [{"t": "Para", "c": [{"t": "Emph", "c": [{"t": "Str", "c": "e"}]}, {"t": "Str", "c": "t"}]}]]}]]}]}"###;
    let expected = "<div class=\"csl-entry\" role=\"listitem\">\n<em id=\"w\" class=\"c\" data-k=\"v\">e</em>t\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_31_notes_after_a_column_wrapper() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["column"], [["wrapper", "1"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}]}"###;
    let expected = "<h1 class=\"column\">h<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<p class=\"column\">p</p>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_31_notes_after_a_column_wrapper_with_section_divs() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["column"], [["wrapper", "1"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "m"}]}]}]}]}"###;
    let expected = "<section class=\"level1\" class=\"column\">\n<h1>h<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<p>p</p>\n</section>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n<p>a<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></p>\n<aside id=\"footnotes-2\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol start=\"2\">\n<li id=\"fn2\"><p>m<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_31_section_notes_take_the_wrapper_attributes() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["column"], [["wrapper", "1"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}]}"###;
    let expected = "<h1 class=\"column\">h<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<p class=\"column\">p</p>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-section\"\nrole=\"doc-footnote\" class=\"column\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_31_notes_of_a_nested_section_take_the_wrapper_attributes() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["cell"], [["wrapper", "1"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "s"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "o"}]}]}]}]]}]}"###;
    let expected = "<h1 class=\"cell\">h<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<h2 class=\"cell\">s</h2>\n<p class=\"cell\">p<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></p>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\" class=\"cell\">\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n<li id=\"fn2\"><p>o<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_31_a_section_wrapper_keeps_its_notes_to_the_end() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["section"], [["wrapper", "1"]]], [{"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}]}]}"###;
    let expected = "<p class=\"section\">p<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></p>\n<p>a</p>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_31_a_section_wrapper_writes_its_block_at_its_own_level() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["section"], [["wrapper", "1"]]], [{"t": "BlockQuote", "c": [{"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}, {"t": "Para", "c": [{"t": "Str", "c": "q"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "m"}]}]}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}]}]}"###;
    let expected = "<blockquote class=\"section\">\n<p>p<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></p>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n<p>q<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></p>\n<aside id=\"footnotes-2\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol start=\"2\">\n<li id=\"fn2\"><p>m<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n</blockquote>\n<p>a</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_31_the_outer_wrapper_sets_the_level() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["section"], [["wrapper", "1"]]], [{"t": "Div", "c": [["", ["cell"], [["wrapper", "1"]]], [{"t": "BlockQuote", "c": [{"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}]}]]}]]}, {"t": "Div", "c": [["", ["cell"], [["wrapper", "1"]]], [{"t": "Div", "c": [["", ["section"], [["wrapper", "1"]]], [{"t": "BlockQuote", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "m"}]}]}]}]}]]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}]}]}"###;
    let expected = "<blockquote class=\"cell\" class=\"section\">\n<p>p<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></p>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n</blockquote>\n<blockquote class=\"section\" class=\"cell\">\n<p>q<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></p>\n</blockquote>\n<aside id=\"footnotes-2\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol start=\"2\">\n<li id=\"fn2\"><p>m<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n<p>a</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_31_a_cell_wrapper_writes_its_block_at_its_own_level() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["cell"], [["wrapper", "1"]]], [{"t": "BlockQuote", "c": [{"t": "Div", "c": [["", ["section"], []], [{"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}]}]}"###;
    let expected = "<blockquote class=\"cell\">\n<section>\n<p>p<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></p>\n</section>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n<p>q</p>\n</blockquote>\n<p>a</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_31_notes_in_items_and_cells_of_a_section_wrapper() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["section"], [["wrapper", "1"]]], [{"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}], [{"t": "Plain", "c": [{"t": "Str", "c": "q"}]}]]}]]}, {"t": "Div", "c": [["", ["section"], [["wrapper", "1"]]], [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "m"}]}]}]}]]]]}]]}, {"t": "Div", "c": [["", ["section"], [["wrapper", "1"]]], [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "o"}]}]}]}]]]]]]], [["", [], []], []]]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}]}]}"###;
    let expected = "<ul class=\"section\">\n<li>p<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside></li>\n<li>q</li>\n</ul>\n<dl class=\"section\">\n<dt>t</dt>\n<dd>\nd<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a>\n<aside id=\"footnotes-2\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol start=\"2\">\n<li id=\"fn2\"><p>m<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n</dd>\n</dl>\n<table class=\"section\">\n<tbody>\n<tr>\n<td>c<a href=\"#fn3\" class=\"footnote-ref\" id=\"fnref3\"\nrole=\"doc-noteref\"><sup>3</sup></a>\n<aside id=\"footnotes-3\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol start=\"3\">\n<li id=\"fn3\"><p>o<a href=\"#fnref3\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside></td>\n</tr>\n</tbody>\n</table>\n<p>a</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_31_a_note_in_a_note_of_a_section_wrapper_html4() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["section"], [["wrapper", "1"]]], [{"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "y"}]}]}]}, {"t": "Para", "c": [{"t": "Str", "c": "z"}]}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}]}]}"###;
    let expected = "<p class=\"section\">p<a href=\"#fn1\" class=\"footnote-ref\"\nid=\"fnref1\"><sup>1</sup></a></p>\n<p>a</p>\n<div class=\"footnotes footnotes-end-of-block\">\n<ol start=\"2\">\n<li id=\"fn1\"><p>x<a href=\"#fn1\" class=\"footnote-ref\"\nid=\"fnref1\"><sup>1</sup></a></p>\n<div class=\"footnotes footnotes-end-of-block\">\n<ol>\n<li id=\"fn1\"><p>y<a href=\"#fnref1\" class=\"footnote-back\">↩\u{fe0e}</a></p></li>\n</ol>\n</div>\n<p>z<a href=\"#fnref1\" class=\"footnote-back\">↩\u{fe0e}</a></p></li>\n</ol>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn i_html_31_notes_after_the_heading_of_a_section_div_in_a_section_wrapper() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["section"], [["wrapper", "1"]]], [{"t": "BlockQuote", "c": [{"t": "Div", "c": [["d", ["section"], []], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "o"}]}]}]}]]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}]}]}"###;
    let expected = "<blockquote class=\"section\">\n<h1 id=\"d\">h<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\" id=\"d\">\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n<p>p<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></p>\n<aside id=\"footnotes-2\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol start=\"2\">\n<li id=\"fn2\"><p>o<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n</blockquote>\n<p>a</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_33_notes_after_the_section_of_a_cell_wrapper() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["cell"], [["wrapper", "1"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Note", "c": [{"t": "Plain", "c": []}]}]]}]]}]}"###;
    let expected = "<section class=\"level1\" class=\"cell\">\n<h1><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n</section>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol>\n<li id=\"fn1\"><a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></li>\n</ol>\n</aside>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_32_text_warnings_come_before_heading_warnings() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], [["k", "v"], ["k", "w"]]], [{"t": "Span", "c": [["", [], [["r", "1"], ["r", "2"]]], [{"t": "Str", "c": "x"}]]}]]}]}"###;
    let expected = "<h1 data-k=\"v\"><span data-r=\"1\">x</span></h1>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute r=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute k=\"w\".\n",
    ];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_32_text_warnings_come_before_heading_warnings_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], [["k", "v"], ["k", "w"]]], [{"t": "Span", "c": [["", [], [["r", "1"], ["r", "2"]]], [{"t": "Str", "c": "x"}]]}]]}]}"###;
    let expected = "<h1><span r=\"1\">x</span></h1>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute r=\"2\".\n"];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn i_html_32_text_warnings_come_before_section_warnings() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    options.number_sections = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [2, ["h", [], [["k", "v"], ["k", "w"]]], [{"t": "Span", "c": [["", [], [["r", "1"], ["r", "2"]]], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Para", "c": [{"t": "Span", "c": [["", [], [["p", "1"], ["p", "2"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<section id=\"h\" class=\"level2\" data-number=\"1\" data-k=\"v\">\n<h2 data-number=\"1\" data-k=\"v\"><span\nclass=\"header-section-number\">1</span> <span data-r=\"1\">x</span></h2>\n<p><span data-p=\"1\">x</span></p>\n</section>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute r=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute k=\"w\".\n",
        "[WARNING] Ignoring duplicate attribute p=\"2\".\n",
        "[WARNING] Ignoring duplicate attribute k=\"w\".\n",
    ];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_24_figure_in_a_definition_list() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "Figure", "c": [["", [], [["role", "1"], ["role", "2"]]], [null, []], [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}]]]]}]}"###;
    let expected = "<dl>\n<dt>t</dt>\n<dd>\n<figure role=\"1\">\nx\n</figure>\n</dd>\n</dl>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute role=\"2\".\n"];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_24_code_in_an_image_description() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], []], [{"t": "Code", "c": [["", [], [["data-x", "1"], ["data-x", "2"]]], "c"]}], ["i.png", ""]]}]}]}"###;
    let expected = "<p><img src=\"i.png\" alt=\"c\" /></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_24_reduced_tree_45() {
    let mut options = WriterOptions::default();
    options.columns = 40;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Note", "c": [{"t": "LineBlock", "c": [[{"t": "Code", "c": [["1a", [], [["role", "50%"], ["role", "v"]]], "c"]}]]}]}]}]}]}]}"###;
    let expected = "<p><a href=\"#fn1\" class=\"footnote-ref\"\nid=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></p>\n<section id=\"footnotes\"\nclass=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p><a href=\"#fn1\"\nclass=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a><a\nhref=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute role=\"v\".\n"];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_24_reduced_tree_277() {
    let mut options = WriterOptions::default();
    options.wrap_text = WrapOption::WrapPreserve;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Code", "c": [["x y", [], [["data-x", "10"], ["data-x", "50%"]]], "c"]}]}]}]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignRight"}, {"t": "ColWidthDefault"}]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignLeft"}, 2, 1, [{"t": "Plain", "c": [{"t": "Code", "c": [["i", [], [["title", "2in"], ["title", "v"]]], "a b"]}]}]], [["", [], []], {"t": "AlignCenter"}, 1, 2, []]]]]], [[["", [], []], 0, [[["", [], []], []]], [[["", [], []], []]]]], [["", [], []], []]]}]}]}]}"###;
    let expected = "<p><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\" role=\"doc-noteref\"><sup>1</sup></a></p>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\" role=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\" role=\"doc-noteref\"><sup>1</sup></a></p>\n<table>\n<thead>\n<tr>\n<th style=\"text-align: left;\"><code id=\"i\" title=\"2in\">a b</code></th>\n</tr>\n</thead>\n<tbody>\n<tr>\n<th style=\"text-align: right;\"></th>\n</tr>\n\n<tr>\n<td style=\"text-align: right;\"></td>\n</tr>\n</tbody>\n</table>\n<a href=\"#fnref1\" class=\"footnote-back\" role=\"doc-backlink\">↩\u{fe0e}</a></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[
        "[WARNING] Ignoring duplicate attribute data-x=\"50%\".\n",
        "[WARNING] Ignoring duplicate attribute title=\"v\".\n",
    ];
    check(doc, &options, Version::Html5, expected, warnings);
}
