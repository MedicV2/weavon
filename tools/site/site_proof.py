"""The proof page `site/proof.html` and its receipt check.

Each number on the page is a link to the repository file that holds it. The
link names the file in `data-receipt` and the value in `data-pointer`, a JSON
pointer (RFC 6901). The page reads each value through its pointer, so the page
cannot show a number that the file does not hold.

A check with no run yet has the status "Pending". Its receipt goes to
`spec/proof/GATE.json` and follows `RECEIPT_SCHEMA`, which the site serves as
`data/proof.schema.json`. The page reads the receipt when the file exists.
"""

from __future__ import annotations

import json
import re
import shlex
from dataclasses import dataclass
from html import escape
from html.parser import HTMLParser
from pathlib import Path

import site_data as D

BLOB = f"{D.REPO_URL}/blob/main/"
RECEIPT_DIR = "spec/proof"
SCHEMA_URL = f"{D.ORIGIN}data/proof.schema.json"

PAGE = {
    "title": "Weavon proof, each number with its result file and command",
    "description": "Each conformance, speed, and memory number of Weavon links to the committed result file that holds it and to the command that writes that file again.",
    "h1": "Each number and the file it comes from",
    "crumb": "Proof",
    "graph": ["TechArticle", "Dataset", "BreadcrumbList"],
    "toc": {"conformance": "Conformance", "speed": "Speed and memory", "checks": "Checks", "seams": "Code homes", "method": "Check it"},
}

CAPABILITIES = "spec/capabilities.json"
UPDATE_SPEC = "scripts/gate.sh --update-spec"
TESTSUITE_RUN = (
    "python3 tools/pandoc-testsuite/run.py --pandoc target/debug/weavon "
    '--oracle "$WEAVON_ORACLE_PANDOC" --suite "$WEAVON_PANDOC_SRC/test" --out spec/pandoc-testsuite.json'
)
CORPUS_RUN = 'python3 tools/corpus/run.py --pandoc target/debug/weavon --oracle "$WEAVON_ORACLE_PANDOC" --out spec/corpus.json'
SERVER_RUN = (
    'python3 tools/server/server.py --oracle "$WEAVON_ORACLE_PANDOC" --weavon target/release/weavon '
    f"--timeout {D._REPO['server']['conversionTimeout']} --evidence EVIDENCE "
    "&& python3 tools/server/summary.py --report EVIDENCE/server-report.json --measured-by TEXT"
)


@dataclass(frozen=True)
class ConformanceRow:
    label: str
    path: str
    passed_pointer: str
    total_pointer: str | None
    command: str
    unsupported_pointer: str | None = None


CONFORMANCE = (
    ConformanceRow("Conformance units equal to Pandoc", CAPABILITIES, "/summary/units/passing", "/summary/units/total", UPDATE_SPEC),
    ConformanceRow("Conformance units that are byte-identical", CAPABILITIES, "/summary/units/byte_identical", "/summary/units/total", UPDATE_SPEC),
    ConformanceRow("Conformance units that regress", CAPABILITIES, "/summary/units/regressions", None, UPDATE_SPEC),
    ConformanceRow("Input formats that pass", CAPABILITIES, "/summary/input_formats/passing", "/input_formats", UPDATE_SPEC),
    ConformanceRow("Output formats that pass", CAPABILITIES, "/summary/output_formats/passing", "/output_formats", UPDATE_SPEC),
    ConformanceRow("Extensions that pass", CAPABILITIES, "/summary/extensions/passing", "/extensions", UPDATE_SPEC),
    ConformanceRow("Options that pass", CAPABILITIES, "/summary/options/passing", "/options", UPDATE_SPEC),
    ConformanceRow("Pandoc test suite tests that pass", "spec/pandoc-testsuite.json", "/totals/pass", "/totals/run", TESTSUITE_RUN, "/totals/unsupported"),
    ConformanceRow("Real-document conversions that are equal", "spec/corpus.json", "/totals/pass", "/totals/units", CORPUS_RUN),
    ConformanceRow("Server matrix units that are equal", "spec/server-summary.json", "/matrixEqual", "/matrixTotal", SERVER_RUN),
)

