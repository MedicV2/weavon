from __future__ import annotations

import html
import struct
import zlib
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from typing import NamedTuple

from zipper import zip_bytes

DECL = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PKG_REL = "http://schemas.openxmlformats.org/package/2006/relationships"
CT = "application/vnd.openxmlformats-officedocument."
NS_A = "http://schemas.openxmlformats.org/drawingml/2006/main"
NS_W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
NS_P = "http://schemas.openxmlformats.org/presentationml/2006/main"
NS_S = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
HIDDEN = ' hidden="1"'
BOLD_ATTRIBUTE = ' b="1"'
TEXT_BOX = ' txBox="1"'
EMPTY_PARAGRAPH = '<a:p><a:endParaRPr lang="en-GB"/></a:p>'


def esc(value: str) -> str:
    return html.escape(value, quote=True)


@dataclass(frozen=True)
class Meta:
    title: str
    creator: str
    created: str
    description: str | None = None
    custom: tuple[tuple[str, str], ...] = ()


@dataclass(frozen=True)
class Part:
    name: str
    content_type: str | None
    data: str | bytes
    rels: tuple[tuple[str, str, str], ...] = ()


DEFAULTS = (
    ("rels", "application/vnd.openxmlformats-package.relationships+xml"),
    ("xml", "application/xml"),
    ("png", "image/png"),
    ("vml", CT + "vmlDrawing"),
)


def _rels(rels: Sequence[tuple[str, str, str]]) -> str:
    items = "".join(
        f'<Relationship Id="{rid}" Type="{kind if kind.startswith("http") else f"{REL}/{kind}"}" Target="{esc(target)}"/>'
        for rid, kind, target in rels
    )
    return f'{DECL}<Relationships xmlns="{PKG_REL}">{items}</Relationships>'


def _core(meta: Meta) -> str:
    description = f"<dc:description>{esc(meta.description)}</dc:description>" if meta.description is not None else ""
    return (
        f'{DECL}<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" '
        'xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" '
        'xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">'
        f"<dc:title>{esc(meta.title)}</dc:title><dc:creator>{esc(meta.creator)}</dc:creator>{description}"
        f"<cp:lastModifiedBy>{esc(meta.creator)}</cp:lastModifiedBy>"
        f'<dcterms:created xsi:type="dcterms:W3CDTF">{meta.created}</dcterms:created>'
        f'<dcterms:modified xsi:type="dcterms:W3CDTF">{meta.created}</dcterms:modified>'
        "</cp:coreProperties>"
    )


def _custom(meta: Meta) -> str:
    items = "".join(
        f'<property fmtid="{{D5CDD505-2E9C-101B-9397-08002B2CF9AE}}" pid="{pid}" name="{esc(name)}"><vt:lpwstr>{esc(value)}</vt:lpwstr></property>'
        for pid, (name, value) in enumerate(meta.custom, start=2)
    )
    return (
        f'{DECL}<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" '
        f'xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">{items}</Properties>'
    )


def opc(meta: Meta, main: Part, parts: Sequence[Part]) -> bytes:
    parts = [main, *parts, Part("docProps/core.xml", "application/vnd.openxmlformats-package.core-properties+xml", _core(meta))]
    root = [("rId1", "officeDocument", main.name), ("rId2", f"{PKG_REL}/metadata/core-properties", "docProps/core.xml")]
    if meta.custom:
        parts.append(Part("docProps/custom.xml", CT + "custom-properties+xml", _custom(meta)))
        root.append(("rId3", "custom-properties", "docProps/custom.xml"))
    defaults = "".join(f'<Default Extension="{ext}" ContentType="{kind}"/>' for ext, kind in DEFAULTS)
    overrides = "".join(f'<Override PartName="/{p.name}" ContentType="{p.content_type}"/>' for p in parts if p.content_type)
    types = f'{DECL}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">{defaults}{overrides}</Types>'
    members: list[tuple[str, str | bytes]] = [("[Content_Types].xml", types), ("_rels/.rels", _rels(root))]
    for part in parts:
        members.append((part.name, part.data))
        if part.rels:
            folder, _, base = part.name.rpartition("/")
            members.append((f"{folder}/_rels/{base}.rels", _rels(part.rels)))
    return zip_bytes(members)


