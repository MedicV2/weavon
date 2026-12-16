from __future__ import annotations

import ast
import re
from pathlib import Path

TOOL_PATH_RE = re.compile(r"(?:tools|scripts|crates/[^/]+/tools)/(?:[^/]+/)*[^/]+\.py")
READ_CALLS = frozenset({"read_text", "read_bytes"})

ALLOWED: dict[str, str] = {
    "crates/weavon-core/tools/abbreviations.py": "writes abbreviation_table.rs and reads other data files",
    "crates/weavon-core/tools/shared_nfc.py": "writes nfc_tables.rs and reads Unicode data files",
    "crates/weavon-core/tools/shared_tables.py": "writes tables.rs and reads other data files",
    "crates/weavon-index/tools/nfkc_casefold.py": "writes fold_table.rs and reads Unicode data files",
    "crates/weavon-html/tools/attributes.py": "writes html_attributes.rs and attributes.rs and reads them back to compare the whole files",
    "scripts/gen_inventory.py": "writes extensions_data.rs and reads it back to compare the whole file",
    "tools/adr/check_crates.py": "the absence of a deny line in src/lib.rs is the finding that it reports",
    "tools/measure/licence_scan.py": "runs as a lone copy of the file, and stops with exit 2 when fonts.rs has no FontPackSpec",
    "tools/rust_source.py": "names tests.rs to sort test files by path, and reads each Rust file whole to lex it",
    "tools/site/build_site.py": "names formats.rs as the source of a fact, and site_data.py reads it",
    "tools/site/check_facts.py": "names formats.rs as the source of a fact, and reads each tracked file as a token source",
}


def is_tool(rel: str) -> bool:
    name = Path(rel).name
    return bool(TOOL_PATH_RE.fullmatch(rel)) and not name.startswith(("test_", "._")) and "tests" not in rel.split("/")


def rust_file_name(node: ast.AST) -> bool:
    return (
        isinstance(node, ast.Constant)
        and isinstance(node.value, str)
        and node.value.endswith(".rs")
        and "*" not in node.value
        and not node.value.startswith(".")
        and not any(char.isspace() for char in node.value)
    )


def is_read(node: ast.AST) -> bool:
    if not isinstance(node, ast.Call):
        return False
    func = node.func
    name = func.attr if isinstance(func, ast.Attribute) else getattr(func, "id", "")
    if name in READ_CALLS:
        return True
    if name != "open":
        return False
    mode = node.args[1] if len(node.args) > 1 else next((k.value for k in node.keywords if k.arg == "mode"), None)
    return not (isinstance(mode, ast.Constant) and isinstance(mode.value, str) and set(mode.value) & set("wax"))


def imports_helper(tree: ast.AST) -> bool:
    for node in ast.walk(tree):
        if isinstance(node, ast.Import) and any(alias.name == "source_anchor" for alias in node.names):
            return True
        if isinstance(node, ast.ImportFrom) and node.module == "source_anchor":
            return True
    return False


def unhelped_readers(root: Path, tracked: list[str]) -> dict[str, tuple[int, str]]:
    found: dict[str, tuple[int, str]] = {}
    for rel in tracked:
        if not is_tool(rel):
            continue
        try:
            tree = ast.parse((root / rel).read_text(encoding="utf-8"))
        except (OSError, SyntaxError, UnicodeDecodeError):
            continue
        names = [node for node in ast.walk(tree) if rust_file_name(node)]
        if names and any(is_read(node) for node in ast.walk(tree)) and not imports_helper(tree):
            first = min(names, key=lambda node: node.lineno)
            found[rel] = (first.lineno, first.value)
    return found


def check_tool_anchors(root: Path, tracked: list[str], allowed: dict[str, str] = ALLOWED) -> list[str]:
    return [
        f"{rel}:{lineno}: names {name} and reads files, find its text with source_anchor.Source, or add the tool to ALLOWED in tools/hygiene_anchors.py with a reason"
        for rel, (lineno, name) in sorted(unhelped_readers(root, tracked).items())
        if rel not in allowed
    ]
