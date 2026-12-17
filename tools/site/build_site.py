#!/usr/bin/env python3
"""Build the static Weavon website in `site/` from one source.

Usage:
    python3 tools/site/build_site.py                  write the generated files
    python3 tools/site/build_site.py --check          exit 1 when a generated file or repo fact is stale
    python3 tools/site/build_site.py --check-facts    check repository facts only
    python3 tools/site/build_site.py --list-facts     list every place that states each fact
    python3 tools/site/build_site.py --png            render site/assets/og-card.png again

The script writes each HTML page, CNAME, data files, crawler files, and SVG
assets of the site. `styles.css` and the `*.js` files are hand-written. The
shared head, header, footer, and JSON-LD of each page come from one place,
so visible FAQ text and JSON-LD cannot drift apart.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from html import escape
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import brand  # noqa: E402
import check_facts  # noqa: E402
import icons  # noqa: E402
import site_copy  # noqa: E402
import site_data as D  # noqa: E402
import site_home  # noqa: E402
import site_proof  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
SITE = ROOT / "site"
ASSETS = ROOT / "assets"
SITE_URL = D.SITE_URL
ORIGIN = D.ORIGIN
REPO = D.REPO_URL
RELEASES = f"{REPO}/releases"
INTEGRATIONS = f"{REPO}/blob/main/docs/INTEGRATIONS.md"
OG_IMAGE = f"{ORIGIN}assets/og-card.png"
_SPEEDS = [pandoc / weavon for _, weavon, pandoc, _, _ in D.WALL_ROWS]
OG_ALT = (
    f"Weavon v{D.WEAVON_VERSION} social card with the weavon wordmark, Drop-in Pandoc {D.PANDOC_VERSION} "
    f"in {D.BINARY_BYTES['weavon'] / 1e6:.2f} MB of Rust as of v{D.RELEASE_BINARY_VERSION}, five folded format sheets, "
    f"{D.HEADLINE_SUMMARY['speedRangeText']} faster in v{D.MEASURED_VERSION}, "
    f"{100 * D.CONFORMANCE['passing'] / D.CONFORMANCE['total']:.2f}% of stored tests pass, and weavon.org."
)
LICENSES = ["https://spdx.org/licenses/MIT.html", "https://spdx.org/licenses/Apache-2.0.html"]
INDEXNOW_KEY = "a8d3f6c2e9417b50d4f8c1e3a6b9072d"
GSC_FILE = "google2f74e80c9b2d96cd.html"
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"

NAV = [
    ("./", "Overview", "index.html"),
    ("./playground.html", "Playground", "playground.html"),
    ("./benchmarks.html", "Benchmarks", "benchmarks.html"),
    ("./dashboard.html", "Compatibility", "dashboard.html"),
    ("./proof.html", "Proof", "proof.html"),
    ("./install.html", "Install", "install.html"),
]

# The installers at the repository root. The site serves a normalized copy of
# each pointing at https://weavon.org so `curl -fsSL https://weavon.org/install.sh | sh` works.
INSTALLERS = ["install.sh", "install.ps1"]

FOOTER_PRODUCT = [(href, label) for href, label, _ in NAV]

FOOTER_PROJECT = [
    (REPO, "GitHub"),
    (RELEASES, "Releases"),
    (D.IDEAS_URL, "Ideas"),
    (D.ISSUES_URL, "Issues"),
    (INTEGRATIONS, "Integrations"),
]

FOOTER_PRIMARY = FOOTER_PRODUCT + FOOTER_PROJECT

# Guide pages stay indexed in sitemap.xml, llms.txt, and the Command K quick
# jump palette, while the site footer stays minimal with core links only.
PALETTE_GUIDES = [
    ("./pandoc-rust.html", "Pandoc in Rust"),
    ("./weavon-vs-carta.html", "Weavon vs Carta"),
    ("./weavon-vs-ferrodoc.html", "Weavon vs ferrodoc"),
    ("./docx-to-markdown.html", "DOCX to Markdown"),
    ("./pdf-to-markdown-rust.html", "PDF to Markdown"),
    ("./markitdown-alternative.html", "MarkItDown alternative"),
    ("./weavon-mcp.html", "Weavon MCP"),
    ("./weavon-lsp.html", "Weavon LSP"),
    ("./pandoc-replacement.html", "Migration guide"),
    ("./faster-pandoc.html", "Performance deep dive"),
    ("./better-pandoc.html", "Native workflows"),
    ("./pandoc-vs-weavon.html", "Compare tools"),
    ("./best-pandoc-alternative.html", "Alternatives"),
    ("./markdown-to-pdf-without-latex.html", "PDF without LaTeX"),
    ("./embedded-pdf.html", "Embedded PDF"),
    ("./llm-rag-pipeline.html", "LLM and RAG"),
    ("./pandoc-lua-filters-rust.html", "Lua filters"),
    ("./docx-diff-tracked-changes.html", "Word DOCX diff"),
    ("./pandoc-server-rust.html", "HTTP server"),
    ("./pandoc-wasm-browser.html", "Browser WebAssembly"),
    ("./pandoc-python-node-bindings.html", "Python and Node"),
]

FOOTER = FOOTER_PRIMARY

# --------------------------------------------------------------------------
# Numbers derived from the receipts


def load_json(relative: str) -> dict:
    return json.loads((ROOT / relative).read_text(encoding="utf-8"))


def lua_names() -> dict[str, int]:
    """Strictly parses and counts the rows of `crates/weavon-lua/MODULES.md`."""
    return D.parse_lua_modules(ROOT / "crates/weavon-lua/MODULES.md")


_ACTIVE_REPO: dict | None = None


def repo_facts() -> dict:
    """Loads and validates all repository-sourced facts from `ROOT`."""
    if _ACTIVE_REPO is not None:
        return _ACTIVE_REPO
    return D.load_repo_facts(ROOT)


def fmt_int(value: int) -> str:
    return f"{value:,}"


def fmt_ms(value: float) -> str:
    return f"{value:,.2f} ms" if value < 100 else f"{value:,.1f} ms"


def speedups() -> list[float]:
    return list(_SPEEDS)


def speed_span() -> str:
    s = D.HEADLINE_SUMMARY
    return f"{D.ratio_num(s['speedMin'])} to {D.ratio_num(s['speedMax'])} times"


def facts_tokens(repo: dict | None = None) -> dict[str, str]:
    repo = repo or repo_facts()
    weavon_rss = [row[3] for row in D.WALL_ROWS]
    pandoc_rss = [row[4] for row in D.WALL_ROWS]
    rss_ratios = [row[4] / row[3] for row in D.WALL_ROWS]
    vals = speedups()
    conf = repo["conformance"]
    srv = repo["server"]
    lua = repo["lua"]
    corpus = repo["corpus"]
    suite = repo["pandocTestSuite"]
    in_fmt = repo["inputFormats"]
    out_fmt = repo["outputFormats"]
    ext = repo["extensions"]
    opt = repo["options"]
    rel_bins = [row[3] / 1e6 for row in D.RELEASE_BINARY_SIZES]
    rel_archs = [row[5] / 1e6 for row in D.RELEASE_BINARY_SIZES]
    return {
        "speed_span": speed_span(),
        "speed_min": D.ratio_num(D.HEADLINE_SUMMARY["speedMin"]),
        "speed_max": D.ratio_num(D.HEADLINE_SUMMARY["speedMax"]),
        "rss_min": D.ratio_num(D.HEADLINE_SUMMARY["rssMin"]),
        "rss_max": D.ratio_num(D.HEADLINE_SUMMARY["rssMax"]),
        "rss_weavon": f"{min(weavon_rss):.1f} MiB to {max(weavon_rss):.1f} MiB",
        "rss_pandoc": f"{min(pandoc_rss):.1f} MiB to {max(pandoc_rss):.1f} MiB",
        "units_pass": fmt_int(conf["passing"]),
        "units_total": fmt_int(conf["total"]),
        "units_pct": f"{100 * conf['passing'] / conf['total']:.2f}%",
        "deliberate_units": str(conf["deliberate"]),
        "in_pass": str(in_fmt["passing"]),
        "in_total": str(in_fmt["total"]),
        "native_in": str(in_fmt["nativeTotal"]),
        "out_pass": str(out_fmt["passing"]),
        "out_total": str(out_fmt["total"]),
        "native_out": str(out_fmt["nativeTotal"]),
        "opt_pass": str(opt["passing"]),
        "opt_total": str(opt["total"]),
        "ext_pass": str(ext["passing"]),
        "ext_total": str(ext["total"]),
        "server_equal": fmt_int(srv["matrixEqual"]),
        "server_total": fmt_int(srv["matrixTotal"]),
        "server_pct": f"{100 * srv['matrixEqual'] / srv['matrixTotal']:.2f}%",
        "server_deliberate": str(srv["deliberate"]),
        "server_groups": str(srv["parityGroups"]),
        "server_groups_pass": str(srv["parityGroupsPass"]),
        "server_contracts": str(srv["contractCases"]),
        "server_contracts_pass": str(srv["contractCasesPass"]),
        "server_recorded_for": srv["recordedFor"],
        "server_oracle": srv["oracle"],
        "lua_equal": fmt_int(lua["equal"]),
        "lua_total": fmt_int(lua["total"]),
        "lua_pct": f"{100 * lua['equal'] / lua['total']:.0f}%",
        "weavon_version": repo["weavonVersion"],
        "msrv": repo["msrv"],
        "formats_total": str(in_fmt["total"] + out_fmt["total"]),
        "weavon_mb": f"{D.BINARY_BYTES['weavon'] / 1e6:.2f} MB",
        "weavon_mib": f"{D.BINARY_BYTES['weavon'] / 2**20:.2f} MiB",
        "pandoc_mb": f"{D.BINARY_BYTES['pandoc'] / 1e6:.2f} MB",
        "pandoc_mib": f"{D.BINARY_BYTES['pandoc'] / 2**20:.2f} MiB",
        "size_ratio": f"{D.BINARY_BYTES['pandoc'] / D.BINARY_BYTES['weavon']:.1f}",
        "pandoc_version": repo["pandocVersion"],
        "cold_weavon": f"{D.COLD_START['weavonMs']:.2f} ms",
        "cold_pandoc": f"{D.COLD_START['pandocMs']:.2f} ms",
        "crates": str(repo["crates"]),
        "crates_forbid": str(repo["cratesForbidUnsafe"]),
        "crates_published": str(repo["cratesPublished"]),
        "byte_identical": fmt_int(conf["byteIdentical"]),
        "corpus_pct": f"{100 * corpus['passing'] / corpus['total']:.0f}%",
        "corpus_pass": fmt_int(corpus["passing"]),
        "corpus_total": fmt_int(corpus["total"]),
        "corpus_docs": str(corpus["documents"]),
        "corpus_formats": str(corpus["formats"]),
        "suite_pass": fmt_int(suite["passing"]),
        "suite_total": fmt_int(suite["total"]),
        "suite_fail": str(suite["failing"]),
        "suite_regressions": str(suite["regressions"]),
        "suite_units": fmt_int(suite["units"]),
        "suite_not_applicable": fmt_int(suite["notApplicable"]),
        "highlight_langs": str(repo["highlightLanguages"]),
        "highlight_kde": str(repo["highlightKdeDefs"]),
        "highlight_rust": str(repo["highlightRustDefs"]),
        "highlight_replay": fmt_int(repo["highlightReplayCases"]),
        "translated_tags": str(repo["translatedLanguageTags"]),
        "release_bin_range": f"{min(rel_bins):.2f} MB to {max(rel_bins):.2f} MB",
        "measured_release": f"v{D.MEASURED_VERSION}",
        "binary_release": f"v{D.RELEASE_BINARY_VERSION}",
        "release_archive_range": f"{min(rel_archs):.2f} MB to {max(rel_archs):.2f} MB",
    }


def fill(text: str) -> str:
    tokens = facts_tokens()
    blocks = {
        "<!--bars-->": lambda: bars_html(D.WALL_ROWS),
        "<!--svg-speedup-->": workload_speedup_svg,
        "<!--rings-->": parity_rings,
        "<!--dropin-->": dropin_html,
        "<!--install-more-->": install_more,
    }
    for marker, make in blocks.items():
        if marker in text:
            text = text.replace(marker, make())

    def replace(match: re.Match[str]) -> str:
        return tokens[match.group(1)]

    text = re.sub(r"\[\[([a-z_]+)\]\]", replace, text)
    text = re.sub(r"<!--panda-([a-z0-9]+)-->", "", text)
    return re.sub(r"<!--icon-([a-z-]+)-->", lambda m: icons.icon(m.group(1)), text)


# --------------------------------------------------------------------------
# Components


INSTALL_CHAPTERS = [("steps", "Command line"), ("packages", "Package managers"), ("ci", "CI and editors"), ("bindings", "Bindings")]


# --------------------------------------------------------------------------
# Subpage comparison charts (single accent vermilion + single rival warm gray)


def workload_speedup_svg(compact: bool = False) -> str:
    """Inline SVG linear horizontal speedup bar chart across the 11 workloads of the current release."""
    rows = [(name, pandoc / weavon, weavon, pandoc) for name, weavon, pandoc, _, _ in D.WALL_ROWS]
    max_x = 110.0
    width = 520 if compact else 760
    x0, x1 = (232.0, 476.0) if compact else (236.0, 686.0)
    row_h, top_pad = 34.0, 26.0
    height = int(top_pad + len(rows) * row_h + 44)
    y1 = top_pad + len(rows) * row_h

    grid = []
    for tick in (0, 20, 40, 60, 80, 100):
        px = x0 + (tick / max_x) * (x1 - x0)
        grid.append(
            f'<line x1="{px:.1f}" y1="{top_pad - 6:.0f}" x2="{px:.1f}" y2="{y1:.0f}" class="svg-grid"/>'
            f'<text x="{px:.1f}" y="{y1 + 20:.0f}" text-anchor="middle" font-size="12" class="svg-tick">{tick}x</text>'
        )

    bars = []
    for idx, (name, factor, w_ms, p_ms) in enumerate(rows):
        cy = top_pad + idx * row_h + row_h / 2
        bw = (factor / max_x) * (x1 - x0)
        bars.append(
            f'<g class="svg-bar-row" style="--i:{idx}" tabindex="0">'
            f"<title>{escape(name)}. Weavon {w_ms:,.2f} ms, Pandoc {p_ms:,.2f} ms, {factor:.1f} times faster.</title>"
            f'<text x="{x0 - 12:.0f}" y="{cy + 4:.1f}" text-anchor="end" font-size="12.5" class="svg-bar-name">{escape(name)}</text>'
            f'<rect x="{x0:.0f}" y="{cy - 9:.1f}" width="{x1 - x0:.0f}" height="18" rx="1" class="svg-bar-track"/>'
            f'<rect x="{x0:.0f}" y="{cy - 9:.1f}" width="{bw:.1f}" height="18" rx="1" class="svg-bar-fill"/>'
            f'<text x="{x0 + bw + 8:.1f}" y="{cy + 4:.1f}" font-size="12.5" class="svg-bar-val">{factor:.1f}x</text>'
            "</g>"
        )

    return (
        '<figure class="svg-card">'
        '<div class="svg-scroll">'
        f'<svg class="bench-svg" viewBox="0 0 {width} {height}" role="img" aria-labelledby="svg-spd-title svg-spd-desc">'
        f'<title id="svg-spd-title">Weavon {D.MEASURED_VERSION} speedup over Pandoc {D.PANDOC_VERSION} across {len(D.WALL_ROWS)} workloads</title>'
        f'<desc id="svg-spd-desc">Linear horizontal bar chart showing Weavon {D.MEASURED_VERSION} median wall-time speedup over Pandoc {D.PANDOC_VERSION} from {min(speedups()):.1f}x to {max(speedups()):.1f}x on Apple Silicon ARM64.</desc>'
        f'{"".join(grid)}'
        f'<line x1="{x0:.0f}" y1="{top_pad - 6:.0f}" x2="{x0:.0f}" y2="{y1:.0f}" class="svg-axis"/>'
        f'{"".join(bars)}'
        f'<text x="{(x0 + x1) / 2:.0f}" y="{height - 6}" text-anchor="middle" font-size="12.5" class="svg-axis-title">Median wall-time speedup over Pandoc {D.PANDOC_VERSION} (higher is faster)</text>'
        "</svg></div>"
        "</figure>"
    )


RINGS = [
    ("Conformance units", D.CONFORMANCE["passing"], D.CONFORMANCE["total"]),
    ("Lua 5.4 API names", D.LUA["equal"], D.LUA["total"]),
    ("Server units", D.SERVER["matrixEqual"], D.SERVER["matrixTotal"]),
    ("Real documents", None, None),
]


def parity_rings() -> str:
    """Returns the four parity rings, drawn at full value immediately."""
    corpus = load_json("spec/corpus.json")["totals"]
    items = []
    for index, (label, equal, total) in enumerate(RINGS):
        if equal is None:
            equal, total = corpus["pass"], corpus["units"]
        share = equal / total
        pct = "100%" if equal == total else f"{100 * share:.2f}%"
        items.append(
            f'<li class="ring" style="--p:{share:.4f};--i:{index}"><svg viewBox="0 0 120 120" aria-hidden="true" focusable="false">'
            '<circle class="ring-track" cx="60" cy="60" r="52" pathLength="100"/>'
            '<circle class="ring-value" cx="60" cy="60" r="52" pathLength="100"/></svg>'
            f'<span class="ring-pct">{pct}</span><span class="ring-label">{label}</span>'
            f'<span class="ring-count">{fmt_int(equal)} of {fmt_int(total)} equal</span></li>'
        )
    return f'<ul class="rings">{"".join(items)}</ul>'


def _format_term_line(kind: str, text: str) -> str:
    if kind == "out":
        return f'<span class="t-out">{escape(text, quote=False)}</span>'
    if kind == "comment":
        return f'<span class="t-comment">{escape(text, quote=False)}</span>'
    if kind == "cursor":
        return f'<span class="t-prompt" aria-hidden="true">$ </span>{escape(text, quote=False)}<span class="t-cursor" aria-hidden="true"></span>'
    parts = text.split(" ")
    colored = []
    for idx, token in enumerate(parts):
        esc = escape(token, quote=False)
        if idx == 0:
            colored.append(f'<span class="t-cmd">{esc}</span>')
        elif token.startswith("-"):
            colored.append(f'<span class="t-flag">{esc}</span>')
        else:
            colored.append(esc)
    return '<span class="t-prompt" aria-hidden="true">$ </span>' + " ".join(colored)


def dropin_html() -> str:
    """The interactive drop-in showcase on the migration guide."""
    proof = [
        ("filter", "Lua 5.4 and WASM filters", f"All {D.LUA['total']} Pandoc Lua APIs plus sandboxed `.wasm` filters."),
        ("book", "Citations", "`--citeproc` with CSL 1.0.2 styles."),
        ("server", "HTTP, MCP, and LSP", "Drops in for `pandoc-server` and adds `weavon mcp` and `weavon lsp`."),
        ("equal-ok", "Same output", f"{fmt_int(D.CONFORMANCE['passing'])} of {fmt_int(D.CONFORMANCE['total'])} conformance units equal."),
    ]
    items = "".join(
        f'<li style="--i:{index}">{icons.icon(glyph)}<div><h3>{title}</h3><p>{inline(text)}</p></div></li>'
        for index, (glyph, title, text) in enumerate(proof)
    )
    sessions = [
        (
            "pandoc",
            "Drop-in Pandoc",
            "terminal",
            [
                ("cmd", "pandoc --version"),
                ("out", f"pandoc {D.PANDOC_VERSION}"),
                ("comment", f"Weavon {D.WEAVON_VERSION} (compatible with Pandoc {D.PANDOC_VERSION})"),
                ("cmd", "pandoc paper.md --citeproc -o paper.html"),
                ("out", f"Wrote paper.html (byte-equal to Pandoc {D.PANDOC_VERSION})"),
                ("cursor", "pandoc notes.md --lua-filter count.lua -o notes.docx"),
            ],
        ),
        (
            "pdf",
            "Embedded PDF",
            "pdf",
            [
                ("cmd", "weavon report.md --pdf-engine=embedded --pdf-preset=report -o report.pdf"),
                ("out", "Wrote report.pdf (PDF 1.7, PDF/A-2u, PDF/UA-1, Croscore fonts)"),
                ("comment", "# Reproducible bytes in CI and Docker with no TeX Live"),
                ("cmd", "SOURCE_DATE_EPOCH=1700000000 weavon report.md --pdf-engine=embedded -o report.pdf"),
                ("cursor", "weavon setup --fonts cjk,arabic"),
            ],
        ),
        (
            "diff",
            "Semantic Diff",
            "diff",
            [
                ("cmd", 'weavon diff contract-v1.docx contract-v2.docx --author "Legal" -o redline.docx'),
                ("out", "Compared 48 blocks, wrote native <w:ins> and <w:del> tracked changes"),
                ("comment", "# Or configure Git diffs for Office and PDF files"),
                ("cmd", "weavon git-setup"),
                ("cursor", "weavon diff old.md new.md -o redline.pdf"),
            ],
        ),
        (
            "server",
            "Server and MCP",
            "server",
            [
                ("cmd", "weavon server --port 3030"),
                ("out", "Listening on 127.0.0.1:3030 (pandoc-server + /v1/* + sandboxed Lua)"),
                ("cmd", 'curl --data-binary @paper.md "http://localhost:3030/v1/convert?to=pdf" -o paper.pdf'),
                ("out", "HTTP 200 application/pdf"),
                ("cursor", "weavon mcp --root ./docs"),
            ],
        ),
    ]
    tabs, panels = [], []
    for index, (key, label, glyph, lines) in enumerate(sessions):
        selected = "true" if index == 0 else "false"
        tabs.append(
            f'<button type="button" role="tab" id="term-tab-{key}" aria-controls="term-panel-{key}" aria-selected="{selected}">'
            f'{icons.icon(glyph)}<span>{escape(label)}</span></button>'
        )
        code = "\n".join(_format_term_line(kind, text) for kind, text in lines)
        hide_attr = " data-init-hidden" if index > 0 else ""
        panels.append(
            f'<div role="tabpanel" class="terminal-panel" id="term-panel-{key}" aria-labelledby="term-tab-{key}"{hide_attr}>'
            f'<p class="panel-label">{escape(label)}</p>'
            f'<pre aria-label="Terminal example for {escape(label)}"><code>{code}</code></pre></div>'
        )
    return (
        '<div class="dropin">'
        f'<ul class="proof">{items}</ul>'
        '<div class="terminal terminal-switcher">'
        '<div class="terminal-head">'
        f'<div class="tab-list terminal-tabs" role="tablist" aria-label="Workflow">{"".join(tabs)}</div>'
        "</div>"
        f'{"".join(panels)}'
        "</div></div>"
    )


def install_more() -> str:
    sections = []
    for key, label, cards in site_copy.INSTALL_MORE:
        body = "".join(
            f'<article class="install-card" id="{card_id}">'
            f'<h3>{icons.icon(card_glyph)}<span>{escape(title)}</span></h3><p>{inline(text)}</p>{code_block(code)}</article>'
            for card_id, card_glyph, title, text, code in cards
        )
        sections.append(
            f'<section id="{key}" aria-labelledby="{key}-title"><h2 id="{key}-title">{escape(label)}</h2>'
            f'<div class="install-group">{body}</div></section>'
        )
    return "\n".join(sections)


# --------------------------------------------------------------------------
# Data files


STATUS = {
    "passing": ("pass", "Pass"),
    "partial": ("partial", "Partial"),
    "failing": ("fail", "Fail"),
    "not_applicable": ("na", "Not applicable"),
    "not_started": ("fail", "Not started"),
}


def entries(section: dict) -> list[dict]:
    rows = []
    for name in sorted(section):
        entry = section[name]
        checks = [
            {"kind": kind, "passing": value["passing"], "total": value["total"]}
            for kind, value in sorted(entry.items())
            if isinstance(value, dict) and {"passing", "total"} <= value.keys()
        ]
        row = {"name": name, "status": entry["status"], "checks": checks}
        if "reason" in entry:
            row["reason"] = entry["reason"]
        rows.append(row)
    return rows


def count(rows: list[dict]) -> dict:
    result = {"passing": 0, "partial": 0, "failing": 0, "notApplicable": 0, "total": len(rows)}
    keys = {"passing": "passing", "partial": "partial", "failing": "failing", "not_started": "failing", "not_applicable": "notApplicable"}
    for row in rows:
        result[keys[row["status"]]] += 1
    return result


def capabilities_summary() -> dict:
    caps = load_json("spec/capabilities.json")
    return {
        "inputFormats": count(entries(caps["input_formats"])),
        "outputFormats": count(entries(caps["output_formats"])),
        "extensions": count(entries(caps["extensions"])),
        "options": count(entries(caps["options"])),
    }


def latest_json(repo: dict | None = None) -> dict:
    repo = repo or repo_facts()
    caps = load_json("spec/capabilities.json")
    corpus = load_json("spec/corpus.json")
    suite = repo["pandocTestSuite"]
    lua = repo["lua"]
    server = repo["server"]
    conf = repo["conformance"]
    sections = {
        "inputFormats": entries(caps["input_formats"]),
        "outputFormats": entries(caps["output_formats"]),
        "extensions": entries(caps["extensions"]),
        "options": entries(caps["options"]),
    }
    return {
        "$schema": "./dashboard.schema.json",
        "schema": 1,
        "weavonVersion": repo["weavonVersion"],
        "pandocVersion": repo["pandocVersion"],
        "siteCommit": D.SITE_COMMIT,
        "measuredRelease": f"v{repo['weavonVersion']}",
        "measuredDate": repo["releaseDate"],
        "generatedDate": D.SITE_DATE,
        "sources": [
            "spec/capabilities.json",
            "spec/baseline.json",
            "spec/corpus.json",
            "spec/pandoc-testsuite.json",
            "docs/SERVER.md",
            "crates/weavon-lua/MODULES.md",
            "spec/inventory/highlight-languages.json",
        ],
        "summary": {
            "conformance": conf,
            **{key: count(rows) for key, rows in sections.items()},
            "pandocTestSuite": {
                "passing": suite["passing"],
                "failing": suite["failing"],
                "total": suite["total"],
                "oracle": suite["oracle"],
                "regressions": suite["regressions"],
                "note": (
                    f"Of the {suite['failing']} failures, {suite['regressions']} are regressions against the test suite baseline. "
                    f"The Pandoc test tree has {fmt_int(suite['units'])} tests. {fmt_int(suite['notApplicable'])} of them are Haskell unit tests "
                    "inside Pandoc, which are not applicable to a black-box run, so these numbers do not count them."
                ),
            },
            "corpus": {
                "passing": repo["corpus"]["passing"],
                "total": repo["corpus"]["total"],
                "documents": repo["corpus"]["documents"],
                "formats": sorted(corpus["by_target"]),
            },
            "server": server,
            "lua": lua,
            "highlightLanguages": repo["highlightLanguages"],
        },
        **sections,
    }


def pdf_engine_rows(rows: list[tuple]) -> list[dict]:
    return [
        {
            "workloadKey": wl_key,
            "workload": wl_label,
            "engineKey": eng_key,
            "engine": version,
            "medianMs": med,
            "peakMemoryMiB": rss,
            "pdfBytes": pdf_bytes,
            "pdfPages": pdf_pages,
        }
        for wl_key, wl_label, eng_key, version, med, rss, pdf_bytes, pdf_pages in rows
    ]


def platform_summaries() -> list[dict]:
    """One summary row for each committed result file, with its method."""
    return [
        {
            "platform": b["method"]["platform"],
            "source": D.BENCH_RESULT_FILES[key],
            "method": b["method"],
            **{k: round(v, 2) for k, v in D.bench_summary(b).items() if not k.endswith("Text")},
            "text": {k: v for k, v in D.bench_summary(b).items() if k.endswith("Text")},
            "outputsEqual": b["outputsEqual"],
            "workloads": len(b["speedups"]),
            "coldStart": b["coldStart"],
            "weavonBinaryBytes": b["weavonBinaryBytes"],
            "pandocBinaryBytes": b["pandocBinaryBytes"],
        }
        for key, b in D.BENCH.items()
    ]


def benchmarks_json() -> dict:
    return {
        "schema": 1,
        "weavonVersion": D.MEASURED_VERSION,
        "pandocVersion": D.HEADLINE_BENCH["versions"]["pandoc"],
        "siteCommit": D.SITE_COMMIT,
        "measuredDate": D.WALL_METHOD["date"],
        "source": D.RESULT_FILES["bench"],
        "platforms": platform_summaries(),
        "coldStart": D.COLD_START,
        "wallTime": {
            "method": D.WALL_METHOD,
            "unit": "ms",
            "rows": [
                {"name": name, "weavonMs": weavon, "pandocMs": pandoc, "weavonPeakRssMiB": w_rss, "pandocPeakRssMiB": p_rss, "speedup": round(speedup, 1)}
                for (name, weavon, pandoc, w_rss, p_rss), speedup in zip(D.WALL_ROWS, D.HEADLINE_BENCH["speedups"])
            ],
        },
        "binarySize": [{"key": key, "name": name, "bytes": size, "mib": round(size / 2**20, 2)} for key, name, size in D.BINARY_SIZES],
        "releaseBinaries": [
            {
                "version": D.RELEASE_BINARY_VERSION,
                "platform": plat,
                "target": target,
                "binary": binary,
                "binaryBytes": b_bytes,
                "binaryMb": round(b_bytes / 1e6, 2),
                "binaryMiB": round(b_bytes / 2**20, 2),
                "archiveExt": ext,
                "archiveBytes": a_bytes,
                "archiveMb": round(a_bytes / 1e6, 2),
                "archiveMiB": round(a_bytes / 2**20, 2),
            }
            for plat, target, binary, b_bytes, ext, a_bytes in D.RELEASE_BINARY_SIZES
        ],
        "wasm": [{"name": name, "rawBytes": raw, "gzipBytes": gz} for name, raw, gz in D.WASM_BUNDLES],
        "pdfEngines": {
            "method": {k: D.WALL_METHOD[k] for k in ("date", "machine", "pdfRuns", "pdfWarmup", "metric")},
            "footprint": [
                {"key": key, "version": version, "binaryBytes": b_bytes, "externalEngines": engines, "sharedLibs": libs}
                for key, (version, b_bytes, engines, libs) in D.PDF_ENGINES_TOOLS.items()
            ],
            "rows": pdf_engine_rows(D.PDF_ENGINES_ROWS),
        },
        "release": {
            "method": D.RELEASE_METHOD,
            "summary": [{"name": a, "weavon": b, "pandoc": c, "ratio": d} for a, b, c, d in D.RELEASE_SUMMARY],
            "conversions": [
                {
                    "name": name,
                    "inputBytes": size,
                    "weavonMedianCpuMs": weavon,
                    "pandocMedianCpuMs": pandoc,
                    "ratio": ratio,
                    "weavonPeakMiB": w_peak,
                    "pandocPeakMiB": p_peak,
                    "equalOutput": equal,
                }
                for name, size, weavon, pandoc, ratio, w_peak, p_peak, equal in D.RELEASE_ROWS
            ],
            "notes": D.RELEASE_NOTES,
            "corpus": [
                {"mode": mode, "jobs": jobs, "program": program, "cpuSeconds": cpu, "wallSeconds": wall, "documentsPerSecond": rate, "maxPeakMiB": peak, "equalOutputs": equal}
                for mode, jobs, program, cpu, wall, rate, peak, equal in D.CORPUS_ROWS
            ],
            "corpusNote": D.CORPUS_NOTE,
        },
    }


def facts_json(repo: dict | None = None) -> dict:
    repo = repo or repo_facts()
    t = facts_tokens(repo)
    ver = repo["weavonVersion"]
    pandoc_ver = repo["pandocVersion"]
    srv = repo["server"]
    suite = repo["pandocTestSuite"]
    return {
        "name": "Weavon",
        "description": f"An independent document converter in Rust compatible with Pandoc {pandoc_ver}.",
        "url": ORIGIN,
        "repository": REPO,
        "version": ver,
        "release": f"{RELEASES}/tag/v{ver}",
        "compatibleWith": f"Pandoc {pandoc_ver}",
        "language": "Rust",
        "license": "MIT OR Apache-2.0",
        "affiliation": "Independent project. Not affiliated with or endorsed by John MacFarlane or the Pandoc project.",
        "siteCommit": D.SITE_COMMIT,
        "updated": D.SITE_DATE,
        "ideas": D.IDEAS_URL,
        "issues": D.ISSUES_URL,
        "values": {
            "weavonVersion": {"value": ver, "source": "Cargo.toml"},
            "measuredVersion": {"value": D.MEASURED_VERSION, "source": D.RESULT_FILES["bench"]},
            "releaseDate": {"value": repo["releaseDate"], "source": "CHANGELOG.md"},
            "pandocVersion": {"value": pandoc_ver, "source": "spec/inventory/oracle.json"},
            "msrv": {"value": repo["msrv"], "source": "Cargo.toml"},
            "rustToolchain": {"value": repo["rustToolchain"], "source": "rust-toolchain.toml"},
            "crates": {"value": repo["crates"], "source": "Cargo.toml"},
            "cratesPublished": {"value": repo["cratesPublished"], "source": "Cargo.toml"},
            "cratesForbidUnsafe": {"value": repo["cratesForbidUnsafe"], "source": "Cargo.toml"},
            "releaseTargets": {"value": repo["releaseTargetCount"], "source": ".github/workflows/release.yml"},
            "conformancePassing": {"value": repo["conformance"]["passing"], "source": "spec/capabilities.json"},
            "conformanceTotal": {"value": repo["conformance"]["total"], "source": "spec/capabilities.json"},
            "conformanceDeliberate": {"value": repo["conformance"]["deliberate"], "source": "spec/capabilities.json"},
            "inputFormats": {"value": repo["inputFormats"]["total"], "source": "spec/inventory/input-formats.json"},
            "outputFormats": {"value": repo["outputFormats"]["total"], "source": "spec/inventory/output-formats.json"},
            "nativeInputFormats": {"value": repo["inputFormats"]["nativeTotal"], "source": "crates/weavon/src/formats.rs"},
            "nativeOutputFormats": {"value": repo["outputFormats"]["nativeTotal"], "source": "crates/weavon/src/formats.rs"},
            "extensions": {"value": repo["extensions"]["total"], "source": "spec/inventory/extensions.json"},
            "options": {"value": repo["options"]["total"], "source": "spec/inventory/options.json"},
            "highlightLanguages": {"value": repo["highlightLanguages"], "source": "spec/inventory/highlight-languages.json"},
            "translatedLanguageTags": {"value": repo["translatedLanguageTags"], "source": "crates/weavon-data/data/terms.tsv"},
            "luaEqual": {"value": repo["lua"]["equal"], "source": "crates/weavon-lua/MODULES.md"},
            "luaTotal": {"value": repo["lua"]["total"], "source": "crates/weavon-lua/MODULES.md"},
            "corpusPassing": {"value": repo["corpus"]["passing"], "source": "spec/corpus.json"},
            "corpusTotal": {"value": repo["corpus"]["total"], "source": "spec/corpus.json"},
            "pandocTestSuitePassing": {"value": suite["passing"], "source": "spec/pandoc-testsuite.json"},
            "pandocTestSuiteTotal": {"value": suite["total"], "source": "spec/pandoc-testsuite.json"},
            "serverMatrixEqual": {"value": srv["matrixEqual"], "source": D.RESULT_FILES["server_summary"]},
            "serverMatrixTotal": {"value": srv["matrixTotal"], "source": D.RESULT_FILES["server_summary"]},
            "serverParityGroups": {"value": srv["parityGroups"], "source": D.RESULT_FILES["server_summary"]},
            "serverContractCases": {"value": srv["contractCases"], "source": D.RESULT_FILES["server_summary"]},
            "binaryBytes": {"value": repo["headlineBinaryBytes"], "source": D.RESULT_FILES["bench"]},
            "speedupRange": {"value": f"{t['speed_min']}x to {t['speed_max']}x", "source": D.RESULT_FILES["bench"]},
            "rssReductionRange": {"value": f"{t['rss_min']}x to {t['rss_max']}x", "source": D.RESULT_FILES["bench"]},
        },
        "facts": [
            {"claim": f"{t['units_pass']} of {t['units_total']} conformance units give the same output, warnings, and exit code as Pandoc {pandoc_ver} ({t['units_pct']}), and {t['byte_identical']} of them are byte-identical.", "source": "spec/baseline.json"},
            {"claim": f"{t['deliberate_units']} conformance units differ on purpose, and {repo['conformance']['regressions']} units regress. Each deliberate unit is an oracle crash or a Haskell stack trace.", "source": "README.md"},
            {"claim": f"{t['in_pass']} of {t['in_total']} input formats and {t['out_pass']} of {t['out_total']} output formats pass. No format fails.", "source": "spec/capabilities.json"},
            {"claim": f"{t['ext_pass']} of {t['ext_total']} extensions and {t['opt_pass']} of {t['opt_total']} options pass.", "source": "spec/capabilities.json"},
            {"claim": f"{t['suite_pass']} of {t['suite_total']} tests of the {suite['oracle']} test suite pass. {t['suite_regressions']} of the {t['suite_fail']} failures are regressions against the test suite baseline, and docs/PANDOC_TESTSUITE.md gives the cause of each failure. {t['suite_not_applicable']} of the {t['suite_units']} tests of the tree are Haskell unit tests inside Pandoc, not applicable to a black-box run, and are not counted.", "source": "spec/pandoc-testsuite.json"},
            {"claim": f"{t['corpus_pass']} of {t['corpus_total']} real-document conversions ({t['corpus_docs']} documents, {t['corpus_formats']} output formats) are equal.", "source": "spec/corpus.json"},
            {"claim": f"{t['server_groups_pass']} of {t['server_groups']} server parity groups pass over HTTP and CGI, and each unit of the other groups that differs is deliberate. The full server matrix has {t['server_equal']} of {t['server_total']} equal units, and the {t['server_deliberate']} other units are deliberate, as recorded for {srv['recordedFor']} against {srv['oracle']}.", "source": "docs/SERVER.md"},
            {"claim": f"{t['lua_equal']} of {t['lua_total']} Pandoc Lua API names match.", "source": "crates/weavon-lua/MODULES.md"},
            {"claim": f"On {D.WALL_METHOD['machine']}, across {len(D.WALL_ROWS)} workloads ({D.INPUT_TEXT} inputs, {D.INPUT_DOCX} DOCX) on {D.WALL_METHOD['date']}, Weavon {D.MEASURED_VERSION} is {t['speed_span']} faster than Pandoc {pandoc_ver}, uses {t['rss_min']} to {t['rss_max']} times lower peak RSS, and writes byte-identical output in all {len(D.WALL_ROWS)} cases.", "source": D.RESULT_FILES["bench"]},
            {"claim": f"The macOS ARM64 release binary of Weavon {D.RELEASE_BINARY_VERSION} is {D.BINARY_BYTES['weavon']:,} bytes ({t['weavon_mb']}, {t['weavon_mib']}), {t['size_ratio']} times smaller than Pandoc {pandoc_ver} ({t['pandoc_mb']}), and links only /usr/lib/libSystem.B.dylib on macOS.", "source": D.RESULT_FILES["bench"]},
            {"claim": f"On cold start (--version), Weavon {D.MEASURED_VERSION} takes {t['cold_weavon']} and {D.COLD_START['weavonRssMiB']:g} MiB RSS, and Pandoc {pandoc_ver} takes {t['cold_pandoc']} and {D.COLD_START['pandocRssMiB']:g} MiB.", "source": D.RESULT_FILES["bench"]},
            {"claim": f"{t['crates_forbid']} of {t['crates']} workspace crates enforce #![forbid(unsafe_code)], and only weavon-c, weavon-lua, weavon-wasm, and weavon-alloc hold audited unsafe code, at an FFI or WebAssembly boundary or in the global allocator. The publish workflow publishes {t['crates_published']} crates to crates.io.", "source": "README.md"},
            {"claim": f"Weavon {ver} targets Pandoc {pandoc_ver} in compat mode (--compat=pandoc). It adds CSS Paged Media and built-in PDF/A-2u and PDF/UA-1 structural compliance checks in the embedded PDF engine, live Word fields, Notion (-f notion), Confluence (-f confluence), and Google Docs (-f html) import, x_charts, weavon merge, weavon audit, cancellation in the bindings, crates.io packages, and static Linux musl binaries.", "source": "CHANGELOG.md"},
        ],
        "pages": [canonical(page) for page in PAGES],
        "data": {
            "compatibility": f"{ORIGIN}data/latest.json",
            "benchmarks": f"{ORIGIN}data/benchmarks-{D.MEASURED_VERSION}.json",
            "proof": f"{ORIGIN}data/proof.json",
            "llms": f"{ORIGIN}llms.txt",
            "llmsFull": f"{ORIGIN}llms-full.txt",
            "sitemap": f"{ORIGIN}sitemap.xml",
        },
    }


def dashboard_schema() -> dict:
    counts = {
        "type": "object",
        "required": ["passing", "partial", "failing", "notApplicable", "total"],
        "properties": {key: {"type": "integer", "minimum": 0} for key in ("passing", "partial", "failing", "notApplicable", "total")},
        "additionalProperties": False,
    }
    entry = {
        "type": "object",
        "required": ["name", "status", "checks"],
        "properties": {
            "name": {"type": "string", "minLength": 1},
            "status": {"enum": list(STATUS)},
            "checks": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["kind", "passing", "total"],
                    "properties": {
                        "kind": {"type": "string"},
                        "passing": {"type": "integer", "minimum": 0},
                        "total": {"type": "integer", "minimum": 0},
                    },
                    "additionalProperties": False,
                },
            },
            "reason": {"type": "string"},
        },
        "additionalProperties": False,
    }
    return {
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": f"{ORIGIN}data/dashboard.schema.json",
        "title": "Weavon compatibility report",
        "description": f"The format of data/latest.json, which gives the parity of Weavon with Pandoc {D.PANDOC_VERSION}.",
        "type": "object",
        "required": [
            "schema", "weavonVersion", "pandocVersion", "siteCommit", "measuredRelease", "measuredDate",
            "generatedDate", "sources", "summary", "inputFormats", "outputFormats", "extensions", "options",
        ],
        "properties": {
            "$schema": {"type": "string"},
            "schema": {"const": 1},
            "weavonVersion": {"type": "string", "pattern": "^[0-9]+\\.[0-9]+\\.[0-9]+$"},
            "pandocVersion": {"type": "string"},
            "siteCommit": {"type": "string", "pattern": "^[0-9a-f]{7,40}$"},
            "measuredRelease": {"type": "string", "pattern": "^v[0-9]+\\.[0-9]+\\.[0-9]+$"},
            "measuredDate": {"type": "string", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}$"},
            "generatedDate": {"type": "string", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}$"},
            "sources": {"type": "array", "items": {"type": "string"}},
            "summary": {
                "type": "object",
                "required": ["conformance", "inputFormats", "outputFormats", "extensions", "options", "pandocTestSuite", "corpus", "server", "lua", "highlightLanguages"],
                "properties": {
                    "inputFormats": counts,
                    "outputFormats": counts,
                    "extensions": counts,
                    "options": counts,
                    "conformance": {
                        "type": "object",
                        "required": ["passing", "total", "deliberate", "regressions"],
                        "properties": {
                            "passing": {"type": "integer", "minimum": 0},
                            "total": {"type": "integer", "minimum": 1},
                            "deliberate": {"type": "integer", "minimum": 0},
                            "regressions": {"type": "integer", "minimum": 0},
                        },
                    },
                    "highlightLanguages": {"type": "integer", "minimum": 0},
                },
            },
            "inputFormats": {"type": "array", "items": entry},
            "outputFormats": {"type": "array", "items": entry},
            "extensions": {"type": "array", "items": entry},
            "options": {"type": "array", "items": entry},
        },
    }


def dump(data: object) -> str:
    return json.dumps(data, indent=2, ensure_ascii=False) + "\n"


# --------------------------------------------------------------------------
# SVG assets


def weave_paths(count: int, first: float, pitch: float, start: float, end: float, gap: float) -> tuple[str, str]:
    lines = [first + index * pitch for index in range(count)]

    def strand(fixed: float, horizontal: bool, cuts: list[float]) -> str:
        parts = []
        position = start
        for cut in cuts:
            parts.append((position, cut - gap))
            position = cut + gap
        parts.append((position, end))
        out = []
        for a, b in parts:
            if b <= a:
                continue
            if horizontal:
                out.append(f"M{a:g} {fixed:g}H{b:g}")
            else:
                out.append(f"M{fixed:g} {a:g}V{b:g}")
        return "".join(out)

    horizontal = "".join(
        strand(y, True, [x for i, x in enumerate(lines) if (i + j) % 2 == 0]) for j, y in enumerate(lines)
    )
    vertical = "".join(
        strand(x, False, [y for j, y in enumerate(lines) if (i + j) % 2 == 1]) for i, x in enumerate(lines)
    )
    return horizontal, vertical


INLINE_MARK = (
    '<svg class="mark" viewBox="0 0 64 64" aria-hidden="true" focusable="false">'
    + brand.origami_body("var(--panda-ink)")
    + "</svg>"
)


def field_svg(strand: str, accent: str) -> str:
    h, v = weave_paths(4, 21, 42, 0, 168, 9)
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 168 168" width="168" height="168">'
        f'<g fill="none" stroke-width="10"><path d="{h}" stroke="{strand}"/><path d="{v}" stroke="{accent}"/></g></svg>\n'
    )


def og_svg() -> str:
    """Monochrome SHIRO Open Graph card matching the weavon.org hero."""
    sans = "'Instrument Sans', -apple-system, BlinkMacSystemFont, ui-sans-serif, Helvetica, Arial, sans-serif"
    mono = "ui-monospace, 'SF Mono', Menlo, Consolas, monospace"
    mark = brand.origami_body("#080808")
    t = facts_tokens()
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 630" width="1200" height="630">
<title>Weavon {D.WEAVON_VERSION}, Drop-in Pandoc {D.PANDOC_VERSION} in {t["weavon_mb"]} of Rust as of {t["binary_release"]}</title>
<rect width="1200" height="630" fill="#fafafa"/>
<g transform="translate(64 46) scale(0.5)">{mark}</g>
<text x="60" y="294" fill="#080808" font-family="{sans}" font-size="116" font-weight="600" letter-spacing="-7.5">weavon</text>
<text font-family="{sans}" font-size="28" font-weight="500" letter-spacing="-0.6"><tspan x="64" y="348" fill="#080808">Drop-in Pandoc {D.PANDOC_VERSION}</tspan><tspan x="64" y="384" fill="#656565">in {t["weavon_mb"]} of Rust as of {t["binary_release"]}.</tspan></text>
<rect x="64" y="420" width="444" height="44" rx="10" fill="#080808"/>
<text x="84" y="447" fill="#fafafa" font-family="{mono}" font-size="14">$ curl -fsSL https://weavon.org/install.sh | sh</text>
<g transform="translate(860 305)">
<g transform="translate(-112 18) rotate(-18) scale(0.84)"><path d="M-84-112H56L84-84V112H-84Z" fill="#ffffff" stroke="#080808" stroke-width="1.8" stroke-linejoin="round"/><path d="M56-112V-84H84Z" fill="#080808"/></g>
<g transform="translate(112 18) rotate(18) scale(0.84)"><path d="M-84-112H56L84-84V112H-84Z" fill="#ffffff" stroke="#080808" stroke-width="1.8" stroke-linejoin="round"/><path d="M56-112V-84H84Z" fill="#080808"/></g>
<g transform="translate(-58 5) rotate(-9) scale(0.9)"><path d="M-84-112H56L84-84V112H-84Z" fill="#ffffff" stroke="#080808" stroke-width="1.8" stroke-linejoin="round"/><path d="M56-112V-84H84Z" fill="#080808"/></g>
<g transform="translate(58 5) rotate(9) scale(0.9)"><path d="M-84-112H56L84-84V112H-84Z" fill="#ffffff" stroke="#080808" stroke-width="1.8" stroke-linejoin="round"/><path d="M56-112V-84H84Z" fill="#080808"/></g>
<g transform="translate(0 -10)"><path d="M-88-118H58L88-88V118H-88Z" fill="#ffffff" stroke="#080808" stroke-width="2" stroke-linejoin="round"/><path d="M58-118V-88H88Z" fill="#080808"/><text x="-68" y="-82" fill="#080808" font-family="{mono}" font-size="13" font-weight="500">.md</text><text x="-68" y="-44" fill="#080808" font-family="{sans}" font-size="28" font-weight="600">#</text><rect x="-42" y="-58" width="76" height="8" rx="2" fill="#080808"/><rect x="-68" y="-26" width="132" height="4" rx="2" fill="#080808" fill-opacity="0.18"/><rect x="-68" y="-12" width="120" height="4" rx="2" fill="#080808" fill-opacity="0.18"/><rect x="-68" y="2" width="84" height="4" rx="2" fill="#080808" fill-opacity="0.18"/></g>
</g>
<line x1="64" y1="548" x2="1136" y2="548" stroke="#e2e2e2" stroke-width="1"/>
<text x="64" y="582" fill="#656565" font-family="{mono}" font-size="14">{t["speed_min"]}x to {t["speed_max"]}x faster in {t["measured_release"]} · {t["units_pct"]} of stored tests pass · {t["in_total"]} in · {t["out_total"]} out · MIT or Apache-2.0</text>
<text x="1136" y="582" text-anchor="end" fill="#080808" font-family="{mono}" font-size="15" font-weight="500">weavon.org</text>
</svg>
"""