PDF_TOOLS = {
    "weavon-embedded": "Weavon embedded",
    "typst": "Typst",
    "pandoc-typst": "Pandoc and Typst",
    "tectonic": "Tectonic",
    "pandoc-tectonic": "Pandoc and Tectonic",
}


@dataclass(frozen=True)
class Gate:
    key: str
    name: str
    passed_counts: str


GATES = (
    Gate("word-ssim", "Word rendering", "DOCX pages that Microsoft Word renders with an SSIM (structural similarity index) at or above the threshold"),
    Gate("w3c-i18n", "W3C internationalization tests", "tests of the W3C internationalization test suite that pass"),
    Gate("verapdf", "veraPDF validation", "PDF/A-2u and PDF/UA-1 files that veraPDF accepts"),
    Gate("visual", "Visual gate", "rendered pages that match their reference images"),
    Gate("compat-gotenberg", "Gotenberg compatibility", "cases of the Gotenberg contract suite that the Weavon companion service passes"),
    Gate("compat-tika", "Apache Tika compatibility", "cases of the Apache Tika contract suite that the Weavon companion service passes"),
    Gate("compat-docling", "Docling compatibility", "cases of the Docling contract suite that the Weavon companion service passes"),
    Gate("compat-unstructured", "Unstructured compatibility", "cases of the Unstructured contract suite that the Weavon companion service passes"),
    Gate("eval-office-edits", "Office edits", "Office edit cases whose output matches the reference output"),
    Gate("eval-pdf-edits", "PDF edits", "PDF edit cases whose output matches the reference output"),
    Gate("eval-shield", "Prompt injection scan", "cases of the Shield evaluation corpus that the prompt injection scan classifies correctly"),
    Gate("eval-omnidoc", "OmniDocBench", "OmniDocBench pages with a score at or above the threshold"),
    Gate("eval-ocr", "OCR", "pages of the OCR corpus that the OCR engine reads within the character error rate threshold"),
    Gate("eval-agents", "Agent tasks", "agent tasks that a model completes with the Weavon tool set within the call and token limits"),
)

RECEIPT_SCHEMA = {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "$id": SCHEMA_URL,
    "title": "Weavon proof receipt",
    "description": f"The result of one check of weavon.org/proof. Put the file at {RECEIPT_DIR}/GATE.json. "
    + " ".join(f"For {g.key}, passed counts the {g.passed_counts}." for g in GATES),
    "type": "object",
    "required": ["schema", "gate", "command", "commit", "measured_utc", "passed", "total"],
    "properties": {
        "schema": {"const": 1},
        "gate": {"enum": [g.key for g in GATES]},
        "command": {"type": "string", "minLength": 1, "description": "The command that wrote this file."},
        "commit": {"type": "string", "pattern": "^[0-9a-f]{7,40}$", "description": "The Weavon commit that the check ran on."},
        "measured_utc": {"type": "string", "pattern": "^[0-9]{4}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])T([01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](\\.[0-9]+)?Z$", "description": "The time of the run, ISO 8601 in UTC."},
        "tool": {"type": "string", "minLength": 1, "description": "The checking tool and its version."},
        "passed": {"type": "integer", "minimum": 0},
        "total": {"type": "integer", "minimum": 1},
        "threshold": {"type": "number", "description": "The lowest score that passes, when the check has a score."},
    },
}

_TYPES = {"object": dict, "string": str, "integer": int, "number": (int, float)}


def schema_problems(value: object, schema: dict, where: str = "$") -> list[str]:
    """Checks `value` against the keywords that `RECEIPT_SCHEMA` uses."""
    if "const" in schema and (value != schema["const"] or type(value) is not type(schema["const"])):
        return [f"{where} must be {schema['const']!r}"]
    if "enum" in schema and value not in schema["enum"]:
        return [f"{where} must be one of {schema['enum']}"]
    kind = schema.get("type")
    if kind and (not isinstance(value, _TYPES[kind]) or isinstance(value, bool)):
        return [f"{where} must be of type {kind}"]
    problems = []
    if isinstance(value, str):
        if len(value) < schema.get("minLength", 0):
            problems.append(f"{where} is empty")
        if "pattern" in schema and not re.search(schema["pattern"], value):
            problems.append(f"{where} does not match {schema['pattern']}")
    if isinstance(value, (int, float)) and value < schema.get("minimum", value):
        problems.append(f"{where} is below {schema['minimum']}")
    if isinstance(value, dict):
        problems += [f"{where}.{key} is missing" for key in schema.get("required", []) if key not in value]
        for key, sub in schema.get("properties", {}).items():
            if key in value:
                problems += schema_problems(value[key], sub, f"{where}.{key}")
    return problems


