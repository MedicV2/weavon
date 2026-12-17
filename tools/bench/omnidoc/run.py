#!/usr/bin/env python3
"""Scores Weavon block records against OmniDocBench ground truth.

    python3 tools/bench/omnidoc/run.py --ground-truth DIR --predictions DIR [--out FILE]

`--ground-truth` is a folder of OmniDocBench JSON files. Each file holds one
page object or a list of page objects, each with `layout_dets` and
`page_info`. `--predictions` is a folder of NDJSON files that
`weavon_understand::NdjsonWriter` wrote. The file for a page has the name of
its `page_info.image_path` with the extension `.ndjson`. A page with no file
counts as a page with no blocks.

The runner compares four element types. The ground-truth categories are
`title`, the text categories in `TEXT_CATEGORIES`, `table` (from `html`) and
`equation_isolated` (from `latex`). Other categories, and each element with
`ignore` set, get no score. On the Weavon side, a heading is a title, and a
paragraph that holds only display math is an equation. Each list item, each
other paragraph, each code block and each caption is a text element.
Furniture gets no score.

For each element type of a page, the runner pairs elements one to one,
closest pair first. A pair needs a normalized edit distance of at most
`MATCH_LIMIT`. The distance is the Levenshtein distance divided by the
length of the longer text, after Unicode NFKC normalization and the removal
of whitespace. The table score compares the cells row by row. It is not TEDS
(tree edit distance similarity), the table score of the OmniDocBench paper.
An unpaired ground-truth element has distance 1. The reading-order distance
is the edit distance between the ground-truth order and the Weavon order of
the paired elements, divided by their count. A table and its caption have
one place in the Weavon order.

Each page gets one script from the characters of its ground truth. Hangul
gives KO, else kana gives JA, else Han gives ZH, else a Latin letter gives
EN, else the script is `other`. The JSON report gives the totals for all
pages and for each script. The exit code is 0 for a report and 2 for bad
input.
"""

from __future__ import annotations

import argparse
import dataclasses
import html.parser
import json
import pathlib
import sys
import unicodedata
from collections.abc import Iterable, Sequence

KINDS = ("text", "title", "table", "equation")
SCRIPTS = ("EN", "ZH", "JA", "KO", "other")
TEXT_CATEGORIES = frozenset(
    {
        "text_block",
        "figure_caption",
        "figure_footnote",
        "table_caption",
        "table_footnote",
        "equation_caption",
        "code_txt",
        "code_txt_caption",
        "reference",
    }
)
ELEMENT_TYPES = frozenset(
    {
        "heading",
        "paragraph",
        "bullet_list",
        "ordered_list",
        "table",
        "code_block",
        "figure",
        "running_header",
        "running_footer",
    }
)
MATCH_LIMIT = 0.7
SCHEMA_VERSION = 1
# The HTML table model limits colspan to 1000 and rowspan to 65534.
MAX_COLSPAN = 1000
MAX_ROWSPAN = 65534
MATH_DELIMITERS = (("$$", "$$"), ("\\[", "\\]"), ("\\(", "\\)"), ("$", "$"))


class InputError(Exception):
    """A ground-truth or prediction file that the runner cannot read."""


@dataclasses.dataclass(frozen=True)
class Element:
    kind: str
    key: str
    shape: tuple[int, int] | None = None


@dataclasses.dataclass(frozen=True)
class Truth:
    elements: list[Element]
    script: str


@dataclasses.dataclass
class KindTally:
    elements: int = 0
    matched: int = 0
    extra: int = 0
    distance: float = 0.0
    shape_matches: int = 0

    def report(self, kind: str) -> dict:
        report = {
            "elements": self.elements,
            "matched": self.matched,
            "extra": self.extra,
            "edit_distance": _mean(self.distance, self.elements),
        }
        if kind == "table":
            report["shape_match"] = _mean(self.shape_matches, self.elements)
        return report