# --------------------------------------------------------------------------
# HTML helpers


def inline(text: str) -> str:
    parts = text.split("`")
    if len(parts) % 2 == 0:
        raise SystemExit(f"unbalanced backticks: {text}")
    return "".join(code_span(part) if index % 2 else escape(part, quote=False) for index, part in enumerate(parts))


def code_span(text: str) -> str:
    klass = ' class="long"' if len(text) > 28 else ""
    return f"<code{klass}>{escape(text)}</code>"


def code_paths(text: str) -> str:
    parts = re.split(r"(\S*[A-Za-z]/[A-Za-z0-9_.-]*[A-Za-z0-9_-])", text)
    return "".join(f"<code>{escape(part)}</code>" if index % 2 else escape(part, quote=False) for index, part in enumerate(parts))


def plain(text: str) -> str:
    return text.replace("`", "")


def code_block(text: str, label: str | None = None) -> str:
    aria = f' aria-label="{escape(label)}"' if label else ""
    return f'<pre{aria}><code>{escape(text.strip(), quote=False)}</code></pre>'


def canonical(page: str) -> str:
    return ORIGIN if page == "index.html" else f"{ORIGIN}{page}"


def json_ld(graph: list[dict]) -> str:
    payload = {"@context": "https://schema.org", "@graph": graph}
    text = json.dumps(payload, separators=(",", ":"), ensure_ascii=False).replace("</", "<\\/")
    return f'<script type="application/ld+json">{text}</script>'