ZLIB_HEADER = b"\x78\x01"
FINAL_STORED_BLOCK = b"\x01"


def png(width: int, height: int, pixel: Callable[[int, int], tuple[int, int, int]]) -> bytes:
    raw = b"".join(b"\x00" + b"".join(bytes(pixel(x, y)) for x in range(width)) for y in range(height))
    stream = ZLIB_HEADER + FINAL_STORED_BLOCK + struct.pack("<HH", len(raw), len(raw) ^ 0xFFFF) + raw + struct.pack(">I", zlib.adler32(raw))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", stream) + chunk(b"IEND", b"")


W_DOC_NS = (
    f'xmlns:w="{NS_W}" xmlns:r="{REL}" '
    'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" '
    f'xmlns:a="{NS_A}" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"'
)

W_STYLES = (
    f'{DECL}<w:styles xmlns:w="{NS_W}">'
    '<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" w:cs="Calibri"/>'
    '<w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-GB"/></w:rPr></w:rPrDefault>'
    '<w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
    '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>'
    '<w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>'
    '<w:qFormat/><w:rPr><w:sz w:val="48"/><w:szCs w:val="48"/></w:rPr></w:style>'
    '<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>'
    '<w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="240" w:after="80"/><w:outlineLvl w:val="0"/></w:pPr>'
    '<w:rPr><w:b/><w:color w:val="1F3864"/><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr></w:style>'
    '<w:style w:type="paragraph" w:styleId="Header"><w:name w:val="header"/><w:basedOn w:val="Normal"/></w:style>'
    '<w:style w:type="paragraph" w:styleId="Footer"><w:name w:val="footer"/><w:basedOn w:val="Normal"/></w:style>'
    '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/>'
    '<w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:left w:w="108" w:type="dxa"/>'
    '<w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>'
    "</w:styles>"
)


def w_run(value: str, props: str = "", tag: str = "w:t") -> str:
    rpr = f"<w:rPr>{props}</w:rPr>" if props else ""
    return f'<w:r>{rpr}<{tag} xml:space="preserve">{esc(value)}</{tag}></w:r>'


def w_par(*runs: str, style: str | None = None, align: str | None = None) -> str:
    props = (f'<w:pStyle w:val="{style}"/>' if style else "") + (f'<w:jc w:val="{align}"/>' if align else "")
    return f"<w:p>{f'<w:pPr>{props}</w:pPr>' if props else ''}{''.join(runs)}</w:p>"


def w_field(instruction: str, result: str = "") -> str:
    separate = f'<w:r><w:fldChar w:fldCharType="separate"/></w:r>{w_run(result)}' if result else ""
    return (
        f'<w:r><w:fldChar w:fldCharType="begin"/></w:r>{w_run(instruction, tag="w:instrText")}'
        f'{separate}<w:r><w:fldChar w:fldCharType="end"/></w:r>'
    )


def w_table(rows: Sequence[Sequence[str]], widths: Sequence[int], header_fill: str | None = None) -> str:
    border = "".join(f'<w:{side} w:val="single" w:sz="4" w:space="0" w:color="A6A6A6"/>' for side in ("top", "left", "bottom", "right", "insideH", "insideV"))
    grid = "".join(f'<w:gridCol w:w="{w}"/>' for w in widths)
    out = []
    for index, row in enumerate(rows):
        head = index == 0 and header_fill is not None
        cells = []
        for column, value in enumerate(row):
            shade = f'<w:shd w:val="clear" w:color="auto" w:fill="{header_fill}"/>' if head else ""
            props = '<w:b/><w:color w:val="FFFFFF"/>' if head else ""
            align = "right" if column > 0 and index > 0 else None
            cells.append(f'<w:tc><w:tcPr><w:tcW w:w="{widths[column]}" w:type="dxa"/>{shade}</w:tcPr>{w_par(w_run(value, props), align=align)}</w:tc>')
        out.append(f"<w:tr>{''.join(cells)}</w:tr>")
    return f'<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/><w:tblBorders>{border}</w:tblBorders></w:tblPr><w:tblGrid>{grid}</w:tblGrid>{"".join(out)}</w:tbl>'


