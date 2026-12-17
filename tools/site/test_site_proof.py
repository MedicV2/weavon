from __future__ import annotations

import json
import re
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import site_proof  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
PAGE = (ROOT / "site/proof.html").read_text(encoding="utf-8")
FIRST = re.search(r'<a class="receipt" href="[^"]*" data-receipt="spec/capabilities\.json" data-pointer="/summary/units/passing">([^<]*)</a>', PAGE)

RECEIPT = {
    "schema": 1,
    "gate": "verapdf",
    "command": "python3 check.py --out spec/proof/verapdf.json",
    "commit": "657139fd",
    "measured_utc": "2026-12-11T10:00:00Z",
    "tool": "veraPDF",
    "passed": 41,
    "total": 42,
}
COMPANION_AND_EVAL_GATES = (
    "compat-gotenberg",
    "compat-tika",
    "compat-docling",
    "compat-unstructured",
    "eval-office-edits",
    "eval-pdf-edits",
    "eval-shield",
    "eval-omnidoc",
    "eval-ocr",
    "eval-agents",
)
SERVED_SCHEMA = json.loads((ROOT / "site/data/proof.schema.json").read_text(encoding="utf-8"))


def with_receipt(*receipts: dict) -> tuple[tempfile.TemporaryDirectory, Path]:
    tmp = tempfile.TemporaryDirectory()
    root = Path(tmp.name)
    (root / site_proof.RECEIPT_DIR).mkdir(parents=True)
    for receipt in receipts:
        (root / site_proof.RECEIPT_DIR / f"{receipt['gate']}.json").write_text(json.dumps(receipt), encoding="utf-8")
    return tmp, root


def link_result_files(root: Path) -> None:
    paths = set(re.findall(r'data-receipt="([^"]+)"', PAGE)) - {f"{site_proof.RECEIPT_DIR}/{g.key}.json" for g in site_proof.GATES}
    for path in paths:
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        (root / path).symlink_to(ROOT / path)


class PublishedPageTest(unittest.TestCase):
    def test_each_number_on_the_page_has_a_receipt(self) -> None:
        self.assertEqual(site_proof.check_receipts(PAGE, ROOT), [])

    def test_the_page_links_each_result_file(self) -> None:
        receipts = set(re.findall(r'data-receipt="([^"]+)"', PAGE))
        for path in ("spec/capabilities.json", "spec/pandoc-testsuite.json", "spec/corpus.json", "spec/server-summary.json"):
            self.assertIn(path, receipts)
        self.assertEqual(len([p for p in receipts if p.startswith("benchmarks/results/")]), 3)

    def test_checks_with_no_receipt_are_pending(self) -> None:
        rows = re.findall(r'<tr><th scope="row">([^<]+)</th><td>(Pending|Pass|Fail)</td>', PAGE)
        self.assertEqual(rows, [(gate.name, "Pending") for gate in site_proof.GATES])

    def test_the_benchmark_command_names_each_result_file(self) -> None:
        command = next(line for line in PAGE.splitlines() if "verify_results.py" in line)
        self.assertNotIn("*", command)
        for path in site_proof.D.bench_result_files(ROOT).values():
            self.assertIn(path, command)

    def test_the_test_suite_row_shows_the_unsupported_tests(self) -> None:
        self.assertIn('data-receipt="spec/pandoc-testsuite.json" data-pointer="/totals/unsupported">1,939</a> unsupported', PAGE)


