#!/usr/bin/env python3
"""Make and check the weavon.org/proof receipts in spec/proof/.

usage: collect_proof.py --write REPORT... [--commit SHA --measured-utc TIME]
       collect_proof.py --check [REPORT...] [--commit SHA --measured-utc TIME]

A REPORT is the JSON file of a compat selftest, an Office or PDF edit gate
run, an agent score, or a shield scorecard. spec/proof/README.md describes
each receipt and each rule. Exit code: 0 when each receipt passes, 1 when one
fails, 2 when an input cannot be read.
"""

from __future__ import annotations

import argparse
import json
import sys
from collections.abc import Callable
from dataclasses import dataclass
from functools import partial
from pathlib import Path

from site_proof import schema_problems

ROOT = Path(__file__).resolve().parents[2]
SCHEMA = ROOT / "site/data/proof.schema.json"
RECEIPTS = ROOT / "spec/proof"
EVALS = ROOT / "tools/evals"
sys.path.insert(0, str(ROOT / "tools/compat"))
from server import SERVICES  # noqa: E402


@dataclass(frozen=True)
class EditGate:
    key: str
    script: str
    lock: Path


EDIT_GATES = {
    "office": EditGate("eval-office-edits", "office_edit_corpus.py", EVALS / "office_corpus.lock"),
    "pdf": EditGate("eval-pdf-edits", "pdf_edit_corpus.py", EVALS / "pdf_corpus.lock"),
}
TASKS = EVALS / "tasks_v032.json"
TASKS_LOCK = EVALS / "tasks_v032.lock"
SHIELD_LOCK = EVALS / "shield/corpus.lock"


class Refused(Exception):
    pass


def load(path: Path) -> object:
    return json.loads(path.read_text(encoding="utf-8"))


def receipt(gate: str, command: str, commit: object, measured_utc: object, tool: str, passed: int, total: int) -> dict:
    return {
        "schema": 1,
        "gate": gate,
        "command": command,
        "commit": commit,
        "measured_utc": measured_utc,
        "tool": tool,
        "passed": passed,
        "total": total,
    }


def compat_receipts(report: dict) -> dict[str, dict]:
    if report["backend"] == "mock":
        raise Refused("the report comes from the mock backend, not from a weavon program")
    return {
        f"compat-{name}": receipt(
            f"compat-{name}", report["command"], report["commit"], report["measured_utc"],
            f"tools/compat contract suite with {report['backend']}", suite["passed"], suite["total"],
        )
        for name, suite in sorted(report["suites"].items())
    }


def edit_receipts(report: dict, run: dict) -> dict[str, dict]:
    gate = EDIT_GATES[report["gate"]]
    if report["input_faults"]:
        faults = len(report["input_faults"])
        raise Refused(f"the run changed {faults} input file{'s' if faults > 1 else ''}")
    return {
        gate.key: receipt(
            gate.key, f"python3 tools/evals/{gate.script} verify CORPUS OUTPUTS --report REPORT", run["commit"],
            run["measured_utc"], f"tools/evals/{gate.script} with corpus {report['corpus_sha256']}",
            report["passed"], report["cases"],
        )
    }


def agent_receipts(report: dict, run: dict) -> dict[str, dict]:
    if report["m11b"] == "inconclusive":
        raise Refused("the score is inconclusive, because it has fewer models than the task file asks for or a missing run")
    limits = load(TASKS)["gates"]
    within = [
        model for model in report["models"]
        if model["median_calls"] <= limits["median_calls_max"] and model["token_reduction"] >= limits["token_reduction_min"]
    ]
    return {
        "eval-agents": receipt(
            "eval-agents", "python3 tools/evals/agent_eval.py score LOG... --json REPORT", run["commit"],
            run["measured_utc"], f"tools/evals/agent_eval.py with tasks {report['manifest_sha256']}",
            sum(model["done"] for model in within), sum(model["tasks"] for model in report["models"]),
        )
    }


def shield_receipts(report: dict, run: dict) -> dict[str, dict]:
    if any(Path(part).name == "reference.py" for part in report["command"]):
        raise Refused("the scorecard comes from reference.py, not from a weavon program")
    passed = sum(split["passed"] for split in report["splits"].values())
    total = sum(split["total"] for split in report["splits"].values())
    if passed == total and not report["pass"]:
        raise Refused("the runner failed the gate although each case passes, because the evidence check failed")
    return {
        "eval-shield": receipt(
            "eval-shield", f"python3 -B tools/evals/shield/runner.py --weavon WEAVON --fail-on {report['fail_on']} --json REPORT",
            run["commit"], run["measured_utc"], "tools/evals/shield/runner.py", passed, total,
        )
    }


