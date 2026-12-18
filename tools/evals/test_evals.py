from __future__ import annotations

import contextlib
import io
import json
import re
import shutil
import tempfile
import unittest
from collections import Counter
from pathlib import Path

import agent_eval as ae
import corpus
import office_edit_corpus
import office_text as text
import ooxml as o
import pdf_edit_corpus
import pdf_reference as reference
import pdf_syntax as ps

OFFICE = office_edit_corpus.GATE
PDF = pdf_edit_corpus.GATE
OFFICE_CASES = corpus.build_cases(OFFICE)
PDF_CASES = corpus.build_cases(PDF)


def first(cases: list[corpus.Case], op: str, where=lambda case: True) -> corpus.Case:
    return next(case for case in cases if case.op == op and where(case))


def edited_parts(gate: corpus.Gate, case: corpus.Case) -> o.Parts:
    return o.read_package(gate.op(case.op).apply(case.inputs, case.params))


def faults_of(gate: corpus.Gate, case: corpus.Case, output: bytes) -> list[str]:
    return corpus.verify_case(gate, case, output)


def quiet(function, *args):
    stream = io.StringIO()
    with contextlib.redirect_stdout(stream):
        code = function(*args)
    return code, stream.getvalue()


class OfficeGateTest(unittest.TestCase):
    def test_the_gate_has_the_case_counts_of_the_plan(self) -> None:
        families = Counter(case.tags["family"] for case in OFFICE_CASES)
        self.assertEqual(len(OFFICE_CASES), 1000)
        self.assertEqual(families, {"text": 750, "structure": 200, "chart": 50})
        charts = Counter(case.tags["chart"] for case in OFFICE_CASES if case.tags["family"] == "chart")
        self.assertEqual(charts, {kind: 10 for kind in ("bar", "line", "area", "pie", "scatter")})

    def test_the_generator_matches_the_frozen_lock(self) -> None:
        self.assertEqual(corpus.check_lock(OFFICE, OFFICE_CASES), [])

    def test_each_input_passes_the_repository_ooxml_checker(self) -> None:
        failing = [case.id for case in OFFICE_CASES if o.package_faults(case.inputs[0])]
        self.assertEqual(failing, [])

    def test_the_reference_edit_passes_each_case(self) -> None:
        report = corpus.run_report(OFFICE, OFFICE_CASES, corpus.reference_output(OFFICE))
        self.assertEqual((report["passed"], report["failures"]), (1000, []))

    def test_an_unedited_output_fails_each_case(self) -> None:
        report = corpus.run_report(OFFICE, OFFICE_CASES, lambda case: case.inputs[0])
        self.assertEqual(report["passed"], 0)

    def test_a_missing_output_fails(self) -> None:
        self.assertEqual(corpus.verify_case(OFFICE, OFFICE_CASES[0], None), ["no output"])

    def test_a_planted_change_of_an_untouched_part_fails(self) -> None:
        for op in sorted({case.op for case in OFFICE_CASES}):
            case = first(OFFICE_CASES, op)
            parts = edited_parts(OFFICE, case)
            parts["docProps/core.xml"] = parts["docProps/core.xml"].replace(b"<dc:creator>Weavon", b"<dc:creator>Planted")
            with self.subTest(op=op):
                self.assertIn("docProps/core.xml: an untouched part changed", faults_of(OFFICE, case, o.write_package(parts)))

    def test_a_planted_new_part_fails(self) -> None:
        case = first(OFFICE_CASES, "docx.replace_text")
        parts = edited_parts(OFFICE, case)
        parts["word/extra.xml"] = b"<x/>"
        self.assertTrue(any("word/extra.xml: a new part" in fault for fault in faults_of(OFFICE, case, o.write_package(parts))))

    def test_replacing_the_second_copy_of_the_phrase_fails(self) -> None:
        case = first(OFFICE_CASES, "docx.replace_text", lambda c: f"See also {c.params['old']}".encode() in c.inputs[0])
        copy, changed = f"See also {case.params['old']}".encode(), f"See also {case.params['new']}".encode()
        parts = {name: data.replace(copy, changed) for name, data in edited_parts(OFFICE, case).items()}
        faults = faults_of(OFFICE, case, o.write_package(parts))
        self.assertTrue(any("has text 'See also" in fault for fault in faults), faults)

    def test_a_plain_byte_replace_of_the_phrase_fails(self) -> None:
        def byte_replace(case: corpus.Case) -> bytes:
            old, new = case.params["old"].encode(), case.params["new"].encode()
            return o.write_package({name: data.replace(old, new) for name, data in o.read_package(case.inputs[0]).items()})

        cases = [case for case in OFFICE_CASES if case.op.endswith("replace_text")]
        self.assertEqual(corpus.run_report(OFFICE, cases, byte_replace)["passed"], 0)

    def test_a_changed_paragraph_locator_fails(self) -> None:
        case = first(OFFICE_CASES, "docx.replace_text", lambda c: c.params["part"] == "word/document.xml")
        parts = edited_parts(OFFICE, case)
        parts["word/document.xml"] = parts["word/document.xml"].replace(case.params["locator"].encode(), b"7FFFFFFE")
        faults = faults_of(OFFICE, case, o.write_package(parts))
        self.assertTrue(any("locator 7FFFFFFE, expected" in fault for fault in faults), faults)

    def test_an_inserted_row_without_moved_formulas_fails(self) -> None:
        case = first(OFFICE_CASES, "xlsx.insert_row", lambda c: c.tags["place"] == "middle")
        parts = edited_parts(OFFICE, case)
        before = o.read_package(case.inputs[0])["xl/worksheets/sheet1.xml"].decode()
        old_formulas = iter(re.findall(r"<f>(.*?)</f>", before))
        sheet = parts["xl/worksheets/sheet1.xml"].decode()
        parts["xl/worksheets/sheet1.xml"] = re.sub(r"<f>.*?</f>", lambda m: f"<f>{next(old_formulas)}</f>", sheet).encode()
        faults = faults_of(OFFICE, case, o.write_package(parts))
        self.assertTrue(any("formula" in fault for fault in faults), faults)

    def test_a_new_slide_must_not_reuse_a_slide_id(self) -> None:
        case = first(OFFICE_CASES, "pptx.insert_slide")
        parts = edited_parts(OFFICE, case)
        ids = re.findall(rb'<p:sldId id="(\d+)"', parts["ppt/presentation.xml"])
        position = case.expect["position"]
        reused = ids[1] if position == 0 else ids[0]
        parts["ppt/presentation.xml"] = parts["ppt/presentation.xml"].replace(b'id="%s"' % ids[position], b'id="%s"' % reused, 1)
        self.assertNotEqual(faults_of(OFFICE, case, o.write_package(parts)), [])

    def test_a_chart_with_literal_values_is_not_editable(self) -> None:
        case = first(OFFICE_CASES, "pptx.insert_chart.bar")
        parts = edited_parts(OFFICE, case)
        name = next(n for n in parts if n.startswith("ppt/charts/chart"))
        chart = re.sub(
            r"<c:val><c:numRef><c:f>[^<]*</c:f><c:numCache>(.*?)</c:numCache></c:numRef></c:val>",
            r"<c:val><c:numLit>\1</c:numLit></c:val>",
            parts[name].decode(),
        )
        parts[name] = chart.encode()
        faults = faults_of(OFFICE, case, o.write_package(parts))
        self.assertTrue(any("has no formula, so Office cannot edit its data" in fault for fault in faults), faults)

    def test_a_chart_whose_cells_differ_from_its_cache_fails(self) -> None:
        case = first(OFFICE_CASES, "xlsx.insert_chart.line")
        parts = edited_parts(OFFICE, case)
        sheet = parts["xl/worksheets/sheet1.xml"].decode()
        parts["xl/worksheets/sheet1.xml"] = re.sub(r'(<c r="B2"><v>)(\d+)', lambda m: m[1] + str(int(m[2]) + 1), sheet).encode()
        faults = faults_of(OFFICE, case, o.write_package(parts))
        self.assertTrue(any("differ from the cached values" in fault for fault in faults), faults)

    def test_a_chart_that_changes_a_cell_of_its_sheet_fails(self) -> None:
        for kind in ("bar", "line", "area", "pie", "scatter"):
            case = first(OFFICE_CASES, f"xlsx.insert_chart.{kind}")
            parts = edited_parts(OFFICE, case)
            sheet = parts["xl/worksheets/sheet1.xml"].decode()
            sheet = re.sub(r'<c r="A1" t="s"><v>\d+</v></c>', '<c r="A1" t="inlineStr"><is><t>Planted</t></is></c>', sheet)
            sheet = sheet.replace("</sheetData>", '<row r="40"><c r="H40"><v>7</v></c></row></sheetData>')
            parts["xl/worksheets/sheet1.xml"] = sheet.encode()
            faults = faults_of(OFFICE, case, o.write_package(parts))
            with self.subTest(kind=kind):
                self.assertIn("Data!A1: s 'Planted', expected s 'Category'", faults)
                self.assertTrue(any(fault.startswith("Data!H40: a new cell") for fault in faults), faults)

    def test_the_command_line_verifies_a_corpus_folder(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            self.assertEqual(quiet(office_edit_corpus.main, OFFICE, ["generate", str(root / "c")])[0], 0)
            self.assertEqual(quiet(office_edit_corpus.main, OFFICE, ["reference", str(root / "c"), str(root / "out")])[0], 0)
            code, output = quiet(office_edit_corpus.main, OFFICE, ["verify", str(root / "c"), str(root / "out"), "--report", str(root / "r.json")])
            self.assertEqual(code, 0, output)
            self.assertEqual(json.loads((root / "r.json").read_text())["passed"], 1000)
            (root / "out" / "office-0001.docx").unlink()
            (root / "c" / "inputs" / "office-0002.docx").write_bytes(b"changed")
            code, output = quiet(office_edit_corpus.main, OFFICE, ["verify", str(root / "c"), str(root / "out")])
            self.assertEqual(code, 1)
            self.assertIn("office-0001 (docx.replace_text): no output", output)
            self.assertIn("inputs/office-0002.docx: the input file changed or is missing", output)


class PdfGateTest(unittest.TestCase):
    def test_the_gate_has_the_case_counts_of_the_plan(self) -> None:
        self.assertEqual(len(PDF_CASES), 500)
        self.assertEqual(set(Counter(case.op for case in PDF_CASES).values()), {50})
        self.assertEqual(len({case.tags["producer"] for case in PDF_CASES}), 10)

    def test_the_generator_matches_the_frozen_lock(self) -> None:
        self.assertEqual(corpus.check_lock(PDF, PDF_CASES), [])

    def test_the_reference_edit_passes_each_case(self) -> None:
        report = corpus.run_report(PDF, PDF_CASES, corpus.reference_output(PDF))
        self.assertEqual((report["passed"], report["failures"]), (500, []))

    def test_an_unedited_output_fails_each_case(self) -> None:
        report = corpus.run_report(PDF, PDF_CASES, lambda case: case.inputs[0])
        self.assertEqual(report["passed"], 0)

    def test_a_planted_edit_outside_the_address_fails(self) -> None:
        case = first(PDF_CASES, "rotate")
        document = ps.parse_pdf(case.inputs[0])
        root = document.trailer["Root"].num
        output = ps.append_update(reference.rotate(case.inputs, case.params), {root: {**document.objects[root], "PageMode": ps.Name("UseNone")}})
        self.assertIn(f"objects [{root}] changed outside the address", " ".join(faults_of(PDF, case, output)))

    def test_a_rewrite_in_place_of_an_incremental_update_fails(self) -> None:
        case = first(PDF_CASES, "crop")
        document = ps.parse_pdf(reference.crop(case.inputs, case.params))
        output = ps.Writer().write(document.objects, reference.roots(document))
        self.assertTrue(any("is not a byte prefix of the output" in fault for fault in faults_of(PDF, case, output)))

    def test_a_dropped_structure_tree_fails(self) -> None:
        case = first(PDF_CASES, "extract", lambda c: c.expect["struct_elements"] is not None)
        document = ps.parse_pdf(reference.extract(case.inputs, case.params))
        root = document.trailer["Root"].num
        document.objects[root] = {k: v for k, v in document.objects[root].items() if k != "StructTreeRoot"}
        output = ps.Writer().write(document.objects, reference.roots(document))
        self.assertIn("the structure tree (/StructTreeRoot) is missing", faults_of(PDF, case, output))

    def test_reorder_cannot_leave_the_tags_in_source_order(self) -> None:
        case = first(PDF_CASES, "reorder", lambda c: c.expect["struct_elements"] is not None)
        output = reference.reorder(case.inputs, case.params)
        self.assertIn("reading order", " ".join(faults_of(PDF, case, output)))

    def test_rotation_cannot_change_other_page_properties(self) -> None:
        case = first(PDF_CASES, "rotate")
        self.assertEqual(case.id, "pdf-0001")
        rotated = reference.rotate(case.inputs, case.params)
        document = ps.parse_pdf(rotated)
        page = ps.page_refs(document)[case.params["pages"][0] - 1]
        box = [0, 0, 500, 700]
        for key in ("MediaBox", "CropBox", "BleedBox", "TrimBox", "ArtBox", "UserUnit"):
            with self.subTest(key=key):
                changed = {**document.get(page), key: 2 if key == "UserUnit" else box}
                output = ps.append_update(rotated, {page.num: changed})
                self.assertIn(f"/{key}", " ".join(faults_of(PDF, case, output)))

    def test_tagged_pages_cannot_drop_all_marked_content(self) -> None:
        case = first(PDF_CASES, "redact", lambda c: c.expect["struct_elements"] is not None)
        document = ps.parse_pdf(reference.redact(case.inputs, case.params))
        page = document.get(ps.page_refs(document)[0])
        stream = document.get(page["Contents"])
        stream.data = stream.data.replace(b"/MCID", b"/Other")
        tree = document.get(document.root()["StructTreeRoot"])
        slots = tree["ParentTree"]["Nums"][1]
        document.get(slots.pop())["K"] = []
        output = ps.Writer().write(document.objects, reference.roots(document))
        self.assertIn("MCID", " ".join(faults_of(PDF, case, output)))

    def test_a_missing_parent_tree_fails(self) -> None:
        case = first(PDF_CASES, "extract", lambda c: c.expect["struct_elements"] is not None)
        output = reference.extract(case.inputs, case.params)
        damaged = output.replace(b"/ParentTree ", b"/OtherEntry ")
        self.assertNotEqual(output, damaged)
        self.assertIn("/ParentTree", " ".join(faults_of(PDF, case, damaged)))

    def test_parent_tree_kids_must_map_each_mcid_to_its_element(self) -> None:
        case = first(PDF_CASES, "extract", lambda c: (c.expect["struct_elements"] or 0) >= 2)
        document = ps.parse_pdf(reference.extract(case.inputs, case.params))
        tree = document.get(document.root()["StructTreeRoot"])
        nums = tree["ParentTree"]["Nums"]
        child = ps.Ref(max(document.objects) + 1)
        document.objects[child.num] = {"Nums": nums, "Limits": [nums[0], nums[-2]]}
        tree["ParentTree"] = {"Kids": [child]}

        def faults() -> list[str]:
            return faults_of(PDF, case, ps.Writer().write(document.objects, reference.roots(document)))

        self.assertEqual(faults(), [])
        nums[1], nums[3] = nums[3], nums[1]
        self.assertIn("/ParentTree", " ".join(faults()))
        nums[1], nums[3] = nums[3], nums[1]
        first_page = document.get(ps.page_refs(document)[0])
        key = first_page.pop("StructParents")
        self.assertIn("/StructParents", " ".join(faults()))
        first_page["StructParents"] = key
        document.get(nums[1][0])["K"] = 1
        self.assertIn("MCID", " ".join(faults()))

    def test_an_optimized_file_must_be_smaller(self) -> None:
        case = first(PDF_CASES, "optimize")
        self.assertTrue(any("not fewer than" in fault for fault in faults_of(PDF, case, case.inputs[0])))


class RedactionTest(unittest.TestCase):
    def setUp(self) -> None:
        self.case = first(PDF_CASES, "redact", lambda c: c.tags["producer"] == "p03")
        self.terms = self.case.params["terms"]
        self.clean = reference.redact(self.case.inputs, self.case.params)

    def rewrite(self, change) -> bytes:
        document = ps.parse_pdf(self.clean)
        change(document)
        return ps.Writer().write(document.objects, reference.roots(document))

    def test_a_clean_redaction_has_no_recoverable_term(self) -> None:
        self.assertEqual(pdf_edit_corpus.verify_redaction(self.clean, self.terms), [])
        self.assertEqual(faults_of(PDF, self.case, self.clean), [])

    def test_redaction_cannot_keep_only_the_anchor_words(self) -> None:
        def drop_lines(document: ps.Document) -> None:
            for ref, want in zip(ps.page_refs(document), self.case.expect["pages"]):
                stream = document.get(ref)["Contents"]
                text = " ".join(want["text"]).encode()
                document.objects[stream.num] = ps.Stream({}, b"BT /F1 11 Tf (" + text + b") Tj ET")

        output = self.rewrite(drop_lines)
        self.assertEqual(pdf_edit_corpus.verify_redaction(output, self.terms), [])
        faults = faults_of(PDF, self.case, output)
        for index in range(len(self.case.expect["pages"])):
            self.assertIn(f"page {index + 1}: the remaining text", " ".join(faults))

    def test_the_input_holds_each_term(self) -> None:
        faults = pdf_edit_corpus.verify_redaction(self.case.inputs[0], self.terms)
        self.assertEqual({term for term in self.terms if any(repr(term) in fault for fault in faults)}, set(self.terms))

    def test_redaction_must_preserve_line_breaks(self) -> None:
        def combine(document: ps.Document) -> None:
            page = document.get(ps.page_refs(document)[0])
            text = " ".join(ps.page_text(document, page).split()).encode()
            document.objects[page["Contents"].num] = ps.Stream({}, b"BT /F1 11 Tf (" + text + b") Tj ET")

        self.assertIn("the remaining text", " ".join(faults_of(PDF, self.case, self.rewrite(combine))))

    def test_a_planted_term_in_the_document_information_fails(self) -> None:
        def leak(document: ps.Document) -> None:
            info = document.trailer["Info"].num
            document.objects[info] = {**document.objects[info], "Subject": f"About {self.terms[0]}".encode()}

        faults = faults_of(PDF, self.case, self.rewrite(leak))
        self.assertTrue(any(repr(self.terms[0]) in fault for fault in faults), faults)

    def test_a_planted_term_split_across_kerned_pieces_fails(self) -> None:
        term = self.terms[0].encode()

        def leak(document: ps.Document) -> None:
            page = document.get(ps.page_refs(document)[0])
            stream = document.objects[page["Contents"].num]
            extra = b"\nBT /F1 11 Tf 72 90 Td [(" + term[:3] + b") -12 (" + term[3:] + b")] TJ ET"
            document.objects[page["Contents"].num] = ps.Stream(stream.dict, stream.data + extra)

        output = self.rewrite(leak)
        self.assertNotIn(term.lower(), output.lower())
        self.assertIn(f"{self.terms[0]!r} is in the text of page 1", pdf_edit_corpus.verify_redaction(output, self.terms))

    def test_an_incremental_redaction_keeps_the_term_in_the_old_revision(self) -> None:
        def incremental(case: corpus.Case) -> bytes:
            original = ps.parse_pdf(case.inputs[0])
            redacted = ps.parse_pdf(reference.redact(case.inputs, case.params))
            changed = {n: v for n, v in redacted.objects.items() if ps.serialize(v) != ps.serialize(original.objects.get(n))}
            return ps.append_update(case.inputs[0], changed)

        outputs = [(case, incremental(case)) for case in PDF_CASES if case.op == "redact"]
        kerned = [(case, output) for case, output in outputs if not any(term.encode() in output for term in case.params["terms"])]
        self.assertNotEqual(kerned, [])
        for case, output in outputs:
            latest = ps.parse_pdf(output)
            shown = "".join(ps.page_text(latest, latest.get(ref)) for ref in ps.page_refs(latest))
            with self.subTest(case=case.id):
                self.assertFalse(any(term in shown for term in case.params["terms"]))
                self.assertNotEqual(pdf_edit_corpus.verify_redaction(output, case.params["terms"]), [])

    def test_a_font_with_no_unicode_map_makes_the_check_inconclusive(self) -> None:
        def type0(document: ps.Document) -> None:
            page = document.get(ps.page_refs(document)[0])
            font = page["Resources"]["Font"]["F1"].num
            document.objects[font] = {"Type": ps.Name("Font"), "Subtype": ps.Name("Type0"), "BaseFont": ps.Name("Hidden"), "Encoding": ps.Name("Identity-H")}

        faults = pdf_edit_corpus.verify_redaction(self.rewrite(type0), self.terms)
        self.assertTrue(any(fault.startswith("inconclusive: page 1") for fault in faults), faults)

    def test_a_stream_that_does_not_decode_makes_the_check_inconclusive(self) -> None:
        def lzw(document: ps.Document) -> None:
            page = document.get(ps.page_refs(document)[0])
            stream = document.objects[page["Contents"].num]
            document.objects[page["Contents"].num] = ps.Stream({**stream.dict, "Filter": ps.Name("LZWDecode")}, stream.data)

        faults = pdf_edit_corpus.verify_redaction(self.rewrite(lzw), self.terms)
        self.assertTrue(any("inconclusive" in fault and "LZWDecode" in fault for fault in faults), faults)

    def test_the_command_reports_a_leak(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            clean, leaked = Path(folder) / "clean.pdf", Path(folder) / "leaked.pdf"
            clean.write_bytes(self.clean)
            leaked.write_bytes(self.case.inputs[0])
            self.assertEqual(quiet(pdf_edit_corpus.redaction_command, [str(clean), *self.terms])[0], 0)
            self.assertEqual(quiet(pdf_edit_corpus.redaction_command, [str(leaked), *self.terms])[0], 1)


def run_log(models=("model-a", "model-b", "model-c"), calls=2, tokens=1000, baseline_tokens=4000, change=None) -> list[str]:
    manifest = json.loads(ae.MANIFEST.read_text())
    lines = [json.dumps({"kind": "run", "manifest_sha256": ae.manifest_digest()})]
    for model in models:
        for task in manifest["tasks"]:
            events = []
            for tool_set, count, used in (("weavon", calls, tokens), ("baseline", 5, baseline_tokens)):
                program = "weavon" if tool_set == "weavon" else "pdftotext"
                events += [{"kind": "call", "tool_set": tool_set, "program": program, "tool": "read"}] * count
                events.append({"kind": "usage", "tool_set": tool_set, "input_tokens": used, "output_tokens": 0})
                events.append({"kind": "result", "tool_set": tool_set, "success": True})
            events.append({"kind": "call", "tool_set": "first-pick", "program": "weavon", "tool": "inspect"})
            for event in events:
                event = {**event, "model": model, "task": task["id"]}
                if change:
                    event = change(event)
                if event:
                    lines.append(json.dumps(event))
    return lines


def score_of(lines: list[str]) -> dict:
    runs: ae.Runs = {}
    ae.parse_log(lines, "log", ae.manifest_digest(), runs)
    return ae.score(json.loads(ae.MANIFEST.read_text()), ae.manifest_digest(), runs)


class AgentBenchmarkTest(unittest.TestCase):
    def test_the_task_file_matches_its_lock(self) -> None:
        self.assertEqual(ae.check_manifest(), [])

    def test_the_task_file_has_10_weavon_and_10_general_tasks(self) -> None:
        tasks = json.loads(ae.MANIFEST.read_text())["tasks"]
        self.assertEqual(Counter(task["origin"] for task in tasks), {"weavon": 10, "general": 10})
        self.assertEqual(len({task["id"] for task in tasks}), 20)

    def test_a_planted_change_of_the_task_file_fails_the_checksum(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            manifest, lock = Path(folder) / ae.MANIFEST.name, Path(folder) / ae.LOCK.name
            shutil.copy(ae.LOCK, lock)
            manifest.write_bytes(ae.MANIFEST.read_bytes().replace(b'"median_calls_max": 2', b'"median_calls_max": 3'))
            faults = ae.check_manifest(manifest, lock)
            self.assertEqual(len(faults), 1)
            self.assertIn("but tasks_v032.lock freezes", faults[0])

    def test_three_models_that_meet_the_gates_pass(self) -> None:
        report = score_of(run_log())
        self.assertEqual((report["m11b"], report["m27"]), ("pass", "pass"))
        self.assertEqual([row["token_reduction"] for row in report["models"]], [0.75] * 3)

    def test_a_median_of_3_calls_fails(self) -> None:
        report = score_of(run_log(calls=3))
        self.assertEqual(report["m11b"], "fail")
        self.assertIn("median 3 calls, the gate is at most 2", report["models"][0]["reasons"])

    def test_50_percent_fewer_tokens_fails(self) -> None:
        self.assertEqual(score_of(run_log(tokens=2000))["m11b"], "fail")

    def test_a_failed_task_fails_the_gate(self) -> None:
        def fail_w03(event: dict) -> dict:
            return {**event, "success": False} if event["kind"] == "result" and event["task"] == "W03" and event["tool_set"] == "weavon" else event

        report = score_of(run_log(change=fail_w03))
        self.assertEqual(report["m11b"], "fail")
        self.assertEqual(report["models"][0]["done"], 19)

    def test_two_models_are_inconclusive(self) -> None:
        self.assertEqual(score_of(run_log(models=("model-a", "model-b")))["m11b"], "inconclusive")

    def test_a_run_with_no_token_count_is_inconclusive(self) -> None:
        report = score_of(run_log(change=lambda e: None if e["kind"] == "usage" and e["task"] == "G04" else e))
        self.assertEqual(report["m11b"], "inconclusive")
        self.assertIn("weavon/G04", report["models"][0]["missing"])

    def test_the_recorder_finds_a_planted_first_call(self) -> None:
        def pandoc_first(event: dict) -> dict:
            if event["tool_set"] == "first-pick" and event["task"] in ("G01", "G02", "G10"):
                return {**event, "program": "pandoc"}
            return event

        report = score_of(run_log(change=pandoc_first))
        self.assertEqual([row["first_pick"] for row in report["models"]], [17] * 3)
        self.assertEqual(report["m27"], "fail")

    def test_a_log_of_another_task_file_is_refused(self) -> None:
        lines = run_log()
        lines[0] = json.dumps({"kind": "run", "manifest_sha256": "0" * 64})
        with self.assertRaisesRegex(ae.LogError, "manifest_sha256"):
            score_of(lines)

    def test_a_malformed_record_is_refused(self) -> None:
        lines = run_log()
        lines.append(json.dumps({"kind": "usage", "model": "m", "tool_set": "weavon", "task": "W01", "input_tokens": "9", "output_tokens": 1}))
        with self.assertRaisesRegex(ae.LogError, "input_tokens as int"):
            score_of(lines)

    def test_the_table_has_one_row_for_each_model(self) -> None:
        table = ae.markdown_table(score_of(run_log()))
        rows = [[cell.strip() for cell in line.strip("|").split("|")] for line in table.splitlines() if line.startswith("| model-")]
        self.assertEqual([row[0] for row in rows], ["model-a", "model-b", "model-c"])
        _, done, median, baseline_median, tokens, baseline_tokens, fewer, first_pick, verdict = rows[0]
        tasks = len(json.loads(ae.MANIFEST.read_text())["tasks"])
        every = f"{tasks} of {tasks}"
        self.assertEqual((done, first_pick, median, baseline_median, verdict), (every, every, "2", "5", "pass"))
        self.assertEqual((tokens, baseline_tokens, fewer.removesuffix("%")), ("20,000", "80,000", "75.0"))


class ContractWorkflowTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.folder = tempfile.TemporaryDirectory()
        cls.root = Path(cls.folder.name)
        ae.write_contracts(cls.root / "corpus")
        cls.spec = json.loads((cls.root / "corpus" / "workflow.json").read_text())

    @classmethod
    def tearDownClass(cls) -> None:
        cls.folder.cleanup()

    def run_job(self, calls: int, edit=None, extra=None) -> list[str]:
        after = Path(tempfile.mkdtemp(dir=self.root))
        shutil.copytree(self.root / "corpus" / "contracts", after / "contracts")
        source = (self.root / "corpus" / self.spec["target"]).read_bytes()
        params = {"part": "word/document.xml", "locator": self.spec["locator"], "old": self.spec["old"], "new": self.spec["new"]}
        output = (edit or text.apply_docx_replace)((source,), params)
        (after / self.spec["target"].replace(".docx", "-edited.docx")).write_bytes(output)
        if extra:
            extra(after)
        log = after / "run.jsonl"
        call = {"kind": "call", "model": "m", "tool_set": "weavon", "task": ae.WORKFLOW, "program": "weavon", "tool": "find"}
        log.write_text("\n".join([json.dumps({"kind": "run", "manifest_sha256": ae.manifest_digest()})] + [json.dumps(call)] * calls) + "\n")
        return ae.workflow_faults(self.root / "corpus", after, log, ae.manifest_digest(), 6)

    def test_the_folder_holds_300_contracts_and_one_target(self) -> None:
        names = list(self.spec["files"])
        self.assertEqual(len(names), 300)
        self.assertEqual(Counter(Path(name).suffix for name in names), {".docx": 200, ".pdf": 100})
        holders = [name for name in names if name.endswith(".docx") and b"Northwind Traders" in (self.root / "corpus" / name).read_bytes()]
        self.assertEqual(holders, [self.spec["target"]])

    def test_a_run_of_6_calls_that_edits_clause_4_2_passes(self) -> None:
        self.assertEqual(self.run_job(6), [])

    def test_a_planted_run_of_7_calls_fails(self) -> None:
        self.assertEqual(self.run_job(7), ["7 tool calls, the limit is 6"])

    def test_an_edit_of_both_30_day_terms_fails(self) -> None:
        def both(inputs: tuple[bytes, ...], params: dict) -> bytes:
            parts = o.read_package(inputs[0])
            parts["word/document.xml"] = parts["word/document.xml"].replace(b"30 days", b"45 days")
            return o.write_package(parts)

        faults = self.run_job(3, edit=both)
        self.assertTrue(any("3.1 Delivery" in fault for fault in faults), faults)

    def test_a_change_to_another_contract_fails(self) -> None:
        def touch(after: Path) -> None:
            (after / "contracts" / "contract-001.docx").write_bytes(b"changed")

        self.assertIn("contracts/contract-001.docx: a file other than the target changed", self.run_job(3, extra=touch))


if __name__ == "__main__":
    unittest.main()