# Zero-flash theme and JS-marker inline script. Runs synchronously after CSS
# so the saved or OS color theme applies before the first paint.
JS_SCRIPT = (
    '<script>(function(){var r=document.documentElement;r.classList.add("js");'
    'try{var t=localStorage.getItem("weavon-theme");'
    'if(t==="dark"||t==="light"){r.dataset.theme=t;}'
    'else if(matchMedia("(prefers-color-scheme:dark)").matches){r.dataset.theme="dark";}'
    'else{r.dataset.theme="light";}}catch(e){r.dataset.theme="light";}})()</script>'
)

FONTS = ["instrument-sans-latin.woff2"]

ICON_REPO = icons.icon("github")
ICON_COPY = icons.icon("copy", "icon icon-copy")
ICON_CHECK = icons.icon("check", "icon icon-check")
ICON_SUN = icons.icon("sun", "icon icon-sun")
ICON_MOON = icons.icon("moon", "icon icon-moon")
ICON_SEARCH = icons.icon("search")


def install_widget(widget_id: str, tabs: list[tuple], *, compact: bool = False, extra_menu: str = "") -> str:
    """OS-aware tabbed install pill with `--as-pandoc` toggle and optional More menu."""
    buttons, panels = [], []
    short = {"unix": "sh", "brew": "brew", "cargo": "cargo", "windows": "ps1", "pip": "pip", "npm": "npm", "docker": "docker"}
    for index, (key, label, base_cmd, pandoc_cmd, note, system) in enumerate(tabs):
        selected = "true" if index == 0 else "false"
        os_attr = f' data-os="{system}"' if system else ""
        buttons.append(
            f'<button type="button" role="tab" id="{widget_id}-tab-{key}" aria-controls="{widget_id}-{key}" aria-selected="{selected}"{os_attr}>'
            f'{escape(short.get(key, label))}</button>'
        )
        note_html = ""
        prompt = "PS&gt; " if key == "windows" else "$ "
        hide_attr = " data-init-hidden" if index > 0 else ""
        panels.append(
            f'<div role="tabpanel" class="install-panel" id="{widget_id}-{key}" aria-labelledby="{widget_id}-tab-{key}"{hide_attr}>'
            f'<p class="panel-label">{escape(label)}</p>'
            f'<div class="command install-cmd" data-base-cmd="{escape(base_cmd)}" data-pandoc-cmd="{escape(pandoc_cmd)}">'
            f'<pre class="term-panel"><span class="term-prompt" aria-hidden="true">{prompt}</span><code>{escape(base_cmd.strip(), quote=False)}</code></pre>'
            f'<button type="button" class="copy-button copy-btn" data-copy aria-label="Copy the {escape(label)} command">{ICON_COPY}{ICON_CHECK}<span class="visually-hidden copy-label">Copy</span></button></div>'
            f"{note_html}</div>"
        )
    toggle_id = f"{widget_id}-as-pandoc"
    more_html = (
        f'<details class="fold install-more-menu"><summary>More methods</summary><div class="install-more-panel">{extra_menu}</div></details>'
        if extra_menu
        else ""
    )
    klass = "install-widget install" if compact else "install-widget"
    return (
        f'<div class="{klass}" id="{widget_id}" data-install>'
        f'<div class="install-head"><div class="seg tab-list" role="tablist" aria-label="Install method">{"".join(buttons)}</div></div>'
        f'{"".join(panels)}'
        f'<div class="install-foot"><label class="check install-pandoc-toggle" for="{toggle_id}">'
        f'<input id="{toggle_id}" type="checkbox" data-as-pandoc><span>Also install as <code>pandoc</code></span></label>{more_html}</div>'
        f'<noscript><p class="panel-note">Drop-in Pandoc install <code>{escape(site_copy.INSTALL_AS_PANDOC, quote=False)}</code></p></noscript>'
        "</div>"
    )


