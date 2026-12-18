import base64
from dataclasses import dataclass
from html import escape
import json
import math
import os
from pathlib import Path
import re
import shutil
import tempfile
import textwrap
from xml.etree import ElementTree

from . import bitmap_text, pdf, synth
from .records import bind, dumps, escaped_path, run, weavon


@dataclass(frozen=True)
class Region:
    page: int
    width: float
    height: float
    box: tuple
    view: str

    def __post_init__(self):
        if type(self.page) is not int or self.page < 1:
            raise ValueError("Invalid page number.")
        values = (self.width, self.height, *self.box)
        if len(self.box) != 4 or not all(type(v) in (int, float) and math.isfinite(v) for v in values):
            raise ValueError("Invalid bounding box.")
        x, y, right, bottom = self.box
        if not (0 <= x < right <= self.width and 0 <= y < bottom <= self.height):
            raise ValueError("The bounding box is empty or outside the page.")

    def crop(self, image, margin):
        if not math.isfinite(margin) or margin < 0:
            raise ValueError("Use a nonnegative margin.")
        x, y, right, bottom = self.box
        sx, sy = image.width / self.width, image.height / self.height
        return image.crop((math.floor(max(0, x - margin) * sx),
                           math.floor(max(0, y - margin) * sy),
                           min(image.width, math.ceil(min(self.width, right + margin) * sx)),
                           min(image.height, math.ceil(min(self.height, bottom + margin) * sy))))


def supplied(row, view):
    box = row["bbox"]
    if not isinstance(box, list):
        raise ValueError("Expected four coordinates.")
    region = Region(row["page"], row["page_width"], row["page_height"], tuple(box), view)
    if row.get("coord_origin") == "bottom-left":
        x, y, r, b = region.box
        h = region.height
        return Region(region.page, region.width, h, (x, h - b, r, h - y), view)
    if row.get("coord_origin") != "top-left":
        raise ValueError("Specify top-left or bottom-left for coord_origin.")
    return region


def words(value):
    return re.findall(r"[^\W_]+", value.casefold())


def page_words(path):
    output = run(["pdftotext", "-cropbox", "-bbox", path, "-"])
    for i, page in enumerate(ElementTree.fromstring(output).findall(".//{*}page"), 1):
        yield i, float(page.get("width")), float(page.get("height")), [
            (token, tuple(float(node.get(k)) for k in ("xMin", "yMin", "xMax", "yMax")))
            for node in page.findall(".//{*}word") for token in words(node.text or "")
        ]


def raster(path, region):
    page = str(region.page)
    ppm = run(["pdftoppm", "-cropbox", "-f", page, "-l", page, "-singlefile",
               "-r", "144", "-W", "4096", "-H", "4096", path])
    header = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", ppm)
    if not header:
        raise ValueError("The renderer did not return RGB pixels.")
    w, h = map(int, header.groups())
    data = ppm[header.end():]
    if len(data) != w * h * 3 or abs(w - 2 * region.width) > 1 or abs(h - 2 * region.height) > 1:
        raise ValueError("Page dimensions differ from the source or exceed 2048 points.")
    return pdf.Raster(w, h, data)


def match_regions(rows, pages, view):
    positions = []
    tokens = []
    for page, width, height, items in pages:
        for token, box in items:
            tokens.append(token)
            positions.append((page, width, height, box))
    cursor = 0
    for row in rows:
        if "bbox" in row:
            yield [supplied(row, view)]
            continue
        needle = words(row["text"])
        if not needle:
            yield []
            continue
        start = next((i for i in range(cursor, len(tokens))
                      if tokens[i] == needle[0] and tokens[i:i + len(needle)] == needle
                      and row.get("page", positions[i][0]) == positions[i][0]), None)
        if start is None:
            yield []
            continue
        cursor = start + 1
        boxes = {}
        for page, width, height, box in positions[start:start + len(needle)]:
            boxes.setdefault((page, width, height), []).append(box)
        regions = []
        for (page, width, height), rects in boxes.items():
            x, y, right, bottom = zip(*rects)
            regions.append(Region(page, width, height, (min(x), min(y), max(right), max(bottom)), view))
        yield regions


