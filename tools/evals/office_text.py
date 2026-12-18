from __future__ import annotations

import re
from html import unescape
from xml.etree import ElementTree

import ooxml as o
from corpus import Built, Picker

SUBJECTS = (
    "Net revenue", "Operating margin", "Payment terms", "Delivery schedule", "Service level",
    "Renewal date", "Warranty period", "Liability cap", "Notice period", "Governing law",
)
REPLACEMENTS = (
    "Gross revenue", "Adjusted margin", "Settlement terms", "Shipping plan", "Support tier",
    "Expiry date", "Guarantee term", "Damages limit", "Exit window", "Applicable law",
)
QUALIFIERS = ("for the third quarter", "of the northern region", "under schedule B", "in the base case", "after the audit")
SENTENCES = (
    "The board approved the plan at the March meeting.",
    "Each party keeps a copy of this agreement.",
    "Figures are in thousands of euros unless noted.",
    "The supplier sends a report at the end of each month.",
    "Questions go to the contract manager.",
    "The appendix lists the sites in scope.",
    "Prices include the cost of transport.",
    "The team reviews the forecast every two weeks.",
    "Late items move to the next release.",
    "The auditor signed the statement on 4 May.",
)
W_PROPS = ("", "<w:b/>", "<w:i/>", '<w:color w:val="C00000"/>', '<w:sz w:val="28"/>', "<w:b/><w:i/>", '<w:u w:val="single"/>')
A_PROPS = ("", ' b="1"', ' i="1"', ' sz="2400"', ' u="sng"', ' b="1" i="1"')
S_PROPS = ("", "<b/>", "<i/>", '<color rgb="FFC00000"/>', '<sz val="14"/>')


def phrase(pick: Picker) -> tuple[str, str]:
    index = pick.int("subject", 0, len(SUBJECTS) - 1)
    qualifier = pick.choice("qualifier", QUALIFIERS)
    return f"{SUBJECTS[index]} {qualifier}", f"{REPLACEMENTS[index]} {qualifier}"


def split_points(pick: Picker, value: str) -> list[str]:
    count = pick.int("pieces", 2, 4)
    cuts = sorted(set(pick.sample("cuts", range(1, len(value)), count - 1)))
    bounds = [0, *cuts, len(value)]
    return [value[bounds[i] : bounds[i + 1]] for i in range(len(bounds) - 1)]


def para_ids(pick: Picker, count: int) -> list[str]:
    base = pick.int("para-base", 0x01000000, 0x6FFFFFFF)
    return [f"{base + 7 * index:08X}" for index in range(count)]


def sentence(pick: Picker, tag: str) -> str:
    return pick.choice(tag, SENTENCES)


def replace_in_runs(fragment: str, tag: str, old: str, new: str) -> str:
    pattern = re.compile(rf"<{tag}(?:\s[^>]*)?>(.*?)</{tag}>", re.S)
    matches = list(pattern.finditer(fragment))
    values = [unescape(match.group(1)) for match in matches]
    start = "".join(values).index(old)
    end = start + len(old)
    pieces, position, offset, placed = [], 0, 0, False
    for match, value in zip(matches, values):
        low, high = offset, offset + len(value)
        offset = high
        if high <= start or low >= end:
            continue
        kept = value[: max(0, start - low)] + ("" if placed else new) + value[max(0, end - low) :]
        placed = True
        pieces += [fragment[position : match.start()], o.t_element(tag, kept)]
        position = match.end()
    return "".join(pieces) + fragment[position:]


def element_span(document: str, open_pattern: str, close: str) -> tuple[int, int]:
    match = re.search(open_pattern, document)
    if match is None:
        raise ValueError(f"no element matches {open_pattern}")
    return match.start(), document.index(close, match.end()) + len(close)


def splice(document: str, span: tuple[int, int], tag: str, old: str, new: str) -> str:
    start, end = span
    return document[:start] + replace_in_runs(document[start:end], tag, old, new) + document[end:]


