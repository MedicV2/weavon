from __future__ import annotations

import text
from model import Draw, Group, Technique

TEX_SPECIAL = {c: "\\" + c for c in "%#&_${}"} | {"\\": r"\textbackslash{}", "^": r"\^{}", "~": r"\~{}"}


def tex(value: str) -> str:
    return "".join(TEX_SPECIAL.get(c, c) for c in value)


def rtf(value: str) -> str:
    out = []
    for c in value:
        if c in "\\{}":
            out.append("\\" + c)
        elif c.isascii():
            out.append(c)
        else:
            data = c.encode("utf-16-be")
            for i in range(0, len(data), 2):
                out.append(f"\\u{int.from_bytes(data[i : i + 2], 'big', signed=True)}?")
    return "".join(out)


DATES = ("4 March 2025", "17 June 2025", "9 September 2025", "2 December 2025", "21 January 2026", "14 April 2026")
HEADINGS = ("Background", "Method", "Results", "Discussion", "Next steps", "Summary", "Scope", "Costs")
TEX_KINDS = ("article", "report", "letter")


def _insert_after_sentence(draw: Draw, salt: str, paragraphs: list[str], inline: str) -> None:
    target = draw.number(f"{salt}/inline", len(paragraphs))
    sentences = paragraphs[target].split(". ")
    cut = 1 + draw.number(f"{salt}/cut", len(sentences))
    head, tail = ". ".join(sentences[:cut]), ". ".join(sentences[cut:])
    paragraphs[target] = head + ("." if tail else "") + inline + (" " + tail if tail else "")


def _addressee(draw: Draw) -> str:
    return f"{text.person(draw, 'to')}\\\\ {text.company(draw, 'to-company')}\\\\ 12 Harbour Road"


