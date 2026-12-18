"""Chart edits of the Office edit gate (claim M39) add an editable chart to a slide or a sheet.

A chart is editable when Office can open its data. Each series takes its
values through a `c:numRef` formula, and the formula resolves to cells that
hold the cached values. For a PPTX chart, the cells are in the embedded
workbook (`c:externalData`). For an XLSX chart, they are in the host workbook.
"""

from __future__ import annotations

import re
from xml.etree import ElementTree

import office_text as text
import ooxml as o
from corpus import Built, Op, Picker

TYPES = ("bar", "line", "area", "pie", "scatter")
MONTHS = ("Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug")
REGIONS = ("North", "South", "East")
CHART_TYPE = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml"
DRAWING_TYPE = "application/vnd.openxmlformats-officedocument.drawing+xml"
WORKBOOK_TYPE = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
CHART_URI = "http://schemas.openxmlformats.org/drawingml/2006/chart"


def chart_spec(pick: Picker, kind: str) -> dict:
    points = pick.int("points", 3, 6)
    series_count = 1 if kind == "pie" else pick.int("series", 1, 3)
    if kind == "scatter":
        categories = [str(value) for value in sorted(pick.sample("x", range(1, 40), points))]
    else:
        start = pick.int("start", 0, len(MONTHS) - points)
        categories = list(MONTHS[start : start + points])
    series = [
        {"name": REGIONS[s], "values": [str(pick.int(f"v{s}/{p}", 5, 500)) for p in range(points)]}
        for s in range(series_count)
    ]
    return {"type": kind, "title": f"{kind.title()} chart {pick.int('title', 1, 99)}", "categories": categories, "series": series}


def data_rows(spec: dict) -> list[list[str]]:
    header = ["Category"] + [series["name"] for series in spec["series"]]
    body = [[category] + [series["values"][i] for series in spec["series"]] for i, category in enumerate(spec["categories"])]
    return [header] + body


def data_sheet(spec: dict, strings: list[str]) -> bytes:
    numeric_first = spec["type"] == "scatter"
    rows = []
    for r, values in enumerate(data_rows(spec), 1):
        cells = []
        for c, value in enumerate(values):
            address = f"{o.column_letter(c + 1)}{r}"
            if r > 1 and (c > 0 or numeric_first):
                cells.append(f'<c r="{address}"><v>{value}</v></c>')
            else:
                strings.append(f"<t>{o.text(value)}</t>")
                cells.append(f'<c r="{address}" t="s"><v>{len(strings) - 1}</v></c>')
        rows.append(f'<row r="{r}">{"".join(cells)}</row>')
    return o.sheet_xml("".join(rows))


def cache(tag: str, values: list[str]) -> str:
    points = "".join(f'<c:pt idx="{i}"><c:v>{o.text(value)}</c:v></c:pt>' for i, value in enumerate(values))
    code = "<c:formatCode>General</c:formatCode>" if tag == "numCache" else ""
    return f'<c:{tag}>{code}<c:ptCount val="{len(values)}"/>{points}</c:{tag}>'


def reference(sheet: str, column: int, first: int, last: int) -> str:
    letter = o.column_letter(column)
    return f"{sheet}!${letter}${first}" + (f":${letter}${last}" if last != first else "")


