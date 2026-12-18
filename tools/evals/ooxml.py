from __future__ import annotations

import io
import posixpath
import re
import sys
import zipfile
from dataclasses import dataclass
from pathlib import Path
from xml.etree import ElementTree
from xml.sax.saxutils import escape, quoteattr

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import check_ooxml_package  # noqa: E402

Parts = dict[str, bytes]

W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
W14 = "http://schemas.microsoft.com/office/word/2010/wordml"
MC = "http://schemas.openxmlformats.org/markup-compatibility/2006"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"
P = "http://schemas.openxmlformats.org/presentationml/2006/main"
S = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
C = "http://schemas.openxmlformats.org/drawingml/2006/chart"
XDR = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"
PKG_REL = "http://schemas.openxmlformats.org/package/2006/relationships"
CT = "http://schemas.openxmlformats.org/package/2006/content-types"
REL_TYPE = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"

CONTENT_TYPES = "[Content_Types].xml"
MAX_PART = 64 << 20
FIXED_TIME = (1980, 1, 1, 0, 0, 0)
DECLARATION = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'


class PackageError(Exception):
    pass


def q(namespace: str, local: str) -> str:
    return f"{{{namespace}}}{local}"


def write_package(parts: Parts) -> bytes:
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w", zipfile.ZIP_STORED) as package:
        for name, data in parts.items():
            info = zipfile.ZipInfo(name, date_time=FIXED_TIME)
            info.create_system = 0
            info.external_attr = 0
            package.writestr(info, data)
    return stream.getvalue()


def read_package(data: bytes) -> Parts:
    try:
        package = zipfile.ZipFile(io.BytesIO(data))
    except zipfile.BadZipFile as error:
        raise PackageError(f"not a ZIP package: {error}") from error
    parts: Parts = {}
    with package:
        for info in package.infolist():
            if info.is_dir():
                continue
            if info.filename in parts:
                raise PackageError(f"two ZIP entries have the name {info.filename}")
            if info.file_size > MAX_PART:
                raise PackageError(f"{info.filename} is above {MAX_PART} bytes")
            parts[info.filename] = package.read(info)
    return parts


def package_faults(data: bytes) -> list[str]:
    try:
        package = zipfile.ZipFile(io.BytesIO(data))
    except zipfile.BadZipFile as error:
        return [f"not a ZIP package: {error}"]
    with package:
        return check_ooxml_package.check_package(package)


def xml(data: bytes) -> ElementTree.Element:
    return ElementTree.fromstring(data)


def rels_name(source: str) -> str:
    return posixpath.join(posixpath.dirname(source), "_rels", posixpath.basename(source) + ".rels")


@dataclass(frozen=True)
class Rel:
    id: str
    type: str
    target: str


def relationships(parts: Parts, source: str) -> dict[str, Rel]:
    data = parts.get(rels_name(source))
    if data is None:
        return {}
    found = {}
    for rel in xml(data).iter(q(PKG_REL, "Relationship")):
        target = rel.get("Target", "")
        if rel.get("TargetMode") != "External":
            base = "" if target.startswith("/") else posixpath.dirname(source)
            target = posixpath.normpath(posixpath.join(base, target)).lstrip("/")
        found[rel.get("Id", "")] = Rel(rel.get("Id", ""), rel.get("Type", "").rsplit("/", 1)[-1], target)
    return found


def add_types(parts: Parts, overrides: dict[str, str], defaults: dict[str, str]) -> None:
    types = parts[CONTENT_TYPES].decode()
    for extension, kind in defaults.items():
        if f'Extension="{extension}"' not in types:
            types = types.replace("<Override", f'<Default Extension="{extension}" ContentType="{kind}"/><Override', 1)
    added = "".join(f'<Override PartName="/{name}" ContentType="{kind}"/>' for name, kind in overrides.items())
    parts[CONTENT_TYPES] = types.replace("</Types>", added + "</Types>").encode()


