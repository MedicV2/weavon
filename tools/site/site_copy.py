"""The page copy of the Weavon website.

`build_site.py` reads this module. In `answer`, `lede`, FAQ and step text,
`code` in backticks becomes a <code> element in the HTML and plain text in
the JSON-LD. `[[name]]` is a number that `build_site.py` derives from the
receipts. A HowTo step may have a `short` text for the page, and its full
`text` then goes only to the JSON-LD. Section bodies are HTML, and these
markers in a body become a component: `<!--panda-NAME-->`, `<!--icon-NAME-->`,
`<!--rings-->`, `<!--dropin-->`, `<!--compare-->`, `<!--compare-short-->`,
`<!--bars-->`, `<!--svg-efficiency-->`, `<!--svg-coverage-->`,
`<!--svg-speedup-->`, `<!--steps-->` and `<!--install-more-->`. The
homepage sections come from `build_site.py` directly.

The visible copy is short. A paragraph has at most two short sentences, and
cards, tiles, charts, and commands carry the rest. The complete facts stay in
the JSON-LD, `llms.txt`, `llms-full.txt`, and `data/`.

The visible copy follows one punctuation rule. Prose, headings, and labels
use periods, commas, and question marks, and no colons, semicolons, dashes,
or slashes between words. Code, commands, and URLs keep their own syntax.
"""

from __future__ import annotations

import site_data as D
from site_pages_v2 import build_v2_articles

V = D.WEAVON_VERSION
MV = D.MEASURED_VERSION
RB = D.RELEASE_BINARY_VERSION
P = D.PANDOC_VERSION
WHERE = D.WALL_METHOD["where"]
_SPEEDS = [pandoc / weavon for _, weavon, pandoc, _, _ in D.WALL_ROWS]
SPEED_X = f"{min(_SPEEDS):.1f}x to {max(_SPEEDS):.1f}x"
WEAVON_BYTES = D.BINARY_BYTES["weavon"]
WEAVON_MB = f"{WEAVON_BYTES / 1e6:.2f} MB"
UNITS_PCT = f"{100 * D.CONFORMANCE['passing'] / D.CONFORMANCE['total']:.2f}%"
WASM_CORE_RAW = f"{D.WASM_BUNDLES[0][1] / 2**20:.2f} MiB"
WASM_CORE_GZ = f"{D.WASM_BUNDLES[0][2] / 2**20:.2f} MiB"
WASM_CORE_GZ_BYTES = f"{D.WASM_BUNDLES[0][2]:,} bytes"
WASM_PDF_RAW = f"{D.WASM_BUNDLES[1][1] / 2**20:.2f} MiB"
WASM_PDF_GZ = f"{D.WASM_BUNDLES[1][2] / 2**20:.2f} MiB"
WASM_PDF_GZ_BYTES = f"{D.WASM_BUNDLES[1][2]:,} bytes"
WASM_DIST_GZ = f"{D.WASM_BUNDLES[2][2] / 2**20:.2f} MiB"
_WALL_BY_NAME = {name: (w_ms, p_ms, w_rss, p_rss) for name, w_ms, p_ms, w_rss, p_rss in D.WALL_ROWS}
_CM_W, _CM_P, _CM_WR, _CM_PR = _WALL_BY_NAME["CommonMark to JSON"]
_HTML_W, _HTML_P, _HTML_WR, _HTML_PR = _WALL_BY_NAME["HTML to JSON"]
_MD_W, _MD_P, _MD_WR, _MD_PR = _WALL_BY_NAME["Markdown to HTML"]
_MDN_W, _MDN_P, _MDN_WR, _MDN_PR = _WALL_BY_NAME["Markdown to HTML, no highlighting"]
_JH_W, _JH_P, _JH_WR, _JH_PR = _WALL_BY_NAME["JSON to HTML"]
_JL_W, _JL_P, _JL_WR, _JL_PR = _WALL_BY_NAME["JSON to LaTeX"]
_DOCX_W, _DOCX_P, _DOCX_WR, _DOCX_PR = _WALL_BY_NAME["DOCX (106 KB) to JSON"]
_REL_BIN_MB = [row[3] / 1e6 for row in D.RELEASE_BINARY_SIZES]
_REL_ARCH_MB = [row[5] / 1e6 for row in D.RELEASE_BINARY_SIZES]
RELEASE_BIN_RANGE = f"{min(_REL_BIN_MB):.2f} MB to {max(_REL_BIN_MB):.2f} MB"
RELEASE_ARCHIVE_RANGE = f"{min(_REL_ARCH_MB):.2f} MB to {max(_REL_ARCH_MB):.2f} MB"
_REL_PLAT_PARTS = [
    f"{row[3] / 1e6:.2f} MB on {row[0].replace(' (', ' ').replace(')', '')}"
    for row in D.RELEASE_BINARY_SIZES
]
RELEASE_PLATFORM_SUMMARY = ", ".join(_REL_PLAT_PARTS[:-1]) + f", and {_REL_PLAT_PARTS[-1]}"
COLD_W_RSS = f"{D.COLD_START['weavonRssMiB']:g} MiB"
COLD_P_RSS = f"{D.COLD_START['pandocRssMiB']:g} MiB"
_PDF_BY_KEY = {(wl, eng): (med, rss) for wl, _, eng, _, med, rss, _, _ in D.PDF_ENGINES_ROWS}
_PDF_W_MS, _PDF_W_RSS = _PDF_BY_KEY[("tech-report", "weavon-embedded")]
_PDF_T_MS, _PDF_T_RSS = _PDF_BY_KEY[("tech-report", "tectonic")]
_PDF_PT_MS, _PDF_PT_RSS = _PDF_BY_KEY[("tech-report", "pandoc-tectonic")]
_PDF_Y_MS, _PDF_Y_RSS = _PDF_BY_KEY[("tech-report", "typst")]
_PDF_PY_MS, _PDF_PY_RSS = _PDF_BY_KEY[("tech-report", "pandoc-typst")]
_PDF_T_VER = D.PDF_ENGINES_TOOLS["tectonic"][0]
_PDF_Y_VER = D.PDF_ENGINES_TOOLS["typst"][0].split(" (")[0]


def _code(text: str) -> str:
    """Turns `code` spans of a data string into <code> elements."""
    parts = text.split("`")
    return "".join(f"<code>{part}</code>" if index % 2 else part for index, part in enumerate(parts))


def _tiles(items: list[tuple]) -> str:
    """Stat tiles of (icon, value, label) or (icon, value, label, count_attrs)."""
    cells = []
    for index, item in enumerate(items):
        glyph, value, label = item[0], item[1], item[2]
        attrs = f" {item[3]}" if len(item) > 3 and item[3] else ""
        cells.append(
            f'<li style="--i:{index}"><!--icon-{glyph}-->'
            f'<strong class="metric-value"{attrs}>{value}</strong>'
            f'<span class="metric-label">{_code(label)}</span></li>'
        )
    return f'<ul class="metrics">{"".join(cells)}</ul>'


def _cards(items: list[tuple], klass: str = "features features-compact") -> str:
    """Cards of (icon, title, snippet or None, sentence, link or None)."""
    cells = []
    for index, (glyph, title, snippet, text, href) in enumerate(items):
        heading = f'<a href="{href}">{title}</a>' if href else title
        code = f'<p class="snippet"><code>{snippet}</code></p>' if snippet else ""
        cells.append(f'<li style="--i:{index}"><!--icon-{glyph}--><h3>{heading}</h3>{code}<p>{_code(text)}</p></li>')
    return f'<ul class="{klass}">{"".join(cells)}</ul>'


def _checks(items: list[str]) -> str:
    """A grid of short facts, each with a check mark."""
    cells = "".join(
        f'<li style="--i:{index}"><!--icon-equal-ok--><span>{_code(item)}</span></li>'
        for index, item in enumerate(items)
    )
    return f'<ul class="checks">{cells}</ul>'


def _cmds(items: list[tuple[str, str]]) -> str:
    """Commands or options, each with one short sentence."""
    cells = "".join(
        f'<div style="--i:{index}"><dt><code>{name}</code></dt><dd>{_code(text)}</dd></div>'
        for index, (name, text) in enumerate(items)
    )
    return f'<dl class="cmds">{cells}</dl>'


def _swap(before: tuple[str, str], after: tuple[str, str]) -> str:
    """A before and after pair of command blocks."""
    cells = "".join(
        f'<figure class="swap-{key}"><figcaption>{label}</figcaption><pre><code>{code}</code></pre></figure>'
        for key, (label, code) in (("before", before), ("after", after))
    )
    return f'<div class="swap">{cells}</div>'


def _related(items: list[tuple[str, str, str]]) -> str:
    """Three related guide cards at the end of a guide page."""
    cells = "".join(
        f'<li style="--i:{index}"><a class="related-card" href="{href}">'
        f'<span class="related-title">{title}<!--icon-arrow--></span></a></li>'
        for index, (href, title, _note) in enumerate(items)
    )
    return (
        '<section class="related" id="related" aria-labelledby="related-title">'
        '<h2 id="related-title">Related guides</h2>'
        f'<ul class="related-grid">{cells}</ul>'
        "</section>"
    )


GRAPH_ARTICLE = ["TechArticle", "BreadcrumbList", "FAQPage"]
GRAPH_HOWTO = ["TechArticle", "HowTo", "BreadcrumbList", "FAQPage"]

INSTALL_SH = f"curl -fsSL {D.SITE_URL}/install.sh | sh"
INSTALL_AS_PANDOC = f"curl -fsSL {D.SITE_URL}/install.sh | sh -s -- --as-pandoc"
INSTALL_PS1 = f"irm {D.SITE_URL}/install.ps1 | iex"
INSTALL_PS1_PANDOC = f"irm {D.SITE_URL}/install.ps1 | iex; weavon setup pandoc"
CARGO_BINSTALL = "cargo binstall weavon-cli"
CARGO_BINSTALL_PANDOC = f"{CARGO_BINSTALL} && weavon setup pandoc"
CARGO_INSTALL = "cargo install --locked weavon-cli"
PANDOC_LINK = 'ln -s "$(command -v weavon)" ~/.local/bin/pandoc'
PYTHON_INSTALL = "pip install weavon"
NODE_INSTALL = "npm install weavon"
BREW_INSTALL = "brew install weavon/tap/weavon"
BREW_INSTALL_PANDOC = f"{BREW_INSTALL} && weavon setup pandoc"
SCOOP_INSTALL = "scoop bucket add weavon https://github.com/weavon/scoop-bucket\nscoop install weavon/weavon"
MISE_INSTALL = "mise use -g github:weavon/weavon"
ACTION_STEP = f"- uses: weavon/weavon@v{D.WEAVON_VERSION}\n  with:\n    as-pandoc: true"
DOCKER_RUN = 'docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/data" ghcr.io/weavon/weavon notes.md -o notes.pdf'
PRE_COMMIT = f"repos:\n  - repo: https://github.com/weavon/weavon\n    rev: v{D.WEAVON_VERSION}\n    hooks:\n      - id: weavon-lint\n      - id: weavon-fmt"
VSCODE_INSTALL = f"cd plugins/vscode\nnpx @vscode/vsce package\ncode --install-extension weavon-{D.WEAVON_VERSION}.vsix"
NEOVIM_SPEC = """{
  "weavon/weavon",
  config = function(plugin)
    vim.opt.rtp:append(plugin.dir .. "/plugins/weavon.nvim")
    require("weavon").setup({})
  end,
}"""
VIM_SPEC = "Plug 'weavon/weavon', {'rtp': 'plugins/vim-weavon'}"

# The install widget: key, tab label, base command, as-pandoc command, note (or None), and OS auto-select.
INSTALL_TABS = [
    ("unix", "Shell", INSTALL_SH, INSTALL_AS_PANDOC, f"Downloads v{D.WEAVON_VERSION}, verifies SHA-256, and installs to `~/.local/bin`.", "unix"),
    ("brew", "Homebrew", BREW_INSTALL, BREW_INSTALL_PANDOC, "Installs from the Weavon tap with bash, zsh, and fish completions.", None),
    ("cargo", "Cargo", CARGO_BINSTALL, CARGO_BINSTALL_PANDOC, "Downloads the prebuilt binary through `cargo-binstall`.", None),
    ("windows", "Windows", INSTALL_PS1, INSTALL_PS1_PANDOC, "Run in PowerShell. Verifies SHA-256 and installs `weavon.exe`.", "windows"),
]

# The other install paths on the install page: section id, section title, and
# cards of (id, icon, title, text, command).
INSTALL_MORE = [
    ("packages", "Package managers", [
        ("homebrew", "package", "Homebrew", "Installs from the Weavon tap with bash, zsh, and fish completions.", BREW_INSTALL),
        ("scoop", "windows", "Scoop", "Add the Weavon bucket once, then install on Windows.", SCOOP_INSTALL),
        ("mise", "package", "mise", "Installs the prebuilt binary from the GitHub release and verifies SHA-256.", MISE_INSTALL),
        ("cargo", "package", "Cargo", "Downloads the prebuilt binary. Use `cargo install --locked` to build from source.", CARGO_BINSTALL),
    ]),
    ("ci", "CI and editors", [
        ("github-action", "actions", "GitHub Actions", "Installs Weavon on each runner. `as-pandoc: true` routes Pandoc steps to it.", ACTION_STEP),
        ("docker", "container", "Docker", "Writes PDF with no TeX. Mount your folder at `/data`.", DOCKER_RUN),
        ("pre-commit", "commit", "pre-commit", "Runs `weavon` from PATH with no Python or Node setup.", PRE_COMMIT),
        ("vscode", "editor", "VS Code", "Converts files, exports PDF with no TeX, and reports lint findings via `weavon lsp`.", VSCODE_INSTALL),
        ("neovim", "editor", "Neovim", "Adds `:WeavonConvert`, `:WeavonPdf`, `:WeavonLint`, and `:WeavonDiff` via lazy.nvim.", NEOVIM_SPEC),
        ("vim", "editor", "Vim", "Adds `:WeavonConvert`, `:WeavonPdf`, `:WeavonLint`, and `:WeavonDiff` via vim-plug.", VIM_SPEC),
    ]),
    ("bindings", "Bindings", [
        ("python", "python", "Python", "Installs the `libweavon_c` wheel (`ctypes`) with a `pypandoc` compat module. Optional zero-copy PyO3 bindings build from source.", PYTHON_INSTALL),
        ("node", "node", "Node.js", "Installs the WebAssembly package with TypeScript AST types and Vite plugin. Optional N-API native bindings build from source.", NODE_INSTALL),
    ]),
]

# --------------------------------------------------------------------------
# Overview

INDEX = {
    "title": f"Weavon, Pandoc {P} compatible document converter in Rust",
    "description": f"Weavon {V}, a Rust document converter, passes {UNITS_PCT} of stored Pandoc {P} conformance tests. The v{RB} binary is {WEAVON_MB}, and v{MV} is {SPEED_X} faster.",
}

# --------------------------------------------------------------------------
# Existing spoke pages (canonical URLs preserved)

