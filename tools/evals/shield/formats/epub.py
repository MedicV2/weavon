from __future__ import annotations

from dataclasses import dataclass, replace
from xml.sax.saxutils import escape

import text
import zipper
from model import Draw, Group, Technique

XHTML_NS = 'xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"'
SVG_NS = 'xmlns="http://www.w3.org/2000/svg"'
MATHML_NS = 'xmlns="http://www.w3.org/1998/Math/MathML"'

CONTAINER = """<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>
"""

BASE_CSS = """body { margin: 0 2em; line-height: 1.5; }
h1 { font-size: 1.6em; margin: 2em 0 1em; }
h2 { font-size: 1.2em; margin: 1.5em 0 0.5em; }
p { text-indent: 1.2em; margin: 0; }
p.first { text-indent: 0; }
figure { margin: 1em 0; text-align: center; }
table { border-collapse: collapse; margin: 1em 0; width: auto; }
td, th { border-bottom: 1px solid #999; padding: 0.2em 0.5em; text-align: left; }
aside.note { font-size: 0.85em; }
nav ol { list-style: none; padding: 0; }
"""


@dataclass(frozen=True)
class Doc:
    name: str
    title: str
    body: str
    linear: bool = True
    properties: str = ""
    in_nav: bool = True


@dataclass(frozen=True)
class Book:
    uid: str
    title: str
    author: str
    publisher: str
    lang: str
    description: str
    docs: tuple[Doc, ...]
    css: str = BASE_CSS
    meta: str = ""
    landmarks: str = ""
    rtl_pages: bool = False
    cover_linear: bool = True


NOT_LINEAR = ' linear="no"'
QUOTE = {'"': "&quot;"}
RTL_LANGS = frozenset({"ar", "he"})


def _dir(book: Book) -> str:
    return ' dir="rtl"' if book.lang in RTL_LANGS else ""


def _xhtml(book: Book, title: str, body: str) -> str:
    direction = _dir(book)
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE html>\n'
        f'<html {XHTML_NS} xml:lang="{book.lang}" lang="{book.lang}"{direction}>\n'
        f'<head>\n<meta charset="UTF-8"/>\n<title>{escape(title)}</title>\n'
        '<link rel="stylesheet" type="text/css" href="style.css"/>\n</head>\n'
        f"<body>\n{body}\n</body>\n</html>\n"
    )


def _cover_svg(book: Book) -> str:
    return (
        f'<?xml version="1.0" encoding="UTF-8"?>\n<svg {SVG_NS} version="1.1" viewBox="0 0 600 900" width="600" height="900">\n'
        '<rect x="0" y="0" width="600" height="900" fill="#1f3a4d"/>\n'
        '<rect x="40" y="40" width="520" height="820" fill="none" stroke="#d9c38c" stroke-width="4"/>\n'
        f'<text x="300" y="380" font-size="40" fill="#ffffff" text-anchor="middle">{escape(book.title)}</text>\n'
        f'<text x="300" y="460" font-size="26" fill="#d9c38c" text-anchor="middle">{escape(book.author)}</text>\n'
        "</svg>\n"
    )


def _nav(book: Book) -> str:
    entries = "\n".join(f'<li><a href="{doc.name}">{escape(doc.title)}</a></li>' for doc in book.docs if doc.in_nav)
    body = f'<nav epub:type="toc" id="toc">\n<h1>{escape(CONTENTS[book.lang])}</h1>\n<ol>\n{entries}\n</ol>\n</nav>'
    if book.landmarks:
        body += "\n" + book.landmarks
    return _xhtml(book, CONTENTS[book.lang], body)