def text_pages(row):
    lines = [part for line in row["text"].splitlines() for part in textwrap.wrap(line, 70)]
    for i in range(0, len(lines), 42):
        group = lines[i:i + 42]
        area = Region(i // 42 + 1, 612, 792, (48, 42, 564, 42 + 16 * len(group)), "Text context")
        yield area, bitmap_text.render((50, 44 + 16 * j, 12, line) for j, line in enumerate(group))


def portable_sample(source):
    with source.open("rb") as file:
        match = re.search(rb"\n%weavon (invoice|contract|report) (-?\d+) (\d+)\n", file.read(256))
    if match is None:
        return None
    data, truth = synth.sample(match[1].decode(), int(match[2]), int(match[3]))
    if data != source.read_bytes():
        raise ValueError("The synthetic PDF differs from its labels.")
    return truth["labels"]


def source_text(source):
    if not os.getenv("WEAVON_BIN") and not shutil.which("weavon"):
        return source.read_text(encoding="utf-8")
    chunks = weavon("chunk", source)
    return "\n".join(json.loads(line)["markdown"] for line in chunks.splitlines())


def previews(rows, source, key=None, locator=None, expected=None):
    source = source.resolve()
    with tempfile.TemporaryDirectory() as folder:
        fixed = source.suffix.lower() == ".pdf"
        path = source
        view = "Source page" if fixed else "Rendered page"
        labels = None
        if shutil.which("pdftoppm") and shutil.which("pdftotext"):
            if not fixed:
                path = Path(folder) / "context.pdf"
                weavon("--sandbox", source, "--pdf-engine=embedded", "-o", path)
            pages = page_words(path) if any("bbox" not in r for r in rows) else []
        else:
            labels = portable_sample(source)
            view = "Synthetic layout" if labels else "Text context"
            pages = [(1, 612, 792, [(token, label["bbox"]) for label in labels or []
                                    for token in words(label["text"])])]
            if not labels and any("bbox" in r for r in rows):
                raise ValueError("Install pdftoppm and pdftotext to crop this document.")
        regions = list(match_regions(rows, pages, view))
        for row, areas in zip(rows, regions):
            if fixed and areas and not row["address"]:
                row["address"] = (f"{escaped_path(source)}#p{areas[0].page}/"
                                  f"b{row.get('block_start', 0) + 1}")
        bind(rows, source)
        if expected is not None and expected != rows[0]["source_sha256"]:
            raise ValueError("The source revision has changed.")
        selected = list(zip(rows, regions))
        if key is not None:
            selected = [(r, a) for r, a in selected if r["id"] == key]
        elif locator is not None:
            field = "address" if "#" in locator else "locator"
            if field == "address" and not expected:
                raise ValueError("Supply --expect-sha256 with a positional address.")
            selected = [(r, a) for r, a in selected if r[field] == locator]
            if len(selected) > 1:
                raise ValueError("Several chunks share the address. Select one by ID.")
        if not selected:
            raise ValueError("Unknown chunk ID or stale locator.")

        previous = None
        extracted = None
        for row, areas in selected:
            if not areas:
                if extracted is None:
                    extracted = " " + " ".join(words(source_text(source))) + " "
                excerpt = " ".join(words(row["text"]))
                if excerpt and f" {excerpt} " not in extracted:
                    raise ValueError(f"Chunk {row['id']} does not match the source.")
                for area, preview in text_pages(row):
                    yield row, area, preview
                continue
            for area in areas:
                identity = area.page, area.width, area.height
                if previous != identity:
                    if labels:
                        if identity != (1, 612, 792):
                            raise ValueError("The page differs from the synthetic document.")
                        image = bitmap_text.render((*label["bbox"][:2], label["size"], label["text"])
                                               for label in labels)
                    else:
                        image = raster(path, area)
                    previous = identity
                yield row, area, image


def metadata(row, area):
    return dict(id=row["id"], address=row["address"], locator=row["locator"],
                source_sha256=row["source_sha256"], view=area.view,
                page=area.page, bbox=area.box, page_width=area.width, page_height=area.height,
                coord_origin="top-left")


def overlay(items, suffix):
    pages = []
    articles = []
    html = ['<!doctype html><html lang="en"><meta charset="utf-8"><title>Citations</title>',
            '<style>body{font:16px system-ui;color:#142b41;background:#eff3f7;margin:2em auto;'
            'max-width:850px}article{background:white;padding:1em;margin:1em;overflow-wrap:anywhere}'
            'img{display:block;width:100cqi}figure{container-type:inline-size;position:relative;margin:0}mark{position:absolute;'
            'outline:2px solid #be5400;background:#ffbc0030}b{position:absolute;top:-1.6em;'
            'left:0;background:#883800;color:white;padding:.2em}code{font-size:12px}</style>',
            '<h1>Citations</h1>']
    for row, area, image in items:
        w, h = area.width, area.height
        x, y, right, bottom = area.box
        label = f"{row['id']}   {area.view} {area.page}   {dumps(area.box)}"
        if suffix == ".pdf":
            lines = [line for field in (label, row["address"], row["locator"])
                     for line in textwrap.wrap(field, 96, break_on_hyphens=False)]
            drawing = f"q {w} 0 0 {h} 0 0 cm /Im Do Q\n"
            drawing += f"0.9 0.3 0 RG 1.5 w {x} {h-bottom} {right-x} {bottom-y} re S\n"
            drawing += "0.12 0.2 0.3 rg\n"
            for i, line in enumerate(reversed(lines)):
                drawing += pdf.text(16, h + 10 + i * 12, 9, line)
            pages.append((max(w, 560), h + 20 + len(lines) * 12, drawing, image))
        else:
            pixels = base64.b64encode(image.png()).decode()
            style = (f"left:{100*x/w}%;top:{100*y/h}%;width:{100*(right-x)/w}%;"
                     f"height:{100*(bottom-y)/h}%")
            articles.append(f'<article data-address="{escape(row["address"])}" data-id="{escape(row["id"])}" '
                        f'data-locator="{escape(row["locator"])}" data-page="{area.page}" '
                        f'data-bbox="{dumps(area.box)}"><h2>{escape(label)}</h2>'
                        f'<p>{escape(row["address"])}</p><code>{escape(row["locator"])}</code>'
                        f'<figure><img alt="Page {area.page}" src="data:image/png;base64,{pixels}">'
                        f'<mark style="{style}"><b>{escape(row["id"])}</b></mark></figure>'
                        f'<p>{escape(row["text"])}</p></article>')
    if not pages and not articles:
        raise ValueError("No text or boxes to display.")
    return pdf.document(pages) if suffix == ".pdf" else "".join(html + articles) + "</html>"