def add_relationship(parts: Parts, source: str, kind: str, target: str) -> str:
    name = rels_name(source)
    if name not in parts:
        parts[name] = rels([("rId1", kind, target)])
        return "rId1"
    document = parts[name].decode()
    rel_id = "rId" + str(1 + max(int(n) for n in re.findall(r'Id="rId(\d+)"', document)))
    entry = f'<Relationship Id="{rel_id}" Type="{REL_TYPE}{kind}" Target="{target}"/>'
    parts[name] = document.replace("</Relationships>", entry + "</Relationships>").encode()
    return rel_id


def content_type(parts: Parts, name: str) -> str | None:
    tree = xml(parts[CONTENT_TYPES])
    for override in tree.iter(q(CT, "Override")):
        if override.get("PartName", "").lstrip("/") == name:
            return override.get("ContentType")
    extension = name.rsplit(".", 1)[-1].lower()
    for default in tree.iter(q(CT, "Default")):
        if default.get("Extension", "").lower() == extension:
            return default.get("ContentType")
    return None


@dataclass(frozen=True)
class Paragraph:
    locator: str | None
    text: str


def paragraph_text(paragraph: ElementTree.Element) -> str:
    pieces = []
    for node in paragraph.iter():
        if node.tag == q(W, "t"):
            pieces.append(node.text or "")
        elif node.tag == q(W, "tab"):
            pieces.append("\t")
    return "".join(pieces)


def docx_paragraphs(data: bytes) -> list[Paragraph]:
    return [Paragraph(p.get(q(W14, "paraId")), paragraph_text(p)) for p in xml(data).iter(q(W, "p"))]


def docx_table_rows(data: bytes) -> list[list[str]]:
    return [
        ["\n".join(paragraph_text(p) for p in cell.iter(q(W, "p"))) for cell in row.findall(q(W, "tc"))]
        for row in xml(data).iter(q(W, "tr"))
    ]


def pptx_slides(parts: Parts) -> list[tuple[str, str]]:
    rels = relationships(parts, "ppt/presentation.xml")
    slide_list = xml(parts["ppt/presentation.xml"]).find(q(P, "sldIdLst"))
    if slide_list is None:
        return []
    return [(item.get("id", ""), rels[item.get(q(R, "id"), "")].target) for item in slide_list]


def drawing_text(body: ElementTree.Element) -> str:
    return "\n".join("".join(t.text or "" for t in p.iter(q(A, "t"))) for p in body.iter(q(A, "p")))


def slide_shapes(data: bytes) -> dict[str, str]:
    shapes = {}
    for shape in xml(data).iter(q(P, "sp")):
        props = shape.find(f"{q(P, 'nvSpPr')}/{q(P, 'cNvPr')}")
        body = shape.find(q(P, "txBody"))
        shapes[props.get("id", "") if props is not None else ""] = "" if body is None else drawing_text(body)
    return shapes


def xlsx_sheets(parts: Parts) -> dict[str, str]:
    rels = relationships(parts, "xl/workbook.xml")
    sheets = xml(parts["xl/workbook.xml"]).findall(f"{q(S, 'sheets')}/{q(S, 'sheet')}")
    return {sheet.get("name", ""): rels[sheet.get(q(R, "id"), "")].target for sheet in sheets}


def string_item_text(item: ElementTree.Element) -> str:
    """The text of a shared or inline string is its `t` child or the `t` of each run, never of a phonetic run (`rPh`)."""
    direct = item.find(q(S, "t"))
    if direct is not None:
        return direct.text or ""
    return "".join(run.findtext(q(S, "t")) or "" for run in item.findall(q(S, "r")))


def shared_strings(parts: Parts) -> list[str]:
    data = parts.get("xl/sharedStrings.xml")
    return [] if data is None else [string_item_text(item) for item in xml(data).findall(q(S, "si"))]


@dataclass(frozen=True)
class Cell:
    kind: str
    value: str
    formula: str | None = None


def number_text(text: str) -> str:
    value = float(text)
    return str(int(value)) if value.is_integer() and abs(value) < 1e15 else repr(value)