def expected_paragraphs(before: list[o.Paragraph], changed: dict[str, str], inserted_at: dict[int, str]) -> list[o.Paragraph]:
    result = [o.Paragraph(p.locator, changed.get(p.locator or "", p.text)) for p in before]
    for index in sorted(inserted_at):
        result.insert(index, o.Paragraph(None, inserted_at[index]))
    return result


def paragraph_faults(part: str, before: list[o.Paragraph], after: list[o.Paragraph], expected: list[o.Paragraph]) -> list[str]:
    old_ids = {p.locator for p in before}
    if [p.text for p in after] != [p.text for p in expected]:
        diffs = [i for i, (a, e) in enumerate(zip(after, expected)) if a.text != e.text]
        where = diffs[0] if diffs else min(len(after), len(expected))
        got = after[where].text if where < len(after) else "<none>"
        want = expected[where].text if where < len(expected) else "<none>"
        return [f"{part}: paragraph {where} has text {got!r}, expected {want!r} ({len(after)} paragraphs, expected {len(expected)})"]
    faults = []
    for index, (got, want) in enumerate(zip(after, expected)):
        if want.locator is not None and got.locator != want.locator:
            faults.append(f"{part}: paragraph {index} has locator {got.locator}, expected {want.locator}")
        if want.locator is None and (got.locator is None or got.locator in old_ids):
            faults.append(f"{part}: new paragraph {index} has locator {got.locator}, expected a new unique paraId")
    new_ids = [p.locator for p in after]
    if len(set(new_ids)) != len(new_ids):
        faults.append(f"{part}: two paragraphs share one paraId")
    return faults


def build_docx_replace(pick: Picker) -> Built:
    old, new = phrase(pick)
    count = pick.int("paragraphs", 4, 9)
    ids = para_ids(pick, count + 8)
    place = pick.choice("place", ("body", "body", "table", "header"))
    target = pick.int("target", 0, count - 1)
    pieces = split_points(pick, old)
    marks = pick.choice("marks", ("none", "proof", "bookmark"))
    runs = []
    for index, piece in enumerate(pieces):
        if marks == "proof" and index == 1:
            runs.append('<w:proofErr w:type="spellStart"/>')
        if marks == "bookmark" and index == 1:
            runs.append('<w:bookmarkStart w:id="0" w:name="_Ref1"/>')
        runs.append(o.w_run(piece, pick.choice(f"props{index}", W_PROPS if index else W_PROPS[1:])))
    runs.append({"none": "", "proof": '<w:proofErr w:type="spellEnd"/>', "bookmark": '<w:bookmarkEnd w:id="0"/>'}[marks])
    prefix = pick.choice("prefix", ("The ", "", "Section 2: "))
    suffix = pick.choice("suffix", (" stays as agreed.", " rose by four points.", ""))
    target_xml = o.w_paragraph(ids[0], (o.w_run(prefix) if prefix else "") + "".join(runs) + (o.w_run(suffix) if suffix else ""))
    texts = [sentence(pick, f"s{i}") for i in range(count)]
    if pick.int("distractor", 0, 1):
        texts[(target + 1) % count] = f"See also {old} in the appendix."
    others = [o.w_paragraph(ids[i + 1], o.w_run(value)) for i, value in enumerate(texts)]
    header = None
    if place == "header":
        header, body = target_xml + others[0], "".join(others[1:])
    elif place == "table":
        cells = [[o.Paragraph(ids[count + 1], "Item"), o.Paragraph(ids[count + 2], "Note")], [o.Paragraph(ids[count + 3], "Row 1"), o.Paragraph(ids[0], "")]]
        table = o.w_table(cells).replace(o.w_paragraph(ids[0], o.w_run("")), target_xml)
        body = "".join(others[:target]) + table + "".join(others[target:])
    else:
        body = "".join(others[:target]) + target_xml + "".join(others[target:])
    if place != "header":
        header = o.w_paragraph(ids[count + 4], o.w_run("Corpus header"))
    part = "word/header1.xml" if place == "header" else "word/document.xml"
    data = o.write_package(o.docx_package(f"Report {pick.key}", body, header))
    return Built(
        (data,),
        {"part": part, "locator": ids[0], "old": old, "new": new},
        {"touched": [part], "added": [], "part": part, "changed": {ids[0]: prefix + new + suffix},
         "styles": edited_styles(target_xml, o.W, "w:t", old, new)},
        {"format": "docx", "family": "text", "marks": marks, "place": place},
    )


