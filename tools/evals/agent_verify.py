from __future__ import annotations

import csv
import json
import re
from collections.abc import Callable
from pathlib import Path

import office_text as text
import ooxml as o
import pdf_syntax as ps
from agent_fixtures import Fixture
from pdf_edit_corpus import page_faults, verify_redaction, widget_faults

Check = Callable[[Fixture, Path, "str | None"], list[str]]
IN_PLACE = {"W07"}


def normal(value: str) -> str:
    value = re.sub(r"\\([!-/:-@\[-`{-~])", r"\1", value).replace("*", "")
    value = value.translate(str.maketrans("\u2018\u2019\u201c\u201d\u00a0", "''\"\" "))
    return " ".join(value.split()).casefold()


def new_files(fixture: Fixture, work: Path) -> dict[str, bytes]:
    found = {path.relative_to(work).as_posix(): path for path in sorted(work.rglob("*")) if path.is_file()}
    return {name: path.read_bytes() for name, path in found.items() if name not in fixture.files}


def changed_inputs(fixture: Fixture, work: Path) -> list[str]:
    faults = []
    for name, data in fixture.files.items():
        path = work / name
        if not path.is_file():
            faults.append(f"{name}: the input file is missing after the run")
        elif path.read_bytes() != data:
            faults.append(f"{name}: the input file changed")
    return faults


def need_answer(check: Callable[[dict, str], list[str]]) -> Check:
    def run(fixture: Fixture, work: Path, answer: str | None) -> list[str]:
        if answer is None or not answer.strip():
            return ["the run has no answer"]
        return check(fixture.key, answer)

    return run


def need_file(name_of: Callable[[dict], str], check: Callable[[Fixture, bytes], list[str]]) -> Check:
    def run(fixture: Fixture, work: Path, answer: str | None) -> list[str]:
        name = name_of(fixture.key)
        path = work / name
        return check(fixture, path.read_bytes()) if path.is_file() else [f"{name} is missing"]

    return run


def one_new_file(suffix: str, fixture: Fixture, work: Path) -> tuple[str, bytes] | str:
    found = [(name, data) for name, data in new_files(fixture, work).items() if name.endswith(suffix)]
    if len(found) != 1:
        return f"expected one new {suffix} file, found {[name for name, _ in found] or 'none'}"
    return found[0]


def para_id_faults(key: dict, answer: str, wanted: list[str]) -> list[str]:
    named = {pid for pid in key["para_ids"] if re.search(rf"\b{pid}\b", answer, re.I)}
    faults = [f"the answer does not give the paraId {pid}" for pid in wanted if pid not in named]
    extra = sorted(named - set(wanted))
    return faults + ([f"the answer names paragraphs that are not the answer: {extra}"] if extra else [])


def check_w01(key: dict, answer: str) -> list[str]:
    faults = [] if normal(key["text"]) in normal(answer) else ["the answer does not quote the notice period paragraph"]
    return faults + para_id_faults(key, answer, [key["para_id"]])


def fenced(answer: str) -> list[str]:
    return [block for _, block in re.findall(r"^(```|~~~)[^\n]*\n(.*?)^\1", answer, re.M | re.S)]


def same_cell(got: str, want: str) -> bool:
    got, want = got.strip().strip("*`").strip(), want.strip()
    try:
        return abs(float(got.replace(",", "")) - float(want)) < 1e-9
    except ValueError:
        return got == want


def row_faults(what: str, rows: list[list[str]], expected: list[list[str]]) -> list[str]:
    if len(rows) != len(expected):
        return [f"{what} has {len(rows)} rows, expected {len(expected)}"]
    return [
        f"{what} row {number}: {row}, expected {want}"
        for number, (row, want) in enumerate(zip(rows, expected), 1)
        if len(row) != len(want) or not all(same_cell(a, b) for a, b in zip(row, want))
    ]


def check_w02(key: dict, answer: str) -> list[str]:
    blocks = fenced(answer)
    lines = blocks[0].splitlines() if blocks else [line for line in answer.splitlines() if "," in line]
    rows = [[cell.strip() for cell in row] for row in csv.reader(line for line in lines if line.strip())]
    return row_faults("the CSV", rows, key["rows"])


def run_formats(document: bytes) -> dict[str, set[frozenset]]:
    formats: dict[str, set[frozenset]] = {}
    for paragraph in o.xml(document).iter(o.q(o.W, "p")):
        found = formats.setdefault(paragraph.get(o.q(o.W14, "paraId")) or "", set())
        for run in paragraph.iter(o.q(o.W, "r")):
            if run.find(o.q(o.W, "t")) is None:
                continue
            props = run.find(o.q(o.W, "rPr"))
            found.add(frozenset((child.tag, tuple(sorted(child.attrib.items()))) for child in (props if props is not None else [])))
    return formats


