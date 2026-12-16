"""Unit tests for bound-span single-source facts, unbound-quantity allowlist, release gate, and live site verifier.

Run from the repository root:

    uv run --python 3.11 python -B -m unittest tools/measure/test_facts.py -v
"""

from __future__ import annotations

import contextlib
import functools
import http.server
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/site"))

import build_site  # noqa: E402
import check_facts  # noqa: E402
import published_release  # noqa: E402
import site_data as D  # noqa: E402


def binary_size_mb() -> str:
    return check_facts.build_fact_tokens(D._REPO)["binary_size_mb"].value


def _copy_file(src_root: Path, dst_root: Path, rel: str) -> None:
    src = src_root / rel
    dst = dst_root / rel
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dst)


def _build_minimal_repo_copy(dst_root: Path) -> None:
    """Builds a fast self-contained repo copy with filtered allowlist for planted-fault tests."""
    repo = D.load_repo_facts(ROOT)
    static_files = [
        "Cargo.toml",
        "rust-toolchain.toml",
        "CHANGELOG.md",
        *(f"changelog.d/{f.name}" for f in sorted((ROOT / "changelog.d").glob("*.md"))),
        "README.md",
        "CITATION.cff",
        "Dockerfile",
        "action.yml",
        "AGENTS.md",
        "install.sh",
        "install.ps1",
        "spec/capabilities.json",
        "spec/baseline.json",
        "spec/server-summary.json",
        "spec/corpus.json",
        "spec/pandoc-testsuite.json",
        "spec/pandoc-testsuite-baseline.json",
        "tools/pandoc-testsuite/exclusions.json",
        *D.BENCH_RESULT_FILES.values(),
        "spec/inventory/oracle.json",
        "spec/inventory/input-formats.json",
        "spec/inventory/output-formats.json",
        "spec/inventory/extensions.json",
        "spec/inventory/options.json",
        "spec/inventory/highlight-languages.json",
        "docs/SERVER.md",
        "docs/BENCHMARKS.md",
        "docs/ARCHITECTURE.md",
        "docs/INTEGRATIONS.md",
        "docs/CONTRIBUTING.md",
        "docs/ISSUES.md",
        "docs/ADR.md",
        "tools/bench/corpus_throughput.py",
        "tools/math-parity/make_audit_golden.py",
        "tools/fetch-csl-locales.sh",
        ".github/workflows/release.yml",
        ".github/workflows/ci.yml",
        ".github/workflows/pages.yml",
        ".github/workflows/docker.yml",
        "crates/weavon/src/lib.rs",
        "bindings/python/pyproject.toml",
        "bindings/python/native/Cargo.toml",
        "bindings/node/package.json",
        "bindings/node/native/Cargo.toml",
        "plugins/vscode/package.json",
        "packaging/homebrew/weavon.rb",
        "packaging/homebrew-core/weavon.rb",
        "packaging/scoop/weavon.json",
        "packaging/winget/Weavon.Weavon.yaml",
        "packaging/winget/Weavon.Weavon.installer.yaml",
        "packaging/winget/Weavon.Weavon.locale.en-US.yaml",
        "crates/weavon/src/formats.rs",
        "crates/weavon-data/data/terms.tsv",
        "crates/weavon-highlight/data/syntax-definitions.txt",
        "crates/weavon-highlight/data/replay.txt",
        "crates/weavon-lua/MODULES.md",
        "crates/weavon-cli/cold_texts.txt",
    ]
    copied: set[str] = set()
    for rel in static_files:
        _copy_file(ROOT, dst_root, rel)
        copied.add(rel)

    for cold_txt in sorted((ROOT / "crates/weavon-data/data/cold").glob("*.txt")):
        if cold_txt.name.startswith("._"):
            continue
        rel = cold_txt.relative_to(ROOT).as_posix()
        if any(rel.startswith(p) for p in check_facts._USER_VISIBLE_DATA_PREFIXES):
            _copy_file(ROOT, dst_root, rel)
            copied.add(rel)

    # Copy all generated site/ files and assets/ SVGs so exact byte compare passes.
    for rel in build_site.outputs().keys():
        full = f"site/{rel}"
        _copy_file(ROOT, dst_root, full)
        copied.add(full)
    for rel in build_site.repo_outputs().keys():
        full = f"assets/{rel}"
        _copy_file(ROOT, dst_root, full)
        copied.add(full)

    for rs in (ROOT / "crates/weavon-highlight/clean_defs").glob("*.rs"):
        if not rs.name.startswith("._"):
            rel = rs.relative_to(ROOT).as_posix()
            _copy_file(ROOT, dst_root, rel)
            copied.add(rel)

    for member in repo["workspaceMembers"]:
        rel = f"crates/{member}/Cargo.toml"
        _copy_file(ROOT, dst_root, rel)
        copied.add(rel)

    for unsafe_crate in repo["cratesUnsafeBoundary"]:
        src_dir = ROOT / "crates" / unsafe_crate / "src"
        for rs in src_dir.rglob("*.rs"):
            if rs.name.startswith("._"):
                continue
            if D.UNSAFE_OVERRIDE.search(rs.read_text(encoding="utf-8", errors="ignore")):
                rel = rs.relative_to(ROOT).as_posix()
                _copy_file(ROOT, dst_root, rel)
                copied.add(rel)
                break

    # Filter spec/facts-allowlist.json to entries whose path exists in the minimal copy.
    full_allow = json.loads((ROOT / check_facts.ALLOWLIST_REL).read_text(encoding="utf-8"))
    filtered = [e for e in full_allow["entries"] if e["path"] in copied]
    allow_dst = dst_root / check_facts.ALLOWLIST_REL
    allow_dst.parent.mkdir(parents=True, exist_ok=True)
    allow_dst.write_text(json.dumps({"entries": filtered}, indent=2) + "\n", encoding="utf-8")


def _record_server_matrix_against(mutate, old: str, new: str) -> list:
    """A new oracle needs a new server matrix run, so a test of an oracle bump also records one."""
    return [
        mutate("spec/server-summary.json", lambda s: s.replace(f'"oracle": "Pandoc {old}"', f'"oracle": "Pandoc {new}"')),
        mutate("docs/SERVER.md", lambda s: s.replace(f"units match <!-- facts:history-start -->Pandoc {old}",
                                                     f"units match <!-- facts:history-start -->Pandoc {new}")),
    ]


def _record_server_matrix_for(mutate, old: str, new: str) -> list:
    return [
        mutate("spec/server-summary.json", lambda s: s.replace(f'"recordedFor": "v{old}"', f'"recordedFor": "v{new}"')),
        mutate("docs/SERVER.md", lambda s: s.replace(f"recorded for <!-- fact:weavon_version_v -->v{old}<",
                                                     f"recorded for <!-- fact:weavon_version_v -->v{new}<")),
    ]