def chart_xml(spec: dict, sheet: str, external: bool) -> bytes:
    kind, rows = spec["type"], len(spec["categories"]) + 1
    category_tag = "numRef" if kind == "scatter" else "strRef"
    category_cache = "numCache" if kind == "scatter" else "strCache"
    categories = f"<c:{category_tag}><c:f>{reference(sheet, 1, 2, rows)}</c:f>{cache(category_cache, spec['categories'])}</c:{category_tag}>"
    series_xml = ""
    for s, series in enumerate(spec["series"]):
        name = f"<c:tx><c:strRef><c:f>{reference(sheet, s + 2, 1, 1)}</c:f>{cache('strCache', [series['name']])}</c:strRef></c:tx>"
        values = f"<c:numRef><c:f>{reference(sheet, s + 2, 2, rows)}</c:f>{cache('numCache', series['values'])}</c:numRef>"
        if kind == "scatter":
            data = f"<c:xVal>{categories}</c:xVal><c:yVal>{values}</c:yVal><c:smooth val=\"0\"/>"
        else:
            data = f"<c:cat>{categories}</c:cat><c:val>{values}</c:val>"
        series_xml += f'<c:ser><c:idx val="{s}"/><c:order val="{s}"/>{name}{data}</c:ser>'
    axes_ids = '<c:axId val="500100"/><c:axId val="500200"/>'
    head = {
        "bar": '<c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>',
        "line": '<c:grouping val="standard"/><c:varyColors val="0"/>',
        "area": '<c:grouping val="standard"/><c:varyColors val="0"/>',
        "pie": '<c:varyColors val="1"/>',
        "scatter": '<c:scatterStyle val="lineMarker"/><c:varyColors val="0"/>',
    }[kind]
    tail = {"line": '<c:marker val="1"/>' + axes_ids, "pie": '<c:firstSliceAng val="0"/>'}.get(kind, axes_ids)
    first_axis = "valAx" if kind == "scatter" else "catAx"
    axes = "" if kind == "pie" else (
        f'<c:{first_axis}><c:axId val="500100"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/>'
        f'<c:axPos val="b"/><c:crossAx val="500200"/></c:{first_axis}>'
        '<c:valAx><c:axId val="500200"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/>'
        '<c:axPos val="l"/><c:crossAx val="500100"/></c:valAx>'
    )
    title = (
        f"<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>{o.text(spec['title'])}</a:t></a:r></a:p></c:rich></c:tx>"
        '<c:overlay val="0"/></c:title><c:autoTitleDeleted val="0"/>'
    )
    data_link = '<c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData>' if external else ""
    return (
        f'{o.DECLARATION}<c:chartSpace xmlns:c="{o.C}" xmlns:a="{o.A}" xmlns:r="{o.R}"><c:chart>{title}'
        f"<c:plotArea><c:layout/><c:{kind}Chart>{head}{series_xml}{tail}</c:{kind}Chart>{axes}</c:plotArea>"
        f'<c:legend><c:legendPos val="r"/><c:overlay val="0"/></c:legend><c:plotVisOnly val="1"/></c:chart>{data_link}</c:chartSpace>'
    ).encode()


def add_types(parts: o.Parts, overrides: dict[str, str], defaults: dict[str, str]) -> None:
    types = parts[o.CONTENT_TYPES].decode()
    for extension, kind in defaults.items():
        if f'Extension="{extension}"' not in types:
            types = types.replace("<Override", f'<Default Extension="{extension}" ContentType="{kind}"/><Override', 1)
    added = "".join(f'<Override PartName="/{name}" ContentType="{kind}"/>' for name, kind in overrides.items())
    parts[o.CONTENT_TYPES] = types.replace("</Types>", added + "</Types>").encode()


def add_relationship(parts: o.Parts, source: str, kind: str, target: str) -> str:
    name = o.rels_name(source)
    if name not in parts:
        parts[name] = o.rels([("rId1", kind, target)])
        return "rId1"
    rels = parts[name].decode()
    rel_id = "rId" + str(1 + max(int(n) for n in re.findall(r'Id="rId(\d+)"', rels)))
    entry = f'<Relationship Id="{rel_id}" Type="{o.REL_TYPE}{kind}" Target="{target}"/>'
    parts[name] = rels.replace("</Relationships>", entry + "</Relationships>").encode()
    return rel_id


def chart_frame(rel_id: str, shape_id: int, prefix: str) -> str:
    graphic = f'<a:graphic><a:graphicData uri="{CHART_URI}"><c:chart xmlns:c="{o.C}" r:id="{rel_id}"/></a:graphicData></a:graphic>'
    if prefix == "p":
        return (
            f'<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{shape_id}" name="Chart {shape_id}"/><p:cNvGraphicFramePr/><p:nvPr/>'
            '</p:nvGraphicFramePr><p:xfrm><a:off x="1524000" y="1397000"/><a:ext cx="6096000" cy="4064000"/></p:xfrm>'
            f"{graphic}</p:graphicFrame>"
        )
    anchor = "".join(
        f"<xdr:{edge}><xdr:col>{col}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:{edge}>"
        for edge, col, row in (("from", 6, 1), ("to", 14, 18))
    )
    return (
        f"<xdr:twoCellAnchor>{anchor}<xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{shape_id}\" name=\"Chart 1\"/>"
        '<xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm>'
        f"{graphic}</xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>"
    )


def build_pptx_chart(kind: str):
    def build(pick: Picker) -> Built:
        count = pick.int("slides", 1, 3)
        slides = [
            o.slide_xml(o.p_shape(2, "Title", [o.a_run(f"Results {n}", ' b="1"')], 457200)) for n in range(1, count + 1)
        ]
        part = f"ppt/slides/slide{pick.int('target', 1, count)}.xml"
        spec = chart_spec(pick, kind)
        data = o.write_package(o.pptx_package(f"Deck {pick.key}", slides))
        return Built(
            (data,),
            {"part": part, "chart": spec},
            {"touched": [part, o.rels_name(part), o.CONTENT_TYPES], "added": ["ppt/charts/", "ppt/embeddings/"], "host": part, "chart": spec},
            {"format": "pptx", "family": "chart", "chart": kind},
        )

    return build


