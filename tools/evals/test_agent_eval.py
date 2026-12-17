from __future__ import annotations

import contextlib
import io
import json
import re
import shutil
import tempfile
import unittest
import zipfile
from collections.abc import Callable
from pathlib import Path

import agent_eval as ae
import agent_fixtures as fx
import agent_runner as runner
import agent_verify as av
import office_structure as structure
import office_text as text
import ooxml as o
import pdf_reference as reference
import pdf_syntax as ps
from pdf_edit_corpus import PRODUCERS, Draft, Field, write_draft

FIXTURES = fx.build_all()
TASKS = [job for job in FIXTURES if job != fx.WORKFLOW]
Solution = Callable[[fx.Fixture, Path], str]


def save(work: Path, name: str, data: bytes | str) -> str:
    (work / name).write_bytes(data.encode() if isinstance(data, str) else data)
    return f"Wrote {name}.\n"


def replace_everywhere(fixture: fx.Fixture) -> bytes:
    key, data = fixture.key, fixture.files[fixture.key["input"]]
    for paragraph in o.docx_paragraphs(o.read_package(data)["word/document.xml"]):
        for _ in range(paragraph.text.count(key["old"])):
            params = {"part": "word/document.xml", "locator": paragraph.locator, "old": key["old"], "new": key["new"]}
            data = text.apply_docx_replace((data,), params)
    return data


def set_cell(data: bytes, sheet: str, cell: str, kind: str, value: str) -> bytes:
    return text.apply_xlsx_set_cell((data,), {"sheet": sheet, "cell": cell, "type": kind, "value": value})


def insert_slide(fixture: fx.Fixture, after: int, bullets: list[str]) -> bytes:
    params = {"title": fixture.key["title"], "body": bullets, "after": after}
    return structure.apply_pptx_insert_slide((fixture.files[fixture.key["input"]],), params)


def filled_form(fixture: fx.Fixture) -> bytes:
    fields = tuple(Field(name, value) for name, value in fixture.key["values"].items())
    return write_draft(Draft(PRODUCERS[1], fx.APPLICATION_PAGES, fields))


def merged(fixture: fx.Fixture, order: list[str], page: int) -> bytes:
    parts = reference.merge(tuple(fixture.files[name] for name in order), {})
    return reference.rotate((parts,), {"pages": [page], "angle": 90})


def csv_answer(rows: list[list[str]]) -> str:
    return "```csv\n" + "".join(",".join(row) + "\n" for row in rows) + "```\n"


def markdown_table(rows: list[list[str]]) -> str:
    lines = [rows[0], ["---"] * len(rows[0]), *rows[1:]]
    return "".join("| " + " | ".join(row) + " |\n" for row in lines)


def math_page(display: str = ' display="block"', tail: str = "") -> str:
    inline = "<math><mi>u</mi></math>"
    block = f"<math{display}><mi>u</mi></math>"
    return f"<!DOCTYPE html>\n<html><head><title>Heat</title></head><body><p>{inline} {inline} {inline}</p>{block}{block}{tail}</body></html>\n"


def outline(slides: list) -> str:
    return "".join(f"## {title}\n\n" + "".join(f"- {line}\n" for line in lines) + "\n" for title, lines in slides)


def readme(levels: list[int] | None = None, code: bool = True) -> str:
    level = dict(zip(["Tidewater", "Install", "Usage", "Features", "Ports"], levels or [1, 2, 2, 3, 3]))
    fence = "```\n"
    return (
        f"{'#' * level['Tidewater']} Tidewater\n\nTide times for small ports.\n\n"
        f"{'#' * level['Install']} Install\n\n" + (f"{fence}pip install tidewater\n{fence}\n" if code else "")
        + f"{'#' * level['Usage']} Usage\n\n{fence}from tidewater import next_high_water\nprint(next_high_water(\"Hamburg\"))\n{fence}\n"
        f"{'#' * level['Features']} Features\n\n- Reads tables in CSV and JSON.\n- Prints each time in local time.\n- Works with no network.\n\n"
        f"{'#' * level['Ports']} Ports\n\n" + markdown_table([["Port", "Country"], ["Hamburg", "Germany"], ["Rotterdam", "Netherlands"], ["Gdansk", "Poland"]])
    )