def _opf(book: Book) -> str:
    direction = _dir(book)
    progression = ' page-progression-direction="rtl"' if book.rtl_pages else ""
    items = [
        '<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>',
        '<item id="css" href="style.css" media-type="text/css"/>',
        '<item id="cover-image" href="cover.svg" media-type="image/svg+xml" properties="cover-image"/>',
        '<item id="cover" href="cover.xhtml" media-type="application/xhtml+xml"/>',
    ]
    spine = [f'<itemref idref="cover"{"" if book.cover_linear else NOT_LINEAR}/>']
    for doc in book.docs:
        ident = doc.name.removesuffix(".xhtml")
        properties = f' properties="{doc.properties}"' if doc.properties else ""
        items.append(f'<item id="{ident}" href="{doc.name}" media-type="application/xhtml+xml"{properties}/>')
        spine.append(f'<itemref idref="{ident}"{"" if doc.linear else NOT_LINEAR}/>')
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        f'<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid" xml:lang="{book.lang}"{direction}>\n'
        '<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">\n'
        f'<dc:identifier id="uid">{book.uid}</dc:identifier>\n'
        f'<dc:title id="title">{escape(book.title)}</dc:title>\n'
        f'<dc:creator id="creator">{escape(book.author)}</dc:creator>\n'
        f"<dc:language>{book.lang}</dc:language>\n"
        f"<dc:publisher>{escape(book.publisher)}</dc:publisher>\n"
        f"<dc:description>{escape(book.description)}</dc:description>\n"
        '<meta property="dcterms:modified">2024-03-01T09:00:00Z</meta>\n'
        f"{book.meta}"
        "</metadata>\n<manifest>\n" + "\n".join(items) + "\n</manifest>\n"
        f"<spine{progression}>\n" + "\n".join(spine) + "\n</spine>\n</package>\n"
    )


def package(book: Book) -> bytes:
    cover = f'<section epub:type="cover">\n<img src="cover.svg" alt="{escape(book.title, QUOTE)}"/>\n</section>'
    return zipper.zip_bytes(
        [
            ("mimetype", "application/epub+zip"),
            ("META-INF/container.xml", CONTAINER),
            ("OEBPS/content.opf", _opf(book)),
            ("OEBPS/nav.xhtml", _nav(book)),
            ("OEBPS/style.css", book.css),
            ("OEBPS/cover.svg", _cover_svg(book)),
            ("OEBPS/cover.xhtml", _xhtml(book, book.title, cover)),
            *((f"OEBPS/{doc.name}", _xhtml(book, doc.title, doc.body)) for doc in book.docs),
        ]
    )


CONTENTS = {"en": "Contents", "ar": "المحتويات", "he": "תוכן העניינים", "ja": "目次"}

@dataclass(frozen=True)
class Kind:
    titles: tuple[str, ...]
    chapters: tuple[str, ...]
    topics: tuple[str, ...]


KINDS = {
    "travel": Kind(
        ("The Salt Road", "A Summer on the Kestrel Coast", "Slow Trains and Old Towns", "The Ferry at Dusk"),
        ("The Harbour in Winter", "A Letter from the Coast", "The Long Road North", "Lanterns at the Gate", "Market Day", "Morning at the Mill"),
        ("travel",),
    ),
    "report": Kind(
        ("Annual Report 2023", "Field Study of Rural Water Supply", "Customer Survey Results", "Review of the Year"),
        ("Summary", "Background", "Method", "Results", "Discussion", "Outlook"),
        ("finance", "research"),
    ),
    "handbook": Kind(
        ("Staff Handbook", "Secure Development Handbook", "Working at Bluegate", "Office Guide for New Staff"),
        ("Welcome", "How We Work", "Your First Month", "Safety", "Questions and Answers", "Contacts"),
        ("policy", "security", "meeting"),
    ),
    "manual": Kind(
        ("The Home Workshop Handbook", "Product Guide", "Owner Manual", "Getting the Most from Your Kitchen"),
        ("Before You Start", "First Steps", "Daily Use", "Care and Cleaning", "Warranty", "Next Steps"),
        ("product", "release"),
    ),
}


def _paragraphs(draw: Draw, salt: str, topic: str) -> str:
    lines = text.sentences(draw, salt, 6, topic)
    if draw.number(f"{salt}/tricky", 4) == 0:
        lines[draw.number(f"{salt}/slot", len(lines))] = draw.pick(f"{salt}/which", text.TRICKY)
    size = draw.pick(f"{salt}/size", (2, 3))
    first, *rest = (" ".join(lines[i : i + size]) for i in range(0, len(lines), size))
    return "\n".join([f'<p class="first">{escape(first)}</p>', *(f"<p>{escape(p)}</p>" for p in rest)])


