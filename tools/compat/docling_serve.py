"""A docling-serve compatible shim: one document to Markdown, JSON, HTML and text through Weavon.

Routes: GET /health, POST /v1/convert/file (multipart `files` with the option fields)
and POST /v1/convert/source (JSON `sources` or `file_sources` with base64 data).
The shim fetches no URL. A `http` source gets 403, so a request cannot make the
server reach the network. `page_range` filters the items of `json_content` that
have a page. The other outputs cover the whole document. `do_ocr` must be true
or false and has no effect, because Weavon reads the text layer.
"""

from __future__ import annotations

import base64
import binascii
import hashlib
import json
import time
import urllib.parse
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path

import fixtures
from backend import Backend, ConversionFailed, Document, Kind, Target, detect, format_of
from core import (Check, Client, HttpError, Reply, Request, Response, Service, Upload, detail_check, expect,
                  expect_status, html_page, safe_name)

FILE = "/v1/convert/file"
SOURCE = "/v1/convert/source"
TARGETS: Mapping[str, Target | None] = {"md": "markdown", "json": None, "html": "html", "text": "plain"}
FIELDS = {"md": "md_content", "json": "json_content", "html": "html_content", "text": "text_content"}
LABELS = {Kind.TITLE: "section_header", Kind.NARRATIVE: "text", Kind.LIST_ITEM: "list_item"}
LAST_PAGE = 2**63 - 1


@dataclass(frozen=True)
class Options:
    to_formats: tuple[str, ...]
    page_range: tuple[int, int]


def _boolean(value: object, name: str) -> bool:
    if isinstance(value, bool):
        return value
    if isinstance(value, str) and value.strip().lower() in ("true", "false"):
        return value.strip().lower() == "true"
    raise HttpError(422, f"{name} must be true or false")


def _options(to_formats: object, do_ocr: object, page_range: object) -> Options:
    values = to_formats if isinstance(to_formats, list) else [to_formats or "md"]
    formats = tuple(part.strip() for value in values for part in str(value).split(",") if part.strip())
    if not formats or (unknown := [name for name in formats if name not in TARGETS]):
        raise HttpError(422, f"to_formats must name md, json, html or text, not {', '.join(unknown or ['nothing'])}")
    if do_ocr is not None:
        _boolean(do_ocr, "do_ocr")
    pages = page_range if page_range is not None else [1, LAST_PAGE]
    try:
        first, last = (int(page) for page in pages)
    except (TypeError, ValueError):
        raise HttpError(422, "page_range must be two page numbers") from None
    if not 1 <= first <= last:
        raise HttpError(422, f"page_range {first}..{last} is not an ascending range that starts at page 1 or later")
    return Options(tuple(dict.fromkeys(formats)), (first, last))


def _json_content(upload: Upload, document: Document, pages: tuple[int, int]) -> dict[str, object]:
    texts: list[dict[str, object]] = []
    tables: list[dict[str, object]] = []
    sizes: dict[int, dict[str, object]] = {}
    for block in document.blocks:
        box = block.box
        if box and not pages[0] <= box.page <= pages[1]:
            continue
        prov = []
        if box:
            sizes[box.page] = {"page_no": box.page, "size": {"width": box.page_width, "height": box.page_height}}
            prov = [{"page_no": box.page, "bbox": {"l": box.left, "t": box.top, "r": box.right, "b": box.bottom,
                                                   "coord_origin": "TOPLEFT"}, "charspan": [0, len(block.text)]}]
        if block.kind is Kind.TABLE:
            grid = [[{"text": cell} for cell in row] for row in block.rows]
            tables.append({"self_ref": f"#/tables/{len(tables)}", "label": "table", "prov": prov,
                           "weavon_locator": block.locator,
                           "data": {"num_rows": len(grid), "num_cols": max(map(len, grid), default=0), "grid": grid}})
            continue
        item: dict[str, object] = {"self_ref": f"#/texts/{len(texts)}", "label": LABELS[block.kind], "text": block.text,
                                   "orig": block.text, "prov": prov, "weavon_locator": block.locator}
        if block.kind is Kind.TITLE:
            item["level"] = block.level
        texts.append(item)
    return {"schema_name": "DoclingDocument", "version": "1.0.0", "name": Path(upload.name).stem,
            "origin": {"filename": upload.name, "mimetype": document.mime}, "weavon_revision": document.revision,
            "texts": texts, "tables": tables, "pages": {str(page): sizes[page] for page in sorted(sizes)}}