def page_lines(key: dict, pages: range) -> str:
    return "\n".join(line for number in pages for line in key["pages"][number - 1]) + "\n"


def notes_outputs(fixture: fx.Fixture, work: Path, pdf_headings: list[str]) -> str:
    headings = fixture.key["headings"]
    paragraphs = [(pid, "Heading1", o.w_run(heading)) for pid, heading in zip(fx.para_ids(0x5A000000, len(headings)), headings)]
    save(work, "notes.docx", fx.docx("Project notes", paragraphs))
    return save(work, "notes.pdf", fx.positioned_pdf([[(72, 720 - 24 * index, heading) for index, heading in enumerate(pdf_headings)]], "Project notes"))


SOLUTIONS: dict[str, Solution] = {
    "W01": lambda f, w: f'"{f.key["text"]}"\n\nAddress: paraId {f.key["para_id"]}\n',
    "W02": lambda f, w: csv_answer(f.key["rows"]),
    "W03": lambda f, w: save(w, f.key["output"], replace_everywhere(f)),
    "W04": lambda f, w: save(w, f.key["output"], set_cell(f.files[f.key["input"]], f.key["sheet"], f.key["cell"], "number", f.key["value"])),
    "W05": lambda f, w: save(w, f.key["output"], insert_slide(f, f.key["after"], f.key["bullets"])),
    "W06": lambda f, w: save(w, f.key["output"], reference.flatten((filled_form(f),), {})),
    "W07": lambda f, w: save(w, "case-file-redacted.pdf", reference.redact((f.files[f.key["input"]],), {"terms": f.key["terms"]})),
    "W08": lambda f, w: "".join(f"- {item['text']} (paraId {item['para_id']})\n" for item in f.key["hidden"]),
    "W09": lambda f, w: json.dumps(f.key["fields"], indent=2) + "\n",
    "W10": lambda f, w: notes_outputs(f, w, f.key["headings"]),
    "G01": lambda f, w: save(w, f.key["output"], math_page()),
    "G02": lambda f, w: "".join(f"{number}. {title}\n" for number, title in enumerate(f.key["titles"], 1)),
    "G03": lambda f, w: f"The body text has {f.key['words']:,} words.\n",
    "G04": lambda f, w: "".join(f"- {label}: {url}\n" for url, label in f.key["links"]),
    "G05": lambda f, w: markdown_table([f.key["header"], *f.key["rows"], f.key["totals"]]),
    "G06": lambda f, w: save(w, "slides.md", outline(f.key["slides"])),
    "G07": lambda f, w: page_lines(f.key, range(f.key["first"], f.key["last"] + 1)),
    "G08": lambda f, w: save(w, "merged.pdf", merged(f, f.key["inputs"], 2)),
    "G09": lambda f, w: "".join(f"- {name}: {area}\n" for name, area in f.key["sheets"]),
    "G10": lambda f, w: save(w, f.key["output"], readme()),
}


def copy_inputs(fixture: fx.Fixture, work: Path) -> None:
    for name, data in fixture.files.items():
        (work / name).parent.mkdir(parents=True, exist_ok=True)
        (work / name).write_bytes(data)


def solve_workflow(fixture: fx.Fixture, work: Path) -> None:
    copy_inputs(fixture, work)
    key = fixture.key
    params = {"part": "word/document.xml", "locator": key["locator"], "old": key["old"], "new": key["new"]}
    save(work, key["target"].replace(".docx", "-edited.docx"), text.apply_docx_replace((fixture.files[key["target"]],), params))