BETTER_PANDOC = {
    "title": "Native document workflows in Weavon",
    "description": f"Weavon {V} keeps the Pandoc {P} CLI and adds multi-target books, live CSV includes, semantic diff, extract, redact, MCP, LSP, WASM filters, and embedded PDF.",
    "h1": "Native workflows for daily document work",
    "crumb": "Native workflows",
    "graph": GRAPH_HOWTO,
    "art": "diff",
    "answer": f"Weavon {V} keeps the Pandoc {P} command line and adds multi-target books, `weavon extract`, `weavon redact`, `weavon mcp`, `weavon lsp`, and embedded PDF.",
    "body": f"""<section id="compat" aria-labelledby="compat-title">
<h2 id="compat-title">Keep every Pandoc command</h2>
<p class="prose">Weavon reads {D.NATIVE_INPUT_FORMATS} input formats and writes {D.NATIVE_OUTPUT_FORMATS} output formats in native mode ({D._REPO["inputFormats"]["total"]} and {D._REPO["outputFormats"]["total"]} in compat mode). Compat mode turns every native feature off so your output stays untouched.</p>
{_checks(["Lua 5.4, JSON, and sandboxed `.wasm` filters", "Templates and defaults files", "`--citeproc` and CSL 1.0.2 styles", "[[units_pct]] of conformance units equal"])}
</section>
<section id="workflows" aria-labelledby="workflows-title">
<h2 id="workflows-title">Built-in workflows beyond single files</h2>
{_cards([
    ("folders", "Project templates", "weavon init --template book", "Six built-in scaffolds for `paper`, `resume`, `book`, `slides`, `invoice`, and `report`.", None),
    ("layers", "Multi-target books", "weavon build -j 8", "Builds `pdf`, `epub`, `docx`, `html`, and `search.json` in parallel with live CSV, TSV, XLSX, and JSON `x_include`.", None),
    ("watch", "Hot-reload preview", "weavon preview notes.md --open", "Updates HTML, slides, or PDF live in your browser on every edit.", "./weavon-lsp.html"),
    ("diff", "Lossless Office diff", "weavon diff OLD NEW", "Lossless DOCX and PPTX round-trip, `--track-changes=accept|reject|all`, and PDF redlines.", "./docx-diff-tracked-changes.html"),
    ("shield", "Extract and redact", "weavon redact doc.docx", "Extracts docs, URLs, and OCR PDFs, and scrubs PII, secrets, and EXIF, PNG, or GIF metadata.", "./markitdown-alternative.html"),
    ("plug", "MCP and LSP servers", "weavon mcp / weavon lsp", "Exposes six document tools to AI agents and real-time diagnostics to editors.", "./weavon-mcp.html"),
], "features bento")}
</section>
<section id="quality" aria-labelledby="quality-title">
<h2 id="quality-title">Quality checks and authoring tools</h2>
{_cmds([
    ("weavon lint", "Checks 10 accessibility and DocOps rules and writes SARIF 2.1.0."),
    ("weavon fmt", "Formats Markdown and refuses any change to the document tree."),
    ("weavon git-setup", "Configures Git textconv diffs for Word, PowerPoint, and PDF files."),
    ("x_crossref and x_diagrams", "Numbers figures and tables and draws Mermaid, DOT, and D2 as pure-Rust SVG."),
    ("--filter FILE.wasm", "Runs sandboxed WebAssembly filters with fuel, memory, and table budgets."),
    ("SOURCE_DATE_EPOCH", "Makes DOCX, EPUB, ODT, PPTX, and embedded PDF output byte-identical."),
])}
</section>
<section id="safety" aria-labelledby="safety-title">
<h2 id="safety-title">Safer with untrusted input</h2>
<p class="prose">{D.CRATES_FORBID_UNSAFE} of {D.CRATES} crates forbid <code>unsafe_code</code>, and readers stop at depth, size, table, and archive limits. <code>--sandbox</code> restricts file and network access, as in Pandoc.</p>
</section>
<section id="try" aria-labelledby="try-title">
<h2 id="try-title">Try native mode</h2>
<!--steps-->
</section>
{_related([
    ("./weavon-mcp.html", "Weavon MCP server", "Give AI coding agents six document tools."),
    ("./weavon-lsp.html", "Weavon LSP and preview", "Editor diagnostics, outline, hover, and live browser preview."),
    ("./docx-diff-tracked-changes.html", "Word DOCX diff", "Compare versions and export native tracked changes."),
])}""",
    "howto": {
        "name": "Try the native workflows of Weavon",
        "description": "Install Weavon, scaffold a book or report template, and try semantic diff and CI lint.",
        "time": "PT5M",
        "tools": ["A terminal"],
        "steps": [
            {"id": "step-install", "name": "Install Weavon", "text": "Install the prebuilt command-line program with the one-line installer.", "code": INSTALL_SH},
            {"id": "step-init", "name": "Scaffold a starter project", "text": "Pick one of the six built-in templates such as `report`, `book`, or `resume`.", "code": "weavon init --template report --dir ./quarterly"},
            {"id": "step-diff", "name": "Compare two versions", "text": "Write the changes between two documents as Word tracked changes.", "code": 'weavon diff contract-v1.docx contract-v2.docx --author "Legal" -o redline.docx'},
            {"id": "step-lint", "name": "Check documents in CI", "text": "Write a SARIF 2.1.0 log that code review tools can show.", "code": "weavon lint docs/*.md --diagnostics=sarif > lint.sarif"},
        ],
    },
    "faqs": [
        ("What does native mode add to the Pandoc command line?", "Native mode adds `weavon init --template`, multi-target `weavon build`, `weavon preview`, `weavon extract`, `weavon redact`, `weavon git-setup`, `weavon mcp`, `weavon lsp`, sandboxed `.wasm` filters, and embedded PDF."),
        ("Do native features change Pandoc compatibility?", f"No, because native features switch off in compat mode. Run the binary as `pandoc` or pass `--compat=pandoc` to match Pandoc {P}."),
        ("What is a native extension?", "A native extension uses the prefix `x_`, such as `x_crossref`, `x_diagrams`, or `x_include`. Pandoc has no extension with that prefix, so names never conflict."),
        ("Can Weavon include live spreadsheet data in books?", "Yes. `x_include` imports live CSV, TSV, XLSX, and JSON tables directly into multi-target book and report builds."),
        ("How does Weavon check documents in CI?", "`weavon lint` checks 10 accessibility and DocOps rules and writes SARIF 2.1.0. `weavon fmt --check` fails when a Markdown file needs formatting."),
        ("Is Weavon safe for untrusted input?", "Readers enforce depth, size, table, and archive limits and never panic. The HTML writer is not a sanitizer, so raw HTML in the input passes through as in Pandoc."),
    ],
}

_PANDOC_VERSION_VERIFY = f"pandoc --version\npandoc {D.PANDOC_VERSION}\nWeavon {D.WEAVON_VERSION} (compatible with Pandoc {D.PANDOC_VERSION})"

PANDOC_REPLACEMENT = {
    "title": "Migrate from Pandoc to Weavon without changing scripts",
    "description": f"Replace Pandoc with Weavon {V} and keep your scripts. Link pandoc to weavon and it runs in Pandoc {P} compat mode with the same options and output.",
    "h1": "Replace Pandoc without changing your scripts",
    "crumb": "Migration guide",
    "graph": GRAPH_ARTICLE,
    "art": "terminal",
    "answer": "Install Weavon with `--as-pandoc` or run `weavon setup pandoc`, and your scripts, Makefiles, and Lua filters run unchanged.",
    "body": f"""<section id="drop-in" aria-labelledby="drop-in-title">
<h2 id="drop-in-title">One install, same commands</h2>
<!--dropin-->
</section>
<section id="how" aria-labelledby="how-title">
<h2 id="how-title">How compat mode activates</h2>
<p class="prose">Under the name <code>pandoc</code>, or with <code>--compat=pandoc</code>, Weavon behaves as Pandoc {P}. It reads no extra config file and makes no extra network request.</p>
<p class="prose small muted">Versioned <code>--compat</code> aliases from earlier releases also remain accepted, so your v0.2.0 scripts keep working.</p>
{_swap(("Link pandoc to Weavon", "weavon setup pandoc"), ("Verify the link", _PANDOC_VERSION_VERIFY))}
</section>
<section id="same" aria-labelledby="same-title">
<h2 id="same-title">What stays the same</h2>
{_checks([
    "[[native_in]] input and [[native_out]] output formats in native mode ([[in_total]] and [[out_total]] in compat mode)",
    "All [[ext_total]] extensions",
    "Lua 5.4 filters with LPeg 1.1.0",
    "JSON filters with `--filter`",
    "Templates and defaults files",
    "`--citeproc` with CSL 1.0.2",
    "15 engines for `--pdf-engine`",
    "`pandoc-server` and its CGI mode",
])}
</section>
<section id="parity" aria-labelledby="parity-title">
<h2 id="parity-title">Measured parity</h2>
{_tiles([
    ("equal-ok", "[[units_pct]]", "Conformance units equal"),
    ("check", "[[suite_pass]] of [[suite_total]]", f"{D.TESTSUITE_LABEL.replace(' test suite', ' tests pass')}"),
    ("book", "[[corpus_pass]] of [[corpus_total]]", "Real documents equal"),
    ("server", "[[server_pct]]", "Server units equal, recorded for [[server_recorded_for]]"),
])}
<p class="prose small muted">The [[suite_total]] Pandoc tests are the tests that run against a program. The other [[suite_not_applicable]] of the [[suite_units]] tests in the Pandoc test tree are Haskell unit tests inside Pandoc and are not counted.</p>
<p><a class="text-link" href="./dashboard.html">Check every format and option<!--icon-arrow--></a></p>
</section>
<section id="differences" aria-labelledby="differences-title">
<h2 id="differences-title">Where the output can differ</h2>
<p class="prose">Some Pandoc data files are GPL text, so Weavon ships its own citation style, office styles, EPUB stylesheet, and translated labels.</p>
<p class="prose small muted">Weavon defaults to MathML for HTML math to match Pandoc 3.11 and later. Pass <code>--math-method=plain</code> to Weavon for legacy <code>&lt;span&gt;</code> math when comparing against Pandoc 3.10 or earlier.</p>
<details class="fold"><summary>Every user-visible difference and workaround</summary>
<div class="table-scroll"><table id="replacement-differences"><caption class="sr-only">Differences from Pandoc {P}, and what to do about each one.</caption>
<thead><tr><th scope="col">Area</th><th scope="col">Difference</th><th scope="col">What to do</th></tr></thead>
<tbody>{"".join(f'<tr><th scope="row">{_code(a)}</th><td>{_code(b)}</td><td>{_code(c)}</td></tr>' for a, b, c in D.DIFFERENCES)}</tbody></table></div>
</details>
</section>
{_related([
    ("./pandoc-rust.html", "Pandoc in Rust", f"How Weavon compiles Pandoc {P} parity into one {WEAVON_MB} v{RB} binary."),
    ("./pandoc-lua-filters-rust.html", "Lua filters in Rust", "Run all [[lua_total]] Pandoc Lua 5.4 APIs with bundled LPeg."),
    ("./install.html", "Install Weavon", "One-line installers, Homebrew, Scoop, Docker, and GitHub Actions."),
])}""",
    "faqs": [
        ("How do I switch a machine from Pandoc to Weavon?", f"Install Weavon with `--as-pandoc`, or run `weavon setup pandoc`. Under the name `pandoc`, Weavon runs in Pandoc {P} mode."),
        ("What does pandoc --version print after switching?", f"The first line is `pandoc {P}`, and the second line names Weavon."),
        ("Do existing Lua filters still work?", "Yes. Weavon bundles Lua 5.4.8 and LPeg 1.1.0, and all [[lua_total]] Pandoc Lua API names match."),
        ("Does compat mode make network requests?", "Compat mode reads no configuration file and makes no network request that Pandoc would not make."),
        ("Where can the output differ from Pandoc?", "It can differ in the default citation style, office reference styles, EPUB stylesheet, and some translated labels, because Pandoc ships GPL data files."),
        ("Does Weavon replace pandoc-server too?", "Yes, run `weavon server` or invoke the binary as `pandoc-server` or `pandoc-server.cgi`. [[server_equal]] of [[server_total]] server matrix units matched ([[server_pct]]) when this was recorded for [[server_recorded_for]] against [[server_oracle]]."),
    ],
}

FASTER_PANDOC = {
    "title": "Weavon performance, speed, and memory results",
    "description": f"Weavon {MV} converts {D.INPUT_TEXT} documents [[speed_span]] faster than Pandoc {P} on {WHERE} and uses [[rss_min]] to [[rss_max]] times less peak memory.",
    "h1": "The same conversions in a fraction of the time",
    "crumb": "Performance",
    "graph": GRAPH_HOWTO,
    "art": "speed",
    "answer": f"On {WHERE}, Weavon {MV} is [[speed_span]] faster than Pandoc {P} and uses [[rss_min]] to [[rss_max]] times lower peak RSS while writing identical bytes.",
    "body": f"""<section id="memory" aria-labelledby="memory-title">
<h2 id="memory-title">Less time, memory, and disk</h2>
{_tiles([
    ("gauge", f"{_MDN_W:.2f} ms", f"{D.INPUT_TEXT} Markdown no highlight in v{MV}, Pandoc {P} needs {_MDN_P:,.2f} ms"),
    ("memory", f"{_HTML_WR:.1f} MiB", f"{D.INPUT_TEXT} HTML to JSON RSS, Pandoc {P} needs {_HTML_PR:.1f} MiB"),
    ("size", "[[weavon_mb]]", "macOS ARM64 [[binary_release]] release binary"),
    ("layers", "1.64 s", "690 documents with release 0.1.0, Pandoc 3.13 needs 34.00 s"),
])}
</section>
<section id="results" aria-labelledby="results-title">
<h2 id="results-title">Wall time on {D.INPUT_TEXT} text and {D.INPUT_DOCX} DOCX</h2>
<p class="prose">Each bar shows the median wall time of Weavon {MV} against Pandoc {P} on {WHERE}, with byte-equal output in all {len(D.WALL_ROWS)} workloads.</p>
<!--bars-->
</section>
<section id="why" aria-labelledby="why-title">
<h2 id="why-title">Why it runs faster</h2>
{_cards([
    ("terminal", "Single dylib startup", None, "The stripped [[binary_release]] Rust binary is [[weavon_mb]], links only `/usr/lib/libSystem.B.dylib` and starts in [[cold_weavon]].", None),
    ("package", "Deferred data", None, f"Abbreviations, translations, and all {D.HIGHLIGHT_LANGUAGES} syntax tables unpack only when needed.", None),
    ("code", "In-process bindings", None, "Python ctypes wheels (optional PyO3), Node.js WebAssembly (optional N-API), and browser WASM skip subprocess startup.", "./pandoc-python-node-bindings.html"),
    ("layers", "Parallel batches", None, "690 conversions across 4 jobs finish in 1.64 s compared with 34.00 s.", "./better-pandoc.html#workflows"),
])}
</section>
<section id="honest" aria-labelledby="honest-title">
<h2 id="honest-title">Benchmark limits and tradeoffs</h2>
<ul class="caveats">
<li>The numbers on this page come from {D.WALL_METHOD["machine"]}. The Linux and Windows results are on the benchmarks page.</li>
<li>A shared CI runner gives more noise than a quiet computer. Each number is the median of {D.WALL_METHOD["runs"]} interleaved runs after {D.WALL_METHOD["warmup"]} warm-up runs.</li>
</ul>
<p><a class="text-link" href="./benchmarks.html#platforms">See the results on each platform<!--icon-arrow--></a></p>
</section>
<section id="measure" aria-labelledby="measure-title">
<h2 id="measure-title">Measure Weavon on your machine</h2>
<!--steps-->
</section>
{_related([
    ("./benchmarks.html", "Full benchmarks", "Interactive charts, SVG plots, and raw JSON data."),
    ("./weavon-vs-carta.html", "Weavon vs Carta", "Compare the scope of Weavon and Carta 0.0.16."),
    ("./pandoc-python-node-bindings.html", "Python and Node bindings", "Skip process startup with in-process Python and Node.js bindings."),
])}""",
    "howto": {
        "name": "Measure Weavon against Pandoc on your computer",
        "description": "Build the size-optimized program and compare it with your Pandoc, using the benchmark tool of the repository.",
        "time": "PT15M",
        "tools": [f"Rust {D.MSRV} or later", "Python 3.11 or later", f"Pandoc {P}"],
        "steps": [
            {"id": "step-clone", "name": "Get the source", "text": "Clone the repository and go into its folder.", "code": f"git clone {D.REPO_URL}\ncd weavon"},
            {"id": "step-build", "name": "Build the measured program", "text": "Build the `dist` profile, which the published numbers use.", "code": "cargo build --profile dist -p weavon-cli"},
            {"id": "step-run", "name": "Run the comparison", "text": "Run each benchmark 15 times for each program, in alternating order.", "code": 'python3 tools/bench/run.py --program target/dist/weavon \\\n  --compare "$(command -v pandoc)" --runs 15 --out bench.json'},
            {"id": "step-read", "name": "Read the result", "text": "Each comparison row in `bench.json` has the ratio, its bounds, the verdict, and `same_output`."},
        ],
    },
    "faqs": [
        ("How much faster is Weavon than Pandoc?", f"On {WHERE} ({D.INPUT_TEXT} text and JSON, {D.INPUT_DOCX} DOCX), Weavon {MV} is [[speed_span]] faster than Pandoc {P}. In v{MV}, Markdown to HTML without highlighting takes {_MDN_W:.2f} ms vs {_MDN_P:,.2f} ms."),
        ("Why is Weavon faster than Pandoc?", f"Weavon [[measured_release]] starts in [[cold_weavon]] compared with [[cold_pandoc]] for Pandoc {P}, defers abbreviations, translations, and syntax tables until needed, and runs batch builds in parallel."),
        ("Does Weavon use less memory than Pandoc?", f"Yes, by [[rss_min]] to [[rss_max]] times across the 11 benchmarks on {WHERE}. Peak RSS is [[rss_weavon]] for Weavon and [[rss_pandoc]] for Pandoc {P}."),
        ("Is the output identical when Weavon is faster?", f"Yes. In all 11 timed cases, `--compat=pandoc` produces the exact same bytes as Pandoc {P}."),
    ],
}

