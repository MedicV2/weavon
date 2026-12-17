//! Inputs with the blocks and the messages of the Pandoc oracle for the rows of
//! `docs/ISSUES.md` that each test names. `tools/differential.py expect FILE`
//! prints the rows of a case file from the oracle.

use weavon_ast::json;
use weavon_core::{Context, FormatSpec, ReaderOptions, Sources};

type Case<'a> = (&'a str, &'a str, &'a str, &'a [&'a str]);

fn assert_cases(cases: &[Case]) {
    let mut failures = Vec::new();
    for &(format, input, blocks, messages) in cases {
        let mut options = ReaderOptions::default();
        options.extensions = FormatSpec::parse(format)
            .extensions()
            .unwrap_or_else(|error| unreachable!("{format}: {error}"));
        let mut context = Context::pure();
        let actual = match crate::read(&Sources::from_text(input), &options, &mut context) {
            Ok(doc) => json::value_to_json(&doc.blocks),
            Err(error) => format!("ERROR: {error}").trim_end().to_owned(),
        };
        let logs: Vec<String> = context
            .log()
            .iter()
            .map(|message| format!("{} {}", message.level().label(), message.text()))
            .collect();
        if actual != blocks || logs != messages {
            failures.push(format!(
                "{format} {input:?}\n  want {blocks} {messages:?}\n  got  {actual} {logs:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// I-HTMLR-03: a tag name starts with a letter of GHC `isAlpha` (Unicode
// categories L*), and a character reference name goes on with `isAlphaNum`
// (L* and N*). A letter number, a combining mark or a circled letter is text.
#[test]
fn a_tag_and_a_reference_name_use_the_letters_of_haskell() {
    assert_cases(&[
        (
            r#"html"#,
            r#"<p>a<Ⅰb>c</Ⅰb>d</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"a<Ⅰb>cd"}]}]"#,
            &[r#"INFO Skipped '<!--Ⅰb-->' at input line 1 column 10"#],
        ),
        (
            r#"html"#,
            r#"<p>a<ͅb>c</ͅb>d</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"a<ͅb>cd"}]}]"#,
            &[r#"INFO Skipped '<!--ͅb-->' at input line 1 column 10"#],
        ),
        (
            r#"html"#,
            r#"<p>a<ःb>c</ःb>d</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"a<ःb>cd"}]}]"#,
            &[r#"INFO Skipped '<!--ःb-->' at input line 1 column 10"#],
        ),
        (
            r#"html"#,
            r#"<p>a<Ⓐb>c</Ⓐb>d</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"a<Ⓐb>cd"}]}]"#,
            &[r#"INFO Skipped '<!--Ⓐb-->' at input line 1 column 10"#],
        ),
        (
            r#"html"#,
            r#"<p>a<🄰b>c</🄰b>d</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"a<🄰b>cd"}]}]"#,
            &[r#"INFO Skipped '<!--🄰b-->' at input line 1 column 10"#],
        ),
        (
            r#"html"#,
            r#"<p>&ampͅ; &ltͅb</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"&ͅ;"},{"t":"Space"},{"t":"Str","c":"<ͅb"}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<p>&ampⒶ; &ltⒶb</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"&Ⓐ;"},{"t":"Space"},{"t":"Str","c":"<Ⓐb"}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<p>a<?Ⅰ x?>b<!Ⅰ y>c</Ⅰ>d</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"a<?Ⅰ"},{"t":"Space"},{"t":"Str","c":"x?>bcd"}]}]"#,
            &[
                r#"INFO Skipped '<!--Ⅰ y-->' at input line 1 column 13"#,
                r#"INFO Skipped '<!--Ⅰ-->' at input line 1 column 20"#,
            ],
        ),
    ]);
}

// I-HTMLR-03 in the TeX and quotation rules: a TeX command name has the
// letters of GHC `isAlpha`; a number argument and a single close mark end
// before a character that is not GHC `isAlphaNum`.
#[test]
fn a_tex_name_and_a_quotation_mark_use_the_letters_of_haskell() {
    assert_cases(&[
        (
            r#"html+raw_tex"#,
            r#"<p>\refⅠ{x} \eqrefͅa{y} \ref1Ⓐ x</p>"#,
            r#"[{"t":"Para","c":[{"t":"RawInline","c":["tex","\\ref"]},{"t":"Str","c":"Ⅰ{x}"},{"t":"Space"},{"t":"RawInline","c":["tex","\\eqref"]},{"t":"Str","c":"ͅa{y}"},{"t":"Space"},{"t":"RawInline","c":["tex","\\ref1"]},{"t":"Str","c":"Ⓐ"},{"t":"Space"},{"t":"Str","c":"x"}]}]"#,
            &[],
        ),
        (
            r#"html+smart"#,
            r#"<p>'a'ͅ 'b' "c"Ⓐd</p>"#,
            r#"[{"t":"Para","c":[{"t":"Quoted","c":[{"t":"SingleQuote"},[{"t":"Str","c":"a"}]]},{"t":"Str","c":"ͅ"},{"t":"Space"},{"t":"Quoted","c":[{"t":"SingleQuote"},[{"t":"Str","c":"b"}]]},{"t":"Space"},{"t":"Quoted","c":[{"t":"DoubleQuote"},[{"t":"Str","c":"c"}]]},{"t":"Str","c":"Ⓐd"}]}]"#,
            &[],
        ),
    ]);
}

// I-HTMLR-28: a `\ref`, `\eqref` or `\refname` command takes spaces, an
// optional `*` and spaces before its arguments. The warnings of
// `pandoc lua` for `\refname` are not in the output of the program.
#[test]
fn a_reference_takes_a_star_after_spaces() {
    assert_cases(&[
        (
            r#"html+raw_tex"#,
            r#"<p>\ref *x</p>"#,
            r#"[{"t":"Para","c":[{"t":"RawInline","c":["tex","\\ref *"]},{"t":"Str","c":"x"}]}]"#,
            &[],
        ),
        (
            r#"html+raw_tex"#,
            r#"<p>\ref  *  {x} \eqref * [a]{y}</p>"#,
            r#"[{"t":"Para","c":[{"t":"RawInline","c":["tex","\\ref  *  {x}"]},{"t":"Space"},{"t":"RawInline","c":["tex","\\eqref * [a]{y}"]}]}]"#,
            &[],
        ),
        (
            r#"html+raw_tex"#,
            r#"<p>\ref ** {x}</p>"#,
            r#"[{"t":"Para","c":[{"t":"RawInline","c":["tex","\\ref *"]},{"t":"Str","c":"*"},{"t":"Space"},{"t":"Str","c":"{x}"}]}]"#,
            &[],
        ),
        (
            r#"html+raw_tex"#,
            r#"<p>\refname * x \refname*{x}</p>"#,
            r#"[{"t":"Para","c":[{"t":"RawInline","c":["tex","\\refname * "]},{"t":"Str","c":"x"},{"t":"Space"},{"t":"RawInline","c":["tex","\\refname*"]},{"t":"Str","c":"{x}"}]}]"#,
            &[],
        ),
    ]);
}

// I-HTMLR-04 and I-HTMLR-29: a quotation mark opens after `$` and after
// `\`, as after the other punctuation that `smart` reads, also without the
// math and TeX extensions.
#[test]
fn a_quotation_mark_opens_after_a_dollar_or_a_backslash() {
    assert_cases(&[
        (
            r#"html+smart"#,
            r#"<p>$"x" \'x' $"y</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"$"},{"t":"Quoted","c":[{"t":"DoubleQuote"},[{"t":"Str","c":"x"}]]},{"t":"Space"},{"t":"Str","c":"\\"},{"t":"Quoted","c":[{"t":"SingleQuote"},[{"t":"Str","c":"x"}]]},{"t":"Space"},{"t":"Str","c":"$“y"}]}]"#,
            &[],
        ),
        (
            r#"html+smart"#,
            r#"<p>'"x"$"'</p>"#,
            r#"[{"t":"Para","c":[{"t":"Quoted","c":[{"t":"SingleQuote"},[{"t":"Quoted","c":[{"t":"DoubleQuote"},[{"t":"Str","c":"x"}]]},{"t":"Str","c":"$“"}]]}]}]"#,
            &[],
        ),
        (
            r#"html+smart"#,
            r#"<p>'"'&quot;“ $'a"b'</p>"#,
            r#"[{"t":"Para","c":[{"t":"Quoted","c":[{"t":"SingleQuote"},[{"t":"Str","c":"“"}]]},{"t":"Str","c":"““"},{"t":"Space"},{"t":"Str","c":"$"},{"t":"Quoted","c":[{"t":"SingleQuote"},[{"t":"Str","c":"a”b"}]]}]}]"#,
            &[],
        ),
    ]);
}

// I-HTMLR-14: in a text that the math, TeX, smart or C1 rules read, a
// carriage return is a space. In other text and in an attribute it is a
// line break.
#[test]
fn a_carriage_return_is_a_space_in_a_special_text() {
    assert_cases(&[
        (
            r#"html+tex_math_dollars"#,
            r#"<p>$a&#13;b$ $c$&#13;d</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"$a"},{"t":"Space"},{"t":"Str","c":"b$"},{"t":"Space"},{"t":"Math","c":[{"t":"InlineMath"},"c"]},{"t":"Space"},{"t":"Str","c":"d"}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<p>&#128;&#13;x y&#13;&#13;z</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"€"},{"t":"Space"},{"t":"Str","c":"x"},{"t":"Space"},{"t":"Str","c":"y"},{"t":"Space"},{"t":"Str","c":"z"}]}]"#,
            &[],
        ),
        (
            r#"html+smart"#,
            r#"<p>'a'&#13;b a--&#13;c</p>"#,
            r#"[{"t":"Para","c":[{"t":"Quoted","c":[{"t":"SingleQuote"},[{"t":"Str","c":"a"}]]},{"t":"Space"},{"t":"Str","c":"b"},{"t":"Space"},{"t":"Str","c":"a–"},{"t":"Space"},{"t":"Str","c":"c"}]}]"#,
            &[],
        ),
        (
            r#"html+raw_tex"#,
            r#"<p>a\&#13;b</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"a\\"},{"t":"Space"},{"t":"Str","c":"b"}]}]"#,
            &[],
        ),
        (
            r#"html+smart"#,
            r#"<p>a&#13;b &#128;&#13;&#10;c</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"a"},{"t":"Space"},{"t":"Str","c":"b"},{"t":"Space"},{"t":"Str","c":"€"},{"t":"SoftBreak"},{"t":"Str","c":"c"}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<p><img src=x alt="&#128;&#13;b">a&#13;b</p>"#,
            concat!(
                r#"[{"t":"Para","c":[{"t":"Image","c":[["",[],[]],[{"t":"Str","c":""#,
                "\u{80}",
                r#""},{"t":"SoftBreak"},{"t":"Str","c":"b"}],["x",""]]},{"t":"Str","c":"a"},{"t":"SoftBreak"},{"t":"Str","c":"b"}]}]"#
            ),
            &[],
        ),
    ]);
}

// I-HTMLR-17 and I-HTMLR-18: a `q` that fails on a code element, a link or
// a `math` element without an end stops the program with the end of the
// input as the position, so the error text is empty.
#[test]
fn a_failed_quotation_reports_the_end_of_the_input() {
    assert_cases(&[
        (r#"html"#, r#"<q><samp>"#, r#"ERROR:"#, &[]),
        (
            r#"html"#,
            r#"<p>a <q>b <code alt="a"> a b"#,
            r#"ERROR:"#,
            &[],
        ),
        (r#"html"#, r#"<q><a>x"#, r#"ERROR:"#, &[]),
        (r#"html"#, r#"<q><math alt="a">a b</q>"#, r#"ERROR:"#, &[]),
        (
            r#"html"#,
            r#"<q><style>x</q>"#,
            r#"[{"t":"Plain","c":[{"t":"Quoted","c":[{"t":"DoubleQuote"},[]]}]},{"t":"Plain","c":[{"t":"Str","c":"x"}]}]"#,
            &[
                r#"INFO Skipped '<style>' at input line 1 column 4"#,
                r#"INFO Skipped '</q>' at input line 1 column 12"#,
            ],
        ),
    ]);
}

// I-HTMLR-06 and I-HTMLR-18: a failed `q` or `kbd` in a paragraph, a
// heading or a term fails that block. The reader skips the open tag and
// reads the text again as plain inlines, where an element such as `button`
// is not inline. So the error names that element.
#[test]
fn a_failed_quotation_in_a_paragraph_names_the_element_of_the_second_reading() {
    assert_cases(&[
        (
            r#"html"#,
            r#"<p>a <q>b <button alt="a">x"#,
            r#"ERROR: TagOpen "button" [("alt","a")]"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<h1><q><iframe>x</h1>"#,
            r#"ERROR: TagOpen "iframe" []"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<dl><dt><q><video>x</dt></dl>"#,
            r#"ERROR: TagOpen "video" []"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<p><kbd>a<object>b</p>"#,
            r#"ERROR: TagOpen "object" []"#,
            &[],
        ),
        (r#"html"#, r#"<p><q>x</p>"#, r#"ERROR: TagClose "p""#, &[]),
        (
            r#"html"#,
            r#"<p>a<q>x<noscript>y</q></p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"a"},{"t":"Quoted","c":[{"t":"DoubleQuote"},[{"t":"Str","c":"xy"}]]}]}]"#,
            &[r#"INFO Skipped '<noscript>' at input line 1 column 9"#],
        ),
    ]);
}

// I-HTMLR-20 and I-HTMLR-26: a cell without its close tag ends only at
// `</table>` or at the next cell or row. It reads a stray close tag of a
// row or a section as a skipped tag, so a later row stays in the same
// section.
#[test]
fn a_cell_without_a_close_tag_skips_a_stray_close_tag() {
    assert_cases(&[
        (
            r#"html"#,
            r#"<table><tr><th colspan=3>a<td colspan=-2>b</tr></table>"#,
            r#"[{"t":"Table","c":[["",[],[]],[null,[]],[[{"t":"AlignDefault"},{"t":"ColWidthDefault"}]],[["",[],[]],[]],[[["",[],[]],1,[],[[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"a"}]}]]]]]]],[["",[],[]],[]]]}]"#,
            &[r#"INFO Skipped '</tr>' at input line 1 column 43"#],
        ),
        (
            r#"html"#,
            r#"<table><thead><tr><th rowspan=3>h<th>i</tr></thead><tbody><tr><th>a<td>b</tr><tr><td>c<td>d</tr></tbody></table>"#,
            r#"[{"t":"Table","c":[["",[],[]],[null,[]],[[{"t":"AlignDefault"},{"t":"ColWidthDefault"}],[{"t":"AlignDefault"},{"t":"ColWidthDefault"}]],[["",[],[]],[[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},3,1,[{"t":"Plain","c":[{"t":"Str","c":"h"}]}]],[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"i"}]}]]]],[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"a"}]}]]]],[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"c"}]}]]]]]],[],[["",[],[]],[]]]}]"#,
            &[
                r#"INFO Skipped '</tr>' at input line 1 column 39"#,
                r#"INFO Skipped '</thead>' at input line 1 column 44"#,
                r#"INFO Skipped '<tbody>' at input line 1 column 52"#,
                r#"INFO Skipped '</tr>' at input line 1 column 73"#,
                r#"INFO Skipped '</tr>' at input line 1 column 92"#,
                r#"INFO Skipped '</tbody>' at input line 1 column 97"#,
            ],
        ),
        (
            r#"html"#,
            r#"<table><tbody><tr><th rowspan=2>h<td>i</tr></tbody><tbody><tr><td>b<td>c</tr></tbody></table>"#,
            r#"[{"t":"Table","c":[["",[],[]],[null,[]],[[{"t":"AlignDefault"},{"t":"ColWidthDefault"}],[{"t":"AlignDefault"},{"t":"ColWidthDefault"}]],[["",[],[]],[]],[[["",[],[]],1,[],[[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},2,1,[{"t":"Plain","c":[{"t":"Str","c":"h"}]}]],[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"i"}]}]]]],[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"b"}]}]]]]]]],[["",[],[]],[]]]}]"#,
            &[
                r#"INFO Skipped '</tr>' at input line 1 column 39"#,
                r#"INFO Skipped '</tbody>' at input line 1 column 44"#,
                r#"INFO Skipped '<tbody>' at input line 1 column 52"#,
                r#"INFO Skipped '</tr>' at input line 1 column 73"#,
                r#"INFO Skipped '</tbody>' at input line 1 column 78"#,
            ],
        ),
        (
            r#"html"#,
            r#"<table><tr><td>a</tr>b</table>"#,
            r#"[{"t":"Table","c":[["",[],[]],[null,[]],[[{"t":"AlignDefault"},{"t":"ColWidth","c":1.0}]],[["",[],[]],[]],[[["",[],[]],0,[],[[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"a"}]},{"t":"Plain","c":[{"t":"Str","c":"b"}]}]]]]]]],[["",[],[]],[]]]}]"#,
            &[r#"INFO Skipped '</tr>' at input line 1 column 17"#],
        ),
        (
            r#"html+raw_html"#,
            r#"<table><tr><td>a</tr><tr><td>b</tbody></table>"#,
            r#"[{"t":"Table","c":[["",[],[]],[null,[]],[[{"t":"AlignDefault"},{"t":"ColWidth","c":1.0}]],[["",[],[]],[]],[[["",[],[]],0,[],[[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"a"}]},{"t":"RawBlock","c":["html","</tr>"]}]]]],[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"b"}]},{"t":"RawBlock","c":["html","</tbody>"]}]]]]]]],[["",[],[]],[]]]}]"#,
            &[],
        ),
    ]);
}

// I-HTMLR-07: an inline `svg` with the class `fa-fw`, `fa-w-14` or `fa-w-16`
// of Font Awesome has the width `1em`. A `span` that is the HTML copy of
// KaTeX math (the only class `katex-html`) or a MathJax preview or HTML
// output (`MathJax_Preview`, `MathJax_CHTML`, `mjx-chtml`) is dropped. A
// `span` with the class `MJX_Assistive_MathML` gives only its content.
#[test]
fn a_math_or_icon_helper_of_katex_mathjax_or_font_awesome_is_read_as_pandoc_reads_it() {
    assert_cases(&[
        (
            r#"html"#,
            r#"<p><svg class="fa-fw" id="i"><path d="M0"/></svg> <svg class="svg-inline--fa fa-w-16"></svg> <svg class="fa-w-14" width="2"></svg> <svg class="fa-w-15"></svg></p>"#,
            r#"[{"t":"Para","c":[{"t":"Image","c":[["i",["fa-fw"],[["width","1em"]]],[],["data:image/svg+xml;base64,PHN2ZyBjbGFzcz0iZmEtZnciIGlkPSJpIj48cGF0aCBkPSJNMCIgLz48L3N2Zz4=",""]]},{"t":"Space"},{"t":"Image","c":[["",["svg-inline--fa","fa-w-16"],[["width","1em"]]],[],["data:image/svg+xml;base64,PHN2ZyBjbGFzcz0ic3ZnLWlubGluZS0tZmEgZmEtdy0xNiI+PC9zdmc+",""]]},{"t":"Space"},{"t":"Image","c":[["",["fa-w-14"],[["width","1em"]]],[],["data:image/svg+xml;base64,PHN2ZyBjbGFzcz0iZmEtdy0xNCIgd2lkdGg9IjIiPjwvc3ZnPg==",""]]},{"t":"Space"},{"t":"Image","c":[["",["fa-w-15"],[]],[],["data:image/svg+xml;base64,PHN2ZyBjbGFzcz0iZmEtdy0xNSI+PC9zdmc+",""]]}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<p>a<span class=" katex-html">x<b>y</b></span>b<span class="c katex-html">z</span></p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"ab"},{"t":"Span","c":[["",["c","katex-html"],[]],[{"t":"Str","c":"z"}]]}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<p>a<span class="katex"><span class="katex-mathml"><math><mi>x</mi></math></span><span class="katex-html">x</span></span>b</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"a"},{"t":"Span","c":[["",["katex"],[]],[{"t":"Span","c":[["",["katex-mathml"],[]],[{"t":"Math","c":[{"t":"InlineMath"},"x"]}]]}]]},{"t":"Str","c":"b"}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<p>a<span class="c MathJax_Preview">p</span><span class="mjx-chtml">q</span><span class="MathJax_CHTML">r</span><span class="MathJax_SVG">s</span>b</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"a"},{"t":"Span","c":[["",["MathJax_SVG"],[]],[{"t":"Str","c":"s"}]]},{"t":"Str","c":"b"}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<p>a<span class="MJX_Assistive_MathML" id="i">x<b>y</b></span>b</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"ax"},{"t":"Strong","c":[{"t":"Str","c":"y"}]},{"t":"Str","c":"b"}]}]"#,
            &[],
        ),
        (
            r#"html-native_spans"#,
            r#"<p>a<span class="mjx-chtml">x</span><span class="MJX_Assistive_MathML">y</span>b</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"ayb"}]}]"#,
            &[],
        ),
        (
            r#"html-native_spans+raw_html"#,
            r#"<p>a<span class="mjx-chtml">x</span><span class="MJX_Assistive_MathML">y</span><span class="c">z</span>b</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"ay"},{"t":"RawInline","c":["html","<span class=\"c\">"]},{"t":"Str","c":"z"},{"t":"RawInline","c":["html","</span>"]},{"t":"Str","c":"b"}]}]"#,
            &[],
        ),
    ]);
}

// I-HTMLR-18: a stray close tag of `style` or `script` is raw HTML in the
// inlines of a paragraph, a heading or a term. A paragraph ends at the tag,
// and plain inlines end at the tag, as at the close tag of other blocks.
#[test]
fn a_stray_close_tag_of_style_or_script_is_raw_html_in_a_heading() {
    assert_cases(&[
        (
            r#"html"#,
            r#"<h2>x<br>y</style></h2>"#,
            r#"[{"t":"Header","c":[2,["x-y",[],[]],[{"t":"Str","c":"x"},{"t":"LineBreak"},{"t":"Str","c":"y"}]]}]"#,
            &[r#"INFO Skipped '</style>' at input line 1 column 11"#],
        ),
        (
            r#"html"#,
            r#"<h2><style id="i">\ref{r}</style></style></h2>"#,
            r#"[{"t":"Header","c":[2,["section",[],[]],[]]}]"#,
            &[
                r#"INFO Skipped '<style id="i">\ref{r}</style>' at input line 1 column 26"#,
                r#"INFO Skipped '</style>' at input line 1 column 34"#,
            ],
        ),
        (
            r#"html"#,
            r#"<p><em>x</script>y</em></p>"#,
            r#"[{"t":"Para","c":[{"t":"Emph","c":[{"t":"Str","c":"xy"}]}]}]"#,
            &[r#"INFO Skipped '</script>' at input line 1 column 9"#],
        ),
        (
            r#"html"#,
            r#"<dl><dt>x</style>y</dt><dd>d</dd></dl>"#,
            r#"[{"t":"DefinitionList","c":[[[{"t":"Str","c":"xy"}],[[{"t":"Plain","c":[{"t":"Str","c":"d"}]}]]]]}]"#,
            &[r#"INFO Skipped '</style>' at input line 1 column 10"#],
        ),
        (
            r#"html"#,
            r#"<h2><q>x</style>y</q></h2>"#,
            r#"[{"t":"Header","c":[2,["xy",[],[]],[{"t":"Quoted","c":[{"t":"DoubleQuote"},[{"t":"Str","c":"xy"}]]}]]}]"#,
            &[r#"INFO Skipped '</style>' at input line 1 column 9"#],
        ),
        (
            r#"html"#,
            r#"<p>x</style>y</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"x"}]},{"t":"Para","c":[{"t":"Str","c":"y"}]}]"#,
            &[
                r#"INFO Skipped '</style>' at input line 1 column 5"#,
                r#"INFO Skipped '</p>' at input line 1 column 14"#,
            ],
        ),
        (
            r#"html"#,
            r#"<ul><li><em>x</style>y</em></li></ul>"#,
            r#"[{"t":"BulletList","c":[[{"t":"Plain","c":[{"t":"Str","c":"x"}]},{"t":"Plain","c":[{"t":"Str","c":"y"}]}]]}]"#,
            &[
                r#"INFO Skipped '<em>' at input line 1 column 9"#,
                r#"INFO Skipped '</style>' at input line 1 column 14"#,
                r#"INFO Skipped '</em>' at input line 1 column 23"#,
            ],
        ),
        (
            r#"html"#,
            r#"<p><em>x</title>y</em></p>"#,
            r#"[{"t":"Plain","c":[{"t":"Str","c":"x"}]},{"t":"Plain","c":[{"t":"Str","c":"y"}]}]"#,
            &[
                r#"INFO Skipped '<p>' at input line 1 column 1"#,
                r#"INFO Skipped '<em>' at input line 1 column 4"#,
                r#"INFO Skipped '</title>' at input line 1 column 9"#,
                r#"INFO Skipped '</em>' at input line 1 column 18"#,
                r#"INFO Skipped '</p>' at input line 1 column 23"#,
            ],
        ),
    ]);
}

// I-HTMLR-18: inside another element, the blocks of `body` or `html` run to
// its close tag or to the end of the input, and a stray close tag between
// them is skipped. So a list that holds a `body` without its close tag
// fails.
#[test]
fn a_body_inside_another_element_runs_to_its_close_tag() {
    assert_cases(&[
        (
            r#"html"#,
            r#"<ul><li><body role="main">\ref{r}</li></ul>"#,
            r#"[{"t":"Plain","c":[{"t":"Str","c":"\\ref{r}"}]}]"#,
            &[
                r#"INFO Skipped '<ul>' at input line 1 column 1"#,
                r#"INFO Skipped '<li>' at input line 1 column 5"#,
                r#"INFO Skipped '</li>' at input line 1 column 34"#,
                r#"INFO Skipped '</ul>' at input line 1 column 39"#,
            ],
        ),
        (
            r#"html"#,
            r#"<dl><dt>t</dt><dd><body class="c d">x</dd></dl>"#,
            r#"[{"t":"Plain","c":[{"t":"Str","c":"t"}]},{"t":"Plain","c":[{"t":"Str","c":"x"}]}]"#,
            &[
                r#"INFO Skipped '<dl>' at input line 1 column 1"#,
                r#"INFO Skipped '<dt>' at input line 1 column 5"#,
                r#"INFO Skipped '</dt>' at input line 1 column 10"#,
                r#"INFO Skipped '<dd>' at input line 1 column 15"#,
                r#"INFO Skipped '</dd>' at input line 1 column 38"#,
                r#"INFO Skipped '</dl>' at input line 1 column 43"#,
            ],
        ),
        (
            r#"html"#,
            r#"<blockquote><body>x</blockquote>"#,
            r#"[{"t":"BlockQuote","c":[{"t":"Plain","c":[{"t":"Str","c":"x"}]}]}]"#,
            &[r#"INFO Skipped '</blockquote>' at input line 1 column 20"#],
        ),
        (
            r#"html"#,
            r#"<pre><body>x</pre>"#,
            r#"[{"t":"Plain","c":[{"t":"Str","c":"x"}]},{"t":"Plain","c":[{"t":"LineBreak"},{"t":"LineBreak"}]}]"#,
            &[r#"INFO Skipped '</pre>' at input line 1 column 13"#],
        ),
        (
            r#"html"#,
            r#"<blockquote><body lang="fr">x</body>y</blockquote>"#,
            r#"[{"t":"BlockQuote","c":[{"t":"Plain","c":[{"t":"Str","c":"x"}]},{"t":"Plain","c":[{"t":"Str","c":"y"}]}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<html><body><p>x</p></body></html>y"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"x"}]},{"t":"Para","c":[{"t":"Str","c":"y"}]}]"#,
            &[],
        ),
    ]);
}

// I-HTMLR-18: TeX math reads a balanced brace group as one unit, in which
// a closer is text. A carriage return is text in the group, and a blank
// line fails the group, also after a backslash. A start inside an earlier
// group can still start math.
#[test]
fn tex_math_reads_a_brace_group_as_one_unit() {
    assert_cases(&[
        (
            r#"html+tex_math_dollars"#,
            r#"<p>${a$}$ ${a $}$ $${b$$}$$ $x{y$z}w$</p>"#,
            r#"[{"t":"Para","c":[{"t":"Math","c":[{"t":"InlineMath"},"{a$}"]},{"t":"Space"},{"t":"Math","c":[{"t":"InlineMath"},"{a $}"]},{"t":"Space"},{"t":"Math","c":[{"t":"DisplayMath"},"{b$$}"]},{"t":"Space"},{"t":"Math","c":[{"t":"InlineMath"},"x{y$z}w"]}]}]"#,
            &[],
        ),
        (
            r#"html+tex_math_dollars"#,
            r#"<p>${a$ ${a$}2$ $a\{$b$</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"${a$"},{"t":"Space"},{"t":"Math","c":[{"t":"InlineMath"},"{a$}2"]},{"t":"Space"},{"t":"Math","c":[{"t":"InlineMath"},"a\\{"]},{"t":"Str","c":"b$"}]}]"#,
            &[],
        ),
        (
            r#"html+tex_math_dollars"#,
            r#"<p>${a&#13;b}$ $\text{a&#13;b}$ ${a
&#13;b}$</p>"#,
            r#"[{"t":"Para","c":[{"t":"Math","c":[{"t":"InlineMath"},"{a\rb}"]},{"t":"Space"},{"t":"Math","c":[{"t":"InlineMath"},"\\text{a\rb}"]},{"t":"Space"},{"t":"Math","c":[{"t":"InlineMath"},"{a\n\rb}"]}]}]"#,
            &[],
        ),
        (
            r#"html+tex_math_dollars"#,
            r#"<p>${a

b}$ ${a\

b}$</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"${a"},{"t":"SoftBreak"},{"t":"Str","c":"b}$"},{"t":"Space"},{"t":"Str","c":"${a\\"},{"t":"SoftBreak"},{"t":"Str","c":"b}$"}]}]"#,
            &[],
        ),
        (
            r#"html+tex_math_dollars"#,
            r#"<p>$\text{ $x$ }\text{y}</p>"#,
            r#"[{"t":"Para","c":[{"t":"Str","c":"$\\text{"},{"t":"Space"},{"t":"Math","c":[{"t":"InlineMath"},"x"]},{"t":"Space"},{"t":"Str","c":"}\\text{y}"}]}]"#,
            &[],
        ),
        (
            r#"html+tex_math_single_backslash"#,
            r#"<p>\(a{\)}\) \[a{\]}\] \({\)</p>"#,
            r#"[{"t":"Para","c":[{"t":"Math","c":[{"t":"InlineMath"},"a{\\)}"]},{"t":"Space"},{"t":"Math","c":[{"t":"DisplayMath"},"a{\\]}"]},{"t":"Space"},{"t":"Str","c":"\\({\\)"}]}]"#,
            &[],
        ),
    ]);
}

// I-HTMLR-14 in TeX math: a backslash escapes a carriage return, which is
// then part of the math. A carriage return without the backslash fails the
// math.
#[test]
fn a_backslash_escapes_a_carriage_return_in_tex_math() {
    assert_cases(&[
        (
            r#"html+tex_math_dollars"#,
            r#"<p>$a\&#13;b$ $$a\&#13;$$ $a\&#13;&#13;b$</p>"#,
            r#"[{"t":"Para","c":[{"t":"Math","c":[{"t":"InlineMath"},"a\\\rb"]},{"t":"Space"},{"t":"Math","c":[{"t":"DisplayMath"},"a\\\r"]},{"t":"Space"},{"t":"Str","c":"$a\\"},{"t":"Space"},{"t":"Str","c":"b$"}]}]"#,
            &[],
        ),
        (
            r#"html+tex_math_single_backslash"#,
            r#"<p>\(a\&#13;b\)</p>"#,
            r#"[{"t":"Para","c":[{"t":"Math","c":[{"t":"InlineMath"},"a\\\rb"]}]}]"#,
            &[],
        ),
    ]);
}

// I-HTMLR-19: the content between the items of a note list is dropped. At
// the start, after an item or directly after a block, a close tag fails the
// list. After an item, text fails the list, an element whose close tag comes
// next is skipped, and the open tag of another inline element starts inline
// content that the close tag of the list fails. A bare `hr` after an item
// fails the list.
#[test]
fn a_note_list_drops_the_content_between_its_items() {
    assert_cases(&[
        (
            r#"html"#,
            r##"<p><a href="#a" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><li id=a>a</li><span>x</span><li>b</li></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[{"t":"Plain","c":[{"t":"Str","c":"a"}]}]}]}]"#,
            &[r#"INFO Skipped '</span>' at input line 1 column 96"#],
        ),
        (
            r#"html"#,
            r##"<p><a href="#a" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><li id=a>a</li><span>x<p>p</p><li>b</li></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[{"t":"Plain","c":[{"t":"Str","c":"a"}]}]}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r##"<p><a href="#a" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><li id=a>a</li><br>x<li>b</li></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[{"t":"Plain","c":[{"t":"Str","c":"a"}]}]}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r##"<p><a href="#a" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><li id=a>a</li><b></b>x<li>b</li></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[]}]},{"t":"Div","c":[["",[],[["role","doc-endnotes"]]],[{"t":"Plain","c":[{"t":"Str","c":"a"}]},{"t":"Plain","c":[{"t":"Strong","c":[]},{"t":"Str","c":"x"}]},{"t":"Plain","c":[{"t":"Str","c":"b"}]}]]}]"#,
            &[
                r#"INFO Skipped '<ol>' at input line 1 column 70"#,
                r#"INFO Skipped '<li id="a">' at input line 1 column 74"#,
                r#"INFO Skipped '</li>' at input line 1 column 84"#,
                r#"INFO Skipped '<li>' at input line 1 column 97"#,
                r#"INFO Skipped '</li>' at input line 1 column 102"#,
                r#"INFO Skipped '</ol>' at input line 1 column 107"#,
                r#"WARNING Reference not found for 'a' at input line 1 column 4"#,
            ],
        ),
        (
            r#"html"#,
            r##"<p><a href="#a" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><li id=a>a</li><a></a></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[{"t":"Plain","c":[{"t":"Str","c":"a"}]}]}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r##"<p><a href="#a" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><li id=a>a</li><input></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[]}]},{"t":"Div","c":[["",[],[["role","doc-endnotes"]]],[{"t":"Plain","c":[{"t":"Str","c":"a"}]}]]}]"#,
            &[
                r#"INFO Skipped '<ol>' at input line 1 column 70"#,
                r#"INFO Skipped '<li id="a">' at input line 1 column 74"#,
                r#"INFO Skipped '</li>' at input line 1 column 84"#,
                r#"INFO Skipped '<input>' at input line 1 column 89"#,
                r#"INFO Skipped '</ol>' at input line 1 column 96"#,
                r#"WARNING Reference not found for 'a' at input line 1 column 4"#,
            ],
        ),
        (
            r#"html"#,
            r##"<p><a href="#a" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><li id=a>a</li><hr><li>b</li></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[]}]},{"t":"Div","c":[["",[],[["role","doc-endnotes"]]],[{"t":"Plain","c":[{"t":"Str","c":"a"}]},{"t":"Plain","c":[{"t":"Str","c":"b"}]}]]}]"#,
            &[
                r#"INFO Skipped '<ol>' at input line 1 column 70"#,
                r#"INFO Skipped '<li id="a">' at input line 1 column 74"#,
                r#"INFO Skipped '</li>' at input line 1 column 84"#,
                r#"INFO Skipped '<li>' at input line 1 column 93"#,
                r#"INFO Skipped '</li>' at input line 1 column 98"#,
                r#"INFO Skipped '</ol>' at input line 1 column 103"#,
                r#"WARNING Reference not found for 'a' at input line 1 column 4"#,
            ],
        ),
        (
            r#"html"#,
            r##"<p><a href="#a" role=doc-noteref>1</a></p><section role=doc-endnotes><ol>x<p>p</p>x<li id=a>a</li></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[{"t":"Plain","c":[{"t":"Str","c":"a"}]}]}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r##"<p><a href="#a" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><p>p</p></b><li id=a>a</li></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[]}]},{"t":"Div","c":[["",[],[["role","doc-endnotes"]]],[{"t":"Para","c":[{"t":"Str","c":"p"}]},{"t":"Plain","c":[{"t":"Str","c":"a"}]}]]}]"#,
            &[
                r#"INFO Skipped '<ol>' at input line 1 column 70"#,
                r#"INFO Skipped '</b>' at input line 1 column 82"#,
                r#"INFO Skipped '<li id="a">' at input line 1 column 86"#,
                r#"INFO Skipped '</li>' at input line 1 column 96"#,
                r#"INFO Skipped '</ol>' at input line 1 column 101"#,
                r#"WARNING Reference not found for 'a' at input line 1 column 4"#,
            ],
        ),
        (
            r#"html"#,
            r##"<p><a href="#a" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><p>p</p> </b><li id=a>a</li></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[{"t":"Plain","c":[{"t":"Str","c":"a"}]}]}]}]"#,
            &[r#"INFO Skipped '</b>' at input line 1 column 83"#],
        ),
    ]);
}

// I-HTMLR-19: the headings of the blocks that a note list drops take
// identifiers, except a heading that is a block of the list after the first
// item. The dropped blocks are not a note for an empty reference.
#[test]
fn the_dropped_headings_of_a_note_list_take_identifiers() {
    assert_cases(&[
        (
            r#"html"#,
            r##"<p><a href="#n" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><h2>t</h2><li id=n>a<h2>t</h2></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[{"t":"Plain","c":[{"t":"Str","c":"a"}]},{"t":"Header","c":[2,["t-1",[],[]],[{"t":"Str","c":"t"}]]}]}]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r#"<section role=doc-endnotes><ol><li id=n>a</li><h2>t</h2><div><h2>t</h2></div></ol></section><h2>t</h2>"#,
            r#"[{"t":"Header","c":[2,["t-1",[],[]],[{"t":"Str","c":"t"}]]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r##"<p><a href="#n" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><li id=m>m</li><h2>q</h2><li id=n><h2>z</h2></li></ol></section><h2>z</h2>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[{"t":"Header","c":[2,["z",[],[]],[{"t":"Str","c":"z"}]]}]}]},{"t":"Header","c":[2,["z-1",[],[]],[{"t":"Str","c":"z"}]]}]"#,
            &[],
        ),
        (
            r#"html"#,
            r##"<p><a href="#" role=doc-noteref>1</a></p><section role=doc-endnotes><ol><h2>t</h2><li id=n>a</li></ol></section>"##,
            r#"[{"t":"Para","c":[{"t":"Note","c":[]}]}]"#,
            &[r#"WARNING Reference not found for '' at input line 1 column 4"#],
        ),
    ]);
}