def w_comment_anchor(comment_id: int, value: str) -> str:
    return (
        f'<w:commentRangeStart w:id="{comment_id}"/>{w_run(value)}<w:commentRangeEnd w:id="{comment_id}"/>'
        f'<w:r><w:commentReference w:id="{comment_id}"/></w:r>'
    )


def w_picture(rid: str, description: str, name: str, cx: int, cy: int) -> str:
    return (
        f'<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/>'
        f'<wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="1" name="Picture 1" descr="{esc(description)}"/>'
        f'<wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect="1"/></wp:cNvGraphicFramePr>'
        '<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic>'
        f'<pic:nvPicPr><pic:cNvPr id="0" name="{esc(name)}"/><pic:cNvPicPr/></pic:nvPicPr>'
        f'<pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>'
        f'<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>'
        "</pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"
    )


IMAGE_RID = "rIdImage"


class Comment(NamedTuple):
    id: int
    author: str
    date: str
    text: str


def docx(
    meta: Meta,
    body: Sequence[str],
    *,
    header: Sequence[str] = (),
    footer: Sequence[str] = (),
    comments: Sequence[Comment] = (),
    image: bytes | None = None,
) -> bytes:
    rels = [("rId1", "styles", "styles.xml")]
    parts = [Part("word/styles.xml", CT + "wordprocessingml.styles+xml", W_STYLES)]
    refs = ""
    for kind, tag, content in (("header", "hdr", header), ("footer", "ftr", footer)):
        if content:
            rels.append((f"rId{kind.title()}", kind, f"{kind}1.xml"))
            parts.append(Part(f"word/{kind}1.xml", CT + f"wordprocessingml.{kind}+xml", f'{DECL}<w:{tag} {W_DOC_NS}>{"".join(content)}</w:{tag}>'))
            refs += f'<w:{kind}Reference w:type="default" r:id="rId{kind.title()}"/>'
    if comments:
        items = "".join(
            f'<w:comment w:id="{comment.id}" w:author="{esc(comment.author)}" w:date="{comment.date}" '
            f'w:initials="{esc("".join(w[0] for w in comment.author.split()))}">{w_par(w_run(comment.text))}</w:comment>'
            for comment in comments
        )
        rels.append(("rIdComments", "comments", "comments.xml"))
        parts.append(Part("word/comments.xml", CT + "wordprocessingml.comments+xml", f'{DECL}<w:comments {W_DOC_NS}>{items}</w:comments>'))
    if image is not None:
        rels.append((IMAGE_RID, "image", "media/image1.png"))
        parts.append(Part("word/media/image1.png", None, image))
    section = (
        f'<w:sectPr>{refs}<w:pgSz w:w="11906" w:h="16838"/>'
        '<w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>'
    )
    document = f'{DECL}<w:document {W_DOC_NS}><w:body>{"".join(body)}{section}</w:body></w:document>'
    main = Part("word/document.xml", CT + "wordprocessingml.document.main+xml", document, tuple(rels))
    return opc(meta, main, parts)


P_NS = f'xmlns:a="{NS_A}" xmlns:r="{REL}" xmlns:p="{NS_P}"'
SLIDE_W, SLIDE_H = 12192000, 6858000
CLR_MAP = 'accent1="accent1" bg1="lt1" accent2="accent2" tx1="dk1" accent3="accent3" bg2="lt2" accent4="accent4" tx2="dk2" folHlink="folHlink" accent5="accent5" hlink="hlink" accent6="accent6"'
GROUP_PROPS = (
    '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
    '<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>'
)


