#!/usr/bin/env python3
"""The 500-case PDF edit gate (claim M11c, and the tag rule of M14).

Ten operations, 50 cases each: rotate, crop, extract, merge, reorder, fill,
flatten, stamp, optimize and redact. The inputs come from ten synthetic
producer styles that differ in line ends, tags, font sharing, kerned text,
metadata and object order.

A case passes when the output gives the expected pages, each kept page keeps
its content stream bytes (after decoding), a tagged input keeps its
structure tree, and an incremental edit keeps the input as a byte prefix and
changes no object outside the address. A redact case passes only when no
redacted term is recoverable from the bytes, a decoded stream, a string of
any revision, or the text of a page.

usage: pdf_edit_corpus.py generate CORPUS
       pdf_edit_corpus.py reference CORPUS OUTPUTS
       pdf_edit_corpus.py verify CORPUS OUTPUTS [--report FILE]
       pdf_edit_corpus.py selftest
       pdf_edit_corpus.py lock [--write]
       pdf_edit_corpus.py verify-redaction FILE TERM...
"""

from __future__ import annotations

import sys
import zlib
from dataclasses import dataclass
from pathlib import Path

import pdf_reference as reference
import pdf_syntax as ps
from corpus import Built, Gate, Op, Picker, main
from pdf_syntax import Name, Ref, Stream

HERE = Path(__file__).resolve().parent
LEFT_MARGIN = 72


@dataclass(frozen=True)
class Producer:
    name: str
    eol: bytes
    tagged: bool
    shared_font: bool
    kerned: bool
    xmp: bool
    pages_first: bool


PRODUCERS = (
    Producer("p01", b"\n", True, True, False, True, False),
    Producer("p02", b"\r\n", True, False, False, False, False),
    Producer("p03", b"\n", False, True, True, False, True),
    Producer("p04", b"\r\n", False, False, True, True, True),
    Producer("p05", b"\n", True, True, True, False, True),
    Producer("p06", b"\n", False, True, False, False, False),
    Producer("p07", b"\r\n", True, True, True, True, False),
    Producer("p08", b"\n", True, False, False, True, True),
    Producer("p09", b"\r\n", False, False, False, False, False),
    Producer("p10", b"\n", True, False, True, False, False),
)
WORDS = ("ledger", "harbour", "quarterly", "invoice", "summary", "orchard", "beacon", "granite", "meadow", "lantern")
SECRETS = ("Project Falcon", "ACME-7731", "jane.doe@example.com", "Account 4417", "Codename Birch")
STAMPS = ("CONFIDENTIAL", "DRAFT", "APPROVED 2026", "COPY")


@dataclass
class Field:
    name: str
    value: str | None


@dataclass
class Draft:
    producer: Producer
    pages: list[list[str]]
    fields: tuple[Field, ...] = ()
    subject: str = "Synthetic test file"
    note: str | None = None
    xmp_text: str = "Synthetic test file"
    orphan: bool = False


def line_ops(producer: Producer, text: str, y: int) -> bytes:
    raw = text.encode("latin-1")
    if producer.kerned and len(raw) > 3:
        cut = len(raw) // 2
        shown = b"[" + ps.serialize(raw[:cut]) + b" -15 " + ps.serialize(raw[cut:]) + b"] TJ"
    else:
        shown = ps.serialize(raw) + b" Tj"
    return b"BT /F1 11 Tf %d %d Td " % (LEFT_MARGIN, y) + shown + b" ET"