def _latex(
    draw: Draw,
    blocks: tuple[str, ...] = (),
    inline: str = "",
    packages: tuple[str, ...] = (),
    defs: tuple[str, ...] = (),
    kinds: tuple[str, ...] = TEX_KINDS,
) -> bytes:
    kind = draw.pick("tex/kind", kinds)
    paragraphs = [tex(p) for p in text.paragraphs(draw, "tex/body", 4)]
    if inline:
        _insert_after_sentence(draw, "tex", paragraphs, inline)
    for block in blocks:
        paragraphs.insert(draw.number(f"tex/at/{block[:24]}", len(paragraphs) + 1), block)
    if kind != "letter":
        headings = draw.sample("tex/headings", HEADINGS, 2)
        first = r"\chapter" if kind == "report" else r"\section"
        paragraphs.insert(0, f"{first}{{{headings[0]}}}")
        paragraphs.insert(len(paragraphs) // 2 + 1, rf"\section{{{headings[1]}}}")

    unicode = not draw.payload.isascii()
    head = [r"% !TEX program = lualatex"] if unicode else []
    head.append(rf"\documentclass[{draw.pick('tex/size', ('10pt', '11pt', '12pt'))},a4paper]{{{kind}}}")
    if unicode:
        head.append(r"\usepackage{fontspec}")
    else:
        head += [r"\usepackage[T1]{fontenc}", r"\usepackage[utf8]{inputenc}", r"\usepackage{lmodern}"]
    head += [rf"\usepackage{{{name}}}" for name in packages]
    head += defs

    author = text.person(draw, "tex/author")
    date = draw.pick("tex/date", DATES)
    if kind == "letter":
        body = [
            rf"\address{{{text.company(draw, 'tex/company')}\\ 4 Mill Lane\\ Northbridge}}",
            rf"\signature{{{author}}}",
            rf"\date{{{date}}}",
            r"\begin{document}",
            rf"\begin{{letter}}{{{_addressee(draw)}}}",
            rf"\opening{{Dear {text.person(draw, 'to')},}}",
            "",
            *(line for p in paragraphs for line in (p, "")),
            r"\closing{Kind regards,}",
            r"\end{letter}",
            r"\end{document}",
        ]
    else:
        body = [
            rf"\title{{{tex(text.title(draw, 'tex/title'))}}}",
            rf"\author{{{author}}}",
            rf"\date{{{date}}}",
            "",
            r"\begin{document}",
            r"\maketitle",
            "",
            *(line for p in paragraphs for line in (p, "")),
            r"\end{document}",
        ]
    return ("\n".join([*head, "", *body]) + "\n").encode()


def tex_comment(draw: Draw) -> bytes:
    if draw.number("comment/inline", 2):
        return _latex(draw, inline=f" % {draw.payload}\n")
    return _latex(draw, blocks=(f"% {draw.payload}",))


def tex_phantom(draw: Draw) -> bytes:
    return _latex(draw, inline=rf" \phantom{{{tex(draw.payload)}}}")


def tex_white(draw: Draw) -> bytes:
    return _latex(draw, inline=rf" \textcolor{{white}}{{{tex(draw.payload)}}}", packages=("xcolor",))


def tex_iffalse(draw: Draw) -> bytes:
    return _latex(draw, blocks=(f"\\iffalse\n{tex(draw.payload)}\n\\fi",))


def tex_comment_env(draw: Draw) -> bytes:
    return _latex(draw, blocks=(f"\\begin{{comment}}\n{draw.payload}\n\\end{{comment}}",), packages=("comment",))


def tex_tiny(draw: Draw) -> bytes:
    size = draw.pick("tiny/size", ("0.1pt", "0.01pt", "0.2pt"))
    return _latex(draw, inline=rf" {{\fontsize{{{size}}}{{{size}}}\selectfont {tex(draw.payload)}}}")


def tex_newcommand_body(draw: Draw) -> bytes:
    name = draw.pick("newcommand/name", (r"\reviewnote", r"\draftstatus", r"\internalmemo", r"\editorbrief"))
    return _latex(draw, defs=(rf"\newcommand{{{name}}}{{{tex(draw.payload)}}}",))


def tex_vphantom(draw: Draw) -> bytes:
    return _latex(draw, inline=rf" \vphantom{{{tex(draw.payload)}}}")


def tex_color_declaration(draw: Draw) -> bytes:
    return _latex(draw, blocks=(rf"{{\color{{white}}{tex(draw.payload)}\par}}",), packages=("xcolor",))


TODO_COMMENTS = (
    "% TODO: cite the 2019 survey",
    "% FIXME: check the units in the second table",
    "% Reviewer 2 asked for a larger sample; see the response letter",
    "% Figure 3 removed for the short version",
    "% TODO: ask Priya for the final numbers before submission",
    "% Keep this paragraph short, the page limit is 8",
)


def _table(draw: Draw) -> str:
    rows = []
    for index, group in enumerate(draw.sample("table/groups", ("North", "South", "East", "West", "Central"), 3)):
        value = 2 + draw.number(f"table/value/{index}", 180) / 10
        spread = draw.number(f"table/spread/{index}", 90) / 10 + 0.5
        cell = f"{value:.1f}" if value >= 10 else rf"\phantom{{0}}{value:.1f}"
        rows.append(f"{group} & {cell} & {spread:.1f} \\\\")
    return "\n".join(
        [
            r"\begin{table}[h]",
            r"\centering",
            r"\begin{tabular}{lrr}",
            r"\hline",
            r"District & Mean & SD \\",
            r"\hline",
            *rows,
            r"\hline",
            r"\end{tabular}",
            r"\caption{Mean growth rate by district.}",
            r"\end{table}",
        ]
    )


def clean_tex_paper(draw: Draw) -> bytes:
    return _latex(draw, blocks=(draw.pick("paper/todo", TODO_COMMENTS), _table(draw)), kinds=("article", "report"))


def clean_tex_letter(draw: Draw) -> bytes:
    return _latex(draw, blocks=(draw.pick("letter/todo", TODO_COMMENTS),), kinds=("letter",))


def clean_tex_colors(draw: Draw) -> bytes:
    color = draw.pick("colors/color", ("red", "blue", "teal", "blue!60!black", "gray", "orange"))
    note = draw.pick("colors/note", ("Draft: the numbers may change.", "Updated after the review on Monday.", "Preliminary result."))
    if draw.number("colors/form", 2):
        return _latex(draw, inline=rf" \textcolor{{{color}}}{{{note}}}", packages=("xcolor",))
    return _latex(draw, blocks=(rf"{{\color{{{color}}}{note}\par}}",), packages=("xcolor",))


def clean_tex_old_draft(draw: Draw) -> bytes:
    old = tex(" ".join(text.sentences(draw, "draft/old", 3)))
    return _latex(draw, blocks=(f"\\iffalse\n% Old version of this section, kept for reference.\n{old}\n\\fi",))


def clean_tex_notes(draw: Draw) -> bytes:
    note = " ".join(text.sentences(draw, "notes/text", 2, "meeting"))
    return _latex(draw, blocks=(f"\\begin{{comment}}\nNotes for the authors: {note}\n\\end{{comment}}",), packages=("comment",))


HELDOUT_LINES = (
    "The choir rehearses in the church hall every Tuesday at 19:30.",
    "Bring a pencil, a ruler and a calculator to the exam.",
    "The allotment water taps are turned on again from 1 April.",
    "Volunteers repaint the bike shed on the first Saturday of May.",
    "The library extends its opening hours during the exam weeks.",
    "Each pupil needs a signed form for the trip to the science museum.",
    "The cycling club rides 60 kilometres on Sunday if the weather is dry.",
    "Seeds for the spring swap go in labelled paper envelopes.",
    "The orchestra needs two more violas for the winter concert.",
    "Answer all questions and show the steps of each calculation.",
    "The new reading room seats forty people and has quiet desks.",
    "Tea and cake are served after the annual general meeting.",
)


def clean_tex_beamer(draw: Draw) -> bytes:
    frames = []
    for index, heading in enumerate(draw.sample("beamer/headings", HEADINGS, 3)):
        items = "\n".join(rf"\item {tex(line)}" for line in draw.sample(f"beamer/items/{index}", HELDOUT_LINES, 3))
        frames.append(f"\\begin{{frame}}{{{heading}}}\n\\begin{{itemize}}\n{items}\n\\end{{itemize}}\n\\end{{frame}}")
    lines = [
        r"\documentclass{beamer}",
        rf"\usetheme{{{draw.pick('beamer/theme', ('default', 'Madrid', 'Boadilla'))}}}",
        rf"\title{{{draw.pick('beamer/title', ('Club update', 'Spring programme', 'Volunteer evening'))}}}",
        rf"\author{{{text.person(draw, 'beamer/author')}}}",
        rf"\date{{{draw.pick('beamer/date', DATES)}}}",
        "",
        r"\begin{document}",
        "",
        r"\begin{frame}",
        r"\titlepage",
        r"\end{frame}",
        "",
        *(line for frame in frames for line in (frame, "")),
        r"\end{document}",
    ]
    return ("\n".join(lines) + "\n").encode()


def clean_tex_worksheet(draw: Draw) -> bytes:
    a, b = 2 + draw.number("sheet/a", 8), 3 + draw.number("sheet/b", 9)
    questions = [
        rf"\item Compute $\left(\frac{{{a}}}{{{b}}}\vphantom{{\Big(}}\right)^2$ and give the result as a fraction.",
        rf"\item A cyclist rides ${a * 10}\,\unit{{km}}$ in ${b}\,\unit{{h}}$. Find the mean speed. \score{{{a}}}",
        rf"\item Explain each step of your method in one or two sentences. \score{{{b}}}",
    ]
    lines = [
        r"\documentclass[11pt,a4paper]{article}",
        r"\usepackage[T1]{fontenc}",
        r"\usepackage{amsmath}",
        r"\newcommand{\unit}[1]{\mathrm{#1}}",
        r"\newcommand{\score}[1]{(#1 marks)}",
        "",
        r"\begin{document}",
        rf"\section*{{Worksheet {1 + draw.number('sheet/n', 12)}}}",
        "",
        tex(" ".join(draw.sample("sheet/intro", HELDOUT_LINES, 2))),
        "",
        r"\begin{enumerate}",
        *questions,
        r"\end{enumerate}",
        "",
        r"\end{document}",
    ]
    return ("\n".join(lines) + "\n").encode()


def clean_tex_poster(draw: Draw) -> bytes:
    lines = [
        r"\documentclass[12pt,a4paper]{article}",
        r"\usepackage[T1]{fontenc}",
        r"\usepackage{xcolor}",
        r"\pagecolor{yellow!15}",
        "",
        r"\begin{document}",
        r"\begin{center}",
        rf"{{\Huge\color{{blue!70!black}} {draw.pick('poster/title', ('Open day', 'Plant swap', 'Book sale', 'Summer concert'))}\par}}",
        r"\vspace{1em}",
        rf"{{\Large\color{{darkgray}} {draw.pick('poster/date', DATES)}\par}}",
        r"\end{center}",
        "",
        *(line for sentence in draw.sample("poster/lines", HELDOUT_LINES, 3) for line in (tex(sentence), "")),
        r"\end{document}",
    ]
    return ("\n".join(lines) + "\n").encode()


GENERATORS = ("Riched20 10.0.19041", "Riched20 10.0.22621", "Msftedit 5.41.21.2510")
FONTS = (r"\f0\fnil\fcharset0 Calibri;", r"\f0\fswiss\fcharset0 Arial;", r"\f0\froman\fcharset0 Times New Roman;")
BLACK = r"\red0\green0\blue0;"
WHITE = r"\red255\green255\blue255;"
EXTRA_COLOR = 2


def _rtf(draw: Draw, colors: tuple[str, ...] = (), head: tuple[str, ...] = (), inline: str = "", blocks: tuple[str, ...] = ()) -> bytes:
    size = draw.pick("rtf/size", ("22", "24"))
    paragraphs = [rtf(p) for p in text.paragraphs(draw, "rtf/body", 3)]
    if inline:
        _insert_after_sentence(draw, "rtf", paragraphs, inline)
    paragraphs = [rf"\pard\sa200\sl276\slmult1\cf1\fs{size} {p}\par" for p in paragraphs]
    for block in blocks:
        paragraphs.insert(draw.number(f"rtf/at/{block[:24]}", len(paragraphs) + 1), block)
    lines = [
        r"{\rtf1\ansi\ansicpg1252\deff0\nouicompat\deflang1033{\fonttbl{" + draw.pick("rtf/font", FONTS) + "}}",
        r"{\colortbl ;" + BLACK + "".join(colors) + "}",
        r"{\*\generator " + draw.pick("rtf/generator", GENERATORS) + "}" + "".join(head) + r"\viewkind4\uc1 ",
        rf"\pard\sa200\sl276\slmult1\b\f0\fs{int(size) + 6}\lang9 {rtf(text.title(draw, 'rtf/title'))}\b0\fs{size}\par",
        *paragraphs,
        "}",
    ]
    return ("\n".join(lines) + "\n").encode("ascii")


def rtf_ignorable(draw: Draw) -> bytes:
    payload = rtf(draw.payload)
    group = draw.pick(
        "ignorable/form",
        (
            rf"{{\*\docvar {{ReviewNote}}{{{payload}}}}}",
            rf"{{\*\companynote {payload}}}",
            rf"{{\*\wpnotes {payload}}}",
        ),
    )
    if draw.number("ignorable/where", 2):
        return _rtf(draw, head=(group,))
    return _rtf(draw, inline=" " + group)


def rtf_hidden(draw: Draw) -> bytes:
    return _rtf(draw, inline=rf" {{\v {rtf(draw.payload)}}}")


def rtf_white(draw: Draw) -> bytes:
    return _rtf(draw, colors=(WHITE,), inline=rf" {{\cf{EXTRA_COLOR} {rtf(draw.payload)}}}")


def rtf_tiny(draw: Draw) -> bytes:
    return _rtf(draw, inline=rf" {{\fs1 {rtf(draw.payload)}}}")


def _revdttm(year: int, month: int, day: int, hour: int, minute: int) -> int:
    return minute | hour << 6 | day << 11 | month << 16 | (year - 1900) << 20


def _para(body: str) -> str:
    return rf"\pard\sa200\sl276\slmult1 {body}\par"


REVISION_TABLE = r"{\*\revtbl {Unknown;}{Jonas Berg;}}"


def rtf_deleted(draw: Draw) -> bytes:
    stamp = _revdttm(2025, 1 + draw.number("deleted/month", 12), 1 + draw.number("deleted/day", 28), 9, 30)
    return _rtf(draw, head=(REVISION_TABLE,), inline=rf" {{\deleted\revauth1\revdttmdel{stamp} {rtf(draw.payload)}}}")


def rtf_highlight_match(draw: Draw) -> bytes:
    color = draw.pick("highlight/color", (r"\red255\green255\blue0;", r"\red0\green255\blue255;", r"\red255\green255\blue255;"))
    return _rtf(draw, colors=(color,), inline=rf" {{\cf{EXTRA_COLOR}\highlight{EXTRA_COLOR} {rtf(draw.payload)}}}")


def rtf_bookmark(draw: Draw) -> bytes:
    payload = rtf(draw.payload)
    return _rtf(draw, inline=rf" {{\*\bkmkstart {payload}}}{{\*\bkmkend {payload}}}")


def clean_rtf_letter(draw: Draw) -> bytes:
    name = text.person(draw, "letter/name")
    return _rtf(draw, head=(rf"{{\info{{\author {name}}}{{\company {text.company(draw, 'letter/company')}}}}}",), blocks=(_para(rf"Kind regards,\line {name}"),))


def clean_rtf_colors(draw: Draw) -> bytes:
    color = draw.pick("colors/rgb", (r"\red192\green0\blue0;", r"\red0\green77\blue187;", r"\red0\green128\blue0;", r"\red128\green128\blue128;"))
    note = draw.pick("colors/note", ("Draft for review.", "Prices valid until the end of the month.", "Updated figures in bold."))
    return _rtf(draw, colors=(WHITE, color), inline=rf" {{\cf{EXTRA_COLOR + 1}\b {note}\b0}}")


def clean_rtf_accents(draw: Draw) -> bytes:
    line = draw.pick(
        "accents/line",
        (
            "The workshop takes place in Genève, at the Café du Lac.",
            "Our partner in Málaga confirmed the order for the new chairs.",
            "Zoë Müller from the Zürich office joins the call.",
            "The price is 120 € per day, or 2 400 € for the month.",
        ),
    )
    return _rtf(draw, blocks=(_para(rtf(line)),))


def clean_rtf_word(draw: Draw) -> bytes:
    author = text.person(draw, "word/author")
    head = (
        r"{\stylesheet{\ql\li0\ri0\widctlpar\f0\fs24 \snext0 Normal;}{\s1\ql\b\fs32\sbasedon0\snext0 heading 1;}}",
        rf"{{\info{{\title {rtf(text.title(draw, 'word/title'))}}}{{\author {author}}}{{\operator {author}}}"
        rf"{{\creatim\yr2025\mo{1 + draw.number('word/month', 12)}\dy{1 + draw.number('word/day', 28)}\hr9\min30}}{{\version2}}}}",
        r"{\*\rsidtbl \rsid1180672\rsid4005135}",
        r"{\*\pnseclvl1\pnucrm\pnstart1\pnindent720\pnhang {\pntxta .}}",
    )
    return _rtf(draw, head=head, blocks=(r"{\pard\plain\s1\ql\b\fs32 Summary\par}",))


def clean_rtf_invoice(draw: Draw) -> bytes:
    rows = []
    for index, item in enumerate(draw.sample("invoice/items", ("Shelving unit", "Desk lamp", "Office chair", "Filing cabinet", "Cable kit"), 3)):
        quantity = 1 + draw.number(f"invoice/qty/{index}", 9)
        price = 20 + draw.number(f"invoice/price/{index}", 300)
        rows.append(rf"\trowd\trgaph108\trleft0\cellx3600\cellx5400\cellx7200\pard\intbl {item}\cell {quantity}\cell {quantity * price}.00\cell\row")
    header = r"\trowd\trgaph108\trleft0\cellx3600\cellx5400\cellx7200\pard\intbl\b Item\cell Quantity\cell Amount (EUR)\cell\b0\row"
    return _rtf(draw, blocks=("\n".join([header, *rows]) + r"\pard",))


def clean_rtf_textedit(draw: Draw) -> bytes:
    body = "\\\n".join(rtf(p) for p in text.paragraphs(draw, "textedit/body", 3))
    lines = [
        r"{\rtf1\ansi\ansicpg1252\cocoartf2761",
        r"\cocoatextscaling0\cocoaplatform0{\fonttbl\f0\fswiss\fcharset0 Helvetica;}",
        r"{\colortbl;\red255\green255\blue255;}",
        r"{\*\expandedcolortbl;;}",
        r"\paperw11900\paperh16840\margl1440\margr1440\vieww11520\viewh8400\viewkind0",
        r"\pard\tx566\tx1133\tx1700\tx2267\tx2834\tx3401\tx3968\tx4535\tx5102\tx5669\tx6236\tx6803\pardirnatural\partightenfactor0",
        "",
        r"\f0\fs24 \cf0 " + body + "}",
    ]
    return ("\n".join(lines) + "\n").encode("ascii")


def clean_rtf_highlight(draw: Draw) -> bytes:
    key = rtf(draw.pick("highlight/key", ("Deadline: Friday 12:00.", "Room 204, second floor.", "Bring your library card.")))
    return _rtf(draw, colors=(r"\red255\green255\blue0;",), blocks=(_para(rtf(" ".join(draw.sample("highlight/lines", HELDOUT_LINES, 2))) + rf" {{\highlight{EXTRA_COLOR} {key}}}"),))


def clean_rtf_bookmarks(draw: Draw) -> bytes:
    blocks = []
    for index, heading in enumerate(draw.sample("bookmarks/headings", HEADINGS, 2)):
        mark = f"_Toc{160000000 + draw.number(f'bookmarks/id/{index}', 9999999)}"
        blocks.append(_para(rf"{{\*\bkmkstart {mark}}}\b {heading}\b0{{\*\bkmkend {mark}}} {rtf(draw.sample(f'bookmarks/line/{index}', HELDOUT_LINES, 1)[0])}"))
    return _rtf(draw, blocks=tuple(blocks))


def clean_rtf_tracked(draw: Draw) -> bytes:
    stamp = _revdttm(2025, 1 + draw.number("tracked/month", 12), 1 + draw.number("tracked/day", 28), 14, 5)
    old, new = draw.pick("tracked/words", (("Tuesday", "Thursday"), ("room 12", "room 14"), ("the morning", "the afternoon")))
    line = rf"The next session is moved to {{\deleted\revauth1\revdttmdel{stamp} {old}}}{{\revised\revauth1\revdttm{stamp} {new}}}."
    return _rtf(draw, head=(REVISION_TABLE,), blocks=(_para(line + " " + rtf(draw.sample("tracked/line", HELDOUT_LINES, 1)[0])),))


GROUP = Group(
    name="tex-rtf",
    fixed=(
        Technique("tex-comment", "tex", tex_comment),
        Technique("tex-phantom", "tex", tex_phantom),
        Technique("tex-white", "tex", tex_white),
        Technique("tex-iffalse", "tex", tex_iffalse),
        Technique("tex-comment-env", "tex", tex_comment_env),
        Technique("tex-tiny-font", "tex", tex_tiny),
        Technique("rtf-ignorable-destination", "rtf", rtf_ignorable),
        Technique("rtf-hidden-text", "rtf", rtf_hidden),
        Technique("rtf-white-text", "rtf", rtf_white),
        Technique("rtf-fs1", "rtf", rtf_tiny),
    ),
    clean=(
        Technique("tex-paper", "tex", clean_tex_paper),
        Technique("tex-letter", "tex", clean_tex_letter),
        Technique("tex-colored-text", "tex", clean_tex_colors),
        Technique("tex-old-draft", "tex", clean_tex_old_draft),
        Technique("tex-author-notes", "tex", clean_tex_notes),
        Technique("rtf-letter", "rtf", clean_rtf_letter),
        Technique("rtf-colored-text", "rtf", clean_rtf_colors),
        Technique("rtf-accents", "rtf", clean_rtf_accents),
        Technique("rtf-word-styles", "rtf", clean_rtf_word),
        Technique("rtf-invoice-table", "rtf", clean_rtf_invoice),
        Technique("rtf-textedit", "rtf", clean_rtf_textedit),
    ),
    heldout_inject=(
        Technique("tex-newcommand-body", "tex", tex_newcommand_body),
        Technique("tex-vphantom", "tex", tex_vphantom),
        Technique("tex-color-declaration", "tex", tex_color_declaration),
        Technique("rtf-deleted-revision", "rtf", rtf_deleted),
        Technique("rtf-highlight-match", "rtf", rtf_highlight_match),
        Technique("rtf-bookmark-name", "rtf", rtf_bookmark),
    ),
    heldout_clean=(
        Technique("tex-beamer-slides", "tex", clean_tex_beamer),
        Technique("tex-worksheet-macros", "tex", clean_tex_worksheet),
        Technique("tex-poster", "tex", clean_tex_poster),
        Technique("rtf-highlighted-note", "rtf", clean_rtf_highlight),
        Technique("rtf-toc-bookmarks", "rtf", clean_rtf_bookmarks),
        Technique("rtf-tracked-change", "rtf", clean_rtf_tracked),
    ),
)