def resolve(doc: object, pointer: str) -> object:
    """Returns the value at a JSON pointer (RFC 6901)."""
    if pointer and not pointer.startswith("/"):
        raise ValueError(f"JSON pointer {pointer!r} does not start with '/'")
    value = doc
    for token in pointer.split("/")[1:]:
        token = token.replace("~1", "/").replace("~0", "~")
        if isinstance(value, list):
            if not re.fullmatch(r"0|[1-9][0-9]*", token):
                raise ValueError(f"JSON pointer {pointer!r} has the array index {token!r}")
            value = value[int(token)]
        else:
            value = value[token]
    return value


def shown(value: object, fmt: str = "{:,}") -> str:
    """The text of a value on the page. A list or an object shows its length."""
    if isinstance(value, bool):
        return "Yes" if value else "No"
    if isinstance(value, (list, dict)):
        value = len(value)
    return fmt.format(value) if isinstance(value, (int, float)) else str(value)


def code(text: str) -> str:
    klass = ' class="long"' if len(text) > 28 else ""
    return f"<code{klass}>{escape(text)}</code>"


def file_link(path: str) -> str:
    return f'<a href="{BLOB}{path}">{code(path)}</a>'


class Receipts:
    def __init__(self, root: Path) -> None:
        self.root = root
        self._docs: dict[str, object] = {}

    def doc(self, path: str) -> object:
        if path not in self._docs:
            self._docs[path] = json.loads((self.root / path).read_text(encoding="utf-8"))
        return self._docs[path]

    def value(self, path: str, pointer: str) -> object:
        return resolve(self.doc(path), pointer)

    def link(self, path: str, pointer: str, fmt: str = "{:,}", excerpt: str | None = None) -> str:
        text = escape(excerpt if excerpt is not None else shown(self.value(path, pointer), fmt))
        return f'<a class="receipt" href="{BLOB}{path}" data-receipt="{path}" data-pointer="{pointer}">{text}</a>'


NUM = ' class="num"'


def table(table_id: str, caption: str, headers: list[tuple[str, bool]], rows: list[list[str]]) -> str:
    head = "".join(f'<th scope="col"{NUM if num else ""}>{escape(h)}</th>' for h, num in headers)
    body = "".join(
        "<tr>"
        + "".join(f'<th scope="row">{cell}</th>' if i == 0 else f'<td{NUM if headers[i][1] else ""}>{cell}</td>' for i, cell in enumerate(row))
        + "</tr>"
        for row in rows
    )
    return (
        f'<div class="table-scroll"><table id="{table_id}"><caption class="sr-only">{escape(caption)}</caption>'
        f"<thead><tr>{head}</tr></thead><tbody>{body}</tbody></table></div>"
    )


def conformance_section(r: Receipts) -> str:
    rows = []
    for c in CONFORMANCE:
        result = r.link(c.path, c.passed_pointer) + (f" of {r.link(c.path, c.total_pointer)}" if c.total_pointer else "")
        if c.unsupported_pointer:
            result += f" run, and {r.link(c.path, c.unsupported_pointer)} unsupported"
        rows.append([escape(c.label), result, file_link(c.path), code(c.command)])
    oracle = "spec/inventory/oracle.json"
    return f"""<section id="conformance" aria-labelledby="conformance-title">
<h2 id="conformance-title">Conformance against the Pandoc oracle</h2>
<p class="prose">Each count compares Weavon with the output of {r.link(oracle, "/version")} as a black-box oracle.</p>
{table("proof-conformance", "Conformance counts with their result files and commands.", [("Measure", False), ("Result", True), ("Result file", False), ("Command", False)], rows)}
</section>"""