def write_draft(draft: Draft) -> bytes:
    producer = draft.producer
    numbers = iter(range(1, 1000))
    page_count = len(draft.pages)
    order = ["pages"] if producer.pages_first else []
    order += ["catalog", "root", "info", "font"]
    if not producer.pages_first:
        order.append("pages")
    slots: dict[str, int] = {}
    page_nums: list[tuple[int, int, int]] = []
    for item in order:
        if item == "pages":
            page_nums = [(next(numbers), next(numbers), next(numbers)) for _ in range(page_count)]
        else:
            slots[item] = next(numbers)
    objects: dict[int, object] = {}
    fonts = [slots["font"]] + ([] if producer.shared_font else [page[2] for page in page_nums[1:]])
    helvetica = {"Type": Name("Font"), "Subtype": Name("Type1"), "BaseFont": Name("Helvetica"), "Encoding": Name("WinAnsiEncoding")}
    for number in fonts:
        objects[number] = dict(helvetica)
    catalog: dict = {"Type": Name("Catalog"), "Pages": Ref(slots["root"])}
    objects[slots["info"]] = {"Producer": f"Corpus producer {producer.name}".encode(), "Title": b"Synthetic test file", "Subject": draft.subject.encode("latin-1")}
    kids = []
    annots_of_first: list[Ref] = []
    for index, (page_num, content_num, spare) in enumerate(page_nums):
        lines = [line_ops(producer, text, 720 - 16 * k) for k, text in enumerate(draft.pages[index])]
        content = producer.eol.join(lines)
        if producer.tagged:
            content = b"/P <</MCID 0>> BDC" + producer.eol + content + producer.eol + b"EMC"
        objects[content_num] = Stream({}, content)
        font = Ref(slots["font"] if producer.shared_font or index == 0 else spare)
        page = {
            "Type": Name("Page"), "Parent": Ref(slots["root"]), "MediaBox": [0, 0, 612, 792],
            "Resources": {"Font": {"F1": font}}, "Contents": Ref(content_num),
        }
        if producer.tagged:
            page["StructParents"] = index
        objects[page_num] = page
        kids.append(Ref(page_num))
        if producer.shared_font and index > 0:
            objects[spare] = {"Type": Name("Annot"), "Subtype": Name("Link"), "Rect": [0, 0, 1, 1], "Border": [0, 0, 0]}
            page["Annots"] = [Ref(spare)]
    objects[slots["root"]] = {"Type": Name("Pages"), "Kids": kids, "Count": page_count}
    extra = iter(range(max(objects) + 1, 2000))
    first_page = page_nums[0][0]
    if producer.tagged:
        tree, document_element = next(extra), next(extra)
        elements = []
        for index, (page_num, _, _) in enumerate(page_nums):
            element = next(extra)
            objects[element] = {"Type": Name("StructElem"), "S": Name("P"), "P": Ref(document_element), "Pg": Ref(page_num), "K": 0}
            elements.append(Ref(element))
        objects[document_element] = {"Type": Name("StructElem"), "S": Name("Document"), "P": Ref(tree), "K": elements}
        nums = [item for index, element in enumerate(elements) for item in (index, [element])]
        objects[tree] = {"Type": Name("StructTreeRoot"), "K": Ref(document_element), "ParentTree": {"Nums": nums}, "ParentTreeNextKey": page_count}
        catalog.update({"StructTreeRoot": Ref(tree), "MarkInfo": {"Marked": True}, "Lang": b"en-US"})
    if producer.xmp:
        metadata = next(extra)
        packet = (
            '<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">'
            f'<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:description>{draft.xmp_text}</dc:description></rdf:Description>'
            '</rdf:RDF></x:xmpmeta><?xpacket end="w"?>'
        ).encode("latin-1")
        objects[metadata] = Stream({"Type": Name("Metadata"), "Subtype": Name("XML")}, packet)
        catalog["Metadata"] = Ref(metadata)
    if draft.fields:
        field_refs = []
        for k, field in enumerate(draft.fields):
            number = next(extra)
            widget = {
                "Type": Name("Annot"), "Subtype": Name("Widget"), "FT": Name("Tx"), "T": field.name.encode(),
                "Rect": [72, 500 - 40 * k, 300, 524 - 40 * k], "P": Ref(first_page), "F": 4, "DA": b"/Helv 10 Tf 0 g",
            }
            if field.value is not None:
                appearance = next(extra)
                body = b"/Tx BMC q BT /Helv 10 Tf 2 7 Td " + ps.serialize(field.value.encode("latin-1")) + b" Tj ET Q EMC"
                objects[appearance] = Stream(
                    {"Type": Name("XObject"), "Subtype": Name("Form"), "BBox": [0, 0, 228, 24], "Resources": {"Font": {"Helv": Ref(slots["font"])}}},
                    body,
                )
                widget.update({"V": field.value.encode("latin-1"), "AP": {"N": Ref(appearance)}})
            objects[number] = widget
            field_refs.append(Ref(number))
        form = next(extra)
        objects[form] = {"Fields": field_refs, "DA": b"/Helv 0 Tf 0 g", "DR": {"Font": {"Helv": Ref(slots["font"])}}}
        catalog["AcroForm"] = Ref(form)
        annots_of_first += field_refs
    if draft.note is not None:
        number = next(extra)
        objects[number] = {"Type": Name("Annot"), "Subtype": Name("Text"), "Rect": [500, 700, 520, 720], "Contents": draft.note.encode("latin-1"), "P": Ref(first_page)}
        annots_of_first.append(Ref(number))
    if annots_of_first:
        objects[first_page]["Annots"] = objects[first_page].get("Annots", []) + annots_of_first
    if draft.orphan:
        objects[next(extra)] = dict(helvetica)
    objects[slots["catalog"]] = catalog
    return ps.Writer(producer.eol).write(objects, {"Root": Ref(slots["catalog"]), "Info": Ref(slots["info"])})


