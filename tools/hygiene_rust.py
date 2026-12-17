"""Rust cleanup-rule counters used by `check_repo_hygiene.py`."""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from bisect import bisect_left
from collections import Counter
from functools import cached_property
from pathlib import Path

from rust_source import FN_RE, FnSpan, Literal, RustFile
from source_anchor import Source
from tool_missing import EXIT_TOOL_MISSING, ToolMissing, run_rule

RUST_RULES = (
    "file-lines",
    "test-file-lines",
    "fn-lines",
    "flat-match",
    "allow-reason",
    "ignore-reason",
    "helper-copy",
    "test-assert",
    "format-string",
    "tool-reader",
    "layer-link",
    "unused-dep",
    "host-call",
    "process-start",
    "stderr-write",
    "apple-double",
)
FILE_LINES_LIMIT = 1000
TEST_FILE_LINES_LIMIT = 2000
FN_LINES_LIMIT = 200
FLAT_ARM_MAX_LINES = 3
SHAPE_MIN_BODY_LINES = 5
SHAPE_MIN_TOKENS = 60
REPO_CRATE = "(repo)"
ALLOW_FILE = "tools/repo-hygiene-baseline.json"
LAYER_CHECK_SCRIPT = "tools/adr/check_crates.py"
FORMAT_ID_FILE = "crates/weavon-core/src/format_id.rs"
HOST_EXEMPT_CRATES = frozenset(
    {
        "weavon",
        "weavon-c",
        "weavon-cli",
        "weavon-harness",
        "weavon-lua",
        "weavon-server",
        "weavon-wasm",
        "weavon-wasm-filter",
    }
)
HOST_CALL_ALLOW = {
    "crates/weavon-core/src/context/": "the hosts of weavon-core, which give the system to the rest of the workspace",
    "crates/weavon-buildutil/": "the compression helper of build scripts, which runs at build time",
    "crates/weavon-pdf/src/staging.rs": "weavon-pdf defines `PdfHost`, and its `impl` for `NativeHost` calls `std::fs::File::create_new`",
    "crates/weavon-index/src/store.rs": "`IndexStore` is the file system adapter of an index folder, which locks, writes and renames its files",
}
PROCESS_START_ALLOW = {
    ("crates/weavon-pdf/src/staging.rs", "run_process"): "Staging::run_process applies the start guard of the context",
    ("crates/weavon-pdf/src/driver.rs", "run_process"): "calls Staging::run_process",
    ("crates/weavon-pdf/src/driver.rs", "execute"): "calls driver::run_process",
    ("crates/weavon-pdf/src/media.rs", "convert_svg"): "calls Staging::run_process",
    ("crates/weavon-pdf/src/embedded/latex_boundary.rs", "compile_fragment"): "the host is context.host()",
    ("crates/weavon-lua/src/system.rs", "call"): "pandoc.pipe of a Lua script, which starts what the script names",
}
STDERR_WRITE_ALLOW = {
    ("crates/weavon-core/src/context/native.rs", "write_stream"): "NativeHost writes a log message through terminal_text, the standard error of a child program unchanged as Pandoc does, and the standard error of a script through terminal_bytes, or gives them to the stream writer of the program",
    ("crates/weavon-cli/src/terminal/live.rs", "write_stderr"): "the one writer of the program to standard error writes the text of stderr.rs, the stream writer of the native host and the drawing above the drawing",
    ("crates/weavon-cli/src/terminal/canvas.rs", "write"): "the drawing writes its frames of printable characters, line breaks, cursor moves up and erases (ADR 42)",
    ("crates/weavon-cli/src/terminal.rs", "size"): "the program reads the size of the terminal of standard error and writes nothing",
    ("crates/weavon-cli/src/memory/child.rs", "send_stage"): "the child of a memory limit sends a stage line to its parent, which takes the line out of the stream",
    ("crates/weavon-server/src/server.rs", "run"): "the start line of weavon server holds only a socket address",
    ("crates/weavon-server/src/worker.rs", "log"): "the server writes a message for its operator through terminal_text",
    ("crates/weavon-cli/src/memory.rs", "watch"): "the watcher writes the stop mark or a report that terminal_text made before, with no allocation, then ends the process",
    ("crates/weavon-lua/src/filter.rs", "run_scoped_op"): "a script of full mode writes its warning unchanged, as in Pandoc",
}
STDERR_WRITE_EXEMPT = ("crates/weavon-harness/",)
APPLE_DOUBLE_ALLOW = {
    ("crates/weavon/src/importers/mod.rs", "is_ignored_archive_entry"): "the native-only importers -f notion and -f confluence skip the macOS metadata of an export archive",
    ("crates/weavon-harness/src/cases.rs", "is_sidecar"): "the conformance harness lists its own case files and skips the AppleDouble copies of a checkout on an exFAT drive",
    ("crates/weavon-highlight/src/registry.rs", "definition_files"): "Registry::load_dir has no caller in the program, only in the replay test of weavon-highlight",
}
PROCESS_START_EXEMPT = ("crates/weavon-core/src/context/", "crates/weavon-core/src/context.rs", "crates/weavon-harness/")
TOOL_SCRIPT_SUFFIXES = {".py", ".sh", ".js", ".mjs", ".ts", ".rb", ".pl"}
TOOL_DATA_DIRS = {"fixtures", "data", "cases", "golden", "expected", "results", "inputs", "__pycache__", "node_modules"}
READER_SUFFIXES = {".py", ".sh", ".js", ".mjs", ".ts", ".rb", ".pl", ".md", ".yml", ".yaml", ".toml", ".rs", ".json"}
READER_MAX_BYTES = 3_000_000

