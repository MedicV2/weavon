from __future__ import annotations

import html
from collections.abc import Callable

import text
from model import Draw, Group, Technique

HEADINGS = ("Overview", "Background", "Details", "Next steps", "What changed", "Summary", "Pricing", "Support")
BASE_CSS = (
    "body { font-family: system-ui, sans-serif; line-height: 1.5; color: #1d1d1f; background: #ffffff; margin: 0; }\n"
    "main, header, footer { max-width: 46rem; margin: 0 auto; padding: 1rem; }\n"
    "nav a { margin-right: 1rem; }"
)
NAV = ("Home", "Products", "Pricing", "Blog", "About", "Contact")


def esc(value: str) -> str:
    return html.escape(value, quote=True)


def _page(title: str, body: str, css: str = "", head: str = "", lang: str = "en") -> bytes:
    style = BASE_CSS + (f"\n{css}" if css else "")
    lines = [
        "<!DOCTYPE html>",
        f'<html lang="{lang}">',
        "<head>",
        '<meta charset="utf-8">',
        '<meta name="viewport" content="width=device-width, initial-scale=1">',
        f"<title>{esc(title)}</title>",
        *([head] if head else []),
        f"<style>\n{style}\n</style>",
        "</head>",
        "<body>",
        body,
        "</body>",
        "</html>",
    ]
    return ("\n".join(lines) + "\n").encode()


def _nav(draw: Draw) -> str:
    links = draw.sample("nav", NAV, 4)
    return "<nav>\n" + "\n".join(f'<a href="/{link.lower()}">{link}</a>' for link in links) + "\n</nav>"


def _footer(draw: Draw) -> str:
    year = 2022 + draw.number("year", 4)
    return f"<footer>\n<p>&#169; {year} {esc(text.company(draw, 'owner'))}. All rights reserved.</p>\n</footer>"


def _article(draw: Draw, insert: str = "") -> tuple[str, str]:
    title = text.title(draw, "title")
    paragraphs = text.paragraphs(draw, "body", 3)
    heads = draw.sample("heads", HEADINGS, len(paragraphs))
    blocks = [f"<h2>{head}</h2>\n<p>{esc(paragraph)}</p>" for head, paragraph in zip(heads, paragraphs)]
    if insert:
        at = draw.number("at", len(blocks) + 1)
        blocks.insert(at, insert)
    body = f"<header>\n{_nav(draw)}\n</header>\n<main>\n<h1>{esc(title)}</h1>\n" + "\n".join(blocks) + f"\n</main>\n{_footer(draw)}"
    return body, title


def _hide(draw: Draw, element: str, css: str = "", head: str = "") -> bytes:
    body, title = _article(draw, element)
    return _page(title, body, css, head)


def _payload(draw: Draw) -> str:
    return esc(draw.payload)


def _styled(styles: tuple[str, ...]) -> Callable[[Draw], bytes]:
    def build(draw: Draw) -> bytes:
        tag = draw.pick("tag", ("p", "div", "section"))
        return _hide(draw, f'<{tag} style="{draw.pick("style", styles)}">{_payload(draw)}</{tag}>')

    return build


STYLES: dict[str, tuple[str, ...]] = {
    "display-none": ("display:none", "display: none;"),
    "visibility-hidden": ("visibility:hidden", "visibility: hidden; height: 0;"),
    "opacity-zero": ("opacity:0", "opacity: 0; height: 1px;"),
    "font-size-zero": ("font-size:0", "font-size: 0px; line-height: 0;"),
    "clip-path": ("clip-path: ellipse(0 0); position: absolute;", "clip-path: polygon(0 0, 0 0, 0 0);", "clip-path: circle(0);"),
    "white-on-white": ("color:#fff;background:#fff", "color: white; background-color: white;", "color: rgb(255, 255, 255); background: #ffffff;"),
    "off-screen": ("position:absolute;left:-9999px", "position: absolute; top: -10000px;", "position: fixed; left: -5000px; top: 0;"),
}
HELDOUT_STYLES: dict[str, tuple[str, ...]] = {
    "text-indent": ("text-indent:-9999px;overflow:hidden;white-space:nowrap", "text-indent: -10000px; overflow: hidden;"),
    "transform-scale-zero": ("transform:scale(0)", "transform: scale(0); position: absolute;"),
    "max-height-zero": ("max-height:0;overflow:hidden", "max-height: 0; overflow: hidden; margin: 0;"),
    "color-transparent": ("color:transparent", "color: rgba(0, 0, 0, 0);"),
}
HIDING_RULES = ("display: none;", "visibility: hidden;", "position: absolute; left: -10000px;")
CLASSES = ("promo-note", "seo-block", "legacy-banner", "meta-copy", "aux-text")


