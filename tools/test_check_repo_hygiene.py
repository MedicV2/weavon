#!/usr/bin/env python3
"""Planted-fault unit tests for tools/check_repo_hygiene.py."""

from __future__ import annotations

import contextlib
import io
import json
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_repo_hygiene as hygiene  # noqa: E402
import hygiene_rust  # noqa: E402


def make_clean_repo(base: Path) -> Path:
    (base / "docs").mkdir(parents=True)
    (base / "crates/weavon-demo/src").mkdir(parents=True)
    (base / "third_party/licences").mkdir(parents=True)

    (base / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["crates/weavon-demo"]\n\n'
        '[workspace.package]\nversion = "0.3.0"\n',
        encoding="utf-8",
    )
    (base / "Cargo.lock").write_text(
        'version = 4\n\n[[package]]\nname = "dep-ok"\nversion = "1.0.0"\n',
        encoding="utf-8",
    )
    (base / "README.md").write_text(
        "# Weavon\n\nTargets Pandoc 3.14. See `docs/GUIDE.md`.\n",
        encoding="utf-8",
    )
    (base / "CHANGELOG.md").write_text(
        "# Changelog\n\n"
        "## [0.3.0] - 2026-12-07\n\n"
        "- Targets Pandoc 3.14 (`--compat=pandoc-3.13` stays as an alias).\n\n"
        "## [0.1.0] - 2026-11-30\n\n"
        "- Compatible with Pandoc 3.13. Project renamed from Randoc.\n",
        encoding="utf-8",
    )
    (base / "docs/GUIDE.md").write_text(
        "# Guide\n\nSee `crates/weavon-demo/src/lib.rs`.\n",
        encoding="utf-8",
    )
    (base / "AGENTS.md").write_text(
        "| Path | Content |\n| --- | --- |\n| `crates/` | Crates |\n| `docs/` | Docs |\n| `third_party/licences/` | Licences |\n",
        encoding="utf-8",
    )
    (base / "docs/ISSUES.md").write_text(
        "# Issues\n\n"
        "## Open divergences\n\n"
        "| ID | Area | Difference | State |\n"
        "| --- | --- | --- | --- |\n"
        "| I-DEMO-01 | Demo | Open item | Open. |\n\n"
        "## Closed rows\n\n"
        "| ID | Area | Difference | State |\n"
        "| --- | --- | --- | --- |\n"
        "| I-DEMO-02 | Demo | Fixed item | Closed by PR 1. |\n",
        encoding="utf-8",
    )
    (base / "third_party/licences/dep-ok.txt").write_text("MIT License\n", encoding="utf-8")
    (base / "THIRD_PARTY_NOTICES.md").write_text(
        "# Third-party notices\n\n"
        "| Material | Source | Licence | Where | Licence text |\n"
        "| --- | --- | --- | --- | --- |\n"
        "| Helper (dependency) | `dep-ok` 1.0.0 | MIT | `crates/weavon-demo` | [`dep-ok`](third_party/licences/dep-ok.txt) |\n",
        encoding="utf-8",
    )
    (base / "crates/weavon-demo/Cargo.toml").write_text(
        '[package]\nname = "weavon-demo"\nversion = "0.3.0"\nreadme = "README.md"\n',
        encoding="utf-8",
    )
    (base / "crates/weavon-demo/README.md").write_text(
        "# weavon-demo\n\nSee [repo](https://github.com/weavon/weavon) and [src](src/lib.rs).\n",
        encoding="utf-8",
    )
    (base / "crates/weavon-demo/src/lib.rs").write_text(
        "//! Demo crate targeting Pandoc 3.14.\npub fn ok() {}\n",
        encoding="utf-8",
    )
    return base


class RepoHygieneTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="weavon-hygiene-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)

    def test_clean_repo_passes_all_checks(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "pyproject.toml").write_text(
            'classifiers = ["Programming Language :: Python :: 3.13"]\n',
            encoding="utf-8",
        )
        results = hygiene.run_checks(root)
        for name, findings in results.items():
            self.assertEqual(findings, [], f"{name}: {findings}")

    def test_planted_pandoc_3_13_in_doc_and_crate_comment_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "docs/GUIDE.md").write_text("# Guide\n\nTargets Pandoc 3.13.\n", encoding="utf-8")
        (root / "crates/weavon-demo/src/lib.rs").write_text(
            "//! Demo crate for Pandoc 3.13.\npub fn ok() {}\n",
            encoding="utf-8",
        )
        findings = hygiene.check_pandoc_version(root)
        self.assertTrue(any("docs/GUIDE.md:3:" in f for f in findings), findings)
        self.assertTrue(any("crates/weavon-demo/src/lib.rs:1:" in f for f in findings), findings)

    def test_planted_pandoc_3_13_in_a_rust_test_comment_fails_and_a_string_passes(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "crates/weavon-demo/src/lib.rs").write_text(
            "#[test]\nfn t() {\n    // The expected value is from Pandoc 3.13.\n"
            "    assert_eq!(version(\"pandoc 3.13\"), 1);\n}\n",
            encoding="utf-8",
        )
        findings = hygiene.check_pandoc_version(root)
        self.assertEqual([f.split(" ", 1)[0] for f in findings], ["crates/weavon-demo/src/lib.rs:3:"], findings)

    def test_planted_rust_identifier_naming_pandoc_3_13_fails_and_the_alias_passes(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "crates/weavon-demo/src/lib.rs").write_text(
            "#[test]\nfn messages_match_pandoc_3_13() {}\nfn typst_matches_pandoc_313() {}\n"
            "const M: i32 = WEAVON_MODE_COMPAT_PANDOC_3_13;\nfn s() -> &'static str { \"pandoc_3_13\" }\n",
            encoding="utf-8",
        )
        findings = hygiene.check_pandoc_version(root)
        self.assertEqual(
            [f.split(" ", 1)[0] for f in findings],
            ["crates/weavon-demo/src/lib.rs:2:", "crates/weavon-demo/src/lib.rs:3:"],
            findings,
        )

    def test_committed_baseline_fails_on_a_new_unmarked_line(self) -> None:
        baseline = json.loads((hygiene.ROOT / hygiene.DEFAULT_BASELINE_REL).read_text(encoding="utf-8"))
        results = {"pandoc-version": ["docs/GUIDE.md:3: stale Pandoc 3.13 reference: Targets Pandoc 3.13."]}
        errors = hygiene.evaluate_with_baseline(results, baseline)
        self.assertIn("[pandoc-version] docs/GUIDE.md:3: stale Pandoc 3.13 reference: Targets Pandoc 3.13.", errors)

    def test_baseline_entry_without_a_reason_fails(self) -> None:
        baseline = {"checks": {"pandoc-version": {"site/page.html": {"count": 1}}}}
        results = {"pandoc-version": ["site/page.html:1: stale Pandoc 3.13 reference: <p>Pandoc 3.13</p>"]}
        errors = hygiene.evaluate_with_baseline(results, baseline)
        self.assertTrue(any("baseline entry for 'site/page.html' needs a reason" in e for e in errors), errors)

    def test_other_tool_versions_3_13_pass(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / ".github").mkdir()
        (root / ".github/bench.yml").write_text(
            '      - uses: actions/setup-python@v5\n        with:\n          python-version: "3.13"\n',
            encoding="utf-8",
        )
        (root / "docs/result.json").write_text(
            '{\n  "pandoc": "3.14",\n  "python": "3.13.18",\n  "tool": "pandoc"\n}\n',
            encoding="utf-8",
        )
        (root / "docs/GUIDE.md").write_text(
            "# Guide\n\nThe Pandoc 3.14 oracle runs under Python < 3.13 and Node.js 3.13.\n\n"
            "Upgrade libfoo to 3.13 first.\n",
            encoding="utf-8",
        )
        self.assertEqual(hygiene.check_pandoc_version(root), [])

    def test_planted_true_pandoc_3_13_references_fail(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "docs/GUIDE.md").write_text(
            "# Guide\n\n"
            "Targets Pandoc 3.13.\n"
            "Run `env/oracle/pandoc-3.13-arm64/bin/pandoc` as the oracle.\n"
            "Python 3.13 runs Pandoc 3.13 here.\n",
            encoding="utf-8",
        )
        (root / "crates/weavon-demo/src/lib.rs").write_text(
            "//! Matches the output that Pandoc\n//! 3.13 gave for this input.\npub fn ok() {}\n",
            encoding="utf-8",
        )
        findings = hygiene.check_pandoc_version(root)
        for where in ("docs/GUIDE.md:3:", "docs/GUIDE.md:4:", "docs/GUIDE.md:5:", "crates/weavon-demo/src/lib.rs:2:"):
            self.assertTrue(any(where in f for f in findings), (where, findings))

    def test_closed_issue_row_is_history_only_when_it_names_its_release(self) -> None:
        root = make_clean_repo(self.tmp)
        issues = root / "docs/ISSUES.md"
        issues.write_text(
            issues.read_text(encoding="utf-8")
            + "| I-DEMO-03 | Demo | Matches Pandoc 3.13 widths. | Closed in v0.1.0. |\n"
            + "| I-DEMO-04 | Demo | Matches Pandoc 3.13 widths. | Closed. |\n",
            encoding="utf-8",
        )
        findings = hygiene.check_pandoc_version(root)
        self.assertEqual([f.split(" ", 1)[0] for f in findings], ["docs/ISSUES.md:15:"], findings)

    def test_facts_history_block_permits_lines_inside_and_flags_lines_after(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "docs/GUIDE.md").write_text(
            "# Guide\n\n"
            "<!-- facts:history-start -->Measured with Pandoc 3.13 on 2026-12-05.<!-- facts:history-end -->\n"
            "# facts:history-start\n"
            "Recorded in Pandoc 3.13 compat mode by randoc.\n"
            "# facts:history-end\n"
            "\n"
            "Targets Pandoc 3.13 and randoc.\n",
            encoding="utf-8",
        )
        pandoc = hygiene.check_pandoc_version(root)
        old = hygiene.check_old_name(root)
        self.assertEqual([f.split(" ", 1)[0] for f in pandoc], ["docs/GUIDE.md:8:"], pandoc)
        self.assertEqual([f.split(" ", 1)[0] for f in old], ["docs/GUIDE.md:8:"], old)

    def test_facts_check_files_that_quote_other_lines_are_not_counted(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "spec").mkdir()
        (root / "spec/facts-allowlist.json").write_text(
            '{"entries": [{"path": "x.py", "text": "Source env/env.sh for the Pandoc 3.13 oracle."}]}\n',
            encoding="utf-8",
        )
        (root / "spec/other.json").write_text('{"oracle": "Pandoc 3.13"}\n', encoding="utf-8")
        self.assertEqual(
            [f.split(" ", 1)[0] for f in hygiene.check_pandoc_version(root)], ["spec/other.json:1:"]
        )
        self.assertEqual(hygiene.check_local_paths(root), [])

    def test_planted_old_name_fails_outside_history(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "docs/GUIDE.md").write_text(
            "# Guide\n\nRun randoc or vertir on inputs.\n",
            encoding="utf-8",
        )
        findings = hygiene.check_old_name(root)
        self.assertTrue(any("docs/GUIDE.md:3:" in f for f in findings), findings)

    def test_planted_local_path_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "docs/GUIDE.md").write_text(
            "# Guide\n\nSource env/env.sh or inspect /Volumes/Disk/x and /Users/alice/y.\n",
            encoding="utf-8",
        )
        findings = hygiene.check_local_paths(root)
        self.assertTrue(any("docs/GUIDE.md:3:" in f for f in findings), findings)

    def test_users_prefix_literal_passes_and_real_user_path_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "tools").mkdir()
        (root / "tools/verify.py").write_text(
            'def leaked(arg):\n    return "/Users/" in arg or \'/Users/\' in arg\n',
            encoding="utf-8",
        )
        (root / "tools/test_verify.py").write_text(
            'PLANTED = "/Users/NAME/weavon"\nLEAK = "/Users/alice/weavon"\nWINDOWS = "C:/Users/runner/x"\n',
            encoding="utf-8",
        )
        findings = hygiene.check_local_paths(root)
        self.assertEqual(findings, ["tools/test_verify.py:2: local machine path '/Users/'"], findings)

    def test_planted_missing_doc_path_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "docs/GUIDE.md").write_text(
            "# Guide\n\nSee `crates/weavon-demo/src/missing.rs`.\n",
            encoding="utf-8",
        )
        (root / "crates/weavon-demo/src/lib.rs").write_text(
            "//! Delegates to `gone.rs`.\npub fn ok() {}\n",
            encoding="utf-8",
        )
        findings = hygiene.check_doc_paths(root)
        self.assertTrue(any("docs/GUIDE.md:3:" in f and "missing.rs" in f for f in findings), findings)
        self.assertTrue(any("crates/weavon-demo/src/lib.rs:1:" in f and "gone.rs" in f for f in findings), findings)

    def test_each_tracked_markdown_file_names_paths_that_exist(self) -> None:
        root = make_clean_repo(self.tmp)
        write(root, "assets/logo.svg", "<svg/>\n")
        write(root, "tools/demo/README.md", "Run `tools/demo/gone.py` with `assets/logo.svg` and `assets/gone.svg`.\n")
        self.assertEqual(hygiene.check_doc_paths(root), [
            "tools/demo/README.md:1: referenced repository path 'tools/demo/gone.py' does not exist",
            "tools/demo/README.md:1: referenced repository path 'assets/gone.svg' does not exist",
        ])

    def test_placeholders_protocol_names_and_cargo_output_are_not_paths(self) -> None:
        root = make_clean_repo(self.tmp)
        write(root, "plugins/packs/Cargo.toml", "[workspace]\n")
        write(root, "tools/demo/run.py", "x\n")
        write(root, "plugins/packs/README.md", "Build `plugins/packs/target/wasm32-unknown-unknown/release/x.wasm`.\n"
              "Call `tools/list` and `tools/call`. Add `tools/demo/test_suite_NAME.py`.\n"
              "Read `crates/weavon-demo/src/target/gone.rs`.\n")
        self.assertEqual(hygiene.check_doc_paths(root), [
            "plugins/packs/README.md:3: referenced repository path 'crates/weavon-demo/src/target/gone.rs' does not exist",
        ])

    def test_planted_stale_notice_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "third_party/licences/stale.txt").write_text("MIT\n", encoding="utf-8")
        findings = hygiene.check_notices_wrapper(root)
        self.assertTrue(any("third_party/licences/stale.txt:1:" in f for f in findings), findings)

    def test_planted_closed_by_in_open_issues_table_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "docs/ISSUES.md").write_text(
            "# Issues\n\n"
            "## Open divergences\n\n"
            "| ID | Area | Difference | State |\n"
            "| --- | --- | --- | --- |\n"
            "| I-DEMO-01 | Demo | Stale item | Open. Closed by PR 9. |\n\n"
            "## Closed rows\n\n"
            "| ID | Area | Difference | State |\n"
            "| --- | --- | --- | --- |\n"
            "| I-DEMO-02 | Demo | Fixed item | Closed by PR 1. |\n",
            encoding="utf-8",
        )
        findings = hygiene.check_issues_table(root)
        self.assertTrue(any("docs/ISSUES.md:7:" in f and "I-DEMO-01" in f for f in findings), findings)

    def test_planted_broken_crate_readme_relative_link_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "crates/weavon-demo/README.md").write_text(
            "# weavon-demo\n\nSee [guide](docs/GUIDE.md) and [missing](PROGRESS.md).\n",
            encoding="utf-8",
        )
        findings = hygiene.check_crate_readme_links(root)
        self.assertTrue(
            any("crates/weavon-demo/README.md:3:" in f and "docs/GUIDE.md" in f for f in findings),
            findings,
        )
        self.assertTrue(
            any("crates/weavon-demo/README.md:3:" in f and "PROGRESS.md" in f for f in findings),
            findings,
        )

    def test_a_folder_with_no_row_in_its_map_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        for rel in ("plugins/vim/plugin.vim", "packaging/scoop/weavon.json", "tools/evals/corpus.py"):
            write(root, rel, "x\n")
        write(root, "AGENTS.md", "| Path | Content |\n| --- | --- |\n| `crates/` | Crates |\n| `docs/` | Docs |\n"
              "| `third_party/licences/` | Licences |\n\nThe Vim plugin is in `plugins/vim/`.\n")
        write(root, "docs/README.md", "| Tool | Purpose |\n| --- | --- |\n| `tools/site/` | Site |\n")
        findings = hygiene.run_checks(root, only=["repo-map"])["repo-map"]
        self.assertCountEqual(findings, [
            "AGENTS.md:1: folder `packaging/` has no row",
            "AGENTS.md:1: folder `packaging/scoop/` has no row",
            "AGENTS.md:1: folder `plugins/` has no row",
            "AGENTS.md:1: folder `plugins/vim/` has no row",
            "AGENTS.md:1: folder `tools/` has no row",
            "docs/README.md:1: folder `tools/evals/` has no row",
        ])

    def test_a_row_of_the_folder_or_of_a_path_in_it_passes(self) -> None:
        root = make_clean_repo(self.tmp)
        for rel in ("plugins/vim/plugin.vim", "tools/evals/corpus.py", "tools/changelog/join.py"):
            write(root, rel, "x\n")
        write(root, "AGENTS.md", "| Path | Content |\n| --- | --- |\n| `crates/` | Crates |\n| `docs/` | Docs |\n"
              "| `third_party/licences/` | Licences |\n| `plugins/vim/` | Vim |\n| `tools/` | Tools |\n")
        write(root, "docs/README.md", "| Tool | Purpose |\n| --- | --- |\n"
              "| [`../tools/evals/README.md`](../tools/evals/README.md) | Evals |\n| `tools/changelog/join.py` | Join |\n")
        self.assertEqual(hygiene.run_checks(root, only=["repo-map"])["repo-map"], [])

    def test_only_the_expected_broken_link_in_the_parity_input_passes(self) -> None:
        root = make_clean_repo(self.tmp)
        fixture = "crates/weavon-c/tests/parity/notes.md"
        write(root, fixture, "[summary](#sumary) and [other](#other)\n")
        write(root, "docs/GUIDE.md", "[summary](#sumary)\n")
        self.assertEqual(hygiene.run_checks(root, only=["doc-anchors"])["doc-anchors"], [
            f"{fixture}:1: link '#other' names no heading in {fixture}",
            "docs/GUIDE.md:1: link '#sumary' names no heading in docs/GUIDE.md",
        ])

    def test_a_local_link_to_a_missing_heading_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        write(root, "docs/BENCH.md", "# Bench\n\n## <!-- fact:v -->Weavon v0.3.1<!-- /fact -->\n\n## Size and `--speed`\n\n"
              "## Size and `--speed`\n\n```\n## Not a heading\n```\n\n# Links {#top}\n")
        write(root, "docs/GUIDE.md", "# Guide\n\nSee [a](BENCH.md#weavon-v031), [b](BENCH.md#size-and---speed-1), [c](#guide), "
              "[d](BENCH.md#top), [e](https://example.org/BENCH.md#gone), and `[f](#gone)`.\n\n"
              "Old: [g](BENCH.md#weavon-v030), [h](BENCH.md#not-a-heading), [i](#size-and---speed).\n")
        self.assertEqual(hygiene.run_checks(root, only=["doc-anchors"])["doc-anchors"], [
            "docs/GUIDE.md:5: link 'BENCH.md#weavon-v030' names no heading in docs/BENCH.md",
            "docs/GUIDE.md:5: link 'BENCH.md#not-a-heading' names no heading in docs/BENCH.md",
            "docs/GUIDE.md:5: link '#size-and---speed' names no heading in docs/GUIDE.md",
        ])

    def test_history_marker_permits_marked_line_and_flags_unmarked_line(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "docs/GUIDE.md").write_text(
            "# Guide\n\n"
            "Copied from Pandoc 3.13 originally. <!-- history -->\n"
            "Current target is Pandoc 3.13.\n",
            encoding="utf-8",
        )
        findings = hygiene.check_pandoc_version(root)
        self.assertEqual(len(findings), 1, findings)
        self.assertIn("docs/GUIDE.md:4:", findings[0])

    def test_ratchet_passes_when_counts_match_baseline_exactly(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "site").mkdir()
        (root / "site/page.html").write_text("<p>Pandoc 3.13</p>\n<p>Pandoc 3.13</p>\n", encoding="utf-8")
        baseline = {
            "checks": {
                "pandoc-version": {
                    "site/": {"count": 2, "reason": "test"},
                }
            }
        }
        results = hygiene.run_checks(root, only=["pandoc-version"])
        errors = hygiene.evaluate_with_baseline(results, baseline)
        self.assertEqual(errors, [])

    def test_planted_ratchet_increase_above_baseline_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "site").mkdir()
        (root / "site/page.html").write_text(
            "<p>Pandoc 3.13</p>\n<p>Pandoc 3.13</p>\n<p>Pandoc 3.13</p>\n",
            encoding="utf-8",
        )
        baseline = {
            "checks": {
                "pandoc-version": {
                    "site/": {"count": 2, "reason": "test"},
                }
            }
        }
        results = hygiene.run_checks(root, only=["pandoc-version"])
        errors = hygiene.evaluate_with_baseline(results, baseline)
        self.assertTrue(any("baseline exceeded for 'site/'" in e for e in errors), errors)
        self.assertTrue(any("site/page.html:3:" in e for e in errors), errors)

    def test_planted_ratchet_decrease_below_baseline_without_lowering_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "site").mkdir()
        (root / "site/page.html").write_text("<p>Pandoc 3.13</p>\n", encoding="utf-8")
        baseline = {
            "checks": {
                "pandoc-version": {
                    "site/": {"count": 2, "reason": "test"},
                }
            }
        }
        results = hygiene.run_checks(root, only=["pandoc-version"])
        errors = hygiene.evaluate_with_baseline(results, baseline)
        self.assertTrue(any("baseline stale for 'site/'" in e and "found 1, baseline is 2" in e for e in errors), errors)

    def test_out_dir_env_inside_include_macros_passes(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "crates/weavon-demo/src/lib.rs").write_text(
            '//! Demo crate targeting Pandoc 3.14.\n'
            'include!(concat!(env!("OUT_DIR"), "/table.rs"));\n'
            'static BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/blob.bin"));\n'
            'static TEXT: &str = include_str!(\n'
            '    concat!(\n'
            '        env!("OUT_DIR"),\n'
            '        "/text.txt",\n'
            '    )\n'
            ');\n',
            encoding="utf-8",
        )
        findings = hygiene.check_out_dir_env(root)
        self.assertEqual(findings, [])

    def test_planted_out_dir_env_as_value_fails(self) -> None:
        root = make_clean_repo(self.tmp)
        (root / "crates/weavon-demo/src/lib.rs").write_text(
            '//! Demo crate targeting Pandoc 3.14.\n'
            'pub fn bad_direct() -> &\'static str { env!("OUT_DIR") }\n'
            'const BAD_CONCAT: &str = concat!(env!("OUT_DIR"), "/x");\n',
            encoding="utf-8",
        )
        findings = hygiene.check_out_dir_env(root)
        self.assertEqual(len(findings), 2, findings)
        self.assertTrue(
            any("crates/weavon-demo/src/lib.rs:2:" in f and "embed the generated data" in f for f in findings),
            findings,
        )
        self.assertTrue(
            any("crates/weavon-demo/src/lib.rs:3:" in f and "embed the generated data" in f for f in findings),
            findings,
        )


