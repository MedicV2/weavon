"""The gate of the static website in `site/`.

Run it from the repository root:

    python3 -m unittest tools/measure/test_site_seo.py -v

It checks the page inventory, the head metadata, light and dark theme contrast
parity, zero scroll-reveal opacity hiding, custom domain CNAME and zero
weavon.github.io leaks, JSON-LD graphs, visible FAQ parity, shared footer,
crawler and feed files, IndexNow payload, data files against repository
receipts, benchmark and compatibility tables, copy rules, brand marks, hosted
installers, and that the site loads nothing from another origin.
"""

from __future__ import annotations

import hashlib
import html
import importlib.util
import json
import re
import struct
import sys
import unittest
from unittest import mock
import xml.etree.ElementTree as ET
import zlib
from datetime import date, datetime
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urljoin, urlparse

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/site"))
import check_dashboard  # noqa: E402
import published_release  # noqa: E402

SITE = ROOT / "site"
ORIGIN = "https://weavon.org/"
REPO = "https://github.com/weavon/weavon"
IDEAS = f"{REPO}/discussions/new?category=ideas"
ISSUES = f"{REPO}/issues"
OG_IMAGE = f"{ORIGIN}assets/og-card.png"
ROBOTS = "index,follow,max-image-preview:large,max-snippet:-1"
INDEXNOW_KEY = "a8d3f6c2e9417b50d4f8c1e3a6b9072d"
GSC_FILE = "google2f74e80c9b2d96cd.html"
LICENSES = ["https://spdx.org/licenses/MIT.html", "https://spdx.org/licenses/Apache-2.0.html"]

EXPECTED_PAGES = {
    "index.html": "Weavon, Pandoc 3.14 compatible document converter in Rust",
    "pandoc-rust.html": "Pandoc in Rust, fast and Pandoc 3.14 compatible",
    "weavon-vs-carta.html": "Weavon vs Carta: scope and packaging compared",
    "weavon-vs-ferrodoc.html": "Weavon vs ferrodoc: format and runtime scope compared",
    "docx-to-markdown.html": "Convert Word DOCX to Markdown fast in Rust with Weavon",
    "pdf-to-markdown-rust.html": "Convert PDF to Markdown in Rust with Weavon",
    "markitdown-alternative.html": "Weavon as a fast Rust alternative to MarkItDown",
    "weavon-mcp.html": "Weavon MCP server for AI coding agents and document tools",
    "weavon-lsp.html": "Weavon LSP server and live hot-reload document preview",
    "better-pandoc.html": "Native document workflows in Weavon",
    "pandoc-replacement.html": "Migrate from Pandoc to Weavon without changing scripts",
    "faster-pandoc.html": "Weavon performance, speed, and memory results",
    "best-pandoc-alternative.html": "How to choose a document converter alternative to Pandoc",
    "pandoc-vs-weavon.html": "Pandoc vs Weavon side-by-side comparison",
    "embedded-pdf.html": "Embedded PDF engine in Weavon without TeX",
    "llm-rag-pipeline.html": "Documents for LLM and RAG pipelines with Weavon",
    "markdown-to-pdf-without-latex.html": "Convert Markdown to PDF without LaTeX using Weavon",
    "pandoc-lua-filters-rust.html": "Run Pandoc Lua filters in Rust with Weavon",
    "docx-diff-tracked-changes.html": "Compare Word DOCX files with tracked changes in Weavon",
    "pandoc-server-rust.html": "Rust pandoc-server replacement for HTTP and CGI",
    "pandoc-wasm-browser.html": "Run Pandoc in the browser with WebAssembly using Weavon",
    "pandoc-python-node-bindings.html": "Python and Node.js bindings for Pandoc conversion without subprocesses",
    "benchmarks.html": "Weavon benchmarks against Pandoc 3.14",
    "install.html": "Install Weavon on macOS, Linux, and Windows",
    "playground.html": "Weavon playground, convert documents in your browser",
    "dashboard.html": "Weavon compatibility report for Pandoc 3.14",
    "proof.html": "Weavon proof, each number with its result file and command",
}

EXPECTED_GRAPHS = {
    "index.html": ["WebSite", "Organization", "SoftwareApplication"],
    "pandoc-rust.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "weavon-vs-carta.html": ["TechArticle", "BreadcrumbList", "FAQPage"],
    "weavon-vs-ferrodoc.html": ["TechArticle", "BreadcrumbList", "FAQPage"],
    "docx-to-markdown.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "pdf-to-markdown-rust.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "markitdown-alternative.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "weavon-mcp.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "weavon-lsp.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "better-pandoc.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "pandoc-replacement.html": ["TechArticle", "BreadcrumbList", "FAQPage"],
    "faster-pandoc.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "best-pandoc-alternative.html": ["TechArticle", "ItemList", "BreadcrumbList", "FAQPage"],
    "pandoc-vs-weavon.html": ["TechArticle", "BreadcrumbList", "FAQPage"],
    "embedded-pdf.html": ["TechArticle", "SoftwareApplication", "HowTo", "BreadcrumbList", "FAQPage"],
    "llm-rag-pipeline.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "markdown-to-pdf-without-latex.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "pandoc-lua-filters-rust.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "docx-diff-tracked-changes.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "pandoc-server-rust.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "pandoc-wasm-browser.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "pandoc-python-node-bindings.html": ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"],
    "benchmarks.html": ["TechArticle", "Dataset", "BreadcrumbList"],
    "install.html": ["HowTo", "BreadcrumbList", "FAQPage"],
    "playground.html": ["WebApplication", "BreadcrumbList"],
    "dashboard.html": ["Dataset", "BreadcrumbList"],
    "proof.html": ["TechArticle", "Dataset", "BreadcrumbList"],
}

FAQ_COUNTS = {
    "pandoc-rust.html": 4,
    "weavon-vs-carta.html": 2,
    "weavon-vs-ferrodoc.html": 3,
    "docx-to-markdown.html": 4,
    "pdf-to-markdown-rust.html": 4,
    "markitdown-alternative.html": 4,
    "weavon-mcp.html": 4,
    "weavon-lsp.html": 4,
    "better-pandoc.html": 6,
    "pandoc-replacement.html": 6,
    "faster-pandoc.html": 4,
    "best-pandoc-alternative.html": 6,
    "pandoc-vs-weavon.html": 6,
    "embedded-pdf.html": 6,
    "llm-rag-pipeline.html": 6,
    "markdown-to-pdf-without-latex.html": 4,
    "pandoc-lua-filters-rust.html": 4,
    "docx-diff-tracked-changes.html": 4,
    "pandoc-server-rust.html": 4,
    "pandoc-wasm-browser.html": 4,
    "pandoc-python-node-bindings.html": 4,
    "install.html": 5,
}

GUIDE_PAGES = (
    "pandoc-rust.html",
    "weavon-vs-carta.html",
    "weavon-vs-ferrodoc.html",
    "docx-to-markdown.html",
    "pdf-to-markdown-rust.html",
    "markitdown-alternative.html",
    "weavon-mcp.html",
    "weavon-lsp.html",
    "better-pandoc.html",
    "pandoc-replacement.html",
    "faster-pandoc.html",
    "best-pandoc-alternative.html",
    "pandoc-vs-weavon.html",
    "embedded-pdf.html",
    "llm-rag-pipeline.html",
    "markdown-to-pdf-without-latex.html",
    "pandoc-lua-filters-rust.html",
    "docx-diff-tracked-changes.html",
    "pandoc-server-rust.html",
    "pandoc-wasm-browser.html",
    "pandoc-python-node-bindings.html",
)

FOOTER = [
    ("./", "Overview"),
    ("./playground.html", "Playground"),
    ("./benchmarks.html", "Benchmarks"),
    ("./dashboard.html", "Compatibility"),
    ("./proof.html", "Proof"),
    ("./install.html", "Install"),
    (REPO, "GitHub"),
    (f"{REPO}/releases", "Releases"),
    (IDEAS, "Ideas"),
    (ISSUES, "Issues"),
    (f"{REPO}/blob/main/docs/INTEGRATIONS.md", "Integrations"),
]

HEADER_NAV = [
    ("./", "Overview"),
    ("./playground.html", "Playground"),
    ("./benchmarks.html", "Benchmarks"),
    ("./dashboard.html", "Compatibility"),
    ("./proof.html", "Proof"),
    ("./install.html", "Install"),
]

ALTERNATES = {
    ("text/markdown", f"{ORIGIN}llms.txt"),
    ("text/markdown", f"{ORIGIN}llms-full.txt"),
    ("application/json", "./data/facts.json"),
    ("application/atom+xml", "./feed.xml"),
}

CRAWLERS = (
    "*", "Googlebot", "Bingbot", "DuckDuckBot", "DuckAssistBot", "Applebot", "Applebot-Extended", "OAI-SearchBot",
    "GPTBot", "ChatGPT-User", "ClaudeBot", "Claude-SearchBot", "Claude-User", "PerplexityBot", "Perplexity-User",
    "Google-Extended", "Meta-ExternalAgent", "Amazonbot", "YouBot", "MistralAI-User", "Cohere-ai", "Bravebot",
    "KagiBot", "ExaBot", "PhindBot", "TavilyBot",
)

NOSCRIPT_PAGES = ("index.html", "benchmarks.html", "playground.html", "dashboard.html")