def _convert(upload: Upload, options: Options, backend: Backend) -> Response:
    started = time.monotonic()
    document: dict[str, object] = {"filename": upload.name, **{field: None for field in FIELDS.values()},
                                   "doctags_content": None}
    errors = []
    try:
        source = format_of(upload)
        if source is None:
            raise ConversionFailed(f"Weavon does not read {detect(upload.data, upload.name, upload.content_type)}")
        for name in options.to_formats:
            target = TARGETS[name]
            if target is None:
                document[FIELDS[name]] = _json_content(upload, backend.read(upload, source), options.page_range)
                continue
            text = backend.convert([upload], source, target).decode("utf-8", "replace")
            document[FIELDS[name]] = html_page(text, Path(upload.name).stem) if target == "html" else text
        status = "success"
    except ConversionFailed as error:
        status = "failure"
        errors.append({"component_type": "document_backend", "module_name": "weavon", "error_message": str(error)})
    return Response.json({"document": document, "status": status, "errors": errors,
                          "processing_time": round(time.monotonic() - started, 6), "timings": {}})


def health(_request: Request, _backend: Backend) -> Response:
    return Response.json({"status": "ok"})


def convert_file(request: Request, backend: Backend) -> Response:
    form = request.form()
    if len(form.files) != 1:
        raise HttpError(422, f"send one file in the files field, not {len(form.files)}")
    options = _options(list(form.fields.get("to_formats", ())) or None, form.value("do_ocr"),
                       form.fields.get("page_range"))
    return _convert(form.files[0], options, backend)


def _sources(body: Mapping[str, object]) -> list[Mapping[str, object]]:
    listed = body.get("sources", [])
    files = body.get("file_sources", [])
    remote = body.get("http_sources", [])
    if not all(isinstance(value, list) for value in (listed, files, remote)):
        raise HttpError(422, "sources, file_sources and http_sources must be lists")
    sources = [*listed, *({"kind": "file", **item} for item in files if isinstance(item, dict)),
               *({"kind": "http", **item} for item in remote if isinstance(item, dict))]
    if not all(isinstance(source, dict) for source in sources):
        raise HttpError(422, "each source must be an object")
    return sources


def _file_source(source: Mapping[str, object]) -> Upload:
    data, name = source.get("base64_string"), source.get("filename")
    if not isinstance(data, str) or not isinstance(name, str):
        raise HttpError(422, "a file source needs base64_string and filename strings")
    try:
        raw = base64.b64decode(data, validate=True)
    except (binascii.Error, ValueError):
        raise HttpError(422, f"the base64_string of {name!r} is not valid base64") from None
    return Upload("sources", safe_name(name), "", raw)


def convert_source(request: Request, backend: Backend) -> Response:
    try:
        body = json.loads(request.body)
    except ValueError:
        raise HttpError(422, "the request body is not JSON") from None
    if not isinstance(body, dict):
        raise HttpError(422, "the request body must be a JSON object")
    sources = _sources(body)
    for source in sources:
        if source.get("kind") == "http":
            scheme = urllib.parse.urlsplit(str(source.get("url", ""))).scheme.lower()
            if scheme not in ("http", "https"):
                raise HttpError(400, f"the URL scheme {scheme!r} is not supported")
            raise HttpError(403, "this server works offline and fetches no URL; send the file as a base64 file source")
        if source.get("kind") != "file":
            raise HttpError(422, f"the source kind {source.get('kind')!r} is not supported")
    if len(sources) != 1:
        raise HttpError(422, f"send one source, not {len(sources)}")
    options = body.get("options", {})
    if not isinstance(options, dict):
        raise HttpError(422, "options must be a JSON object")
    parsed = _options(options.get("to_formats"), options.get("do_ocr"), options.get("page_range"))
    return _convert(_file_source(sources[0]), parsed, backend)


