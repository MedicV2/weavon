#!/usr/bin/env python3
"""OCR character error rate (CER) and runtime benchmark for `weavon-ocr`."""

from __future__ import annotations

import argparse
import json
import math
import operator
import os
import random
import re
import shlex
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unicodedata
import zlib
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

HERE = Path(__file__).resolve().parent
CORPUS = HERE / "corpus.json"

LANGS = ("en", "zh-Hans", "zh-Hant", "ja", "ko")
WRAP_AT_ANY_CHAR = {"zh-Hans", "zh-Hant", "ja"}

BODY_UNIT = 4
CELL_W = 6
CELL_H = 12
LINE_GAP = 6
PARAGRAPH_GAP = 12
MARGIN = 10
LINE_CELLS = 40

PAPER = 255
INK = 0
SKEW_MIN_DEG = 0.5
SKEW_MAX_DEG = 3.0
BLUR_SIGMA = 1.0
DEGRADED_INK = 70
DEGRADED_PAPER = 190
NOISE_SIGMA = 12.0
SALT_PEPPER_SHARE = 0.002

IMAGE_SUFFIXES = (".png", ".pgm", ".ppm", ".jpg", ".jpeg", ".pdf")
DEFAULT_TIMEOUT_S = 300.0
REPORT_SCHEMA = "weavon-ocr-bench/1"


class InputError(Exception):
    pass


class InvalidOutput(Exception):
    pass


@dataclass(frozen=True)
class Gray:
    width: int
    height: int
    pixels: bytes


@dataclass(frozen=True)
class Page:
    name: str
    lang: str
    condition: str
    image: Path
    truth: str


@dataclass(frozen=True)
class Backend:
    name: str
    argv: tuple[str, ...]


@dataclass(frozen=True)
class Run:
    text: str | None
    error: str | None
    wall_s: float
    maxrss_bytes: int


def code_word(p: int) -> int:
    check = (p ^ (p >> 4) ^ (p >> 8) ^ (p >> 12) ^ 0xA) & 0xF
    return p | (check << 16)


def wrap(text: str, lang: str) -> list[str]:
    if lang in WRAP_AT_ANY_CHAR:
        return [text[i : i + LINE_CELLS] for i in range(0, len(text), LINE_CELLS)]
    lines: list[str] = []
    line = ""
    for word in text.split(" "):
        candidate = f"{line} {word}" if line else word
        if len(candidate) <= LINE_CELLS or not line:
            line = candidate
        else:
            lines.append(line)
            line = word
    lines.append(line)
    return lines


def render_page(paragraphs: list[str], lang: str, codes: dict[str, int], u: int = BODY_UNIT) -> Gray:
    blocks = [wrap(paragraph, lang) for paragraph in paragraphs]
    lines = sum(len(block) for block in blocks)
    width = (2 * MARGIN + LINE_CELLS * CELL_W) * u
    height = (2 * MARGIN + lines * CELL_H + (lines - 1) * LINE_GAP + (len(blocks) - 1) * PARAGRAPH_GAP) * u
    pixels = bytearray([PAPER]) * (width * height)

    def fill(x0: int, y0: int, x1: int, y1: int) -> None:
        for y in range(y0 * u, y1 * u):
            row = y * width
            pixels[row + x0 * u : row + x1 * u] = bytes([INK]) * ((x1 - x0) * u)

    top = MARGIN
    for block in blocks:
        for line in block:
            for column, char in enumerate(line):
                if char == " ":
                    continue
                left = MARGIN + column * CELL_W
                fill(left, top, left + 1, top + CELL_H)
                word = code_word(codes[char])
                for bit in range(20):
                    if word >> bit & 1:
                        c, r = divmod(bit, 5)
                        fill(left + 1 + c, top + 1 + 2 * r, left + 2 + c, top + 3 + 2 * r)
            top += CELL_H + LINE_GAP
        top += PARAGRAPH_GAP
    return Gray(width, height, bytes(pixels))


