#!/usr/bin/env python3
"""Record the expected adapter records of the parity files."""

from __future__ import annotations

import argparse
import json
import sys
from dataclasses import asdict
from pathlib import Path

PACKAGE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PACKAGE))

import weavon  # noqa: E402
from weavon.adapters._records import MODES, records  # noqa: E402

PARITY = PACKAGE.parent.parent / "crates" / "weavon-c" / "tests" / "parity"
FIXTURES = ("notes.md", "page.html", "table.csv", "report.docx")
CHUNK_OPTIONS = {"max_tokens": 40, "overlap_tokens": 8}


def record() -> str:
    expected = {
        fixture: {
            mode: [
                asdict(found)
                for found in records((PARITY / fixture).read_bytes(), source_name=fixture, mode=mode, **CHUNK_OPTIONS)
            ]
            for mode in MODES
        }
        for fixture in FIXTURES
    }
    text = json.dumps(expected, indent=2, ensure_ascii=False) + "\n"
    return text.replace(f'"weavon-{weavon.version()}/', '"weavon-VERSION/')


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="compare and change no file")
    args = parser.parse_args()
    path = PARITY / "expected" / "records.json"
    text = record()
    if not args.check:
        path.write_text(text, encoding="utf-8")
        return 0
    if path.is_file() and path.read_text(encoding="utf-8") == text:
        return 0
    print(f"record_adapter_records: {path.name} differs from the adapters", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