@dataclasses.dataclass
class Tally:
    pages: int = 0
    kinds: dict[str, KindTally] = dataclasses.field(
        default_factory=lambda: {kind: KindTally() for kind in KINDS}
    )
    order_pages: int = 0
    order_distance: float = 0.0

    def add(self, other: Tally) -> None:
        self.pages += other.pages
        for kind, tally in other.kinds.items():
            total = self.kinds[kind]
            total.elements += tally.elements
            total.matched += tally.matched
            total.extra += tally.extra
            total.distance += tally.distance
            total.shape_matches += tally.shape_matches
        self.order_pages += other.order_pages
        self.order_distance += other.order_distance

    def report(self) -> dict:
        report: dict = {"pages": self.pages}
        for kind in KINDS:
            report[kind] = self.kinds[kind].report(kind)
        report["reading_order"] = {
            "pages": self.order_pages,
            "edit_distance": _mean(self.order_distance, self.order_pages),
        }
        return report


def _mean(total: float, count: int) -> float | None:
    return round(total / count, 6) if count else None


def edit_distance(a: Sequence, b: Sequence) -> int:
    """Gives the Levenshtein distance of two sequences.

    It uses the bit-vector method of Myers (1999) in the form of Hyyrö
    (2001), with one integer bit for each item of the shorter sequence.
    """
    if len(a) < len(b):
        a, b = b, a
    length = len(b)
    if length == 0:
        return len(a)
    positions: dict = {}
    for index, item in enumerate(b):
        positions[item] = positions.get(item, 0) | (1 << index)
    mask = (1 << length) - 1
    last = 1 << (length - 1)
    plus, minus, score = mask, 0, length
    for item in a:
        equal = positions.get(item, 0)
        vertical = equal | minus
        horizontal = (((equal & plus) + plus) ^ plus) | equal
        up = minus | (~(horizontal | plus) & mask)
        down = plus & horizontal
        if up & last:
            score += 1
        elif down & last:
            score -= 1
        up = ((up << 1) | 1) & mask
        down = (down << 1) & mask
        plus = down | (~(vertical | up) & mask)
        minus = up & vertical
    return score


def normalized_distance(a: Sequence, b: Sequence) -> float:
    longer = max(len(a), len(b))
    return edit_distance(a, b) / longer if longer else 0.0


def normalize_text(text: str) -> str:
    return "".join(unicodedata.normalize("NFKC", text).split())


def normalize_latex(tex: str) -> str:
    compact = "".join(tex.split())
    for start, end in MATH_DELIMITERS:
        if len(compact) >= len(start) + len(end) and compact.startswith(start) and compact.endswith(end):
            return compact[len(start) : len(compact) - len(end)]
    return compact


def script_of(text: str) -> str:
    hangul = kana = han = latin = False
    for character in text:
        point = ord(character)
        if 0xAC00 <= point <= 0xD7A3 or 0x1100 <= point <= 0x11FF or 0x3130 <= point <= 0x318F:
            hangul = True
        elif 0x3040 <= point <= 0x30FF or 0x31F0 <= point <= 0x31FF or 0xFF66 <= point <= 0xFF9F:
            kana = True
        elif 0x3400 <= point <= 0x9FFF or 0xF900 <= point <= 0xFAFF or 0x20000 <= point <= 0x2FFFF:
            han = True
        elif point < 0x250 and character.isalpha():
            latin = True
    if hangul:
        return "KO"
    if kana:
        return "JA"
    if han:
        return "ZH"
    return "EN" if latin else "other"


@dataclasses.dataclass(frozen=True)
class Cell:
    text: str
    rows: int = 1
    columns: int = 1


def table_element(rows: list[list[Cell]]) -> Element:
    grid: list[list[str | None]] = [[] for _ in rows]
    for top, row in enumerate(rows):
        column = 0
        for cell in row:
            while column < len(grid[top]) and grid[top][column] is not None:
                column += 1
            for down in range(min(cell.rows, len(rows) - top)):
                line = grid[top + down]
                line.extend([None] * (column + cell.columns - len(line)))
                for across in range(cell.columns):
                    line[column + across] = cell.text if down == 0 and across == 0 else ""
            column += cell.columns
    texts = [[normalize_text(slot or "") for slot in line] for line in grid]
    key = "\n".join("\t".join(line) for line in texts) if any(any(line) for line in texts) else ""
    return Element("table", key, (len(texts), max((len(line) for line in texts), default=0)))


