#!/usr/bin/env python3
from __future__ import annotations

import contextlib
import io
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
import gate  # noqa: E402

CHECKS = ["rust-fmt", "binding-locks", "packaging-scratch", "licence-packs", "clean-spec", "repo-hygiene", "adr-records", "adr-crates", "site-build", "proof-receipts", "issues-tidy", "generated-files", "licence-scan"]


def env_without_ci(**changes: str) -> dict[str, str]:
    env = {key: value for key, value in os.environ.items() if key != "CI"}
    env.update(changes)
    return env


class PrecheckTests(unittest.TestCase):
    def test_the_profile_runs_each_check_in_the_order_of_the_task(self) -> None:
        names = [check.name for check in gate.checks_for_profile("precheck")]
        self.assertEqual(names, CHECKS)

    def test_a_missing_licence_index_is_skipped_and_the_run_exits_with_0(self) -> None:
        only_licence = [check for check in gate.CHECKS if check.name == "licence-scan"]
        out, err = io.StringIO(), io.StringIO()
        with tempfile.TemporaryDirectory() as empty, \
                mock.patch.object(gate, "CHECKS", only_licence), \
                mock.patch.dict(os.environ, env_without_ci(WEAVON_ENV=empty), clear=True), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = gate.main(["--profile", "precheck", "--keep-going"])
        self.assertEqual(code, 0, err.getvalue())
        self.assertRegex(out.getvalue(), r"SKIP licence-scan \(no local licence index")
        self.assertNotIn("FAIL", err.getvalue())

    def test_one_failing_check_gives_exit_1_and_the_other_checks_still_run(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            fake_cargo = Path(folder) / "cargo"
            fake_cargo.write_text("#!/bin/sh\necho 'planted format failure' >&2\nexit 1\n", encoding="utf-8")
            fake_cargo.chmod(fake_cargo.stat().st_mode | stat.S_IXUSR)
            empty_index = Path(folder) / "env"
            empty_index.mkdir()
            env = env_without_ci(PATH=f"{folder}{os.pathsep}{os.environ['PATH']}", WEAVON_ENV=str(empty_index))
            run = subprocess.run(
                [str(ROOT / "scripts/precheck.sh")], cwd=ROOT, env=env, capture_output=True, text=True, timeout=600,
            )
        self.assertEqual(run.returncode, 1, run.stdout + run.stderr)
        self.assertIn("FAIL at rust-fmt", run.stderr)
        for name in CHECKS:
            self.assertRegex(run.stdout, rf"gate \[precheck\]: {re.escape(name)} \(", f"{name} did not run")
        self.assertRegex(run.stdout, r"SKIP licence-scan")
        self.assertNotIn("FAIL at licence-scan", run.stderr)


FAKE_PYTHON = """#!/bin/sh
if [ "$1" = "-c" ]; then
  case "$2" in *print*) echo {version} ;; esac
  exit 0
fi
echo "{name} $*" >> "$PRECHECK_TEST_LOG"
"""


class PrecheckPythonTests(unittest.TestCase):
    def run_precheck(self, versions: dict[str, int], **env_changes: str) -> tuple[subprocess.CompletedProcess, list[str]]:
        with tempfile.TemporaryDirectory(prefix="weavon-precheck-python-") as tmp:
            bin_dir = Path(tmp)
            for tool in ("sort", "head", "dirname"):
                (bin_dir / tool).symlink_to(shutil.which(tool))
            for name, version in versions.items():
                fake = bin_dir / name
                fake.write_text(FAKE_PYTHON.format(name=name, version=version), encoding="utf-8")
                fake.chmod(0o755)
            log = bin_dir / "log"
            env = {"PATH": str(bin_dir), "PRECHECK_TEST_LOG": str(log), **env_changes}
            run = subprocess.run(
                [str(ROOT / "scripts/precheck.sh")], cwd=ROOT, env=env, capture_output=True, text=True, timeout=60,
            )
            calls = log.read_text(encoding="utf-8").splitlines() if log.exists() else []
        return run, calls

    def test_the_oldest_python_of_several_runs_the_gate(self) -> None:
        run, calls = self.run_precheck({"python3.14": 314, "python3.12": 312, "python3.13": 313, "python3": 315})
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(calls, ["python3.12 -B scripts/gate.py --profile precheck --keep-going"])
        self.assertRegex(run.stdout, r"oldest of several, Python 3\.12 at \S+/python3\.12")

    def test_a_python_below_3_11_is_not_used(self) -> None:
        run, calls = self.run_precheck({"python3.11": 310, "python3.13": 313})
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual([call.split()[0] for call in calls], ["python3.13"])

    def test_one_python_is_used_and_the_run_says_that_it_is_the_only_one(self) -> None:
        run, calls = self.run_precheck({"python3": 315})
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual([call.split()[0] for call in calls], ["python3"])
        self.assertRegex(run.stdout, r"only one Python 3\.11 or later exists, Python 3\.15 at \S+/python3\b")

    def test_the_same_version_under_two_names_counts_once(self) -> None:
        run, _ = self.run_precheck({"python3.15": 315, "python3": 315})
        self.assertIn("only one Python", run.stdout)

    def test_a_named_interpreter_replaces_the_search(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-precheck-named-") as tmp:
            named = Path(tmp) / "my-python"
            named.write_text(FAKE_PYTHON.format(name="my-python", version=313), encoding="utf-8")
            named.chmod(0o755)
            run, calls = self.run_precheck({"python3.12": 312}, WEAVON_PYTHON=str(named))
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(calls, ["my-python -B scripts/gate.py --profile precheck --keep-going"])
        self.assertIn("WEAVON_PYTHON names the Python", run.stdout)

    def test_no_python_is_an_error_that_names_the_variable(self) -> None:
        run, calls = self.run_precheck({})
        self.assertEqual(run.returncode, 1)
        self.assertEqual(calls, [])
        self.assertIn("WEAVON_PYTHON", run.stderr)


if __name__ == "__main__":
    unittest.main()