def header(page: str) -> str:
    links = []
    for href, label, target in NAV:
        current = ' aria-current="page"' if target == page else ""
        extra = ' class="opt-overview"' if target == "index.html" else ""
        links.append(f'<a href="{href}"{extra}{current}>{label}</a>')
    return f"""<a class="skip-link" href="#main">Skip to content</a>
<div class="scroll-progress" aria-hidden="true"></div>
<header class="topbar site-header">
<div class="topbar-inner">
<a class="brand" href="./" aria-label="Weavon home">{INLINE_MARK}</a>
<nav class="nav site-nav" aria-label="Main">{"".join(links)}</nav>
<div class="topbar-actions">
<a class="nav-ext" href="{REPO}" aria-label="Weavon source code on GitHub">GitHub</a>
<button type="button" class="icon-btn theme-switch" id="theme-toggle" aria-label="Switch color theme" aria-pressed="false" aria-keyshortcuts="D">{ICON_MOON}{ICON_SUN}</button>
<button type="button" class="kbd" id="palBtn" aria-label="Open quick jump (Command K)" aria-keyshortcuts="Meta+K"><span class="kbd-k">⌘K</span>{ICON_SEARCH}</button>
</div>
</div>
</header>"""


def colophon_static() -> str:
    """The footer lead of every inner page: the outline wordmark over one ink rule with a registration mark."""
    return """<div class="container colo-lite" aria-hidden="true">
<div class="colo-word">weavon</div>
<div class="colo-line"><span class="colo-reg"></span></div>
</div>"""


def footer(lead: str = "") -> str:
    """The shared footer: mark, two link columns, the edition card, and the legal line."""
    product = "".join(f'<a href="{escape(href)}">{escape(label)}</a>' for href, label in FOOTER_PRODUCT)
    project = "".join(f'<a href="{escape(href)}">{escape(label)}</a>' for href, label in FOOTER_PROJECT)
    edition = [
        ("Version", D.WEAVON_VERSION),
        ("Released", D.RELEASE_DATE),
        ("Pandoc", D.PANDOC_VERSION),
        ("Binary", f'{D.BINARY_BYTES["weavon"] / 1e6:.2f} MB in v{D.RELEASE_BINARY_VERSION}'),
        ("Licence", "MIT or Apache-2.0"),
    ]
    rows = "".join(f'<div><dt>{k}</dt><dd class="num">{escape(v)}</dd></div>' for k, v in edition)
    klass = "footer site-footer colo" if lead else "footer site-footer"
    top = lead or colophon_static()
    return f"""<footer class="{klass}">
{top}
<div class="container footer-inner">
<p class="brand brand-sm" aria-label="Weavon">{INLINE_MARK}</p>
<div class="footer-col"><p class="footer-h">Product</p><nav class="footer-nav" aria-label="Product">{product}</nav></div>
<div class="footer-col"><p class="footer-h">Project</p><nav class="footer-nav footer-nav-project" aria-label="Project">{project}</nav></div>
<div class="footer-col"><p class="footer-h">Edition</p><dl class="footer-edition">{rows}</dl></div>
</div>
<div class="container footer-legal">
<span>Weavon {D.WEAVON_VERSION}, MIT or Apache-2.0. Independent project, design owed to John MacFarlane and the Pandoc contributors. See <code>THIRD_PARTY_NOTICES.md</code>.</span>
</div>
</footer>"""


def floating_nav(page: str) -> str:
    """The floating dock of every inner page: indexed pages and a back-to-top control."""
    items = []
    for i, (href, label, target) in enumerate(NAV):
        on = ' class="on" aria-current="page"' if target == page else ""
        items.append(site_home.dock_item(href, f"{i:02d}", label, on))
    return (
        '<nav class="float-dock" id="floatDock" aria-label="Quick navigation">'
        f'<span class="dock-knob" aria-hidden="true"></span>{"".join(items)}'
        '<button type="button" class="dock-top" data-scroll-top aria-label="Back to top"><b class="dk-n" aria-hidden="true">↑</b><span class="lbl">Top</span></button>'
        "</nav>"
    )


def palette() -> str:
    """The quick jump dialog of every page. `app.js` fills it with pages and the sections of this page."""
    return """<dialog class="pal" id="pal" aria-label="Quick jump">
<input id="palIn" type="text" placeholder="Jump to a page or section" autocomplete="off" spellcheck="false" aria-label="Filter commands" aria-controls="palList">
<ul id="palList" role="listbox" aria-label="Commands"></ul>
</dialog>"""