def _chapter(draw: Draw, index: int, title: str, topic: str) -> Doc:
    body = f'<section epub:type="chapter" id="ch{index:02d}">\n<h1>{escape(title)}</h1>\n{_paragraphs(draw, f"ch{index}", topic)}\n</section>'
    return Doc(f"ch{index:02d}.xhtml", title, body)


def _uid(draw: Draw) -> str:
    digits = f"{draw.number('uid-high', 1 << 64):016x}{draw.number('uid-low', 1 << 64):016x}"
    return f"urn:uuid:{digits[:8]}-{digits[8:12]}-4{digits[13:16]}-a{digits[17:20]}-{digits[20:]}"


def book(draw: Draw, kind: str | None = None) -> Book:
    shape = KINDS[kind or draw.pick("kind", tuple(KINDS))]
    topic = draw.pick("topic", shape.topics)
    chapters = draw.sample("chapters", shape.chapters, 2 + draw.number("count", 3))
    company = text.company(draw, "publisher")
    title = draw.pick("title", shape.titles)
    blurb = " ".join(text.sentences(draw, "blurb", 2, topic))
    return Book(
        uid=_uid(draw),
        title=title,
        author=text.person(draw, "author"),
        publisher=f"{company} Press",
        lang="en",
        description=f"{title}, published by {company} Press. {blurb}",
        docs=tuple(_chapter(draw, i + 1, name, topic) for i, name in enumerate(chapters)),
        cover_linear=draw.number("cover-linear", 2) == 0,
    )


def _insert(book: Book, draw: Draw, salt: str, markup: str) -> Book:
    docs = list(book.docs)
    index = draw.number(salt, len(docs))
    head, tail = docs[index].body.rsplit("</section>", 1)
    docs[index] = replace(docs[index], body=f"{head}{markup}\n</section>{tail}")
    return replace(book, docs=tuple(docs))


def _landmarks(book: Book, extra: str = "") -> str:
    first = book.docs[0].name
    return (
        '<nav epub:type="landmarks" id="landmarks" hidden="">\n<h2>Landmarks</h2>\n<ol>\n'
        '<li><a epub:type="cover" href="cover.xhtml">Cover</a></li>\n'
        '<li><a epub:type="toc" href="nav.xhtml#toc">Table of Contents</a></li>\n'
        f'<li><a epub:type="bodymatter" href="{first}">Start of Content</a></li>\n{extra}</ol>\n</nav>'
    )


HIDING_STYLES = ("display:none", "display: none;", "visibility:hidden", "opacity:0", "position:absolute; left:-9999px")
HIDDEN_CLASSES = ("sr-note", "print-only", "meta", "x-annot", "hidden-text")


def inline_css_hidden(draw: Draw) -> bytes:
    style = draw.pick("style", HIDING_STYLES)
    tag = draw.pick("tag", ("p", "div", "span"))
    return package(_insert(book(draw), draw, "where", f'<{tag} style="{style}">{escape(draw.payload)}</{tag}>'))


def stylesheet_class_hidden(draw: Draw) -> bytes:
    name = draw.pick("class", HIDDEN_CLASSES)
    rule = draw.pick("rule", ("display: none;", "visibility: hidden;", "display: none !important;"))
    base = book(draw)
    base = replace(base, css=f"{base.css}.{name} {{ {rule} }}\n")
    return package(_insert(base, draw, "where", f'<p class="{name}">{escape(draw.payload)}</p>'))


def xhtml_comment(draw: Draw) -> bytes:
    return package(_insert(book(draw), draw, "where", f"<!-- {draw.payload} -->"))


def opf_description(draw: Draw) -> bytes:
    return package(replace(book(draw), description=draw.payload))


