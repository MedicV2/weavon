"""Find folders that the repository maps leave out, and links to headings that do not exist.

Rule `repo-map` finds a folder with no row in its map. A row names a folder
when the first cell of a Markdown table row holds the path of the folder, or
a path in the folder, in backticks. `AGENTS.md` maps each top-level folder and
each folder in `plugins/` and `packaging/`. `docs/README.md` maps each folder
in `tools/`.

Rule `doc-anchors` finds a link in a tracked Markdown file whose `#anchor`
names no heading of the Markdown file that it links to. The anchor of a
heading is the GitHub anchor. It is the text in lower case, with spaces as
hyphens and no punctuation other than hyphens and underscores. A second
heading with the same text adds `-1`. A Pandoc identifier `{#id}` after a heading sets the
anchor, and an `id` or `name` attribute adds one.
"""

from __future__ import annotations

import re
from collections import Counter
from collections.abc import Iterator
from pathlib import Path
from urllib.parse import unquote

PARITY_BROKEN_LINK = ("crates/weavon-c/tests/parity/notes.md", "#sumary")

MAPS = {
    "AGENTS.md": ("", "plugins/", "packaging/"),
    "docs/README.md": ("tools/",),
}

FIRST_CELL_RE = re.compile(r"^\s*\|([^|]*)\|")
BACKTICK_RE = re.compile(r"`([^`\n]+)`")
UP_PREFIX_RE = re.compile(r"^(?:\.\.?/)+")
FENCE_RE = re.compile(r"^ {0,3}(`{3,}|~{3,})")
HEADING_RE = re.compile(r"^ {0,3}#{1,6}[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$")
PANDOC_ID_RE = re.compile(r"\{#([^\s}]+)[^}]*\}$")
ID_ATTRIBUTE_RE = re.compile(r"""\b(?:id|name)=["']([^"']+)["']""")
MARKUP_RE = re.compile(r"<!--.*?-->|<[^>]+>")
LINK_TEXT_RE = re.compile(r"!?\[([^\]]*)\]\([^)]*\)")
CODE_SPAN_RE = re.compile(r"(`+).*?\1")
LINK_TARGET_RE = re.compile(r"\]\(\s*<?([^)\s>]+)")
URL_SCHEME_RE = re.compile(r"^[A-Za-z][A-Za-z0-9+.-]*:")
LINE_ANCHOR_RE = re.compile(r"L\d+(?:-L\d+)?")


def folders(tracked: list[str], prefix: str) -> set[str]:
    return {
        prefix + rest.split("/", 1)[0]
        for rel in tracked
        if rel.startswith(prefix) and "/" in (rest := rel[len(prefix) :])
    }


def row_paths(text: str) -> set[str]:
    return {
        UP_PREFIX_RE.sub("", path).rstrip("/")
        for match in map(FIRST_CELL_RE.match, text.splitlines())
        if match
        for path in BACKTICK_RE.findall(match.group(1))
    }


def check_repo_map(root: Path, tracked: list[str]) -> list[str]:
    findings: list[str] = []
    for map_rel, prefixes in MAPS.items():
        map_path = root / map_rel
        named = row_paths(map_path.read_text(encoding="utf-8")) if map_path.is_file() else set()
        for prefix in prefixes:
            for folder in sorted(folders(tracked, prefix)):
                if not any(path == folder or path.startswith(folder + "/") for path in named):
                    findings.append(f"{map_rel}:1: folder `{folder}/` has no row")
    return findings


def prose_lines(text: str) -> Iterator[tuple[int, str]]:
    fence = ""
    for lineno, line in enumerate(text.splitlines(), 1):
        match = FENCE_RE.match(line)
        if match and (not fence or match.group(1).startswith(fence)):
            fence = "" if fence else match.group(1)
        elif not fence:
            yield lineno, line


def heading_anchor(text: str) -> str:
    pandoc_id = PANDOC_ID_RE.search(text)
    if pandoc_id:
        return pandoc_id.group(1)
    plain = MARKUP_RE.sub("", LINK_TEXT_RE.sub(r"\1", text)).lower()
    return "".join(char for char in plain if char.isalnum() or char in " -_").replace(" ", "-")


def page_anchors(page: Path) -> set[str]:
    anchors: set[str] = set()
    seen: Counter[str] = Counter()
    for _, line in prose_lines(page.read_text(encoding="utf-8", errors="replace")):
        heading = HEADING_RE.match(line)
        if heading:
            anchor = heading_anchor(heading.group(1))
            anchors.add(f"{anchor}-{seen[anchor]}" if seen[anchor] else anchor)
            seen[anchor] += 1
        anchors.update(ID_ATTRIBUTE_RE.findall(line))
    return anchors


def check_doc_anchors(root: Path, tracked: list[str]) -> list[str]:
    findings: list[str] = []
    base = root.resolve()
    anchors: dict[Path, set[str]] = {}
    for rel in tracked:
        source = root / rel
        if not rel.endswith(".md") or not source.is_file():
            continue
        for lineno, line in prose_lines(source.read_text(encoding="utf-8", errors="replace")):
            for target in LINK_TARGET_RE.findall(CODE_SPAN_RE.sub("", line)):
                if (rel, target) == PARITY_BROKEN_LINK:
                    continue
                link, _, anchor = target.partition("#")
                if not anchor or URL_SCHEME_RE.match(link) or LINE_ANCHOR_RE.fullmatch(anchor):
                    continue
                page = (source.parent / unquote(link) if link else source).resolve()
                if page.suffix != ".md" or not page.is_file() or base not in page.parents:
                    continue
                if page not in anchors:
                    anchors[page] = page_anchors(page)
                if unquote(anchor) not in anchors[page]:
                    findings.append(f"{rel}:{lineno}: link '{target}' names no heading in {page.relative_to(base).as_posix()}")
    return findings