_CALL_OR_BRACE_RE = re.compile(r"[(){}\[\],]")
_TEST_ATTR_RE = re.compile(r"#\[\s*(?:\w+::)*test\s*\]")
_BETWEEN_ATTRS_RE = re.compile(r"(?:\s|#\[[^\]]*\])*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?")
_ALLOW_RE = re.compile(r"#!?\[\s*allow\s*\((?P<body>[^\]]*?)\)\s*\]")
_IGNORE_RE = re.compile(r"#\[\s*ignore\s*\]")
_REASON_RE = re.compile(r"\breason\s*=")
_ASSERT_RE = re.compile(r"\bassert\w*|\bpanic!|\bunwrap(?:_err)?\s*\(|\bexpect(?:_err)?\s*\(|\?|\bmatches!|\bunreachable!")
_CALLEE_RE = re.compile(r"\b([A-Za-z_]\w*)\s*!?\s*[(\[{]")
_MACRO_RULES_RE = re.compile(r"macro_rules!\s*(\w+)\s*\{")
_SHAPE_TOKEN_RE = re.compile(r"[A-Za-z_]\w*|\d[\w.]*|::|->|=>|\S")
_CHAR_LITERAL_RE = re.compile(r"b?'(?:\\(?:x[0-9A-Fa-f]{2}|u\{[0-9A-Fa-f_]+\}|.)|[^\\'\n])'")
_RUST_KEYWORDS = frozenset(
    "as break const continue else enum false fn for if impl in let loop match mut pub ref return self Self "
    "struct true type use where while Some None Ok Err".split()
)
_HOST_CALL_RE = re.compile(r"\bstd\s*::\s*(?:fs|env|process)\b|\bstd\s*::\s*\{[^}]*\b(?:fs|env|process)\b[^}]*\}")
_STDERR_WRITE_RE = re.compile(r"\beprint(?:ln)?\s*!|(?<![.\w])stderr\s*\(\s*\)(?!\s*\.\s*is_terminal\s*\()")
_PROCESS_START_RE = re.compile(r"\brun_process\w*\s*\(")
_CONTEXT_HOST_RE = re.compile(r"\.\s*host\s*\(\s*\)\s*\.\s*$")
_HOST_IMPL_RE = re.compile(r"\bimpl\b[^{;]*\bHost\s+for\b[^{;]*\{")
_BOX_ERROR_RE = re.compile(r"\b(?:struct|type)\s+BoxError\b")
_ESCAPE_NAME_RE = re.compile(r"escape|esc\b|esc_")
_MARKUP_ENTITY_RE = re.compile(r"&amp;|&lt;")
_FORMAT_IDS_RE = re.compile(r"^format_ids!\s*\{(?P<body>.*?)^\}", re.S | re.M)
_FORMAT_FOLLOW_RE = re.compile(r'\s*(?:==|!=|(?:\|\s*"[^"\n]*"\s*)*(?:=>|if\b))')
_EQ_CALL_RE = re.compile(r"\.\s*eq(?:_ignore_ascii_case)?\s*\(\s*&?\s*$")
_EQ_SOME_RE = re.compile(r"(?:==|!=)\s*Some\s*\(\s*$")
_MATCHES_OPEN_RE = re.compile(r"\bmatches!\s*$")
_CALL_OPEN_RE = re.compile(r"(?:\b[a-z_]\w*!?|[\])\"])\s*$")
_PATTERN_END_RE = re.compile(r"\s*(?:=>|if\b|\|)")
_NESTED_PATTERN_RE = re.compile(r'\s*(?:\)|,|\|\s*(?:"|_|\())')
_LET_EQ_RE = re.compile(r"\s*=(?![=>])")
_LET_BEFORE_RE = re.compile(r"\blet\s+(?:[A-Z]\w*(?:::\w+)*\s*)?$")
_WORD_RE = re.compile(r"[\w.\-/]+")
_HELPER_FAMILIES = (
    ("app-err", re.compile(r"app_err")),
    ("stringify", re.compile(r"stringify")),
    ("percent-encode", re.compile(r"(?:percent|pct)_?enc|url_?encode")),
    ("slug", re.compile(r"slug|auto_id")),
)