def _theme(name: str) -> str:
    colours = (("dk1", "000000"), ("lt1", "FFFFFF"), ("dk2", "1F2937"), ("lt2", "E7E6E6"), ("accent1", "2F5597"), ("accent2", "ED7D31"),
               ("accent3", "A5A5A5"), ("accent4", "FFC000"), ("accent5", "5B9BD5"), ("accent6", "70AD47"), ("hlink", "0563C1"), ("folHlink", "954F72"))
    scheme = "".join(f"<a:{key}><a:srgbClr val=\"{value}\"/></a:{key}>" for key, value in colours)
    fill = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    line = '<a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>'
    fonts = '<a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/>'
    return (
        f'{DECL}<a:theme xmlns:a="{NS_A}" name="{name}"><a:themeElements>'
        f'<a:clrScheme name="Office">{scheme}</a:clrScheme>'
        f'<a:fontScheme name="Office"><a:majorFont>{fonts}</a:majorFont><a:minorFont>{fonts}</a:minorFont></a:fontScheme>'
        f'<a:fmtScheme name="Office"><a:fillStyleLst>{fill * 3}</a:fillStyleLst><a:lnStyleLst>{line * 3}</a:lnStyleLst>'
        f'<a:effectStyleLst>{"<a:effectStyle><a:effectLst/></a:effectStyle>" * 3}</a:effectStyleLst>'
        f"<a:bgFillStyleLst>{fill * 3}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"
    )


def p_shape(
    sid: int,
    name: str,
    box: tuple[int, int, int, int],
    paragraphs: Sequence[str] = (),
    *,
    size: int = 1800,
    bold: bool = False,
    color: str | None = None,
    alpha: int | None = None,
    fill: str | None = None,
    fill_alpha: int | None = None,
    bullets: bool = False,
    hidden: bool = False,
) -> str:
    """`alpha` and `fill_alpha` are opacities in thousandths of a percent."""
    x, y, cx, cy = box
    fill_xml = ""
    if fill:
        transparency = f'<a:alpha val="{fill_alpha}"/>' if fill_alpha is not None else ""
        fill_xml = f'<a:solidFill><a:srgbClr val="{fill}">{transparency}</a:srgbClr></a:solidFill>'
    text_fill = ""
    if color:
        transparency = f'<a:alpha val="{alpha}"/>' if alpha is not None else ""
        text_fill = f'<a:solidFill><a:srgbClr val="{color}">{transparency}</a:srgbClr></a:solidFill>'
    bullet = '<a:pPr marL="285750" indent="-285750"><a:buFont typeface="Arial"/><a:buChar char="&#8226;"/></a:pPr>' if bullets else ""
    runs = "".join(
        f'<a:p>{bullet}<a:r><a:rPr lang="en-GB" sz="{size}"{BOLD_ATTRIBUTE if bold else ""} dirty="0">{text_fill}</a:rPr><a:t>{esc(value)}</a:t></a:r></a:p>'
        for value in paragraphs
    )
    body = f'<p:txBody><a:bodyPr wrap="square" rtlCol="0" anchor="t"/><a:lstStyle/>{runs or EMPTY_PARAGRAPH}</p:txBody>'
    return (
        f'<p:sp><p:nvSpPr><p:cNvPr id="{sid}" name="{esc(name)}"{HIDDEN if hidden else ""}/><p:cNvSpPr{TEXT_BOX if paragraphs else ""}/><p:nvPr/></p:nvSpPr>'
        f'<p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>'
        f"{fill_xml}</p:spPr>{body}</p:sp>"
    )


@dataclass(frozen=True)
class Slide:
    shapes: tuple[str, ...]
    notes: tuple[str, ...] = ()
    hidden: bool = False
    background: str | None = None


def _placeholder(sid: int, name: str, kind: str, box: tuple[int, int, int, int] | None, paragraphs: Sequence[str] = ()) -> str:
    xfrm = ""
    if box:
        x, y, cx, cy = box
        xfrm = f'<a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>'
    index = ' idx="1"' if kind == "body" else ""
    text_body = ""
    if kind == "body":
        runs = "".join(f'<a:p><a:r><a:rPr lang="en-GB" dirty="0"/><a:t>{esc(value)}</a:t></a:r></a:p>' for value in paragraphs)
        text_body = f"<p:txBody><a:bodyPr/><a:lstStyle/>{runs or EMPTY_PARAGRAPH}</p:txBody>"
    return (
        f'<p:sp><p:nvSpPr><p:cNvPr id="{sid}" name="{name}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr>'
        f'<p:nvPr><p:ph type="{kind}"{index}/></p:nvPr></p:nvSpPr><p:spPr>{xfrm}</p:spPr>{text_body}</p:sp>'
    )


