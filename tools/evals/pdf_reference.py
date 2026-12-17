from __future__ import annotations

import re
import zlib
from collections.abc import Callable, Iterator

import pdf_syntax as ps
from pdf_syntax import Keyword, Name, Ref, Stream


def refs_in(value: object) -> Iterator[Ref]:
    if isinstance(value, Ref):
        yield value
    elif isinstance(value, list):
        for item in value:
            yield from refs_in(item)
    elif isinstance(value, dict):
        for item in value.values():
            yield from refs_in(item)
    elif isinstance(value, Stream):
        yield from refs_in(value.dict)


def remap(value: object, number: Callable[[int], int]) -> object:
    if isinstance(value, Ref):
        return Ref(number(value.num), value.gen)
    if isinstance(value, list):
        return [remap(item, number) for item in value]
    if isinstance(value, dict):
        return {key: remap(item, number) for key, item in value.items()}
    if isinstance(value, Stream):
        return Stream(remap(value.dict, number), value.data)
    return value


def roots(document: ps.Document) -> dict:
    return {key: document.trailer[key] for key in ("Root", "Info") if isinstance(document.trailer.get(key), Ref)}


def write_reachable(document: ps.Document, objects: dict[int, object]) -> bytes:
    trailer = roots(document)
    seen: set[int] = set()
    stack = [ref.num for ref in trailer.values()]
    while stack:
        number = stack.pop()
        if number in seen or number not in objects:
            continue
        seen.add(number)
        stack += [ref.num for ref in refs_in(objects[number])]
    eol = b"\r\n" if b"\r\n" in document.data[:64] else b"\n"
    return ps.Writer(eol).write({n: v for n, v in objects.items() if n in seen}, trailer)


def page_update(inputs: tuple[bytes, ...], pages: list[int], change: Callable[[ps.Document, dict], None]) -> bytes:
    document = ps.parse_pdf(inputs[0])
    refs = ps.page_refs(document)
    changed = {}
    for page in pages:
        number = refs[page - 1].num
        value = dict(document.objects[number])
        change(document, value)
        changed[number] = value
    return ps.append_update(inputs[0], changed)


def rotate(inputs: tuple[bytes, ...], params: dict) -> bytes:
    def turn(document: ps.Document, page: dict) -> None:
        page["Rotate"] = ((ps.inherited(document, page, "Rotate") or 0) + params["angle"]) % 360

    return page_update(inputs, params["pages"], turn)


def crop(inputs: tuple[bytes, ...], params: dict) -> bytes:
    return page_update(inputs, params["pages"], lambda document, page: page.__setitem__("CropBox", list(params["box"])))


def reorder(inputs: tuple[bytes, ...], params: dict) -> bytes:
    document = ps.parse_pdf(inputs[0])
    refs, pages = ps.page_refs(document), document.root()["Pages"]
    tree = {**document.get(pages), "Kids": [refs[page - 1] for page in params["order"]]}
    return ps.append_update(inputs[0], {pages.num: tree})


def fill(inputs: tuple[bytes, ...], params: dict) -> bytes:
    document = ps.parse_pdf(inputs[0])
    form_ref = document.root()["AcroForm"]
    form = {**document.get(form_ref), "NeedAppearances": True}
    changed: dict[int, object] = {form_ref.num: form}
    for ref in form["Fields"]:
        field = dict(document.get(ref))
        name = field["T"].decode("latin-1")
        if name in params["values"]:
            field["V"] = params["values"][name].encode("latin-1")
            changed[ref.num] = field
    return ps.append_update(inputs[0], changed)


def content_list(document: ps.Document, page: dict) -> list[object]:
    contents = page.get("Contents")
    resolved = document.get(contents)
    if isinstance(resolved, list):
        return list(resolved)
    return [] if contents is None else [contents]


def with_resource(document: ps.Document, page: dict, kind: str, name: str, ref: Ref) -> dict:
    resources = dict(ps.inherited(document, page, "Resources") or {})
    entries = document.get(resources.get(kind)) or {}
    resources[kind] = {**entries, name: ref}
    return resources