Hit = tuple[str, str]
Findings = dict[str, "list[Hit] | None"]
def rust_paths(tracked: list[str]) -> list[str]:
    return [
        rel
        for rel in tracked
        if rel.startswith("crates/") and rel.endswith(".rs") and rel.count("/") >= 2 and "/fuzz/" not in rel
        and not Path(rel).name.startswith("._")
    ]


def _module_files(rel: str, child: str, known: set[str]) -> set[str]:
    directory = rel.rsplit("/", 1)[0]
    stem = Path(rel).stem
    base = directory if stem in ("mod", "lib", "main") else f"{directory}/{stem}"
    found = {path for path in (f"{base}/{child}.rs", f"{base}/{child}/mod.rs") if path in known}
    for path in list(found):
        if path.endswith("/mod.rs"):
            found |= {other for other in known if other.startswith(path[: -len("mod.rs")])}
    return found


class RustTree:
    def __init__(self, root: Path, tracked: list[str]) -> None:
        self.root = root
        self.tracked = tracked
        self.files = [RustFile(root, rel) for rel in rust_paths(tracked)]
        known = {file.rel for file in self.files}
        by_rel = {file.rel: file for file in self.files}
        for file in self.files:
            for child in file.test_modules:
                for path in _module_files(file.rel, child, known):
                    by_rel[path].test_file = True

    @cached_property
    def asserting_names(self) -> dict[str, set[str]]:
        bodies: dict[str, dict[str, set[str]]] = {}
        asserting: dict[str, set[str]] = {}
        for file in self.files:
            crate_bodies = bodies.setdefault(file.crate, {})
            crate_asserting = asserting.setdefault(file.crate, set())
            pieces = [(span.name, file.masked[span.open : span.close]) for span in file.functions]
            for macro in _MACRO_RULES_RE.finditer(file.masked):
                close = file.braces.get(macro.end() - 1)
                if close is not None:
                    pieces.append((macro.group(1), file.masked[macro.end() : close]))
            for name, body in pieces:
                crate_bodies.setdefault(name, set()).update(_CALLEE_RE.findall(body))
                if _ASSERT_RE.search(body):
                    crate_asserting.add(name)
        for crate, names in asserting.items():
            changed = True
            while changed:
                changed = False
                for name, called in bodies[crate].items():
                    if name not in names and called & names:
                        names.add(name)
                        changed = True
        return asserting

    @cached_property
    def format_names(self) -> frozenset[str]:
        path = self.root / FORMAT_ID_FILE
        if not path.is_file():
            return frozenset()
        body = Source(__file__, path).search(_FORMAT_IDS_RE.pattern, _FORMAT_IDS_RE.flags).group("body")
        return frozenset(re.findall(r'=>\s*"([^"]+)",', body))


def _single_call(expr: str) -> bool:
    match = re.match(r"[\w:.]+!?\s*\(", expr)
    if match is None:
        return False
    depth = 1
    for index in range(match.end(), len(expr)):
        depth += {"(": 1, ")": -1}.get(expr[index], 0)
        if depth == 0:
            return expr[index + 1 :].strip() in ("", "?")
    return False


def _arm_expressions(masked: str, braces: dict[int, int], start: int, end: int) -> list[str]:
    arms: list[str] = []
    pos = start
    while True:
        arrow = masked.find("=>", pos, end)
        if arrow < 0:
            return arms
        first = arrow + 2
        while first < end and masked[first].isspace():
            first += 1
        if first < end and masked[first] == "{":
            expr_end = braces.get(first, end - 1) + 1
            pos = expr_end
        else:
            depth = 0
            expr_end = end
            for token in _CALL_OR_BRACE_RE.finditer(masked, first, end):
                char = token.group()
                if char in "([{":
                    depth += 1
                elif char in ")]}":
                    depth -= 1
                elif depth == 0:
                    expr_end = token.start()
                    break
            pos = expr_end + 1
        arms.append(masked[first:expr_end].strip())


def _arm_is_flat(expr: str) -> bool:
    if expr.count("\n") + 1 <= FLAT_ARM_MAX_LINES:
        return True
    inner = expr[1:-1].strip() if expr.startswith("{") and expr.endswith("}") else expr
    return _single_call(inner)