def _span(value: object, limit: int) -> int:
    try:
        number = int(str(value))
    except ValueError:
        return 1
    return min(number, limit) if number >= 1 else 1


class _HtmlTable(html.parser.HTMLParser):
    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.rows: list[list[Cell]] = []
        self._text: list[str] | None = None
        self._spans = (1, 1)

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        if tag in ("tr", "td", "th"):
            self._finish_cell()
        if tag == "tr" or (tag in ("td", "th") and not self.rows):
            self.rows.append([])
        if tag in ("td", "th"):
            values = dict(attrs)
            self._spans = (_span(values.get("rowspan"), MAX_ROWSPAN), _span(values.get("colspan"), MAX_COLSPAN))
            self._text = []

    def handle_endtag(self, tag: str) -> None:
        if tag in ("td", "th", "tr", "table"):
            self._finish_cell()

    def handle_data(self, data: str) -> None:
        if self._text is not None:
            self._text.append(data)

    def close(self) -> None:
        super().close()
        self._finish_cell()

    def _finish_cell(self) -> None:
        if self._text is not None:
            self.rows[-1].append(Cell("".join(self._text), *self._spans))
            self._text = None


def html_table(markup: str) -> Element:
    parser = _HtmlTable()
    parser.feed(markup)
    parser.close()
    return table_element(parser.rows)


def inline_text(inlines: Iterable) -> str:
    parts = []
    for inline in inlines:
        kind, content = inline.get("t"), inline.get("c")
        if kind == "Str":
            parts.append(content)
        elif kind in ("Space", "SoftBreak", "LineBreak"):
            parts.append(" ")
        elif kind == "Code":
            parts.append(content[1])
        elif kind == "Math":
            fence = "$$" if content[0].get("t") == "DisplayMath" else "$"
            parts.append(fence + content[1] + fence)
        elif kind in ("Emph", "Strong", "Underline", "Strikeout", "Superscript", "Subscript", "SmallCaps"):
            parts.append(inline_text(content))
        elif kind in ("Quoted", "Cite", "Span", "Link", "Image"):
            parts.append(inline_text(content[1]))
    return "".join(parts)


def block_text(blocks: Iterable) -> str:
    parts = []
    for block in blocks:
        kind, content = block.get("t"), block.get("c")
        if kind in ("Plain", "Para"):
            parts.append(inline_text(content))
        elif kind == "Header":
            parts.append(inline_text(content[2]))
        elif kind == "CodeBlock":
            parts.append(content[1])
        elif kind == "LineBlock":
            parts.append(" ".join(inline_text(line) for line in content))
        elif kind == "BlockQuote":
            parts.append(block_text(content))
        elif kind in ("Div", "Figure"):
            parts.append(block_text(content[-1]))
        elif kind == "BulletList":
            parts.extend(block_text(item) for item in content)
        elif kind == "OrderedList":
            parts.extend(block_text(item) for item in content[1])
        elif kind == "DefinitionList":
            for term, definitions in content:
                parts.append(inline_text(term))
                parts.extend(block_text(definition) for definition in definitions)
        elif kind == "Table":
            parts.extend(cell.text for row in _pandoc_rows(content) for cell in row)
    return " ".join(parts)


def _pandoc_rows(table: list) -> list[list[Cell]]:
    _, _, _, head, bodies, foot = table
    rows = list(head[1])
    for body in bodies:
        rows.extend(body[2])
        rows.extend(body[3])
    rows.extend(foot[1])
    return [
        [Cell(block_text(cell[4]), _span(cell[2], MAX_ROWSPAN), _span(cell[3], MAX_COLSPAN)) for cell in row[1]]
        for row in rows
    ]


