from __future__ import annotations

import re

import office_text as text
import ooxml as o
from corpus import Built, Picker

NEW_LINES = (
    "The committee adds this paragraph after review.",
    "A new risk entry follows the March audit.",
    "This line records the revised delivery date.",
    "Contact the finance team for the full table.",
)


def base_paragraphs(pick: Picker, count: int, ids: list[str]) -> list[str]:
    return [o.w_paragraph(ids[i], o.w_run(text.sentence(pick, f"s{i}"))) for i in range(count)]


def new_para_id(document: str) -> str:
    used = {int(value, 16) for value in re.findall(r'w14:paraId="([0-9A-F]{8})"', document)}
    return f"{max(used) + 1:08X}"


def build_docx_insert_paragraph(pick: Picker) -> Built:
    count = pick.int("paragraphs", 3, 9)
    ids = text.para_ids(pick, count)
    paragraphs = base_paragraphs(pick, count, ids)
    after = pick.int("after", 0, count - 1)
    line = pick.choice("line", NEW_LINES)
    data = o.write_package(o.docx_package(f"Report {pick.key}", "".join(paragraphs)))
    part = "word/document.xml"
    return Built(
        (data,),
        {"part": part, "after": ids[after], "text": line},
        {"touched": [part], "added": [], "part": part, "inserted": {str(after + 1): line}},
        {"format": "docx", "family": "structure"},
    )


def apply_docx_insert_paragraph(inputs: tuple[bytes, ...], params: dict) -> bytes:
    parts = o.read_package(inputs[0])
    document = parts[params["part"]].decode()
    _, end = text.element_span(document, rf'<w:p [^>]*w14:paraId="{params["after"]}"', "</w:p>")
    paragraph = o.w_paragraph(new_para_id(document), o.w_run(params["text"]))
    parts[params["part"]] = (document[:end] + paragraph + document[end:]).encode()
    return o.write_package(parts)


def build_docx_insert_row(pick: Picker) -> Built:
    columns = pick.int("columns", 2, 4)
    rows = pick.int("rows", 2, 5)
    before = pick.int("before", 0, 3)
    ids = text.para_ids(pick, before + columns * (rows + 1) + 2)
    lead = base_paragraphs(pick, before, ids)
    header = [f"Column {c + 1}" for c in range(columns)]
    grid = [header] + [[f"R{r}C{c + 1}" for c in range(columns)] for r in range(1, rows + 1)]
    cell_ids = iter(ids[before:])
    table = o.w_table([[o.Paragraph(next(cell_ids), value) for value in row] for row in grid])
    tail = o.w_paragraph(ids[-1], o.w_run("End of table."))
    after_row = pick.int("after-row", 1, rows + 1)
    new_cells = [f"New {c + 1}" for c in range(columns)]
    data = o.write_package(o.docx_package(f"Table {pick.key}", "".join(lead) + table + tail))
    part = "word/document.xml"
    first = before + after_row * columns
    return Built(
        (data,),
        {"part": part, "table": 0, "after_row": after_row, "cells": new_cells},
        {
            "touched": [part],
            "added": [],
            "part": part,
            "inserted": {str(first + c): value for c, value in enumerate(new_cells)},
            "rows": grid[:after_row] + [new_cells] + grid[after_row:],
        },
        {"format": "docx", "family": "structure"},
    )


def apply_docx_insert_row(inputs: tuple[bytes, ...], params: dict) -> bytes:
    parts = o.read_package(inputs[0])
    document = parts[params["part"]].decode()
    rows = list(re.finditer(r"<w:tr>.*?</w:tr>", document, re.S))
    end = rows[params["after_row"] - 1].end()
    para_id = int(new_para_id(document), 16)
    cells = "".join(
        f'<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>{o.w_paragraph(f"{para_id + i:08X}", o.w_run(value))}</w:tc>'
        for i, value in enumerate(params["cells"])
    )
    parts[params["part"]] = (document[:end] + f"<w:tr>{cells}</w:tr>" + document[end:]).encode()
    return o.write_package(parts)


def deck_slide(pick: Picker, n: int) -> bytes:
    title = [o.a_run(f"Slide {n} of the review", ' b="1"')]
    body = [o.a_run(text.sentence(pick, f"slide{n}/{i}")) for i in range(pick.int(f"lines{n}", 1, 3))]
    return o.slide_xml(o.p_shape(2, "Title", title, 457200) + o.p_shape(3, "Body", body, 1600200))


PRESENTATION_PARTS = ["ppt/presentation.xml", "ppt/_rels/presentation.xml.rels", "[Content_Types].xml", "docProps/app.xml"]


