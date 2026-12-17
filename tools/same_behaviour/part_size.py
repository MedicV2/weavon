"""Part `size` checks that the stripped `dist` program grows by no more than `TOLERANCE_BYTES`."""

import json
import subprocess
import sys

from sides import REPO, KitError, run_limited, tail

NAME = "size"
TOLERANCE_BYTES = 512
LEDGER_SECONDS = 600
LEDGER = REPO / "tools" / "measure" / "size_ledger.py"


def build_dist(side):
    side.build("dist", ("weavon-cli",), ("weavon",))
    return side.program("dist", "weavon")


def ledger(program):
    done = run_limited([sys.executable, str(LEDGER), str(program), "--json"], f"size_ledger.py {program}", LEDGER_SECONDS,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if done.returncode != 0:
        raise KitError(f"size_ledger.py failed for {program}:\n{tail(done.stderr)}")
    return json.loads(done.stdout)


def measure(report):
    return sum(report["sections"].values()) or report["stripped_bytes"]


def compare(base, head, tolerance=TOLERANCE_BYTES):
    if head - base > tolerance:
        return [f"size: the dist program grows by {head - base} bytes ({base} on base, {head} on head)"]
    return []


def run(sides, crates):
    base = measure(ledger(build_dist(sides.base)))
    head = base if sides.head is sides.base else measure(ledger(build_dist(sides.head)))
    print(f"size: {base} bytes on base, {head} bytes on head", file=sys.stderr)
    return compare(base, head)