def _caption(caption: list) -> Element:
    return Element("text", normalize_text(block_text(caption[1])))


def _display_math(block: dict) -> str | None:
    if block.get("t") != "Para":
        return None
    content = [inline for inline in block["c"] if inline.get("t") not in ("Space", "SoftBreak")]
    if len(content) != 1 or content[0].get("t") != "Math" or content[0]["c"][0].get("t") != "DisplayMath":
        return None
    return content[0]["c"][1]


def predicted_places(element_type: str, block: dict) -> list[list[Element]]:
    if element_type == "heading":
        return [[Element("title", normalize_text(block_text([block])))]]
    if element_type == "table":
        return [[table_element(_pandoc_rows(block["c"])), _caption(block["c"][1])]]
    if element_type == "figure":
        return [[_caption(block["c"][1])]]
    if element_type in ("bullet_list", "ordered_list"):
        items = block["c"] if element_type == "bullet_list" else block["c"][1]
        return [[Element("text", normalize_text(block_text(item)))] for item in items]
    tex = _display_math(block)
    if tex is not None:
        return [[Element("equation", normalize_latex(tex))]]
    return [[Element("text", normalize_text(block_text([block])))]]


def read_prediction(path: pathlib.Path) -> list[list[Element]]:
    try:
        lines = path.read_text(encoding="utf-8").split("\n")
    except ValueError as error:
        raise InputError(f"{path}: {error}") from error
    places: list[list[Element]] = []
    for number, line in enumerate(lines, 1):
        if not line.strip():
            continue
        try:
            record = json.loads(line)
            if record.get("schema_version") != SCHEMA_VERSION:
                raise InputError(f"schema_version is {record.get('schema_version')!r}, not {SCHEMA_VERSION}")
            if record.get("record") == "page":
                continue
            if record.get("record") != "block":
                raise InputError(f"record is {record.get('record')!r}")
            element_type = record.get("element_type")
            if element_type not in ELEMENT_TYPES:
                raise InputError(f"element_type is {element_type!r}")
            if record.get("furniture") is True:
                continue
            for place in predicted_places(element_type, record["block"]):
                places.append([element for element in place if element.key])
        except (AttributeError, IndexError, KeyError, TypeError, ValueError, InputError) as error:
            raise InputError(f"{path}:{number}: {error}") from error
    return places


def truth_elements(page: dict) -> list[Element]:
    ranked = []
    for index, detection in enumerate(page["layout_dets"]):
        if detection.get("ignore"):
            continue
        category = detection.get("category_type")
        if category == "title":
            element = Element("title", normalize_text(detection.get("text") or ""))
        elif category in TEXT_CATEGORIES:
            element = Element("text", normalize_text(detection.get("text") or ""))
        elif category == "table":
            element = html_table(detection.get("html") or "")
        elif category == "equation_isolated":
            element = Element("equation", normalize_latex(detection.get("latex") or ""))
        else:
            continue
        order = detection.get("order")
        rank = (0, order) if isinstance(order, (int, float)) and not isinstance(order, bool) else (1, 0)
        if element.key:
            ranked.append((rank, index, element))
    ranked.sort(key=lambda entry: (entry[0], entry[1]))
    return [element for _, _, element in ranked]


def read_truth(folder: pathlib.Path) -> dict[str, Truth]:
    pages: dict[str, Truth] = {}
    for path in sorted(folder.rglob("*.json")):
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
            for page in data if isinstance(data, list) else [data]:
                name = pathlib.PurePath(page["page_info"]["image_path"]).stem
                if name in pages:
                    raise InputError(f"two pages have the image name {name!r}")
                elements = truth_elements(page)
                text = "".join(element.key for element in elements if element.kind != "equation")
                pages[name] = Truth(elements, script_of(text))
        except (AttributeError, KeyError, TypeError, ValueError, InputError) as error:
            raise InputError(f"{path}: {error}") from error
    return pages