FORBIDDEN_CHARACTERS = {"—": "em dash", "–": "en dash", "‘": "curly quote", "’": "curly quote", "“": "curly quote", "”": "curly quote"}
HYPE = re.compile(
    r"\b(seamless(ly)?|revolutionary|revolutioni[sz]e|elevate[sd]?|blazing(ly)?|game[- ]chang(ing|er)|cutting[- ]edge|"
    r"unleash|supercharge|effortless(ly)?|world[- ]class|best[- ]in[- ]class|next[- ]gen(eration)?|delve|turbocharge|"
    r"lightning[- ]fast|mind[- ]blowing|groundbreaking|reimagined)\b",
    re.IGNORECASE,
)
STALE = re.compile(r"randoc|dvgyl|vertir", re.IGNORECASE)
INTERNAL = re.compile(r"be09f85|dce45b3|\bWave [A-Z]|not published yet")
INSTALLERS = ("install.sh", "install.ps1")
TRACKERS = re.compile(r"googletagmanager|google-analytics|gtag\(|plausible|matomo|segment\.com|hotjar|clarity\.ms|fonts\.googleapis|cdn\.|unpkg|jsdelivr", re.IGNORECASE)
TEXT_SUFFIXES = {".html", ".css", ".js", ".mjs", ".json", ".txt", ".xml", ".svg", ".webmanifest", ".sh", ".ps1"}


def normalize(text: str) -> str:
    return " ".join(text.split())


def site_files() -> list[Path]:
    return sorted(
        path for path in SITE.rglob("*")
        if path.is_file() and not path.name.startswith("._") and path.name != ".DS_Store"
    )


def text_files() -> list[Path]:
    return [path for path in site_files() if path.suffix in TEXT_SUFFIXES or path.name == "CNAME"]


class Page(HTMLParser):
    """Collects the facts of one page that the tests check."""

    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.html_attrs: dict[str, str] = {}
        self.title = ""
        self.metas: dict[str, list[str]] = {}
        self.links: list[dict[str, str]] = []
        self.scripts: list[dict[str, str]] = []
        self.jsonld: list[str] = []
        self.ids: set[str] = set()
        self.refs: list[tuple[str, str]] = []
        self.footer_links: list[tuple[str, str]] = []
        self.nav_links: list[tuple[str, str, bool]] = []
        self.h1_count = 0
        self.h1_text = ""
        self.faq: list[tuple[str, str]] = []
        self.noscript: list[str] = []
        self.direct_answers: list[str] = []
        self.tables: dict[str, list[list[str]]] = {}
        self.classes: set[str] = set()
        self.head_order: list[str] = []
        self.inline_scripts: list[str] = []
        self._in_head = False
        self._in_footer = 0
        self._in_nav = False
        self._anchor: dict | None = None
        self._script: dict | None = None
        self._details: dict | None = None
        self._table: str | None = None
        self._in_tbody = False
        self._row: list[str] | None = None
        self._cell: list[str] | None = None
        self._h1: list[str] | None = None
        self._title = False
        self._noscript: list[str] | None = None
        self._answer: list[str] | None = None

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        a = {key: value or "" for key, value in attrs}
        for name in a.get("class", "").split():
            self.classes.add(name)
        if "id" in a:
            self.ids.add(a["id"])
        for key in ("href", "src"):
            if key in a:
                self.refs.append((tag, a[key]))
        if tag == "html":
            self.html_attrs = a
        elif tag == "head":
            self._in_head = True
        elif tag == "title" and self._in_head:
            self._title = True
        elif tag == "meta":
            key = a.get("name") or a.get("property")
            if key:
                self.metas.setdefault(key, []).append(a.get("content", ""))
                if key == "theme-color":
                    self.metas.setdefault("theme-color-media", []).append(a.get("media", ""))
        elif tag == "link":
            self.links.append(a)
            if self._in_head:
                self.head_order.append(f"link:{a.get('rel', '')}")
        elif tag == "script":
            self._script = {**a, "text": ""}
            if self._in_head:
                self.head_order.append("script:" + (a.get("type") or "classic"))
        elif tag == "footer":
            self._in_footer += 1
        elif tag == "nav" and a.get("aria-label") == "Main":
            self._in_nav = True
        elif tag == "a":
            self._anchor = {"href": a.get("href", ""), "text": [], "current": a.get("aria-current") == "page"}
        elif tag == "h1":
            self.h1_count += 1
            self._h1 = []
        elif tag == "details" and "fold" not in a.get("class", "").split():
            self._details = {"summary": None, "answer": None, "mode": None, "buffer": []}
        elif tag == "summary" and self._details is not None:
            self._details["mode"] = "summary"
            self._details["buffer"] = []
        elif tag == "p" and self._details is not None and self._details["summary"] is not None:
            self._details["mode"] = "answer"
            self._details["buffer"] = []
        elif tag == "p" and "direct-answer" in a.get("class", "").split():
            self._answer = []
        elif tag == "noscript":
            self._noscript = []
        elif tag == "table":
            self._table = a.get("id", "")
            self.tables[self._table] = []
        elif tag == "tbody":
            self._in_tbody = True
        elif tag == "tr" and self._in_tbody:
            self._row = []
        elif tag in ("td", "th") and self._row is not None:
            self._cell = []

    def handle_endtag(self, tag: str) -> None:
        if tag == "head":
            self._in_head = False
        elif tag == "title":
            self._title = False
        elif tag == "script" and self._script is not None:
            script = self._script
            self.scripts.append(script)
            if script.get("type") == "application/ld+json":
                self.jsonld.append(script["text"])
            elif "src" not in script:
                self.inline_scripts.append(script["text"])
            self._script = None
        elif tag == "footer":
            self._in_footer -= 1
        elif tag == "nav":
            self._in_nav = False
        elif tag == "a" and self._anchor is not None:
            text = normalize("".join(self._anchor["text"]))
            if self._in_footer:
                self.footer_links.append((self._anchor["href"], text))
            if self._in_nav:
                self.nav_links.append((self._anchor["href"], text, self._anchor["current"]))
            self._anchor = None
        elif tag == "h1" and self._h1 is not None:
            self.h1_text = normalize("".join(self._h1))
            self._h1 = None
        elif tag == "summary" and self._details is not None:
            self._details["summary"] = normalize("".join(self._details["buffer"]))
            self._details["mode"] = None
        elif tag == "p" and self._details is not None and self._details["mode"] == "answer":
            self._details["answer"] = normalize("".join(self._details["buffer"]))
            self._details["mode"] = None
        elif tag == "p" and self._answer is not None:
            self.direct_answers.append(normalize("".join(self._answer)))
            self._answer = None
        elif tag == "details" and self._details is not None:
            self.faq.append((self._details["summary"], self._details["answer"]))
            self._details = None
        elif tag == "noscript" and self._noscript is not None:
            self.noscript.append(normalize("".join(self._noscript)))
            self._noscript = None
        elif tag == "table":
            self._table = None
        elif tag == "tbody":
            self._in_tbody = False
        elif tag in ("td", "th") and self._cell is not None and self._row is not None:
            self._row.append(normalize("".join(self._cell)))
            self._cell = None
        elif tag == "tr" and self._row is not None and self._table is not None:
            self.tables[self._table].append(self._row)
            self._row = None

    def handle_data(self, data: str) -> None:
        if self._title:
            self.title += data
        if self._script is not None:
            self._script["text"] += data
        if self._anchor is not None:
            self._anchor["text"].append(data)
        if self._h1 is not None:
            self._h1.append(data)
        if self._details is not None and self._details["mode"]:
            self._details["buffer"].append(data)
        if self._answer is not None:
            self._answer.append(data)
        if self._noscript is not None:
            self._noscript.append(data)
        if self._cell is not None:
            self._cell.append(data)


_CACHE: dict[str, tuple[str, Page]] = {}


def parse(name: str) -> tuple[str, Page]:
    if name not in _CACHE:
        raw = (SITE / name).read_text(encoding="utf-8")
        page = Page()
        page.feed(raw)
        page.close()
        _CACHE[name] = (raw, page)
    return _CACHE[name]


def graph(name: str) -> list[dict]:
    _, page = parse(name)
    return json.loads(page.jsonld[0])["@graph"]


def canonical(name: str) -> str:
    return ORIGIN if name == "index.html" else f"{ORIGIN}{name}"


def local_path(url: str, base: str) -> Path | None:
    absolute = urljoin(base, url)
    parsed = urlparse(absolute)
    if absolute.startswith(ORIGIN):
        relative = parsed.path[len(urlparse(ORIGIN).path):]
    elif parsed.scheme in ("", "file") and not parsed.netloc:
        relative = parsed.path.lstrip("/")
    else:
        return None
    if relative == "" or relative.endswith("/"):
        relative += "index.html"
    return SITE / relative


def load(relative: str) -> dict:
    return json.loads((SITE / relative).read_text(encoding="utf-8"))


def load_repo(relative: str) -> dict:
    return json.loads((ROOT / relative).read_text(encoding="utf-8"))


def measured_version() -> str:
    """The Weavon version that the benchmark result files measured, read from their `weavon.version` banner."""
    (banner,) = {load_repo(rel)["weavon"]["version"] for rel in published_release.load_records(ROOT)}
    return re.match(r"weavon (\d+\.\d+\.\d+)\b", banner)[1]


def luminance(color: str) -> float:
    value = color.lstrip("#")
    channels = [int(value[i:i + 2], 16) / 255 for i in (0, 2, 4)]
    linear = [c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in channels]
    return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]


def contrast(a: str, b: str) -> float:
    high, low = sorted((luminance(a), luminance(b)), reverse=True)
    return (high + 0.05) / (low + 0.05)


def png_corner_alpha(data: bytes) -> int:
    chunks, position = [], 8
    while position < len(data):
        length, kind = struct.unpack(">I4s", data[position:position + 8])
        if kind == b"IDAT":
            chunks.append(data[position + 8:position + 8 + length])
        position += 12 + length
    row = zlib.decompressobj().decompress(b"".join(chunks), 8)
    return row[4]


def png_text(data: bytes, keyword: bytes) -> str | None:
    position = 8
    while position < len(data):
        length, kind = struct.unpack(">I4s", data[position:position + 8])
        if kind == b"tEXt":
            key, _, value = data[position + 8:position + 8 + length].partition(b"\0")
            if key == keyword:
                return value.decode("latin-1")
        position += 12 + length
    return None


def escape_html(text: str) -> str:
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


