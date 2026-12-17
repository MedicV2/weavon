#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import re
import shutil
import subprocess
import sys
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import NamedTuple

import corpus
import pdf_edit_corpus
import pdf_syntax as ps
from pdf_syntax import Ref, Stream

GATE = pdf_edit_corpus.GATE
TIMEOUT = 60


def numbers(values: list[int]) -> str:
    return ",".join(str(value) for value in values)


Command = Callable[[dict, list[str]], list[str]]

COMMANDS: dict[str, Command] = {
    "rotate": lambda p, i: ["rotate", i[0], str(p["angle"]), "--pages", numbers(p["pages"])],
    "crop": lambda p, i: ["crop", i[0], *map(str, p["box"]), "--pages", numbers(p["pages"])],
    "extract": lambda p, i: ["extract", i[0], numbers(p["pages"])],
    "merge": lambda p, i: ["merge", *(i[k - 1] for k in p["order"])],
    "reorder": lambda p, i: ["reorder", i[0], numbers(p["order"])],
    "fill": lambda p, i: ["fill", i[0], *(arg for name, value in p["values"].items() for arg in ("--set", f"{name}={value}"))],
    "flatten": lambda p, i: ["fill", i[0], "--flatten"],
    "stamp": lambda p, i: ["stamp", i[0], "--text", p["text"], "--pages", numbers(p["pages"])],
    "optimize": lambda p, i: ["optimize", i[0]],
    "redact": lambda p, i: ["redact", i[0], *(arg for term in p["terms"] for arg in ("--term", term))],
}


def arguments(record: dict, folder: Path) -> list[str]:
    inputs = [str(folder / item["path"]) for item in record["inputs"]]
    return ["pdf", *COMMANDS[record["op"]](record["params"], inputs), "-o", str(folder / record["output"])]


class Entry(NamedTuple):
    kind: int
    field2: int
    field3: int


FREE = Entry(0, 0, 0)


def xref_section(data: bytes, start: int) -> tuple[dict[int, Entry], dict]:
    entries: dict[int, Entry] = {}
    if data.startswith(b"xref", start):
        lexer = ps.Lexer(data, start + 4)
        while True:
            lexer.skip()
            if data.startswith(b"trailer", lexer.position):
                trailer = ps.Lexer(data, lexer.position + 7).value()
                return entries, trailer if isinstance(trailer, dict) else {}
            first, count = lexer.value(), lexer.value()
            if not isinstance(first, int) or not isinstance(count, int):
                raise ps.PdfError(f"the xref section at byte {start} has no subsection header")
            for number in range(first, first + count):
                lexer.skip()
                row = data[lexer.position : lexer.position + 18]
                match = re.fullmatch(rb"(\d{10}) (\d{5}) ([nf])", row)
                if match is None:
                    raise ps.PdfError(f"the xref entry of object {number} is malformed")
                kind = 1 if match[3] == b"n" else 0
                entries.setdefault(number, Entry(kind, int(match[1]), int(match[2])))
                lexer.position += 18
    head = ps.OBJECT_HEAD.match(data, start)
    value = ps.parse_object(data, head.end())[0] if head else None
    if not isinstance(value, Stream) or value.dict.get("Type") != "XRef":
        raise ps.PdfError(f"startxref {start} names no xref section")
    widths = value.dict["W"]
    index = value.dict.get("Index", [0, value.dict["Size"]])
    rows = ps.decode(value)
    size = sum(widths)
    position = 0
    for first, count in zip(index[::2], index[1::2]):
        for number in range(first, first + count):
            row = rows[position : position + size]
            position += size
            fields, at = [], 0
            for width in widths:
                fields.append(int.from_bytes(row[at : at + width], "big") if width else (1 if not fields else 0))
                at += width
            entries.setdefault(number, Entry(*fields))
    return entries, value.dict