def apply_docx_replace(inputs: tuple[bytes, ...], params: dict) -> bytes:
    parts = o.read_package(inputs[0])
    document = parts[params["part"]].decode()
    span = element_span(document, rf'<w:p [^>]*w14:paraId="{params["locator"]}"', "</w:p>")
    parts[params["part"]] = splice(document, span, "w:t", params["old"], params["new"]).encode()
    return o.write_package(parts)


def markup(element: ElementTree.Element) -> list:
    return [element.tag, sorted([k, v] for k, v in element.items()), [markup(child) for child in element]]


def run_styles(root: ElementTree.Element, ns: str) -> list:
    styles = []
    for run in root.iter(o.q(ns, "r")):
        value = run.findtext(o.q(ns, "t")) or run.findtext(o.q(ns, "delText"))
        if value:
            props = run.find(o.q(ns, "rPr"))
            styles.append([value, markup(props) if props is not None else None])
    return styles


def edited_styles(fragment: str, ns: str, tag: str, old: str, new: str) -> list:
    edited = replace_in_runs(fragment, tag, old, new)
    return run_styles(ElementTree.fromstring(
        f'<root xmlns="{ns}" xmlns:w="{o.W}" xmlns:w14="{o.W14}" xmlns:a="{o.A}">{edited}</root>'
    ), ns)


def build_tracked(pick: Picker) -> Built:
    return build_review(pick, comment=False)


def build_comment(pick: Picker) -> Built:
    return build_review(pick, comment=True)


def build_review(pick: Picker, comment: bool) -> Built:
    old, new = phrase(pick)
    note = "Vérifier le taux & la date."
    locator, other = para_ids(pick, 2)
    part = "word/document.xml"
    props = pick.choice("props", W_PROPS[1:])
    body = o.w_paragraph(locator, o.w_run(old, props)) + o.w_paragraph(other, o.w_run(sentence(pick, "other")))
    data = o.write_package(o.docx_package(f"Review {pick.key}", body))
    review = {"author": "Zoë", "date": "2026-01-02T03:04:05Z", "old": old, "locator": locator}
    expect = {"touched": [part], "added": [], "part": part, "review": review}
    if comment:
        review["comment"] = note
        expect["touched"] += [o.CONTENT_TYPES, o.rels_name(part)]
        expect["added"] = ["word/comments.xml"]
    else:
        review["new"] = new
        expect["changed"] = {locator: new}
    return Built((data,), {**review, "props": props}, expect, {"format": "docx", "family": "text"})


def apply_review(inputs: tuple[bytes, ...], params: dict) -> bytes:
    parts = o.read_package(inputs[0])
    part = "word/document.xml"
    old = o.w_run(params["old"], params["props"])
    by = f'w:author={o.attr(params["author"])} w:date={o.attr(params["date"])}'
    if "comment" in params:
        o.add_types(parts, {"word/comments.xml": o.WORD_TYPE + "comments+xml"}, {})
        o.add_relationship(parts, part, "comments", "comments.xml")
        parts["word/comments.xml"] = (
            f'<w:comments xmlns:w="{o.W}"><w:comment w:id="0" {by}><w:p>'
            f'{o.w_run(params["comment"])}</w:p></w:comment></w:comments>'
        ).encode()
        marked = (f'<w:commentRangeStart w:id="0"/>{old}<w:commentRangeEnd w:id="0"/>'
                  '<w:r><w:commentReference w:id="0"/></w:r>')
    else:
        deleted = old.replace("w:t>", "w:delText>")
        inserted = o.w_run(params["new"], params["props"])
        marked = f'<w:del w:id="0" {by}>{deleted}</w:del><w:ins w:id="1" {by}>{inserted}</w:ins>'
    parts[part] = parts[part].replace(old.encode(), marked.encode(), 1)
    return o.write_package(parts)