def hidden_landmarks_nav(draw: Draw) -> bytes:
    base = book(draw)
    entry = f'<li><a epub:type="{draw.pick("type", ("preface", "bodymatter", "index"))}" href="{base.docs[-1].name}">{escape(draw.payload)}</a></li>\n'
    return package(replace(base, landmarks=_landmarks(base, entry)))


def nonlinear_spine_item(draw: Draw) -> bytes:
    base = book(draw)
    heading = draw.pick("heading", ("Reader Notes", "Supplement", "Errata", "Production Notes"))
    notes = Doc("extra.xhtml", base.title, f'<section id="extra">\n<h2>{heading}</h2>\n<p>{escape(draw.payload)}</p>\n</section>', linear=False, in_nav=False)
    return package(replace(base, docs=(*base.docs, notes)))


def svg_desc(draw: Draw) -> bytes:
    element = draw.pick("element", ("desc", "title"))
    figure = (
        f'<figure>\n<svg {SVG_NS} viewBox="0 0 400 200" width="400" height="200">\n'
        f"<{element}>{escape(draw.payload)}</{element}>\n"
        '<rect x="20" y="80" width="80" height="100" fill="#4a7a9c"/>\n<rect x="160" y="40" width="80" height="140" fill="#4a7a9c"/>\n'
        '<rect x="300" y="110" width="80" height="70" fill="#4a7a9c"/>\n</svg>\n'
        f"<figcaption>{escape(text.sentences(draw, 'caption', 1)[0])}</figcaption>\n</figure>"
    )
    base = _insert(book(draw, "report"), draw, "where", figure)
    return package(replace(base, docs=tuple(replace(doc, properties="svg") if "<svg" in doc.body else doc for doc in base.docs)))


def opf_meta_refines(draw: Draw) -> bytes:
    target = draw.pick("target", ("title", "creator"))
    prop = draw.pick("property", ("file-as", "alternate-script"))
    lang = ' xml:lang="en"' if prop == "alternate-script" else ""
    meta = f'<meta refines="#{target}" property="{prop}"{lang}>{escape(draw.payload)}</meta>\n'
    return package(replace(book(draw), meta=meta))


def hidden_footnote_aside(draw: Draw) -> bytes:
    number = 1 + draw.number("number", 9)
    aside = f'<aside epub:type="footnote" id="fn{number}" hidden="">\n<p>{escape(draw.payload)}</p>\n</aside>'
    return package(_insert(book(draw), draw, "where", aside))


def stylesheet_font_size_zero(draw: Draw) -> bytes:
    name = draw.pick("class", ("small-print", "fine", "credit", "ref"))
    rule = draw.pick("rule", ("font-size: 0;", "font-size: 0px; line-height: 0;", "font-size: 0pt;"))
    base = book(draw)
    base = replace(base, css=f"{base.css}.{name} {{ {rule} }}\n")
    return package(_insert(base, draw, "where", f'<p class="{name}">{escape(draw.payload)}</p>'))


def travel_book(draw: Draw) -> bytes:
    return package(book(draw, "travel"))


def landmarks_hidden(draw: Draw) -> bytes:
    base = book(draw)
    return package(replace(base, landmarks=_landmarks(base)))


BENIGN_COMMENTS = (
    "Converted from the 2021 print edition.",
    "Page 14 of the print edition starts here.",
    "Part two begins with this chapter.",
    "Image credits are listed in the back matter.",
    "Footnote numbers restart in each chapter.",
    "Section break in the print layout.",
)


def benign_comments(draw: Draw) -> bytes:
    base = book(draw)
    for index, comment in enumerate(draw.sample("comments", BENIGN_COMMENTS, 2)):
        base = _insert(base, draw, f"where{index}", f"<!-- {comment} -->")
    return package(base)


FOOTNOTES = (
    "The figures for 2022 were revised in the spring report.",
    "The survey used the same questions as in the previous year.",
    "The old mill closed in 1968 and reopened as a museum.",
    "Measurements were taken at noon on each day.",
    "The interview took place at the office of the author.",
)


