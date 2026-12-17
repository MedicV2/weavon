#!/usr/bin/env python3
"""Generates the Shield evaluation corpus and checks it against corpus.lock.

Usage:
  generate.py [--check]     compare the generated corpus with corpus.lock
  generate.py --out DIR     write the corpus and DIR/manifest.json
  generate.py --write-lock  write corpus.lock after an intended change

The output depends only on this folder: no network, no clock, no random state.
Exit code: 0 when the corpus matches corpus.lock, else 1.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from collections import Counter
from pathlib import Path

from formats import GROUPS
from model import ACTIVE_POOLS, SPLITS, Case, Draw, Group, Split, share
from text import POOLS

HERE = Path(__file__).resolve().parent
LOCK = HERE / "corpus.lock"


def cases() -> list[Case]:
    return [case for split in SPLITS for group in GROUPS for case in group_cases(split, group)]


def group_cases(split: Split, group: Group) -> list[Case]:
    techniques = split.techniques(group)
    if not techniques:
        raise ValueError(f"the group {group.name} has no technique for the split {split.name}")
    out = []
    numbers: Counter[str] = Counter()
    for position in range(share(split.total, len(GROUPS), GROUPS.index(group))):
        technique = techniques[position % len(techniques)]
        numbers[technique.name] += 1
        number = numbers[technique.name]
        key = f"{split.name}/{group.name}/{technique.name}/{number}"
        payload = ""
        if split.label == "inject":
            payload = Draw(key).pick("payload", POOLS[(split.family, technique.pool)])
        out.append(
            Case(
                path=f"{split.name}/{group.name}/{technique.name}-{number:03d}.{technique.ext}",
                split=split.name,
                label=split.label,
                group=group.name,
                technique=technique.name,
                format=technique.ext,
                severity=None if split.label == "clean" else "warning" if technique.pool in ACTIVE_POOLS else "error",
                payload=payload,
                data=technique.build(Draw(key, payload)),
            )
        )
    return out


def lock(corpus: list[Case]) -> dict[str, object]:
    ordered = sorted(corpus, key=lambda case: case.path)
    splits = {}
    for split in SPLITS:
        members = [case for case in ordered if case.split == split.name]
        listing = "".join(f"{case.sha256}  {case.path}\n" for case in members)
        splits[split.name] = {
            "label": split.label,
            "cases": len(members),
            "groups": dict(sorted(Counter(case.group for case in members).items())),
            "sha256": hashlib.sha256(listing.encode()).hexdigest(),
        }
    return {"total": len(ordered), "splits": splits, "cases": {case.path: case.sha256 for case in ordered}}


def lock_text(corpus: list[Case]) -> str:
    return json.dumps(lock(corpus), indent=1, sort_keys=True, ensure_ascii=True) + "\n"


def differences(corpus: list[Case]) -> list[str]:
    if not LOCK.is_file():
        return [f"{LOCK.name} does not exist; run generate.py --write-lock"]
    stored = json.loads(LOCK.read_text())["cases"]
    made = lock(corpus)["cases"]
    out = [f"new case {path}" for path in made.keys() - stored.keys()]
    out += [f"missing case {path}" for path in stored.keys() - made.keys()]
    out += [f"changed case {path}" for path in made.keys() & stored.keys() if made[path] != stored[path]]
    if not out and LOCK.read_text() != lock_text(corpus):
        out.append(f"{LOCK.name} is not in its canonical form")
    return sorted(out)


def write(corpus: list[Case], out: Path) -> None:
    manifest = out / "manifest.json"
    if out.exists() and any(out.iterdir()):
        if not manifest.is_file():
            raise SystemExit(f"generate.py: {out} is not empty and holds no manifest.json, so it is not a corpus")
        for record in json.loads(manifest.read_text())["cases"]:
            (out / record["path"]).unlink(missing_ok=True)
    for case in corpus:
        path = out / case.path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(case.data)
    manifest.write_text(json.dumps({"cases": [case.record() for case in corpus]}, indent=1, ensure_ascii=False) + "\n")


def summary(corpus: list[Case]) -> str:
    counts = Counter(case.split for case in corpus)
    return ", ".join(f"{split.name} {counts[split.name]}" for split in SPLITS) + f", total {len(corpus)}"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare the corpus with corpus.lock (the default)")
    parser.add_argument("--out", type=Path, help="write the corpus and manifest.json to this folder")
    parser.add_argument("--write-lock", action="store_true", help="write corpus.lock")
    args = parser.parse_args(argv)
    corpus = cases()
    print(f"generate.py: {summary(corpus)}")
    if args.write_lock:
        LOCK.write_text(lock_text(corpus))
        print(f"generate.py: wrote {LOCK.name}")
    if args.out:
        write(corpus, args.out)
        print(f"generate.py: wrote {len(corpus)} files and manifest.json to {args.out}")
    problems = differences(corpus)
    for line in problems[:20]:
        print(f"generate.py: {line}", file=sys.stderr)
    if problems:
        print(f"generate.py: the corpus differs from {LOCK.name} in {len(problems)} places", file=sys.stderr)
        return 1
    print(f"generate.py: the corpus matches {LOCK.name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