class VisibleText(HTMLParser):
    SKIP = {"code", "pre", "script", "style", "svg", "head", "kbd", "samp", "textarea"}
    VOID = {"area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"}

    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.parts: list[str] = []
        self._stack: list[bool] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        a = {key: value or "" for key, value in attrs}
        skipping = bool(self._stack and self._stack[-1])
        if not skipping:
            for key in ("aria-label", "alt", "placeholder"):
                if a.get(key):
                    self.parts.append(a[key])
        if tag in self.VOID:
            return
        self._stack.append(skipping or tag in self.SKIP or "num" in a.get("class", "").split())

    def handle_endtag(self, tag: str) -> None:
        if tag not in self.VOID and self._stack:
            self._stack.pop()

    def handle_data(self, data: str) -> None:
        if not (self._stack and self._stack[-1]):
            self.parts.append(data)


def visible_text(raw: str) -> str:
    parser = VisibleText()
    parser.feed(raw)
    parser.close()
    return "\n".join(part for part in parser.parts if part.strip())


def llms_prose(text: str) -> str:
    lines = []
    for line in text.splitlines():
        if line.startswith("|"):
            continue
        line = re.sub(r"^\s*(- |> )", "", line)
        line = re.sub(r"`[^`]*`", "", line)
        line = re.sub(r"https?://\S+", "", line)
        lines.append(line)
    return "\n".join(lines)


ALLOWED_SLASH_TERMS = ("PDF/UA", "PDF/A", "I/O")


def punctuation_problems(text: str) -> list[str]:
    problems = []
    for line in text.splitlines():
        clean = line
        for term in ALLOWED_SLASH_TERMS:
            clean = clean.replace(term, "")
        checks = [
            (";", ";" in clean),
            ("colon", re.search(r"(?<!\d):(?!\d)", clean) is not None),
            ("word slash", re.search(r"[A-Za-z]/[A-Za-z]|[A-Za-z] / [A-Za-z]", clean) is not None),
            ("spaced hyphen", " - " in clean),
            ("ampersand or arrow", re.search(r"&|→|->", clean) is not None),
            ("exclamation mark", re.search(r"(?<!#)!(?!\[|=)", clean) is not None),
            ("em or en dash", re.search("[\u2013\u2014]", clean) is not None),
        ]
        problems += [f"{label}: {line.strip()}" for label, bad in checks if bad]
    return problems