def is_flat_match(file: RustFile, span: FnSpan) -> bool:
    masked = file.masked
    first = span.open + 1
    while masked[first].isspace():
        first += 1
    if not re.match(r"match\b", masked[first : span.close]):
        return False
    brace = masked.find("{", first, span.close)
    close = file.braces.get(brace)
    if brace < 0 or close is None or masked[close + 1 : span.close].strip():
        return False
    arms = _arm_expressions(masked, file.braces, brace + 1, close)
    return bool(arms) and all(_arm_is_flat(arm) for arm in arms)


def rule_file_lines(tree: RustTree) -> list[Hit]:
    hits: list[Hit] = []
    for file in tree.files:
        if file.test_file or file.rel.split("/")[2] == "data" or "@generated" in file.text.split("\n", 1)[0]:
            continue
        lines = file.total_lines - file.test_lines
        if lines > FILE_LINES_LIMIT:
            hits.append((file.crate, f"{file.rel}:1: {lines} non-test lines, limit {FILE_LINES_LIMIT}"))
    return hits


def rule_test_file_lines(tree: RustTree) -> list[Hit]:
    return [
        (file.crate, f"{file.rel}:1: {file.test_lines} test lines, limit {TEST_FILE_LINES_LIMIT}")
        for file in tree.files
        if file.test_lines > TEST_FILE_LINES_LIMIT
    ]


def _long_functions(tree: RustTree, *, flat: bool) -> list[Hit]:
    hits: list[Hit] = []
    for file in tree.files:
        for span in file.functions:
            if file.in_test(span.start):
                continue
            lines = file.fn_lines(span)
            if lines > FN_LINES_LIMIT and is_flat_match(file, span) == flat:
                hits.append((file.crate, f"{file.rel}:{file.line_of(span.start)}: fn {span.name} has {lines} lines, limit {FN_LINES_LIMIT}"))
    return hits


def rule_fn_lines(tree: RustTree) -> list[Hit]:
    return _long_functions(tree, flat=False)


def rule_flat_match(tree: RustTree) -> list[Hit]:
    return _long_functions(tree, flat=True)


def rule_allow_reason(tree: RustTree) -> list[Hit]:
    return [
        (file.crate, f"{file.rel}:{file.line_of(match.start())}: allow attribute with no reason")
        for file in tree.files
        for match in _ALLOW_RE.finditer(file.masked)
        if not _REASON_RE.search(match.group("body")) and not file.in_test(match.start())
    ]


def rule_ignore_reason(tree: RustTree) -> list[Hit]:
    return [
        (file.crate, f"{file.rel}:{file.line_of(match.start())}: ignore attribute with no reason")
        for file in tree.files
        for match in _IGNORE_RE.finditer(file.masked)
    ]


def _shape_tokens(file: RustFile, start: int, end: int) -> list[tuple[str, bool]]:
    """Returns each token of `file` from `start` to `end`, and whether the token is a literal."""
    literal_ends = {literal.start: literal.end for literal in file.literals if start <= literal.start < end}
    tokens: list[tuple[str, bool]] = []
    pos = start
    while pos < end:
        if pos in literal_ends:
            tokens.append((file.text[pos : literal_ends[pos]], True))
            pos = literal_ends[pos]
        elif file.masked[pos].isspace():
            char = _CHAR_LITERAL_RE.match(file.text, pos) if file.text[pos] in "'b" else None
            if char is None:
                pos += 1
            else:
                tokens.append((char.group(), True))
                pos = char.end()
        else:
            token = _SHAPE_TOKEN_RE.match(file.masked, pos)
            assert token is not None
            tokens.append((token.group(), token.group()[0].isdigit()))
            pos = token.end()
    return tokens


def _shape_key(file: RustFile, span: FnSpan) -> tuple[str, ...] | None:
    """Returns the body tokens with each local name as `ID`, so two bodies match when only their local names differ."""
    if file.line_of(span.close) - file.line_of(span.open) + 1 < SHAPE_MIN_BODY_LINES:
        return None
    tokens = _shape_tokens(file, span.open, span.close + 1)
    if len(tokens) < SHAPE_MIN_TOKENS:
        return None
    key: list[str] = []
    for index, (token, literal) in enumerate(tokens):
        before = tokens[index - 1][0] if index else ""
        after = tokens[index + 1][0] if index + 1 < len(tokens) else ""
        local = (
            not literal
            and (token[0].islower() or token[0] == "_")
            and token not in _RUST_KEYWORDS
            and before not in (".", "::")
            and after not in ("::", "(", "!")
        )
        key.append("ID" if local else token)
    return tuple(key)