def xlsx_cells(parts: Parts, sheet_part: str) -> dict[str, Cell]:
    strings = shared_strings(parts)
    cells = {}
    for cell in xml(parts[sheet_part]).iter(q(S, "c")):
        kind = cell.get("t", "n")
        raw = cell.findtext(q(S, "v"))
        formula = cell.findtext(q(S, "f"))
        if kind == "s":
            value = strings[int(raw or "0")]
        elif kind == "inlineStr":
            inline = cell.find(q(S, "is"))
            kind, value = "s", "" if inline is None else string_item_text(inline)
        elif kind == "n":
            value = number_text(raw) if raw not in (None, "") else ""
        else:
            value = raw or ""
        cells[cell.get("r", "")] = Cell("s" if kind == "str" and formula is None else kind, value, formula)
    return cells


def split_address(address: str) -> tuple[str, int]:
    match = re.fullmatch(r"\$?([A-Z]{1,3})\$?(\d+)", address)
    if match is None:
        raise ValueError(f"not a cell address: {address}")
    return match.group(1), int(match.group(2))


def column_letter(index: int) -> str:
    letters = ""
    while index:
        index, rest = divmod(index - 1, 26)
        letters = chr(65 + rest) + letters
    return letters


def column_index(letters: str) -> int:
    index = 0
    for letter in letters:
        index = index * 26 + ord(letter) - 64
    return index


def range_values(cells: dict[str, Cell], reference: str) -> list[str]:
    area = reference.rsplit("!", 1)[-1]
    first, _, last = area.partition(":")
    first_column, first_row = split_address(first)
    last_column, last_row = split_address(last or first)
    return [
        cells.get(f"{column_letter(column)}{row}", Cell("n", "")).value
        for row in range(first_row, last_row + 1)
        for column in range(column_index(first_column), column_index(last_column) + 1)
    ]


def attr(value: str) -> str:
    return quoteattr(value)


def text(value: str) -> str:
    return escape(value)


def t_element(tag: str, value: str) -> str:
    space = ' xml:space="preserve"' if value != value.strip() else ""
    return f"<{tag}{space}>{text(value)}</{tag}>"


def content_types(defaults: dict[str, str], overrides: dict[str, str]) -> bytes:
    body = "".join(f'<Default Extension="{ext}" ContentType="{kind}"/>' for ext, kind in defaults.items())
    body += "".join(f'<Override PartName="/{name}" ContentType="{kind}"/>' for name, kind in overrides.items())
    return f'{DECLARATION}<Types xmlns="{CT}">{body}</Types>'.encode()


def rels(entries: list[tuple[str, str, str]]) -> bytes:
    body = "".join(
        f'<Relationship Id="{rid}" Type="{kind if "://" in kind else REL_TYPE + kind}" Target="{target}"/>'
        for rid, kind, target in entries
    )
    return f'{DECLARATION}<Relationships xmlns="{PKG_REL}">{body}</Relationships>'.encode()


BASE_DEFAULTS = {
    "rels": "application/vnd.openxmlformats-package.relationships+xml",
    "xml": "application/xml",
}
DOC_PROPS = {
    "docProps/core.xml": "application/vnd.openxmlformats-package.core-properties+xml",
    "docProps/app.xml": "application/vnd.openxmlformats-officedocument.extended-properties+xml",
}
def core_props(title: str) -> bytes:
    return (
        f'{DECLARATION}<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" '
        'xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" '
        'xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">'
        f"<dc:title>{text(title)}</dc:title><dc:creator>Weavon edit corpus</dc:creator>"
        '<dcterms:created xsi:type="dcterms:W3CDTF">2026-01-01T00:00:00Z</dcterms:created>'
        "</cp:coreProperties>"
    ).encode()


def app_props(application: str) -> bytes:
    return (
        f'{DECLARATION}<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">'
        f"<Application>{application}</Application></Properties>"
    ).encode()


def root_rels(main_part: str) -> bytes:
    return rels(
        [
            ("rId1", "officeDocument", main_part),
            ("rId2", "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties", "docProps/core.xml"),
            ("rId3", "extended-properties", "docProps/app.xml"),
        ]
    )