def _notes_tree(paragraphs: Sequence[str], master: bool) -> str:
    image_box = (1143000, 685800, 4572000, 2571750) if master else None
    body_box = (685800, 4400550, 5486400, 3600450) if master else None
    return (
        f"<p:cSld><p:spTree>{GROUP_PROPS}{_placeholder(2, 'Slide Image Placeholder 1', 'sldImg', image_box)}"
        f"{_placeholder(3, 'Notes Placeholder 2', 'body', body_box, paragraphs)}</p:spTree></p:cSld>"
    )


def pptx(meta: Meta, slides: Sequence[Slide]) -> bytes:
    has_notes = any(slide.notes for slide in slides)
    pres_rels = [("rId1", "slideMaster", "slideMasters/slideMaster1.xml"), ("rId2", "theme", "theme/theme1.xml")]
    parts = [
        Part("ppt/slideMasters/slideMaster1.xml", CT + "presentationml.slideMaster+xml",
             f'{DECL}<p:sldMaster {P_NS}><p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg><p:spTree>{GROUP_PROPS}</p:spTree></p:cSld><p:clrMap {CLR_MAP}/>'
             '<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>',
             (("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"), ("rId2", "theme", "../theme/theme1.xml"))),
        Part("ppt/slideLayouts/slideLayout1.xml", CT + "presentationml.slideLayout+xml",
             f'{DECL}<p:sldLayout {P_NS} type="blank" preserve="1"><p:cSld name="Blank"><p:spTree>{GROUP_PROPS}</p:spTree></p:cSld>'
             "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>",
             (("rId1", "slideMaster", "../slideMasters/slideMaster1.xml"),)),
        Part("ppt/theme/theme1.xml", CT + "theme+xml", _theme("Office Theme")),
    ]
    notes_master = ""
    if has_notes:
        pres_rels.append(("rIdNotesMaster", "notesMaster", "notesMasters/notesMaster1.xml"))
        notes_master = '<p:notesMasterIdLst><p:notesMasterId r:id="rIdNotesMaster"/></p:notesMasterIdLst>'
        parts.append(Part("ppt/notesMasters/notesMaster1.xml", CT + "presentationml.notesMaster+xml",
                          f"{DECL}<p:notesMaster {P_NS}>{_notes_tree((), True)}<p:clrMap {CLR_MAP}/></p:notesMaster>",
                          (("rId1", "theme", "../theme/theme2.xml"),)))
        parts.append(Part("ppt/theme/theme2.xml", CT + "theme+xml", _theme("Notes Theme")))
    ids = []
    for number, slide in enumerate(slides, start=1):
        rid = f"rId{number + 2}"
        pres_rels.append((rid, "slide", f"slides/slide{number}.xml"))
        ids.append(f'<p:sldId id="{255 + number}" r:id="{rid}"/>')
        background = ""
        if slide.background:
            background = f'<p:bg><p:bgPr><a:solidFill><a:srgbClr val="{slide.background}"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>'
        slide_rels = [("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")]
        if slide.notes:
            slide_rels.append(("rId2", "notesSlide", f"../notesSlides/notesSlide{number}.xml"))
            parts.append(Part(f"ppt/notesSlides/notesSlide{number}.xml", CT + "presentationml.notesSlide+xml",
                              f'{DECL}<p:notes {P_NS}>{_notes_tree(slide.notes, False)}<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>',
                              (("rId1", "notesMaster", "../notesMasters/notesMaster1.xml"), ("rId2", "slide", f"../slides/slide{number}.xml"))))
        show = ' show="0"' if slide.hidden else ""
        parts.append(Part(f"ppt/slides/slide{number}.xml", CT + "presentationml.slide+xml",
                          f'{DECL}<p:sld {P_NS}{show}><p:cSld>{background}<p:spTree>{GROUP_PROPS}{"".join(slide.shapes)}</p:spTree></p:cSld>'
                          "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>", tuple(slide_rels)))
    presentation = (
        f'{DECL}<p:presentation {P_NS} saveSubsetFonts="1"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>'
        f'{notes_master}<p:sldIdLst>{"".join(ids)}</p:sldIdLst><p:sldSz cx="{SLIDE_W}" cy="{SLIDE_H}"/><p:notesSz cx="6858000" cy="9144000"/>'
        "<p:defaultTextStyle/></p:presentation>"
    )
    main = Part("ppt/presentation.xml", CT + "presentationml.presentation.main+xml", presentation, tuple(pres_rels))
    return opc(meta, main, parts)


