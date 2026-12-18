use super::*;

#[test]
fn rh01_section_numbers_wrap_around() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    options.number_offset = vec![9223372036854775807];
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}]]}]}"###;
    let expected = "<h1 data-number=\"-9223372036854775808\"><span\nclass=\"header-section-number\">-9223372036854775808</span> x</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh03_duplicate_keys_warn_and_keep_the_first() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", [], [["foo", "1"], ["foo", "2"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><span data-foo=\"1\">x</span></p>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute foo=\"2\".\n"];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh03_empty_key_is_dropped() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", [], [["", "v"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><span>x</span></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f07_duplicates_classes_and_id_keys() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["i", ["a", "a", ""], [["k", "1"], ["k", "2"], ["id", "q"], ["class", "z"], ["inlist", "v"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><span id=\"i\" class=\"a\" data-k=\"1\" id=\"q\" class=\"z\"\ndata-inlist=\"v\">x</span></p>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute k=\"2\".\n"];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f07_html4_identifier_needs_a_letter() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [[" ", [], []], [{"t": "Str", "c": "x"}]]}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "x"}], ["#1a", ""]]}, {"t": "Span", "c": [["1a", [], []], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected =
        "<p><span id=\"id_ \">x</span><a href=\"#id_1a\">x</a><span\nid=\"id_1a\">x</span></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn f07_html4_heading_keeps_few_keys() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [2, ["h", [], [["hidden", "v"], ["title", "t"], ["lang", "en"], ["onclick", "f"], ["rel", "r"], ["k", "v"]]], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<h2 title=\"t\" lang=\"en\" onclick=\"f\" id=\"h\">z</h2>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn f07_heading_role_moves_to_a_section() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [2, ["h", ["c"], [["role", "v"], ["k", "w"]]], [{"t": "Str", "c": "z"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]}"###;
    let expected = "<section id=\"h\" class=\"c\" role=\"v\" data-k=\"w\">\n<h2 class=\"c\" data-k=\"w\">z</h2>\n<p>p</p>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f07_heading_epub_type_moves_to_a_section() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [2, ["h", [], [["epub:type", "v"]]], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<div id=\"h\" epub:type=\"v\">\n<h2>z</h2>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn rh04_id_prefix_changes_internal_links() {
    let mut options = WriterOptions::default();
    options.identifier_prefix = "p-".into();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "x"}], ["#x", ""]]}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "x"}], ["u#x", ""]]}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "x"}], ["#", ""]]}, {"t": "Image", "c": [["", [], []], [{"t": "Str", "c": "x"}], ["#i", ""]]}]}]}"###;
    let expected = "<p><a href=\"#p-x\">x</a><a href=\"u#x\">x</a><a href=\"#p-\">x</a><img\nsrc=\"#i\" alt=\"x\" /></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f13_html4_id_prefix_is_percent_encoded() {
    let mut options = WriterOptions::default();
    options.identifier_prefix = "a\"<".into();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "x"}], ["#x", ""]]}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}]}"###;
    let expected = "<p><a href=\"#a%22%3Cx\">x</a><a href=\"#a%22%3Cfn1\" class=\"footnote-ref\"\nid=\"a&quot;&lt;fnref1\"><sup>1</sup></a></p>\n<div class=\"footnotes footnotes-end-of-document\">\n<hr />\n<ol>\n<li id=\"a&quot;&lt;fn1\"><p>n<a href=\"#a%22%3Cfnref1\"\nclass=\"footnote-back\">↩\u{fe0e}</a></p></li>\n</ol>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn rh05_heading_note_with_section_divs_and_numbers() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    options.number_sections = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["a", [], []], [{"t": "Str", "c": "A"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "x"}]}]}"###;
    let expected = "<section id=\"a\" class=\"level1\" data-number=\"1\">\n<h1 data-number=\"1\"><span class=\"header-section-number\">1</span> A<a\nhref=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<p>x</p>\n</section>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh06_div_without_attributes_is_not_a_section() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", [], []], [{"t": "Header", "c": [1, ["h", [], []], [{"t": "Str", "c": "T"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}]}"###;
    let expected = "<h1 id=\"h\">T</h1>\n<p>p</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh06_div_without_attributes_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", [], []], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "h"}]]}]]}]}"###;
    let expected = "<h1>h</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn rh07_section_notes_with_skipped_levels() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Header", "c": [3, ["", [], []], [{"t": "Str", "c": "h"}]]}, {"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "h"}]]}]}"###;
    let expected = "<h1>h<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<h3>h</h3>\n<h2>h</h2>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh07_section_notes_after_content() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "na"}]}]}]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nh"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "np"}]}]}]}]}"###;
    let expected = "<p>a<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></p>\n<h1>h<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></h1>\n<p>p<a href=\"#fn3\" class=\"footnote-ref\" id=\"fnref3\"\nrole=\"doc-noteref\"><sup>3</sup></a></p>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-section\"\nrole=\"doc-footnote\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>na<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n<li id=\"fn2\"><p>nh<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n<li id=\"fn3\"><p>np<a href=\"#fnref3\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh08_block_notes_after_a_heading_with_section_divs() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "x"}]}]}"###;
    let expected = "<section class=\"level1\">\n<h1>h<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n<p>x</p>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f11_block_notes_after_a_heading_get_its_id() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["a", [], []], [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nh"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]}"###;
    let expected = "<h1 id=\"a\">h<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\" id=\"a\">\n<ol>\n<li id=\"fn1\"><p>nh<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n<p>p</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f11_section_notes_without_headings() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "np"}]}]}]}]}"###;
    let expected = "<p>p<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></p>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>np<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh09_reference_obfuscation_keeps_structure() {
    let mut options = WriterOptions::default();
    options.email_obfuscation = ObfuscationMethod::ReferenceObfuscation;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["id", ["class"], [["foo", "v"]]], [{"t": "Emph", "c": [{"t": "Str", "c": "x"}]}], ["mailto:a@b", "title"]]}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "a"}, {"t": "Space"}, {"t": "Code", "c": [["", [], []], "c d"]}], ["mailto:a@b", ""]]}]}]}"###;
    let expected = "<p><a href=\"&#x6d;&#x61;&#x69;&#108;&#116;&#x6f;&#58;&#x61;&#64;&#98;\"\nid=\"id\" class=\"email class\" data-foo=\"v\"><em>&#120;</em></a><a\nhref=\"&#x6d;&#x61;&#x69;&#108;&#116;&#x6f;&#58;&#x61;&#64;&#98;\"\nclass=\"email\">&#x61;&#32;<code>&#x63;&#32;&#100;</code></a></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f12_mailto_link_has_no_title() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["i", ["c"], []], [{"t": "Str", "c": "me"}], ["mailto:me@x.y", "T"]]}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "me"}], ["MAILTO:me@x.y", "T"]]}]}]}"###;
    let expected = "<p><a href=\"mailto:me@x.y\" id=\"i\" class=\"c\">me</a><a\nhref=\"MAILTO:me@x.y\" title=\"T\">me</a></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh10_span_stops_at_the_row_heads() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 1, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 2, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<tbody>\n<tr>\n<th>A</th>\n<td></td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh10_span_stops_at_the_row_heads_after_a_cell() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 2, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 3, [{"t": "Plain", "c": [{"t": "Str", "c": "B"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected =
        "<table>\n<tbody>\n<tr>\n<th>A</th>\n<th>B</th>\n<td></td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh11_empty_head_row_gives_no_head() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], [[["", [], []], []]]], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<tbody>\n<tr>\n<td>A</td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f10_blank_head_and_foot_are_dropped() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, []]]]]], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]]]]]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, []]]]]]]}]}"###;
    let expected = "<table>\n<tbody>\n<tr>\n<td>b</td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f10_head_cell_with_attributes_stays() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], [[["", [], []], [[["ci", [], []], {"t": "AlignDefault"}, 1, 1, []]]]]], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]]]]]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": []}]]]]]]]}]}"###;
    let expected = "<table>\n<thead>\n<tr>\n<th id=\"ci\"></th>\n</tr>\n</thead>\n<tbody>\n<tr>\n<td>b</td>\n</tr>\n</tbody><tfoot>\n<tr>\n<td></td>\n</tr>\n</tfoot>\n\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn n05_empty_head_cell_with_alignment_stays() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignCenter"}, 1, 1, []]]]]], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<thead>\n<tr>\n<th style=\"text-align: center;\"></th>\n</tr>\n</thead>\n<tbody>\n<tr>\n<td>A</td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn n05_empty_foot_cell_with_a_span_stays() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "B"}]}]]]]]]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 2, []]]]]]]}]}"###;
    let expected = "<table>\n<tbody>\n<tr>\n<td>A</td>\n<td>B</td>\n</tr>\n</tbody><tfoot>\n<tr>\n<td colspan=\"2\"></td>\n</tr>\n</tfoot>\n\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn n05_colgroup_before_a_foot() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "f"}]}]]]]]]]}]}"###;
    let expected = "<table style=\"width:50%;\">\n<colgroup>\n<col style=\"width: 50%\" />\n</colgroup>\n<tfoot>\n<tr>\n<td>f</td>\n</tr>\n</tfoot>\n\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn n06_offsets_count_from_level_one() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    options.number_offset = vec![1];
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Header", "c": [7, ["", [], []], [{"t": "Str", "c": "b"}]]}, {"t": "Header", "c": [0, ["", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<h2 data-number=\"1.1\"><span class=\"header-section-number\">1.1</span>\na</h2>\n<p class=\"heading\" data-number=\"1.1.0.0.0.0.1\"><span\nclass=\"header-section-number\">1.1.0.0.0.0.1</span> b</p>\n<p data-number=\"\">z</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn n06_offsets_and_level_zero_in_html4() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    options.section_divs = true;
    options.number_offset = vec![5];
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [0, ["", [], []], [{"t": "Str", "c": "z"}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "a"}]]}]}"###;
    let expected = "<div class=\"section level0\" number=\"\">\n<p>z</p>\n<div class=\"section level1\" number=\"6\">\n<h1><span class=\"header-section-number\">6</span> a</h1>\n</div>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn n06_extreme_offsets() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    options.number_offset = vec![9223372036854775807, -9223372036854775808];
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Header", "c": [4, ["", [], []], [{"t": "Str", "c": "b"}]]}]}"###;
    let expected = "<h2 data-number=\"9223372036854775807.-9223372036854775807\"><span\nclass=\"header-section-number\">9223372036854775807.-9223372036854775807</span>\na</h2>\n<h4 data-number=\"9223372036854775807.-9223372036854775807.0.1\"><span\nclass=\"header-section-number\">9223372036854775807.-9223372036854775807.0.1</span>\nb</h4>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_04_html4_heading_id_pair_goes_away() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [2, ["k0", [], [["id", "v"]]], [{"t": "Str", "c": "x"}]]}]}"###;
    let expected = "<h2 id=\"k0\">x</h2>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r2_05_alt_pair_replaces_the_description() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], [["alt", "v"]]], [{"t": "Str", "c": "x"}], ["u", ""]]}, {"t": "Image", "c": [["", [], [["style", "a"], ["style", "b"], ["width", "50%"]]], [{"t": "Str", "c": "x"}], ["u", ""]]}]}]}"###;
    let expected = "<p><img src=\"u\" alt=\"v\" /><img src=\"u\" style=\"a;b;width:50.0%\"\nalt=\"x\" /></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_06_dimension_spaces_and_rounding() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], [["width", "5\tcm"]]], [{"t": "Str", "c": "x"}], ["u", ""]]}, {"t": "Image", "c": [["", [], [["width", "5\ncm"]]], [{"t": "Str", "c": "x"}], ["u", ""]]}, {"t": "Image", "c": [["", [], [["width", "0.000005cm"]]], [{"t": "Str", "c": "x"}], ["u", ""]]}, {"t": "Image", "c": [["", [], [["width", "1.234575cm"]]], [{"t": "Str", "c": "x"}], ["u", ""]]}, {"t": "Image", "c": [["", [], [["width", "9999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999cm"]]], [{"t": "Str", "c": "x"}], ["u", ""]]}]}]}"###;
    let expected = "<p><img src=\"u\" style=\"width:5cm\" alt=\"x\" /><img src=\"u\"\nstyle=\"width:5cm\" alt=\"x\" /><img src=\"u\" style=\"width:0cm\"\nalt=\"x\" /><img src=\"u\" style=\"width:1.23458cm\" alt=\"x\" /><img src=\"u\"\nstyle=\"width:Infinitycm\" alt=\"x\" /></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_07_html4_identifier_before_the_prefix() {
    let mut options = WriterOptions::default();
    options.identifier_prefix = "p-".into();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["1a", [], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["c", [], []], [{"t": "Str", "c": "x"}]]}]}, {"t": "Para", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "x"}], ["#1a", ""]]}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "x"}], ["u", ""]]}]}]}"###;
    let expected = "<p><span id=\"p-id_1a\">x</span><span id=\"p-c\">x</span></p>\n<p><a href=\"#p-id_1a\">x</a><a href=\"u\">x</a></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn n09_html4_prefix_with_a_digit() {
    let mut options = WriterOptions::default();
    options.identifier_prefix = "1".into();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["c", [], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["1c", [], []], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><span id=\"1c\">x</span><span id=\"1id_1c\">x</span></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r2_09_inner_link_uses_the_span_rules() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Link", "c": [["", ["mark"], []], [{"t": "Str", "c": "x"}], ["u", ""]]}, {"t": "Link", "c": [["i", ["csl-no-emph"], []], [{"t": "Str", "c": "x"}], ["u", ""]]}], ["u", ""]]}]}]}"###;
    let expected = "<p><a href=\"u\"><mark>x</mark><span id=\"i\"\nstyle=\"font-style:normal;\">x</span></a></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_10_notes_of_a_parent_with_an_empty_subsection() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "a"}]}]}]]}, {"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "child"}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "b"}]]}, {"t": "Para", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "b"}]}]}]}]}"###;
    let expected = "<h1><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<h2>child</h2>\n<h1>b</h1>\n<p><a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></p>\n<aside id=\"footnotes-2\" class=\"footnotes footnotes-end-of-section\"\nrole=\"doc-footnote\">\n<hr />\n<ol start=\"2\">\n<li id=\"fn2\"><p>b<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_11_section_div_closes_the_section() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Div", "c": [["d", ["c"], []], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "b"}]]}]]}, {"t": "Header", "c": [0, ["", [], []], [{"t": "Str", "c": "z"}]]}, {"t": "Div", "c": [["e", [], [["k", "v"]]], [{"t": "Header", "c": [0, ["", [], []], [{"t": "Str", "c": "y"}]]}]]}]}"###;
    let expected = "<section class=\"level1\">\n<h1>a</h1>\n</section>\n<section id=\"d\" class=\"level1 c\">\n<h1>b</h1>\n</section>\n<section class=\"level0\">\n<p>z</p>\n</section>\n<section id=\"e\" class=\"level0\" data-k=\"v\">\n<p>y</p>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_12_merged_div_and_heading_pairs_do_not_warn() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], [["foo", "v"]]], [{"t": "Header", "c": [1, ["", [], [["foo", "w"]]], [{"t": "Str", "c": "x"}]]}]]}]}"###;
    let expected =
        "<section id=\"d\" class=\"c\" data-foo=\"w\">\n<h1 data-foo=\"w\">x</h1>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_13_inline_code_with_the_hook_arrow() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Code", "c": [["", [], []], "\u21a9"]}]}]}"###;
    let expected = "<p><code>↩\u{fe0e}</code></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_14_notes_after_a_raw_block_with_a_newline() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}, {"t": "RawBlock", "c": ["html", "x\n"]}]}"###;
    let expected = "<p><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></p>\nx\n\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_15_obfuscation_leaves_notes_alone() {
    let mut options = WriterOptions::default();
    options.email_obfuscation = ObfuscationMethod::ReferenceObfuscation;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}], ["mailto:a@b", ""]]}, {"t": "Link", "c": [["", [], []], [{"t": "LineBreak"}], ["mailto:a@b", ""]]}]}]}"###;
    let expected = "<p><a href=\"&#x6d;&#x61;&#x69;&#108;&#116;&#x6f;&#58;&#x61;&#64;&#98;\"\nclass=\"email\"><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\" role=\"doc-noteref\"><sup>&#x31;</sup></a></a><a\nhref=\"&#x6d;&#x61;&#x69;&#108;&#116;&#x6f;&#58;&#x61;&#64;&#98;\"\nclass=\"email\"><br />&#10;</a></p>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_16_large_column_widths() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 1e+18}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, []]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<colgroup>\n<col style=\"width: 100000000000000000000%\" />\n</colgroup>\n<tbody>\n<tr>\n<td></td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn n08_notes_inside_a_note() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "o"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "i"}]}]}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "j"}]}]}]}]}, {"t": "Str", "c": "b"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "after"}]}]}]}]}"###;
    let expected = "<p>a<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a>b<a href=\"#fn2\" class=\"footnote-ref\"\nid=\"fnref2\" role=\"doc-noteref\"><sup>2</sup></a></p>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>o<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a><a href=\"#fn2\" class=\"footnote-ref\"\nid=\"fnref2\" role=\"doc-noteref\"><sup>2</sup></a><a href=\"#fnref1\"\nclass=\"footnote-back\" role=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n<li id=\"fn2\"><p>after<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn n09_html4_block_notes_after_a_heading() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["a", [], []], [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nh"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]}"###;
    let expected = "<h1 id=\"a\">h<a href=\"#fn1\" class=\"footnote-ref\"\nid=\"fnref1\"><sup>1</sup></a></h1>\n<div class=\"footnotes footnotes-end-of-block\" id=\"a\">\n<ol>\n<li id=\"fn1\"><p>nh<a href=\"#fnref1\" class=\"footnote-back\">↩\u{fe0e}</a></p></li>\n</ol>\n</div>\n<p>p</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r2_cell_alignment_replaces_a_style_pair() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignCenter"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["i", [], [["role", "v"], ["style", "s"]]], {"t": "AlignDefault"}, 1, 1, []]]], [["", [], []], [[["", [], [["style", "s"]]], {"t": "AlignDefault"}, 1, 1, []]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<tbody>\n<tr>\n<td id=\"i\" role=\"v\" style=\"text-align: center;\"></td>\n</tr>\n<tr>\n<td style=\"text-align: center;\"></td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_note_ending_in_a_raw_block() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "RawBlock", "c": ["html", "x\n"]}]}]}]}"###;
    let expected = "<p>a<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></p>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\">x\n\n<a href=\"#fnref1\" class=\"footnote-back\" role=\"doc-backlink\">↩\u{fe0e}</a></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r2_csl_class_with_a_special_span() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["i", ["smallcaps", "csl-no-emph"], [["lang", "en"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["i", ["mark", "csl-no-emph"], [["title", "t"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><span class=\"smallcaps\" id=\"i\" class=\"csl-no-emph\"\nstyle=\"font-style:normal;\" lang=\"en\">x</span><mark id=\"i\"\nclass=\"csl-no-emph\" style=\"font-style:normal;\" title=\"t\">x</mark></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_10_code_block_start_tag() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "CodeBlock", "c": [["", ["xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"], [["k", "v"]]], "ab cdefghijkl"]}, {"t": "CodeBlock", "c": [["", ["xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"], [["k", "v"]]], "a &lt; b\n\n c"]}, {"t": "CodeBlock", "c": [["", ["xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"], [["k", "v"]]], "ab cdefghijkl"]}, {"t": "CodeBlock", "c": [["", ["xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"], [["k", "v"]]], "a &lt; b\n\n c"]}]}"###;
    let expected = "<pre class=\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\" data-k=\"v\"><code>ab cdefghijkl</code></pre>\n<pre class=\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\" data-k=\"v\"><code>a &amp;lt; b\n\n c</code></pre>\n<pre class=\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\"\ndata-k=\"v\"><code>ab cdefghijkl</code></pre>\n<pre class=\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\"\ndata-k=\"v\"><code>a &amp;lt; b\n\n c</code></pre>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_11_section_with_only_empty_blocks() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["c"], []], [{"t": "Para", "c": [{"t": "Str", "c": "p"}]}, {"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "h"}]]}, {"t": "Para", "c": []}]]}, {"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "t"}]]}, {"t": "Para", "c": []}]}"###;
    let expected = "<div class=\"c\">\n<p>p</p>\n<h2>h</h2>\n\n</div>\n<h2>t</h2>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_11_section_divs_with_only_empty_blocks() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "h"}]]}, {"t": "Para", "c": []}, {"t": "RawBlock", "c": ["html", "x\n\n"]}]}"###;
    let expected = "<section class=\"level1\">\n<h1>a</h1>\n<section class=\"level2\">\n<h2>h</h2>\nx\n\n\n</section>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_notes_with_blocks_that_give_no_html() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": []}, {"t": "Plain", "c": [{"t": "Str", "c": "w"}]}]}, {"t": "Note", "c": [{"t": "RawBlock", "c": ["latex", "x"]}]}, {"t": "Note", "c": [{"t": "RawBlock", "c": ["html", ""]}]}]}]}"###;
    let expected = "<p>a<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"><sup>1</sup></a><a\nhref=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"><sup>2</sup></a><a\nhref=\"#fn3\" class=\"footnote-ref\" id=\"fnref3\"><sup>3</sup></a></p>\n<div class=\"footnotes footnotes-end-of-document\">\n<hr />\n<ol>\n<li id=\"fn1\">w<a href=\"#fnref1\" class=\"footnote-back\">↩\u{fe0e}</a></li>\n<li id=\"fn2\"><a href=\"#fnref2\" class=\"footnote-back\">↩\u{fe0e}</a></li>\n<li id=\"fn3\">\n<a href=\"#fnref3\" class=\"footnote-back\">↩\u{fe0e}</a></li>\n</ol>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r3_number_span_space_with_wrap_preserve() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    options.wrap_text = WrapOption::WrapPreserve;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "a"}, {"t": "Space"}, {"t": "LineBreak"}]]}]}"###;
    let expected =
        "<h1 data-number=\"1\"><span class=\"header-section-number\">1</span> a <br />\n</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_obfuscation_of_breaks_and_the_hook_arrow() {
    let mut options = WriterOptions::default();
    options.email_obfuscation = ObfuscationMethod::ReferenceObfuscation;
    options.wrap_text = WrapOption::WrapNone;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "\u21a9"}, {"t": "SoftBreak"}, {"t": "Str", "c": "x"}], ["mailto:a@b", ""]]}]}]}"###;
    let expected = "<p><a href=\"&#x6d;&#x61;&#x69;&#108;&#116;&#x6f;&#58;&#x61;&#64;&#98;\" class=\"email\">&#x21a9;&#65038;&#32;&#120;</a></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_note_with_a_line_break_before_a_paragraph() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Plain", "c": [{"t": "Str", "c": "x"}, {"t": "LineBreak"}]}, {"t": "Para", "c": [{"t": "Str", "c": "y"}]}]}]}]}"###;
    let expected = "<p>a<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"><sup>1</sup></a></p>\n<div class=\"footnotes footnotes-end-of-document\">\n<hr />\n<ol>\n<li id=\"fn1\">x<br />\n\n<p>y<a href=\"#fnref1\" class=\"footnote-back\">↩\u{fe0e}</a></p></li>\n</ol>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r3_number_of_a_div_section_after_the_pairs() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["i", [], [["lang", "10"], ["k", "10"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}]]}]]}]}"###;
    let expected = "<section id=\"i\" lang=\"10\" data-k=\"10\" data-number=\"1\">\n<h1 data-number=\"1\"><span class=\"header-section-number\">1</span> x</h1>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_16_section_class_heading_in_a_div() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", [], []], [{"t": "Header", "c": [1, ["", ["section"], []], [{"t": "Str", "c": "h"}]]}]]}, {"t": "Div", "c": [["d", ["e"], []], [{"t": "Header", "c": [2, ["x", ["section", "c"], []], []]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}]}"###;
    let expected = "<section>\n<h1 class=\"section\">h</h1>\n</section>\n<section id=\"d\" class=\"c e\">\n<h2 id=\"x\" class=\"section c\"></h2>\n<p>p</p>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_16_section_class_heading_in_a_div_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", [], []], [{"t": "Header", "c": [1, ["", ["section"], []], [{"t": "Str", "c": "h"}]]}, {"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "f"}]]}]]}]}"###;
    let expected = "<div>\n<h1 class=\"section\">h</h1>\n<h2>f</h2>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn i_html_16_section_class_heading_with_section_divs() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "p"}]}, {"t": "Header", "c": [1, ["x", ["section"], [["k", "v"]]], [{"t": "Str", "c": "h"}]]}, {"t": "Div", "c": [["", [], []], [{"t": "Header", "c": [1, ["", ["section"], []], [{"t": "Str", "c": "h"}]]}]]}]}"###;
    let expected = "<p>p</p>\n<section id=\"x\" class=\"level1 section\" data-k=\"v\">\n<h1 class=\"section\" data-k=\"v\">h</h1>\n</section>\n<section class=\"level1\">\n<h1 class=\"section\">h</h1>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_19_notes_after_a_section_in_divs() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", [], []], [{"t": "Div", "c": [["1a", [], []], [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "x"}]]}]]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}]}"###;
    let expected = "<div>\n<section id=\"1a\" class=\"level2\">\n<h2>x</h2>\n</section>\n</div>\n<p>a<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></p>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_19_block_notes_in_a_div_that_holds_a_section() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", [], []], [{"t": "Div", "c": [["d", [], []], [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "hn"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "q"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "qn"}]}]}]}]]}]]}]}"###;
    let expected = "<div>\n<h2 id=\"d\">h<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h2>\n<p>q<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></p>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol>\n<li id=\"fn1\"><p>hn<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n<li id=\"fn2\"><p>qn<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_20_div_with_a_section_div_of_the_same_level() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    options.number_offset = vec![5, 0, 1];
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", [], []], [{"t": "Header", "c": [3, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}, {"t": "Div", "c": [["", [], []], [{"t": "Header", "c": [3, ["", [], []], [{"t": "Str", "c": "b"}]]}]]}]]}]}"###;
    let expected = "<div>\n<h3 data-number=\"5.0.2\"><span class=\"header-section-number\">5.0.2</span>\na</h3>\n<p>p</p>\n<h3 data-number=\"5.0.3\"><span class=\"header-section-number\">5.0.3</span>\nb</h3>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_20_div_with_a_section_div_without_numbers() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", [], []], [{"t": "Header", "c": [3, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Div", "c": [["", [], []], [{"t": "Header", "c": [3, ["", [], []], [{"t": "Str", "c": "b"}]]}]]}]]}]}"###;
    let expected = "<div>\n<h3>a</h3>\n<h3>b</h3>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_04_section_notes_before_a_block_without_html() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": []}]}"###;
    let expected = "<h1><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-section\"\nrole=\"doc-footnote\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_04_section_notes_before_an_ignored_raw_block() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "RawBlock", "c": ["latex", "x"]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "b"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "m"}]}]}]]}, {"t": "Para", "c": [{"t": "RawInline", "c": ["latex", "x"]}]}]}"###;
    let expected = "<h1><a href=\"#fn1\" class=\"footnote-ref\"\nid=\"fnref1\"><sup>1</sup></a></h1>\n\n<div class=\"footnotes footnotes-end-of-section\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\">↩\u{fe0e}</a></p></li>\n</ol>\n</div>\n<h1>b<a href=\"#fn2\" class=\"footnote-ref\"\nid=\"fnref2\"><sup>2</sup></a></h1>\n\n<div class=\"footnotes footnotes-end-of-section\">\n<hr />\n<ol start=\"2\">\n<li id=\"fn2\"><p>m<a href=\"#fnref2\" class=\"footnote-back\">↩\u{fe0e}</a></p></li>\n</ol>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r3_02_repeated_special_classes() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", ["mark", "mark"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["kbd", "kbd"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["smallcaps", "smallcaps"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["underline", "mark", "underline"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["a", "mark", "b", "b", "mark"], []], [{"t": "Str", "c": "x"}]]}]}, {"t": "Para", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Link", "c": [["", [], []], [{"t": "Span", "c": [["", ["mark", "mark"], []], [{"t": "Str", "c": "x"}]]}], ["v", ""]]}], ["u", ""]]}]}]}"###;
    let expected = "<p><mark><mark>x</mark></mark><kbd><kbd>x</kbd></kbd><span\nclass=\"smallcaps\"><span\nclass=\"smallcaps\">x</span></span><u><mark><u>x</u></mark></u><mark\nclass=\"b\"><mark>x</mark></mark></p>\n<p><a href=\"u\"><span><mark><mark>x</mark></mark></span></a></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_02_repeated_special_classes_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", ["mark", "mark"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["underline", "kbd", "underline"], []], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><mark><mark>x</mark></mark><u><kbd><u>x</u></kbd></u></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r3_07_csl_style_order() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", ["csl-no-emph", "csl-no-strong", "csl-no-smallcaps"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["csl-no-emph", "csl-no-smallcaps", "csl-no-strong"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["csl-no-strong", "csl-no-emph", "csl-no-smallcaps"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["csl-no-strong", "csl-no-smallcaps", "csl-no-emph"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["csl-no-smallcaps", "csl-no-emph", "csl-no-strong"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["csl-no-smallcaps", "csl-no-strong", "csl-no-emph"], []], [{"t": "Str", "c": "x"}]]}]}, {"t": "Para", "c": [{"t": "Span", "c": [["", ["csl-no-smallcaps", "csl-no-emph", "csl-no-emph"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["csl-no-strong", "mark"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["c", "csl-no-strong"], [["style", "color:red"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><span\nstyle=\"font-style:normal;font-weight:normal;font-variant:normal;\">x</span><span\nstyle=\"font-style:normal;font-weight:normal;font-variant:normal;\">x</span><span\nstyle=\"font-style:normal;font-weight:normal;font-variant:normal;\">x</span><span\nstyle=\"font-style:normal;font-weight:normal;font-variant:normal;\">x</span><span\nstyle=\"font-style:normal;font-weight:normal;font-variant:normal;\">x</span><span\nstyle=\"font-style:normal;font-weight:normal;font-variant:normal;\">x</span></p>\n<p><span style=\"font-style:normal;font-variant:normal;\">x</span><mark\nstyle=\"font-weight:normal;\">x</mark><span class=\"c\"\nstyle=\"font-weight:normal;\">x</span></p>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute style=\"color:red\".\n"];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_07_csl_block_classes_are_divs() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", ["csl-block"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["csl-left-margin"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["csl-right-inline"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["csl-indent"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["csl-entry"], []], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><div class=\"csl-block\">x</div><div\nclass=\"csl-left-margin\">x</div><div class=\"csl-right-inline\">x</div><div\nclass=\"csl-indent\">x</div><span class=\"csl-entry\">x</span></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_03_heading_removes_repeated_classes() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["a", ["c", "c", "d", "c"], []], [{"t": "Str", "c": "x"}]]}, {"t": "BlockQuote", "c": [{"t": "Header", "c": [2, ["b", ["c", "c"], []], [{"t": "Str", "c": "x"}]]}]}, {"t": "Div", "c": [["", ["e"], []], [{"t": "Para", "c": [{"t": "Str", "c": "p"}]}, {"t": "Header", "c": [2, ["", ["c", "c"], []], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Figure", "c": [["", [], []], [null, []], [{"t": "Header", "c": [3, ["", ["c", "c"], []], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [4, ["", ["c", "c"], []], [{"t": "Str", "c": "x"}]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<h1 class=\"c d\" id=\"a\">x</h1>\n<blockquote>\n<h2 id=\"b\" class=\"c\">x</h2>\n</blockquote>\n<div class=\"e\">\n<p>p</p>\n<h2 class=\"c\">x</h2>\n</div>\n<figure>\n<h3 class=\"c\">x</h3>\n</figure>\n<table>\n<tbody>\n<tr>\n<td><h4 class=\"c\">x</h4></td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_03_heading_removes_repeated_classes_in_sections() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    options.number_sections = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["a", ["c", "c", "unnumbered", "unnumbered"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Div", "c": [["d", ["s"], []], [{"t": "Header", "c": [2, ["", ["c", "c"], []], [{"t": "Str", "c": "x"}]]}]]}]}"###;
    let expected = "<section id=\"a\" class=\"level1 c unnumbered\">\n<h1 class=\"c unnumbered\">x</h1>\n<section id=\"d\" class=\"level2 c s\" data-number=\"0.1\">\n<h2 class=\"c\" data-number=\"0.1\"><span\nclass=\"header-section-number\">0.1</span> x</h2>\n</section>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_03_heading_removes_repeated_classes_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["a", ["c", "c"], []], [{"t": "Str", "c": "x"}]]}]}"###;
    let expected = "<h1 class=\"c\" id=\"a\">x</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r3_01_cell_alignment_merges_the_style() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignRight"}, {"t": "ColWidthDefault"}]], [["", [], []], [[["", [], []], [[["", [], [["k", "v"], ["style", "color: red"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "color:red;"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", ""]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "  "]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "text-align: left;"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "margin:0;text-align:left;color:red; text-align: right"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "a;b"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "color: red; bad"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "color:red;;"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "a:b:c"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "  :v"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "x: ;y: 2"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "x:1;  ;y:2"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "x:1\n;\ny:2"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "font-family: \"A B\"; x: url(a;b)"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]]]]]], [[["", [], []], 0, [], [[["", [], []], [[["", [], [["k", "v"], ["style", "color: red"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "color:red;"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", ""]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "  "]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "text-align: left;"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "margin:0;text-align:left;color:red; text-align: right"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "a;b"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "color: red; bad"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "color:red;;"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "a:b:c"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "  :v"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "x: ;y: 2"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "x:1;  ;y:2"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "x:1\n;\ny:2"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "font-family: \"A B\"; x: url(a;b)"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]]]]]]], [["", [], []], [[["", [], []], [[["", [], [["k", "v"], ["style", "color: red"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "color:red;"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", ""]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "  "]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "text-align: left;"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "margin:0;text-align:left;color:red; text-align: right"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "a;b"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "color: red; bad"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "color:red;;"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "a:b:c"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "  :v"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "x: ;y: 2"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "x:1;  ;y:2"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "x:1\n;\ny:2"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["k", "v"], ["style", "font-family: \"A B\"; x: url(a;b)"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]]]]]]]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignRight"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], [["style", "color: red"]]], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]], [["", [], [["style", "color: red"]]], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "B"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<thead>\n<tr>\n<th data-k=\"v\" style=\"text-align: center; color: red;\">A</th>\n<th data-k=\"v\" style=\"text-align: center; color: red;\">A</th>\n<th data-k=\"v\" style=\"text-align: center;\">A</th>\n<th data-k=\"v\" style=\"text-align: center;\">A</th>\n<th data-k=\"v\" style=\"text-align: center;\">A</th>\n<th data-k=\"v\"\nstyle=\"margin: 0; text-align: center; color: red; text-align: right;\">A</th>\n<th data-k=\"v\" style=\"text-align: center;\">A</th>\n<th data-k=\"v\" style=\"text-align: center;\">A</th>\n<th data-k=\"v\" style=\"text-align: center;\">A</th>\n<th data-k=\"v\" style=\"text-align: center; a: b;\">A</th>\n<th data-k=\"v\" style=\"text-align: center; : v;\">A</th>\n<th data-k=\"v\" style=\"text-align: center; x: ; y: 2;\">A</th>\n<th data-k=\"v\" style=\"text-align: center; x: 1; ;y: 2;\">A</th>\n<th data-k=\"v\" style=\"text-align: center; x: 1; y: 2;\">A</th>\n<th data-k=\"v\" style=\"text-align: center;\">A</th>\n<th style=\"text-align: right;\"></th>\n</tr>\n</thead>\n<tbody>\n<tr>\n<td data-k=\"v\" style=\"text-align: center; color: red;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; color: red;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\"\nstyle=\"margin: 0; text-align: center; color: red; text-align: right;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; a: b;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; : v;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; x: ; y: 2;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; x: 1; ;y: 2;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; x: 1; y: 2;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td style=\"text-align: right;\"></td>\n</tr>\n</tbody><tfoot>\n<tr>\n<td data-k=\"v\" style=\"text-align: center; color: red;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; color: red;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\"\nstyle=\"margin: 0; text-align: center; color: red; text-align: right;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; a: b;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; : v;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; x: ; y: 2;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; x: 1; ;y: 2;\">A</td>\n<td data-k=\"v\" style=\"text-align: center; x: 1; y: 2;\">A</td>\n<td data-k=\"v\" style=\"text-align: center;\">A</td>\n<td style=\"text-align: right;\"></td>\n</tr>\n</tfoot>\n\n</table>\n<table>\n<tbody>\n<tr>\n<td style=\"text-align: right; color: red;\">A</td>\n<td style=\"color: red\">B</td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_01_cell_alignment_keeps_the_style_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignRight"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], [["style", "color:red"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<tbody>\n<tr>\n<td align=\"center\" style=\"color:red\">A</td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r3_o01_div_section() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], []], [{"t": "Header", "c": [1, ["", [], [["role", "r"], ["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"d\" class=\"c\" role=\"r\" data-k=\"v\">\n<h1 data-k=\"v\">x</h1>\n<p>p</p>\n</section>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_o01_div_section_sections() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], []], [{"t": "Header", "c": [1, ["", [], [["role", "r"], ["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"d\" class=\"level1 c\" role=\"r\" data-k=\"v\">\n<h1 data-k=\"v\">x</h1>\n<p>p</p>\n</section>\n<section id=\"z\" class=\"level1\">\n<h1>z</h1>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_o01_div_section_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], []], [{"t": "Header", "c": [1, ["", [], [["role", "r"], ["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<div id=\"d\" class=\"c\" role=\"r\" k=\"v\">\n<h1>x</h1>\n<p>p</p>\n</div>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r3_o01_div_section_block() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], []], [{"t": "Header", "c": [1, ["", [], [["role", "r"], ["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"d\" class=\"c\" role=\"r\" data-k=\"v\">\n<h1 data-k=\"v\">x</h1>\n<p>p</p>\n</section>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_o01_div_section_section() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    options.identifier_prefix = "p-".into();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], []], [{"t": "Header", "c": [1, ["", [], [["role", "r"], ["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"p-d\" class=\"c\" role=\"r\" data-k=\"v\">\n<h1 data-k=\"v\">x</h1>\n<p>p</p>\n</section>\n<h1 id=\"p-z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_o02_div_section() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], []], [{"t": "Header", "c": [1, ["h", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "m"}]}]}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"d\" class=\"c\">\n<h1 id=\"h\">x<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<p>p<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></p>\n</section>\n<h1 id=\"z\">z</h1>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n<li id=\"fn2\"><p>m<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_o02_div_section_sections() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], []], [{"t": "Header", "c": [1, ["h", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "m"}]}]}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"d\" class=\"level1 c\">\n<h1 id=\"h\">x<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<p>p<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></p>\n</section>\n<section id=\"z\" class=\"level1\">\n<h1>z</h1>\n</section>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n<li id=\"fn2\"><p>m<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_o02_div_section_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], []], [{"t": "Header", "c": [1, ["h", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "m"}]}]}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<div id=\"d\" class=\"c\">\n<h1 id=\"h\">x<a href=\"#fn1\" class=\"footnote-ref\"\nid=\"fnref1\"><sup>1</sup></a></h1>\n<p>p<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"><sup>2</sup></a></p>\n</div>\n<h1 id=\"z\">z</h1>\n<div class=\"footnotes footnotes-end-of-document\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\">↩\u{fe0e}</a></p></li>\n<li id=\"fn2\"><p>m<a href=\"#fnref2\" class=\"footnote-back\">↩\u{fe0e}</a></p></li>\n</ol>\n</div>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r3_o02_div_section_block() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], []], [{"t": "Header", "c": [1, ["h", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "m"}]}]}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"d\" class=\"c\">\n<h1 id=\"h\">x<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol>\n<li id=\"fn1\"><p>n<a href=\"#fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n<p>p<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></p>\n<aside id=\"footnotes-2\" class=\"footnotes footnotes-end-of-block\"\nrole=\"doc-footnote\">\n<ol start=\"2\">\n<li id=\"fn2\"><p>m<a href=\"#fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n</section>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_o02_div_section_section() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    options.identifier_prefix = "p-".into();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], []], [{"t": "Header", "c": [1, ["h", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "m"}]}]}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"p-d\" class=\"c\">\n<h1 id=\"p-h\">x<a href=\"#p-fn1\" class=\"footnote-ref\" id=\"p-fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></h1>\n<p>p<a href=\"#p-fn2\" class=\"footnote-ref\" id=\"p-fnref2\"\nrole=\"doc-noteref\"><sup>2</sup></a></p>\n<aside id=\"p-footnotes\" class=\"footnotes footnotes-end-of-section\"\nrole=\"doc-footnote\">\n<hr />\n<ol>\n<li id=\"p-fn1\"><p>n<a href=\"#p-fnref1\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n<li id=\"p-fn2\"><p>m<a href=\"#p-fnref2\" class=\"footnote-back\"\nrole=\"doc-backlink\">↩\u{fe0e}</a></p></li>\n</ol>\n</aside>\n</section>\n<h1 id=\"p-z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_o03_div_section() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], [["k", "v"]]], [{"t": "Header", "c": [1, ["", ["c"], [["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<h1 class=\"c\" data-k=\"v\" id=\"d\">x</h1>\n<p>p</p>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_o03_div_section_sections() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], [["k", "v"]]], [{"t": "Header", "c": [1, ["", ["c"], [["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"d\" class=\"level1 c\" data-k=\"v\">\n<h1 class=\"c\" data-k=\"v\">x</h1>\n<p>p</p>\n</section>\n<section id=\"z\" class=\"level1\">\n<h1>z</h1>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_o03_div_section_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], [["k", "v"]]], [{"t": "Header", "c": [1, ["", ["c"], [["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<h1 class=\"c\" id=\"d\">x</h1>\n<p>p</p>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r3_o03_div_section_block() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], [["k", "v"]]], [{"t": "Header", "c": [1, ["", ["c"], [["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<h1 class=\"c\" data-k=\"v\" id=\"d\">x</h1>\n<p>p</p>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_o03_div_section_section() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    options.identifier_prefix = "p-".into();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["c"], [["k", "v"]]], [{"t": "Header", "c": [1, ["", ["c"], [["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected =
        "<h1 class=\"c\" data-k=\"v\" id=\"p-d\">x</h1>\n<p>p</p>\n<h1 id=\"p-z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_i15_div_section() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["c"], [["k", "a"], ["k", "b"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected =
        "<section class=\"c\" data-k=\"b\">\n<h1>x</h1>\n</section>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_i15_div_section_sections() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["c"], [["k", "a"], ["k", "b"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section class=\"level1 c\" data-k=\"b\">\n<h1>x</h1>\n</section>\n<section id=\"z\" class=\"level1\">\n<h1>z</h1>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_i15_div_section_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["c"], [["k", "a"], ["k", "b"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<div class=\"c\" k=\"b\">\n<h1>x</h1>\n</div>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r3_i15_div_section_block() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["c"], [["k", "a"], ["k", "b"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected =
        "<section class=\"c\" data-k=\"b\">\n<h1>x</h1>\n</section>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_i15_div_section_section() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    options.identifier_prefix = "p-".into();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["c"], [["k", "a"], ["k", "b"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected =
        "<section class=\"c\" data-k=\"b\">\n<h1>x</h1>\n</section>\n<h1 id=\"p-z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_i17_div_section() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["i", [], [["role", "r"]]], [{"t": "Header", "c": [1, ["i", [], [["role", "r"]]], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"i\" role=\"r\">\n<h1>x</h1>\n</section>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_i17_div_section_sections() {
    let mut options = WriterOptions::default();
    options.section_divs = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["i", [], [["role", "r"]]], [{"t": "Header", "c": [1, ["i", [], [["role", "r"]]], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"i\" class=\"level1\" role=\"r\">\n<h1>x</h1>\n</section>\n<section id=\"z\" class=\"level1\">\n<h1>z</h1>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_i17_div_section_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["i", [], [["role", "r"]]], [{"t": "Header", "c": [1, ["i", [], [["role", "r"]]], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<div id=\"i\" role=\"r\">\n<h1>x</h1>\n</div>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}

#[test]
fn r3_i17_div_section_block() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfBlock;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["i", [], [["role", "r"]]], [{"t": "Header", "c": [1, ["i", [], [["role", "r"]]], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected = "<section id=\"i\" role=\"r\">\n<h1>x</h1>\n</section>\n<h1 id=\"z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn r3_i17_div_section_section() {
    let mut options = WriterOptions::default();
    options.reference_location = ReferenceLocation::EndOfSection;
    options.identifier_prefix = "p-".into();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["i", [], [["role", "r"]]], [{"t": "Header", "c": [1, ["i", [], [["role", "r"]]], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Header", "c": [1, ["z", [], []], [{"t": "Str", "c": "z"}]]}]}"###;
    let expected =
        "<section id=\"p-i\" role=\"r\">\n<h1>x</h1>\n</section>\n<h1 id=\"p-z\">z</h1>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_15_repeated_div_key_and_heading_key() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["i", [], [["k", "a"], ["k", "b"]]], [{"t": "Header", "c": [1, ["h", [], [["k", "c"]]], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Div", "c": [["", ["c"], [["k", "a"], ["k", "b"]]], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}]]}]]}]}"###;
    let expected = "<section id=\"i\" data-k=\"c\">\n<h1 id=\"h\" data-k=\"c\">x</h1>\n</section>\n<section class=\"c\" data-k=\"b\">\n<h1>x</h1>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn i_html_17_same_identifier_and_role() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["i", ["c"], [["role", "r"]]], [{"t": "Header", "c": [3, ["i", [], [["role", "r"]]], [{"t": "Str", "c": "x"}]]}]]}]}"###;
    let expected = "<section id=\"i\" class=\"c\" role=\"r\">\n<h3>x</h3>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh16_cell_alignment_before_pairs() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["c", [], [["foo", "v"]]], {"t": "AlignLeft"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "A"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<tbody>\n<tr>\n<td id=\"c\" style=\"text-align: left;\" data-foo=\"v\">A</td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh17_table_with_only_a_caption() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]], [], [["", [], []], []], [], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<caption>c</caption>\n\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh17_figure_with_only_a_caption() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]], []]}]}"###;
    let expected = "<figure>\n\n<figcaption>c</figcaption>\n</figure>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh12_kbd_and_nesting_of_special_classes() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", ["kbd"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["mark", "underline"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", ["underline", "mark"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["i", ["c", "underline", "d", "smallcaps"], [["k", "v"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><kbd>x</kbd><mark><u>x</u></mark><u><mark>x</mark></u><u id=\"i\"\nclass=\"d\" data-k=\"v\"><span class=\"smallcaps\">x</span></u></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f03_special_classes_keep_the_attributes() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["i", ["mark"], [["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["i", ["smallcaps", "c"], [["k", "v"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["i", ["kbd", "c"], [["k", "v"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><mark id=\"i\" data-k=\"v\">x</mark><span class=\"smallcaps\" id=\"i\"\nclass=\"c\" data-k=\"v\">x</span><kbd id=\"i\" class=\"c\"\ndata-k=\"v\">x</kbd></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f03_csl_classes_become_styles() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["i", ["c", "csl-no-emph", "csl-no-strong", "csl-no-smallcaps"], [["style", "color:red"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = "<p><span id=\"i\" class=\"c\"\nstyle=\"font-style:normal;font-weight:normal;font-variant:normal;\">x</span></p>\n";
    let warnings: &[&str] = &["[WARNING] Ignoring duplicate attribute style=\"color:red\".\n"];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f04_link_inside_a_link_is_a_span() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Link", "c": [["li", ["c"], [["k", "v"]]], [{"t": "Space"}, {"t": "Str", "c": "in"}], ["u2", "t2"]]}, {"t": "Emph", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "x"}], ["u3", ""]]}]}], ["u", ""]]}]}]}"###;
    let expected = "<p><a href=\"u\"><span id=\"li\" class=\"c\" data-k=\"v\">\nin</span><em><span>x</span></em></a></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f05_alt_of_a_description_without_text() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], []], [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}], ["i.png", ""]]}, {"t": "Image", "c": [["", [], []], [{"t": "Emph", "c": []}], ["i.png", ""]]}, {"t": "Image", "c": [["", [], []], [{"t": "LineBreak"}], ["i.png", ""]]}, {"t": "Image", "c": [["", [], []], [], ["i.png", ""]]}]}]}"###;
    let expected = "<p><img src=\"i.png\" alt=\"\" /><img src=\"i.png\" alt=\"\" /><img src=\"i.png\"\nalt=\" \" /><img src=\"i.png\" /></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh13_image_dimensions() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], [["width", ".5em"]]], [{"t": "Str", "c": "a"}], ["x", ""]]}, {"t": "Image", "c": [["", [], [["width", "1000000000000000000000"]]], [{"t": "Str", "c": "a"}], ["x", ""]]}, {"t": "Image", "c": [["", [], [["width", "1.00000000001cm"]]], [{"t": "Str", "c": "a"}], ["x", ""]]}, {"t": "Image", "c": [["", [], [["width", "1pt"]]], [{"t": "Str", "c": "a"}], ["x", ""]]}, {"t": "Image", "c": [["", [], [["width", "3pc"]]], [{"t": "Str", "c": "a"}], ["x", ""]]}, {"t": "Image", "c": [["", [], [["width", "0.05%"]]], [{"t": "Str", "c": "a"}], ["x", ""]]}, {"t": "Image", "c": [["", [], [["width", "5.in"]]], [{"t": "Str", "c": "a"}], ["x", ""]]}, {"t": "Image", "c": [["", [], [["width", "10.7"]]], [{"t": "Str", "c": "a"}], ["x", ""]]}, {"t": "Image", "c": [["", [], [["width", "1.123456789in"]]], [{"t": "Str", "c": "a"}], ["x", ""]]}, {"t": "Image", "c": [["", [], [["width", "12345678%"]]], [{"t": "Str", "c": "a"}], ["x", ""]]}]}]}"###;
    let expected = "<p><img src=\"x\" alt=\"a\" /><img src=\"x\" width=\"1000000000000000000000\"\nalt=\"a\" /><img src=\"x\" style=\"width:1cm\" alt=\"a\" /><img src=\"x\"\nstyle=\"width:1pt\" alt=\"a\" /><img src=\"x\" style=\"width:3pc\"\nalt=\"a\" /><img src=\"x\" style=\"width:5.0e-2%\" alt=\"a\" /><img src=\"x\"\nalt=\"a\" /><img src=\"x\" width=\"10\" alt=\"a\" /><img src=\"x\"\nstyle=\"width:1.12346in\" alt=\"a\" /><img src=\"x\"\nstyle=\"width:1.2345678e7%\" alt=\"a\" /></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f06_image_style_is_merged() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], [["width", "50%"], ["style", "color:red"], ["k", "v"], ["height", "20"]]], [{"t": "Str", "c": "a"}], ["i", "t"]]}]}]}"###;
    let expected = "<p><img src=\"i\" title=\"t\" style=\"color:red;width:50.0%\" data-k=\"v\"\nheight=\"20\" alt=\"a\" /></p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh14_combining_marks_have_no_width() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}, {"t": "Space"}, {"t": "Str", "c": "\u1ab0\u1ab0\u1ab0\u1ab0\u1ab0"}, {"t": "Space"}, {"t": "Str", "c": "end"}]}]}"###;
    let expected = "<p>aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \u{1ab0}\u{1ab0}\u{1ab0}\u{1ab0}\u{1ab0}\nend</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn rh15_paragraph_with_only_dropped_raw_content() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "RawInline", "c": ["latex", "x"]}]}, {"t": "Para", "c": [{"t": "Str", "c": "y"}]}]}"###;
    let expected = "<p>y</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f08_raw_block_with_a_final_newline() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "RawBlock", "c": ["html", "x\n"]}, {"t": "Para", "c": [{"t": "Str", "c": "b"}]}]}"###;
    let expected = "x\n\n<p>b</p>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f08_plain_space_and_line_break_in_items() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Plain", "c": [{"t": "Space"}]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}]}, {"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}]}, {"t": "OrderedList", "c": [[1, {"t": "DefaultStyle"}, {"t": "DefaultDelim"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]]}]]}]}"###;
    let expected = "\n<p>a</p>\n<ul>\n<li>a<br />\n\n<ol>\n<li>b</li>\n</ol></li>\n</ul>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f09_div_with_the_section_class() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d", ["section"], []], [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "z"}]]}]]}, {"t": "Div", "c": [["e", ["unnumbered"], []], [{"t": "Header", "c": [1, ["h", ["unnumbered"], []], [{"t": "Str", "c": "z"}]]}]]}]}"###;
    let expected = "<h2 id=\"d\">z</h2>\n<section id=\"e\" class=\"unnumbered\">\n<h1 id=\"h\" class=\"unnumbered\">z</h1>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f13_level_in_a_note_in_emphasis() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Para", "c": [{"t": "Emph", "c": [{"t": "Note", "c": [{"t": "Header", "c": [0, ["", [], []], [{"t": "Str", "c": "n"}]]}]}]}]}]}"###;
    let expected = "<h1 data-number=\"0.1\"><span class=\"header-section-number\">0.1</span>\na</h1>\n<p><em><a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\"\nrole=\"doc-noteref\"><sup>1</sup></a></em></p>\n<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\"\nrole=\"doc-endnotes\">\n<hr />\n<ol>\n<li id=\"fn1\"><p>n</p>\n<a href=\"#fnref1\" class=\"footnote-back\" role=\"doc-backlink\">↩\u{fe0e}</a></li>\n</ol>\n</section>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f13_level_in_a_table_cell() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [0, ["", [], []], [{"t": "Str", "c": "n"}]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<h1 data-number=\"0.1\"><span class=\"header-section-number\">0.1</span>\na</h1>\n<table>\n<tbody>\n<tr>\n<td><p>n</p></td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f13_level_in_a_figure_and_lists() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Figure", "c": [["", [], []], [null, []], [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "f"}]]}]]}, {"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "Header", "c": [0, ["", [], []], [{"t": "Str", "c": "n"}]]}]]]]}]}"###;
    let expected = "<h1 data-number=\"0.1\"><span class=\"header-section-number\">0.1</span>\na</h1>\n<figure>\n<h2>f</h2>\n</figure>\n<dl>\n<dt>t</dt>\n<dd>\n<p>n</p>\n</dd>\n</dl>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f13_level_in_a_list() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "BulletList", "c": [[{"t": "Header", "c": [0, ["", [], []], [{"t": "Str", "c": "n"}]]}]]}]}"###;
    let expected = "<h1 data-number=\"0.1\"><span class=\"header-section-number\">0.1</span>\na</h1>\n<ul>\n<li><p>n</p></li>\n</ul>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn f13_numbers_count_from_the_smallest_level() {
    let mut options = WriterOptions::default();
    options.number_sections = true;
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "a"}]]}, {"t": "Header", "c": [0, ["", [], []], [{"t": "Str", "c": "b"}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "c"}]]}, {"t": "BlockQuote", "c": [{"t": "Header", "c": [-1, ["", [], []], [{"t": "Str", "c": "q"}]]}]}]}"###;
    let expected = "<h1 data-number=\"0.0.1\"><span class=\"header-section-number\">0.0.1</span>\na</h1>\n<p data-number=\"0.1\"><span class=\"header-section-number\">0.1</span>\nb</p>\n<h1 data-number=\"0.1.1\"><span class=\"header-section-number\">0.1.1</span>\nc</h1>\n<blockquote>\n<p>q</p>\n</blockquote>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn code_text_takes_no_width_after_a_cell_tag() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx", [], [["role", "v"]]], {"t": "AlignDefault"}, 1, 1, [{"t": "CodeBlock", "c": [["", [], []], "ab"]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<tbody>\n<tr>\n<td id=\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\" role=\"v\"><pre><code>ab</code></pre></td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn code_text_takes_no_width_after_a_cell_tag_on_many_lines() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx", [], [["role", "v"]]], {"t": "AlignDefault"}, 1, 1, [{"t": "CodeBlock", "c": [["", [], []], "ab\ncd"]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<tbody>\n<tr>\n<td id=\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\"\nrole=\"v\"><pre><code>ab\ncd</code></pre></td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html5, expected, warnings);
}

#[test]
fn code_text_takes_no_width_before_a_second_block_html4() {
    let options = WriterOptions::default();
    let doc = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["id_1a", ["smallcaps", "q1"], [["role", "v"]]], {"t": "AlignCenter"}, 1, 1, [{"t": "CodeBlock", "c": [["", [], []], "a < b\n\n c"]}, {"t": "CodeBlock", "c": [["", [], []], "x"]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = "<table>\n<tbody>\n<tr>\n<td id=\"id_1a\" class=\"smallcaps q1\" align=\"center\" role=\"v\"><pre><code>a &lt; b\n\n c</code></pre>\n<pre><code>x</code></pre></td>\n</tr>\n</tbody>\n</table>\n";
    let warnings: &[&str] = &[];
    check(doc, &options, Version::Html4, expected, warnings);
}