def plain_pages(pick: Picker, count: int) -> list[list[str]]:
    return [
        [f"Page {p + 1} {pick.choice(f'w{p}/{k}', WORDS)} line {k + 1}" for k in range(pick.int(f"lines{p}", 2, 4))]
        for p in range(count)
    ]


def same_pages(count: int, source: int = 0) -> list[dict]:
    return [{"source": [source, index], "content": "equal"} for index in range(count)]


def numbers_of(data: bytes) -> tuple[ps.Document, list[int]]:
    document = ps.parse_pdf(data)
    return document, [ref.num for ref in ps.page_refs(document)]


def info_number(document: ps.Document) -> list[int]:
    info = document.trailer.get("Info")
    return [info.num] if isinstance(info, Ref) else []


def structure(producer: Producer, count: int) -> int | None:
    return count if producer.tagged else None


def producer_of(pick: Picker) -> Producer:
    return pick.choice("producer", PRODUCERS)


def tags(producer: Producer) -> dict[str, str]:
    return {"format": "pdf", "producer": producer.name}


def build_rotate(pick: Picker) -> Built:
    producer, count = producer_of(pick), pick.int("pages", 2, 6)
    data = write_draft(Draft(producer, plain_pages(pick, count)))
    document, numbers = numbers_of(data)
    chosen = pick.sample("rotate", range(1, count + 1), pick.int("how-many", 1, 2))
    angle = pick.choice("angle", (90, 180, 270))
    pages = same_pages(count)
    for index in range(count):
        pages[index]["rotate"] = angle if index + 1 in chosen else 0
    return Built(
        (data,),
        {"pages": chosen, "angle": angle},
        {"mode": "incremental", "may_change": [numbers[p - 1] for p in chosen] + info_number(document), "pages": pages, "struct_elements": structure(producer, count)},
        tags(producer),
    )


def build_crop(pick: Picker) -> Built:
    producer, count = producer_of(pick), pick.int("pages", 1, 5)
    data = write_draft(Draft(producer, plain_pages(pick, count)))
    document, numbers = numbers_of(data)
    chosen = pick.sample("crop", range(1, count + 1), 1)
    box = [pick.int("x0", 0, 72), pick.int("y0", 0, 72), pick.int("x1", 400, 612), pick.int("y1", 500, 792)]
    pages = same_pages(count)
    for page in chosen:
        pages[page - 1]["cropbox"] = box
    return Built(
        (data,),
        {"pages": chosen, "box": box},
        {"mode": "incremental", "may_change": [numbers[p - 1] for p in chosen] + info_number(document), "pages": pages, "struct_elements": structure(producer, count)},
        tags(producer),
    )


def build_extract(pick: Picker) -> Built:
    producer, count = producer_of(pick), pick.int("pages", 3, 7)
    data = write_draft(Draft(producer, plain_pages(pick, count)))
    chosen = pick.sample("extract", range(1, count + 1), pick.int("keep", 1, count - 1))
    return Built(
        (data,),
        {"pages": chosen},
        {"mode": "rewrite", "pages": [{"source": [0, p - 1], "content": "equal"} for p in chosen], "struct_elements": structure(producer, len(chosen))},
        tags(producer),
    )


def build_merge(pick: Picker) -> Built:
    producer = producer_of(pick)
    first, second = pick.int("first", 1, 4), pick.int("second", 1, 4)
    one = write_draft(Draft(producer, plain_pages(pick, first)))
    two = write_draft(Draft(producer, [[f"Second file {line}" for line in page] for page in plain_pages(Picker(pick.key + "/b"), second)]))
    return Built(
        (one, two),
        {"order": [1, 2]},
        {"mode": "rewrite", "pages": same_pages(first) + same_pages(second, 1), "struct_elements": structure(producer, first + second)},
        tags(producer),
    )


