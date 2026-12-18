#!/usr/bin/env python3

from __future__ import annotations

import argparse
import io
import os
import subprocess
import sys
import unittest
from pathlib import Path
from typing import NamedTuple

TOOLS = Path(__file__).resolve().parent
PAGES = TOOLS.parent.parent / "docs" / "recipes"
TESTS = TOOLS / "tests"


def recipes() -> list[str]:
    return sorted(page.stem for page in PAGES.glob("*.md") if page.name != "README.md")


def test_module(recipe: str) -> str:
    return "test_" + recipe.replace("-", "_")


class Outcome(NamedTuple):
    passed: bool
    summary: str
    details: str


def run(recipe: str) -> Outcome:
    if not (TESTS / f"{test_module(recipe)}.py").is_file():
        return Outcome(False, f"no tools/recipes/tests/{test_module(recipe)}.py", "")
    stream = io.StringIO()
    suite = unittest.defaultTestLoader.loadTestsFromName(test_module(recipe))
    result = unittest.TextTestRunner(stream=stream, verbosity=2).run(suite)
    problems = len(result.failures) + len(result.errors) + len(result.unexpectedSuccesses)
    passed = result.testsRun > 0 and problems == 0 and not result.skipped
    summary = f"{result.testsRun} tests"
    if problems:
        summary += f", {problems} failed"
    if result.skipped:
        summary += f", {len(result.skipped)} skipped"
    return Outcome(passed, summary, stream.getvalue())


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Run the test of each recipe in docs/recipes/.")
    parser.add_argument("--weavon", default=os.environ.get("WEAVON_BIN"), help="weavon program (default: $WEAVON_BIN)")
    args = parser.parse_args(argv)
    if not args.weavon or not Path(args.weavon).is_file():
        print("run_recipes: give a weavon program with --weavon PATH or WEAVON_BIN", file=sys.stderr)
        return 2
    weavon = str(Path(args.weavon).resolve())
    version = subprocess.run([weavon, "--version"], capture_output=True, text=True, stdin=subprocess.DEVNULL)
    if version.returncode != 0:
        print(f"run_recipes: {weavon} --version exited {version.returncode}", file=sys.stderr)
        return 2
    print(f"run_recipes: {version.stdout.splitlines()[0]} at {weavon}", flush=True)
    os.environ["WEAVON_BIN"] = weavon
    sys.path.insert(0, str(TESTS))
    failed = []
    pages = recipes()
    for recipe in pages:
        outcome = run(recipe)
        print(f"{recipe}: {'pass' if outcome.passed else 'fail'} ({outcome.summary})", flush=True)
        if not outcome.passed:
            failed.append(recipe)
            sys.stderr.write(outcome.details)
    print(f"run_recipes: {len(pages) - len(failed)} of {len(pages)} recipes pass", flush=True)
    return 1 if failed or not pages else 0


if __name__ == "__main__":
    sys.exit(main())
