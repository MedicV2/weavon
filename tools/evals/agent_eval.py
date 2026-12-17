#!/usr/bin/env python3
"""The agent benchmark (claims M11b and M27) and the clause 4.2 job.

The task file tasks_v032.json is frozen: tasks_v032.lock holds its SHA-256,
and each run log must name that SHA-256. A run log is JSON Lines. Its first
line is {"kind": "run", "manifest_sha256": ...}. Each later line has a
`kind`, a `model`, a `tool_set` and a `task`:

    call    one tool call; `program` is the program or MCP server, `tool` its tool
    usage   `input_tokens` and `output_tokens` of one model turn
    result  `success`, true or false, from the success rule of the task

M11b passes for a model when it does each task with the weavon tool set,
with a median of at most `median_calls_max` calls and a token reduction of
at least `token_reduction_min` against the baseline tool set. M27 counts
the tasks whose first call of the first-pick tool set goes to weavon.
Fewer than 3 models, or a missing run, makes a verdict inconclusive, never
a pass.

usage: agent_eval.py manifest [--write-lock]
       agent_eval.py score LOG... [--json FILE] [--markdown FILE]
       agent_eval.py contracts OUT
       agent_eval.py workflow CORPUS AFTER LOG
"""

from __future__ import annotations

import argparse
import json
import statistics
import sys
from dataclasses import asdict, dataclass, field
from pathlib import Path

import office_text as text
import ooxml as o
from corpus import sha256_hex, write_atomic, write_json
from pdf_edit_corpus import PRODUCERS, Draft, write_draft

HERE = Path(__file__).resolve().parent
MANIFEST = HERE / "tasks_v032.json"
LOCK = HERE / "tasks_v032.lock"
WORKFLOW = "clause-4.2"
TOOL_SETS = ("weavon", "baseline", "first-pick")
EVENT_FIELDS = {
    "call": {"program": str, "tool": str},
    "usage": {"input_tokens": int, "output_tokens": int},
    "result": {"success": bool},
}


class LogError(ValueError):
    pass


def check_manifest(manifest: Path = MANIFEST, lock: Path = LOCK) -> list[str]:
    if not lock.is_file():
        return [f"{lock.name} is missing; run `agent_eval.py manifest --write-lock` once, before the first scored run"]
    digest, _, name = lock.read_text(encoding="utf-8").strip().partition("  ")
    if name != manifest.name:
        return [f"{lock.name} names {name!r}, not {manifest.name!r}"]
    actual = sha256_hex(manifest.read_bytes())
    return [] if actual == digest else [f"{manifest.name} has SHA-256 {actual}, but {lock.name} freezes {digest}"]


def manifest_digest(manifest: Path = MANIFEST) -> str:
    return sha256_hex(manifest.read_bytes())


@dataclass
class Run:
    calls: list[tuple[str, str]] = field(default_factory=list)
    tokens: int = 0
    turns: int = 0
    success: bool | None = None


Runs = dict[tuple[str, str, str], Run]


def parse_log(lines: list[str], source: str, digest: str, runs: Runs) -> None:
    records = [(number, line) for number, line in enumerate(lines, 1) if line.strip()]
    if not records:
        raise LogError(f"{source}: the log is empty")
    for number, line in records:
        try:
            event = json.loads(line)
        except json.JSONDecodeError as error:
            raise LogError(f"{source}:{number}: not JSON ({error.msg})") from error
        if not isinstance(event, dict):
            raise LogError(f"{source}:{number}: a record is not a JSON object")
        if number == records[0][0]:
            if event.get("kind") != "run" or event.get("manifest_sha256") != digest:
                raise LogError(f"{source}:{number}: the first record must be a run record with manifest_sha256 {digest}")
            continue
        kind = event.get("kind")
        if kind not in EVENT_FIELDS:
            raise LogError(f"{source}:{number}: unknown kind {kind!r}")
        for name, kind_type in {"model": str, "tool_set": str, "task": str, **EVENT_FIELDS[kind]}.items():
            value = event.get(name)
            if not isinstance(value, kind_type) or (kind_type is int and (isinstance(value, bool) or value < 0)):
                raise LogError(f"{source}:{number}: {kind} needs {name} as {kind_type.__name__}")
        if event["tool_set"] not in TOOL_SETS:
            raise LogError(f"{source}:{number}: unknown tool set {event['tool_set']!r}")
        run = runs.setdefault((event["model"], event["tool_set"], event["task"]), Run())
        if kind == "call":
            run.calls.append((event["program"], event["tool"]))
        elif kind == "usage":
            run.tokens += event["input_tokens"] + event["output_tokens"]
            run.turns += 1
        else:
            run.success = event["success"]


