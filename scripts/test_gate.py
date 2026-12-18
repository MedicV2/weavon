"""Unit and planted-fault tests for the unified gate (`scripts/gate.py`).

Run:
    python3 -B -m unittest scripts/test_gate.py -v
"""

from __future__ import annotations

import contextlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ci_changes  # noqa: E402
import gate  # noqa: E402
import test_linux_packages  # noqa: E402


# The checks that each planted-fault test proves. A planted fault is a seeded
# defect that the check must report as FAIL. test_each_check_has_a_planted_fault
# fails when a registered check has no such test.
PLANTED: dict[str, list[str]] = {}


def planted_fault(*checks: str):
    def mark(test):
        for name in checks:
            PLANTED.setdefault(name, []).append(test.__qualname__)
        return test

    return mark


class GateTestCase(unittest.TestCase):
    def assertPasses(self, result: gate.Result) -> None:
        self.assertIs(result.status, gate.Status.PASS, result.reason)

    def assertFails(self, result: gate.Result) -> str:
        self.assertIs(result.status, gate.Status.FAIL, f"expected FAIL, got {result}")
        return result.reason

    def assertSkips(self, result: gate.Result) -> str:
        self.assertIs(result.status, gate.Status.SKIP, f"expected SKIP, got {result}")
        self.assertTrue(result.reason)
        return result.reason