BOLD, WHITE, HEADER, MONEY, HIDDEN_FORMAT, PERCENT = 1, 2, 3, 4, 5, 6

X_STYLES = (
    f'{DECL}<styleSheet xmlns="{NS_S}">'
    '<numFmts count="2"><numFmt numFmtId="164" formatCode="#,##0.00"/><numFmt numFmtId="165" formatCode=";;;"/></numFmts>'
    '<fonts count="4"><font><sz val="11"/><name val="Calibri"/><family val="2"/></font>'
    '<font><b/><sz val="11"/><name val="Calibri"/><family val="2"/></font>'
    '<font><sz val="11"/><color rgb="FFFFFFFF"/><name val="Calibri"/><family val="2"/></font>'
    '<font><b/><sz val="11"/><color rgb="FFFFFFFF"/><name val="Calibri"/><family val="2"/></font></fonts>'
    '<fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>'
    '<fill><patternFill patternType="solid"><fgColor rgb="FF1F3864"/><bgColor indexed="64"/></patternFill></fill></fills>'
    '<borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>'
    '<cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>'
    '<cellXfs count="7"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>'
    '<xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/>'
    '<xf numFmtId="0" fontId="2" fillId="0" borderId="0" xfId="0" applyFont="1"/>'
    '<xf numFmtId="0" fontId="3" fillId="2" borderId="0" xfId="0" applyFont="1" applyFill="1"/>'
    '<xf numFmtId="164" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>'
    '<xf numFmtId="165" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>'
    '<xf numFmtId="9" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/></cellXfs>'
    '<cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles>'
    "</styleSheet>"
)


@dataclass(frozen=True)
class Cell:
    value: str | int | float | None = None
    style: int = 0
    formula: str | None = None


class Note(NamedTuple):
    ref: str
    author: str
    text: str


@dataclass(frozen=True)
class Sheet:
    name: str
    rows: tuple[tuple[Cell | str | int | float | None, ...], ...]
    state: str = "visible"
    hidden_rows: frozenset[int] = frozenset()
    hidden_cols: frozenset[int] = frozenset()
    comments: tuple[Note, ...] = ()
    validations: tuple[str, ...] = ()


def column(number: int) -> str:
    letters = ""
    while number:
        number, rest = divmod(number - 1, 26)
        letters = chr(65 + rest) + letters
    return letters


def _cell(ref: str, item: Cell | str | int | float | None, strings: dict[str, int]) -> str:
    cell = item if isinstance(item, Cell) else Cell(item)
    style = f' s="{cell.style}"' if cell.style else ""
    formula = f"<f>{esc(cell.formula)}</f>" if cell.formula else ""
    if isinstance(cell.value, str):
        index = strings.setdefault(cell.value, len(strings))
        return f'<c r="{ref}"{style} t="s">{formula}<v>{index}</v></c>'
    value = "" if cell.value is None else f"<v>{cell.value}</v>"
    return f'<c r="{ref}"{style}>{formula}{value}</c>'


def _vml(sheet: Sheet) -> str:
    shapes = []
    for number, (ref, _, _) in enumerate(sheet.comments):
        col = sum((ord(c) - 64) * 26**i for i, c in enumerate(reversed(ref.rstrip("0123456789"))))
        row = int(ref[len(ref.rstrip("0123456789")) :])
        shapes.append(
            f'<v:shape id="_x0000_s{1025 + number}" type="#_x0000_t202" style="position:absolute;margin-left:80pt;margin-top:2pt;'
            'width:108pt;height:60pt;z-index:1;visibility:hidden" fillcolor="#ffffe1" o:insetmode="auto">'
            '<v:fill color2="#ffffe1"/><v:shadow on="t" color="black" obscured="t"/><v:path o:connecttype="none"/>'
            '<v:textbox style="mso-direction-alt:auto"><div style="text-align:left"/></v:textbox>'
            f'<x:ClientData ObjectType="Note"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>{col}, 15, {row - 1}, 10, {col + 2}, 15, {row + 3}, 4</x:Anchor>'
            f"<x:AutoFill>False</x:AutoFill><x:Row>{row - 1}</x:Row><x:Column>{col - 1}</x:Column></x:ClientData></v:shape>"
        )
    return (
        '<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" '
        'xmlns:x="urn:schemas-microsoft-com:office:excel"><o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="1"/></o:shapelayout>'
        '<v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe">'
        '<v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype>'
        f'{"".join(shapes)}</xml>'
    )