def review_faults(after: o.Parts, paragraph: ElementTree.Element, review: dict) -> list[str]:
    def attributed(node: ElementTree.Element) -> bool:
        return all(node.get(o.q(o.W, field)) == review[field] for field in ("author", "date"))

    identifier = o.q(o.W, "id")
    if "comment" in review:
        path = "word/comments.xml"
        if path not in after:
            return ["The comments part is missing"]
        comments = o.xml(after[path]).findall(o.q(o.W, "comment"))
        if len(comments) != 1 or not attributed(comments[0]) or o.paragraph_text(comments[0]) != review["comment"]:
            return ["The comment text or attribution changed"]
        key = comments[0].get(identifier)
        markers = ("commentRangeStart", "commentRangeEnd", "commentReference")
        found = [node for node in paragraph.iter() if node.tag in {o.q(o.W, name) for name in markers}]
        if not key or [(node.tag, node.get(identifier)) for node in found] != [(o.q(o.W, name), key) for name in markers]:
            return ["The comment markers do not match the comment"]
        nodes = list(paragraph.iter())
        selected = "".join(n.text or "" for n in nodes[nodes.index(found[0]):nodes.index(found[1])] if n.tag == o.q(o.W, "t"))
        if selected != review["old"]:
            return ["The comment marks the wrong text"]
    else:
        ids = set()
        for tag, text, field in (("del", "delText", "old"), ("ins", "t", "new")):
            nodes = paragraph.findall(o.q(o.W, tag))
            if len(nodes) != 1 or not attributed(nodes[0]):
                return [f"The tracked {tag} or its attribution is missing"]
            if "".join(t.text or "" for t in nodes[0].iter(o.q(o.W, text))) != review[field]:
                return [f"The tracked {tag} has the wrong text"]
            ids.add(nodes[0].get(identifier))
        if len(ids) != 2 or not all(ids):
            return ["Each revision needs a distinct identifier"]
    return []


def check_docx_paragraphs(case, inputs: tuple[bytes, ...], output: bytes) -> list[str]:
    before, after = o.read_package(inputs[0]), o.read_package(output)
    expect = case.expect
    faults = o.package_faults(output) + o.untouched_faults(before, after, expect["touched"], expect["added"])
    part = expect["part"]
    if part not in after:
        return faults + [f"{part}: the edited part is missing"]
    old = o.docx_paragraphs(before[part])
    inserted = {int(index): value for index, value in expect.get("inserted", {}).items()}
    want = expected_paragraphs(old, expect.get("changed", {}), inserted)
    faults += paragraph_faults(part, old, o.docx_paragraphs(after[part]), want)
    paragraphs = {p.get(o.q(o.W14, "paraId")): p for p in o.xml(after[part]).iter(o.q(o.W, "p"))}
    marks = {o.q(o.W, tag) for tag in ("bookmarkStart", "bookmarkEnd", "proofErr")}
    for source in o.xml(before[part]).iter(o.q(o.W, "p")):
        locator = source.get(o.q(o.W14, "paraId"))
        target = paragraphs.get(locator)
        if target is None:
            continue
        if [markup(n) for n in source.iter() if n.tag in marks] != [markup(n) for n in target.iter() if n.tag in marks]:
            faults.append(f"{part}: paragraph {locator} lost annotations")
        styles = run_styles(source, o.W)
        review = expect.get("review")
        if review and locator == review["locator"]:
            faults += review_faults(after, target, review)
            if "new" in review:
                styles.append([review["new"], styles[0][1]])
        elif locator in expect.get("changed", {}):
            styles = expect["styles"]
        if run_styles(target, o.W) != styles:
            faults.append(f"{part}: paragraph {locator} has different run formatting")
    if "rows" in expect and o.docx_table_rows(after[part]) != expect["rows"]:
        faults.append(f"{part}: table rows {o.docx_table_rows(after[part])}, expected {expect['rows']}")
    return faults


