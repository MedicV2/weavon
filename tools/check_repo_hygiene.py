#!/usr/bin/env python3
"""Repository hygiene checks and the counts of the cleanup rules.

`--only` names each check. The same script counts each cleanup rule (`--count`) and ratchets each count.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import check_notices  # noqa: E402
import hygiene_anchors  # noqa: E402
import hygiene_docs  # noqa: E402
import hygiene_paths  # noqa: E402
import hygiene_weakened  # noqa: E402
import issues_tidy  # noqa: E402
import tool_missing  # noqa: E402
from source_anchor import AnchorMissing  # noqa: E402
from hygiene_rust import RUST_RULES, Findings, count_by_crate, evaluate_counts, filter_crates, format_counts  # noqa: E402
import hygiene_rust  # noqa: E402

BINARY_SUFFIXES = {
    ".png",
    ".jpg",
    ".jpeg",
    ".gif",
    ".webp",
    ".ico",
    ".woff",
    ".woff2",
    ".ttf",
    ".otf",
    ".ttc",
    ".pdf",
    ".docx",
    ".odt",
    ".pptx",
    ".xlsx",
    ".epub",
    ".zip",
    ".gz",
    ".zlib",
    ".bin",
    ".wasm",
    ".icc",
    ".sqlite",
}

# Permitted Pandoc 3.13 locations, kept as small as possible and justified from code:
# 1. Real `pandoc-3.13` compatibility alias definitions, completions, help text, and type declarations.
PANDOC_313_ALIAS_FILES = {
    "crates/weavon-core/src/compat.rs",
    "crates/weavon-cli/src/native.rs",
    "crates/weavon-cli/src/subcommands/completions.rs",
    "crates/weavon-cli/cold_texts.txt",
    "crates/weavon-c/include/weavon.h",
    "crates/weavon-wasm/js/weavon.d.ts",
    "bindings/node/core.d.ts",
    "bindings/node/index.d.ts",
    "bindings/node/native/src/engine.rs",
    "bindings/node/README.md",
    "bindings/python/weavon/__init__.py",
    "bindings/python/native/src/engine.rs",
}

# 2. Historical frozen benchmark files from v0.1.0 and v0.2.0.
HISTORICAL_BENCH_RE = re.compile(r"^benchmarks/results/(?:main|oracle|0\.[12]\.\d+-[^/]+)\.json$")

# 3. Lines explicitly documenting `--compat=pandoc-3.13` as a compatibility alias.
PANDOC_313_ALIAS_LINE_RE = re.compile(
    r"(?:alias.*pandoc-3\.13|pandoc-3\.13.*alias|--compat=pandoc-3\.13`?\s+(?:stays|is an alias))",
    re.IGNORECASE,
)

# 4. Checker and its own unit tests.
SELF_CHECK_FILES = {
    "tools/check_repo_hygiene.py",
    "tools/test_check_repo_hygiene.py",
}

OLD_NAME_CHECKER_FILES = SELF_CHECK_FILES | {
    "scripts/gate.py",
    "scripts/test_gate.py",
    "tools/changelog/join.py",
    "tools/measure/test_site_seo.py",
    "tools/measure/tests/test_licence_scan.py",
}

PANDOC_313_RE = re.compile(r"\b3\.13\b")
PANDOC_313_IDENT_RE = re.compile(r"\w*pandoc_?3_?13(?![0-9])\w*", re.IGNORECASE)
PANDOC_313_ALIAS_IDENTS = {
    # The C ABI keeps the old name of the compat mode as a public alias of the 3.14 mode.
    "WEAVON_MODE_COMPAT_PANDOC_3_13",
}
RUST_STRING_RE = re.compile(r'"(?:[^"\\]|\\.)*"')
OLD_NAME_RE = re.compile(r"randoc|\bvertir\b", re.IGNORECASE)
# `/Users/` followed by a quote is a bare prefix literal that a tool uses to find such paths, not a path.
LOCAL_PATH_RE = re.compile(r"env/env\.sh|env/research|/Volumes/|(?<![A-Za-z]:)/Users/(?!NAME/|[\"'])")
HISTORY_MARKER = "<!-- history -->"
# The facts check (`tools/site/build_site.py --check`) marks history blocks with these markers.
FACTS_HISTORY_START = "facts:history-start"
FACTS_HISTORY_END = "facts:history-end"

# The facts check and its tests quote lines of other tracked files. Each quoted line is
# checked in its own file, so a hit here would count the same line two times.
FACTS_CHECK_FILES = {
    "spec/facts-allowlist.json",
    "tools/measure/test_facts.py",
}
DEFAULT_BASELINE_REL = "tools/repo-hygiene-baseline.json"

CHANGELOG_HISTORY_HEADING_RE = re.compile(r"^##\s+\[?v?0\.[12]\.\d+")
# A closed row of docs/ISSUES.md is history only when it names the release that closed it.
CLOSED_IN_RELEASE_RE = re.compile(r"\bClosed in v\d+\.\d+\.\d+\b")
BENCHMARKS_HISTORY_HEADING_RE = re.compile(
    r"^##\s+(?:Weavon v0\.[12]\.\d+|Size and speed of v0\.[12]\.\d+|First 0\.[12]\.\d+ measurement|Release 0\.[12]\.\d+)"
)
# A `3.13` is about Pandoc only when the word Pandoc is on its line or an adjacent line
# (`Pandoc 3.13`, `pandoc-3.13`, an oracle path, a comment that wraps after "Pandoc").
PANDOC_WORD_RE = re.compile(r"pandoc", re.IGNORECASE)
# A `3.13` directly after the name of a different tool is the version of that tool, for example
# `Python :: 3.13`, `python-version: "3.13"` or `"python": "3.13.18"`.
OTHER_TOOL_VERSION_RE = re.compile(
    r"\b(?:python|py|node(?:\.?js)?|npm|lua(?:jit)?|ruby|perl|php|java|go|rustc?|cargo|ghc|cabal|"
    r"gcc|clang|llvm|typst|tectonic|texlive|macos|ios|ubuntu|debian|fedora|alpine|unicode|katex|mathjax)"
    r"(?:[-_ ]?version)?[\s\"':=<>~^v-]*$",
    re.IGNORECASE,
)


def is_pandoc_313_reference(lines: list[str], idx: int) -> bool:
    """Return True when line `idx` holds a `3.13` that refers to Pandoc."""
    line = lines[idx]
    window = "\n".join(lines[max(0, idx - 1) : idx + 2])
    if not PANDOC_WORD_RE.search(window):
        return False
    return any(
        not OTHER_TOOL_VERSION_RE.search(line[: match.start()]) for match in PANDOC_313_RE.finditer(line)
    )

KNOWN_ROOT_FILES = {
    "AGENTS.md",
    "CHANGELOG.md",
    "Cargo.lock",
    "Cargo.toml",
    "LICENSE-APACHE",
    "LICENSE-MIT",
    "README.md",
    "SECURITY.md",
    "THIRD_PARTY_NOTICES.md",
}

ALLOWED_UPPER_SEGMENTS = {
    "ADR",
    "AGENTS",
    "ARCHITECTURE",
    "BENCHMARKS",
    "CHANGELOG",
    "CITATIONS",
    "COMMANDS",
    "CONTRIBUTING",
    "CORPUS",
    "DATA_FILES_LICENCES",
    "INTEGRATIONS",
    "ISSUES",
    "LICENSE",
    "LICENSE-APACHE",
    "LICENSE-MIT",
    "MODULES",
    "NATIVE_FEATURES",
    "NOTICE",
    "PANDOC_TESTSUITE",
    "PRIOR_ART",
    "PROGRESS",
    "README",
    "SECURITY",
    "SERVER",
    "THIRD_PARTY_NOTICES",
    "VISION",
}

PLACEHOLDER_SEGMENTS = {
    "NAME",
    "CRATE",
    "FILE",
    "DIR",
    "TAG",
    "VERSION",
    "TARGET",
    "OUT",
    "OLD",
    "NEW",
    "DATADIR",
    "PATH",
    "ID",
}

MCP_METHOD_NAMES = {"tools/call", "tools/list"}

BACKTICK_RE = re.compile(r"`([^`\n]+)`")
MD_LINK_RE = re.compile(r"!?\[[^\]]*\]\(([^)\s]+)(?:\s+[\"'][^\"']*[\"'])?\)")
HTML_LINK_RE = re.compile(r"""(?:href|src|srcset)=["']([^"']+)["']""", re.IGNORECASE)


def list_tracked_files(root: Path) -> list[str]:
    """Return tracked file paths (POSIX relative to root), falling back to walking root."""
    if (root / ".git").exists():
        proc = tool_missing.run(
            ["git", "ls-files", "-z"],
            cwd=root,
            capture_output=True,
            check=False,
        )
        if proc.returncode == 0 and proc.stdout:
            return sorted(
                p.decode("utf-8", errors="surrogateescape")
                for p in proc.stdout.split(b"\0")
                if p
            )
    files: list[str] = []
    for path in sorted(root.rglob("*")):
        if not path.is_file():
            continue
        rel = path.relative_to(root)
        if any(part in {".git", "target", "__pycache__"} or part.startswith("._") for part in rel.parts):
            continue
        files.append(rel.as_posix())
    return files


def read_text_lines(path: Path) -> list[str] | None:
    if not path.is_file() or path.suffix.lower() in BINARY_SUFFIXES or path.name.startswith("._"):
        return None
    try:
        raw = path.read_bytes()
    except OSError:
        return None
    if b"\0" in raw[:4096]:
        return None
    return raw.decode("utf-8", errors="replace").splitlines()


def facts_history_indexes(lines: list[str]) -> set[int]:
    """Return the indexes of lines inside `facts:history-start` ... `facts:history-end` blocks."""
    indexes: set[int] = set()
    inside = False
    for idx, line in enumerate(lines):
        if FACTS_HISTORY_START in line:
            inside = True
        if inside:
            indexes.add(idx)
        if FACTS_HISTORY_END in line:
            inside = False
    return indexes


def stale_rust_identifiers(line: str) -> set[str]:
    return set(PANDOC_313_IDENT_RE.findall(RUST_STRING_RE.sub('""', line))) - PANDOC_313_ALIAS_IDENTS


def check_pandoc_version(root: Path) -> list[str]:
    """Check 1: no `3.13` as the current target in tracked files, Rust comments and Rust identifiers."""
    findings: list[str] = []
    for rel in list_tracked_files(root):
        if rel in SELF_CHECK_FILES or rel in PANDOC_313_ALIAS_FILES or rel in FACTS_CHECK_FILES:
            continue
        # Each reason in the baseline names the version that it allows.
        if rel == DEFAULT_BASELINE_REL or HISTORICAL_BENCH_RE.match(rel):
            continue
        lines = read_text_lines(root / rel)
        if lines is None:
            continue

        is_rs = rel.endswith(".rs")
        facts_history = facts_history_indexes(lines)
        in_changelog_history = False
        in_issues_closed = False
        in_benchmarks_history = False

        for idx, line in enumerate(lines):
            lineno = idx + 1
            if rel == "CHANGELOG.md" and CHANGELOG_HISTORY_HEADING_RE.match(line):
                in_changelog_history = True
            if rel == "docs/ISSUES.md" and line.startswith("## "):
                in_issues_closed = line.strip() == issues_tidy.CLOSED
            if rel == "docs/BENCHMARKS.md" and line.startswith("## "):
                in_benchmarks_history = bool(BENCHMARKS_HISTORY_HEADING_RE.match(line))

            closed_in_release = in_issues_closed and CLOSED_IN_RELEASE_RE.search(line)
            if in_changelog_history or closed_in_release or in_benchmarks_history or idx in facts_history:
                continue

            if is_rs and not line.lstrip().startswith(("//", "/*", "* ")):
                names = stale_rust_identifiers(line)
                if names:
                    findings.append(f"{rel}:{lineno}: stale Pandoc 3.13 identifier: {', '.join(sorted(names))}")
                continue

            if not is_pandoc_313_reference(lines, idx):
                continue

            if HISTORY_MARKER in line:
                continue

            # Permit explicit documentation of `--compat=pandoc-3.13` as an alias of 3.14.
            window = "\n".join(lines[max(0, idx - 1) : min(len(lines), idx + 2)])
            if "pandoc-3.13" in line and "alias" in window.lower():
                continue
            if PANDOC_313_ALIAS_LINE_RE.search(line):
                continue

            excerpt = line.strip()
            if len(excerpt) > 100:
                excerpt = excerpt[:97] + "..."
            findings.append(f"{rel}:{lineno}: stale Pandoc 3.13 reference: {excerpt}")
    return findings


def check_old_name(root: Path) -> list[str]:
    """Check 2: no `randoc` or `vertir` outside marked history."""
    findings: list[str] = []
    for rel in list_tracked_files(root):
        if rel in OLD_NAME_CHECKER_FILES:
            continue
        lines = read_text_lines(root / rel)
        if lines is None:
            continue
        facts_history = facts_history_indexes(lines)
        in_changelog_history = False
        for lineno, line in enumerate(lines, 1):
            if rel == "CHANGELOG.md" and CHANGELOG_HISTORY_HEADING_RE.match(line):
                in_changelog_history = True
            if in_changelog_history or (lineno - 1) in facts_history:
                continue
            if HISTORY_MARKER in line:
                continue
            match = OLD_NAME_RE.search(line)
            if match:
                findings.append(f"{rel}:{lineno}: old project name '{match.group(0)}'")
    return findings


def check_local_paths(root: Path) -> list[str]:
    """Check 3: no `env/env.sh`, `env/research`, `/Volumes/`, `/Users/` paths in tracked files."""
    findings: list[str] = []
    for rel in list_tracked_files(root):
        if rel in SELF_CHECK_FILES or rel in FACTS_CHECK_FILES:
            continue
        lines = read_text_lines(root / rel)
        if lines is None:
            continue
        for lineno, line in enumerate(lines, 1):
            match = LOCAL_PATH_RE.search(line)
            if match:
                findings.append(f"{rel}:{lineno}: local machine path '{match.group(0)}'")
    return findings


def _is_placeholder_segment(seg: str) -> bool:
    stem = seg.split(".", 1)[0]
    if seg in PLACEHOLDER_SEGMENTS or any(part in PLACEHOLDER_SEGMENTS for part in re.split(r"[_-]", stem)):
        return True
    if seg.isupper() and len(seg) >= 2 and seg not in ALLOWED_UPPER_SEGMENTS and stem not in ALLOWED_UPPER_SEGMENTS:
        return True
    return False


def _looks_like_repo_path(tok: str, *, in_crate_rs: bool, top_dirs: set[str]) -> bool:
    if not tok or tok in MCP_METHOD_NAMES or any(
        ch in tok
        for ch in (" ", "\t", "*", "?", "{", "}", "<", ">", "$", ":", "|", '"', "'", "(", ")", "[", "]", "=", ",", ";", "\\")
    ):
        return False
    if tok.startswith(("http://", "https://", "/", "./", "../", "~")):
        return False
    if "/" not in tok:
        if tok in KNOWN_ROOT_FILES:
            return True
        if in_crate_rs and tok.endswith(".rs"):
            return True
        return False
    parts = [p for p in tok.strip("/").split("/") if p]
    if not parts or any(_is_placeholder_segment(p) for p in parts):
        return False
    if parts[0] in top_dirs:
        return True
    if in_crate_rs and parts[0] in {"tests", "tools"}:
        return True
    if in_crate_rs and parts[0] == "src" and tok.endswith(".rs"):
        return True
    return False


def _is_cargo_output(root: Path, tok: str) -> bool:
    parts = tok.strip("/").split("/")
    return any(part == "target" and (root.joinpath(*parts[:index]) / "Cargo.toml").is_file() for index, part in enumerate(parts))


def check_doc_paths(root: Path) -> list[str]:
    findings: list[str] = []
    tracked = list_tracked_files(root)
    top_dirs = {rel.split("/", 1)[0] for rel in tracked if "/" in rel}
    candidates = [
        rel
        for rel in tracked
        if rel.endswith(".md")
        or (rel.startswith("crates/") and rel.endswith(".rs") and not {"fuzz", "target"} & set(rel.split("/")))
    ]

    for rel_str in candidates:
        path = root / rel_str
        lines = read_text_lines(path)
        if lines is None:
            continue
        rel = Path(rel_str)
        is_rs = path.suffix == ".rs"
        crate_dir = root / rel.parts[0] / rel.parts[1] if len(rel.parts) >= 2 and rel.parts[0] == "crates" else None
        in_fence = False

        for lineno, line in enumerate(lines, 1):
            if is_rs:
                if not line.lstrip().startswith("//!"):
                    continue
            else:
                if line.lstrip().startswith("```"):
                    in_fence = not in_fence
                    continue
                if in_fence:
                    continue

            for match in BACKTICK_RE.finditer(line):
                tok = match.group(1).strip()
                if not _looks_like_repo_path(tok, in_crate_rs=is_rs, top_dirs=top_dirs):
                    continue
                if (root / tok).exists() or (path.parent / tok).exists() or _is_cargo_output(root, tok):
                    continue
                if crate_dir is not None and (crate_dir / tok).exists():
                    continue
                findings.append(f"{rel_str}:{lineno}: referenced repository path '{tok}' does not exist")
    return findings


def check_notices_wrapper(root: Path) -> list[str]:
    """Check 5: THIRD_PARTY_NOTICES.md, third_party/licences/, Cargo.lock, and crate NOTICE.md."""
    _, errors = check_notices.check_notices(root, run_cargo=False)
    return errors


def check_issues_table(root: Path) -> list[str]:
    """Check 6: no row with 'Closed by' in an open table of docs/ISSUES.md."""
    issues_path = root / "docs/ISSUES.md"
    if not issues_path.is_file():
        return []
    text = issues_path.read_text(encoding="utf-8")
    return issues_tidy.find_closed_in_open_tables(text, label="docs/ISSUES.md")


def _resolve_crate_readme(root: Path, crate_dir: Path, workspace_readme: str | None) -> Path | None:
    manifest = crate_dir / "Cargo.toml"
    data = tomllib.loads(manifest.read_text(encoding="utf-8"))
    pkg = data.get("package", {})
    readme = pkg.get("readme")
    if readme is False:
        return None
    if isinstance(readme, dict) and readme.get("workspace") is True:
        if not workspace_readme:
            return None
        return (root / workspace_readme).resolve()
    if isinstance(readme, str):
        return (crate_dir / readme).resolve()
    default_readme = crate_dir / "README.md"
    return default_readme.resolve() if default_readme.is_file() else None


def check_crate_readme_links(root: Path) -> list[str]:
    """Check 7: each relative link in a README shipped by a published crate resolves from the crate folder."""
    findings: list[str] = []
    root_manifest = root / "Cargo.toml"
    workspace_readme: str | None = None
    if root_manifest.is_file():
        ws_pkg = tomllib.loads(root_manifest.read_text(encoding="utf-8")).get("workspace", {}).get("package", {})
        if isinstance(ws_pkg.get("readme"), str):
            workspace_readme = ws_pkg["readme"]

    crates_dir = root / "crates"
    if not crates_dir.is_dir():
        return findings

    for crate_dir in sorted(crates_dir.iterdir()):
        if not crate_dir.is_dir() or not check_notices.is_publishable(crate_dir):
            continue
        readme_path = _resolve_crate_readme(root, crate_dir, workspace_readme)
        if readme_path is None:
            continue
        crate_rel = crate_dir.relative_to(root).as_posix()
        if not readme_path.is_file():
            findings.append(
                f"{crate_rel}/Cargo.toml:1: configured readme '{readme_path}' does not exist"
            )
            continue

        try:
            readme_label = readme_path.relative_to(root.resolve()).as_posix()
        except ValueError:
            readme_label = str(readme_path)

        lines = readme_path.read_text(encoding="utf-8").splitlines()
        in_fence = False
        for lineno, line in enumerate(lines, 1):
            if line.lstrip().startswith("```"):
                in_fence = not in_fence
                continue
            if in_fence:
                continue

            targets: list[str] = []
            for match in MD_LINK_RE.finditer(line):
                targets.append(match.group(1))
            for match in HTML_LINK_RE.finditer(line):
                targets.append(match.group(1))

            for raw_target in targets:
                target = raw_target.strip().strip("<>")
                if not target or target.startswith(("#", "http://", "https://", "mailto:", "data:")):
                    continue
                clean = target.split("#", 1)[0].split("?", 1)[0]
                if not clean:
                    continue
                resolved = (crate_dir / clean).resolve()
                if not resolved.exists():
                    findings.append(
                        f"{readme_label}:{lineno}: relative link '{raw_target}' shipped by "
                        f"`{crate_dir.name}` does not resolve from {crate_rel}/"
                    )
    return findings


OUT_DIR_ENV_RE = re.compile(r"""\b(?:(?:core|std)::)?(?:option_)?env!\s*[\(\[\{]\s*"OUT_DIR"\s*(?:,|[\)\]\}])""")
MACRO_CALL_BEFORE_RE = re.compile(r"""\b(?:(?:core|std)::)?([A-Za-z_][A-Za-z0-9_]*)\s*!\s*$""")
INCLUDE_MACROS = {"include", "include_str", "include_bytes"}


def _strip_rust_comments(text: str) -> str:
    """Replace Rust line and nested block comments with spaces while preserving newlines."""
    out: list[str] = []
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        # Skip raw string literals r#"..."# and normal string literals "..." without stripping inside them.
        if ch == "r" and i + 1 < n and text[i + 1] in ('"', "#"):
            j = i + 1
            while j < n and text[j] == "#":
                j += 1
            if j < n and text[j] == '"':
                hashes = "#" * (j - i - 1)
                end_tok = '"' + hashes
                end = text.find(end_tok, j + 1)
                if end == -1:
                    out.append(text[i:])
                    break
                end += len(end_tok)
                out.append(text[i:end])
                i = end
                continue
        if ch == '"':
            j = i + 1
            while j < n:
                if text[j] == "\\" and j + 1 < n:
                    j += 2
                    continue
                if text[j] == '"':
                    j += 1
                    break
                j += 1
            out.append(text[i:j])
            i = j
            continue
        if ch == "/" and i + 1 < n and text[i + 1] == "/":
            j = text.find("\n", i + 2)
            if j == -1:
                out.append(" " * (n - i))
                break
            out.append(" " * (j - i) + "\n")
            i = j + 1
            continue
        if ch == "/" and i + 1 < n and text[i + 1] == "*":
            depth = 1
            j = i + 2
            while j < n and depth > 0:
                if text[j] == "/" and j + 1 < n and text[j + 1] == "*":
                    depth += 1
                    out.append("  ")
                    j += 2
                elif text[j] == "*" and j + 1 < n and text[j + 1] == "/":
                    depth -= 1
                    out.append("  ")
                    j += 2
                elif text[j] == "\n":
                    out.append("\n")
                    j += 1
                else:
                    out.append(" ")
                    j += 1
            out.append("  ")
            i = j
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def _enclosing_macros(text: str, pos: int) -> list[str]:
    """Return enclosing macro names (innermost first) around byte offset `pos`.

    Stops and inserts `""` when an enclosing delimiter is not a macro call.
    """
    pairs = {")": "(", "]": "[", "}": "{"}
    openers = {"(", "[", "{"}
    stack: list[int] = []
    i = 0
    while i < pos:
        ch = text[i]
        # Skip raw string literals r#"..."# (and byte raw strings br#"..."#).
        if ch == "r" and i + 1 < pos and text[i + 1] in ('"', "#"):
            j = i + 1
            while j < pos and text[j] == "#":
                j += 1
            if j < pos and text[j] == '"':
                end_tok = '"' + "#" * (j - i - 1)
                end = text.find(end_tok, j + 1, pos)
                i = (end + len(end_tok)) if end != -1 else pos
                continue
        if ch == '"':
            i += 1
            while i < pos:
                if text[i] == "\\" and i + 1 < pos:
                    i += 2
                    continue
                if text[i] == '"':
                    i += 1
                    break
                i += 1
            continue
        # Skip character literals like '(' or '"' (not lifetimes like 'a).
        if ch == "'" and i + 2 < pos:
            if text[i + 1] == "\\" and i + 3 < pos:
                end = text.find("'", i + 3, min(pos, i + 12))
                if end != -1:
                    i = end + 1
                    continue
            elif text[i + 2] == "'":
                i += 3
                continue
        if ch in openers:
            stack.append(i)
        elif ch in pairs and stack and text[stack[-1]] == pairs[ch]:
            stack.pop()
        i += 1

    macros: list[str] = []
    for open_pos in reversed(stack):
        prefix = text[:open_pos]
        match = MACRO_CALL_BEFORE_RE.search(prefix)
        macros.append(match.group(1) if match else "")
    return macros


def check_out_dir_env(root: Path) -> list[str]:
    """Check 8: env!(\"OUT_DIR\") is permitted only inside include!, include_str!, or include_bytes!."""
    findings: list[str] = []
    for rel in list_tracked_files(root):
        if not rel.endswith(".rs"):
            continue
        path = root / rel
        if not path.is_file() or path.name.startswith("._"):
            continue
        try:
            raw = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        if "OUT_DIR" not in raw:
            continue
        stripped = _strip_rust_comments(raw)
        for match in OUT_DIR_ENV_RE.finditer(stripped):
            enclosing = _enclosing_macros(stripped, match.start())
            idx = 0
            while idx < len(enclosing) and enclosing[idx] == "concat":
                idx += 1
            if idx < len(enclosing) and enclosing[idx] in INCLUDE_MACROS:
                continue
            lineno = stripped.count("\n", 0, match.start()) + 1
            findings.append(
                f"{rel}:{lineno}: env!(\"OUT_DIR\") must be inside include!, include_str!, or include_bytes!; "
                "embed the generated data instead of the OUT_DIR path"
            )
    return findings


CHECKS = {
    "pandoc-version": check_pandoc_version,
    "old-name": check_old_name,
    "local-paths": check_local_paths,
    "doc-paths": check_doc_paths,
    "notices": check_notices_wrapper,
    "issues-table": check_issues_table,
    "crate-readme-links": check_crate_readme_links,
    "out-dir-env": check_out_dir_env,
    "target-paths": lambda root: hygiene_paths.check_target_paths(root, list_tracked_files(root)),
    "data-folder": lambda root: hygiene_paths.check_data_folder(root, list_tracked_files(root)),
    "tool-anchors": lambda root: hygiene_anchors.check_tool_anchors(root, list_tracked_files(root)),
    "repo-map": lambda root: hygiene_docs.check_repo_map(root, list_tracked_files(root)),
    "doc-anchors": lambda root: hygiene_docs.check_doc_anchors(root, list_tracked_files(root)),
}


def run_checks(root: Path, only: list[str] | None = None) -> dict[str, list[str]]:
    selected = only if only else list(CHECKS)
    return {name: tool_missing.run_rule(name, CHECKS[name], root) for name in selected}


def _match_group(path: str, groups: dict[str, dict]) -> str | None:
    """Return the most specific baseline path group matching `path`, or None."""
    best: str | None = None
    for pattern in groups:
        if pattern.endswith("/"):
            matched = path.startswith(pattern)
        else:
            matched = path == pattern
        if matched and (best is None or len(pattern) > len(best)):
            best = pattern
    return best


def evaluate_with_baseline(
    results: dict[str, list[str]],
    baseline_data: dict,
    baseline_label: str = DEFAULT_BASELINE_REL,
) -> list[str]:
    """Compare check findings against exact per-group ratchet counts.

    Fails when:
    - Any finding falls outside a baselined group.
    - Any group has more findings than its baseline (prints every finding in that group).
    - Any group has fewer findings than its baseline (forces lowering the baseline in the same commit).
    - Any baseline entry has a non-positive count or no reason.
    """
    errors: list[str] = []
    checks_cfg: dict[str, dict[str, dict]] = baseline_data.get("checks", {})

    for check_name, findings in results.items():
        groups = checks_cfg.get(check_name, {})
        bucketed: dict[str, list[str]] = {group: [] for group in groups}
        unmatched: list[str] = []

        for finding in findings:
            rel_path = finding.split(":", 1)[0]
            group = _match_group(rel_path, groups)
            if group is None:
                unmatched.append(finding)
            else:
                bucketed[group].append(finding)

        for item in unmatched:
            errors.append(f"[{check_name}] {item}")

        for group, spec in sorted(groups.items()):
            if not str(spec.get("reason", "")).strip():
                errors.append(f"[{check_name}] {baseline_label}:1: baseline entry for '{group}' needs a reason")
            expected = spec.get("count")
            if not isinstance(expected, int) or expected <= 0:
                errors.append(
                    f"[{check_name}] {baseline_label}:1: baseline count for '{group}' must be a positive integer "
                    f"(remove clean groups instead of setting 0)"
                )
                continue
            actual_items = bucketed[group]
            actual = len(actual_items)
            if actual > expected:
                errors.append(
                    f"[{check_name}] {baseline_label}:1: baseline exceeded for '{group}': "
                    f"found {actual}, baseline is {expected}"
                )
                for item in actual_items:
                    errors.append(f"[{check_name}] {item}")
            elif actual < expected:
                errors.append(
                    f"[{check_name}] {baseline_label}:1: baseline stale for '{group}': "
                    f"found {actual}, baseline is {expected}; "
                    f"lower {baseline_label} in the same commit"
                )

    return errors


def collect_findings(root: Path, rules: list[str]) -> Findings:
    tracked = tool_missing.run_rule(", ".join(rules), list_tracked_files, root)
    return hygiene_rust.collect_findings(root, rules, tracked)


def tighten_baseline(
    results: dict[str, list[str]], findings: Findings, data: dict, crates: list[str] | None
) -> list[str]:
    changes: list[str] = []
    checks: dict[str, dict[str, dict]] = data.setdefault("checks", {})
    for name, items in results.items():
        groups = checks.get(name, {})
        for group in list(groups):
            actual = sum(1 for item in items if _match_group(item.split(":", 1)[0], groups) == group)
            if actual < groups[group]["count"]:
                changes.append(f"checks {name} {group}: {groups[group]['count']} -> {actual}")
                if actual:
                    groups[group]["count"] = actual
                else:
                    del groups[group]
    counts: dict[str, dict[str, int]] = data.setdefault("counts", {})
    for rule, hits in findings.items():
        if hits is None:
            continue
        actual = count_by_crate(hits)
        if rule not in counts:
            counts[rule] = dict(sorted(actual.items()))
            changes.append(f"counts {rule}: first values, {sum(actual.values())} in {len(actual)} crates")
            continue
        for crate in crates or list(counts[rule]):
            if actual.get(crate, 0) < counts[rule].get(crate, 0):
                changes.append(f"counts {rule} {crate}: {counts[rule][crate]} -> {actual.get(crate, 0)}")
                if actual.get(crate, 0):
                    counts[rule][crate] = actual[crate]
                else:
                    del counts[rule][crate]
    return changes


def main(argv: list[str] | None = None) -> int:
    try:
        return _main(argv)
    except tool_missing.ToolMissing as error:
        print(f"repo-hygiene: {error}", file=sys.stderr)
        return tool_missing.EXIT_TOOL_MISSING
    except AnchorMissing as error:
        print(f"repo-hygiene: {error}", file=sys.stderr)
        return 1


def _main(argv: list[str] | None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="Repository root directory")
    parser.add_argument(
        "--only",
        action="append",
        choices=list(CHECKS),
        help="Run only the named check (repeatable)",
    )
    parser.add_argument(
        "--baseline",
        type=Path,
        default=None,
        help=f"Baseline JSON file for ratchet counts (defaults to <root>/{DEFAULT_BASELINE_REL} if present)",
    )
    parser.add_argument(
        "--no-baseline",
        action="store_true",
        help="Ignore the ratchet baseline and fail on every raw finding",
    )
    parser.add_argument(
        "--weakened",
        nargs="?",
        const="origin/main",
        metavar="REF",
        help="Only compare ignore marks, skips, exclusions and baselines with the merge base of REF (origin/main), or with HEAD^ on REF itself",
    )
    parser.add_argument("--count", action="store_true", help="Print the count of each cleanup rule and exit")
    parser.add_argument(
        "--rule",
        action="append",
        choices=RUST_RULES,
        help="Limit the counts to the named cleanup rule (repeatable)",
    )
    parser.add_argument("--crate", action="append", help="Limit the counts to the named crate (repeatable)")
    parser.add_argument(
        "--tighten",
        action="store_true",
        help="Lower each baseline value to the current count and write the baseline file",
    )
    args = parser.parse_args(argv)

    root = args.root.resolve()
    if args.weakened:
        try:
            weakened = tool_missing.run_rule("weakened-checks", hygiene_weakened.check_weakened, root, args.weakened)
        except ValueError as error:
            print(f"weakened-checks: {error}", file=sys.stderr)
            return 2
        for item in weakened:
            print(f"[weakened-checks] {item}", file=sys.stderr)
        if weakened:
            print(f"weakened-checks: {len(weakened)} check(s) got weaker with no record", file=sys.stderr)
            return 1
        print("weakened-checks: ok (no check got weaker without a register or issue id)")
        return 0
    if args.tighten and (args.count or args.no_baseline):
        parser.error("--tighten cannot run with --count or --no-baseline")
    if args.count:
        findings = filter_crates(collect_findings(root, args.rule or list(RUST_RULES)), args.crate)
        print("\n".join(format_counts(findings, args.crate)))
        return 0

    run_old = bool(args.only) or not args.rule
    run_rules = bool(args.rule) or not args.only
    results = run_checks(root, only=args.only) if run_old else {}
    findings = collect_findings(root, args.rule or list(RUST_RULES)) if run_rules else {}
    findings = filter_crates(findings, args.crate)

    baseline_path: Path | None = None
    if not args.no_baseline:
        candidate = args.baseline.resolve() if args.baseline else (root / DEFAULT_BASELINE_REL)
        if candidate.is_file():
            baseline_path = candidate
        elif args.baseline is not None or args.tighten:
            print(f"repo-hygiene: baseline file not found: {candidate}", file=sys.stderr)
            return 2

    if args.tighten:
        baseline_data = json.loads(baseline_path.read_text(encoding="utf-8"))
        changes = tighten_baseline(results, findings, baseline_data, args.crate)
        baseline_path.write_text(json.dumps(baseline_data, indent=2) + "\n", encoding="utf-8")
        print("\n".join(changes) if changes else "repo-hygiene: baseline already tight")
        return 0

    if baseline_path is not None:
        baseline_data = json.loads(baseline_path.read_text(encoding="utf-8"))
        try:
            label = baseline_path.relative_to(root).as_posix()
        except ValueError:
            label = str(baseline_path)
        errors = evaluate_with_baseline(results, baseline_data, baseline_label=label)
        count_errors, lowerable = evaluate_counts(findings, baseline_data, baseline_label=label)
        errors += count_errors
        if errors:
            for item in errors:
                print(item, file=sys.stderr)
            print(f"repo-hygiene: {len(errors)} error(s) against baseline {label}", file=sys.stderr)
            return 1
        ratcheted = sum(
            spec["count"]
            for name in results
            for spec in baseline_data.get("checks", {}).get(name, {}).values()
        ) + sum(sum(baseline_data.get("counts", {}).get(rule, {}).values()) for rule in findings)
        suffix = f"; {lowerable} count baselines can be lowered with --tighten" if lowerable else ""
        print(f"repo-hygiene: ok ({len(results) + len(findings)} checks passed; {ratcheted} baseline hits ratcheted{suffix})")
        return 0

    total = 0
    for name, items in results.items():
        for item in items:
            print(f"[{name}] {item}", file=sys.stderr)
            total += 1
    for rule, hits in findings.items():
        for _, text in hits or []:
            print(f"[{rule}] {text}", file=sys.stderr)
            total += 1
    failing = sum(1 for items in results.values() if items) + sum(1 for hits in findings.values() if hits)
    if total:
        print(f"repo-hygiene: {total} finding(s) across {failing} check(s)", file=sys.stderr)
        return 1
    print(f"repo-hygiene: ok ({len(results) + len(findings)} checks passed)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