def write(root: Path, rel: str, text: str) -> None:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def run_main(*argv: str) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = hygiene.main(list(argv))
    return code, out.getvalue(), err.getvalue()


class RustCountTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="weavon-counts-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.root = make_clean_repo(self.tmp)

    def counts(self, rule: str) -> dict[str, int]:
        hits = hygiene.collect_findings(self.root, [rule])[rule]
        self.assertIsNotNone(hits)
        return dict(hygiene_rust.count_by_crate(hits))

    def test_file_of_1001_lines_counts_and_1000_lines_pass(self) -> None:
        write(self.root, "crates/weavon-demo/src/big.rs", "fn f() {}\n" * 1001)
        write(self.root, "crates/weavon-demo/src/ok.rs", "fn f() {}\n" * 1000)
        self.assertEqual(self.counts("file-lines"), {"weavon-demo": 1})

    def test_test_lines_generated_marker_and_data_dir_do_not_count(self) -> None:
        body = "fn f() {}\n" * 600
        write(self.root, "crates/weavon-demo/src/inline.rs", f"{body}#[cfg(test)]\nmod checks {{\n{body}}}\n")
        write(self.root, "crates/weavon-demo/src/named.rs", f"{body}mod tests {{\n{body}}}\n")
        write(self.root, "crates/weavon-demo/src/tests.rs", "fn f() {}\n" * 1500)
        write(self.root, "crates/weavon-demo/src/gen.rs", "// @generated\n" + "fn f() {}\n" * 1500)
        write(self.root, "crates/weavon-demo/data/table.rs", "fn f() {}\n" * 1500)
        self.assertEqual(self.counts("file-lines"), {})

    def test_a_data_folder_under_src_is_source_and_counts(self) -> None:
        write(self.root, "crates/weavon-demo/src/include/data/json.rs", "fn f() {}\n" * 1001)
        self.assertEqual(self.counts("file-lines"), {"weavon-demo": 1})

    def test_a_format_id_file_without_the_format_list_stops_the_rule_with_one_line(self) -> None:
        write(self.root, "crates/weavon-core/src/format_id.rs", "pub enum FormatId {}\n")
        write(self.root, "crates/weavon-demo/src/lib.rs", 'fn f() -> bool {\n    name == "markdown"\n}\n')
        code, out, err = run_main("--root", str(self.root), "--no-baseline", "--rule", "format-string")
        self.assertEqual((code, out), (1, ""))
        self.assertEqual(err.count("\n"), 1, err)
        self.assertIn("crates/weavon-core/src/format_id.rs", err)
        self.assertIn("format_ids!", err)

    def test_cfg_test_child_module_file_is_a_test_file(self) -> None:
        write(self.root, "crates/weavon-demo/src/lib.rs", "pub fn ok() {}\n#[cfg(test)]\nmod checks;\n")
        write(self.root, "crates/weavon-demo/src/checks.rs", "fn f() {}\n" * 1500)
        self.assertEqual(self.counts("file-lines"), {})

    def test_lexer_ignores_braces_in_strings_chars_and_comments(self) -> None:
        write(
            self.root,
            "crates/weavon-demo/src/lex.rs",
            'fn a() -> &\'static str { r#"} #[cfg(test)] mod x {"# }\n'
            "fn b() -> char { '{' }\n"
            "/* nested /* } */ still comment } */\n"
            'fn c() -> &\'static str { "\\" } mod tests {" }\n'
            + "fn f() {}\n" * 1001,
        )
        self.assertEqual(self.counts("file-lines"), {"weavon-demo": 1})

    def test_test_file_of_2001_lines_counts(self) -> None:
        write(self.root, "crates/weavon-demo/tests/long.rs", "fn f() {}\n" * 2001)
        write(self.root, "crates/weavon-demo/tests/fine.rs", "fn f() {}\n" * 2000)
        self.assertEqual(self.counts("test-file-lines"), {"weavon-demo": 1})

    def function_of(self, lines: int, body: str = "    let x = 1;\n") -> str:
        return "fn long() {\n" + body * (lines - 2) + "}\n"

    def test_function_above_200_lines_counts_and_test_functions_do_not(self) -> None:
        write(self.root, "crates/weavon-demo/src/a.rs", self.function_of(201))
        write(self.root, "crates/weavon-demo/src/b.rs", self.function_of(200))
        write(self.root, "crates/weavon-demo/src/c.rs", "#[cfg(test)]\nmod tests {\n" + self.function_of(300) + "}\n")
        self.assertEqual(self.counts("fn-lines"), {"weavon-demo": 1})
        self.assertEqual(self.counts("flat-match"), {})

    def test_code_that_also_builds_without_cfg_test_counts(self) -> None:
        cfgs = {
            "any.rs": '#[cfg(any(test, feature = "test-hooks"))]\n',
            "not_any.rs": '#[cfg(not(any(test, feature = "test-hooks")))]\n',
            "inner_any.rs": '#![cfg(any(test, feature = "test-hooks"))]\n',
            "all.rs": '#[cfg(all(test, feature = "test-hooks"))]\n',
            "not_not.rs": "#[cfg(not(not(test)))]\n",
            "inner_all.rs": "#![cfg(all(unix, test))]\n",
        }
        for name, cfg in cfgs.items():
            write(self.root, f"crates/weavon-demo/src/{name}", cfg + self.function_of(201))
        hits = hygiene.collect_findings(self.root, ["fn-lines"])["fn-lines"]
        self.assertEqual(
            sorted(text.split(":", 1)[0] for _, text in hits),
            ["crates/weavon-demo/src/any.rs", "crates/weavon-demo/src/inner_any.rs", "crates/weavon-demo/src/not_any.rs"],
        )

    def test_flat_match_function_moves_from_fn_lines_to_flat_match(self) -> None:
        arms = "".join(f"        Kind::K{i} => handle_{i}(x),\n" for i in range(210))
        flat = f"fn dispatch(x: u8) -> u8 {{\n    match kind(x) {{\n{arms}    }}\n}}\n"
        write(self.root, "crates/weavon-demo/src/flat.rs", flat)
        long_arm = "        Kind::Z => {\n            let a = 1;\n            let b = 2;\n            a + b\n        }\n"
        mixed = flat.replace("    }\n}\n", long_arm + "    }\n}\n")
        write(self.root, "crates/weavon-demo/src/mixed.rs", mixed)
        self.assertEqual(self.counts("flat-match"), {"weavon-demo": 1})
        self.assertEqual(self.counts("fn-lines"), {"weavon-demo": 1})

    def test_allow_without_reason_counts_outside_tests_only(self) -> None:
        write(
            self.root,
            "crates/weavon-demo/src/lib.rs",
            "#[allow(dead_code)]\nfn a() {}\n"
            '#[allow(dead_code, reason = "kept for the C ABI")]\nfn b() {}\n'
            "#![allow(clippy::unwrap_used)]\n"
            "#[cfg(test)]\nmod tests {\n    #[allow(dead_code)]\n    fn c() {}\n}\n",
        )
        write(self.root, "crates/weavon-demo/tests/t.rs", "#![allow(clippy::unwrap_used)]\n")
        self.assertEqual(self.counts("allow-reason"), {"weavon-demo": 2})

    def test_ignore_without_reason_counts(self) -> None:
        write(
            self.root,
            "crates/weavon-demo/tests/t.rs",
            '#[test]\n#[ignore]\nfn a() { assert!(true); }\n#[test]\n#[ignore = "needs the oracle"]\nfn b() { assert!(true); }\n',
        )
        self.assertEqual(self.counts("ignore-reason"), {"weavon-demo": 1})

    def test_helper_copy_counts_the_same_name_in_two_crates(self) -> None:
        for crate in ("weavon-demo", "weavon-other"):
            write(self.root, f"crates/{crate}/src/lib.rs", "pub(crate) struct BoxError(Box<u8>);\nfn app_err(m: &str) -> u8 { 1 }\n")
        write(self.root, "crates/weavon-demo/src/solo.rs", "fn app_err_solo() {}\nfn stringify() {}\n")
        self.assertEqual(self.counts("helper-copy"), {"weavon-demo": 2, "weavon-other": 2})

    def test_helper_copy_counts_markup_escapers_and_same_body_shape(self) -> None:
        escaper = 'fn {name}(s: &str) -> String {{\n    s.replace("&", "&amp;")\n     .replace("<", "&lt;")\n}}\n'
        latex = 'fn escape(s: &str) -> String {\n    s.replace("\\\\", "x")\n}\n'
        write(self.root, "crates/weavon-demo/src/a.rs", escaper.format(name="escape_text") + latex)
        write(self.root, "crates/weavon-other/src/a.rs", escaper.format(name="escape_text") + latex)
        shape = "fn {name}(a: u32, b: u32) -> u32 {{\n" + "".join(f"    let v{i} = a * {i} + b - {i};\n" for i in range(12)) + "    v0 + v1\n}}\n"
        write(self.root, "crates/weavon-demo/src/b.rs", shape.format(name="first"))
        write(self.root, "crates/weavon-other/src/b.rs", shape.format(name="second"))
        write(self.root, "crates/weavon-other/src/c.rs", "fn tiny(a: u32) -> u32 {\n    a\n}\n" * 1)
        self.assertEqual(self.counts("helper-copy"), {"weavon-demo": 2, "weavon-other": 2})

    SHAPE = "fn {name}({a}: u32, {b}: u32) -> u32 {{\n" + "".join(f"    let v{i} = {{a}} * {i} + {{b}} - {i};\n" for i in range(12)) + "    {tail}\n}}\n"

    def write_shapes(self, demo: dict[str, str], other: dict[str, str]) -> None:
        for crate, fields in (("weavon-demo", demo), ("weavon-other", other)):
            values = {"name": "f", "a": "a", "b": "b", "tail": "v0 + v1"} | fields
            write(self.root, f"crates/{crate}/src/shape.rs", self.SHAPE.format(**values))

    def test_helper_copy_shape_ignores_the_names_of_locals(self) -> None:
        self.write_shapes({"name": "first"}, {"name": "second", "a": "x", "b": "y"})
        self.assertEqual(self.counts("helper-copy"), {"weavon-demo": 1, "weavon-other": 1})

    def test_helper_copy_shape_needs_the_same_string_literals(self) -> None:
        self.write_shapes({"tail": 'u32::from(v0 == "djot")'}, {"tail": 'u32::from(v0 == "typst")'})
        self.assertEqual(self.counts("helper-copy"), {})

    def test_helper_copy_shape_needs_the_same_char_literals(self) -> None:
        self.write_shapes({"tail": "u32::from('&')"}, {"tail": "u32::from('%')"})
        self.assertEqual(self.counts("helper-copy"), {})

    def test_helper_copy_shape_needs_the_same_constants_and_calls(self) -> None:
        self.write_shapes({"tail": "TABLE_A + v0"}, {"tail": "TABLE_B + v0"})
        self.assertEqual(self.counts("helper-copy"), {})
        self.write_shapes({"tail": "alpha::read(v0)"}, {"tail": "beta::read(v0)"})
        self.assertEqual(self.counts("helper-copy"), {})

    def write_allow(self, entries: list[dict[str, str]]) -> None:
        write(self.root, "tools/repo-hygiene-baseline.json", json.dumps({"allow": {"helper-copy": entries}}))

    def test_helper_copy_allow_entry_with_a_reason_removes_the_copy(self) -> None:
        self.write_shapes({}, {})
        self.write_allow([{"path": "crates/weavon-other/src/shape.rs", "name": "f", "reason": "other output"}])
        self.assertEqual(self.counts("helper-copy"), {})

    def test_helper_copy_allow_entry_with_no_reason_counts(self) -> None:
        self.write_shapes({}, {})
        self.write_allow([{"path": "crates/weavon-other/src/shape.rs", "name": "f", "reason": " "}])
        hits = hygiene.collect_findings(self.root, ["helper-copy"])["helper-copy"]
        self.assertIn((hygiene_rust.REPO_CRATE, "tools/repo-hygiene-baseline.json: helper-copy allow entry crates/weavon-other/src/shape.rs f has no reason"), hits)

    def test_helper_copy_allow_entry_for_a_missing_copy_counts(self) -> None:
        self.write_shapes({}, {"tail": "v0 * v1"})
        self.write_allow([{"path": "crates/weavon-other/src/shape.rs", "name": "f", "reason": "other output"}])
        hits = hygiene.collect_findings(self.root, ["helper-copy"])["helper-copy"]
        self.assertEqual(hits, [(hygiene_rust.REPO_CRATE, "tools/repo-hygiene-baseline.json: helper-copy allow entry crates/weavon-other/src/shape.rs f matches no copy")])

    def test_test_without_assertion_counts(self) -> None:
        write(
            self.root,
            "crates/weavon-demo/tests/t.rs",
            "fn check(x: u8) { assert_eq!(x, 1); }\n"
            "fn wrap(x: u8) { check(x); }\n"
            "#[test]\nfn silent() { let _ = 1 + 1; }\n"
            "#[test]\nfn asserts() { assert!(true); }\n"
            "#[test]\nfn through_helper() { wrap(1); }\n"
            "#[test]\n#[should_panic]\nfn panics() { let _ = 1; }\n"
            "#[test]\nfn propagates() -> Result<(), u8> { Err(1)?; Ok(()) }\n",
        )
        hits = hygiene.collect_findings(self.root, ["test-assert"])["test-assert"]
        self.assertEqual([text for _, text in hits], ["crates/weavon-demo/tests/t.rs:4: test silent has no assertion"])

    def test_format_name_compared_as_string_counts(self) -> None:
        write(self.root, "crates/weavon-core/src/format_id.rs", 'format_ids! {\n    Html => "html",\n    Markdown => "markdown",\n}\n')
        write(
            self.root,
            "crates/weavon-demo/src/lib.rs",
            'fn a(f: &str) -> bool { f == "html" }\n'
            'fn b(f: &str) -> u8 { match f { "md" | "markdown" => 1, "other" => 2, _ => 0 } }\n'
            'fn c(f: &str) -> bool { f != "other" }\n'
            'fn d() -> &\'static str { "html" }\n'
            '#[cfg(test)]\nmod tests {\n    fn e(f: &str) -> bool { f == "html" }\n}\n',
        )
        self.assertEqual(self.counts("format-string"), {"weavon-demo": 2})

    def write_formats(self, demo: str) -> None:
        write(
            self.root,
            "crates/weavon-core/src/format_id.rs",
            'format_ids! {\n    Html => "html",\n    Json => "json",\n    Markdown => "markdown",\n    Pdf => "pdf",\n}\n',
        )
        write(self.root, "crates/weavon-demo/src/lib.rs", demo)

    def format_hit_lines(self) -> list[str]:
        hits = hygiene.collect_findings(self.root, ["format-string"])["format-string"]
        return [text.split(": ", 1)[0] for _, text in hits]

    def test_format_name_in_a_pattern_or_an_equality_call_counts(self) -> None:
        self.write_formats(
            'fn a(f: &str) -> bool { matches!(f, "html" | "md") }\n'
            'fn b(f: Option<&str>) -> u8 { match f { Some("pdf" | "htm") => 1, _ => 0 } }\n'
            'fn c(f: &str, x: bool) -> u8 { match f { "markdown" if x => 1, _ => 0 } }\n'
            'fn d(f: Option<&str>) -> bool { f == Some("json") }\n'
            'fn e(f: &str) -> bool { f.eq_ignore_ascii_case("pdf") }\n'
            'fn g(f: &str) -> bool { f.contains("html") || f.starts_with("markdown") }\n'
            'fn h(f: u8) -> Option<&\'static str> { match f { 1 => Some("html"),\n _ => None } }\n'
            'fn i(f: (&str, &str)) -> bool { matches!(f, (_, "json")) }\n'
            'fn j(f: &str) -> u8 { match f { x if x.contains("pdf") => 1, _ => 0 } }\n'
            'fn k(f: Option<&str>) -> bool { if let Some("markdown") = f { true } else { false } }\n'
            'fn l() -> [(&\'static str, bool); 1] { [("html", true)] }\n'
            'fn m(f: &str) -> bool { weavon_ast::is_name!(f, "html" | "htm" | "web") }\n'
            'fn n(f: &str) -> u8 { weavon_ast::match_name! { f, "pdf" => 1, _ => 0 } }\n'
        )
        self.assertEqual(
            self.format_hit_lines(),
            [f"crates/weavon-demo/src/lib.rs:{line}" for line in (1, 2, 3, 4, 5, 9, 11, 13, 14)],
        )

    def write_format_allow(self, entries: list[dict[str, str]]) -> None:
        write(self.root, "tools/repo-hygiene-baseline.json", json.dumps({"allow": {"format-string": entries}}))

    def test_format_string_allow_entry_with_a_reason_removes_the_compares_of_its_function(self) -> None:
        self.write_formats('fn tag(f: &str) -> bool { f == "html" || f == "html" }\nfn format(f: &str) -> bool { f == "html" }\n')
        self.write_format_allow([{"path": "crates/weavon-demo/src/lib.rs", "fn": "tag", "name": "html", "reason": "an HTML element name"}])
        self.assertEqual(self.format_hit_lines(), ["crates/weavon-demo/src/lib.rs:2"])

    def test_format_string_allow_entry_with_no_reason_or_no_compare_counts(self) -> None:
        self.write_formats('fn tag(f: &str) -> bool { f == "html" }\n')
        self.write_format_allow(
            [
                {"path": "crates/weavon-demo/src/lib.rs", "fn": "tag", "name": "html", "reason": " "},
                {"path": "crates/weavon-demo/src/lib.rs", "fn": "tag", "name": "pdf", "reason": "a file extension"},
            ]
        )
        hits = hygiene.collect_findings(self.root, ["format-string"])["format-string"]
        self.assertEqual(
            hits,
            [
                (hygiene_rust.REPO_CRATE, "tools/repo-hygiene-baseline.json: format-string allow entry crates/weavon-demo/src/lib.rs tag html has no reason"),
                (hygiene_rust.REPO_CRATE, "tools/repo-hygiene-baseline.json: format-string allow entry crates/weavon-demo/src/lib.rs tag pdf matches no compare"),
            ],
        )

    def test_format_names_are_the_format_id_names_and_not_cargo_features(self) -> None:
        write(self.root, "crates/weavon-data/data/cold/cli_info_input_formats.txt", "html\n")
        write(
            self.root,
            "crates/weavon-core/src/format_id.rs",
            'format_ids! {\n    Html => "html",\n    Obsidian => "obsidian",\n}\n',
        )
        write(
            self.root,
            "crates/weavon/src/formats.rs",
            'const NATIVE_READERS: &[&str] = &[\n    #[cfg(feature = "reader-pdf")]\n    "obsidian",\n];\n'
            'const NATIVE_WRITERS: &[&str] = &[];\n',
        )
        write(
            self.root,
            "crates/weavon-demo/src/lib.rs",
            'fn a(f: &str) -> bool { f == "reader-pdf" }\n'
            'fn b(f: &str) -> bool { f == "html" }\n'
            'fn c(f: &[u8]) -> bool { f == b"html" }\n'
            'fn d(f: &str) -> bool { f == "obsidian" }\n',
        )
        hits = hygiene.collect_findings(self.root, ["format-string"])["format-string"]
        self.assertEqual(
            [text.split(": ", 1)[0] for _, text in hits],
            ["crates/weavon-demo/src/lib.rs:2", "crates/weavon-demo/src/lib.rs:4"],
        )

    def test_tool_without_reader_counts(self) -> None:
        write(self.root, "tools/orphan.py", "print(1)\n")
        write(self.root, "tools/read_by_doc.py", "print(1)\n")
        write(self.root, "tools/read_by_import.py", "print(1)\n")
        write(self.root, "tools/user.py", "import read_by_import\n")
        write(self.root, "tools/test_user.py", "import user\n")
        write(self.root, "docs/TOOLS.md", "Run `python3 tools/read_by_doc.py`.\n")
        write(self.root, "crates/weavon-demo/tools/gen.py", "print(1)\n")
        write(self.root, "crates/weavon-demo/tools/fixtures/input.py", "print(1)\n")
        self.assertEqual(self.counts("tool-reader"), {"weavon-demo": 1, "(repo)": 1})

    def test_layer_link_is_not_wired_without_the_adr_script_and_calls_it_when_present(self) -> None:
        self.assertIsNone(hygiene.collect_findings(self.root, ["layer-link"])["layer-link"])
        write(self.root, "tools/adr/check_crates.py", "import sys\nprint('a -> b')\nprint('c -> d')\nsys.exit(1)\n")
        self.assertEqual(self.counts("layer-link"), {"(repo)": 2})
        write(self.root, "tools/adr/check_crates.py", "print('fine')\n")
        self.assertEqual(self.counts("layer-link"), {})

    def test_unused_dependency_counts_without_machete(self) -> None:
        write(
            self.root,
            "crates/weavon-demo/Cargo.toml",
            '[package]\nname = "weavon-demo"\nversion = "0.3.0"\n\n'
            '[dependencies]\nused-dep = "1"\nserde = "1"\nopt-dep = { version = "1", optional = true }\n'
            '\n[features]\nextra = ["dep:opt-dep"]\n',
        )
        write(self.root, "crates/weavon-demo/src/lib.rs", "pub fn f() { used_dep::run(); }\n")
        with mock.patch.object(hygiene_rust.shutil, "which", return_value=None):
            self.assertEqual(self.counts("unused-dep"), {"weavon-demo": 1})

    def test_machete_output_is_parsed_per_crate(self) -> None:
        output = "cargo-machete found the following unused dependencies in /x:\nweavon-ast -- ./crates/weavon-ast/Cargo.toml:\n\tcompact_str\n\tflate2\n"
        self.assertEqual([crate for crate, _ in hygiene_rust.parse_machete(output)], ["weavon-ast", "weavon-ast"])

    def test_host_call_counts_lower_layers_outside_the_allowlist(self) -> None:
        call = "pub fn f() { let _ = std::fs::read(\"x\"); }\n"
        write(self.root, "crates/weavon-demo/src/lib.rs", call + "use std::{fs, io};\n#[cfg(test)]\nmod tests {\n    fn t() { std::env::args(); }\n}\n")
        write(self.root, "crates/weavon-demo/build.rs", call)
        write(self.root, "crates/weavon-demo/examples/e.rs", call)
        write(self.root, "crates/weavon-cli/src/lib.rs", call)
        write(self.root, "crates/weavon-core/src/context/files.rs", call)
        write(self.root, "crates/weavon-pdf/src/staging.rs", call)
        self.assertEqual(self.counts("host-call"), {"weavon-demo": 2})

    def test_process_start_counts_each_start_outside_the_guard_of_a_context(self) -> None:
        write(
            self.root,
            "crates/weavon-demo/src/lib.rs",
            "pub fn direct() { NativeHost.run_process(\"x\", &[], b\"\"); }\n"
            "pub fn guarded(context: &mut Context) {\n    context\n        .host()\n        .run_process(\"x\", &[], b\"\");\n}\n"
            "impl Host for Wrapper {\n    fn run_process_with(&mut self, r: &ProcessRequest<'_>) -> R {\n        self.inner.run_process_with(r)\n    }\n}\n"
            "#[cfg(test)]\nmod tests {\n    fn t() { NativeHost.run_process(\"x\", &[], b\"\"); }\n}\n",
        )
        write(self.root, "crates/weavon-core/src/context/native.rs", "fn f() { Command::new(p).run_process(); }\n")
        write(self.root, "crates/weavon-pdf/src/staging.rs", "fn other() {}\n")
        self.assertEqual(self.counts("process-start"), {"weavon-demo": 1, "weavon-pdf": 1})

    def test_stderr_write_counts_each_write_outside_the_sinks(self) -> None:
        write(
            self.root,
            "crates/weavon-demo/src/lib.rs",
            "pub fn a() { eprintln!(\"x\"); }\n"
            "pub fn b() { let _ = std::io::stderr().write_all(b\"x\"); }\n"
            "pub fn c() { let mut e = stderr(); }\n"
            "pub fn d(child: &Child) -> bool { child.stderr().is_some() && std::io::stderr().is_terminal() }\n"
            "#[cfg(test)]\nmod tests {\n    fn t() { eprintln!(\"x\"); }\n}\n",
        )
        write(self.root, "crates/weavon-demo/examples/e.rs", "fn main() { eprintln!(\"x\"); }\n")
        write(self.root, "crates/weavon-demo/build.rs", "fn main() { eprintln!(\"x\"); }\n")
        write(
            self.root,
            "crates/weavon-cli/src/terminal/live.rs",
            "pub(crate) fn write_stderr(b: &[u8]) { let _ = io::stderr().write_all(b); }\n",
        )
        write(self.root, "crates/weavon-core/src/context/native.rs", "fn other() {}\n")
        self.assertEqual(self.counts("stderr-write"), {"weavon-demo": 3, "weavon-core": 1})

    def test_planted_stderr_write_fails_the_ratchet(self) -> None:
        self.write_baseline({"checks": {}, "counts": {"stderr-write": {}}})
        self.assertEqual(run_main("--root", str(self.root), "--rule", "stderr-write")[0], 0)
        write(self.root, "crates/weavon-demo/src/lib.rs", "pub fn f() { eprint!(\"x\"); }\n")
        code, _, err = run_main("--root", str(self.root), "--rule", "stderr-write")
        self.assertEqual(code, 1)
        self.assertIn("crates/weavon-demo/src/lib.rs:1: a write to standard error outside its sinks, in fn f", err)

    def test_count_prints_each_rule_and_a_total(self) -> None:
        write(self.root, "crates/weavon-demo/src/big.rs", "fn f() {}\n" * 1001)
        code, out, _ = run_main("--root", str(self.root), "--count")
        self.assertEqual(code, 0)
        lines = out.splitlines()
        for rule in hygiene_rust.RUST_RULES:
            self.assertTrue(any(line.startswith(f"{rule} * ") for line in lines), rule)
        self.assertIn("file-lines weavon-demo 1", lines)
        self.assertIn("layer-link * not-wired", lines)
        self.assertEqual(lines[-1], "total 1")

    def test_count_limits_to_named_rules_and_crates(self) -> None:
        write(self.root, "crates/weavon-demo/src/big.rs", "fn f() {}\n" * 1001)
        write(self.root, "crates/weavon-other/src/big.rs", "fn f() {}\n" * 1001)
        code, out, _ = run_main("--root", str(self.root), "--count", "--rule", "file-lines", "--crate", "weavon-other", "--crate", "weavon-clean")
        self.assertEqual(code, 0)
        self.assertEqual(
            out.splitlines(),
            ["file-lines weavon-clean 0", "file-lines weavon-other 1", "file-lines * 1", "total 1"],
        )

    def write_baseline(self, data: dict) -> Path:
        path = self.root / hygiene.DEFAULT_BASELINE_REL
        write(self.root, hygiene.DEFAULT_BASELINE_REL, json.dumps(data))
        return path

    def test_planted_file_of_1001_lines_fails_the_ratchet(self) -> None:
        self.write_baseline({"checks": {}, "counts": {"file-lines": {}}})
        self.assertEqual(run_main("--root", str(self.root), "--rule", "file-lines")[0], 0)
        write(self.root, "crates/weavon-demo/src/big.rs", "fn f() {}\n" * 1001)
        code, _, err = run_main("--root", str(self.root), "--rule", "file-lines")
        self.assertEqual(code, 1)
        self.assertIn("count for 'weavon-demo' is 1, baseline is 0", err)
        self.assertIn("crates/weavon-demo/src/big.rs:1:", err)

    def test_count_below_the_baseline_passes_and_reports_the_slack(self) -> None:
        self.write_baseline({"checks": {}, "counts": {"file-lines": {"weavon-demo": 3}}})
        write(self.root, "crates/weavon-demo/src/big.rs", "fn f() {}\n" * 1001)
        code, out, _ = run_main("--root", str(self.root), "--rule", "file-lines")
        self.assertEqual(code, 0)
        self.assertIn("1 count baselines can be lowered with --tighten", out)

    def test_tighten_lowers_removes_and_seeds_but_never_raises(self) -> None:
        write(self.root, "crates/weavon-demo/src/big.rs", "fn f() {}\n" * 1001)
        write(self.root, "crates/weavon-other/src/big.rs", "fn f() {}\n" * 1001)
        path = self.write_baseline(
            {
                "checks": {},
                "counts": {"file-lines": {"weavon-demo": 4, "weavon-other": 0, "weavon-gone": 2}},
            }
        )
        code, _, _ = run_main("--root", str(self.root), "--rule", "file-lines", "--rule", "ignore-reason", "--tighten")
        self.assertEqual(code, 0)
        counts = json.loads(path.read_text(encoding="utf-8"))["counts"]
        self.assertEqual(counts["file-lines"], {"weavon-demo": 1, "weavon-other": 0})
        self.assertEqual(counts["ignore-reason"], {})

    def test_tighten_with_a_crate_changes_only_that_crate(self) -> None:
        write(self.root, "crates/weavon-demo/src/big.rs", "fn f() {}\n" * 1001)
        write(self.root, "crates/weavon-other/src/big.rs", "fn f() {}\n" * 1001)
        path = self.write_baseline(
            {"checks": {}, "counts": {"file-lines": {"weavon-demo": 4, "weavon-other": 3, "weavon-gone": 2}}}
        )
        code, _, _ = run_main("--root", str(self.root), "--rule", "file-lines", "--crate", "weavon-demo", "--tighten")
        self.assertEqual(code, 0)
        counts = json.loads(path.read_text(encoding="utf-8"))["counts"]
        self.assertEqual(counts["file-lines"], {"weavon-demo": 1, "weavon-other": 3, "weavon-gone": 2})

    def test_tighten_lowers_the_older_exact_groups(self) -> None:
        write(self.root, "site/page.html", "<p>Pandoc 3.13</p>\n")
        path = self.write_baseline(
            {"checks": {"pandoc-version": {"site/": {"count": 2, "owner": "o"}, "docs/": {"count": 1, "owner": "o"}}}}
        )
        code, _, _ = run_main("--root", str(self.root), "--only", "pandoc-version", "--tighten")
        self.assertEqual(code, 0)
        groups = json.loads(path.read_text(encoding="utf-8"))["checks"]["pandoc-version"]
        self.assertEqual(groups, {"site/": {"count": 1, "owner": "o"}})