def xref_faults(data: bytes) -> list[str]:
    found = re.findall(rb"startxref\s+(\d+)\s+%%EOF\s*$", data[-64:])
    if not found:
        return ["the file does not end with startxref, an offset and %%EOF"]
    start, seen = int(found[-1]), set()
    entries: dict[int, Entry] = {}
    newest: dict | None = None
    while start is not None:
        if start in seen or start >= len(data):
            return [f"the xref chain reaches offset {start} again or past the end"]
        seen.add(start)
        try:
            section, trailer = xref_section(data, start)
        except (ps.PdfError, KeyError, ValueError, TypeError) as error:
            return [f"the xref section at byte {start} does not read: {error}"]
        newest = newest or trailer
        for number, entry in section.items():
            entries.setdefault(number, entry)
        previous = trailer.get("Prev")
        start = previous if isinstance(previous, int) else None
    faults = []
    size = newest.get("Size") if newest else None
    if not isinstance(size, int) or any(number >= size for number in entries):
        faults.append(f"the trailer /Size {size} does not cover each xref entry")
    for number, (kind, offset, generation) in sorted(entries.items()):
        if kind == 1 and not re.match(rb"%d\s+%d\s+obj\b" % (number, generation), data[offset : offset + 32]):
            faults.append(f"the xref entry of object {number} points at byte {offset}, which does not start that object")
        if kind == 2 and entries.get(offset, FREE).kind != 1:
            faults.append(f"object {number} is in object stream {offset}, which has no in-use entry")
    document = ps.parse_pdf(data)
    stack = [value for key, value in (newest or {}).items() if key in ("Root", "Info")]
    visited: set[int] = set()
    while stack:
        value = stack.pop()
        if isinstance(value, Ref):
            if value.num in visited:
                continue
            visited.add(value.num)
            if entries.get(value.num, FREE).kind == 0:
                faults.append(f"object {value.num} is referenced but has no in-use xref entry")
                continue
            stack.append(document.objects.get(value.num))
        elif isinstance(value, list):
            stack += value
        elif isinstance(value, dict):
            stack += value.values()
        elif isinstance(value, Stream):
            stack += value.dict.values()
    return faults


def poppler_faults(path: Path, record: dict) -> list[str]:
    result = subprocess.run(["pdftotext", str(path), "-"], capture_output=True, timeout=TIMEOUT, check=False)
    faults = []
    if result.returncode != 0 or result.stderr.strip():
        faults.append(f"pdftotext exits with {result.returncode}: {result.stderr.decode(errors='replace').strip()}")
    text = " ".join(result.stdout.decode("utf-8", "replace").split()).lower()
    for term in record["expect"].get("redacted", []):
        if term.lower() in text:
            faults.append(f"pdftotext shows the redacted term {term!r}")
    return faults


def run_case(weavon: str, folder: Path, record: dict) -> list[str]:
    result = subprocess.run([weavon, *arguments(record, folder)], capture_output=True, timeout=TIMEOUT, check=False)
    if result.returncode != 0:
        return [f"weavon exits with {result.returncode}: {' '.join(result.stderr.decode(errors='replace').split())}"]
    output = folder / record["output"]
    return xref_faults(output.read_bytes()) + poppler_faults(output, record)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="pdf_weavon.py", description="Run weavon pdf on the PDF edit gate.")
    parser.add_argument("weavon", help="the weavon program, built with the pdf-edit feature")
    parser.add_argument("folder", type=Path, help="an empty or earlier corpus folder")
    parser.add_argument("--jobs", type=int, default=8)
    parser.add_argument("--report", type=Path, help="write the JSON report of the gate to this file")
    args = parser.parse_args(argv)
    if shutil.which("pdftotext") is None:
        print("pdf_weavon.py: pdftotext (Poppler) is not on the PATH", file=sys.stderr)
        return 2
    cases = corpus.build_cases(GATE)
    corpus.generate(GATE, cases, args.folder)
    shutil.rmtree(args.folder / "outputs", ignore_errors=True)
    (args.folder / "outputs").mkdir()
    records = [case.record() for case in cases]
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        extra = list(pool.map(lambda record: run_case(args.weavon, args.folder, record), records))
    failed = 0
    for record, faults in zip(records, extra):
        failed += bool(faults)
        for fault in faults:
            print(f"{record['id']} ({record['op']}): {fault}")
    print(f"weavon, Poppler and xref: {len(records) - failed} of {len(records)} outputs pass")
    gate = [str(args.folder), str(args.folder / "outputs")] + (["--report", str(args.report)] if args.report else [])
    code = corpus.main(GATE, ["verify", *gate])
    return 1 if failed or code else 0


if __name__ == "__main__":
    sys.exit(main())