def platform_block(r: Receipts, platform: str, path: str) -> str:
    doc = r.doc(path)
    rows = []
    pdf_rows = []
    for i, w in enumerate(doc["workloads"]):
        base = f"/workloads/{i}"
        if w["suite"] in ("cold-start", "conversion"):
            same = "Not compared" if w["comparison"]["output_equal"] is None else r.link(path, f"{base}/comparison/output_equal")
            rows.append([
                r.link(path, f"{base}/label"),
                r.link(path, f"{base}/tools/weavon/median_ms", "{:,.2f}"),
                f'{r.link(path, f"{base}/tools/weavon/spread_ms/min", "{:,.2f}")} to {r.link(path, f"{base}/tools/weavon/spread_ms/max", "{:,.2f}")}',
                r.link(path, f"{base}/tools/pandoc/median_ms", "{:,.2f}"),
                r.link(path, f"{base}/comparison/speedup_median", "{:.1f}") + "x",
                r.link(path, f"{base}/tools/weavon/peak_memory_mib", "{:.1f}"),
                r.link(path, f"{base}/tools/pandoc/peak_memory_mib", "{:.1f}"),
                same,
            ])
        elif w["suite"] == "pdf":
            pdf_rows.append([r.link(path, f"{base}/label"), *(r.link(path, f"{base}/tools/{key}/median_ms", "{:,.2f}") for key in PDF_TOOLS)])
    name = D.PLATFORM_NAMES[platform]
    speed = table(
        f"proof-speed-{platform}",
        f"Conversion medians on {name}. The times are median wall times in milliseconds, the range is the fastest and slowest Weavon run, and MiB is the median peak memory.",
        [("Workload", False), ("Weavon ms", True), ("Range ms", True), ("Pandoc ms", True), ("Speedup", True), ("Weavon MiB", True), ("Pandoc MiB", True), ("Same output", False)],
        rows,
    )
    pdf = table(
        f"proof-pdf-{platform}",
        f"PDF median wall time on {name}, in milliseconds.",
        [("PDF workload", False), *((f"{label} ms", True) for label in PDF_TOOLS.values())],
        pdf_rows,
    )
    opened = " open" if platform == D.HEADLINE_PLATFORM else ""
    return f"""<details class="fold"{opened}><summary>{escape(name)}</summary>
<p class="prose small">The program {r.link(path, "/tools/weavon/version")} at commit {code(str(resolve(doc, "/weavon/short_commit")))} ran on a GitHub Actions {r.link(path, "/machine/ci_runner")} runner on {r.link(path, "/measured_utc", excerpt=str(resolve(doc, "/measured_utc"))[:10])}.</p>
<p class="prose small">Each median comes from {r.link(path, "/settings/conversion_runs")} interleaved runs after {r.link(path, "/settings/conversion_warmup")} warm-up runs, and the range gives the fastest and the slowest Weavon run. The stripped binary has {r.link(path, "/weavon/binary_bytes")} bytes.</p>
{speed}
{pdf}
<p class="prose small muted">The result file is {file_link(path)}. It records the command {code(str(resolve(doc, "/settings/command")))}.</p>
</details>"""


def benchmarks_section(r: Receipts) -> str:
    blocks = "\n".join(platform_block(r, platform, path) for platform, path in D.bench_result_files(r.root).items())
    return f"""<section id="speed" aria-labelledby="speed-title">
<h2 id="speed-title">Speed and memory on macOS, Linux, and Windows</h2>
<p class="prose">One run of <code>.github/workflows/benchmarks.yml</code> measures the same workloads on three GitHub Actions runners. Each table reads one committed result file.</p>
{blocks}
</section>"""


def gate_row(r: Receipts, gate: Gate) -> list[str]:
    path = f"{RECEIPT_DIR}/{gate.key}.json"
    if not (r.root / path).is_file():
        return [escape(gate.name), "Pending", "No run yet", code(path), "No command yet"]
    problems = schema_problems(r.doc(path), RECEIPT_SCHEMA)
    if not problems and r.value(path, "/gate") != gate.key:
        problems.append(f"$.gate must be {gate.key!r}")
    if not problems and r.value(path, "/passed") > r.value(path, "/total"):
        problems.append("$.passed is larger than $.total")
    if problems:
        raise ValueError(f"{path}: " + "; ".join(problems))
    status = "Pass" if r.value(path, "/passed") == r.value(path, "/total") else "Fail"
    return [escape(gate.name), status, f'{r.link(path, "/passed")} of {r.link(path, "/total")}', file_link(path), code(str(r.value(path, "/command")))]