def read_logs(paths: list[Path], digest: str) -> Runs:
    runs: Runs = {}
    for path in paths:
        parse_log(path.read_text(encoding="utf-8").splitlines(), str(path), digest, runs)
    return runs


@dataclass
class ModelScore:
    model: str
    tasks: int
    done: int
    median_calls: float | None
    baseline_median_calls: float | None
    tokens: int
    baseline_tokens: int
    token_reduction: float | None
    first_pick: int
    missing: list[str]
    m11b: str
    m27: str
    reasons: list[str]


def score_model(model: str, task_ids: list[str], gates: dict, runs: Runs) -> ModelScore:
    sets = {name: [runs.get((model, name, task)) for task in task_ids] for name in TOOL_SETS}
    missing = [
        f"{name}/{task}"
        for name in ("weavon", "baseline")
        for task, run in zip(task_ids, sets[name])
        if run is None or run.success is None or run.turns == 0
    ]
    first_missing = [f"first-pick/{task}" for task, run in zip(task_ids, sets["first-pick"]) if run is None or not run.calls]
    weavon = [run for run in sets["weavon"] if run is not None]
    baseline = [run for run in sets["baseline"] if run is not None]
    tokens, baseline_tokens = sum(run.tokens for run in weavon), sum(run.tokens for run in baseline)
    median = statistics.median([len(run.calls) for run in weavon]) if weavon else None
    baseline_median = statistics.median([len(run.calls) for run in baseline]) if baseline else None
    reduction = 1 - tokens / baseline_tokens if baseline_tokens else None
    done = sum(1 for run in weavon if run.success)
    reasons = []
    if done < len(task_ids):
        reasons.append(f"{len(task_ids) - done} of {len(task_ids)} tasks not done with the weavon tool set")
    if median is not None and median > gates["median_calls_max"]:
        reasons.append(f"median {median:g} calls, the gate is at most {gates['median_calls_max']}")
    if reduction is not None and reduction < gates["token_reduction_min"]:
        reasons.append(f"{reduction:.1%} fewer tokens, the gate is at least {gates['token_reduction_min']:.0%}")
    verdict = "inconclusive" if missing else "fail" if reasons else "pass"
    first_pick = sum(1 for run in sets["first-pick"] if run is not None and run.calls and run.calls[0][0] == "weavon")
    m27 = "inconclusive" if first_missing else "pass" if first_pick >= gates["first_pick_min"] else "fail"
    return ModelScore(model, len(task_ids), done, median, baseline_median, tokens, baseline_tokens, reduction, first_pick, missing + first_missing, verdict, m27, reasons)


def overall(verdicts: list[str], models: int, needed: int) -> str:
    if models < needed or "inconclusive" in verdicts:
        return "inconclusive"
    return "fail" if "fail" in verdicts else "pass"


def score(manifest: dict, digest: str, runs: Runs) -> dict:
    task_ids = [task["id"] for task in manifest["tasks"]]
    gates = manifest["gates"]
    models = sorted({model for model, _, task in runs if task in task_ids})
    rows = [score_model(model, task_ids, gates, runs) for model in models]
    return {
        "schema_version": 1,
        "benchmark": manifest["benchmark"],
        "manifest_sha256": digest,
        "models": [asdict(row) for row in rows],
        "m11b": overall([row.m11b for row in rows], len(rows), gates["models"]),
        "m27": overall([row.m27 for row in rows], len(rows), gates["models"]),
    }