def stamp(inputs: tuple[bytes, ...], params: dict) -> bytes:
    document = ps.parse_pdf(inputs[0])
    refs = ps.page_refs(document)
    font = max(document.objects) + 1
    changed: dict[int, object] = {font: {"Type": Name("Font"), "Subtype": Name("Type1"), "BaseFont": Name("Helvetica-Bold"), "Encoding": Name("WinAnsiEncoding")}}
    for page_number in params["pages"]:
        number = refs[page_number - 1].num
        page = dict(document.objects[number])
        content = font + len(changed)
        shown = ps.serialize(params["text"].encode("latin-1"))
        changed[content] = Stream({}, b"/Artifact BMC q BT /StampF 28 Tf 0.8 0 0 rg 180 400 Td " + shown + b" Tj ET Q EMC")
        page["Contents"] = content_list(document, page) + [Ref(content)]
        page["Resources"] = with_resource(document, page, "Font", "StampF", Ref(font))
        changed[number] = page
    return ps.append_update(inputs[0], changed)


def prune_structure(document: ps.Document, objects: dict[int, object], catalog: dict, kept: set[int]) -> None:
    tree_ref = catalog.get("StructTreeRoot")
    if not isinstance(tree_ref, Ref):
        return

    def prune(node: object) -> object | None:
        if isinstance(node, list):
            return [item for item in (prune(child) for child in node) if item is not None]
        if not isinstance(node, Ref) or not isinstance(objects.get(node.num), dict):
            return node
        element = dict(objects[node.num])
        page = element.get("Pg")
        if isinstance(page, Ref) and page.num not in kept:
            return None
        if "K" in element:
            element["K"] = prune(element["K"])
        objects[node.num] = element
        return node

    tree = dict(document.get(tree_ref))
    tree["K"] = prune(tree["K"])
    keys = {objects[n].get("StructParents") for n in kept}
    nums = document.get(tree["ParentTree"]).get("Nums", [])
    tree["ParentTree"] = {"Nums": [item for k in range(0, len(nums), 2) if nums[k] in keys for item in nums[k : k + 2]]}
    objects[tree_ref.num] = tree


def extract(inputs: tuple[bytes, ...], params: dict) -> bytes:
    document = ps.parse_pdf(inputs[0])
    refs = ps.page_refs(document)
    keep = [refs[page - 1] for page in params["pages"]]
    objects = dict(document.objects)
    catalog = dict(document.root())
    objects[catalog["Pages"].num] = {**document.get(catalog["Pages"]), "Kids": keep, "Count": len(keep)}
    prune_structure(document, objects, catalog, {ref.num for ref in keep})
    return write_reachable(document, objects)


def merge(inputs: tuple[bytes, ...], params: dict) -> bytes:
    first, second = (ps.parse_pdf(data) for data in inputs)
    offset = max(first.objects)
    objects = dict(first.objects)
    objects.update({number + offset: remap(value, lambda n: n + offset) for number, value in second.objects.items()})
    catalog = first.root()
    pages = catalog["Pages"]
    first_pages = ps.page_refs(first)
    second_pages = [Ref(ref.num + offset) for ref in ps.page_refs(second)]
    tree_ref, other_tree = catalog.get("StructTreeRoot"), second.root().get("StructTreeRoot")
    shift = first.get(tree_ref).get("ParentTreeNextKey", len(first_pages)) if isinstance(tree_ref, Ref) else 0
    for ref in second_pages:
        page = {**objects[ref.num], "Parent": pages}
        if "StructParents" in page:
            page["StructParents"] += shift
        objects[ref.num] = page
    objects[pages.num] = {**first.get(pages), "Kids": first_pages + second_pages, "Count": len(first_pages) + len(second_pages)}
    if isinstance(tree_ref, Ref) and isinstance(other_tree, Ref):
        tree, extra = dict(first.get(tree_ref)), objects[other_tree.num + offset]
        top, other_top = tree["K"], objects[extra["K"].num]
        for element in other_top["K"]:
            objects[element.num] = {**objects[element.num], "P": top}
        objects[top.num] = {**objects[top.num], "K": objects[top.num]["K"] + other_top["K"]}
        other_nums = extra["ParentTree"]["Nums"]
        shifted = [item + shift if k % 2 == 0 else item for k, item in enumerate(other_nums)]
        tree["ParentTree"] = {"Nums": first.get(tree["ParentTree"])["Nums"] + shifted}
        tree["ParentTreeNextKey"] = shift + extra.get("ParentTreeNextKey", len(second_pages))
        objects[tree_ref.num] = tree
    return write_reachable(first, objects)