def head(page: str, title: str, description: str, og_type: str, graph: list[dict] | None, scripts: list[str], robots: str = "index,follow,max-image-preview:large,max-snippet:-1", base: str | None = None, styles: tuple[str, ...] = ("styles.css",), fonts: tuple[str, ...] = tuple(FONTS)) -> str:
    url = canonical(page)
    title, description = fill(title), fill(description)
    base_tag = f'<base href="{base}">\n' if base else ""
    modules = ["app.js", *scripts]
    preloads = ["physics.js", *modules]
    module_preloads = "".join(f'<link rel="modulepreload" href="./{name}">\n' for name in preloads)
    module_tags = "\n".join(f'<script type="module" src="./{name}"></script>' for name in modules)
    ld = f"\n{json_ld(graph)}" if graph else ""
    t, d = escape(title), escape(description)
    preload = "".join(f'<link rel="preload" href="./assets/fonts/{name}" as="font" type="font/woff2" crossorigin>\n' for name in fonts)
    sheets = "\n".join(f'<link rel="stylesheet" href="./{name}">' for name in styles)
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
{base_tag}<title>{t}</title>
<meta name="description" content="{d}">
<meta name="robots" content="{robots}">
<meta name="color-scheme" content="light dark">
<meta name="theme-color" content="#fafafa" media="(prefers-color-scheme: light)">
<meta name="theme-color" content="#080808" media="(prefers-color-scheme: dark)">
<link rel="canonical" href="{url}">
<link rel="alternate" type="text/markdown" href="{SITE_URL}/llms.txt" title="LLMs.txt">
<link rel="alternate" type="text/markdown" href="{SITE_URL}/llms-full.txt" title="LLMs full reference">
<link rel="alternate" type="application/json" href="./data/facts.json" title="Weavon facts">
<link rel="alternate" type="application/atom+xml" href="./feed.xml" title="Weavon releases">
<link rel="manifest" href="./manifest.webmanifest">
<link rel="icon" type="image/x-icon" href="./favicon.ico" sizes="any">
<link rel="icon" type="image/svg+xml" href="./assets/favicon.svg">
<link rel="icon" type="image/png" sizes="48x48" href="./assets/favicon-48.png">
<link rel="apple-touch-icon" sizes="180x180" href="./assets/apple-touch-icon.png">
{preload}{module_preloads}{sheets}
<meta property="og:site_name" content="Weavon">
<meta property="og:type" content="{og_type}">
<meta property="og:title" content="{t}">
<meta property="og:description" content="{d}">
<meta property="og:url" content="{url}">
<meta property="og:image" content="{OG_IMAGE}">
<meta property="og:image:type" content="image/png">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta property="og:image:alt" content="{escape(OG_ALT)}">
<meta property="og:locale" content="en_US">
<meta name="twitter:card" content="summary_large_image">
<meta name="twitter:title" content="{t}">
<meta name="twitter:description" content="{d}">
<meta name="twitter:image" content="{OG_IMAGE}">
<meta name="twitter:image:alt" content="{escape(OG_ALT)}">
{JS_SCRIPT}{ld}
{module_tags}
</head>"""


def page_html(page: str, spec: dict, main: str, graph: list[dict]) -> str:
    return (
        head(page, spec["title"], spec["description"], spec.get("og_type", "article"), graph, spec.get("scripts", []))
        + f'\n<body class="{spec.get("body_class", "doc-page")}">\n'
        + header(page)
        + f'\n<main id="main">\n{main}\n</main>\n'
        + footer()
        + "\n"
        + floating_nav(page)
        + "\n"
        + palette()
        + "\n</body>\n</html>\n"
    )


def faq_items(faqs: list[tuple[str, str]]) -> str:
    return "\n".join(
        f'<details class="faq-item"><summary>{inline(fill(question))}</summary>'
        f'<div class="faq-answer"><div class="faq-inner"><p>{inline(fill(answer))}</p></div></div></details>'
        for question, answer in faqs
    )


def faq_html(faqs: list[tuple[str, str]], title: str = "Questions") -> str:
    items = faq_items(faqs)
    return f'<section class="band" id="faq" aria-labelledby="faq-title">\n<h2 class="band-title" id="faq-title">{title}</h2>\n<div class="faq-list faq">\n{items}\n</div>\n</section>'


def steps_html(steps: list[dict]) -> str:
    items = []
    for step in steps:
        code = code_block(step["code"]) if step.get("code") else ""
        text = step.get("short", step["text"])
        items.append(f'<li id="{step["id"]}"><h3>{inline(step["name"])}</h3><p>{inline(text)}</p>{code}</li>')
    return '<ol class="steps">\n' + "\n".join(items) + "\n</ol>"


# --------------------------------------------------------------------------
# JSON-LD


ORG_ID = f"{ORIGIN}#organization"
SITE_ID = f"{ORIGIN}#website"
SOFTWARE_ID = f"{ORIGIN}#software"


def organization() -> dict:
    return {
        "@type": "Organization",
        "@id": ORG_ID,
        "name": "Weavon",
        "url": ORIGIN,
        "logo": f"{ORIGIN}assets/weavon-mark.svg",
        "sameAs": [REPO],
    }


def website() -> dict:
    return {
        "@type": "WebSite",
        "@id": SITE_ID,
        "name": "Weavon",
        "url": ORIGIN,
        "description": site_copy.INDEX["description"],
        "inLanguage": "en",
        "publisher": {"@id": ORG_ID},
    }


def software(repo: dict | None = None) -> dict:
    repo = repo or repo_facts()
    in_fmt = repo["inputFormats"]
    out_fmt = repo["outputFormats"]
    lua = repo["lua"]
    return {
        "@type": "SoftwareApplication",
        "@id": SOFTWARE_ID,
        "name": "Weavon",
        "url": ORIGIN,
        "description": f"An independent document converter in Rust compatible with Pandoc {repo['pandocVersion']}. It reads {in_fmt['nativeTotal']} formats and writes {out_fmt['nativeTotal']} formats in native mode ({in_fmt['total']} and {out_fmt['total']} in compat mode), and adds embedded PDF, MCP, LSP, and WASM filters.",
        "applicationCategory": "DeveloperApplication",
        "operatingSystem": "macOS, Linux, Windows",
        "softwareVersion": repo["weavonVersion"],
        "programmingLanguage": "Rust",
        "license": LICENSES,
        "downloadUrl": RELEASES,
        "installUrl": f"{ORIGIN}install.html",
        "codeRepository": REPO,
        "isAccessibleForFree": True,
        "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"},
        "publisher": {"@id": ORG_ID},
        "featureList": [
            f"Pandoc {repo['pandocVersion']} compatible command line (--compat=pandoc)",
            f"{in_fmt['nativeTotal']} input formats and {out_fmt['nativeTotal']} output formats in native mode ({in_fmt['total']} and {out_fmt['total']} in Pandoc {repo['pandocVersion']} compat mode)",
            f"{repo['highlightLanguages']} built-in syntax highlighting languages",
            f"Lua 5.4 filters ({lua['equal']} of {lua['total']} APIs) and pure-Rust sandboxed WebAssembly filters",
            "Embedded PDF 1.7, PDF/A-2u, and PDF/UA-1 engine with bundled Croscore fonts, presets, CSS Paged Media, and built-in structural compliance checks",
            "Lossless DOCX and PPTX round-trip and semantic tracked-changes diff",
            "Native MCP server (weavon mcp), LSP server (weavon lsp), and hot-reload preview",
            "Native weavon extract, deterministic weavon redact, and weavon git-setup",
            "Python ctypes wheels (optional PyO3), Node.js WebAssembly (optional N-API), and client-side WebAssembly bindings",
            "Notion (-f notion), Confluence (-f confluence), and Google Docs (-f html) import, x_charts data charts, weavon merge, and weavon audit",
        ],
        "sameAs": [REPO],
    }


def breadcrumbs(page: str, name: str) -> dict:
    return {
        "@type": "BreadcrumbList",
        "itemListElement": [
            {"@type": "ListItem", "position": 1, "name": "Overview", "item": ORIGIN},
            {"@type": "ListItem", "position": 2, "name": name, "item": canonical(page)},
        ],
    }


def faq_page(page: str, faqs: list[tuple[str, str]]) -> dict:
    return {
        "@type": "FAQPage",
        "@id": f"{canonical(page)}#faq",
        "mainEntity": [
            {"@type": "Question", "name": plain(fill(q)), "acceptedAnswer": {"@type": "Answer", "text": plain(fill(a))}} for q, a in faqs
        ],
    }


def tech_article(page: str, spec: dict) -> dict:
    return {
        "@type": "TechArticle",
        "@id": f"{canonical(page)}#article",
        "headline": fill(spec["title"]),
        "description": fill(spec["description"]),
        "url": canonical(page),
        "mainEntityOfPage": canonical(page),
        "inLanguage": "en",
        "datePublished": D.SITE_DATE,
        "dateModified": D.SITE_DATE,
        "author": {"@id": ORG_ID},
        "publisher": {"@id": ORG_ID},
        "isPartOf": {"@id": SITE_ID},
        "about": {"@id": SOFTWARE_ID},
        "mentions": [{"@id": SOFTWARE_ID}],
        "image": OG_IMAGE,
        "speakable": {"@type": "SpeakableSpecification", "cssSelector": ["h1"]},
    }


def how_to(page: str, spec: dict) -> dict:
    howto = spec["howto"]
    return {
        "@type": "HowTo",
        "@id": f"{canonical(page)}#howto",
        "name": howto["name"],
        "description": howto["description"],
        "totalTime": howto["time"],
        "tool": [{"@type": "HowToTool", "name": name} for name in howto["tools"]],
        "step": [
            {"@type": "HowToStep", "position": index, "name": plain(step["name"]), "text": plain(step["text"]), "url": f"{canonical(page)}#{step['id']}"}
            for index, step in enumerate(howto["steps"], start=1)
        ],
    }


def dataset(page: str, name: str, description: str, files: list[str], measured: list[str]) -> dict:
    return {
        "@type": "Dataset",
        "@id": f"{canonical(page)}#dataset",
        "name": name,
        "description": description,
        "url": canonical(page),
        "license": LICENSES,
        "isAccessibleForFree": True,
        "creator": {"@id": ORG_ID},
        "publisher": {"@id": ORG_ID},
        "dateModified": D.SITE_DATE,
        "version": D.WEAVON_VERSION,
        "keywords": ["Pandoc", "Weavon", "document conversion", "benchmark", "compatibility"],
        "variableMeasured": measured,
        "distribution": [
            {"@type": "DataDownload", "encodingFormat": "application/json", "contentUrl": f"{ORIGIN}{path}"} for path in files
        ],
        "isBasedOn": REPO,
    }


def item_list(page: str, name: str, items: list[tuple[str, str]]) -> dict:
    return {
        "@type": "ItemList",
        "@id": f"{canonical(page)}#list",
        "name": name,
        "itemListElement": [
            {"@type": "ListItem", "position": index, "name": label, "url": url}
            for index, (label, url) in enumerate(items, start=1)
        ],
    }


# --------------------------------------------------------------------------
# Pages


SECTION_RE = re.compile(r'<section id="([A-Za-z0-9-]+)"[^>]*>\s*<h2[^>]*>(.*?)</h2>', re.DOTALL)


def toc_label(title: str) -> str:
    """A short chapter label: the section title without markup."""
    return re.sub(r"<[^>]+>", "", re.sub(r'<span class="h-count.*?</span>', "", title)).strip()


def toc_html(chapters: list[tuple[str, str]]) -> str:
    """The chapter rail. It sticks beside the text on wide screens and scrolls sideways on phones."""
    links = "".join(
        f'<li><a href="#{slug}"><span class="toc-n num" aria-hidden="true">{index:02d}</span><span class="toc-t">{escape(label)}</span></a></li>'
        for index, (slug, label) in enumerate(chapters, 1)
    )
    return f'<nav class="chapter-nav" aria-label="On this page"><ol class="chapter-links">{links}</ol></nav>'


def mast(spec: dict, extra: str = "") -> str:
    """The page masthead: a breadcrumb rule and the monumental title."""
    crumb = escape(spec.get("crumb", ""))
    return f"""<header class="mast">
<div class="container mast-in">
<nav class="crumbs" aria-label="Breadcrumb"><a href="./">Weavon</a><span aria-current="page">{crumb}</span></nav>
<h1 class="mast-h1">{spec["h1"]}</h1>
{extra}</div>
</header>"""


def article_main(spec: dict, body: str, lead: str = "") -> str:
    """A guide, report, or install page: masthead, optional full-bleed lead, chapter rail, and text column."""
    faqs = faq_html(spec["faqs"]) if spec.get("faqs") else ""
    short = spec.get("toc", {})
    chapters = spec.get("chapters") or [
        (slug, short.get(slug, toc_label(title))) for slug, title in SECTION_RE.findall(body) if slug not in ("related", "filter")
    ]
    if spec.get("faqs"):
        chapters = [*chapters, ("faq", "Questions")] if not spec.get("chapters") else chapters
    if "widget" in spec:
        lead = f"""<section class="inv slab lead-band install-band" aria-label="Install command">
<div class="container">{install_widget("install-widget", spec["widget"])}</div>
</section>""" + lead
    rail = f'<aside class="toc">{toc_html(chapters)}</aside>' if chapters else ""
    return f"""{mast(spec)}
{lead}
<div class="container doc-grid{'' if rail else ' no-rail'}">
{rail}
<div class="article">
{body}
{faqs}
</div>
</div>"""


def render_article(page: str, spec: dict) -> str:
    body = fill(spec.get("body", ""))
    if "howto" in spec:
        body = body.replace("<!--steps-->", steps_html(spec["howto"]["steps"]))
    graph: list[dict] = []
    for kind in spec["graph"]:
        if kind == "TechArticle":
            graph.append(tech_article(page, spec))
        elif kind == "HowTo":
            graph.append(how_to(page, spec))
        elif kind == "BreadcrumbList":
            graph.append(breadcrumbs(page, spec["crumb"]))
        elif kind == "FAQPage":
            graph.append(faq_page(page, spec["faqs"]))
        elif kind == "SoftwareApplication":
            graph.append(spec["software"])
        elif kind == "Dataset":
            graph.append(spec["dataset"])
        elif kind == "WebApplication":
            graph.append(spec["webapp"])
        elif kind == "ItemList":
            graph.append(
                item_list(
                    page,
                    "Document converters compared with Pandoc",
                    [
                        ("Weavon", ORIGIN),
                        (f"Pandoc {D.PANDOC_VERSION}", "https://pandoc.org/"),
                        ("Carta", "https://github.com/mfkrause/carta"),
                        ("ferrodoc", "https://github.com/alexgaoth/ferrodoc"),
                    ],
                )
            )
        else:
            raise SystemExit(f"unknown graph type {kind}")
    main = spec["main"] if "main" in spec else article_main(spec, body, spec.get("lead", ""))
    return page_html(page, spec, main, graph)


def bars_html(rows: list[tuple]) -> str:
    items = []
    for name, weavon, pandoc, *_ in rows:
        share = max(weavon / pandoc, 0.008)
        items.append(
            f'<li class="bar-row"><span class="bar-name">{escape(name)}</span><div class="bar-pair">'
            f'<div class="bar bar-weavon"><span class="bar-track"><span class="bar-fill" style="--w:{share:.3f}"></span></span>'
            f'<span class="bar-value">{fmt_ms(weavon)}</span></div>'
            f'<div class="bar bar-pandoc"><span class="bar-track"><span class="bar-fill" style="--w:1"></span></span>'
            f'<span class="bar-value">{fmt_ms(pandoc)}</span></div></div></li>'
        )
    legend = f'<ul class="legend"><li class="legend-weavon">Weavon {D.MEASURED_VERSION}</li><li>Pandoc {D.PANDOC_VERSION}</li></ul>'
    return legend + '\n<ul class="bars">\n' + "\n".join(items) + "\n</ul>"


def table(table_id: str, caption: str, headers: list[tuple[str, bool]], rows: list[list[str]], attrs: str = "") -> str:
    num_class = ' class="num"'
    head_cells = "".join(f'<th scope="col"{num_class if num else ""}>{escape(h)}</th>' for h, num in headers)
    body_rows = []
    for row in rows:
        cells = []
        for index, (cell, (_, num)) in enumerate(zip(row, headers)):
            klass = ' class="num"' if num else ""
            tag = "th" if index == 0 else "td"
            scope = ' scope="row"' if index == 0 else ""
            cells.append(f"<{tag}{scope}{klass}>{cell}</{tag}>")
        body_rows.append("<tr>" + "".join(cells) + "</tr>")
    return (
        f'<div class="table-scroll"><table id="{table_id}"{attrs}><caption class="sr-only">{caption}</caption>'
        f"<thead><tr>{head_cells}</tr></thead><tbody>" + "".join(body_rows) + "</tbody></table></div>"
    )


def benchmarks_body(data: dict) -> str:
    wall = data["wallTime"]["rows"]
    wall_rows = [
        [escape(r["name"]), fmt_ms(r["weavonMs"]), fmt_ms(r["pandocMs"]), f'{r["speedup"]:.1f}x', f'{r["weavonPeakRssMiB"]:.1f} MiB', f'{r["pandocPeakRssMiB"]:.1f} MiB']
        for r in wall
    ]
    size_rows = [[escape(r["name"]), fmt_int(r["bytes"]), f'{r["mib"]:.2f}'] for r in data["binarySize"]]
    release_rows = [
        [
            escape(r["platform"]),
            f'<code>{escape(r["target"])}</code>',
            f'{r["binaryBytes"] / 1e6:.2f} MB ({r["binaryMiB"]:.2f} MiB)',
            f'{r["archiveBytes"] / 1e6:.2f} MB ({escape(r["archiveExt"])})',
        ]
        for r in data["releaseBinaries"]
    ]
    platform_rows = [
        [
            escape(p["platform"]),
            escape(f'{p["method"]["runner"]}, {p["method"]["cpu"]}, {p["method"]["cores"]} cores'),
            p["text"]["speedGeomeanText"],
            p["text"]["speedRangeText"],
            p["text"]["rssRangeText"],
            f'{p["outputsEqual"]} of {p["workloads"]}',
            f'<code>{escape(p["source"])}</code>',
        ]
        for p in data["platforms"]
    ]
    release_version = data["releaseBinaries"][0]["version"]
    release_mb = [r["binaryBytes"] / 1e6 for r in data["releaseBinaries"]]
    archive_mb = [r["archiveBytes"] / 1e6 for r in data["releaseBinaries"]]
    wasm_rows = [[escape(r["name"]), fmt_int(r["rawBytes"]), fmt_int(r["gzipBytes"])] for r in data["wasm"]]
    pdf_data = data["pdfEngines"]
    pdf_m = pdf_data["method"]
    pdf_footprint_rows = [
        [f'<code>{escape(r["key"])}</code>', escape(r["version"]), f'{r["binaryBytes"] / 1e6:.2f} MB', str(r["externalEngines"]), str(r["sharedLibs"])]
        for r in pdf_data["footprint"]
    ]
    pdf_runtime_rows = [
        [
            escape(r["workload"]),
            escape(r["engine"]),
            fmt_ms(r["medianMs"]),
            f'{r["peakMemoryMiB"]:.1f} MiB',
            f'{fmt_int(r["pdfBytes"])} B, {r["pdfPages"]}p' if r["pdfBytes"] else "",
        ]
        for r in pdf_data["rows"]
    ]
    pdf_report = {r["engineKey"]: r for r in pdf_data["rows"] if r["workloadKey"] == "tech-report"}
    rel = data["release"]
    summary_rows = [[escape(r["name"]), r["weavon"], r["pandoc"], r["ratio"]] for r in rel["summary"]]
    conv_rows = [
        [
            f'<code>{r["name"]}</code>', fmt_int(r["inputBytes"]), f'{r["weavonMedianCpuMs"]:.2f}', f'{r["pandocMedianCpuMs"]:.2f}',
            r["ratio"], r["weavonPeakMiB"], r["pandocPeakMiB"], "Yes" if r["equalOutput"] else "No",
        ]
        for r in rel["conversions"]
    ]
    corpus_rows = [
        [escape(r["mode"]), str(r["jobs"]), r["program"], f'{r["cpuSeconds"]:.2f}', f'{r["wallSeconds"]:.2f}', f'{r["documentsPerSecond"]:.2f}', f'{r["maxPeakMiB"]:.1f}', r["equalOutputs"]]
        for r in rel["corpus"]
    ]
    cold = data["coldStart"]
    m = data["wallTime"]["method"]
    rm = rel["method"]
    notes = "".join(f"<li>{inline(note)}</li>" for note in rel["notes"])
    sizes = {r["key"]: r for r in data["binarySize"]}
    weavon_size = sizes["weavon"]
    wasm_core = data["wasm"][0]
    wasm_pdf = data["wasm"][1]
    tiles = site_copy._tiles([
        ("size", f'{weavon_size["bytes"] / 1e6:.2f} MB', f"Weavon {D.RELEASE_BINARY_VERSION} macOS ARM64 release binary"),
        ("package", f'{sizes["pandoc"]["bytes"] / 1e6:.2f} MB', f"Pandoc {D.PANDOC_VERSION} release binary"),
        ("globe", f'{wasm_core["gzipBytes"] / 2**20:.2f} MiB', f"v{D.MEASURED_VERSION} core browser bundle, gzipped"),
        ("pdf", f'{wasm_pdf["gzipBytes"] / 2**20:.2f} MiB', f"v{D.MEASURED_VERSION} browser bundle with PDF, gzipped"),
    ])
    v02_v03_change_rows = [[escape(a), inline(b), inline(c)] for a, b, c in D.V02_VS_V03_ROWS]
    bench_cmd = (
        "cargo build --profile dist -p weavon-cli\n"
        f"python3 tools/bench/suite.py --out benchmarks/results/COMMIT-{D.HEADLINE_PLATFORM}.json\n"
        "python3 tools/bench/verify_results.py benchmarks/results/*.json"
    )
    return f"""<section id="wall-time" aria-labelledby="wall-time-title">
