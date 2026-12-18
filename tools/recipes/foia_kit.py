#!/usr/bin/env python3

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import re
import subprocess
import tempfile
from html import escape
from pathlib import Path

RECEIPT = re.compile(rb"\n%Weavon-source-sha256 ([0-9a-f]{64}) ([0-9a-f]{64})\n(?=startxref\n[0-9]+\n%%EOF\n?\Z)")


def seal(pdf: bytes, source_hash: str) -> bytes:
    before, marker, after = pdf.rpartition(b"\nstartxref\n")
    if not marker or not pdf.startswith(b"%PDF-"):
        raise ValueError("The output has no PDF trailer.")
    digest = hashlib.sha256(source_hash.encode() + pdf).hexdigest()
    record = f"\n%Weavon-source-sha256 {source_hash} {digest}".encode()
    return before + record + marker + after


def verify(pdf: bytes, source_hash: str | None = None) -> str:
    record = RECEIPT.search(pdf)
    if not record:
        raise ValueError("The PDF has no valid disclosure record.")
    embedded = record[1].decode()
    original = pdf[:record.start()] + pdf[record.end() - 1:]
    if hashlib.sha256(record[1] + original).hexdigest() != record[2].decode():
        raise ValueError("The PDF checksum does not match.")
    if source_hash is not None and source_hash != embedded:
        raise ValueError("The source checksum does not match.")
    return embedded


def disclose(folder: Path, recipient: str, source_hash: str, body: str, terms: Path) -> None:
    binary = os.environ.get("WEAVON_BIN", "weavon")
    key = (source_hash + recipient).encode()
    canary = base64.b32encode(hashlib.sha256(key).digest()).decode()[:16]
    label = f"Recipient {recipient}"
    mark = f"Canary {canary}"
    pdf = folder / f"{recipient}.pdf"
    with tempfile.TemporaryDirectory(dir=folder) as work:
        document = Path(work) / "transcript.html"
        document.write_text(f"<p>{label}</p><p>{mark}</p>{body}", encoding="utf-8")
        result = subprocess.check_output([
            binary, "redact", document, "--profile", "all", "--terms-file", terms,
            "--ignore-case", "--verify", "--report", "json", "-t", "pdf", "-o", pdf,
        ])
    proof = json.loads(result)["verification"]
    if proof["passed"] is not True or proof["leaks"] != [] or proof["format"] != "pdf":
        raise ValueError("The redaction check failed.")
    pdf.write_bytes(seal(pdf.read_bytes(), source_hash))
    verify(pdf.read_bytes(), source_hash)
    text = subprocess.check_output([binary, pdf, "--sandbox", "-t", "plain", "--wrap=none"]).decode()
    if label not in text or mark not in text:
        raise ValueError("The recipient or canary did not survive redaction. Choose another recipient code.")
    visible = " ".join(text.casefold().split())
    for term in terms.read_text(encoding="utf-8").splitlines():
        if " ".join(term.casefold().split()) in visible:
            raise ValueError("A private term remains in the output.")


def create(source: Path, terms: Path, recipients: list[str], output: Path) -> None:
    if output.exists():
        raise ValueError("Choose a new output folder.")
    if len({name.lower() for name in recipients}) != len(recipients):
        raise ValueError("Give each recipient a different code.")
    for name in recipients:
        if not re.fullmatch(r"[A-Za-z][A-Za-z0-9_-]{0,31}", name):
            raise ValueError("Use a short recipient code that starts with a letter.")
    data = source.read_bytes()
    source_hash = hashlib.sha256(data).hexdigest()
    lines = data.decode("utf-8-sig").splitlines()
    if not any(line.strip() for line in lines):
        raise ValueError("The transcript is empty.")
    body = "".join(f"<p>{escape(line)}</p>" for line in lines if line.strip())
    private = [line.strip() for line in terms.read_text(encoding="utf-8-sig").splitlines() if line.strip()]
    if not private:
        raise ValueError("Supply a file with at least one private term.")
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        folder = Path(tmp) / "release"
        folder.mkdir()
        rules = Path(tmp) / "terms.txt"
        rules.write_text("\n".join(private), encoding="utf-8")
        for name in recipients:
            disclose(folder, name, source_hash, body, rules)
        folder.rename(output)
    print(f"Verified {len(recipients)} disclosures with no detected leaks.")
    print(f"Source SHA-256 {source_hash}")


def main() -> None:
    parser = argparse.ArgumentParser(description="Redact a transcript or verify a disclosure PDF.")
    commands = parser.add_subparsers(required=True, dest="action")
    make = commands.add_parser("create")
    make.add_argument("source", type=Path)
    make.add_argument("--terms", type=Path, required=True)
    make.add_argument("--recipient", action="append", required=True)
    make.add_argument("-o", "--output", type=Path, required=True)
    check = commands.add_parser("verify")
    check.add_argument("pdf", type=Path)
    check.add_argument("--source", type=Path)
    try:
        args = parser.parse_args()
        if args.action == "create":
            create(args.source, args.terms, args.recipient, args.output)
        else:
            expected = hashlib.sha256(args.source.read_bytes()).hexdigest() if args.source else None
            print(f"Verified PDF. Source SHA-256 {verify(args.pdf.read_bytes(), expected)}")
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