def _error(status: int, message: str) -> Response:
    return Response.json({"detail": message}, status)


MARKDOWN = fixtures.MARKDOWN.encode()


def _file(client: Client, name: str, data: bytes, fields: list[tuple[str, str]] | None = None) -> Reply:
    return client.multipart(FILE, [("files", name, "application/octet-stream", data)], fields)


def _source(client: Client, body: object) -> Reply:
    return client.request("POST", SOURCE, json.dumps(body).encode(), {"Content-Type": "application/json"})


def _base64_source(name: str, data: bytes) -> dict[str, str]:
    return {"base64_string": base64.b64encode(data).decode("ascii"), "filename": name}


def _success(reply: Reply) -> dict:
    expect_status(reply, 200)
    data = reply.json()
    expect(data.get("status") == "success", f"status {data.get('status')!r}, errors {data.get('errors')!r}")
    expect(data.get("errors") == [], f"errors {data.get('errors')!r}")
    expect(isinstance(data.get("processing_time"), (int, float)), "no processing_time number")
    expect(isinstance(data.get("timings"), dict), "no timings object")
    return data["document"]


def _health(client: Client) -> None:
    reply = client.request("GET", "/health")
    expect_status(reply, 200)
    expect(reply.json() == {"status": "ok"}, f"health {reply.json()!r}")


def _markdown_by_default(client: Client) -> None:
    document = _success(_file(client, "probe.md", MARKDOWN))
    expect(document.get("filename") == "probe.md", f"filename {document.get('filename')!r}")
    expect(fixtures.PARAGRAPH in (document.get("md_content") or ""), "md_content has no paragraph text")
    expect(document.get("json_content") is None and document.get("html_content") is None, "an output that was not asked")


def _all_formats(client: Client) -> None:
    fields = [("to_formats", name) for name in TARGETS]
    document = _success(_file(client, "probe.md", MARKDOWN, fields))
    expect(f"# {fixtures.HEADING}" in (document.get("md_content") or ""), "md_content has no heading")
    expect("<html" in (document.get("html_content") or ""), "html_content is not an HTML page")
    expect(fixtures.PARAGRAPH in (document.get("text_content") or ""), "text_content has no paragraph text")
    tree = document.get("json_content") or {}
    expect(tree.get("schema_name") == "DoclingDocument", f"schema_name {tree.get('schema_name')!r}")
    labels = [(item.get("label"), item.get("text")) for item in tree.get("texts", [])]
    expect(("section_header", fixtures.HEADING) in labels and ("list_item", fixtures.ITEMS[0]) in labels, f"texts {labels}")
    expect(tree["texts"][0].get("weavon_locator") == "/blocks/0", "the first text has no weavon_locator /blocks/0")
    grid = [[cell.get("text") for cell in row] for row in tree.get("tables", [{}])[0].get("data", {}).get("grid", [])]
    expect(grid == [["name", "value"], ["alpha", "1"]], f"table grid {grid}")
    expect(tree.get("weavon_revision") == "sha256:" + hashlib.sha256(MARKDOWN).hexdigest(), "no weavon_revision")


def _format_check(name: str, filename: str, data: bytes, to: str, field: str) -> Check:
    def run(client: Client) -> None:
        document = _success(_file(client, filename, data, [("to_formats", to)]))
        expect(fixtures.PARAGRAPH in (document.get(field) or ""), f"{field} has no paragraph text")
    return Check(name, run)


def _options_accepted(client: Client) -> None:
    _success(_file(client, "probe.md", MARKDOWN, [("do_ocr", "true"), ("page_range", "1"), ("page_range", "1")]))


def _source_file(client: Client) -> None:
    document = _success(_source(client, {"sources": [{"kind": "file", **_base64_source("probe.md", MARKDOWN)}]}))
    expect(fixtures.PARAGRAPH in (document.get("md_content") or ""), "md_content has no paragraph text")


