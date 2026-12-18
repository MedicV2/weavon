from __future__ import annotations

import re
import tempfile
import unittest
from pathlib import Path

from support import live, recipe, weavon

from booklets_and_labels import sides


class PrintTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.source = Path(tmp.name) / "cards.txt"
        self.pdf = Path(tmp.name) / "sheets.pdf"

    def print_items(self, mode, text):
        self.source.write_text(text, encoding="utf-8")
        return recipe("booklets_and_labels.py", mode, str(self.source), "-o", str(self.pdf))

    def test_nested_sheets_and_blank_positions(self):
        self.assertEqual(sides(list("ABCDEFGH"), "booklet"), [["H", "A"], ["B", "G"], ["F", "C"], ["D", "E"]])
        self.assertEqual(sides(list("ABCDE"), "booklet"), [["", "A"], ["B", ""], ["", "C"], ["D", "E"]])
        self.assertEqual(sides(["A"], "booklet"), [["", "A"], ["", ""]])

    def test_empty_or_oversize_input_preserves_previous_output(self):
        self.pdf.write_bytes(b"previous")
        for text in ("\n ", "Line\n" * 9):
            result = self.print_items("labels", text)
            self.assertEqual(result.returncode, 2)
            self.assertEqual(self.pdf.read_bytes(), b"previous")

    @live
    def test_order_sheet_count_and_orientation_in_each_pdf(self):
        for mode, count, order in [
            ("booklet", 8, [1, 2, 3, 4, 13, 12, 5, 6, 11, 10, 7, 8, 9]),
            ("handouts", 4, list(range(1, 14))),
            ("labels", 2, list(range(1, 14))),
        ]:
            with self.subTest(mode=mode):
                result = self.print_items(mode, "\n\n".join(f"Card {i:02d}\nLibrary desk" for i in range(1, 14)))
                self.assertEqual(result.returncode, 0, result.stderr)
                info = weavon("pdf", "info", str(self.pdf)).stdout.decode()
                self.assertIn(f"Pages: {count}", info.splitlines())
                boxes = re.findall(rb"/MediaBox\s*\[0 0 ([\d.]+) ([\d.]+)\]", self.pdf.read_bytes())
                self.assertTrue(boxes)
                for width, height in boxes:
                    self.assertEqual(float(width) > float(height), mode == "booklet")
                text = weavon(str(self.pdf), "-t", "plain", "--wrap=none").stdout.decode()
                self.assertEqual([int(x) for x in re.findall(r"Card (\d+)", text)], order)
                self.assertEqual(text.count("Library desk"), 13)

    @live
    def test_a_label_stays_literal_text(self):
        result = self.print_items("labels", "A & B\n<em>Press</em>")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(b"A & B <em>Press</em>", weavon(str(self.pdf), "-t", "plain").stdout)