class PlantedFaultTest(unittest.TestCase):
    def test_a_broken_receipt_path_fails(self) -> None:
        broken = PAGE.replace('data-receipt="spec/corpus.json"', 'data-receipt="spec/corpus-missing.json"', 1)
        problems = site_proof.check_receipts(broken, ROOT)
        self.assertEqual(len(problems), 1)
        self.assertIn("'spec/corpus-missing.json' does not exist", problems[0])

    def test_a_link_to_a_different_file_fails(self) -> None:
        broken = PAGE.replace(f'href="{site_proof.BLOB}spec/corpus.json" data-receipt', f'href="{site_proof.BLOB}spec/baseline.json" data-receipt', 1)
        problems = site_proof.check_receipts(broken, ROOT)
        self.assertEqual(len(problems), 1)
        self.assertIn("does not open 'spec/corpus.json'", problems[0])

    def test_a_changed_number_fails(self) -> None:
        self.assertIsNotNone(FIRST)
        broken = PAGE.replace(FIRST.group(0), FIRST.group(0).replace(f">{FIRST.group(1)}<", ">66,998<"), 1)
        problems = site_proof.check_receipts(broken, ROOT)
        self.assertEqual(len(problems), 1)
        self.assertIn("'66,998' differs from", problems[0])

    def test_a_pointer_to_no_value_fails(self) -> None:
        broken = PAGE.replace('data-pointer="/summary/units/passing"', 'data-pointer="/summary/units/missing"', 1)
        problems = site_proof.check_receipts(broken, ROOT)
        self.assertEqual(len(problems), 1)
        self.assertIn("has no value at /summary/units/missing", problems[0])

    def test_a_number_without_a_receipt_fails(self) -> None:
        broken = PAGE.replace('<section id="method"', "<p>See table 7.</p>\n<section id=\"method\"", 1)
        problems = site_proof.check_receipts(broken, ROOT)
        self.assertEqual(problems, [problems[0]])
        self.assertIn("number without a receipt link: 'See table 7.'", problems[0])

    def test_names_with_digits_are_not_numbers(self) -> None:
        html = "<main><p>W3C, SHA-256, PDF/UA-1, Apache-2.0, x86_64</p></main>"
        self.assertEqual(site_proof.check_receipts(html, ROOT), [])

    def test_an_unlinked_negative_number_fails(self) -> None:
        for text in ("Peak -40 MiB", "Peak \u221240 MiB", "-40 MiB"):
            problems = site_proof.check_receipts(f"<main><p>{text}</p></main>", ROOT)
            self.assertEqual(len(problems), 1, text)
            self.assertIn("number without a receipt link", problems[0])

    def test_a_dropped_or_added_minus_sign_fails(self) -> None:
        self.assertIsNotNone(FIRST)
        broken = PAGE.replace(FIRST.group(0), FIRST.group(0).replace(f">{FIRST.group(1)}<", f">-{FIRST.group(1)}<"), 1)
        problems = site_proof.check_receipts(broken, ROOT)
        self.assertEqual(len(problems), 1)
        self.assertIn("differs from", problems[0])
        self.assertFalse(site_proof.matches(-40, "40"))
        self.assertTrue(site_proof.matches(-40, "-40"))
        self.assertTrue(site_proof.matches(-40, "\u221240"))

    def test_a_part_of_a_string_does_not_match(self) -> None:
        sha = "a3f1c2d4e5b6978812345678abcdef0123456789abcdef0123456789abcdef01"
        self.assertFalse(site_proof.matches("tool 7.21", "21"))
        self.assertFalse(site_proof.matches("tool 7.21", "7.21"))
        self.assertFalse(site_proof.matches(f"/sha256/{sha}", "c2d4"))
        self.assertFalse(site_proof.matches("2026-12-11T10:00:00Z", "12-11"))
        self.assertTrue(site_proof.matches("tool 7.21", "tool 7.21"))
        self.assertTrue(site_proof.matches("2026-12-11T10:00:00Z", "2026-12-11"))

    def test_a_pointer_that_rfc_6901_refuses_fails(self) -> None:
        for pointer in ("summary/units/passing", "/workloads/-1/label", "/workloads/01/label", "/workloads/-/label"):
            broken = PAGE.replace('data-pointer="/workloads/1/label"', f'data-pointer="{pointer}"', 1)
            problems = site_proof.check_receipts(broken, ROOT)
            self.assertEqual(len(problems), 1, pointer)
            self.assertIn(f"has no value at {pointer}", problems[0])