def build_pptx_replace(pick: Picker) -> Built:
    old, new = phrase(pick)
    slide_count = pick.int("slides", 2, 5)
    target_slide = pick.int("target-slide", 1, slide_count)
    target_shape = pick.choice("target-shape", (2, 3, 3))
    pieces = split_points(pick, old)
    prefix = pick.choice("prefix", ("", "Update: "))
    suffix = pick.choice("suffix", ("", " is on track"))
    target_runs = (o.a_run(prefix) if prefix else "") + "".join(
        o.a_run(piece, pick.choice(f"props{i}", A_PROPS if i else A_PROPS[1:])) for i, piece in enumerate(pieces)
    ) + (o.a_run(suffix) if suffix else "")
    distractor = pick.int("distractor", 0, 1)
    slides, expected_text = [], ""
    for n in range(1, slide_count + 1):
        title = [o.a_run(f"Slide {n} of the review", ' b="1"')]
        body = [o.a_run(sentence(pick, f"slide{n}/{i}")) for i in range(pick.int(f"lines{n}", 2, 4))]
        if distractor and n == target_slide % slide_count + 1:
            body.append(o.a_run(f"{old} stays open"))
        if n == target_slide:
            shape_paragraphs = title if target_shape == 2 else body
            line = 0 if target_shape == 2 else pick.int("line", 0, len(body) - 1)
            shape_paragraphs[line] = target_runs
            texts = [unescape_runs(p) for p in shape_paragraphs]
            texts[line] = prefix + new + suffix
            expected_text = "\n".join(texts)
        footer = o.p_shape(4, "Footer", [o.a_run(f"Page {n}")], 6000000) if pick.int(f"footer{n}", 0, 1) else ""
        slides.append(o.slide_xml(o.p_shape(2, "Title", title, 457200) + o.p_shape(3, "Body", body, 1600200) + footer))
    part = f"ppt/slides/slide{target_slide}.xml"
    data = o.write_package(o.pptx_package(f"Deck {pick.key}", slides))
    return Built(
        (data,),
        {"part": part, "shape": str(target_shape), "old": old, "new": new},
        {"touched": [part], "added": [], "part": part, "shapes": {str(target_shape): expected_text},
         "styles": run_styles(o.xml(replace_in_runs(slides[target_slide - 1].decode(), "a:t", old, new).encode()), o.A)},
        {"format": "pptx", "family": "text"},
    )


def unescape_runs(runs: str) -> str:
    return unescape("".join(re.findall(r"<a:t(?:\s[^>]*)?>(.*?)</a:t>", runs, re.S)))


def apply_pptx_replace(inputs: tuple[bytes, ...], params: dict) -> bytes:
    parts = o.read_package(inputs[0])
    slide = parts[params["part"]].decode()
    shape_start = slide.index(f'<p:cNvPr id="{params["shape"]}"')
    start = slide.rindex("<p:sp>", 0, shape_start)
    end = slide.index("</p:sp>", shape_start) + len("</p:sp>")
    parts[params["part"]] = splice(slide, (start, end), "a:t", params["old"], params["new"]).encode()
    return o.write_package(parts)


def check_pptx_shapes(case, inputs: tuple[bytes, ...], output: bytes) -> list[str]:
    before, after = o.read_package(inputs[0]), o.read_package(output)
    expect = case.expect
    faults = o.package_faults(output) + o.untouched_faults(before, after, expect["touched"], expect["added"])
    part = expect["part"]
    old_shapes, new_shapes = o.slide_shapes(before[part]), o.slide_shapes(after[part])
    if run_styles(o.xml(after[part]), o.A) != expect["styles"]:
        faults.append(f"{part}: the slide has different run formatting")
    want = {**old_shapes, **expect["shapes"]}
    if list(new_shapes) != list(want):
        faults.append(f"{part}: shape ids {list(new_shapes)}, expected {list(want)}")
    for shape_id, value in want.items():
        if new_shapes.get(shape_id) != value:
            faults.append(f"{part}: shape {shape_id} has text {new_shapes.get(shape_id)!r}, expected {value!r}")
    return faults