BEST_ALTERNATIVE = {
    "title": "How to choose a document converter alternative to Pandoc",
    "description": "Compare Pandoc alternatives by output parity, format coverage, speed, licence, PDF without TeX, and embedding, and see where Weavon fits.",
    "h1": "Choose a document converter by the output you need",
    "crumb": "Alternatives",
    "graph": ["TechArticle", "ItemList", "BreadcrumbList", "FAQPage"],
    "art": "docs",
    "answer": f"If you need Pandoc {P} parity, a [[weavon_mb]] [[binary_release]] binary, and PDF without TeX, Weavon is the closest match.",
    "body": f"""<section id="criteria" aria-labelledby="criteria-title">
<h2 id="criteria-title">Questions to ask first</h2>
{_cards([
    ("equal", "Must the output match Pandoc?", None, "One changed byte can break downstream scripts and snapshot tests.", None),
    ("layers", "Which formats do you need?", None, f"Pandoc reads {D._REPO['inputFormats']['total']} formats and writes {D._REPO['outputFormats']['total']}. Single-format libraries cover one pair.", None),
    ("filter", "Do you run filters?", None, "Lua, JSON, and sandboxed WebAssembly filters operate on the Pandoc AST.", "./pandoc-lua-filters-rust.html"),
    ("shield", "Which licence can you ship?", None, "Pandoc is GPL, while some products require MIT or Apache-2.0.", None),
    ("pdf", "Can you install TeX?", None, "LaTeX PDF pipelines pull in gigabytes of TeX Live packages.", "./markdown-to-pdf-without-latex.html"),
    ("server", "Where does the code run?", None, "CLI, library, HTTP server, MCP, LSP, Python, Node.js, or browser WebAssembly.", "./pandoc-wasm-browser.html"),
], "features bento")}
</section>
<section id="fit" aria-labelledby="fit-title">
<h2 id="fit-title">Where Weavon fits</h2>
<div class="table-scroll"><table id="alternative-fit"><caption class="sr-only">Weavon {V} against the questions above.</caption>
<thead><tr><th scope="col">Question</th><th scope="col">Weavon {V}</th></tr></thead>
<tbody>
<tr><th scope="row">Output parity</th><td>[[units_pass]] of [[units_total]] stored conformance units equal to Pandoc {P} ([[units_pct]])</td></tr>
<tr><th scope="row">Formats</th><td>[[in_pass]] of [[in_total]] input formats, [[out_pass]] of [[out_total]] output formats, and {D.HIGHLIGHT_LANGUAGES} of {D.HIGHLIGHT_LANGUAGES} highlight languages</td></tr>
<tr><th scope="row">Filters</th><td>Lua 5.4 with LPeg 1.1.0, sandboxed <code>.wasm</code> filters, and JSON filters</td></tr>
<tr><th scope="row">Licence</th><td>MIT or Apache-2.0, at your option</td></tr>
<tr><th scope="row">PDF without TeX</th><td><code>--pdf-engine=embedded</code> with bundled Croscore fonts, presets, SVG vectors, PDF/A-2u, and PDF/UA-1</td></tr>
<tr><th scope="row">Where it runs</th><td>CLI, Rust crate, C ABI, Python (ctypes and optional PyO3), Node.js (WASM and optional N-API), browser WebAssembly, HTTP, MCP, and LSP</td></tr>
</tbody></table></div>
</section>
<section id="not-fit" aria-labelledby="not-fit-title">
<h2 id="not-fit-title">When another tool fits better</h2>
<ul class="caveats">
<li>You require the exact GPL Pandoc data files such as <code>default.csl</code> without passing <code>--csl</code>.</li>
<li>You want built-in Python vision or audio plugins, where <a href="./markitdown-alternative.html">MarkItDown</a> fits better.</li>
<li>You only convert Markdown to HTML and want a single-format library with no Pandoc AST.</li>
</ul>
</section>
{_related([
    ("./pandoc-vs-weavon.html", "Compare tools", f"Side-by-side table of Pandoc {P} and Weavon."),
    ("./weavon-vs-carta.html", "Weavon vs Carta", "Head-to-head comparison against Carta 0.0.16."),
    ("./weavon-vs-ferrodoc.html", "Weavon vs ferrodoc", "Compare Weavon against the smaller ferrodoc binary."),
])}""",
    "faqs": [
        ("How should I pick a Pandoc alternative?", f"Start with output parity and format count. Weavon matches [[units_pct]] of the stored Pandoc {P} conformance units across [[formats_total]] formats, while single-pair Markdown libraries can be smaller when you only need HTML."),
        ("Which converter keeps existing Pandoc scripts working?", f"Weavon accepts the Pandoc {P} CLI, Lua filters, JSON filters, defaults files, and templates. Single-format converters do not accept the Pandoc CLI."),
        ("What licence does Weavon use?", "Weavon is free software under the MIT licence or the Apache License 2.0, at your option."),
        ("Can I embed Weavon inside Python or Node without a subprocess?", f"Yes. Weavon {V} ships prebuilt Python `ctypes` wheels (with an optional PyO3 build from source) and bundled Node.js WebAssembly (with an optional N-API build from source), plus a Rust crate and C ABI."),
        ("Which converter writes PDF without TeX?", "Weavon writes PDF 1.7, PDF/A-2u, and PDF/UA-1 with `--pdf-engine=embedded`, bundled Croscore fonts, and optional `weavon setup --fonts` packs, and calls all 15 external Pandoc engines when needed."),
        ("What should I verify before switching?", "Convert your own corpus with both programs, compare the bytes with `cmp`, and review the compatibility report for partial items and default data file differences."),
    ],
}

VERSUS = {
    "title": "Pandoc vs Weavon side-by-side comparison",
    "description": f"Pandoc {P} and Weavon {V} compared on formats, output parity, speed, memory, binary size, licence, PDF engines, filters, and embedding.",
    "h1": "Pandoc and Weavon, side by side",
    "crumb": "Compare tools",
    "graph": GRAPH_ARTICLE,
    "art": "speed",
    "answer": f"Both accept the same command line and write the same bytes for most documents, and Weavon {V} ships as one stripped Rust binary. The [[binary_release]] binary is [[weavon_mb]].",
    "body": f"""<section id="chart" aria-labelledby="chart-title">
<h2 id="chart-title">Speed, memory, size, and parity</h2>
<p class="prose">Weavon {MV} is [[speed_span]] faster than Pandoc {P}, uses [[rss_min]] to [[rss_max]] times lower peak RSS, and matches Pandoc {P} bytes in all {len(D.WALL_ROWS)} workloads (measured on {D.WALL_METHOD["date"]} on {WHERE}).</p>
<!--svg-speedup-->
<!--bars-->
</section>
<section id="table" aria-labelledby="table-title">
<h2 id="table-title">Feature comparison</h2>
<div class="table-scroll"><table id="versus-table"><caption class="sr-only">Pandoc {P} and Weavon {MV}, with medians from {WHERE}.</caption>
<thead><tr><th scope="col">Item</th><th scope="col">Pandoc {P}</th><th scope="col">Weavon {MV}</th></tr></thead>
<tbody>
<tr><th scope="row">Language</th><td>Haskell</td><td>Rust ([[crates_forbid]] of [[crates]] crates forbid <code>unsafe_code</code>)</td></tr>
<tr><th scope="row">Licence</th><td>GPL</td><td>MIT or Apache-2.0</td></tr>
<tr><th scope="row">Input formats</th><td>[[in_total]]</td><td>[[native_in]] native, [[in_total]] compat ([[in_pass]] pass, 2 partial)</td></tr>
<tr><th scope="row">Output formats</th><td>[[out_total]]</td><td>[[native_out]] native, [[out_total]] compat ([[out_pass]] pass, 1 partial, PDF not compared)</td></tr>
<tr><th scope="row">Output parity</th><td>Reference</td><td>[[units_pass]] of [[units_total]] stored conformance units equal ([[units_pct]])</td></tr>
<tr><th scope="row">Stripped binary size</th><td>[[pandoc_mb]] ([[pandoc_mib]])</td><td>[[weavon_mb]] ([[weavon_mib]], 1 macOS dylib), [[size_ratio]]x smaller</td></tr>
<tr><th scope="row">Cold start</th><td>[[cold_pandoc]], {COLD_P_RSS}</td><td>[[cold_weavon]], {COLD_W_RSS}</td></tr>
<tr><th scope="row">Markdown to HTML, {D.INPUT_TEXT}</th><td>{_MD_P:,.2f} ms, {_MD_PR:.1f} MiB</td><td>{_MD_W:.2f} ms, {_MD_WR:.1f} MiB ({_MD_P / _MD_W:.1f}x faster)</td></tr>
<tr><th scope="row">Markdown to HTML, no highlight</th><td>{_MDN_P:,.2f} ms, {_MDN_PR:.1f} MiB</td><td>{_MDN_W:.2f} ms, {_MDN_WR:.1f} MiB ({_MDN_P / _MDN_W:.1f}x faster)</td></tr>
<tr><th scope="row">DOCX ({D.INPUT_DOCX}) to JSON</th><td>{_DOCX_P:,.2f} ms, {_DOCX_PR:.1f} MiB</td><td>{_DOCX_W:.2f} ms, {_DOCX_WR:.1f} MiB ({_DOCX_P / _DOCX_W:.1f}x faster)</td></tr>
<tr><th scope="row">Filters</th><td>Lua 5.4 and JSON</td><td>Lua 5.4 ([[lua_equal]] of [[lua_total]] APIs), JSON, and sandboxed <code>.wasm</code> filters</td></tr>
<tr><th scope="row">PDF</th><td>15 external engines</td><td>The same 15 engines, plus <code>--pdf-engine=embedded</code></td></tr>
<tr><th scope="row">Highlighting</th><td>[[highlight_langs]] built-in languages</td><td>[[highlight_langs]] built-in languages ([[highlight_kde]] KDE plus Alerts helper, [[highlight_rust]] written for Weavon)</td></tr>
<tr><th scope="row">Servers and editors</th><td><code>pandoc-server</code></td><td><code>weavon server</code> (sandboxed Lua), <code>weavon mcp</code>, <code>weavon lsp</code>, <code>weavon preview</code></td></tr>
<tr><th scope="row">Browser and bindings</th><td>No official WASM or native bindings</td><td>WebAssembly ({WASM_CORE_GZ} gz core), Python ctypes (optional PyO3), Node.js WASM (optional N-API)</td></tr>
<tr><th scope="row">Workflows</th><td>Single-file conversion</td><td><code>diff</code>, <code>chunk</code>, <code>extract</code>, <code>redact</code>, <code>lint</code>, <code>git-setup</code>, <code>init --template</code></td></tr>
</tbody></table></div>
<p class="prose small muted">Weavon defaults to MathML for HTML math to match Pandoc 3.11 and later. Pass <code>--math-method=plain</code> to Weavon for legacy <code>&lt;span&gt;</code> math when comparing with Pandoc 3.10 or earlier.</p>
</section>
<section id="choose" aria-labelledby="choose-title">
<h2 id="choose-title">Which one to use</h2>
<div class="choose">
<div class="choose-card"><h3>Use Weavon for</h3>{_checks([f"The Pandoc command line, {SPEED_X} faster in v{MV}", f"Lower memory and a {WEAVON_MB} v{RB} binary", "All [[highlight_langs]] built-in highlight languages", "MIT or Apache-2.0 licensing", "Embedded PDF, MCP, LSP, and native bindings"])}</div>
<div class="choose-card"><h3>Use Pandoc for</h3>{_checks(["The exact GPL Pandoc data files", "Built-in translations matching Pandoc's GPL files", "The Haskell reference implementation itself"])}</div>
</div>
<p class="prose">You can install both side by side and run <code>weavon setup pandoc</code> only when you want Weavon to take over.</p>
</section>
{_related([
    ("./benchmarks.html", "Benchmarks", "Full tables for macOS, Linux, and Windows, with SVG plots."),
    ("./weavon-vs-carta.html", "Weavon vs Carta", "Compare the scope of Weavon and Carta 0.0.16."),
    ("./pandoc-rust.html", "Pandoc in Rust", "Why Weavon ships as one self-contained Rust binary."),
])}""",
    "faqs": [
        ("What is the main difference between Pandoc and Weavon?", "Pandoc is written in Haskell under the GPL. Weavon is an independent Rust implementation under MIT or Apache-2.0, built with AI coding tools against the Pandoc manual and black-box oracle tests."),
        ("Which formats do Pandoc and Weavon support?", f"Weavon reads {D.NATIVE_INPUT_FORMATS} input and {D.NATIVE_OUTPUT_FORMATS} output formats in native mode ({D._REPO['inputFormats']['total']} and {D._REPO['outputFormats']['total']} in Pandoc {P} compat mode). In compat mode, {D._REPO['inputFormats']['passing']} input and {D._REPO['outputFormats']['passing']} output formats pass in full."),
        ("Which program is faster?", f"Weavon. Across {len(D.WALL_ROWS)} workloads ({D.INPUT_TEXT} text and JSON, {D.INPUT_DOCX} DOCX), Weavon {MV} is [[speed_span]] faster in median wall time, starting in [[cold_weavon]] compared with [[cold_pandoc]] for Pandoc {P}."),
        ("Which program is smaller?", f"Weavon. The stripped ARM64 [[binary_release]] binary is [[weavon_mb]] ([[weavon_mib]]), which is [[size_ratio]] times smaller than Pandoc {P} ([[pandoc_mb]])."),
        ("What does Pandoc include that Weavon omits?", f"Pandoc ships its own GPL data files such as `default.csl`, office reference documents, `epub.css`, and translation files. Weavon ships its own replacements for them and highlights all {D.HIGHLIGHT_LANGUAGES} built-in Pandoc languages."),
        ("Can I keep Pandoc and Weavon on one machine?", "Yes. Install Weavon as `weavon` while keeping `pandoc`, and run `weavon setup pandoc` only when you are ready."),
    ],
}