def _allow_entries(root: Path, rule: str) -> list[dict[str, str]]:
    """Returns the entries of `allow.<rule>` of the baseline."""
    path = root / ALLOW_FILE
    if not path.is_file():
        return []
    return json.loads(path.read_text(encoding="utf-8")).get("allow", {}).get(rule, [])


def _helper_copy_allow(root: Path) -> dict[tuple[str, str], str]:
    """Returns the reason of each allowed copy, by path and name, from `allow.helper-copy` of the baseline."""
    return {(entry["path"], entry["name"]): entry.get("reason", "").strip() for entry in _allow_entries(root, "helper-copy")}


def rule_helper_copy(tree: RustTree) -> list[Hit]:
    by_name: dict[tuple[str, str], list[tuple[str, str, str, str]]] = {}
    by_shape: dict[tuple[str, ...], list[tuple[str, str, str, str]]] = {}
    for file in tree.files:
        if file.test_file:
            continue
        for match in _BOX_ERROR_RE.finditer(file.masked):
            if not file.in_test(match.start()):
                line = file.line_of(match.start())
                by_name.setdefault(("box-error", "BoxError"), []).append((file.crate, file.rel, "BoxError", f"{line}: BoxError"))
        for span in file.functions:
            if file.in_test(span.start):
                continue
            where = (file.crate, file.rel, span.name, f"{file.line_of(span.start)}: fn {span.name}")
            family = next((name for name, pattern in _HELPER_FAMILIES if pattern.search(span.name)), None)
            if family is None and _ESCAPE_NAME_RE.search(span.name) and _MARKUP_ENTITY_RE.search(file.text[span.open : span.close]):
                family = "markup-escape"
            if family:
                by_name.setdefault((family, span.name), []).append(where)
            key = _shape_key(file, span)
            if key is not None:
                by_shape.setdefault(key, []).append(where)
    allow = _helper_copy_allow(tree.root)
    matched: set[tuple[str, str]] = set()
    found: dict[tuple[str, str], str] = {}
    for kind, groups in (("same name", by_name.values()), ("same body shape", by_shape.values())):
        for group in groups:
            if len({crate for crate, _, _, _ in group}) < 2:
                continue
            kept = []
            for member in group:
                if (member[1], member[2]) in allow:
                    matched.add((member[1], member[2]))
                else:
                    kept.append(member)
            if len({crate for crate, _, _, _ in kept}) > 1:
                for crate, rel, _, detail in kept:
                    found.setdefault((crate, f"{rel}:{detail} ({kind})"), "")
    for (rel, name), reason in sorted(allow.items()):
        entry = f"{ALLOW_FILE}: helper-copy allow entry {rel} {name}"
        if not reason:
            found.setdefault((REPO_CRATE, f"{entry} has no reason"), "")
        if (rel, name) not in matched:
            found.setdefault((REPO_CRATE, f"{entry} matches no copy"), "")
    return sorted(found)


def rule_test_assert(tree: RustTree) -> list[Hit]:
    hits: list[Hit] = []
    for file in tree.files:
        by_start = {span.start: span for span in file.functions}
        asserting = tree.asserting_names.get(file.crate, set())
        for attr in _TEST_ATTR_RE.finditer(file.masked):
            declared = FN_RE.search(file.masked, attr.end())
            if declared is None or not _BETWEEN_ATTRS_RE.fullmatch(file.masked, attr.end(), declared.start()):
                continue
            span = by_start.get(declared.start())
            if span is None:
                continue
            body = file.masked[span.open : span.close]
            attributes = file.masked[attr.start() : declared.start()]
            if "should_panic" in attributes or _ASSERT_RE.search(body) or asserting & set(_CALLEE_RE.findall(body)):
                continue
            hits.append((file.crate, f"{file.rel}:{file.line_of(span.start)}: test {span.name} has no assertion"))
    return hits


def _enclosing_paren(file: RustFile, offset: int) -> tuple[int, int] | None:
    index = bisect_left(file.paren_opens, offset) - 1
    while index >= 0:
        open_ = file.paren_opens[index]
        close = file.parens[open_]
        if close > offset:
            return open_, close
        index -= 1
    return None


def _in_pattern(file: RustFile, offset: int) -> bool:
    """Returns whether the literal at `offset` is in a `matches!` pattern or in a parenthesized pattern of an arm or a `let`."""
    group = _enclosing_paren(file, offset)
    while group is not None:
        open_, close = group
        opener = file.masked[max(0, open_ - 40) : open_]
        if _MATCHES_OPEN_RE.search(opener):
            return _top_level_comma(file.masked, open_ + 1, close) < offset
        if _CALL_OPEN_RE.search(opener):
            return False
        after = file.masked[close + 1 : close + 40]
        if _PATTERN_END_RE.match(after) or (_LET_EQ_RE.match(after) and _LET_BEFORE_RE.search(opener)):
            return True
        if not _NESTED_PATTERN_RE.match(after):
            return False
        group = _enclosing_paren(file, open_)
    return False