def apply_pptx_chart(inputs: tuple[bytes, ...], params: dict) -> bytes:
    parts = o.read_package(inputs[0])
    spec, slide = params["chart"], params["part"]
    number = 1 + sum(1 for name in parts if name.startswith("ppt/charts/chart"))
    chart, workbook = f"ppt/charts/chart{number}.xml", f"ppt/embeddings/Microsoft_Excel_Worksheet{number}.xlsx"
    strings: list[str] = []
    sheet = data_sheet(spec, strings)
    parts[workbook] = o.write_package(o.xlsx_package("Chart data", [("Sheet1", sheet)], strings))
    parts[chart] = chart_xml(spec, "Sheet1", external=True)
    parts[o.rels_name(chart)] = o.rels([("rId1", "package", f"../embeddings/Microsoft_Excel_Worksheet{number}.xlsx")])
    add_types(parts, {chart: CHART_TYPE}, {"xlsx": WORKBOOK_TYPE})
    rel_id = add_relationship(parts, slide, "chart", f"../charts/chart{number}.xml")
    document = parts[slide].decode()
    shape_id = 1 + max(int(n) for n in re.findall(r'<p:cNvPr id="(\d+)"', document))
    parts[slide] = document.replace("</p:spTree>", chart_frame(rel_id, shape_id, "p") + "</p:spTree>").encode()
    return o.write_package(parts)


def build_xlsx_chart(kind: str):
    def build(pick: Picker) -> Built:
        spec = chart_spec(pick, kind)
        strings: list[str] = []
        sheet = data_sheet(spec, strings)
        notes = text.notes_sheet(pick, strings)
        data = o.write_package(o.xlsx_package(f"Book {pick.key}", [("Data", sheet), ("Notes", notes)], strings))
        part = "xl/worksheets/sheet1.xml"
        rows, columns = len(spec["categories"]) + 1, len(spec["series"]) + 1
        return Built(
            (data,),
            {"sheet": "Data", "range": f"A1:{o.column_letter(columns)}{rows}", "type": kind, "title": spec["title"]},
            {
                "touched": [part, o.CONTENT_TYPES],
                "added": ["xl/drawings/", "xl/charts/", "xl/worksheets/_rels/"],
                "host": part,
                "chart": spec,
            },
            {"format": "xlsx", "family": "chart", "chart": kind},
        )

    return build


def spec_from_sheet(cells: dict[str, o.Cell], area: str, kind: str, title: str) -> dict:
    last = area.split(":")[1]
    last_column, last_row = o.split_address(last)
    columns = o.column_index(last_column)

    def value(column: int, row: int) -> str:
        return cells[f"{o.column_letter(column)}{row}"].value

    return {
        "type": kind,
        "title": title,
        "categories": [value(1, r) for r in range(2, last_row + 1)],
        "series": [{"name": value(c, 1), "values": [value(c, r) for r in range(2, last_row + 1)]} for c in range(2, columns + 1)],
    }


def apply_xlsx_chart(inputs: tuple[bytes, ...], params: dict) -> bytes:
    parts = o.read_package(inputs[0])
    sheet_part = o.xlsx_sheets(parts)[params["sheet"]]
    spec = spec_from_sheet(o.xlsx_cells(parts, sheet_part), params["range"], params["type"], params["title"])
    drawing, chart = "xl/drawings/drawing1.xml", "xl/charts/chart1.xml"
    parts[chart] = chart_xml(spec, params["sheet"], external=False)
    parts[drawing] = (
        f'{o.DECLARATION}<xdr:wsDr xmlns:xdr="{o.XDR}" xmlns:a="{o.A}" xmlns:r="{o.R}">{chart_frame("rId1", 2, "xdr")}</xdr:wsDr>'
    ).encode()
    parts[o.rels_name(drawing)] = o.rels([("rId1", "chart", "../charts/chart1.xml")])
    add_types(parts, {drawing: DRAWING_TYPE, chart: CHART_TYPE}, {})
    rel_id = add_relationship(parts, sheet_part, "drawing", "../drawings/drawing1.xml")
    document = parts[sheet_part].decode()
    parts[sheet_part] = document.replace("</worksheet>", f'<drawing r:id="{rel_id}"/></worksheet>').encode()
    return o.write_package(parts)


def charts_of(parts: o.Parts, host: str) -> list[str]:
    tree, rels = o.xml(parts[host]), o.relationships(parts, host)
    found = [rels[node.get(o.q(o.R, "id"), "")].target for node in tree.iter(o.q(o.C, "chart"))]
    for drawing in tree.iter(o.q(o.S, "drawing")):
        found += charts_of(parts, rels[drawing.get(o.q(o.R, "id"), "")].target)
    return found