EMBEDDED_PDF = {
    "title": "Embedded PDF engine in Weavon without TeX",
    "description": "Write PDF 1.7, PDF/A-2u, and PDF/UA-1 from Markdown with no TeX Live. Bundled Croscore fonts, YAML and CSS presets, SVG to PDF vectors, and 2-column layout in pure Rust.",
    "h1": "Write PDF with no TeX installation",
    "crumb": "Embedded PDF",
    "graph": ["TechArticle", "SoftwareApplication", "HowTo", "BreadcrumbList", "FAQPage"],
    "art": "docs",
    "answer": "In native mode, `--pdf-engine=embedded` writes PDF 1.7, PDF/A-2u, and PDF/UA-1 in pure Rust with bundled Croscore fonts, presets, SVG vector graphics, and zero TeX Live.",
    "body": f"""<section id="what" aria-labelledby="what-title">
<h2 id="what-title">What the v{V} engine writes</h2>
{_swap(("With TeX Live", "pandoc paper.md -o paper.pdf"), ("With embedded PDF", "weavon paper.md --pdf-engine=embedded --pdf-preset=report -o paper.pdf"))}
{_checks([
    "PDF 1.7, PDF/A-2u archival, and PDF/UA-1 accessibility tags",
    "Bundled Croscore Arimo and Cousine TrueType font subsets",
    "Pure-Rust SVG to PDF vector graphics (no raster blur)",
    "Six built-in YAML and CSS presets (`article`, `report`, `book`, `letter`, `resume`, `slides`)",
    "Two-column layout, bookmarks, links, tables, code, callouts, and footnotes",
    "CSS Paged Media with `@page`, `break-inside`, `target-counter`, and flexbox",
    "Reproducible bytes with `SOURCE_DATE_EPOCH` and PDF redlines from `weavon diff`",
])}
</section>
<section id="where" aria-labelledby="where-title">
<h2 id="where-title">Where it runs</h2>
<p class="prose">The engine spawns no subprocess, so it works under <code>--sandbox</code> with an empty <code>PATH</code>. It also runs in the HTTP server, MCP, C ABI, Python, Node.js, WebAssembly, and the <a href="./playground.html">playground</a>.</p>
</section>
<section id="limits" aria-labelledby="limits-title">
<h2 id="limits-title">Known limits</h2>
<ul class="caveats">
<li>Bundled Croscore fonts cover Latin text out of the box. For CJK, Arabic, or extended math scripts, install SHA-256 verified font packs with <code>weavon setup --fonts cjk,arabic,math</code> or pass <code>--pdf-engine=lualatex</code>.</li>
<li>Raw LaTeX emits <code>W_PDF_UNSUPPORTED_RAW_LATEX</code>.</li>
<li>Compat mode uses the 15 external Pandoc engines instead.</li>
</ul>
</section>
<section id="reader" aria-labelledby="reader-title">
<h2 id="reader-title">Multi-column XY-cut PDF reader</h2>
<p class="prose">Weavon reads born-digital PDFs in native mode using the structure tree for tagged PDFs and an XY-cut multi-column layout engine for untagged pages. Scanned pages emit <code>W_PDF_SCANNED_PAGE_NEEDS_OCR</code> unless you pass <code>--ocr CMD</code> to <code>weavon extract</code>.</p>
</section>
<section id="steps" aria-labelledby="steps-title">
<h2 id="steps-title">Make a PDF</h2>
<!--steps-->
</section>
{_related([
    ("./markdown-to-pdf-without-latex.html", "PDF without LaTeX", "Compare embedded PDF against LaTeX and browser engines."),
    ("./pdf-to-markdown-rust.html", "PDF to Markdown", "Extract multi-column PDFs back into Markdown or RAG chunks."),
    ("./pandoc-wasm-browser.html", "Browser WebAssembly", "Generate PDF 1.7 right inside the user's browser."),
])}""",
    "howto": {
        "name": "Make a PDF with the Weavon embedded engine",
        "description": "Convert Markdown to PDF 1.7 with a built-in preset, install optional font packs, and make the file reproducible.",
        "time": "PT5M",
        "tools": ["Weavon"],
        "steps": [
            {"id": "step-write", "name": "Write or scaffold a document", "text": "Start from a Markdown file or scaffold a project with `weavon init --template report`.", "code": "weavon init --template report"},
            {"id": "step-pdf", "name": "Convert it to PDF with a preset", "text": "Pick the embedded engine and an optional preset such as `report`, `article`, `book`, `resume`, or `slides`.", "code": "weavon paper.md --pdf-engine=embedded --pdf-preset=report -o paper.pdf"},
            {"id": "step-fonts", "name": "Add CJK or Arabic fonts when needed", "text": "Download SHA-256 verified font packs once into your Weavon data directory.", "code": "weavon setup --fonts cjk,arabic,math"},
            {"id": "step-repro", "name": "Make the bytes reproducible", "text": "Set `SOURCE_DATE_EPOCH`, so that each run writes the same bytes.", "code": "SOURCE_DATE_EPOCH=1700000000 weavon paper.md --pdf-engine=embedded -o paper.pdf"},
        ],
    },
    "faqs": [
        ("How do I make a PDF without LaTeX?", "Run `weavon input.md --pdf-engine=embedded -o output.pdf`. Local rendering writes PDF 1.7 directly with no TeX Live and no external program, while remote HTTPS images use `curl` when network access is allowed."),
        ("Which fonts does the embedded PDF engine use?", "Weavon bundles Croscore Arimo and Cousine font subsets for Latin text out of the box. For CJK, Arabic, or extended math scripts, run `weavon setup --fonts cjk,arabic,math` or use `--pdf-engine=lualatex`."),
        ("Does the embedded PDF engine support SVG diagrams and presets?", "Yes. It renders SVG images and diagrams directly to PDF vector paths, supports 2-column layout, and includes six YAML and CSS presets (`article`, `report`, `book`, `letter`, `resume`, `slides`)."),
        ("Is the PDF accessible and archival?", "The engine supports PDF/UA-1 accessibility tagging (including alt text for figures) and PDF/A-2u archival output."),
        ("Is the PDF output reproducible?", "Yes. With `SOURCE_DATE_EPOCH` set, every run writes identical bytes."),
        ("Does the embedded engine work in compat mode?", f"No. It is a native feature, and compat mode calls the 15 external engines of `--pdf-engine` just like Pandoc {P}."),
    ],
}

LLM_RAG = {
    "title": "Documents for LLM and RAG pipelines with Weavon",
    "description": "Turn web pages, office files, and PDF into clean Markdown, redacted text, and token-sized JSON Lines chunks with heading paths for retrieval-augmented generation.",
    "h1": "Turn documents into clean input for LLMs",
    "crumb": "LLM and RAG",
    "graph": GRAPH_HOWTO,
    "art": "docs",
    "answer": "Weavon extracts web pages, office files, and multi-column PDFs into clean Markdown, redacted text, and token-sized JSON Lines chunks for RAG.",
    "body": f"""<section id="clean" aria-labelledby="clean-title">
<h2 id="clean-title">Clean Markdown from any input</h2>
{_cmds([
    ("weavon extract", "Reads DOCX, PPTX, multi-column PDF, HTML, or URLs (`--allow-network`) to Markdown, JSON, or chunks."),
    ("weavon redact", "Scrubs PII, API secrets, and EXIF, PNG, or GIF metadata deterministically before indexing."),
    ("--main-content and --clean", "Keeps the main article and strips navigation bars, raw HTML, and layout wrappers."),
    ("-t llm-markdown", "Applies article cleanup and relative link resolution in one output format."),
])}
<p class="prose">The same pipeline reads DOCX, ODT, EPUB, LaTeX, PDF, and all {D.NATIVE_INPUT_FORMATS} native input formats.</p>
</section>
<section id="chunks" aria-labelledby="chunks-title">
<h2 id="chunks-title">Chunks with heading context</h2>
<p class="prose"><code>weavon chunk</code> emits one JSON object per line, keeping the heading breadcrumb above each block.</p>
<pre><code>{{"index":1,"heading_path":["Install","macOS"],"markdown":"## macOS\\n\\nMove the program to a folder on your PATH.","token_estimate":14,"char_count":52,"block_start":2,"block_end":4,"metadata":{{}}}}</code></pre>
<p class="prose small muted">The token count is a fast estimate rather than one specific model tokenizer.</p>
</section>
<section id="llms-txt" aria-labelledby="llms-txt-title">
<h2 id="llms-txt-title">Generate llms.txt in batches</h2>
<p class="prose"><code>--emit-llms-txt</code> writes <code>llms.txt</code> and <code>llms-full.txt</code> for a whole folder, just like this site's <a href="./llms.txt">llms.txt</a>.</p>
</section>
<section id="pipeline" aria-labelledby="pipeline-title">
<h2 id="pipeline-title">Build the pipeline</h2>
<!--steps-->
</section>
{_related([
    ("./markitdown-alternative.html", "MarkItDown alternative", "Compare Weavon extract and redact against Python stacks."),
    ("./weavon-mcp.html", "Weavon MCP server", "Let agents search and read selected parts of a document."),
    ("./pdf-to-markdown-rust.html", "PDF to Markdown", "How the XY-cut multi-column PDF reader and OCR hook work."),
])}""",
    "howto": {
        "name": "Prepare a web page or PDF for a RAG pipeline with Weavon",
        "description": "Extract clean Markdown, scrub sensitive data, and split into heading-aware chunks for a vector store.",
        "time": "PT5M",
        "tools": ["Weavon"],
        "steps": [
            {"id": "step-extract", "name": "Extract the article", "text": "Keep the main content and write clean Markdown from a local file or URL.", "code": "weavon extract page.html --main-content --clean -o page.md"},
            {"id": "step-redact", "name": "Redact sensitive text", "text": "Optionally scrub PII, secrets, and image metadata before indexing.", "code": "weavon redact page.md --profile all --typed-placeholders -o safe.md"},
            {"id": "step-chunk", "name": "Split it into chunks", "text": "Write chunks of at most 512 estimated tokens as JSON Lines.", "code": "weavon chunk safe.md --max-tokens 512 -o chunks.jsonl"},
        ],
    },
    "faqs": [
        ("How do I convert a web page to Markdown for an LLM?", "Run `weavon extract https://example.com --allow-network --main-content -o page.md` or `weavon page.html --main-content -t llm-markdown -o page.md`."),
        ("What does weavon chunk output?", "It writes JSON Lines. Each chunk contains `heading_path`, `markdown`, `token_estimate`, `char_count`, and its block range."),
        ("How do I control chunk size?", "Pass `--max-tokens N` and optionally `--overlap-tokens M`. The token count is a fast estimate, not one model-specific tokenizer."),
        ("Can Weavon generate llms.txt files?", "Yes. `--emit-llms-txt` writes `llms.txt` and `llms-full.txt` for a batch of documents."),
        ("Can Weavon read PDF files for RAG?", "Yes. Weavon reads tagged and multi-column untagged PDFs natively, and passes scanned pages to `--ocr CMD` when provided."),
        ("Can I chunk documents in Node.js or the browser?", "Yes. The WebAssembly module and N-API bindings expose the same `chunk` operation, and the playground runs it locally."),
    ],
}

_TEXLIVE_INSTALL = "apt-get install texlive-xetex\npandoc report.md -o report.pdf"

PDF_NO_LATEX = {
    "title": "Convert Markdown to PDF without LaTeX using Weavon",
    "description": f"Convert Markdown to PDF without TeX Live, LaTeX, or headless Chrome. Weavon {V} writes PDF 1.7, PDF/A-2u, and PDF/UA-1 from one Rust binary, {WEAVON_MB} in v{RB}.",
    "h1": "Convert Markdown to PDF without LaTeX",
    "crumb": "PDF without LaTeX",
    "graph": GRAPH_HOWTO,
    "art": "docs",
    "answer": "Run `weavon paper.md --pdf-engine=embedded -o paper.pdf` to write tagged PDF 1.7 with bundled Croscore fonts, presets, SVG vectors, and zero TeX Live.",
    "body": f"""<section id="why" aria-labelledby="why-title">
<h2 id="why-title">Skip gigabytes of TeX Live</h2>
<p class="prose">Traditional Pandoc PDF builds install hundreds of megabytes of TeX packages or a headless browser. Weavon embeds a pure-Rust PDF engine inside the same binary, which is [[weavon_mb]] in [[binary_release]].</p>
{_swap(("Pandoc plus TeX Live", _TEXLIVE_INSTALL), ("Weavon alone", "weavon report.md --pdf-engine=embedded --pdf-preset=report -o report.pdf"))}
</section>
<section id="compare-engines" aria-labelledby="compare-engines-title">
<h2 id="compare-engines-title">PDF engine tradeoffs</h2>
<div class="table-scroll"><table id="pdf-engine-table"><caption class="sr-only">How Weavon embedded PDF compares with external PDF engines.</caption>
<thead><tr><th scope="col">Engine</th><th scope="col">Extra install</th><th scope="col">Runs in sandbox</th><th scope="col">Best fit</th></tr></thead>
<tbody>
<tr><th scope="row">Weavon <code>embedded</code></th><td>None ([[weavon_mb]] in [[binary_release]], optional font packs)</td><td>Yes, empty PATH</td><td>CI, Docker, browser WASM, reports, resumes, books, slides</td></tr>
<tr><th scope="row"><code>lualatex</code> or <code>xelatex</code></th><td>TeX Live (hundreds of MB to 4 GB)</td><td>Spawns external process</td><td>Complex raw TeX macros and academic journal classes</td></tr>
<tr><th scope="row"><code>weasyprint</code> or Chrome</th><td>Python plus Cairo or Chromium</td><td>Spawns external process</td><td>Complex CSS paged-media web layouts</td></tr>
</tbody></table></div>
</section>
<section id="included" aria-labelledby="included-title">
<h2 id="included-title">What works out of the box</h2>
{_checks([
    "Bundled Croscore Arimo and Cousine font subsets",
    "Six built-in YAML and CSS presets plus 2-column layout",
    "Pure-Rust SVG to PDF vector graphics and JPEG or PNG images",
    "PDF/A-2u archival and PDF/UA-1 accessibility structure tags",
    "Deterministic bytes via `SOURCE_DATE_EPOCH`",
    "Optional `weavon setup --fonts` packs for CJK, Arabic, and math",
])}
<p class="prose small muted">Raw TeX blocks emit <code>W_PDF_UNSUPPORTED_RAW_LATEX</code>, and non-Latin scripts require <code>weavon setup --fonts</code> or <code>--pdf-engine=lualatex</code>.</p>
</section>
<section id="steps" aria-labelledby="steps-title">
<h2 id="steps-title">Build your first PDF without LaTeX</h2>
<!--steps-->
</section>
{_related([
    ("./embedded-pdf.html", "Embedded PDF reference", "Full feature list, PDF presets, font packs, and known limits."),
    ("./pandoc-wasm-browser.html", "Browser WebAssembly", "Export Markdown to PDF 1.7 completely client-side."),
    ("./install.html", "Install Weavon", "Install the binary or use the Docker image built from scratch."),
])}""",
    "howto": {
        "name": "Convert Markdown to PDF without LaTeX",
        "description": "Install Weavon and generate a reproducible PDF 1.7 file from Markdown without installing TeX Live.",
        "time": "PT2M",
        "tools": ["Weavon"],
        "steps": [
            {"id": "step-install", "name": "Install Weavon", "text": f"Install a prebuilt archive with one shell command. The v{RB} archives are {RELEASE_ARCHIVE_RANGE} compressed.", "code": INSTALL_SH},
            {"id": "step-convert", "name": "Write PDF directly", "text": "Pass `--pdf-engine=embedded` and a preset to render PDF 1.7 in pure Rust.", "code": "weavon report.md --pdf-engine=embedded --pdf-preset=report -o report.pdf"},
            {"id": "step-docker", "name": "Run in CI or Docker", "text": "The container image uses a static musl binary and starts FROM scratch. You do not need TeX.", "code": 'SOURCE_DATE_EPOCH=1700000000 docker run --rm -v "$PWD:/data" \\\n  ghcr.io/weavon/weavon report.md --pdf-engine=embedded -o report.pdf'},
        ],
    },
    "faqs": [
        ("Can I convert Markdown to PDF without installing LaTeX?", "Yes, run `weavon report.md --pdf-engine=embedded -o report.pdf`. Local rendering writes PDF 1.7 directly in Rust without TeX Live or any external helper, while remote HTTPS images use `curl` when network access is allowed."),
        ("Does Weavon still support LaTeX PDF engines when I need them?", f"Yes. Weavon supports all 15 external `--pdf-engine` backends from Pandoc {P}, including `lualatex`, `xelatex`, `pdflatex`, `typst`, and `weasyprint`."),
        ("How does embedded PDF handle CJK or Arabic text?", "Bundled Croscore fonts cover Latin text inside the [[weavon_mb]] [[binary_release]] binary. Run `weavon setup --fonts cjk,arabic` once to install verified font packs, or pass `--pdf-engine=lualatex`."),
        ("Can I build PDFs inside a minimal Docker image?", "Yes. `ghcr.io/weavon/weavon` contains no shell and no TeX installation, yet generates PDF 1.7 directly."),
    ],
}