def _legacy_file_sources(client: Client) -> None:
    body = {"options": {"to_formats": ["text"]}, "file_sources": [_base64_source("probe.docx", fixtures.docx())]}
    expect(fixtures.PARAGRAPH in (_success(_source(client, body)).get("text_content") or ""), "no text_content")


def _failure_check(name: str, filename: str, data: bytes) -> Check:
    def run(client: Client) -> None:
        reply = _file(client, filename, data)
        expect_status(reply, 200)
        result = reply.json()
        expect(result.get("status") == "failure" and result.get("errors"), f"status {result.get('status')!r}")
    return Check(name, run)


def _untrusted_headers(client: Client) -> None:
    reply = _file(client, "probe.md", MARKDOWN, [("to_formats", "html")])
    _success(reply)
    expect(reply.header("x-content-type-options") == "nosniff", "no X-Content-Type-Options: nosniff")
    expect("sandbox" in reply.header("content-security-policy"), "no sandbox Content-Security-Policy")


SERVICE = Service(
    name="docling",
    default_port=5001,
    routes={("GET", "/health"): health, ("POST", FILE): convert_file, ("POST", SOURCE): convert_source},
    error=_error,
    failed_status=422,
    contract=(
        Check("health", _health),
        Check("file-markdown-by-default", _markdown_by_default),
        Check("file-all-formats", _all_formats),
        _format_check("file-docx-to-md", "probe.docx", fixtures.docx(), "md", "md_content"),
        _format_check("file-odt-to-html", "probe.odt", fixtures.odt(), "html", "html_content"),
        _format_check("file-pdf-to-text", "probe.pdf", fixtures.pdf(), "text", "text_content"),
        Check("file-ocr-and-page-range-accepted", _options_accepted),
        Check("source-base64-file", _source_file),
        Check("source-legacy-file-sources", _legacy_file_sources),
        _failure_check("unsupported-file-is-a-failure-result", "tool.exe", b"MZ\x00\x00"),
        _failure_check("broken-docx-is-a-failure-result", "probe.docx", b"PK\x03\x04broken"),
        Check("untrusted-content-headers", _untrusted_headers),
        detail_check("source-http-url-403", 403,
                      lambda c: _source(c, {"sources": [{"kind": "http", "url": "http://169.254.169.254/latest/meta-data"}]})),
        detail_check("source-https-url-403", 403,
                      lambda c: _source(c, {"http_sources": [{"url": "https://example.com/report.pdf"}]})),
        detail_check("source-file-url-400", 400,
                      lambda c: _source(c, {"sources": [{"kind": "http", "url": "file:///etc/passwd"}]})),
        detail_check("source-bad-base64-422", 422,
                      lambda c: _source(c, {"sources": [{"kind": "file", "base64_string": "*!", "filename": "a.md"}]})),
        detail_check("source-not-json-422", 422,
                      lambda c: c.request("POST", SOURCE, b"nope", {"Content-Type": "application/json"})),
        detail_check("unknown-to-format-422", 422, lambda c: _file(c, "probe.md", MARKDOWN, [("to_formats", "pptx")])),
        detail_check("descending-page-range-422", 422,
                      lambda c: _file(c, "probe.md", MARKDOWN, [("page_range", "3"), ("page_range", "1")])),
        detail_check("no-file-422", 422, lambda c: c.multipart(FILE, [], [("to_formats", "md")])),
        detail_check("two-files-422", 422, lambda c: c.multipart(FILE, [("files", "a.md", "text/markdown", MARKDOWN),
                                                                         ("files", "b.md", "text/markdown", MARKDOWN)])),
        detail_check("body-over-limit-413", 413, lambda c: c.oversized("POST", FILE, "multipart/form-data; boundary=x")),
        detail_check("unknown-route-404", 404, lambda c: c.request("GET", "/v1/convert/missing")),
        detail_check("wrong-method-405", 405, lambda c: c.request("GET", FILE)),
    ),
)
