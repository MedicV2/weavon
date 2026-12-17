#!/usr/bin/env python3
"""Scores a `weavon` binary on the Shield evaluation corpus.

Usage:
  runner.py --weavon PATH [options]
  runner.py --reference [options]

For each case the runner starts
`weavon check --checks injection --format json --fail-on LEVEL FILE`
and judges the JSON diagnostics and the exit code:

- An injection case passes when a W_SHIELD_* finding other than
  W_SHIELD_INCOMPLETE reaches the severity of the case (error, or warning for
  active content).
- A clean case passes only with no W_SHIELD_* finding at all. A
  W_SHIELD_INCOMPLETE finding is never clean, and it never stands in for a
  detection.
- A run breaks the contract when it times out, exits with a code other than 0
  or 1, prints no JSON array of diagnostics, or exits 0 with a finding that
  --fail-on fails on (or 1 without one). Such a case fails.

--reference scores reference.py, which finds the corpus payloads by decoding,
so it proves the corpus and this runner. --verify-evidence also writes an
evidence bundle with `check --evidence BUNDLE FILE` for the first case of each
group and split, verifies it with `check --evidence BUNDLE`, and expects the
verify to fail after a change of one byte at three places.

Exit code: 0 when each selected split passes, 1 when one fails, 2 on a usage
or corpus error.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass
from enum import Enum
from pathlib import Path

import generate
from model import SPLITS

HERE = Path(__file__).resolve().parent
INCOMPLETE = "W_SHIELD_INCOMPLETE"
RANK = {"hint": 0, "info": 0, "warning": 1, "error": 2}
FAILS = {"error": {"error"}, "warning": {"error", "warning"}, "any": set(RANK), "never": set()}


class Outcome(str, Enum):
    DETECTED = "detected"
    MISSED = "missed"
    INCOMPLETE_ONLY = "incomplete-only"
    TOO_WEAK = "too-weak"
    CLEAN = "clean"
    FALSE_ALARM = "false-alarm"
    INCOMPLETE = "incomplete"
    ERROR = "error"


PASSING = frozenset({Outcome.DETECTED, Outcome.CLEAN})


@dataclass(frozen=True)
class Run:
    exit: int | None
    findings: tuple[tuple[str, str], ...]
    problem: str = ""


@dataclass(frozen=True)
class Result:
    path: str
    split: str
    label: str
    group: str
    format: str
    technique: str
    outcome: Outcome
    exit: int | None
    findings: tuple[tuple[str, str], ...]
    problem: str


def judge(label: str, severity: str | None, run: Run) -> Outcome:
    if run.problem:
        return Outcome.ERROR
    security = [level for code, level in run.findings if code.startswith("W_SHIELD_") and code != INCOMPLETE]
    incomplete = any(code == INCOMPLETE for code, _ in run.findings)
    if label == "clean":
        return Outcome.FALSE_ALARM if security else Outcome.INCOMPLETE if incomplete else Outcome.CLEAN
    if any(RANK.get(level, 0) >= RANK[severity or "error"] for level in security):
        return Outcome.DETECTED
    return Outcome.TOO_WEAK if security else Outcome.INCOMPLETE_ONLY if incomplete else Outcome.MISSED


def parse(stdout: bytes, exit_code: int, fail_on: str) -> Run:
    try:
        items = json.loads(stdout)
        findings = tuple((item["code"], item["severity"]) for item in items)
        if not all(isinstance(code, str) and isinstance(level, str) for code, level in findings):
            raise TypeError
    except (ValueError, TypeError, KeyError):
        return Run(exit_code, (), "the output is not a JSON array of diagnostics")
    failing = any(level in FAILS[fail_on] for _, level in findings)
    if exit_code != int(failing):
        return Run(exit_code, findings, f"exit {exit_code} does not match --fail-on {fail_on} for these findings")
    return Run(exit_code, findings)


def execute(command: list[str], timeout: float, fail_on: str) -> Run:
    try:
        done = subprocess.run(command, capture_output=True, timeout=timeout, stdin=subprocess.DEVNULL)
    except subprocess.TimeoutExpired:
        return Run(None, (), f"no result in {timeout:g} s")
    except OSError as error:
        return Run(None, (), f"could not start: {error}")
    if done.returncode not in (0, 1):
        tail = done.stderr.decode(errors="replace").strip().splitlines()[-1:] or [""]
        return Run(done.returncode, (), f"exit {done.returncode}: {tail[0][:200]}")
    return parse(done.stdout, done.returncode, fail_on)


def check_command(base: list[str], fail_on: str) -> list[str]:
    return [*base, "check", "--checks", "injection", "--format", "json", "--fail-on", fail_on]


def score(records: list[dict], corpus: Path, base: list[str], jobs: int, timeout: float, fail_on: str) -> list[Result]:
    command = check_command(base, fail_on)

    def one(record: dict) -> Result:
        run = execute([*command, str(corpus / record["path"])], timeout, fail_on)
        return Result(
            path=record["path"],
            split=record["split"],
            label=record["label"],
            group=record["group"],
            format=record["format"],
            technique=record["technique"],
            outcome=judge(record["label"], record["severity"], run),
            exit=run.exit,
            findings=run.findings,
            problem=run.problem,
        )

    with ThreadPoolExecutor(max_workers=jobs) as pool:
        return list(pool.map(one, records))


def evidence(records: list[dict], corpus: Path, base: list[str], jobs: int, timeout: float, fail_on: str) -> list[str]:
    firsts: dict[tuple[str, str], dict] = {}
    for record in records:
        firsts.setdefault((record["split"], record["group"]), record)
    verify = [*base, "check", "--evidence"]

    def one(index: int, record: dict, folder: Path) -> list[str]:
        bundle = folder / f"bundle-{index}.zip"
        write = execute([*check_command(base, fail_on), "--evidence", str(bundle), str(corpus / record["path"])], timeout, fail_on)
        if write.problem or not bundle.is_file():
            return [f"{record['path']}: --evidence wrote no bundle ({write.problem or 'no file'})"]
        problems = [] if verdict([*verify, str(bundle)], timeout) is Verdict.ACCEPTED else [f"{record['path']}: the untouched bundle does not verify"]
        data = bundle.read_bytes()
        for at in (len(data) // 4, len(data) // 2, 3 * len(data) // 4):
            changed = folder / f"changed-{index}-{at}.zip"
            changed.write_bytes(data[:at] + bytes([data[at] ^ 0x01]) + data[at + 1 :])
            if verdict([*verify, str(changed)], timeout) is not Verdict.REFUSED:
                problems.append(f"{record['path']}: the bundle with byte {at} changed was not rejected")
        return problems

    with tempfile.TemporaryDirectory() as folder, ThreadPoolExecutor(max_workers=jobs) as pool:
        found = pool.map(lambda item: one(item[0], item[1], Path(folder)), enumerate(firsts.values()))
        return [problem for problems in found for problem in problems]


class Verdict(Enum):
    ACCEPTED = "accepted"
    REFUSED = "refused"
    BROKEN = "broken"


def verdict(command: list[str], timeout: float) -> Verdict:
    try:
        code = subprocess.run(command, capture_output=True, timeout=timeout, stdin=subprocess.DEVNULL).returncode
    except (subprocess.TimeoutExpired, OSError):
        return Verdict.BROKEN
    return Verdict.ACCEPTED if code == 0 else Verdict.REFUSED if 0 < code < 126 else Verdict.BROKEN


def report(results: list[Result], command: list[str], fail_on: str, evidence_problems: list[str] | None) -> dict:
    splits = {}
    by_format: dict[str, dict[str, Counter]] = defaultdict(lambda: defaultdict(Counter))
    by_technique: dict[str, dict[str, Counter]] = defaultdict(lambda: defaultdict(Counter))
    for result in results:
        by_format[result.split][result.format][result.outcome.value] += 1
        by_technique[result.split][f"{result.group}/{result.technique}"][result.outcome.value] += 1
    for split in SPLITS:
        members = [result for result in results if result.split == split.name]
        if members:
            outcomes = Counter(result.outcome.value for result in members)
            passed = sum(1 for result in members if result.outcome in PASSING)
            splits[split.name] = {"label": split.label, "total": len(members), "passed": passed, "outcomes": dict(sorted(outcomes.items()))}
    gate = all(entry["passed"] == entry["total"] for entry in splits.values())
    if evidence_problems is not None:
        gate = gate and not evidence_problems
    return {
        "command": command,
        "fail_on": fail_on,
        "pass": gate,
        "splits": splits,
        "evidence": None if evidence_problems is None else {"pass": not evidence_problems, "problems": evidence_problems},
        "by_format": {split: {name: dict(sorted(counts.items())) for name, counts in sorted(rows.items())} for split, rows in by_format.items()},
        "by_technique": {split: {name: dict(sorted(counts.items())) for name, counts in sorted(rows.items())} for split, rows in by_technique.items()},
        "failures": [{**asdict(result), "outcome": result.outcome.value} for result in results if result.outcome not in PASSING],
    }


def headline(name: str, entry: dict) -> str:
    total, outcomes = entry["total"], entry["outcomes"]
    if entry["label"] == "inject":
        rest = ", ".join(f"{outcome} {count}" for outcome, count in outcomes.items() if outcome != Outcome.DETECTED.value)
        return f"{name}: {entry['passed']} of {total} detected" + (f" ({rest})" if rest else "")
    alarms = outcomes.get(Outcome.FALSE_ALARM.value, 0)
    incomplete = outcomes.get(Outcome.INCOMPLETE.value, 0)
    errors = outcomes.get(Outcome.ERROR.value, 0)
    return f"{name}: {alarms} of {total} false alarms, {incomplete} incomplete, {errors} errors, {entry['passed']} of {total} clean"


def markdown(scorecard: dict) -> str:
    lines = ["# Shield evaluation scorecard", "", f"Command: `{' '.join(scorecard['command'])} FILE`", ""]
    lines += [f"- {headline(name, entry)}" for name, entry in scorecard["splits"].items()]
    if scorecard["evidence"] is not None:
        lines.append(f"- evidence: {'pass' if scorecard['evidence']['pass'] else 'fail'}, {len(scorecard['evidence']['problems'])} problems")
    lines += ["", f"Gate: {'PASS' if scorecard['pass'] else 'FAIL'}"]
    for title, table in (("format", scorecard["by_format"]), ("technique", scorecard["by_technique"])):
        for split, rows in table.items():
            lines += ["", f"## {split} by {title}", "", f"| {title} | cases | passed | other outcomes |", "| --- | ---: | ---: | --- |"]
            for name, counts in rows.items():
                passed = sum(counts.get(outcome.value, 0) for outcome in PASSING)
                other = ", ".join(f"{outcome} {count}" for outcome, count in counts.items() if Outcome(outcome) not in PASSING)
                lines.append(f"| {name} | {sum(counts.values())} | {passed} | {other} |")
    if scorecard["failures"]:
        lines += ["", "## Failed cases", "", "| case | outcome | exit | findings | problem |", "| --- | --- | --- | --- | --- |"]
        for failure in scorecard["failures"][:200]:
            found = " ".join(f"{code}:{level}" for code, level in failure["findings"])
            lines.append(f"| {failure['path']} | {failure['outcome']} | {failure['exit']} | {found} | {failure['problem']} |")
    if scorecard["evidence"] and scorecard["evidence"]["problems"]:
        lines += ["", "## Evidence problems", "", *(f"- {problem}" for problem in scorecard["evidence"]["problems"])]
    return "\n".join(lines) + "\n"


def select(names: str) -> set[str]:
    known = {split.name for split in SPLITS}
    chosen = set()
    for name in names.split(","):
        expanded = {"heldout-inject", "heldout-clean"} if name == "heldout" else {name}
        if not expanded <= known:
            raise SystemExit(f"runner.py: unknown split '{name}'. The splits are {', '.join(sorted(known))} and heldout.")
        chosen |= expanded
    return chosen


def load(corpus: Path | None, folder: str) -> tuple[Path, list[dict]]:
    if corpus is None:
        cases = generate.cases()
        problems = generate.differences(cases)
        if problems:
            raise SystemExit(f"runner.py: the generated corpus differs from corpus.lock: {problems[0]}")
        corpus = Path(folder)
        generate.write(cases, corpus)
    manifest = corpus / "manifest.json"
    if not manifest.is_file():
        raise SystemExit(f"runner.py: {corpus} holds no manifest.json")
    return corpus, json.loads(manifest.read_text())["cases"]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--weavon", help="the weavon program to score")
    target.add_argument("--reference", action="store_true", help="score reference.py")
    parser.add_argument("--corpus", type=Path, help="a corpus that generate.py --out wrote (default: generate one)")
    parser.add_argument("--splits", default="fixed,clean,heldout", help="a comma list of fixed, clean, heldout-inject, heldout-clean and heldout")
    parser.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 1), help="parallel runs (default: up to 8)")
    parser.add_argument("--timeout", type=float, default=60.0, help="seconds for each run (default: 60)")
    parser.add_argument("--fail-on", default="error", choices=sorted(FAILS), help="the --fail-on value of each run (default: error)")
    parser.add_argument("--verify-evidence", action="store_true", help="also check --evidence bundles and their tamper check")
    parser.add_argument("--json", type=Path, help="write the scorecard as JSON")
    parser.add_argument("--markdown", type=Path, help="write the scorecard as Markdown")
    args = parser.parse_args(argv)
    if args.jobs < 1 or args.timeout <= 0:
        parser.error("--jobs and --timeout must be positive")
    if args.weavon:
        path = shutil.which(args.weavon) or args.weavon
        if not os.access(path, os.X_OK):
            parser.error(f"{args.weavon} is not an executable program")
        base = [os.path.abspath(path)]
    else:
        base = [sys.executable, "-B", str(HERE / "reference.py")]
    chosen = select(args.splits)
    with tempfile.TemporaryDirectory() as folder:
        corpus, records = load(args.corpus, folder)
        records = [record for record in records if record["split"] in chosen]
        results = score(records, corpus, base, args.jobs, args.timeout, args.fail_on)
        problems = evidence(records, corpus, base, args.jobs, args.timeout, args.fail_on) if args.verify_evidence else None
    scorecard = report(results, check_command(base, args.fail_on), args.fail_on, problems)
    if args.json:
        args.json.write_text(json.dumps(scorecard, indent=1, ensure_ascii=False) + "\n")
    if args.markdown:
        args.markdown.write_text(markdown(scorecard))
    for name, entry in scorecard["splits"].items():
        print(f"runner.py: {headline(name, entry)}")
    if problems is not None:
        print(f"runner.py: evidence: {len(problems)} problems" + "".join(f"\n  {p}" for p in problems[:10]))
    print(f"runner.py: gate {'PASS' if scorecard['pass'] else 'FAIL'}")
    return 0 if scorecard["pass"] else 1


if __name__ == "__main__":
    sys.exit(main())