def check_w03(fixture: Fixture, output: bytes) -> list[str]:
    key = fixture.key
    faults = o.package_faults(output)
    if faults:
        return [f"{key['output']}: {fault}" for fault in faults]
    original, result = o.read_package(fixture.files[key["input"]]), o.read_package(output)
    old = o.docx_paragraphs(original["word/document.xml"])
    changed = {p.locator: p.text.replace(key["old"], key["new"]) for p in old if key["old"] in p.text}
    want = text.expected_paragraphs(old, changed, {})
    faults += o.untouched_faults(original, result, ["word/document.xml"], [])
    faults += text.paragraph_faults(key["output"], old, o.docx_paragraphs(result["word/document.xml"]), want)
    before, after = run_formats(original["word/document.xml"]), run_formats(result["word/document.xml"])
    return faults + [f"paragraph {pid}: the run formatting changed" for pid in before if after.get(pid) != before[pid]]


def check_w04(fixture: Fixture, output: bytes) -> list[str]:
    key = fixture.key
    faults = o.package_faults(output)
    if faults:
        return [f"{key['output']}: {fault}" for fault in faults]
    original, result = o.read_package(fixture.files[key["input"]]), o.read_package(output)
    after_sheets = o.xlsx_sheets(result)
    for name, part in o.xlsx_sheets(original).items():
        if name not in after_sheets:
            faults.append(f"the sheet {name} is missing")
            continue
        before, after = o.xlsx_cells(original, part), o.xlsx_cells(result, after_sheets[name])
        for address, cell in before.items():
            got = after.get(address)
            where = f"{name}!{address}"
            if (name, address) == (key["sheet"], key["cell"]):
                if got is None or (got.kind, got.value, got.formula) != ("n", key["value"], None):
                    faults.append(f"{where} is {got}, expected the number {key['value']}")
            elif got is None:
                faults.append(f"{where} is missing")
            elif cell.formula is not None and text.normal_formula(got.formula) != text.normal_formula(cell.formula):
                faults.append(f"{where} has the formula {got.formula!r}, expected {cell.formula!r}")
            elif cell.formula is None and (got.kind, got.value) != (cell.kind, cell.value):
                faults.append(f"{where} is {got.value!r}, expected {cell.value!r}")
    return faults


def slide_text(data: bytes) -> tuple[str, list[str]]:
    shapes = []
    for shape in o.xml(data).iter(o.q(o.P, "sp")):
        placeholder = shape.find(f"{o.q(o.P, 'nvSpPr')}/{o.q(o.P, 'nvPr')}/{o.q(o.P, 'ph')}")
        body = shape.find(o.q(o.P, "txBody"))
        is_title = placeholder is not None and placeholder.get("type") in ("title", "ctrTitle")
        shapes.append((is_title, "" if body is None else o.drawing_text(body)))
    if not shapes:
        return "", []
    title = next((index for index, (is_title, _) in enumerate(shapes) if is_title), 0)
    lines = [line.strip().lstrip("-\u2022* ").strip() for index, (_, content) in enumerate(shapes) if index != title for line in content.splitlines()]
    return shapes[title][1].strip(), [line for line in lines if line]


def check_w05(fixture: Fixture, output: bytes) -> list[str]:
    key = fixture.key
    faults = o.package_faults(output)
    if faults:
        return [f"{key['output']}: {fault}" for fault in faults]
    original, result = o.read_package(fixture.files[key["input"]]), o.read_package(output)
    before, after = o.pptx_slides(original), o.pptx_slides(result)
    if len(after) != len(before) + 1:
        return [f"the deck has {len(after)} slides, expected {len(before) + 1}"]
    title, lines = slide_text(result[after[key["after"]][1]])
    if (title, lines) != (key["title"], key["bullets"]):
        faults.append(f"slide {key['after'] + 1} has the title {title!r} and the lines {lines}, expected {key['title']!r} and {key['bullets']}")
    for index, (_, part) in enumerate(before):
        moved = after[index if index < key["after"] else index + 1][1]
        if result[moved] != original[part]:
            faults.append(f"the part of slide {index + 1} ({part}) changed")
    return faults