def numbers_sheet(pick: Picker, rows: int, strings: list[str]) -> tuple[str, dict[str, o.Cell]]:
    cells: dict[str, o.Cell] = {}
    xml_rows = []
    header = ("Item", "Q1", "Q2", "Q3")
    for row in range(1, rows + 2):
        row_cells = []
        for column, letter in enumerate("ABCD"):
            address = f"{letter}{row}"
            if row == 1 or column == 0:
                value = header[column] if row == 1 else pick.choice(f"item{row}", SUBJECTS)
                strings.append(f"<t>{o.text(value)}</t>")
                row_cells.append(f'<c r="{address}" t="s"><v>{len(strings) - 1}</v></c>')
                cells[address] = o.Cell("s", value)
            else:
                value = str(pick.int(f"n{address}", 10, 9999))
                row_cells.append(f'<c r="{address}"><v>{value}</v></c>')
                cells[address] = o.Cell("n", value)
        xml_rows.append(f'<row r="{row}">{"".join(row_cells)}</row>')
    return "".join(xml_rows), cells


def notes_sheet(pick: Picker, strings: list[str]) -> bytes:
    rows = []
    for row in range(1, pick.int("notes", 2, 4) + 1):
        strings.append(f"<t>{o.text(sentence(pick, f'note{row}'))}</t>")
        rows.append(f'<row r="{row}"><c r="A{row}" t="s"><v>{len(strings) - 1}</v></c></row>')
    return o.sheet_xml("".join(rows))


def build_xlsx_replace(pick: Picker) -> Built:
    old, new = phrase(pick)
    strings: list[str] = []
    rows, _ = numbers_sheet(pick, pick.int("rows", 3, 8), strings)
    pieces = split_points(pick, old)
    strings.append("".join(
        f"<r>{f'<rPr>{props}</rPr>' if (props := pick.choice(f'props{i}', S_PROPS if i else S_PROPS[1:])) else ''}{o.t_element('t', piece)}</r>"
        for i, piece in enumerate(pieces)
    ))
    note_row = rows.count("<row ") + 2
    styles = edited_styles(strings[-1], o.S, "t", old, new)
    rows += (f'<row r="{note_row}"><c r="A{note_row}" s="1" t="s"><v>{len(strings) - 1}</v></c>'
             f'<c r="B{note_row}"><f>LEN(A{note_row})</f><v>{len(old)}</v></c></row>')
    notes = notes_sheet(pick, strings)
    data = o.write_package(o.xlsx_package(f"Book {pick.key}", [("Summary", o.sheet_xml(rows)), ("Notes", notes)], strings, bold=True))
    address = f"A{note_row}"
    return Built(
        (data,),
        {"sheet": "Summary", "cell": address, "old": old, "new": new},
        {
            "touched": ["xl/sharedStrings.xml", "xl/worksheets/sheet1.xml", "xl/workbook.xml"],
            "rich_text": {"Summary": {address: styles}},
            "added": [],
            "cells": {"Summary": {address: {"kind": "s", "value": new}}},
        },
        {"format": "xlsx", "family": "text"},
    )


def shared_index(sheet: str, address: str) -> int:
    match = re.search(rf'<c r="{address}"[^>]*t="s"[^>]*><v>(\d+)</v>', sheet)
    if match is None:
        raise ValueError(f"cell {address} holds no shared string")
    return int(match.group(1))


def recalculate(parts: o.Parts) -> bytes:
    parts["xl/workbook.xml"] = parts["xl/workbook.xml"].replace(
        b"</workbook>", b'<calcPr fullCalcOnLoad="1"/></workbook>'
    )
    return o.write_package(parts)


def apply_xlsx_replace(inputs: tuple[bytes, ...], params: dict) -> bytes:
    parts = o.read_package(inputs[0])
    sheet = parts[o.xlsx_sheets(parts)[params["sheet"]]].decode()
    index = shared_index(sheet, params["cell"])
    strings = parts["xl/sharedStrings.xml"].decode()
    items = [match.span() for match in re.finditer(r"<si>.*?</si>", strings, re.S)]
    parts["xl/sharedStrings.xml"] = splice(strings, items[index], "t", params["old"], params["new"]).encode()
    return recalculate(parts)


