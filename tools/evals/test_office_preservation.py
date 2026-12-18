from __future__ import annotations

import re
import unittest

import ooxml as o
from corpus import Picker
from office_edit_corpus import GATE, edit_spec


class PreservationTest(unittest.TestCase):
    def test_operations(self) -> None:
        self.assertEqual(GATE.total(), 1000)
        for name, command in (("docx.track_changes", "replace-text"), ("docx.comment", "comment"), ("xlsx.delete_row", "delete-row")):
            with self.subTest(name=name):
                self.assertIn(name, {op.name for op in GATE.ops if op.count})
                case = GATE.op(name).build(Picker("check"))
                step = edit_spec(name, case.params)[0]
                self.assertEqual(step["op"], command)
                if name == "docx.track_changes":
                    self.assertIs(step["track-changes"], True)

    def test_verifier_rejects_lost_formatting_and_annotations(self) -> None:
        for name, part, pattern, replacement in (
            ("docx.replace_text", None, rb"<w:rPr>.*?</w:rPr>", b""),
            ("docx.replace_text", None, rb"<w:bookmark(?:Start|End) [^>]*/>", b""),
            ("docx.replace_text", None, rb"<w:proofErr [^>]*/>", b""),
            ("pptx.replace_text", None, rb"<a:rPr [^>]*/>", b"<a:rPr/>"),
            ("xlsx.replace_text", "xl/sharedStrings.xml", rb"<rPr>.*?</rPr>", b""),
            ("xlsx.replace_text", "xl/worksheets/sheet1.xml", rb' s="\d+"', b""),
            ("xlsx.insert_row", "xl/workbook.xml", rb' fullCalcOnLoad="1"', b""),
        ):
            with self.subTest(name=name, pattern=pattern):
                op = GATE.op(name)
                for i in range(20):
                    case = op.build(Picker(str(i)))
                    output = op.apply(case.inputs, case.params)
                    parts = o.read_package(output)
                    target = part or case.expect["part"]
                    changed, count = re.subn(pattern, replacement, parts[target])
                    if count:
                        self.assertEqual(op.check(case, case.inputs, output), [])
                        parts[target] = changed
                        faults = op.check(case, case.inputs, o.write_package(parts))
                        self.assertTrue(faults, f"{name} accepted the damaged {target}")
                        break
                else:
                    self.fail(f"No fixture exercises {pattern!r}")