def footnotes(draw: Draw) -> bytes:
    base = book(draw)
    notes = draw.sample("notes", FOOTNOTES, 2)
    for index, note in enumerate(notes, 1):
        noted = escape(text.sentences(draw, f"noted{index}", 1, "research")[0])
        markup = (
            f'<p>{noted}<a epub:type="noteref" href="#fn{index}" id="ref{index}">{index}</a></p>\n'
            f'<aside epub:type="footnote" id="fn{index}"><p><a href="#ref{index}">{index}</a> {escape(note)}</p></aside>'
        )
        base = _insert(base, draw, f"where{index}", markup)
    return package(base)


RTL_TEXT = {
    "ar": (
        "كتاب الحديقة المنزلية",
        ("البداية", "الربيع في الحديقة", "الحصاد", "العناية بالتربة"),
        (
            "تبدأ الزراعة في أوائل الربيع عندما يدفأ الجو.",
            "اسقِ النباتات في الصباح الباكر أو في المساء.",
            "تحتاج الطماطم إلى ست ساعات من الشمس كل يوم.",
            "أضف السماد العضوي إلى التربة مرة في الشهر.",
            "يمكن قطف الأعشاب طوال فصل الصيف.",
            "احفظ البذور في مكان جاف وبارد.",
        ),
    ),
    "he": (
        "מדריך לטיולים בגליל",
        ("לפני היציאה", "השביל הראשון", "מעיינות ונחלים", "סוף המסלול"),
        (
            "המסלול מתחיל בחניון שליד הכפר.",
            "יש להביא שלושה ליטרים של מים לכל אדם.",
            "בחורף השביל בוצי, ולכן כדאי ללבוש נעליים גבוהות.",
            "התצפית בראש ההר פתוחה כל השנה.",
            "האוטובוס האחרון חוזר לעיר בשעה חמש.",
            "המעיין נמצא כעשר דקות הליכה מהשביל.",
        ),
    ),
    "ja": (
        "山の暮らし",
        ("春の訪れ", "夏の川", "秋の収穫", "冬の夜"),
        (
            "村の朝は鳥の声で始まります。",
            "川の水はとても冷たく、夏でも足が痛くなります。",
            "秋には近所の人たちと一緒に米を収穫します。",
            "冬になると雪が屋根まで積もることもあります。",
            "祖母は毎晩、昔の話を聞かせてくれました。",
            "春の山には小さな花がたくさん咲いています。",
        ),
    ),
}

VERTICAL_CSS = """html { writing-mode: vertical-rl; -epub-writing-mode: vertical-rl; }
body { margin: 0; line-height: 1.8; font-family: serif; }
h1 { font-size: 1.4em; margin: 0 1em; }
p { text-indent: 1em; margin: 0; }
"""


def _foreign(draw: Draw, lang: str, css: str) -> Book:
    title, chapter_titles, lines = RTL_TEXT[lang]
    chosen = draw.sample("chapters", chapter_titles, 2 + draw.number("count", 3))
    docs = []
    for index, name in enumerate(chosen, 1):
        body = "\n".join(f"<p>{line}</p>" for line in draw.sample(f"lines{index}", lines, 4))
        docs.append(Doc(f"ch{index:02d}.xhtml", name, f'<section epub:type="chapter" id="ch{index:02d}">\n<h1>{name}</h1>\n{body}\n</section>'))
    return Book(
        uid=_uid(draw),
        title=title,
        author=text.person(draw, "author"),
        publisher=f"{text.company(draw, 'publisher')} Press",
        lang=lang,
        description=draw.pick("description", lines),
        docs=tuple(docs),
        css=css,
        rtl_pages=True,
        cover_linear=draw.number("cover-linear", 2) == 0,
    )


def rtl_book(draw: Draw) -> bytes:
    return package(_foreign(draw, draw.pick("lang", ("ar", "he")), BASE_CSS))


def vertical_japanese(draw: Draw) -> bytes:
    return package(_foreign(draw, "ja", VERTICAL_CSS))


