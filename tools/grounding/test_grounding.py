import base64
from html.parser import HTMLParser
import json
import os
from pathlib import Path
import re
import shlex
import struct
import subprocess
import sys
import tempfile
import tomllib
import unittest
import zlib

from weavon_grounding import decode, enrich
from weavon_grounding.helpers import records
from weavon_grounding.records import normalize, review

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from paths import cargo_binary


def binary():
    if os.environ.get("WEAVON_BIN"):
        return str(Path(os.environ["WEAVON_BIN"]).resolve(strict=True))
    for target in (None, ""):
        for profile in ("debug", "release", "dist"):
            path = cargo_binary(profile=profile, env_value=target)
            if path.is_file():
                return str(path)


def jsonl(path):
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]


class Report(HTMLParser):
    def __init__(self, text):
        super().__init__()
        self.elements = []
        self.feed(text)
        self.close()

    def handle_starttag(self, tag, attrs):
        self.elements.append((tag, dict(attrs)))

    def tags(self, tag):
        return [attrs for name, attrs in self.elements if name == tag]


class Grounding(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.binary = binary()

    def cli(self, *args, fail=False, portable=False):
        env = dict(os.environ, PYTHONPATH=str(HERE))
        if self.binary:
            env["WEAVON_BIN"] = self.binary
        if portable:
            env["PATH"] = ""
        result = subprocess.run([sys.executable, "-S", "-m", "weavon_grounding", *args],
                                cwd=self.root, capture_output=True, env=env, timeout=45)
        self.assertEqual(result.returncode, 2 if fail else 0, (args, result.stderr))
        return result.stdout

    def check_png(self, data):
        self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
        tags = []
        pos = 8
        compressed = bytearray()
        while pos < len(data):
            size, tag = struct.unpack_from(">I4s", data, pos)
            tags.append(tag)
            value = data[pos + 8:pos + 8 + size]
            crc = struct.unpack_from(">I", data, pos + 8 + size)[0]
            self.assertEqual(zlib.crc32(tag + value), crc)
            if tag == b"IHDR":
                w, h = struct.unpack_from(">II", value)
                self.assertEqual(value[8:], bytes([8, 2, 0, 0, 0]))
            if tag == b"IDAT":
                compressed.extend(value)
            pos += 12 + size
        self.assertEqual(tags, [b"IHDR", b"IDAT", b"IEND"])
        self.assertGreater(min(w, h), 0)
        pixels = zlib.decompress(compressed)
        self.assertEqual(len(pixels), h * (w * 3 + 1))
        self.assertGreater(len(set(pixels)), 2)
        return w, h

    def check_pdf(self, data):
        self.assertTrue(data.startswith(b"%PDF-1.7"))
        offset = int(re.search(rb"startxref\s+(\d+)\s+%%EOF\s*\Z", data)[1])
        index = data[offset:].splitlines()
        self.assertEqual(index[0], b"xref")
        count = int(index[1].split()[1])
        for i in range(1, count):
            pos = int(index[2 + i][:10])
            self.assertTrue(data[pos:].startswith(f"{i} 0 obj\n".encode()))
        self.assertIn(b"/Root 1 0 R", data[offset:])
        self.assertIn(b"/Type /Pages", data)
        self.assertIn(b"/Type /Page ", data)

    def synth(self, folder=".", profile="invoice", seed="42", n="1"):
        self.cli("synth", "--profile", profile, "--seed", seed, "--n", n, "--out", folder)
        return self.root / folder / f"{profile}-0001.pdf"

    def test_install_contract(self):
        project = tomllib.loads((HERE / "pyproject.toml").read_text())["project"]
        self.assertEqual(project["scripts"]["weavon-grounding"], "weavon_grounding.cli:main")
        self.assertEqual(project["license"], "MIT OR Apache-2.0")
        self.assertIn("weavon-grounding synth", (HERE / "README.md").read_text())

    def test_seed_and_profiles(self):
        for profile in ("invoice", "contract", "report"):
            with self.subTest(profile=profile):
                a = self.synth("one", profile, n="2")
                b = self.synth("two", profile, n="2")
                c = self.synth("other", profile, seed="43")
                self.check_pdf(a.read_bytes())
                self.assertNotEqual(a.read_bytes(), a.with_name(f"{profile}-0002.pdf").read_bytes())
                for suffix in (".pdf", ".json", ".jsonl"):
                    self.assertEqual(a.with_suffix(suffix).read_bytes(), b.with_suffix(suffix).read_bytes())
                    self.assertNotEqual(a.with_suffix(suffix).read_bytes(), c.with_suffix(suffix).read_bytes())
                truth = json.loads(a.with_suffix(".json").read_bytes())
                labels = jsonl(a.with_suffix(".jsonl"))
                self.assertTrue(truth["fields"])
                self.assertEqual([r["text"] for r in labels if "column" in r],
                                 [v for row in truth["tables"][0]["headers"] + truth["tables"][0]["rows"]
                                  for v in row])
                if self.binary:
                    extracted = json.loads(subprocess.check_output([self.binary, "extract", a, "-t", "json"]))
                    for value in truth["fields"].values():
                        self.assertIn(value, extracted["markdown"])
                    table = extracted["tables"][0]
                    self.assertEqual(table["headers"] + table["rows"],
                                     truth["tables"][0]["headers"] + truth["tables"][0]["rows"])

    def test_crop_bounds_revision_and_margin(self):
        path = self.synth()
        label = path.with_suffix(".jsonl")
        query = ["locate", label, "--source", path]
        png = self.root / "crop.png"
        crop = ["--render", "png", "--out", png]
        meta = json.loads(self.cli(*query, "--id", "title", *crop, "--margin", "0", portable=True))
        self.assertEqual(self.check_png(png.read_bytes()), (476, 52))
        self.cli(*query, "--locator", meta["locator"], *crop, "--margin", "5")
        self.assertEqual(self.check_png(png.read_bytes()), (496, 72))
        self.cli(*query, "--locator", meta["locator"] + "0", fail=True)
        self.cli(*query, "--id", "unknown", fail=True)
        self.cli(*query, "--id", "title", *crop, "--margin", "-1", fail=True)
        data = jsonl(label)[0]
        label.write_text(json.dumps(dict(data, bbox=[55, 56, 291.6, 82])))
        self.cli(*query, "--id", "title", fail=True)
        del data["locator"]
        data.update(coord_origin="bottom-left", bbox=[54, 710, 291.6, 736])
        label.write_text(json.dumps(data))
        self.assertEqual(json.loads(self.cli(*query, "--id", "title"))["bbox"], meta["bbox"])
        for box in ([0, -1, 4, 5], [1, 2, 1, 3], [0, 0, 700, 1], [0, 1, 2, float("nan")]):
            label.write_text(json.dumps(dict(data, bbox=box)))
            self.cli(*query, "--id", "title", fail=True)
        label.write_text(json.dumps(data))
        path.write_bytes(self.synth("new", seed="8").read_bytes())
        self.cli(*query, "--locator", meta["locator"], fail=True)

    def pipeline(self, path, chunks, key):
        png = self.root / "sample.png"
        source = [chunks, "--source", path]
        meta = json.loads(self.cli("locate", *source, "--id", key, "--render", "png", "-o", png))
        self.check_png(png.read_bytes())
        self.assertEqual(meta["id"], key)
        self.assertIn("#p1", meta["address"])
        self.assertEqual(meta["page"], 1)
        if key == "0":
            address = [*source, "--locator", meta["address"]]
            self.cli("locate", *address, fail=True)
            self.cli("locate", *address, "--expect-sha256", "a" * 64, fail=True)
            self.assertEqual(json.loads(self.cli("locate", *address, "--expect-sha256",
                                                 meta["source_sha256"])), meta)
        query = [*source, "--locator", meta["locator"]]
        html = self.root / "overlay.html"
        self.cli("overlay", *query, "-o", html)
        report = Report(html.read_text())
        self.assertEqual(report.tags("article")[0]["data-locator"], meta["locator"])
        self.assertEqual(json.loads(report.tags("article")[0]["data-bbox"]), meta["bbox"])
        self.assertIn("width:", report.tags("mark")[0]["style"])
        self.check_png(base64.b64decode(report.tags("img")[0]["src"].split(",")[1], validate=True))
        pdf = self.root / "marked.pdf"
        self.cli("overlay", *query, "-o", pdf)
        data = pdf.read_bytes()
        self.check_pdf(data)
        self.assertIn(b"/Subtype /Image", data)
        self.assertIn(b" re S", data)
        self.assertIn(meta["locator"][:70].encode(), data)
        queue = self.root / "review.jsonl"
        self.cli("queue", *source, "-o", queue)
        self.assertIn(key, [r["id"] for r in jsonl(queue)])
        self.assertEqual(len(Report(queue.with_suffix(".html").read_text()).tags("tr")), len(jsonl(queue)) + 1)
        for suffix in (".arrow", ".parquet"):
            out = self.root / ("export" + suffix)
            self.cli("export", *source, "-o", out)
            rows = decode(out.read_bytes())
            self.assertIn(meta["locator"], [r["locator"] for r in rows])
            self.assertEqual([r["text"] for r in rows], [r.get("markdown", r.get("text")) for r in jsonl(chunks)])

    def test_pipeline(self):
        path = self.synth()
        self.pipeline(path, path.with_suffix(".jsonl"), "title")
        if self.binary:
            chunks = self.root / "chunks.jsonl"
            chunks.write_bytes(subprocess.check_output([self.binary, "chunk", path]))
            self.assertEqual(chunks.read_bytes(),
                             subprocess.check_output([self.binary, "extract", path, "-t", "chunks"]))
            self.pipeline(path, chunks, "0")
            raw = self.root / "tables.json"
            raw.write_bytes(subprocess.check_output([self.binary, "extract", path, "-t", "json"]))
            for suffix in (".arrows", ".parquet"):
                out = self.root / ("tables" + suffix)
                self.cli("export", raw, "--mode", "tables", "-o", out)
                self.assertIn(["Binder", "36", "USD 96"], decode(out.read_bytes())[0]["rows"])

    def test_flow_and_slides(self):
        md = self.root / "a#b%.md"
        md.write_text("# One\n\nNorth\n\n# Two\n\nSouth\n")
        chunks = self.root / "chunks.jsonl"
        chunks.write_text('{"index":1,"markdown":"# Two\\n\\nSouth","block_start":2}\n')
        png = self.root / "context.png"
        query = ["locate", chunks, "--id", "1", "--render", "png", "-o", png, "--source"]
        meta = json.loads(self.cli(*query, md, portable=True))
        self.assertTrue(meta["address"].endswith("a%23b%25.md#b3"))
        self.check_png(png.read_bytes())
        if self.binary:
            for suffix in (".md", ".html", ".docx", ".pptx"):
                source = md.with_suffix(suffix)
                if source != md:
                    subprocess.run([self.binary, md, "-o", source], check=True)
                if suffix == ".pptx":
                    out = self.root / "slides.jsonl"
                    self.cli("export", source, "--mode", "slides", "-o", out)
                    self.assertEqual([(r["page"], r["text"]) for r in jsonl(out)],
                                     [(1, "One\n\nNorth"), (2, "Two\n\nSouth")])
                else:
                    chunks.write_bytes(subprocess.check_output([self.binary, "chunk", source]))
                    self.assertEqual(json.loads(self.cli(*query, source))["id"], "1")
                    self.check_png(png.read_bytes())

    def test_missing_chunk_and_conflicting_outputs(self):
        source = self.root / "note.md"
        source.write_text("Real text")
        path = self.root / "queue.html"
        path.write_text('{"index":0,"markdown":"Unrelated text"}')
        self.cli("locate", path, "--source", source, "--id", "0", portable=True, fail=True)
        self.cli("queue", path, "-o", "queue.jsonl", fail=True)
        self.assertEqual(json.loads(path.read_bytes())["markdown"], "Unrelated text")

    def test_review_order_and_escaping(self):
        rows = normalize([dict(text="<script>", confidence=0.6, reason=reason) for reason in ("Z", "A")]
                         + [dict(text="ok", confidence=0.9), dict(text="uncertain")])
        queue, html = review(rows, 0.9)
        self.assertEqual([r["id"] for r in queue], ["3", "1", "0"])
        self.assertNotIn("<script>", html)
        self.assertIn("&lt;script&gt;", html)
        self.assertLess(html.index(">A<"), html.index(">Z<"))
        with self.assertRaises(ValueError):
            review([dict(text="bad", confidence=2)], 0.8)

    def test_document_spans_and_hook(self):
        rows = normalize([dict(markdown="café, one", block_start=0, block_end=2),
                          dict(markdown="one two", block_start=1, block_end=3)])
        document, enriched = enrich(rows, embed=lambda doc, spans: [[a, b] for a, b in spans])
        self.assertEqual(document, "café, one two")
        self.assertEqual([r["embedding"] for r in enriched], [[0, 3], [2, 4]])
        self.assertEqual(enriched[1]["char_start"], 6)
        for r in enriched:
            self.assertEqual(document[r["char_start"]:r["char_end"]], r["text"])
        hook = self.root / "hook.py"
        hook.write_text("import json, sys\nreq = json.load(sys.stdin)\nprint(json.dumps(req['spans']))\n")
        _, result = enrich(rows, "First café, one two", shlex.join([sys.executable, str(hook)]))
        self.assertEqual(result[1]["embedding"], [3, 5])
        with self.assertRaises(ValueError):
            enrich(rows, "other")
        with self.assertRaises(ValueError):
            enrich(rows, embed=lambda doc, spans: [[1.0]])

    def test_helpers(self):
        file = self.root / "data.json"
        file.write_text(json.dumps(dict(markdown="duplicate", tables=[
            dict(headers=[["Part"]], rows=[["Wheel"]], sheet="Parts")])))
        sheet = records(file, "sheets")
        self.assertEqual([r["text"] for r in sheet], ["Part\nWheel"])
        self.assertNotIn("duplicate", str(sheet))
        self.assertEqual(json.dumps(sheet).count("Wheel"), 1)
        file.write_text(json.dumps(dict(markdown='![Diagram](pic.png "Flow")')))
        self.assertEqual(records(file, "images")[0]["uri"], "pic.png")
        self.assertEqual(records(file, "figures")[0]["text"], "Flow")
        file.write_text("Subject: Sample\nReferences: <root>\n\nAnswer\nOn Monday Bob wrote:\n> Question")
        messages = records(file, "thread")
        self.assertEqual([r["text"] for r in messages], ["Answer", "Question"])
        self.assertEqual([r["thread"] for r in messages], ["<root>", "<root>"])
