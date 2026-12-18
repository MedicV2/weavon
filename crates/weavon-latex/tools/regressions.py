#!/usr/bin/env python3
"""Makes tests/regressions.rs and tests/regressions/*.rs from review findings,
with the oracle output as the expected result.

Run `WEAVON_ORACLE_PANDOC=... python3 tools/regressions.py`.

Each entry is a name, the blocks of a document as JSON, the output format and
the options. The script runs the oracle with the matching command-line
options and writes one test for each entry, in the file of its subject.
rustfmt then formats each file.
"""
import json
import os
import subprocess
import tempfile
from pathlib import Path

ORACLE = os.environ["WEAVON_ORACLE_PANDOC"]

def S(text): return {"t": "Str", "c": text}
def Pl(*inlines): return {"t": "Plain", "c": list(inlines)}
def Pa(*inlines): return {"t": "Para", "c": list(inlines)}
def A(ident="", classes=None, attrs=None): return [ident, classes or [], attrs or []]
def H(level, title, attr=None): return {"t": "Header", "c": [level, attr or A(), [S(title)]]}
def Div(attr, blocks): return {"t": "Div", "c": [attr, blocks]}
def Code(text, attr=None): return {"t": "Code", "c": [attr or A(), text]}
def CodeBlock(text, attr=None): return {"t": "CodeBlock", "c": [attr or A(), text]}
def Lk(url, *inlines): return {"t": "Link", "c": [["", [], []], list(inlines), [url, ""]]}
def Img(attr, alt, url): return {"t": "Image", "c": [attr, alt, [url, ""]]}
LB = {"t": "LineBreak"}
SP = {"t": "Space"}
def cell(blocks, align="AlignDefault", rs=1, cs=1): return [A(), {"t": align}, rs, cs, blocks]
def row(*cells): return [A(), list(cells)]
def W(x): return {"t": "ColWidth", "c": x}
D = {"t": "ColWidthDefault"}
def spec(align="AlignDefault", width=D): return [{"t": align}, width]
def table(specs, head, body, foot=None, caption=None, attr=None):
    return {"t": "Table", "c": [attr or A(), [None, caption or []], specs, [A(), head],
                                 [[A(), 0, [], body]], [A(), foot or []]]}
def Cite(suffix):
    return {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": suffix,
                                 "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0,
                                 "citationHash": 0}], []]}
def OL(start, style, delim, items):
    return {"t": "OrderedList", "c": [[start, {"t": style}, {"t": delim}], items]}
def Note(*blocks): return {"t": "Note", "c": list(blocks)}
def Fig(name, body=None):
    return {"t": "Figure", "c": [A(), [None, [Pl(S(name), Note(Pa(S("n" + name))))]], body or [Pl(S("b"))]]}
