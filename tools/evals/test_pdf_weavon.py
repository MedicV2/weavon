from __future__ import annotations

import unittest
from pathlib import Path

import corpus
import pdf_edit_corpus
import pdf_syntax as ps
import pdf_weavon as pw

CASES = corpus.build_cases(pdf_edit_corpus.GATE)


def case_of(op: str) -> corpus.Case:
    return next(case for case in CASES if case.op == op)


def reference(case: corpus.Case) -> bytes:
    return pdf_edit_corpus.GATE.op(case.op).apply(case.inputs, case.params)


class CommandTest(unittest.TestCase):
    def test_each_operation_of_the_gate_has_a_command(self) -> None:
        self.assertEqual(set(pw.COMMANDS), {op.name for op in pdf_edit_corpus.GATE.ops})

    def test_the_arguments_name_the_inputs_the_params_and_the_output(self) -> None:
        folder = Path("corpus")
        rotate = case_of("rotate").record()
        self.assertEqual(
            pw.arguments(rotate, folder),
            ["pdf", "rotate", f"corpus/{rotate['inputs'][0]['path']}", str(rotate["params"]["angle"]),
             "--pages", ",".join(map(str, rotate["params"]["pages"])), "-o", f"corpus/{rotate['output']}"],
        )
        merge = case_of("merge").record()
        self.assertEqual(pw.arguments(merge, folder)[2:4], [f"corpus/{item['path']}" for item in merge["inputs"]])
        fill = case_of("fill").record()
        self.assertEqual(pw.arguments(fill, folder)[3::2][:-1], ["--set"] * len(fill["params"]["values"]))
        self.assertEqual(pw.arguments(case_of("flatten").record(), folder)[1:4:2], ["fill", "--flatten"])
        redact = case_of("redact").record()
        self.assertEqual(pw.arguments(redact, folder).count("--term"), len(redact["params"]["terms"]))


class XrefTest(unittest.TestCase):
    def test_each_reference_output_passes(self) -> None:
        for op in pw.COMMANDS:
            with self.subTest(op=op):
                self.assertEqual(pw.xref_faults(reference(case_of(op))), [])

    def test_an_entry_that_misses_its_object_fails(self) -> None:
        data = reference(case_of("extract"))
        offset = ps.parse_pdf(data).positions[1]
        moved = data.replace(b"%010d 00000 n" % offset, b"%010d 00000 n" % (offset + 1), 1)
        self.assertIn("does not start that object", " ".join(pw.xref_faults(moved)))

    def test_a_reference_with_no_entry_fails(self) -> None:
        document = ps.parse_pdf(reference(case_of("optimize")))
        objects, missing = dict(document.objects), max(document.objects) + 5
        catalog = document.trailer["Root"].num
        objects[catalog] = {**objects[catalog], "Extra": ps.Ref(missing)}
        dangling = ps.Writer().write(objects, {"Root": document.trailer["Root"]})
        self.assertIn(f"object {missing} is referenced", " ".join(pw.xref_faults(dangling)))

    def test_the_check_follows_prev_to_the_earlier_section(self) -> None:
        data = reference(case_of("stamp"))
        document = ps.parse_pdf(data)
        offset = document.positions[document.trailer["Root"].num]
        moved = data.replace(b"%010d 00000 n" % offset, b"%010d 00000 n" % (offset + 1), 1)
        self.assertNotEqual(moved, data)
        self.assertIn("does not start that object", " ".join(pw.xref_faults(moved)))

    def test_a_file_without_startxref_fails(self) -> None:
        data = reference(case_of("crop"))
        self.assertEqual(pw.xref_faults(data[: data.rfind(b"startxref")]), ["the file does not end with startxref, an offset and %%EOF"])


if __name__ == "__main__":
    unittest.main()