def build_pptx_insert_slide(pick: Picker) -> Built:
    count = pick.int("slides", 2, 5)
    slides = [deck_slide(pick, n) for n in range(1, count + 1)]
    after = pick.int("after", 0, count)
    title = f"Added slide {pick.int('number', 1, 99)}"
    body = list(pick.sample("body", text.SENTENCES, 2))
    data = o.write_package(o.pptx_package(f"Deck {pick.key}", slides))
    return Built(
        (data,),
        {"after": after, "title": title, "body": body},
        {"touched": PRESENTATION_PARTS, "added": ["ppt/slides/"], "position": after, "texts": [title, "\n".join(body)]},
        {"format": "pptx", "family": "structure"},
    )


def apply_pptx_insert_slide(inputs: tuple[bytes, ...], params: dict) -> bytes:
    parts = o.read_package(inputs[0])
    number = 1 + sum(1 for name in parts if re.fullmatch(r"ppt/slides/slide\d+\.xml", name))
    name = f"ppt/slides/slide{number}.xml"
    shapes = o.p_shape(2, "Title", [o.a_run(params["title"], ' b="1"')], 457200)
    shapes += o.p_shape(3, "Body", [o.a_run(line) for line in params["body"]], 1600200)
    parts[name] = o.slide_xml(shapes)
    parts[o.rels_name(name)] = o.rels([("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")])
    types = parts[o.CONTENT_TYPES].decode()
    override = f'<Override PartName="/{name}" ContentType="{o.PRESENTATION_TYPE}slide+xml"/>'
    parts[o.CONTENT_TYPES] = types.replace("</Types>", override + "</Types>").encode()
    rels = parts["ppt/_rels/presentation.xml.rels"].decode()
    rel_id = "rId" + str(1 + max(int(n) for n in re.findall(r'Id="rId(\d+)"', rels)))
    relationship = f'<Relationship Id="{rel_id}" Type="{o.REL_TYPE}slide" Target="slides/slide{number}.xml"/>'
    parts["ppt/_rels/presentation.xml.rels"] = rels.replace("</Relationships>", relationship + "</Relationships>").encode()
    presentation = parts["ppt/presentation.xml"].decode()
    entries = list(re.finditer(r'<p:sldId id="(\d+)"[^>]*/>', presentation))
    slide_id = 1 + max(int(entry.group(1)) for entry in entries)
    position = entries[params["after"] - 1].end() if params["after"] else entries[0].start()
    entry = f'<p:sldId id="{slide_id}" r:id="{rel_id}"/>'
    parts["ppt/presentation.xml"] = (presentation[:position] + entry + presentation[position:]).encode()
    return o.write_package(parts)


def check_pptx_slides(case, inputs: tuple[bytes, ...], output: bytes) -> list[str]:
    before, after = o.read_package(inputs[0]), o.read_package(output)
    expect = case.expect
    faults = o.package_faults(output) + o.untouched_faults(before, after, expect["touched"], expect["added"])
    old, new = o.pptx_slides(before), o.pptx_slides(after)
    if len(new) != len(old) + 1:
        return faults + [f"{len(new)} slides, expected {len(old) + 1}"]
    position = expect["position"]
    added_id, added_part = new[position]
    kept = new[:position] + new[position + 1 :]
    if kept != old:
        faults.append(f"slides {kept} around the new slide, expected {old} (slide id and part of each slide)")
    if added_part in before or added_id in {slide_id for slide_id, _ in old} or not 256 <= int(added_id) < 2**31:
        faults.append(f"the new slide {added_id} at {added_part} reuses a locator or has an id outside 256 to 2147483647")
    if added_part in after:
        texts = list(o.slide_shapes(after[added_part]).values())
        missing = [value for value in expect["texts"] if value not in texts]
        if missing:
            faults.append(f"{added_part}: no shape has the text {missing}")
        if not any(rel.type == "slideLayout" for rel in o.relationships(after, added_part).values()):
            faults.append(f"{added_part}: the slide has no slide layout relationship")
    return faults