def formula_and_cache(source: ElementTree.Element | None) -> tuple[str | None, list[str]]:
    if source is None:
        return None, []
    formula = source.findtext(f".//{o.q(o.C, 'f')}")
    cached = sorted(source.iter(o.q(o.C, "pt")), key=lambda pt: int(pt.get("idx", "0")))
    return formula, [pt.findtext(o.q(o.C, "v")) or "" for pt in cached]


def same_values(got: list[str], want: list[str], numeric: bool) -> bool:
    if not numeric:
        return got == want
    try:
        return [o.number_text(v) for v in got] == [o.number_text(v) for v in want]
    except ValueError:
        return False


def source_cells(parts: o.Parts, chart: str, formula: str, host_parts: o.Parts) -> list[str]:
    sheet_name = formula.rsplit("!", 1)[0].strip("'")
    link = o.xml(parts[chart]).find(o.q(o.C, "externalData"))
    if link is not None:
        target = o.relationships(parts, chart)[link.get(o.q(o.R, "id"), "")].target
        host_parts = o.read_package(parts[target])
    sheets = o.xlsx_sheets(host_parts)
    if sheet_name not in sheets:
        raise ValueError(f"the chart formula {formula} names no sheet of its workbook")
    return o.range_values(o.xlsx_cells(host_parts, sheets[sheet_name]), formula)


def chart_faults(parts: o.Parts, chart: str, spec: dict) -> list[str]:
    plot = o.xml(parts[chart]).find(f"{o.q(o.C, 'chart')}/{o.q(o.C, 'plotArea')}")
    group = None if plot is None else plot.find(o.q(o.C, f"{spec['type']}Chart"))
    if group is None:
        return [f"{chart}: no c:{spec['type']}Chart in the plot area"]
    series = group.findall(o.q(o.C, "ser"))
    if len(series) != len(spec["series"]):
        return [f"{chart}: {len(series)} series, expected {len(spec['series'])}"]
    scatter = spec["type"] == "scatter"
    faults = []
    for index, (node, want) in enumerate(zip(series, spec["series"])):
        checks = (
            ("name", node.find(o.q(o.C, "tx")), [want["name"]], False),
            ("categories", node.find(o.q(o.C, "xVal" if scatter else "cat")), spec["categories"], scatter),
            ("values", node.find(o.q(o.C, "yVal" if scatter else "val")), want["values"], True),
        )
        for label, source, expected, numeric in checks:
            formula, cached = formula_and_cache(source)
            if not same_values(cached, expected, numeric):
                faults.append(f"{chart}: series {index} {label} {cached}, expected {expected}")
            elif formula is None:
                faults.append(f"{chart}: series {index} {label} has no formula, so Office cannot edit its data")
            elif not same_values(source_cells(parts, chart, formula, parts), expected, numeric):
                faults.append(f"{chart}: series {index} {label}: the cells of {formula} differ from the cached values")
    return faults


def check_chart(case, inputs: tuple[bytes, ...], output: bytes) -> list[str]:
    before, after = o.read_package(inputs[0]), o.read_package(output)
    expect = case.expect
    faults = o.package_faults(output) + o.untouched_faults(before, after, expect["touched"], expect["added"])
    new = [chart for chart in charts_of(after, expect["host"]) if chart not in before]
    if len(new) != 1:
        return faults + [f"{expect['host']} shows {len(new)} new charts, expected 1"]
    if o.content_type(after, new[0]) != CHART_TYPE:
        faults.append(f"{new[0]}: content type {o.content_type(after, new[0])}, expected {CHART_TYPE}")
    return faults + chart_faults(after, new[0], expect["chart"])


def check_xlsx_chart(case, inputs: tuple[bytes, ...], output: bytes) -> list[str]:
    before, after = o.read_package(inputs[0]), o.read_package(output)
    host = case.expect["host"]
    sheet = next(name for name, part in o.xlsx_sheets(before).items() if part == host)
    want = {address: text.cell_expectation(cell) for address, cell in o.xlsx_cells(before, host).items()}
    return check_chart(case, inputs, output) + text.cell_faults(sheet, o.xlsx_cells(after, host), want)


def chart_ops() -> tuple[Op, ...]:
    return tuple(
        Op(f"{fmt}.insert_chart.{kind}", fmt, 5, build(kind), apply, check)
        for fmt, build, apply, check in (
            ("pptx", build_pptx_chart, apply_pptx_chart, check_chart),
            ("xlsx", build_xlsx_chart, apply_xlsx_chart, check_xlsx_chart),
        )
        for kind in TYPES
    )