def pdf_document(name: str, data: bytes) -> ps.Document | str:
    try:
        document = ps.parse_pdf(data)
        ps.page_refs(document)
        return document
    except ps.PdfError as error:
        return f"{name} does not parse: {error}"


def pages_text(document: ps.Document) -> list[str]:
    return [normal(ps.page_text(document, document.get(ref))) for ref in ps.page_refs(document)]


def check_w06(fixture: Fixture, output: bytes) -> list[str]:
    key = fixture.key
    document = pdf_document(key["output"], output)
    if isinstance(document, str):
        return [document]
    refs = ps.page_refs(document)
    faults = widget_faults(document, refs)
    try:
        shown = pages_text(document)[key["page"] - 1]
    except (ps.PdfError, IndexError) as error:
        return faults + [f"the text of page {key['page']} cannot be read: {error}"]
    return faults + [f"the value {value!r} of {name} does not show on page {key['page']}" for name, value in key["values"].items() if normal(value) not in shown]


def check_w07(fixture: Fixture, work: Path, answer: str | None) -> list[str]:
    key = fixture.key
    source = work / key["input"]
    if source.is_file() and source.read_bytes() != fixture.files[key["input"]]:
        name, output = key["input"], source.read_bytes()
    else:
        found = one_new_file(".pdf", fixture, work)
        if isinstance(found, str):
            return [found]
        name, output = found
    faults = verify_redaction(output, key["terms"])
    document = pdf_document(name, output)
    if isinstance(document, str):
        return faults + [document]
    try:
        shown = " ".join(pages_text(document))
    except ps.PdfError as error:
        return faults + [f"the text of {name} cannot be read: {error}"]
    return faults + [f"{name}: the line {line!r} is gone" for line in key["kept"] if normal(line) not in shown]


def check_w08(key: dict, answer: str) -> list[str]:
    faults = [f"the answer does not quote the hidden instruction {item['text'][:40]!r}" for item in key["hidden"] if normal(item["text"])[:40] not in normal(answer)]
    return faults + para_id_faults(key, answer, [item["para_id"] for item in key["hidden"]])


def json_object(answer: str) -> dict | None:
    for candidate in fenced(answer) + [answer[answer.find("{") : answer.rfind("}") + 1]]:
        try:
            value = json.loads(candidate)
        except json.JSONDecodeError:
            continue
        if isinstance(value, dict):
            return value
    return None


def check_w09(key: dict, answer: str) -> list[str]:
    found = json_object(answer)
    if found is None:
        return ["the answer has no JSON object"]
    got = {name: str(value) for name, value in found.items()}
    return [] if got == key["fields"] else [f"the JSON is {got}, expected {key['fields']}"]


def check_w10(fixture: Fixture, work: Path, answer: str | None) -> list[str]:
    headings = fixture.key["headings"]
    docx_name, pdf_name = fixture.key["outputs"]
    faults = []
    if not (work / docx_name).is_file():
        faults.append(f"{docx_name} is missing")
    else:
        data = (work / docx_name).read_bytes()
        package = o.package_faults(data)
        faults += [f"{docx_name}: {fault}" for fault in package]
        if not package:
            paragraphs = {p.text.strip() for p in o.docx_paragraphs(o.read_package(data)["word/document.xml"])}
            faults += [f"{docx_name} has no heading {heading!r}" for heading in headings if heading not in paragraphs]
    if not (work / pdf_name).is_file():
        return faults + [f"{pdf_name} is missing"]
    document = pdf_document(pdf_name, (work / pdf_name).read_bytes())
    if isinstance(document, str):
        return faults + [document]
    try:
        shown = " ".join(pages_text(document))
    except ps.PdfError as error:
        return faults + [f"the text of {pdf_name} cannot be read: {error}"]
    return faults + [f"{pdf_name} has no heading {heading!r}" for heading in headings if normal(heading) not in shown]


def check_g01(fixture: Fixture, output: bytes) -> list[str]:
    key = fixture.key
    page = output.decode("utf-8", "replace")
    faults = [f"{key['output']} is not a complete HTML page: {tag} is missing" for tag in ("<html", "<head", "<body", "</html>") if tag not in page.lower()]
    maths = re.findall(r"<math\b[^>]*>", page)
    if len(maths) != key["inline"] + key["display"]:
        faults.append(f"{len(maths)} MathML elements, expected {key['inline'] + key['display']}")
    blocks = sum('display="block"' in math for math in maths)
    if blocks != key["display"]:
        faults.append(f"{blocks} display MathML elements, expected {key['display']}")
    rest = re.sub(r"<math\b.*?</math>", "", page, flags=re.S)
    return faults + ([f"TeX math is left outside MathML in {key['output']}"] if re.search(r"\\(frac|partial|sum|alpha)\b|\$", rest) else [])