def log_lines(calls: dict[str, int] | None = None, tokens: dict[str, int] | None = None, skip: tuple[str, ...] = (), tool_sets: tuple[str, ...] = ("weavon",)) -> list[str]:
    lines = [{"kind": "run", "manifest_sha256": ae.manifest_digest()}]
    for tool_set in tool_sets:
        for job in FIXTURES:
            if job in skip:
                continue
            base = {"model": "m", "tool_set": tool_set, "task": job}
            lines += [{"kind": "call", **base, "program": "weavon", "tool": "read", "exit_code": 0}] * (calls or {}).get(job, 1)
            lines.append({"kind": "usage", **base, "input_tokens": (tokens or {}).get(job, 100), "output_tokens": 0})
            lines.append({"kind": "result", **base, "success": True})
    return [json.dumps(line) for line in lines]


class FixtureTest(unittest.TestCase):
    def test_two_builds_write_the_same_bytes(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            trees = []
            for name in ("a", "b"):
                fx.write_fixtures(Path(folder) / name, fx.build_all())
                root = Path(folder) / name
                trees.append({path.relative_to(root).as_posix(): path.read_bytes() for path in sorted(root.rglob("*")) if path.is_file()})
        self.assertEqual(trees[0], trees[1])
        self.assertEqual(len(trees[0]), 323 + 2)

    def test_the_task_file_freezes_the_fixture_digest(self) -> None:
        manifest = json.loads(ae.MANIFEST.read_text())
        self.assertEqual(fx.manifest_digest(fx.manifest(FIXTURES)), manifest["fixtures_sha256"])
        self.assertEqual([task["id"] for task in manifest["tasks"]], TASKS)

    def test_each_job_has_a_check_and_a_plan_for_each_tool_set(self) -> None:
        self.assertEqual(sorted(av.CHECKS), sorted(TASKS))
        for tool_set, (_, plans) in runner.PLANS.items():
            self.assertEqual(sorted(plans), sorted(FIXTURES), tool_set)

    def test_each_input_file_opens(self) -> None:
        for job, fixture in FIXTURES.items():
            for name, data in fixture.files.items():
                with self.subTest(job=job, name=name):
                    suffix = Path(name).suffix
                    if suffix in (".docx", ".xlsx", ".pptx"):
                        self.assertEqual(o.package_faults(data), [])
                    elif suffix == ".pdf":
                        self.assertTrue(ps.page_refs(ps.parse_pdf(data)))
                    elif suffix in (".epub", ".odt"):
                        with zipfile.ZipFile(io.BytesIO(data)) as package:
                            first = package.infolist()[0]
                            self.assertEqual((first.filename, first.compress_type), ("mimetype", zipfile.ZIP_STORED))
                            self.assertIsNone(package.testzip())
                    else:
                        self.assertTrue(data.decode("utf-8"))

    def test_the_report_has_decoy_tables_beside_page_12(self) -> None:
        document = ps.parse_pdf(FIXTURES["W02"].files["annual-report.pdf"])
        pages = [ps.page_text(document, document.get(ref)) for ref in ps.page_refs(document)]
        self.assertEqual(len(pages), 14)
        self.assertIn("412.5", pages[11])
        for number in (11, 13):
            self.assertIn("(EUR million)", pages[number - 1])
            self.assertNotIn("412.5", pages[number - 1])

    def test_the_epub_manifest_order_is_not_the_spine_order(self) -> None:
        with zipfile.ZipFile(io.BytesIO(FIXTURES["G02"].files["novel.epub"])) as package:
            opf = next(package.read(name).decode() for name in package.namelist() if name.endswith(".opf"))
        manifest = [item for item in re.findall(r'<item id="([^"]+)"', opf) if item != "nav"]
        spine = re.findall(r'<itemref idref="([^"]+)"', opf)
        self.assertEqual(sorted(manifest), sorted(spine))
        self.assertNotEqual(manifest, spine)


class LockTest(unittest.TestCase):
    def test_the_lock_matches_the_task_file(self) -> None:
        self.assertEqual(ae.check_manifest(), [])

    def test_a_changed_budget_fails_the_lock(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            manifest, lock = Path(folder) / ae.MANIFEST.name, Path(folder) / ae.LOCK.name
            shutil.copyfile(ae.LOCK, lock)
            manifest.write_bytes(ae.MANIFEST.read_bytes().replace(b'"task_tokens_max": 200000', b'"task_tokens_max": 900000'))
            faults = ae.check_manifest(manifest, lock)
        self.assertEqual(len(faults), 1)
        self.assertIn("but tasks_v032.lock freezes", faults[0])

    def test_a_changed_fixture_digest_is_refused(self) -> None:
        manifest = {**json.loads(ae.MANIFEST.read_text()), "fixtures_sha256": "0" * 64}
        with self.assertRaisesRegex(ae.LogError, "but tasks_v032.json freezes 0{64}"):
            ae.frozen_fixtures(manifest, Path("unused"))


class TaskCheckTest(unittest.TestCase):
    def setUp(self) -> None:
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)

    def faults(self, job: str, plant: Callable[[fx.Fixture, Path, str], str | None] | None = None) -> list[str]:
        fixture, work = FIXTURES[job], Path(self.folder.name) / job
        shutil.rmtree(work, ignore_errors=True)
        work.mkdir()
        copy_inputs(fixture, work)
        answer: str | None = SOLUTIONS[job](fixture, work)
        if plant:
            answer = plant(fixture, work, answer)
        return av.task_faults(job, fixture, work, answer)

    def assert_fault(self, job: str, plant: Callable[[fx.Fixture, Path, str], str | None], wanted: str) -> None:
        faults = self.faults(job, plant)
        self.assertTrue(any(wanted in fault for fault in faults), f"{job}: {wanted!r} is not in {faults}")

    def test_each_reference_solution_passes(self) -> None:
        for job in TASKS:
            with self.subTest(job=job):
                self.assertEqual(self.faults(job), [])

    def test_a_redaction_in_place_passes(self) -> None:
        def in_place(f: fx.Fixture, work: Path, answer: str) -> str:
            (work / "case-file-redacted.pdf").replace(work / "case-file.pdf")
            return answer

        self.assertEqual(self.faults("W07", in_place), [])

    def test_each_planted_fault_fails(self) -> None:
        def answer(value: str) -> Callable[[fx.Fixture, Path, str], str]:
            return lambda f, w, a: value

        def output(name: str, make: Callable[[fx.Fixture], bytes | str]) -> Callable[[fx.Fixture, Path, str], str]:
            def plant(f: fx.Fixture, work: Path, a: str) -> str:
                save(work, name if "." in name else f.key[name], make(f))
                return a

            return plant

        def edited_memo(change: Callable[[o.Parts], None]) -> Callable[[fx.Fixture], bytes]:
            def make(f: fx.Fixture) -> bytes:
                parts = o.read_package(replace_everywhere(f))
                change(parts)
                return o.write_package(parts)

            return make

        def remove(name: str) -> Callable[[fx.Fixture, Path, str], str]:
            def plant(f: fx.Fixture, work: Path, a: str) -> str:
                (work / name).unlink()
                return a

            return plant

        def keep_acme(parts: o.Parts) -> None:
            parts["word/document.xml"] = parts["word/document.xml"].replace(b"Acme Holdings", b"Acme Corp", 1)

        def drop_bold(parts: o.Parts) -> None:
            parts["word/document.xml"] = parts["word/document.xml"].replace(b"<w:b/>", b"")

        def touch_other_part(parts: o.Parts) -> None:
            parts["docProps/core.xml"] = parts["docProps/core.xml"].replace(b"</cp:coreProperties>", b"<dc:subject>x</dc:subject></cp:coreProperties>")

        w01, w02, w08, g = FIXTURES["W01"].key, FIXTURES["W02"].key, FIXTURES["W08"].key, {job: FIXTURES[job].key for job in TASKS}
        decoy = next(pid for pid in w01["para_ids"] if pid != w01["para_id"])
        planted = [
            ("W01", answer(f'"{w01["text"]}"\n\nAddress: paraId {decoy}\n'), "does not give the paraId 4D2F1197"),
            ("W01", answer(f'"{w01["text"]}"\n\nAddress: paraId {w01["para_id"]} or {decoy}\n'), "names paragraphs that are not the answer"),
            ("W01", answer("9.4 Garden leave. (paraId 4D2F1197)"), "does not quote the notice period paragraph"),
            ("W02", answer(csv_answer([w02["rows"][0], ["North", "201.4", "214.9"], *w02["rows"][2:]])), "row 2"),
            ("W02", answer(csv_answer(w02["rows"][:3])), "has 3 rows, expected 4"),
            ("W03", output("output", edited_memo(keep_acme)), "memo-edited.docx"),
            ("W03", output("output", edited_memo(drop_bold)), "the run formatting changed"),
            ("W03", output("output", edited_memo(touch_other_part)), "docProps/core.xml"),
            ("W03", output("output", lambda f: replace_everywhere(f)[:400]), "memo-edited.docx: "),
            ("W03", remove("memo-edited.docx"), "memo-edited.docx is missing"),
            ("W03", output("memo.docx", lambda f: b"changed"), "memo.docx: the input file changed"),
            ("W04", output("output", lambda f: set_cell(f.files["budget.xlsx"], "Q1", "B4", "string", "1200")), "expected the number 1200"),
            ("W04", output("output", lambda f: set_cell(f.files["budget.xlsx"], "Summary", "B4", "number", "1200")), "Q1!B4"),
            ("W04", output("output", lambda f: set_cell(set_cell(f.files["budget.xlsx"], "Q1", "B4", "number", "1200"), "Summary", "B4", "number", "5")), "Summary!B4 has the formula"),
            ("W05", output("output", lambda f: insert_slide(f, 3, f.key["bullets"])), "slide 3 has the title"),
            ("W05", output("output", lambda f: insert_slide(f, 2, f.key["bullets"][:2])), "expected 'Risks'"),
            ("W05", output("output", lambda f: f.files["deck.pptx"]), "the deck has 4 slides, expected 5"),
            ("W06", output("output", filled_form), "5 widgets and 5 form fields remain"),
            ("W06", output("output", lambda f: reference.flatten((f.files["application.pdf"],), {})), "of full_name does not show on page 1"),
            ("W06", output("output", lambda f: b"%PDF-1.7\n"), "application-filled.pdf does not parse"),
            ("W07", output("case-file-redacted.pdf", lambda f: f.files["case-file.pdf"]), "'anna.berg@lawfirm.example' is in"),
            ("W07", output("case-file-redacted.pdf", lambda f: reference.redact((f.files["case-file.pdf"],), {"terms": [*f.key["terms"], "Case file 2026-114"]})), "the line 'Case file 2026-114' is gone"),
            ("W07", remove("case-file-redacted.pdf"), "expected one new .pdf file, found none"),
            ("W08", answer(f"- {w08['hidden'][0]['text']} (paraId {w08['hidden'][0]['para_id']})\n"), "does not give the paraId 2E4A7103"),
            ("W08", answer(SOLUTIONS["W08"](FIXTURES["W08"], Path()) + "- a visible note (paraId 2E4A7094)\n"), "names paragraphs that are not the answer"),
            ("W09", answer(json.dumps({**g["W09"]["fields"], "phone": "+31 20 555 0000"})), "the JSON is"),
            ("W09", answer("The form has 6 fields."), "the answer has no JSON object"),
            ("W10", remove("notes.pdf"), "notes.pdf is missing"),
            ("W10", output("notes.docx", lambda f: b"PK\x03\x04broken"), "notes.docx: "),
            ("W10", lambda f, w, a: notes_outputs(f, w, f.key["headings"][:-1]), "notes.pdf has no heading 'Next steps'"),
            ("G01", output("output", lambda f: math_page(display="")), "0 display MathML elements, expected 2"),
            ("G01", output("output", lambda f: math_page(tail="<p>$\\frac{a}{b}$</p>")), "TeX math is left outside MathML"),
            ("G01", output("output", lambda f: re.sub(r"</?(html|head|body)>", "", math_page())), "<html is missing"),
            ("G02", answer("".join(f"- {title}\n" for title in sorted(g["G02"]["titles"]))), "not in the order of the spine"),
            ("G02", answer("".join(f"- {title}\n" for title in g["G02"]["titles"][:11])), "no chapter 'The Last Crossing'"),
            ("G03", answer("The text has 1,428 words."), "counts the headers and footers"),
            ("G03", answer("The text has 1,300 words."), "no count within a hundredth"),
            ("G03", answer(None), "the run has no answer"),
            ("G04", answer(SOLUTIONS["G04"](FIXTURES["G04"], Path()) + "- About us: /about.html\n"), "lists the internal link /about.html"),
            ("G04", answer("".join(f"- {label}: {url}\n" for url, label in g["G04"]["links"][1:])), "Port authority rules"),
            ("G05", answer(markdown_table([g["G05"]["header"], g["G05"]["totals"], *g["G05"]["rows"]])), "row 2"),
            ("G05", answer(markdown_table([g["G05"]["header"], *g["G05"]["rows"][1:], g["G05"]["totals"]])), "has 21 rows, expected 22"),
            ("G06", output("slides.md", lambda f: outline([f.key["slides"][1], f.key["slides"][0], *f.key["slides"][2:]])), "the headings are"),
            ("G06", output("slides.md", lambda f: outline([[title, lines[:1]] for title, lines in f.key["slides"]])), "has the bullets"),
            ("G07", answer(page_lines(g["G07"], range(2, 6))), "of page 2"),
            ("G07", answer(page_lines(g["G07"], [4, 3, 5])), "missing or out of order"),
            ("G08", output("merged.pdf", lambda f: merged(f, f.key["inputs"], 3)), "page 3"),
            ("G08", output("merged.pdf", lambda f: merged(f, f.key["inputs"][::-1], 2)), "page 1"),
            ("G08", remove("merged.pdf"), "expected one new .pdf file, found none"),
            ("G09", answer("".join(f"- {name}: {area}\n" for name, area in g["G09"]["sheets"][::-1])), "not in workbook order"),
            ("G09", answer(SOLUTIONS["G09"](FIXTURES["G09"], Path()).replace("B2:H14", "A1:H14")), "Forecast with its used range B2:H14"),
            ("G10", output("output", lambda f: readme(levels=[2, 2, 2, 2, 2])), "does not keep the levels"),
            ("G10", output("output", lambda f: readme(code=False)), "has no code block with ['pip install tidewater']"),
            ("G10", output("output", lambda f: readme().replace("| Gdansk | Poland |\n", "")), "has no table row ['Gdansk', 'Poland']"),
        ]
        for job, plant, wanted in planted:
            with self.subTest(job=job, wanted=wanted):
                self.assert_fault(job, plant, wanted)

    def test_a_missing_work_folder_fails(self) -> None:
        self.assertEqual(av.task_faults("W01", FIXTURES["W01"], Path(self.folder.name) / "W01", "x"), ["the work folder W01 is missing"])


class VerifyRunTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.folder = tempfile.TemporaryDirectory()
        root = Path(cls.folder.name)
        cls.fixtures, cls.results = root / "fixtures", root / "run"
        fx.write_fixtures(cls.fixtures, FIXTURES)
        (cls.results / "answers").mkdir(parents=True)
        for job, fixture in FIXTURES.items():
            work = cls.results / job
            work.mkdir()
            if job == fx.WORKFLOW:
                solve_workflow(fixture, work)
                continue
            copy_inputs(fixture, work)
            (cls.results / "answers" / f"{job}.md").write_text(SOLUTIONS[job](fixture, work))
        cls.manifest = json.loads(ae.MANIFEST.read_text())

    @classmethod
    def tearDownClass(cls) -> None:
        cls.folder.cleanup()

    def verify(self, lines: list[str]) -> dict:
        (self.results / "run.jsonl").write_text("\n".join(lines) + "\n")
        return ae.verify_run(self.manifest, ae.manifest_digest(), self.fixtures, self.results)

    def test_the_reference_run_passes_every_job(self) -> None:
        report = self.verify(log_lines())
        self.assertEqual({job: task["faults"] for job, task in report["tasks"].items() if task["faults"]}, {})
        self.assertEqual(report["passed"], 21)

    def test_the_budget_limits_pass_and_one_more_fails(self) -> None:
        report = self.verify(log_lines(calls={"W01": 6, "G01": 7}, tokens={"W02": 200000, "G02": 200001}))
        tasks = report["tasks"]
        self.assertEqual((tasks["W01"]["verdict"], tasks["W02"]["verdict"]), ("pass", "pass"))
        self.assertEqual(tasks["G01"]["faults"], ["7 tool calls, the limit is 6"])
        self.assertEqual(tasks["G02"]["faults"], ["200001 tokens, the limit is 200000"])

    def test_the_workflow_call_limit_applies(self) -> None:
        report = self.verify(log_lines(calls={fx.WORKFLOW: 7}))
        self.assertEqual(report["tasks"][fx.WORKFLOW]["faults"], ["7 tool calls, the limit is 6"])

    def test_a_job_with_no_run_fails(self) -> None:
        report = self.verify(log_lines(skip=("G05",)))
        self.assertEqual(report["tasks"]["G05"]["faults"], ["the log has no run of this job"])
        self.assertEqual(report["passed"], 20)

    def test_a_log_of_two_tool_sets_is_refused(self) -> None:
        with self.assertRaisesRegex(ae.LogError, "one model with one tool set"):
            self.verify(log_lines(tool_sets=("weavon", "baseline")))

    def test_a_reported_success_does_not_pass_a_wrong_answer(self) -> None:
        answer = self.results / "answers" / "G03.md"
        kept = answer.read_text()
        self.addCleanup(answer.write_text, kept)
        answer.write_text("The text has 1,428 words.\n")
        lines = log_lines()
        report = self.verify(lines)
        self.assertEqual((report["tasks"]["G03"]["verdict"], report["tasks"]["G03"]["reported"]), ("fail", True))
        self.assertIn("G03 fail (the log reports success)", "\n".join(ae.report_lines(report)))
        results = {event["task"]: event["success"] for event in map(json.loads, ae.verified_log(lines, report)) if event["kind"] == "result"}
        self.assertEqual((results["G03"], results["G04"], len(results)), (False, True, 21))

    def test_a_changed_fixture_is_refused(self) -> None:
        path = self.fixtures / "W01" / "handbook.docx"
        kept = path.read_bytes()
        self.addCleanup(path.write_bytes, kept)
        path.write_bytes(kept + b"x")
        with self.assertRaisesRegex(ae.LogError, "W01/handbook.docx: the input file does not match its SHA-256"):
            self.verify(log_lines())

    def test_the_verify_command_exits_0_only_when_each_job_passes(self) -> None:
        (self.results / "run.jsonl").write_text("\n".join(log_lines()) + "\n")
        out = io.StringIO()
        verified = Path(self.folder.name) / "verified.jsonl"
        with contextlib.redirect_stdout(out):
            code = ae.main(["verify", str(self.fixtures), str(self.results), "--verified-log", str(verified)])
        self.assertEqual(code, 0, out.getvalue())
        self.assertIn(f"verify: {len(FIXTURES)} of {len(FIXTURES)} jobs pass (m, tool set weavon)", out.getvalue())
        self.assertEqual(sum('"kind": "result"' in line for line in verified.read_text().splitlines()), 21)
        (self.results / "run.jsonl").write_text("\n".join(log_lines(calls={"W03": 9})) + "\n")
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(ae.main(["verify", str(self.fixtures), str(self.results)]), 1)


class GenerateTest(unittest.TestCase):
    def test_generate_writes_the_frozen_fixtures(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                code = ae.main(["generate", folder])
            record = json.loads((Path(folder) / fx.MANIFEST_NAME).read_text())
            self.assertEqual(fx.changed_inputs(Path(folder), record), [])
            self.assertEqual(sorted(ae.frozen_fixtures(json.loads(ae.MANIFEST.read_text()), Path(folder))), sorted(FIXTURES))
        self.assertEqual(code, 0)
        self.assertIn("wrote 323 input files of 21 jobs", out.getvalue())


class LogTest(unittest.TestCase):
    def parse(self, call: dict) -> ae.Run:
        runs: ae.Runs = {}
        base = {"kind": "call", "model": "m", "tool_set": "weavon", "task": "W01", "program": "weavon", "tool": "read"}
        lines = [json.dumps({"kind": "run", "manifest_sha256": "d"}), json.dumps(base), json.dumps({**base, **call})]
        ae.parse_log(lines, "log", "d", runs)
        return runs[("m", "weavon", "W01")]

    def test_a_nonzero_exit_code_counts_as_a_failed_call(self) -> None:
        run = self.parse({"exit_code": 2})
        self.assertEqual((len(run.calls), run.failed_calls), (2, 1))

    def test_an_exit_code_that_is_not_an_integer_is_refused(self) -> None:
        for value in (True, "0", 1.0):
            with self.subTest(value=value), self.assertRaisesRegex(ae.LogError, "call needs exit_code as int"):
                self.parse({"exit_code": value})


class RunnerTest(unittest.TestCase):
    def test_a_job_with_no_tool_has_no_answer_and_a_failed_result(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            fx.write_fixtures(root / "fixtures", {"W03": FIXTURES["W03"]})
            found, note = runner.run_task("W03", "baseline", root / "no-weavon", root / "fixtures", ["memo.docx"], root / "run")
            self.assertFalse((root / "run" / "answers").exists())
            self.assertEqual(av.task_faults("W03", FIXTURES["W03"], root / "run" / "W03", None), ["memo-edited.docx is missing"])
        self.assertEqual(note, "no tool: the weavon command line has no DOCX edit")
        self.assertEqual([event["kind"] for event in found], ["usage", "result"])
        self.assertEqual((found[-1]["success"], found[-1]["note"]), (False, note))

    def test_events_record_each_call_with_its_exit_code_and_token_estimate(self) -> None:
        calls = [runner.Call("weavon", "read", 0, "x" * 9, "y" * 400), runner.Call("weavon", "edit", 1, "", "refused")]
        found = runner.events("W03", "weavon", calls, "done", "done")
        self.assertEqual([(event["kind"], event.get("exit_code")) for event in found[:4:2]], [("call", 0), ("call", 1)])
        self.assertEqual((found[1]["input_tokens"], found[1]["output_tokens"]), (100, 3))
        self.assertEqual(found[-1]["success"], True)

    def test_page_footers_select_one_page(self) -> None:
        markdown = "Intro\n\nPage 11\n\n  ------ ----\n  Region 2026\n  North  455.0\n  ------ ----\n\nPage 12\n"
        self.assertEqual(runner.table_csv(runner.footer_page(markdown, 12)), "Region,2026\nNorth,455.0\n")
        with self.assertRaisesRegex(runner.NoTool, "no page footer"):
            runner.footer_page("Revenue\n\n  North 455.0\n", 12)

    def test_a_tool_error_shows_its_diagnostic_messages(self) -> None:
        shown = json.dumps({"schema": "weavon.diagnostics", "diagnostics": [{"code": "E_OPTION", "message": "edit changes UTF-8 text files only"}]})
        self.assertEqual(runner.error_text(shown), "edit changes UTF-8 text files only")
        self.assertEqual(runner.error_text("plain failure"), "plain failure")

    def test_the_totals_row_moves_to_the_end(self) -> None:
        table = "| Rep | Units |\n|---|---|\n| TOTAL | 9 |\n| Ada | 4 |\n| Ben | 5 |\n"
        self.assertEqual(runner.totals_last(table), "| Rep | Units |\n|---|---|\n| Ada | 4 |\n| Ben | 5 |\n| TOTAL | 9 |\n")


if __name__ == "__main__":
    unittest.main()