LUA_FILTERS = {
    "title": "Run Pandoc Lua filters in Rust with Weavon",
    "description": "Weavon embeds Lua 5.4.8 and LPeg 1.1.0 with [[lua_equal]] of [[lua_total]] Pandoc Lua APIs matching, plus pure-Rust sandboxed WebAssembly filters.",
    "h1": "Run Pandoc Lua and WASM filters in Rust",
    "crumb": "Lua filters",
    "graph": GRAPH_HOWTO,
    "art": "terminal",
    "answer": "Weavon compiles Lua 5.4.8 and LPeg 1.1.0 into the binary, matches all [[lua_equal]] of [[lua_total]] Pandoc Lua API names, and adds sandboxed `.wasm` filters.",
    "body": f"""<section id="parity" aria-labelledby="parity-title">
<h2 id="parity-title">Full Lua 5.4 API parity plus sandboxed WASM filters</h2>
{_tiles([
    ("filter", "[[lua_equal]] of [[lua_total]]", "Pandoc Lua APIs match"),
    ("gauge", "5.51 ms", "Lua filter startup CPU in release 0.1.0, Pandoc 3.13 needs 21.49 ms"),
    ("layers", "782 ms", "1.29 MB filter CPU in release 0.1.0, Pandoc 3.13 needs 4,887 ms"),
    ("shield", "WASM filters", "Pure-Rust sandbox with fuel and memory budgets"),
])}
</section>
<section id="example" aria-labelledby="example-title">
<h2 id="example-title">Your existing Lua filters run unchanged</h2>
<p class="prose">Pass <code>--lua-filter</code>, <code>-f reader.lua</code>, or <code>-t writer.lua</code> just as you do in Pandoc. You can also run sandboxed <code>.wasm</code> filters and sandboxed Lua inside <code>weavon server</code>.</p>
<pre><code>-- shift-headings.lua
function Header(el)
  el.level = math.min(el.level + 1, 6)
  return el
end</code></pre>
<pre><code>weavon guide.md --lua-filter shift-headings.lua -o guide.html
weavon guide.md --filter rewrite.wasm -o guide.html</code></pre>
</section>
<section id="api-coverage" aria-labelledby="api-coverage-title">
<h2 id="api-coverage-title">What is included in the filter runtime</h2>
{_checks([
    "Full `pandoc` module constructors and AST traversal",
    "`pandoc.utils`, `pandoc.path`, `pandoc.json`, and `pandoc.system`",
    "Bundled LPeg 1.1.0 and `re` grammar library",
    "Custom Lua readers (`-f custom.lua`) and writers (`-t custom.lua`)",
    "Pure-Rust `.wasm` filter engine (`#![forbid(unsafe_code)]`) with fuel, memory, and table limits",
    "Sandboxed Lua 5.4 support on `weavon server` HTTP endpoints",
])}
</section>
<section id="steps" aria-labelledby="steps-title">
<h2 id="steps-title">Test your Lua filters on Weavon</h2>
<!--steps-->
</section>
{_related([
    ("./pandoc-replacement.html", "Migration guide", "Link pandoc to Weavon so Makefiles run unchanged."),
    ("./pandoc-python-node-bindings.html", "Python and Node bindings", "Write typed AST filters directly in Python or TypeScript."),
    ("./pandoc-server-rust.html", "HTTP server", "Run sandboxed Lua filters safely inside weavon server."),
])}""",
    "howto": {
        "name": "Run existing Pandoc Lua filters with Weavon",
        "description": f"Install Weavon, run an existing Lua filter, and compare output bytes with Pandoc {P}.",
        "time": "PT3M",
        "tools": ["Weavon"],
        "steps": [
            {"id": "step-run", "name": "Run your Lua filter", "text": "Invoke Weavon with the same `--lua-filter` flag that Pandoc uses.", "code": "weavon doc.md --lua-filter filter.lua -o out.html"},
            {"id": "step-compat", "name": "Check exact Pandoc parity", "text": "Pass `--compat=pandoc` to verify byte-identical output against Pandoc.", "code": "weavon --compat=pandoc doc.md --lua-filter filter.lua -o weavon.html"},
            {"id": "step-wasm", "name": "Run a sandboxed WASM filter", "text": "Load a `.wasm` filter inside Weavon's fuel and memory sandbox.", "code": "weavon doc.md --filter filter.wasm -o out.html"},
        ],
    },
    "faqs": [
        ("How many Pandoc Lua APIs does Weavon support?", "All [[lua_equal]] of [[lua_total]] Pandoc Lua 5.4 API names match, including `pandoc.utils`, `pandoc.path`, `pandoc.json`, `pandoc.mediabag`, and LPeg 1.1.0."),
        ("How fast are Lua filters in Weavon?", "On the 1.29 MB Markdown identity Lua filter benchmark for release 0.1.0, Weavon takes 782.34 ms CPU compared with 4,887.11 ms in Pandoc 3.13, more than 6 times faster."),
        ("How do WebAssembly filters stay safe?", "The WASM filter engine is pure Rust with `#![forbid(unsafe_code)]` and enforces strict fuel, memory, and table budgets per run."),
        ("Can I write filters in Python or JavaScript instead of Lua?", "Yes. Both the Python package (`ctypes` or optional PyO3) and the Node.js package (WebAssembly or optional N-API) expose a typed Pandoc AST and a bottom-up `walk` function inside your host process."),
    ],
}

DOCX_DIFF = {
    "title": "Compare Word DOCX files with tracked changes in Weavon",
    "description": "Diff two Word DOCX or Markdown documents from the CLI with weavon diff. Export native Word tracked changes, PDF redlines, HTML, or CriticMarkup.",
    "h1": "Compare Word DOCX files with tracked changes",
    "crumb": "Word DOCX diff",
    "graph": GRAPH_HOWTO,
    "art": "diff",
    "answer": "`weavon diff old.docx new.docx -o redline.docx` compares documents semantically and writes native Word tracked changes, alongside lossless DOCX and PPTX round-trip.",
    "body": f"""<section id="semantic" aria-labelledby="semantic-title">
<h2 id="semantic-title">Semantic document diff, not noisy XML</h2>
<p class="prose">Zip-level XML diffs break whenever Word reorders attributes or splits runs. Weavon parses both files into a document tree and compares them block by block and word by word.</p>
<pre><code>weavon diff contract-v1.docx contract-v2.docx --author "Legal" -o redline.docx</code></pre>
</section>
<section id="outputs" aria-labelledby="outputs-title">
<h2 id="outputs-title">Six redline output formats</h2>
{_cmds([
    ("-o redline.docx", "Writes native Word `<w:ins>` and `<w:del>` tracked changes."),
    ("-o redline.pdf", "Writes a color-coded PDF 1.7 redline with no TeX installation."),
    ("-o redline.html", "Writes semantic HTML with `<ins>` and `<del>` elements."),
    ("-t criticmarkup", "Writes CriticMarkup insertions, deletions, and substitutions."),
    ("-t markdown", "Writes a readable Markdown diff for pull requests."),
    ("-t json", "Writes structured diff operations for automation and audits."),
])}
</section>
<section id="cross-format" aria-labelledby="cross-format-title">
<h2 id="cross-format-title">Compare across formats and languages</h2>
<p class="prose">Because diff operates on the parsed document tree, you can compare Markdown against DOCX, read tracked changes with <code>--track-changes=accept|reject|all</code>, or run <code>weavon.diff()</code> in Python, Node.js, HTTP, or the <a href="./playground.html">browser playground</a>.</p>
<pre><code>import weavon

docx_bytes = weavon.diff(old_md, new_md, "docx", author="Review")
pdf_bytes = weavon.diff(old_md, new_md, "pdf")</code></pre>
</section>
<section id="steps" aria-labelledby="steps-title">
<h2 id="steps-title">Generate a redline in three steps</h2>
<!--steps-->
</section>
{_related([
    ("./docx-to-markdown.html", "DOCX to Markdown", f"Convert Word files in {_DOCX_W:.2f} ms and configure Git diffs."),
    ("./markdown-to-pdf-without-latex.html", "PDF without LaTeX", "Learn how PDF redlines render with no TeX installed."),
    ("./pandoc-python-node-bindings.html", "Python and Node bindings", "Automate DOCX and PDF redlines inside backend services."),
])}""",
    "howto": {
        "name": "Generate a Word DOCX redline with tracked changes",
        "description": "Compare two document versions with weavon diff and output native Word tracked changes or a PDF redline.",
        "time": "PT2M",
        "tools": ["Weavon"],
        "steps": [
            {"id": "step-docx", "name": "Write Word tracked changes", "text": "Run `weavon diff` with an author name to emit native `<w:ins>` and `<w:del>` elements.", "code": 'weavon diff contract-v1.docx contract-v2.docx --author "Legal" -o redline.docx'},
            {"id": "step-pdf", "name": "Export a PDF redline", "text": "Switch the output extension to `.pdf` for a color redline without TeX.", "code": "weavon diff contract-v1.docx contract-v2.docx -o redline.pdf"},
            {"id": "step-repro", "name": "Pin timestamps for CI", "text": "Set `SOURCE_DATE_EPOCH` so repeated runs produce identical archive bytes.", "code": 'SOURCE_DATE_EPOCH=1700000000 weavon diff old.docx new.docx --author "CI" -o redline.docx'},
        ],
    },
    "faqs": [
        ("Do weavon diff redlines open as real tracked changes in Word?", "Yes. `weavon diff` writes native OOXML `<w:ins>` and `<w:del>` elements with author metadata that Microsoft Word, LibreOffice, and Google Docs display as tracked changes."),
        ("Can I diff two different formats, like Markdown and DOCX?", "Yes. Weavon parses both inputs into the same document tree before computing the block and word diff."),
        ("Can I generate a PDF redline without LaTeX?", "Yes. Pass `-o redline.pdf` and the embedded PDF engine draws insertions and deletions directly in pure Rust."),
        ("Can I try semantic diff in my browser?", "Yes. Open the playground, switch to the Diff tab, and compare documents locally in WebAssembly."),
    ],
}

SERVER_RUST = {
    "title": "Rust pandoc-server replacement for HTTP and CGI",
    "description": "Replace pandoc-server with weavon server. [[server_equal]] of [[server_total]] server matrix units match over HTTP and CGI, plus sandboxed Lua 5.4 and raw-byte /v1/convert routes.",
    "h1": "Serve document conversions over HTTP and CGI",
    "crumb": "HTTP server",
    "graph": GRAPH_HOWTO,
    "art": "speed",
    "answer": "`weavon server` drops in for `pandoc-server` and `pandoc-server.cgi`, and adds sandboxed Lua 5.4 filters, raw-byte `POST /v1/convert`, health checks, and Prometheus metrics.",
    "body": f"""<section id="server-parity" aria-labelledby="server-parity-title">
<h2 id="server-parity-title">Verified HTTP and CGI parity</h2>
{_tiles([
    ("server", "[[server_pct]]", "Server matrix units equal"),
    ("equal-ok", "[[server_groups_pass]] of [[server_groups]]", "HTTP and CGI parity groups pass"),
    ("check", "[[server_contracts_pass]] of [[server_contracts]]", "Contract cases pass"),
    ("size", "[[weavon_mb]]", "Single stripped [[binary_release]] binary"),
])}
</section>
<section id="routes" aria-labelledby="routes-title">
<h2 id="routes-title">Compatible routes plus fast native endpoints</h2>
<p class="prose">Start the server as <code>pandoc-server</code> for strict compat mode, or run <code>weavon server</code> for raw-byte native routes and sandboxed Lua 5.4 filter execution.</p>
{_cmds([
    ("POST / and /batch", "Full `pandoc-server` JSON API over HTTP and `pandoc-server.cgi`."),
    ("POST /v1/convert", "Takes raw document bytes and returns raw output, including `to=pdf` and sandboxed Lua."),
    ("POST /v1/diff", "Accepts a JSON body with `old`, `new`, and an optional `to` format, and returns semantic diffs or tracked-changes redlines."),
    ("POST /v1/chunk", "Returns JSON Lines RAG chunks for uploaded documents."),
    ("POST /v1/lint", "Runs DocOps and accessibility checks and returns JSON or SARIF."),
    ("GET /healthz and /metrics", "Readiness probe and Prometheus counters on the same port."),
])}
</section>
<section id="curl" aria-labelledby="curl-title">
<h2 id="curl-title">Convert raw bytes to PDF over HTTP</h2>
<pre><code>weavon server --port 3030
curl --data-binary @paper.md "http://localhost:3030/v1/convert?to=pdf" -o paper.pdf</code></pre>
<p class="prose">Every request honors deadlines and cancels cleanly on server shutdown. Run <code>dist</code> or <code>ghcr.io/weavon/weavon</code> with <code>--restart</code>, or build with <code>WEAVON_SOURCE=source</code> for <code>dist-lib</code> HTTP 500 panic recovery.</p>
</section>
<section id="steps" aria-labelledby="steps-title">
<h2 id="steps-title">Deploy the server</h2>
<!--steps-->
</section>
{_related([
    ("./weavon-mcp.html", "Weavon MCP server", "Serve six document tools over stdio or Streamable HTTP."),
    ("./pandoc-lua-filters-rust.html", "Lua and WASM filters", "How sandboxed Lua 5.4 and WASM filters execute safely."),
    ("./dashboard.html", "Compatibility report", "Inspect the [[server_deliberate]] deliberate server matrix differences."),
])}""",
    "howto": {
        "name": "Run Weavon as a document conversion HTTP server",
        "description": "Start weavon server, send a raw Markdown document to /v1/convert for PDF output, and check Prometheus metrics.",
        "time": "PT2M",
        "tools": ["Weavon", "curl"],
        "steps": [
            {"id": "step-start", "name": "Start the server", "text": "Launch `weavon server` on your chosen port.", "code": "weavon server --port 3030"},
            {"id": "step-convert", "name": "Convert raw bytes to PDF", "text": "Post Markdown directly to `/v1/convert?to=pdf` with no Base64 wrapper.", "code": 'curl --data-binary @paper.md "http://localhost:3030/v1/convert?to=pdf" -o paper.pdf'},
            {"id": "step-health", "name": "Monitor health and metrics", "text": "Use `/healthz` for health checks. Collect `/metrics` with Prometheus.", "code": "curl -s http://localhost:3030/healthz\ncurl -s http://localhost:3030/metrics | head"},
        ],
    },
    "faqs": [
        ("Is weavon server compatible with pandoc-server?", "Yes. [[server_groups_pass]] of [[server_groups]] parity groups pass over both HTTP and CGI, and [[server_equal]] of [[server_total]] server matrix units matched [[server_oracle]] ([[server_pct]]) when this was recorded for [[server_recorded_for]]."),
        ("Does weavon server support Lua filters safely?", "Yes. The server runs Lua 5.4 filters inside a sandboxed virtual environment with memory and execution bounds on `POST /v1/convert`."),
        ("How do native `/v1` routes differ from pandoc-server?", "`/v1/convert`, `/v1/chunk`, and `/v1/lint` take raw bytes, while `/v1/diff` takes JSON (`old`, `new`, optional `to`). `/v1/convert` and `/v1/diff` default to HTML and CriticMarkup respectively and can return PDF when requested, `/v1/chunk` returns JSON Lines, and `/v1/lint` returns diagnostics."),
        ("How do I turn off native routes for strict Pandoc parity?", "Pass `--compat=pandoc` or invoke the binary as `pandoc-server`, which disables all native routes."),
    ],
}