class SkipIsNotPassTests(GateTestCase):
    """A check that did not run never prints PASS, and fails a strict run."""

    def _run_main(self, argv: list[str], result: gate.Result, env: dict[str, str]) -> tuple[int, str, str]:
        import contextlib
        import io

        fake = gate.Check("fake-check", lambda ctx: result, gate.ALL_PROFILES, "fake")
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(gate, "CHECKS", [fake]), \
                mock.patch.dict(gate.CHECKS_BY_NAME, {"fake-check": fake}, clear=True), \
                mock.patch.dict(gate.os.environ, env), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = gate.main(argv)
        return code, out.getvalue(), err.getvalue()

    def test_local_run_prints_skip_with_the_reason_and_never_pass(self) -> None:
        code, out, _ = self._run_main(["--profile", "local"], gate.skipped("tool X is missing"), {"CI": ""})
        self.assertEqual(code, 0)
        self.assertIn("SKIP fake-check (tool X is missing)", out)
        self.assertNotIn("PASS fake-check", out)
        self.assertIn("0 checks passed and 1 did not run (fake-check)", out)

    def test_skip_fails_in_ci_in_strict_profiles_and_with_require_tools(self) -> None:
        cases = [
            (["--profile", "local"], {"CI": "true"}),
            (["--profile", "ci"], {"CI": ""}),
            (["--profile", "release"], {"CI": ""}),
            (["--profile", "publish"], {"CI": ""}),
            (["--profile", "release-assets"], {"CI": ""}),
            (["--profile", "linux-packages"], {"CI": ""}),
            (["--profile", "semver"], {"CI": ""}),
            (["--profile", "local", "--require-tools"], {"CI": ""}),
            (["--check", "fake-check"], {"CI": ""}),
        ]
        for argv, env in cases:
            with self.subTest(argv=argv, env=env):
                code, out, err = self._run_main(argv, gate.skipped("tool X is missing"), env)
                self.assertEqual(code, 1)
                self.assertIn("FAIL at fake-check", err)
                self.assertIn("did not run: tool X is missing", err)
                self.assertNotIn("PASS", out)

    def test_every_check_that_returned_none_on_a_skip_now_returns_a_skip(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-skip-") as tmp:
            root = Path(tmp)
            with mock.patch.dict(gate.os.environ, {"WEAVON_ENV": tmp}), \
                    mock.patch.object(shutil, "which", return_value=None):
                self.assertSkips(gate.check_licence_scan(gate.GateContext(root=root, profile="local")))
                self.assertSkips(gate.check_facts(gate.GateContext(root=root, profile="local")))
                self.assertSkips(gate.check_cargo_deny(gate.GateContext(root=root, profile="local")))
                self.assertSkips(gate.check_cargo_audit(gate.GateContext(root=root, profile="local")))
                self.assertSkips(gate.check_release_notes(gate.GateContext(root=root, profile="local")))


class KeepGoingTests(GateTestCase):
    """With --keep-going, each check runs, and the gate fails at the end with the list."""

    def _run_main(self, argv: list[str]) -> tuple[int, list[str], str]:
        import contextlib
        import io

        ran: list[str] = []

        def check(name: str, result: gate.Result) -> gate.Check:
            def run(ctx: gate.GateContext) -> gate.Result:
                ran.append(name)
                return result
            return gate.Check(name, run, ("ci",), name)

        checks = [check("first-bad", gate.failed("broken one")), check("good", gate.PASSED),
                  check("second-bad", gate.failed("broken two"))]
        err = io.StringIO()
        with mock.patch.object(gate, "CHECKS", checks), \
                mock.patch.dict(gate.CHECKS_BY_NAME, {c.name: c for c in checks}, clear=True), \
                contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(err):
            code = gate.main(argv)
        return code, ran, err.getvalue()

    def test_without_keep_going_the_gate_stops_at_the_first_failure(self) -> None:
        code, ran, _ = self._run_main(["--profile", "ci"])
        self.assertEqual((code, ran), (1, ["first-bad"]))

    def test_keep_going_runs_each_check_and_lists_each_failure(self) -> None:
        code, ran, err = self._run_main(["--profile", "ci", "--keep-going"])
        self.assertEqual((code, ran), (1, ["first-bad", "good", "second-bad"]))
        self.assertIn("gate: FAIL: 2 of 3 checks failed", err)
        self.assertIn("first-bad, second-bad", err)


class MissingProgramTests(GateTestCase):
    def test_a_missing_program_fails_the_check_in_a_local_run_and_the_next_check_runs(self) -> None:
        for name, program in (("rust-fmt", "cargo"), ("no-oracle-call", "git")):
            with self.subTest(check=name):
                ran: list[str] = []
                after = gate.Check("after", lambda ctx: ran.append("after") or gate.PASSED, ("local",), "after")
                checks = [gate.CHECKS_BY_NAME[name], after]
                out, err = io.StringIO(), io.StringIO()
                with tempfile.TemporaryDirectory(prefix="weavon-empty-path-") as empty, \
                        mock.patch.object(gate, "CHECKS", checks), \
                        mock.patch.dict(gate.CHECKS_BY_NAME, {c.name: c for c in checks}, clear=True), \
                        mock.patch.dict(gate.os.environ, {"PATH": empty, "CI": ""}), \
                        contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                    code = gate.main(["--profile", "local", "--keep-going"])
                self.assertEqual((code, ran), (1, ["after"]))
                self.assertIn(f"FAIL at {name}", err.getvalue())
                self.assertIn(f"'{program}'", err.getvalue())
                self.assertNotIn("SKIP", out.getvalue())


class LicenceScanTests(GateTestCase):
    """The pack and clean-spec checks run the real scan on a repository with one planted fault."""

    def _repo(self, tmp: str, files: dict[str, str]) -> gate.GateContext:
        root = Path(tmp)
        repo_root = Path(__file__).resolve().parents[1]
        for rel in ("tools/measure/licence_scan.py", "crates/weavon-data/src/fonts.rs",
                    "crates/weavon-data/src/fonts/office.rs", "docs/DATA_FILES_LICENCES.md"):
            files.setdefault(rel, (repo_root / rel).read_text(encoding="utf-8"))
        for rel, text in files.items():
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            (root / rel).write_text(text, encoding="utf-8")
        subprocess.run(["git", "init", "-q"], cwd=root, check=True)
        subprocess.run(["git", "add", "."], cwd=root, check=True)
        return gate.GateContext(root=root, profile="local", log_path=root / "log")

    @planted_fault("licence-packs")
    def test_planted_fault_an_openrail_weight_fails_the_pack_check(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-packs-") as tmp:
            ctx = self._repo(tmp, {})
            self.assertPasses(gate.CHECKS_BY_NAME["licence-packs"].run(ctx))
            table = ctx.root / "docs/DATA_FILES_LICENCES.md"
            row = "| `math` | font | STIX Two Math | OFL-1.1 |\n"
            table.write_text(table.read_text(encoding="utf-8").replace(row, row + "| `layout` | weights | Layout model | OpenRAIL-M |\n"), encoding="utf-8")
            self.assertIn("exit code 1", self.assertFails(gate.CHECKS_BY_NAME["licence-packs"].run(ctx)))

    @planted_fault("clean-spec")
    def test_planted_fault_a_file_with_the_mupdf_header_fails_the_clean_spec_check(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-clean-spec-") as tmp:
            ctx = self._repo(tmp, {"src/ok.rs": "// SPDX-License-Identifier: MIT OR Apache-2.0\n"})
            self.assertPasses(gate.CHECKS_BY_NAME["clean-spec"].run(ctx))
            (ctx.root / "src/buffer.c").write_text("// Copyright (C) 2004-2026 Artifex Software, Inc.\n//\n// This file is part of MuPDF.\n", encoding="utf-8")
            subprocess.run(["git", "add", "src/buffer.c"], cwd=ctx.root, check=True)
            self.assertIn("exit code 1", self.assertFails(gate.CHECKS_BY_NAME["clean-spec"].run(ctx)))


class FontMetricsTests(GateTestCase):
    @planted_fault("font-metrics")
    def test_planted_fault_font_metrics_without_a_measured_pair_fails(self) -> None:
        tools = {
            "exits 0 and writes no result": "import sys\nsys.exit(0)\n",
            "measures no pair": (
                "import json, sys\n"
                "out = sys.argv[sys.argv.index('--json') + 1]\n"
                "rows = [{'status': 'no reference font'}]\n"
                "open(out, 'w').write(json.dumps({'rows': rows}))\n"
                "sys.exit(1)\n"
            ),
            "exits 2": "import sys\nsys.exit(2)\n",
        }
        for fault, source in tools.items():
            with self.subTest(fault=fault), tempfile.TemporaryDirectory(prefix="weavon-font-metrics-") as tmp:
                root = Path(tmp)
                (root / "tools/fonts/tests").mkdir(parents=True)
                (root / "tools/fonts/tests/test_ok.py").write_text(
                    "import unittest\nclass T(unittest.TestCase):\n    def test_ok(self):\n        pass\n", encoding="utf-8"
                )
                (root / "tools/fonts/metric_widths.py").write_text(source, encoding="utf-8")
                ctx = gate.GateContext(root=root, profile="font-metrics", log_path=root / "log")
                reason = self.assertFails(gate.CHECKS_BY_NAME["font-metrics"].run(ctx))
                self.assertIn("metric_widths.py", reason)


class RecipesTests(GateTestCase):
    @planted_fault("recipes")
    def test_planted_fault_a_failed_recipe_fails_the_check(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-recipes-") as tmp:
            root = Path(tmp)
            (root / "tools/recipes").mkdir(parents=True)
            (root / "tools/recipes/run_recipes.py").write_text("import sys\nprint('hot-folder: fail')\nsys.exit(1)\n", encoding="utf-8")
            binary = root / "weavon"
            binary.write_text("", encoding="utf-8")
            ctx = gate.GateContext(root=root, profile="recipes", binary=binary, log_path=root / "log")
            reason = self.assertFails(gate.CHECKS_BY_NAME["recipes"].run(ctx))
            self.assertIn("run_recipes.py failed (exit 1)", reason)


class WorkflowAuditTests(GateTestCase):
    def _seed_workflows(self, root: Path) -> None:
        for rel in [*gate.GATE_SCRIPTS, *gate.GATE_WORKFLOWS, *{key[0] for key in gate.workflow_audit.NON_CHECK_STEPS}]:
            src = gate.ROOT / rel
            dst = root / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_text(src.read_text(encoding="utf-8"), encoding="utf-8")

    def test_repo_workflows_all_call_unified_gate(self) -> None:
        ctx = gate.GateContext(root=gate.ROOT, profile="ci")
        self.assertPasses(gate.check_workflow_gate_audit(ctx))

    @planted_fault("workflow-gate-audit")
    def test_planted_fault_missing_gate_call_in_each_workflow_fails(self) -> None:
        for rel in gate.GATE_WORKFLOWS:
            with self.subTest(workflow=rel):
                with tempfile.TemporaryDirectory(prefix="weavon-wf-") as tmp:
                    root = Path(tmp)
                    self._seed_workflows(root)
                    (root / rel).write_text("# does not call unified gate\n", encoding="utf-8")
                    reason = gate.check_workflow_gate_audit(gate.GateContext(root=root, profile="ci"))
                    reason = self.assertFails(reason)
                    self.assertIn(rel, reason)

    def _audit_with(self, rel: str, edit) -> str:
        with tempfile.TemporaryDirectory(prefix="weavon-wf-struct-") as tmp:
            root = Path(tmp)
            self._seed_workflows(root)
            path = root / rel
            text = path.read_text(encoding="utf-8")
            changed = edit(text)
            self.assertNotEqual(changed, text, "the planted fault did not change the workflow")
            path.write_text(changed, encoding="utf-8")
            return self.assertFails(gate.check_workflow_gate_audit(gate.GateContext(root=root, profile="ci")))

    def test_planted_fault_missing_unpinned_or_extra_tool_of_a_job_fails(self) -> None:
        all_tools = "tool: cargo-deny@0.22.1,cargo-audit@0.23.0,cargo-semver-checks@0.52.0\n"
        check_tools = "tool: cargo-deny@0.22.1,cargo-audit@0.23.0\n"
        semver_tools = "tool: cargo-semver-checks@0.52.0\n"
        semver_install = (
            "      - uses: taiki-e/install-action@ba5e746c23a7afe3397118297613968c6e2d46e6 # v2\n"
            "        with:\n          " + semver_tools
        )
        cases = [
            (".github/workflows/ci.yml", check_tools, "tool: cargo-deny,cargo-audit\n", "tool must be exactly"),
            (".github/workflows/ci.yml", check_tools, "tool: cargo-deny@latest,cargo-audit@0.23.0\n", "tool must be exactly"),
            (".github/workflows/ci.yml", check_tools, "tool: cargo-deny@0.22.1,cargo-audit@0.22.0\n", "tool must be exactly"),
            (".github/workflows/ci.yml", check_tools, "tool: cargo-deny@0.22.1\n", "tool must be exactly"),
            (".github/workflows/ci.yml", check_tools, all_tools, "tool must be exactly"),
            (".github/workflows/ci.yml", semver_tools, "tool: cargo-semver-checks@0.51.0\n", "tool must be exactly"),
            (".github/workflows/ci.yml", semver_tools, all_tools, "tool must be exactly"),
            (".github/workflows/ci.yml", semver_install, "", "job 'semver': the gate calls need a taiki-e/install-action@ step"),
            (".github/workflows/release.yml", all_tools, check_tools, "tool must be exactly"),
            (".github/workflows/publish.yml", all_tools, check_tools, "tool must be exactly"),
        ]
        for rel, old, new, message in cases:
            with self.subTest(workflow=rel, tool=new):
                reason = self._audit_with(rel, lambda text: text.replace(old, new))
                self.assertIn(message, reason)

    def test_planted_fault_job_without_a_time_limit_fails(self) -> None:
        reason = self._audit_with(".github/workflows/ci.yml", lambda t: t.replace("    timeout-minutes: 50\n", "", 1))
        self.assertIn("job 'check': set `timeout-minutes`", reason)
        reason = self._audit_with(".github/workflows/pages.yml", lambda t: t.replace("    timeout-minutes: 10\n", "    timeout-minutes: 600\n", 1))
        self.assertIn("job 'build': set `timeout-minutes`", reason)

    def test_planted_fault_gate_step_turned_off_by_if_fails(self) -> None:
        step = "      - name: Run the unified pages gate\n"
        reason = self._audit_with(".github/workflows/pages.yml", lambda t: t.replace(step, step + "        if: false\n"))
        self.assertIn("must not have `if:`", reason)

    def test_planted_fault_gate_step_with_continue_on_error_fails(self) -> None:
        step = "      - name: Run the unified pages gate\n"
        reason = self._audit_with(
            ".github/workflows/pages.yml", lambda t: t.replace(step, step + "        continue-on-error: true\n")
        )
        self.assertIn("must not have `continue-on-error:`", reason)

    def test_planted_fault_gate_step_in_a_job_turned_off_by_if_fails(self) -> None:
        job = "  build:\n    runs-on: ubuntu-latest\n"
        reason = self._audit_with(".github/workflows/pages.yml", lambda t: t.replace(job, "  build:\n    if: false\n    runs-on: ubuntu-latest\n"))
        self.assertIn("the job of the required gate call '--profile pages' must not have `if:`", reason)
        reason = self._audit_with(
            ".github/workflows/pages.yml",
            lambda t: t.replace(job, "  build:\n    continue-on-error: true\n    runs-on: ubuntu-latest\n"),
        )
        self.assertIn("the job of a gate step must not have `continue-on-error:`", reason)

    def test_planted_fault_gate_call_hidden_in_a_longer_script_fails(self) -> None:
        call = "        run: python3 -B scripts/gate.py --profile pages\n"
        reason = self._audit_with(
            ".github/workflows/pages.yml",
            lambda t: t.replace(call, "        run: |\n          python3 -B scripts/gate.py --profile pages || true\n"),
        )
        self.assertIn("a gate step must run only", reason)

    def test_planted_fault_gate_call_in_a_comment_does_not_count(self) -> None:
        call = "        run: python3 -B scripts/gate.py --profile pages\n"
        reason = self._audit_with(
            ".github/workflows/pages.yml",
            lambda t: t.replace(call, "        # python3 -B scripts/gate.py --profile pages\n        run: echo skipped\n"),
        )
        self.assertIn("missing required gate call '--profile pages'", reason)

    def test_planted_fault_check_in_a_plain_run_step_fails(self) -> None:
        anchor = "      - name: Run the unified CI gate\n"
        reason = self._audit_with(
            ".github/workflows/ci.yml",
            lambda t: t.replace(anchor, "      - name: Test something outside the gate\n        run: cargo test -p weavon\n" + anchor),
        )
        self.assertIn("'Test something outside the gate': a run step that is not a gate call", reason)
        reason = self._audit_with(
            ".github/workflows/ci.yml", lambda t: t.replace(anchor, "      - run: cargo test -p weavon\n" + anchor)
        )
        self.assertIn("a run step needs a name", reason)

    def test_planted_fault_stale_non_check_step_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-wf-stale-") as tmp:
            root = Path(tmp)
            self._seed_workflows(root)
            ci = root / ".github/workflows/ci.yml"
            ci.write_text(ci.read_text(encoding="utf-8").replace("Install LuaJIT, Vim and Poppler for the editor and PDF tests", "Install LuaJIT"), encoding="utf-8")
            stale = gate.workflow_audit.stale_non_check_steps(root)
            self.assertEqual(len(stale), 1, stale)
            self.assertIn("'Install LuaJIT, Vim and Poppler for the editor and PDF tests': NON_CHECK_STEPS names a step that does not exist", stale[0])
            self.assertFails(gate.check_workflow_gate_audit(gate.GateContext(root=root, profile="ci")))

    def test_each_non_check_step_has_a_reason(self) -> None:
        for key, reason in gate.workflow_audit.NON_CHECK_STEPS.items():
            with self.subTest(step=key):
                self.assertRegex(reason, r"^(setup|build|package|publish|retry): \S")

    def test_planted_fault_release_gate_without_the_annotated_tag_fetch_fails(self) -> None:
        for rel in (".github/workflows/release.yml", ".github/workflows/publish.yml"):
            with self.subTest(workflow=rel):
                reason = self._audit_with(rel, lambda t: t.replace("Fetch the annotated release tag", "Fetch the tag"))
                self.assertIn("must run the step 'Fetch the annotated release tag' before the gate step", reason)

    def test_ci_filters_only_rust_jobs(self) -> None:
        workflow = (gate.ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        data = gate.workflow_audit.workflow_yaml.loads(workflow)
        self.assertEqual(data["on"]["push"], {"branches": ["main"], "tags": ["v*"]})
        jobs = data["jobs"]
        self.assertNotIn("needs", jobs["check"])
        self.assertNotIn("if", jobs["check"])
        self.assertEqual(jobs["linux-packages"]["needs"], "dist-check")
        self.assertEqual(jobs["changes"]["outputs"]["rust"], "${{ steps.paths.outputs.rust || 'true' }}")
        self.assertEqual(jobs["changes"]["steps"][-1]["run"], 'python3 -I scripts/ci_changes.py >> "$GITHUB_OUTPUT"')
        for name in ("platform", "musl", "plugin-packs", "dist-check", "msrv", "semver", "bindings"):
            with self.subTest(job=name):
                condition = jobs[name]["if"]
                self.assertIn("!cancelled()", condition)
                self.assertIn("needs.changes.result != 'success' || needs.changes.outputs.rust != 'false'", condition)
                self.assertEqual("needs.check.result == 'success'" in condition, name == "platform")
                self.assertEqual(jobs[name]["needs"], ["changes", "check"] if name == "platform" else "changes")

    def test_rust_job_paths(self) -> None:
        for paths in [
            ["docs/guide.md"], ["tools/site/build_site.py", "site/index.html"],
            ["packaging/homebrew/weavon.rb", "recipes/example.md"],
            ["docs/recipes/example.md", "tools/recipes/run_recipes.py"],
            ["README.md", "CHANGELOG.md", "AGENTS.md", "changelog.d/fix.md"],
            [".claude/skills/verify/SKILL.md", "skills/weavon/SKILL.md", "devcontainer-feature/install.sh", "Dockerfile"],
            [".github/workflows/docker.yml", "scripts/ci_retry.py"],
            ["spec/proof/a.json", "spec/facts-allowlist.json", "spec/commonmark-spec.json"],
            ["spec/pandoc-testsuite.json", "spec/pandoc-testsuite-baseline.json"],
        ]:
            with self.subTest(paths=paths):
                self.assertFalse(ci_changes.needs_rust(paths))
        self.assertTrue(ci_changes.needs_rust([]))
        for path in (
            "crates/weavon-core/src/lib.rs", "Cargo.lock", "Cargo.toml", "rust-toolchain.toml",
            ".cargo/config.toml", "bindings/python/pyproject.toml", "plugins/packs/Cargo.lock",
            "spec/size-budgets.json", "scripts/gate.py", ".github/workflows/ci.yml",
            ".github/workflows/pages.yml", ".github/workflows/release.yml", "conformance/expected/md.json", "unknown",
            "docs-not/guide.md", "tools/example.rs", "tools/a/Cargo.toml", "docs/a/.cargo/config",
            "tools/measure/dist_build.py", "site/install.ps1", "packaging/linux/install-check.sh",
        ):
            with self.subTest(path=path):
                self.assertTrue(ci_changes.needs_rust([path]))
                self.assertTrue(ci_changes.needs_rust(["docs/guide.md", path]))

    def test_platform_runner_routing(self) -> None:
        workflow = (gate.ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = gate.workflow_audit.workflow_yaml.loads(workflow)["jobs"]["platform"]
        self.assertNotIn("name", job)
        self.assertEqual(job["strategy"]["matrix"], {"runner": ["ubuntu-22.04", "macos-15", "windows-latest"]})
        repo = "weavon/weavon"
        mac = "macos-15"
        labels = ["self-hosted", "m5max-tart"]
        expression = " ".join(job["runs-on"].split())
        self.assertEqual(
            expression,
            "${{ matrix.runner == 'macos-15' && github.repository == 'weavon/weavon' && "
            "vars.USE_M5MAX_MACOS_RUNNER == 'true' && (github.event_name == 'push' || "
            "github.event.pull_request.head.repo.full_name == 'weavon/weavon') && "
            """fromJSON('["self-hosted","m5max-tart"]') || matrix.runner }}""",
        )

        for runner, base, enabled, event, head, expected in [
            (mac, repo, "true", "pull_request", repo, labels),
            (mac, repo, "true", "push", "", labels),
            (mac, repo, "true", "pull_request", "MedicV2/weavon", mac),
            (mac, repo, "true", "pull_request", "VimWei/weavon", mac),
            (mac, repo, "false", "pull_request", repo, mac),
            (mac, repo, "", "pull_request", repo, mac),
            ("ubuntu-22.04", repo, "true", "pull_request", repo, "ubuntu-22.04"),
            ("windows-latest", repo, "true", "pull_request", repo, "windows-latest"),
            (mac, "MedicV2/weavon", "true", "push", "", mac),
        ]:
            with self.subTest(runner=runner, base=base, enabled=enabled, event=event, head=head):
                selected = (
                    runner == mac and base == repo and enabled == "true"
                    and (event == "push" or head == repo) and labels or runner
                )
                self.assertEqual(selected, expected)

    def test_planted_fault_macos_job_that_does_not_wait_for_check_fails(self) -> None:
        reason = self._audit_with(".github/workflows/ci.yml", lambda t: t.replace("    needs: [changes, check]\n", "", 1))
        self.assertIn("a macOS job must have `needs: [check]`", reason)
        reason = self._audit_with(
            ".github/workflows/ci.yml",
            lambda t: t.replace("needs.check.result == 'success'", "github.event_name == 'push'", 1),
        )
        self.assertIn("a macOS job must not have `if:`", reason)

    def test_planted_fault_windows_run_step_without_bash_fails(self) -> None:
        reason = self._audit_with(
            ".github/workflows/release.yml",
            lambda t: t.replace(
                "      - name: Run the unified release-build gate\n        shell: bash\n",
                "      - name: Run the unified release-build gate\n",
            ),
        )
        self.assertIn(
            "step 'Run the unified release-build gate': a run step of a job that can run on Windows "
            "must set `shell: bash` to use $TARGET",
            reason,
        )

    def test_windows_shell_rule_flags_only_posix_variables_in_the_default_shell(self) -> None:
        workflow = """name: Shells
on: push
jobs:
  windows:
    runs-on: windows-latest
    steps:
      - name: Bare variable
        run: echo "$TARGET"
      - name: Braced variable
        run: echo "${TARGET}"
      - name: Expression
        run: echo "${{ matrix.target }}"
      - name: PowerShell environment
        run: echo $env:TARGET
      - name: Explicit shell
        shell: pwsh
        run: echo $TARGET
  matrix:
    runs-on: ${{ matrix.os }}
    strategy:
      matrix:
        os: [ubuntu-latest, windows-latest]
    steps:
      - name: Matrix variable
        run: echo "$TARGET"
  job-default:
    runs-on: windows-latest
    defaults:
      run:
        shell: bash
    steps:
      - name: Job default shell
        run: echo "$TARGET"
  linux:
    runs-on: ubuntu-latest
    steps:
      - name: Linux variable
        run: echo "$TARGET"
"""
        with tempfile.TemporaryDirectory(prefix="weavon-wf-shell-") as tmp:
            root = Path(tmp)
            (root / "shells.yml").write_text(workflow, encoding="utf-8")
            problems = gate.workflow_audit.audit_workflow(root, "shells.yml", {})
        flagged = [problem.split(":")[0] for problem in problems if "`shell: bash`" in problem]
        self.assertEqual(
            flagged,
            [
                "shells.yml job 'windows' step 'Bare variable'",
                "shells.yml job 'windows' step 'Braced variable'",
                "shells.yml job 'matrix' step 'Matrix variable'",
            ],
        )

    def test_planted_fault_unreadable_yaml_fails(self) -> None:
        reason = self._audit_with(".github/workflows/pages.yml", lambda t: t.replace("jobs:\n", "jobs: &anchor\n", 1))
        self.assertIn("cannot read the workflow", reason)

    def test_planted_fault_unchecked_generate_notes_in_release_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-wf-notes-") as tmp:
            root = Path(tmp)
            self._seed_workflows(root)
            rel = root / ".github/workflows/release.yml"
            rel.write_text(rel.read_text(encoding="utf-8") + "\n# --generate-notes\n", encoding="utf-8")
            reason = gate.check_workflow_gate_audit(gate.GateContext(root=root, profile="release"))
            reason = self.assertFails(reason)
            self.assertIn("--generate-notes", reason)

    def test_planted_fault_missing_or_unsafe_pr_concurrency_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-wf-conc-") as tmp:
            root = Path(tmp)
            self._seed_workflows(root)
            ci = root / ".github/workflows/ci.yml"
            original = ci.read_text(encoding="utf-8")

            # Removing concurrency from a pull_request workflow must fail.
            no_conc = "\n".join(
                line for line in original.splitlines()
                if not line.startswith("concurrency:") and not line.startswith("  group:") and not line.startswith("  cancel-in-progress:")
            ) + "\n"
            ci.write_text(no_conc, encoding="utf-8")
            reason = gate.check_workflow_gate_audit(gate.GateContext(root=root, profile="ci"))
            reason = self.assertFails(reason)
            self.assertIn("concurrency", reason)

            # Unconditional cancel-in-progress: true would cancel main/tag pushes and must fail.
            unsafe = original.replace(
                "cancel-in-progress: ${{ github.event_name == 'pull_request' }}",
                "cancel-in-progress: true",
            )
            ci.write_text(unsafe, encoding="utf-8")
            reason = gate.check_workflow_gate_audit(gate.GateContext(root=root, profile="ci"))
            reason = self.assertFails(reason)
            self.assertIn("cancel-in-progress", reason)

            # A condition that is not the exact pull_request condition must fail.
            for wrong in (
                "${{ github.event_name != 'pull_request' }}",
                "${{ github.event_name == 'pull_request' || true }}",
                "false",
            ):
                with self.subTest(cancel=wrong):
                    ci.write_text(
                        original.replace("cancel-in-progress: ${{ github.event_name == 'pull_request' }}", f"cancel-in-progress: {wrong}"),
                        encoding="utf-8",
                    )
                    reason = self.assertFails(gate.check_workflow_gate_audit(gate.GateContext(root=root, profile="ci")))
                    self.assertIn("cancel-in-progress must be exactly", reason)

            # A group that puts each push to main into one group must fail.
            for wrong in (
                "${{ github.workflow }}-${{ github.event.pull_request.number || github.ref }}",
                "${{ github.workflow }}-${{ github.ref }}",
            ):
                with self.subTest(group=wrong):
                    ci.write_text(original.replace(gate.workflow_audit.CONCURRENCY_GROUP, wrong), encoding="utf-8")
                    reason = self.assertFails(gate.check_workflow_gate_audit(gate.GateContext(root=root, profile="ci")))
                    self.assertIn("concurrency group must be exactly", reason)

            # Any additional pull_request workflow lacking concurrency must also fail.
            ci.write_text(original, encoding="utf-8")
            (root / ".github/workflows/extra.yml").write_text(
                "name: Extra\non:\n  pull_request:\njobs:\n  noop:\n    runs-on: ubuntu-latest\n    steps:\n      - run: true\n",
                encoding="utf-8",
            )
            reason = gate.check_workflow_gate_audit(gate.GateContext(root=root, profile="ci"))
            reason = self.assertFails(reason)
            self.assertIn("extra.yml", reason)


class MsrvMetadataTests(GateTestCase):
    def _seed_msrv_repo(self, root: Path, msrv: str = "1.88") -> None:
        (root / "Cargo.toml").write_text(
            f'[workspace]\nmembers = ["crates/a"]\n[workspace.package]\nrust-version = "{msrv}"\n',
            encoding="utf-8",
        )
        (root / "crates/a").mkdir(parents=True)
        (root / "crates/a/Cargo.toml").write_text(
            '[package]\nname = "a"\nversion = "0.3.0"\nrust-version.workspace = true\n',
            encoding="utf-8",
        )
        for binding in ("bindings/python/native", "bindings/node/native"):
            (root / binding).mkdir(parents=True)
            (root / binding / "Cargo.toml").write_text(
                f'[package]\nname = "b"\nversion = "0.3.0"\nrust-version = "{msrv}"\n',
                encoding="utf-8",
            )
        (root / "README.md").write_text(
            f"A source build needs Rust {msrv} or later and a C compiler.\n",
            encoding="utf-8",
        )

    def test_repo_msrv_metadata_passes(self) -> None:
        self.assertPasses(gate.check_msrv_metadata(gate.GateContext(root=gate.ROOT, profile="ci")))

    @planted_fault("msrv-metadata")
    def test_planted_fault_crate_msrv_mismatch_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-msrv-") as tmp:
            root = Path(tmp)
            self._seed_msrv_repo(root)
            (root / "crates/a/Cargo.toml").write_text(
                '[package]\nname = "a"\nversion = "0.3.0"\nrust-version = "1.99"\n',
                encoding="utf-8",
            )
            reason = gate.check_msrv_metadata(gate.GateContext(root=root, profile="ci"))
            reason = self.assertFails(reason)
            self.assertIn("1.99", reason)

    def test_planted_fault_binding_msrv_mismatch_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-msrv-bind-") as tmp:
            root = Path(tmp)
            self._seed_msrv_repo(root)
            (root / "bindings/python/native/Cargo.toml").write_text(
                '[package]\nname = "b"\nversion = "0.3.0"\nrust-version = "1.99"\n',
                encoding="utf-8",
            )
            reason = gate.check_msrv_metadata(gate.GateContext(root=root, profile="ci"))
            reason = self.assertFails(reason)
            self.assertIn("bindings/python/native/Cargo.toml", reason)

    def test_planted_fault_readme_msrv_mismatch_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-msrv-readme-") as tmp:
            root = Path(tmp)
            self._seed_msrv_repo(root)
            (root / "README.md").write_text(
                "A source build needs Rust 1.99 or later.\n",
                encoding="utf-8",
            )
            reason = gate.check_msrv_metadata(gate.GateContext(root=root, profile="ci"))
            reason = self.assertFails(reason)
            self.assertIn("README.md", reason)


class ReleaseManifestsTests(GateTestCase):
    def _seed_manifests(self, root: Path, version: str = "0.3.0") -> None:
        (root / "Cargo.toml").write_text(
            f'[workspace]\n[workspace.package]\nversion = "{version}"\n'
            f'[workspace.dependencies]\nweavon-core = {{ path = "crates/weavon-core", version = "={version}" }}\n',
            encoding="utf-8",
        )
        (root / "bindings/python/weavon").mkdir(parents=True)
        (root / "bindings/python/pyproject.toml").write_text(
            f'[project]\nversion = "{version}"\n',
            encoding="utf-8",
        )
        (root / "bindings/python/weavon/__init__.py").write_text(
            f'__version__ = "{version}"\n',
            encoding="utf-8",
        )
        (root / "bindings/python/native").mkdir(parents=True)
        (root / "bindings/python/native/Cargo.toml").write_text(
            f'[package]\nversion = "{version}"\n',
            encoding="utf-8",
        )
        (root / "bindings/node/native").mkdir(parents=True)
        (root / "bindings/node/package.json").write_text(
            json.dumps({"version": version}),
            encoding="utf-8",
        )
        (root / "bindings/node/native/Cargo.toml").write_text(
            f'[package]\nversion = "{version}"\n',
            encoding="utf-8",
        )
        (root / "plugins/vscode").mkdir(parents=True)
        (root / "plugins/vscode/package.json").write_text(
            json.dumps({"version": version}),
            encoding="utf-8",
        )

    def test_release_tag_reaches_the_checks_only_through_the_command_line(self) -> None:
        seen: list[str | None] = []
        fake = gate.Check("fake-check", lambda ctx: seen.append(ctx.tag) or gate.PASSED, gate.ALL_PROFILES, "fake")
        with tempfile.TemporaryDirectory(prefix="weavon-tag-env-") as tmp:
            root = Path(tmp)
            self._seed_manifests(root, "0.3.0")
            with mock.patch.dict(gate.os.environ, {"RELEASE_TAG": "vX.Y.Z", "CI": ""}):
                self.assertPasses(gate.check_release_manifests(gate.GateContext(root=root, profile="ci")))
                self.assertSkips(gate.check_release_notes(gate.GateContext(root=root, profile="ci")))
                with mock.patch.object(gate, "CHECKS", [fake]), \
                        mock.patch.dict(gate.CHECKS_BY_NAME, {"fake-check": fake}, clear=True), \
                        contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(gate.main(["--check", "fake-check"]), 0)
        self.assertEqual(seen, ["vX.Y.Z"])

    def test_repo_manifests_agree(self) -> None:
        self.assertPasses(gate.check_release_manifests(gate.GateContext(root=gate.ROOT, profile="ci")))

    @planted_fault("release-manifests")
    def test_planted_fault_tag_mismatch_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-rel-") as tmp:
            root = Path(tmp)
            self._seed_manifests(root, "0.3.0")
            reason = gate.check_release_manifests(
                gate.GateContext(root=root, profile="release", tag="v0.3.1")
            )
            reason = self.assertFails(reason)
            self.assertIn("Version mismatch".lower(), reason.lower())

    def test_planted_fault_workspace_dep_pin_mismatch_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-dep-") as tmp:
            root = Path(tmp)
            self._seed_manifests(root, "0.3.0")
            (root / "Cargo.toml").write_text(
                '[workspace]\n[workspace.package]\nversion = "0.3.0"\n'
                '[workspace.dependencies]\nweavon-core = { path = "crates/weavon-core", version = "=0.2.0" }\n',
                encoding="utf-8",
            )
            reason = gate.check_release_manifests(gate.GateContext(root=root, profile="ci"))
            reason = self.assertFails(reason)
            self.assertIn("weavon-core", reason)

    def test_planted_fault_prerelease_tag_rejected_for_stable_publish(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-pre-") as tmp:
            root = Path(tmp)
            self._seed_manifests(root, "0.3.1-rc.1")
            reason = gate.check_release_manifests(
                gate.GateContext(root=root, profile="publish", tag="v0.3.1-rc.1")
            )
            reason = self.assertFails(reason)
            self.assertIn("prerelease", reason)
            # The release profile accepts a prerelease (the Release workflow marks it).
            self.assertPasses(
                gate.check_release_manifests(gate.GateContext(root=root, profile="release", tag="v0.3.1-rc.1"))
            )

    def test_publish_dry_run_gives_the_verdict_of_the_real_publish(self) -> None:
        # The gate has no dry-run mode: the publish workflow passes the same arguments
        # for a dry run and for a real run, and only its upload steps differ.
        with self.assertRaises(SystemExit):
            with mock.patch("sys.stderr"):
                gate.main(["--profile", "publish", "--dry-run"])
        workflow = (gate.ROOT / ".github/workflows/publish.yml").read_text(encoding="utf-8")
        gate_calls = [line for line in workflow.splitlines() if "scripts/gate.py" in line]
        self.assertTrue(gate_calls)
        for line in gate_calls:
            self.assertNotIn("--dry-run", line)
        with tempfile.TemporaryDirectory(prefix="weavon-pre-dry-") as tmp:
            root = Path(tmp)
            self._seed_manifests(root, "0.3.1")
            reason = self.assertFails(
                gate.check_release_manifests(gate.GateContext(root=root, profile="publish", tag="v0.3.1-rc.1"))
            )
            self.assertIn("prerelease", reason)
            reason = self.assertFails(gate.check_release_manifests(gate.GateContext(root=root, profile="publish")))
            self.assertIn("release tag is required", reason)
            calls: list[list[str]] = []
            (root / "tools").mkdir()
            (root / "tools/verify_versions.py").write_text("", encoding="utf-8")
            with mock.patch.object(gate, "run_cmd", side_effect=lambda argv, *a, **k: calls.append(argv) or (0, "")):
                self.assertPasses(
                    gate.check_release_manifests(gate.GateContext(root=root, profile="publish", tag="v0.3.1"))
                )
            self.assertNotIn("--allow-prerelease", calls[0])


class ReleaseNotesTests(GateTestCase):
    def test_clean_notes_pass_and_write_output(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-notes-") as tmp:
            root = Path(tmp)
            (root / "CHANGELOG.md").write_text(
                "# Changelog\n\n## [0.3.1] - 2026-12-08\n\n- Fix Windows line endings.\n",
                encoding="utf-8",
            )
            notes = root / "notes.md"
            notes.write_text(
                "## Weavon 0.3.1\n\n"
                "- Write CRLF line endings for `--eol=native` on Windows.\n"
                "- Code example `assert!(ok)` stays allowed.\n",
                encoding="utf-8",
            )
            out = root / "verified.md"
            ctx = gate.GateContext(
                root=root,
                profile="release",
                tag="v0.3.1",
                notes_file=notes,
                write_notes=out,
            )
            self.assertPasses(gate.check_release_notes(ctx))
            self.assertEqual(out.read_text(encoding="utf-8"), notes.read_text(encoding="utf-8"))

    def test_planted_faults_in_release_notes_fail(self) -> None:
        bad_cases = [
            ("empty", "   \n"),
            ("marketing word", "- Blazing fast PDF conversion.\n"),
            ("internal term hardened", "- Hardened parser boundaries.\n"),
            ("internal term fidelity", "- Improved DOCX fidelity.\n"),
            ("internal term ergonomics", "- Better CLI ergonomics.\n"),
            ("internal term print-grade", "- Print-grade PDF output.\n"),
            ("stale name", "- Migrated from Randoc.\n"),
            ("exclamation mark", "- Faster conversions!\n"),
            ("em dash", "- One gate \u2014 all workflows.\n"),
            ("curly quote", "- \u201cSmart\u201d quotes.\n"),
            ("unproved claim", "- 100% parity with Pandoc.\n"),
            ("colon in a sentence", "- The reader keeps three parts: a, b and c.\n"),
            ("en dash on a wrapped line", "- Read the pages\n  1\u20132 of a file.\n"),
        ]
        for label, text in bad_cases:
            with self.subTest(case=label):
                errors = gate.validate_release_notes_text(text)
                self.assertTrue(errors, f"expected failure for {label}: {text!r}")

    @planted_fault("release-notes")
    def test_planted_fault_lightweight_git_tag_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-tag-") as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            (root / "CHANGELOG.md").write_text("## [0.3.1]\n\n- Fix bug.\n", encoding="utf-8")
            subprocess.run(["git", "add", "CHANGELOG.md"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=root, check=True)
            subprocess.run(["git", "tag", "v0.3.1"], cwd=root, check=True)
            reason = gate.check_release_notes(gate.GateContext(root=root, profile="release", tag="v0.3.1"))
            reason = self.assertFails(reason)
            self.assertIn("lightweight tag", reason)

            subprocess.run(["git", "tag", "-d", "v0.3.1"], cwd=root, check=True, stdout=subprocess.DEVNULL)
            subprocess.run(
                ["git", "tag", "-a", "v0.3.1", "-m", "- Fix Windows line endings."],
                cwd=root,
                check=True,
            )
            self.assertPasses(
                gate.check_release_notes(gate.GateContext(root=root, profile="release", tag="v0.3.1"))
            )

    def test_planted_fault_missing_changelog_section_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-cl-") as tmp:
            root = Path(tmp)
            (root / "CHANGELOG.md").write_text("## [0.3.0]\n\n- Old release.\n", encoding="utf-8")
            notes = root / "notes.md"
            notes.write_text("- Fix Windows line endings.\n", encoding="utf-8")
            reason = gate.check_release_notes(
                gate.GateContext(root=root, profile="release", tag="v0.3.1", notes_file=notes)
            )
            reason = self.assertFails(reason)
            self.assertIn("CHANGELOG.md", reason)


class ReleaseAssetsTests(GateTestCase):
    @planted_fault("release-assets")
    def test_planted_fault_changed_archive_fails(self) -> None:
        tag = "v0.3.1"
        self.assertSkips(gate.check_release_assets(gate.GateContext(profile="local", tag=tag)))
        with tempfile.TemporaryDirectory(prefix="weavon-assets-") as tmp:
            folder = Path(tmp)
            rows = []
            targets = gate.release_checksums.release_targets(gate.ROOT / ".github/workflows/release.yml")
            for name in sorted(gate.release_checksums.expected_assets(tag, targets)):
                (folder / name).write_bytes(name.encode())
                row = f"{gate.release_checksums.digest_of(folder / name)}  {name}\n"
                (folder / f"{name}.sha256").write_text(row, encoding="utf-8")
                rows.append(row)
            (folder / "SHA256SUMS.txt").write_text("".join(rows), encoding="utf-8")
            ctx = gate.GateContext(profile="release-assets", tag=tag, assets=folder)
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertPasses(gate.check_release_assets(ctx))
                with (folder / f"weavon-{tag}-x86_64-pc-windows-msvc.zip").open("ab") as stream:
                    stream.write(b"x")
                self.assertIn("x86_64-pc-windows-msvc.zip", self.assertFails(gate.check_release_assets(ctx)))


class LinuxPackageGateTests(GateTestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory(prefix="weavon-linux-packages-")
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)
        version = gate.workspace_version(gate.ROOT)
        (self.folder / "weavon.deb").write_bytes(test_linux_packages.make_deb(version=f"{version}-1"))
        (self.folder / "weavon.rpm").write_bytes(test_linux_packages.make_rpm(version=version))
        self.ctx = gate.GateContext(profile="linux-packages", assets=self.folder)

    @planted_fault("linux-package-files")
    def test_planted_fault_rpm_with_a_different_licence_fails(self) -> None:
        self.assertSkips(gate.check_linux_package_files(gate.GateContext(profile="linux-packages")))
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertPasses(gate.check_linux_package_files(self.ctx))
            rpm = test_linux_packages.make_rpm(version=gate.workspace_version(gate.ROOT), licence="MIT")
            (self.folder / "weavon.rpm").write_bytes(rpm)
            reason = self.assertFails(gate.check_linux_package_files(self.ctx))
        self.assertEqual(reason, "1 problems, the first is weavon.rpm: the licence is 'MIT', expected 'MIT OR Apache-2.0'")

    @planted_fault("linux-package-install")
    def test_planted_fault_install_check_failing_in_one_container_fails(self) -> None:
        self.assertSkips(gate.check_linux_package_install(gate.GateContext(profile="linux-packages")))
        install = gate.CHECKS_BY_NAME["linux-package-install"]
        with mock.patch.object(gate.shutil, "which", return_value=None), mock.patch.dict(gate.os.environ, {"CI": ""}):
            self.assertEqual(self.assertFails(gate.evaluate(install, self.ctx)), "did not run: needs docker")
        calls: list[list[str]] = []

        def docker(argv: list[str], ctx: gate.GateContext) -> tuple[int, str]:
            calls.append(argv)
            return (1 if "fedora:latest" in argv else 0), ""

        with mock.patch.object(gate.shutil, "which", return_value="/usr/bin/docker"), \
                mock.patch.object(gate, "run_cmd", side_effect=docker), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            reason = self.assertFails(gate.check_linux_package_install(self.ctx))
        self.assertEqual(reason, "install-check.sh failed in Fedora (fedora:latest, exit 1)")
        passed = len(gate.LINUX_PACKAGE_SYSTEMS) - 1
        self.assertIn(f"{passed} of {len(gate.LINUX_PACKAGE_SYSTEMS)} clean containers on this machine installed the packages", out.getvalue())
        self.assertIn("(containers, not clean VMs)", out.getvalue())
        images = {argv[argv.index("sh") - 1]: argv[-2:] for argv in calls}
        version = gate.workspace_version(gate.ROOT)
        self.assertEqual(images, {
            "debian:stable": ["/check/weavon.deb", version],
            "ubuntu:26.04": ["/check/weavon.deb", version],
            "fedora:latest": ["/check/weavon.rpm", version],
        })


class ChangelogTests(GateTestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory(prefix="weavon-changelog-")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / "changelog.d").mkdir()
        self.write_unreleased("")

    def write_unreleased(self, lines: str) -> None:
        (self.root / "CHANGELOG.md").write_text(
            f"# Changelog\n\n## [Unreleased]\n\n{lines}## [0.3.0] - 2026-12-07\n\n- Old.\n", encoding="utf-8"
        )

    def git(self, *argv: str) -> None:
        subprocess.run(["git", *argv], cwd=self.root, check=True, stdout=subprocess.DEVNULL)

    def commit_and_check_as_pull_request(self) -> gate.Result:
        self.git("add", "-A")
        self.git("-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "-q", "-m", "change")
        with mock.patch.dict(os.environ, {"GITHUB_BASE_REF": "main"}):
            return gate.check_changelog_fragments(gate.GateContext(root=self.root, profile="ci"))

    def start_pull_request(self) -> None:
        self.git("init", "-q")
        self.git("add", "-A")
        self.git("-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "-q", "-m", "base")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

    @planted_fault("changelog-fragments")
    def test_planted_fault_pull_request_edit_of_unreleased_fails(self) -> None:
        self.start_pull_request()
        self.write_unreleased("### Fixed\n\n- Direct line.\n\n")
        self.assertIn("[Unreleased]", self.assertFails(self.commit_and_check_as_pull_request()))

    def test_pull_request_with_a_fragment_passes(self) -> None:
        self.start_pull_request()
        (self.root / "changelog.d/org.md").write_text("### Fixed\n\n- Org entry.\n", encoding="utf-8")
        self.assertPasses(self.commit_and_check_as_pull_request())

    def test_push_to_main_skips_the_diff_test(self) -> None:
        self.write_unreleased("### Fixed\n\n- Direct line.\n\n")
        with mock.patch.dict(os.environ):
            os.environ.pop("GITHUB_BASE_REF", None)
            self.assertPasses(gate.check_changelog_fragments(gate.GateContext(root=self.root, profile="ci")))

    @planted_fault("changelog-fragments")
    def test_planted_fault_malformed_fragment_fails(self) -> None:
        (self.root / "changelog.d/bad.md").write_text("- No heading.\n", encoding="utf-8")
        with mock.patch.dict(os.environ):
            os.environ.pop("GITHUB_BASE_REF", None)
            reason = self.assertFails(gate.check_changelog_fragments(gate.GateContext(root=self.root)))
        self.assertIn("changelog.d/bad.md", reason)

    @planted_fault("changelog-released")
    def test_planted_fault_fragment_left_at_release_fails(self) -> None:
        ctx = gate.GateContext(root=self.root, profile="release")
        self.assertPasses(gate.check_changelog_released(ctx))
        (self.root / "changelog.d/org.md").write_text("### Fixed\n\n- Org entry.\n", encoding="utf-8")
        self.assertIn("join.py --release", self.assertFails(gate.check_changelog_released(ctx)))


class DocsOnlyPullRequestTests(GateTestCase):
    RUST_CHECKS = {"rust-clippy", "rust-doc", "c-abi-build", "rust-tests", "trust-check-cost", "install-ps1", "c-abi-rpath"}

    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory(prefix="weavon-docs-only-")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        for name in ("docs/guide.md", "README.md", "crates/a/src/lib.rs"):
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            (self.root / name).write_text("base\n", encoding="utf-8")
        self.git("init", "-q")
        self.commit("base")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

    def git(self, *argv: str) -> None:
        subprocess.run(["git", *argv], cwd=self.root, check=True, stdout=subprocess.DEVNULL)

    def commit(self, message: str) -> None:
        self.git("add", "-A")
        self.git("-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "-q", "-m", message)

    def change(self, *names: str) -> None:
        for name in names:
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            (self.root / name).write_text("change\n", encoding="utf-8")
        self.commit("change")

    def not_applicable(self, profile: str = "platform", event: str = "pull_request") -> set[str]:
        ctx = gate.GateContext(root=self.root, profile=profile)
        with mock.patch.dict(os.environ, {"GITHUB_EVENT_NAME": event}):
            return {check.name for check in gate.CHECKS if check.not_for and check.not_for(ctx)}

    def test_ci_uses_both_sides_of_a_rename_and_defaults_to_all_jobs(self) -> None:
        with contextlib.chdir(self.root):
            self.change("docs/guide.md")
            self.assertFalse(ci_changes.run_rust_jobs("pull_request", "origin/main", "HEAD"))
            for event in ("push", "workflow_dispatch", "merge_group"):
                self.assertTrue(ci_changes.run_rust_jobs(event, "origin/main", "HEAD"))
            self.assertTrue(ci_changes.run_rust_jobs("pull_request", "HEAD", "HEAD"))
            self.assertTrue(ci_changes.run_rust_jobs("pull_request", "missing", "HEAD"))
            self.git("mv", "crates/a/src/lib.rs", "docs/example.md")
            self.commit("rename")
            self.assertTrue(ci_changes.run_rust_jobs("pull_request", "origin/main", "HEAD"))

    def test_a_docs_and_site_pull_request_does_not_run_the_platform_rust_checks(self) -> None:
        self.change("docs/guide.md", "site/index.html", "changelog.d/fix.md")
        self.assertEqual(self.not_applicable(), self.RUST_CHECKS)
        with mock.patch.dict(os.environ, {"WEAVON_FULL_PLATFORM": "1"}):
            self.assertEqual(self.not_applicable(), set())

    def test_a_change_outside_the_docs_folders_runs_each_platform_check(self) -> None:
        for name in ("README.md", "crates/a/src/lib.rs", "docs-not/a.md"):
            with self.subTest(name=name):
                self.change("docs/guide.md", name)
                self.assertEqual(self.not_applicable(), set())

    def test_an_uncommitted_file_outside_the_docs_folders_counts(self) -> None:
        self.change("docs/guide.md")
        (self.root / "crates/a/src/new.rs").write_text("new\n", encoding="utf-8")
        self.assertEqual(self.not_applicable(), set())

    def test_a_push_and_the_ci_profile_run_each_check(self) -> None:
        self.change("docs/guide.md")
        self.assertEqual(self.not_applicable(event="push"), set())
        self.assertEqual(self.not_applicable(profile="ci"), set())

    def test_no_merge_base_runs_each_check(self) -> None:
        self.change("docs/guide.md")
        self.git("update-ref", "-d", "refs/remotes/origin/main")
        self.assertEqual(self.not_applicable(), set())


class FactsAndOracleStampsTests(GateTestCase):
    def test_facts_check_fails_when_missing_in_release_profile(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-facts-missing-") as tmp:
            root = Path(tmp)
            check = gate.CHECKS_BY_NAME["facts-check"]
            with mock.patch.dict(gate.os.environ, {"CI": ""}):
                for profile in ("release", "publish"):
                    reason = self.assertFails(gate.evaluate(check, gate.GateContext(root=root, profile=profile)))
                    self.assertIn("did not run: tools/site/check_facts.py is missing", reason)
                reason = self.assertSkips(gate.evaluate(check, gate.GateContext(root=root, profile="local")))
                self.assertIn("check_facts.py", reason)

    def test_quick_profile_runs_the_facts_check(self) -> None:
        self.assertIn(gate.CHECKS_BY_NAME["facts-check"], gate.checks_for_profile("quick"))

    @planted_fault("facts-check")
    def test_facts_check_fails_when_seeded_script_exits_nonzero(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-facts-fail-") as tmp:
            root = Path(tmp)
            script = root / "tools/site/check_facts.py"
            script.parent.mkdir(parents=True)
            script.write_text("import sys; sys.exit(1)\n", encoding="utf-8")
            reason = gate.check_facts(gate.GateContext(root=root, profile="ci"))
            reason = self.assertFails(reason)
            self.assertIn("failed", reason)

    @planted_fault("record-labels")
    def test_record_labels_fails_when_a_record_check_fails_or_does_not_run(self) -> None:
        ctx = gate.GateContext(root=gate.ROOT, profile="quick")
        with mock.patch.object(gate, "run_cmd", return_value=(101, "spec/x.json has an old label\nFAILED\n")):
            self.assertIn("failed", self.assertFails(gate.check_record_labels(ctx)))
        fewer = f"test result: ok. {gate.RECORD_TEST_COUNT - 1} passed; 0 failed\n"
        with mock.patch.object(gate, "run_cmd", return_value=(0, fewer)):
            self.assertIn("did not all run", self.assertFails(gate.check_record_labels(ctx)))
        every = f"test result: ok. {gate.RECORD_TEST_COUNT} passed; 0 failed\n"
        with mock.patch.object(gate, "run_cmd", return_value=(0, every)):
            self.assertEqual(gate.check_record_labels(ctx), gate.PASSED)

    @planted_fault("oracle-stamps")
    def test_oracle_stamps_fails_when_test_missing_or_failing(self) -> None:
        ctx = gate.GateContext(root=gate.ROOT, profile="release")
        with mock.patch.object(gate, "run_cmd", return_value=(0, "test result: ok. 0 passed; 0 failed\n")):
            reason = gate.check_oracle_stamps(ctx)
            reason = self.assertFails(reason)
            self.assertIn("did not run", reason)
        with mock.patch.object(gate, "run_cmd", return_value=(101, "FAILED\n")):
            reason = gate.check_oracle_stamps(ctx)
            reason = self.assertFails(reason)
            self.assertIn("failed", reason)
        with mock.patch.object(
            gate,
            "run_cmd",
            side_effect=[
                (0, "test result: ok. 1 passed; 0 failed\n"),
                (101, "These records name an oracle other than the declared pandoc 3.14\n"),
            ],
        ):
            reason = gate.check_oracle_stamps(ctx)
            reason = self.assertFails(reason)
            self.assertIn("every_stored_record_names_the_declared_oracle", reason)
        with mock.patch.object(
            gate,
            "run_cmd",
            side_effect=[
                (0, "test result: ok. 1 passed; 0 failed\n"),
                (0, "test result: ok. 1 passed; 0 failed\n"),
                (101, "stored result files were recorded by an oracle other than the declared pandoc 3.14\n"),
            ],
        ):
            reason = gate.check_oracle_stamps(ctx)
            reason = self.assertFails(reason)
            self.assertIn("conformance", reason)
        with mock.patch.object(
            gate,
            "run_cmd",
            side_effect=[
                (0, "test result: ok. 1 passed; 0 failed\n"),
                (0, "test result: ok. 1 passed; 0 failed\n"),
                (0, "test result: ok. 1 passed; 0 failed\n"),
            ],
        ):
            self.assertPasses(gate.check_oracle_stamps(ctx))


class CargoDenyAndAuditTests(GateTestCase):
    def test_deny_toml_forbids_copyleft_and_checks_all_sections(self) -> None:
        data = tomllib.loads((gate.ROOT / "deny.toml").read_text(encoding="utf-8"))
        for section in ("advisories", "licenses", "bans", "sources"):
            self.assertIn(section, data)
        allowed = set(data["licenses"]["allow"])
        for copyleft in ("GPL-2.0-only", "GPL-3.0-only", "LGPL-2.1-only", "AGPL-3.0-only", "MPL-2.0"):
            self.assertNotIn(copyleft, allowed)
        self.assertEqual(data["sources"]["unknown-registry"], "deny")
        self.assertEqual(data["sources"]["unknown-git"], "deny")
        self.assertEqual(data["bans"]["wildcards"], "deny")

    def test_missing_cargo_deny_or_audit_fails_in_ci_and_release(self) -> None:
        for name in ("cargo-deny", "cargo-audit"):
            check = gate.CHECKS_BY_NAME[name]
            with mock.patch.object(shutil, "which", return_value=None), mock.patch.dict(gate.os.environ, {"CI": ""}):
                for profile in ("ci", "release", "publish", "security"):
                    with self.subTest(check=name, profile=profile):
                        reason = self.assertFails(gate.evaluate(check, gate.GateContext(root=gate.ROOT, profile=profile)))
                        self.assertIn("did not run", reason)
                with self.subTest(check=name, profile="local"):
                    self.assertSkips(gate.evaluate(check, gate.GateContext(root=gate.ROOT, profile="local")))

    def test_installed_tool_with_another_version_does_not_pass(self) -> None:
        for name in gate.PINNED_TOOLS:
            with self.subTest(tool=name), mock.patch.object(shutil, "which", return_value="/bin/tool"), \
                    mock.patch.object(gate, "run_cmd", return_value=(0, f"{name} 0.1.0\n")) as run, \
                    mock.patch.dict(gate.os.environ, {"CI": ""}):
                check = gate.CHECKS_BY_NAME[name]
                reason = self.assertSkips(gate.evaluate(check, gate.GateContext(root=gate.ROOT, profile="local")))
                self.assertIn(f"{name} 0.1.0 is installed, the gate pins {gate.PINNED_TOOLS[name]}", reason)
                self.assertEqual(run.call_count, 1)
                reason = self.assertFails(gate.evaluate(check, gate.GateContext(root=gate.ROOT, profile="ci")))
                self.assertIn("did not run", reason)

    @planted_fault("cargo-deny")
    def test_cargo_deny_rejects_seeded_copyleft_licence(self) -> None:
        if shutil.which("cargo-deny") is None:
            self.skipTest("cargo-deny is not installed locally; runs in CI")
        with tempfile.TemporaryDirectory(prefix="weavon-deny-seed-") as tmp:
            root = Path(tmp)
            (root / "src").mkdir()
            (root / "src/lib.rs").write_text("pub fn x() {}\n", encoding="utf-8")
            (root / "Cargo.toml").write_text(
                '[package]\nname = "seeded-gpl"\nversion = "0.1.0"\nedition = "2021"\nlicense = "GPL-3.0-only"\n',
                encoding="utf-8",
            )
            shutil.copy2(gate.ROOT / "deny.toml", root / "deny.toml")
            proc = subprocess.run(
                [
                    "cargo",
                    "deny",
                    "--offline",
                    "--manifest-path",
                    str(root / "Cargo.toml"),
                    "check",
                    "licenses",
                ],
                cwd=root,
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(proc.returncode, 0, f"expected GPL-3.0-only to fail cargo-deny: {proc.stdout}\n{proc.stderr}")



class CargoSemverChecksTests(GateTestCase):
    CHECK = gate.CHECKS_BY_NAME["cargo-semver-checks"]
    VERSION = gate.PINNED_TOOLS["cargo-semver-checks"]

    def _run(self, exit_code: int) -> tuple[gate.Result, list[str]]:
        answers = [(0, f"cargo-semver-checks {self.VERSION}\n"), (exit_code, "")]
        with mock.patch.object(shutil, "which", return_value="/bin/cargo-semver-checks"), \
                mock.patch.object(gate, "run_cmd", side_effect=answers) as run, \
                mock.patch.dict(gate.os.environ, {"CI": ""}):
            result = gate.evaluate(self.CHECK, gate.GateContext(root=gate.ROOT, profile="local"))
        self.assertEqual(run.call_args_list[0].args[0], ["/bin/cargo-semver-checks", "semver-checks", "--version"])
        self.assertEqual(run.call_count, 2)
        return result, run.call_args_list[1].args[0]

    def test_one_run_checks_the_four_crates_against_their_release(self) -> None:
        result, argv = self._run(0)
        self.assertPasses(result)
        self.assertEqual(argv[:3], ["cargo", "semver-checks", "check-release"])
        packages = [argv[i + 1] for i, arg in enumerate(argv) if arg == "--package"]
        self.assertEqual(packages, ["weavon", "weavon-ast", "weavon-core", "weavon-c"])
        self.assertEqual(argv[argv.index("--baseline-version") + 1], "0.3.1")
        self.assertEqual(argv[argv.index("--release-type") + 1], "minor")

    def test_baseline_is_a_published_release_of_the_current_release_line(self) -> None:
        changelog = (gate.ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
        self.assertIn(f"\n## [{gate.SEMVER_BASELINE}] - ", changelog)
        workspace = tomllib.loads((gate.ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        version = workspace["workspace"]["package"]["version"]
        self.assertEqual(version.split(".")[:2], gate.SEMVER_BASELINE.split(".")[:2], "a new release line needs a new baseline")
        for crate in gate.SEMVER_CRATES:
            with self.subTest(crate=crate):
                manifest = tomllib.loads((gate.ROOT / "crates" / crate / "Cargo.toml").read_text(encoding="utf-8"))
                self.assertEqual(manifest["package"]["name"], crate)
                self.assertNotEqual(manifest["package"].get("publish"), False)

    @planted_fault("cargo-semver-checks")
    def test_breaking_change_or_unfinished_run_fails(self) -> None:
        reason = self.assertFails(self._run(100)[0])
        self.assertIn("breaking API changes", reason)
        reason = self.assertFails(self._run(101)[0])
        self.assertIn("did not complete (exit 101)", reason)

    def test_missing_tool_skips_locally_and_fails_in_strict_runs(self) -> None:
        with mock.patch.object(shutil, "which", return_value=None), mock.patch.dict(gate.os.environ, {"CI": ""}):
            reason = self.assertSkips(gate.evaluate(self.CHECK, gate.GateContext(root=gate.ROOT, profile="local")))
            self.assertIn(f"cargo install cargo-semver-checks --version {self.VERSION} --locked", reason)
            strict = [gate.GateContext(root=gate.ROOT, profile="local", require_tools=True)]
            strict += [gate.GateContext(root=gate.ROOT, profile=profile) for profile in ("semver", "release", "publish")]
            for ctx in strict:
                with self.subTest(profile=ctx.profile, require_tools=ctx.require_tools):
                    self.assertIn("did not run", self.assertFails(gate.evaluate(self.CHECK, ctx)))
        with mock.patch.object(shutil, "which", return_value=None), mock.patch.dict(gate.os.environ, {"CI": "true"}):
            self.assertFails(gate.evaluate(self.CHECK, gate.GateContext(root=gate.ROOT, profile="local")))


class SiteAssetsAndSizeLedgerTests(GateTestCase):
    @planted_fault("site-assets", "site-wasm")
    def test_site_assets_rejects_bad_cname_and_bad_wasm(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-site-") as tmp:
            root = Path(tmp)
            (root / "site/wasm").mkdir(parents=True)
            (root / "site/CNAME").write_text("wrong.example\n", encoding="utf-8")
            reason = gate.check_site_assets(gate.GateContext(root=root, profile="pages"))
            reason = self.assertFails(reason)
            self.assertIn("CNAME", reason)

            (root / "site/CNAME").write_text("weavon.org\n", encoding="utf-8")
            (root / "site/install.sh").write_text("#!/bin/sh\n# https://weavon.org\n", encoding="utf-8")
            (root / "site/install.ps1").write_text("# https://weavon.org\n", encoding="utf-8")
            (root / "site/wasm/weavon_wasm.wasm").write_bytes(b"NOPE")
            reason = gate.check_site_wasm(gate.GateContext(root=root, profile="pages"))
            reason = self.assertFails(reason)
            self.assertIn("WebAssembly", reason)

    def test_issues_tidy_fails_on_seeded_unmoved_closed_row(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-issues-") as tmp:
            issues = Path(tmp) / "ISSUES.md"
            issues.write_text(
                "# Issues\n\n## Open divergences\n\n"
                "| ID | Area | Summary | State |\n"
                "| --- | --- | --- | --- |\n"
                "| I-TEST-01 | Test | Demo | Closed. |\n",
                encoding="utf-8",
            )
            proc = subprocess.run(
                [sys.executable, "-B", str(gate.ROOT / "tools/issues_tidy.py"), "--check", str(issues)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 1)

    @planted_fault("cargo-features")
    def test_cargo_features_fails_on_missing_feature_or_server_lua_leak(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-feat-") as tmp:
            root = Path(tmp)
            manifest = root / "crates/weavon/Cargo.toml"
            manifest.parent.mkdir(parents=True)
            manifest.write_text('[package]\nname = "weavon"\n[features]\nformat-markdown = []\n', encoding="utf-8")
            reason = gate.check_cargo_features(gate.GateContext(root=root, profile="ci"))
            reason = self.assertFails(reason)
            self.assertIn("missing expected features", reason)

        with mock.patch.object(
            gate,
            "run_cmd",
            side_effect=[(0, "")] * (len(gate.EXPECTED_WEAVON_FEATURES) + 4)
            + [(0, "weavon-cli v0.3.0\n└── weavon-lua v0.3.0\n")],
        ):
            reason = gate.check_cargo_features(gate.GateContext(root=gate.ROOT, profile="ci"))
            reason = self.assertFails(reason)
            self.assertIn("weavon-lua", reason)

    @planted_fault("cargo-features")
    def test_cargo_features_runs_the_pdf_edit_tests_of_the_cli(self) -> None:
        cli = tomllib.loads((gate.ROOT / "crates/weavon-cli/Cargo.toml").read_text(encoding="utf-8"))
        self.assertIn("pdf-edit", cli["features"])
        self.assertTrue((gate.ROOT / "crates/weavon-cli/tests/pdf_ops.rs").is_file())
        pdf_edit = "cargo test --locked -p weavon-cli --features pdf-edit --test pdf_ops"
        with mock.patch.object(gate, "run_cmd", side_effect=lambda argv, *_, **__: (101 if " ".join(argv) == pdf_edit else 0, "")):
            reason = self.assertFails(gate.check_cargo_features(gate.GateContext(root=gate.ROOT, profile="ci")))
        self.assertIn(f"feature check failed: {pdf_edit} (exit 101)", reason)

    @planted_fault("packaging-scratch")
    def test_packaging_scratch_fails_on_a_runtime_image_that_is_not_scratch(self) -> None:
        check = gate.CHECKS_BY_NAME["packaging-scratch"]
        with tempfile.TemporaryDirectory(prefix="weavon-scratch-") as tmp:
            root = Path(tmp)
            shutil.copytree(gate.ROOT / "packaging", root / "packaging", ignore=shutil.ignore_patterns("__pycache__"))
            (root / ".github/workflows").mkdir(parents=True)
            shutil.copy2(gate.ROOT / ".github/workflows/release.yml", root / ".github/workflows/release.yml")
            dockerfile = (gate.ROOT / "Dockerfile").read_text(encoding="utf-8")
            (root / "Dockerfile").write_text(dockerfile, encoding="utf-8")
            self.assertPasses(check.run(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
            (root / "Dockerfile").write_text(dockerfile.replace("\nFROM scratch\n", "\nFROM debian:12-slim\n"), encoding="utf-8")
            reason = self.assertFails(check.run(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
            self.assertIn("exit code 1", reason)
            self.assertIn("the final stage starts FROM debian:12-slim, not FROM scratch", (root / "log").read_text(encoding="utf-8"))

    @planted_fault("proof-receipts")
    def test_proof_receipts_fails_on_a_receipt_that_fails_the_check(self) -> None:
        check = gate.CHECKS_BY_NAME["proof-receipts"]
        with tempfile.TemporaryDirectory(prefix="weavon-proof-") as tmp:
            root = Path(tmp)
            self.assertPasses(check.run(gate.GateContext(root=gate.ROOT, profile="ci", log_path=root / "log")))
            script = root / "tools/site/collect_proof.py"
            script.parent.mkdir(parents=True)
            script.write_text("import sys\nprint('fail eval-shield.json: stale')\nsys.exit(1)\n", encoding="utf-8")
            reason = self.assertFails(check.run(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
            self.assertIn("exit code 1", reason)

    @planted_fault("docs-fmt")
    def test_docs_fmt_fails_on_unformatted_canonical_doc(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-docfmt-") as tmp:
            root = Path(tmp)
            (root / "SECURITY.md").write_text("# Security\n", encoding="utf-8")
            fake_bin = root / "weavon"
            fake_bin.write_bytes(b"")
            with mock.patch.object(gate, "run_cmd", return_value=(1, "SECURITY.md needs formatting\n")):
                reason = gate.check_docs_fmt(gate.GateContext(root=root, profile="ci", binary=fake_bin))
                reason = self.assertFails(reason)
                self.assertIn("weavon fmt --check failed", reason)

    @planted_fault("site-build")
    def test_site_build_fails_on_stale_generated_file(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-site-stale-") as tmp:
            root = Path(tmp)
            script = root / "tools/site/build_site.py"
            script.parent.mkdir(parents=True)
            script.write_text("import sys\nprint('stale: site/index.html')\nsys.exit(1)\n", encoding="utf-8")
            check = gate.CHECKS_BY_NAME["site-build"]
            reason = check.run(gate.GateContext(root=root, profile="ci"))
            reason = self.assertFails(reason)
            self.assertIn("exit code 1", reason)

    @planted_fault("dashboard-data")
    def test_dashboard_data_fails_on_a_summary_count_that_differs_from_the_rows(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-dashboard-") as tmp:
            root = Path(tmp)
            for rel in ("tools/site/check_dashboard.py", "site/data/latest.json", "site/data/dashboard.schema.json"):
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(gate.ROOT / rel, root / rel)
            check = gate.CHECKS_BY_NAME["dashboard-data"]
            ctx = gate.GateContext(root=root, profile="dashboard", log_path=root / "log")
            self.assertPasses(check.run(ctx))
            latest = root / "site/data/latest.json"
            report = json.loads(latest.read_text(encoding="utf-8"))
            report["summary"]["options"]["total"] += 1
            latest.write_text(json.dumps(report), encoding="utf-8")
            reason = self.assertFails(check.run(ctx))
            log = (root / "log").read_text(encoding="utf-8")
        self.assertIn("exit code 1", reason)
        self.assertIn("$.summary.options.total", log)

    @planted_fault("roundtrip")
    def test_roundtrip_fails_when_a_score_is_lower_than_the_baseline(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-roundtrip-") as tmp:
            root = Path(tmp)
            for rel in ("tools/roundtrip/run.py", "tools/roundtrip/corpus.py", "tools/tool_missing.py"):
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(gate.ROOT / rel, root / rel)
            (root / "tools/roundtrip/files.txt").write_text("markdown doc.md\n", encoding="utf-8")
            (root / "doc.md").write_text("# Title\n", encoding="utf-8")
            baseline = {"summary": {"markdown": {"files": 1, "errors": 0, "text": 100.0, "structure": 100.0}}}
            (root / "benchmarks/roundtrip").mkdir(parents=True)
            (root / "benchmarks/roundtrip/baseline.json").write_text(json.dumps(baseline), encoding="utf-8")
            check = gate.CHECKS_BY_NAME["roundtrip"]
            ctx = gate.GateContext(root=root, profile="dashboard", log_path=root / "log")
            env = {key: value for key, value in os.environ.items() if key not in {"WEAVON_BIN", "CARGO_TARGET_DIR"}}
            with mock.patch.dict(os.environ, env, clear=True):
                self.assertIs(check.run(ctx).status, gate.Status.SKIP)
            weavon = gate.repo_paths.cargo_binary("weavon", "release", root=root, env_value="")
            weavon.parent.mkdir(parents=True)
            weavon.write_text('#!/bin/sh\n[ "$1" = --version ] && echo "weavon 0" && exit 0\nexit 3\n', encoding="utf-8")
            weavon.chmod(0o755)
            with mock.patch.dict(os.environ, env, clear=True):
                reason = self.assertFails(check.run(ctx))
            log = (root / "log").read_text(encoding="utf-8")
            weavon.rename(root / "weavon")
            with mock.patch.dict(os.environ, env | {"WEAVON_BIN": str(root / "weavon")}, clear=True):
                self.assertFails(check.run(ctx))
            env_log = (root / "log").read_text(encoding="utf-8")
        self.assertIn("exit code 1", reason)
        self.assertIn("markdown: the text score 0.0 is lower than the baseline 100.0", log)
        self.assertGreater(env_log.count("markdown: the text score 0.0"), 1)

    @planted_fault("site-recorded")
    def test_site_recorded_fails_on_an_unrecorded_result_file(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-site-unrecorded-") as tmp:
            root = Path(tmp)
            script = root / "tools/site/build_site.py"
            script.parent.mkdir(parents=True)
            script.write_text(
                "import sys\nsys.exit(1 if '--require-recorded' in sys.argv else 0)\n",
                encoding="utf-8",
            )
            check = gate.CHECKS_BY_NAME["site-recorded"]
            reason = self.assertFails(check.run(gate.GateContext(root=root, profile="release")))
            self.assertIn("exit code 1", reason)

    @planted_fault("asciidoc-grid")
    def test_asciidoc_grid_fails_on_a_new_failing_cell(self) -> None:
        binary = (gate.ROOT / "README.md", None)
        with mock.patch.object(shutil, "which", return_value="/usr/bin/ruby"), \
                mock.patch.object(gate, "ensure_weavon_binary", return_value=binary), \
                mock.patch.object(gate, "run_cmd", return_value=(1, "")):
            reason = self.assertFails(gate.check_asciidoc_grid(gate.GateContext(profile="ci")))
        self.assertIn("grid.py failed", reason)
        with mock.patch.object(shutil, "which", return_value=None):
            self.assertIn("ruby", self.assertSkips(gate.check_asciidoc_grid(gate.GateContext(profile="local"))))

    @planted_fault("nix-sandbox-tests")
    def test_nix_sandbox_tests_fail_when_the_nix_build_fails(self) -> None:
        calls: list[list[str]] = []

        def nix_build(argv, ctx, **kwargs):
            calls.append(argv)
            return 1, ""

        with mock.patch.object(shutil, "which", return_value="/nix/var/nix/profiles/default/bin/nix-build"), \
                mock.patch.object(gate, "run_cmd", side_effect=nix_build):
            reason = self.assertFails(gate.check_nix_sandbox_tests(gate.GateContext(profile="nix")))
        self.assertEqual(calls, [["nix-build", "tools/nix", "--no-out-link"]])
        self.assertIn("nix-build", reason)
        with mock.patch.object(shutil, "which", return_value=None):
            self.assertIn("nix-build", self.assertSkips(gate.check_nix_sandbox_tests(gate.GateContext(profile="local"))))

    @planted_fault("install-ps1")
    def test_install_ps1_fails_when_the_install_test_fails(self) -> None:
        binary = (gate.ROOT / "README.md", None)
        with mock.patch.object(gate, "ensure_weavon_binary", return_value=binary), \
                mock.patch.object(gate, "run_cmd", return_value=(1, "")) as run_cmd:
            reason = self.assertFails(gate.check_install_ps1(gate.GateContext(profile="platform")))
        argv = run_cmd.call_args.args[0]
        patterns = [argv[i + 1] for i, arg in enumerate(argv) if arg == "-k"]
        for name in ("InstallPs1Test", "InstallPs1PandocTest", "ReadmeArchiveCheckTest"):
            self.assertTrue(any(pattern in name for pattern in patterns), name)
        self.assertIn("install.ps1 install test or README archive check failed", reason)

    @planted_fault("repo-hygiene")
    def test_repo_hygiene_fails_on_a_finding(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-hygiene-") as tmp:
            root = Path(tmp)
            script = root / "tools/check_repo_hygiene.py"
            script.parent.mkdir(parents=True)
            script.write_text("import sys\nprint('[local-paths] a.md:1')\nsys.exit(1)\n", encoding="utf-8")
            check = gate.CHECKS_BY_NAME["repo-hygiene"]
            reason = self.assertFails(check.run(gate.GateContext(root=root, profile="ci")))
            self.assertIn("exit code 1", reason)

    @planted_fault("adr-records", "adr-crates")
    def test_adr_checks_fail_when_the_script_fails(self) -> None:
        for name, rel in (("adr-records", "tools/check_adrs.py"), ("adr-crates", "tools/adr/check_crates.py")):
            with self.subTest(name), tempfile.TemporaryDirectory(prefix="weavon-adr-") as tmp:
                root = Path(tmp)
                script = root / rel
                script.parent.mkdir(parents=True)
                script.write_text("import sys\nprint('row missing', file=sys.stderr)\nsys.exit(1)\n", encoding="utf-8")
                reason = self.assertFails(gate.CHECKS_BY_NAME[name].run(gate.GateContext(root=root, profile="ci")))
                self.assertIn(f"exit code 1 of {gate.PYTHON} -B {rel}", reason)

    @planted_fault("pdf-epub-compliance", "visual-gate")
    def test_validation_checks_fail_on_a_failed_conversion_and_skip_with_no_checker(self) -> None:
        tools = ("validate/corpus.py", "validate/verapdf_check.py", "validate/visual_gate.py", "tool_missing.py", "paths.py")
        python = f'"{sys.executable}" -c pass'
        present = {name: python for name in ("VERAPDF", "EPUBCHECK", "PDFTOPPM", "PDFTOTEXT")}
        for name, script in (("pdf-epub-compliance", "verapdf_check.py"), ("visual-gate", "visual_gate.py")):
            with self.subTest(name), tempfile.TemporaryDirectory(prefix="weavon-validate-") as tmp:
                root = Path(tmp)
                for rel in tools:
                    (root / "tools" / rel).parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(gate.ROOT / "tools" / rel, root / "tools" / rel)
                output = {"id": "a-md.pdf", "kind": "pdf", "input": "a.md", "args": [], "standards": [], "reference": None, "exit": 3, "converted": False, "diagnostics": [], "stderr": ""}
                (root / "bench/validate").mkdir(parents=True)
                (root / "bench/validate/manifest.json").write_text(json.dumps({"outputs": [output]}), encoding="utf-8")
                check = gate.CHECKS_BY_NAME[name]
                with mock.patch.dict(os.environ, present):
                    reason = self.assertFails(check.run(gate.GateContext(root=root, profile="validate", log_path=root / "log")))
                self.assertIn(f"exit code 1 of {gate.PYTHON} -B tools/validate/{script}", reason)
                self.assertIn("a-md.pdf: conversion failed (exit 3)", (root / "log").read_text(encoding="utf-8"))
                with mock.patch.dict(os.environ, {**present, "VERAPDF": "no-such-checker", "PDFTOPPM": "no-such-checker"}):
                    self.assertIn("missing tool", self.assertSkips(check.run(gate.GateContext(root=root, profile="validate", log_path=root / "log"))))

    @planted_fault("pdf-epub-compliance")
    def test_compliance_check_fails_only_on_a_broken_claimed_standard(self) -> None:
        verapdf = (
            "import json, sys\n"
            "args = sys.argv[1:]\n"
            "if args == ['--version']:\n"
            "    print('veraPDF test-build'); sys.exit(0)\n"
            "flavour = args[args.index('--flavour') + 1]\n"
            "jobs = [{'itemDetails': {'name': name}, 'validationResult': [{'jobEndStatus': 'normal', 'compliant': flavour != 'ua1',\n"
            "         'details': {'ruleSummaries': [] if flavour != 'ua1' else [{'clause': '7.1', 'testNumber': 3, 'status': 'failed'}]}}]}\n"
            "        for name in args[args.index('--format') + 2:]]\n"
            "print(json.dumps({'report': {'jobs': jobs}}))\n"
        )
        epubcheck = (
            "import json, sys\n"
            "args = sys.argv[1:]\n"
            "if args == ['--version']:\n"
            "    print('EPUBCheck test-build'); sys.exit(0)\n"
            "open(args[args.index('--json') + 1], 'w').write(json.dumps({'messages': []}))\n"
        )

        def output(name: str, standards: list[str]) -> dict:
            args = [f"--pdf-standard={','.join(standards)}"] if standards else []
            return {"id": name, "kind": "pdf", "input": "a.md", "args": args, "standards": standards, "reference": None, "exit": 0, "converted": True, "diagnostics": [], "stderr": ""}

        plain = output("a-md.pdf", [])
        claimed = output("a-md-pdf-standard-pdfua-1.pdf", ["pdfua-1"])
        for outputs, broken in (([plain], False), ([plain, claimed], True)):
            with self.subTest(claimed=broken), tempfile.TemporaryDirectory(prefix="weavon-validate-") as tmp:
                root = Path(tmp)
                for rel in ("validate/corpus.py", "validate/verapdf_check.py", "tool_missing.py", "paths.py"):
                    (root / "tools" / rel).parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(gate.ROOT / "tools" / rel, root / "tools" / rel)
                (root / "verapdf.py").write_text(verapdf, encoding="utf-8")
                (root / "epubcheck.py").write_text(epubcheck, encoding="utf-8")
                folder = root / "bench/validate"
                folder.mkdir(parents=True)
                for item in outputs:
                    (folder / item["id"]).write_bytes(b"%PDF-1.7\n")
                (folder / "manifest.json").write_text(json.dumps({"outputs": outputs}), encoding="utf-8")
                tools = {"VERAPDF": f'"{sys.executable}" {root / "verapdf.py"}', "EPUBCHECK": f'"{sys.executable}" {root / "epubcheck.py"}'}
                with mock.patch.dict(os.environ, tools):
                    result = gate.CHECKS_BY_NAME["pdf-epub-compliance"].run(gate.GateContext(root=root, profile="validate", log_path=root / "log"))
                if not broken:
                    self.assertPasses(result)
                    continue
                self.assertFails(result)
                self.assertIn("a-md-pdf-standard-pdfua-1.pdf: breaks the claimed PDF/UA-1 (7.1-3)", (root / "log").read_text(encoding="utf-8"))

    @planted_fault("weakened-checks")
    def test_weakened_checks_fails_on_a_new_ignore_with_no_id(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-weakened-") as tmp:
            root = Path(tmp)
            lib = root / "crates/demo/src/lib.rs"
            lib.parent.mkdir(parents=True)
            lib.write_text("#[test]\nfn a() {}\n", encoding="utf-8")
            git = ["git", "-c", "user.name=t", "-c", "user.email=t@example.com"]
            for argv in (["init", "-q", "-b", "main"], ["add", "-A"], ["commit", "-q", "-m", "base"],
                         ["update-ref", "refs/remotes/origin/main", "HEAD"], ["checkout", "-q", "-b", "topic"]):
                subprocess.run([*git, *argv], cwd=root, check=True, capture_output=True)
            lib.write_text("#[test]\n#[ignore]\nfn a() {}\n", encoding="utf-8")
            check = gate.CHECKS_BY_NAME["weakened-checks"]
            reason = self.assertFails(check.run(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
            log = (root / "log").read_text(encoding="utf-8")
        self.assertIn("exit code 1", reason)
        self.assertIn("[weakened-checks] crates/demo/src/lib.rs:2: new ignore mark", log)

    @planted_fault("bindings-native")
    def test_bindings_native_fails_when_build_fails(self) -> None:
        with mock.patch.object(gate, "run_cmd", return_value=(101, "compile error\n")):
            reason = gate.check_bindings_native(gate.GateContext(root=gate.ROOT, profile="bindings"))
            reason = self.assertFails(reason)
            self.assertIn("PyO3 native build failed", reason)

    def test_bindings_native_looks_for_the_library_in_the_cargo_target_dir(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-bind-") as tmp:
            for env_value, expected in (
                ("", gate.ROOT / "bindings/python/native/target/debug"),
                ("rel-target", gate.ROOT / "rel-target/debug"),
                (tmp, Path(tmp) / "debug"),
            ):
                with self.subTest(CARGO_TARGET_DIR=env_value):
                    with mock.patch.dict(gate.os.environ, {"CARGO_TARGET_DIR": env_value}), \
                            mock.patch.object(gate, "run_cmd", return_value=(0, "")), \
                            mock.patch.object(gate.Path, "is_file", return_value=False):
                        reason = gate.check_bindings_native(gate.GateContext(root=gate.ROOT, profile="bindings"))
                    reason = self.assertFails(reason)
                    self.assertIn("built PyO3 library missing at", reason)
                    self.assertIn(str(expected), reason)

    @planted_fault("licence-scan")
    def test_licence_scan_fails_when_index_missing_in_strict_profile(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-lic-") as tmp:
            with mock.patch.dict(gate.os.environ, {"WEAVON_ENV": tmp}):
                reason = gate.check_licence_scan(gate.GateContext(root=gate.ROOT, profile="maintainer"))
                reason = self.assertFails(reason)
                self.assertIn("licence scan index missing", reason)


def _cargo_crate(root: Path, name: str, lib_rs: str) -> None:
    """A one-crate workspace in `root` with the toolchain of the repository."""
    (root / "src").mkdir(parents=True)
    (root / "Cargo.toml").write_text(
        f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n\n[workspace]\n', encoding="utf-8"
    )
    (root / "src/lib.rs").write_text(lib_rs, encoding="utf-8")
    shutil.copy2(gate.ROOT / "rust-toolchain.toml", root / "rust-toolchain.toml")
    subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=root, check=True, capture_output=True)


@unittest.skipIf(shutil.which("cargo") is None, "cargo is not on PATH")
class BindingLocksTests(GateTestCase):
    LOCK_WITH_REGISTRY_CRATE = (
        'version = 4\n\n[[package]]\nname = "b"\nversion = "0.1.0"\ndependencies = ["bitflags"]\n\n'
        '[[package]]\nname = "bitflags"\nversion = "2.13.2"\n'
        'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
        'checksum = "3ded4057c258ba199e2d26386d3af3780957ecaee6c4ef4041c6b4b8b97c0b06"\n'
    )

    def _run(self, root: Path) -> gate.Result:
        return gate.check_binding_locks(gate.GateContext(root=root, profile="precheck"))

    def test_the_lock_files_of_this_repository_are_not_stale(self) -> None:
        result = self._run(gate.ROOT)
        self.assertIsNot(result.status, gate.Status.FAIL, result.reason)

    def test_current_lock_file_passes(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-binding-locks-") as tmp:
            root = Path(tmp)
            _cargo_crate(root / "bindings/x/native", "b", "")
            self.assertPasses(self._run(root))

    @planted_fault("binding-locks")
    def test_planted_fault_stale_lock_file_fails_with_the_path_and_the_cargo_error(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-binding-locks-") as tmp:
            root = Path(tmp)
            native = root / "bindings/x/native"
            _cargo_crate(native, "b", "")
            manifest = native / "Cargo.toml"
            manifest.write_text(manifest.read_text(encoding="utf-8").replace('"0.1.0"', '"0.2.0"'), encoding="utf-8")
            reason = self.assertFails(self._run(root))
            self.assertIn("bindings/x/native/Cargo.toml", reason)
            self.assertIn("cannot update the lock file", reason)

    @planted_fault("binding-locks")
    def test_planted_fault_crate_missing_from_the_cargo_cache_skips_and_names_the_fix(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-binding-locks-") as tmp, \
                tempfile.TemporaryDirectory(prefix="weavon-empty-cargo-home-") as empty_home:
            root = Path(tmp)
            native = root / "bindings/x/native"
            _cargo_crate(native, "b", "")
            (native / "Cargo.toml").write_text(
                '[package]\nname = "b"\nversion = "0.1.0"\nedition = "2021"\n\n'
                '[dependencies]\nbitflags = "2.13.2"\n\n[workspace]\n',
                encoding="utf-8",
            )
            (native / "Cargo.lock").write_text(self.LOCK_WITH_REGISTRY_CRATE, encoding="utf-8")
            with mock.patch.dict(gate.os.environ, {"CARGO_HOME": empty_home}):
                reason = self.assertSkips(self._run(root))
            self.assertIn("bindings/x/native/Cargo.toml", reason)
            self.assertIn("cargo fetch --locked --manifest-path bindings/x/native/Cargo.toml", reason)

    @planted_fault("binding-locks")
    def test_planted_fault_no_lock_file_to_check_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-binding-locks-") as tmp:
            reason = self.assertFails(self._run(Path(tmp)))
            self.assertIn("bindings/", reason)


@unittest.skipIf(shutil.which("cargo") is None, "cargo is not on PATH")
class CargoPlantedFaultTests(GateTestCase):
    """Each Cargo check runs its real command on a small crate with a seeded defect."""

    def _run(self, name: str, lib_rs: str, crate: str = "planted") -> gate.Result:
        with tempfile.TemporaryDirectory(prefix=f"weavon-{name}-") as tmp:
            root = Path(tmp)
            _cargo_crate(root, crate, lib_rs)
            with mock.patch.dict(gate.os.environ, {"CARGO_TARGET_DIR": str(root / "target")}):
                return gate.CHECKS_BY_NAME[name].run(gate.GateContext(root=root, profile="local"))

    @planted_fault("rust-fmt")
    def test_planted_fault_unformatted_rust_fails(self) -> None:
        reason = self.assertFails(self._run("rust-fmt", "pub fn f( )->u8{1}\n"))
        self.assertIn("cargo fmt", reason)
        self.assertPasses(self._run("rust-fmt", "pub fn f() -> u8 {\n    1\n}\n"))

    @planted_fault("rust-clippy")
    def test_planted_fault_clippy_lint_fails(self) -> None:
        reason = self.assertFails(self._run("rust-clippy", "pub fn f(x: u8) -> bool {\n    x == x\n}\n"))
        self.assertIn("cargo clippy", reason)

    @planted_fault("rust-doc")
    def test_planted_fault_broken_doc_link_fails(self) -> None:
        reason = self.assertFails(self._run("rust-doc", "/// Calls [`missing_item`].\npub fn f() {}\n"))
        self.assertIn("cargo doc", reason)

    @planted_fault("rust-tests")
    def test_planted_fault_failing_rust_test_fails(self) -> None:
        reason = self.assertFails(
            self._run("rust-tests", "#[cfg(test)]\nmod tests {\n    #[test]\n    fn planted() {\n        assert_eq!(1 + 1, 3);\n    }\n}\n")
        )
        self.assertIn("cargo test --workspace failed", reason)

    @planted_fault("c-abi-build")
    def test_planted_fault_c_abi_compile_error_fails(self) -> None:
        reason = self.assertFails(self._run("c-abi-build", "pub fn f() -> u8 { \"no\" }\n", crate="weavon-c"))
        self.assertIn("weavon-c", reason)

    @planted_fault("rust-clippy-changed")
    def test_planted_fault_lint_in_a_changed_crate_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-clippy-changed-") as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/old", "crates/new"]\nresolver = "2"\n', encoding="utf-8")
            shutil.copy2(gate.ROOT / "rust-toolchain.toml", root / "rust-toolchain.toml")
            # The unchanged crate has a lint: the check must not look at it.
            for name, lib_rs in (("old", "pub fn f(x: u8) -> bool {\n    x == x\n}\n"), ("new", "pub fn g() {}\n")):
                (root / f"crates/{name}/src").mkdir(parents=True)
                (root / f"crates/{name}/Cargo.toml").write_text(f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n', encoding="utf-8")
                (root / f"crates/{name}/src/lib.rs").write_text(lib_rs, encoding="utf-8")
            (root / ".gitignore").write_text("target/\n", encoding="utf-8")
            subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=root, check=True, capture_output=True)
            git = ["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid"]
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            subprocess.run(["git", "add", "-A"], cwd=root, check=True)
            subprocess.run([*git, "commit", "-qm", "base"], cwd=root, check=True)
            base = subprocess.run(["git", "rev-parse", "HEAD"], cwd=root, check=True, capture_output=True, text=True).stdout.strip()
            ctx = gate.GateContext(root=root, profile="quick", base=base, log_path=root / "log")
            check = gate.CHECKS_BY_NAME["rust-clippy-changed"]
            with mock.patch.dict(gate.os.environ, {"CARGO_TARGET_DIR": str(root / "target")}):
                self.assertPasses(check.run(ctx))
                (root / "crates/new/src/lib.rs").write_text("pub fn g(x: u8) -> bool {\n    x == x\n}\n", encoding="utf-8")
                reason = self.assertFails(check.run(ctx))
        self.assertIn("-p new", reason)
        self.assertNotIn("-p old", reason)

    @planted_fault("timing-tests")
    def test_planted_fault_time_limit_fails_only_in_the_timing_profile(self) -> None:
        lib_rs = (
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn planted() {\n"
            "        let start = std::time::Instant::now();\n"
            "        if std::env::var_os(\"WEAVON_TIMING\").is_some() {\n"
            "            assert!(start.elapsed() < std::time::Duration::ZERO, \"over the time limit\");\n        }\n"
            "    }\n}\n"
        )
        with tempfile.TemporaryDirectory(prefix="weavon-timing-tests-") as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/planted"]\nresolver = "2"\n', encoding="utf-8")
            (root / "crates/planted/src").mkdir(parents=True)
            (root / "crates/planted/Cargo.toml").write_text('[package]\nname = "planted"\nversion = "0.1.0"\nedition = "2021"\n', encoding="utf-8")
            (root / "crates/planted/src/lib.rs").write_text(lib_rs, encoding="utf-8")
            shutil.copy2(gate.ROOT / "rust-toolchain.toml", root / "rust-toolchain.toml")
            subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=root, check=True, capture_output=True)
            ctx = gate.GateContext(root=root, profile="local", log_path=root / "log")
            with mock.patch.dict(gate.os.environ, {"CARGO_TARGET_DIR": str(root / "target")}):
                reason = self.assertFails(gate.CHECKS_BY_NAME["timing-tests"].run(ctx))
                code, _ = gate.run_cmd(["cargo", "test", "--workspace", "--quiet"], gate.GateContext(root=root, profile="local"))
            log = (root / "log").read_text(encoding="utf-8")
        self.assertIn("tools/timing_tests.py", reason)
        self.assertIn("FAIL planted: tests::planted: failed", log)
        self.assertEqual(code, 0, "the default test run must not apply the time limit")


    @planted_fault("ignored-tests", "ignored-tests-list")
    def test_planted_fault_ignored_test_fails_only_in_the_ignored_checks(self) -> None:
        lib_rs = (
            "#[cfg(test)]\nmod tests {\n    #[test]\n    #[ignore = \"planted\"]\n    fn planted() {\n"
            "        panic!(\"the ignored test fails\");\n    }\n}\n"
        )
        reason = self.assertFails(self._run("ignored-tests", lib_rs))
        self.assertIn("--ignored", reason)
        self.assertPasses(self._run("ignored-tests-list", lib_rs))
        self.assertIn("--ignored", self.assertFails(self._run("ignored-tests-list", "pub fn f() -> u8 {\n    missing\n}\n")))


class MockedCommandPlantedFaultTests(GateTestCase):
    """The decision code of each check runs; only the result of an external command is fixed."""

    @planted_fault("notices-check")
    def test_planted_fault_notice_script_failure_and_missing_tool(self) -> None:
        check = gate.CHECKS_BY_NAME["notices-check"]
        with mock.patch.object(gate, "run_cmd", return_value=(1, "")):
            self.assertIn("exit code 1", self.assertFails(check.run(gate.GateContext(profile="local"))))
        with mock.patch.object(gate, "run_cmd", return_value=(gate.EXIT_TOOL_MISSING, "")):
            self.assertIn("missing tool", self.assertSkips(check.run(gate.GateContext(profile="local"))))

    @planted_fault("repo-hygiene", "weakened-checks", "adr-crates")
    def test_hygiene_and_crate_checks_skip_when_the_script_reports_a_missing_tool(self) -> None:
        for name in ("repo-hygiene", "weakened-checks", "adr-crates"):
            with self.subTest(name), mock.patch.object(gate, "run_cmd", return_value=(gate.EXIT_TOOL_MISSING, "")):
                reason = self.assertSkips(gate.CHECKS_BY_NAME[name].run(gate.GateContext(profile="local")))
                self.assertIn("missing tool", reason)

    @planted_fault("cargo-audit")
    def test_planted_fault_cargo_audit_reports_an_advisory(self) -> None:
        version = (0, f"cargo-audit {gate.PINNED_TOOLS['cargo-audit']}\n")
        with mock.patch.object(shutil, "which", return_value="/bin/cargo-audit"), \
                mock.patch.object(gate, "run_cmd", side_effect=[version, (1, "error: 1 vulnerability found\n")]):
            reason = self.assertFails(gate.check_cargo_audit(gate.GateContext(profile="ci")))
        self.assertIn("cargo audit failed for Cargo.lock", reason)

    @planted_fault("cargo-deny")
    def test_planted_fault_cargo_deny_reports_a_banned_licence(self) -> None:
        version = (0, f"cargo-deny {gate.PINNED_TOOLS['cargo-deny']}\n")
        with mock.patch.object(shutil, "which", return_value="/bin/cargo-deny"), \
                mock.patch.object(gate, "run_cmd", side_effect=[version, (1, "error[rejected]: GPL-3.0\n")]):
            reason = self.assertFails(gate.check_cargo_deny(gate.GateContext(profile="ci")))
        self.assertIn("cargo deny failed for Cargo.toml", reason)

    @planted_fault("wasm-check")
    def test_planted_fault_wasm_build_error_and_missing_target(self) -> None:
        with mock.patch.object(gate, "missing_wasm_target", return_value=None), \
                mock.patch.object(gate, "run_cmd", side_effect=[(0, ""), (101, "")]):
            reason = self.assertFails(gate.check_wasm(gate.GateContext(profile="ci")))
        self.assertIn("--features pdf", reason)
        with mock.patch.object(shutil, "which", return_value="/bin/rustup"), \
                mock.patch.object(gate, "run_cmd", return_value=(0, "aarch64-apple-darwin\n")):
            self.assertIn("wasm32-unknown-unknown", self.assertSkips(gate.check_wasm(gate.GateContext(profile="local"))))

    @planted_fault("plugin-packs")
    def test_planted_fault_plugin_packs_test_failure_and_missing_target(self) -> None:
        with mock.patch.object(gate, "missing_wasm_target", return_value=None), \
                mock.patch.object(gate, "run_cmd", side_effect=[(0, "")] * 5 + [(101, "")]) as run:
            reason = self.assertFails(gate.check_plugin_packs(gate.GateContext(profile="local")))
        self.assertIn("cargo test --locked --manifest-path plugins/packs/Cargo.toml --workspace", reason)
        self.assertEqual(run.call_count, 6)
        with mock.patch.object(shutil, "which", return_value="/bin/rustup"), \
                mock.patch.object(gate, "run_cmd", return_value=(0, "aarch64-apple-darwin\n")):
            self.assertIn("wasm32-unknown-unknown", self.assertSkips(gate.check_plugin_packs(gate.GateContext(profile="local"))))

    @planted_fault("msrv-check")
    def test_planted_fault_msrv_compile_error_fails(self) -> None:
        calls: list[list[str]] = []

        def run(argv, *args, **kwargs):
            calls.append(argv)
            return (101, "") if argv[:3] == ["cargo", f"+{gate.declared_msrv(gate.ROOT)}", "check"] else (0, "")

        with mock.patch.object(gate, "run_cmd", side_effect=run):
            reason = self.assertFails(gate.check_msrv_build(gate.GateContext(profile="msrv")))
        self.assertIn("check failed", reason)
        self.assertEqual(calls[0][:3], ["rustup", "toolchain", "install"])

    @planted_fault("musl-binary")
    def test_planted_fault_musl_build_failure_and_missing_tools(self) -> None:
        check = gate.CHECKS_BY_NAME["musl-binary"]
        with mock.patch.object(shutil, "which", return_value=None):
            self.assertIn("musl-gcc", self.assertSkips(check.run(gate.GateContext(profile="musl"))))
        with mock.patch.object(shutil, "which", return_value="/usr/bin/tool"), \
                mock.patch.object(gate, "run_cmd", return_value=(101, "")):
            reason = self.assertFails(check.run(gate.GateContext(profile="musl")))
        self.assertIn("x86_64-unknown-linux-musl", reason)

    @planted_fault("trust-second-user")
    def test_planted_fault_second_user_test_failure(self) -> None:
        artifact = json.dumps({
            "reason": "compiler-artifact",
            "executable": "/t/debug/deps/config_trust-0",
            "target": {"name": "config_trust"},
        })
        calls: list[list[str]] = []

        def run(argv, ctx, capture=False, **kwargs):
            calls.append(argv)
            return (0, artifact) if argv[0] == "cargo" else (1, "")

        with mock.patch.object(gate, "run_cmd", side_effect=run), \
                mock.patch.object(gate.platform, "freedesktop_os_release", return_value={"ID": "ubuntu", "VERSION_ID": "24.04"}):
            reason = self.assertFails(gate.check_trust_second_user(gate.GateContext()))
        self.assertIn("ubuntu:24.04", reason)
        self.assertEqual(calls[1][-2:], ["/t/debug/deps/config_trust-0", gate.SECOND_USER_TEST])
        with mock.patch.object(gate, "run_cmd", return_value=(101, "")):
            self.assertIn("--no-run", self.assertFails(gate.check_trust_second_user(gate.GateContext())))

    @planted_fault("trust-check-cost")
    def test_planted_fault_trust_check_cost_failure(self) -> None:
        with mock.patch.object(gate, "run_cmd", return_value=(1, "")):
            reason = self.assertFails(gate.check_trust_check_cost(gate.GateContext()))
        self.assertIn("trust_check_cost.py", reason)

    @planted_fault("binary-size")
    def test_planted_fault_binary_over_the_ledger_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-size-gate-") as tmp:
            binary = Path(tmp) / "weavon"
            binary.write_bytes(b"0")
            with mock.patch.object(gate, "run_cmd", return_value=(1, "")):
                reason = self.assertFails(gate.check_binary_size(gate.GateContext(binary=binary, target="x86_64-unknown-linux-gnu")))
            self.assertIn("binary size gate failed", reason)
            reason = self.assertFails(gate.check_binary_size(gate.GateContext(binary=Path(tmp) / "absent")))
            self.assertIn("binary not found", reason)

    def _size_repo(self, root: Path, size: int, next_feature: bool) -> None:
        for rel in ("tools/measure/size_ledger.py", "tools/measure/size_breakdown.py", "tools/measure/dist_build.py",
                    "tools/paths.py", "spec/size-budgets.json"):
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(gate.ROOT / rel, root / rel)
        (root / "Cargo.toml").write_text('[workspace.package]\nversion = "0.3.0"\n', encoding="utf-8")
        (root / "crates/weavon-cli").mkdir(parents=True, exist_ok=True)
        features = '[features]\nnext = ["weavon/next"]\n' if next_feature else "[features]\n"
        (root / "crates/weavon-cli/Cargo.toml").write_text(features, encoding="utf-8")
        (root / "size.txt").write_text(str(size), encoding="utf-8")

    def _size_check(self, base_size: int, head_size: int, *, features: str = "default", base_next: bool = True):
        real_run = gate.run_cmd
        builds: list[tuple[Path, list[str]]] = []

        def run(argv, ctx, *, cwd=None, env=None, capture=False):
            if argv[0] == "bash" and Path(argv[1]).name == "sign_arm64.sh":
                argv = argv[3:]
            if argv[:2] != ["cargo", "build"]:
                return real_run(argv, ctx, cwd=cwd, env=env, capture=capture)
            builds.append((Path(cwd), argv))
            out = Path(env["CARGO_TARGET_DIR"]) / "dist" / "weavon"
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_bytes(b"\0" * int((Path(cwd) / "size.txt").read_text()))
            return 0, ""

        with tempfile.TemporaryDirectory(prefix="weavon-size-repo-") as tmp:
            root = Path(tmp) / "repo"
            target_dir = Path(tmp) / "target"
            root.mkdir()
            git = ["git", "-c", "user.name=t", "-c", "user.email=t@example.com"]
            subprocess.run([*git, "init", "-q"], cwd=root, check=True)
            self._size_repo(root, base_size, base_next)
            subprocess.run([*git, "add", "-A"], cwd=root, check=True)
            subprocess.run([*git, "commit", "-q", "-m", "base"], cwd=root, check=True)
            self._size_repo(root, head_size, True)
            subprocess.run([*git, "commit", "-q", "-am", "head"], cwd=root, check=True)
            ctx = gate.GateContext(root=root, profile="dist", base="HEAD^1", features=features)
            with mock.patch.dict(gate.os.environ, {"CARGO_TARGET_DIR": str(target_dir)}), \
                    mock.patch.object(gate, "run_cmd", side_effect=run), \
                    mock.patch.object(gate.dist_build, "host_triple", return_value="aarch64-apple-darwin"):
                self.assertEqual(gate.build_dist(ctx, root, features), 0)
                result = gate.check_binary_size(ctx)
            head_bytes = (target_dir / "dist/weavon").stat().st_size
            trees = subprocess.run(["git", "worktree", "list"], cwd=root, capture_output=True, text=True, check=True).stdout
        return result, builds, head_bytes, trees

    @planted_fault("binary-size")
    def test_planted_fault_a_17_kb_growth_over_the_base_fails(self) -> None:
        result, builds, head_bytes, trees = self._size_check(1_000_000, 1_017_000)
        self.assertIn("binary size gate failed", self.assertFails(result))
        self.assertEqual(head_bytes, 1_017_000, "the head binary is back in place after the base build")
        self.assertEqual(len(trees.splitlines()), 1, trees)
        self.assertEqual(len(builds), 2)
        self.assertNotEqual(builds[1][0], builds[0][0])

    def test_a_16_kb_growth_over_the_base_passes(self) -> None:
        result, _, head_bytes, _ = self._size_check(1_000_000, 1_016_000)
        self.assertPasses(result)
        self.assertEqual(head_bytes, 1_016_000)

    def test_a_growth_check_of_a_cross_target_binary_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-size-gate-") as tmp:
            binary = Path(tmp) / "weavon"
            binary.write_bytes(b"0")
            ctx = gate.GateContext(binary=binary, target="aarch64-unknown-linux-gnu", base="HEAD^1")
            self.assertIn("give no --target", self.assertFails(gate.check_binary_size(ctx)))

    def test_the_next_build_of_a_base_without_the_feature_is_its_default_build(self) -> None:
        result, builds, _, _ = self._size_check(1_000_000, 1_000_100, features="next", base_next=False)
        self.assertPasses(result)
        self.assertEqual([argv[-2:] for _, argv in builds], [["--features", "next"], ["--bin", "weavon"]])

    def test_the_feature_set_reaches_the_dist_build_and_the_msrv_check(self) -> None:
        calls: list[list[str]] = []

        def run(argv, *args, **kwargs):
            calls.append(argv)
            return 0, ""

        with mock.patch.object(gate, "run_cmd", side_effect=run):
            gate.check_msrv_build(gate.GateContext(profile="msrv", features="next"))
        checks = [argv for argv in calls if argv[2:3] == ["check"] and "--manifest-path" not in argv]
        self.assertEqual([argv[-2:] for argv in checks], [["--features", "weavon-cli/next"], ["--features", "next"]])

    @planted_fault("dup-blobs")
    def test_planted_fault_duplicated_blob_fails(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-dup-gate-") as tmp:
            blob = os.urandom(5000)
            binary = Path(tmp) / "weavon"
            binary.write_bytes(b"\x01" + blob + b"\x02" + blob + b"\x03")
            ctx = gate.GateContext(profile="dist", binary=binary)
            reason = self.assertFails(gate.check_dup_blobs(ctx))
            self.assertIn(f"duplicated blob of {gate.DUP_BLOB_BYTES} B or more", reason)
            binary.write_bytes(b"\x01" + blob + b"\x02")
            self.assertPasses(gate.check_dup_blobs(ctx))
            reason = self.assertFails(gate.check_dup_blobs(gate.GateContext(binary=Path(tmp) / "absent")))
            self.assertIn("binary not found", reason)

    def test_dup_blobs_crash_is_not_reported_as_a_duplicated_blob(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-dup-gate-") as tmp:
            binary = Path(tmp) / "weavon"
            binary.write_bytes(b"0")
            ctx = gate.GateContext(profile="dist", binary=binary)
            for code, out in ((2, "error: binary not found\n"), (1, "Traceback (most recent call last):\nValueError: boom\n")):
                with mock.patch.object(gate, "run_cmd", return_value=(code, out)):
                    reason = self.assertFails(gate.check_dup_blobs(ctx))
                self.assertIn(f"dup_blobs.py failed with exit code {code}", reason)
                self.assertNotIn("duplicated blob", reason)
            with mock.patch.object(gate, "run_cmd", return_value=(1, f"FAIL: {5000:,} B in extra copies, limit {0} B\n")):
                reason = self.assertFails(gate.check_dup_blobs(ctx))
            self.assertIn(f"holds a duplicated blob of {gate.DUP_BLOB_BYTES} B or more", reason)

    @planted_fault("python-binding")
    def test_planted_fault_python_binding_test_failure(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-pyb-") as tmp, \
                mock.patch.dict(gate.os.environ, {"CARGO_TARGET_DIR": tmp}):
            library = Path(tmp) / "debug" / gate.c_library_name()
            library.parent.mkdir()
            library.write_bytes(b"")
            with mock.patch.object(gate, "run_cmd", side_effect=[(0, ""), (1, "FAILED (failures=1)\n")]):
                reason = self.assertFails(gate.check_python_binding(gate.GateContext(profile="ci")))
            self.assertIn("Python binding tests failed", reason)
            library.unlink()
            with mock.patch.object(gate, "run_cmd", return_value=(0, "")):
                self.assertIn("library is missing", self.assertFails(gate.check_python_binding(gate.GateContext(profile="ci"))))

    @planted_fault("wasm-node")
    def test_planted_fault_wasm_smoke_failure(self) -> None:
        with mock.patch.object(shutil, "which", return_value="/bin/node"), \
                mock.patch.object(gate, "missing_wasm_target", return_value=None), \
                mock.patch.object(gate, "run_cmd", side_effect=[(0, ""), (0, ""), (0, ""), (1, "")]):
            reason = self.assertFails(gate.check_wasm_node(gate.GateContext(profile="ci")))
        self.assertIn("--with-pdf", reason)

    @planted_fault("vscode-extension")
    def test_planted_fault_vscode_test_skipped_or_failing(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-vsc-") as tmp:
            binary = Path(tmp) / "weavon"
            binary.write_bytes(b"")
            ctx = gate.GateContext(profile="ci", binary=binary, log_path=Path(tmp) / "log")
            with mock.patch.object(shutil, "which", return_value="/bin/node"), \
                    mock.patch.object(gate, "run_cmd", side_effect=[(0, ""), (0, "# pass 4\n# skipped 3\n")]):
                self.assertIn("skipped", self.assertFails(gate.check_vscode_extension(ctx)))
            with mock.patch.object(shutil, "which", return_value="/bin/node"), \
                    mock.patch.object(gate, "run_cmd", side_effect=[(0, ""), (1, "# fail 1\n")]):
                self.assertIn("tests failed", self.assertFails(gate.check_vscode_extension(ctx)))

    @planted_fault("neovim-plugin")
    def test_planted_fault_neovim_test_failure(self) -> None:
        with mock.patch.object(shutil, "which", return_value="/bin/luajit"), \
                mock.patch.object(gate, "run_cmd", return_value=(1, "")):
            self.assertIn("Neovim plugin tests failed", self.assertFails(gate.check_neovim_plugin(gate.GateContext(profile="ci"))))
        with mock.patch.object(shutil, "which", return_value=None):
            self.assertIn("luajit", self.assertSkips(gate.check_neovim_plugin(gate.GateContext(profile="local"))))

    @planted_fault("vim-plugin")
    def test_planted_fault_vim_test_failure(self) -> None:
        def version(features: str) -> subprocess.CompletedProcess[str]:
            return subprocess.CompletedProcess(["vim", "--version"], 0, features, "")

        with mock.patch.object(shutil, "which", return_value="/usr/bin/vim"), \
                mock.patch.object(gate.subprocess, "run", return_value=version("+channel +job")), \
                mock.patch.object(gate, "run_cmd", return_value=(1, "not ok source reads a saved buffer by path")):
            reason = self.assertFails(gate.check_vim_plugin(gate.GateContext(profile="ci")))
            self.assertIn("Vim plugin tests failed", reason)
            self.assertIn("not ok source reads a saved buffer by path", reason)
        with mock.patch.object(shutil, "which", return_value="/usr/bin/vim"), \
                mock.patch.object(gate.subprocess, "run", return_value=version("-channel -job")):
            self.assertIn("+job", self.assertSkips(gate.check_vim_plugin(gate.GateContext(profile="local"))))
        with mock.patch.object(shutil, "which", return_value=None):
            self.assertIn("vim", self.assertSkips(gate.check_vim_plugin(gate.GateContext(profile="local"))))

    @planted_fault("c-abi-rpath")
    def test_planted_fault_absolute_install_name_fails(self) -> None:
        with mock.patch.object(gate, "build_c_library", return_value=(Path("/t/libweavon_c.dylib"), gate.PASSED)), \
                mock.patch.object(gate, "run_cmd", return_value=(0, "/t/libweavon_c.dylib:\n/usr/local/lib/libweavon_c.dylib\n")):
            reason = self.assertFails(gate.check_c_abi_rpath(gate.GateContext(profile="platform")))
        self.assertIn("/usr/local/lib/libweavon_c.dylib", reason)

    @planted_fault("container-image")
    def test_planted_fault_container_image_without_pandoc_name(self) -> None:
        self.assertIn("--image", self.assertFails(gate.check_container_image(gate.GateContext(profile="container"))))
        outputs = [
            subprocess.CompletedProcess([], 0, "weavon 0.3.0\n", ""),
            subprocess.CompletedProcess([], 127, "", "pandoc: not found"),
        ]
        with mock.patch.object(gate.subprocess, "run", side_effect=outputs):
            reason = self.assertFails(gate.check_container_image(gate.GateContext(profile="container", image="x:y")))
        self.assertIn("--entrypoint pandoc", reason)


@unittest.skipIf(os.name == "nt", "the fake programs are POSIX shell scripts")
class FakeProgramPlantedFaultTests(GateTestCase):
    """A small script stands in for a built program, and the check runs on it."""

    def _program(self, folder: Path, name: str, body: str) -> Path:
        path = folder / name
        path.write_text("#!/bin/sh\n" + body, encoding="utf-8")
        path.chmod(0o755)
        return path

    @planted_fault("dist-smoke")
    def test_planted_fault_dist_binary_without_the_pandoc_name(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-dist-") as tmp, \
                mock.patch.dict(gate.os.environ, {"CARGO_TARGET_DIR": tmp}):
            (Path(tmp) / "dist").mkdir()
            self._program(Path(tmp) / "dist", "weavon", 'echo "weavon 0.3.0"\n')
            with mock.patch.object(gate, "run_cmd", return_value=(0, "")):
                reason = self.assertFails(gate.check_dist_smoke(gate.GateContext(profile="dist")))
        self.assertIn("pandoc --version", reason)

    @planted_fault("ecosystem-tests")
    def test_planted_fault_failing_ecosystem_test(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-eco-") as tmp:
            root = Path(tmp)
            binary = self._program(root, "weavon", "exit 0\n")
            (root / "tools/measure").mkdir(parents=True)
            (root / "tools/measure/test_installers.py").write_text(
                "import unittest\nclass T(unittest.TestCase):\n    def test_ok(self):\n        pass\n", encoding="utf-8"
            )
            (root / "tools/measure/test_ecosystem.py").write_text(
                "import unittest\nclass T(unittest.TestCase):\n    def test_planted(self):\n        self.fail('planted')\n",
                encoding="utf-8",
            )
            reason = self.assertFails(
                gate.check_ecosystem_tests(gate.GateContext(root=root, profile="ci", binary=binary, log_path=root / "log"))
            )
        self.assertIn("tools/measure/test_ecosystem.py failed", reason)

    @planted_fault("release-binary")
    def test_planted_fault_release_binary_that_crashes_on_a_lua_error(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-relbin-") as tmp:
            binary = self._program(
                Path(tmp),
                "weavon",
                'case "$1" in --version) echo "weavon 0.3.0";; *) echo panic >&2; exit 101;; esac\n',
            )
            ctx = gate.GateContext(profile="release-build", binary=binary, target="x86_64-pc-windows-msvc")
            reason = self.assertFails(gate.check_release_binary(ctx))
            self.assertIn("Lua filter error must exit with 83", reason)
            mac = gate.GateContext(profile="release-build", binary=binary, target="aarch64-apple-darwin")
            with mock.patch.object(gate, "run_cmd", return_value=(0, "Load command 1\n cmd LC_SEGMENT_64\n")):
                self.assertIn("chained fixups", self.assertFails(gate.check_release_binary(mac)))

    @planted_fault("c-abi-library")
    def test_planted_fault_c_abi_library_missing_a_symbol(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-cabi-") as tmp, \
                mock.patch.dict(gate.os.environ, {"CARGO_TARGET_DIR": tmp}):
            lib_dir = Path(tmp) / "x86_64-unknown-linux-gnu/dist-lib"
            lib_dir.mkdir(parents=True)
            ctx = gate.GateContext(profile="release-build", target="x86_64-unknown-linux-gnu")
            self.assertIn("libweavon_c.so is missing", self.assertFails(gate.check_c_abi_library(ctx)))
            for name in ("libweavon_c.so", "libweavon_c.a"):
                (lib_dir / name).write_bytes(b"")
            symbols = "".join(f"0000 T {s}\n" for s in gate.C_ABI_SYMBOLS if s != "weavon_convert_ex")
            with mock.patch.object(gate, "run_cmd", return_value=(0, symbols)):
                self.assertIn("weavon_convert_ex", self.assertFails(gate.check_c_abi_library(ctx)))
            self.assertIsNotNone(gate.c_abi_not_built(gate.GateContext(target="x86_64-unknown-linux-musl")))


class PackagePlantedFaultTests(GateTestCase):
    def _seed(self, root: Path) -> None:
        (root / "third_party/licences").mkdir(parents=True)
        (root / "third_party/licences/lua.txt").write_text("MIT\n", encoding="utf-8")
        (root / "dist").mkdir()

    @planted_fault("python-wheel")
    def test_planted_fault_wheel_without_licence_or_with_any_tag(self) -> None:
        import zipfile

        with tempfile.TemporaryDirectory(prefix="weavon-wheel-") as tmp:
            root = Path(tmp)
            self._seed(root)
            ctx = gate.GateContext(root=root, profile="publish-wheel", target="x86_64-pc-windows-msvc")
            any_wheel = root / "dist/weavon-0.3.0-py3-none-any.whl"
            zipfile.ZipFile(any_wheel, "w").close()
            self.assertIn("py3-none-any", self.assertFails(gate.check_python_wheel(ctx)))
            any_wheel.unlink()
            with zipfile.ZipFile(root / "dist/weavon-0.3.0-py3-none-win_amd64.whl", "w") as archive:
                for name in ("weavon/weavon_c.dll", "weavon-0.3.0.dist-info/licenses/LICENSE-MIT",
                             "weavon-0.3.0.dist-info/licenses/LICENSE-APACHE",
                             "weavon-0.3.0.dist-info/licenses/THIRD_PARTY_NOTICES.md"):
                    archive.writestr(name, "x")
            self.assertIn("third_party/licences/lua.txt", self.assertFails(gate.check_python_wheel(ctx)))

    @planted_fault("python-sdist")
    def test_planted_fault_upload_set_with_a_lost_wheel(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-sdist-") as tmp:
            root = Path(tmp)
            self._seed(root)
            for tag in ("macosx_12_0_arm64", "macosx_13_0_x86_64", "win_amd64", "manylinux_2_28_x86_64"):
                (root / f"dist/weavon-0.3.0-py3-none-{tag}.whl").write_bytes(b"")
            reason = self.assertFails(gate.check_python_sdist(gate.GateContext(root=root, profile="publish-pypi")))
        self.assertIn("expected 5 platform wheels", reason)

    @planted_fault("npm-package")
    def test_planted_fault_npm_package_without_the_module(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-npm-") as tmp, \
                mock.patch.object(shutil, "which", return_value="/bin/node"):
            root = Path(tmp)
            (root / "bindings/node").mkdir(parents=True)
            reason = self.assertFails(gate.check_npm_package(gate.GateContext(root=root, profile="publish-npm")))
        self.assertIn("weavon_wasm.wasm is missing", reason)

    @planted_fault("npm-package")
    def test_planted_fault_npm_package_names_the_failing_test(self) -> None:
        stdout = "not ok 33 - works from a copy\n  error: 'cannot copy a directory'\n" + "# pass 49\n" * 100
        failure = subprocess.CompletedProcess(["node"], 1, stdout=stdout, stderr="")
        with tempfile.TemporaryDirectory(prefix="weavon-npm-") as tmp, \
                mock.patch.object(shutil, "which", return_value="/bin/node"), \
                mock.patch.object(gate.subprocess, "run", return_value=failure):
            root = Path(tmp)
            (root / "bindings/node").mkdir(parents=True)
            (root / "bindings/node/weavon_wasm.wasm").write_bytes(b"")
            reason = self.assertFails(gate.check_npm_package(gate.GateContext(root=root, profile="publish-npm")))
        self.assertIn("not ok 33 - works from a copy", reason)
        self.assertIn("cannot copy a directory", reason)


class RepositoryPlantedFaultTests(GateTestCase):
    """The check runs its real code on a small copy of the repository with a seeded defect."""

    @planted_fault("no-oracle-call")
    def test_planted_fault_library_crate_calls_the_oracle(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-oracle-") as tmp:
            root = Path(tmp)
            (root / "crates/weavon-x/src").mkdir(parents=True)
            (root / "crates/weavon-x/src/lib.rs").write_text(
                '// Command::new("pandoc") in a comment is allowed.\n'
                'pub fn f() { let _ = std::process::Command::new("pandoc"); }\n',
                encoding="utf-8",
            )
            reason = self.assertFails(gate.check_no_oracle_call(gate.GateContext(root=root, profile="ci")))
        self.assertIn("crates/weavon-x/src/lib.rs:2", reason)

    @planted_fault("issues-tidy")
    def test_planted_fault_closed_row_in_the_open_table(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-tidy-") as tmp:
            root = Path(tmp)
            (root / "tools").mkdir()
            shutil.copy2(gate.ROOT / "tools/issues_tidy.py", root / "tools/issues_tidy.py")
            (root / "docs").mkdir()
            (root / "docs/ISSUES.md").write_text(
                "# Issues\n\n## Open divergences\n\n| ID | Area | Summary | State |\n| --- | --- | --- | --- |\n"
                "| I-TEST-01 | Test | Demo | Closed. |\n",
                encoding="utf-8",
            )
            reason = self.assertFails(gate.CHECKS_BY_NAME["issues-tidy"].run(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
        self.assertIn("issues_tidy.py --check", reason)

    @planted_fault("generated-files")
    def test_planted_fault_hand_edit_of_a_generated_table(self) -> None:
        stored = ("crates/weavon-core/src/shared/html_attributes.rs", "crates/weavon-html/src/attributes.rs", "crates/weavon-data/data/srgb_v2.icc")
        generators = tuple(rel for rel in gate.GENERATOR_CHECKS if rel != "crates/weavon-cli/tools/licenses.py")
        with mock.patch.object(gate, "GENERATOR_CHECKS", generators), tempfile.TemporaryDirectory(prefix="weavon-generated-") as tmp:
            root = Path(tmp)
            for rel in (*gate.GENERATOR_CHECKS, *stored, *(rel for pair in gate.COPIED_FILES for rel in pair)):
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(gate.ROOT / rel, root / rel)
            ctx = gate.GateContext(root=root, profile="ci", log_path=root / "log")
            self.assertPasses(gate.CHECKS_BY_NAME["generated-files"].run(ctx))
            table = root / "crates/weavon-html/src/attributes.rs"
            table.write_text(table.read_text(encoding="utf-8").replace('    "title",\n', ""), encoding="utf-8")
            reason = self.assertFails(gate.CHECKS_BY_NAME["generated-files"].run(ctx))
        self.assertEqual(reason, "a stored file differs from the output of crates/weavon-html/tools/attributes.py")

    @planted_fault("generated-files")
    def test_planted_fault_old_copy_of_a_source_file(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-copies-") as tmp:
            root = Path(tmp)
            for rel in (rel for pair in gate.COPIED_FILES for rel in pair):
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(gate.ROOT / rel, root / rel)
            self.assertEqual(gate.stale_copies(root), [])
            source = root / "crates/weavon-wasm/js/weavon.d.ts"
            source.write_text(source.read_text(encoding="utf-8") + "export type Planted = 1;\n", encoding="utf-8")
            (root / "bindings/node/core.mjs").unlink()
            self.assertEqual(
                gate.stale_copies(root),
                [
                    "cp crates/weavon-wasm/js/weavon.mjs bindings/node/core.mjs",
                    "cp crates/weavon-wasm/js/weavon.d.ts bindings/node/core.d.ts",
                ],
            )
            with mock.patch.object(gate, "run_cmd", return_value=(0, "")):
                reason = self.assertFails(gate.check_generated_files(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
        self.assertEqual(
            reason,
            "a stored copy differs from its source; run cp crates/weavon-wasm/js/weavon.mjs bindings/node/core.mjs; "
            "cp crates/weavon-wasm/js/weavon.d.ts bindings/node/core.d.ts",
        )

    def test_update_spec_writes_the_facts_after_the_baseline(self) -> None:
        calls: list[list[str]] = []
        with mock.patch.object(gate, "run_cmd", side_effect=lambda argv, *a, **k: calls.append(argv) or (0, "")):
            self.assertPasses(gate.update_spec_files(gate.GateContext(root=gate.ROOT, profile="local"), Path("harness")))
        steps = [argv[1:] if argv[0] == "cargo" else argv[1:3] if argv[0] == "harness" else argv[2:] for argv in calls]
        self.assertEqual(
            steps,
            [
                ["build", "--locked", "--quiet", "-p", "weavon-harness"],
                ["run", "--timeout"],
                ["tools/site/build_site.py"],
                ["tools/site/build_site.py", "--update-facts"],
                ["tools/site/build_site.py", "--check"],
            ],
        )

    def test_the_tool_tests_run_after_the_spec_update(self) -> None:
        names = [check.name for check in gate.CHECKS if "local" in check.profiles]
        self.assertLess(names.index("rust-tests"), names.index("tool-tests"))

    @planted_fault("wallclock-tests")
    def test_planted_fault_new_wall_clock_assertion(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-wallclock-") as tmp:
            root = Path(tmp)
            (root / "tools").mkdir()
            shutil.copy2(gate.ROOT / "tools/wallclock_tests.py", root / "tools/wallclock_tests.py")
            src = root / "crates/planted/src"
            src.mkdir(parents=True)
            (src / "lib.rs").write_text(
                "#[test]\nfn quick() {\n    let started = std::time::Instant::now();\n    work();\n"
                "    assert!(started.elapsed() < std::time::Duration::from_secs(2));\n}\n",
                encoding="utf-8",
            )
            check = gate.CHECKS_BY_NAME["wallclock-tests"]
            reason = self.assertFails(check.run(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
            self.assertIn("wallclock_tests.py", reason)
            (src / "lib.rs").write_text(
                "#[test]\nfn quick() {\n    let started = std::time::Instant::now();\n    work();\n"
                "    if std::env::var_os(\"WEAVON_TIMING\").is_some() {\n"
                "        assert!(started.elapsed() < std::time::Duration::from_secs(2));\n    }\n}\n",
                encoding="utf-8",
            )
            self.assertPasses(check.run(gate.GateContext(root=root, profile="ci", log_path=root / "log")))

    @planted_fault("wallclock-tests")
    def test_planted_fault_side_effect_in_the_timing_block(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-wallclock-") as tmp:
            root = Path(tmp)
            (root / "tools").mkdir()
            shutil.copy2(gate.ROOT / "tools/wallclock_tests.py", root / "tools/wallclock_tests.py")
            src = root / "crates/planted/src"
            src.mkdir(parents=True)
            (src / "lib.rs").write_text(
                "#[test]\nfn full_queue() {\n    let (tx, rx) = std::sync::mpsc::sync_channel(1);\n"
                "    if std::env::var_os(\"WEAVON_TIMING\").is_some() {\n"
                "        assert!(tx.try_send(1).is_ok());\n    }\n    dispatch(rx);\n}\n",
                encoding="utf-8",
            )
            check = gate.CHECKS_BY_NAME["wallclock-tests"]
            reason = self.assertFails(check.run(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
            self.assertIn("wallclock_tests.py", reason)
            (src / "lib.rs").write_text(
                "#[test]\nfn full_queue() {\n    let (tx, rx) = std::sync::mpsc::sync_channel(1);\n"
                "    assert!(tx.try_send(1).is_ok());\n    dispatch(rx);\n}\n",
                encoding="utf-8",
            )
            self.assertPasses(check.run(gate.GateContext(root=root, profile="ci", log_path=root / "log")))

    @planted_fault("bench-results")
    def test_planted_fault_benchmark_result_without_fields(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-bench-") as tmp:
            root = Path(tmp)
            (root / "tools/bench").mkdir(parents=True)
            for name in ("verify_results.py", "suite.py"):
                shutil.copy2(gate.ROOT / "tools/bench" / name, root / "tools/bench" / name)
            (root / "benchmarks/results").mkdir(parents=True)
            sys.path.insert(0, str(gate.ROOT / "tools/bench"))
            import suite as bench_suite
            result = {"schema_version": bench_suite.SCHEMA_VERSION, "kind": bench_suite.RESULT_KIND}
            (root / "benchmarks/results/abc1234-linux-x86_64.json").write_text(json.dumps(result), encoding="utf-8")
            check = gate.CHECKS_BY_NAME["bench-results"]
            reason = self.assertFails(check.run(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
            self.assertIn("verify_results.py", reason)
            (root / "out").mkdir()
            reason = self.assertFails(check.run(gate.GateContext(root=root, profile="ci", log_path=root / "log", results=Path("out"))))
            self.assertIn("no benchmark result file in out", reason)

    @planted_fault("site-seo")
    def test_planted_fault_failing_site_seo_suite(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-seo-") as tmp:
            root = Path(tmp)
            (root / "tools/measure").mkdir(parents=True)
            (root / "tools/measure/test_site_seo.py").write_text(
                "import unittest\nclass T(unittest.TestCase):\n    def test_canonical(self):\n        self.fail('no canonical link')\n",
                encoding="utf-8",
            )
            reason = self.assertFails(gate.CHECKS_BY_NAME["site-seo"].run(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
        self.assertIn("test_site_seo.py", reason)

    @planted_fault("tool-tests")
    def test_planted_fault_failing_tool_test(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-tools-") as tmp:
            root = Path(tmp)
            (root / "tools/demo").mkdir(parents=True)
            (root / "tools/demo/test_demo.py").write_text(
                "import unittest\nclass T(unittest.TestCase):\n    def test_planted(self):\n        self.fail('planted')\n",
                encoding="utf-8",
            )
            reason = self.assertFails(gate.check_tool_tests(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
        self.assertIn("tools/demo", reason)

    @planted_fault("tool-tests")
    def test_planted_fault_failing_packaging_test(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-tools-") as tmp:
            root = Path(tmp)
            (root / "packaging").mkdir()
            (root / "packaging/test_demo.py").write_text(
                "import unittest\nclass T(unittest.TestCase):\n    def test_planted(self):\n        self.fail('planted')\n",
                encoding="utf-8",
            )
            reason = self.assertFails(gate.check_tool_tests(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
        self.assertIn("packaging", reason)

    @planted_fault("tool-tests")
    def test_planted_fault_failing_crate_tool_test(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-tools-") as tmp:
            root = Path(tmp)
            for rel in ("crates/demo/tools", "crates/other/tools/tests"):
                (root / rel).mkdir(parents=True)
                (root / rel / "test_demo.py").write_text(
                    "import unittest\nclass T(unittest.TestCase):\n    def test_planted(self):\n        self.fail('planted')\n",
                    encoding="utf-8",
                )
            reason = self.assertFails(gate.check_tool_tests(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
        self.assertIn("crates/demo/tools", reason)
        self.assertIn("crates/other/tools/tests", reason)

    @planted_fault("tool-tests")
    def test_planted_fault_failing_nested_tool_test(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-tools-") as tmp:
            root = Path(tmp)
            for rel in ("tools/evals/shield", "crates/demo/tools/deep/er"):
                (root / rel).mkdir(parents=True)
                (root / rel / "test_nested.py").write_text(
                    "import unittest\nclass T(unittest.TestCase):\n    def test_planted(self):\n        self.fail('planted')\n",
                    encoding="utf-8",
                )
            reason = self.assertFails(gate.check_tool_tests(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
        self.assertIn("tools/evals/shield", reason)
        self.assertIn("crates/demo/tools/deep/er", reason)

    def test_each_tool_test_runs_one_time(self) -> None:
        counting = (
            "import pathlib, unittest\n"
            "class T(unittest.TestCase):\n"
            "    def test_count(self):\n"
            "        with open(pathlib.Path(__file__).resolve().parents[{up}] / 'runs.log', 'a') as log:\n"
            "            log.write(__file__ + '\\n')\n"
        )
        with tempfile.TemporaryDirectory(prefix="weavon-tools-") as tmp:
            root = Path(tmp)
            tests = {"tools/bench/test_top.py": 2, "tools/bench/omnidoc/test_package.py": 3, "tools/bench/ocr/test_plain.py": 3}
            (root / "tools/bench/omnidoc").mkdir(parents=True)
            (root / "tools/bench/ocr").mkdir()
            (root / "tools/bench/omnidoc/__init__.py").write_text("", encoding="utf-8")
            for rel, up in tests.items():
                (root / rel).write_text(counting.format(up=up), encoding="utf-8")
            self.assertPasses(gate.check_tool_tests(gate.GateContext(root=root, profile="ci", log_path=root / "log")))
            runs = sorted(Path(line).resolve().relative_to(root.resolve()).as_posix() for line in (root / "runs.log").read_text(encoding="utf-8").splitlines())
        self.assertEqual(runs, sorted(tests))

    def test_tool_tests_skip_caches_and_hidden_folders(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-tools-") as tmp:
            root = Path(tmp)
            for rel in ("tools/demo/__pycache__", "tools/.venv/lib", "tools/demo/node_modules/pkg", "tools/measure"):
                (root / rel).mkdir(parents=True, exist_ok=True)
                (root / rel / "test_skipped.py").write_text(
                    "import unittest\nclass T(unittest.TestCase):\n    def test_planted(self):\n        self.fail('planted')\n",
                    encoding="utf-8",
                )
            self.assertPasses(gate.check_tool_tests(gate.GateContext(root=root, profile="ci", log_path=root / "log")))


@unittest.skipIf(os.name == "nt", "the probe is for POSIX temporary folders")
class TempFolderTests(unittest.TestCase):
    """The gate moves the tests away from a temporary folder without pipes, links or modes."""

    def test_posix_folder_keeps_each_feature(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-probe-test-", dir="/tmp") as tmp:
            self.assertEqual(gate.missing_temp_features(Path(tmp)), [])

    def test_missing_pipes_are_found(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-probe-test-", dir="/tmp") as tmp, \
                mock.patch.object(gate.os, "mkfifo", side_effect=OSError(45, "Operation not supported")):
            self.assertEqual(gate.missing_temp_features(Path(tmp)), ["named pipes"])

    def test_bad_folder_moves_to_the_target_folder_with_one_line(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-probe-test-", dir="/tmp") as tmp:
            bad = Path(tmp) / "exfat"
            bad.mkdir()
            real = gate.missing_temp_features
            fake = lambda folder: ["named pipes", "hard links"] if folder == bad else real(folder)
            with mock.patch.object(gate, "missing_temp_features", side_effect=fake), \
                    mock.patch.dict(gate.os.environ, {"CARGO_TARGET_DIR": str(Path(tmp) / "target")}):
                folder, message = gate.choose_temp_folder(bad)
        self.assertEqual(folder, Path(tmp) / "target/tmp")
        self.assertIn("has no named pipes or hard links, so the tests use", message)

    def test_no_good_folder_is_one_clear_error(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-probe-test-", dir="/tmp") as tmp, \
                mock.patch.object(gate, "missing_temp_features", return_value=["named pipes"]), \
                mock.patch.dict(gate.os.environ, {"CARGO_TARGET_DIR": str(Path(tmp) / "target")}):
            folder, message = gate.choose_temp_folder(Path(tmp))
        self.assertIsNone(folder)
        self.assertIn("no other folder has them", message)
        self.assertIn("Set TMPDIR to a folder on a POSIX file system", message)

    def test_gate_reports_the_move_and_sets_tmpdir_for_the_checks(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-probe-test-", dir="/tmp") as tmp:
            good = Path(tmp) / "good"
            good.mkdir()
            seen: list[str | None] = []
            check = gate.Check("probe-env", lambda ctx: seen.append(os.environ.get("TMPDIR")) or gate.PASSED, ("local",), "demo")
            out = io.StringIO()
            with mock.patch.object(gate, "choose_temp_folder", return_value=(good, "the temporary folder X has no named pipes, so the tests use Y")), \
                    mock.patch.object(gate, "CHECKS_BY_NAME", {"probe-env": check}), \
                    mock.patch.dict(gate.os.environ, {}), contextlib.redirect_stdout(out):
                code = gate.main(["--check", "probe-env"])
        self.assertEqual(code, 0)
        self.assertEqual(seen, [str(good)])
        self.assertIn("gate: the temporary folder X has no named pipes, so the tests use Y", out.getvalue())


class PlantedFaultCoverageTests(GateTestCase):
    def test_each_check_has_a_planted_fault(self) -> None:
        missing = sorted(set(gate.CHECKS_BY_NAME) - set(PLANTED))
        self.assertEqual(missing, [], "each check in scripts/gate.py needs a @planted_fault test in scripts/test_gate.py")
        unknown = sorted(set(PLANTED) - set(gate.CHECKS_BY_NAME))
        self.assertEqual(unknown, [], "a @planted_fault test names a check that does not exist")


if __name__ == "__main__":
    unittest.main()