def _top_level_comma(masked: str, start: int, end: int) -> int:
    depth = 0
    for index in range(start, end):
        char = masked[index]
        if char in "([{":
            depth += 1
        elif char in ")]}":
            depth -= 1
        elif char == "," and depth == 0:
            return index
    return end


def _format_compares(file: RustFile, names: frozenset[str]) -> list[Literal]:
    found: list[Literal] = []
    for literal in file.literals:
        if literal.value not in names or file.text[literal.start] == "b" or file.in_test(literal.start):
            continue
        before = file.masked[max(0, literal.start - 40) : literal.start]
        if (
            before.rstrip().endswith(("==", "!="))
            or _FORMAT_FOLLOW_RE.match(file.masked, literal.end)
            or _EQ_CALL_RE.search(before)
            or _EQ_SOME_RE.search(before)
            or _in_pattern(file, literal.start)
        ):
            found.append(literal)
    return found


def _enclosing_fn(file: RustFile, offset: int) -> str:
    spans = [span for span in file.functions if span.open < offset < span.close]
    return min(spans, key=lambda span: span.close - span.open).name if spans else ""


def rule_format_string(tree: RustTree) -> list[Hit]:
    names = tree.format_names
    allow = {(entry["path"], entry["fn"], entry["name"]): entry.get("reason", "").strip() for entry in _allow_entries(tree.root, "format-string")}
    used: set[tuple[str, str, str]] = set()
    hits: list[Hit] = []
    for file in tree.files:
        if file.test_file:
            continue
        for literal in _format_compares(file, names):
            key = (file.rel, _enclosing_fn(file, literal.start), literal.value)
            if key in allow:
                used.add(key)
                continue
            hits.append((file.crate, f'{file.rel}:{file.line_of(literal.start)}: format name "{literal.value}" compared as a string'))
    for key, reason in sorted(allow.items()):
        entry = f"{ALLOW_FILE}: format-string allow entry {' '.join(key)}"
        if not reason:
            hits.append((REPO_CRATE, f"{entry} has no reason"))
        if key not in used:
            hits.append((REPO_CRATE, f"{entry} matches no compare"))
    return hits


def rule_host_call(tree: RustTree) -> list[Hit]:
    hits: list[Hit] = []
    for file in tree.files:
        if file.crate in HOST_EXEMPT_CRATES or file.test_file or file.rel.endswith("/build.rs") or "/examples/" in file.rel:
            continue
        if any(file.rel.startswith(prefix) for prefix in HOST_CALL_ALLOW):
            continue
        lines = {file.line_of(match.start()) for match in _HOST_CALL_RE.finditer(file.masked) if not file.in_test(match.start())}
        hits.extend((file.crate, f"{file.rel}:{line}: direct std host call in a crate of layers 0 to 2") for line in sorted(lines))
    return hits


def _in_host_impl(file: RustFile, offset: int) -> bool:
    for match in _HOST_IMPL_RE.finditer(file.masked, 0, offset):
        close = file.braces.get(match.end() - 1)
        if close is not None and match.end() <= offset < close:
            return True
    return False


def rule_process_start(tree: RustTree) -> list[Hit]:
    hits: list[Hit] = []
    used: set[tuple[str, str]] = set()
    for file in tree.files:
        if file.test_file or file.rel.startswith(PROCESS_START_EXEMPT) or file.rel.endswith("/build.rs"):
            continue
        for match in _PROCESS_START_RE.finditer(file.masked):
            start = match.start()
            before = file.masked[max(0, start - 200) : start]
            if file.in_test(start) or before.rstrip().endswith("fn") or _CONTEXT_HOST_RE.search(before):
                continue
            if _in_host_impl(file, start):
                continue
            name = _enclosing_fn(file, start)
            if (file.rel, name) in PROCESS_START_ALLOW:
                used.add((file.rel, name))
                continue
            hits.append((file.crate, f"{file.rel}:{file.line_of(start)}: a program start outside the start guard of a context, in fn {name or '?'}"))
    known = {file.rel for file in tree.files}
    for rel, name in sorted(set(PROCESS_START_ALLOW) - used):
        if rel in known:
            hits.append((rel.split("/")[1], f"{rel}: PROCESS_START_ALLOW names fn {name}, which starts no program"))
    return hits