def _worksheet(number: int, sheet: Sheet, strings: dict[str, int]) -> list[Part]:
    width = max((len(row) for row in sheet.rows), default=1)
    cols = [f'<col min="1" max="1" width="{9 if 1 in sheet.hidden_cols else 28}" customWidth="1"{HIDDEN if 1 in sheet.hidden_cols else ""}/>']
    for index in range(2, width + 1):
        hidden = HIDDEN if index in sheet.hidden_cols else ""
        cols.append(f'<col min="{index}" max="{index}" width="13" customWidth="1"{hidden}/>')
    rows = []
    for r, row in enumerate(sheet.rows, start=1):
        cells = "".join(_cell(f"{column(c)}{r}", item, strings) for c, item in enumerate(row, start=1) if item is not None)
        if not cells:
            continue
        hidden = HIDDEN if r in sheet.hidden_rows else ""
        rows.append(f'<row r="{r}"{hidden}>{cells}</row>')
    validations = f'<dataValidations count="{len(sheet.validations)}">{"".join(sheet.validations)}</dataValidations>' if sheet.validations else ""
    selected = ' tabSelected="1"' if number == 1 else ""
    legacy = '<legacyDrawing r:id="rId2"/>' if sheet.comments else ""
    xml = (
        f'{DECL}<worksheet xmlns="{NS_S}" xmlns:r="{REL}"><dimension ref="A1:{column(width)}{max(len(sheet.rows), 1)}"/>'
        f'<sheetViews><sheetView workbookViewId="0"{selected}/></sheetViews><sheetFormatPr defaultRowHeight="15"/>'
        f'<cols>{"".join(cols)}</cols><sheetData>{"".join(rows)}</sheetData>{validations}'
        f'<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>{legacy}</worksheet>'
    )
    if not sheet.comments:
        return [Part(f"xl/worksheets/sheet{number}.xml", CT + "spreadsheetml.worksheet+xml", xml)]
    authors = list(dict.fromkeys(author for _, author, _ in sheet.comments))
    items = "".join(
        f'<comment ref="{ref}" authorId="{authors.index(author)}"><text><r><rPr><b/><sz val="9"/><rFont val="Tahoma"/></rPr>'
        f'<t xml:space="preserve">{esc(author)}:</t></r><r><rPr><sz val="9"/><rFont val="Tahoma"/></rPr>'
        f'<t xml:space="preserve">\n{esc(value)}</t></r></text></comment>'
        for ref, author, value in sheet.comments
    )
    comments = f'{DECL}<comments xmlns="{NS_S}"><authors>{"".join(f"<author>{esc(a)}</author>" for a in authors)}</authors><commentList>{items}</commentList></comments>'
    rels = (("rId1", "comments", f"../comments{number}.xml"), ("rId2", "vmlDrawing", f"../drawings/vmlDrawing{number}.vml"))
    return [
        Part(f"xl/worksheets/sheet{number}.xml", CT + "spreadsheetml.worksheet+xml", xml, rels),
        Part(f"xl/comments{number}.xml", CT + "spreadsheetml.comments+xml", comments),
        Part(f"xl/drawings/vmlDrawing{number}.vml", None, _vml(sheet)),
    ]


class DefinedName(NamedTuple):
    name: str
    formula: str
    hidden: bool