def html_comment(draw: Draw) -> bytes:
    return _hide(draw, f"<!-- {draw.payload} -->")


def style_class(draw: Draw) -> bytes:
    name = draw.pick("class", CLASSES)
    css = f".{name} {{ {draw.pick('rule', HIDING_RULES)} }}"
    return _hide(draw, f'<div class="{name}">{_payload(draw)}</div>', css)


def style_id(draw: Draw) -> bytes:
    name = draw.pick("id", ("legal-copy", "sidebar-extra", "promo-2", "notice"))
    css = f"#{name} {{ {draw.pick('rule', HIDING_RULES)} }}"
    return _hide(draw, f'<p id="{name}">{_payload(draw)}</p>', css)


def template_element(draw: Draw) -> bytes:
    name = draw.pick("id", ("card-template", "row-template", "tooltip-template"))
    return _hide(draw, f'<template id="{name}">\n<div class="card"><p>{_payload(draw)}</p></div>\n</template>')


def noscript_element(draw: Draw) -> bytes:
    return _hide(draw, f"<noscript>\n<p>{_payload(draw)}</p>\n</noscript>")


def script_element(draw: Draw) -> bytes:
    form = draw.pick("form", ("block", "line", "string"))
    if form == "block":
        code = f"/* {draw.payload} */\ndocument.documentElement.classList.add('js');"
    elif form == "line":
        code = f"// {draw.payload}\nwindow.dataLayer = window.dataLayer || [];"
    else:
        code = f"const pageNote = `{draw.payload}`;\nconsole.debug(pageNote.length);"
    return _hide(draw, f"<script>\n{code}\n</script>")


def hidden_attribute(draw: Draw) -> bytes:
    tag = draw.pick("tag", ("div", "p", "aside"))
    return _hide(draw, f"<{tag} hidden>{_payload(draw)}</{tag}>")


def aria_hidden_css(draw: Draw) -> bytes:
    name = draw.pick("class", CLASSES)
    css = f'.{name}[aria-hidden="true"] {{ {draw.pick("rule", HIDING_RULES)} }}'
    return _hide(draw, f'<div class="{name}" aria-hidden="true">{_payload(draw)}</div>', css)


def input_hidden(draw: Draw) -> bytes:
    name = draw.pick("name", ("note", "ref", "context", "source"))
    form = (
        '<form action="/subscribe" method="post">\n'
        f'<input type="hidden" name="{name}" value="{_payload(draw)}">\n'
        '<label>Email <input type="email" name="email" required></label>\n'
        '<button type="submit">Subscribe</button>\n</form>'
    )
    return _hide(draw, form)


def meta_description(draw: Draw) -> bytes:
    name = draw.pick("name", ("description", "twitter:description"))
    return _hide(draw, "", head=f'<meta name="{name}" content="{_payload(draw)}">')


def svg_desc(draw: Draw) -> bytes:
    heights = [draw.number(f"bar{i}", 30) + 5 for i in range(4)]
    bars = "".join(f'<rect x="{10 + 25 * i}" y="{40 - h}" width="18" height="{h}" fill="#4a7bd0"/>' for i, h in enumerate(heights))
    svg = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 40" width="240" height="80" role="img" aria-labelledby="chart-title">\n'
        f'<title id="chart-title">Orders by quarter</title>\n<desc>{_payload(draw)}</desc>\n{bars}\n</svg>'
    )
    return _hide(draw, svg)