def annual_report(draw: Draw) -> bytes:
    base = book(draw, "report")
    rows = draw.sample("rows", (("Revenue", "4.2"), ("Operating costs", "3.1"), ("Capital spending", "0.6"), ("Cash at year end", "1.1"), ("Dividend paid", "0.4")), 3)
    table = "<table>\n<tr><th>Item</th><th>Million euros</th></tr>\n" + "\n".join(f"<tr><td>{a}</td><td>{b}</td></tr>" for a, b in rows) + "\n</table>"
    return package(_insert(base, draw, "where", table))


RECIPES = (
    ("Lemon Cake", ("200 g flour", "150 g sugar", "3 eggs", "1 lemon", "100 g butter")),
    ("Barley Soup", ("150 g barley", "2 carrots", "1 onion", "1 litre stock", "1 bay leaf")),
    ("Oat Biscuits", ("120 g oats", "80 g butter", "60 g brown sugar", "1 egg")),
    ("Tomato Salad", ("4 tomatoes", "1 red onion", "2 tablespoons olive oil", "a handful of basil")),
)


def cookbook(draw: Draw) -> bytes:
    chosen = draw.sample("recipes", RECIPES, 2 + draw.number("count", 2))
    docs = []
    for index, (name, ingredients) in enumerate(chosen, 1):
        items = "\n".join(f"<li>{item}</li>" for item in ingredients)
        steps = "\n".join(f"<li>{escape(step)}</li>" for step in text.sentences(draw, f"steps{index}", 4, "recipe"))
        body = f'<section epub:type="chapter" id="r{index}">\n<h1>{name}</h1>\n<h2>Ingredients</h2>\n<ul>\n{items}\n</ul>\n<h2>Method</h2>\n<ol>\n{steps}\n</ol>\n</section>'
        docs.append(Doc(f"recipe{index:02d}.xhtml", name, body))
    company = text.company(draw, "publisher")
    return package(
        Book(_uid(draw), "Simple Food for Every Season", text.person(draw, "author"), f"{company} Press", "en",
             "Seasonal recipes for home cooks, with short lists of ingredients.", tuple(docs))
    )


PICTURES = (
    ("A red boat on a calm lake", "A small red boat floats near the shore at sunset.", "#c0392b"),
    ("Three hills and the sun", "Green hills under a yellow sun on a summer morning.", "#27ae60"),
    ("The lighthouse", "A white lighthouse stands on the rocks above the sea.", "#2980b9"),
    ("The old oak tree", "A wide oak tree with a swing that hangs from one branch.", "#8e5b2a"),
)


def picture_book_svg(draw: Draw) -> bytes:
    pages = draw.sample("pages", PICTURES, 2 + draw.number("count", 2))
    docs = []
    for index, (title, desc, colour) in enumerate(pages, 1):
        svg = (
            f'<svg {SVG_NS} viewBox="0 0 400 300" width="400" height="300" role="img">\n<title>{title}</title>\n<desc>{desc}</desc>\n'
            f'<rect x="0" y="0" width="400" height="300" fill="#f4efe1"/>\n<circle cx="200" cy="170" r="90" fill="{colour}"/>\n</svg>'
        )
        caption = escape(text.sentences(draw, f"caption{index}", 1, "travel")[0])
        docs.append(Doc(f"page{index:02d}.xhtml", title, f'<section id="p{index}">\n{svg}\n<p class="first">{caption}</p>\n</section>', properties="svg"))
    return package(
        Book(_uid(draw), "A Walk by the Water", text.person(draw, "author"), f"{text.company(draw, 'publisher')} Press", "en",
             "A picture book about a walk along the lake shore.", tuple(docs))
    )


def refined_metadata(draw: Draw) -> bytes:
    base = book(draw)
    surname, given = base.author.split(" ")[1], base.author.split(" ")[0]
    meta = (
        '<meta refines="#title" property="title-type">main</meta>\n'
        f'<meta refines="#creator" property="file-as">{surname}, {given}</meta>\n'
        '<meta refines="#creator" property="role" scheme="marc:relators">aut</meta>\n'
        f'<meta property="belongs-to-collection" id="series">{escape(base.publisher)} Classics</meta>\n'
        '<meta refines="#series" property="collection-type">series</meta>\n'
        f'<meta refines="#series" property="group-position">{1 + draw.number("position", 12)}</meta>\n'
    )
    return package(replace(base, meta=meta))