<h2 id="wall-time-title">Wall time on {D.INPUT_TEXT} text and {D.INPUT_DOCX} DOCX</h2>
<p class="prose">On {escape(m["where"])}, Weavon {D.MEASURED_VERSION} is {D.HEADLINE_SUMMARY["speedGeomeanText"]} faster than Pandoc {D.PANDOC_VERSION}. This is the geometric mean of the {len(wall)} speed ratios of Weavon {D.MEASURED_VERSION} below, which range from {D.HEADLINE_SUMMARY["speedRangeText"]}.</p>
<!--svg-speedup-->
{bars_html(D.WALL_ROWS)}
<details class="fold"><summary>Table and method</summary>
{table("bench-wall", f"Median wall time and peak memory on {escape(m['date'])}.", [("Conversion", False), (f"Weavon {D.MEASURED_VERSION}", True), (f"Pandoc {D.PANDOC_VERSION}", True), ("Speedup", True), ("Weavon peak RSS", True), ("Pandoc peak RSS", True)], wall_rows)}
<ul class="prose small muted"><li>The computer is {escape(m["machine"])}.</li><li>Weavon is the stripped <code>dist</code> build of commit <code>{escape(m["commit"])}</code> ({fmt_int(D.BENCHMARKED_BINARY_BYTES)} bytes). Pandoc is the {D.PANDOC_VERSION} release binary.</li><li>Each number is the median of {m["runs"]} interleaved runs after {m["warmup"]} warm-up runs. Peak memory is the median peak resident set size of the process.</li><li>Cold start (--version) takes {cold["weavonMs"]:.2f} ms and {cold["weavonRssMiB"]:g} MiB for Weavon, and {cold["pandocMs"]:.2f} ms and {cold["pandocRssMiB"]:g} MiB for Pandoc {D.PANDOC_VERSION}.</li><li>The numbers come from <code>{escape(data["source"])}</code>.</li></ul>
</details>
</section>
<section id="platforms" aria-labelledby="platforms-title">
<h2 id="platforms-title">macOS, Linux, and Windows</h2>
<p class="prose">One run of the benchmark workflow measures the same {len(wall)} workloads on three GitHub Actions runners. Each row comes from one committed result file.</p>
{table("bench-platform-speed", f"Speed and peak memory of Weavon {D.MEASURED_VERSION} against Pandoc {D.PANDOC_VERSION} on each platform.", [("Platform", False), ("Runner", False), ("Geometric mean", True), ("Range", True), ("Lower peak memory", True), ("Equal output", True), ("Result file", False)], platform_rows)}
</section>
<section id="v02-vs-v03" aria-labelledby="v02-vs-v03-title">
<h2 id="v02-vs-v03-title">What changed from v0.2.0 to v{D.WEAVON_VERSION}</h2>
<p class="prose">Weavon added Pandoc {D.PANDOC_VERSION} parity, CSS Paged Media PDF, mail merge, and Rust {D.MSRV}. Version {D.WEAVON_VERSION} adds Word to PDF with open Office fonts, <code>weavon setup pandoc</code>, <code>--max-memory</code>, <code>weavon mcp --max-input</code>, formula fallback events in <code>weavon audit</code>, and terminal progress.</p>
<details class="fold"><summary>Feature, fix, and platform changes</summary>
{table("bench-v02-v03-changes", f"Side-by-side feature, parity, fix, and platform changes between Weavon v0.2.0 and v{D.WEAVON_VERSION}.", [("Area", False), ("Weavon 0.2.0", False), (f"Weavon {D.WEAVON_VERSION}", False)], v02_v03_change_rows)}
</details>
</section>
<section id="corpus" aria-labelledby="corpus-title">
<h2 id="corpus-title">Real-document corpus</h2>
{table("bench-corpus", f"The real-document corpus of {D.CORPUS['documents']} documents and {D.CORPUS['formats']} output formats, with {D.CORPUS['total']} conversions in each pass.", [("Mode", False), ("Jobs", True), ("Program", False), ("CPU seconds", True), ("Elapsed wall seconds", True), ("Documents per second", True), ("Max peak MiB", True), ("Equal outputs", True)], corpus_rows)}
<details class="fold"><summary>How the corpus counts errors</summary>
<p class="prose small muted">{escape(rel["corpusNote"])}</p>
</details>
</section>
<section id="size" aria-labelledby="size-title">
<h2 id="size-title">Program and bundle size</h2>
{tiles}
<p class="prose small muted">The published v{release_version} release binaries across all {D.RELEASE_TARGETS} targets range from {min(release_mb):.2f} MB to {max(release_mb):.2f} MB, with compressed downloads from {min(archive_mb):.2f} MB to {max(archive_mb):.2f} MB.</p>
<details class="fold"><summary>Exact sizes</summary>
{table("bench-size", "Size of the release binaries that the benchmark compares.", [("Build", False), ("Bytes", True), ("MiB", True)], size_rows)}
<p class="prose">The published macOS ARM64 v{D.RELEASE_BINARY_VERSION} release binary is {fmt_int(weavon_size["bytes"])} bytes ({weavon_size["bytes"] / 1e6:.2f} MB, {weavon_size["mib"]:.2f} MiB) and links only <code>/usr/lib/libSystem.B.dylib</code> on macOS.</p>
{table("bench-platforms", f"Published v{release_version} release binary and archive sizes across all {D.RELEASE_TARGETS} supported targets.", [("Platform", False), ("Target", False), ("Stripped binary", True), ("Archive download", True)], release_rows)}
{table("bench-wasm", f"Weavon {D.MEASURED_VERSION} WebAssembly bundles (core Markdown and HTML, plus PDF).", [("Bundle", False), ("Raw bytes", True), ("gzip -9 bytes", True)], wasm_rows)}
<p class="prose">With the pdf feature, the v{D.MEASURED_VERSION} WebAssembly bundle is {wasm_pdf["gzipBytes"] / 2**20:.2f} MiB gzipped. In {escape(D.WASM_SPEED["runtime"])}, the <code>dist</code> module converts {D.WASM_SPEED["inputBytes"] / 1000:.0f} KB of Markdown to HTML in {D.WASM_SPEED["mdMs"]:.2f} ms ({D.WASM_SPEED["cmMs"]:.2f} ms for CommonMark), as the median of {m["wasmRuns"]} runs.</p>
</details>
</section>
<section id="pdf-engines" aria-labelledby="pdf-engines-title">
<h2 id="pdf-engines-title">Embedded PDF vs Typst and Tectonic</h2>
<p class="prose">On an 8-section Markdown report, embedded PDF in Weavon {D.MEASURED_VERSION} takes {fmt_ms(pdf_report["weavon-embedded"]["medianMs"])} ({pdf_report["weavon-embedded"]["peakMemoryMiB"]:.1f} MiB). Pandoc {D.PANDOC_VERSION} with Typst takes {fmt_ms(pdf_report["pandoc-typst"]["medianMs"])}, and Pandoc {D.PANDOC_VERSION} with Tectonic takes {fmt_ms(pdf_report["pandoc-tectonic"]["medianMs"])}.</p>
{table("bench-pdf-runtime", f"Median wall time and peak memory on {escape(pdf_m['date'])}.", [("Workload", False), ("Engine", False), ("Median wall", True), ("Peak memory", True), ("Output", True)], pdf_runtime_rows)}
<details class="fold"><summary>Footprint and method</summary>
{table("bench-pdf-footprint", "Binary sizes and external engines of each PDF tool.", [("Tool", False), ("Version", False), ("Binary size", True), ("External engines", True), ("Shared libraries", True)], pdf_footprint_rows)}
<ul class="prose small muted"><li>Measured on {escape(pdf_m["date"])} on {escape(pdf_m["machine"])}.</li><li>Each number is the median of {pdf_m["pdfRuns"]} interleaved runs after {pdf_m["pdfWarmup"]} warm-up runs.</li><li>Native Typst and Tectonic compile their own source files. Weavon and Pandoc convert the same Markdown file.</li></ul>
</details>
</section>
<section id="release" aria-labelledby="release-title">
<h2 id="release-title">Historical release 0.1.0 CPU baseline</h2>
{table("bench-release-summary", f"Release 0.1.0 summary, {escape(rm['date'])}.", [("Measurement", False), ("Weavon", True), ("Pandoc", True), ("Weavon to Pandoc ratio", True)], summary_rows)}
<details class="fold"><summary>Each benchmark</summary>
<p class="prose">{escape(rm["load"])} Each benchmark has at least 15 timed runs of each program in alternating order. The input <code>doc-xN</code> repeats one Markdown section N times, and the tool reports a ratio with its 95% confidence interval only when the two outputs are equal.</p>
{table("bench-release", "Release 0.1.0 conversion benchmarks, with CPU time in ms and peak memory in MiB.", [("Benchmark", False), ("Input bytes", True), ("Weavon median CPU", True), ("Pandoc median CPU", True), ("Weavon to Pandoc ratio (95% CI)", True), ("Weavon peak MiB, median and max", True), ("Pandoc peak MiB, median and max", True), ("Equal output", False)], conv_rows)}
<ul class="prose small muted">{notes}</ul>
</details>
</section>
<section id="method" aria-labelledby="method-title">
<h2 id="method-title">Run the benchmarks yourself</h2>
{code_block(bench_cmd, "Benchmark commands")}
<p class="prose small muted">The workflow <code>.github/workflows/benchmarks.yml</code> runs the same suite on macOS, Linux, and Windows and uploads one result file for each platform.</p>
<noscript><p class="noscript-note">Every chart and table on this page is static HTML. JavaScript adds the metric tabs and the theme switch.</p></noscript>
</section>"""


def ledger(cells: list[tuple[str, str]], label: str) -> str:
    """A full-width row of monumental figures. Each cell is (value, caption)."""
    items = "".join(f'<div class="lg-cell"><dt>{escape(cap)}</dt><dd class="num">{value}</dd></div>' for value, cap in cells)
    return f'<section class="ledger" aria-label="{escape(label)}"><div class="container"><dl class="lg-grid">{items}</dl></div></section>'


def dashboard_lead(latest: dict) -> str:
    s = latest["summary"]

    def figure(label: str, value: str) -> str:
        return f'<div><dt>{escape(label)}</dt><dd class="num">{value}</dd></div>'

    def ratio(c: dict, key: str = "passing") -> str:
        return f'{fmt_int(c[key])} / {fmt_int(c["total"])}'

    figures = "".join(
        [
            figure("Input formats", ratio(s["inputFormats"])),
            figure("Output formats", ratio(s["outputFormats"])),
            figure("Extensions", ratio(s["extensions"])),
            figure("Options", ratio(s["options"])),
            figure("Pandoc test suite", ratio(s["pandocTestSuite"])),
            figure("Real documents", ratio(s["corpus"])),
            figure("Server matrix units", f'{fmt_int(s["server"]["matrixEqual"])} / {fmt_int(s["server"]["matrixTotal"])}'),
            figure("Lua API names", f'{s["lua"]["equal"]} / {s["lua"]["total"]}'),
        ]
    )
    return f"""<section class="ledger ledger-rings" id="summary" aria-labelledby="summary-title">
<div class="container">
<h2 class="sr-only" id="summary-title">Summary</h2>
<!--rings-->
<dl class="summary-figures">{figures}</dl>
<p class="summary-note">{escape(s["pandocTestSuite"]["note"])}</p>
</div>
</section>"""


def dashboard_body(latest: dict) -> str:
    def checks(entry: dict) -> str:
        if not entry["checks"]:
            return code_paths(entry.get("reason", ""))
        text = ", ".join(f'{c["kind"].replace("_", " ")} {fmt_int(c["passing"])} of {fmt_int(c["total"])}' for c in entry["checks"])
        return escape(text)

    def section(key: str, title: str, caption: str) -> str:
        rows = latest[key]
        body = []
        for entry in rows:
            slug, label = STATUS[entry["status"]]
            body.append(
                f'<tr data-status="{slug}"><th scope="row"><code>{escape(entry["name"])}</code></th>'
                f'<td class="status status-{slug}"><span class="st" aria-hidden="true"></span>{label}</td><td>{checks(entry)}</td></tr>'
            )
        return (
            f'<section id="{key}" class="matrix" aria-labelledby="{key}-title"><h2 id="{key}-title">{title}<span class="h-count num" data-count>{len(rows)}</span></h2>'
            f'<div class="table-scroll"><table id="table-{key}" data-filterable><caption class="sr-only">{caption}</caption>'
            f'<thead><tr><th scope="col">Name</th><th scope="col">Status</th><th scope="col">Units equal to Pandoc {D.PANDOC_VERSION}</th></tr></thead>'
            f'<tbody>{"".join(body)}</tbody></table></div></section>'
        )

    all_rows = [entry for key in ("inputFormats", "outputFormats", "extensions", "options") for entry in latest[key]]
    tally = {slug: sum(STATUS[e["status"]][0] == slug for e in all_rows) for slug in ("pass", "partial", "na")}
    status_seg = "".join(
        f'<button type="button" role="radio" aria-checked="{"true" if key == "all" else "false"}" data-v="{key}">{label}<span class="num">{count}</span></button>'
        for key, label, count in (("all", "All", len(all_rows)), ("pass", "Pass", tally["pass"]), ("partial", "Partial", tally["partial"]), ("na", "Not applicable", tally["na"]))
    )
    server = latest["summary"]["server"]
    server_rows = "".join(
        f'<li><code>{g["id"]}</code> covers {g["units"]} {"unit" if g["units"] == 1 else "units"}. {escape(g["reason"])}</li>'
        for g in server["deliberateGroups"]
    )
    diff_rows = [[inline(a), inline(b), inline(c)] for a, b, c in D.DIFFERENCES]
    return f"""<section id="filter" class="filter-bar" aria-labelledby="filter-title">