DOCX_ROOT = (
    f'<w:document xmlns:w="{W}" xmlns:w14="{W14}" xmlns:r="{R}" xmlns:mc="{MC}" mc:Ignorable="w14">'
)
WORD_TYPE = "application/vnd.openxmlformats-officedocument.wordprocessingml."


def docx_package(title: str, body: str, header: str | None = None) -> Parts:
    overrides = {
        "word/document.xml": WORD_TYPE + "document.main+xml",
        "word/styles.xml": WORD_TYPE + "styles+xml",
        "word/settings.xml": WORD_TYPE + "settings+xml",
        **DOC_PROPS,
    }
    doc_rels = [("rId1", "styles", "styles.xml"), ("rId2", "settings", "settings.xml")]
    section = '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>'
    parts: Parts = {}
    if header is not None:
        overrides["word/header1.xml"] = WORD_TYPE + "header+xml"
        doc_rels.append(("rId3", "header", "header1.xml"))
        section = section.replace("<w:pgSz", '<w:headerReference w:type="default" r:id="rId3"/><w:pgSz')
    parts[CONTENT_TYPES] = content_types(BASE_DEFAULTS, overrides)
    parts["_rels/.rels"] = root_rels("word/document.xml")
    parts["word/document.xml"] = f"{DECLARATION}{DOCX_ROOT}<w:body>{body}{section}</w:body></w:document>".encode()
    parts["word/_rels/document.xml.rels"] = rels(doc_rels)
    parts["word/styles.xml"] = (
        f'{DECLARATION}<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr>'
        '<w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>'
        '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
        '<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>'
        '<w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style></w:styles>'
    ).encode()
    parts["word/settings.xml"] = f'{DECLARATION}<w:settings xmlns:w="{W}"><w:defaultTabStop w:val="720"/></w:settings>'.encode()
    if header is not None:
        parts["word/header1.xml"] = (
            f'{DECLARATION}<w:hdr xmlns:w="{W}" xmlns:w14="{W14}" xmlns:r="{R}" xmlns:mc="{MC}" mc:Ignorable="w14">{header}</w:hdr>'
        ).encode()
    parts["docProps/core.xml"] = core_props(title)
    parts["docProps/app.xml"] = app_props("Weavon edit corpus")
    return parts


def w_run(value: str, props: str = "") -> str:
    return f"<w:r>{f'<w:rPr>{props}</w:rPr>' if props else ''}{t_element('w:t', value)}</w:r>"


def w_paragraph(para_id: str, inner: str, style: str | None = None) -> str:
    props = f'<w:pPr><w:pStyle w:val="{style}"/></w:pPr>' if style else ""
    return f'<w:p w14:paraId="{para_id}" w14:textId="77777777">{props}{inner}</w:p>'


def w_table(rows: list[list[Paragraph]]) -> str:
    columns = len(rows[0])
    grid = "".join('<w:gridCol w:w="2000"/>' for _ in range(columns))
    body = "".join(
        "<w:tr>" + "".join(f'<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>{w_paragraph(cell.locator, w_run(cell.text))}</w:tc>' for cell in row) + "</w:tr>"
        for row in rows
    )
    return f'<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>'


PRESENTATION_TYPE = "application/vnd.openxmlformats-officedocument.presentationml."
THEME = (
    f'{DECLARATION}<a:theme xmlns:a="{A}" name="Corpus"><a:themeElements><a:clrScheme name="Corpus">'
    '<a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>'
    + "".join(
        f"<a:{name}><a:srgbClr val=\"{value}\"/></a:{name}>"
        for name, value in (
            ("dk2", "1F497D"), ("lt2", "EEECE1"), ("accent1", "4F81BD"), ("accent2", "C0504D"), ("accent3", "9BBB59"),
            ("accent4", "8064A2"), ("accent5", "4BACC6"), ("accent6", "F79646"), ("hlink", "0000FF"), ("folHlink", "800080"),
        )
    )
    + '</a:clrScheme><a:fontScheme name="Corpus">'
    + "".join(f'<a:{kind}><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:{kind}>' for kind in ("majorFont", "minorFont"))
    + '</a:fontScheme><a:fmtScheme name="Corpus"><a:fillStyleLst>'
    + '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>' * 3
    + "</a:fillStyleLst><a:lnStyleLst>"
    + '<a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>' * 3
    + "</a:lnStyleLst><a:effectStyleLst>"
    + "<a:effectStyle><a:effectLst/></a:effectStyle>" * 3
    + "</a:effectStyleLst><a:bgFillStyleLst>"
    + '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>' * 3
    + "</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"
).encode()
GROUP_PROPS = '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
COLOR_MAP = (("bg1", "lt1"), ("tx1", "dk1"), ("bg2", "lt2"), ("tx2", "dk2"), *((f"accent{n}",) * 2 for n in range(1, 7)), ("hlink",) * 2, ("folHlink",) * 2)
CLR_MAP = " ".join(f'{name}="{color}"' for name, color in COLOR_MAP)
P_ROOT = f'xmlns:a="{A}" xmlns:r="{R}" xmlns:p="{P}"'