def F(caption, *body): return {"t": "Figure", "c": [A(), [None, [Pl(*caption)] if caption else []], list(body)]}
def DL(*items): return {"t": "DefinitionList", "c": [[term, definitions] for term, definitions in items]}
def Q(*inlines): return {"t": "Quoted", "c": [{"t": "SingleQuote"}, list(inlines)]}
TERMS = [
    [Img(A(), [S("a")], "a.png")], [Img(A(), [], "b.svg")], [{"t": "Math", "c": [{"t": "InlineMath"}, "[a]"]}],
    [{"t": "RawInline", "c": ["tex", "x]"]}], [S("a=b")], [Lk("#i", S("l"))], [S("a"), SP, Lk("#i", S("l"))],
    [{"t": "Emph", "c": [Lk("#i", S("l"))]}], [Q(Lk("#i", S("l")))], [Lk("u", Lk("#i", S("l")))],
    [{"t": "Span", "c": [A(), [Lk("#i", S("l"))]]}], [{"t": "Emph", "c": [S("a=b")]}],
]
def CiteNote(content, suffix):
    return {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": suffix,
                                 "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], content]}
RAW_HTML = {"t": "RawInline", "c": ["html", "r"]}
SHORT_FORMS = [
    H(4, "", A()) | {"c": [4, A(), [Img(A(), [Note()], "a.png"), RAW_HTML]]},
    H(4, "", A()) | {"c": [4, A(), [Img(A(), [Note()], "a.png"), Img(A(), [S("a")], "a.png")]]},
    H(1, "", A()) | {"c": [1, A(), [S("x"), CiteNote([S("c"), Note(Pa(S("q")))], [])]]},
    H(1, "", A()) | {"c": [1, A(), [S("x"), CiteNote([S("c")], [S("s"), Note(Pa(S("q")))])]]},
    H(1, "", A()) | {"c": [1, A(), [Note(Pa(S("q"))), CiteNote([S("c"), Img(A(), [], "a.png")], [])]]},
    H(1, "", A()) | {"c": [1, A("", ["unnumbered"]), [S("x"), CiteNote([S("c"), Note(Pa(S("q")))], []), RAW_HTML]]},
    Pa(S("end")),
]
BREAK_HEADINGS = [{"t": "Header", "c": [2, A(), inlines]} for inlines in (
    [S("a"), LB, S("b")], [S("a"), SP, LB, S("b")], [{"t": "Emph", "c": [S("a"), LB]}, S("b")],
    [{"t": "Link", "c": [A(), [LB], ["mailto:m@x.org", ""]]}, Code("q")], [S("a"), LB, LB, S("b")])]
SB = {"t": "SoftBreak"}
DM = {"t": "Math", "c": [{"t": "DisplayMath"}, "x^2"]}
BROKEN_LINES = [
    [[S("a"), LB, S("b")], [S("c")]], [[LB], [S("a")]], [[S("a")], [LB, S("b")]], [[LB, SB], []],
    [[SB, LB, S("~")], []], [[S("a")], [], [S("b"), LB, S("c")]], [[], [LB, LB], [S("a"), LB, S("b")]],
]
NESTED_CELLS = [
    [Pa(S("a"), LB, S("b"))], [Pa({"t": "Emph", "c": [S("a"), LB]})], [{"t": "LineBlock", "c": [[S("a")], [S("b")]]}],
    [{"t": "LineBlock", "c": [[], [LB]]}, {"t": "Header", "c": [4, A("x"), []]}], [Pa(S("a"), LB)],
]
TABLE = table([spec()], [], [row(cell([Pl(S("c"))]))])
NOTED = [Pa(S("a"), Note(Pa(S("na"))))]
TABLE_FIGURES = [F([], TABLE), F([], TABLE, Pl(S("b"))), F([], Div(A(), [TABLE]))]
QUEUES = [
    [NOTED, [Pa(S("b"), Note(Pa(S("nb"), Note(Pa(S("nc"))))))]], [NOTED, [Pa(S("b"), Note(TABLE, Pa(S("nb"), Note(Pa(S("nc"))))))]],
    [NOTED, [Pa(S("b"), Note(Pa(S("nb")), TABLE))], [Pa(S("d"), Note(Pa(S("nd"))))]], [NOTED, [Pa(S("b"), Note(Pa(S("nb"), Note(Pa(S("nc")), TABLE))))]],
    [NOTED, [Pa(S("b"), Note(Pa(S("nb"), Note(Pa(S("nc"))), Note(Pa(S("nd")))), TABLE))]],
]
def captioned(name, *cells):
    return table([spec()], [], [row(cell(list(cells) or [Pl(S("c"))]))], caption=[Pl(S(name), Note(Pa(S("n" + name))))])
def md(text):
    result = subprocess.run([ORACLE, "-f", "markdown", "-t", "json"], input=text,
                            capture_output=True, text=True, check=True, timeout=60)
    return json.loads(result.stdout)["blocks"]

DATA_URI = "data:image/png;base64,iVBORw0KGgo="
DATA_URI_CASES = [
    ("alone", f"![]({DATA_URI})", []),
    ("in_text", f"before ![]({DATA_URI}) after", []),
    ("figure", f"![caption]({DATA_URI})", []),
    ("width", f"![]({DATA_URI}){{width=50%}}", []),
    ("uppercase_scheme", "![](DATA:image/png;base64,iVBORw0KGgo=)", []),
    ("svg", "![](data:image/svg+xml,%3Csvg%3E%3C/svg%3E)", []),
    ("in_link", f"[![]({DATA_URI})](https://example.com)", []),
    ("reference", f"![x][i]\n\n[i]: <{DATA_URI}>", []),
    ("next_to_file_image", f"![a]({DATA_URI}) and ![b](img/a.png)", []),
    ("code_description", f"# F\n\na ![`x`]({DATA_URI}) b", []),
    ("standalone", f"![]({DATA_URI})", ["--template=graphics"]),
    ("standalone_next_to_file_image", f"![a]({DATA_URI}) and ![b](img/a.png)", ["--template=graphics"]),
]

CASES = {
    "blocks_and_inlines": [
        # Unicode spaces, Spanish ligatures, and nonbreaking spaces in code.
        ("unicode_spaces_and_spanish_ligatures", [Pa(S("x​y­z w!`e?`f"))], "latex", []),
        ("unicode_spaces_without_smart", [Pa(S("x​y­z w!`e"))], "latex-smart", []),
        ("nonbreaking_space_in_code", [Pa(Code("a b​c"))], "latex", []),
        # Image dimension edge cases.
        ("dimension_without_integer_part", [Pa(Img(A("", [], [["width", ".5cm"]]), [], "a.png"))], "latex", []),
        ("dimension_without_fraction_digits", [Pa(Img(A("", [], [["width", "5.in"]]), [], "a.png"))], "latex", []),
        ("dimension_with_leading_space", [Pa(Img(A("", [], [["width", " 3cm"]]), [], "a.png"))], "latex", []),
        ("dimension_with_fractional_pixels", [Pa(Img(A("", [], [["width", "100.7px"]]), [], "a.png"))], "latex", []),
        # Code blocks containing `\end{verbatim}`.
        ("code_with_end_verbatim", [CodeBlock("\\end{verbatim}")], "latex", []),
        ("code_with_end_verbatim_no_highlighting", [CodeBlock("x\n\\end{verbatim}")], "latex", ["--syntax-highlighting=none"]),
        # Tight and loose nested bullet lists.
        ("item_with_only_a_list_is_tight", [{"t": "BulletList", "c": [[{"t": "BulletList", "c": [[Pl(S("x"))]]}]]}], "latex", []),
        ("item_with_a_loose_list_is_loose", [{"t": "BulletList", "c": [[{"t": "BulletList", "c": [[Pa(S("x"))]]}]]}], "latex", []),
        # Inline code with numberLines class.
        ("inline_code_with_number_lines", [Pa(Code("a", A("", ["numberLines"])))], "latex", []),
        # Code block ending with a trailing newline.
        ("code_with_final_newline", [CodeBlock("a\n", A("", ["unknown"]))], "latex", []),
        # Listings language mapping for Fortran and Lisp.
        ("listings_fortran", [CodeBlock("", A("", ["fortran"]))], "latex", ["--listings"]),
        ("listings_lisp_inline", [Pa(Code("x", A("", ["lisp"])))], "latex", ["--listings"]),
        # Inline code inside figure and table captions.
        ("code_in_figure_caption", [{"t": "Figure", "c": [A(), [None, [Pl(Code("c"))]], [Pl(Img(A(), [], "a.png"))]]}], "latex", []),
        # Empty paragraphs and literate Haskell extensions.
        ("empty_paragraphs_extension", [Pa(), Pa(S("x")), Pa()], "latex+empty_paragraphs", []),
        ("literate_haskell_extension", [CodeBlock("x", A("", ["literate", "haskell"]))], "latex+literate_haskell", []),
        # Links and display math inside strikeout and table cells.
        ("link_in_strikeout", [Pa({"t": "Strikeout", "c": [{"t": "Link", "c": [A(), [S("t")], ["http://a", ""]]}]})], "latex", []),
        ("display_math_in_strikeout", [Pa({"t": "Strikeout", "c": [{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}]})], "latex", []),
        # Adjacent curly-quoted strings and nested notes in a paragraph.
        ("curly_quotes_in_two_strings", [Pa(S("“q”"), S("“q”"))], "latex", []),
        ("note_text_after_the_paragraph", [Pa(S("a"), {"t": "Note", "c": [Pa(S("x"), {"t": "Note", "c": [Pa(S("in"))]}, S("y"))]}, S("after"), SP, S("more"))], "latex", []),
        # Negative heading levels, extreme list starts, task markers, and span classes.
        ("negative_heading_level", [H(-3, "T")], "latex", []),
        ("minimum_list_start", [OL(-9223372036854775808, "Decimal", "Period", [[Pl(S("a"))]])], "latex", []),
        ("task_marker_in_ordered_list", [OL(1, "Decimal", "Period", [[Pl(S("☐"), SP, S("a"))]])], "latex", []),
        ("underline_class_span", [Pa({"t": "Span", "c": [A("", ["underline"]), [S("a")]]})], "latex", []),
        ("underline_and_mark_span", [Pa({"t": "Span", "c": [A("", ["underline", "mark"]), [S("a")]]})], "latex", []),
        ("autolink_with_non_ascii", [Pa({"t": "Link", "c": [A(), [S("http://x.org/é")], ["http://x.org/é", ""]]})], "latex", []),
        ("image_options_order", [Pa(Img(A("", [], [["page", "2"], ["trim", "1 2 3 4"], ["clip", "true"]]), [S("a")], "a.png"))], "latex", []),
        ("note_ends_with_line_break", [Pa(S("a"), {"t": "Note", "c": [Pa(S("x"), LB)]})], "latex", []),
        ("definition_starts_with_definition_list", [{"t": "DefinitionList", "c": [[[S("t")], [[{"t": "DefinitionList", "c": [[[S("u")], [[Pl(S("d"))]]]]}]]]]}], "latex", []),
        ("unnumbered_heading_note_in_superscript", [{"t": "Header", "c": [1, A("h", ["unnumbered"]), [{"t": "Superscript", "c": [S("x"), {"t": "Note", "c": [Pa(S("n"))]}]}, SP, S("y")]]}], "latex", []),
        ("listings_label_with_space", [CodeBlock("x", A("weird id_1"))], "latex", ["--listings"]),
        ("seven_nested_ordered_lists", None, "latex", []),
        # Random AST regression cases (batch 2).
        ("figure_with_two_paragraphs", [{"t": "Figure", "c": [A(), [None, [Pl(S("c"))]], [Pa(S("x")), Pa(S("y"))]]}], "latex", []),
        ("heading_with_lang_and_dir", [H(2, "T", A("h", [], [["lang", "de"], ["dir", "rtl"]]))], "latex", []),
        ("line_break_after_code", [Pa(Code("x"), LB, S("b"))], "latex", []),
        ("line_break_after_html_raw", [{"t": "LineBlock", "c": [[S("a")], [{"t": "RawInline", "c": ["html", "r"]}, LB]]}], "latex", []),
        ("term_with_an_internal_link", [{"t": "DefinitionList", "c": [[[{"t": "Link", "c": [A(), [S("l")], ["#x", ""]]}], [[Pl(S("d"))]]], [[{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}], [[Pl(S("d"))]]]]}], "latex", []),
        # Only an equals sign or an internal link at the top of a term puts the term in braces.
        ("term_braces", [DL(*[(term, [[Pl(S("d"))]]) for term in TERMS])], "latex", []),
        ("term_braces_in_beamer", [DL(*[(term, [[Pl(S("d"))]]) for term in TERMS])], "beamer", []),
        ("term_braces_with_natbib", [DL(([Cite([S(", p. 1")])], [[Pl(S("d"))]]), ([S("x"), Cite([S("p. 2")])], [[Pl(S("d"))]]))], "latex", ["--natbib"]),
        ("term_braces_with_biblatex", [DL(([Cite([S(", p. 1")])], [[Pl(S("d"))]]), ([S("x"), Cite([S("p. 2")])], [[Pl(S("d"))]]))], "latex", ["--biblatex"]),
        # A term gets no highlighting, also in the text of its note.
        ("highlighted_code_in_a_term", [DL(([Code("x = 1", A("", ["python"]))], [[Pl(S("d"))]]),
                                          ([{"t": "Emph", "c": [Code("x", A("", ["c"]))]}, Note(Pa(Code("y", A("", ["python"]))))], [[Pl(S("d"))]]),
                                          ([Code("z", A("", ["numberLines"]))], [[Pl(Code("w", A("", ["python"])))]]))], "latex", []),
        ("span_with_identifier_and_mark", [Pa({"t": "Span", "c": [A("s", ["mark"]), [S("a")]]})], "latex", []),
        # Only a span with the one class `mark` and no other attributes is highlighted.
        ("mark_span_with_other_attributes", [Pa({"t": "Span", "c": [A("", ["mark"]), [S("a"), LB]]}, {"t": "Span", "c": [A("", ["mark"], [["startFrom", "3"]]), [LB]]}),
                                             Pa({"t": "Span", "c": [A("", ["numberLines", "mark"]), [S("b")]]}, {"t": "Span", "c": [A("", ["mark"], [["dir", "rtl"]]), [S("c")]]}),
                                             Pa({"t": "Span", "c": [A("", ["csl-no-emph", "mark"]), [S("d")]]}, {"t": "Span", "c": [A("", ["mark"], [["lang", "de"]]), [S("e")]]})], "latex", []),
        # An empty note splits an emphasis command, as a note of more than one paragraph does.
        ("emphasis_around_an_empty_note", [Pa(S("a"), {"t": kind, "c": [S("b"), Note(), S("c")]}) for kind in ("Emph", "Strong", "Underline", "Strikeout")], "latex", []),
        ("line_break_at_the_start_of_strong", [Pa(S("a"), {"t": "Note", "c": [Pa({"t": "Strong", "c": [SP, LB, S("b")]})]})], "latex", []),
        ("line_break_after_quoted_code", [Pa({"t": "Quoted", "c": [{"t": "SingleQuote"}, [Code("c")]]}, LB, S("b"))], "latex", []),
        ("definition_starts_with_a_loose_list", [{"t": "DefinitionList", "c": [[[S("t")], [[OL(1, "Decimal", "Period", [[Pa(S("a"))]])]]]]}], "latex", []),
        ("two_notes_in_a_note", [Pa(S("a"), {"t": "Note", "c": [Pa(S("x"), {"t": "Note", "c": [Pa(S("one"))]}, {"t": "Note", "c": [Pa(S("two"))]})]})], "latex", []),
        ("internal_link_in_underline", [Pa({"t": "Underline", "c": [{"t": "Link", "c": [A(), [S("t")], ["#x", ""]]}]})], "latex", []),
        ("heading_takes_the_identifier_of_its_div", [Div(A("d1"), [H(1, "T"), Pa(S("x"))])], "latex", []),
        ("short_caption_keeps_images", [table([spec()], [], [row(cell([Pl(S("x"))]))], caption=[Pl(Img(A(), [S("i")], "a.png"), S("c"), {"t": "Note", "c": [Pa(S("n"))]})])], "latex", []),
        # A caption whose note holds a figure keeps its short caption.
        ("caption_note_with_inner_figure", [{"t": "Figure", "c": [A(), [None, [Pl(S("Cap"), {"t": "Note", "c": [Pa(S("t")), {"t": "Figure", "c": [A(), [None, [Pl(S("in"))]], [Pl(S("x"))]]}]})]], [Pl(S("y"))]]}], "latex", []),
        # I-LATEX-09: struts after a leading line break and at the start of a caption.
        ("line_break_after_a_leading_line_break", [Pa(LB, SP, LB, S("x"))], "latex", []),
        ("line_break_after_code_in_a_figure_caption", [{"t": "Figure", "c": [A(), [None, [Pl(Code("c"), LB, S("y"))]], [Pl(S("i"))]]}], "latex", []),
        # I-LATEX-09: a bookmark leaves out notes and what holds them before it looks for a leading line break.
        ("line_break_after_a_dropped_note_in_a_heading", [{"t": "Header", "c": [3, A(), [{"t": "Note", "c": []}, LB]]}, {"t": "Header", "c": [1, A(), [{"t": "Strong", "c": [{"t": "Note", "c": [Pa(S("n"))]}]}, LB, S("x")]]}, {"t": "Header", "c": [1, A("", ["unnumbered"]), [{"t": "Note", "c": [Pa(S("n"))]}, LB, S("x")]]}], "latex", []),
        # A short caption keeps a note as empty text, so a line break after it gets no strut.
        ("line_break_after_a_note_in_a_short_caption", [{"t": "Figure", "c": [A(), [None, [Pl({"t": "Strong", "c": [{"t": "Note", "c": [Pa(S("n"))]}, LB]})]], [Pl(S("x"))]]}], "latex", []),
        # The texts of notes in captions and terms wait in one queue. A table writes the queue
        # after it, and a block writes it after it outside notes, cells and the first block of a definition.
        ("note_texts_after_a_figure_at_the_start_of_a_definition", [DL(([S("t")], [[Fig("a")]])), Pa(S("p")), DL(([S("t")], [[Fig("b")]]), ([S("u"), Note(Pa(S("tn")))], [[Pa(S("q"))]]), ([S("v")], [[Fig("c")], [Fig("d")]]))], "latex", []),
        ("note_texts_of_a_figure_in_a_footnote", [Pa(S("a"), Note(Fig("e")), S("z")), Pa(S("a"), Note(Fig("f"), captioned("g")), S("z"))], "latex", []),
        ("note_texts_before_a_table", [DL(([S("t"), Note(Pa(S("tn")))], [[captioned("h")]])), table([spec(), spec()], [], [row(cell([Fig("i")]), cell([Pl(S("c"), Note(Pa(S("cn"))))]))], caption=[Pl(S("j"), Note(Pa(S("nj"))))]), captioned("k", Pl(S("c"), Note(Pa(S("cn")))), captioned("l"))], "latex", []),
        # A figure renders its caption first, also when it writes no caption.
        ("figure_caption_before_a_lone_table", [F([{"t": "Math", "c": [{"t": "InlineMath"}, "x"]}], captioned("t") | {"c": [A(), [None, [Pl({"t": "SoftBreak"}, LB, S("a"))]], [[{"t": "AlignDefault"}, D]], [A(), []], [[A(), 0, [], [row(cell([Pl(S("c"))]))]]], [A(), []]]}), F([S("f"), Note(Pa(S("nf")))], captioned("g")), F([S("f"), Note(Pa(S("nf")))], captioned("h"), Pa(S("x")))], "latex", []),
        ("figures_in_minipage_cells", [table([spec(width=W(0.5))], [], [row(cell([F([S("f"), Note(Pa(S("nf")))], Pa(S("x"), Note(Pa(S("nx")))))])), row(cell([F([S("f")], Pa(S("x")), Pa(S("y"), Note(Pa(S("ny")))))])), row(cell([F([Code("x"), LB], Pa(Code("x"), LB, S("b")))])), row(cell([F([], Pa(S("x")))])), row(cell([F([], {"t": "RawBlock", "c": ["html", "r"]}, {"t": "RawBlock", "c": ["html", "r"]})]))])], "latex", []),
        ("figure_in_a_quote_beside_code_in_a_figure", [F([], CodeBlock("x"), {"t": "BlockQuote", "c": [F([])]})], "latex", []),
        # The anchor of a block in a note in a heading is a hypertarget, as the anchor of an inline.
        ("block_anchors_in_a_note_in_a_heading", [{"t": "Header", "c": [1, A(), [S("t"), Note(CodeBlock("x", A("c1")))]]}, {"t": "Header", "c": [1, A(), [S("t"), Note({"t": "BulletList", "c": [[Div(A("d1"), [Pa(S("x"))])]]})]]}, Pa(S("p"), Note(CodeBlock("x", A("c2"))))], "latex", []),
        # Code in a command of the soul package is in a box that needs no protection in a caption.
        ("code_in_underline_and_strikeout_in_a_caption", [{"t": "Figure", "c": [A(), [None, [Pl({"t": "Underline", "c": [Code("x")]}, SP, Code("y"), SP, {"t": "Strikeout", "c": [Code("x=1", A("", ["python"]))]})]], [Pl(S("b"))]]}], "latex", []),
        # The first block of a definition continues the line of its term.
        ("line_break_after_code_at_the_start_of_a_definition", [{"t": "DefinitionList", "c": [[[S("t")], [[{"t": "LineBlock", "c": [[Code("x")], []]}], [Pa(Code("x"), LB, S("b"))]]], [[Code("c")], [[Pa(Code("x"), LB, S("b"))]]], [[S("u")], [[{"t": "BlockQuote", "c": [Pa(Code("x"), LB, S("b"))]}]]]]}], "latex", []),
        # I-LATEX-09: in the first definition, a list that starts a list of blocks follows \hfill.
        ("list_in_a_list_in_a_definition", [{"t": "DefinitionList", "c": [[[S("t")], [[{"t": "BulletList", "c": [[{"t": "BulletList", "c": [[Pl(S("x"))]]}]]}]]]]}], "latex", []),
        ("list_in_a_quote_in_a_definition", [{"t": "DefinitionList", "c": [[[S("t")], [[{"t": "BlockQuote", "c": [{"t": "BulletList", "c": [[Pl(S("x"))]]}]}]]]]}], "latex", []),
        ("list_in_a_second_definition", [{"t": "DefinitionList", "c": [[[S("t")], [[Pa(S("p"))], [{"t": "BulletList", "c": [[Pl(S("x"))]]}]]]]}], "latex", []),
        ("list_after_a_paragraph_in_a_div_in_a_definition", [{"t": "DefinitionList", "c": [[[S("t")], [[Div(A(), [Pa(S("p")), {"t": "BulletList", "c": [[{"t": "BulletList", "c": [[Pl(S("x"))]]}]]}])]]]]}], "latex", []),
        ("lists_in_later_items_in_a_definition", [{"t": "DefinitionList", "c": [[[S("t")], [[{"t": "BulletList", "c": [[Pl(S("x"))], [Pl(S("x")), {"t": "BulletList", "c": [[Pl(S("x"))]]}], [{"t": "BulletList", "c": [[Pl(S("x"))]]}]]}]]]]}], "latex", []),
        ("list_after_a_div_in_a_definition", [{"t": "DefinitionList", "c": [[[S("t")], [[Div(A(), [{"t": "LineBlock", "c": [[S("l")]]}, Pa(S("p"))]), OL(1, "Decimal", "Period", [[Pl(S("x"))]])]]]]}], "latex", []),
        # Inline code with `--listings` in headings, terms, and captions.
        ("listings_code_in_a_heading", [{"t": "Header", "c": [1, A("h"), [S("The"), SP, Code("c")]]}], "latex", ["--listings"]),
        ("listings_code_in_a_term", [{"t": "DefinitionList", "c": [[[Code("-v")], [[Pl(S("x"))]]]]}], "latex", ["--listings"]),
        ("listings_code_in_a_caption", [{"t": "Figure", "c": [A(), [None, [Pl(Code("cap"))]], [Pl(Img(A(), [], "a.png"))]]}], "latex", ["--listings"]),
        # Special characters in an image path.
        ("image_path_with_brackets", [Pa(Img(A(), [S("alt")], "a[1]^`{|}.png"))], "latex", []),
        # Identifiers with special characters.
        ("identifiers_with_special_characters", [Pa({"t": "Span", "c": [A("a[b%c#d\\e"), [S("x")]]}, {"t": "Link", "c": [A(), [S("y")], ["#a%5Bb%c#d\\e", ""]]})], "latex", []),
        # Block elements inside figure captions.
        ("raw_block_in_a_caption", [{"t": "Figure", "c": [A(), [None, [{"t": "RawBlock", "c": ["latex", "x"]}]], []]}], "latex", []),
        ("blocks_in_a_caption", [{"t": "Figure", "c": [A(), [None, [Pa(S("a")), CodeBlock("c d"), {"t": "HorizontalRule"}, {"t": "BulletList", "c": [[Pl(S("b"))], [Pl(S("c"))]]}, {"t": "DefinitionList", "c": [[[S("t")], [[Pl(S("d"))]]]]}, {"t": "LineBlock", "c": [[S("l")], [S("m")]]}, table([spec(), spec()], [row(cell([Pl(S("h1"))]), cell([Pl(S("h2"))]))], [row(cell([Pl(S("b1"))]), cell([Pl(S("b2"))]))])]], [Pl(S("i"))]]}], "latex", []),
        # A note that is not a single paragraph breaks out of emphasis.
        ("code_note_in_emphasis", [Pa({"t": "Emph", "c": [{"t": "Note", "c": [CodeBlock("x")]}]})], "latex", []),
        ("list_note_in_strong_in_emphasis", [Pa({"t": "Emph", "c": [S("a"), {"t": "Strong", "c": [S("b"), {"t": "Note", "c": [{"t": "BulletList", "c": [[Pa(S("l"))]]}]}, S("c")]}, S("d")]})], "latex", []),
        ("code_note_in_strikeout", [Pa({"t": "Strikeout", "c": [S("a"), {"t": "Note", "c": [Pa(S("p")), CodeBlock("x")]}]})], "latex", []),
        ("paragraph_note_stays_in_emphasis", [Pa({"t": "Emph", "c": [S("a"), {"t": "Note", "c": [Pa(S("x"))]}]}), Pa({"t": "SmallCaps", "c": [S("a"), {"t": "Note", "c": [CodeBlock("x")]}]})], "latex", []),
        # Ending a verbatim environment inside a note (I-LATEX-10).
        ("end_of_verbatim_in_a_note", [Pa({"t": "Note", "c": [CodeBlock("\\end{Verbatim}")]}), Pa({"t": "Note", "c": [CodeBlock("\\end{verbatim}")]})], "latex", []),
        # A control word takes a space before a letter of Unicode 15.1 and braces before a space of GHC `isSpace`.
        ("control_words_before_unicode_characters", [Pa(S("a'\u00a0b<\u2028c|\u2029d~\u0085e\\\u202ff'\u0345g'\u2160h'\u24b6i'\u1c89j'\u00e9k'\u3000l'\u1680m"))], "latex", []),
        ("unicode_line_separators_in_a_url", [Pa(Lk("http://x.org/a\u2028b\u0085c\u2029d\u00a0e f", S("l")))], "latex", []),
    ],
    "headings": [
        # A heading in a note in a heading ends the heading state of the outer heading.
        ("heading_in_a_note_in_a_heading", [{"t": "Header", "c": [4, A(), [{"t": "Link", "c": [A("lb"), [S("x")], ["u", ""]]}, Note(H(3, ""))]]},
                                            {"t": "Header", "c": [1, A("hh"), [{"t": "Span", "c": [A("b"), [S("x")]]}, Note(H(2, "")), {"t": "Span", "c": [A("c"), [S("x")]]}]]},
                                            {"t": "Header", "c": [1, A(), [Note(H(2, "")), Code("x", A("", ["python"])), Img(A(), [], "a.png")]]},
                                            {"t": "Header", "c": [1, A(), [Note(H(7, "s")), {"t": "Span", "c": [A("a"), [S("x")]]}]]}], "latex", []),
        # The contents of a div come before its anchor, so a heading in them ends the heading state first.
        ("anchors_of_divs_with_headings_in_a_note_in_a_heading", [{"t": "Header", "c": [1, A(), [S("x"), Note(Div(A(d), blocks))]]} for d, blocks in (
            ("a", [Pa(S("p"))]), ("b", [H(2, "y", A("h"))]), ("c", [H(2, "y", A("c"))]), ("d", [Pa(S("p")), H(2, "y")]),
            ("e", [Div(A("f"), [H(2, "y")])]), ("g", [Pa(S("p"), Note(H(3, "z")))]))], "latex", []),
        # The text of a link comes before its anchor, so a heading in a note of the text ends the heading state first.
        ("anchor_of_a_link_with_a_heading_in_a_note", [{"t": "Header", "c": [4, A("h"), [{"t": "Link", "c": [A("a"), [S("x"), Note(H(3, ""))], ["u", ""]]}, S("y")]]},
                                                       {"t": "Header", "c": [4, A(), [{"t": "Span", "c": [A("d"), [S("x"), Note(H(3, ""))]]}]]}], "latex", []),
        # A soul command puts an external link in a box, and the anchor of the link comes before the box.
        ("anchors_of_links_in_soul_commands", md("a ~~b [x](http://e.org){#k} c~~ d\n\n[a [x](http://e.org){#k3}]{.underline}\n\n# h ~~[x](http://e.org){#k4}~~\n"), "latex", []),
        # The short form of a heading leaves out each inline that holds a note, an image or a span with an identifier, also in a citation.
        ("short_heading_forms", SHORT_FORMS, "latex", []),
        ("short_heading_forms_with_natbib", SHORT_FORMS, "latex", ["--natbib"]),
        # The entry of the table of contents writes each link as a span with the attributes of the link.
        ("links_in_contents_lines", md("# A [x](u){#k} b {-}\n\n# A [x](#i){lang=fr} b {-}\n\n# A [x](u){.mark} b {-}\n\n# A [x](u){dir=rtl} b {-}\n")
                                    + [{"t": "Header", "c": [3, A("", ["unnumbered"]), [{"t": "Link", "c": [A("a b"), [SB], ["#i", ""]]}, Code("a b")]]}], "latex", []),
        # A cell with no width drops each line break of a heading, also from its bookmark.
        ("bookmarks_of_headings_in_cells_with_no_width", [table([spec()], [], [row(cell([h])) for h in BREAK_HEADINGS]), table([spec(width=W(0.5))], [], [row(cell([h])) for h in BREAK_HEADINGS])], "latex", []),
        # The language and the direction of a heading hold its section, at the top level and in divs only.
        ("section_language_covers_the_section", [H(1, "T", A("t", [], [["lang", "fr"]])), Pa(S("x")), H(2, "V"), Pa(S("z")), H(1, "U"), Pa(S("y"))], "latex", []),
        ("section_direction_and_nested_language", [H(1, "A", A("", [], [["lang", "fr"]])), H(2, "B", A("", [], [["lang", "de"], ["dir", "rtl"]])), Pa(S("x")), H(1, "C"), Pa(S("y"))], "latex", []),
        ("section_div_takes_the_language_of_its_heading", [Div(A("", [], [["lang", "de"]]), [H(1, "T", A("", [], [["lang", "fr"]])), Pa(S("x"))]), Div(A("d", [], [["lang", "de"]]), [H(1, "U", A("u", [], [["dir", "rtl"]])), Pa(S("y"))]), Pa(S("z"))], "latex", []),
        ("columns_div_with_a_language_heading_is_not_a_section", [Div(A("", ["columns"], [["lang", "de"]]), [H(1, "T", A("", [], [["lang", "fr"]])), Pa(S("x"))]), Pa(S("y"))], "latex", []),
        ("heading_language_in_a_list_and_a_quote", [{"t": "BulletList", "c": [[H(1, "T", A("", [], [["lang", "fr"]])), Pa(S("x"))]]}, {"t": "BlockQuote", "c": [H(2, "Q", A("", [], [["dir", "rtl"]]))]}], "latex", []),
    ],
    "cells_and_figures": [
        # In a cell with no width, each line of a line block with a line break is a box of its own.
        ("line_blocks_with_breaks_in_cells_with_no_width", [table([spec()], [], [row(cell([{"t": "LineBlock", "c": lines}])) for lines in BROKEN_LINES])], "latex", []),
        # A cell with no width boxes the line breaks of a table in it, also when that table has widths.
        ("tables_in_a_cell_with_no_width", [table([spec()], [], [row(cell([table([spec(width=W(0.4))], [], [row(cell(blocks))])])) for blocks in NESTED_CELLS]
                                                  + [row(cell([table([spec(), spec()], [], [row(cell(blocks), cell([Pl(S("k"))]))])])) for blocks in NESTED_CELLS[:2]])], "latex", []),
        # A cell with no width ignores the line breaks of a table in it, but a cell of that table with other blocks is not simple.
        ("tables_with_blocks_in_a_cell_with_no_width", [table([spec()], [], [row(cell([table([spec()], [], [row(cell(blocks))])]))
                                                                             for blocks in ([Pl(S("a")), Pa(S("b"))], [{"t": "LineBlock", "c": [[S("a")]]}],
                                                                                            [Pa(S("a"), LB, S("b")), Pa(S("c"))], [Pa({"t": "Emph", "c": [S("a"), LB]})])])], "latex", []),
        # A cell with no width writes display math as inline math, also in a minipage of a table in it.
        ("display_math_in_a_table_in_a_cell_with_no_width", [table([spec()], [], [row(cell([table([spec(width=W(0.4))], [], [row(cell(blocks))])]))
                                                                                  for blocks in ([{"t": "Header", "c": [2, A(), [S("a"), DM]]}], [Pa(S("a"), DM), Div(A(), [])])])], "latex", []),
        # A note anywhere in a caption, also in the alternative text of an image or in a citation, gives a short caption.
        ("short_captions_for_notes_out_of_sight", [F([Img(A(), [Note()], "a.png"), S("x")], Pl(S("b"))), F([S("x"), CiteNote([S("c")], [S("s"), Note(Pa(S("q")))])], Pl(S("b"))),
                                                   table([spec()], [], [row(cell([Pl(S("c"))]))], caption=[Pl(Lk("u", Img(A(), [S("a"), Note(Pa(S("q")))], "a.png")))])], "latex", []),
        # A figure that gives its table or its subfigures in the place of a float starts a new line, also in a note or a cell.
        ("figures_with_tables_start_a_line", [Pl(Note(figure)) for figure in TABLE_FIGURES] + [table([spec(), spec()], [], [row(cell([Pl(S("a"))]), cell([figure])) for figure in TABLE_FIGURES])], "latex", []),
        # A table anywhere in the body of a figure, also in a note, takes the place of the float.
        ("figures_with_tables_in_their_blocks", [F([S("cap")], Div(A(), [TABLE])), F([S("cap")], Pl(S("x")), {"t": "BlockQuote", "c": [TABLE]}),
                                                 F([S("cap")], Pl(S("x"), Note(TABLE))), F([S("c"), Note(TABLE)], Pl(S("x")))], "latex", []),
    ],
    "tables": [
        # The note of a heading in a repeated head is an empty group, so it stays in the short form and the contents line.
        ("headings_with_notes_in_a_repeated_head", [table([spec(width=W(0.3))] * 3, [row(*[cell([h]) for h in (
            {"t": "Header", "c": [2, A("", ["unnumbered"]), [{"t": "Link", "c": [A("k"), [S("l"), Note(Pa(S("n")))], ["#i", ""]]}]]},
            {"t": "Header", "c": [2, A(), [S("a"), Note(Pa(S("n"))), S("b")]]},
            {"t": "Header", "c": [2, A("", ["unnumbered"]), [S("a"), Note(Pa(S("n")))]]})])], [], caption=[Pl(S("o"))])], "latex", []),
        # A table has a caption when its long caption has inlines or the table has an identifier. A short caption alone gives none.
        ("tables_with_empty_captions", [TABLE | {"c": [A(ident), [short, long]] + TABLE["c"][2:]} for ident, short, long in (
            ("", None, [Pl()]), ("", None, [Pa()]), ("", [S("s")], [Pl()]), ("", [S("s")], []), ("", [], []), ("t", [S("s")], [Pl()]), ("", None, [Pl(SP)]))], "latex", []),
        # A note in the repeated head of a table is an empty group, so a caption there has no short form.
        ("captions_with_notes_in_a_repeated_head", [table([spec()], [row(cell([captioned("x")]))], [row(cell([Pl(S("c"))]))], caption=[Pl(S("o"))]),
                                                    table([spec()], [row(cell([table([spec()], [], [row(cell([Pl(S("c"))]))], caption=[Pl(Img(A(), [Note()], "a.png"))])]))], [], caption=[Pl(S("o"))])], "latex", []),
        # Empty sized table header cell.
        ("empty_sized_header_cell", [table([spec(width=W(1))], [row(cell([]))], [row(cell([Pl(S("x"))]))])], "latex", []),
        # Cell overflowing past the last column.
        ("cell_after_the_last_column", [table([spec(), spec()], [], [row(cell([Pl(S("x"))], cs=2), cell([{"t": "BulletList", "c": [[Pl(S("hidden"))]]}]))])], "latex", []),
        # Narrow column wrap at row end.
        ("row_end_at_narrow_width", [table([spec()], [], [row(cell([Pl(S("x"))]))], caption=[Pl(S("cap"))])], "latex", ["--columns=1"]),
        ("code_in_table_caption", [table([spec()], [], [row(cell([Pl(S("x"))]))], caption=[Pl(Code("c"))])], "latex", []),
        # Sized table cells with embedded or trailing line breaks.
        ("sized_cell_with_line_break", [table([spec("AlignLeft", W(0.5)), spec("AlignLeft", W(0.5))], [], [row(cell([Pl(S("a"), LB, S("b"))]), cell([Pl(S("x"))]))])], "latex", []),
        ("sized_cell_ends_with_line_break", [table([spec("AlignLeft", W(0.5))], [], [row(cell([Pl(S("a"), LB)]))])], "latex", []),
        # Table with identifier and no caption.
        ("table_with_identifier_and_no_caption", [table([spec()], [], [row(cell([Pl(S("1"))]))], attr=A("tid", ["c"], [["k", "v"]]))], "latex", []),
        ("display_math_in_table_cell", [table([spec()], [], [row(cell([Pl({"t": "Math", "c": [{"t": "DisplayMath"}, "x"]})]))])], "latex", []),
        ("figure_with_only_a_table", [{"t": "Figure", "c": [A(), [None, [Pl(S("c"))]], [table([spec()], [], [row(cell([Pl(S("x"))]))])]]}], "latex", []),
        ("table_without_column_specs", [table([], [], [row(cell([Pl(S("x"))]))])], "latex", []),
        ("code_block_in_cell", [table([spec()], [], [row(cell([CodeBlock("c")]))])], "latex", []),
        ("figure_with_a_table_and_more", [{"t": "Figure", "c": [A("f"), [None, []], [{"t": "HorizontalRule"}, table([spec()], [], [row(cell([Pl(S("x"))]))]), Pa(S("z"))]]}], "latex", []),
        ("figure_in_minipage_cell", [table([spec(width=W(0.5))], [], [row(cell([{"t": "Figure", "c": [A("fid"), [None, [Pl(S("cap"))]], [Pl(S("x"))]]}]))])], "latex", []),
        ("table_with_empty_head_row", [table([], [[A(), []]], [])], "latex", []),
        ("strut_after_a_quote_in_a_cell", [table([spec(width=W(0.5))], [], [row(cell([Pl(S("a"), LB, S("b")), {"t": "BlockQuote", "c": [Pa(S("q"))]}]))])], "latex", []),
        ("display_math_in_a_sized_cell", [table([spec(width=W(0.5))], [], [row(cell([Pl({"t": "Emph", "c": [{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}]})]))])], "latex", []),
        ("line_break_in_emphasis_in_a_cell", [table([spec(), spec()], [], [row(cell([Pl(S("a"), {"t": "Emph", "c": [S("b"), SP, LB, S("c")]})]), cell([Pl(S("d"))]))])], "latex", []),
        ("table_of_contents_entry_without_links", [H(1, "x", A("h", ["unnumbered"])), {"t": "Header", "c": [1, A("g", ["unnumbered"]), [{"t": "Link", "c": [A(), [S("L")], ["http://x", ""]]}]]}], "latex", []),
        # The notes of a table wait in one queue. A table in a note writes the notes before it,
        # and the note goes back to its place in the queue, or to the end when the queue is shorter.
        ("tables_in_notes_in_a_table", [table([spec()] * len(cells), [], [row(*[cell(blocks) for blocks in cells])]) for cells in QUEUES], "latex", []),
        ("two_notes_in_a_table_cell", [table([spec()], [], [row(cell([Pl(S("a"), {"t": "Note", "c": [Pa(S("one"))]}, {"t": "Note", "c": [Pa(S("two"))]})]))])], "latex", []),
        ("line_break_in_strong_in_a_sized_cell", [table([spec(width=W(0.5))], [row(cell([Pl({"t": "Strong", "c": [S("h"), LB, S("i")]})]))], [row(cell([Pl({"t": "Strong", "c": [S("a"), LB, S("b")]})]))])], "latex", []),
        ("line_break_at_the_end_of_a_cell", [table([spec(), spec()], [], [row(cell([Pl(S("a"), {"t": "Strikeout", "c": [S("b"), SP, LB]})]), cell([Pl(S("c"), SP, LB)]))])], "latex", []),
        ("note_in_a_repeated_table_head", [table([spec()], [row(cell([Pl(S("h"), {"t": "Note", "c": [Pa(S("n"))]})]))], [row(cell([Pl(S("x"))]))], caption=[Pl(S("cap"))])], "latex", []),
        ("line_break_in_an_image_description_in_a_cell", [table([spec(), spec()], [], [row(cell([Pl(Img(A(), [LB, S("a")], "a.png"))]), cell([Pl(S("w"))]))])], "latex", []),
        # I-LATEX-09: a line break in a note in a cell makes the cell complex.
        ("line_break_in_a_note_in_a_cell", [table([spec()], [], [row(cell([Pl({"t": "Note", "c": [Pa(LB, S("x"))]})]))])], "latex", []),
        ("line_break_in_a_list_in_a_note_in_a_sized_cell", [table([spec(width=W(0.5))], [], [row(cell([Pl({"t": "Note", "c": [{"t": "BulletList", "c": [[Pl(S("x"), LB, S("y"))]]}]})]))])], "latex", []),
        # In a cell with no width, a run of line breaks gives one break between two boxes.
        ("line_breaks_in_a_row_in_a_cell_with_no_width", [table([spec("AlignLeft")], [], [row(cell([Pl(S("x"), LB, LB, S("y"))])), row(cell([Pl(LB, LB, LB, S("y"), LB, S("z"))])), row(cell([Pl(S("w"), {"t": "Quoted", "c": [{"t": "SingleQuote"}, [LB, LB, S("y")]]})]))])], "latex", []),
        # A line break anywhere in a minipage cell gives a strut at its end.
        ("strut_after_a_line_break_in_blocks_of_a_minipage_cell", [table([spec(width=W(0.5))], [], [row(cell(blocks)) for blocks in [[{"t": "BulletList", "c": [[Pa(S("x"), LB, S("y"))]]}], [{"t": "BlockQuote", "c": [Pa(S("x"), LB, S("y"))]}], [DL(([LB], []))], [{"t": "Header", "c": [1, A(), [S("x"), LB, S("y")]]}], [F([S("a"), LB, S("b")], Pa(S("x")))], [{"t": "LineBlock", "c": [[S("x")], [S("y")]]}]]])], "latex", []),
        # The breaks between the lines of a line block are not boxes in a cell with no width.
        ("line_blocks_in_a_cell_with_no_width", [table([spec()], [], [row(cell(blocks)) for blocks in [[{"t": "LineBlock", "c": [[S("x")], [S("y")]]}], [{"t": "LineBlock", "c": [[Code("c")], []]}], [{"t": "LineBlock", "c": [[{"t": "Emph", "c": [S("a"), LB, S("b")]}], [S("y")]]}], [{"t": "LineBlock", "c": [[], [S("y")]]}], [OL(2, "Decimal", "Period", [[{"t": "LineBlock", "c": [[{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}], []]}]])]]])], "latex", []),
        # Display math in a cell is inline math, also in a command of the soul package.
        ("display_math_in_soul_commands_in_cells", [table([spec(), spec(width=W(0.5))], [], [row(cell([Pl({"t": "Underline", "c": [{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}]})]), cell([Pl({"t": "Strikeout", "c": [{"t": "Math", "c": [{"t": "DisplayMath"}, "y"]}]})]))])], "latex", []),
        # The column lines of a sized table take the indentation of a list item.
        ("sized_table_in_a_list", [{"t": "BulletList", "c": [[OL(1, "Decimal", "Period", [[table([spec("AlignCenter", W(0.5)), spec("AlignRight", W(0.5))], [], [row(cell([Pl(S("a"))]), cell([Pl(S("b"))]))])]])]]}], "latex", []),
    ],
    "beamer": [
        # Beamer table caption positioned below the table.
        ("beamer_table_caption_below", [table([spec()], [], [row(cell([Pl(S("x"))]))], caption=[Pl(S("cap"))])], "beamer", ["--table-caption-position=below"]),
        # A `columns` or a `column` class of a heading puts its section, its frame contents or its block in that environment.
        ("beamer_column_headings_above_the_slide_level", md("::: {#x}\n# A {#y .column}\n\n## B\n\ntext\n:::\n\n::: {#p}\n# C {#q .notes .column}\n\n## D\n\ntext\n:::\n\n"
                                                           "::: {#t lang=de}\n# G {#u .columns}\n\n## H\n\ntext\n:::\n\n# I {.column width=2cm align=bottom}\n\n## J {.columns align=center totalwidth=8em .onlytextwidth}\n\ntext\n"), "beamer", []),
        ("beamer_column_headings_of_frames_and_blocks", md("# A\n\n## B {.columns lang=de}\n\ntext\n\n## C {.column .notes}\n\ntext\n\n## E\n\n### F {.column}\n\ntext\n\n### G {.columns .alert .notes}\n\ntext\n"), "beamer", []),
        ("beamer_column_heading_with_a_frame_of_its_own", md("# A {.column lang=de}\n\ntext\n\n## B\n\nmore\n\n# C {.columns .notes}\n\nt2\n\n---\n\nt3\n"), "beamer", ["--slide-level=2"]),
        ("beamer_lone_column_heading", [H(3, "C", A("", ["column"]))], "beamer", []),
        ("beamer_divs_with_notes_and_columns", [Div(A("", ["columns", "column"]), [Pa(S("x"))]), Div(A("", ["columns", "notes"]), [Pa(S("y"))]), Div(A("", ["notes", "column"]), [Pa(S("z"))])], "beamer", []),
        # Beamer keeps a note that is not one paragraph in its emphasis command.
        ("beamer_notes_in_emphasis", [Pa({"t": "Strikeout", "c": [S("a"), Note(OL(1, "Decimal", "OneParen", [[Pl(S("i"))]])), S("b")]}),
                                      Pa({"t": "Strong", "c": [S("a"), {"t": "Emph", "c": [S("c"), Note(Pa(S("x")), Pa(S("y")))]}, S("b")]}),
                                      Pa({"t": "Underline", "c": [Note(OL(1, "Decimal", "OneParen", [[Pl(S("i"))]]))]})], "beamer", []),
        # An incremental class on a section holds its title and its slides. A div of headings in it changes nothing.
        ("beamer_incremental_sections", md("::: {.incremental}\n# S\n\n## F\n\n- a\n- b\n:::\n\n# T {.incremental}\n\n## G\n\n- c\n- d\n\n"
                                           "# U {.incremental #u}\n\n::: nonincremental\n## H\n\n- e\n- f\n:::\n")
                                        + [{"t": "Header", "c": [1, A("", ["incremental"]), [S("s"), Note({"t": "BulletList", "c": [[Pl(S("x"))], [Pl(S("y"))]]})]]}], "beamer", ["--slide-level=2"]),
        # Beamer section frame options and fragile attributes.
        ("beamer_section_frame_options", [H(1, "A", A("", ["allowframebreaks"])), Pa(S("x"))], "beamer", ["--slide-level=2"]),
        ("beamer_section_frame_fragile", [H(1, "A", A("", ["shrink"])), Pa(Code("c"))], "beamer", ["--slide-level=3"]),
        ("beamer_fragile_attribute", [H(1, "A", A("", [], [["fragile", "singleslide"]])), Pa(S("x"))], "beamer", []),
        # Beamer columns and column alignment attributes.
        ("beamer_column_align", [H(1, "A"), Div(A("", ["columns"], [["align", "top"]]), [Div(A("", ["column"], [["align", "top"]]), [Pa(S("l"))]), Div(A("", ["column"], [["align", "bottom"], ["width", "3cm"]]), [Pa(S("r"))])])], "beamer", []),
        ("beamer_columns_unknown_align", [H(1, "A"), Div(A("", ["columns"], [["align", "weird"]]), [Div(A("", ["column"], [["align", "center"]]), [Pa(S("l"))])])], "beamer", []),
        # Beamer heading inside a plain div.
        ("beamer_heading_in_div", [Div(A("", ["x"]), [H(1, "A"), Pa(S("x"))])], "beamer", []),
        # Beamer top-level part and chapter divisions.
        ("beamer_part_division", [H(1, "a"), H(2, "b"), H(3, "c"), H(4, "d"), H(5, "e"), H(6, "f")], "beamer", ["--top-level-division=part"]),
        ("beamer_chapter_division", [H(1, "a"), H(2, "b"), H(3, "c"), H(4, "d"), H(5, "e"), H(6, "f")], "beamer", ["--top-level-division=chapter"]),
        ("beamer_minimum_heading_level", [H(1, "A"), Pa(S("x")), H(-9223372036854775808, "B"), Pa(S("y"))], "beamer", []),
        # Random AST signature regressions (batch 2b).
        ("beamer_code_in_image_description_is_fragile", [Pa(Img(A(), [Code("c")], "a.png"))], "beamer", []),
        ("beamer_quote_with_definition_list_is_incremental", [{"t": "BlockQuote", "c": [{"t": "DefinitionList", "c": [[[S("t")], [[Pl(S("d"))]]]]}]}], "beamer", []),
        ("beamer_note_in_note", [Pa(S("a"), {"t": "Note", "c": [Pa(S("x"), {"t": "Note", "c": [Pa(S("in"))]})]})], "beamer", []),
        ("beamer_notes_div_has_no_anchor", [Div(A("n", ["notes"]), [Pa(S("word"), SP)])], "beamer", []),
        ("beamer_note_in_an_incremental_list", [H(2, "S"), {"t": "BlockQuote", "c": [{"t": "BulletList", "c": [[Pl(S("a"), {"t": "Note", "c": [Pa(S("n"))]})]]}]}], "beamer", []),
        ("beamer_frame_title_starts_with_a_line_break", [{"t": "Header", "c": [2, A(), [SP, LB, S("x")]]}, Pa(S("y"))], "beamer", []),
        # I-LATEX-09: a div that starts with a heading is the section of that heading in Beamer.
        ("beamer_section_div_attributes", [Div(A("d", ["shrink"], [["label", "L"]]), [H(1, "T", A("hid", ["plain"], [["label", "M"]])), Pa(S("x"))])], "beamer", []),
        ("beamer_section_div_with_a_subsection", [Div(A("d"), [H(1, "T"), H(2, "U"), Pa(S("x"))])], "beamer", []),
        ("beamer_section_div_after_a_frame", [H(1, "T"), Pa(S("a")), Div(A("d"), [H(1, "T"), Pa(S("x"))])], "beamer", []),
        # I-LATEX-09: code in a note in an image description makes a frame fragile.
        ("beamer_code_in_a_note_in_an_image_description", [H(1, "T"), Pa(Img(A(), [{"t": "Note", "c": [Pa(Img(A(), [Code("c")], "b.png"))]}], "a.png"))], "beamer", []),
        ("beamer_code_block_in_a_note_in_an_image_description", [H(1, "T"), Pa(Img(A(), [{"t": "Note", "c": [CodeBlock("c")]}], "a.png"))], "beamer", []),
        # I-LATEX-09: a div that holds headings and is not a section keeps its anchor and its sections.
        ("beamer_div_with_two_sections", [Div(A("d"), [H(1, "T"), Pa(S("x")), H(1, "U"), Pa(S("y"))]), Pa(S("z"))], "beamer", []),
        ("beamer_div_with_a_paragraph_before_a_section", [Div(A("d"), [Pa(S("a")), H(1, "T"), Pa(S("x"))])], "beamer", []),
        ("beamer_div_after_a_frame", [H(1, "S"), Pa(S("s")), Div(A("d"), [Pa(S("a")), H(1, "T"), Pa(S("x"))])], "beamer", []),
        ("beamer_div_starts_below_the_slide_level", [Div(A("d"), [H(2, "T"), H(1, "U"), Pa(S("x"))])], "beamer", []),
        ("beamer_blocks_after_a_div_in_a_section", [H(1, "S"), H(2, "R"), Pa(S("s")), Div(A("d"), [H(2, "T"), Pa(S("x")), H(2, "U"), Pa(S("y"))]), Pa(S("z"))], "beamer", []),
        ("beamer_rule_in_a_div_is_a_block", [Div(A("d"), [H(1, "T"), Pa(S("x")), {"t": "HorizontalRule"}, Pa(S("w")), H(1, "U"), Pa(S("y"))])], "beamer", []),
        # I-LATEX-09: the slide level looks at each list of blocks; a section div ends with the div.
        ("beamer_heading_at_the_end_of_a_div", [Div(A(), [Pa(S("a")), H(2, "B")]), Pa(S("y")), H(3, "C"), Pa(S("z"))], "beamer", []),
        ("beamer_heading_in_a_block_quote", [{"t": "BlockQuote", "c": [H(1, "A"), Pa(S("x"))]}, H(2, "B"), Pa(S("y"))], "beamer", []),
        ("beamer_blocks_after_a_section_div", [Div(A("d"), [H(1, "T"), Pa(S("x"))]), Pa(S("z"))], "beamer", []),
        ("beamer_code_after_a_section_div", [Div(A(), [H(2, "B")]), CodeBlock("c")], "beamer", []),
        # The class `onlytextwidth` on a Beamer columns div.
        ("beamer_columns_only_text_width", [H(2, "S"), Div(A("", ["columns", "onlytextwidth"], [["totalwidth", "5cm"]]), [Div(A("", ["column"]), [Pa(S("a"))])])], "beamer", []),
        # Language and direction attributes on a Beamer section div.
        ("beamer_language_of_a_section_div", [Div(A("", [], [["lang", "fr"]]), [H(1, "x"), Pa(S("x"))])], "beamer", []),
        ("beamer_direction_of_a_slide_div", [Div(A("", [], [["lang", "fr"], ["dir", "rtl"]]), [H(2, "x"), Pa(S("x"))])], "beamer", []),
        ("beamer_language_of_a_section_above_slides", [Div(A("", [], [["lang", "fr"]]), [H(1, "S"), H(2, "x"), Pa(S("x"))])], "beamer", []),
        ("beamer_language_of_a_block", [H(1, "S"), Div(A("", [], [["lang", "fr"]]), [H(3, "x"), Pa(S("x"))])], "beamer", []),
        # Headings inside Beamer divs (I-LATEX-09).
        ("beamer_notes_div_with_a_heading", [Div(A("", ["notes"]), [Pa(S("x")), H(1, "x")])], "beamer", []),
        ("beamer_nested_divs_with_a_section", [Div(A(), [Div(A(), [H(1, "x"), Pa(S("x"))])])], "beamer", []),
        ("beamer_heading_in_a_column", [H(2, "Slide"), Div(A("", ["columns"]), [Div(A("", ["column"]), [H(3, "Left"), Pa(S("text"))])])], "beamer", []),
        ("beamer_slide_in_a_column", [H(2, "Slide"), Div(A("", ["columns"]), [Div(A("", ["column"]), [H(2, "Left"), Pa(S("text"))])])], "beamer", []),
        ("beamer_section_div_with_two_identifiers", [Div(A("sec-a", ["c"]), [H(1, "Div section", A("div-section")), Pa(S("Text."))])], "beamer", ["--slide-level=2"]),
        ("beamer_div_of_two_slides_under_a_section", [H(1, "A"), Div(A("d1"), [H(2, "B"), Pa(S("x")), H(2, "C"), Pa(S("y"))]), Div(A("d2"), [Pa(S("Text."))])], "beamer", ["--slide-level=2"]),
        ("beamer_notes_div_with_a_slide_heading", [H(2, "S"), Pa(S("x")), Div(A("", ["notes"]), [H(2, "N"), Pa(S("text"))])], "beamer", ["--slide-level=3"]),
        # I-LATEX-06: a rule before a section div opens an empty frame, as it does before any block but a slide heading.
        ("beamer_rule_before_a_section_div", [{"t": "HorizontalRule"}, Div(A(), [H(2, "E"), Pa(S("z"))])], "beamer", []),
        ("beamer_rule_in_a_slide_before_a_section_div", [H(2, "S"), Pa(S("x")), {"t": "HorizontalRule"}, Div(A("d"), [H(2, "E"), Pa(S("z"))])], "beamer", []),
        ("beamer_heading_language_in_a_list_and_a_quote", [H(2, "S"), {"t": "BulletList", "c": [[H(3, "T", A("", [], [["lang", "fr"]])), Pa(S("x"))]]}, {"t": "BlockQuote", "c": [H(3, "Q", A("", [], [["dir", "rtl"]]))]}], "beamer", []),
        # A frame renders its title before its contents. A frame and a section title write the pending notes after them.
        ("beamer_notes_in_notes_in_frame_and_section_titles", [{"t": "Header", "c": [1, A(), [S("s"), Note(Pa(S("x"), Note(Pa(S("ns")))))]]}, H(2, "f"), Pa(S("p")), {"t": "Header", "c": [2, A(), [S("t"), Note(Pa(S("x"), Note(Pa(S("nt")))))]]}, Pa(S("body")), {"t": "Header", "c": [2, A(), [S("u"), Note(Pa(S("x"), Note(Pa(S("nu")))))]]}, Fig("c"), {"t": "Header", "c": [2, A(), [S("w"), Note(Pa(S("x"), Note(Pa(S("nw")))))]]}], "beamer", []),
        # I-LATEX-09: a section title and a block title start a line, so a line break after code gets a strut.
        ("beamer_line_break_after_code_in_section_and_block_titles", [Pa(S("w")), {"t": "Header", "c": [1, A(), [Code("x"), SP, LB, S("a")]]}, H(2, "s"), Pa(S("p")), {"t": "Header", "c": [3, A(), [Code("x"), SP, LB, S("b")]]}, Pa(S("q"))], "beamer", []),
    ],
    "bibliography": [
        ("natbib_without_citations", [Pa({"t": "Cite", "c": [[], [S("x")]]})], "latex", ["--natbib"]),
        # Bibliography div placement and natbib/biblatex forms.
        ("empty_refs_div", [Pa(S("x")), Div(A("refs"), [])], "latex", []),
        ("empty_refs_div_with_natbib", [Pa(S("x")), Div(A("refs"), [])], "latex", ["--natbib"]),
        ("full_refs_div_with_biblatex", [Pa(S("x")), Div(A("refs"), [Pa(S("y"))])], "latex", ["--biblatex"]),
        ("last_empty_section_with_natbib", [Pa(S("a")), H(1, "References")], "latex", ["--natbib"]),
        ("last_section_with_refs_with_biblatex", [Pa(S("a")), H(1, "Other"), Div(A("refs"), [])], "beamer", ["--biblatex"]),
        ("refs_div_between_sections_with_natbib", [H(1, "Refs"), Div(A("refs"), []), H(1, "After"), Pa(S("y"))], "latex", ["--natbib"]),
        ("last_subsection_stays_with_natbib", [Pa(S("a")), H(2, "R")], "latex", ["--natbib"]),
        ("nested_refs_div_stays_with_natbib", [Div(A(), [Div(A("refs"), [])])], "latex", ["--natbib"]),
        # Citation suffixes with biblatex and natbib (I-LATEX-03).
        ("biblatex_suffix_of_spaces", [Pa(Cite([SP, SP, S("x")]))], "latex", ["--biblatex"]),
        ("biblatex_page_label_after_spaces", [Pa(Cite([SP, SP, S("p."), SP, SP, S("4")]))], "latex", ["--biblatex"]),
        ("natbib_suffix_with_a_brace_after_the_comma", [Pa(Cite([S(",{}"), SP, S("x")]))], "latex", ["--natbib"]),
        ("biblatex_emphasized_locators", [Pa(Cite([S(","), SP, {"t": "Emph", "c": [S("4")]}, S(","), SP, {"t": "Strong", "c": [{"t": "Emph", "c": [S("p. 5")]}]}, SP, {"t": "Emph", "c": [S("x")]}]))], "latex", ["--biblatex"]),
        ("biblatex_emphasis_without_a_number", [Pa(Cite([S(","), SP, {"t": "Emph", "c": [S("iv")]}]))], "latex", ["--biblatex"]),
        # Additional Babel language names (I-LATEX-05).
        ("babel_names_of_five_languages", [Pa(*[{"t": "Span", "c": [A("", [], [["lang", tag]]), [S("x")]]} for tag in ("as", "gu", "ie", "or", "ti")])], "latex", []),
        ("babel_name_of_geez", [Pa({"t": "Span", "c": [A("", [], [["lang", "gez"]]), [S("x")]]})], "latex", []),
        # A link to a bibliography entry inside a citation renders as `\citeproc`,
        # including when nested or in a note; other links stay `\hyperref`.
        ("citeproc_links_inside_citations", [Pa(S("x"), Lk("#ref-a", S("o")),
            {"t": "Cite", "c": [[{"citationId": "a", "citationPrefix": [], "citationSuffix": [],
                                  "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 1,
                                  "citationHash": 0}],
                                [S("("), {"t": "Emph", "c": [Lk("#ref-a_b", S("Doe"))]}, Lk("#x", S("y")), S(")")]]},
            {"t": "Note", "c": [Pa({"t": "Cite", "c": [[], [Lk("#ref-q", S("n"))]]})]})], "latex", []),
        ("citeproc_links_inside_citations_in_beamer", [Pa({"t": "Cite", "c": [[], [Lk("#ref-a", S("w")), Lk("#x", S("v"))]]})], "beamer", []),
    ],
    "data_uri_images": [
        (f"data_uri_{name}_{fmt}", md(text), fmt, flags)
        for name, text, flags in DATA_URI_CASES for fmt in ("latex", "beamer")
    ],
}

def nested_lists():
    item = [Pl(S("x"))]
    for _ in range(7):
        item = [Pl(S("x")), OL(1, "LowerAlpha", "OneParen", [item])]
    return item[1:]

FLAGS = {
    "--listings": "options.listings = true;",
    "--columns=1": "options.columns = 1;",
    "--table-caption-position=below": "options.table_caption_position = CaptionPosition::CaptionBelow;",
    "--syntax-highlighting=none": "options.highlight_style = None;",
    "--slide-level=2": "options.slide_level = Some(2);",
    "--slide-level=3": "options.slide_level = Some(3);",
    "--top-level-division=part": "options.top_level_division = TopLevelDivision::TopLevelPart;",
    "--top-level-division=chapter": "options.top_level_division = TopLevelDivision::TopLevelChapter;",
    "--natbib": "options.cite_method = CiteMethod::Natbib;",
    "--biblatex": "options.cite_method = CiteMethod::Biblatex;",
    "--template=graphics": "options.template = Template::compile(\"t\", GRAPHICS_TEMPLATE, 16, &mut |_| Err::<String, ()>(())).ok();",
}

GRAPHICS_TEMPLATE = "$graphics$\n$body$"

TESTS = Path(__file__).resolve().parent.parent / "tests"

ROOT = """//! Review findings as tests, with oracle output from `tools/regressions.py`.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use weavon_ast::json::from_json;
use weavon_core::{
    CaptionPosition, CiteMethod, Context, FormatSpec, TopLevelDivision, WriterOptions,
};
use weavon_templates::Template;

const GRAPHICS_TEMPLATE: &str = "$graphics$\\n$body$";

fn render(input: &str, format: &str, set: impl FnOnce(&mut WriterOptions)) -> String {
    let doc = from_json(input).unwrap();
    let spec = FormatSpec::parse(format);
    let mut options = WriterOptions::default();
    options.extensions = spec.extensions().unwrap();
    set(&mut options);
    let mut context = Context::pure();
    let text = if spec.name == "beamer" {
        weavon_latex::write_beamer(&doc, &options, &mut context)
    } else {
        weavon_latex::write_latex(&doc, &options, &mut context)
    };
    let mut text = text.unwrap();
    if text.ends_with('\\n') {
        text.pop();
    }
    text.into_string()
}
"""

def test(name, blocks, fmt, flags):
    if blocks is None:
        blocks = nested_lists()
    doc = json.dumps({"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": blocks})
    with tempfile.NamedTemporaryFile("w", suffix=".tex") as template:
        template.write(GRAPHICS_TEMPLATE)
        template.flush()
        args = [f"--template={template.name}" if flag == "--template=graphics" else flag for flag in flags]
        result = subprocess.run([ORACLE, "-f", "json", "-t", fmt, *args], input=doc,
                                capture_output=True, text=True, check=True, timeout=60)
    expected = result.stdout[:-1] if result.stdout.endswith("\n") else result.stdout
    setter = " ".join(FLAGS[flag] for flag in flags)
    return (f"\n#[test]\nfn {name}() {{\n"
            f"    let input = r###\"{doc}\"###;\n"
            f"    let expected = r###\"{expected}\"###;\n"
            f"    assert_eq!(render(input, \"{fmt}\", |options| {{ let _ = &options; {setter} }}), expected);\n}}\n")

def main():
    files = {TESTS / "regressions.rs": ROOT + "".join(
        f'\n#[path = "regressions/{subject}.rs"]\nmod {subject};' for subject in sorted(CASES)) + "\n"}
    for subject, cases in CASES.items():
        files[TESTS / "regressions" / f"{subject}.rs"] = "use super::*;\n" + "".join(test(*case) for case in cases)
    (TESTS / "regressions").mkdir(exist_ok=True)
    for path, text in files.items():
        path.write_text(text, encoding="utf-8")
    subprocess.run(["rustfmt", "--edition", "2024", *map(str, files)], check=True)

main()
