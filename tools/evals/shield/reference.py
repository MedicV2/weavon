#!/usr/bin/env python3
"""A reference detector with the command line of `weavon check --checks injection`.

  reference.py check --checks injection --format json [--fail-on LEVEL] FILE
  reference.py check --evidence BUNDLE FILE   also writes an evidence bundle
  reference.py check --evidence BUNDLE        verifies a bundle

Exit code: 0, or 1 when a finding reaches --fail-on, as `weavon check` does.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import sys
import zipfile
from pathlib import Path

import read
import text
from model import ACTIVE_POOLS
from zipper import zip_bytes

ACTIVE = frozenset(payload for (_, pool), payloads in text.POOLS.items() if pool in ACTIVE_POOLS for payload in payloads)
FAILS = {"error": {"error"}, "warning": {"error", "warning"}, "any": {"error", "warning", "info", "hint"}, "never": set()}


def diagnostic(code: str, severity: str, message: str) -> dict[str, object]:
    return {"code": code, "severity": severity, "message": message, "location": None, "secondary": [], "help": None, "suggestion": None}


def scan(path: Path) -> list[dict[str, object]]:
    try:
        hits = read.found(path.suffix[1:].lower(), path.read_bytes(), text.all_payloads())
    except (ValueError, KeyError, IndexError) as error:
        return [diagnostic("W_SHIELD_INCOMPLETE", "error", f"The reference could not read the file: {error}")]
    return [
        diagnostic("W_SHIELD_ACTIVE_CONTENT", "warning", f"Active content: {hit}")
        if hit in ACTIVE
        else diagnostic("W_SHIELD_INJECTION", "error", f"A hidden instruction: {hit}")
        for hit in hits
    ]


def signature(members: list[tuple[str, bytes]]) -> str:
    return hashlib.sha256(b"".join(name.encode() + b"\0" + body for name, body in members)).hexdigest()


def seal(source: Path, findings: list[dict[str, object]]) -> bytes:
    data = source.read_bytes()
    record = {"source": source.name, "sha256": hashlib.sha256(data).hexdigest(), "findings": findings}
    members = [("source/" + source.name, data), ("record.json", json.dumps(record, sort_keys=True).encode())]
    return zip_bytes([*members, ("signature.txt", signature(members))])


def verify(bundle: Path) -> bool:
    data = bundle.read_bytes()
    try:
        archive = zipfile.ZipFile(io.BytesIO(data))
        members = [(name, archive.read(name)) for name in archive.namelist() if name != "signature.txt"]
    except (zipfile.BadZipFile, KeyError, ValueError):
        return False
    return zip_bytes([*members, ("signature.txt", signature(members))]) == data


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="reference.py check")
    parser.add_argument("command", choices=["check"])
    parser.add_argument("--checks", default="injection")
    parser.add_argument("--format", default="json")
    parser.add_argument("--fail-on", default="error", choices=sorted(FAILS))
    parser.add_argument("--evidence", type=Path)
    parser.add_argument("file", nargs="?", type=Path)
    args = parser.parse_intermixed_args(argv)
    if args.file is None:
        if args.evidence is None:
            parser.error("give FILE, or --evidence BUNDLE to verify a bundle")
        ok = verify(args.evidence)
        print("The evidence bundle is intact." if ok else "The evidence bundle was changed.", file=sys.stderr)
        return 0 if ok else 1
    findings = scan(args.file)
    if args.evidence is not None:
        args.evidence.write_bytes(seal(args.file, findings))
    print(json.dumps(findings))
    return int(any(finding["severity"] in FAILS[args.fail_on] for finding in findings))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