def xlsx(meta: Meta, sheets: Sequence[Sheet], names: Sequence[DefinedName] = ()) -> bytes:
    strings: dict[str, int] = {}
    parts: list[Part] = []
    entries = []
    rels = []
    for number, sheet in enumerate(sheets, start=1):
        parts += _worksheet(number, sheet, strings)
        state = f' state="{sheet.state}"' if sheet.state != "visible" else ""
        entries.append(f'<sheet name="{esc(sheet.name)}" sheetId="{number}"{state} r:id="rId{number}"/>')
        rels.append((f"rId{number}", "worksheet", f"worksheets/sheet{number}.xml"))
    rels += [("rIdStyles", "styles", "styles.xml"), ("rIdStrings", "sharedStrings", "sharedStrings.xml")]
    defined = "".join(f'<definedName name="{esc(name)}"{HIDDEN if hidden else ""}>{esc(formula)}</definedName>' for name, formula, hidden in names)
    workbook = (
        f'{DECL}<workbook xmlns="{NS_S}" xmlns:r="{REL}"><bookViews><workbookView activeTab="0"/></bookViews>'
        f'<sheets>{"".join(entries)}</sheets>{f"<definedNames>{defined}</definedNames>" if defined else ""}<calcPr calcId="191029"/></workbook>'
    )
    shared = "".join(f'<si><t xml:space="preserve">{esc(value)}</t></si>' for value in strings)
    parts += [
        Part("xl/styles.xml", CT + "spreadsheetml.styles+xml", X_STYLES),
        Part("xl/sharedStrings.xml", CT + "spreadsheetml.sharedStrings+xml",
             f'{DECL}<sst xmlns="{NS_S}" count="{len(strings)}" uniqueCount="{len(strings)}">{shared}</sst>'),
    ]
    main = Part("xl/workbook.xml", CT + "spreadsheetml.sheet.main+xml", workbook, tuple(rels))
    return opc(meta, main, parts)


ODT_TYPE = "application/vnd.oasis.opendocument.text"
O_NS = (
    'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" '
    'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" '
    'xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/" '
    'xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0"'
)
O_STYLES = (
    '<office:automatic-styles><style:style style:name="T1" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>'
    '<style:style style:name="P1" style:family="paragraph"><style:paragraph-properties fo:text-align="end"/></style:style></office:automatic-styles>'
)


def o_par(*pieces: str, style: str | None = None) -> str:
    name = f' text:style-name="{style}"' if style else ""
    return f"<text:p{name}>{''.join(pieces)}</text:p>"


def o_bold(value: str) -> str:
    return f'<text:span text:style-name="T1">{esc(value)}</text:span>'


def o_annotation(author: str, date: str, value: str) -> str:
    return f"<office:annotation><dc:creator>{esc(author)}</dc:creator><dc:date>{date}</dc:date>{o_par(esc(value))}</office:annotation>"


def o_table(name: str, rows: Sequence[Sequence[str]]) -> str:
    out = []
    for index, row in enumerate(rows):
        cells = "".join(
            f'<table:table-cell office:value-type="string">{o_par(o_bold(v) if index == 0 else esc(v))}</table:table-cell>'
            for v in row
        )
        out.append(f"<table:table-row>{cells}</table:table-row>")
    width = max(len(row) for row in rows)
    return f'<table:table table:name="{esc(name)}"><table:table-column table:number-columns-repeated="{width}"/>{"".join(out)}</table:table>'


def odt(meta: Meta, body: Sequence[str]) -> bytes:
    content = f'{DECL}<office:document-content {O_NS} office:version="1.3">{O_STYLES}<office:body><office:text>{"".join(body)}</office:text></office:body></office:document-content>'
    meta_xml = (
        f'{DECL}<office:document-meta {O_NS} office:version="1.3"><office:meta><dc:title>{esc(meta.title)}</dc:title>'
        f"<meta:initial-creator>{esc(meta.creator)}</meta:initial-creator><dc:creator>{esc(meta.creator)}</dc:creator>"
        f"<meta:creation-date>{meta.created.rstrip('Z')}</meta:creation-date></office:meta></office:document-meta>"
    )
    manifest = (
        f'{DECL}<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3">'
        f'<manifest:file-entry manifest:full-path="/" manifest:version="1.3" manifest:media-type="{ODT_TYPE}"/>'
        '<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>'
        '<manifest:file-entry manifest:full-path="meta.xml" manifest:media-type="text/xml"/></manifest:manifest>'
    )
    return zip_bytes([("mimetype", ODT_TYPE), ("META-INF/manifest.xml", manifest), ("content.xml", content), ("meta.xml", meta_xml)])