def pending(root: Path) -> list[Gate]:
    return [g for g in GATES if not (root / RECEIPT_DIR / f"{g.key}.json").is_file()]


def gates_section(r: Receipts) -> str:
    rows = [gate_row(r, gate) for gate in GATES]
    left = len(pending(r.root))
    if left == len(GATES):
        intro = 'These checks have no result file yet. A row shows "Pending" until its receipt file is in the repository.'
    elif left:
        intro = 'Some checks have no result file yet. A row shows "Pending" until its receipt file is in the repository.'
    else:
        intro = "Each check has a receipt file in the repository."
    return f"""<section id="checks" aria-labelledby="checks-title">
<h2 id="checks-title">Word, internationalization, and PDF checks</h2>
<p class="prose">{intro}</p>
{table("proof-checks", "The status, the result and the receipt of each check.", [("Check", False), ("Status", False), ("Result", True), ("Receipt", False), ("Command", False)], rows)}
<p class="prose small muted">Each receipt follows the <a href="./data/proof.schema.json">proof receipt schema</a>. The page reads the counts from the receipt and links each count to it.</p>
</section>"""


SEAMS = (
    ("Example", "<code>--pdf-engine=embedded</code>", "<code>weavon setup --fonts</code>", "<code>--filter f.wasm</code>", "<code>--filter</code> with a JSON filter program"),
    ("Where it runs", "Inside the <code>weavon</code> process", "Read by <code>weavon</code> at run time", "In the WebAssembly sandbox of <code>weavon</code>", "In a different process"),
    ("Licence rule", "<code>MIT OR Apache-2.0</code>, and each dependency is on the allow list of <code>deny.toml</code>", "An SPDX expression for each file in the pack manifest", "The licence in the pack manifest. An official pack holds no LGPL code.", "No rule, because the program runs in its own process"),
    ("Size rule", "The size gate of <code>tools/measure/size_ledger.py</code>", "The archive limits of <code>Context::limits</code> and a size limit for each font pack", "<code>WasmFilterLimits</code> for the module size, the memory, the output, and the fuel", "A cap on each message from the program"),
    ("Signature rule", "No signature rule", "A pinned <code>SHA-256</code> before use", "A valid signature for each pack that Weavon downloads", "No signature rule"),
    ("Gap today", "None recorded", "Only the font packs have the size limit and the pinned hash", "<code>Context::limits</code> caps only the output size", "An external <code>--filter</code> program has no cap on its output"),
)


def seams_section() -> str:
    adr = "docs/adr/0004-seams.md"
    rows = [list(row) for row in SEAMS]
    return f"""<section id="seams" aria-labelledby="seams-title">
<h2 id="seams-title">Native code, plugins, and hooks</h2>
<p class="prose">Weavon code has four homes, and each home has its own licence, size, and signature rule. The rules come from {file_link(adr)}.</p>
{table("proof-seams", "The rules of the single binary, data packs, WebAssembly plugin packs, and typed hooks.", [("Rule", False), ("Single binary", False), ("Data pack", False), ("WebAssembly plugin", False), ("Typed hook", False)], rows)}
</section>"""


def method_section(root: Path) -> str:
    commands = "\n".join(
        [
            "python3 -B tools/site/build_site.py --check",
            "python3 -B -m unittest tools/site/test_site_proof.py",
            shlex.join(["python3", "tools/bench/verify_results.py", *D.bench_result_files(root).values()]),
        ]
    )
    return f"""<section id="method" aria-labelledby="method-title">
<h2 id="method-title">Check the receipts yourself</h2>
<p class="prose">The site build stops when a number on this page has no receipt link, or when the value in its file differs from the page.</p>
<pre aria-label="Receipt check commands"><code>{escape(commands, quote=False)}</code></pre>
</section>"""


def page(root: Path) -> dict:
    r = Receipts(root)
    toc = {**PAGE["toc"], "checks": "Pending checks" if pending(root) else "Checks"}
    return {**PAGE, "toc": toc, "body": "\n".join([conformance_section(r), benchmarks_section(r), gates_section(r), seams_section(), method_section(root)])}