class ReceiptHookTest(unittest.TestCase):
    def test_a_receipt_turns_a_pending_check_into_numbers(self) -> None:
        tmp, root = with_receipt(RECEIPT)
        with tmp:
            html = f"<main>{site_proof.gates_section(site_proof.Receipts(root))}</main>"
            self.assertEqual(site_proof.check_receipts(html, root), [])
        self.assertIn('<th scope="row">veraPDF validation</th><td>Fail</td>', html)
        self.assertIn('data-receipt="spec/proof/verapdf.json" data-pointer="/passed">41</a> of ', html)
        self.assertEqual(html.count("<td>Pending</td>"), len(site_proof.GATES) - 1)

    def test_a_receipt_that_breaks_the_schema_is_refused(self) -> None:
        tmp, root = with_receipt({key: value for key, value in RECEIPT.items() if key != "commit"})
        with tmp, self.assertRaisesRegex(ValueError, r"\$\.commit is missing"):
            site_proof.gates_section(site_proof.Receipts(root))

    def test_a_receipt_for_each_check_leaves_no_pending_text(self) -> None:
        receipts = [{**RECEIPT, "gate": g.key, "passed": 42} for g in site_proof.GATES]
        tmp, root = with_receipt(*receipts)
        with tmp:
            link_result_files(root)
            spec = site_proof.page(root)
            html = f"<main>{spec['body']}</main>"
            self.assertEqual(site_proof.check_receipts(html, root), [])
        checks = html[html.index('<section id="checks"') : html.index('<section id="seams"')]
        self.assertNotIn("Pending", checks)
        self.assertNotIn("no result file yet", checks)
        self.assertEqual(checks.count("<td>Pass</td>"), len(site_proof.GATES))
        self.assertEqual(spec["toc"]["checks"], "Checks")
        self.assertEqual(site_proof.page(ROOT)["toc"]["checks"], "Pending checks")

    def test_a_receipt_with_a_bool_schema_is_refused(self) -> None:
        tmp, root = with_receipt({**RECEIPT, "schema": True})
        with tmp, self.assertRaisesRegex(ValueError, r"\$\.schema must be 1"):
            site_proof.gates_section(site_proof.Receipts(root))

    def test_a_receipt_with_a_partial_timestamp_is_refused(self) -> None:
        for stamp in ("2026-12-11T", "2026-12-11", "2026-13-11T10:00:00Z", "2026-12-11T10:00:00", "2026-12-11T25:00:00Z", "2026-12-11 10:00:00Z"):
            problems = site_proof.schema_problems({**RECEIPT, "measured_utc": stamp}, site_proof.RECEIPT_SCHEMA)
            self.assertEqual(len(problems), 1, stamp)
            self.assertIn("$.measured_utc does not match", problems[0])
        self.assertEqual(site_proof.schema_problems({**RECEIPT, "measured_utc": "2026-12-11T10:00:00.250Z"}, site_proof.RECEIPT_SCHEMA), [])

    def test_a_receipt_with_more_passed_than_total_is_refused(self) -> None:
        tmp, root = with_receipt({**RECEIPT, "passed": 43})
        with tmp, self.assertRaisesRegex(ValueError, "larger than"):
            site_proof.gates_section(site_proof.Receipts(root))

    def test_the_served_schema_is_the_schema_the_page_checks(self) -> None:
        self.assertEqual(SERVED_SCHEMA["required"], ["schema", "gate", "command", "commit", "measured_utc", "passed", "total"])
        self.assertEqual(SERVED_SCHEMA["properties"]["gate"]["enum"], [gate.key for gate in site_proof.GATES])
        self.assertEqual(site_proof.schema_problems(RECEIPT, SERVED_SCHEMA), [])

    def test_each_companion_and_eval_receipt_conforms(self) -> None:
        for gate in COMPANION_AND_EVAL_GATES:
            with self.subTest(gate=gate):
                receipt = {**RECEIPT, "gate": gate, "command": f"python3 run.py --out spec/proof/{gate}.json", "passed": 42}
                self.assertEqual(site_proof.schema_problems(receipt, SERVED_SCHEMA), [])
                tmp, root = with_receipt(receipt)
                with tmp:
                    html = site_proof.gates_section(site_proof.Receipts(root))
                self.assertIn(f'data-receipt="spec/proof/{gate}.json" data-pointer="/passed">42</a> of ', html)
                self.assertEqual(html.count("<td>Pass</td>"), 1)

    def test_a_receipt_of_an_unknown_gate_is_refused(self) -> None:
        for gate in ("compat-pandoc", "compat-", "eval-shields", "EVAL-SHIELD", "eval_shield", ""):
            with self.subTest(gate=gate):
                problems = site_proof.schema_problems({**RECEIPT, "gate": gate}, SERVED_SCHEMA)
                self.assertEqual(len(problems), 1)
                self.assertIn("$.gate must be one of", problems[0])


if __name__ == "__main__":
    unittest.main()