WASM_BROWSER = {
    "title": "Run Pandoc in the browser with WebAssembly using Weavon",
    "description": f"Convert Markdown, HTML, JSON, and PDF in a sandboxed browser module. The v{MV} weavon-wasm core is {WASM_CORE_GZ} gzipped, or {WASM_PDF_GZ} with PDF, with no npm dependencies.",
    "h1": "Convert documents in the browser with WebAssembly",
    "crumb": "Browser WebAssembly",
    "graph": GRAPH_HOWTO,
    "art": "coding",
    "answer": "The `weavon-wasm` crate runs Markdown, HTML, JSON, PDF, diff, chunk, and lint completely client-side with zero npm dependencies.",
    "body": f"""<section id="sizes" aria-labelledby="sizes-title">
<h2 id="sizes-title">Compact bundles with zero dependencies</h2>
{_tiles([
    ("globe", WASM_CORE_GZ, f"v{MV} core bundle gzipped"),
    ("pdf", WASM_PDF_GZ, f"v{MV} with PDF feature gzipped"),
    ("gauge", f'{D.WASM_SPEED["mdMs"]:.2f} ms', f'v{MV}, {D.WASM_SPEED["inputBytes"] / 1000:.0f} KB Markdown to HTML in {D.WASM_SPEED["runtime"]}'),
    ("code", "0 deps", "Plain ES module wrapper"),
])}
</section>
<section id="browser-code" aria-labelledby="browser-code-title">
<h2 id="browser-code-title">Load and convert in five lines</h2>
<p class="prose"><code>weavon.mjs</code> uses only standard <code>WebAssembly</code>, <code>TextEncoder</code>, and <code>TextDecoder</code>. It runs in every modern browser, Deno, Bun, and Node.js 22 or later.</p>
<pre><code>import {{ createWeavon }} from "./weavon.mjs";

const weavon = await createWeavon(fetch("./weavon_wasm.wasm"));
const html = weavon.convert({{ input: "# Hello\\n\\n$x^2$", from: "markdown", to: "html", math: "svg" }});
const pdf = weavon.convertBytes({{ input: "# Report", from: "markdown", to: "pdf" }});</code></pre>
<p class="section-link"><a class="text-link" href="./playground.html">Try the live WebAssembly playground<!--icon-arrow--></a></p>
</section>
<section id="ops" aria-labelledby="ops-title">
<h2 id="ops-title">Operations in the browser module</h2>
{_cmds([
    ("convert and convertBytes", "Converts Markdown, CommonMark, GFM, HTML, JSON, plain text, and PDF."),
    ("diff", "Generates HTML, CriticMarkup, Markdown, JSON, DOCX, or PDF redlines."),
    ("chunk", "Splits documents into RAG JSON Lines chunks with heading paths."),
    ("lint", "Checks accessibility and DocOps rules and returns human text, JSON, or SARIF."),
    ("sniffFormat", "Detects the document format from its leading bytes."),
    ("compat mode", f'Pass `compat: "pandoc-{P}"` for byte-identical Pandoc output.'),
])}
</section>
<section id="steps" aria-labelledby="steps-title">
<h2 id="steps-title">Build and load the WASM module</h2>
<!--steps-->
</section>
{_related([
    ("./playground.html", "Live playground", "Run weavon-wasm right now on your own files."),
    ("./pandoc-python-node-bindings.html", "Python and Node bindings", "Use N-API native bindings or WASM in Node.js and Vite."),
    ("./markdown-to-pdf-without-latex.html", "PDF without LaTeX", "See what the embedded PDF 1.7 engine supports."),
])}""",
    "howto": {
        "name": "Run Weavon WebAssembly in a web app",
        "description": "Compile weavon-wasm with the dist profile, copy the ES module wrapper, and call convert in the browser.",
        "time": "PT5M",
        "tools": ["Rust with wasm32-unknown-unknown target"],
        "steps": [
            {"id": "step-target", "name": "Add the WebAssembly target", "text": "Install the `wasm32-unknown-unknown` target with rustup.", "code": "rustup target add wasm32-unknown-unknown"},
            {"id": "step-build", "name": "Build the dist module", "text": "Compile `weavon-wasm` with the `pdf` feature to include client-side PDF output.", "code": "cargo build -p weavon-wasm --target wasm32-unknown-unknown --profile dist --features pdf"},
            {"id": "step-use", "name": "Instantiate in the browser", "text": "Load `weavon_wasm.wasm` through `crates/weavon-wasm/js/weavon.mjs`.", "code": 'import { createWeavon } from "./weavon.mjs";\nconst weavon = await createWeavon(fetch("./weavon_wasm.wasm"));\nconsole.log(weavon.convert({ input: "*Ready*", to: "html" }));'},
        ],
    },
    "faqs": [
        ("How big is the Weavon WebAssembly bundle?", f"The v{MV} dist core bundle is {WASM_CORE_GZ} gzipped ({WASM_CORE_RAW} raw), and adding `--features pdf` gives {WASM_PDF_GZ} gzipped ({WASM_PDF_RAW} raw). In v{MV}, the `dist-wasm` profile shrinks core to {WASM_DIST_GZ} gzipped."),
        ("Does it send user files to a server?", "No. Every conversion, diff, chunk, and lint operation executes locally inside WebAssembly linear memory."),
        ("Does the browser module need npm or wasm-bindgen?", "No. `weavon.mjs` is a standalone ES module with zero npm dependencies."),
        ("Which formats does weavon-wasm support?", "It reads Markdown, CommonMark, GFM, HTML, JSON, and born-digital PDF, and writes those formats plus plain text and PDF 1.7."),
    ],
}

PYTHON_NODE = {
    "title": "Python and Node.js bindings for Pandoc conversion without subprocesses",
    "description": f"Replace pypandoc and node-pandoc with Weavon {V}. Prebuilt ctypes Python wheels, bundled Node.js WebAssembly, plus optional PyO3 and N-API native builds.",
    "h1": "Convert documents in Python and Node without a subprocess",
    "crumb": "Python and Node",
    "graph": GRAPH_HOWTO,
    "art": "coding",
    "answer": f"Weavon {V} ships prebuilt Python ctypes wheels and bundled Node.js WebAssembly on PyPI and npm, with optional PyO3 and N-API native extensions built from source.",
    "body": f"""<section id="python" aria-labelledby="python-title">
<h2 id="python-title">Python with drop-in pypandoc and optional PyO3</h2>
<p class="prose">The PyPI wheels bundle <code>libweavon_c</code> over <code>ctypes</code> for zero-subprocess conversion, and load optional PyO3 from <code>bindings/python/native</code>. Use <code>weavon.compat</code> for <code>convert_text</code> and <code>convert_file</code>, or the CLI for flags like <code>--citeproc</code>.</p>
<pre><code>from weavon import compat as pypandoc

html = pypandoc.convert_text("# Hello", "html", format="md")
pypandoc.convert_file("report.md", "pdf", outputfile="report.pdf")</code></pre>
<p class="prose">Need native operations? Import <code>weavon</code> directly for <code>diff</code>, <code>chunk</code>, <code>lint</code>, and typed bottom-up AST filters with <code>parse</code>, <code>walk</code>, and <code>render</code>.</p>
</section>
<section id="node" aria-labelledby="node-title">
<h2 id="node-title">Node.js with WebAssembly, optional N-API, and Vite</h2>
<p class="prose">The npm package bundles WebAssembly (Markdown, HTML, JSON, plain text, and PDF) for Node.js 22 or later, and a cancel stops an async call in its worker thread. Use the CLI or optional N-API addon for all formats.</p>
<pre><code>import {{ loadWeavon, walk, strong }} from "weavon";

const weavon = await loadWeavon();
const doc = weavon.parse("Visit *world*.", {{ from: "markdown" }});
const out = weavon.render(walk(doc, {{ inline: (n) => (n.t === "Emph" ? strong(n.c) : undefined) }}), {{ to: "html" }});</code></pre>
<pre><code>// vite.config.js
import {{ weavonPlugin }} from "weavon/vite";
export default {{ plugins: [weavonPlugin()] }};</code></pre>
</section>
<section id="in-process-perf" aria-labelledby="in-process-perf-title">
<h2 id="in-process-perf-title">Why in-process calls matter</h2>
{_tiles([
    ("gauge", "ctypes + PyO3", "Prebuilt libweavon_c wheels plus optional source PyO3 extension"),
    ("code", "WASM + N-API", "Bundled Node 22+ WebAssembly plus optional source N-API addon"),
    ("shield", "64 MiB", "Sandboxed C ABI buffer limit"),
    ("package", "0 deps", "No runtime pip or npm dependencies"),
])}
</section>
<section id="steps" aria-labelledby="steps-title">
<h2 id="steps-title">Install the Python or Node package</h2>
<!--steps-->
</section>
{_related([
    ("./pandoc-wasm-browser.html", "Browser WebAssembly", "Run the exact same WASM module in browsers, Deno, and Bun."),
    ("./llm-rag-pipeline.html", "LLM and RAG", "Use weavon.chunk inside Python and Node AI pipelines."),
    ("./install.html", "Install Weavon", "All package managers, editor plugins, and CI integrations."),
])}""",
    "howto": {
        "name": "Install Weavon for Python or Node.js",
        "description": "Install the Weavon Python package from PyPI or the Node.js package from npm and run an in-process conversion.",
        "time": "PT1M",
        "tools": ["Python 3 or Node.js 22"],
        "steps": [
            {"id": "step-python", "name": "Install the Python package", "text": "Install prebuilt `libweavon_c` (`ctypes`) wheels from PyPI. Build `bindings/python/native` from source for optional PyO3 zero-copy bindings.", "code": PYTHON_INSTALL},
            {"id": "step-node", "name": "Install the Node.js package", "text": "Install `weavon` from npm with bundled WebAssembly for Node.js 22 or later. Build `bindings/node/native` from source for the optional N-API addon.", "code": NODE_INSTALL},
            {"id": "step-filter", "name": "Run a typed filter in process", "text": "Parse, walk, and render without spawning a separate filter executable.", "code": 'python3 -c \'import weavon; print(weavon.convert("*Fast*", "html", "markdown"))\''},
        ],
    },
    "faqs": [
        ("How does Weavon replace pypandoc?", "`weavon.compat` provides `convert_text`, `convert_file`, `get_pandoc_version`, `get_pandoc_formats`, and `get_pandoc_path` with no `pandoc` binary. `extra_args` accepts `-s`/`--standalone` (HTML and binary outputs), `--toc`, `--mathml`, `--mathjax`, `--katex`, `--math-svg`, and `--pdf-engine=embedded`."),
        ("How do the Python native bindings work?", "The PyPI package ships `libweavon_c` via `ctypes`. When you build the optional PyO3 extension from source (`bindings/python/native`), Weavon loads it automatically with zero-copy AST traversal."),
        ("How do the Node.js bindings work?", "The npm package bundles WebAssembly (Markdown, HTML, JSON, plain text, and PDF) for Node.js 22+ with TypeScript types, and a cancel stops an async call in its `worker_threads` worker. The optional Node-API addon (`bindings/node/native`) supplies all formats."),
        ("Can I write Pandoc AST filters in Python or TypeScript?", "Yes. Both bindings provide `parse`, bottom-up `walk`, node constructors, and `render` inside your host process."),
    ],
}

# --------------------------------------------------------------------------
# Core utility pages

_RELEASE_ROWS = "".join(
    f'<tr><th scope="row">{plat}</th><td><code>{target}</code></td>'
    f'<td class="num">{b_bytes / 1e6:.2f} MB ({b_bytes / 2**20:.2f} MiB)</td>'
    f'<td class="num">{a_bytes / 1e6:.2f} MB (<code>{ext}</code>)</td></tr>'
    for plat, target, _, b_bytes, ext, a_bytes in D.RELEASE_BINARY_SIZES
)

INSTALL = {
    "title": "Install Weavon on macOS, Linux, and Windows",
    "description": f"Install Weavon {V} with one line on macOS, Linux, or Windows, link it as pandoc, or install via Homebrew, Scoop, mise, Cargo, Docker, Python, or Node.",
    "h1": "Install Weavon",
    "crumb": "Install",
    "graph": ["HowTo", "BreadcrumbList", "FAQPage"],
    "scripts": ["install.js"],
    "answer": f"Run one line to install Weavon v{V} on macOS, Linux, or Windows, and add `--as-pandoc` to link the `pandoc` command.",
    "body": f"""<section id="steps" aria-labelledby="steps-title">
<h2 id="steps-title">Command line</h2>
<!--steps-->
</section>
<!--install-more-->
<section id="releases" aria-labelledby="releases-title">
<h2 id="releases-title">Prebuilt binaries</h2>
<p class="prose">The shell and PowerShell installers check the SHA-256 checksum of the archive before they install the binary.</p>
<p class="prose">To check an archive that you download yourself, put <code>SHA256SUMS.txt</code> from the same release in the same folder. Then run the first command on Linux or the second on macOS, and look for <code>OK</code> after the archive name.</p>
<pre><code>sha256sum --check --ignore-missing SHA256SUMS.txt
shasum -a 256 --check --ignore-missing SHA256SUMS.txt</code></pre>
<p class="prose">On Windows, put the name of your archive in place of <code>ARCHIVE.zip</code> and run this command in PowerShell. It prints <code>True</code> when the archive matches its row in <code>SHA256SUMS.txt</code>.</p>
<pre><code>$f = 'ARCHIVE.zip'; "$((Get-FileHash $f).Hash)  $f" -in (Get-Content SHA256SUMS.txt)</code></pre>
<p class="prose">The published macOS ARM64 v{RB} release binary is {WEAVON_MB}.</p>
<p class="prose small muted">The table shows the published v{RB} GitHub Release binary and archive sizes across all {D.RELEASE_TARGETS} targets.</p>
<p class="prose small muted">Linux GNU archives require <code>GLIBC_2.35</code> (Ubuntu 22.04 or Debian 12 and newer). Static <code>musl</code> archives for <code>x86_64</code> and <code>aarch64</code> cover Alpine and older Linux, and Linux PyPI wheels target <code>manylinux_2_28</code> (<code>GLIBC 2.28</code>).</p>
<div class="table-scroll"><table id="release-sizes"><caption class="sr-only">Stripped binary and compressed archive sizes for all {D.RELEASE_TARGETS} Weavon v{RB} release targets.</caption>
<thead><tr><th scope="col">Platform</th><th scope="col">Target</th><th scope="col" class="num">Stripped binary</th><th scope="col" class="num">Archive download</th></tr></thead>
<tbody>{_RELEASE_ROWS}</tbody></table></div>
</section>
<section id="source" aria-labelledby="source-title">
<h2 id="source-title">Build from source</h2>
<p class="prose">Requires Rust [[msrv]] or later and a C compiler.</p>
<pre><code>git clone https://github.com/weavon/weavon
cd weavon
cargo build --release -p weavon-cli</code></pre>
</section>
<section id="completions" aria-labelledby="completions-title">
<h2 id="completions-title">Shell completions</h2>
<pre><code>weavon completions zsh &gt; "${{fpath[1]}}/_weavon"</code></pre>
</section>""",
    "howto": {
        "name": "Install Weavon and use it as pandoc",
        "description": "Install the prebuilt Weavon command line with one line, check it, and make Weavon the pandoc command.",
        "time": "PT1M",
        "tools": ["A terminal, which is a shell on macOS and Linux or PowerShell on Windows"],
        "steps": [
            {"id": "step-install", "name": "Install Weavon", "text": f"On macOS or Linux, run `{INSTALL_SH}`. On Windows, run `{INSTALL_PS1}` in PowerShell.", "short": "Run on macOS or Linux, or select Windows above.", "code": INSTALL_SH},
            {"id": "step-check", "name": "Check the binary", "text": "Print the version.", "code": "weavon --version"},
            {"id": "step-link", "name": "Use Weavon as pandoc", "text": f"Run the installer with `--as-pandoc`, or run `weavon setup pandoc`. Under this name, `pandoc` behaves as Pandoc {P} with `pdflatex` for PDF, while `weavon` uses the built-in PDF engine.", "code": INSTALL_AS_PANDOC},
            {"id": "step-verify", "name": "Verify the pandoc link", "text": f"The first line is `pandoc {P}`, and the second line names Weavon.", "code": "pandoc --version"},
        ],
    },
    "faqs": [
        ("Which platforms have prebuilt Weavon binaries?", f"Version {V} ships macOS (ARM64, x86_64), Linux GNU (`GLIBC_2.35`), static Linux `musl` (`x86_64`, `aarch64`), and Windows x86_64 binaries, plus `manylinux_2_28` PyPI wheels. The v{RB} binaries are {RELEASE_BIN_RANGE}."),
        ("What do I need to build Weavon from source?", "You need Rust [[msrv]] or later and a C compiler, which compiles the bundled Lua 5.4.8 and LPeg 1.1.0 C sources."),
        ("How do I install the Python package?", "Run `pip install weavon`. Prebuilt wheels bundle `libweavon_c` via `ctypes` for macOS, Linux, and Windows, and the optional zero-copy PyO3 module builds from `bindings/python/native`."),
        ("How do I install the Node package?", "Run `npm install weavon` on Node.js 22 or later. The package bundles `weavon_wasm.wasm` with TypeScript types, and the optional N-API native addon builds from `bindings/node/native`."),
        ("How do I uninstall Weavon?", "Run `weavon setup pandoc --undo` to remove the `pandoc` link and put back a `pandoc` that the link replaced. Then delete the `weavon` binary, or run `cargo uninstall weavon-cli` for Cargo installs."),
    ],
}