def proof_data(html: str, root: Path) -> dict:
    """The receipt links of a rendered page and the status of each check, for `data/proof.json`."""
    scan = _Scan()
    scan.feed(html)
    scan.close()
    waiting = pending(root)
    return {
        "page": f"{D.ORIGIN}proof.html",
        "receiptSchema": SCHEMA_URL,
        "figures": [{"text": link["text"].strip(), "file": link["path"], "pointer": link["pointer"]} for link in scan.links],
        "checks": [
            {"gate": g.key, "name": g.name, "receipt": f"{RECEIPT_DIR}/{g.key}.json", "status": "pending" if g in waiting else "recorded"}
            for g in GATES
        ],
    }


# --------------------------------------------------------------------------
# Receipt check

_VOID = {"area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"}
_QUIET = {"code", "pre", "time", "script", "style", "svg", "head"}
NUMBER = re.compile(r"(?<![\w/.\-])\d|(?<![\w/.])[-\u2212]\d")
_VALUE = re.compile(r"[-\u2212]?\d[\d,]*(?:\.\d+)?")
_DATE = re.compile(r"[0-9]{4}-[0-9]{2}-[0-9]{2}")


class _Scan(HTMLParser):
    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.stack: list[tuple[str, bool, dict | None]] = []
        self.in_main = False
        self.links: list[dict] = []
        self.unlinked_numbers: list[tuple[int, str]] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        if tag in _VOID:
            return
        a = {key: value or "" for key, value in attrs}
        quiet, link = (self.stack[-1][1], self.stack[-1][2]) if self.stack else (False, None)
        if tag == "a" and "data-receipt" in a:
            link = {"path": a["data-receipt"], "pointer": a.get("data-pointer", ""), "href": a.get("href", ""), "text": "", "line": self.getpos()[0]}
            self.links.append(link)
        quiet = quiet or tag in _QUIET or link is not None or a.get("aria-hidden") == "true"
        self.stack.append((tag, quiet, link))
        self.in_main = self.in_main or tag == "main"

    def handle_endtag(self, tag: str) -> None:
        if tag in _VOID:
            return
        while self.stack:
            if self.stack.pop()[0] == tag:
                break
        if tag == "main":
            self.in_main = False

    def handle_data(self, data: str) -> None:
        quiet, link = (self.stack[-1][1], self.stack[-1][2]) if self.stack else (False, None)
        if link is not None:
            link["text"] += data
        elif self.in_main and not quiet and NUMBER.search(data):
            self.unlinked_numbers.append((self.getpos()[0], data.strip()))


def matches(value: object, text: str) -> bool:
    if isinstance(value, bool):
        return text == shown(value)
    if isinstance(value, (list, dict)):
        value = len(value)
    if isinstance(value, (int, float)):
        found = _VALUE.findall(text)
        if len(found) != 1:
            return False
        number = found[0].replace(",", "").replace("\u2212", "-")
        decimals = len(number.partition(".")[2])
        return abs(float(number) - value) <= 0.5 * 10**-decimals + 1e-9
    if not isinstance(value, str):
        return False
    return text == value or (_DATE.fullmatch(text) is not None and value.startswith(text + "T"))


def check_receipts(html: str, root: Path) -> list[str]:
    """Returns one problem for each number of `html` that its receipt file does not prove."""
    scan = _Scan()
    scan.feed(html)
    scan.close()
    problems = [f"line {line}: number without a receipt link: {text!r}" for line, text in scan.unlinked_numbers]
    docs: dict[str, object] = {}
    for link in scan.links:
        path, pointer, text, where = link["path"], link["pointer"], link["text"].strip(), f"line {link['line']}"
        file = root / path
        if Path(path).is_absolute() or ".." in Path(path).parts or not file.is_file():
            problems.append(f"{where}: receipt file {path!r} does not exist")
            continue
        if link["href"] != f"{BLOB}{path}":
            problems.append(f"{where}: link {link['href']!r} does not open {path!r}")
        if not pointer:
            if NUMBER.search(text):
                problems.append(f"{where}: number {text!r} has no data-pointer into {path}")
            continue
        if path not in docs:
            docs[path] = json.loads(file.read_text(encoding="utf-8"))
        try:
            value = resolve(docs[path], pointer)
        except (KeyError, IndexError, ValueError, TypeError):
            problems.append(f"{where}: {path} has no value at {pointer}")
            continue
        if not matches(value, text):
            problems.append(f"{where}: {text!r} differs from {value!r} at {path}{pointer}")
    return problems