def p_shape(shape_id: int, name: str, paragraphs: list[str], y: int) -> str:
    body = "".join(f"<a:p>{inner}</a:p>" for inner in paragraphs)
    return (
        f'<p:sp><p:nvSpPr><p:cNvPr id="{shape_id}" name={attr(name)}/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>'
        f'<p:spPr><a:xfrm><a:off x="457200" y="{y}"/><a:ext cx="8229600" cy="914400"/></a:xfrm>'
        '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr>'
        f'<p:txBody><a:bodyPr wrap="square"/><a:lstStyle/>{body}</p:txBody></p:sp>'
    )


def a_run(value: str, props: str = "") -> str:
    return f'<a:r><a:rPr lang="en-US"{props}/>{t_element("a:t", value)}</a:r>'


def slide_xml(shapes: str) -> bytes:
    return (
        f"{DECLARATION}<p:sld {P_ROOT}><p:cSld><p:spTree>{GROUP_PROPS}{shapes}</p:spTree></p:cSld>"
        "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"
    ).encode()


def pptx_package(title: str, slides: list[bytes]) -> Parts:
    overrides = {
        "ppt/presentation.xml": PRESENTATION_TYPE + "presentation.main+xml",
        "ppt/slideMasters/slideMaster1.xml": PRESENTATION_TYPE + "slideMaster+xml",
        "ppt/slideLayouts/slideLayout1.xml": PRESENTATION_TYPE + "slideLayout+xml",
        "ppt/theme/theme1.xml": "application/vnd.openxmlformats-officedocument.theme+xml",
        **{f"ppt/slides/slide{n}.xml": PRESENTATION_TYPE + "slide+xml" for n in range(1, len(slides) + 1)},
        **DOC_PROPS,
    }
    slide_ids = "".join(f'<p:sldId id="{255 + n}" r:id="rId{n + 2}"/>' for n in range(1, len(slides) + 1))
    parts: Parts = {
        CONTENT_TYPES: content_types(BASE_DEFAULTS, overrides),
        "_rels/.rels": root_rels("ppt/presentation.xml"),
        "ppt/presentation.xml": (
            f'{DECLARATION}<p:presentation {P_ROOT}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>'
            f'<p:sldIdLst>{slide_ids}</p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>'
        ).encode(),
        "ppt/_rels/presentation.xml.rels": rels(
            [("rId1", "slideMaster", "slideMasters/slideMaster1.xml"), ("rId2", "theme", "theme/theme1.xml")]
            + [(f"rId{n + 2}", "slide", f"slides/slide{n}.xml") for n in range(1, len(slides) + 1)]
        ),
        "ppt/slideMasters/slideMaster1.xml": (
            f'{DECLARATION}<p:sldMaster {P_ROOT}><p:cSld><p:spTree>{GROUP_PROPS}</p:spTree></p:cSld><p:clrMap {CLR_MAP}/>'
            '<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>'
        ).encode(),
        "ppt/slideMasters/_rels/slideMaster1.xml.rels": rels(
            [("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"), ("rId2", "theme", "../theme/theme1.xml")]
        ),
        "ppt/slideLayouts/slideLayout1.xml": (
            f'{DECLARATION}<p:sldLayout {P_ROOT} preserve="1"><p:cSld name="Blank"><p:spTree>{GROUP_PROPS}</p:spTree></p:cSld>'
            "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"
        ).encode(),
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels": rels([("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")]),
        "ppt/theme/theme1.xml": THEME,
    }
    for n, slide in enumerate(slides, 1):
        parts[f"ppt/slides/slide{n}.xml"] = slide
        parts[f"ppt/slides/_rels/slide{n}.xml.rels"] = rels([("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")])
    parts["docProps/core.xml"] = core_props(title)
    parts["docProps/app.xml"] = app_props("Weavon edit corpus")
    return parts