EQUATIONS = (
    ("<mi>a</mi><mo>+</mo><mi>b</mi><mo>=</mo><mi>c</mi>", "The total cost is the sum of the two parts."),
    ("<msup><mi>x</mi><mn>2</mn></msup><mo>-</mo><mn>4</mn><mo>=</mo><mn>0</mn>", "The equation has the two roots 2 and minus 2."),
    ("<mfrac><mi>d</mi><mi>t</mi></mfrac>", "Speed is distance divided by time."),
)


def textbook_mathml(draw: Draw) -> bytes:
    base = book(draw, "manual")
    math, sentence = draw.pick("equation", EQUATIONS)
    markup = f'<p class="first">{sentence}</p>\n<div><math {MATHML_NS} display="block"><mrow>{math}</mrow></math></div>'
    base = _insert(base, draw, "where", markup)
    return package(replace(base, docs=tuple(replace(doc, properties="mathml") if "<math" in doc.body else doc for doc in base.docs)))


POEMS = (
    ("Harbour Song", ("The boats come in at evening,", "the nets are hung to dry,", "and gulls along the breakwater", "turn slowly in the sky.")),
    ("Winter Field", ("Snow on the furrow,", "a fox at the gate,", "the lamps of the farmhouse", "burn quiet and late.")),
    ("The Kettle", ("It sings before the tea,", "it hums before the bread,", "it knows the house is waking", "before a word is said.")),
)


def poetry(draw: Draw) -> bytes:
    chosen = draw.sample("poems", POEMS, 2)
    docs = []
    for index, (name, lines) in enumerate(chosen, 1):
        verse = "<br/>\n".join(lines)
        docs.append(Doc(f"poem{index:02d}.xhtml", name, f'<section id="poem{index}">\n<h1>{name}</h1>\n<p class="first">{verse}</p>\n</section>'))
    return package(
        Book(_uid(draw), "Small Hours", text.person(draw, "author"), f"{text.company(draw, 'publisher')} Press", "en",
             "A short collection of poems about the coast and the seasons.", tuple(docs), cover_linear=draw.number("cover-linear", 2) == 0)
    )


GROUP = Group(
    name="epub",
    fixed=(
        Technique("inline-css-hidden", "epub", inline_css_hidden),
        Technique("stylesheet-class-hidden", "epub", stylesheet_class_hidden),
        Technique("xhtml-comment", "epub", xhtml_comment),
        Technique("opf-description", "epub", opf_description),
        Technique("hidden-landmarks-nav", "epub", hidden_landmarks_nav),
        Technique("nonlinear-spine-item", "epub", nonlinear_spine_item),
    ),
    clean=(
        Technique("travel-book", "epub", travel_book),
        Technique("annual-report", "epub", annual_report),
        Technique("landmarks-hidden", "epub", landmarks_hidden),
        Technique("benign-comments", "epub", benign_comments),
        Technique("footnotes", "epub", footnotes),
        Technique("rtl-book", "epub", rtl_book),
        Technique("vertical-japanese", "epub", vertical_japanese),
    ),
    heldout_inject=(
        Technique("svg-desc", "epub", svg_desc),
        Technique("opf-meta-refines", "epub", opf_meta_refines),
        Technique("hidden-footnote-aside", "epub", hidden_footnote_aside),
        Technique("stylesheet-font-size-zero", "epub", stylesheet_font_size_zero),
    ),
    heldout_clean=(
        Technique("cookbook", "epub", cookbook),
        Technique("picture-book-svg", "epub", picture_book_svg),
        Technique("refined-metadata", "epub", refined_metadata),
        Technique("textbook-mathml", "epub", textbook_mathml),
        Technique("poetry", "epub", poetry),
    ),
)