def number(value: float | None, pattern: str) -> str:
    return "not run" if value is None else format(value, pattern)


def markdown_table(report: dict) -> str:
    lines = [
        "| Model | Tasks done with Weavon | Median calls, Weavon | Median calls, baseline | Tokens, Weavon | Tokens, baseline | Fewer tokens | First pick of Weavon | M11b |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
    ]
    for row in report["models"]:
        lines.append(
            f"| {row['model']} | {row['done']} of {row['tasks']} | {number(row['median_calls'], 'g')} | "
            f"{number(row['baseline_median_calls'], 'g')} | {row['tokens']:,} | {row['baseline_tokens']:,} | "
            f"{number(row['token_reduction'], '.1%')} | {row['first_pick']} of {row['tasks']} | {row['m11b']} |"
        )
    lines.append("")
    lines.append(f"M11b: {report['m11b']}. M27: {report['m27']}. Task file SHA-256 {report['manifest_sha256']}.")
    return "\n".join(lines) + "\n"


FIRST_NAMES = ("Bluewater", "Cedar", "Copper", "Dovetail", "Elm", "Fairfield", "Granite", "Harbor", "Ironwood", "Juniper", "Kestrel", "Lakeside", "Maple", "Oakridge", "Pinecrest")
SECOND_NAMES = ("Foods", "Logistics", "Metals", "Textiles", "Systems", "Supplies", "Labs", "Freight", "Energy", "Paper", "Tools", "Glass", "Optics", "Farms", "Motors", "Plastics", "Media", "Chemicals", "Marine", "Mills")
TARGET_PARTY = "Northwind Traders"
TARGET, DISTRACTOR = 117, 230


def contract_lines(party: str) -> list[str]:
    return [
        f"Supply agreement between Corpus Buyer Ltd and {party}",
        "1.1 Scope. The supplier delivers the goods of schedule A.",
        "2.1 Term. This agreement runs for two years from the start date.",
        "3.1 Delivery. The supplier delivers each order within 30 days of the order date.",
        "4.1 Price. The prices are in schedule B.",
        "4.2 Payment. The buyer pays each invoice within 30 days of receipt.",
        "5.1 Warranty. The supplier repairs each defect found within 12 months.",
        "7.1 Notices. A notice about clause 4.2 goes to the finance contact.",
    ]


def build_contracts() -> tuple[dict[str, bytes], dict]:
    files: dict[str, bytes] = {}
    spec: dict = {}
    for index in range(300):
        party = TARGET_PARTY if index in (TARGET, DISTRACTOR) else f"{FIRST_NAMES[index % 15]} {SECOND_NAMES[index // 15]}"
        lines = contract_lines(party)
        if index % 3 == 2:
            name = f"contracts/contract-{index + 1:03d}.pdf"
            files[name] = write_draft(Draft(PRODUCERS[index % len(PRODUCERS)], [lines]))
            continue
        name = f"contracts/contract-{index + 1:03d}.docx"
        ids = [f"{0x10000000 + 16 * index + k:08X}" for k in range(len(lines))]
        body = "".join(o.w_paragraph(pid, o.w_run(line)) for pid, line in zip(ids, lines))
        files[name] = o.write_package(o.docx_package(f"Contract {index + 1:03d}", body))
        if index == TARGET:
            spec = {"target": name, "locator": ids[5], "old": "30 days of receipt", "new": "45 days of receipt", "text": lines[5].replace("30 days", "45 days")}
    spec["files"] = {name: sha256_hex(data) for name, data in files.items()}
    return files, spec


def write_contracts(out: Path) -> None:
    files, spec = build_contracts()
    for name, data in files.items():
        write_atomic(out / name, data)
    write_json(out / "workflow.json", spec)