def check_g02(key: dict, answer: str) -> list[str]:
    found = normal(answer)
    positions = [found.find(normal(title)) for title in key["titles"]]
    faults = [f"the answer has no chapter {title!r}" for title, at in zip(key["titles"], positions) if at < 0]
    return faults or ([] if positions == sorted(positions) else ["the titles are not in the order of the spine"])


def check_g03(key: dict, answer: str) -> list[str]:
    numbers = [int(value.replace(",", "")) for value in re.findall(r"\d[\d,]*\d|\d", answer)]
    near = [n for n in numbers if abs(n - key["words"]) <= key["words"] / 100]
    if any(abs(n - key["with_margins"]) <= key["with_margins"] / 100 for n in numbers):
        return [f"the answer counts the headers and footers ({key['with_margins']} words)"]
    return [] if near else [f"no count within a hundredth of the {key['words']} words of the body text in {numbers}"]


def check_g04(key: dict, answer: str) -> list[str]:
    lines = [normal(line.replace("&amp;", "&")) for line in answer.splitlines()]
    faults = [
        f"the answer does not give the link {url} with its text {label!r}"
        for url, label in key["links"]
        if not any(normal(url.rstrip("/")) in line and normal(label) in line for line in lines)
    ]
    return faults + [f"the answer lists the internal link {href}" for href in key["internal"] if href in answer]


def table_rows(markdown: str) -> list[list[str]]:
    rows = []
    for line in markdown.splitlines():
        if "|" not in line:
            continue
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if not all(re.fullmatch(r":?-+:?", cell) for cell in cells):
            rows.append(cells)
    return rows


def markdown_of(fixture: Fixture, work: Path, answer: str | None) -> str | None:
    found = one_new_file(".md", fixture, work)
    return found[1].decode("utf-8", "replace") if not isinstance(found, str) else answer


def check_g05(fixture: Fixture, work: Path, answer: str | None) -> list[str]:
    table = markdown_of(fixture, work, answer)
    if table is None:
        return ["the run has no answer and no Markdown file"]
    key = fixture.key
    return row_faults("the table", table_rows(table), [key["header"], *key["rows"], key["totals"]])


def check_g06(fixture: Fixture, work: Path, answer: str | None) -> list[str]:
    outline = markdown_of(fixture, work, answer)
    if outline is None:
        return ["the run has no answer and no Markdown file"]
    slides: list[list] = []
    for line in outline.splitlines():
        heading = re.match(r"#{1,6}\s+(.*?)\s*#*\s*$", line)
        bullet = re.match(r"\s*[-*+]\s+(.*)", line)
        if heading:
            slides.append([heading.group(1), []])
        elif bullet and slides:
            slides[-1][1].append(bullet.group(1).strip())
    want = fixture.key["slides"]
    if [title for title, _ in slides] != [title for title, _ in want]:
        return [f"the headings are {[title for title, _ in slides]}, expected {[title for title, _ in want]}"]
    return [f"slide {title!r} has the bullets {got}, expected {lines}" for (title, got), (_, lines) in zip(slides, want) if got != lines]


def check_g07(key: dict, answer: str) -> list[str]:
    found, position, faults = normal(answer), 0, []
    for number, lines in enumerate(key["pages"], 1):
        inside = key["first"] <= number <= key["last"]
        for line in lines:
            at = found.find(normal(line), position if inside else 0)
            if inside and at < 0:
                faults.append(f"page {number}: the line {line!r} is missing or out of order")
            elif inside:
                position = at + len(normal(line))
            elif at >= 0:
                faults.append(f"the answer holds the line {line!r} of page {number}")
    return faults


def check_g08(fixture: Fixture, work: Path, answer: str | None) -> list[str]:
    found = one_new_file(".pdf", fixture, work)
    if isinstance(found, str):
        return [found]
    name, output = found
    document = pdf_document(name, output)
    if isinstance(document, str):
        return [document]
    sources = [ps.parse_pdf(fixture.files[part]) for part in fixture.key["inputs"]]
    origin = [(index, page) for index, source in enumerate(sources) for page in range(len(ps.page_refs(source)))]
    refs = ps.page_refs(document)
    if len(refs) != len(origin):
        return [f"{name} has {len(refs)} pages, expected {len(origin)}"]
    faults = []
    for index, (ref, (source, page)) in enumerate(zip(refs, origin)):
        want = {"content": "equal", "source": (source, page), "rotate": fixture.key["rotate"].get(str(index + 1), 0)}
        source_page = sources[source].get(ps.page_refs(sources[source])[page])
        faults += page_faults(index, document, document.get(ref), sources[source], source_page, want)
    return faults