class TestSingleSourceFacts(unittest.TestCase):
    _tmpdir: tempfile.TemporaryDirectory[str]
    tmp_root: Path

    @classmethod
    def setUpClass(cls) -> None:
        cls._tmpdir = tempfile.TemporaryDirectory(prefix="weavon-facts-test-")
        cls.tmp_root = Path(cls._tmpdir.name)
        _build_minimal_repo_copy(cls.tmp_root)

    @classmethod
    def tearDownClass(cls) -> None:
        cls._tmpdir.cleanup()

    def _mutate_file(self, rel: str, transform) -> None:
        """Temporarily edits a file in `tmp_root` and restores it after the test."""
        path = self.tmp_root / rel
        existed = path.exists()
        original = path.read_text(encoding="utf-8") if existed else None

        def restore() -> None:
            if existed:
                path.write_text(original, encoding="utf-8")
            elif path.exists():
                path.unlink()

        self.addCleanup(restore)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(transform(original or ""), encoding="utf-8")

    def _run_cli(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, "-B", str(ROOT / "tools/site/build_site.py"), *args],
            cwd=ROOT,
            text=True,
            capture_output=True,
            check=False,
        )

    # -------------------------------------------------------------------------
    # Clean repo & CLI smoke checks
    # -------------------------------------------------------------------------

    def test_minimal_copy_holds_the_facts_of_the_repository(self) -> None:
        self.assertEqual(D.load_repo_facts(self.tmp_root), D._REPO)

    def test_generated_site_compare_fails_when_the_facts_differ(self) -> None:
        self._mutate_file("rust-toolchain.toml", lambda text: text.replace("1.99.1", "9.9.9"))
        _, findings = check_facts.check_repo(self.tmp_root)
        skipped = [f for f in findings if f.status == "stale" and f.fact == "site_generated"]
        self.assertTrue(skipped, msg="the byte compare of the generated site files skipped in silence")
        self.assertIn("rustToolchain", skipped[0].found)

    def test_each_place_with_the_test_suite_result_states_the_tree_count(self) -> None:
        tokens = check_facts.build_fact_tokens(D._REPO)
        result = tokens["pandoc_testsuite_of"].value
        tree = tokens["pandoc_testsuite_units"].value

        def unscoped() -> list[str]:
            _, findings = check_facts.check_repo(self.tmp_root)
            return sorted(f.path for f in findings if f.status == "stale" and f.kind == "scope")

        self.assertEqual(unscoped(), [])
        for shown in (result, result.replace(" of ", " / ")):
            with self.subTest(shown=shown):
                self._mutate_file("docs/SCOPE.md", lambda _: f"{shown} tests pass.\n")
                self.assertEqual(unscoped(), ["docs/SCOPE.md"])
                self._mutate_file("docs/SCOPE.md", lambda _: f"{shown} of the {tree} tests pass.\n")
                self.assertEqual(unscoped(), [])

    def test_first_quantity_finds_the_match_of_the_whole_pattern(self) -> None:
        lines = [text for _, text in check_facts.generate_grammar_test_cases(D._REPO)]
        lines += [
            "\u00e93 crates", "x24.90 ms", "-3 crates", "_3 crates", ".3 crates", "\u00c9Pandoc 3.14",
            "\u00e9version 0.3.0", "\u017fpeedup 5.0x", "9 \u212aB", "one of ten", "see 2026-12-05 release",
        ]
        for name in ("README.md", "AGENTS.md", "docs/CONTRIBUTING.md"):
            lines += [check_facts.normalize_for_quantity_scan(line) for line in (ROOT / name).read_text(encoding="utf-8").splitlines()]
        for line in lines:
            expected = check_facts.QTY_RE.search(line)
            found = check_facts.first_quantity(line)
            self.assertEqual(found and (found.start(), found.group(0)), expected and (expected.start(), expected.group(0)), msg=line)

    def test_clean_repo_passes_build_site_check(self) -> None:
        proc = self._run_cli("--check")
        self.assertEqual(proc.returncode, 0, msg=f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}")

    def test_list_facts_reports_zero_stale_and_unrecorded_sources(self) -> None:
        proc = self._run_cli("--list-facts")
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertNotIn("UNRECORDED_RESULT_FILES", proc.stdout)
        self.assertIn("stale=0", proc.stdout.splitlines()[-1])

    def test_minimal_temp_copy_passes_clean(self) -> None:
        proc = self._run_cli("--check-facts", "--root", str(self.tmp_root))
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)

    # -------------------------------------------------------------------------
    # Point 1: Bound fact spans check & rewrite
    # -------------------------------------------------------------------------

    def test_point1_bound_spans_fail_on_drift_and_rewrite_restores(self) -> None:
        """Point 1: drifting a bound span fails check; rewrite_repo restores it from the source."""
        self._mutate_file(
            "README.md",
            lambda text: text.replace(f"<!-- fact:binary_size_mb -->{binary_size_mb()}<!-- /fact -->", "<!-- fact:binary_size_mb -->9.00 MB<!-- /fact -->", 1),
        )
        _, findings = check_facts.check_repo(self.tmp_root)
        stale = [f for f in findings if f.status == "stale" and f.path == "README.md" and f.fact == "binary_size_mb"]
        self.assertTrue(stale, msg=findings)

        files_changed, spans_total = check_facts.rewrite_repo(self.tmp_root)
        self.assertEqual(files_changed, 1)
        self.assertGreater(spans_total, 400)
        _, after = check_facts.check_repo(self.tmp_root)
        self.assertEqual([f for f in after if f.status == "stale"], [])

    def test_point1_unknown_and_unclosed_bound_spans_fail(self) -> None:
        """Point 1: unknown fact keys and unclosed markers fail check."""
        self._mutate_file(
            "docs/INTEGRATIONS.md",
            lambda text: text + f"\n<!-- fact:no_such_key -->123<!-- /fact -->\n<!-- fact:binary_size_mb -->{binary_size_mb()}\n",
        )
        _, findings = check_facts.check_repo(self.tmp_root)
        stale = [f for f in findings if f.status == "stale" and f.path == "docs/INTEGRATIONS.md"]
        facts = {f.fact for f in stale}
        self.assertIn("no_such_key", facts, msg=stale)
        self.assertIn("bound_span", facts, msg=stale)

    def test_point1_changing_wall_rows_and_rebuilding_site_fails_bound_spans_in_readme_and_benchmarks(self) -> None:
        """Point 1 + Item 3: mutating WALL_ROWS and rebuilding site JSON fails bound spans in README.md and docs/BENCHMARKS.md."""
        def mutate_wall(text: str) -> str:
            doc = json.loads(text)
            for wl in doc["workloads"]:
                if wl["id"] == "md-html":
                    wl["tools"]["weavon"]["median_ms"] = 19.50
                    wl["comparison"]["speedup_median"] = 77.7
                if wl["id"] == "json-latex-nohl":
                    wl["tools"]["weavon"]["peak_memory_mib"] = 7.9
            return json.dumps(doc, indent=2) + "\n"

        self._mutate_file(D.RESULT_FILES["bench"], mutate_wall)
        mutated_repo = D.load_repo_facts(self.tmp_root)
        with (
            mock.patch.object(build_site, "ROOT", self.tmp_root),
            mock.patch.object(build_site, "_ACTIVE_REPO", mutated_repo),
            mock.patch.object(D, "WALL_ROWS", mutated_repo["wallRows"]),
            mock.patch.object(D, "WALL_SLUGS", mutated_repo["wallSlugs"]),
        ):
            rebuilt_facts = json.dumps(build_site.facts_json(mutated_repo), indent=2) + "\n"
            rebuilt_latest = json.dumps(build_site.latest_json(mutated_repo), indent=2) + "\n"
        self._mutate_file("site/data/facts.json", lambda _: rebuilt_facts)
        self._mutate_file("site/data/latest.json", lambda _: rebuilt_latest)

        _, findings = check_facts.check_repo(self.tmp_root)
        stale = [f for f in findings if f.status == "stale"]
        stale_paths = {f.path for f in stale}
        self.assertIn("README.md", stale_paths, msg=stale)
        self.assertIn("docs/BENCHMARKS.md", stale_paths, msg=stale)

    # -------------------------------------------------------------------------
    # Point 2 & Point 4: Allowlist unused-entry failure & pending branch entries
    # -------------------------------------------------------------------------

    _DEMO_BRANCH = "fix/demo-pending"
    _DEMO_LINE = "The demo oracle is Pandoc 3.13."

    def _plant_pending_entry(self) -> None:
        """Adds an old-version line to README.md and a pending allowlist entry for it."""
        self._mutate_file("README.md", lambda text: text + "\n" + self._DEMO_LINE + "\n")

        def add_entry(text: str) -> str:
            doc = json.loads(text)
            doc["entries"].append({
                "path": "README.md",
                "text": self._DEMO_LINE,
                "class": "pending",
                "reason": f"owned by branch {self._DEMO_BRANCH}",
                "branch": self._DEMO_BRANCH,
            })
            return json.dumps(doc, indent=2) + "\n"

        self._mutate_file(check_facts.ALLOWLIST_REL, add_entry)

    def test_point2_and_point4_allowlist_unused_entry_and_pandoc_branch_entries(self) -> None:
        """Point 2 + Point 4: a pending branch entry holds its line and fails when that line changes."""
        self._plant_pending_entry()
        _, findings = check_facts.check_repo(self.tmp_root)
        self.assertFalse(
            [f for f in findings if f.status == "stale" and f.path == "README.md"],
            msg=findings,
        )

        # The branch updates the line, so the allowlist entry is unused and MUST fail.
        self._mutate_file(
            "README.md",
            lambda text: text.replace(
                self._DEMO_LINE,
                "The demo oracle is <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.",
            ),
        )
        _, findings = check_facts.check_repo(self.tmp_root)
        unused = [f for f in findings if f.status == "stale" and f.fact == "allowlist" and f.path == "README.md"]
        self.assertTrue(unused, msg=findings)
        self.assertIn("remove unused allowlist entry", unused[0].expected)

    def test_point2_unbound_quantity_message_names_file_line_and_both_fixes(self) -> None:
        """Point 2: unbound quantity error message names file, line, bind-to-fact, and allowlist."""
        self._mutate_file("README.md", lambda text: text + "\nThe binary is 9100000 B.\n")
        proc = self._run_cli("--check-facts", "--root", str(self.tmp_root))
        self.assertEqual(proc.returncode, 1)
        self.assertIn("README.md:", proc.stderr)
        self.assertIn("9100000 B", proc.stderr)
        self.assertIn("<!-- fact:KEY -->", proc.stderr)
        self.assertIn("spec/facts-allowlist.json", proc.stderr)

    # -------------------------------------------------------------------------
    # Point 3: 9 orchestrator inputs + 24 verifier inputs + 20 novel wordings
    # -------------------------------------------------------------------------

    def test_point3_all_9_repro_24_verifier_and_20_novel_wordings_fail(self) -> None:
        """Point 3: all 9 orchestrator repro inputs, all 24 verifier inputs, and 20 novel wordings must fail."""
        # Group A: All 9 inputs from the orchestrator reproduction
        repro_9 = [
            ("repro_1_bytes", "README.md", "The binary is 9,256,784 bytes."),
            ("repro_2_html_b", "README.md", "Weavon reads <b>55</b> formats."),
            ("repro_3_md_ms", "README.md", "Markdown to HTML takes 24.90 ms."),
            ("repro_4_plain_B", "README.md", "The binary is 9100000 B."),
            ("repro_5_table_readers", "README.md", "| Readers | 55 |"),
            ("repro_6_strong_of", "README.md", "Weavon passes <strong>66,000</strong> of 66,119 units."),
            ("repro_7_rs_doc", "crates/weavon/src/lib.rs", "//! Matches Pandoc 3.13 output."),
            ("repro_8_rs_comment", "crates/weavon/src/lib.rs", "// Matches Pandoc 3.13 output."),
            ("repro_9_docx_ms_v", "README.md", "DOCX to JSON takes 25.00 ms in v0.3.0."),
        ]

        # Group B (append cases): verifier's first report planted lines
        verifier_append = [
            ("ver_1_space_sep", "docs/INTEGRATIONS.md", "Weavon passes 66 073 conformance units."),
            ("ver_2_dot_sep", "docs/INTEGRATIONS.md", "Weavon passes 66.073 conformance units."),
            ("ver_3_no_sep", "docs/INTEGRATIONS.md", "Weavon passes 66073 conformance units."),
            ("ver_4_mib", "docs/INTEGRATIONS.md", "The stripped macOS ARM64 binary is 8.83 MiB."),
            ("ver_5_bytes", "docs/INTEGRATIONS.md", "The macOS ARM64 binary is 9,256,784 bytes."),
            ("ver_6_about_mb", "docs/INTEGRATIONS.md", "Weavon ships in about 9.3 MB."),
            ("ver_7_html_tags_dash", "site/dashboard.html", "<p>Weavon supports <b>55</b> formats.</p>"),
            ("ver_8_table_cell", "docs/INTEGRATIONS.md", "| Input formats | 55 |"),
            ("ver_9_rust_doc", "crates/weavon/src/lib.rs", "//! Compatible with Pandoc 3.13."),
            ("ver_10_int_speed", "docs/INTEGRATIONS.md", "Weavon runs 22x to 110x faster than Pandoc."),
            ("ver_11_hl_langs", "docs/INTEGRATIONS.md", "Weavon highlights 190 languages."),
            ("ver_12_lua_pair", "docs/INTEGRATIONS.md", "Weavon matches 460 of 468."),
            ("ver_13_wrong_date", "docs/INTEGRATIONS.md", "Weavon v0.3.0 (released 2026-12-01)."),
            ("ver_14_bench_l125", "site/benchmarks.html", "<p>Weavon 0.2.0 is the current release, compatible with Pandoc 3.13.</p>"),
            ("ver_16_contrib_alias", "docs/CONTRIBUTING.md", "Use the alias: Weavon 0.2.0 is the current release, compatible with Pandoc 3.13."),
            ("ver_17_adr_end", "docs/ADR.md", "Weavon 0.2.0 is the current release, compatible with Pandoc 3.13."),
            ("ver_18_tools_py", "tools/bench/corpus_throughput.py", "# Weavon 0.2.0 is the current release, compatible with Pandoc 3.13."),
            ("ver_19_unreg_site", "site/unregistered-guide.html", "<!doctype html><p>Weavon 0.2.0 uses 50 workspace crates.</p>"),
        ]

        # Group C: 20 novel wordings not specifically designed for
        novel_20 = [
            ("novel_1_dl_mb", "README.md", "Download size stays around 9.4 MB on Apple Silicon."),
            ("novel_2_readers", "README.md", "Only 51 readers ship in strict mode."),
            ("novel_3_writers", "README.md", "Total exporters: 80 writers."),
            ("novel_4_plain_bytes", "README.md", "Shipped artifact footprint: 8995752 B."),
            ("novel_5_peak_mib", "README.md", "Peak heap dropped to 14.2 MiB on the report."),
            ("novel_6_startup_ms", "README.md", "Startup latency hovers near 6.10 ms."),
            ("novel_7_batch_s", "README.md", "Typical batch run finishes in 2.45 s."),
            ("novel_8_speed_x", "README.md", "Throughput beats upstream by 33.5x on average."),
            ("novel_9_score_pct", "README.md", "Suite score sits at 99.85% today."),
            ("novel_10_langs", "README.md", "Currently bundles 189 languages out of the box."),
            ("novel_11_crates", "README.md", "Workspace layout splits across 59 crates."),
            ("novel_12_targets", "README.md", "CI publishes 6 targets per tag."),
            ("novel_13_workloads", "README.md", "Suite runs 12 workloads end to end."),
            ("novel_14_tests", "README.md", "CI ran 2,200 tests overnight."),
            ("novel_15_of_pair", "README.md", "Parity log records 465 of 468 callbacks."),
            ("novel_16_html_td", "docs/INTEGRATIONS.md", "<td><em>Writers</em></td><td>79</td>"),
            ("novel_17_md_bold_pipe", "docs/INTEGRATIONS.md", "| **Crates** | `59` |"),
            ("novel_18_bold_vtag", "docs/INTEGRATIONS.md", "We ship **v0.2.9** as the latest tag."),
            ("novel_19_rs_triple_slash", "crates/weavon/src/lib.rs", "/// Targets pandoc 3.12 compatibility behavior."),
            ("novel_20_rs_block_comment", "crates/weavon/src/lib.rs", "/* Measured 18.40 ms on laptop */"),
        ]

        for label, rel, planted in repro_9 + verifier_append + novel_20:
            with self.subTest(case=label):
                path = self.tmp_root / rel
                existed = path.exists()
                original = path.read_text(encoding="utf-8") if existed else ""
                try:
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text(original + "\n" + planted + "\n", encoding="utf-8")
                    _, findings = check_facts.check_repo(self.tmp_root)
                    stale = [f for f in findings if f.status == "stale" and f.path == rel]
                    self.assertTrue(stale, msg=f"{label}: expected failure in {rel} for {planted!r}")
                finally:
                    if existed:
                        path.write_text(original, encoding="utf-8")
                    elif path.exists():
                        path.unlink()

        # Group B (6 in-place mutation cases from verifier's first report -> total 18 + 6 = 24 verifier cases)
        verifier_inplace = [
            ("ver_15_issues_open", "docs/ISSUES.md", "## Open divergences", "## Open divergences\n\nWeavon 0.2.0 is the current release, compatible with Pandoc 3.13."),
            ("ver_20_og_card_76_out", "site/assets/og-card.svg", "77 out", "76 out"),
            ("ver_21_readme_lua_bound", "README.md", "<!-- fact:lua_of -->468 of 468<!-- /fact -->", "<!-- fact:lua_of -->460 of 468<!-- /fact -->"),
            ("ver_22_readme_hl_bound", "README.md", "<!-- fact:highlight_languages -->194<!-- /fact -->", "<!-- fact:highlight_languages -->190<!-- /fact -->"),
            ("ver_23_manifest_926", "site/manifest.webmanifest", f"binary is {binary_size_mb()}", "binary is 9.26 MB"),
            ("ver_24_feed_date", "site/feed.xml", "2026-12-07T", "2026-12-01T"),
        ]
        for label, rel, old, new in verifier_inplace:
            with self.subTest(case=label):
                path = self.tmp_root / rel
                original = path.read_text(encoding="utf-8")
                self.assertIn(old, original, msg=f"{label}: {old!r} not in {rel}")
                try:
                    path.write_text(original.replace(old, new, 1), encoding="utf-8")
                    _, findings = check_facts.check_repo(self.tmp_root)
                    stale = [f for f in findings if f.status == "stale" and f.path == rel]
                    self.assertTrue(stale, msg=f"{label}: expected failure in {rel}")
                finally:
                    path.write_text(original, encoding="utf-8")

    def test_structured_manifest_drift_fails(self) -> None:
        """A package manifest fails when it leaves the source version, a package-manager manifest when it leaves the published release."""
        self._mutate_file(
            "bindings/python/pyproject.toml",
            lambda text: text.replace(f'version = "{D.WEAVON_VERSION}"', 'version = "0.2.0"', 1),
        )
        self._mutate_file(
            "packaging/scoop/weavon.json",
            lambda text: text.replace(f'"version": "{json.loads(text)["version"]}"', '"version": "0.2.0"', 1),
        )
        _, findings = check_facts.check_repo(self.tmp_root)
        stale = {(f.fact, f.path) for f in findings if f.status == "stale"}
        self.assertIn(("weavon_version", "bindings/python/pyproject.toml"), stale)
        self.assertIn(("published_release", "packaging/scoop/weavon.json"), stale)

    def test_table_bare_number_and_bracketed_noun_number_fail(self) -> None:
        """Bare numeric cells in triggered tables and bracketed noun/number forms fail."""
        cases = [
            ("planted_table_row_readme", "README.md", "| Binary size (MB) | 9.31 |"),
            ("planted_bracketed_arch", "docs/ARCHITECTURE.md", "The workspace holds sixty crates (60)."),
            (
                "md_table_unit_header",
                "docs/INTEGRATIONS.md",
                "| Target | Size (MB) |\n| --- | ---: |\n| macOS | 9.31 |",
            ),
            (
                "md_table_bound_other_row",
                "docs/INTEGRATIONS.md",
                "| Metric | Value |\n| --- | ---: |\n| Crates | <!-- fact:crates -->61<!-- /fact --> |\n| Extra | 42 |",
            ),
            (
                "html_table_unit_header",
                "docs/INTEGRATIONS.md",
                "<table><tr><th>Metric</th><th>Size (MB)</th></tr><tr><td>Weavon</td><td>9.31</td></tr></table>",
            ),
            ("bracketed_formats", "docs/INTEGRATIONS.md", "Native formats (56) and units (66,119) pass."),
            ("bracketed_num_first", "docs/INTEGRATIONS.md", "Total 60 (crates) published."),
        ]
        for label, rel, planted in cases:
            with self.subTest(case=label):
                path = self.tmp_root / rel
                original = path.read_text(encoding="utf-8")
                try:
                    path.write_text(original.rstrip("\n") + "\n\n" + planted + "\n", encoding="utf-8")
                    _, findings = check_facts.check_repo(self.tmp_root)
                    stale = [f for f in findings if f.status == "stale" and f.path == rel]
                    self.assertTrue(stale, msg=f"{label}: expected failure in {rel} for {planted!r}")
                finally:
                    path.write_text(original, encoding="utf-8")

    def test_item1_regression_against_1325880_fails(self) -> None:
        """Regression guard vs 1325880: spelled crate counts and release date/version lines fail."""
        cases = [
            ("spelled_fifty_one_crates", "README.md", "Weavon has fifty-one crates."),
            ("released_on_date_version", "README.md", "Released on 2026-12-05 as version 0.3.0."),
        ]
        for label, rel, planted in cases:
            with self.subTest(case=label):
                path = self.tmp_root / rel
                original = path.read_text(encoding="utf-8")
                try:
                    path.write_text(original.rstrip("\n") + "\n\n" + planted + "\n", encoding="utf-8")
                    _, findings = check_facts.check_repo(self.tmp_root)
                    stale = [f for f in findings if f.status == "stale" and f.path == rel]
                    self.assertTrue(stale, msg=f"{label}: expected failure in {rel} for {planted!r}")
                finally:
                    path.write_text(original, encoding="utf-8")

    def test_item2_generated_quantity_grammar_cases_all_fail(self) -> None:
        """Every generated line from QUANTITY_GRAMMAR (each fact, unit, and number form) fails."""
        repo = D.load_repo_facts(self.tmp_root)
        cases = check_facts.generate_grammar_test_cases(repo)
        self.assertGreaterEqual(len(cases), 100)

        readme = self.tmp_root / "README.md"
        original = readme.read_text(encoding="utf-8")
        base_lines = original.rstrip("\n").splitlines()
        start_ln = len(base_lines) + 2
        planted_block = "\n".join(line for _, line in cases)
        try:
            readme.write_text("\n".join(base_lines) + "\n\n" + planted_block + "\n", encoding="utf-8")
            _, findings = check_facts.check_repo(self.tmp_root)
            stale_lines = {
                f.line
                for f in findings
                if f.status == "stale" and f.path == "README.md" and f.fact == "unbound_quantity"
            }
            missed = [
                (cid, start_ln + idx, line)
                for idx, (cid, line) in enumerate(cases)
                if (start_ln + idx) not in stale_lines
            ]
            self.assertEqual(missed, [], msg=f"{len(missed)}/{len(cases)} generated cases missed: {missed[:10]}")
        finally:
            readme.write_text(original, encoding="utf-8")

    def test_item3_allowlist_classes_release_gate_and_merged_branch(self) -> None:
        """Allowlist classes are validated, release gate rejects pending, and merged pending branch fails normal check."""
        self._plant_pending_entry()
        # 1. Normal CLI check prints pending count
        proc = self._run_cli("--check-facts", "--root", str(self.tmp_root))
        self.assertEqual(proc.returncode, 0, msg=proc.stdout + proc.stderr)
        self.assertRegex(proc.stdout, r"pending=\d+")

        # 2. Release gate (--require-recorded) fails on pending allowlist entries even when result files are recorded
        proc_gate = self._run_cli("--check-facts", "--require-recorded", "--root", str(self.tmp_root))
        self.assertEqual(proc_gate.returncode, 1)
        self.assertIn("pending allowlist entries remain", proc_gate.stderr)

        # 3. Missing/invalid class or pending without branch fails check_repo
        al_path = self.tmp_root / "spec/facts-allowlist.json"
        orig_al = al_path.read_text(encoding="utf-8")
        try:
            doc = json.loads(orig_al)
            doc["entries"][0]["class"] = "bogus"
            al_path.write_text(json.dumps(doc), encoding="utf-8")
            _, findings = check_facts.check_repo(self.tmp_root)
            self.assertTrue(any(f.status == "stale" and f.fact == "allowlist" for f in findings))

            doc = json.loads(orig_al)
            doc["entries"][0]["class"] = "pending"
            doc["entries"][0].pop("branch", None)
            al_path.write_text(json.dumps(doc), encoding="utf-8")
            _, findings = check_facts.check_repo(self.tmp_root)
            self.assertTrue(any(f.status == "stale" and "missing branch" in f.found for f in findings))
        finally:
            al_path.write_text(orig_al, encoding="utf-8")

        # 4. Pending entry whose branch IS merged into HEAD fails normal check (real git repo proof)
        with tempfile.TemporaryDirectory(prefix="weavon-git-merge-") as td:
            groot = Path(td)
            env = {**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t"}
            subprocess.run(["git", "-C", str(groot), "init", "-b", "main"], check=True, capture_output=True)
            (groot / "a.txt").write_text("base\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(groot), "add", "a.txt"], check=True, capture_output=True)
            subprocess.run(["git", "-C", str(groot), "commit", "-m", "base"], check=True, capture_output=True, env=env)
            subprocess.run(["git", "-C", str(groot), "checkout", "-b", "fix/demo-merged"], check=True, capture_output=True)
            (groot / "b.txt").write_text("branch\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(groot), "add", "b.txt"], check=True, capture_output=True)
            subprocess.run(["git", "-C", str(groot), "commit", "-m", "branch"], check=True, capture_output=True, env=env)
            subprocess.run(["git", "-C", str(groot), "checkout", "main"], check=True, capture_output=True)
            self.assertFalse(check_facts._is_branch_merged_into_head(groot, "fix/demo-merged"))
            subprocess.run(["git", "-C", str(groot), "merge", "--no-ff", "fix/demo-merged", "-m", "merge"], check=True, capture_output=True, env=env)
            self.assertTrue(check_facts._is_branch_merged_into_head(groot, "fix/demo-merged"))

        # And check_repo fails normal check when a pending branch is marked merged
        _, findings = check_facts.check_repo(self.tmp_root, merged_branches={self._DEMO_BRANCH})
        merged_stale = [f for f in findings if f.status == "stale" and f.fact == "allowlist_pending"]
        self.assertTrue(merged_stale, msg="expected allowlist_pending failure for merged branch")
        self.assertIn(self._DEMO_BRANCH, merged_stale[0].found)

    def test_pending_branch_counts_as_merged_when_it_is_an_ancestor_of_head(self) -> None:
        """A pull request that brings a pending branch fails before the merge, because the check reads HEAD."""
        with tempfile.TemporaryDirectory(prefix="weavon-git-head-") as td:
            groot = Path(td)
            env = {**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t"}

            def git(*args: str) -> None:
                subprocess.run(["git", "-C", str(groot), *args], check=True, capture_output=True, env=env)

            def commit_on(branch: str, name: str) -> None:
                git("checkout", "-q", "-b", branch, "main")
                (groot / name).write_text(name + "\n", encoding="utf-8")
                git("add", name)
                git("commit", "-q", "-m", name)

            git("init", "-q", "-b", "main")
            (groot / "base.txt").write_text("base\n", encoding="utf-8")
            git("add", "base.txt")
            git("commit", "-q", "-m", "base")
            commit_on("fix/brought-by-pr", "brought.txt")
            commit_on("fix/still-open", "open.txt")
            git("checkout", "-q", "--detach", "main")
            git("merge", "-q", "--no-ff", "fix/brought-by-pr", "-m", "pull request merge commit")

            self.assertTrue(check_facts._is_branch_merged_into_head(groot, "fix/brought-by-pr"))
            self.assertFalse(check_facts._is_branch_merged_into_head(groot, "fix/still-open"))

    def test_item5_unified_counts_match_across_cli_modes_and_allowlist_file(self) -> None:
        """--check-facts, --list-facts, --update-facts, and spec/facts-allowlist.json report one consistent set of counts."""
        p_check = self._run_cli("--check-facts", "--root", str(self.tmp_root))
        p_list = self._run_cli("--list-facts", "--root", str(self.tmp_root))
        p_upd = self._run_cli("--update-facts", "--root", str(self.tmp_root))
        self.assertEqual(p_check.returncode, 0, msg=p_check.stdout + p_check.stderr)
        self.assertEqual(p_list.returncode, 0, msg=p_list.stdout + p_list.stderr)
        self.assertEqual(p_upd.returncode, 0, msg=p_upd.stdout + p_upd.stderr)

        check_summary = p_check.stdout.strip().splitlines()[-1]
        list_summary = p_list.stdout.strip().splitlines()[-1]
        upd_summary = p_upd.stdout.strip().splitlines()[-1]

        # Extract key=value pairs from check and list summaries
        import re as _re
        kv_check = dict(_re.findall(r"(\w+)=(\d+)", check_summary))
        kv_list = dict(_re.findall(r"(\w+)=(\d+)", list_summary))
        kv_upd = dict(_re.findall(r"(\w+)=(\d+)", upd_summary))

        self.assertEqual(kv_check, kv_list, msg=f"check={check_summary!r} list={list_summary!r}")
        self.assertEqual(kv_check["bound_spans"], kv_upd["bound_spans"], msg=f"check={check_summary!r} upd={upd_summary!r}")

        doc = json.loads((self.tmp_root / "spec/facts-allowlist.json").read_text(encoding="utf-8"))
        self.assertEqual(int(kv_check["allowlist_entries"]), len(doc["entries"]))
        pending_file = sum(1 for e in doc["entries"] if e["class"] == "pending")
        self.assertEqual(int(kv_check["pending"]), pending_file)

    def test_times_repeat_count_passes_and_speed_comparisons_fail(self) -> None:
        """Plain repeat counts ('two times') pass, while '41x faster' and 'forty-two times as fast' fail."""
        readme = self.tmp_root / "README.md"
        original = readme.read_text(encoding="utf-8")
        try:
            readme.write_text(original.rstrip("\n") + "\n\nRun the command two times to see the cache.\n", encoding="utf-8")
            _, findings = check_facts.check_repo(self.tmp_root)
            stale = [f for f in findings if f.status == "stale"]
            self.assertEqual(stale, [], msg=f"unexpected false alarm on repeat count: {stale}")

            for label, line in (
                ("41x_faster", "Weavon is 41x faster than Pandoc."),
                ("42_times_as_fast", "It is about forty-two times as fast."),
            ):
                with self.subTest(case=label):
                    readme.write_text(original.rstrip("\n") + "\n\n" + line + "\n", encoding="utf-8")
                    _, findings = check_facts.check_repo(self.tmp_root)
                    stale = [f for f in findings if f.status == "stale" and f.path == "README.md"]
                    self.assertTrue(stale, msg=f"expected failure for {line!r}")
        finally:
            readme.write_text(original, encoding="utf-8")

    @staticmethod
    def _run_bump_each_fact_audit(root: Path) -> list[dict[str, object]]:
        """Bumps each fact source in `root`, runs --update-facts and --check, and audits remaining old values."""
        import re as _re

        tracked = check_facts._tracked_files(root)
        gen_paths = check_facts._generated_site_paths()
        repo0 = D.load_repo_facts(root)
        allowlist0, _ = check_facts.load_allowlist(root)

        ver = repo0["weavonVersion"]
        pver = repo0["pandocVersion"]
        msrv = repo0["msrv"]
        tc = repo0["rustToolchain"]
        rdate = repo0["releaseDate"]
        h_bytes = int(repo0["headlineBinaryBytes"])

        # Independent of check_facts._is_skipped: scan EVERY tracked UTF-8 text file.
        # Accept a remaining old value ONLY if rewritten, reported by check_repo,
        # classified record/history in allowlist or history block, or inside an
        # explicit record/history data directory (never user-visible help/docs/code).
        record_only_prefixes = (
            "conformance/",
            "benchmarks/",
            "spec/",
            "third_party/",
            "docs/csl/",
            "crates/weavon-highlight/data/",
            "crates/weavon-data/data/templates/",
            "crates/weavon-data/data/dzslides/",
            "crates/weavon-data/data/csl/",
            "crates/weavon-data/data/fonts/",
        )
        record_only_exact = {
            "Cargo.lock",
            "tools/measure/licence-allow.tsv",
            "tools/site/check_facts.py",
            "tools/measure/test_facts.py",
            "tools/check_repo_hygiene.py",
            "tools/test_check_repo_hygiene.py",
            "tools/repo-hygiene-baseline.json",
        }
        record_only_re = _re.compile(r"(?:/tests/(?:fixtures|replay|data)/|\.jsonl$|\.tsv$|replay\.json$)")

        def is_record_store(rel: str) -> bool:
            return (
                rel in gen_paths
                or rel in record_only_exact
                or any(rel.startswith(p) for p in record_only_prefixes)
                or bool(record_only_re.search(rel))
            )

        # Ensure every tracked non-record UTF-8 text file in the real repository
        # matching any old fact value is present in `root` (independent of
        # `check_facts._is_skipped` and `_build_minimal_repo_copy`).
        orig_cache: dict[str, str] = {}
        for rel in tracked:
            if rel in gen_paths or Path(rel).suffix.lower() in check_facts._BIN_EXTS:
                continue
            p = root / rel
            if p.is_file():
                try:
                    orig_cache[rel] = p.read_text(encoding="utf-8")
                except (UnicodeDecodeError, OSError):
                    pass

        def mut_text(rel: str, fn) -> tuple[Path, str | None]:
            p = root / rel
            orig = p.read_text(encoding="utf-8")
            p.write_text(fn(orig), encoding="utf-8")
            return (p, orig)

        def bump_inv_list(s: str, item: str) -> str:
            d = json.loads(s)
            if isinstance(d, list):
                d.append(item)
            else:
                for v in d.values():
                    if isinstance(v, list):
                        v.append(item)
                        break
            return json.dumps(d, indent=2) + "\n"

        def bump_pandoc():
            return [
                mut_text("spec/inventory/oracle.json", lambda s: s.replace(pver, "9.99")),
                *_record_server_matrix_against(mut_text, pver, "9.99"),
            ]

        def bump_weavon_version():
            return [
                mut_text("Cargo.toml", lambda s: s.replace(f'version = "{ver}"', 'version = "9.8.7"', 1)),
                mut_text("CHANGELOG.md", lambda s: s.replace(f"## [{ver}]", "## [9.8.7]", 1)),
                *_record_server_matrix_for(mut_text, ver, "9.8.7"),
            ]

        def bump_release_date():
            return [mut_text("CHANGELOG.md", lambda s: s.replace(rdate, "2099-01-02", 1))]

        def bump_msrv():
            return [mut_text("Cargo.toml", lambda s: s.replace(f'rust-version = "{msrv}"', 'rust-version = "9.77"', 1))]

        def bump_rust_toolchain():
            return [mut_text("rust-toolchain.toml", lambda s: s.replace(tc, "9.88.7", 1))]

        def bump_crates():
            dummy = root / "crates/weavon-dummy-bump"
            (dummy / "src").mkdir(parents=True, exist_ok=True)
            (dummy / "Cargo.toml").write_text('[package]\nname = "weavon-dummy-bump"\nversion = "0.3.0"\n', encoding="utf-8")
            (dummy / "src/lib.rs").write_text("#![forbid(unsafe_code)]\n", encoding="utf-8")
            saved = mut_text("Cargo.toml", lambda s: s.replace('"crates/weavon",', '"crates/weavon",\n  "crates/weavon-dummy-bump",', 1))
            return [saved, (dummy, None)]

        def bump_release_targets():
            return [mut_text(".github/workflows/release.yml", lambda s: s.replace("target: x86_64-pc-windows-msvc", "target: x86_64-pc-windows-msvc\n          - target: riscv64-unknown-linux-gnu", 1))]

        def bump_format_counts():
            def mut_cap(s: str) -> str:
                c = json.loads(s)
                c["input_formats"]["dummyin"] = {"status": "pass", "units": 1, "passing": 1}
                c["output_formats"]["dummyout"] = {"status": "pass", "units": 1, "passing": 1}
                c["extensions"]["dummyext"] = {"status": "pass", "units": 1, "passing": 1}
                c["options"]["dummyopt"] = {"status": "pass", "units": 1, "passing": 1}
                return json.dumps(c, indent=2) + "\n"
            return [
                mut_text("crates/weavon/src/formats.rs", lambda s: s.replace('"markdown",', '"markdown",\n    "dummyfmt",', 2)),
                mut_text("spec/inventory/input-formats.json", lambda s: bump_inv_list(s, "dummyin")),
                mut_text("spec/inventory/output-formats.json", lambda s: bump_inv_list(s, "dummyout")),
                mut_text("spec/inventory/extensions.json", lambda s: bump_inv_list(s, "dummyext")),
                mut_text("spec/inventory/options.json", lambda s: bump_inv_list(s, "dummyopt")),
                mut_text("spec/capabilities.json", mut_cap),
            ]

        def bump_highlight_languages():
            return [mut_text("spec/inventory/highlight-languages.json", lambda s: bump_inv_list(s, "dummylang"))]

        def bump_lua_names():
            return [mut_text("crates/weavon-lua/MODULES.md", lambda s: s.replace("Equal 468, different 0, absent 0.", "Equal 467, different 0, absent 1.").replace("| `FORMAT` | equal |", "| `FORMAT` | absent |", 1))]

        def bump_translated_tags():
            return [mut_text("crates/weavon-data/data/terms.tsv", lambda s: s + "zz-dummy\tFigure\tDummy\n")]

        def bump_conformance_units():
            def mut_base(s: str) -> str:
                b = json.loads(s)
                u = b.get("units", b.get("passing", []))
                if isinstance(u, list):
                    del u[-500:]
                elif isinstance(u, dict):
                    for k in list(u.keys())[-500:]:
                        del u[k]
                return json.dumps(b) + "\n"
            def mut_caps(s: str) -> str:
                c = json.loads(s)
                units = c["summary"]["units"]
                units["passing"] -= 500
                units["total"] += 880
                return json.dumps(c, indent=2) + "\n"
            return [
                mut_text("spec/capabilities.json", mut_caps),
                mut_text("spec/baseline.json", mut_base),
            ]

        def bump_corpus():
            return [mut_text("spec/corpus.json", lambda s: s.replace("127", "927").replace("128", "928"))]

        def bump_pandoc_testsuite():
            return [mut_text("spec/pandoc-testsuite.json", lambda s: s.replace("2462", "2499").replace("2500", "2599"))]

        def bump_server_matrix():
            return [
                mut_text("spec/server-summary.json", lambda s: s.replace("303", "309")),
                mut_text("docs/SERVER.md", lambda s: s.replace("303", "309")),
            ]

        def bump_binary_size():
            def mut_size(s: str) -> str:
                b = json.loads(s)
                for t in b["release_assets"]["targets"]:
                    if t["target"] == D.HEADLINE_TARGET:
                        t["binary_bytes"] = 9876543
                return json.dumps(b, indent=2) + "\n"
            return [mut_text(D.RESULT_FILES["bench"], mut_size)]

        def bump_wall():
            def mut_wall(s: str) -> str:
                w = json.loads(s)
                for wl in w["workloads"]:
                    if wl["suite"] in ("conversion", "cold-start"):
                        wl["tools"]["weavon"]["median_ms"] = round(float(wl["tools"]["weavon"]["median_ms"]) * 1.73, 2)
                        if "comparison" in wl:
                            wl["comparison"]["speedup_median"] = round(float(wl["comparison"]["speedup_median"]) / 1.73, 3)
                return json.dumps(w, indent=2) + "\n"
            return [mut_text(D.RESULT_FILES["bench"], mut_wall)]

        def bump_wasm():
            def mut_wasm(s: str) -> str:
                w = json.loads(s)
                for b in w["wasm_bundles"]:
                    b["raw_bytes"] = int(b["raw_bytes"]) + 777777
                    b["gzip_bytes"] = int(b["gzip_bytes"]) + 333333
                return json.dumps(w, indent=2) + "\n"
            return [mut_text(D.RESULT_FILES["bench"], mut_wasm)]

        groups = [
            ("pandoc_version", bump_pandoc, _re.compile(rf"(?<![A-Za-z0-9_.-])(?i:pandoc)[\s-]+v?{_re.escape(pver)}\b|jgm/pandoc/(?:releases/download/)?v?{_re.escape(pver)}/")),
            ("weavon_version", bump_weavon_version, _re.compile(rf"(?:(?<![A-Za-z0-9_.-])(?i:weavon)[\s-]+v?{_re.escape(ver)}\b|(?<![A-Za-z0-9_.-])v{_re.escape(ver)}\b|\b(?i:version)\s+v?{_re.escape(ver)}\b)")),
            ("release_date", bump_release_date, _re.compile(rf"\b(?:(?i:release|released|published|shipped)\s+(?:(?i:on|in|at|as|date|is|was):?\s+){{0,2}}{_re.escape(rdate)}|{_re.escape(rdate)}\s+(?i:release|released))\b")),
            ("msrv", bump_msrv, _re.compile(rf"(?<![A-Za-z0-9_.-])(?i:rust|msrv)[\s-]+v?{_re.escape(msrv)}\b")),
            ("rust_toolchain", bump_rust_toolchain, _re.compile(rf"\b{_re.escape(tc)}\b")),
            ("crates", bump_crates, _re.compile(r"\b(?:61|sixty[- ]one)\s+(?:workspace\s+)?crates?\b|\b60\s+of\s+61\b|\b58\s+of\s+61\b", _re.I)),
            ("release_targets", bump_release_targets, _re.compile(r"\b(?:7|seven)\s+(?:supported\s+|release\s+)?targets?\b", _re.I)),
            ("format_counts", bump_format_counts, _re.compile(r"\b(?:56|fifty[- ]six)\s+(?:native\s+)?(?:input\s+)?formats?\b|\b(?:83|eighty[- ]three)\s+(?:native\s+)?(?:output\s+)?formats?\b|\b(?:52|fifty[- ]two)\s+(?:compat\s+)?(?:input\s+)?formats?\b|\b(?:79|seventy[- ]nine)\s+(?:compat\s+)?(?:output\s+)?formats?\b|\b(?:90|ninety)\s+extensions?\b|\b146\s+(?:CLI\s+)?options?\b", _re.I)),
            ("highlight_languages", bump_highlight_languages, _re.compile(r"\b(?:194|one\s+hundred\s+(?:and\s+)?ninety[- ]four)\s+(?:highlight\s+)?languages?\b", _re.I)),
            ("lua_names", bump_lua_names, _re.compile(r"\b468\s+(?:of|/)\s+468\b")),
            ("translated_tags", bump_translated_tags, _re.compile(rf"\b{repo0['translatedLanguageTags']}\s+(?:translated\s+)?language\s+tags?\b", _re.I)),
            ("conformance_units", bump_conformance_units, _re.compile(r"\b66[ ,._]?073\b|\b66[ ,._]?119\b|\b99\.93%")),
            ("corpus", bump_corpus, _re.compile(r"\b127\s+of\s+128\b")),
            ("pandoc_testsuite", bump_pandoc_testsuite, _re.compile(r"\b2[ ,._]?462\b")),
            ("server_matrix", bump_server_matrix, _re.compile(r"\b303\s+(?:of|/)\s+303\b")),
            ("binary_size", bump_binary_size, _re.compile(r"\b8\.98\s*MB\b|\b8\.56\s*MiB\b|\b8[ ,._]?979[ ,._]?200\s*(?:B|bytes)\b")),
            ("wall_workloads", bump_wall, _re.compile(r"\b119\.0x\b|\b24\.0\s+to\s+119\.0\s+times\b|\b24\.0x\s+to\s+119\.0x\b")),
            ("wasm_sizes", bump_wasm, _re.compile(r"\b4\.74\s*MB\b|\b1\.94\s*MB\b|\b4[ ,._]?740[ ,._]?697\b")),
        ]

        # Pull in every matching non-record tracked text file from ROOT that is
        # not yet in `root`, so this audit always covers the full repository
        # regardless of `_build_minimal_repo_copy` or `check_facts._is_skipped`.
        added_from_root: list[str] = []
        orig_allowlist_text = (root / check_facts.ALLOWLIST_REL).read_text(encoding="utf-8")
        if root.resolve() != ROOT.resolve():
            old_res = [rx for _, _, rx in groups]
            for rel in check_facts._tracked_files(ROOT):
                if (root / rel).is_file() or is_record_store(rel) or Path(rel).suffix.lower() in check_facts._BIN_EXTS:
                    continue
                src = ROOT / rel
                try:
                    raw = src.read_text(encoding="utf-8")
                except (UnicodeDecodeError, OSError):
                    continue
                if any(rx.search(raw) for rx in old_res):
                    _copy_file(ROOT, root, rel)
                    orig_cache[rel] = raw
                    added_from_root.append(rel)
            if added_from_root:
                tracked = check_facts._tracked_files(root)
                full_allow = json.loads((ROOT / check_facts.ALLOWLIST_REL).read_text(encoding="utf-8"))
                present = set(tracked)
                filtered = [e for e in full_allow["entries"] if e["path"] in present]
                updated_allow = json.dumps({"entries": filtered}, indent=2) + "\n"
                (root / check_facts.ALLOWLIST_REL).write_text(updated_allow, encoding="utf-8")
                orig_cache[check_facts.ALLOWLIST_REL] = updated_allow
                allowlist0, _ = check_facts.load_allowlist(root)

        results: list[dict[str, object]] = []
        try:
          for gname, mut_fn, old_re in groups:
            saved = mut_fn()
            try:
                check_facts.rewrite_repo(root)
                mut_rels = {str(p.relative_to(root)) for p, orig in saved if orig is not None}
                rewritten_lines = 0
                for rel, old_t in orig_cache.items():
                    if rel in mut_rels:
                        continue
                    new_t = (root / rel).read_text(encoding="utf-8")
                    if new_t != old_t:
                        rewritten_lines += sum(1 for a, b in zip(old_t.splitlines(), new_t.splitlines()) if a != b)

                repo_new, findings = check_facts.check_repo(root)
                tokens_new = check_facts.build_fact_tokens(repo_new)
                stale = [f for f in findings if f.status == "stale"]
                reported_locs = {(f.path, f.line) for f in stale if f.line > 0}
                reported_files = {f.path for f in stale if f.line == 0}

                reported_hits = 0
                rec_hist_hits = 0
                missed: list[tuple[str, int, str]] = []
                for rel in tracked:
                    if rel in mut_rels or Path(rel).suffix.lower() in check_facts._BIN_EXTS:
                        continue
                    if is_record_store(rel):
                        continue
                    p = root / rel
                    if not p.is_file():
                        continue
                    try:
                        raw = p.read_text(encoding="utf-8")
                    except (UnicodeDecodeError, OSError):
                        continue
                    # A bound span follows its own source, so a value in it is current.
                    _, span_ranges, _ = check_facts.process_bound_spans(rel, raw, tokens_new, rewrite=False)
                    masked = check_facts._mask_ranges(raw, span_ranges, sentinel="«FACT»")
                    hist_ranges, _ = check_facts._history_ranges(rel, masked)
                    masked = check_facts._mask_ranges(masked, hist_ranges, sentinel=" ") if hist_ranges else masked
                    raw_lines = raw.splitlines()
                    if rel.endswith(".rs"):
                        cands = [(ln, ct, raw_lines[ln - 1] if 1 <= ln <= len(raw_lines) else "") for ln, ct, _ in check_facts._extract_rust_comments(masked)]
                    else:
                        ml = masked.splitlines()
                        cands = [(ln, ml[ln - 1], raw_lines[ln - 1] if ln <= len(raw_lines) else "") for ln in range(1, len(ml) + 1)]
                    for ln, scan_s, rline in cands:
                        if not old_re.search(check_facts.normalize_for_quantity_scan(scan_s)):
                            continue
                        if (rel, ln) in reported_locs or rel in reported_files:
                            reported_hits += 1
                            continue
                        entry = allowlist0.get((check_facts.allowlist_path(rel), rline.strip()))
                        if entry and entry.entry_class in ("record", "history"):
                            rec_hist_hits += 1
                            continue
                        missed.append((rel, ln, rline.strip()[:100]))
                results.append({
                    "group": gname,
                    "rewritten": rewritten_lines,
                    "reported": reported_hits,
                    "record_or_history": rec_hist_hits,
                    "missed": missed,
                })
            finally:
                for rel, old_t in orig_cache.items():
                    p = root / rel
                    if p.is_file() and p.read_text(encoding="utf-8") != old_t:
                        p.write_text(old_t, encoding="utf-8")
                for p, orig in reversed(saved):
                    if orig is None:
                        shutil.rmtree(p, ignore_errors=True)
                    else:
                        p.write_text(orig, encoding="utf-8")
        finally:
            for rel in added_from_root:
                p = root / rel
                if p.is_file():
                    p.unlink()
            if added_from_root:
                (root / check_facts.ALLOWLIST_REL).write_text(orig_allowlist_text, encoding="utf-8")
        return results

    def test_benchmark_spans_name_the_measured_version(self) -> None:
        """Timings keep the version that the result files measured, and a span relabelled to the source version is stale."""
        import re

        repo = D.load_repo_facts(self.tmp_root)
        source = repo["weavonVersion"]
        key = lambda version: tuple(int(part) for part in version.split("."))
        measured = max((v for v in repo["releaseDates"] if key(v) < key(source)), key=key)
        span = re.compile(r"(<!-- fact:measured_version_v -->)v[0-9.]+(<!-- /fact -->)")
        self._mutate_file("README.md", lambda text: span.sub(rf"\g<1>v{source}\g<2>", text, count=1))
        line = next(n for n, text in enumerate((self.tmp_root / "README.md").read_text(encoding="utf-8").splitlines(), 1)
                    if span.search(text))
        records = list(published_release.load_records(self.tmp_root))
        for assets in (measured, source):
            with self.subTest(timings=measured, assets=assets):
                for rel in records:
                    def relabel(text: str) -> str:
                        doc = json.loads(text)
                        doc["weavon"]["version"] = re.sub(r"^weavon \S+", f"weavon {measured}", doc["weavon"]["version"])
                        doc["release_assets"]["tag"] = f"v{assets}"
                        return json.dumps(doc)
                    self._mutate_file(rel, relabel)
                _, findings = check_facts.check_repo(self.tmp_root)
                stale = [f for f in findings if f.status == "stale"]
                self.assertIn(("README.md", line, f"v{source}", f"v{measured}"),
                              [(f.path, f.line, f.found, f.expected) for f in stale if f.fact == "measured_version_v"])
                for prefix, version in (("measured_", measured), ("release_binary_", assets)):
                    expected = {f.expected for f in stale if f.fact.startswith(prefix) and f.kind != "manifest"}
                    self.assertLessEqual(expected, {f"v{version}", f"Weavon v{version}"}, prefix)
                self.assertFalse([f for f in stale if f.fact == "measured_version"])

    def test_bump_each_fact(self) -> None:
        """Bumping each fact source leaves zero unreported non-record/non-history lines holding the old value."""
        results = self._run_bump_each_fact_audit(self.tmp_root)
        failures = {r["group"]: r["missed"] for r in results if r["missed"]}
        self.assertEqual(
            failures,
            {},
            msg="\n".join(
                f"{g}: {len(ms)} missed (e.g. {ms[:3]})" for g, ms in sorted(failures.items())
            ),
        )

    def test_allowlist_rejects_present_fact_value_in_not_a_fact_or_pending(self) -> None:
        """A not-a-fact or pending allowlist entry holding the present value of a fact fails check_repo."""
        al_path = self.tmp_root / "spec/facts-allowlist.json"
        readme = self.tmp_root / "README.md"
        orig_al = al_path.read_text(encoding="utf-8")
        orig_rm = readme.read_text(encoding="utf-8")
        planted = "Weavon targets Pandoc 3.14 in compat mode."
        try:
            readme.write_text(orig_rm.rstrip("\n") + "\n\n" + planted + "\n", encoding="utf-8")
            for cls in ("not-a-fact", "pending"):
                with self.subTest(entry_class=cls):
                    doc = json.loads(orig_al)
                    entry = {"path": "README.md", "text": planted, "class": cls, "reason": "planted test"}
                    if cls == "pending":
                        entry["branch"] = "fix/pandoc-3.14-proof"
                    doc["entries"].append(entry)
                    al_path.write_text(json.dumps(doc), encoding="utf-8")
                    _, findings = check_facts.check_repo(self.tmp_root)
                    bad = [f for f in findings if f.status == "stale" and f.fact == "allowlist_present_fact"]
                    self.assertTrue(bad, msg=f"expected allowlist_present_fact failure for class={cls}")
        finally:
            al_path.write_text(orig_al, encoding="utf-8")
            readme.write_text(orig_rm, encoding="utf-8")

    def test_user_visible_help_files_checked_live_and_rewritten(self) -> None:
        """Plain-text CLI help files are never excluded, fail --check on bump, and rewrite cleanly."""
        gen_paths = check_facts._generated_site_paths()
        for rel in (
            *check_facts._USER_HELP_PANDOC_FILES,
            "crates/weavon-data/data/cold/srv_cli_help.txt",
            "crates/weavon-data/data/cold/srv_mcp_instructions.txt",
            "crates/weavon-data/data/cold/srv_lsp_x_options.txt",
            "crates/weavon-data/data/cold/srv_preview_page.txt",
        ):
            self.assertIsNone(check_facts._skip_category(rel, gen_paths), msg=f"must not exclude {rel}")

        before = {rel: (self.tmp_root / rel).read_bytes() for rel in check_facts._USER_HELP_PANDOC_FILES}
        check_facts.rewrite_repo(self.tmp_root)
        after_same = {rel: (self.tmp_root / rel).read_bytes() for rel in check_facts._USER_HELP_PANDOC_FILES}
        self.assertEqual(before, after_same)

        oracle_path = self.tmp_root / "spec/inventory/oracle.json"
        orig_oracle = oracle_path.read_text(encoding="utf-8")
        try:
            oracle_path.write_text(orig_oracle.replace("3.14", "3.15"), encoding="utf-8")
            _record_server_matrix_against(self._mutate_file, "3.14", "3.15")
            _, findings = check_facts.check_repo(self.tmp_root)
            help_set = set(check_facts._USER_HELP_PANDOC_FILES)
            stale_help = [f for f in findings if f.status == "stale" and f.path in help_set]
            stale_lines = sorted({(f.path, f.line) for f in stale_help})
            self.assertEqual(
                stale_lines,
                [
                    ("crates/weavon-cli/cold_texts.txt", 94),
                    ("crates/weavon-cli/cold_texts.txt", 106),
                    ("crates/weavon-cli/cold_texts.txt", 115),
                    ("crates/weavon-data/data/cold/cli_usage_setup.txt", 5),
                ],
            )

            check_facts.rewrite_repo(self.tmp_root)
            _, findings_after = check_facts.check_repo(self.tmp_root)
            stale_help_after = [f for f in findings_after if f.status == "stale" and f.path in help_set]
            self.assertEqual(stale_help_after, [])
            for rel, ln in stale_lines:
                line_text = (self.tmp_root / rel).read_text(encoding="utf-8").splitlines()[ln - 1]
                self.assertIn("3.15", line_text, msg=f"{rel}:{ln} not updated")
                self.assertNotIn("3.14", line_text, msg=f"{rel}:{ln} kept 3.14")
        finally:
            oracle_path.write_text(orig_oracle, encoding="utf-8")
            for rel, raw_b in before.items():
                (self.tmp_root / rel).write_bytes(raw_b)

    # -------------------------------------------------------------------------
    # PR 45 inventory & generator defect tests
    # -------------------------------------------------------------------------

    def test_lua_single_count_in_latest_and_facts_json(self) -> None:
        """PR 45 defect 1: latest.json and facts.json share one validated Lua count."""
        def flip_one_lua_row(text: str) -> str:
            updated = text.replace("| `FORMAT` | equal |", "| `FORMAT` | absent |", 1)
            self.assertNotEqual(updated, text)
            return updated.replace("Equal 468, different 0, absent 0.", "Equal 467, different 0, absent 1.", 1)

        self._mutate_file("crates/weavon-lua/MODULES.md", flip_one_lua_row)
        with mock.patch.object(build_site, "ROOT", self.tmp_root), mock.patch.object(build_site, "_ACTIVE_REPO", None):
            latest = build_site.latest_json()
            facts = build_site.facts_json()

        self.assertEqual(latest["summary"]["lua"], {"equal": 467, "total": 468})
        self.assertEqual(facts["values"]["luaEqual"]["value"], 467)
        self.assertEqual(facts["values"]["luaTotal"]["value"], 468)
        _, findings = check_facts.check_repo(self.tmp_root)
        stale_lua = [f for f in findings if f.status == "stale" and f.fact == "lua_names"]
        self.assertTrue(any(f.path == "site/data/latest.json" for f in stale_lua), msg=stale_lua)
        self.assertTrue(any(f.path == "site/data/facts.json" for f in stale_lua), msg=stale_lua)

    def test_lua_inventory_rejects_invalid_state(self) -> None:
        """PR 45 defect 2a: invalid Lua state ('missing') fails parsing and CLI check."""
        self._mutate_file(
            "crates/weavon-lua/MODULES.md",
            lambda text: text.replace("| `FORMAT` | equal |", "| `FORMAT` | missing |", 1),
        )
        with self.assertRaisesRegex(ValueError, "invalid Lua state 'missing'"):
            D.parse_lua_modules(self.tmp_root / "crates/weavon-lua/MODULES.md")

    def test_lua_inventory_parses_extra_spaced_unmatched_row(self) -> None:
        """PR 45 defect 2a: extra-spaced row with unmatched name is parsed, not ignored."""
        self._mutate_file(
            "crates/weavon-lua/MODULES.md",
            lambda text: text.replace(
                "| `FORMAT` | equal |",
                "| `FORMAT` | equal |\n|   `pandoc.unmatched_extra`   |   absent   |",
                1,
            ),
        )
        with self.assertRaisesRegex(ValueError, "disagrees with table rows"):
            D.parse_lua_modules(self.tmp_root / "crates/weavon-lua/MODULES.md")

    def test_lua_inventory_rejects_malformed_and_duplicate_rows(self) -> None:
        """PR 45 defect 2a: malformed row without backticks or duplicate name fails."""
        self._mutate_file(
            "crates/weavon-lua/MODULES.md",
            lambda text: text.replace("| `FORMAT` | equal |", "| FORMAT | equal |", 1),
        )
        with self.assertRaisesRegex(ValueError, "backtick-wrapped"):
            D.parse_lua_modules(self.tmp_root / "crates/weavon-lua/MODULES.md")

    def test_highlight_inventory_rejects_duplicate_names(self) -> None:
        """PR 45 defect 2b: duplicate highlight language keeping length 194 fails."""
        def plant_duplicate(text: str) -> str:
            items = json.loads(text)
            self.assertEqual(len(items), 194)
            items[-1] = items[0]
            return json.dumps(items, indent=2) + "\n"

        self._mutate_file("spec/inventory/highlight-languages.json", plant_duplicate)
        with self.assertRaisesRegex(ValueError, "duplicate entry"):
            D.parse_distinct_json_list(self.tmp_root / "spec/inventory/highlight-languages.json", "highlight-languages")

    def _server_summary(self) -> dict:
        return json.loads((self.tmp_root / "spec/server-summary.json").read_text(encoding="utf-8"))

    def _parse_server_record(self) -> dict:
        summary = self._server_summary()
        return D.parse_server_record(self.tmp_root / "docs/SERVER.md", release=summary["recordedFor"], oracle=summary["oracle"])

    def test_server_record_follows_docs_server_and_fails_on_difference(self) -> None:
        """PR 45 defect 3: generator reads docs/SERVER.md and fails when counts drift."""
        summary = self._server_summary()
        equal, total = summary["matrixEqual"], summary["matrixTotal"]
        pct, lower_pct = (f"{100 * n / total:.2f}%" for n in (equal, equal - 1))
        self._mutate_file(
            "docs/SERVER.md",
            lambda text: text.replace(f"{equal:,} of {total:,}", f"{equal - 1:,} of {total:,}", 1).replace(f">{pct}<", f">{lower_pct}<", 1),
        )
        with self.assertRaisesRegex(ValueError, f"server deliberate unit count {total - equal + 1}"):
            self._parse_server_record()

    def test_server_record_of_an_older_oracle_fails(self) -> None:
        """Issue 151: a server matrix of an older oracle stops the facts until a new run."""
        current = self._server_summary()["oracle"]
        self._mutate_file("spec/server-summary.json", lambda text: text.replace(f'"oracle": "{current}"', '"oracle": "Pandoc 3.13"'))
        self._mutate_file("docs/SERVER.md", lambda text: text.replace(f"units match <!-- facts:history-start -->{current}", "units match <!-- facts:history-start -->Pandoc 3.13"))
        with self.assertRaisesRegex(ValueError, "recorded against Pandoc 3.13, not against the oracle"):
            D.load_repo_facts(self.tmp_root)

    def test_server_record_of_an_older_release_fails(self) -> None:
        current = self._server_summary()["recordedFor"]
        self._mutate_file("spec/server-summary.json", lambda text: text.replace(f'"recordedFor": "{current}"', '"recordedFor": "v0.0.1"'))
        self._mutate_file(
            "docs/SERVER.md",
            lambda text: text.replace(f"recorded for <!-- fact:weavon_version_v -->{current}", "recorded for <!-- fact:weavon_version_v -->v0.0.1"),
        )
        with self.assertRaisesRegex(ValueError, f"recorded for v0.0.1, not for the release v{D.WEAVON_VERSION} of Cargo.toml"):
            D.load_repo_facts(self.tmp_root)

    def test_server_record_names_the_run_of_the_summary(self) -> None:
        """Issue 151: docs/SERVER.md names the release and the oracle of spec/server-summary.json."""
        summary = self._server_summary()
        self._mutate_file(
            "docs/SERVER.md",
            lambda text: text.replace(f"recorded for <!-- fact:weavon_version_v -->{summary['recordedFor']}", "recorded for <!-- fact:weavon_version_v -->v0.1.0"),
        )
        with self.assertRaisesRegex(ValueError, f"server record of v0.1.0 against {summary['oracle']} disagrees"):
            self._parse_server_record()

    def test_missing_result_file_fails_facts_check(self) -> None:
        """Deleting any required result file makes load_repo_facts and CLI check fail."""
        target = self.tmp_root / D.RESULT_FILES["bench.linux-x86_64"]
        saved = target.read_text(encoding="utf-8")
        self.addCleanup(lambda: target.write_text(saved, encoding="utf-8"))
        target.unlink()
        with self.assertRaisesRegex(ValueError, "missing required result file"):
            D.load_repo_facts(self.tmp_root)
        proc = self._run_cli("--check-facts", "--root", str(self.tmp_root))
        self.assertEqual(proc.returncode, 1)
        self.assertIn("missing required result file", proc.stderr)

    # -------------------------------------------------------------------------
    # Point 5: Release-gate unrecorded check & bench/result-files schema v2
    # -------------------------------------------------------------------------

    def test_point5_release_gate_rejects_unrecorded_and_accepts_bench_suite_v2(self) -> None:
        """Point 5: release gate fails on unrecorded result files, CI does not, and site_data reads the schema-v2 bench file."""
        release_yml = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        ci_yml = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        gate = (ROOT / "scripts/gate.py").read_text(encoding="utf-8")
        recorded = next(line for line in gate.splitlines() if 'Check("site-recorded"' in line)
        self.assertIn('"--check", "--require-recorded"]', recorded)
        self.assertIn('("release", "publish")', recorded)
        self.assertIn("scripts/gate.py --profile release", release_yml)
        self.assertNotIn("--require-recorded", ci_yml)

        self._mutate_file(
            "spec/server-summary.json",
            lambda text: json.dumps({**json.loads(text), "measured_by": "unrecorded run, replace"}, indent=2) + "\n",
        )
        self.assertEqual(
            D.unrecorded_result_sources(D.load_repo_facts(self.tmp_root)),
            [("server_summary", "spec/server-summary.json")],
        )

        for rel in ("spec/server-summary.json",):
            self._mutate_file(
                rel,
                lambda text: json.dumps({**json.loads(text), "measured_by": "weavon-harness recorded run 2026-12-08"}, indent=2) + "\n",
            )

        loaded = D.load_repo_facts(self.tmp_root)
        self.assertEqual(D.unrecorded_result_sources(loaded), [])
        doc = json.loads((self.tmp_root / D.RESULT_FILES["bench"]).read_text(encoding="utf-8"))
        self.assertEqual(doc["schema_version"], 2)
        by_id = {wl["id"]: wl for wl in doc["workloads"]}
        cold = by_id["cold-start"]["tools"]
        self.assertEqual(loaded["coldStart"]["weavonMs"], cold["weavon"]["median_ms"])
        self.assertEqual(loaded["coldStart"]["pandocMs"], cold["pandoc"]["median_ms"])
        target = next(t for t in doc["release_assets"]["targets"] if t["target"] == D.HEADLINE_TARGET)
        self.assertEqual(loaded["headlineBinaryBytes"], target["binary_bytes"])

    def test_release_gate_needs_the_harness_stamp_on_the_conformance_numbers(self) -> None:
        self.assertEqual(D.load_repo_facts(self.tmp_root)["measuredBy"]["conformance"], "weavon-harness run --matrix")
        for stamp in (None, D.UNRECORDED_RUN_STATE):
            def restamp(text: str, stamp: str | None = stamp) -> str:
                caps = {key: value for key, value in json.loads(text).items() if key != "generated_by"}
                if stamp is not None:
                    caps["generated_by"] = stamp
                return json.dumps(caps, indent=2) + "\n"

            self._mutate_file("spec/capabilities.json", restamp)
            loaded = D.load_repo_facts(self.tmp_root)
            self.assertIn(("conformance", "spec/capabilities.json"), D.unrecorded_result_sources(loaded), stamp)

    # -------------------------------------------------------------------------
    # Point 6: Live site verifier covers all site/ files
    # -------------------------------------------------------------------------

    def test_point6_live_site_verifier_checks_all_site_files(self) -> None:
        """Point 6: verify_live_site.py hashes every file in site/ with bounded parallelism and reports each differing path."""
        import verify_live_site  # noqa: E402

        pages = (ROOT / ".github/workflows/pages.yml").read_text(encoding="utf-8")
        self.assertIn("tools/site/verify_live_site.py", pages)
        self.assertIn("https://weavon.org", pages)
        self.assertLess(pages.index("actions/deploy-pages"), pages.index("verify_live_site.py"))

        real_site_files = verify_live_site.list_site_files(ROOT / "site")
        self.assertGreater(len(real_site_files), 50)
        self.assertIn("benchmarks.html", real_site_files)
        self.assertIn("install.html", real_site_files)
        self.assertIn("assets/og-card.svg", real_site_files)

        with tempfile.TemporaryDirectory(prefix="weavon-live-test-") as td:
            served = Path(td) / "served"
            built = Path(td) / "built"
            sample_files = (
                ("llms.txt", "Weavon 0.3.0 8.98 MB\n"),
                ("index.html", "<!doctype html><title>Weavon</title>\n"),
                ("data/latest.json", '{"weavonVersion":"0.3.0"}\n'),
                ("benchmarks.html", "<!doctype html><p>23.07 ms</p>\n"),
                ("install.html", "<!doctype html><p>8.98 MB</p>\n"),
                ("assets/og-card.svg", "<svg><text>8.98 MB</text></svg>\n"),
            )
            for rel, body in sample_files:
                for base in (served, built):
                    p = base / rel
                    p.parent.mkdir(parents=True, exist_ok=True)
                    p.write_text(body, encoding="utf-8")

            class QuietHandler(http.server.SimpleHTTPRequestHandler):
                def log_message(self, format: str, *args: object) -> None:
                    return

            handler = functools.partial(QuietHandler, directory=str(served))
            server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
            port = server.server_address[1]
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                base_url = f"http://127.0.0.1:{port}"
                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    rc = verify_live_site.main(
                        ["--base-url", base_url, "--site-dir", str(built), "--concurrency", "4", "--attempts", "1", "--delay", "0"]
                    )
                self.assertEqual(rc, 0)
                self.assertIn("6 files match", buf.getvalue())

                (served / "benchmarks.html").write_text("<!doctype html><p>stale 24.90 ms</p>\n", encoding="utf-8")
                (served / "assets/og-card.svg").write_text("<svg><text>stale 9.00 MB</text></svg>\n", encoding="utf-8")
                err = io.StringIO()
                with contextlib.redirect_stderr(err):
                    rc = verify_live_site.main(
                        ["--base-url", base_url, "--site-dir", str(built), "--concurrency", "4", "--attempts", "1", "--delay", "0"]
                    )
                self.assertEqual(rc, 1)
                self.assertIn("benchmarks.html", err.getvalue())
                self.assertIn("assets/og-card.svg", err.getvalue())
                self.assertNotIn("llms.txt", err.getvalue())
            finally:
                server.shutdown()
                server.server_close()

    def test_ci_pages_and_gate_wire_site_and_facts_checks(self) -> None:
        """PR 45 defect 4: PR CI, Pages trigger paths, and the gate cover generator inputs and outputs."""
        gate = (ROOT / "scripts/gate.py").read_text(encoding="utf-8")
        site_build = next(line for line in gate.splitlines() if 'Check("site-build"' in line)
        self.assertIn('"tools/site/build_site.py", "--check"]', site_build)
        self.assertIn('"ci"', site_build)
        site_seo = next(line for line in gate.splitlines() if 'Check("site-seo"' in line)
        self.assertIn('"tools/measure/test_site_seo.py"', site_seo)
        self.assertIn('"ci"', site_seo)
        tool_tests = next(line for line in gate.splitlines() if 'Check("tool-tests"' in line)
        self.assertIn('"ci"', tool_tests)
        self.assertIn('ctx.root / "tools/measure/test_facts.py"', gate)

        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertIn("pull_request:", ci)
        self.assertIn("scripts/gate.py --profile ci", ci)

        pages = (ROOT / ".github/workflows/pages.yml").read_text(encoding="utf-8")
        for required_path in (
            "site/**",
            "tools/site/**",
            "crates/weavon-lua/MODULES.md",
            "spec/inventory/**",
            "spec/facts-allowlist.json",
            "docs/SERVER.md",
            "Cargo.toml",
            "tools/measure/test_facts.py",
        ):
            self.assertIn(required_path, pages)


class ReleasedChangelogSectionTests(unittest.TestCase):
    """A released section of CHANGELOG.md keeps the numbers of its release."""

    TEXT = (
        "# Changelog\n\n## [Unreleased]\n\n- Match <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.\n\n"
        "## [0.3.0] - 2026-12-07\n\n- Match 66,073 of 66,119 units.\n\n"
        "## [0.2.0] - 2026-12-04\n\n- Match 61,000 units.\n"
    )

    def test_each_released_section_is_history_and_unreleased_stays_live(self) -> None:
        ranges, errors = check_facts._history_ranges("CHANGELOG.md", self.TEXT)
        self.assertEqual(errors, [])
        headings = [self.TEXT[start:end].split("\n", 1)[0] for start, end in ranges]
        self.assertEqual(headings, ["## [0.3.0] - 2026-12-07", "## [0.2.0] - 2026-12-04"])

    def test_planted_fact_marker_in_a_released_section_fails(self) -> None:
        text = self.TEXT.replace("66,073 of 66,119", "<!-- fact:conformance_of -->66,997 of 67,022<!-- /fact -->")
        _, errors = check_facts._history_ranges("CHANGELOG.md", text)
        self.assertEqual([(e.fact, e.line, e.status) for e in errors], [("released_changelog_fact", 9, "stale")])


if __name__ == "__main__":
    unittest.main()