def rotate(image: Gray, degrees: float) -> list[float]:
    w, h = image.width, image.height
    pw = w + 2
    padded = bytearray([PAPER]) * (pw * (h + 2))
    for y in range(h):
        padded[(y + 1) * pw + 1 : (y + 1) * pw + 1 + w] = image.pixels[y * w : (y + 1) * w]
    cos_a, sin_a = math.cos(math.radians(degrees)), math.sin(math.radians(degrees))
    cx, cy = (w - 1) / 2, (h - 1) / 2
    out = [float(PAPER)] * (w * h)
    for y in range(h):
        dy = y - cy
        base_x, base_y = sin_a * dy + cx, cos_a * dy + cy
        for x in range(w):
            dx = x - cx
            sx, sy = cos_a * dx + base_x, -sin_a * dx + base_y
            x0, y0 = math.floor(sx), math.floor(sy)
            if x0 < -1 or y0 < -1 or x0 >= w or y0 >= h:
                continue
            fx, fy = sx - x0, sy - y0
            i = (y0 + 1) * pw + x0 + 1
            top = padded[i] + (padded[i + 1] - padded[i]) * fx
            bottom = padded[i + pw] + (padded[i + pw + 1] - padded[i + pw]) * fx
            out[y * w + x] = top + (bottom - top) * fy
    return out


def blur(values: list[float], w: int, h: int, sigma: float) -> list[float]:
    radius = math.ceil(3 * sigma)
    raw = [math.exp(-(d * d) / (2 * sigma * sigma)) for d in range(-radius, radius + 1)]
    kernel = [k / sum(raw) for k in raw]

    def convolve(taps: list[list[float]]) -> list[float]:
        return [sum(map(operator.mul, kernel, column)) for column in zip(*taps)]

    rows = []
    for y in range(h):
        row = values[y * w : (y + 1) * w]
        padded = [row[0]] * radius + row + [row[-1]] * radius
        rows.append(convolve([padded[d : d + w] for d in range(2 * radius + 1)]))
    out: list[float] = []
    for y in range(h):
        out.extend(convolve([rows[min(max(y + d, 0), h - 1)] for d in range(-radius, radius + 1)]))
    return out


def degrade(image: Gray, rng: random.Random) -> Gray:
    angle = rng.uniform(SKEW_MIN_DEG, SKEW_MAX_DEG) * rng.choice((-1, 1))
    values = rotate(image, angle)
    values = blur(values, image.width, image.height, BLUR_SIGMA)
    scale = (DEGRADED_PAPER - DEGRADED_INK) / 255
    pixels = bytearray(image.width * image.height)
    for i, v in enumerate(values):
        noisy = DEGRADED_INK + v * scale + rng.gauss(0.0, NOISE_SIGMA)
        pixels[i] = min(255, max(0, round(noisy)))
    for _ in range(round(SALT_PEPPER_SHARE * len(pixels))):
        index = int(rng.random() * len(pixels))
        pixels[index] = 0 if rng.random() < 0.5 else 255
    return Gray(image.width, image.height, bytes(pixels))


CONDITIONS: dict[str, tuple[float, Callable[[Gray, random.Random], Gray] | None]] = {
    "clean": (0.01, None),
    "degraded": (0.03, degrade),
}