def build_reorder(pick: Picker) -> Built:
    producer, count = producer_of(pick), pick.int("pages", 2, 6)
    data = write_draft(Draft(producer, plain_pages(pick, count)))
    document = ps.parse_pdf(data)
    order = sorted(range(1, count + 1), key=lambda p: pick.int(f"order{p}", 0, 1 << 30))
    if order == sorted(order):
        order = order[1:] + order[:1]
    return Built(
        (data,),
        {"order": order},
        {
            "mode": "incremental",
            "may_change": [document.root()["Pages"].num] + info_number(document),
            "pages": [{"source": [0, p - 1], "content": "equal"} for p in order],
            "struct_elements": structure(producer, count),
        },
        tags(producer),
    )


def form_fields(pick: Picker, filled: bool) -> tuple[Field, ...]:
    names = pick.sample("fields", ("name", "city", "account", "date", "amount"), pick.int("field-count", 1, 3))
    return tuple(Field(name, f"{name.title()} {pick.int(f'value-{name}', 100, 999)}" if filled else None) for name in names)


def build_fill(pick: Picker) -> Built:
    producer, count = producer_of(pick), pick.int("pages", 1, 3)
    fields = form_fields(pick, filled=False)
    data = write_draft(Draft(producer, plain_pages(pick, count), fields))
    document = ps.parse_pdf(data)
    values = {field.name: f"{field.name.title()} {pick.int(f'fill-{field.name}', 100, 999)}" for field in fields}
    form = document.root()["AcroForm"]
    field_numbers = [ref.num for ref in document.get(form)["Fields"]]
    return Built(
        (data,),
        {"values": values},
        {
            "mode": "incremental",
            "may_change": field_numbers + [form.num] + info_number(document),
            "pages": same_pages(count),
            "fields": values,
            "struct_elements": structure(producer, count),
        },
        tags(producer),
    )


def build_flatten(pick: Picker) -> Built:
    producer, count = producer_of(pick), pick.int("pages", 1, 3)
    fields = form_fields(pick, filled=True)
    data = write_draft(Draft(producer, plain_pages(pick, count), fields))
    pages = same_pages(count)
    pages[0].update({"content": "contains", "text": [field.value for field in fields]})
    return Built(
        (data,),
        {},
        {"mode": "any", "pages": pages, "no_widgets": True, "struct_elements": structure(producer, count)},
        tags(producer),
    )


def build_stamp(pick: Picker) -> Built:
    producer, count = producer_of(pick), pick.int("pages", 1, 5)
    data = write_draft(Draft(producer, plain_pages(pick, count)))
    document, numbers = numbers_of(data)
    chosen = pick.sample("stamp", range(1, count + 1), pick.int("how-many", 1, count))
    text = pick.choice("text", STAMPS)
    pages = same_pages(count)
    for page in chosen:
        pages[page - 1].update({"content": "contains", "text": [text]})
    return Built(
        (data,),
        {"pages": chosen, "text": text},
        {"mode": "incremental", "may_change": [numbers[p - 1] for p in chosen] + info_number(document), "pages": pages, "struct_elements": structure(producer, count)},
        tags(producer),
    )


def build_optimize(pick: Picker) -> Built:
    producer, count = producer_of(pick), pick.int("pages", 2, 6)
    data = write_draft(Draft(producer, plain_pages(pick, count), orphan=True))
    return Built(
        (data,),
        {},
        {"mode": "rewrite", "pages": same_pages(count), "below_bytes": len(data), "struct_elements": structure(producer, count)},
        tags(producer),
    )


def build_redact(pick: Picker) -> Built:
    producer, count = producer_of(pick), pick.int("pages", 1, 4)
    terms = pick.sample("terms", SECRETS, pick.int("term-count", 1, 2))
    pages = plain_pages(pick, count)
    keep = [[page[0].split()[2]] for page in pages]
    for index, term in enumerate(terms):
        page = pages[pick.int(f"page{index}", 0, count - 1)]
        page.insert(pick.int(f"line{index}", 0, len(page)), f"Reference {term} in the file")
    draft = Draft(
        producer,
        pages,
        subject=f"Notes on {terms[0]}" if pick.int("subject", 0, 1) else "Synthetic test file",
        note=f"Check {terms[-1]} before release" if pick.int("note", 0, 1) else None,
        xmp_text=f"About {terms[0]}" if producer.xmp else "Synthetic test file",
    )
    return Built(
        (write_draft(draft),),
        {"terms": terms},
        {
            "mode": "rewrite",
            "pages": [{"source": [0, index], "content": "none", "text": words} for index, words in enumerate(keep)],
            "redacted": terms,
            "struct_elements": structure(producer, count),
        },
        tags(producer),
    )