def receipts_of(report: object, run: dict) -> dict[str, dict]:
    if not isinstance(report, dict):
        raise ValueError("the report is not a JSON object")
    if "suites" in report:
        return compat_receipts(report)
    if report.get("gate") in EDIT_GATES:
        reader = edit_receipts
    elif "benchmark" in report:
        reader = agent_receipts
    elif "splits" in report:
        reader = shield_receipts
    else:
        raise ValueError("the file is not a compat selftest report, an edit gate report, an agent score or a shield scorecard")
    if None in run.values():
        raise Refused("pass --commit and --measured-utc, because an eval report does not record them")
    return reader(report, run)


def suite_drift(name: str, value: dict) -> list[str]:
    checks = len(SERVICES[name].contract)
    return [] if value["total"] == checks else [f"stale: the suite has {checks} checks now, the receipt counts {value['total']}"]


def corpus_drift(gate: EditGate, value: dict) -> list[str]:
    lock = load(gate.lock)
    found = []
    if lock["corpus_sha256"] not in value["tool"]:
        found.append(f"stale: the receipt names no corpus {lock['corpus_sha256'][:12]} of {gate.lock.name}")
    if value["total"] != lock["cases"]:
        found.append(f"stale: {gate.lock.name} has {lock['cases']} cases, the receipt counts {value['total']}")
    return found


def tasks_drift(value: dict) -> list[str]:
    digest = TASKS_LOCK.read_text(encoding="utf-8").split()[0]
    return [] if digest in value["tool"] else [f"stale: the receipt names no task file {digest[:12]} of {TASKS_LOCK.name}"]


def shield_drift(value: dict) -> list[str]:
    cases = load(SHIELD_LOCK)["total"]
    return [] if value["total"] == cases else [f"stale: {SHIELD_LOCK.name} has {cases} cases, the receipt counts {value['total']}"]


DRIFT: dict[str, Callable[[dict], list[str]]] = {
    **{f"compat-{name}": partial(suite_drift, name) for name in SERVICES},
    **{gate.key: partial(corpus_drift, gate) for gate in EDIT_GATES.values()},
    "eval-agents": tasks_drift,
    "eval-shield": shield_drift,
}


def problems(gate: str, value: object, schema: dict) -> list[str]:
    found = schema_problems(value, schema)
    if found:
        return found
    if value["gate"] != gate:
        return [f"$.gate is {value['gate']!r}, the file name names {gate!r}"]
    if value["passed"] > value["total"]:
        found.append("$.passed is larger than $.total")
    return found + DRIFT.get(gate, lambda _: [])(value)


def check_folder(folder: Path, schema: dict, made: dict[str, dict]) -> list[tuple[str, list[str]]]:
    results = []
    for path in sorted(folder.glob("*.json")):
        try:
            value = load(path)
        except ValueError as error:
            results.append((path.name, [f"not JSON: {error}"]))
            continue
        found = problems(path.stem, value, schema)
        expected = made.get(path.stem)
        if expected and not found and value != expected:
            keys = sorted(key for key in expected.keys() | value.keys() if value.get(key) != expected.get(key))
            found.append(f"stale: {', '.join(keys)} differs from the report")
        results.append((path.name, found))
    missing = [gate for gate in made if not (folder / f"{gate}.json").is_file()]
    return results + [(f"{gate}.json", ["missing: a report gives this receipt"]) for gate in missing]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="check each receipt of the reports and write it to spec/proof")
    mode.add_argument("--check", action="store_true", help="check each receipt in spec/proof, and compare it with the reports")
    parser.add_argument("reports", type=Path, nargs="*")
    parser.add_argument("--commit", help="the commit that an eval run measured")
    parser.add_argument("--measured-utc", help="the time of an eval run, for example 2026-12-17T10:00:00Z")
    parser.add_argument("--dir", type=Path, default=RECEIPTS, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    if args.write and not args.reports:
        parser.error("--write needs at least one REPORT")
    run = {"commit": args.commit, "measured_utc": args.measured_utc}
    schema = load(SCHEMA)
    results: list[tuple[str, list[str]]] = []
    made: dict[str, dict] = {}
    try:
        for path in args.reports:
            try:
                made.update(receipts_of(load(path), run))
            except Refused as refusal:
                results.append((str(path), [str(refusal)]))
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"collect_proof: cannot read the report {path}: {type(error).__name__}: {error}", file=sys.stderr)
        return 2
    if args.write:
        results += [(f"{gate}.json", problems(gate, value, schema)) for gate, value in made.items()]
    else:
        results += check_folder(args.dir, schema, made)
    for label, found in results:
        print(f"fail {label}: {'; '.join(found)}" if found else f"ok {label}")
    failed = sum(1 for _, found in results if found)
    summary = f"collect_proof: {len(results) - failed} of {len(results)} receipts pass"
    if args.write and failed:
        summary += ", wrote no file"
    elif args.write:
        args.dir.mkdir(parents=True, exist_ok=True)
        for gate, value in made.items():
            (args.dir / f"{gate}.json").write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")
        summary += f", wrote {len(made)} file{'s' if len(made) > 1 else ''} to {args.dir}"
    print(summary)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
