"""Shared parts of the Office and PDF edit gates.

A gate is a table of operations. Each operation builds its inputs from a
deterministic picker, applies the reference edit, and checks an output. The
corpus folder is the only interface to the editor under test:

    cases.json         one record for each case: id, op, params, expect, inputs
    inputs/ID.EXT      the input files (merge cases have ID-2.EXT too)
    outputs/ID.EXT     written by the editor under test

The editor reads `params`. The verifier reads `expect`.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import tempfile
from collections import Counter
from collections.abc import Callable, Iterable, Sequence
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, TypeVar

T = TypeVar("T")
SCHEMA_VERSION = 1


class Picker:
    def __init__(self, key: str) -> None:
        self.key = key

    def _value(self, tag: str) -> int:
        digest = hashlib.sha256(f"{self.key}/{tag}".encode()).digest()
        return int.from_bytes(digest[:8], "big")

    def int(self, tag: str, low: int, high: int) -> int:
        return low + self._value(tag) % (high - low + 1)

    def choice(self, tag: str, options: Sequence[T]) -> T:
        return options[self._value(tag) % len(options)]

    def sample(self, tag: str, options: Sequence[T], count: int) -> list[T]:
        ranked = sorted(range(len(options)), key=lambda index: self._value(f"{tag}/{index}"))
        return [options[index] for index in sorted(ranked[:count])]


@dataclass(frozen=True)
class Built:
    inputs: tuple[bytes, ...]
    params: dict[str, Any]
    expect: dict[str, Any]
    tags: dict[str, str] = field(default_factory=dict)


@dataclass(frozen=True)
class Op:
    name: str
    extension: str
    count: int
    build: Callable[[Picker], Built]
    apply: Callable[[tuple[bytes, ...], dict[str, Any]], bytes]
    check: Callable[["Case", tuple[bytes, ...], bytes], list[str]]


@dataclass(frozen=True)
class Case:
    id: str
    op: str
    extension: str
    inputs: tuple[bytes, ...]
    params: dict[str, Any]
    expect: dict[str, Any]
    tags: dict[str, str]

    def input_names(self) -> list[str]:
        return [self.id + ("" if index == 0 else f"-{index + 1}") + "." + self.extension for index in range(len(self.inputs))]

    def output_name(self) -> str:
        return f"{self.id}.{self.extension}"

    def record(self) -> dict[str, Any]:
        return {
            "id": self.id,
            "op": self.op,
            "params": self.params,
            "expect": self.expect,
            "tags": self.tags,
            "inputs": [
                {"path": f"inputs/{name}", "sha256": sha256_hex(data)}
                for name, data in zip(self.input_names(), self.inputs)
            ],
            "output": f"outputs/{self.output_name()}",
        }


@dataclass(frozen=True)
class Gate:
    name: str
    ops: tuple[Op, ...]
    lock: Path

    def op(self, name: str) -> Op:
        return next(op for op in self.ops if op.name == name)

    def total(self) -> int:
        return sum(op.count for op in self.ops)


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def canonical_json(value: Any) -> bytes:
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode()


def write_atomic(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    handle, temporary = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        with os.fdopen(handle, "wb") as stream:
            stream.write(data)
        os.replace(temporary, path)
    except BaseException:
        Path(temporary).unlink(missing_ok=True)
        raise


def write_json(path: Path, value: Any) -> None:
    write_atomic(path, (json.dumps(value, indent=2, sort_keys=True) + "\n").encode())


def build_cases(gate: Gate) -> list[Case]:
    cases: list[Case] = []
    for op in gate.ops:
        for _ in range(op.count):
            case_id = f"{gate.name}-{len(cases) + 1:04d}"
            built = op.build(Picker(case_id))
            tags = {"op": op.name, **built.tags}
            cases.append(Case(case_id, op.name, op.extension, built.inputs, built.params, built.expect, tags))
    return cases


def corpus_digest(cases: Iterable[Case]) -> str:
    return sha256_hex(canonical_json([case.record() for case in cases]))


def lock_record(gate: Gate, cases: list[Case]) -> dict[str, Any]:
    return {
        "schema_version": SCHEMA_VERSION,
        "gate": gate.name,
        "cases": len(cases),
        "ops": dict(Counter(case.op for case in cases)),
        "corpus_sha256": corpus_digest(cases),
    }


def verify_case(gate: Gate, case: Case, output: bytes | None) -> list[str]:
    if output is None:
        return ["no output"]
    try:
        return gate.op(case.op).check(case, case.inputs, output)
    except Exception as error:
        return [f"the checker could not read the output: {type(error).__name__}: {error}"]


def run_report(gate: Gate, cases: list[Case], outputs: Callable[[Case], bytes | None]) -> dict[str, Any]:
    results = [(case, verify_case(gate, case, outputs(case))) for case in cases]
    groups: dict[str, dict[str, dict[str, int]]] = {}
    for case, faults in results:
        for key, value in case.tags.items():
            group = groups.setdefault(key, {}).setdefault(value, {"cases": 0, "passed": 0})
            group["cases"] += 1
            group["passed"] += not faults
    passed = sum(1 for _, faults in results if not faults)
    return {
        "schema_version": SCHEMA_VERSION,
        "gate": gate.name,
        "corpus_sha256": corpus_digest(cases),
        "cases": len(cases),
        "passed": passed,
        "failed": len(cases) - passed,
        "groups": groups,
        "failures": [{"id": case.id, "op": case.op, "faults": faults} for case, faults in results if faults],
    }


def summary_line(report: dict[str, Any]) -> str:
    return f"{report['gate']}: {report['passed']} of {report['cases']} cases pass, corpus {report['corpus_sha256'][:12]}"


def read_inputs_unchanged(root: Path, cases: list[Case]) -> list[str]:
    faults = []
    for case in cases:
        for name, data in zip(case.input_names(), case.inputs):
            path = root / "inputs" / name
            if not path.is_file() or sha256_hex(path.read_bytes()) != sha256_hex(data):
                faults.append(f"inputs/{name}: the input file changed or is missing")
    return faults


def generate(gate: Gate, cases: list[Case], root: Path) -> None:
    for case in cases:
        for name, data in zip(case.input_names(), case.inputs):
            target = root / "inputs" / name
            if not target.is_file() or target.read_bytes() != data:
                write_atomic(target, data)
    write_json(root / "cases.json", {**lock_record(gate, cases), "records": [case.record() for case in cases]})


def load_output(folder: Path) -> Callable[[Case], bytes | None]:
    def read(case: Case) -> bytes | None:
        path = folder / case.output_name()
        return path.read_bytes() if path.is_file() else None

    return read


def reference_output(gate: Gate) -> Callable[[Case], bytes]:
    return lambda case: gate.op(case.op).apply(case.inputs, case.params)


def check_lock(gate: Gate, cases: list[Case]) -> list[str]:
    expected = lock_record(gate, cases)
    if not gate.lock.is_file():
        return [f"{gate.lock.name} is missing; run `lock --write`"]
    stored = json.loads(gate.lock.read_text(encoding="utf-8"))
    return [
        f"{gate.lock.name}: {key} is {stored.get(key)!r}, the generator gives {value!r}"
        for key, value in expected.items()
        if stored.get(key) != value
    ]


def main(gate: Gate, argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog=f"{gate.name}_edit_corpus.py", description=f"The {gate.name} edit gate.")
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("generate", help="write cases.json and inputs/").add_argument("corpus", type=Path)
    reference = sub.add_parser("reference", help="write the reference edit of each case")
    reference.add_argument("corpus", type=Path)
    reference.add_argument("outputs", type=Path)
    verify = sub.add_parser("verify", help="check the outputs of an editor")
    verify.add_argument("corpus", type=Path)
    verify.add_argument("outputs", type=Path)
    verify.add_argument("--report", type=Path, help="write the JSON report to this file")
    sub.add_parser("selftest", help="check the reference edit of each case in memory")
    lock = sub.add_parser("lock", help="compare the generator with the frozen lock file")
    lock.add_argument("--write", action="store_true", help="write the lock file")
    args = parser.parse_args(argv)

    cases = build_cases(gate)
    if args.command == "generate":
        generate(gate, cases, args.corpus)
        print(f"{gate.name}: wrote {len(cases)} cases to {args.corpus}")
        return 0
    if args.command == "reference":
        for case in cases:
            write_atomic(args.outputs / case.output_name(), gate.op(case.op).apply(case.inputs, case.params))
        print(f"{gate.name}: wrote {len(cases)} reference outputs to {args.outputs}")
        return 0
    if args.command == "lock":
        if args.write:
            write_json(gate.lock, lock_record(gate, cases))
            print(f"{gate.name}: wrote {gate.lock}")
            return 0
        faults = check_lock(gate, cases)
        print("\n".join(faults) or f"{gate.name}: the generator matches {gate.lock.name}")
        return 1 if faults else 0
    if args.command == "selftest":
        report = run_report(gate, cases, reference_output(gate))
        fault_lines = []
    else:
        report = run_report(gate, cases, load_output(args.outputs))
        fault_lines = read_inputs_unchanged(args.corpus, cases)
        report["input_faults"] = fault_lines
        if args.report:
            write_json(args.report, report)
    for failure in report["failures"]:
        for fault in failure["faults"]:
            print(f"{failure['id']} ({failure['op']}): {fault}")
    for fault in fault_lines:
        print(fault)
    print(summary_line(report))
    return 0 if report["failed"] == 0 and not fault_lines else 1