SHEET_TYPE = "application/vnd.openxmlformats-officedocument.spreadsheetml."


def styles(bold: bool) -> bytes:
    extra = '<xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/>' if bold else ""
    return (
        f'{DECLARATION}<styleSheet xmlns="{S}"><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font>'
        '<font><b/><sz val="11"/><name val="Calibri"/></font></fonts>'
        '<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>'
        '<borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>'
        '<cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>'
        f'<cellXfs count="{1 + int(bold)}"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>'
        f'{extra}</cellXfs>'
        '<cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>'
    ).encode()


def sheet_xml(rows: str) -> bytes:
    return (
        f'{DECLARATION}<worksheet xmlns="{S}" xmlns:r="{R}"><sheetData>{rows}</sheetData>'
        '<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/></worksheet>'
    ).encode()


def shared_strings_xml(items: list[str]) -> bytes:
    body = "".join(f"<si>{item}</si>" for item in items)
    return f'{DECLARATION}<sst xmlns="{S}" count="{len(items)}" uniqueCount="{len(items)}">{body}</sst>'.encode()


def xlsx_package(title: str, sheets: list[tuple[str, bytes]], strings: list[str], *, bold: bool = False) -> Parts:
    overrides = {
        "xl/workbook.xml": SHEET_TYPE + "sheet.main+xml",
        "xl/styles.xml": SHEET_TYPE + "styles+xml",
        "xl/sharedStrings.xml": SHEET_TYPE + "sharedStrings+xml",
        **{f"xl/worksheets/sheet{n}.xml": SHEET_TYPE + "worksheet+xml" for n in range(1, len(sheets) + 1)},
        **DOC_PROPS,
    }
    sheet_list = "".join(f'<sheet name={attr(name)} sheetId="{n}" r:id="rId{n + 2}"/>' for n, (name, _) in enumerate(sheets, 1))
    parts: Parts = {
        CONTENT_TYPES: content_types(BASE_DEFAULTS, overrides),
        "_rels/.rels": root_rels("xl/workbook.xml"),
        "xl/workbook.xml": f'{DECLARATION}<workbook xmlns="{S}" xmlns:r="{R}"><sheets>{sheet_list}</sheets></workbook>'.encode(),
        "xl/_rels/workbook.xml.rels": rels(
            [("rId1", "styles", "styles.xml"), ("rId2", "sharedStrings", "sharedStrings.xml")]
            + [(f"rId{n + 2}", "worksheet", f"worksheets/sheet{n}.xml") for n in range(1, len(sheets) + 1)]
        ),
        "xl/styles.xml": styles(bold),
        "xl/sharedStrings.xml": shared_strings_xml(strings),
    }
    for n, (_, data) in enumerate(sheets, 1):
        parts[f"xl/worksheets/sheet{n}.xml"] = data
    parts["docProps/core.xml"] = core_props(title)
    parts["docProps/app.xml"] = app_props("Weavon edit corpus")
    return parts


def untouched_faults(before: Parts, after: Parts, touched: list[str], added_prefixes: list[str]) -> list[str]:
    faults = []
    for name, data in before.items():
        if name in touched:
            continue
        if name not in after:
            faults.append(f"{name}: an untouched part is missing")
        elif after[name] != data:
            faults.append(f"{name}: an untouched part changed")
    for name in after:
        if name not in before and not any(name.startswith(prefix) for prefix in added_prefixes):
            faults.append(f"{name}: a new part outside {added_prefixes or 'the allowed parts'}")
    return faults