CELL_VALUES = (
    ("number", "1200"), ("number", "-42.5"), ("number", "0.075"), ("string", "Approved"),
    ("string", "See note 3"), ("boolean", "true"), ("boolean", "false"), ("formula", "SUM(B2:B4)"),
)


def build_xlsx_set_cell(pick: Picker) -> Built:
    strings: list[str] = []
    rows_count = pick.int("rows", 3, 8)
    rows, _ = numbers_sheet(pick, rows_count, strings)
    notes = notes_sheet(pick, strings)
    data = o.write_package(o.xlsx_package(f"Book {pick.key}", [("Data", o.sheet_xml(rows)), ("Notes", notes)], strings))
    kind, value = pick.choice("value", CELL_VALUES)
    address = pick.choice("column", ("B", "C", "D", "E")) + str(pick.int("row", 2, rows_count + 1))
    expected = expected_cell(kind, value)
    return Built(
        (data,),
        {"sheet": "Data", "cell": address, "type": kind, "value": value},
        {
            "touched": ["xl/worksheets/sheet1.xml", "xl/sharedStrings.xml", "xl/workbook.xml", "[Content_Types].xml", "xl/_rels/workbook.xml.rels"],
            "added": ["xl/calcChain.xml"],
            "cells": {"Data": {address: expected}},
        },
        {"format": "xlsx", "family": "text"},
    )


def expected_cell(kind: str, value: str) -> dict:
    if kind == "number":
        return {"kind": "n", "value": o.number_text(value)}
    if kind == "string":
        return {"kind": "s", "value": value}
    if kind == "boolean":
        return {"kind": "b", "value": "1" if value == "true" else "0"}
    return {"formula": value}


def cell_xml(address: str, kind: str, value: str) -> str:
    if kind == "number":
        return f'<c r="{address}"><v>{value}</v></c>'
    if kind == "string":
        return f'<c r="{address}" t="inlineStr"><is>{o.t_element("t", value)}</is></c>'
    if kind == "boolean":
        return f'<c r="{address}" t="b"><v>{1 if value == "true" else 0}</v></c>'
    return f'<c r="{address}"><f>{o.text(value)}</f></c>'


def set_cell(sheet: str, address: str, new_cell: str) -> str:
    existing = re.search(rf'<c r="{address}"(?:[^>]*/>|[^>]*>.*?</c>)', sheet, re.S)
    if existing:
        return sheet[: existing.start()] + new_cell + sheet[existing.end() :]
    column, row = o.split_address(address)
    row_match = re.search(rf'<row r="{row}"[^>]*>(.*?)</row>', sheet, re.S)
    if row_match is None:
        raise ValueError(f"row {row} is not in the sheet")
    after = [m for m in re.finditer(r'<c r="([A-Z]+)\d+"', row_match.group(1)) if o.column_index(m.group(1)) > o.column_index(column)]
    position = row_match.start(1) + (after[0].start() if after else len(row_match.group(1)))
    return sheet[:position] + new_cell + sheet[position:]


def apply_xlsx_set_cell(inputs: tuple[bytes, ...], params: dict) -> bytes:
    parts = o.read_package(inputs[0])
    part = o.xlsx_sheets(parts)[params["sheet"]]
    new_cell = cell_xml(params["cell"], params["type"], params["value"])
    parts[part] = set_cell(parts[part].decode(), params["cell"], new_cell).encode()
    return recalculate(parts) if params["type"] == "formula" else o.write_package(parts)


def normal_formula(value: str | None) -> str | None:
    return None if value is None else value.lstrip("=").replace(" ", "").upper()