<h2 class="sr-only" id="filter-title">Filter the tables</h2>
<div class="filters">
<label class="search"><span class="sr-only">Name or text</span><svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4.2-4.2"/></svg><input id="filter-text" type="search" placeholder="Filter by name, docx" autocomplete="off" spellcheck="false"></label>
<div class="seg" role="radiogroup" aria-label="Status" id="filter-status">{status_seg}</div>
<p id="filter-count" class="filter-count num" aria-live="polite"></p>
</div>
<noscript><p class="noscript-note">The filter needs JavaScript. All tables below are complete static HTML.</p></noscript>
</section>
{section("inputFormats", "Input formats", f"Readers of Pandoc {D.PANDOC_VERSION} and their parity units.")}
{section("outputFormats", "Output formats", f"Writers of Pandoc {D.PANDOC_VERSION} and their parity units.")}
{section("extensions", "Extensions", f"Pandoc {D.PANDOC_VERSION} extensions and their parity units.")}
{section("options", "Options", "Command-line options and their parity units.")}
<section id="deliberate" aria-labelledby="deliberate-title">
<h2 id="deliberate-title">Deliberate differences</h2>
<ul class="prose ruled">{server_rows}</ul>
{table("table-differences", "Differences that a user can see, and what to do.", [("Area", False), ("Difference", False), ("What to do", False)], diff_rows)}
</section>"""


def bench_lead(bench: dict) -> str:
    """The benchmark report lead: the headline ledger and the inverted live race."""
    data = site_home.bench_data(bench)
    caps = facts_tokens()
    total = len(D.WALL_ROWS)
    cells = [
        (f'{max(speedups()):.1f}<i>×</i>', f"Peak speedup of Weavon {D.MEASURED_VERSION} over Pandoc {D.PANDOC_VERSION}"),
        (caps["weavon_mb"].replace(" MB", "<i>MB</i>"), f"Stripped v{D.RELEASE_BINARY_VERSION} binary"),
        (f'{caps["rss_max"]}<i>×</i>', "Lower peak memory"),
        (f'{total}<i>/</i>{total}', "Byte-equal workloads"),
    ]
    index = next(i for i, case in enumerate(data["cases"]) if case["k"] == site_home.DEFAULT_CASE)
    case = data["cases"][index]
    items = "".join(
        f'<li><button type="button" role="radio" aria-checked="{"true" if i == index else "false"}" tabindex="{0 if i == index else -1}" data-i="{i}">'
        f'<span>{c["k"]}</span><span class="num">{c["x"]:.1f}×</span></button></li>'
        for i, c in enumerate(data["cases"])
    )
    times = [row[0] if row else None for row in case["r"]]
    longest = max(t for t in times if t is not None)
    lanes = []
    for (key, flag), tool, value in zip(site_home.LANES, data["tools"], times):
        klass = "rl" + (f" {flag}" if flag else "") + (" na" if value is None else "")
        scale = 0 if value is None else max(0.008, value / longest)
        shown = "n/a" if value is None else f"{value:,.2f} ms"
        lanes.append(
            f'<div class="{klass}" style="--s:{scale:.4f}"><div class="rl-n">{key}<small class="num">{tool["v"]}</small></div>'
            f'<div class="rl-track"><span class="rl-bar"></span></div><div class="rl-val num">{shown}</div></div>'
        )
    metric = "".join(
        f'<button type="button" role="radio" aria-checked="{"true" if k == "time" else "false"}" tabindex="{0 if k == "time" else -1}" data-k="{k}">{k}</button>'
        for k in ("time", "rss", "size")
    )
    payload = escape(json.dumps(data, separators=(",", ":")), quote=True)
    return f"""{ledger(cells, "Headline results")}
<section class="inv slab race-band" id="race" aria-labelledby="race-title" data-race="{payload}">
<div class="container">
<div class="race-head">
<h2 class="race-h" id="race-title">race</h2>
<p class="race-date num">{escape(bench["measuredDate"])} · Weavon {bench["weavonVersion"]} · Pandoc {bench["pandocVersion"]}</p>
<div class="race-ctl"><div class="seg" role="radiogroup" aria-label="Metric">{metric}</div>
<button class="race-replay" id="raceReplay" type="button">{site_home.REPLAY_SVG}<span>replay</span></button></div>
</div>
<div class="race-grid">
<ul class="race-wl" role="radiogroup" aria-label="Workload">{items}</ul>
<div class="race-main">
<p class="race-ro"><b class="num" id="raceRo">{case["x"]:.1f}×</b><span id="raceLbl">faster than pandoc</span></p>
<div class="race-lanes">{"".join(lanes)}</div>
</div>
</div>
</div>
</section>"""


ARROW_SVG = '<svg class="io-arrow" viewBox="0 0 28 12" aria-hidden="true"><path d="M1 6h24M20 1.5 25.5 6 20 10.5"/></svg>'


def playground_main() -> str:
    tabs = [("convert", "Convert"), ("diff", "Diff"), ("chunk", "Chunk"), ("lint", "Lint"), ("sniff", "Sniff")]
    tab_html = "".join(
        f'<button type="button" role="tab" id="pg-tab-{key}" data-mode="{key}" aria-controls="pg-opt-{key}" aria-selected="{"true" if index == 0 else "false"}">{label}</button>'
        for index, (key, label) in enumerate(tabs)
    )
    chevron = icons.icon("chevron", "icon select-chevron")
    return f"""<div class="studio" id="playground">
<header class="container studio-head">
<h1 class="studio-h1">{site_copy.PLAYGROUND["h1"]}</h1>
<div class="tab-list studio-modes" role="tablist" id="pg-modes" aria-label="Operation">{tab_html}</div>
</header>
<noscript><div class="container"><p class="noscript-note">The playground needs JavaScript and WebAssembly. <a href="./install.html">Install Weavon</a> to run the same conversions on the command line, or read the <a href="./dashboard.html">compatibility report</a>.</p></div></noscript>
<div class="container tool">
<div class="tool-controls">
<div class="toolbar">
<label class="field field-inline"><span>Example</span><span class="select-wrap"><select id="pg-preset"><option value="0">Report with math and a table</option><option value="1">Task list and code (GFM)</option><option value="2">Web page to clean Markdown</option><option value="3">Report as PDF 1.7</option><option value="4">Pandoc JSON tree</option></select>{chevron}</span></label>
<div class="options" role="tabpanel" id="pg-opt-convert" aria-labelledby="pg-tab-convert">
<div class="io-bar">
<label class="field field-inline"><span class="sr-only">From</span><span class="select-wrap"><select id="pg-from" aria-label="From">
<option value="markdown">Pandoc Markdown</option><option value="commonmark">CommonMark</option><option value="gfm">GitHub Markdown</option><option value="commonmark_x">CommonMark with extensions</option><option value="html">HTML</option><option value="json">Pandoc JSON</option><option value="pdf" data-native="true">PDF (open a file)</option><option value="auto" data-native="true">Detect the format</option>
</select>{chevron}</span></label>
{ARROW_SVG}
<label class="field field-inline"><span class="sr-only">To</span><span class="select-wrap"><select id="pg-to" aria-label="To">
<option value="html">HTML (MathML)</option><option value="html-svg" data-native="true">HTML with SVG math</option><option value="markdown">Pandoc Markdown</option><option value="commonmark">CommonMark</option><option value="gfm">GitHub Markdown</option><option value="plain">Plain text</option><option value="json">Pandoc JSON</option><option value="pdf" data-native="true">PDF 1.7</option>
</select>{chevron}</span></label>
</div>
<label class="check"><input id="pg-standalone" type="checkbox"> Standalone</label>
<label class="check"><input id="pg-main" type="checkbox" data-native="true"> Main content only</label>
<label class="check"><input id="pg-compat" type="checkbox" aria-describedby="pg-compat-hint"> Pandoc {D.PANDOC_VERSION} compat</label>
</div>
<div class="options" role="tabpanel" id="pg-opt-diff" aria-labelledby="pg-tab-diff" data-init-hidden>
<label class="field field-inline"><span>Output</span><span class="select-wrap"><select id="pg-diff-to"><option value="html">HTML with ins and del</option><option value="criticmarkup">CriticMarkup</option><option value="markdown">Markdown</option><option value="json">JSON</option><option value="pdf">PDF redline</option></select>{chevron}</span></label>
</div>
<div class="options" role="tabpanel" id="pg-opt-chunk" aria-labelledby="pg-tab-chunk" data-init-hidden>
<label class="field field-inline"><span>Max tokens</span><input id="pg-max-tokens" type="number" min="8" max="8192" value="512"></label>
<label class="field field-inline"><span>Overlap</span><input id="pg-overlap" type="number" min="0" max="4096" value="0"></label>
</div>
<div class="options" role="tabpanel" id="pg-opt-lint" aria-labelledby="pg-tab-lint" data-init-hidden>
<label class="field field-inline"><span>Format</span><span class="select-wrap"><select id="pg-lint-format"><option value="human">Human</option><option value="sarif">SARIF 2.1.0</option><option value="json">JSON</option></select>{chevron}</span></label>
</div>
<div class="options" role="tabpanel" id="pg-opt-sniff" aria-labelledby="pg-tab-sniff" data-init-hidden></div>
<div class="toolbar-end">
<p id="pg-status" class="tool-status" role="status" aria-live="polite">The playground needs JavaScript.</p>
<label class="check"><input id="pg-auto" type="checkbox" checked> Auto</label>
<button id="pg-run" class="button btn-primary" type="button" disabled aria-keyshortcuts="Control+Enter Meta+Enter">Run</button>
</div>
</div>
<p id="pg-compat-hint" class="tool-hint" role="note" hidden>Pandoc {D.PANDOC_VERSION} compat disables native options such as PDF 1.7 output and PDF input. Uncheck it to run the embedded PDF engine in WebAssembly.</p>
</div>
<div class="panes">
<section class="pane" id="pg-pane-single" aria-labelledby="pg-input-title">
<div class="pane-head"><h2 id="pg-input-title">Input</h2>
<div class="pane-actions">
<button type="button" class="pane-button" id="pg-open">Open file</button>
<button type="button" class="pane-button" id="pg-clear">Clear</button>
<input id="pg-file" type="file" accept=".md,.markdown,.html,.htm,.json,.txt,.pdf" hidden>
</div></div>
<div class="drop-zone" data-drop="pg-input"><textarea id="pg-input" class="code" spellcheck="false" aria-labelledby="pg-input-title" placeholder="Type or drop a file here"></textarea></div>
</section>
<section class="pane" id="pg-pane-pair" aria-labelledby="pg-pair-title" hidden>
<div class="pane-head"><h2 id="pg-pair-title">Old and new</h2></div>
<div class="pane-split">
<div class="drop-zone" data-drop="pg-old"><textarea id="pg-old" class="code" spellcheck="false" aria-label="Old document"></textarea></div>
<div class="drop-zone" data-drop="pg-new"><textarea id="pg-new" class="code" spellcheck="false" aria-label="New document"></textarea></div>
</div>
</section>
<section class="pane" id="pg-pane-output" aria-labelledby="pg-output-title">
<div class="pane-head"><h2 id="pg-output-title">Output</h2>
<div class="tab-list" role="tablist" id="pg-views" aria-label="Output view" hidden><button type="button" role="tab" id="pg-view-source" aria-controls="pg-out-source" aria-selected="true">Source</button><button type="button" role="tab" id="pg-view-preview" aria-controls="pg-out-preview" aria-selected="false">Preview</button></div>
<div class="pane-actions">
<button type="button" class="pane-button" id="pg-swap" hidden>Swap</button>
<button type="button" class="pane-button" id="pg-copy" disabled><span class="copy-label">Copy</span></button>
<a id="pg-download" class="pane-button" download="weavon-output.html" href="#" aria-disabled="true">Download</a>
</div></div>
<div class="output-body">
<div role="tabpanel" id="pg-out-source" aria-labelledby="pg-view-source"><pre><code id="pg-code"></code></pre></div>
<div role="tabpanel" id="pg-out-preview" aria-labelledby="pg-view-preview" data-init-hidden>
<iframe id="pg-frame-html" title="HTML preview" sandbox="" hidden></iframe>
<iframe id="pg-frame-pdf" title="PDF preview" hidden></iframe>
</div>
</div>
<p class="pane-foot"><span id="pg-meta" class="meta" aria-live="polite"></span></p>
</section>
</div>
</div>
</div>"""


def render_index(bench: dict) -> str:
    """The homepage: hero deck, benchmark race, live WebAssembly converter, spec, install, and colophon."""
    spec = site_copy.INDEX
    graph = [organization(), website(), software()]
    main = site_home.home_main(facts_tokens(), bench)
    return (
        head("index.html", spec["title"], spec["description"], "website", graph, ["home.js"], styles=("styles.css", "home.css"), fonts=("instrument-sans-latin.woff2",))
        + '\n<body class="home">\n'
        + header("index.html")
        + f'\n<main id="main">\n{main}\n</main>\n'
        + footer(site_home.colophon())
        + "\n"
        + site_home.home_extras()
        + "\n"
        + palette()
        + "\n</body>\n</html>\n"
    )


def render_benchmarks(data: dict) -> str:
    spec = dict(site_copy.BENCHMARKS)
    spec["body"] = benchmarks_body(data)
    spec["lead"] = bench_lead(data)
    spec["scripts"] = ["bench.js"]
    spec["toc"] = {"wall-time": "Wall time", "platforms": "Platforms", "v02-vs-v03": "What changed", "corpus": "Real documents", "size": "Binary size", "pdf-engines": "PDF engines", "release": "Release 0.1.0", "method": "Reproduce"}
    spec["dataset"] = dataset(
        "benchmarks.html",
        f"Weavon {D.MEASURED_VERSION} benchmarks against Pandoc {D.PANDOC_VERSION}",
        f"Median wall time, peak memory, binary size, and WebAssembly bundle size of Weavon {D.MEASURED_VERSION} against Pandoc {D.PANDOC_VERSION} on GitHub Actions runners for macOS, Linux, and Windows.",
        [f"data/benchmarks-{D.MEASURED_VERSION}.json"],
        ["median wall time", "CPU time", "peak resident set size", "binary size", "gzip bundle size"],
    )
    return render_article("benchmarks.html", spec)


def render_dashboard(latest: dict) -> str:
    spec = dict(site_copy.DASHBOARD)
    spec["body"] = dashboard_body(latest)
    spec["lead"] = fill(dashboard_lead(latest))
    spec["dataset"] = dataset(
        "dashboard.html",
        f"Weavon compatibility report for Pandoc {D.PANDOC_VERSION}",
        f"The parity status of each Pandoc {D.PANDOC_VERSION} input format, output format, extension, and option in Weavon, with conformance, test suite, corpus, and server results.",
        ["data/latest.json"],
        ["conformance units", "input formats", "output formats", "extensions", "options"],
    )
    return render_article("dashboard.html", spec)


def render_proof() -> str:
    spec = site_proof.page(ROOT)
    spec["dataset"] = dataset(
        "proof.html",
        f"Weavon {D.WEAVON_VERSION} proof receipts",
        "Each number of the Weavon proof page with the repository file and the JSON pointer that hold it, and the status of each check.",
        ["data/proof.json"],
        ["conformance units", "median wall time", "peak resident set size", "check status"],
    )
    page = render_article("proof.html", spec)
    problems = site_proof.check_receipts(page, ROOT)
    if problems:
        raise SystemExit("site/proof.html has numbers without proof:\n  " + "\n  ".join(problems))
    return page


def render_playground() -> str:
    spec = dict(site_copy.PLAYGROUND)
    spec["main"] = playground_main()
    spec["body_class"] = "tool-page"
    spec["webapp"] = {
        "@type": "WebApplication",
        "@id": f"{ORIGIN}playground.html#app",
        "name": "Weavon playground",
        "url": f"{ORIGIN}playground.html",
        "description": spec["description"],
        "applicationCategory": "DeveloperApplication",
        "operatingSystem": "Any",
        "browserRequirements": "Requires JavaScript and WebAssembly.",
        "softwareVersion": D.WEAVON_VERSION,
        "isAccessibleForFree": True,
        "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"},
        "publisher": {"@id": ORG_ID},
        "isBasedOn": {"@id": SOFTWARE_ID},
    }
    return render_article("playground.html", spec)


def render_embedded_pdf() -> str:
    spec = dict(site_copy.EMBEDDED_PDF)
    spec["software"] = {
        "@type": "SoftwareApplication",
        "@id": f"{ORIGIN}embedded-pdf.html#engine",
        "name": "Weavon embedded PDF engine",
        "description": "A PDF 1.7, PDF/A-2u, and PDF/UA-1 writer in pure Rust inside Weavon with bundled Croscore fonts, presets, and SVG vectors.",
        "applicationCategory": "DeveloperApplication",
        "operatingSystem": "macOS, Linux, Windows",
        "softwareVersion": D.WEAVON_VERSION,
        "license": LICENSES,
        "isAccessibleForFree": True,
        "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"},
        "isPartOf": {"@id": SOFTWARE_ID},
        "publisher": {"@id": ORG_ID},
    }
    return render_article("embedded-pdf.html", spec)


def render_404() -> str:
    links = "".join(
        f'<li><a href="{href}"><span>{label}</span>{icons.icon("arrow")}</a></li>' for href, label in FOOTER_PRODUCT
    )
    copy = site_copy.NOT_FOUND
    main = f"""<div class="container not-found">
