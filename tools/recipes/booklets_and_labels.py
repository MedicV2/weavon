#!/usr/bin/env python3

from __future__ import annotations

import argparse
import os
import re
import subprocess
import tempfile
import textwrap
from html import escape
from pathlib import Path
from typing import NamedTuple


class Layout(NamedTuple):
    paper: str
    rows: int
    lines: int
    columns: int


LAYOUTS = {
    "booklet": Layout("A4 landscape", 1, 32, 56),
    "handouts": Layout("A4", 2, 24, 36),
    "labels": Layout("A4", 6, 8, 36),
}


def sides(items: list[str], mode: str) -> list[list[str]]:
    count = 2 * LAYOUTS[mode].rows
    group = 4 if mode == "booklet" else count
    padded = items + [""] * (-len(items) % group)
    if mode != "booklet":
        return [padded[i:i + count] for i in range(0, len(padded), count)]
    result = []
    for left in range(0, len(padded) // 2, 2):
        right = len(padded) - 1 - left
        result.append([padded[right], padded[left]])
        result.append([padded[left + 1], padded[right - 1]])
    return result


def cell(item: str, layout: Layout) -> str:
    lines = [escape(part) for line in item.splitlines() for part in textwrap.wrap(line, layout.columns)]
    if len(lines) > layout.lines:
        raise ValueError(f"An item needs {len(lines)} lines. Shorten it to {layout.lines} lines.")
    lines.extend(["&nbsp;"] * (layout.lines - len(lines)))
    return "<td>" + "<br>".join(lines) + "</td>"


def render(pages: list[list[str]], layout: Layout, output: Path) -> None:
    html = []
    for index, page in enumerate(pages):
        html.append('<div class="sheet">' if index else "<div>")
        html.append('<table><colgroup><col style="width:50%"><col style="width:50%"></colgroup>')
        for i in range(0, len(page), 2):
            html.append("<tr>" + cell(page[i], layout) + cell(page[i + 1], layout) + "</tr>")
        html.append("</table></div>")
    css = (f"@page {{ size: {layout.paper}; margin: 12mm; @bottom-center {{ content: none; }} }}"
           " body { font-family: monospace; font-size: 12pt; } div.sheet { break-before: page; }")
    binary = os.environ.get("WEAVON_BIN", "weavon")
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        pdf = Path(tmp) / "sheets.pdf"
        subprocess.run([binary, "-f", "html", "--sandbox", "-V", f"pdf-css={css}", "-o", pdf],
                       input="".join(html).encode(), check=True)
        info = subprocess.check_output([binary, "pdf", "info", pdf], text=True)
        if f"Pages: {len(pages)}" not in info.splitlines():
            raise ValueError("The content changed the sheet count. Shorten the items and try again.")
        pdf.replace(output)


def main() -> None:
    parser = argparse.ArgumentParser(description="Arrange text items on A4 sheets.")
    parser.add_argument("mode", choices=LAYOUTS)
    parser.add_argument("input", type=Path)
    parser.add_argument("-o", "--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.output.suffix.lower() != ".pdf" or args.output.resolve() == args.input.resolve():
            raise ValueError("Select a different PDF path for the output.")
        text = args.input.read_text(encoding="utf-8-sig").strip()
        if not text:
            raise ValueError("Supply at least one item.")
        items = re.split(r"\n(?:[ \t]*\n)+", text)
        pages = sides(items, args.mode)
        render(pages, LAYOUTS[args.mode], args.output)
        print(f"{len(items)} items on {len(pages)} PDF pages")
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
