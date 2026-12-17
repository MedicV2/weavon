from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import pathlib
import random
import sys
import tempfile
import unittest

_SPEC = importlib.util.spec_from_file_location("omnidoc_run", pathlib.Path(__file__).resolve().parent / "run.py")
omnidoc = importlib.util.module_from_spec(_SPEC)
sys.modules[_SPEC.name] = omnidoc
_SPEC.loader.exec_module(omnidoc)


def reference_distance(a: str, b: str) -> int:
    row = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        previous, row[0] = row[0], i
        for j, y in enumerate(b, 1):
            previous, row[j] = row[j], min(row[j] + 1, row[j - 1] + 1, previous + (x != y))
    return row[-1]


def inlines(text: str) -> list[dict]:
    words = []
    for word in text.split(" "):
        if words:
            words.append({"t": "Space"})
        words.append({"t": "Str", "c": word})
    return words


ATTR = ["", [], []]


def para(text: str) -> dict:
    return {"t": "Para", "c": inlines(text)}


def header(text: str) -> dict:
    return {"t": "Header", "c": [1, ATTR, inlines(text)]}


def display_math(tex: str) -> dict:
    return {"t": "Para", "c": [{"t": "Math", "c": [{"t": "DisplayMath"}, tex]}]}


def bullet_list(*items: str) -> dict:
    return {"t": "BulletList", "c": [[{"t": "Plain", "c": inlines(item)}] for item in items]}


def pandoc_table(rows: list[list[tuple[str, int, int]]], caption: str = "") -> dict:
    def row(cells: list[tuple[str, int, int]]) -> list:
        return [
            ATTR,
            [[ATTR, {"t": "AlignDefault"}, rs, cs, [{"t": "Plain", "c": inlines(text)}]] for text, rs, cs in cells],
        ]

    blocks = [{"t": "Plain", "c": inlines(caption)}] if caption else []
    head = [ATTR, [row(rows[0])]]
    body = [ATTR, 0, [], [row(cells) for cells in rows[1:]]]
    return {"t": "Table", "c": [ATTR, [None, blocks], [], head, [body], [ATTR, []]]}


def block_record(element_type: str, block: dict, furniture: bool = False) -> dict:
    return {
        "schema_version": 1,
        "record": "block",
        "element_type": element_type,
        "furniture": furniture,
        "block": block,
    }


def detection(category: str, order: int | None, **fields: object) -> dict:
    return {"category_type": category, "order": order, "poly": [0, 0, 1, 0, 1, 1, 0, 1], "ignore": False, **fields}


GRID_HTML = "<table><tr><td colspan='2'>Region</td></tr><tr><td>North</td><td>12</td></tr></table>"
GRID_ROWS = [[("Region", 1, 2)], [("North", 1, 1), ("12", 1, 1)]]


def english_page(name: str = "page-1") -> dict:
    return {
        "page_info": {"page_no": 0, "width": 1000, "height": 1400, "image_path": f"{name}.jpg"},
        "layout_dets": [
            detection("title", 0, text="Annual report"),
            detection("text_block", 1, text="Revenue rose in the north."),
            detection("text_block", 2, text="Costs fell in the south."),
            detection("table", 3, html=GRID_HTML),
            detection("equation_isolated", 4, latex="$$ a + b = c $$"),
            detection("page_number", 5, text="7"),
            {**detection("text_block", 6, text="Masked text."), "ignore": True},
        ],
    }


def english_records() -> list[dict]:
    return [
        {"schema_version": 1, "record": "page", "blocks": 6},
        block_record("running_header", para("Annual report 2026"), furniture=True),
        block_record("heading", header("Annual report")),
        block_record("paragraph", para("Revenue rose in the north.")),
        block_record("paragraph", para("Costs fell in the south.")),
        block_record("table", pandoc_table(GRID_ROWS)),
        block_record("paragraph", display_math("a+b=c")),
    ]


class Run:
    def __init__(self, test: unittest.TestCase) -> None:
        self.folder = pathlib.Path(test.enterContext(tempfile.TemporaryDirectory()))
        self.truth = self.folder / "truth"
        self.predictions = self.folder / "predictions"
        self.truth.mkdir()
        self.predictions.mkdir()

    def page(self, file: str, data: object) -> None:
        (self.truth / file).write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")

    def records(self, name: str, records: list[dict]) -> None:
        lines = "".join(json.dumps(record, ensure_ascii=False) + "\n" for record in records)
        (self.predictions / f"{name}.ndjson").write_text(lines, encoding="utf-8")

    def score(self) -> tuple[int, dict | None, str]:
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = omnidoc.main(["--ground-truth", str(self.truth), "--predictions", str(self.predictions)])
        return code, json.loads(out.getvalue()) if code == 0 else None, err.getvalue()