def rule_stderr_write(tree: RustTree) -> list[Hit]:
    hits: list[Hit] = []
    used: set[tuple[str, str]] = set()
    for file in tree.files:
        if file.test_file or file.rel.startswith(STDERR_WRITE_EXEMPT) or file.rel.endswith("/build.rs") or "/examples/" in file.rel:
            continue
        for match in _STDERR_WRITE_RE.finditer(file.masked):
            start = match.start()
            if file.in_test(start):
                continue
            name = _enclosing_fn(file, start)
            if (file.rel, name) in STDERR_WRITE_ALLOW:
                used.add((file.rel, name))
                continue
            hits.append((file.crate, f"{file.rel}:{file.line_of(start)}: a write to standard error outside its sinks, in fn {name or '?'}"))
    known = {file.rel for file in tree.files}
    for rel, name in sorted(set(STDERR_WRITE_ALLOW) - used):
        if rel in known:
            hits.append((rel.split("/")[1], f"{rel}: STDERR_WRITE_ALLOW names fn {name}, which writes nothing to standard error"))
    return hits


def rule_apple_double(tree: RustTree) -> list[Hit]:
    hits: list[Hit] = []
    used: set[tuple[str, str]] = set()
    for file in tree.files:
        if file.test_file or file.rel.split("/")[2] != "src":
            continue
        for literal in file.literals:
            if literal.value != "._" or file.in_test(literal.start):
                continue
            name = _enclosing_fn(file, literal.start)
            if (file.rel, name) in APPLE_DOUBLE_ALLOW:
                used.add((file.rel, name))
                continue
            hits.append((file.crate, f"{file.rel}:{file.line_of(literal.start)}: a filter on names that start with ._ (AppleDouble files), in fn {name or '?'}"))
    known = {file.rel for file in tree.files}
    for rel, name in sorted(set(APPLE_DOUBLE_ALLOW) - used):
        if rel in known:
            hits.append((rel.split("/")[1], f"{rel}: APPLE_DOUBLE_ALLOW names fn {name}, which has no filter on ._ names"))
    return hits


def parse_machete(output: str) -> list[Hit]:
    hits: list[Hit] = []
    crate = REPO_CRATE
    for line in output.splitlines():
        if " -- " in line and not line.startswith("\t"):
            crate = line.split(" -- ", 1)[0].strip()
        elif line.startswith("\t") and line.strip():
            hits.append((crate, f"crates/{crate}/Cargo.toml:1: unused dependency {line.strip()}"))
    return hits


def _crate_dependency_keys(manifest: dict) -> list[str]:
    tables = [manifest.get("dependencies", {}), manifest.get("build-dependencies", {})]
    for target in manifest.get("target", {}).values():
        tables += [target.get("dependencies", {}), target.get("build-dependencies", {})]
    return [key for table in tables for key in table]


def rule_unused_dep(tree: RustTree) -> list[Hit]:
    machete = shutil.which("cargo-machete")
    if machete:
        proc = subprocess.run([machete, str(tree.root)], capture_output=True, text=True, check=False)
        return parse_machete(proc.stdout)
    corpus: dict[str, list[str]] = {}
    for file in tree.files:
        corpus.setdefault(file.crate, []).append(file.masked)
    hits: list[Hit] = []
    for manifest_path in sorted((tree.root / "crates").glob("*/Cargo.toml")):
        crate = manifest_path.parent.name
        manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
        features = json.dumps(manifest.get("features", {}))
        code = "\n".join(corpus.get(crate, []))
        for key in _crate_dependency_keys(manifest):
            in_features = f"dep:{key}" in features or f'"{key}/' in features or f'"{key}?/' in features
            if not in_features and not re.search(rf"\b{re.escape(key.replace('-', '_'))}\b", code):
                hits.append((crate, f"crates/{crate}/Cargo.toml:1: unused dependency {key}"))
    return hits


def rule_layer_link(tree: RustTree) -> list[Hit] | None:
    script = tree.root / LAYER_CHECK_SCRIPT
    if not script.is_file():
        return None
    proc = subprocess.run([sys.executable, str(script)], cwd=tree.root, capture_output=True, text=True, check=False)
    if proc.returncode == 0:
        return []
    if proc.returncode == EXIT_TOOL_MISSING:
        raise ToolMissing(proc.stderr.strip() or f"{LAYER_CHECK_SCRIPT} exited with {EXIT_TOOL_MISSING}")
    lines = [line for line in (proc.stdout + proc.stderr).splitlines() if line.strip()]
    return [(REPO_CRATE, line) for line in lines] or [(REPO_CRATE, f"{LAYER_CHECK_SCRIPT} failed")]