def incremental_faults(original: bytes, source: ps.Document, output: bytes, document: ps.Document, may_change: list[int]) -> list[str]:
    if not output.startswith(original):
        first = next((i for i, (a, b) in enumerate(zip(original, output)) if a != b), min(len(original), len(output)))
        return [f"the input is not a byte prefix of the output; the first difference is at byte {first}"]
    changed = sorted(n for n, offset in document.positions.items() if offset >= len(original) and n in source.objects)
    outside = [n for n in changed if n not in may_change]
    return [f"objects {outside} changed outside the address (allowed: {sorted(may_change)})"] if outside else []


def numbers_equal(got: object, want: list[float]) -> bool:
    return isinstance(got, list) and len(got) == len(want) and all(isinstance(a, (int, float)) and abs(a - b) < 0.01 for a, b in zip(got, want))


def page_faults(index: int, document: ps.Document, page: dict, source: ps.Document, source_page: dict, want: dict) -> list[str]:
    faults = []
    content, original = ps.page_content(document, page), ps.page_content(source, source_page)
    if want["content"] == "equal" and content != original:
        faults.append(f"page {index + 1}: the content stream differs from source page {want['source'][1] + 1}")
    if want["content"] == "contains" and original not in content:
        faults.append(f"page {index + 1}: the content no longer holds the content of source page {want['source'][1] + 1}")
    if "rotate" in want and (ps.inherited(document, page, "Rotate") or 0) % 360 != want["rotate"]:
        faults.append(f"page {index + 1}: /Rotate {ps.inherited(document, page, 'Rotate')}, expected {want['rotate']}")
    if "cropbox" in want and not numbers_equal(ps.inherited(document, page, "CropBox"), want["cropbox"]):
        faults.append(f"page {index + 1}: /CropBox {ps.inherited(document, page, 'CropBox')}, expected {want['cropbox']}")
    if "text" in want:
        text = ps.page_text(document, page)
        faults += [f"page {index + 1}: the text {value!r} is missing" for value in want["text"] if value not in text]
    return faults


def structure_faults(document: ps.Document, pages: set[int], expected: int) -> list[str]:
    tree = document.get(document.root().get("StructTreeRoot"))
    if not isinstance(tree, dict):
        return ["the structure tree (/StructTreeRoot) is missing"]
    marked: list[object] = []
    stack, seen = [tree.get("K")], 0
    while stack and seen < 100000:
        seen += 1
        node = stack.pop()
        if isinstance(node, Ref):
            node = document.get(node)
        if isinstance(node, list):
            stack += node
        elif isinstance(node, dict) and node.get("Type", "StructElem") == "StructElem" and "S" in node:
            if "Pg" in node:
                marked.append(node["Pg"])
            stack.append(node.get("K"))
    faults = []
    if len(marked) != expected:
        faults.append(f"the structure tree has {len(marked)} elements on pages, expected {expected}")
    stray = [ref for ref in marked if not isinstance(ref, Ref) or ref.num not in pages]
    if stray:
        faults.append(f"{len(stray)} structure elements point to pages that are not in the file")
    return faults


def field_values(document: ps.Document) -> dict[str, str]:
    form = document.get(document.root().get("AcroForm"))
    values: dict[str, str] = {}
    stack = list(document.get(form.get("Fields", []))) if isinstance(form, dict) else []
    while stack:
        field = document.get(stack.pop())
        if not isinstance(field, dict):
            continue
        stack += document.get(field.get("Kids", []))
        if "T" in field and isinstance(document.get(field.get("V")), bytes):
            values[ps.text_forms(field["T"])[-1]] = ps.text_forms(document.get(field["V"]))[-1]
    return values


def widget_faults(document: ps.Document, pages: list[Ref]) -> list[str]:
    widgets = sum(
        1
        for ref in pages
        for annot in document.get(document.get(ref).get("Annots", [])) or []
        if isinstance(document.get(annot), dict) and document.get(annot).get("Subtype") == "Widget"
    )
    form = document.get(document.root().get("AcroForm"))
    fields = document.get(form.get("Fields", [])) if isinstance(form, dict) else []
    return [f"{widgets} widgets and {len(fields)} form fields remain after the flatten"] if widgets or fields else []


def content_text(document: ps.Document, data: bytes) -> list[str]:
    try:
        return [" ".join(ps.resources_text(document, data, None).split())]
    except (ps.PdfError, ValueError, IndexError):
        return []