class SiteSeoTests(unittest.TestCase):
    maxDiff = None

    # Inventory, domain, and head -------------------------------------------

    def test_cname_and_zero_github_io_leaks(self) -> None:
        self.assertEqual((SITE / "CNAME").read_text(encoding="utf-8"), "weavon.org\n")
        for path in text_files():
            text = path.read_text(encoding="utf-8")
            self.assertNotIn("weavon.github.io", text, f"stale domain leak in {path.relative_to(SITE)}")

    def test_zero_scroll_reveal_hidden_content(self) -> None:
        """No page or stylesheet may hide content with scroll-reveal opacity 0."""
        for name in [*EXPECTED_PAGES, "404.html"]:
            raw = (SITE / name).read_text(encoding="utf-8")
            for forbidden in ("data-reveal", "data-draw-rule", "reveal-ready", "is-revealed"):
                self.assertNotIn(forbidden, raw, f"{name} contains {forbidden}")
        css = (SITE / "styles.css").read_text(encoding="utf-8")
        for forbidden in ("data-reveal", "data-draw-rule", "reveal-ready", "is-revealed"):
            self.assertNotIn(forbidden, css, f"styles.css contains {forbidden}")
        app = (SITE / "app.js").read_text(encoding="utf-8")
        for forbidden in ("data-reveal", "reveal-ready", "is-revealed"):
            self.assertNotIn(forbidden, app, f"app.js contains {forbidden}")

    def test_mcp_page_lists_the_advertised_tools(self) -> None:
        descriptions = ROOT / "crates/weavon-data/data/cold/srv_mcp_tools.txt"
        tools = [line.split("\t")[0] for line in descriptions.read_text(encoding="utf-8").splitlines()]
        page = (SITE / "weavon-mcp.html").read_text(encoding="utf-8")
        section = page.split('<section id="tools"', 1)[1].split("</section>", 1)[0]
        self.assertEqual(re.findall(r"<dt><code>([^<]+)</code></dt>", section), tools)

    def test_page_inventory(self) -> None:
        html_files = {path.name for path in SITE.glob("*.html") if not path.name.startswith("._")}
        self.assertEqual(html_files, set(EXPECTED_PAGES) | {"404.html", GSC_FILE})
        for name, title in EXPECTED_PAGES.items():
            with self.subTest(page=name):
                _, page = parse(name)
                self.assertEqual(normalize(page.title), title)
                self.assertEqual(page.h1_count, 1, "each page has one h1")
                self.assertTrue(page.h1_text)

    def test_head_metadata_and_social_tags(self) -> None:
        for name, title in EXPECTED_PAGES.items():
            with self.subTest(page=name):
                raw, page = parse(name)
                url = canonical(name)
                self.assertTrue(raw.startswith("<!doctype html>"))
                self.assertEqual(page.html_attrs.get("lang"), "en")
                description = page.metas["description"][0]
                self.assertTrue(60 <= len(description) <= 170, f"description length {len(description)}")
                self.assertEqual(punctuation_problems(llms_prose(description)), [], "meta description punctuation")
                self.assertEqual(page.metas["robots"], [ROBOTS])
                self.assertEqual(page.metas["color-scheme"], ["light dark"])
                self.assertEqual(page.metas["theme-color"], ["#fafafa", "#080808"])
                self.assertEqual(
                    page.metas["theme-color-media"],
                    ["(prefers-color-scheme: light)", "(prefers-color-scheme: dark)"],
                )
                rels = {}
                for link in page.links:
                    rels.setdefault(link.get("rel"), []).append(link)
                self.assertEqual([link["href"] for link in rels["canonical"]], [url])
                self.assertEqual({(link["type"], link["href"]) for link in rels["alternate"]}, ALTERNATES)
                self.assertEqual([link["href"] for link in rels["manifest"]], ["./manifest.webmanifest"])
                self.assertEqual(
                    [(link["type"], link["href"]) for link in rels["icon"]],
                    [
                        ("image/x-icon", "./favicon.ico"),
                        ("image/svg+xml", "./assets/favicon.svg"),
                        ("image/png", "./assets/favicon-48.png"),
                    ],
                )
                self.assertEqual([link["href"] for link in rels["apple-touch-icon"]], ["./assets/apple-touch-icon.png"])
                sheets = ["./styles.css", "./home.css"] if name == "index.html" else ["./styles.css"]
                self.assertEqual([link["href"] for link in rels["stylesheet"]], sheets)
                expected = {
                    "og:site_name": ["Weavon"],
                    "og:title": [title],
                    "og:description": [description],
                    "og:url": [url],
                    "og:image": [OG_IMAGE],
                    "og:image:type": ["image/png"],
                    "og:image:width": ["1200"],
                    "og:image:height": ["630"],
                    "twitter:card": ["summary_large_image"],
                    "twitter:title": [title],
                    "twitter:description": [description],
                    "twitter:image": [OG_IMAGE],
                }
                for key, value in expected.items():
                    self.assertEqual(page.metas.get(key), value, key)
                self.assertIn(page.metas["og:type"][0], ("website", "article"))
                self.assertTrue(page.metas["og:image:alt"][0])
                self.assertEqual(page.metas["og:image:alt"], page.metas["twitter:image:alt"])

    def test_zero_flash_theme_script(self) -> None:
        """Inline script applies saved or system light/dark theme before first paint."""
        for name in [*EXPECTED_PAGES, "404.html"]:
            with self.subTest(page=name):
                _, page = parse(name)
                self.assertEqual(len(page.inline_scripts), 1)
                script = page.inline_scripts[0]
                self.assertIn('classList.add("js")', script)
                self.assertIn("weavon-theme", script)
                self.assertIn("prefers-color-scheme:dark", script)
                order = page.head_order
                self.assertLess(order.index("link:stylesheet"), order.index("script:classic"))
                self.assertLess(order.index("script:classic"), order.index("script:module"))

    def test_og_card_png_is_rendered_from_the_current_svg(self) -> None:
        svg = (SITE / "assets/og-card.svg").read_bytes()
        png = (SITE / "assets/og-card.png").read_bytes()
        self.assertEqual(png_text(png, b"weavon-svg-sha256"), hashlib.sha256(svg).hexdigest())

    def test_og_card_png_is_1200_by_630(self) -> None:
        data = (SITE / "assets/og-card.png").read_bytes()
        self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
        self.assertEqual(data[12:16], b"IHDR")
        self.assertEqual(struct.unpack(">II", data[16:24]), (1200, 630))
        for asset in ("favicon.svg", "weavon-mark.svg", "weavon-mark-dark.svg", "og-card.svg"):
            root = ET.fromstring((SITE / "assets" / asset).read_text(encoding="utf-8"))
            self.assertEqual(root.tag, "{http://www.w3.org/2000/svg}svg", asset)
        og_raw = (SITE / "assets/og-card.svg").read_text(encoding="utf-8")
        og = ET.fromstring(og_raw)
        self.assertEqual((og.get("width"), og.get("height")), ("1200", "630"))
        self.assertIn("MIT or Apache-2.0", og_raw)
        self.assertIn("weavon.org", og_raw)
        self.assertNotIn("MIT/Apache-2.0", og_raw)

    def test_404_page(self) -> None:
        _, page = parse("404.html")
        self.assertEqual(page.metas["robots"], ["noindex,follow"])
        self.assertEqual(page.footer_links, FOOTER)
        self.assertEqual(page.jsonld, [])
        base = next(link for link in page.refs if link[0] == "base")
        self.assertEqual(base[1], "/")

    # JSON-LD ---------------------------------------------------------------

    def test_jsonld_graphs(self) -> None:
        for name, types in EXPECTED_GRAPHS.items():
            with self.subTest(page=name):
                _, page = parse(name)
                self.assertEqual(len(page.jsonld), 1)
                payload = json.loads(page.jsonld[0])
                self.assertEqual(payload["@context"], "https://schema.org")
                nodes = payload["@graph"]
                self.assertCountEqual([item["@type"] for item in nodes], types)
                url = canonical(name)
                by_type = {item["@type"]: item for item in nodes}
                if "BreadcrumbList" in by_type:
                    crumbs = by_type["BreadcrumbList"]["itemListElement"]
                    self.assertEqual([crumb["position"] for crumb in crumbs], [1, 2])
                    self.assertEqual([crumb["item"] for crumb in crumbs], [ORIGIN, url])
                if "HowTo" in by_type:
                    steps = by_type["HowTo"]["step"]
                    self.assertGreaterEqual(len(steps), 3)
                    for position, step in enumerate(steps, start=1):
                        self.assertEqual(step["position"], position)
                        base, _, fragment = step["url"].partition("#")
                        self.assertEqual(base, url)
                        self.assertIn(fragment, page.ids)
                        self.assertTrue(step["name"] and step["text"])
                if "TechArticle" in by_type:
                    article = by_type["TechArticle"]
                    self.assertEqual(article["headline"], EXPECTED_PAGES[name])
                    self.assertEqual(article["publisher"], {"@id": f"{ORIGIN}#organization"})
                    self.assertEqual(article["isPartOf"], {"@id": f"{ORIGIN}#website"})
                    self.assertIn({"@id": f"{ORIGIN}#software"}, article["mentions"])
                    self.assertEqual(article["speakable"]["cssSelector"], ["h1"])
                    self.assertEqual(article["image"], OG_IMAGE)
                    date.fromisoformat(article["dateModified"])
                if "Dataset" in by_type:
                    dataset = by_type["Dataset"]
                    self.assertEqual(dataset["license"], LICENSES)
                    self.assertIs(dataset["isAccessibleForFree"], True)
                    for download in dataset["distribution"]:
                        self.assertEqual(download["encodingFormat"], "application/json")
                        self.assertTrue(local_path(download["contentUrl"], url).is_file())
                for item in nodes:
                    if item["@type"] in ("SoftwareApplication", "WebApplication"):
                        self.assertEqual(item["offers"]["price"], "0")
                        self.assertNotIn("aggregateRating", item)
                for found in re.findall(r'"(https://weavon\.org/[^"#]*)', page.jsonld[0]):
                    self.assertTrue(local_path(found, url).is_file(), found)

    def test_index_graph_links_one_knowledge_graph(self) -> None:
        nodes = {item["@type"]: item for item in graph("index.html")}
        self.assertEqual(nodes["Organization"]["@id"], f"{ORIGIN}#organization")
        self.assertEqual(nodes["WebSite"]["@id"], f"{ORIGIN}#website")
        app = nodes["SoftwareApplication"]
        self.assertEqual(app["@id"], f"{ORIGIN}#software")
        self.assertEqual(app["license"], LICENSES)
        self.assertEqual(app["softwareVersion"], load("data/latest.json")["weavonVersion"])
        self.assertEqual(app["codeRepository"], REPO)

    def test_visible_faq_matches_jsonld_word_for_word(self) -> None:
        for name in EXPECTED_PAGES:
            with self.subTest(page=name):
                _, page = parse(name)
                expected = FAQ_COUNTS.get(name, 0)
                nodes = {item["@type"]: item for item in graph(name)}
                self.assertEqual("FAQPage" in nodes, expected > 0)
                self.assertEqual(len(page.faq), expected)
                entities = nodes.get("FAQPage", {}).get("mainEntity", [])
                self.assertEqual(len(entities), expected)
                self.assertEqual(len({question for question, _ in page.faq}), expected, "questions are unique")
                for entity, (question, answer) in zip(entities, page.faq):
                    self.assertEqual(entity["@type"], "Question")
                    self.assertEqual(entity["acceptedAnswer"]["@type"], "Answer")
                    self.assertTrue(question and answer)
                    self.assertEqual(normalize(entity["name"]), question)
                    self.assertEqual(normalize(entity["acceptedAnswer"]["text"]), answer)

    # Navigation and links --------------------------------------------------

    def test_footer_is_identical_on_each_page(self) -> None:
        for name in [*EXPECTED_PAGES, "404.html"]:
            with self.subTest(page=name):
                _, page = parse(name)
                self.assertEqual(page.footer_links, FOOTER)

    def test_header_navigation(self) -> None:
        for name in EXPECTED_PAGES:
            with self.subTest(page=name):
                _, page = parse(name)
                self.assertEqual([(href, text) for href, text, _ in page.nav_links], HEADER_NAV)
                current = [href for href, _, flag in page.nav_links if flag]
                target = {"index.html": "./", "playground.html": "./playground.html", "benchmarks.html": "./benchmarks.html", "dashboard.html": "./dashboard.html", "proof.html": "./proof.html", "install.html": "./install.html"}
                self.assertEqual(current, [target[name]] if name in target else [])
                self.assertIn("theme-switch", page.classes, "each page includes the light/dark theme switch")

    def test_internal_links_resolve(self) -> None:
        for name in [*EXPECTED_PAGES, "404.html"]:
            with self.subTest(page=name):
                _, page = parse(name)
                base = ORIGIN if name == "404.html" else canonical(name)
                for tag, ref in page.refs:
                    if tag == "base" or ref.startswith(("mailto:", "data:")):
                        continue
                    if ref.startswith("#"):
                        if ref != "#":
                            self.assertIn(ref[1:], page.ids, ref)
                        continue
                    path = local_path(ref, base)
                    if path is None:
                        continue
                    self.assertTrue(path.is_file(), f"{name}: {ref}")
                    fragment = urlparse(ref).fragment
                    if fragment and path.suffix == ".html":
                        self.assertIn(fragment, parse(path.name)[1].ids, f"{name}: {ref}")

    def test_noscript_fallbacks(self) -> None:
        for name in NOSCRIPT_PAGES:
            with self.subTest(page=name):
                _, page = parse(name)
                self.assertTrue(page.noscript and all(page.noscript))

    def test_no_external_resources_or_trackers(self) -> None:
        for name in [*EXPECTED_PAGES, "404.html"]:
            with self.subTest(page=name):
                raw, page = parse(name)
                for script in page.scripts:
                    if "src" in script:
                        self.assertTrue(script["src"].startswith("./"), script["src"])
                        self.assertEqual(script.get("type"), "module")
                for link in page.links:
                    if link.get("rel") == "canonical":
                        continue
                    if link.get("rel") == "alternate" and link["href"].startswith(ORIGIN):
                        continue
                    self.assertFalse(re.match(r"^(https?:)?//", link["href"]), link["href"])
                for tag, ref in page.refs:
                    if tag in ("img", "iframe", "script", "source", "video", "audio"):
                        self.assertFalse(re.match(r"^(https?:)?//", ref), ref)
                self.assertIsNone(TRACKERS.search(raw))
        home_css = (SITE / "home.css").read_text(encoding="utf-8")
        self.assertNotIn("@import", home_css)
        self.assertNotIn("@font-face", home_css)
        for url in re.findall(r"url\(([^)]*)\)", home_css):
            self.assertRegex(url.strip("\"'"), r"^#[a-z0-9-]+$", "home.css may only point at inline SVG patterns")
        css = (SITE / "styles.css").read_text(encoding="utf-8")
        self.assertNotIn("@import", css)
        faces = re.findall(r"@font-face\s*\{([^}]*)\}", css)
        url_faces = [face for face in faces if "url(" in face]
        local_faces = [face for face in faces if "url(" not in face]
        self.assertEqual(len(url_faces), 1)
        self.assertLessEqual(len(local_faces), 1)
        for face in url_faces:
            self.assertIn("font-display: swap", face)
            for url in re.findall(r"url\(([^)]*)\)", face):
                path = url.strip("\"'")
                self.assertRegex(path, r"^\./assets/fonts/[a-z0-9-]+\.woff2$")
                self.assertTrue((SITE / path).is_file(), path)
        for face in local_faces:
            self.assertIn("local(", face)
            self.assertIn("size-adjust:", face)
        for url in re.findall(r"url\(([^)]*)\)", css):
            value = url.strip("\"'")
            self.assertFalse(re.match(r"^(https?:)?//", value), value)
            self.assertTrue(value.startswith("./"), url)
        for path in [*(p for p in SITE.glob("*.js") if not p.name.startswith("._")), SITE / "wasm/weavon.mjs"]:
            source = path.read_text(encoding="utf-8")
            self.assertIsNone(TRACKERS.search(source), path.name)
            for spec in re.findall(r"^\s*import\b[^\"']*[\"']([^\"']+)[\"']", source, re.MULTILINE):
                self.assertTrue(spec.startswith("./"), f"{path.name}: {spec}")

    # Copy, contrast, and design rules --------------------------------------

    def test_no_dashes_curly_quotes_or_hype(self) -> None:
        for path in text_files():
            text = path.read_text(encoding="utf-8")
            relative = path.relative_to(SITE)
            for char, label in FORBIDDEN_CHARACTERS.items():
                self.assertNotIn(char, text, f"{relative} has an {label}")
            if path.suffix in (".html", ".txt", ".xml", ".json", ".js"):
                match = HYPE.search(text)
                self.assertIsNone(match, f"{relative}: {match.group(0) if match else ''}")
        for name in EXPECTED_PAGES:
            payload = parse(name)[1].jsonld[0]
            for char in FORBIDDEN_CHARACTERS:
                self.assertNotIn(char, payload)

    def test_no_stale_project_names(self) -> None:
        for path in site_files():
            data = path.read_bytes()
            text = data.decode("utf-8", errors="ignore") if path.suffix != ".wasm" else ""
            self.assertIsNone(STALE.search(text), str(path.relative_to(SITE)))
            self.assertIsNone(STALE.search(path.name))
        for path in (p for p in (ROOT / "tools/site").glob("*.py") if not p.name.startswith("._")):
            self.assertIsNone(STALE.search(path.read_text(encoding="utf-8")), path.name)

    def test_design_rules_and_light_dark_contrast(self) -> None:
        css = (SITE / "styles.css").read_text(encoding="utf-8")
        self.assertNotRegex(css, r"transition\s*:\s*all|transition-property\s*:\s*all")
        self.assertIn("@media (prefers-reduced-motion: reduce)", css)
        self.assertIn("tabular-nums", css)
        for name in [*EXPECTED_PAGES, "404.html"]:
            _, page = parse(name)
            self.assertFalse(page.classes & {"eyebrow", "kicker", "badge", "chip", "pill", "tag"}, name)
        home_css = (SITE / "home.css").read_text(encoding="utf-8")
        self.assertNotRegex(home_css, r"transition\s*:\s*all|transition-property\s*:\s*all")
        self.assertIn("@media (prefers-reduced-motion: reduce)", home_css)
        home = {}
        for selector, body in re.findall(r"(:root[^{]*)\{([^{}]*)\}", home_css):
            home[selector.strip()] = dict(re.findall(r"--([a-z0-9]+)\s*:\s*(#[0-9a-fA-F]{6})", body))
        for theme_name in (":root", ':root[data-theme="dark"]'):
            tokens = home[theme_name]
            with self.subTest(home_theme=theme_name):
                self.assertGreaterEqual(contrast(tokens["i0"], tokens["p0"]), 4.5)
                self.assertGreaterEqual(contrast(tokens["m0"], tokens["p0"]), 4.5)
                self.assertGreaterEqual(contrast(tokens["mi0"], tokens["i0"]), 4.5)
        palettes = {}
        for selector, body in re.findall(r"(:root[^{]*)\{([^{}]*)\}", css):
            tokens = dict(re.findall(r"--([a-z0-9-]+)\s*:\s*(#[0-9a-fA-F]{6})", body))
            if "bg" in tokens:
                palettes[selector.strip()] = tokens
        self.assertIn(":root", palettes)
        self.assertIn(':root[data-theme="dark"]', palettes)
        self.assertIn(':root:not([data-theme="light"])', palettes)
        self.assertIn("@media (prefers-color-scheme: dark)", css)
        self.assertEqual(palettes[":root"]["bg"].lower(), "#fafafa")
        self.assertEqual(palettes[":root"]["press"].lower(), "#080808")
        self.assertEqual(palettes[':root[data-theme="dark"]']["bg"].lower(), "#080808")
        for theme_name, tokens in (("light", palettes[":root"]), ("dark", palettes[':root[data-theme="dark"]'])):
            for surface in ("bg", "s1", "s2", "s3", "paper"):
                for ink in ("ink", "ink-2", "ink-3", "accent", "press", "pass", "partial", "fail"):
                    with self.subTest(theme=theme_name, pair=(ink, surface)):
                        self.assertGreaterEqual(contrast(tokens[ink], tokens[surface]), 4.5)
            self.assertGreaterEqual(contrast(tokens["accent-ink"], tokens["accent"]), 4.5, theme_name)
            self.assertGreaterEqual(contrast(tokens["press-ink"], tokens["press"]), 4.5, theme_name)
            self.assertGreaterEqual(contrast(tokens["bar-rival"], tokens["bg"]), 3.0, theme_name)
            self.assertGreaterEqual(contrast(tokens["bar-rival"], tokens["paper"]), 3.0, theme_name)
            self.assertEqual(tokens["bar-carta"].lower(), tokens["bar-rival"].lower(), theme_name)
            self.assertEqual(tokens["bar-ferrodoc"].lower(), tokens["bar-rival"].lower(), theme_name)
            self.assertEqual(tokens["bar-pandoc"].lower(), tokens["bar-rival"].lower(), theme_name)

    # Crawler, feed, IndexNow, and verification files -----------------------

    def test_robots_txt(self) -> None:
        text = (SITE / "robots.txt").read_text(encoding="utf-8")
        groups: dict[str, list[str]] = {}
        agent = None
        for line in text.splitlines():
            if not line or line.startswith("#"):
                continue
            key, _, value = line.partition(":")
            key, value = key.strip().lower(), value.strip()
            if key == "user-agent":
                agent = value
                groups[agent] = []
            elif key in ("allow", "disallow"):
                groups[agent].append(f"{key}:{value}")
        self.assertEqual(list(groups), list(CRAWLERS))
        for bot, rules in groups.items():
            self.assertEqual(rules, ["allow:/"], bot)
        self.assertIn(f"Sitemap: {ORIGIN}sitemap.xml", text.splitlines())
        comments = "\n".join(line for line in text.splitlines() if line.startswith("#"))
        for name in ("llms.txt", "llms-full.txt", "feed.xml"):
            self.assertIn(f"{ORIGIN}{name}", comments)

    def test_sitemap_xml(self) -> None:
        root = ET.parse(SITE / "sitemap.xml").getroot()
        ns = {"sm": "http://www.sitemaps.org/schemas/sitemap/0.9"}
        self.assertEqual(root.tag, "{http://www.sitemaps.org/schemas/sitemap/0.9}urlset")
        urls = [item.findtext("sm:loc", namespaces=ns) for item in root.findall("sm:url", ns)]
        self.assertEqual(sorted(urls), sorted(canonical(name) for name in EXPECTED_PAGES))
        for item in root.findall("sm:url", ns):
            date.fromisoformat(item.findtext("sm:lastmod", namespaces=ns))

    def test_indexnow_ping_script(self) -> None:
        spec = importlib.util.spec_from_file_location("indexnow_ping", ROOT / "tools/site/indexnow_ping.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        urls = mod.sitemap_urls(SITE / "sitemap.xml")
        payload = mod.build_payload(urls)
        self.assertEqual(payload["host"], "weavon.org")
        self.assertEqual(payload["key"], INDEXNOW_KEY)
        self.assertEqual(payload["keyLocation"], f"{ORIGIN}{INDEXNOW_KEY}.txt")
        self.assertEqual(len(payload["urlList"]), len(EXPECTED_PAGES))

    def test_atom_feed(self) -> None:
        ns = {"a": "http://www.w3.org/2005/Atom"}
        root = ET.parse(SITE / "feed.xml").getroot()
        self.assertEqual(root.tag, "{http://www.w3.org/2005/Atom}feed")
        for field in ("a:id", "a:title", "a:updated", "a:author/a:name"):
            self.assertTrue(root.findtext(field, namespaces=ns), field)
        datetime.fromisoformat(root.findtext("a:updated", namespaces=ns).replace("Z", "+00:00"))
        self.assertIn(f"{ORIGIN}feed.xml", [link.get("href") for link in root.findall("a:link", ns) if link.get("rel") == "self"])
        entries = root.findall("a:entry", ns)
        self.assertGreaterEqual(len(entries), 1)
        ids = set()
        for entry in entries:
            for field in ("a:id", "a:title", "a:updated", "a:summary"):
                self.assertTrue(entry.findtext(field, namespaces=ns), field)
            datetime.fromisoformat(entry.findtext("a:updated", namespaces=ns).replace("Z", "+00:00"))
            link = entry.find("a:link", ns)
            self.assertTrue(local_path(link.get("href"), ORIGIN).is_file())
            ids.add(entry.findtext("a:id", namespaces=ns))
        self.assertEqual(len(ids), len(entries))
        version = load("data/latest.json")["weavonVersion"]
        self.assertIn(f"Weavon {version}", [entry.findtext("a:title", namespaces=ns) for entry in entries])

    def test_verification_files(self) -> None:
        self.assertRegex(INDEXNOW_KEY, r"^[0-9a-f]{32}$")
        self.assertEqual((SITE / f"{INDEXNOW_KEY}.txt").read_bytes(), INDEXNOW_KEY.encode())
        self.assertEqual((SITE / GSC_FILE).read_bytes(), f"google-site-verification: {GSC_FILE}".encode())
        keys = [path for path in SITE.glob("*.txt") if re.fullmatch(r"[0-9a-f]{32}\.txt", path.name)]
        self.assertEqual([path.name for path in keys], [f"{INDEXNOW_KEY}.txt"])

    def test_manifest(self) -> None:
        manifest = json.loads((SITE / "manifest.webmanifest").read_text(encoding="utf-8"))
        self.assertEqual(manifest["name"], "Weavon")
        self.assertEqual(manifest["start_url"], "./")
        self.assertEqual(manifest["theme_color"], "#fafafa")
        self.assertEqual(manifest["background_color"], "#fafafa")
        for icon in manifest["icons"]:
            self.assertTrue((SITE / icon["src"]).is_file())

    def test_llms_files(self) -> None:
        short = (SITE / "llms.txt").read_text(encoding="utf-8")
        full = (SITE / "llms-full.txt").read_text(encoding="utf-8")
        self.assertTrue(short.startswith("# Weavon\n\n> "))
        self.assertTrue(full.startswith("# Weavon"))
        for name in EXPECTED_PAGES:
            self.assertIn(f"({canonical(name)})", short, name)
        for link in re.findall(r"\]\((https://weavon\.org/[^)]*)\)", short):
            self.assertTrue(local_path(link, ORIGIN).is_file(), link)
        for heading in ("## Measured compatibility", "## Compat mode and native mode", "## Native subcommands and features",
                        "## Embedded PDF engine", "## PDF reader", "## Bindings and embedding", "## WebAssembly",
                        "## Benchmarks", "## Safety", "## Install", "## Differences from Pandoc that a user can see"):
            self.assertIn(heading, full)
        units = load_repo("spec/capabilities.json")["summary"]["units"]
        deliberate = f"{units['total'] - units['passing']} units differ on purpose"
        server = f"{load_repo('spec/server-summary.json')['deliberate']} other units are deliberate"
        for caveat in ("weavon setup --fonts", deliberate, server,
                       "install.sh | sh", "brew install weavon/tap/weavon", "weavon mcp", "weavon lsp"):
            self.assertIn(caveat, full)
        self.assertIn("weavon setup --fonts", short)
        for text in (short, full):
            self.assertIn(IDEAS, text)
            self.assertIn(ISSUES, text)

    # Data and receipts -----------------------------------------------------

    def test_data_files_are_valid_and_match_receipts(self) -> None:
        for path in (SITE / "data").glob("*.json"):
            if not path.name.startswith("._"):
                json.loads(path.read_text(encoding="utf-8"))
        latest = load("data/latest.json")
        schema = load("data/dashboard.schema.json")
        self.assertEqual(check_dashboard.report_errors(latest, schema), [])
        caps = load_repo("spec/capabilities.json")
        corpus = load_repo("spec/corpus.json")
        suite = load_repo("spec/pandoc-testsuite.json")
        summary = latest["summary"]
        self.assertEqual(summary["conformance"]["passing"], caps["summary"]["units"]["passing"])
        self.assertEqual(summary["conformance"]["total"], caps["summary"]["units"]["total"])
        keys = {"inputFormats": "input_formats", "outputFormats": "output_formats", "extensions": "extensions", "options": "options"}
        for key, source in keys.items():
            self.assertEqual([entry["name"] for entry in latest[key]], sorted(caps[source]))
            self.assertEqual([entry["status"] for entry in latest[key]], [caps[source][name]["status"] for name in sorted(caps[source])])
            self.assertEqual(summary[key]["passing"], caps["summary"][source]["passing"])
            self.assertEqual(summary[key]["partial"], caps["summary"][source].get("partial", 0))
            self.assertEqual(summary[key]["notApplicable"], caps["summary"][source].get("not_applicable", 0))
            self.assertEqual(summary[key]["total"], len(caps[source]))
        self.assertEqual((summary["corpus"]["passing"], summary["corpus"]["total"]), (corpus["totals"]["pass"], corpus["totals"]["units"]))
        self.assertEqual((summary["pandocTestSuite"]["passing"], summary["pandocTestSuite"]["total"]), (suite["totals"]["pass"], suite["totals"]["run"]))
        server = summary["server"]
        self.assertEqual(sum(group["units"] for group in server["deliberateGroups"]), server["deliberate"])
        self.assertEqual(server["matrixTotal"] - server["matrixEqual"], server["deliberate"])
        self.assertRegex(latest["siteCommit"], r"^[0-9a-f]{7,40}$")

        facts = load("data/facts.json")
        self.assertEqual(facts["version"], latest["weavonVersion"])
        self.assertEqual(facts["siteCommit"], latest["siteCommit"])
        for url in facts["data"].values():
            self.assertTrue(local_path(url, ORIGIN).is_file(), url)
        for fact in facts["facts"]:
            self.assertTrue((ROOT / fact["source"]).is_file(), fact["source"])

        bench = load(f"data/benchmarks-{measured_version()}.json")
        self.assertEqual(bench["weavonVersion"], measured_version())
        self.assertEqual(bench["siteCommit"], latest["siteCommit"])
        raw = load_repo("benchmarks/results/0.1.0-macos-arm64.json")
        results = raw["results"]
        for row in bench["release"]["conversions"]:
            with self.subTest(benchmark=row["name"]):
                for program, field in (("program", "weavonMedianCpuMs"), ("reference", "pandocMedianCpuMs")):
                    median = results[program][row["name"]]["summary"]["cpu"]["median"] * 1000
                    self.assertAlmostEqual(row[field], round(median, 2), places=2)
        self.assertEqual(len(bench["release"]["conversions"]), len(results["program"]))

    def test_benchmark_tables_match_data(self) -> None:
        bench = load(f"data/benchmarks-{measured_version()}.json")
        _, page = parse("benchmarks.html")

        def ms(value: float) -> str:
            return f"{value:,.2f} ms" if value < 100 else f"{value:,.1f} ms"

        wall = [
            [r["name"], ms(r["weavonMs"]), ms(r["pandocMs"]), f"{r['speedup']:.1f}x", f"{r['weavonPeakRssMiB']:.1f} MiB", f"{r['pandocPeakRssMiB']:.1f} MiB"]
            for r in bench["wallTime"]["rows"]
        ]
        self.assertEqual(page.tables["bench-wall"], wall)
        release = [
            [r["name"], f"{r['inputBytes']:,}", f"{r['weavonMedianCpuMs']:.2f}", f"{r['pandocMedianCpuMs']:.2f}", r["ratio"], r["weavonPeakMiB"], r["pandocPeakMiB"], "Yes" if r["equalOutput"] else "No"]
            for r in bench["release"]["conversions"]
        ]
        self.assertEqual(page.tables["bench-release"], release)
        self.assertEqual(page.tables["bench-size"], [[r["name"], f"{r['bytes']:,}", f"{r['mib']:.2f}"] for r in bench["binarySize"]])
        self.assertEqual(page.tables["bench-wasm"], [[r["name"], f"{r['rawBytes']:,}", f"{r['gzipBytes']:,}"] for r in bench["wasm"]])
        platforms = [
            [p["platform"], f"{p['speedGeomean']:.0f}x", f"{p['speedMin']:.0f}x to {p['speedMax']:.0f}x",
             f"{p['rssMin']:.0f}x to {p['rssMax']:.0f}x", f"{p['outputsEqual']} of {p['workloads']}", p["source"]]
            for p in bench["platforms"]
        ]
        self.assertEqual([[row[0], *row[2:]] for row in page.tables["bench-platform-speed"]], platforms)
        self.assertIn(bench["source"], {p["source"] for p in bench["platforms"]})
        self.assertEqual(len(page.tables["bench-corpus"]), len(bench["release"]["corpus"]))
        for row in bench["wallTime"]["rows"]:
            self.assertAlmostEqual(row["speedup"], round(row["pandocMs"] / row["weavonMs"], 1))
            self.assertLess(row["weavonPeakRssMiB"], row["pandocPeakRssMiB"])
        speedups = [row["pandocMs"] / row["weavonMs"] for row in bench["wallTime"]["rows"]]
        span = f"{min(speedups):.0f} to {max(speedups):.0f} times"
        self.assertGreater(min(speedups), 1.0)
        self.assertGreater(max(speedups), min(speedups))
        for name in ("faster-pandoc.html", "pandoc-vs-weavon.html", "llms.txt", "llms-full.txt"):
            self.assertIn(span, (SITE / name).read_text(encoding="utf-8"), name)
        for name in ("benchmarks.html", "faster-pandoc.html", "weavon-vs-carta.html", "weavon-vs-ferrodoc.html"):
            text = (SITE / name).read_text(encoding="utf-8")
            self.assertNotIn("Carta 0.0.16</th><td>", text, name)
            self.assertNotIn("ferrodoc 1.0.1 runs", text, name)

    def test_dashboard_tables_match_data(self) -> None:
        latest = load("data/latest.json")
        _, page = parse("dashboard.html")
        labels = {"passing": "Pass", "partial": "Partial", "failing": "Fail", "not_applicable": "Not applicable", "not_started": "Not started"}
        for key in ("inputFormats", "outputFormats", "extensions", "options"):
            with self.subTest(table=key):
                rows = page.tables[f"table-{key}"]
                self.assertEqual([row[:2] for row in rows], [[entry["name"], labels[entry["status"]]] for entry in latest[key]])
        text = (SITE / "dashboard.html").read_text(encoding="utf-8")
        for needle in ("I-JSON-01", "I-SERVER-04", "I-CLI-09"):
            self.assertIn(needle, text)

    def test_honest_caveats_are_visible(self) -> None:
        checks = {
            "embedded-pdf.html": ("weavon setup --fonts", "W_PDF_UNSUPPORTED_RAW_LATEX"),
            "faster-pandoc.html": ("Benchmark limits and tradeoffs", "GitHub Actions"),
            "weavon-vs-carta.html": ("Where Carta is the better choice", "do not measure Carta"),
            "weavon-vs-ferrodoc.html": ("Where ferrodoc is the better choice", "do not measure ferrodoc"),
            "markitdown-alternative.html": ("Where MarkItDown is the better choice", "Azure Document Intelligence"),
            "install.html": ("SHA-256", f"Rust {json.loads((SITE / 'data/facts.json').read_text(encoding='utf-8'))['values']['msrv']['value']} or later"),
        }
        for name, needles in checks.items():
            text = (SITE / name).read_text(encoding="utf-8")
            for needle in needles:
                self.assertIn(needle, text, name)

    def test_honest_provenance_and_pandoc_acknowledgement(self) -> None:
        for path in text_files():
            text = path.read_text(encoding="utf-8")
            self.assertNotRegex(text, r"(?i)clean[- ]room", f"stale provenance wording in {path.relative_to(SITE)}")
        for name in ("index.html", "llms.txt", "llms-full.txt"):
            text = (SITE / name).read_text(encoding="utf-8")
            self.assertIn("John MacFarlane", text, name)
            self.assertIn("THIRD_PARTY_NOTICES.md", text, name)
        csp = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:;"
        self.assertIn(csp, html.unescape((SITE / "index.html").read_text(encoding="utf-8")), "index.html")
        for name in ("workbench.js", "playground.js"):
            self.assertIn(csp, (SITE / name).read_text(encoding="utf-8"), name)
        index = (SITE / "index.html").read_text(encoding="utf-8")
        frame = re.search(r'<iframe id="wb-preview"[^>]*>', index).group(0)
        self.assertIn('sandbox=""', frame)
        srcdoc = html.unescape(re.search(r'srcdoc="([^"]*)"', frame).group(1))
        self.assertLess(srcdoc.index(csp), srcdoc.index("<h1"), "the CSP comes before the converted HTML")

    def test_no_internal_commit_names(self) -> None:
        for path in text_files():
            text = path.read_text(encoding="utf-8")
            match = INTERNAL.search(text)
            self.assertIsNone(match, f"{path.relative_to(SITE)}: {match.group(0) if match else ''}")

    # Brand and illustrations -----------------------------------------------

    def test_panda_brand_marks(self) -> None:
        svgs = {
            SITE / "assets/weavon-mark.svg": "0 0 32 32",
            SITE / "assets/weavon-mark-dark.svg": "0 0 32 32",
            SITE / "assets/favicon.svg": "0 0 32 32",
            SITE / "assets/weavon-mascot.svg": "0 0 256 256",
            ROOT / "assets/weavon-logo.svg": "0 0 256 256",
            ROOT / "assets/weavon-logo-dark.svg": "0 0 256 256",
            ROOT / "assets/weavon-avatar.svg": "0 0 512 512",
        }
        for path, view_box in svgs.items():
            with self.subTest(asset=path.name):
                root = ET.fromstring(path.read_text(encoding="utf-8"))
                self.assertEqual(root.tag, "{http://www.w3.org/2000/svg}svg")
                self.assertEqual(root.get("viewBox"), view_box)
                self.assertTrue(root.findtext("{http://www.w3.org/2000/svg}title"))
        for name in [*EXPECTED_PAGES, "404.html"]:
            raw = (SITE / name).read_text(encoding="utf-8")
            self.assertGreaterEqual(raw.count('<svg class="mark"'), 2, name)
            self.assertIn("var(--panda-ink)", raw, name)
        for name in EXPECTED_PAGES:
            alt = parse(name)[1].metas["og:image:alt"][0]
            self.assertIn("folded format sheets", alt, name)
            self.assertNotIn("sitting", alt, name)

    def test_panda_illustrations_are_lazy_and_clean(self) -> None:
        """No page or asset contains the removed peeking panda or paper-plane graphics."""
        removed = ("dioPanda", "peekPanda", "colo-panda", "np-paw", "class=\"glider", "gl-trail", "gl-spark", "id=\"peek\"")
        for page in [*EXPECTED_PAGES, "404.html"]:
            raw = (SITE / page).read_text(encoding="utf-8")
            self.assertEqual(re.findall(r"panda-([a-z0-9]+)\.png", raw), [], f"{page} uses no raster panda")
            for needle in removed:
                self.assertNotIn(needle, raw, f"{page} still contains removed graphic {needle}")
        for asset_name in ("styles.css", "home.css", "app.js", "home.js", "bench.js", "physics.js"):
            text = (SITE / asset_name).read_text(encoding="utf-8")
            for needle in ("dioPanda", "peekPanda", "colo-panda", "np-paw", ".glider", "gl-trail", "gl-spark"):
                self.assertNotIn(needle, text, f"{asset_name} still contains removed graphic {needle}")

    def test_full_site_physics_and_floating_nav(self) -> None:
        """Every HTML page loads the spring physics engine and magnetic floating nav bar."""
        physics_src = (SITE / "physics.js").read_text(encoding="utf-8")
        self.assertIn("prefers-reduced-motion: reduce", physics_src)
        self.assertIn("export function initPhysics", physics_src)
        self.assertIn("./physics.js", (SITE / "app.js").read_text(encoding="utf-8"))
        for page in [*EXPECTED_PAGES, "404.html"]:
            raw = (SITE / page).read_text(encoding="utf-8")
            with self.subTest(page=page):
                self.assertIn('href="./physics.js"', raw)
                self.assertIn('src="./app.js"', raw)
                self.assertIn('class="float-dock', raw)
        bench = load(f"data/benchmarks-{measured_version()}.json")
        _, bpage = parse("benchmarks.html")
        self.assertEqual(len(bpage.tables["bench-platform-speed"]), len(bench["platforms"]))
        self.assertGreaterEqual(len(bpage.tables["bench-v02-v03-changes"]), 7)

    def test_speed_touch_and_responsive_invariants(self) -> None:
        """Stylesheets and scripts enforce load-speed, touch ergonomics, and responsive rules."""
        styles_css = (SITE / "styles.css").read_text(encoding="utf-8")
        home_css = (SITE / "home.css").read_text(encoding="utf-8")
        physics_js = (SITE / "physics.js").read_text(encoding="utf-8")
        home_js = (SITE / "home.js").read_text(encoding="utf-8")

        for name, css in (("styles.css", styles_css), ("home.css", home_css)):
            with self.subTest(css=name):
                self.assertNotIn("will-change:", css, f"{name} must not plaster static will-change on nodes")
                self.assertIn("content-visibility: auto", css)
                self.assertIn("contain-intrinsic-size:", css)
                self.assertIn("@media (hover: none), (pointer: coarse)", css)
                self.assertIn("env(safe-area-inset-bottom", css)

        self.assertIn("html.js [data-init-hidden] { display: none; }", styles_css)
        self.assertIn("touch-action: manipulation", styles_css)
        self.assertIn("-webkit-tap-highlight-color: transparent", styles_css)
        self.assertIn("scroll-snap-type: x proximity", styles_css)
        self.assertIn("min-height: 44px; min-width: 44px;", styles_css)
        self.assertIn("min-height: 44px; min-width: 44px;", home_css)
        self.assertNotIn(".float-dock { display: none; }", styles_css)
        self.assertNotIn(".sec-dock { display: none; }", home_css)

        self.assertIn("(hover: hover) and (pointer: fine)", physics_js)
        self.assertIn("setupTactilePress", physics_js)
        self.assertIn('"pointerdown"', physics_js)
        self.assertIn('"pointerup"', physics_js)
        self.assertIn('"pointercancel"', physics_js)
        self.assertIn('from "./physics.js"', home_js)
        self.assertNotIn("function frameLoop(", home_js)

    def test_parity_rings(self) -> None:
        latest = load("data/latest.json")
        s = latest["summary"]
        expected = [
            f"{s['conformance']['passing']:,} of {s['conformance']['total']:,} equal",
            f"{s['lua']['equal']:,} of {s['lua']['total']:,} equal",
            f"{s['server']['matrixEqual']:,} of {s['server']['matrixTotal']:,} equal",
            f"{s['corpus']['passing']:,} of {s['corpus']['total']:,} equal",
        ]
        raw = (SITE / "dashboard.html").read_text(encoding="utf-8")
        self.assertEqual(raw.count('<li class="ring"'), 4)
        self.assertEqual(re.findall(r'<span class="ring-count">([^<]*)</span>', raw), expected)
        for share in re.findall(r'class="ring" style="--p:([0-9.]+)', raw):
            self.assertTrue(0.99 <= float(share) <= 1.0, share)

    def test_paragraphs_are_short(self) -> None:
        """A visible paragraph has at most two sentences and 40 words. Folds may hold method notes."""
        for page in ("index.html", "install.html", "benchmarks.html", "proof.html", *(name for name in FAQ_COUNTS if name != "index.html")):
            raw = (SITE / page).read_text(encoding="utf-8")
            raw = re.sub(r'<details class="fold">.*?</details>|<noscript>.*?</noscript>|<footer.*?</footer>', "", raw, flags=re.DOTALL)
            for match in re.finditer(r"<p\b[^>]*>(.*?)</p>", raw, re.DOTALL):
                text = normalize(re.sub(r"<[^>]+>", "", match.group(1)))
                sentences = [part for part in re.split(r"(?<=[.?!])\s+(?=[A-Z0-9])", text) if part]
                with self.subTest(page=page, paragraph=text[:60]):
                    self.assertLessEqual(len(sentences), 2)
                    self.assertLessEqual(len(text.split()), 40)

    def test_comparison_charts(self) -> None:
        raw = (SITE / "benchmarks.html").read_text(encoding="utf-8")
        self.assertEqual(raw.count("data-compare>"), 0, "the committed results measure no third-party converter")
        self.assertEqual(raw.count('class="bench-svg"'), 1, "speedup SVG chart")
        for svg_str in re.findall(r'<svg class="bench-svg".*?</svg>', raw, re.DOTALL):
            root = ET.fromstring(svg_str)
            self.assertEqual(root.tag, "svg")
            self.assertTrue(root.get("viewBox"))
        pvw = (SITE / "pandoc-vs-weavon.html").read_text(encoding="utf-8")
        latest = json.loads((SITE / "data/latest.json").read_text(encoding="utf-8"))
        bench = json.loads((SITE / f"data/benchmarks-{measured_version()}.json").read_text(encoding="utf-8"))
        max_x = max(row["pandocMs"] / row["weavonMs"] for row in bench["wallTime"]["rows"])
        self.assertEqual(pvw.count('class="bench-svg"'), 1, "speedup SVG chart on pandoc-vs-weavon.html")
        self.assertIn(f"{max_x:.1f}x", pvw)

    def test_homepage_structure_and_race_data(self) -> None:
        raw = (SITE / "index.html").read_text(encoding="utf-8")
        self.assertEqual(raw.count('class="chapter-nav"'), 0, "homepage uses one single fixed header with no duplicate chapter nav")
        for widget in ('id="hero"', 'id="v03"', 'id="bench"', 'id="try"', 'id="spec"', 'id="install"', 'id="wb-input"', 'id="wb-preview"', 'id="secDock"', 'id="palBtn"'):
            self.assertEqual(raw.count(widget), 1, widget)
        self.assertEqual(re.findall(r'<a href="#([a-z0-9]+)" data-sec=', raw), ["hero", "v03", "bench", "try", "spec", "install"])
        self.assertIn("Pandoc 3.14", raw)
        units = load_repo("spec/capabilities.json")["summary"]["units"]
        self.assertIn(f"Stored Pandoc 3.14 conformance tests passed, {units['regressions']} regressions", raw)
        self.assertNotIn("100% drop-in", raw.lower())
        race = json.loads(html.unescape(re.search(r'data-bench="([^"]*)"', raw).group(1)))
        bench = load(f"data/benchmarks-{measured_version()}.json")
        wall = bench["wallTime"]["rows"]
        self.assertEqual(len(race["cases"]), len(wall))
        self.assertEqual([tool["n"] for tool in race["tools"]], ["weavon", "pandoc"])
        self.assertEqual([tool["v"] for tool in race["tools"]], [bench["weavonVersion"], bench["pandocVersion"]])
        for case, row in zip(race["cases"], wall):
            with self.subTest(case=case["k"]):
                self.assertEqual(case["r"], [[row["weavonMs"], row["weavonPeakRssMiB"]], [row["pandocMs"], row["pandocPeakRssMiB"]]])
                self.assertEqual(case["x"], round(row["pandocMs"] / row["weavonMs"], 1))
        for page in GUIDE_PAGES:
            guide_raw = (SITE / page).read_text(encoding="utf-8")
            self.assertEqual(guide_raw.count('class="related-card"'), 3, f"{page} should have 3 related guides")

    def test_no_raw_seo_clutter_and_clean_footer(self) -> None:
        raw_keywords = ("Better Pandoc", "Faster Pandoc", "Best Pandoc alternative", "Pandoc replacement")
        guide_hrefs = {f"./{name}" for name in GUIDE_PAGES}
        for page in [*EXPECTED_PAGES, "404.html"]:
            raw, parsed = parse(page)
            self.assertEqual(raw.count("footer-more"), 0, f"{page} footer must not include SEO guide drawer")
            for href, label in parsed.footer_links:
                self.assertNotIn(href, guide_hrefs, f"{page} footer must not list SEO landing page {href}")
                for kw in raw_keywords:
                    self.assertNotEqual(label.lower(), kw.lower(), f"{page} footer: {label}")
            for _, label, _ in parsed.nav_links:
                for kw in raw_keywords:
                    self.assertNotEqual(label.lower(), kw.lower(), f"{page} nav: {label}")
        index_visible = visible_text((SITE / "index.html").read_text(encoding="utf-8")).lower()
        for kw in raw_keywords:
            self.assertNotIn(kw.lower(), index_visible, f"index.html visible text contains {kw}")

    def test_install_paths(self) -> None:
        raw = (SITE / "install.html").read_text(encoding="utf-8")
        version = load("data/latest.json")["weavonVersion"]
        commands = (
            "curl -fsSL https://weavon.org/install.sh | sh",
            "install.sh | sh -s -- --as-pandoc",
            "irm https://weavon.org/install.ps1 | iex",
            "brew install weavon/tap/weavon",
            "scoop install weavon/weavon",
            "mise use -g github:weavon/weavon",
            "cargo binstall weavon-cli",
            f"- uses: weavon/weavon@v{version}",
            "ghcr.io/weavon/weavon",
            "id: weavon-lint",
            "pip install weavon",
            "npm install weavon",
            f"code --install-extension weavon-{version}.vsix",
            "/plugins/weavon.nvim",
        )
        for command in commands:
            self.assertIn(escape_html(command), raw, command)
        self.assertEqual(raw.count('class="install-group"'), 3)
        chapters = re.search(r'<nav class="chapter-nav" aria-label="On this page">.*?</nav>', raw, re.DOTALL).group(0)
        self.assertEqual(re.findall(r'href="#([a-z-]+)"', chapters), ["steps", "packages", "ci", "bindings"])

    def test_visible_copy_punctuation(self) -> None:
        """The visible copy uses plain punctuation. Code, commands, URLs, and numbers keep their own syntax."""
        for page in [*EXPECTED_PAGES, "404.html"]:
            text = visible_text((SITE / page).read_text(encoding="utf-8"))
            with self.subTest(page=page):
                problems = punctuation_problems(text)
                self.assertEqual(problems, [], page)
        for name in ("llms.txt", "llms-full.txt"):
            with self.subTest(file=name):
                self.assertEqual(punctuation_problems(llms_prose((SITE / name).read_text(encoding="utf-8"))), [], name)

    # Install and build products --------------------------------------------

    def test_hosted_installers(self) -> None:
        spec = importlib.util.spec_from_file_location("build_site", ROOT / "tools/site/build_site.py")
        module = importlib.util.module_from_spec(spec)
        sys.modules.setdefault("build_site", module)
        spec.loader.exec_module(module)
        for name in INSTALLERS:
            with self.subTest(installer=name):
                source = ROOT / name
                if not source.is_file():
                    self.skipTest(f"{name} is not in the repository yet")
                self.assertTrue((SITE / name).is_file(), f"site/{name} is missing. Run tools/site/build_site.py")
                self.assertEqual((SITE / name).read_bytes(), module.hosted_installer(name))
                text = (SITE / name).read_text(encoding="utf-8")
                self.assertIn("https://weavon.org", text)
                self.assertNotIn("weavon.github.io", text)
        for name in ("index.html", "install.html"):
            raw = (SITE / name).read_text(encoding="utf-8")
            for command in ("curl -fsSL https://weavon.org/install.sh | sh", "irm https://weavon.org/install.ps1 | iex", "--as-pandoc", "cargo binstall weavon-cli"):
                self.assertIn(command, raw, name)
            self.assertIn('data-os="windows"', raw, name)
            self.assertIn('data-os="unix"', raw, name)
        howto = {item["@type"]: item for item in graph("install.html")}["HowTo"]
        self.assertEqual(howto["totalTime"], "PT1M")
        self.assertIn("curl -fsSL https://weavon.org/install.sh | sh", howto["step"][0]["text"])

    def test_wasm_wrapper_is_an_exact_copy(self) -> None:
        self.assertEqual((SITE / "wasm/weavon.mjs").read_bytes(), (ROOT / "crates/weavon-wasm/js/weavon.mjs").read_bytes())
        for js_name in ("playground.js", "workbench.js"):
            source = (SITE / js_name).read_text(encoding="utf-8")
            self.assertIn('from "./wasm/weavon.mjs"', source, js_name)
            self.assertIn('fetch("./wasm/weavon_wasm.wasm")', source, js_name)
        wasm = SITE / "wasm/weavon_wasm.wasm"
        if wasm.exists():
            self.assertEqual(wasm.read_bytes()[:4], b"\0asm")

    def test_primary_widgets_and_release_data_match_current_version(self) -> None:
        latest = load("data/latest.json")
        version = latest["weavonVersion"]
        measured = measured_version()
        pandoc = latest["pandocVersion"]
        bench = load(f"data/benchmarks-{measured}.json")
        self.assertEqual(len(bench["releaseBinaries"]), 7)
        release, _ = published_release.load_release(published_release.load_records(ROOT))
        self.assertEqual({row["version"] for row in bench["releaseBinaries"]}, {release.version})
        index_raw = (SITE / "index.html").read_text(encoding="utf-8")
        bench_raw = (SITE / "benchmarks.html").read_text(encoding="utf-8")
        self.assertIn(f"Weavon {measured} · Pandoc {pandoc}", index_raw)
        self.assertIn(f"Weavon {measured} · Pandoc {pandoc}", bench_raw)
        index_bench = json.loads(html.unescape(re.search(r'data-bench="([^"]+)"', index_raw).group(1)))
        race_bench = json.loads(html.unescape(re.search(r'data-race="([^"]+)"', bench_raw).group(1)))
        for payload in (index_bench, race_bench):
            self.assertEqual(payload["tools"][0]["v"], measured)
            self.assertEqual(payload["tools"][-1]["v"], pandoc)
        og_svg = (SITE / "assets/og-card.svg").read_text(encoding="utf-8")
        self.assertIn(f"Weavon {version}", og_svg)
        self.assertIn(f'{bench["releaseBinaries"][0]["binaryBytes"] / 1e6:.2f} MB', og_svg)
        max_x = max(row["pandocMs"] / row["weavonMs"] for row in bench["wallTime"]["rows"])
        self.assertIn(f"{max_x:.0f}x faster", og_svg)

    def test_benchmark_labels_keep_the_measured_version(self) -> None:
        build_site = importlib.import_module("build_site")
        source, measured, published = "8.2.0", "8.1.0", "8.0.0"
        site_data = build_site.D
        with mock.patch.multiple(site_data, WEAVON_VERSION=source, MEASURED_VERSION=measured,
                                 RELEASE_BINARY_VERSION=published):
            bench = build_site.benchmarks_json()
            race = build_site.site_home.bench_data(bench)
            page = build_site.benchmarks_body(bench)
            facts = build_site.facts_json(build_site.D._REPO)
        self.assertEqual(bench["weavonVersion"], measured)
        self.assertEqual({row["version"] for row in bench["releaseBinaries"]}, {published})
        self.assertEqual(race["tools"][0]["v"], measured)
        self.assertTrue(facts["data"]["benchmarks"].endswith(f"/benchmarks-{measured}.json"))
        self.assertIn(f"Weavon {measured}", page)
        self.assertIn(f"v{published} release binary", page)
        changes = re.search(r'<section id="v02-vs-v03".*?</section>', page, re.S)[0]
        self.assertIn(f"Weavon {source}", changes)
        self.assertNotIn(source, page.replace(changes, ""))

    def test_generator_output_is_in_sync(self) -> None:
        spec = importlib.util.spec_from_file_location("build_site", ROOT / "tools/site/build_site.py")
        module = importlib.util.module_from_spec(spec)
        sys.modules.setdefault("build_site", module)
        spec.loader.exec_module(module)
        stale = []
        targets = [(SITE / relative, content) for relative, content in module.outputs().items()]
        targets += [(ROOT / "assets" / relative, content) for relative, content in module.repo_outputs().items()]
        for path, content in targets:
            data = content.encode("utf-8") if isinstance(content, str) else content
            if not path.is_file() or path.read_bytes() != data:
                stale.append(str(path.relative_to(ROOT)))
        self.assertEqual(stale, [], "run python3 tools/site/build_site.py")


if __name__ == "__main__":
    unittest.main()