def data_sheet(pick: Picker, rows: int, totals: bool, strings: list[str]) -> str:
    xml_rows = []
    for row in range(1, rows + 2):
        cells = []
        for column, letter in enumerate("ABCDE"):
            address = f"{letter}{row}"
            if row == 1:
                strings.append(f"<t>{('Item', 'Q1', 'Q2', 'Q3', 'Total')[column]}</t>")
                cells.append(f'<c r="{address}" t="s"><v>{len(strings) - 1}</v></c>')
            elif column == 0:
                strings.append(f"<t>{o.text(pick.choice(f'item{row}', text.SUBJECTS))}</t>")
                cells.append(f'<c r="{address}" t="s"><v>{len(strings) - 1}</v></c>')
            elif letter == "E":
                cells.append(f'<c r="{address}"><f>SUM(B{row}:D{row})</f></c>')
            else:
                cells.append(f'<c r="{address}"><v>{pick.int(f"n{address}", 1, 999)}</v></c>')
        xml_rows.append(f'<row r="{row}">{"".join(cells)}</row>')
    if totals:
        row = rows + 2
        cells = "".join(f'<c r="{letter}{row}"><f>SUM({letter}2:{letter}{rows + 1})</f></c>' for letter in "BCD")
        xml_rows.append(f'<row r="{row}">{cells}</row>')
    return "".join(xml_rows)


def build_xlsx_delete_row(pick: Picker) -> Built:
    rows = pick.int("rows", 3, 8)
    strings: list[str] = []
    sheet, _ = text.numbers_sheet(pick, rows, strings)
    sheet = sheet.replace(' t="s"', ' s="1" t="s"')
    notes = text.notes_sheet(pick, strings)
    data = o.write_package(o.xlsx_package(f"Book {pick.key}", [("Data", o.sheet_xml(sheet)), ("Notes", notes)], strings, bold=True))
    at = pick.int("at", 2, rows)
    return Built(
        (data,), {"sheet": "Data", "at": at},
        {"touched": ["xl/worksheets/sheet1.xml"], "added": [],
         "cells": {}, "deleted_row": {"Data": at}},
        {"format": "xlsx", "family": "structure"},
    )


def build_xlsx_insert_row(pick: Picker) -> Built:
    rows = pick.int("rows", 3, 8)
    append = pick.int("append", 0, 1) == 1
    strings: list[str] = []
    sheet = data_sheet(pick, rows, not append, strings)
    notes = text.notes_sheet(pick, strings)
    data = o.write_package(o.xlsx_package(f"Book {pick.key}", [("Data", o.sheet_xml(sheet)), ("Notes", notes)], strings))
    at = rows + 2 if append else pick.int("at", 2, rows + 1)
    values = [pick.choice("item", text.REPLACEMENTS)] + [str(pick.int(f"value{c}", 1, 999)) for c in range(3)]
    expected = {f"A{at}": {"kind": "s", "value": values[0]}}
    expected.update({f"{letter}{at}": {"kind": "n", "value": value} for letter, value in zip("BCD", values[1:])})
    return Built(
        (data,),
        {"sheet": "Data", "at": at, "values": values},
        {
            "touched": ["xl/worksheets/sheet1.xml", "xl/sharedStrings.xml", "xl/workbook.xml"],
            "added": ["xl/calcChain.xml"],
            "cells": {"Data": expected},
            "inserted_row": {"Data": at},
        },
        {"format": "xlsx", "family": "structure", "place": "append" if append else "middle"},
    )


def apply_xlsx_delete_row(inputs: tuple[bytes, ...], params: dict) -> bytes:
    return apply_row(inputs, params, -1)


def apply_xlsx_insert_row(inputs: tuple[bytes, ...], params: dict) -> bytes:
    return apply_row(inputs, params, 1)


def apply_row(inputs: tuple[bytes, ...], params: dict, delta: int) -> bytes:
    parts = o.read_package(inputs[0])
    part = o.xlsx_sheets(parts)[params["sheet"]]
    sheet = parts[part].decode()
    at = params["at"]
    if delta < 0:
        sheet = re.sub(rf'<row r="{at}">.*?</row>', "", sheet)
    sheet = re.sub(r'(<row r=")(\d+)', lambda m: f"{m[1]}{int(m[2]) + delta * (int(m[2]) >= at)}", sheet)
    sheet = re.sub(r'(<c r=")([A-Z]+\d+)', lambda m: m[1] + text.shift_formula(m[2], at, delta), sheet)
    sheet = re.sub(r"(<f>)(.*?)(</f>)", lambda m: m[1] + text.shift_formula(m[2], at, delta) + m[3], sheet)
    if delta > 0:
        cells = text.cell_xml(f"A{at}", "string", params["values"][0])
        cells += "".join(text.cell_xml(f"{letter}{at}", "number", value) for letter, value in zip("BCD", params["values"][1:]))
        new_row = f'<row r="{at}">{cells}</row>'
        following = re.search(rf'<row r="{at + 1}"', sheet)
        position = following.start() if following else sheet.index("</sheetData>")
        sheet = sheet[:position] + new_row + sheet[position:]
    parts[part] = sheet.encode()
    return text.recalculate(parts) if delta > 0 else o.write_package(parts)
