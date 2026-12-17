from __future__ import annotations

import contextlib
import hashlib
import io
import json
import struct
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bench_ocr  # noqa: E402

U = 4
MARGIN_PX = 10 * U
PAGE_WIDTH = (2 * 10 + 40 * 6) * U

FAKE_BACKEND = """
import hashlib, json, sys
table = json.load(open(sys.argv[1], encoding="utf-8"))
mode = sys.argv[2]
text = table[hashlib.sha256(sys.stdin.buffer.read()).hexdigest()]
if mode == "exit3":
    sys.exit(3)
if mode == "badjson":
    print("{not json")
    sys.exit(0)
if mode == "corrupt":
    chars = list(text)
    for i in range(0, len(chars), 20):
        chars[i] = "#"
    text = "".join(chars)
def inlines(line):
    out = []
    for i, word in enumerate(line.split(" ")):
        out += ([{"t": "Space"}] if i else []) + [{"t": "Str", "c": word}]
    return out
blocks = [{"t": "Div", "c": [["", ["ocr"], []], [{"t": "Para", "c": inlines(p)}]]} for p in text.split("\\n")]
json.dump({"pandoc-api-version": [1, 23, 1], "meta": {}, "blocks": blocks}, sys.stdout)
"""


def decode_png(data: bytes) -> tuple[int, int, bytes]:
    """Decode an 8-bit gray PNG whose rows all use filter type 0."""
    assert data[:8] == b"\x89PNG\r\n\x1a\n"
    pos, idat, header = 8, b"", b""
    while pos < len(data):
        (length,) = struct.unpack(">I", data[pos : pos + 4])
        kind, body = data[pos + 4 : pos + 8], data[pos + 8 : pos + 8 + length]
        if kind == b"IHDR":
            header = body
        elif kind == b"IDAT":
            idat += body
        pos += 12 + length
    width, height, depth, color = struct.unpack(">IIBB", header[:10])
    assert (depth, color) == (8, 0)
    raw = zlib.decompress(idat)
    rows = [raw[y * (width + 1) : (y + 1) * (width + 1)] for y in range(height)]
    assert all(row[0] == 0 for row in rows)
    return width, height, b"".join(row[1:] for row in rows)


def ink_from_glyph_contract(p: int) -> list[list[bool]]:
    check = (p ^ (p >> 4) ^ (p >> 8) ^ (p >> 12) ^ 0xA) & 0xF
    bits = [(p >> b) & 1 for b in range(16)] + [(check >> b) & 1 for b in range(4)]
    ink = [[x == 0 for x in range(6)] for _ in range(12)]
    for b, bit in enumerate(bits):
        c, r = b // 5, b % 5
        for y in (1 + 2 * r, 2 + 2 * r):
            ink[y][1 + c] = bool(bit)
    return ink