class EditDistanceTests(unittest.TestCase):
    def test_known_distances(self) -> None:
        self.assertEqual(omnidoc.edit_distance("kitten", "sitting"), 3)
        self.assertEqual(omnidoc.edit_distance("flaw", "lawn"), 2)
        self.assertEqual(omnidoc.edit_distance("", "abc"), 3)
        self.assertEqual(omnidoc.edit_distance("abc", ""), 3)
        self.assertEqual(omnidoc.edit_distance("表格", "表格"), 0)
        self.assertEqual(omnidoc.edit_distance([2, 0, 1], [0, 1, 2]), 2)

    def test_the_distance_equals_the_dynamic_programming_distance(self) -> None:
        generator = random.Random(7)
        alphabet = "abcd表格가あ "
        for _ in range(300):
            a = "".join(generator.choice(alphabet) for _ in range(generator.randrange(0, 150)))
            b = "".join(generator.choice(alphabet) for _ in range(generator.randrange(0, 150)))
            self.assertEqual(omnidoc.edit_distance(a, b), reference_distance(a, b), (a, b))


class ScriptTests(unittest.TestCase):
    def test_each_script_follows_its_characters(self) -> None:
        cases = {
            "Quarterly revenue": "EN",
            "季度收入 Revenue": "ZH",
            "四半期の売上": "JA",
            "분기 매출 收入": "KO",
            "12,345.67": "other",
        }
        for text, script in cases.items():
            with self.subTest(text=text):
                self.assertEqual(omnidoc.script_of(text), script)


