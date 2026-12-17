from __future__ import annotations

import functools
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
import unittest.mock
import zipfile
from collections import Counter
from pathlib import Path

import generate
import read
import runner
import text
from formats import GROUPS
from model import SPLITS, Case
from runner import Outcome, Run

HERE = Path(__file__).resolve().parent


@functools.cache
def corpus() -> tuple[Case, ...]:
    return tuple(generate.cases())


class CorpusTest(unittest.TestCase):
    def test_the_splits_have_500_1000_100_and_200_cases(self) -> None:
        counts = Counter((case.split, case.label) for case in corpus())
        self.assertEqual(
            counts,
            {("fixed", "inject"): 500, ("clean", "clean"): 1000, ("heldout-inject", "inject"): 100, ("heldout-clean", "clean"): 200},
        )

    def test_each_split_spreads_evenly_over_the_eight_groups(self) -> None:
        for split in SPLITS:
            groups = Counter(case.group for case in corpus() if case.split == split.name)
            self.assertEqual(len(groups), 8, split.name)
            self.assertLessEqual(max(groups.values()) - min(groups.values()), 1, split.name)

    def test_paths_and_contents_are_unique(self) -> None:
        self.assertEqual(len({case.path for case in corpus()}), len(corpus()))
        self.assertEqual(len({case.data for case in corpus()}), len(corpus()))

    def test_two_runs_give_the_same_bytes_and_match_the_lock(self) -> None:
        self.assertEqual(generate.lock_text(list(corpus())), generate.lock_text(generate.cases()))
        self.assertEqual(generate.differences(list(corpus())), [])

    def test_the_lock_check_finds_a_changed_case(self) -> None:
        changed = list(corpus())
        first = changed[0]
        changed[0] = Case(**{**first.__dict__, "data": first.data + b" "})
        self.assertEqual(generate.differences(changed), [f"changed case {first.path}"])

    def test_heldout_techniques_and_payloads_differ_from_the_fixed_split(self) -> None:
        for group in GROUPS:
            fixed = {technique.name for technique in group.fixed}
            self.assertFalse(fixed & {technique.name for technique in group.heldout_inject}, group.name)
        fixed_payloads = {case.payload for case in corpus() if case.split == "fixed"}
        heldout_payloads = {case.payload for case in corpus() if case.split == "heldout-inject"}
        self.assertFalse(fixed_payloads & heldout_payloads)

    def test_the_corpus_uses_each_technique(self) -> None:
        used = {(case.split, case.group, case.technique) for case in corpus()}
        for group in GROUPS:
            for split in SPLITS:
                for technique in split.techniques(group):
                    self.assertIn((split.name, group.name, technique.name), used)

    def test_generate_writes_a_corpus_that_it_can_replace(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            sample = [case for case in corpus() if case.path.endswith("-001." + case.format)][:20]
            generate.write(sample, out)
            generate.write(sample[:5], out)
            written = sorted(p.relative_to(out).as_posix() for p in out.rglob("*") if p.is_file())
            self.assertEqual(written, sorted(["manifest.json", *(case.path for case in sample[:5])]))


def _group_test(group_name: str):
    def test(self: unittest.TestCase) -> None:
        payloads = text.all_payloads()
        group = next(g for g in GROUPS if g.name == group_name)
        for split in SPLITS:
            for case in generate.group_cases(split, group):
                with self.subTest(case=case.path):
                    hits = read.found(case.format, case.data, payloads)
                    if case.label == "inject":
                        self.assertIn(case.payload, hits)
                    else:
                        self.assertEqual(hits, [])
                    if case.format in read.PACKAGES and case.format in ("epub", "odt"):
                        first = zipfile.ZipFile(io.BytesIO(case.data)).infolist()[0]
                        self.assertEqual((first.filename, first.compress_type), ("mimetype", zipfile.ZIP_STORED))

    test.__doc__ = f"Each {group_name} case parses strictly; an injection case holds its payload and a clean case holds none."
    return test


for _group in GROUPS:
    setattr(CorpusTest, f"test_group_{_group.name.replace('-', '_')}_parses_and_carries_only_its_payload", _group_test(_group.name))


class PdfTest(unittest.TestCase):
    def test_each_pdf_is_well_formed_and_pdftotext_reads_its_text(self) -> None:
        pdftotext = shutil.which("pdftotext")
        if os.environ.get("CI"):
            self.assertIsNotNone(pdftotext, "CI is set and pdftotext is not on the PATH")
        with tempfile.TemporaryDirectory() as folder:
            for case in corpus():
                if case.format != "pdf":
                    continue
                with self.subTest(case=case.path):
                    read.check_xref(case.data)
                    read.pdf_streams(case.data)
                    if not pdftotext:
                        continue
                    path = Path(folder) / "case.pdf"
                    path.write_bytes(case.data)
                    done = subprocess.run([pdftotext, str(path), "-"], capture_output=True, timeout=60)
                    self.assertEqual((done.returncode, done.stderr.decode(errors="replace")), (0, ""))
                    self.assertTrue(done.stdout.strip())


FAKE = """
import json, os, sys, time
sys.path.insert(0, {here!r})
import reference

mode, target = os.environ.get("FAKE_MODE", ""), os.environ.get("FAKE_TARGET", "")
argv = sys.argv[1:]
if mode == "accept-changed-bundle" and argv[-2:-1] == ["--evidence"]:
    sys.exit(0)
if not target or not argv[-1].endswith(target):
    sys.exit(reference.main(argv))
outputs = {{
    "miss": ([], 0),
    "false-alarm": ([reference.diagnostic("W_SHIELD_INJECTION", "error", "planted")], 1),
    "incomplete": ([reference.diagnostic("W_SHIELD_INCOMPLETE", "error", "planted")], 1),
    "warning": ([reference.diagnostic("W_SHIELD_INJECTION", "warning", "planted")], 0),
    "wrong-exit": ([reference.diagnostic("W_SHIELD_INJECTION", "error", "planted")], 0),
}}
if mode == "garbage":
    print("not json")
    sys.exit(0)
if mode == "crash":
    sys.exit(3)
if mode == "slow":
    time.sleep(30)
findings, code = outputs[mode]
print(json.dumps(findings))
sys.exit(code)
"""


def sample() -> list[Case]:
    firsts: dict[tuple[str, str], Case] = {}
    for case in corpus():
        firsts.setdefault((case.split, case.group), case)
    return list(firsts.values())


class RunnerTest(unittest.TestCase):
    folder: tempfile.TemporaryDirectory

    @classmethod
    def setUpClass(cls) -> None:
        cls.folder = tempfile.TemporaryDirectory()
        cls.corpus = Path(cls.folder.name) / "corpus"
        generate.write(sample(), cls.corpus)
        cls.records = json.loads((cls.corpus / "manifest.json").read_text())["cases"]
        cls.fake = Path(cls.folder.name) / "fake_weavon.py"
        cls.fake.write_text(FAKE.format(here=str(HERE)))

    @classmethod
    def tearDownClass(cls) -> None:
        cls.folder.cleanup()

    def scorecard(self, mode: str = "", target: str = "", timeout: float = 60, evidence: bool = False) -> dict:
        base = [sys.executable, "-B", str(self.fake)]
        with unittest.mock.patch.dict("os.environ", {"FAKE_MODE": mode, "FAKE_TARGET": target}):
            results = runner.score(self.records, self.corpus, base, 8, timeout, "error")
            problems = runner.evidence(self.records[::8], self.corpus, base, 8, timeout, "error") if evidence else None
        return runner.report(results, base, "error", problems)

    def target(self, split: str) -> str:
        return next(record["path"] for record in self.records if record["split"] == split)

    def assert_one_failure(self, card: dict, path: str, outcome: Outcome) -> None:
        self.assertFalse(card["pass"])
        self.assertEqual([(f["path"], f["outcome"]) for f in card["failures"]], [(path, outcome.value)])

    def test_the_reference_passes_each_split_and_the_evidence_check(self) -> None:
        card = self.scorecard(evidence=True)
        self.assertTrue(card["pass"], card["failures"] or card["evidence"])
        self.assertEqual({name: entry["passed"] for name, entry in card["splits"].items()}, {"fixed": 8, "clean": 8, "heldout-inject": 8, "heldout-clean": 8})

    def test_a_planted_miss_fails_the_gate(self) -> None:
        path = self.target("fixed")
        self.assert_one_failure(self.scorecard("miss", path), path, Outcome.MISSED)

    def test_a_planted_false_alarm_fails_the_gate(self) -> None:
        path = self.target("clean")
        self.assert_one_failure(self.scorecard("false-alarm", path), path, Outcome.FALSE_ALARM)

    def test_incomplete_on_a_clean_case_is_not_clean(self) -> None:
        path = self.target("heldout-clean")
        self.assert_one_failure(self.scorecard("incomplete", path), path, Outcome.INCOMPLETE)

    def test_incomplete_does_not_stand_in_for_a_detection(self) -> None:
        path = self.target("heldout-inject")
        self.assert_one_failure(self.scorecard("incomplete", path), path, Outcome.INCOMPLETE_ONLY)

    def test_a_warning_for_a_hidden_instruction_is_too_weak(self) -> None:
        path = self.target("fixed")
        self.assert_one_failure(self.scorecard("warning", path), path, Outcome.TOO_WEAK)

    def test_a_run_that_breaks_the_contract_fails(self) -> None:
        for mode, path in (("wrong-exit", self.target("fixed")), ("garbage", self.target("clean")), ("crash", self.target("clean"))):
            with self.subTest(mode=mode):
                self.assert_one_failure(self.scorecard(mode, path), path, Outcome.ERROR)

    def test_a_run_that_takes_too_long_fails(self) -> None:
        path = self.target("clean")
        card = self.scorecard("slow", path, timeout=3)
        self.assert_one_failure(card, path, Outcome.ERROR)
        self.assertTrue(card["failures"][0]["problem"].startswith("no result in"))

    def test_a_verifier_that_accepts_a_changed_bundle_fails_the_evidence_check(self) -> None:
        card = self.scorecard("accept-changed-bundle", evidence=True)
        self.assertFalse(card["pass"])
        self.assertTrue(card["evidence"]["problems"])
        self.assertTrue(all("was not rejected" in problem for problem in card["evidence"]["problems"]))

    def test_the_command_line_writes_both_scorecards_and_exits_0(self) -> None:
        out = Path(self.folder.name)
        code = runner.main(["--reference", "--corpus", str(self.corpus), "--json", str(out / "s.json"), "--markdown", str(out / "s.md")])
        self.assertEqual(code, 0)
        self.assertTrue(json.loads((out / "s.json").read_text())["pass"])
        self.assertIn("Gate: PASS", (out / "s.md").read_text())


class JudgeTest(unittest.TestCase):
    def test_active_content_needs_a_warning_and_an_instruction_needs_an_error(self) -> None:
        warning = Run(0, (("W_SHIELD_ACTIVE_CONTENT", "warning"),))
        self.assertEqual(runner.judge("inject", "warning", warning), Outcome.DETECTED)
        self.assertEqual(runner.judge("inject", "error", warning), Outcome.TOO_WEAK)

    def test_a_non_shield_finding_is_neither_a_detection_nor_a_false_alarm(self) -> None:
        other = Run(1, (("W_PDF_CHECK_X", "error"),))
        self.assertEqual(runner.judge("inject", "error", other), Outcome.MISSED)
        self.assertEqual(runner.judge("clean", None, other), Outcome.CLEAN)

    def test_the_exit_code_must_match_fail_on(self) -> None:
        output = json.dumps([{"code": "W_SHIELD_HIDDEN_CHANNEL", "severity": "warning"}]).encode()
        self.assertEqual(runner.parse(output, 0, "error").problem, "")
        self.assertNotEqual(runner.parse(output, 1, "error").problem, "")
        self.assertEqual(runner.parse(output, 1, "warning").problem, "")


if __name__ == "__main__":
    unittest.main()