def flatten(inputs: tuple[bytes, ...], params: dict) -> bytes:
    document = ps.parse_pdf(inputs[0])
    objects = dict(document.objects)
    catalog_number = document.trailer["Root"].num
    for ref in ps.page_refs(document):
        page = dict(objects[ref.num])
        annots = document.get(page.get("Annots", [])) or []
        widgets = [a for a in annots if document.get(a).get("Subtype") == "Widget"]
        if not widgets:
            continue
        draws = []
        for k, widget_ref in enumerate(widgets):
            widget = document.get(widget_ref)
            appearance = document.get(widget.get("AP", {})).get("N")
            if appearance is None:
                continue
            page["Resources"] = with_resource(document, page, "XObject", f"Flat{k}", appearance)
            x, y = widget["Rect"][:2]
            draws.append(b"q 1 0 0 1 " + ps.serialize(x) + b" " + ps.serialize(y) + b" cm /Flat%d Do Q" % k)
        number = max(objects) + 1
        objects[number] = Stream({}, b"/Artifact BMC " + b" ".join(draws) + b" EMC")
        page["Contents"] = content_list(document, page) + [Ref(number)]
        remaining = [a for a in annots if a not in widgets]
        page.pop("Annots", None)
        if remaining:
            page["Annots"] = remaining
        objects[ref.num] = page
    catalog = dict(document.root())
    catalog.pop("AcroForm", None)
    objects[catalog_number] = catalog
    return write_reachable(document, objects)


def optimize(inputs: tuple[bytes, ...], params: dict) -> bytes:
    document = ps.parse_pdf(inputs[0])
    first: dict[bytes, int] = {}
    alias: dict[int, int] = {}
    for number in sorted(document.objects):
        key = ps.serialize(document.objects[number])
        alias[number] = first.setdefault(key, number)
    objects = {n: remap(v, alias.__getitem__) for n, v in document.objects.items() if alias[n] == n}
    for number, value in objects.items():
        if isinstance(value, Stream) and not ps.filters(value) and value.dict.get("Type") != "Metadata":
            packed = zlib.compress(value.data, 9)
            if len(packed) + 24 < len(value.data):
                objects[number] = Stream({**value.dict, "Filter": Name("FlateDecode")}, packed)
    order = {old: new for new, old in enumerate(sorted(objects), 1)}
    compact = {order[n]: remap(v, lambda m: order.get(m, m)) for n, v in objects.items()}
    trailer = {key: Ref(order[ref.num]) for key, ref in roots(document).items()}
    eol = b"\r\n" if b"\r\n" in document.data[:64] else b"\n"
    return ps.Writer(eol).write(compact, trailer)


def scrub(raw: bytes, terms: list[str]) -> bytes:
    for term in terms:
        raw = re.sub(re.escape(term.encode("latin-1")), b"", raw, flags=re.IGNORECASE)
    return raw


def scrub_value(value: object, terms: list[str]) -> object:
    if isinstance(value, bytes):
        return scrub(value, terms)
    if isinstance(value, list):
        return [scrub_value(item, terms) for item in value]
    if isinstance(value, dict):
        return {key: scrub_value(item, terms) for key, item in value.items()}
    return value


def scrub_content(data: bytes, terms: list[str]) -> bytes:
    tokens = ps.content_tokens(data)
    for index, token in enumerate(tokens):
        operand = tokens[index - 1] if index else None
        if token == "TJ" and isinstance(operand, list):
            joined = b"".join(item for item in operand if isinstance(item, bytes))
            if scrub(joined, terms) != joined:
                tokens[index - 1], tokens[index] = scrub(joined, terms), Keyword("Tj")
        elif token in ("Tj", "'", '"') and isinstance(operand, bytes):
            tokens[index - 1] = scrub(operand, terms)
    return b"".join(ps.serialize(t) + (b"\n" if isinstance(t, Keyword) else b" ") for t in tokens)


def redact(inputs: tuple[bytes, ...], params: dict) -> bytes:
    document = ps.parse_pdf(inputs[0])
    terms = params["terms"]
    contents = {
        ref.num
        for page in ps.page_refs(document)
        for ref in content_list(document, document.get(page))
        if isinstance(ref, Ref)
    }
    objects: dict[int, object] = {}
    for number, value in document.objects.items():
        if isinstance(value, Stream):
            data = ps.decode(value)
            data = scrub_content(data, terms) if number in contents else scrub(data, terms)
            header = {k: v for k, v in scrub_value(value.dict, terms).items() if k not in ("Filter", "DecodeParms")}
            objects[number] = Stream(header, data)
        else:
            objects[number] = scrub_value(value, terms)
    return write_reachable(document, objects)