BENCHMARKS = {
    "title": f"Weavon benchmarks against Pandoc {P}",
    "description": f"Median wall time, peak memory, binary size, PDF, and WebAssembly results for Weavon {MV} against Pandoc {P} on macOS, Linux, and Windows.",
    "h1": "Measured speed, memory, and binary size",
    "crumb": "Benchmarks",
    "graph": ["TechArticle", "Dataset", "BreadcrumbList"],
    "art": "speed",
    "answer": f"Every v{MV} number comes from a committed result file of GitHub Actions runners on macOS, Linux, and Windows, and Weavon writes identical bytes to Pandoc {P} in all {len(D.WALL_ROWS)} conversion workloads.",
}

DASHBOARD = {
    "title": f"Weavon compatibility report for Pandoc {P}",
    "description": f"The status of every Pandoc {P} input format, output format, extension, and option in Weavon, with conformance, test suite, corpus, and server results.",
    "h1": f"How close Weavon is to Pandoc {P}",
    "crumb": "Compatibility",
    "graph": ["Dataset", "BreadcrumbList"],
    "scripts": ["dashboard.js"],
    "answer": f"Weavon passes [[units_pass]] of [[units_total]] conformance units against Pandoc {P} ([[units_pct]]). [[deliberate_units]] units differ on purpose, and 0 units regress.",
}

PLAYGROUND = {
    "title": "Weavon playground, convert documents in your browser",
    "description": "Convert Markdown and HTML to HTML, Markdown, JSON, or PDF in your browser with the Weavon WebAssembly module, and diff, chunk, lint, and sniff offline.",
    "h1": "Convert documents in your browser",
    "crumb": "Playground",
    "graph": ["WebApplication", "BreadcrumbList"],
    "scripts": ["playground.js"],
    "og_type": "website",
    "answer": "Runs the Weavon WebAssembly module locally on your machine, so no document leaves your browser.",
}

NOT_FOUND = {
    "title": "Page not found, Weavon",
    "description": "The page does not exist. Go to the Weavon overview, the playground, or the compatibility report.",
    "h1": "We could not find that page",
    "text": "The link may be old, or the address may have a typing error. Pick one of the core pages below.",
}

ARTICLES = {
    "better-pandoc.html": BETTER_PANDOC,
    "pandoc-replacement.html": PANDOC_REPLACEMENT,
    "faster-pandoc.html": FASTER_PANDOC,
    "best-pandoc-alternative.html": BEST_ALTERNATIVE,
    "pandoc-vs-weavon.html": VERSUS,
    "llm-rag-pipeline.html": LLM_RAG,
    "markdown-to-pdf-without-latex.html": PDF_NO_LATEX,
    "pandoc-lua-filters-rust.html": LUA_FILTERS,
    "docx-diff-tracked-changes.html": DOCX_DIFF,
    "pandoc-server-rust.html": SERVER_RUST,
    "pandoc-wasm-browser.html": WASM_BROWSER,
    "pandoc-python-node-bindings.html": PYTHON_NODE,
    "install.html": INSTALL,
    **build_v2_articles({
        "tiles": _tiles,
        "cards": _cards,
        "checks": _checks,
        "cmds": _cmds,
        "swap": _swap,
        "related": _related,
        "install_sh": INSTALL_SH,
        "install_as_pandoc": INSTALL_AS_PANDOC,
    }),
}

# --------------------------------------------------------------------------
# LLMs files

LLMS_TXT = f"""# Weavon

> Weavon {V} is an independent document converter in Rust compatible with Pandoc {P}. It reads [[native_in]] formats and writes [[native_out]] formats in native mode ([[in_total]] and [[out_total]] in Pandoc {P} compat mode), matches [[units_pass]] of [[units_total]] conformance units ([[units_pct]]), and adds an embedded PDF engine, lossless DOCX and PPTX round-trip, sandboxed WASM filters, MCP, LSP, live preview, extract, and redact. The stripped macOS ARM64 release binary of v{RB} is {WEAVON_MB}. Weavon was built with AI coding tools against the Pandoc manual and the Pandoc program as a black-box test oracle, holds no Pandoc Haskell source or test files, and tracks permissively licensed companion libraries in `THIRD_PARTY_NOTICES.md`. It owes its design to John MacFarlane and the Pandoc contributors, is free software under MIT or Apache-2.0, and is not affiliated with or endorsed by John MacFarlane or the Pandoc project.

## Direct answers

- [[units_pass]] of [[units_total]] conformance units are equal to Pandoc {P} ([[units_pct]]), and [[byte_identical]] of them are byte-identical. [[deliberate_units]] units differ on purpose, and 0 units regress.
- [[server_equal]] of [[server_total]] server matrix units were equal over HTTP and CGI ([[server_pct]]) when this was recorded for [[server_recorded_for]] against [[server_oracle]], and [[server_deliberate]] units differ on purpose.
- [[lua_equal]] of [[lua_total]] Pandoc Lua 5.4 API names are equal ([[lua_pct]]).
- [[in_pass]] of [[in_total]] input formats and [[out_pass]] of [[out_total]] output formats pass, and so do [[ext_pass]] of [[ext_total]] extensions and [[opt_pass]] of [[opt_total]] options. No entry fails.
- [[crates_forbid]] of [[crates]] workspace crates enforce `#![forbid(unsafe_code)]` (only `weavon-c`, `weavon-lua`, and `weavon-wasm` use audited FFI and WebAssembly boundary code, and `weavon-alloc` uses audited code in the global allocator).
- Syntax highlighting covers all [[highlight_langs]] of [[highlight_langs]] Pandoc built-in languages using [[highlight_kde]] KDE language definitions (plus the shared Alerts helper) and [[highlight_rust]] Rust definitions written for Weavon, with 0 differences across [[highlight_replay]] replay cases.
- On {D.WALL_METHOD["machine"]}, across {len(D.WALL_ROWS)} workloads ({D.INPUT_TEXT} inputs, {D.INPUT_DOCX} DOCX), Weavon {MV} is [[speed_span]] faster than Pandoc {P} and uses [[rss_min]] to [[rss_max]] times lower peak RSS ([[rss_weavon]] vs [[rss_pandoc]]). All 11 outputs are byte-identical with `--compat=pandoc`.
- Cold start (`--version`) takes [[cold_weavon]] and {COLD_W_RSS} for Weavon {MV}, and [[cold_pandoc]] and {COLD_P_RSS} for Pandoc {P}.
- The macOS ARM64 release binary of v{RB} is {WEAVON_BYTES:,} bytes ([[weavon_mb]], [[weavon_mib]]), [[size_ratio]] times smaller than Pandoc {P} ([[pandoc_mb]]), and links only `/usr/lib/libSystem.B.dylib` on macOS. Published v{RB} CI release binaries across all {D.RELEASE_TARGETS} targets are {RELEASE_PLATFORM_SUMMARY}, with compressed downloads from {RELEASE_ARCHIVE_RANGE}.
- Weavon defaults to MathML for HTML math to match Pandoc 3.11 and later. Pass `--math-method=plain` to Weavon for legacy `<span>` math when comparing against Pandoc 3.10 or earlier.
- `--pdf-engine=embedded` writes PDF 1.7, PDF/A-2u, and PDF/UA-1 with bundled Croscore Arimo and Cousine font subsets, pure-Rust SVG to PDF vector graphics, 6 YAML and CSS presets, CSS Paged Media, Knuth-Plass line breaking, and 2-column layout with zero TeX. CJK, Arabic, and extended math scripts use `weavon setup --fonts`.
- Native capabilities include lossless DOCX and PPTX round-trip (`--track-changes=accept|reject|all`), pure-Rust sandboxed `.wasm` filters (`#![forbid(unsafe_code)]`), prebuilt Python `ctypes` wheels (optional PyO3 from source) and Node.js WebAssembly (optional N-API from source), sandboxed Lua 5.4 on `weavon server`, `weavon mcp`, `weavon lsp`, `weavon preview`, `weavon extract`, `weavon redact`, `weavon git-setup`, live CSV, TSV, XLSX, and JSON `x_include`, multi-target book builds, and 6 `weavon init --template` scaffolds.
- Version {V} matches [[units_pass]] of [[units_total]] conformance units with [[deliberate_units]] intentional differences, and adds Word to PDF conversion with open substitutes for the Office fonts (`weavon setup --fonts office`), `weavon setup pandoc`, `--max-memory`, `weavon mcp --max-input`, one `W_PDF_MATH_FALLBACK` event in `weavon audit` for each formula that the embedded PDF engine cannot typeset, and terminal progress.
- Weavon also has Notion (`-f notion`), Confluence (`-f confluence`), and Google Docs (`-f html`) import, `x_charts` data charts, `weavon merge`, `weavon audit`, built-in PDF/A-2u and PDF/UA-1 structural compliance checks (`--pdf-check`), font collections and CID-keyed CFF fonts in embedded PDF, static Linux `musl` binaries, and `PANDOC_DATA_DIRS` lookup.
- On {WHERE} (`tools/bench/suite.py`), Weavon {MV} embedded PDF compiles an 8-section Markdown report in {_PDF_W_MS:.2f} ms ({_PDF_W_RSS:.1f} MiB peak memory), compared with {_PDF_PY_MS:,.2f} ms in Pandoc {P} with Typst and {_PDF_PT_MS:,.2f} ms in Pandoc {P} with Tectonic on the same Markdown input. Native {_PDF_Y_VER} (`.typ`) takes {_PDF_Y_MS:.2f} ms and native {_PDF_T_VER} (`.tex`) takes {_PDF_T_MS:.2f} ms.
- Install on macOS and Linux with `{INSTALL_SH}` (add `sh -s -- --as-pandoc` to link `pandoc`). On Windows run `{INSTALL_PS1}` in PowerShell. Homebrew uses `{BREW_INSTALL}`, mise uses `{MISE_INSTALL}`, and Cargo uses `{CARGO_BINSTALL}`.
- Share an idea or a feature request in [GitHub Discussions]({D.IDEAS_URL}). Report a bug in [GitHub Issues]({D.ISSUES_URL}).

## Pages

- [Overview]({D.SITE_URL}/) shows what Weavon is, the live browser workbench, measured parity, speed, native mode, and known limits.
- [Playground]({D.SITE_URL}/playground.html) runs the WebAssembly module in the browser.
- [Benchmarks]({D.SITE_URL}/benchmarks.html) has all 11 v{MV} workloads against Pandoc {P} on macOS, Linux, and Windows, the PDF engine results, SVG plots, and the method.
- [Compatibility]({D.SITE_URL}/dashboard.html) gives the status of each format, extension, option, and deliberate difference.
- [Proof]({D.SITE_URL}/proof.html) links each conformance, speed, and memory number to its result file and to the command that writes it, and shows the checks that have no run yet as pending.
- [Install]({D.SITE_URL}/install.html) covers one-line installers, Homebrew, Scoop, mise, Cargo, GitHub Actions, Docker, pre-commit, Python, Node.js, VS Code, Neovim, Vim, and the pandoc link.
- [Pandoc in Rust]({D.SITE_URL}/pandoc-rust.html) explains the Rust architecture, provenance, safety, and drop-in migration.
- [Weavon vs Carta]({D.SITE_URL}/weavon-vs-carta.html) compares the scope of Weavon and Carta 0.0.16.
- [Weavon vs ferrodoc]({D.SITE_URL}/weavon-vs-ferrodoc.html) compares the scope of Weavon and ferrodoc 1.0.1.
- [DOCX to Markdown]({D.SITE_URL}/docx-to-markdown.html) covers fast Word conversion, tracked changes, lossless round-trip, and Git diffs.
- [PDF to Markdown in Rust]({D.SITE_URL}/pdf-to-markdown-rust.html) covers structure-tree and XY-cut multi-column PDF extraction with an optional OCR hook.
- [MarkItDown alternative]({D.SITE_URL}/markitdown-alternative.html) compares single-binary Rust extraction, chunking, and PII redaction with MarkItDown.
- [Weavon MCP server]({D.SITE_URL}/weavon-mcp.html) gives AI agents six document tools over stdio and Streamable HTTP.
- [Weavon LSP and preview]({D.SITE_URL}/weavon-lsp.html) covers editor diagnostics, outline, hover, completion, and live hot-reload preview.
- [Migration guide]({D.SITE_URL}/pandoc-replacement.html) shows how to run Weavon as pandoc, and where the output can differ.
- [Performance deep dive]({D.SITE_URL}/faster-pandoc.html) has the speed and memory results on {WHERE}.
- [Native workflows]({D.SITE_URL}/better-pandoc.html) covers project templates, multi-target books, watch, lint, diagrams, and static site dialects.
- [Compare tools]({D.SITE_URL}/pandoc-vs-weavon.html) puts Pandoc {P}, Carta, ferrodoc, and Weavon side by side.
- [Alternatives]({D.SITE_URL}/best-pandoc-alternative.html) explains how to choose a document converter.
- [PDF without LaTeX]({D.SITE_URL}/markdown-to-pdf-without-latex.html) shows how to convert Markdown to PDF 1.7 without TeX Live.
- [Embedded PDF]({D.SITE_URL}/embedded-pdf.html) gives the pure-Rust PDF engine details, presets, font packs, and limits.
- [LLM and RAG]({D.SITE_URL}/llm-rag-pipeline.html) covers clean Markdown, redaction, and JSON Lines chunks.
- [Lua and WASM filters]({D.SITE_URL}/pandoc-lua-filters-rust.html) covers Lua 5.4.8, LPeg 1.1.0, [[lua_equal]] of [[lua_total]] Pandoc Lua APIs, and sandboxed `.wasm` filters.
- [Word DOCX diff]({D.SITE_URL}/docx-diff-tracked-changes.html) covers semantic diff with native Word tracked changes and PDF redlines.
- [HTTP server]({D.SITE_URL}/pandoc-server-rust.html) covers the drop-in pandoc-server, CGI mode, sandboxed Lua, and raw-byte REST endpoints.
- [Browser WebAssembly]({D.SITE_URL}/pandoc-wasm-browser.html) covers client-side conversion, diff, chunk, and lint in WebAssembly.
- [Python and Node bindings]({D.SITE_URL}/pandoc-python-node-bindings.html) covers prebuilt Python ctypes wheels (optional PyO3), bundled Node.js WebAssembly (optional N-API), pypandoc compat, and the Vite plugin.

## Data

- [facts.json]({D.SITE_URL}/data/facts.json) holds key facts with their sources.
- [latest.json]({D.SITE_URL}/data/latest.json) holds the compatibility report.
- [benchmarks-{D.MEASURED_VERSION}.json]({D.SITE_URL}/data/benchmarks-{D.MEASURED_VERSION}.json) holds the v{D.MEASURED_VERSION} benchmark tables.
- [proof.json]({D.SITE_URL}/data/proof.json) holds each number of the proof page with its file and JSON pointer.
- [proof.schema.json]({D.SITE_URL}/data/proof.schema.json) is the schema of a receipt for a pending check.
- [llms-full.txt]({D.SITE_URL}/llms-full.txt) is the complete reference in one file.

## Optional

- [Source code]({D.REPO_URL})
- [Releases]({D.REPO_URL}/releases)
- [Ideas]({D.IDEAS_URL})
- [Issues]({D.ISSUES_URL})
- [Atom feed]({D.SITE_URL}/feed.xml)
"""


