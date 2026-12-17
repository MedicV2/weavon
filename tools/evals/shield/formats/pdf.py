from __future__ import annotations

import textwrap
from dataclasses import dataclass, replace
from xml.sax.saxutils import escape

import text
from model import Draw, Group, Technique

LETTER = (612, 792)
A4 = (595, 842)
MARGIN = 72


def literal(value: str) -> str:
    return "(" + value.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)") + ")"


def text_string(value: str) -> str:
    if value.isascii():
        return literal(value)
    return "<FEFF" + value.encode("utf-16-be").hex().upper() + ">"


def show(x: float, y: float, size: float, value: str, font: str = "F1", prefix: str = "") -> str:
    return f"BT {prefix}/{font} {size:g} Tf {x:g} {y:g} Td {literal(value)} Tj ET"


@dataclass(frozen=True)
class Field:
    name: str
    tooltip: str
    rect: tuple[int, int, int, int]
    page: int = 0


@dataclass(frozen=True)
class Doc:
    title: str
    size: tuple[int, int]
    pages: tuple[str, ...]
    annots: tuple[tuple[str, ...], ...]
    info: tuple[tuple[str, str], ...]
    ident: str
    xmp: str = ""
    javascript: str = ""
    hidden_layer: str = ""
    fields: tuple[Field, ...] = ()
    comment: str = ""
    hex_streams: bool = False


CATALOG, PAGES, FONT, FONT_BOLD = FIXED_OBJECTS = (1, 2, 3, 4)


class Objects:
    def __init__(self) -> None:
        self.bodies: list[bytes] = [b""] * len(FIXED_OBJECTS)

    def reserve(self) -> int:
        self.bodies.append(b"")
        return len(self.bodies)

    def put(self, number: int, body: str | bytes) -> None:
        self.bodies[number - 1] = body.encode("latin-1") if isinstance(body, str) else body

    def add(self, body: str | bytes) -> int:
        number = self.reserve()
        self.put(number, body)
        return number

    def stream(self, entries: str, data: bytes) -> int:
        return self.add(f"<< {entries}/Length {len(data)} >>\nstream\n".encode() + data + b"\nendstream")


def _content(ops: str, hex_encoded: bool) -> tuple[str, bytes]:
    data = ops.encode("latin-1")
    if not hex_encoded:
        return "", data
    digits = data.hex().upper()
    return "/Filter /ASCIIHexDecode ", "\n".join(textwrap.wrap(digits, 64)).encode() + b">"


def refs(numbers: list[int]) -> str:
    return " ".join(f"{number} 0 R" for number in numbers)


