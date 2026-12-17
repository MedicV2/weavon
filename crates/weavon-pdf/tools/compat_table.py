#!/usr/bin/env python3
"""Writes or checks the compatibility table of the PDF password (NFKC).

Usage:
    python3 crates/weavon-pdf/tools/compat_table.py write UNICODE_DATA_TXT
    python3 crates/weavon-pdf/tools/compat_table.py check UNICODE_DATA_TXT

The input is UnicodeData.txt of the Unicode Character Database 18.0.0,
the same file as the NFC tables of weavon-core:
  https://www.unicode.org/Public/18.0.0/ucd/UnicodeData.txt
  (SHA-256 0736451de439ae7baf1425136617da495e09ee5afbe6e394374db7009ea08950)

The table holds each code point whose full compatibility decomposition
(NFKD) is not its full canonical decomposition (NFD), with its NFKD. The
reader replaces each such character with its NFKD and then applies NFC,
which gives NFKC.

The file is a list of LEB128 numbers in columns. The first number is the
count of records. Four columns follow in this order.

1. For each record, the code point minus the code point of the previous
   record.
2. For each record, the number of characters of its NFKD.
3. For each record, the first character of its NFKD minus the first
   character of the previous record, as a zigzag number.
4. The other characters of each NFKD.

zlib compresses the numbers. `check` compares the numbers in the file with
the numbers of the input.
"""

import hashlib
import pathlib
import sys
import zlib

OUT = pathlib.Path(__file__).resolve().parent.parent / "src" / "reader" / "decrypt" / "compat.bin"
SHA256 = "0736451de439ae7baf1425136617da495e09ee5afbe6e394374db7009ea08950"


def read_decompositions(path):
    data = pathlib.Path(path).read_bytes()
    if hashlib.sha256(data).hexdigest() != SHA256:
        sys.exit(f"{path} is not UnicodeData.txt 18.0.0")
    out = {}
    for line in data.decode("utf-8").splitlines():
        fields = line.split(";")
        if fields[5]:
            out[int(fields[0], 16)] = fields[5].split()
    return out


def full(decompositions, code, compatibility):
    """In UnicodeData.txt, a compatibility mapping starts with a <tag>. A
    canonical decomposition stops at such a mapping."""
    mapping = decompositions.get(code)
    if not mapping or (mapping[0].startswith("<") and not compatibility):
        return [code]
    parts = [int(part, 16) for part in mapping if not part.startswith("<")]
    return [out for part in parts for out in full(decompositions, part, compatibility)]


def varint(out, value):
    while value >= 0x80:
        out.append(value & 0x7F | 0x80)
        value >>= 7
    out.append(value)


def records(decompositions):
    gaps, lengths, deltas, others = [], [], [], []
    code = first = 0
    for next_code in sorted(decompositions):
        nfkd = full(decompositions, next_code, True)
        if nfkd == full(decompositions, next_code, False):
            continue
        delta = nfkd[0] - first
        gaps.append(next_code - code)
        lengths.append(len(nfkd))
        deltas.append(delta * 2 if delta >= 0 else -delta * 2 - 1)
        others.extend(nfkd[1:])
        code, first = next_code, nfkd[0]
    out = bytearray()
    for number in [len(gaps), *gaps, *lengths, *deltas, *others]:
        varint(out, number)
    return bytes(out)


def main():
    if len(sys.argv) != 3 or sys.argv[1] not in ("write", "check"):
        print(__doc__, file=sys.stderr)
        return 2
    table = records(read_decompositions(sys.argv[2]))
    if sys.argv[1] == "write":
        OUT.write_bytes(zlib.compress(table, 9))
        print(f"wrote {OUT.name} ({OUT.stat().st_size} bytes)")
        return 0
    same = zlib.decompress(OUT.read_bytes()) == table
    print(f"{'ok' if same else 'FAIL'} {OUT.name}")
    return 0 if same else 1


if __name__ == "__main__":
    sys.exit(main())
