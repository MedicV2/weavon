#!/usr/bin/env python3
"""Make weavon.org/proof receipts from a selftest report, and check them and the eval scorecards.

Usage: proof_collector.py --report SELFTEST.json [--scorecards PATH ...] [--out DIR]

`server.py --selftest --report SELFTEST.json` writes the report. The collector
makes one receipt for each companion service, with the gate `compat-SERVICE`,
and checks it against site/data/proof.schema.json with the validator of
tools/site/site_proof.py. Each eval scorecard (each JSON file under
--scorecards, default spec/proof) must match the same schema.
Exit code: 0 when each receipt and scorecard conforms, 1 when
one does not, and 2 when an input file cannot be read.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCHEMA = ROOT / "site/data/proof.schema.json"
sys.path.insert(0, str(ROOT / "tools/site"))
from site_proof import schema_problems  # noqa: E402


def receipts(report: dict) -> dict[str, dict[str, object]]:
    return {
        f"compat-{name}": {
            "schema": 1,
            "gate": f"compat-{name}",
            "command": report["command"],
            "commit": report["commit"],
            "measured_utc": report["measured_utc"],
            "tool": f"tools/compat contract suite with {report['backend']}",
            "passed": suite["passed"],
            "total": suite["total"],
        }
        for name, suite in sorted(report["suites"].items())
    }


def problems(receipt: object, schema: dict) -> list[str]:
    found = schema_problems(receipt, schema)
    if not found and isinstance(receipt, dict) and receipt["passed"] > receipt["total"]:
        found.append("$.passed is larger than $.total")
    return found


def scorecard_files(paths: list[Path]) -> list[Path]:
    return sorted(file for path in paths for file in (path.glob("*.json") if path.is_dir() else [path]))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--scorecards", type=Path, nargs="*")
    parser.add_argument("--out", type=Path, help="write each companion receipt to DIR/GATE.json")
    args = parser.parse_args(argv)
    schema = json.loads(SCHEMA.read_text(encoding="utf-8"))
    try:
        made = receipts(json.loads(args.report.read_text(encoding="utf-8")))
        default = [ROOT / "spec/proof"] if (ROOT / "spec/proof").is_dir() else []
        paths = scorecard_files(default if args.scorecards is None else args.scorecards)
        cards = {str(path): json.loads(path.read_text(encoding="utf-8")) for path in paths}
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
        print(f"proof_collector: cannot read the input: {type(error).__name__}: {error}", file=sys.stderr)
        return 2
    checked = [*made.items(), *cards.items()]
    failures = 0
    for label, value in checked:
        found = problems(value, schema)
        failures += bool(found)
        print(f"{'fail' if found else 'ok'} {label}" + (f": {'; '.join(found)}" if found else ""))
    print(f"proof_collector: {len(checked) - failures}/{len(checked)} receipts conform "
          f"({len(made)} companion, {len(cards)} scorecard)")
    if args.out and not failures:
        args.out.mkdir(parents=True, exist_ok=True)
        for gate, receipt in made.items():
            (args.out / f"{gate}.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
