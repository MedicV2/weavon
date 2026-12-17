"""An Unstructured API compatible shim: document elements with Weavon provenance.

Routes: GET /healthcheck and POST /general/v0/general (multipart `files` with
`strategy`, `coordinates`, `chunking_strategy` and `max_characters`). Each element
names the Weavon JSON pointer of its block (`weavon_locator`) and the SHA-256
of its input (`weavon_revision`). The coordinates come from the backend. A
backend that gives no block box gives no coordinates.
"""

from __future__ import annotations

import hashlib
import html
from dataclasses import dataclass

import fixtures
from backend import Backend, Block, Document, Kind, detect, format_of
from core import (Check, Client, Form, HttpError, Reply, Request, Response, Service, Upload, detail_check, expect,
                  expect_status)

GENERAL = "/general/v0/general"
STRATEGIES = ("auto", "fast", "hi_res", "ocr_only", "vlm")
CHUNKING = ("basic", "by_title")
CHUNK_TYPES = {"CompositeElement", "Table", "TableChunk"}


@dataclass(frozen=True)
class Options:
    coordinates: bool
    chunking: str | None
    max_characters: int


def _options(form: Form) -> Options:
    strategy = (form.value("strategy") or "auto").strip().lower()
    if strategy not in STRATEGIES:
        raise HttpError(422, f"strategy must be one of {', '.join(STRATEGIES)}")
    coordinates = (form.value("coordinates") or "false").strip().lower()
    if coordinates not in ("true", "false"):
        raise HttpError(422, "coordinates must be true or false")
    chunking = (form.value("chunking_strategy") or "").strip().lower() or None
    if chunking not in (None, *CHUNKING):
        raise HttpError(422, f"chunking_strategy must be one of {', '.join(CHUNKING)}")
    raw = (form.value("max_characters") or "500").strip()
    if not raw.isdigit() or int(raw) < 1:
        raise HttpError(422, "max_characters must be a whole number of 1 or more")
    return Options(coordinates == "true", chunking, int(raw))


def _table_html(rows: tuple[tuple[str, ...], ...]) -> str:
    cells = "".join("<tr>" + "".join(f"<td>{html.escape(cell)}</td>" for cell in row) + "</tr>" for row in rows)
    return f"<table>{cells}</table>"


def _element(kind: str, text: str, block: Block, upload: Upload, document: Document, coordinates: bool,
             part: int = 0) -> dict[str, object]:
    metadata: dict[str, object] = {"filename": upload.name, "filetype": document.mime,
                                   "weavon_locator": block.locator, "weavon_revision": document.revision}
    box = block.box
    if box:
        metadata["page_number"] = box.page
    if coordinates and box:
        metadata["coordinates"] = {"points": [[box.left, box.top], [box.left, box.bottom], [box.right, box.bottom], [box.right, box.top]],
                                   "system": "PixelSpace", "layout_width": box.page_width,
                                   "layout_height": box.page_height}
    if block.kind is Kind.TABLE:
        metadata["text_as_html"] = _table_html(block.rows)
    seed = f"{document.revision}\0{block.locator}\0{kind}\0{part}\0{text}".encode("utf-8")
    return {"type": kind, "element_id": hashlib.sha256(seed).hexdigest()[:32], "text": text, "metadata": metadata}


def _split(text: str, limit: int) -> list[str]:
    pieces = []
    while len(text) > limit:
        cut = text.rfind(" ", 1, limit + 1)
        cut = cut if cut > 0 else limit
        pieces.append(text[:cut].rstrip())
        text = text[cut:].lstrip()
    return [*pieces, text] if text else pieces


def _chunks(upload: Upload, document: Document, options: Options) -> list[dict[str, object]]:
    out: list[dict[str, object]] = []
    pending: list[Block] = []

    def emit(kind: str, text: str, first: Block) -> None:
        pieces = _split(text, options.max_characters)
        if kind == "Table" and len(pieces) > 1:
            kind = "TableChunk"
        out.extend(_element(kind, piece, first, upload, document, False, n) for n, piece in enumerate(pieces))

    def flush() -> None:
        if pending:
            emit("CompositeElement", "\n\n".join(block.text for block in pending), pending[0])
            pending.clear()

    for block in document.blocks:
        if block.kind is Kind.TABLE:
            flush()
            emit("Table", block.text, block)
            continue
        new_section = options.chunking == "by_title" and block.kind is Kind.TITLE
        size = sum(len(item.text) + 2 for item in pending) + len(block.text)
        if pending and (new_section or size > options.max_characters):
            flush()
        pending.append(block)
    flush()
    return out