class ScoreTests(unittest.TestCase):
    def test_matching_records_score_zero_for_each_element_type(self) -> None:
        run = Run(self)
        run.page("page-1.json", english_page())
        run.records("page-1", english_records())
        code, report, _ = run.score()
        self.assertEqual(code, 0)
        self.assertEqual((report["pages"], report["missing_predictions"]), (1, 0))
        overall = report["overall"]
        self.assertEqual(overall["text"], {"elements": 2, "matched": 2, "extra": 0, "edit_distance": 0.0})
        self.assertEqual(overall["title"], {"elements": 1, "matched": 1, "extra": 0, "edit_distance": 0.0})
        self.assertEqual(
            overall["table"],
            {"elements": 1, "matched": 1, "extra": 0, "edit_distance": 0.0, "shape_match": 1.0},
        )
        self.assertEqual(overall["equation"], {"elements": 1, "matched": 1, "extra": 0, "edit_distance": 0.0})
        self.assertEqual(overall["reading_order"], {"pages": 1, "edit_distance": 0.0})
        self.assertEqual(report["by_script"]["EN"], overall)
        self.assertEqual(report["by_script"]["ZH"]["pages"], 0)
        self.assertIsNone(report["by_script"]["ZH"]["text"]["edit_distance"])

    def test_blocks_in_the_wrong_order_cost_reading_order_only(self) -> None:
        run = Run(self)
        run.page("page-1.json", english_page())
        records = english_records()
        records[3], records[4] = records[4], records[3]
        run.records("page-1", records)
        _, report, _ = run.score()
        self.assertEqual(report["overall"]["text"]["edit_distance"], 0.0)
        self.assertEqual(report["overall"]["reading_order"], {"pages": 1, "edit_distance": 0.4})

    def test_changed_text_costs_its_share_of_the_longer_text(self) -> None:
        run = Run(self)
        run.page("page-1.json", english_page())
        records = english_records()
        records[3] = block_record("paragraph", para("Revenue rose in the east."))
        run.records("page-1", records)
        _, report, _ = run.score()
        expected = omnidoc.edit_distance("Revenueroseinthenorth.", "Revenueroseintheeast.") / 22 / 2
        self.assertAlmostEqual(report["overall"]["text"]["edit_distance"], expected, places=6)

    def test_a_page_without_records_misses_each_element(self) -> None:
        run = Run(self)
        run.page("page-1.json", english_page())
        _, report, _ = run.score()
        self.assertEqual(report["missing_predictions"], 1)
        self.assertEqual(report["overall"]["text"], {"elements": 2, "matched": 0, "extra": 0, "edit_distance": 1.0})
        self.assertEqual(report["overall"]["table"]["shape_match"], 0.0)
        self.assertEqual(report["overall"]["reading_order"], {"pages": 0, "edit_distance": None})

    def test_furniture_and_ignored_ground_truth_get_no_score(self) -> None:
        run = Run(self)
        run.page("page-1.json", english_page())
        records = english_records()
        records.append(block_record("running_footer", para("Page 7"), furniture=True))
        run.records("page-1", records)
        _, report, _ = run.score()
        self.assertEqual(report["overall"]["text"]["elements"], 2)
        self.assertEqual(report["overall"]["text"]["extra"], 0)

    def test_each_list_item_is_a_text_element(self) -> None:
        run = Run(self)
        run.page("page-1.json", english_page())
        records = english_records()
        items = bullet_list("Revenue rose in the north.", "Costs fell in the south.")
        records[3:5] = [block_record("bullet_list", items)]
        run.records("page-1", records)
        _, report, _ = run.score()
        self.assertEqual(report["overall"]["text"], {"elements": 2, "matched": 2, "extra": 0, "edit_distance": 0.0})

    def test_a_table_with_another_shape_fails_the_shape_check(self) -> None:
        run = Run(self)
        run.page("page-1.json", english_page())
        records = english_records()
        flat = [[("Region", 1, 1), ("", 1, 1)], [("North", 1, 1), ("12", 1, 1)], [("", 1, 1), ("", 1, 1)]]
        records[5] = block_record("table", pandoc_table(flat, caption="Sales by region"))
        run.records("page-1", records)
        _, report, _ = run.score()
        self.assertEqual(report["overall"]["table"]["matched"], 1)
        self.assertEqual(report["overall"]["table"]["shape_match"], 0.0)
        self.assertGreater(report["overall"]["table"]["edit_distance"], 0.0)
        self.assertEqual(report["overall"]["text"]["extra"], 1)

    def test_a_table_and_its_caption_share_one_place_in_the_reading_order(self) -> None:
        run = Run(self)
        page = english_page()
        page["layout_dets"].insert(3, detection("table_caption", 2.5, text="Sales by region"))
        run.page("page-1.json", page)
        records = english_records()
        records[5] = block_record("table", pandoc_table(GRID_ROWS, caption="Sales by region"))
        run.records("page-1", records)
        _, report, _ = run.score()
        self.assertEqual(report["overall"]["text"]["matched"], 3)
        self.assertEqual(report["overall"]["reading_order"], {"pages": 1, "edit_distance": 0.0})

    def test_pages_are_grouped_by_the_script_of_their_ground_truth(self) -> None:
        run = Run(self)
        chinese = {
            "page_info": {"page_no": 1, "width": 1000, "height": 1400, "image_path": "page-2.jpg"},
            "layout_dets": [
                detection("title", 0, text="年度报告"),
                detection("text_block", 1, text="北方的收入增加了。"),
            ],
        }
        run.page("pages.json", [english_page(), chinese])
        run.records("page-1", english_records())
        heading = block_record("heading", header("年度报告"))
        run.records("page-2", [heading, block_record("paragraph", para("北方的收入减少了。"))])
        _, report, _ = run.score()
        self.assertEqual(report["pages"], 2)
        self.assertEqual(report["by_script"]["EN"]["text"]["edit_distance"], 0.0)
        self.assertEqual(report["by_script"]["ZH"]["pages"], 1)
        self.assertAlmostEqual(report["by_script"]["ZH"]["text"]["edit_distance"], 2 / 9, places=6)
        self.assertEqual(report["overall"]["text"]["elements"], 3)

    def test_a_record_of_another_schema_is_refused(self) -> None:
        run = Run(self)
        run.page("page-1.json", english_page())
        run.records("page-1", [{**block_record("paragraph", para("Text.")), "schema_version": 2}])
        code, _, err = run.score()
        self.assertEqual(code, 2)
        self.assertIn("page-1.ndjson:1: schema_version is 2, not 1", err)

    def test_two_pages_with_one_image_name_are_refused(self) -> None:
        run = Run(self)
        run.page("a.json", english_page())
        run.page("b.json", english_page())
        code, _, err = run.score()
        self.assertEqual(code, 2)
        self.assertIn("two pages have the image name 'page-1'", err)


if __name__ == "__main__":
    unittest.main()