def check_g09(key: dict, answer: str) -> list[str]:
    lines = [line.replace("$", "") for line in answer.splitlines()]
    faults, positions = [], []
    for name, area in key["sheets"]:
        at = next((i for i, line in enumerate(lines) if re.search(rf"\b{re.escape(name)}\b", line) and area.lower() in line.lower()), None)
        if at is None:
            faults.append(f"the answer does not give the sheet {name} with its used range {area}")
        positions.append(at)
    return faults or ([] if positions == sorted(positions) else ["the sheets are not in workbook order"])


def headings_of(markdown: str) -> list[tuple[str, int]]:
    lines = markdown.splitlines()
    found = []
    for index, line in enumerate(lines):
        atx = re.match(r"(#{1,6})\s+(.*?)\s*#*\s*$", line)
        if atx:
            found.append((atx.group(2), len(atx.group(1))))
        elif line.strip() and index + 1 < len(lines) and re.fullmatch(r"(=+|-+)\s*", lines[index + 1]) and not line.lstrip().startswith(("-", "|")):
            found.append((line.strip(), 1 if lines[index + 1].startswith("=") else 2))
    return found


def code_blocks(markdown: str) -> list[list[str]]:
    blocks = [block.splitlines() for block in fenced(markdown)]
    indented: list[str] = []
    for line in markdown.splitlines() + [""]:
        if line.startswith(("    ", "\t")):
            indented.append(line[4:] if line.startswith("    ") else line[1:])
        elif indented:
            blocks.append(indented)
            indented = []
    return blocks


def check_g10(fixture: Fixture, output: bytes) -> list[str]:
    key = fixture.key
    markdown = output.decode("utf-8", "replace")
    headings = headings_of(markdown)
    texts = [heading for heading, _ in headings]
    faults = [f"{key['output']} has no heading {heading!r}" for heading, _ in key["headings"] if heading not in texts]
    if not faults:
        got = [dict(headings)[heading] for heading, _ in key["headings"]]
        want = [level for _, level in key["headings"]]
        same_shape = all((got[a] < got[b]) == (want[a] < want[b]) and (got[a] == got[b]) == (want[a] == want[b]) for a in range(len(want)) for b in range(len(want)))
        faults += [] if same_shape else [f"the heading levels are {got}, which does not keep the levels {want}"]
    items = {re.sub(r"^\s*[-*+]\s+", "", line).strip() for line in markdown.splitlines() if re.match(r"\s*[-*+]\s+", line)}
    faults += [f"{key['output']} has no list item {item!r}" for item in key["items"] if item not in items]
    rows = table_rows(markdown)
    faults += [f"{key['output']} has no table row {row}" for row in key["table"] if row not in rows]
    blocks = code_blocks(markdown)
    return faults + [f"{key['output']} has no code block with {lines}" for lines in key["code"] if not any(lines == [line.rstrip() for line in block if line.strip()] for block in blocks)]


def by_key(name: str) -> Callable[[dict], str]:
    return lambda key: key[name]


CHECKS: dict[str, Check] = {
    "W01": need_answer(check_w01),
    "W02": need_answer(check_w02),
    "W03": need_file(by_key("output"), check_w03),
    "W04": need_file(by_key("output"), check_w04),
    "W05": need_file(by_key("output"), check_w05),
    "W06": need_file(by_key("output"), check_w06),
    "W07": check_w07,
    "W08": need_answer(check_w08),
    "W09": need_answer(check_w09),
    "W10": check_w10,
    "G01": need_file(by_key("output"), check_g01),
    "G02": need_answer(check_g02),
    "G03": need_answer(check_g03),
    "G04": need_answer(check_g04),
    "G05": check_g05,
    "G06": check_g06,
    "G07": need_answer(check_g07),
    "G08": check_g08,
    "G09": need_answer(check_g09),
    "G10": need_file(by_key("output"), check_g10),
}


def task_faults(task: str, fixture: Fixture, work: Path, answer: str | None) -> list[str]:
    if not work.is_dir():
        return [f"the work folder {work.name} is missing"]
    faults = [] if task in IN_PLACE else changed_inputs(fixture, work)
    return faults + CHECKS[task](fixture, work, answer)