def encode_png(image: Gray) -> bytes:
    """An 8-bit gray PNG with filter type 0 on each row."""

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    w = image.width
    raw = b"".join(b"\x00" + image.pixels[y * w : (y + 1) * w] for y in range(image.height))
    header = struct.pack(">IIBBBBB", image.width, image.height, 8, 0, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def load_corpus(path: Path = CORPUS) -> dict[str, list[str]]:
    return json.loads(path.read_text(encoding="utf-8"))


def generate(work: Path, corpus: dict[str, list[str]]) -> Path:
    work.mkdir(parents=True, exist_ok=True)
    chars = sorted({char for paragraphs in corpus.values() for text in paragraphs for char in text} - {" "})
    (work / "dict.txt").write_text("".join(f"{char}\n" for char in chars), encoding="utf-8")
    codes = {char: p for p, char in enumerate(chars)}
    manifest = {}
    for lang, paragraphs in corpus.items():
        clean = render_page(paragraphs, lang, codes)
        for condition, (_, transform) in CONDITIONS.items():
            name = f"{lang}-{condition}"
            seed = zlib.crc32(name.encode("utf-8"))
            image = transform(clean, random.Random(seed)) if transform else clean
            (work / f"{name}.png").write_bytes(encode_png(image))
            (work / f"{name}.txt").write_text("\n".join(paragraphs) + "\n", encoding="utf-8")
            manifest[name] = {"lang": lang, "condition": condition}
    (work / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return work


def load_pages(folder: Path) -> list[Page]:
    try:
        manifest = json.loads((folder / "manifest.json").read_text(encoding="utf-8"))
    except (OSError, ValueError) as err:
        raise InputError(f"cannot read {folder / 'manifest.json'}: {err}") from err
    if not isinstance(manifest, dict) or not manifest:
        raise InputError("manifest.json must be a non-empty JSON object")
    pages = []
    for name, entry in manifest.items():
        if Path(name).name != name or name.startswith("."):
            raise InputError(f"page name {name!r} must be a plain file name")
        if not isinstance(entry, dict) or entry.get("lang") not in LANGS or entry.get("condition") not in CONDITIONS:
            raise InputError(f"page {name}: lang must be one of {list(LANGS)}, condition one of {list(CONDITIONS)}")
        images = [folder / f"{name}{suffix}" for suffix in IMAGE_SUFFIXES if (folder / f"{name}{suffix}").is_file()]
        if not images:
            raise InputError(f"page {name}: no image file {name}{{{','.join(IMAGE_SUFFIXES)}}}")
        try:
            truth = (folder / f"{name}.txt").read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as err:
            raise InputError(f"page {name}: cannot read ground truth {name}.txt: {err}") from err
        if not normalize(truth):
            raise InputError(f"page {name}: ground truth {name}.txt is empty")
        pages.append(Page(name, entry["lang"], entry["condition"], images[0], truth))
    return pages


def inline_text(node: object) -> str:
    if isinstance(node, list):
        return "".join(inline_text(item) for item in node)
    if not isinstance(node, dict):
        return ""
    kind = node.get("t")
    if kind == "Str":
        return node["c"]
    if kind in ("Space", "SoftBreak", "LineBreak"):
        return " "
    return inline_text(node.get("c"))


def blocks_text(blocks: list) -> str:
    return "\n".join(block_text(block) for block in blocks)


def block_text(block: dict) -> str:
    kind = block["t"]
    if kind in ("Para", "Plain"):
        return inline_text(block["c"])
    if kind == "Header":
        return inline_text(block["c"][2])
    if kind == "Div":
        return blocks_text(block["c"][1])
    if kind == "Table":
        _, _, _, head, bodies, foot = block["c"]
        rows = head[1] + [row for body in bodies for row in body[2] + body[3]] + foot[1]
        return "\n".join(" ".join(blocks_text(cell[4]) for cell in row[1]) for row in rows)
    raise InvalidOutput(f"unexpected block {kind}")


def document_text(raw: bytes) -> str:
    try:
        doc = json.loads(raw.decode("utf-8"))
        if not isinstance(doc.get("pandoc-api-version"), list) or not isinstance(doc.get("blocks"), list):
            raise InvalidOutput("no pandoc-api-version or blocks")
        return blocks_text(doc["blocks"])
    except (ValueError, AttributeError, KeyError, IndexError, TypeError) as err:
        raise InvalidOutput(f"{type(err).__name__}: {err}") from err


def normalize(text: str) -> str:
    return re.sub(r"\s+", " ", unicodedata.normalize("NFC", text)).strip()


def levenshtein(a: str, b: str) -> int:
    if len(a) < len(b):
        a, b = b, a
    previous = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        current = [i]
        for j, cb in enumerate(b, 1):
            current.append(min(previous[j] + 1, current[j - 1] + 1, previous[j - 1] + (ca != cb)))
        previous = current
    return previous[-1]


def run_once(argv: tuple[str, ...], image: Path, timeout_s: float) -> Run:
    with open(image, "rb") as stdin, tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        start = time.perf_counter()
        try:
            proc = subprocess.Popen(argv, stdin=stdin, stdout=out, stderr=err)
        except OSError as error:
            return Run(None, f"cannot start: {error}", 0.0, 0)
        timed_out = threading.Event()

        def kill() -> None:
            timed_out.set()
            proc.kill()

        timer = threading.Timer(timeout_s, kill)
        timer.start()
        try:
            _, status, usage = os.wait4(proc.pid, 0)
        finally:
            timer.cancel()
        wall_s = time.perf_counter() - start
        # os.wait4 reaps the child, so Popen must not wait for it again.
        proc.returncode = os.waitstatus_to_exitcode(status)
        maxrss = usage.ru_maxrss if sys.platform == "darwin" else usage.ru_maxrss * 1024
        if timed_out.is_set():
            return Run(None, f"timeout after {timeout_s:g} s", wall_s, maxrss)
        if proc.returncode != 0:
            err.seek(0)
            tail = err.read().decode("utf-8", "replace").strip().splitlines()[-1:]
            return Run(None, f"exit {proc.returncode}" + (f": {tail[0]}" if tail else ""), wall_s, maxrss)
        out.seek(0)
        try:
            return Run(document_text(out.read()), None, wall_s, maxrss)
        except InvalidOutput as error:
            return Run(None, f"invalid Pandoc JSON: {error}", wall_s, maxrss)


def spread(values: list[float]) -> dict[str, float]:
    return {"median": statistics.median(values), "min": min(values), "max": max(values)}


def page_record(page: Page, runs: list[Run]) -> dict:
    reference = normalize(page.truth)
    errors = [run.error for run in runs if run.error]
    distance = len(reference) if errors else max(levenshtein(normalize(run.text), reference) for run in runs)
    return {
        "page": page.name,
        "lang": page.lang,
        "condition": page.condition,
        "ok": not errors,
        "errors": errors,
        "distance": distance,
        "ref_chars": len(reference),
        "cer": distance / len(reference),
        "wall_s": {**spread([run.wall_s for run in runs]), "runs": [run.wall_s for run in runs]},
        "maxrss_bytes": spread([run.maxrss_bytes for run in runs]),
    }


def gate(records: list[dict], condition: str, **key: str) -> dict:
    distance = sum(record["distance"] for record in records)
    ref_chars = sum(record["ref_chars"] for record in records)
    limit = CONDITIONS[condition][0]
    value = distance / ref_chars
    return {
        **key,
        "condition": condition,
        "pages": len(records),
        "distance": distance,
        "ref_chars": ref_chars,
        "cer": value,
        "limit": limit,
        "pass": value < limit and all(record["ok"] for record in records),
    }


def evaluate(backends: list[Backend], records: dict[str, list[dict]]) -> dict:
    report: dict = {"schema": REPORT_SCHEMA, "backends": {}}
    for backend in backends:
        pages = records[backend.name]
        groups = sorted({(record["lang"], record["condition"]) for record in pages})
        per_lang = [
            gate([r for r in pages if (r["lang"], r["condition"]) == (lang, condition)], condition, lang=lang)
            for lang, condition in groups
        ]
        pooled = [
            gate([r for r in pages if r["condition"] == condition], condition)
            for condition in CONDITIONS
            if any(r["condition"] == condition for r in pages)
        ]
        report["backends"][backend.name] = {
            "command": list(backend.argv),
            "pass": all(g["pass"] for g in per_lang + pooled),
            "median_page_wall_s": statistics.median(r["wall_s"]["median"] for r in pages),
            "gates": per_lang,
            "pooled": pooled,
            "pages": pages,
        }
    passing = [name for name, result in report["backends"].items() if result["pass"]]
    report["passing"] = passing
    report["fastest"] = min(passing, key=lambda name: report["backends"][name]["median_page_wall_s"], default=None)
    return report


def print_table(report: dict) -> None:
    print(f"{'backend':<12} {'lang':<8} {'condition':<9} {'CER':>7} {'gate':<4} {'median ms':>9} {'range ms':>15} {'peak MiB':>8}")
    for name, result in report["backends"].items():
        for g in result["gates"]:
            pages = [r for r in result["pages"] if (r["lang"], r["condition"]) == (g["lang"], g["condition"])]
            wall = [t for r in pages for t in r["wall_s"]["runs"]]
            rss = max(r["maxrss_bytes"]["max"] for r in pages) / 2**20
            span = f"{min(wall) * 1e3:.1f}-{max(wall) * 1e3:.1f}"
            print(
                f"{name:<12} {g['lang']:<8} {g['condition']:<9} {g['cer']:>7.4f} {'pass' if g['pass'] else 'FAIL':<4}"
                f" {statistics.median(wall) * 1e3:>9.1f} {span:>15} {rss:>8.1f}"
            )
        for g in result["pooled"]:
            print(f"{name:<12} {'pooled':<8} {g['condition']:<9} {g['cer']:>7.4f} {'pass' if g['pass'] else 'FAIL':<4}")
        for record in result["pages"]:
            for error in dict.fromkeys(record["errors"]):
                print(f"{name}: {record['page']}: {error}")
    passing = ", ".join(report["passing"]) or "none"
    print(f"passing backends: {passing}")
    if report["fastest"]:
        fastest = report["backends"][report["fastest"]]["median_page_wall_s"]
        print(f"fastest passing backend: {report['fastest']} (median page time {fastest * 1e3:.1f} ms)")


def parse_backends(specs: list[str], reserved: list[str]) -> list[Backend]:
    backends: list[Backend] = []
    for spec in specs:
        name, sep, command = spec.partition("=")
        argv = tuple(shlex.split(command)) if sep else ()
        if not name or not argv:
            raise InputError(f"--backend {spec!r}: use NAME=COMMAND")
        backends.append(Backend(name, argv))
    names = reserved + [backend.name for backend in backends]
    duplicates = sorted({name for name in names if names.count(name) > 1})
    if duplicates:
        raise InputError(f"two backends have the name {', '.join(duplicates)}")
    return backends


def work_dir(arg: str | None) -> Path:
    return Path(arg) if arg else Path(tempfile.mkdtemp(prefix="weavon-ocr-bench-"))


def command_generate(args: argparse.Namespace) -> int:
    print(f"wrote the pages to {generate(work_dir(args.work), load_corpus())}")
    return 0


def command_run(args: argparse.Namespace) -> int:
    if args.runs < 1:
        raise InputError("--runs must be 1 or more")
    backends = parse_backends(args.backend, ["reference"] if args.bin else [])
    if not backends and not args.bin:
        raise InputError("name at least one backend with --bin or --backend")
    folder = Path(args.fixtures) if args.fixtures else generate(work_dir(args.work), load_corpus())
    pages = load_pages(folder)
    if args.bin:
        dictionary = folder / "dict.txt"
        if not dictionary.is_file():
            raise InputError(f"--bin needs the dictionary {dictionary}")
        backends.insert(0, Backend("reference", (args.bin, "--runtime", "reference", "--dict", str(dictionary))))
    records = {
        backend.name: [
            page_record(page, [run_once(backend.argv, page.image, args.timeout) for _ in range(args.runs)])
            for page in pages
        ]
        for backend in backends
    }
    report = {**evaluate(backends, records), "pages_dir": str(folder), "runs": args.runs}
    print_table(report)
    if args.out:
        Path(args.out).write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return 0 if all(result["pass"] for result in report["backends"].values()) else 1


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    gen = commands.add_parser("generate", help="write the synthetic pages")
    gen.add_argument("--work", help="output folder (default: a new temporary folder)")
    gen.set_defaults(func=command_generate)
    run = commands.add_parser("run", help="run the backends and check the gates")
    run.add_argument("--bin", help="path of weavon-ocr; adds the backend 'reference'")
    run.add_argument("--backend", action="append", default=[], metavar="NAME=COMMAND", help="add a backend")
    run.add_argument("--fixtures", help="folder of external pages with manifest.json")
    run.add_argument("--work", help="folder for the generated pages (default: a new temporary folder)")
    run.add_argument("--runs", type=int, default=3, help="runs of each page (default: 3)")
    run.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT_S, help="seconds for one run")
    run.add_argument("--out", help="write the full JSON report to this file")
    run.set_defaults(func=command_run)
    args = parser.parse_args(argv)
    try:
        return args.func(args)
    except InputError as err:
        print(f"bench_ocr: {err}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