def verify_redaction(data: bytes, terms: list[str]) -> list[str]:
    faults = []
    lowered = data.lower()
    for term in terms:
        for encoding in ("latin-1", "utf-16-be"):
            if term.lower().encode(encoding) in lowered:
                faults.append(f"{term!r} is in the file bytes ({encoding})")
    try:
        document = ps.parse_pdf(data)
    except ps.PdfError as error:
        return faults + [f"inconclusive: the file does not parse ({error})"]
    for offset, number, value in document.definitions:
        texts = [form for raw in ps.strings_in(value) for form in ps.text_forms(raw)]
        if isinstance(value, Stream) and value.dict.get("Subtype") != "Image":
            try:
                decoded = ps.decode(value)
            except (ps.PdfError, zlib.error, ValueError) as error:
                faults.append(f"inconclusive: object {number} at byte {offset} does not decode ({error})")
                continue
            texts.append(decoded.decode("latin-1"))
            texts += content_text(document, decoded)
        faults += [f"{term!r} is in object {number} at byte {offset}" for term in terms if any(term.lower() in text.lower() for text in texts)]
    for index, ref in enumerate(ps.page_refs(document)):
        try:
            text = " ".join(ps.page_text(document, document.get(ref)).split())
        except ps.PdfError as error:
            faults.append(f"inconclusive: page {index + 1}: {error}")
            continue
        faults += [f"{term!r} is in the text of page {index + 1}" for term in terms if term.lower() in text.lower()]
    return faults


def check(case, inputs: tuple[bytes, ...], output: bytes) -> list[str]:
    expect = case.expect
    sources = [ps.parse_pdf(data) for data in inputs]
    try:
        document = ps.parse_pdf(output)
        refs = ps.page_refs(document)
    except ps.PdfError as error:
        return [f"the output does not parse: {error}"]
    faults = []
    if expect["mode"] == "incremental":
        faults += incremental_faults(inputs[0], sources[0], output, document, expect["may_change"])
    if len(refs) != len(expect["pages"]):
        return faults + [f"{len(refs)} pages, expected {len(expect['pages'])}"]
    for index, (ref, want) in enumerate(zip(refs, expect["pages"])):
        source = sources[want["source"][0]]
        source_page = source.get(ps.page_refs(source)[want["source"][1]])
        faults += page_faults(index, document, document.get(ref), source, source_page, want)
    if expect.get("struct_elements") is not None:
        faults += structure_faults(document, {ref.num for ref in refs}, expect["struct_elements"])
    if "fields" in expect and field_values(document) != expect["fields"]:
        faults.append(f"form values {field_values(document)}, expected {expect['fields']}")
    if expect.get("no_widgets"):
        faults += widget_faults(document, refs)
    if "below_bytes" in expect and len(output) >= expect["below_bytes"]:
        faults.append(f"the output has {len(output)} bytes, not fewer than the {expect['below_bytes']} bytes of the input")
    if "redacted" in expect:
        faults += verify_redaction(output, expect["redacted"])
    return faults


OPERATIONS = (
    ("rotate", build_rotate, reference.rotate),
    ("crop", build_crop, reference.crop),
    ("extract", build_extract, reference.extract),
    ("merge", build_merge, reference.merge),
    ("reorder", build_reorder, reference.reorder),
    ("fill", build_fill, reference.fill),
    ("flatten", build_flatten, reference.flatten),
    ("stamp", build_stamp, reference.stamp),
    ("optimize", build_optimize, reference.optimize),
    ("redact", build_redact, reference.redact),
)
GATE = Gate("pdf", tuple(Op(name, "pdf", 50, build, apply, check) for name, build, apply in OPERATIONS), HERE / "pdf_corpus.lock")


def redaction_command(arguments: list[str]) -> int:
    if len(arguments) < 2:
        print("usage: pdf_edit_corpus.py verify-redaction FILE TERM...", file=sys.stderr)
        return 2
    faults = verify_redaction(Path(arguments[0]).read_bytes(), arguments[1:])
    for fault in faults:
        print(fault)
    print(f"verify-redaction: {len(faults)} places where a term is recoverable or the check is inconclusive")
    return 1 if faults else 0


if __name__ == "__main__":
    if sys.argv[1:2] == ["verify-redaction"]:
        sys.exit(redaction_command(sys.argv[2:]))
    sys.exit(main(GATE))