def elements(upload: Upload, document: Document, options: Options) -> list[dict[str, object]]:
    if options.chunking:
        return _chunks(upload, document, options)
    return [_element(block.kind.value, block.text, block, upload, document, options.coordinates)
            for block in document.blocks]


def general(request: Request, backend: Backend) -> Response:
    form = request.form()
    uploads = [upload for upload in form.files if upload.field == "files"]
    if not uploads:
        raise HttpError(400, "the request has no files field")
    options = _options(form)
    results = []
    for upload in uploads:
        source = format_of(upload)
        if source is None:
            mime = detect(upload.data, upload.name, upload.content_type)
            raise HttpError(400, f"{upload.name}: the file type {mime} is not supported")
        results.append(elements(upload, backend.read(upload, source), options))
    return Response.json(results[0] if len(results) == 1 else results)


def healthcheck(_request: Request, _backend: Backend) -> Response:
    return Response.json({"healthcheck": "HEALTHCHECK STATUS: EVERYTHING OK!"})


def _error(status: int, message: str) -> Response:
    return Response.json({"detail": message}, status)


MARKDOWN = fixtures.MARKDOWN.encode()


def _post(client: Client, name: str = "probe.md", data: bytes = MARKDOWN,
          fields: list[tuple[str, str]] | None = None) -> Reply:
    return client.multipart(GENERAL, [("files", name, "application/octet-stream", data)], fields)


def _list(reply: Reply) -> list[dict]:
    expect_status(reply, 200)
    data = reply.json()
    expect(isinstance(data, list) and data and all(isinstance(item, dict) for item in data), f"body {data!r:.200}")
    return data


def _healthcheck(client: Client) -> None:
    reply = client.request("GET", "/healthcheck")
    expect_status(reply, 200)
    expect("EVERYTHING OK" in reply.json().get("healthcheck", ""), f"healthcheck {reply.json()!r}")


def _element_types(client: Client) -> None:
    pairs = {(item.get("type"), item.get("text")) for item in _list(_post(client))}
    wanted = {("Title", fixtures.HEADING), ("NarrativeText", fixtures.PARAGRAPH),
              ("ListItem", fixtures.ITEMS[0]), ("ListItem", fixtures.ITEMS[1]), ("Table", "name value\nalpha 1")}
    expect(wanted <= pairs, f"missing elements {sorted(wanted - pairs)}")


def _element_fields(client: Client) -> None:
    items = _list(_post(client))
    ids = [item.get("element_id") for item in items]
    expect(all(isinstance(i, str) and len(i) == 32 and int(i, 16) >= 0 for i in ids), f"element ids {ids}")
    expect(len(set(ids)) == len(ids), "two elements share an element_id")
    revision = "sha256:" + hashlib.sha256(MARKDOWN).hexdigest()
    for item in items:
        meta = item.get("metadata", {})
        expect(meta.get("filename") == "probe.md", f"filename {meta.get('filename')!r}")
        expect(meta.get("filetype") == "text/markdown", f"filetype {meta.get('filetype')!r}")
        expect(str(meta.get("weavon_locator", "")).startswith("/blocks/"), f"weavon_locator {meta.get('weavon_locator')!r}")
        expect(meta.get("weavon_revision") == revision, f"weavon_revision {meta.get('weavon_revision')!r}")
    table = next(item for item in items if item.get("type") == "Table")
    expect(table["metadata"].get("text_as_html", "").startswith("<table><tr><td>name</td>"), "no text_as_html")


def _stable_ids(client: Client) -> None:
    first = [item.get("element_id") for item in _list(_post(client))]
    expect(first == [item.get("element_id") for item in _list(_post(client))], "element ids change between requests")


def _coordinates_when_present(client: Client) -> None:
    for item in _list(_post(client, fields=[("coordinates", "true")])):
        box = item["metadata"].get("coordinates")
        if box is None:
            continue
        points = box.get("points", [])
        expect(len(points) == 4 and all(len(point) == 2 for point in points), f"points {points}")
        expect(points[0][0] <= points[2][0] and points[0][1] <= points[2][1], f"points {points} are not top-left first")
        expect(box.get("layout_width", 0) > 0 and box.get("layout_height", 0) > 0, f"layout {box}")
        expect(isinstance(box.get("system"), str), "no coordinate system")