def _is_tool_script(rel: str, executable: bool) -> bool:
    parts = rel.split("/")
    if parts[0] == "crates":
        if len(parts) < 4 or parts[2] != "tools":
            return False
        inside = parts[3:]
    elif parts[0] == "tools":
        inside = parts[1:]
    else:
        return False
    name = inside[-1]
    if any(part in TOOL_DATA_DIRS or part == "tests" for part in inside[:-1]) or name.startswith(("._", "test_")):
        return False
    if name in ("__init__.py", "conftest.py") or name.endswith("_test.py"):
        return False
    return Path(name).suffix in TOOL_SCRIPT_SUFFIXES or (executable and "." not in name)


def rule_tool_reader(tree: RustTree) -> list[Hit]:
    root = tree.root
    candidates: list[str] = []
    index: dict[str, set[str]] = {}
    for rel in tree.tracked:
        path = root / rel
        if not path.is_file():
            continue
        if _is_tool_script(rel, os.access(path, os.X_OK)):
            candidates.append(rel)
        if path.suffix not in READER_SUFFIXES or path.name.startswith("._") or path.stat().st_size > READER_MAX_BYTES:
            continue
        for word in set(_WORD_RE.findall(path.read_text(encoding="utf-8", errors="replace"))):
            index.setdefault(word, set()).add(rel)
            index.setdefault(word.rsplit("/", 1)[-1], set()).add(rel)
    hits: list[Hit] = []
    for rel in candidates:
        name = rel.rsplit("/", 1)[-1]
        readers = index.get(name, set()) | index.get(rel, set())
        if name.endswith(".py") and len(name) > 6:
            readers |= {other for other in index.get(name[:-3], set()) if other.endswith(".py")}
        if not readers - {rel}:
            crate = rel.split("/")[1] if rel.startswith("crates/") else REPO_CRATE
            hits.append((crate, f"{rel}:1: no test, script, README or workflow names this tool"))
    return hits


RULE_FUNCTIONS = {
    "file-lines": rule_file_lines,
    "test-file-lines": rule_test_file_lines,
    "fn-lines": rule_fn_lines,
    "flat-match": rule_flat_match,
    "allow-reason": rule_allow_reason,
    "ignore-reason": rule_ignore_reason,
    "helper-copy": rule_helper_copy,
    "test-assert": rule_test_assert,
    "format-string": rule_format_string,
    "tool-reader": rule_tool_reader,
    "layer-link": rule_layer_link,
    "unused-dep": rule_unused_dep,
    "host-call": rule_host_call,
    "process-start": rule_process_start,
    "stderr-write": rule_stderr_write,
    "apple-double": rule_apple_double,
}


def collect_findings(root: Path, rules: list[str], tracked: list[str]) -> Findings:
    tree = RustTree(root, tracked)
    return {rule: run_rule(rule, RULE_FUNCTIONS[rule], tree) for rule in RUST_RULES if rule in rules}


def count_by_crate(hits: list[Hit]) -> Counter[str]:
    return Counter(crate for crate, _ in hits)


def format_counts(findings: Findings, crates: list[str] | None) -> list[str]:
    lines: list[str] = []
    total = 0
    for rule, hits in findings.items():
        if hits is None:
            lines.append(f"{rule} * not-wired")
            continue
        counts = count_by_crate(hits)
        shown = sorted(crates) if crates else sorted(counts)
        subtotal = 0
        for crate in shown:
            lines.append(f"{rule} {crate} {counts.get(crate, 0)}")
            subtotal += counts.get(crate, 0)
        lines.append(f"{rule} * {subtotal}")
        total += subtotal
    lines.append(f"total {total}")
    return lines


def filter_crates(findings: Findings, crates: list[str] | None) -> Findings:
    if not crates:
        return findings
    return {
        rule: None if hits is None else [hit for hit in hits if hit[0] in crates] for rule, hits in findings.items()
    }


def evaluate_counts(findings: Findings, baseline_data: dict, baseline_label: str) -> tuple[list[str], int]:
    errors: list[str] = []
    lowerable = 0
    configured: dict[str, dict[str, int]] = baseline_data.get("counts", {})
    for rule, hits in findings.items():
        if hits is None:
            continue
        limits = configured.get(rule, {})
        actual = count_by_crate(hits)
        for crate in sorted(set(actual) | set(limits)):
            found, allowed = actual.get(crate, 0), limits.get(crate, 0)
            if found > allowed:
                errors.append(f"[{rule}] {baseline_label}:1: count for '{crate}' is {found}, baseline is {allowed}")
                errors.extend(f"[{rule}] {text}" for owner, text in hits if owner == crate)
            elif found < allowed:
                lowerable += 1
    return errors, lowerable