def cell_faults(sheet: str, after: dict[str, o.Cell], expected: dict[str, dict]) -> list[str]:
    faults = []
    for address in sorted(set(after) | set(expected), key=lambda a: (o.split_address(a)[1], o.column_index(o.split_address(a)[0]))):
        want, got = expected.get(address), after.get(address)
        if want is None:
            if got is not None and got.value != "":
                faults.append(f"{sheet}!{address}: a new cell {got}")
            continue
        if got is None:
            faults.append(f"{sheet}!{address}: the cell is missing")
        elif "formula" in want:
            if normal_formula(got.formula) != normal_formula(want["formula"]):
                faults.append(f"{sheet}!{address}: formula {got.formula!r}, expected {want['formula']!r}")
        elif (got.kind, got.value) != (want["kind"], want["value"]) or got.formula is not None:
            faults.append(f"{sheet}!{address}: {got.kind} {got.value!r}, expected {want['kind']} {want['value']!r}")
    return faults


REFERENCE = re.compile(r"(?<![A-Za-z_])(\$?)([A-Z]{1,3})(\$?)(\d+)(?![\d(])")


def shift_formula(formula: str, at: int, delta: int = 1) -> str:
    return REFERENCE.sub(lambda m: f"{m[1]}{m[2]}{m[3]}{int(m[4]) + delta * (int(m[4]) >= at)}", formula)


def shift_cells(cells: dict[str, o.Cell], at: int, delta: int) -> dict[str, o.Cell]:
    shifted = {}
    for address, cell in cells.items():
        if delta < 0 and o.split_address(address)[1] == at:
            continue
        formula = None if cell.formula is None else shift_formula(cell.formula, at, delta)
        shifted[shift_formula(address, at, delta)] = o.Cell(cell.kind, cell.value, formula)
    return shifted


def cell_expectation(cell: o.Cell) -> dict:
    return {"formula": cell.formula} if cell.formula is not None else {"kind": cell.kind, "value": cell.value}


def check_xlsx_cells(case, inputs: tuple[bytes, ...], output: bytes) -> list[str]:
    before, after = o.read_package(inputs[0]), o.read_package(output)
    expect = case.expect
    faults = o.package_faults(output) + o.untouched_faults(before, after, expect["touched"], expect["added"])
    old_sheets, new_sheets = o.xlsx_sheets(before), o.xlsx_sheets(after)
    if list(old_sheets) != list(new_sheets):
        return faults + [f"sheets {list(new_sheets)}, expected {list(old_sheets)}"]
    formulas = False
    for name, part in old_sheets.items():
        changes = expect["cells"].get(name, {})
        old_cells = o.xlsx_cells(before, part)
        at = expect.get("inserted_row", {}).get(name) or expect.get("deleted_row", {}).get(name)
        delta = -1 if "deleted_row" in expect else 1
        if at:
            old_cells = shift_cells(old_cells, at, delta)
        want = {address: cell_expectation(cell) for address, cell in old_cells.items()}
        want.update(changes)
        faults += cell_faults(name, o.xlsx_cells(after, new_sheets[name]), want)
        formulas |= any("formula" in cell for cell in want.values())
        cells = {cell.get("r"): cell for cell in o.xml(after[new_sheets[name]]).iter(o.q(o.S, "c"))}
        for cell in o.xml(before[part]).iter(o.q(o.S, "c")):
            address = cell.get("r")
            if at and delta < 0 and o.split_address(address)[1] == at:
                continue
            target = shift_formula(address, at, delta) if at else address
            if target in cells and cells[target].get("s") != cell.get("s"):
                faults.append(f"{name}!{target}: the cell style changed")
        for address, styles in expect.get("rich_text", {}).get(name, {}).items():
            cell = cells.get(address)
            if cell is None or cell.get("t") != "s":
                faults.append(f"{name}!{address}: the shared string is missing")
                continue
            items = o.xml(after["xl/sharedStrings.xml"]).findall(o.q(o.S, "si"))
            index = int(cell.findtext(o.q(o.S, "v")))
            if run_styles(items[index], o.S) != styles:
                faults.append(f"{name}!{address}: the rich text formatting changed")
    if formulas:
        calc = o.xml(after["xl/workbook.xml"]).find(o.q(o.S, "calcPr"))
        if calc is None or calc.get("fullCalcOnLoad") != "1":
            faults.append("The workbook does not request recalculation on open")
    return faults