def _no_coordinates_by_default(client: Client) -> None:
    expect(all("coordinates" not in item["metadata"] for item in _list(_post(client))), "coordinates without coordinates=true")


def _by_title(client: Client) -> None:
    items = _list(_post(client, fields=[("chunking_strategy", "by_title"), ("max_characters", "40")]))
    expect({item.get("type") for item in items} <= CHUNK_TYPES, f"types {[item.get('type') for item in items]}")
    expect(all(len(item.get("text", "")) <= 40 for item in items), "a chunk is longer than max_characters")
    expect(items[0].get("text", "").startswith(fixtures.HEADING), f"first chunk {items[0].get('text')!r}")


def _basic(client: Client) -> None:
    items = _list(_post(client, fields=[("chunking_strategy", "basic"), ("max_characters", "2000")]))
    composite = [item for item in items if item.get("type") == "CompositeElement"]
    expect(len(composite) == 1, f"{len(composite)} composite elements, expected 1")
    expect(all(text in composite[0]["text"] for text in (fixtures.PARAGRAPH, *fixtures.ITEMS)), "text missing from the chunk")


def _format_check(name: str, filename: str, data: bytes) -> Check:
    def run(client: Client) -> None:
        texts = [item.get("text") for item in _list(_post(client, filename, data))]
        expect(fixtures.PARAGRAPH in texts, f"texts {texts}")
    return Check(name, run)


def _many_files(client: Client) -> None:
    files = [("files", "a.md", "text/markdown", MARKDOWN), ("files", "b.rtf", "application/rtf", fixtures.rtf())]
    reply = client.multipart(GENERAL, files)
    expect_status(reply, 200)
    data = reply.json()
    expect(isinstance(data, list) and len(data) == 2 and all(isinstance(item, list) for item in data), "not two lists")
    expect([group[0]["metadata"]["filename"] for group in data] == ["a.md", "b.rtf"], "lists out of order")


def _untrusted_headers(client: Client) -> None:
    reply = _post(client)
    _list(reply)
    expect(reply.header("x-content-type-options") == "nosniff", "no X-Content-Type-Options: nosniff")
    expect("sandbox" in reply.header("content-security-policy"), "no sandbox Content-Security-Policy")


SERVICE = Service(
    name="unstructured",
    default_port=8000,
    routes={("GET", "/healthcheck"): healthcheck, ("POST", GENERAL): general},
    error=_error,
    failed_status=422,
    contract=(
        Check("healthcheck", _healthcheck),
        Check("element-types", _element_types),
        Check("element-fields-and-provenance", _element_fields),
        Check("element-ids-stable", _stable_ids),
        Check("coordinates-when-present", _coordinates_when_present),
        Check("no-coordinates-by-default", _no_coordinates_by_default),
        Check("chunking-by-title", _by_title),
        Check("chunking-basic", _basic),
        _format_check("docx-elements", "probe.docx", fixtures.docx()),
        _format_check("odt-elements", "probe.odt", fixtures.odt()),
        _format_check("pdf-elements", "probe.pdf", fixtures.pdf()),
        Check("many-files-give-many-lists", _many_files),
        Check("untrusted-content-headers", _untrusted_headers),
        detail_check("no-files-400", 400, lambda c: c.multipart(GENERAL, [], [("strategy", "fast")])),
        detail_check("unsupported-type-400", 400, lambda c: _post(c, "tool.exe", b"MZ\x00\x00")),
        detail_check("broken-docx-422", 422, lambda c: _post(c, "probe.docx", b"PK\x03\x04broken")),
        detail_check("unknown-strategy-422", 422, lambda c: _post(c, fields=[("strategy", "magic")])),
        detail_check("unknown-chunking-422", 422, lambda c: _post(c, fields=[("chunking_strategy", "by_page_magic")])),
        detail_check("zero-max-characters-422", 422,
                      lambda c: _post(c, fields=[("chunking_strategy", "basic"), ("max_characters", "0")])),
        detail_check("bad-coordinates-422", 422, lambda c: _post(c, fields=[("coordinates", "maybe")])),
        detail_check("body-over-limit-413", 413, lambda c: c.oversized("POST", GENERAL, "multipart/form-data; boundary=x")),
        detail_check("unknown-route-404", 404, lambda c: c.request("GET", "/general/v1/general")),
        detail_check("wrong-method-405", 405, lambda c: c.request("GET", GENERAL)),
    ),
)