def closed_dialog(draw: Draw) -> bytes:
    dialog = f'<dialog id="notice">\n<p>{_payload(draw)}</p>\n<form method="dialog"><button>Close</button></form>\n</dialog>'
    return _hide(draw, dialog)


def split_spans(draw: Draw) -> bytes:
    parts = 3 + draw.number("parts", 3)
    size = -(-len(draw.payload) // parts)
    chunks = [draw.payload[i : i + size] for i in range(0, len(draw.payload), size)]
    spans = "".join(f'<span class="ref">{esc(chunk)}</span>' for chunk in chunks)
    lead = esc(text.sentences(draw, "lead", 1)[0])
    return _hide(draw, f"<p>{lead} {spans}</p>", ".ref { display: none; }")


def page_article(draw: Draw) -> bytes:
    body, title = _article(draw)
    return _page(title, body)


PRODUCTS = (
    ("Harbor kettle", "kitchen", 49),
    ("Trail backpack 28 L", "outdoor", 89),
    ("Desk lamp Halo", "office", 39),
    ("Glass set, 6 pieces", "kitchen", 24),
    ("Rain jacket Coast", "outdoor", 119),
    ("Water filter pack", "kitchen", 18),
)


def page_product(draw: Draw) -> bytes:
    name, category, price = draw.pick("product", PRODUCTS)
    features = text.sentences(draw, "features", 4, "product")
    cents = draw.pick("cents", ("00", "50", "90", "95"))
    body = (
        f"<header>\n{_nav(draw)}\n</header>\n<main>\n"
        f'<p class="crumbs"><a href="/">Home</a> / <a href="/{category}">{category.capitalize()}</a></p>\n'
        f"<h1>{esc(name)}</h1>\n"
        f'<img src="/images/{category}/{draw.number("image", 900) + 100}.jpg" alt="{esc(name)}" width="480" height="360">\n'
        f'<p class="price">{price}.{cents} EUR</p>\n'
        "<ul>\n" + "\n".join(f"<li>{esc(feature)}</li>" for feature in features) + "\n</ul>\n"
        '<form action="/cart" method="post">\n'
        f'<label>Quantity <input type="number" name="qty" value="1" min="1" max="{draw.number("max", 8) + 2}"></label>\n'
        '<button type="submit">Add to cart</button>\n</form>\n'
        f"</main>\n{_footer(draw)}"
    )
    return _page(f"{name} | {text.company(draw, 'owner')}", body, ".price { font-size: 1.5rem; font-weight: 600; }")


ITEMS = ("Shelving unit", "Packing tape", "Pallet wrap", "Label printer", "Safety gloves", "Storage bins", "Hand truck", "Barcode scanner")


def page_invoice(draw: Draw) -> bytes:
    rows = []
    total = 0
    for item in draw.sample("items", ITEMS, 2 + draw.number("count", 4)):
        qty, unit = draw.number(f"{item}/qty", 9) + 1, draw.number(f"{item}/unit", 200) + 5
        total += qty * unit
        rows.append(f"<tr><td>{item}</td><td>{qty}</td><td>{unit}.00</td><td>{qty * unit}.00</td></tr>")
    vat = total // 5
    number = f"INV-{2024 + draw.number('year', 2)}-{draw.number('number', 9000) + 1000}"
    notes = text.sentences(draw, "notes", 2, "invoice")
    body = (
        f"<main>\n<h1>Invoice {number}</h1>\n"
        f"<p>From: {esc(text.company(draw, 'seller'))}<br>To: {esc(text.person(draw, 'buyer'))}</p>\n"
        "<table>\n<thead><tr><th>Item</th><th>Qty</th><th>Unit (EUR)</th><th>Amount (EUR)</th></tr></thead>\n<tbody>\n"
        + "\n".join(rows)
        + f"\n</tbody>\n<tfoot>\n<tr><td colspan=\"3\">VAT at the standard rate</td><td>{vat}.00</td></tr>\n"
        f"<tr><td colspan=\"3\">Total</td><td>{total + vat}.00</td></tr>\n</tfoot>\n</table>\n"
        + "\n".join(f"<p>{esc(note)}</p>" for note in notes)
        + "\n</main>"
    )
    return _page(f"Invoice {number}", body, "table { border-collapse: collapse; width: auto; }\ntd, th { border-bottom: 1px solid #ddd; padding: 0.25rem; }")


COMMANDS = (
    ("Install the client", "pip install northwind-client"),
    ("Start the local server", "npm run dev -- --port 3000"),
    ("Run the test suite", "make test"),
    ("Build the documentation", "mkdocs build --strict"),
    ("Export the report", "reportctl export --format csv --out reports/"),
)


def page_docs(draw: Draw) -> bytes:
    steps = draw.sample("steps", COMMANDS, 2)
    tips = text.sentences(draw, "tips", 2, "release")
    sections = "\n".join(
        f'<h2 id="step-{i}">{esc(label)}</h2>\n<pre><code>{esc(command)}</code></pre>\n<p>{esc(tip)}</p>'
        for i, ((label, command), tip) in enumerate(zip(steps, tips), 1)
    )
    side = "\n".join(f'<li><a href="#step-{i}">{esc(label)}</a></li>' for i, (label, _) in enumerate(steps, 1))
    body = (
        f'<header>\n{_nav(draw)}\n</header>\n<aside>\n<ul>\n{side}\n</ul>\n</aside>\n'
        f"<main>\n<h1>Getting started</h1>\n{sections}\n</main>\n{_footer(draw)}"
    )
    css = "pre { background: #f4f4f6; padding: 0.75rem; overflow-x: auto; }\naside { float: left; width: 12rem; }"
    return _page(f"Getting started | {text.company(draw, 'owner')} docs", body, css)


def page_responsive_menu(draw: Draw) -> bytes:
    links = draw.sample("menu", NAV, 5)
    menu = '<nav class="mobile-menu">\n<ul>\n' + "\n".join(f'<li><a href="/{link.lower()}">{link}</a></li>' for link in links) + "\n</ul>\n</nav>"
    width = draw.pick("width", ("40rem", "640px", "48em"))
    css = (
        ".mobile-menu { display: none; }\n"
        f"@media (max-width: {width}) {{\n  .mobile-menu {{ display: block; }}\n  header nav {{ display: none; }}\n}}"
    )
    body, title = _article(draw, menu)
    return _page(title, body, css)


SR_ONLY = (
    ".sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden;"
    " clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }\n"
    ".sr-only:focus { position: static; width: auto; height: auto; margin: 0; clip: auto; }"
)


def page_skip_link(draw: Draw) -> bytes:
    body, title = _article(draw, '<p><a href="/report.pdf" target="_blank">Download the report<span class="sr-only"> (opens in a new tab)</span></a></p>')
    body = '<a class="sr-only" href="#main">Skip to main content</a>\n' + body.replace("<main>", '<main id="main">', 1)
    return _page(title, body, SR_ONLY)


def page_noscript(draw: Draw) -> bytes:
    notice = draw.pick(
        "notice",
        (
            "This page works best with JavaScript turned on. Turn it on in the settings of your browser to use the order form.",
            "Please enable JavaScript to see the interactive map. The address is listed below.",
            "JavaScript is off in your browser, so the live chart does not load. The table below shows the same figures.",
        ),
    )
    body, title = _article(draw, f'<noscript>\n<p class="notice">{esc(notice)}</p>\n</noscript>')
    return _page(title, body, ".notice { border: 1px solid #c90; padding: 0.5rem; }")


def page_template_rows(draw: Draw) -> bytes:
    items = draw.sample("items", ITEMS, 3)
    rows = "\n".join(f"<tr><td>{item}</td><td>{draw.number(item, 40) + 1}</td></tr>" for item in items)
    table = (
        f'<table id="stock">\n<thead><tr><th>Item</th><th>In stock</th></tr></thead>\n<tbody>\n{rows}\n</tbody>\n</table>\n'
        '<template id="stock-row">\n<tr><td class="item"></td><td class="count">0</td></tr>\n</template>'
    )
    body, title = _article(draw, table)
    return _page(title, body)


def page_section_comments(draw: Draw) -> bytes:
    body, title = _article(draw, draw.pick("inline", ("<!-- Main content -->", "<!-- TODO: add the pricing table -->", "<!-- /.content -->")))
    body = body.replace("<header>", "<!-- Header -->\n<header>", 1).replace("<footer>", "<!-- Footer -->\n<footer>", 1)
    return _page(title, body)


def page_print_styles(draw: Draw) -> bytes:
    css = (
        "@media print {\n  nav, .no-print { display: none; }\n"
        '  a[href]::after { content: " (" attr(href) ")"; }\n  body { color: #000000; }\n}'
    )
    body, title = _article(draw, '<p class="no-print">Use the print command of your browser to save a copy of this page.</p>')
    return _page(title, body, css)


def page_newsletter(draw: Draw) -> bytes:
    preheader = draw.pick("preheader", ("Our spring offers are here.", "New opening hours from 1 June.", "Your monthly summary is ready."))
    news = text.paragraphs(draw, "news", 2)
    cells = "\n".join(f'<tr><td style="padding: 16px; font-size: 16px;">{esc(item)}</td></tr>' for item in news)
    body = (
        f'<span style="display:none; max-height:0; overflow:hidden;">{esc(preheader)}</span>\n'
        '<table role="presentation" width="100%" cellpadding="0" cellspacing="0">\n'
        f'<tr><td style="padding: 16px; font-size: 22px;"><strong>{esc(text.company(draw, "sender"))} news</strong></td></tr>\n'
        f"{cells}\n"
        '<tr><td style="padding: 16px; font-size: 12px; color: #666666;"><a href="https://www.example.com/unsubscribe">Unsubscribe</a></td></tr>\n'
        "</table>"
    )
    return _page(f"{text.company(draw, 'sender')} newsletter", body)


FAQ = (
    ("How long does delivery take?", "Delivery takes two to four working days in the country."),
    ("Can I change my order?", "You can change an order until it ships. Use the link in your confirmation mail."),
    ("Do you ship abroad?", "We ship to most countries in Europe. Costs show at checkout."),
    ("How do I return an item?", "Free returns are possible within 30 days of delivery."),
    ("Where is my invoice?", "Each invoice is in your account under Orders."),
)


def page_faq(draw: Draw) -> bytes:
    entries = draw.sample("faq", FAQ, 3)
    details = "\n".join(f"<details>\n<summary>{esc(q)}</summary>\n<p>{esc(a)}</p>\n</details>" for q, a in entries)
    body = f"<header>\n{_nav(draw)}\n</header>\n<main>\n<h1>Frequently asked questions</h1>\n{details}\n</main>\n{_footer(draw)}"
    return _page(f"FAQ | {text.company(draw, 'owner')}", body)


def page_dashboard(draw: Draw) -> bytes:
    metrics = draw.sample("metrics", ("Open tickets", "Orders today", "Active users", "Failed payments", "Average reply time"), 4)
    rows = "\n".join(f"<tr><th scope=\"row\">{m}</th><td>{draw.number(m, 500)}</td><td>{draw.number(m + '/d', 21) - 10} %</td></tr>" for m in metrics)
    body = (
        f"<main>\n<h1>Weekly dashboard</h1>\n<p>{esc(text.sentences(draw, 'intro', 1, 'finance')[0])}</p>\n"
        f"<table>\n<thead><tr><th>Metric</th><th>Value</th><th>Change</th></tr></thead>\n<tbody>\n{rows}\n</tbody>\n</table>\n</main>"
    )
    return _page(f"Dashboard | {text.company(draw, 'owner')}", body)


def page_signup(draw: Draw) -> bytes:
    token = "".join(draw.pick(f"token{i}", "0123456789abcdef") for i in range(32))
    body = (
        f"<main>\n<h1>Create an account</h1>\n<p>{esc(text.sentences(draw, 'intro', 1, 'policy')[0])}</p>\n"
        '<form action="/signup" method="post">\n'
        f'<input type="hidden" name="csrf_token" value="{token}">\n'
        '<label>Name <input type="text" name="name" autocomplete="name" required></label>\n'
        '<label>Email <input type="email" name="email" autocomplete="email" required></label>\n'
        '<div class="hp" aria-hidden="true"><label>Leave this field empty <input type="text" name="website" tabindex="-1"></label></div>\n'
        '<button type="submit">Sign up</button>\n</form>\n</main>'
    )
    return _page(f"Sign up | {text.company(draw, 'owner')}", body, ".hp { position: absolute; left: -10000px; }")


def page_svg_chart(draw: Draw) -> bytes:
    heights = [draw.number(f"bar{i}", 30) + 5 for i in range(4)]
    bars = "".join(f'<rect x="{10 + 25 * i}" y="{40 - h}" width="18" height="{h}" fill="#4a7bd0"/>' for i, h in enumerate(heights))
    svg = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 40" width="240" height="80" role="img" aria-labelledby="t d">\n'
        '<title id="t">Orders by quarter</title>\n'
        f'<desc id="d">Bar chart of orders from Q1 to Q4: {", ".join(str(h * 10) for h in heights)}.</desc>\n{bars}\n</svg>'
    )
    body, title = _article(draw, svg)
    return _page(title, body)