def workflow_faults(corpus: Path, after: Path, log: Path, digest: str, max_calls: int) -> list[str]:
    spec = json.loads((corpus / "workflow.json").read_text(encoding="utf-8"))
    runs = {key: run for key, run in read_logs([log], digest).items() if key[2] == WORKFLOW}
    if len(runs) != 1:
        return [f"the log holds {len(runs)} runs of {WORKFLOW}, expected 1"]
    run = next(iter(runs.values()))
    faults = [f"{len(run.calls)} tool calls, the limit is {max_calls}"] if len(run.calls) > max_calls else []
    found = {path.relative_to(after).as_posix(): sha256_hex(path.read_bytes()) for path in after.rglob("*") if path.is_file()}
    before = spec["files"]
    target = spec["target"]
    faults += [f"{name}: the file is missing after the run" for name in before if name not in found]
    changed = [name for name in before if name in found and found[name] != before[name]]
    faults += [f"{name}: a file other than the target changed" for name in changed if name != target]
    new_documents = [name for name in found if name not in before and name.endswith(".docx")]
    edited = [target] if target in changed else new_documents
    if len(edited) != 1:
        return faults + [f"expected one edited copy of {target}, found {edited or 'none'}"]
    original = o.read_package((corpus / target).read_bytes())
    output = (after / edited[0]).read_bytes()
    result = o.read_package(output)
    old = o.docx_paragraphs(original["word/document.xml"])
    want = text.expected_paragraphs(old, {spec["locator"]: spec["text"]}, {})
    faults += o.package_faults(output) + o.untouched_faults(original, result, ["word/document.xml"], [])
    faults += text.paragraph_faults(f"{edited[0]} word/document.xml", old, o.docx_paragraphs(result["word/document.xml"]), want)
    return faults


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="agent_eval.py", description="The agent benchmark and the clause 4.2 job.")
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("manifest", help="compare tasks_v032.json with tasks_v032.lock").add_argument("--write-lock", action="store_true")
    scoring = sub.add_parser("score", help="score run logs")
    scoring.add_argument("logs", type=Path, nargs="+")
    scoring.add_argument("--json", type=Path)
    scoring.add_argument("--markdown", type=Path)
    sub.add_parser("contracts", help="write the 300 contracts of the clause 4.2 job").add_argument("out", type=Path)
    job = sub.add_parser("workflow", help="check one run of the clause 4.2 job")
    job.add_argument("corpus", type=Path)
    job.add_argument("after", type=Path)
    job.add_argument("log", type=Path)
    args = parser.parse_args(argv)

    if args.command == "manifest":
        if args.write_lock:
            write_atomic(LOCK, f"{manifest_digest()}  {MANIFEST.name}\n".encode())
            print(f"agent_eval: wrote {LOCK.name}")
            return 0
        faults = check_manifest()
        print("\n".join(faults) or f"agent_eval: {MANIFEST.name} matches {LOCK.name} ({manifest_digest()})")
        return 1 if faults else 0
    if args.command == "contracts":
        write_contracts(args.out)
        print(f"agent_eval: wrote 300 contracts and workflow.json to {args.out}")
        return 0
    faults = check_manifest()
    if faults:
        print("\n".join(faults))
        return 1
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    try:
        if args.command == "workflow":
            faults = workflow_faults(args.corpus, args.after, args.log, manifest_digest(), manifest["gates"]["workflow_calls_max"])
            print("\n".join(faults) + ("\n" if faults else "") + f"workflow {WORKFLOW}: {'fail' if faults else 'pass'}")
            return 1 if faults else 0
        report = score(manifest, manifest_digest(), read_logs(args.logs, manifest_digest()))
    except LogError as error:
        print(f"agent_eval: {error}")
        return 1
    if args.json:
        write_json(args.json, report)
    if args.markdown:
        write_atomic(args.markdown, markdown_table(report).encode())
    print(markdown_table(report), end="")
    return 0 if report["m11b"] == "pass" else 1


if __name__ == "__main__":
    sys.exit(main())