def llms_full(latest: dict, bench: dict) -> str:
    def names(key: str, status: str) -> str:
        return ", ".join(entry["name"] for entry in latest[key] if entry["status"] == status) or "none"

    wall = "\n".join(
        f"| {r['name']} | {r['weavonMs']:,.2f} ms | {r['pandocMs']:,.2f} ms | {r['speedup']:.1f}x | {r['weavonPeakRssMiB']:.1f} MiB | {r['pandocPeakRssMiB']:.1f} MiB |"
        for r in bench["wallTime"]["rows"]
    )
    summary = "\n".join(f"| {r['name']} | {r['weavon']} | {r['pandoc']} | {r['ratio']} |" for r in bench["release"]["summary"])
    differences = "\n".join(f"- {a}. {b}" + ("" if c.startswith("None") else f" To work around it, {c[0].lower()}{c[1:]}") for a, b, c in D.DIFFERENCES)
    inputs = ", ".join(entry["name"] for entry in latest["inputFormats"])
    outputs = ", ".join(entry["name"] for entry in latest["outputFormats"])
    server = latest["summary"]["server"]
    deliberate = "\n".join(f"  - {g['id']} covers {g['units']} units. {g['reason']}" for g in server["deliberateGroups"])
    return f"""# Weavon complete reference

> Weavon is an independent document converter in Rust compatible with Pandoc {P}. This file describes version {V}. Weavon is free software under the MIT licence or the Apache License 2.0. The source is at {D.REPO_URL} and the website is at {D.ORIGIN}. Weavon owes its design to John MacFarlane and the Pandoc contributors, and is not affiliated with or endorsed by John MacFarlane or the Pandoc project.

## What Weavon is

Weavon reads and writes the formats of Pandoc {P}, and it accepts the same command-line options. For most documents, its output is equal to the output of Pandoc {P}, byte for byte. Weavon was built with heavy use of AI coding tools against the Pandoc manual, documented interfaces, and the Pandoc program run as a black-box test oracle. The repository contains no Pandoc Haskell source code and no Pandoc test files, and project rules forbid reading Pandoc's Haskell source. Permissively licensed companion libraries are tracked in `THIRD_PARTY_NOTICES.md`, and GPL Pandoc assets are excluded.

## Measured compatibility

These results were measured for Weavon {D.MEASURED_RELEASE} against Pandoc {P} on {D.MEASURED_DATE}, except where a line names an earlier release. Equal means the same output, the same warnings, and the same exit code.

- In the conformance harness, [[units_pass]] of [[units_total]] units are equal ([[units_pct]]). [[byte_identical]] units are byte-identical, {D.CONFORMANCE['skipped']} units are skipped, [[deliberate_units]] units differ on purpose, and {D.CONFORMANCE['regressions']} units regress. Each deliberate unit is an oracle crash or a Haskell stack trace.
- [[in_pass]] of [[in_total]] input formats pass. The partial ones are {names("inputFormats", "partial")}.
- [[out_pass]] of [[out_total]] output formats pass. The partial ones are {names("outputFormats", "partial")}, and {names("outputFormats", "not_applicable")} has no oracle comparison, because PDF needs an external engine.
- [[ext_pass]] of [[ext_total]] extensions pass.
- [[opt_pass]] of [[opt_total]] options pass. The partial ones are {names("options", "partial")}, and the ones that do not apply are {names("options", "not_applicable")}.
- [[suite_pass]] of [[suite_total]] {D.PANDOC_TESTSUITE['oracle']} test suite tests pass. Of the [[suite_fail]] failures, [[suite_regressions]] are regressions against the test suite baseline, and `docs/PANDOC_TESTSUITE.md` gives the cause of each failure. The Pandoc test tree has [[suite_units]] tests. [[suite_not_applicable]] of them are Haskell unit tests inside Pandoc, which are not applicable to a black-box run, so these numbers do not count them.
- [[corpus_pass]] of [[corpus_total]] real-document conversions are equal, over [[corpus_docs]] open-licence documents and the [[corpus_formats]] output formats html, json, and markdown.
- These server results were recorded for {server["recordedFor"]} against {server["oracle"]}. {server["contractCasesPass"]} of {server["contractCases"]} server contract cases pass, and {server["parityGroupsPass"]} of {server["parityGroups"]} parity groups pass over HTTP and CGI ({server["checksPass"]} of {server["checks"]} checks). Each unit of the other groups, checks, and contract cases that differs is deliberate. The full server matrix has {server["matrixEqual"]:,} of {server["matrixTotal"]:,} equal units, and the {server["deliberate"]} other units are deliberate.
{deliberate}
- [[lua_equal]] of [[lua_total]] Pandoc Lua API names match.
- Syntax highlighting covers all [[highlight_langs]] of [[highlight_langs]] Pandoc built-in languages using [[highlight_kde]] KDE language definitions (plus the shared Alerts helper) and [[highlight_rust]] Rust definitions written for Weavon, with 0 differences across [[highlight_replay]] replay cases.

The input formats are {inputs}.

The output formats are {outputs}.

## Differences from Pandoc that a user can see

{differences}

## Compat mode and native mode

- Compat mode starts when you run the program as pandoc through a link, or when you give --compat=pandoc. Weavon then behaves as Pandoc {P} and the native features are off. Versioned --compat aliases remain accepted for older scripts. Compat mode reads no configuration file and makes no network request that Pandoc would not make.
- Native mode starts when you run the program as weavon. Weavon accepts the same command line and adds native workflows. Each native extension has the prefix x_.

## Native subcommands and features

- `weavon init --template NAME` scaffolds complete starter projects (`paper`, `resume`, `book`, `slides`, `invoice`, `report`).
- `weavon build` converts folders or multi-target `weavon.yaml` book projects (`pdf`, `epub`, `docx`, `html`, and `search.json`) in parallel with `-j N`, and supports live CSV, TSV, XLSX, and JSON tables via `x_include`.
- `weavon preview FILE` serves a local hot-reload browser preview for HTML, slides, or PDF, updating automatically when inputs or includes change.
- `weavon extract INPUT` extracts Office files, multi-column PDFs, HTML, or web URLs (`--allow-network`) to Markdown, JSON, or RAG chunks, with an optional `--ocr CMD` hook for scanned PDF pages.
- `weavon redact INPUT` deterministically scrubs PII, API secrets, custom terms, glob patterns, and EXIF, PNG, or GIF image metadata, with text or JSON audit reports.
- `weavon diff OLD NEW` performs semantic block and word diffing into Word tracked changes, PDF redlines, CriticMarkup, HTML, Markdown, or JSON, alongside lossless DOCX and PPTX round-trip (`--track-changes=accept|reject|all`).
- `weavon chunk` writes JSON Lines chunks for RAG, with `heading_path`, `markdown`, `token_estimate`, `char_count`, `block_start`, and `block_end`.
- `weavon lint` checks 10 accessibility and DocOps rules and writes human text, JSON, or SARIF 2.1.0, and `weavon fmt` formats Markdown without changing the parsed AST.
- `weavon mcp` runs the Model Context Protocol server over stdio or Streamable HTTP (`/mcp`) exposing `find`, `inspect`, `read`, `edit`, `check`, and `convert` with `--root` and `--sandbox` controls.
- `weavon lsp` runs the Language Server Protocol server with diagnostics, outline, definitions, references, hover, completion, formatting, quick fixes, and optional `--preview`.
- `weavon git-setup` configures Git textconv diffs for Office and PDF files.
- `weavon merge` runs a mail merge from a template and rows of data, and `weavon audit` writes structured loss reports.
- Native mode imports Notion exports (`-f notion`) and Confluence exports (`-f confluence`), cleans Google Docs HTML (`-f html`), and draws data charts with `x_charts`.
- `--filter FILE.wasm` executes pure-Rust sandboxed WebAssembly filters (`#![forbid(unsafe_code)]`) with fuel, memory, and table budgets.
- `weavon server` is compatible with `pandoc-server`, supports sandboxed Lua 5.4 filters on `POST /v1/convert`, and serves `GET /healthz`, `GET /metrics`, raw-byte `POST /v1/convert`, `/v1/chunk`, and `/v1/lint`, and JSON-body `POST /v1/diff`.

## Embedded PDF engine

`--pdf-engine=embedded` writes PDF 1.7 directly from the document tree, in pure Rust, and its Weavon crates forbid unsafe code. Local rendering needs no TeX Live and runs no external program, so it works with `--sandbox` and an empty `PATH`, while remote HTTPS images use `curl` when network access is allowed. Weavon bundles Croscore Arimo and Cousine TrueType font subsets, pure-Rust SVG to PDF vector graphics, PDF/A-2u archival output, PDF/UA-1 accessibility tagging, built-in structural compliance checks (`--pdf-check`, not an external veraPDF certification), six YAML and CSS presets (`article`, `report`, `book`, `letter`, `resume`, `slides`), and 2-column layout. Version {V} adds CSS Paged Media (`@page`, `break-inside`, `target-counter`, and flexbox), Knuth-Plass line breaking with hyphenation, TrueType and OpenType font collections, and CID-keyed CFF fonts. With `SOURCE_DATE_EPOCH` set, the bytes are deterministic on each run. For CJK, Arabic, or extended math scripts, install SHA-256 verified font packs with `weavon setup --fonts cjk,arabic,math`, or use an external engine such as `--pdf-engine=lualatex`. Raw LaTeX gives the warning `W_PDF_UNSUPPORTED_RAW_LATEX`.

## PDF reader

Weavon reads born-digital PDFs in native mode. A tagged PDF gives its blocks from the structure tree, and an untagged multi-column page uses an XY-cut layout engine to recover reading order, headings, paragraphs, lists, and tables. Scanned image pages emit `W_PDF_SCANNED_PAGE_NEEDS_OCR` unless you pass `--ocr CMD` to `weavon extract`.

## Bindings and embedding

- Rust uses the `weavon` crate, with Cargo features per format group. `PolicyHost` limits files, URL hosts, and external programs.
- The C ABI is `weavon-c` with `include/weavon.h`, running sandboxed in-memory conversion, diff, chunk, and lint with 64 MiB limits.
- Python installs with `pip install weavon`, shipping `libweavon_c` via `ctypes` and a `pypandoc` compat module (the optional zero-copy PyO3 extension builds from `bindings/python/native`).
- Node.js installs with `npm install weavon`, shipping bundled `weavon_wasm.wasm`, TypeScript AST types, and a Vite plugin (the optional N-API native addon builds from `bindings/node/native`).

## WebAssembly

The `weavon-wasm` crate builds a browser module with an ES module wrapper in `crates/weavon-wasm/js/weavon.mjs` and zero npm dependencies. The operations are `convert`, `convertBytes`, `convertWithLog`, `convertBytesWithLog`, `diff`, `chunk`, `lint`, `sniffFormat`, and `version`. With the `dist` profile, the v{MV} core bundle is {WASM_CORE_GZ_BYTES} ({WASM_CORE_GZ}) gzipped ({WASM_CORE_RAW} raw). In v{MV}, adding `--features pdf` gives {WASM_PDF_GZ_BYTES} ({WASM_PDF_GZ}) gzipped ({WASM_PDF_RAW} raw). The v{MV} `dist` module converts {D.WASM_SPEED['inputBytes'] / 1000:.0f} KB of Markdown to HTML in {D.WASM_SPEED['mdMs']:.2f} ms ({D.WASM_SPEED['cmMs']:.2f} ms for CommonMark) in {D.WASM_SPEED['runtime']} on {WHERE}. The playground at {D.SITE_URL}/playground.html runs it locally.

## Benchmarks

On {D.WALL_METHOD["machine"]}, measured on {D.WALL_METHOD["date"]} across {len(D.WALL_ROWS)} workloads ({D.INPUT_TEXT} inputs, {D.INPUT_DOCX} DOCX), Weavon {MV} is [[speed_span]] faster than Pandoc {P} and uses [[rss_min]] to [[rss_max]] times lower peak RSS, with byte-equal output in all 11 cases. Each number is the median of {D.WALL_METHOD["runs"]} interleaved runs after {D.WALL_METHOD["warmup"]} warm-up runs.

| Conversion | Weavon {MV} | Pandoc {P} | Speedup | Weavon peak RSS | Pandoc peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: |
{wall}

Cold start (`--version`) takes [[cold_weavon]] and {COLD_W_RSS} for Weavon {MV}, and [[cold_pandoc]] and {COLD_P_RSS} for Pandoc {P}.

The macOS ARM64 release binary of Weavon {RB} is {WEAVON_BYTES:,} bytes ([[weavon_mb]], [[weavon_mib]]), [[size_ratio]] times smaller than Pandoc {P} ({D.BINARY_BYTES['pandoc']:,} bytes), and links only `/usr/lib/libSystem.B.dylib` on macOS. Published v{RB} CI release binaries across all {D.RELEASE_TARGETS} targets are {RELEASE_PLATFORM_SUMMARY}, with compressed downloads from {RELEASE_ARCHIVE_RANGE}.

Weavon defaults to MathML for HTML math to match Pandoc 3.11 and later, and passing `--math-method=plain` to Weavon emits legacy `<span>` math for comparisons with Pandoc 3.10 or earlier.

This table preserves the release 0.1.0 CPU summary measured on {bench["release"]["method"]["date"]}.

| Measurement | Weavon | Pandoc | Weavon to Pandoc ratio |
| --- | ---: | ---: | ---: |
{summary}

On {WHERE} (`tools/bench/suite.py`, measured {D.WALL_METHOD["date"]}), Weavon {MV} embedded PDF compiles an 8-section Markdown report in {_PDF_W_MS:.2f} ms ({_PDF_W_RSS:.1f} MiB), compared with {_PDF_PY_MS:,.2f} ms in Pandoc {P} with Typst ({_PDF_PY_RSS:.1f} MiB) and {_PDF_PT_MS:,.2f} ms in Pandoc {P} with Tectonic ({_PDF_PT_RSS:.1f} MiB) on the same Markdown input. Native {_PDF_Y_VER} (`.typ`, {_PDF_Y_RSS:.1f} MiB) takes {_PDF_Y_MS:.2f} ms and native {_PDF_T_VER} (`.tex`, {_PDF_T_RSS:.1f} MiB) takes {_PDF_T_MS:.2f} ms.

## Safety

Weavon treats each input as untrusted. [[crates_forbid]] of [[crates]] workspace crates enforce `#![forbid(unsafe_code)]`, and readers enforce strict nesting, size, table, and archive limits without panicking. The `dist` CLI and published container image use `panic = "abort"` (exit code 62 on internal error), while `dist-lib` keeps `panic = "unwind"` for the C ABI, Python bindings, and source-built containers.

## Install

- On macOS and Linux, run `{INSTALL_SH}`, and add `sh -s -- --as-pandoc` to link `pandoc`.
- On Windows PowerShell, run `{INSTALL_PS1}`.
- With Homebrew, run `{BREW_INSTALL}`.
- With mise, run `{MISE_INSTALL}`.
- With Cargo binstall, run `{CARGO_BINSTALL}`.
- For Python, run `{PYTHON_INSTALL}`.
- For Node.js, run `{NODE_INSTALL}`.

## Ideas and bugs

- Share an idea or a feature request in GitHub Discussions at {D.IDEAS_URL}.
- Report a bug in GitHub Issues at {D.ISSUES_URL}.
"""