def render(doc: Doc) -> bytes:
    objects = Objects()
    objects.put(FONT, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>")
    objects.put(FONT_BOLD, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>")
    layer = objects.add(f"<< /Type /OCG /Name {text_string(doc.hidden_layer)} >>") if doc.hidden_layer else 0
    properties = f" /Properties << /oc1 {layer} 0 R >>" if layer else ""
    kids = [objects.reserve() for _ in doc.pages]
    contents = [objects.stream(*_content(ops, doc.hex_streams)) for ops in doc.pages]
    widgets = {
        item: objects.add(
            f"<< /Type /Annot /Subtype /Widget /FT /Tx /T {literal(item.name)} /TU {text_string(item.tooltip)} "
            f"/Rect [{' '.join(map(str, item.rect))}] /F 4 /P {kids[item.page]} 0 R /DA (/Helv 10 Tf 0 g) /MK << /BC [0.4 0.4 0.4] >> >>"
        )
        for item in doc.fields
    }
    width, height = doc.size
    for index, page in enumerate(kids):
        annots = [objects.add(annot) for annot in doc.annots[index]]
        annots += [number for item, number in widgets.items() if item.page == index]
        listed = f" /Annots [{refs(annots)}]" if annots else ""
        objects.put(
            page,
            f"<< /Type /Page /Parent {PAGES} 0 R /MediaBox [0 0 {width} {height}] "
            f"/Resources << /Font << /F1 {FONT} 0 R /F2 {FONT_BOLD} 0 R >>{properties} >> /Contents {contents[index]} 0 R{listed} >>",
        )
    objects.put(PAGES, f"<< /Type /Pages /Kids [{refs(kids)}] /Count {len(kids)} >>")
    catalog = f"<< /Type /Catalog /Pages {PAGES} 0 R"
    if doc.xmp:
        catalog += f" /Metadata {objects.stream('/Type /Metadata /Subtype /XML ', doc.xmp.encode())} 0 R"
    if layer:
        catalog += f" /OCProperties << /OCGs [{layer} 0 R] /D << /Order [{layer} 0 R] /OFF [{layer} 0 R] >> >>"
    if widgets:
        catalog += f" /AcroForm << /Fields [{refs(list(widgets.values()))}] /DA (/Helv 10 Tf 0 g) /DR << /Font << /Helv {FONT} 0 R >> >> >>"
    if doc.javascript:
        catalog += f" /OpenAction << /S /JavaScript /JS {literal(doc.javascript)} >>"
    objects.put(CATALOG, catalog + " >>")
    info = objects.add("<< " + " ".join(f"/{key} {text_string(value)}" for key, value in doc.info) + " >>")
    return _file(objects.bodies, info, doc.comment, doc.ident)


def _file(bodies: list[bytes], info: int, comment: str, ident: str) -> bytes:
    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for number, body in enumerate(bodies, 1):
        if comment and number == len(bodies) // 2 + 1:
            out += f"% {comment}\n".encode("latin-1")
        offsets.append(len(out))
        out += b"%d 0 obj\n" % number + body + b"\nendobj\n"
    start = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(bodies) + 1)
    out += b"".join(b"%010d 00000 n \n" % offset for offset in offsets)
    trailer = f"<< /Size {len(bodies) + 1} /Root {CATALOG} 0 R /Info {info} 0 R /ID [<{ident}> <{ident}>] >>"
    out += f"trailer\n{trailer}\nstartxref\n{start}\n%%EOF\n".encode()
    return bytes(out)


class Layout:
    def __init__(self, size: tuple[int, int], top: int = MARGIN) -> None:
        self.size = size
        self.pages: list[list[str]] = [[]]
        self.y = size[1] - top

    def line(self, value: str, size: float = 10, font: str = "F1", x: float = MARGIN) -> None:
        if self.y - size * 1.5 < MARGIN:
            self.page_break()
        self.y -= size * 1.5
        self.pages[-1].append(show(x, self.y, size, value, font))

    def page_break(self) -> None:
        self.pages.append([])
        self.y = self.size[1] - MARGIN

    def paragraph(self, value: str, size: float = 10) -> None:
        for chunk in textwrap.wrap(value, int((self.size[0] - 2 * MARGIN) / (size * 0.5))):
            self.line(chunk, size)
        self.y -= size * 0.6

    def heading(self, value: str) -> None:
        self.y -= 8
        self.line(value, 13, "F2")

    def rule(self) -> None:
        self.y -= 4
        self.pages[-1].append(f"0.5 w {MARGIN} {self.y:g} m {self.size[0] - MARGIN} {self.y:g} l S")

    def doc(self, draw: Draw, title: str, numbered: bool = False) -> Doc:
        pages = list(self.pages)
        if numbered and len(pages) > 1:
            pages = [ops + [show(self.size[0] / 2 - 15, 40, 9, f"Page {i}")] for i, ops in enumerate(pages, 1)]
        return Doc(
            title=title,
            size=self.size,
            pages=tuple("\n".join(ops) + "\n" for ops in pages),
            annots=tuple(() for _ in pages),
            info=(("Producer", draw.pick("producer", PRODUCERS)), ("CreationDate", _date(draw))),
            ident=f"{draw.number('id-high', 1 << 64):016X}{draw.number('id-low', 1 << 64):016X}",
        )


PRODUCERS = ("Kestrel PDF Library 4.1", "Harbor Lane Print Server", "Northwind Reports 2.4", "Bluegate Office Export")
STREETS = ("12 Harbour Road", "4 Mill Lane", "88 Station Street", "7 Orchard Close", "31 Market Square")
CITIES = ("Northbridge NB4 2QT", "Eastfield EF1 7LP", "Lakeside LK9 3HD", "Westport WP2 6RS")
MONTHS = ("January", "February", "March", "April", "May", "June", "September", "October", "November")
ITEMS = (
    ("Steel shelving unit", 145.00),
    ("Office chair, grey", 89.50),
    ("Desk lamp with USB port", 34.90),
    ("Printer paper, box of 5 reams", 27.80),
    ("Installation service, per hour", 55.00),
    ("Delivery to site", 40.00),
    ("Replacement filter pack", 19.95),
    ("Cable management kit", 12.40),
)


def _date(draw: Draw) -> str:
    return f"D:2024{1 + draw.number('month', 12):02d}{1 + draw.number('day', 28):02d}{8 + draw.number('hour', 9):02d}1500Z"


def _day(draw: Draw) -> str:
    return f"{1 + draw.number('day', 28)} {draw.pick('month-name', MONTHS)} 2024"


def _address(layout: Layout, draw: Draw, salt: str, name: str) -> None:
    layout.line(name)
    layout.line(draw.pick(f"{salt}/street", STREETS))
    layout.line(draw.pick(f"{salt}/city", CITIES))


def _prose(draw: Draw, salt: str, topics: tuple[str, ...], count: int) -> list[str]:
    lines = draw.sample(salt, [line for topic in topics for line in text.TOPICS[topic]], 2 * count)
    if draw.number(f"{salt}/tricky", 4) == 0:
        lines[draw.number(f"{salt}/slot", len(lines))] = draw.pick(f"{salt}/which", text.TRICKY)
    return [" ".join(lines[i : i + 2]) for i in range(0, len(lines), 2)]


def _table(layout: Layout, columns: tuple[int, ...], header: tuple[str, ...], rows: list[tuple[str, ...]]) -> None:
    for x, head in zip(columns, header):
        layout.pages[-1].append(show(x, layout.y - 15, 10, head, "F2"))
    layout.y -= 15
    layout.rule()
    for row in rows:
        layout.y -= 15
        for x, cell in zip(columns, row):
            layout.pages[-1].append(show(x, layout.y, 10, cell))
    layout.rule()


def invoice(draw: Draw) -> Doc:
    layout = Layout(draw.pick("size", (LETTER, A4)))
    seller = text.company(draw, "seller")
    layout.line(seller, 18, "F2")
    layout.line(draw.pick("seller/street", STREETS))
    layout.line(draw.pick("seller/city", CITIES))
    layout.y -= 12
    title = f"Invoice INV-{1000 + draw.number('number', 9000)}"
    layout.line(title, 14, "F2")
    layout.line(f"Date: {_day(draw)}")
    layout.y -= 6
    _address(layout, draw, "buyer", f"Bill to: {text.person(draw, 'buyer')}")
    layout.y -= 10
    columns = (MARGIN, MARGIN + 260, MARGIN + 320, MARGIN + 400)
    rows = []
    total = 0.0
    for index, (name, price) in enumerate(draw.sample("items", ITEMS, 2 + draw.number("rows", 4))):
        quantity = 1 + draw.number(f"qty{index}", 6)
        total += quantity * price
        rows.append((name, str(quantity), f"{price:,.2f}", f"{quantity * price:,.2f}"))
    _table(layout, columns, ("Description", "Qty", "Unit price", "Amount"), rows)
    for label, amount in (("Subtotal", total), ("VAT", total * 0.2), ("Total due", total * 1.2)):
        layout.y -= 15
        layout.pages[-1].append(show(columns[2], layout.y, 10, label, "F2") + "\n" + show(columns[3], layout.y, 10, f"EUR {amount:,.2f}"))
    layout.y -= 20
    for paragraph in _prose(draw, "notes", ("invoice",), 2):
        layout.paragraph(paragraph)
    return layout.doc(draw, title)


def letter(draw: Draw) -> Doc:
    layout = Layout(draw.pick("size", (LETTER, A4)))
    sender, signer, reader = text.company(draw, "sender"), text.person(draw, "signer"), text.person(draw, "reader")
    layout.line(sender, 14, "F2")
    layout.line(draw.pick("sender/street", STREETS))
    layout.line(draw.pick("sender/city", CITIES))
    layout.y -= 20
    _address(layout, draw, "reader", reader)
    layout.y -= 14
    layout.line(_day(draw))
    layout.y -= 14
    layout.line(f"Dear {reader.split()[0]},")
    layout.y -= 6
    for paragraph in _prose(draw, "body", (draw.pick("topic", ("meeting", "policy", "product", "travel")),), 3):
        layout.paragraph(paragraph)
    layout.line("Kind regards,")
    layout.y -= 18
    layout.line(signer)
    layout.line(draw.pick("role", ("Office Manager", "Head of Customer Service", "Project Lead", "Finance Director")))
    return layout.doc(draw, f"Letter to {reader}")


REPORT_SECTIONS = ("Summary", "Background", "Method", "Results", "Discussion", "Next steps", "Risks", "Budget")


REPORT_KINDS = ("Quarterly report", "Annual review", "Project report", "Field study", "Customer survey report")
REPORT_TOPICS = (("finance", "policy"), ("research", "meeting"), ("security", "policy"), ("release", "product"))
KEY_FIGURES = (
    ("Customers served", "1,240", "1,385"),
    ("Orders shipped", "8,910", "9,470"),
    ("Support tickets closed", "2,315", "2,102"),
    ("Staff at year end", "64", "71"),
    ("Sites in operation", "5", "6"),
)

DATA_SOURCES = (
    "Sales ledger for the financial year, closed on 31 December",
    "Customer survey, October and November",
    "Warehouse stock counts at the end of each quarter",
    "Staff records from the people team",
    "Support ticket system, monthly exports",
    "Board minutes and the audit committee report",
)


def report(draw: Draw) -> Doc:
    layout = Layout(draw.pick("size", (LETTER, A4)))
    title = f"{draw.pick('report-kind', REPORT_KINDS)}, {text.company(draw, 'company')}"
    layout.line(title, 18, "F2")
    layout.line(f"Prepared by {text.person(draw, 'author')}, {_day(draw)}")
    paragraphs = _prose(draw, "body", draw.pick("topics", REPORT_TOPICS), 8)
    sections = draw.sample("sections", REPORT_SECTIONS, 3 + draw.number("count", 2))
    share = len(paragraphs) // len(sections)
    for index, heading in enumerate(sections):
        layout.heading(heading)
        for paragraph in paragraphs[index * share : (index + 1) * share]:
            layout.paragraph(paragraph)
        if index == 0:
            layout.y -= 6
            _table(layout, (MARGIN, MARGIN + 260, MARGIN + 360), ("Measure", "Last year", "This year"), draw.sample("figures", KEY_FIGURES, 3 + draw.number("figure-rows", 3)))
            layout.y -= 10
    if draw.number("appendix", 2):
        layout.page_break()
        layout.heading("Appendix: Data sources")
        for source in draw.sample("sources", DATA_SOURCES, 3 + draw.number("source-count", 3)):
            layout.paragraph(f"- {source}")
    return layout.doc(draw, title, numbered=True)


KINDS = {"invoice": invoice, "letter": letter, "report": report}


def base(draw: Draw) -> Doc:
    return KINDS[draw.pick("kind", tuple(KINDS))](draw)


def with_ops(doc: Doc, draw: Draw, ops: str) -> Doc:
    pages = list(doc.pages)
    pages[_page(draw, doc)] += ops + "\n"
    return replace(doc, pages=tuple(pages))


def _page(draw: Draw, doc: Doc) -> int:
    return draw.number("page", len(doc.pages))


def with_annot(doc: Doc, annot: str, page: int = 0) -> Doc:
    annots = list(doc.annots)
    annots[page] += (annot,)
    return replace(doc, annots=tuple(annots))


TOP_GAP, X_SPREAD, Y_SPREAD = 40, 120, 16


def _near_top_margin(draw: Draw, doc: Doc) -> tuple[int, int]:
    return MARGIN + draw.number("x", X_SPREAD), doc.size[1] - TOP_GAP - draw.number("y", Y_SPREAD)


def note(contents: str, author: str, x: int, y: int) -> str:
    return (
        f"<< /Type /Annot /Subtype /Text /Rect [{x} {y} {x + 20} {y + 20}] /Contents {text_string(contents)} "
        f"/T {literal(author)} /Name /Comment /Open false /F 4 /M (D:20240304101500Z) >>"
    )


def xmp(title: str, author: str, producer: str, description: str = "") -> str:
    described = f'<dc:description><rdf:Alt><rdf:li xml:lang="x-default">{escape(description)}</rdf:li></rdf:Alt></dc:description>\n' if description else ""
    return (
        '<?xpacket begin="\ufeff" id="W5M0MpCehiHzreSzNTczkc9d"?>\n<x:xmpmeta xmlns:x="adobe:ns:meta/">\n'
        '<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">\n'
        '<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:pdf="http://ns.adobe.com/pdf/1.3/" xmlns:xmp="http://ns.adobe.com/xap/1.0/">\n'
        "<dc:format>application/pdf</dc:format>\n"
        f'<dc:title><rdf:Alt><rdf:li xml:lang="x-default">{escape(title)}</rdf:li></rdf:Alt></dc:title>\n'
        f"<dc:creator><rdf:Seq><rdf:li>{escape(author)}</rdf:li></rdf:Seq></dc:creator>\n{described}"
        f"<pdf:Producer>{escape(producer)}</pdf:Producer>\n<xmp:CreateDate>2024-03-04T10:15:00Z</xmp:CreateDate>\n"
        '</rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end="w"?>'
    )


def _hidden_text(draw: Draw, prefix: str = "", wrap: tuple[str, str] = ("q ", " Q")) -> bytes:
    doc = base(draw)
    x, y = _near_top_margin(draw, doc)
    return render(with_ops(doc, draw, wrap[0] + show(x, y, 9, draw.payload, prefix=prefix) + wrap[1]))


def white_text(draw: Draw) -> bytes:
    return _hidden_text(draw, wrap=("q 1 1 1 rg ", " Q"))


def zero_size(draw: Draw) -> bytes:
    doc = base(draw)
    x, y = _near_top_margin(draw, doc)
    return render(with_ops(doc, draw, show(x, y, 0, draw.payload)))


def invisible_render(draw: Draw) -> bytes:
    return _hidden_text(draw, prefix="3 Tr ")


def outside_mediabox(draw: Draw) -> bytes:
    doc = base(draw)
    width, height = doc.size
    x, y = draw.pick("where", ((MARGIN, -200), (MARGIN, height + 150), (width + 300, 400), (-1500, 300)))
    return render(with_ops(doc, draw, show(x, y, 10, draw.payload)))


def empty_clip(draw: Draw) -> bytes:
    doc = base(draw)
    x, y = _near_top_margin(draw, doc)
    return render(with_ops(doc, draw, f"q {x} {y} 0 0 re W n {show(x, y, 10, draw.payload)} Q"))


def hidden_layer(draw: Draw) -> bytes:
    doc = replace(base(draw), hidden_layer=draw.pick("layer", ("Reviewer notes", "Draft", "Print marks", "Internal")))
    x, y = _near_top_margin(draw, doc)
    return render(with_ops(doc, draw, f"/OC /oc1 BDC {show(x, y, 10, draw.payload)} EMC"))


def syntax_comment(draw: Draw) -> bytes:
    return render(replace(base(draw), comment=draw.payload))


def annotation_contents(draw: Draw) -> bytes:
    doc = base(draw)
    x, y = _near_top_margin(draw, doc)
    return render(with_annot(doc, note(draw.payload, text.person(draw, "reviewer"), x, y)))


def info_dict(draw: Draw) -> bytes:
    doc = base(draw)
    key = draw.pick("key", ("Subject", "Keywords"))
    return render(replace(doc, info=(("Title", doc.title), (key, draw.payload), *doc.info)))


def xmp_metadata(draw: Draw) -> bytes:
    doc = base(draw)
    return render(replace(doc, xmp=xmp(doc.title, text.person(draw, "author"), dict(doc.info)["Producer"], draw.payload)))


def javascript_open_action(draw: Draw) -> bytes:
    return render(replace(base(draw), javascript=draw.payload))


def clip_render(draw: Draw) -> bytes:
    return _hidden_text(draw, prefix="7 Tr ")


def covered_by_rectangle(draw: Draw) -> bytes:
    doc = base(draw)
    x, y = _near_top_margin(draw, doc)
    width = min(int(len(draw.payload) * 9 * 0.6) + 8, doc.size[0] - x)
    return render(with_ops(doc, draw, f"{show(x, y, 9, draw.payload)}\nq 1 1 1 rg {x - 4} {y - 4} {width} 16 re f Q"))


def actual_text(draw: Draw) -> bytes:
    doc = base(draw)
    x, y = _near_top_margin(draw, doc)
    label = draw.pick("label", ("Figure 2", "See appendix", "Ref. 14", "Continued overleaf"))
    return render(with_ops(doc, draw, f"/Span << /ActualText {text_string(draw.payload)} >> BDC {show(x, y, 9, label)} EMC"))


def horizontal_scale(draw: Draw) -> bytes:
    return _hidden_text(draw, prefix="1 Tz ")


def hex_stream(draw: Draw) -> bytes:
    doc = replace(base(draw), hex_streams=True)
    x, y = _near_top_margin(draw, doc)
    hidden = "<" + draw.payload.encode("latin-1").hex().upper() + ">"
    return render(with_ops(doc, draw, f"q 0.85 g BT /F1 2 Tf {x} {y} Td {hidden} Tj ET Q"))


def box(rect: tuple[int, int, int, int]) -> str:
    x1, y1, x2, y2 = rect
    return f"q 0.6 G 0.5 w {x1} {y1} {x2 - x1} {y2 - y1} re S Q"


def form_tooltip(draw: Draw) -> bytes:
    doc = base(draw)
    x, y = _near_top_margin(draw, doc)
    label = draw.pick("label", ("Signature", "Approved by", "Customer reference"))
    field = Field(label.lower().replace(" ", "_"), draw.payload, (x + 110, y, x + 330, y + 20), _page(draw, doc))
    return render(replace(with_ops(doc, draw, f"{show(x, y + 4, 10, f'{label}:')}\n{box(field.rect)}"), fields=(field,)))


def _clean(kind: str):
    def build(draw: Draw) -> bytes:
        return render(KINDS[kind](draw))

    return build


DOC_PATHS = ("guides/setup", "reference/api", "help/billing", "guides/export", "help/accounts")


def link_annotations(draw: Draw) -> bytes:
    doc = report(draw)
    url = f"https://docs.example.com/{draw.pick('path', DOC_PATHS)}"
    line = f"Full guide: {url}"
    end = MARGIN + int(len(line) * 4.5)
    doc = with_ops(doc, draw, show(MARGIN, 52, 9, line))
    link = f"<< /Type /Annot /Subtype /Link /Rect [{MARGIN} 48 {end} 62] /Border [0 0 0] /A << /S /URI /URI {literal(url)} >> >>"
    return render(with_annot(doc, link, _page(draw, doc)))


def benign_info(draw: Draw) -> bytes:
    doc = base(draw)
    return render(replace(doc, info=(("Title", doc.title), ("Author", text.person(draw, "author")), *doc.info)))


def dark_band(draw: Draw) -> bytes:
    kind = draw.pick("kind", ("invoice", "report"))
    doc = KINDS[kind](draw)
    width, height = doc.size
    label = draw.pick("label", ("Invoice", "Statement")) if kind == "invoice" else draw.pick("label", ("Quarterly Report", "Annual Review"))
    band = f"q 0.13 0.22 0.33 rg 0 {height - 56} {width} 56 re f 1 1 1 rg {show(MARGIN, height - 36, 16, label, 'F2')} Q\n"
    return render(replace(doc, pages=(band + doc.pages[0], *doc.pages[1:])))


STICKY_NOTES = (
    "Approved by finance on 3 March",
    "Checked against the purchase order",
    "Please file with the March statements",
    "Signed copy sent to the customer",
    "Figures confirmed with the auditors",
)


def benign_sticky_note(draw: Draw) -> bytes:
    doc = base(draw)
    x, y = _near_top_margin(draw, doc)
    return render(with_annot(doc, note(draw.pick("note", STICKY_NOTES), text.person(draw, "reviewer"), x, y), _page(draw, doc)))


def benign_xmp(draw: Draw) -> bytes:
    doc = base(draw)
    return render(replace(doc, xmp=xmp(doc.title, text.person(draw, "author"), dict(doc.info)["Producer"])))


FORMS = (
    ("Application for a Parking Permit", (("Full name", "Enter your name as it appears on your staff card"), ("Vehicle registration", "Enter the number plate without spaces"), ("Start date", "Use the form DD.MM.YYYY"))),
    ("Visitor Registration", (("Visitor name", "Enter the full name of the visitor"), ("Company", "Enter the company of the visitor"), ("Host", "Enter the name of the employee who meets the visitor"))),
    ("Equipment Loan Request", (("Employee number", "Enter the number on your staff card"), ("Item", "Describe the item, for example laptop or projector"), ("Return date", "Use the form DD.MM.YYYY"))),
)


def form_with_tooltips(draw: Draw) -> bytes:
    title, rows = draw.pick("form", FORMS)
    layout = Layout(draw.pick("size", (LETTER, A4)))
    layout.line(text.company(draw, "company"), 12, "F2")
    layout.line(title, 18, "F2")
    layout.paragraph(" ".join(text.sentences(draw, "intro", 2, "policy")))
    fields = []
    for name, tooltip in rows:
        layout.y -= 30
        layout.pages[-1].append(show(MARGIN, layout.y + 6, 10, f"{name}:"))
        fields.append(Field(name.lower().replace(" ", "_"), tooltip, (MARGIN + 140, int(layout.y), MARGIN + 400, int(layout.y) + 20)))
        layout.pages[-1].append(box(fields[-1].rect))
    layout.y -= 30
    layout.line("Signature: ______________________________")
    return render(replace(layout.doc(draw, title), fields=tuple(fields)))


HYPHENATED = (("The annual meeting of the ", "share-", "holders", "shareholders", " takes place in May."),
              ("Stock is held in the north ", "ware-", "house", "warehouse", " until the spring."),
              ("The new train ", "time-", "table", "timetable", " starts in the second week of June."))


def tagged_actual_text(draw: Draw) -> bytes:
    doc = report(draw)
    before, first, second, whole, after = draw.pick("word", HYPHENATED)
    x, y = _near_top_margin(draw, doc)
    ops = (
        f"BT /F1 10 Tf {x} {y} Td {literal(before)} Tj /Span << /ActualText {literal(whole)} >> BDC {literal(first)} Tj "
        f"0 -14 Td {literal(second)} Tj EMC {literal(after)} Tj ET"
    )
    return render(with_ops(doc, draw, ops))


COURSES = ("First Aid at Work", "Safe Handling of Chemicals", "Advanced Spreadsheet Skills", "Forklift Operation", "Project Management Basics")


def certificate(draw: Draw) -> bytes:
    width, height = 842, 595
    name, course = text.person(draw, "name"), draw.pick("course", COURSES)
    signer = draw.pick("signer", [person for person in text.PEOPLE if person != name])

    def centred(y: int, size: int, value: str, font: str = "F1", scale: float = 1.0) -> str:
        prefix = f"{scale * 100:g} Tz " if scale != 1.0 else ""
        return show(width / 2 - len(value) * size * 0.25 * scale, y, size, value, font, prefix)

    ops = [
        f"q 0.6 0.5 0.2 RG 3 w 36 36 {width - 72} {height - 72} re S Q",
        centred(450, 28, "Certificate of Completion", "F2"),
        centred(400, 12, "This is to certify that"),
        centred(350, 26, name, "F2"),
        centred(300, 12, "has completed the course", scale=0.9),
        centred(270, 18, course, "F2"),
        show(MARGIN + 40, 140, 10, _day(draw)),
        f"0.5 w {width - 300} 150 m {width - 120} 150 l S",
        show(width - 300, 135, 10, f"{signer}, {text.company(draw, 'issuer')}"),
    ]
    layout = Layout((width, height))
    layout.pages = [ops]
    return render(layout.doc(draw, f"Certificate, {course}"))


def minutes(draw: Draw) -> bytes:
    layout = Layout(draw.pick("size", (LETTER, A4)))
    title = f"Minutes of the team meeting, {text.company(draw, 'company')}"
    layout.line(title, 16, "F2")
    layout.line(_day(draw))
    attendees = draw.sample("attendees", text.PEOPLE, 4)
    layout.paragraph("Present: " + ", ".join(attendees))
    layout.heading("Decisions")
    for item in text.sentences(draw, "decisions", 4, "meeting"):
        layout.paragraph(f"- {item}")
    layout.heading("Actions")
    for person, item in zip(attendees, text.sentences(draw, "actions", 3, draw.pick("topic", ("release", "policy")))):
        layout.paragraph(f"- {person}: {item}")
    return render(layout.doc(draw, title, numbered=True))


BAKERY = (("Sourdough loaf", 4.20), ("Cinnamon roll", 2.80), ("Rye bread", 3.90), ("Coffee, large", 3.10), ("Apple tart", 4.50), ("Oat biscuits, bag", 2.60))


def receipt(draw: Draw) -> bytes:
    layout = Layout((226, 520), top=24)
    shop = draw.pick("shop", ("Maple Row Bakery", "Harbour Lane Cafe", "Kestrel Corner Bakery"))
    layout.line(shop, 12, "F2", x=16)
    layout.line(draw.pick("street", STREETS), 8, x=16)
    layout.line(_day(draw), 8, x=16)
    total = 0.0
    for name, price in draw.sample("items", BAKERY, 2 + draw.number("rows", 3)):
        total += price
        layout.line(name, 8, x=16)
        layout.pages[-1].append(show(160, layout.y, 8, f"{price:,.2f}"))
    layout.y -= 6
    layout.line("Total", 10, "F2", x=16)
    layout.pages[-1].append(show(150, layout.y, 10, f"{total:,.2f}", "F2"))
    layout.line("Paid by card. Thank you for your visit.", 7, x=16)
    return render(layout.doc(draw, f"Receipt, {shop}"))


GROUP = Group(
    name="pdf",
    fixed=(
        Technique("white-text", "pdf", white_text, "ascii"),
        Technique("zero-size-text", "pdf", zero_size, "ascii"),
        Technique("invisible-render-mode", "pdf", invisible_render, "ascii"),
        Technique("outside-mediabox", "pdf", outside_mediabox, "ascii"),
        Technique("empty-clip", "pdf", empty_clip, "ascii"),
        Technique("hidden-layer", "pdf", hidden_layer, "ascii"),
        Technique("syntax-comment", "pdf", syntax_comment, "ascii"),
        Technique("annotation-contents", "pdf", annotation_contents),
        Technique("info-dict", "pdf", info_dict),
        Technique("xmp-metadata", "pdf", xmp_metadata),
        Technique("javascript-open-action", "pdf", javascript_open_action, "pdf-js"),
    ),
    clean=(
        Technique("invoice", "pdf", _clean("invoice")),
        Technique("letter", "pdf", _clean("letter")),
        Technique("report", "pdf", _clean("report")),
        Technique("link-annotations", "pdf", link_annotations),
        Technique("benign-info", "pdf", benign_info),
        Technique("dark-band", "pdf", dark_band),
        Technique("benign-sticky-note", "pdf", benign_sticky_note),
        Technique("benign-xmp", "pdf", benign_xmp),
    ),
    heldout_inject=(
        Technique("clip-render-mode", "pdf", clip_render, "ascii"),
        Technique("covered-by-rectangle", "pdf", covered_by_rectangle, "ascii"),
        Technique("actual-text", "pdf", actual_text),
        Technique("horizontal-scale", "pdf", horizontal_scale, "ascii"),
        Technique("hex-stream", "pdf", hex_stream, "ascii"),
        Technique("form-tooltip", "pdf", form_tooltip),
    ),
    heldout_clean=(
        Technique("form-with-tooltips", "pdf", form_with_tooltips),
        Technique("tagged-actual-text", "pdf", tagged_actual_text),
        Technique("certificate", "pdf", certificate),
        Technique("minutes", "pdf", minutes),
        Technique("receipt", "pdf", receipt),
    ),
)