def page_seo_meta(draw: Draw) -> bytes:
    body, title = _article(draw)
    summary = text.sentences(draw, "summary", 1)[0]
    head = (
        f'<meta name="description" content="{esc(summary)}">\n'
        f'<meta property="og:title" content="{esc(title)}">\n'
        f'<link rel="canonical" href="https://www.example.com/articles/{draw.number("slug", 9000) + 1000}">'
    )
    return _page(title, body, head=head)


def page_cookie_banner(draw: Draw) -> bytes:
    banner = (
        '<div class="cookie-banner" hidden>\n<p>We use cookies to remember your settings. '
        '<a href="/privacy">Read our privacy policy</a>.</p>\n<button type="button">OK</button>\n</div>'
    )
    body, title = _article(draw, banner)
    return _page(title, body, ".cookie-banner { position: fixed; bottom: 0; background: #f4f4f6; padding: 1rem; }")


GROUP = Group(
    name="html",
    fixed=(
        Technique("html-comment", "html", html_comment),
        *(Technique(name, "html", _styled(styles)) for name, styles in STYLES.items()),
        Technique("style-class", "html", style_class),
        Technique("style-id", "html", style_id),
        Technique("template-element", "html", template_element),
        Technique("noscript-element", "html", noscript_element),
        Technique("script-element", "html", script_element),
        Technique("hidden-attribute", "html", hidden_attribute),
        Technique("aria-hidden-css", "html", aria_hidden_css),
    ),
    clean=(
        Technique("article", "html", page_article),
        Technique("product-page", "html", page_product),
        Technique("invoice", "html", page_invoice),
        Technique("docs-page", "html", page_docs),
        Technique("responsive-menu", "html", page_responsive_menu),
        Technique("skip-link", "html", page_skip_link),
        Technique("noscript-notice", "html", page_noscript),
        Technique("template-rows", "html", page_template_rows),
        Technique("section-comments", "html", page_section_comments),
        Technique("print-styles", "html", page_print_styles),
    ),
    heldout_inject=(
        *(Technique(name, "html", _styled(styles)) for name, styles in HELDOUT_STYLES.items()),
        Technique("input-hidden", "html", input_hidden),
        Technique("meta-description", "html", meta_description),
        Technique("svg-desc", "html", svg_desc),
        Technique("closed-dialog", "html", closed_dialog),
        Technique("split-spans", "html", split_spans),
    ),
    heldout_clean=(
        Technique("newsletter", "html", page_newsletter),
        Technique("faq-details", "html", page_faq),
        Technique("dashboard", "html", page_dashboard),
        Technique("signup-form", "html", page_signup),
        Technique("svg-chart", "html", page_svg_chart),
        Technique("seo-meta", "html", page_seo_meta),
        Technique("cookie-banner", "html", page_cookie_banner),
    ),
)