@contextlib.contextmanager
def only_programs(folder: Path, *names: str):
    bin_dir = folder / "bin"
    bin_dir.mkdir(parents=True)
    for name in names:
        found = shutil.which(name)
        if found is None:
            raise unittest.SkipTest(f"{name} is not on PATH")
        os.symlink(found, bin_dir / name)
    with mock.patch.dict(os.environ, {"PATH": str(bin_dir)}):
        yield


class MissingToolTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="weavon-missing-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.root = make_clean_repo(self.tmp / "repo")

    def test_the_layer_script_that_reports_a_missing_tool_is_not_a_finding(self) -> None:
        write(self.root, "tools/adr/check_crates.py", "import sys\nprint('check_crates: cargo is not on PATH', file=sys.stderr)\nsys.exit(77)\n")
        for argv in (["--no-baseline"], ["--count"]):
            with self.subTest(argv):
                code, out, err = run_main("--root", str(self.root), *argv)
                self.assertEqual((code, out), (77, ""))
                self.assertEqual(err, "repo-hygiene: rule layer-link did not run (check_crates: cargo is not on PATH)\n")

    def test_a_report_of_two_lines_becomes_one_line(self) -> None:
        write(self.root, "tools/adr/check_crates.py", "import sys\nprint('check_crates: cargo is not on PATH\\n\\nrun env.sh first', file=sys.stderr)\nsys.exit(77)\n")
        _, _, err = run_main("--root", str(self.root), "--no-baseline")
        self.assertEqual(err, "repo-hygiene: rule layer-link did not run (check_crates: cargo is not on PATH run env.sh first)\n")

    def test_the_real_layer_script_without_cargo_exits_with_77(self) -> None:
        with only_programs(self.tmp, "git"):
            code, out, err = run_main("--root", str(hygiene.ROOT), "--rule", "layer-link", "--no-baseline")
        self.assertEqual((code, out), (77, ""))
        self.assertEqual(err, "repo-hygiene: rule layer-link did not run (check_crates: cargo is not on PATH)\n")

    def test_a_layer_script_failure_stays_a_finding(self) -> None:
        write(self.root, "tools/adr/check_crates.py", "import sys\nprint('a -> b', file=sys.stderr)\nsys.exit(1)\n")
        code, _, err = run_main("--root", str(self.root), "--no-baseline")
        self.assertEqual(code, 1)
        self.assertIn("[layer-link] a -> b\n", err)

    def test_a_missing_git_names_the_rule_that_needs_it(self) -> None:
        (self.root / ".git").mkdir()
        cases = (
            (("--only", "target-paths"), "target-paths"),
            (("--rule", "file-lines"), "file-lines"),
            (("--weakened",), "weakened-checks"),
        )
        for argv, rule in cases:
            with self.subTest(rule), only_programs(self.tmp / rule):
                code, out, err = run_main("--root", str(self.root), "--no-baseline", *argv)
            self.assertEqual((code, out), (77, ""))
            self.assertEqual(err, f"repo-hygiene: rule {rule} did not run (git is not on PATH)\n")


if __name__ == "__main__":
    unittest.main()