class Fixtures:
    def __init__(self, root: Path, texts: dict[str, list[str]]) -> None:
        self.root = root
        manifest, table = {}, {}
        for lang, paragraphs in texts.items():
            for condition in ("clean", "degraded"):
                name = f"{lang}-{condition}"
                image = f"P5 1 1 255 {name}".encode()
                (root / f"{name}.pgm").write_bytes(image)
                (root / f"{name}.txt").write_text("\n".join(paragraphs), encoding="utf-8")
                manifest[name] = {"lang": lang, "condition": condition}
                table[hashlib.sha256(image).hexdigest()] = "\n".join(paragraphs)
        (root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        self.table = root / "table.json"
        self.table.write_text(json.dumps(table, ensure_ascii=False), encoding="utf-8")
        self.script = root / "fake_backend.py"
        self.script.write_text(FAKE_BACKEND, encoding="utf-8")

    def backend(self, name: str, mode: str) -> str:
        return f"{name}={bench_ocr.shlex.join([sys.executable, str(self.script), str(self.table), mode])}"


def run_cli(*args: str) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = bench_ocr.main(list(args))
    return code, out.getvalue(), err.getvalue()


class CerTests(unittest.TestCase):
    def test_levenshtein_known_pairs(self) -> None:
        self.assertEqual(bench_ocr.levenshtein("kitten", "sitting"), 3)
        self.assertEqual(bench_ocr.levenshtein("", "abc"), 3)
        self.assertEqual(bench_ocr.levenshtein("abc", ""), 3)
        self.assertEqual(bench_ocr.levenshtein("", ""), 0)
        self.assertEqual(bench_ocr.levenshtein("東京大学", "东京大学"), 1)
        self.assertEqual(bench_ocr.levenshtein("한국어", "한굮어"), 1)

    def test_cer_counts_code_points_after_nfc_and_space_folding(self) -> None:
        def cer(hypothesis: str, reference: str) -> float:
            ref = bench_ocr.normalize(reference)
            return bench_ocr.levenshtein(bench_ocr.normalize(hypothesis), ref) / len(ref)

        self.assertEqual(cer("東京大学", "东京大学"), 0.25)
        self.assertEqual(cer("cafe\u0301", "caf\u00e9"), 0.0)
        self.assertEqual(cer("cafe", "cafe\u0301"), 0.25)
        self.assertEqual(cer("  a \n\t b  ", "a b"), 0.0)
        self.assertEqual(cer("", "abcd"), 1.0)
        self.assertEqual(bench_ocr.normalize(" \n\u3000 "), "")

    def test_document_text_walks_headers_divs_and_tables(self) -> None:
        def cell(text: str) -> list:
            return [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": text}]}]]

        def row(*texts: str) -> list:
            return [["", [], []], [cell(t) for t in texts]]

        table = {
            "t": "Table",
            "c": [
                ["", [], []],
                [None, []],
                [],
                [["", [], []], [row("h1", "h2")]],
                [[["", [], []], 0, [], [row("a", "b"), row("c", "d")]]],
                [["", [], []], []],
            ],
        }
        doc = {
            "pandoc-api-version": [1, 23, 1],
            "meta": {},
            "blocks": [
                {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "Title"}]]},
                {
                    "t": "Div",
                    "c": [
                        ["", ["ocr"], []],
                        [
                            {
                                "t": "Para",
                                "c": [
                                    {"t": "Str", "c": "one"},
                                    {"t": "SoftBreak"},
                                    {"t": "Str", "c": "two"},
                                    {"t": "LineBreak"},
                                    {"t": "Str", "c": "三"},
                                ],
                            }
                        ],
                    ],
                },
                table,
            ],
        }
        text = bench_ocr.document_text(json.dumps(doc).encode())
        self.assertEqual(text, "Title\none two 三\nh1 h2\na b\nc d")

    def test_document_text_rejects_output_that_is_not_pandoc_json(self) -> None:
        for raw in (b"{not json", b"[]", b'{"blocks": []}', b'{"pandoc-api-version": [1], "blocks": [{"t": "Para"}]}'):
            with self.subTest(raw=raw), self.assertRaises(bench_ocr.InvalidOutput):
                bench_ocr.document_text(raw)