<div class="nf-code" aria-hidden="true"><span>4</span><span class="nf-o">0</span><span>4</span></div>
<h1>{copy["h1"]}</h1>
<ul class="nf-list">{links}</ul>
</div>"""
    return (
        head("404.html", copy["title"], copy["description"], "website", None, [], robots="noindex,follow", base="/")
        + '\n<body class="doc-page nf-page">\n'
        + header("404.html")
        + f'\n<main id="main">\n{main}\n</main>\n'
        + footer()
        + "\n"
        + floating_nav("404.html")
        + "\n"
        + palette()
        + "\n</body>\n</html>\n"
    )


# --------------------------------------------------------------------------
# Crawler and feed files


PAGES = [
    "index.html",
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
    "benchmarks.html",
    "install.html",
    "playground.html",
    "dashboard.html",
    "proof.html",
]

CRAWLERS = [
    "Googlebot", "Bingbot", "DuckDuckBot", "DuckAssistBot", "Applebot", "Applebot-Extended", "OAI-SearchBot", "GPTBot",
    "ChatGPT-User", "ClaudeBot", "Claude-SearchBot", "Claude-User", "PerplexityBot", "Perplexity-User", "Google-Extended",
    "Meta-ExternalAgent", "Amazonbot", "YouBot", "MistralAI-User", "Cohere-ai", "Bravebot", "KagiBot", "ExaBot",
    "PhindBot", "TavilyBot",
]


def robots_txt() -> str:
    lines = [
        "# Weavon website (https://weavon.org). All crawlers and AI agents may read every page.",
        f"# The short reference for language models is at {ORIGIN}llms.txt",
        f"# The full reference in one file is at {ORIGIN}llms-full.txt",
        f"# The release feed is at {ORIGIN}feed.xml",
        "",
        "User-agent: *",
        "Allow: /",
        "",
    ]
    for bot in CRAWLERS:
        lines += [f"User-agent: {bot}", "Allow: /", ""]
    lines.append(f"Sitemap: {ORIGIN}sitemap.xml")
    return "\n".join(lines) + "\n"


def sitemap_xml() -> str:
    urls = "".join(
        f"  <url>\n    <loc>{canonical(page)}</loc>\n    <lastmod>{D.SITE_DATE}</lastmod>\n  </url>\n" for page in PAGES
    )
    return f'<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n{urls}</urlset>\n'


# facts:history-start
# Earlier feed entries. Their text stays as it was on the day of publication.
FEED_HISTORY = f"""  <entry>
    <title>Weavon 0.3.0</title>
    <id>{ORIGIN}#release-0.3.0</id>
    <link rel="alternate" type="text/html" href="{ORIGIN}"/>
    <updated>2026-12-07T00:00:00Z</updated>
    <published>2026-12-07T00:00:00Z</published>
    <summary>{escape("Weavon 0.3.0 is an independent Pandoc 3.14 compatible converter in Rust. 66,073 of 66,119 conformance units match Pandoc 3.14, the stripped binary shrinks to 9.00 MB, and quiet Apple M1 medians run 24.0 to 119.0 times faster. Version 0.3.0 adds CSS Paged Media and built-in structural compliance checks to embedded PDF, live Word fields, Notion (-f notion), Confluence (-f confluence), and Google Docs (-f html) import, x_charts, weavon merge, weavon audit, cancellation in the bindings, crates.io packages, and static Linux musl binaries.")}</summary>
  </entry>
  <entry>
    <title>Weavon website refresh for 0.3.0</title>
    <id>{ORIGIN}#site-2026-12-07</id>
    <link rel="alternate" type="text/html" href="{ORIGIN}benchmarks.html"/>
    <updated>2026-12-07T00:00:00Z</updated>
    <published>2026-12-07T00:00:00Z</published>
    <summary>{escape("The weavon.org pages now show the Weavon 0.3.0 results against Pandoc 3.14. The 11-workload Carta and ferrodoc comparison keeps its 2026-12-04 labels, and a new Ideas link opens GitHub Discussions.")}</summary>
  </entry>
  <entry>
    <title>Weavon 0.2.0</title>
    <id>{ORIGIN}#release-0.2.0</id>
    <link rel="alternate" type="text/html" href="{ORIGIN}"/>
    <updated>2026-12-04T00:00:00Z</updated>
    <published>2026-12-04T00:00:00Z</published>
    <summary>{escape("Weavon 0.2.0 is an independent Pandoc 3.13 compatible converter in Rust. 65,891 of 65,937 conformance units match Pandoc 3.13, the stripped binary shrinks to 9.26 MB, and quiet Apple Silicon medians run 15.3 to 49.7 times faster. Version 0.2.0 adds embedded PDF presets and Croscore fonts, lossless DOCX and PPTX round-trip, sandboxed WASM filters, Python ctypes wheels (optional PyO3), Node.js WebAssembly (optional N-API), weavon mcp, weavon lsp, weavon preview, weavon extract, and weavon redact.")}</summary>
  </entry>
  <entry>
    <title>Weavon website on weavon.org</title>
    <id>{ORIGIN}#site-2026-12-04</id>
    <link rel="alternate" type="text/html" href="{ORIGIN}playground.html"/>
    <updated>2026-12-04T00:00:00Z</updated>
    <published>2026-12-04T00:00:00Z</published>
    <summary>{escape("Weavon now lives at weavon.org with an embedded browser WebAssembly workbench, light and dark themes, 11-workload v0.2.0 benchmarks, and eight new comparison and protocol guides.")}</summary>
  </entry>
"""
# facts:history-end


def feed_xml() -> str:
    t = facts_tokens()
    entry_text = (
        f"Weavon {D.WEAVON_VERSION} is an independent Pandoc {D.PANDOC_VERSION} compatible converter in Rust. "
        f"{t['units_pass']} of {t['units_total']} conformance units match Pandoc {D.PANDOC_VERSION}. "
        f"Version {D.WEAVON_VERSION} adds Word to PDF conversion with open substitutes for the Office fonts, weavon setup pandoc, "
        "--max-memory, weavon mcp --max-input, one weavon audit event for each formula that the PDF engine cannot typeset, "
        "terminal progress, and security fixes. "
        f"The size and speed figures are v{D.MEASURED_VERSION} measurements. The macOS ARM64 v{D.RELEASE_BINARY_VERSION} release binary is {t['weavon_mb']}, "
        f"and v{D.MEASURED_VERSION} medians on {D.WALL_METHOD['where']} run {t['speed_span']} faster."
    )
    return f"""<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Weavon releases</title>
  <subtitle>Releases and measurements of Weavon, a Pandoc {D.PANDOC_VERSION} compatible document converter in Rust.</subtitle>
  <id>{ORIGIN}</id>
  <link rel="self" type="application/atom+xml" href="{ORIGIN}feed.xml"/>
  <link rel="alternate" type="text/html" href="{ORIGIN}"/>
  <updated>{D.SITE_DATE}T00:00:00Z</updated>
  <author><name>Weavon</name><uri>{REPO}</uri></author>
  <icon>{ORIGIN}assets/favicon.svg</icon>
  <rights>MIT OR Apache-2.0</rights>
  <entry>
    <title>Weavon {D.WEAVON_VERSION}</title>
    <id>{ORIGIN}#release-{D.WEAVON_VERSION}</id>
    <link rel="alternate" type="text/html" href="{ORIGIN}"/>
    <updated>{D.RELEASE_DATE}T00:00:00Z</updated>
    <published>{D.RELEASE_DATE}T00:00:00Z</published>
    <summary>{escape(entry_text)}</summary>
  </entry>
{FEED_HISTORY}</feed>
"""


def manifest() -> str:
    return dump(
        {
            "name": "Weavon",
            "short_name": "Weavon",
            "description": site_copy.INDEX["description"],
            "start_url": "./",
            "scope": "./",
            "display": "standalone",
            "background_color": "#fafafa",
            "theme_color": "#fafafa",
            "icons": [
                {"src": "./assets/favicon.svg", "sizes": "any", "type": "image/svg+xml", "purpose": "any"},
                {"src": "./assets/weavon-avatar.png", "sizes": "512x512", "type": "image/png", "purpose": "any maskable"},
            ],
        }
    )


def hosted_installer(name: str) -> bytes:
    """Normalizes installer host URLs to https://weavon.org without mutating repository root files."""
    text = (ROOT / name).read_text(encoding="utf-8")
    text = text.replace("https://weavon.github.io/weavon", SITE_URL)
    return text.encode("utf-8")


# --------------------------------------------------------------------------
# Main


def outputs() -> dict[str, str | bytes]:
    global _ACTIVE_REPO
    repo = D.load_repo_facts(ROOT)
    _ACTIVE_REPO = repo
    try:
        return _render_outputs(repo)
    finally:
        _ACTIVE_REPO = None


def _render_outputs(repo: dict) -> dict[str, str | bytes]:
    latest = latest_json(repo)
    bench = benchmarks_json()
    proof = render_proof()
    files: dict[str, str | bytes] = {
        "CNAME": "weavon.org\n",
        "index.html": render_index(bench),
        "benchmarks.html": render_benchmarks(bench),
        "dashboard.html": render_dashboard(latest),
        "proof.html": proof,
        "playground.html": render_playground(),
        "embedded-pdf.html": render_embedded_pdf(),
        "404.html": render_404(),
    }
    for page, spec in site_copy.ARTICLES.items():
        if page == "install.html":
            extra = [
                ("pip", "pip", site_copy.PYTHON_INSTALL, "", None, None),
                ("npm", "npm", site_copy.NODE_INSTALL, "", None, None),
                ("docker", "Docker", site_copy.DOCKER_RUN, "", None, None),
            ]
            spec = {**spec, "widget": [*site_copy.INSTALL_TABS, *extra], "chapters": INSTALL_CHAPTERS}
        files[page] = render_article(page, spec)
    files.update(
        {
            "data/latest.json": dump(latest),
            f"data/benchmarks-{D.MEASURED_VERSION}.json": dump(bench),
            "data/facts.json": dump(facts_json(repo)),
            "data/dashboard.schema.json": dump(dashboard_schema()),
            "data/proof.json": dump(site_proof.proof_data(proof, ROOT)),
            "data/proof.schema.json": dump(site_proof.RECEIPT_SCHEMA),
            "llms.txt": fill(site_copy.LLMS_TXT),
            "llms-full.txt": fill(site_copy.llms_full(latest, bench)),
            "robots.txt": robots_txt(),
            "sitemap.xml": sitemap_xml(),
            "feed.xml": feed_xml(),
            "manifest.webmanifest": manifest(),
            f"{INDEXNOW_KEY}.txt": INDEXNOW_KEY,
            GSC_FILE: f"google-site-verification: {GSC_FILE}",
            "assets/favicon.svg": brand.favicon_svg(),
            "assets/weavon-mark.svg": brand.origami_svg(brand.MONO_INK),
            "assets/weavon-mark-dark.svg": brand.origami_svg(brand.MONO_PAPER),
            "assets/weavon-mascot.svg": brand.origami_themed_svg(),
            "assets/weave-field.svg": field_svg("#fafafa", "#080808"),
            "assets/weave-field-light.svg": field_svg("#080808", "#fafafa"),
            "assets/og-card.svg": og_svg(),
            "wasm/weavon.mjs": (ROOT / "crates/weavon-wasm/js/weavon.mjs").read_bytes(),
        }
    )
    for name in INSTALLERS:
        if (ROOT / name).is_file():
            files[name] = hosted_installer(name)
    missing = set(PAGES) - files.keys()
    if missing:
        raise SystemExit(f"pages without a renderer: {sorted(missing)}")
    return files


def repo_outputs() -> dict[str, str]:
    """Returns the brand marks in `assets/` at the repository root."""
    return {
        "weavon-logo.svg": brand.origami_logo_svg("#0b0b0b", "#fbfbfb", "#e4e4e4"),
        "weavon-logo-dark.svg": brand.origami_logo_svg("#fafafa", "#0b0b0b", "#262626"),
        "weavon-avatar.svg": brand.origami_avatar_svg(),
    }


SVG_STAMP = b"weavon-svg-sha256"


def render_png(svg: Path, out: Path, width: int, height: int) -> None:
    if not Path(CHROME).exists():
        raise SystemExit(f"Chrome is not at {CHROME}")
    with tempfile.TemporaryDirectory() as folder:
        page = Path(folder) / "page.html"
        page.write_text(
            f"<!doctype html><meta charset=utf-8><style>html,body{{margin:0;width:{width}px;height:{height}px;overflow:hidden;background:transparent}}"
            "svg{display:block}</style>" + svg.read_text(encoding="utf-8"),
            encoding="utf-8",
        )
        shot = Path(folder) / "shot.png"
        subprocess.run(
            [CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
             "--default-background-color=00000000", f"--window-size={width},{height}", f"--screenshot={shot}", page.as_uri()],
            capture_output=True,
        )
        if not shot.is_file():
            raise SystemExit(f"Chrome did not render {svg}")
        data = shot.read_bytes()
    text = SVG_STAMP + b"\0" + hashlib.sha256(svg.read_bytes()).hexdigest().encode("ascii")
    chunk = struct.pack(">I", len(text)) + b"tEXt" + text + struct.pack(">I", zlib.crc32(b"tEXt" + text))
    out.write_bytes(data[:33] + chunk + data[33:])


def png_stamp(path: Path) -> str | None:
    """Returns the SHA-256 of the SVG that `render_png` made the PNG from."""
    data = path.read_bytes() if path.is_file() else b""
    position = 8
    while position + 8 <= len(data):
        length, kind = struct.unpack(">I4s", data[position:position + 8])
        key, _, value = data[position + 8:position + 8 + length].partition(b"\0")
        if kind == b"tEXt" and key == SVG_STAMP:
            return value.decode("ascii")
        position += 12 + length
    return None


def render_pngs() -> None:
    render_png(SITE / "assets/og-card.svg", SITE / "assets/og-card.png", 1200, 630)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="exit 1 when a generated file differs or a repo fact is stale")
    parser.add_argument("--check-facts", action="store_true", help="check all tracked repository files against authoritative fact sources")
    parser.add_argument("--update-facts", action="store_true", help="rewrite all bound fact spans in tracked files from their sources")
    parser.add_argument("--require-recorded", action="store_true", help="fail when any result file still has measured_by='unrecorded run, replace' (for release gate)")
    parser.add_argument("--list-facts", action="store_true", help="list every place that states each fact")
    parser.add_argument("--fact", help="filter --list-facts output to one fact name")
    parser.add_argument("--root", type=Path, default=ROOT, help="repository root for --check-facts or --list-facts")
    parser.add_argument("--png", action="store_true", help="render site/assets/og-card.png with headless Chrome")
    args = parser.parse_args()
    if args.update_facts:
        return check_facts.main(["--root", str(args.root), "--rewrite"])
    if args.list_facts or args.check_facts:
        cli_args = ["--root", str(args.root)]
        if args.list_facts:
            cli_args.append("--list")
        if args.fact:
            cli_args += ["--fact", args.fact]
        if args.require_recorded:
            cli_args.append("--require-recorded")
        return check_facts.main(cli_args)
    stale = []
    site_files = outputs()
    targets = [(SITE, relative, content) for relative, content in site_files.items()]
    targets += [(ASSETS, relative, content) for relative, content in repo_outputs().items()]
    for base, relative, content in sorted(targets, key=lambda item: (str(item[0]), item[1])):
        path = base / relative
        data = content.encode("utf-8") if isinstance(content, str) else content
        if path.exists() and path.read_bytes() == data:
            continue
        if args.check:
            stale.append(str(path.relative_to(ROOT)))
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    for old in sorted((SITE / "data").glob("benchmarks-*.json")):
        if f"data/{old.name}" in site_files:
            continue
        if args.check:
            stale.append(f"{old.relative_to(ROOT)} (the data of a version that is no longer measured)")
        else:
            old.unlink()
    card = SITE / "assets/og-card.png"
    if png_stamp(card) != hashlib.sha256(site_files["assets/og-card.svg"].encode("utf-8")).hexdigest():
        if args.check:
            stale.append(f"{card.relative_to(ROOT)} (it needs Chrome)")
        else:
            args.png = True
    if stale:
        print("These files differ from the generator. Run tools/site/build_site.py:", *stale, sep="\n  ")
        return 1
    if args.check:
        cli_args = ["--root", str(args.root)]
        if args.require_recorded:
            cli_args.append("--require-recorded")
        rc = check_facts.main(cli_args)
        if rc != 0:
            return rc
    elif args.require_recorded:
        rc = check_facts.main(["--root", str(args.root), "--require-recorded"])
        if rc != 0:
            return rc
    if args.png:
        render_pngs()
    return 0


if __name__ == "__main__":
    sys.exit(main())
