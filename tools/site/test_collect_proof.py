from __future__ import annotations

import contextlib
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import collect_proof
from site_proof import GATES, Receipts, gate_row, schema_problems

ROOT = collect_proof.ROOT
EVALS = ROOT / "tools/evals"
sys.path[:0] = [str(EVALS), str(EVALS / "shield")]
import agent_eval  # noqa: E402
import corpus  # noqa: E402
import office_edit_corpus  # noqa: E402
import pdf_edit_corpus  # noqa: E402
import runner as shield  # noqa: E402
from model import SPLITS  # noqa: E402
from server import SERVICES  # noqa: E402

SCHEMA = json.loads((ROOT / "site/data/proof.schema.json").read_text(encoding="utf-8"))
COMMIT = "0123456789abcdef0123456789abcdef01234567"
RUN = ["--commit", COMMIT, "--measured-utc", "2026-12-17T10:00:00Z"]
WRITTEN = (
    "compat-docling",
    "compat-gotenberg",
    "compat-tika",
    "compat-unstructured",
    "eval-agents",
    "eval-office-edits",
    "eval-pdf-edits",
    "eval-shield",
)
WEAVON_CHECK = shield.check_command(["/usr/local/bin/weavon"], "error")
REFERENCE_CHECK = shield.check_command([sys.executable, "-B", str(EVALS / "shield/reference.py")], "error")


def compat_report(folder: Path) -> dict:
    path = folder / "selftest.json"
    subprocess.run(
        [sys.executable, "-B", str(ROOT / "tools/compat/server.py"), "--selftest", "--report", str(path)],
        check=True,
        capture_output=True,
    )
    return json.loads(path.read_text(encoding="utf-8"))


def edit_report(gate: corpus.Gate, edited_op: str | None) -> dict:
    reference = corpus.reference_output(gate)

    def output(case: corpus.Case) -> bytes | None:
        return reference(case) if case.op == edited_op else None

    return {**corpus.run_report(gate, corpus.build_cases(gate), output), "input_faults": []}


def agent_score(models: int, calls: int) -> dict:
    manifest = json.loads(agent_eval.MANIFEST.read_text(encoding="utf-8"))
    digest = agent_eval.manifest_digest()
    lines = [json.dumps({"kind": "run", "manifest_sha256": digest})]
    for model in (f"model-{index}" for index in range(models)):
        for task in manifest["tasks"]:
            for tool_set, count, tokens in (("weavon", calls, 100), ("baseline", 5, 1000), ("first-pick", 1, 100)):
                base = {"model": model, "tool_set": tool_set, "task": task["id"]}
                program = "weavon" if tool_set != "baseline" else "shell"
                lines += [json.dumps({**base, "kind": "call", "program": program, "tool": "convert"})] * count
                lines.append(json.dumps({**base, "kind": "usage", "input_tokens": tokens, "output_tokens": 0}))
                lines.append(json.dumps({**base, "kind": "result", "success": True}))
    runs: agent_eval.Runs = {}
    agent_eval.parse_log(lines, "log.jsonl", digest, runs)
    return agent_eval.score(manifest, digest, runs)


def shield_scorecard(command: list[str], splits: tuple[str, ...], missed: int, evidence: list[str] | None = None) -> dict:
    results = []
    for split in (split for split in SPLITS if split.name in splits):
        passing = shield.Outcome.DETECTED if split.label == "inject" else shield.Outcome.CLEAN
        for index in range(split.total):
            outcome = shield.Outcome.MISSED if split.name == "fixed" and index < missed else passing
            results.append(shield.Result(f"{split.name}/{index}", split.name, split.label, "unicode", "txt", "tags", outcome, 0, (), ""))
    return shield.report(results, command, "error", evidence)


def collect(*args: str) -> tuple[int, str]:
    out = io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
        code = collect_proof.main(list(args))
    return code, out.getvalue()


class CollectProofTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.scratch = tempfile.TemporaryDirectory()
        cls.reports = Path(cls.scratch.name)
        compat = compat_report(cls.reports)
        cls.save("mock.json", compat)
        cls.save("compat.json", {**compat, "backend": "weavon (test build)", "commit": COMMIT})
        cls.save("office.json", edit_report(office_edit_corpus.GATE, edited_op=None))
        cls.save("pdf.json", edit_report(pdf_edit_corpus.GATE, edited_op="rotate"))
        cls.save("agents.json", agent_score(models=3, calls=2))
        cls.save("agents-over.json", agent_score(models=3, calls=3))
        cls.save("agents-two.json", agent_score(models=2, calls=2))
        every = tuple(split.name for split in SPLITS)
        cls.save("shield.json", shield_scorecard(WEAVON_CHECK, every, missed=1))
        cls.save("shield-reference.json", shield_scorecard(REFERENCE_CHECK, every, missed=0))
        cls.save("shield-fixed.json", shield_scorecard(WEAVON_CHECK, ("fixed",), missed=0))
        cls.save("shield-evidence.json", shield_scorecard(WEAVON_CHECK, every, missed=0, evidence=["the verify accepted a changed bundle"]))

    @classmethod
    def tearDownClass(cls) -> None:
        cls.scratch.cleanup()

    @classmethod
    def save(cls, name: str, report: dict) -> None:
        (cls.reports / name).write_text(json.dumps(report), encoding="utf-8")

    def setUp(self) -> None:
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.dir = self.root / "spec/proof"

    def report(self, name: str) -> str:
        return str(self.reports / name)

    def all_reports(self) -> list[str]:
        return [self.report(name) for name in ("compat.json", "office.json", "pdf.json", "agents.json", "shield.json")]

    def write(self, *reports: str) -> tuple[int, str]:
        return collect("--write", *reports, *RUN, "--dir", str(self.dir))

    def check(self, *reports: str) -> tuple[int, str]:
        return collect("--check", *reports, *RUN, "--dir", str(self.dir))

    def receipt(self, gate: str) -> dict:
        return json.loads((self.dir / f"{gate}.json").read_text(encoding="utf-8"))

    def plant(self, name: str, **changes: object) -> None:
        (self.dir / f"{name}.json").write_text(json.dumps({**self.receipt(name), **changes}), encoding="utf-8")

    def test_each_receipt_matches_the_schema_and_the_proof_page_reads_it(self):
        code, out = self.write(*self.all_reports())
        self.assertEqual(code, 0, out)
        self.assertEqual(sorted(path.stem for path in self.dir.glob("*.json")), list(WRITTEN))
        for gate in WRITTEN:
            self.assertEqual(schema_problems(self.receipt(gate), SCHEMA), [], gate)
        rows = {row[0]: row[1] for row in (gate_row(Receipts(self.root), g) for g in GATES if g.key in WRITTEN)}
        self.assertEqual(rows, {
            "Gotenberg compatibility": "Pass",
            "Apache Tika compatibility": "Pass",
            "Docling compatibility": "Pass",
            "Unstructured compatibility": "Pass",
            "Office edits": "Fail",
            "PDF edits": "Fail",
            "Agent tasks": "Pass",
            "Prompt injection scan": "Fail",
        })

    def test_receipts_count_what_the_reports_count(self):
        self.write(*self.all_reports())
        compat = json.loads((self.reports / "compat.json").read_text(encoding="utf-8"))
        tika = compat["suites"]["tika"]
        self.assertEqual({key: self.receipt("compat-tika")[key] for key in ("passed", "total", "commit", "command")},
                         {"passed": tika["passed"], "total": tika["total"], "commit": compat["commit"], "command": compat["command"]})
        self.assertEqual((self.receipt("eval-office-edits")["passed"], self.receipt("eval-office-edits")["total"]), (0, 1000))
        pdf_lock = json.loads((EVALS / "pdf_corpus.lock").read_text(encoding="utf-8"))
        self.assertEqual((self.receipt("eval-pdf-edits")["passed"], self.receipt("eval-pdf-edits")["total"]),
                         (pdf_lock["ops"]["rotate"], pdf_lock["cases"]))
        self.assertEqual((self.receipt("eval-agents")["passed"], self.receipt("eval-agents")["total"]), (60, 60))
        self.assertEqual((self.receipt("eval-shield")["passed"], self.receipt("eval-shield")["total"]), (1799, 1800))
        self.assertEqual(self.receipt("eval-pdf-edits")["commit"], COMMIT)
        self.assertEqual(self.receipt("eval-pdf-edits")["measured_utc"], "2026-12-17T10:00:00Z")

    def test_agent_tasks_over_the_call_limit_do_not_pass(self):
        code, out = self.write(self.report("agents-over.json"))
        self.assertEqual(code, 0, out)
        self.assertEqual((self.receipt("eval-agents")["passed"], self.receipt("eval-agents")["total"]), (0, 60))

    def test_a_second_write_gives_the_same_bytes(self):
        self.write(*self.all_reports())
        first = {path.name: path.read_bytes() for path in self.dir.glob("*.json")}
        self.write(*self.all_reports())
        self.assertEqual({path.name: path.read_bytes() for path in self.dir.glob("*.json")}, first)

    def test_check_passes_on_written_receipts(self):
        self.write(*self.all_reports())
        for reports in ((), tuple(self.all_reports())):
            code, out = self.check(*reports)
            self.assertEqual(code, 0, out)
            self.assertIn(f"{len(WRITTEN)} of {len(WRITTEN)} receipts pass", out)

    def test_check_fails_on_a_missing_receipt(self):
        self.write(*self.all_reports())
        (self.dir / "compat-tika.json").unlink()
        code, out = self.check(*self.all_reports())
        self.assertEqual(code, 1, out)
        self.assertIn("fail compat-tika.json: missing", out)

    def test_check_fails_on_a_corrupt_receipt(self):
        self.write(*self.all_reports())
        self.plant("eval-pdf-edits", passed="50")
        del_commit = {key: value for key, value in self.receipt("compat-docling").items() if key != "commit"}
        (self.dir / "compat-docling.json").write_text(json.dumps(del_commit), encoding="utf-8")
        (self.dir / "eval-agents.json").write_text('{"schema": 1, "gate": ', encoding="utf-8")
        self.plant("compat-gotenberg", passed=25)
        self.plant("compat-unstructured", gate="compat-tika")
        code, out = self.check()
        self.assertEqual(code, 1, out)
        self.assertIn("fail eval-pdf-edits.json: $.passed must be of type integer", out)
        self.assertIn("fail compat-docling.json: $.commit is missing", out)
        self.assertIn("fail eval-agents.json: not JSON", out)
        self.assertIn("fail compat-gotenberg.json: $.passed is larger than $.total", out)
        self.assertIn("fail compat-unstructured.json: $.gate is 'compat-tika', the file name names 'compat-unstructured'", out)
        self.assertIn(f"{len(WRITTEN) - 5} of {len(WRITTEN)} receipts pass", out)

    def test_check_fails_on_a_receipt_that_differs_from_its_report(self):
        self.write(*self.all_reports())
        self.plant("eval-pdf-edits", passed=49)
        code, out = self.check(*self.all_reports())
        self.assertEqual(code, 1, out)
        self.assertIn("fail eval-pdf-edits.json: stale: passed differs from the report", out)

    def test_check_fails_on_a_receipt_from_an_older_suite_or_corpus(self):
        self.write(*self.all_reports())
        self.plant("compat-tika", passed=20, total=20)
        self.plant("eval-office-edits", tool="tools/evals/office_edit_corpus.py with corpus " + "0" * 64)
        self.plant("eval-agents", tool="tools/evals/agent_eval.py with tasks " + "0" * 64)
        self.plant("eval-shield", passed=500, total=500)
        code, out = self.check()
        self.assertEqual(code, 1, out)
        tika = len(SERVICES["tika"].contract)
        self.assertIn(f"fail compat-tika.json: stale: the suite has {tika} checks now, the receipt counts 20", out)
        office_lock = json.loads((EVALS / "office_corpus.lock").read_text(encoding="utf-8"))
        digest = office_lock["corpus_sha256"][:12]
        self.assertIn(f"fail eval-office-edits.json: stale: the receipt names no corpus {digest} of office_corpus.lock", out)
        self.assertIn("fail eval-agents.json: stale: the receipt names no task file", out)
        self.assertIn("fail eval-shield.json: stale: corpus.lock has 1800 cases, the receipt counts 500", out)

    def test_write_refuses_a_report_that_proves_nothing(self):
        stale_pdf = json.loads((self.reports / "pdf.json").read_text(encoding="utf-8"))
        self.save("pdf-old.json", {**stale_pdf, "corpus_sha256": "f" * 64})
        self.save("pdf-faults.json", {**stale_pdf, "input_faults": ["inputs/pdf-0001.pdf: the input file changed or is missing"]})
        cases = (
            ("mock.json", "the report comes from the mock backend"),
            ("agents-two.json", "the score is inconclusive"),
            ("pdf-faults.json", "the run changed 1 input file"),
            ("pdf-old.json", "stale: the receipt names no corpus fac318605394 of pdf_corpus.lock"),
            ("shield-reference.json", "the scorecard comes from reference.py"),
            ("shield-fixed.json", "stale: corpus.lock has 1800 cases, the receipt counts 500"),
            ("shield-evidence.json", "the runner failed the gate"),
        )
        for name, reason in cases:
            with self.subTest(name):
                folder = self.root / name
                code, out = collect("--write", self.report("pdf.json"), self.report(name), *RUN, "--dir", str(folder))
                self.assertEqual(code, 1, out)
                self.assertIn(reason, out)
                self.assertFalse(folder.exists(), "a failed write must write no receipt")

    def test_eval_reports_need_the_commit_and_the_time(self):
        code, out = collect("--write", self.report("pdf.json"), "--dir", str(self.dir))
        self.assertEqual(code, 1, out)
        self.assertIn("pass --commit and --measured-utc", out)

    def test_an_unknown_report_is_an_input_error(self):
        self.save("other.json", {"hello": 1})
        code, out = self.write(self.report("other.json"))
        self.assertEqual(code, 2, out)
        code, out = self.write(self.report("absent.json"))
        self.assertEqual(code, 2, out)


if __name__ == "__main__":
    unittest.main()