class GeneratorTests(unittest.TestCase):
    def test_generate_writes_the_same_bytes_twice(self) -> None:
        corpus = {"en": ["ab c"], "ja": ["日本語"]}
        with tempfile.TemporaryDirectory() as a, tempfile.TemporaryDirectory() as b:
            bench_ocr.generate(Path(a), corpus)
            bench_ocr.generate(Path(b), corpus)
            names = sorted(path.name for path in Path(a).iterdir())
            self.assertIn("ja-degraded.png", names)
            self.assertEqual(names, sorted(path.name for path in Path(b).iterdir()))
            for name in names:
                self.assertEqual((Path(a) / name).read_bytes(), (Path(b) / name).read_bytes(), name)
            clean = decode_png((Path(a) / "en-clean.png").read_bytes())
            degraded = decode_png((Path(a) / "en-degraded.png").read_bytes())
            self.assertEqual(clean[:2], degraded[:2])
            self.assertNotEqual(clean[2], degraded[2])

    def test_generated_page_has_the_contract_layout_and_glyphs(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            bench_ocr.generate(Path(td), {"en": ["ab c", "d"]})
            self.assertEqual((Path(td) / "dict.txt").read_text(encoding="utf-8"), "a\nb\nc\nd\n")
            self.assertEqual((Path(td) / "en-clean.txt").read_text(encoding="utf-8"), "ab c\nd\n")
            width, height, pixels = decode_png((Path(td) / "en-clean.png").read_bytes())
        self.assertEqual(width, PAGE_WIDTH)
        self.assertEqual(height, (10 + 12 + 6 + 12 + 12 + 10) * U)
        second_paragraph_top = MARGIN_PX + (12 + 6 + 12) * U
        cells = [(0, MARGIN_PX, 0), (1, MARGIN_PX, 1), (3, MARGIN_PX, 2), (0, second_paragraph_top, 3)]
        for column, top, p in cells:
            self.assert_cell(pixels, width, MARGIN_PX + column * 6 * U, top, p)
        space_left = MARGIN_PX + 2 * 6 * U
        space = {pixels[y * width + x] for y in range(MARGIN_PX, MARGIN_PX + 12 * U) for x in range(space_left, space_left + 6 * U)}
        self.assertEqual(space, {255})

    def test_glyph_bits_follow_the_contract_for_a_large_position(self) -> None:
        p = 0xBEEF
        page = bench_ocr.render_page(["x"], "en", {"x": p})
        self.assert_cell(page.pixels, page.width, MARGIN_PX, MARGIN_PX, p)

    def assert_cell(self, pixels: bytes, width: int, left: int, top: int, p: int) -> None:
        for uy, row in enumerate(ink_from_glyph_contract(p)):
            for ux, ink in enumerate(row):
                square = {pixels[(top + uy * U + dy) * width + left + ux * U + dx] for dy in range(U) for dx in range(U)}
                self.assertEqual(square, {0} if ink else {255}, f"p={p} unit ({ux}, {uy})")

    def test_corpus_meets_the_page_contract(self) -> None:
        corpus = bench_ocr.load_corpus()
        self.assertEqual(set(corpus), {"en", "zh-Hans", "zh-Hant", "ja", "ko"})
        for lang, paragraphs in corpus.items():
            with self.subTest(lang=lang):
                self.assertIn(len(paragraphs), (2, 3))
                self.assertGreaterEqual(len(bench_ocr.normalize("\n".join(paragraphs))), 300)
                if lang in ("zh-Hans", "zh-Hant", "ja"):
                    self.assertNotIn(" ", "".join(paragraphs))
                joiner = "" if lang in ("zh-Hans", "zh-Hant", "ja") else " "
                for paragraph in paragraphs:
                    lines = bench_ocr.wrap(paragraph, lang)
                    self.assertTrue(all(len(line) <= 40 for line in lines))
                    self.assertEqual(joiner.join(lines), paragraph)


class RunTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.fixtures = Fixtures(self.root, bench_ocr.load_corpus())
        self.out = self.root / "report.json"

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def run_backends(self, *backends: str) -> tuple[int, dict]:
        args = ["run", "--fixtures", str(self.root), "--runs", "1", "--out", str(self.out)]
        for backend in backends:
            args += ["--backend", backend]
        code, _, _ = run_cli(*args)
        return code, json.loads(self.out.read_text(encoding="utf-8"))

    def test_backend_that_returns_the_ground_truth_passes_every_gate(self) -> None:
        code, report = self.run_backends(self.fixtures.backend("fake", "truth"))
        self.assertEqual(code, 0)
        result = report["backends"]["fake"]
        self.assertTrue(result["pass"])
        self.assertEqual(len(result["gates"]), 10)
        self.assertEqual({g["condition"]: g["cer"] for g in result["pooled"]}, {"clean": 0.0, "degraded": 0.0})
        self.assertEqual(report["passing"], ["fake"])
        self.assertEqual(report["fastest"], "fake")
        page = result["pages"][0]
        self.assertGreater(page["maxrss_bytes"]["median"], 2**20)
        self.assertGreater(page["wall_s"]["median"], 0.0)

    def test_backend_that_changes_five_percent_fails_the_clean_gate(self) -> None:
        code, report = self.run_backends(self.fixtures.backend("good", "truth"), self.fixtures.backend("bad", "corrupt"))
        self.assertEqual(code, 1)
        bad = report["backends"]["bad"]
        self.assertFalse(bad["pass"])
        clean = next(g for g in bad["pooled"] if g["condition"] == "clean")
        self.assertFalse(clean["pass"])
        self.assertAlmostEqual(clean["cer"], 0.05, delta=0.005)
        self.assertTrue(all(page["ok"] for page in bad["pages"]))
        self.assertEqual(report["passing"], ["good"])
        self.assertEqual(report["fastest"], "good")

    def test_failed_runs_count_as_cer_one(self) -> None:
        for mode, error in (("exit3", "exit 3"), ("badjson", "invalid Pandoc JSON")):
            with self.subTest(mode=mode):
                code, report = self.run_backends(self.fixtures.backend("fake", mode))
                self.assertEqual(code, 1)
                result = report["backends"]["fake"]
                self.assertFalse(result["pass"])
                self.assertTrue(all(not g["pass"] and g["cer"] == 1.0 for g in result["gates"] + result["pooled"]))
                self.assertTrue(all(page["errors"][0].startswith(error) for page in result["pages"]))
                self.assertIsNone(report["fastest"])

    def test_bin_runs_the_reference_runtime_with_the_dictionary(self) -> None:
        (self.root / "dict.txt").write_text("a\n", encoding="utf-8")
        program = self.root / "weavon-ocr"
        program.write_text(
            f"#!{sys.executable}\n"
            "import runpy, sys\n"
            "assert sys.argv[1:4] == ['--runtime', 'reference', '--dict'] and sys.argv[4].endswith('dict.txt'), sys.argv\n"
            f"sys.argv = ['fake', {str(self.fixtures.table)!r}, 'truth']\n"
            f"runpy.run_path({str(self.fixtures.script)!r}, run_name='__main__')\n",
            encoding="utf-8",
        )
        program.chmod(0o755)
        code, _, _ = run_cli("run", "--bin", str(program), "--fixtures", str(self.root), "--runs", "1", "--out", str(self.out))
        report = json.loads(self.out.read_text(encoding="utf-8"))
        self.assertEqual(code, 0, report["backends"]["reference"]["pages"][0]["errors"])
        self.assertEqual(report["passing"], ["reference"])

    def test_usage_errors_exit_two(self) -> None:
        cases = {
            "duplicate": ["--backend", "a=x", "--backend", "a=y"],
            "reserved": ["--bin", "weavon-ocr", "--backend", "reference=x"],
            "no command": ["--backend", "a="],
            "no backend": [],
            "no dictionary": ["--bin", "weavon-ocr"],
        }
        for label, extra in cases.items():
            with self.subTest(label):
                code, _, err = run_cli("run", "--fixtures", str(self.root), "--runs", "1", *extra)
                self.assertEqual(code, 2)
                self.assertTrue(err.startswith("bench_ocr: "), err)

    def test_missing_ground_truth_fails_cleanly(self) -> None:
        (self.root / "ja-clean.txt").unlink()
        code, out, err = run_cli("run", "--fixtures", str(self.root), "--runs", "1", "--backend", self.fixtures.backend("fake", "truth"))
        self.assertEqual(code, 2)
        self.assertIn("ja-clean.txt", err)
        self.assertNotIn("Traceback", err)
        self.assertEqual(out, "")

    def test_a_jpeg_scan_is_a_page_image(self) -> None:
        (self.root / "ja-clean.pgm").rename(self.root / "ja-clean.jpg")
        code, out, err = run_cli("run", "--fixtures", str(self.root), "--runs", "1", "--out", str(self.out), "--backend", self.fixtures.backend("fake", "truth"))
        self.assertEqual(code, 0, err)
        self.assertIn("fake", out)

    def test_manifest_rejects_an_unknown_condition(self) -> None:
        (self.root / "manifest.json").write_text(json.dumps({"en-clean": {"lang": "en", "condition": "blurry"}}), encoding="utf-8")
        code, _, err = run_cli("run", "--fixtures", str(self.root), "--backend", self.fixtures.backend("fake", "truth"))
        self.assertEqual(code, 2)
        self.assertIn("condition", err)


if __name__ == "__main__":
    unittest.main()