def _pairs(truth: list[tuple[int, Element]], predicted: list[tuple[int, Element]]) -> list[tuple[float, int, int]]:
    candidates = []
    for truth_index, truth_element in truth:
        for predicted_index, predicted_element in predicted:
            a, b = truth_element.key, predicted_element.key
            if abs(len(a) - len(b)) > MATCH_LIMIT * max(len(a), len(b)):
                continue
            distance = normalized_distance(a, b)
            if distance <= MATCH_LIMIT:
                candidates.append((distance, truth_index, predicted_index))
    candidates.sort()
    used_truth: set[int] = set()
    used_predicted: set[int] = set()
    pairs = []
    for distance, truth_index, predicted_index in candidates:
        if truth_index in used_truth or predicted_index in used_predicted:
            continue
        used_truth.add(truth_index)
        used_predicted.add(predicted_index)
        pairs.append((distance, truth_index, predicted_index))
    return pairs


def score_page(truth: list[Element], places: list[list[Element]]) -> Tally:
    predicted = [(place, element) for place, elements in enumerate(places) for element in elements]
    tally = Tally(pages=1)
    paired: list[tuple[int, int]] = []
    for kind in KINDS:
        truth_of_kind = [(index, element) for index, element in enumerate(truth) if element.kind == kind]
        predicted_of_kind = [(index, element) for index, (_, element) in enumerate(predicted) if element.kind == kind]
        pairs = _pairs(truth_of_kind, predicted_of_kind)
        kind_tally = tally.kinds[kind]
        kind_tally.elements = len(truth_of_kind)
        kind_tally.matched = len(pairs)
        kind_tally.extra = len(predicted_of_kind) - len(pairs)
        kind_tally.distance = sum(distance for distance, _, _ in pairs) + len(truth_of_kind) - len(pairs)
        if kind == "table":
            kind_tally.shape_matches = sum(1 for _, t, p in pairs if truth[t].shape == predicted[p][1].shape)
        paired.extend((truth_index, predicted_index) for _, truth_index, predicted_index in pairs)
    if len(paired) >= 2:
        expected = sorted(truth_index for truth_index, _ in paired)
        seen = [index for index, _ in sorted(paired, key=lambda pair: (predicted[pair[1]][0], pair[0]))]
        tally.order_pages = 1
        tally.order_distance = normalized_distance(expected, seen)
    return tally


def score(truth_folder: pathlib.Path, prediction_folder: pathlib.Path) -> dict:
    pages = read_truth(truth_folder)
    overall = Tally()
    by_script = {script: Tally() for script in SCRIPTS}
    missing = 0
    for name in sorted(pages):
        truth = pages[name]
        path = prediction_folder / f"{name}.ndjson"
        if path.is_file():
            places = read_prediction(path)
        else:
            missing += 1
            places = []
        page = score_page(truth.elements, places)
        overall.add(page)
        by_script[truth.script].add(page)
    return {
        "pages": overall.pages,
        "missing_predictions": missing,
        "overall": overall.report(),
        "by_script": {script: tally.report() for script, tally in by_script.items()},
    }


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Score Weavon block records against OmniDocBench ground truth.")
    parser.add_argument("--ground-truth", type=pathlib.Path, required=True)
    parser.add_argument("--predictions", type=pathlib.Path, required=True)
    parser.add_argument("--out", type=pathlib.Path)
    arguments = parser.parse_args(argv)
    for folder in (arguments.ground_truth, arguments.predictions):
        if not folder.is_dir():
            print(f"omnidoc: {folder} is not a folder", file=sys.stderr)
            return 2
    try:
        report = score(arguments.ground_truth, arguments.predictions)
    except (InputError, OSError) as error:
        print(f"omnidoc: {error}", file=sys.stderr)
        return 2
    text = json.dumps(report, indent=2) + "\n"
    if arguments.out is None:
        sys.stdout.write(text)
    else:
        arguments.out.write_text(text, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
