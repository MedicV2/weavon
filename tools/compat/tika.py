"""An Apache Tika server compatible shim: text, metadata and type detection through Weavon.

Routes: GET /tika, PUT /tika, PUT /meta, PUT /rmeta and PUT /rmeta/HANDLER (text, html,
markdown, json or ignore), and PUT /detect/stream. The request body is the document.
The type comes from the magic bytes, the Content-Disposition file name, and then
the Content-Type header. PUT /detect/stream ignores the Content-Type header.
The `q` values of the Accept header choose the answer type, and `q=0` refuses a type.
"""

from __future__ import annotations

import email.message
import hashlib
import json
import re
from collections.abc import Mapping

import fixtures
from backend import BY_MIME, Backend, Document, Format, Target, detect
from core import (Check, Client, HttpError, Reply, Request, Response, Service, Upload, expect, expect_status,
                  html_page, safe_name, status_check)

TEXT_TYPES: Mapping[str, Target] = {"text/plain": "plain", "text/html": "html", "text/markdown": "markdown"}
RMETA: Mapping[str, Target | None] = {"text": "plain", "html": "html", "markdown": "markdown", "json": None, "ignore": None}
DUBLIN_CORE = {"title": "dc:title", "author": "dc:creator", "date": "dcterms:created",
               "subject": "dc:subject", "description": "dc:description"}
JSON = ("application/json",)
QVALUE = re.compile(r"0(\.[0-9]{0,3})?|1(\.0{0,3})?")


def _media_range(part: str) -> tuple[str, float]:
    media, *params = (field.strip().lower() for field in part.split(";"))
    quality = 1.0
    for param in params:
        key, _, value = (half.strip() for half in param.partition("="))
        if key == "q":
            if not QVALUE.fullmatch(value):
                raise HttpError(400, f"bad q value in Accept: {part.strip()}")
            quality = float(value)
    return media, quality


def _specificity(media: str, offer: str) -> int:
    if media == offer:
        return 2
    if media.endswith("/*") and offer.startswith(media[:-1]):
        return 1
    return 0 if media == "*/*" else -1


def _accepted(request: Request, offers: tuple[str, ...]) -> str:
    ranges = [_media_range(part) for part in request.header("accept").split(",") if part.strip()]
    if not ranges:
        return offers[0]
    ranked = []
    for index, offer in enumerate(offers):
        specificity, first, quality = max((_specificity(media, offer), -position, quality)
                                          for position, (media, quality) in enumerate(ranges))
        if specificity >= 0 and quality > 0:
            ranked.append((quality, first, -index, offer))
    if not ranked:
        raise HttpError(406, f"this route answers with {', '.join(offers)}")
    return max(ranked)[3]


def _filename(request: Request) -> str:
    holder = email.message.Message()
    holder["Content-Disposition"] = request.header("content-disposition")
    name = holder.get_filename()
    return safe_name(name) if name else ""


def _source(request: Request) -> tuple[Upload, Format]:
    name = _filename(request)
    declared = request.header("content-type")
    mime = detect(request.body, name, declared)
    source = BY_MIME.get(mime)
    if source is None:
        raise HttpError(415, f"Weavon does not read {mime}")
    return Upload("body", name or "input", declared, request.body), source


def _metadata(upload: Upload, source: Format, document: Document) -> dict[str, object]:
    meta: dict[str, object] = {
        "Content-Type": source.mime,
        "Content-Length": str(len(upload.data)),
        "X-TIKA:Parsed-By": ["weavon"],
        "weavon:revision": document.revision,
    }
    if upload.name != "input":
        meta["resourceName"] = upload.name
    for key, value in document.metadata.items():
        meta[DUBLIN_CORE.get(key, f"weavon:{key}")] = value
    return meta


def greeting(_request: Request, backend: Backend) -> Response:
    return Response.text(f"This is a Tika-compatible server ({backend.version()}). Please PUT\n")


def tika(request: Request, backend: Backend) -> Response:
    accept = _accepted(request, tuple(TEXT_TYPES))
    upload, source = _source(request)
    text = backend.convert([upload], source, TEXT_TYPES[accept]).decode("utf-8", "replace")
    if accept == "text/html":
        text = html_page(text, upload.name)
    return Response.text(text, content_type=f"{accept}; charset=UTF-8")


def meta(request: Request, backend: Backend) -> Response:
    _accepted(request, JSON)
    upload, source = _source(request)
    return Response.json(_metadata(upload, source, backend.read(upload, source)))


def _rmeta(handler: str):
    def route(request: Request, backend: Backend) -> Response:
        _accepted(request, JSON)
        upload, source = _source(request)
        document = backend.read(upload, source)
        result = _metadata(upload, source, document)
        target = RMETA[handler]
        if target == "html":
            result["X-TIKA:content"] = html_page(backend.convert([upload], source, target).decode("utf-8", "replace"), upload.name)
        elif target is not None:
            result["X-TIKA:content"] = backend.convert([upload], source, target).decode("utf-8", "replace")
        elif handler == "json":
            blocks = [{"type": block.kind.value, "text": block.text, "weavon_locator": block.locator} for block in document.blocks]
            result["X-TIKA:content"] = json.dumps(blocks, ensure_ascii=False)
        return Response.json([result])
    return route


def detect_stream(request: Request, _backend: Backend) -> Response:
    return Response.text(detect(request.body, _filename(request)))


def _error(status: int, message: str) -> Response:
    return Response.text(message, status)


MARKDOWN = fixtures.MARKDOWN.encode()
DOCX = "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
ODT = "application/vnd.oasis.opendocument.text"


def _put(client: Client, path: str, body: bytes, content_type: str, accept: str = "", name: str = "") -> Reply:
    headers = {"Content-Type": content_type}
    if accept:
        headers["Accept"] = accept
    if name:
        headers["Content-Disposition"] = f'attachment; filename="{name}"'
    return client.request("PUT", path, body, headers)


def _text_check(name: str, body: bytes, content_type: str, accept: str, wanted: str, filename: str = "") -> Check:
    def run(client: Client) -> None:
        reply = _put(client, "/tika", body, content_type, accept, filename)
        expect_status(reply, 200)
        expect(reply.header("content-type").startswith(accept or "text/plain"), f"content type {reply.header('content-type')!r}")
        expect(wanted in reply.text(), f"{wanted!r} is not in {reply.text()[:200]!r}")
    return Check(name, run)


def _greeting(client: Client) -> None:
    reply = client.request("GET", "/tika")
    expect_status(reply, 200)
    expect("Tika" in reply.text(), f"greeting {reply.text()!r}")


def _meta_json(client: Client) -> None:
    reply = _put(client, "/meta", MARKDOWN, "text/markdown", "application/json")
    expect_status(reply, 200)
    data = reply.json()
    expect(data.get("dc:title") == fixtures.TITLE, f"dc:title {data.get('dc:title')!r}")
    expect(data.get("dc:creator") == fixtures.AUTHOR, f"dc:creator {data.get('dc:creator')!r}")
    expect(data.get("Content-Type") == "text/markdown", f"Content-Type {data.get('Content-Type')!r}")
    expect(data.get("weavon:revision") == "sha256:" + hashlib.sha256(MARKDOWN).hexdigest(), "no weavon:revision of the body")


def _meta_docx_type(client: Client) -> None:
    reply = _put(client, "/meta", fixtures.docx(), DOCX, "application/json")
    expect_status(reply, 200)
    expect(reply.json().get("Content-Type") == DOCX, f"Content-Type {reply.json().get('Content-Type')!r}")


def _rmeta_list(client: Client, handler: str) -> dict:
    reply = _put(client, f"/rmeta/{handler}", MARKDOWN, "text/markdown", "application/json")
    expect_status(reply, 200)
    data = reply.json()
    expect(isinstance(data, list) and len(data) == 1 and isinstance(data[0], dict), f"rmeta body {data!r:.200}")
    return data[0]


def _rmeta_text(client: Client) -> None:
    item = _rmeta_list(client, "text")
    expect(fixtures.PARAGRAPH in item.get("X-TIKA:content", ""), "X-TIKA:content has no paragraph text")
    expect(item.get("dc:title") == fixtures.TITLE, f"dc:title {item.get('dc:title')!r}")


def _rmeta_json(client: Client) -> None:
    blocks = json.loads(_rmeta_list(client, "json").get("X-TIKA:content", "null"))
    expect(isinstance(blocks, list) and blocks, "X-TIKA:content is not a JSON list of blocks")
    expect({"type": "Title", "text": fixtures.HEADING, "weavon_locator": "/blocks/0"} in blocks, f"blocks {blocks!r:.300}")


def _rmeta_ignore(client: Client) -> None:
    expect("X-TIKA:content" not in _rmeta_list(client, "ignore"), "the ignore handler gave content")


def _detect_check(name: str, body: bytes, wanted: str, filename: str = "") -> Check:
    def run(client: Client) -> None:
        reply = _put(client, "/detect/stream", body, "application/octet-stream", name=filename)
        expect_status(reply, 200)
        expect(reply.text() == wanted, f"detected {reply.text()!r}, expected {wanted!r}")
    return Check(name, run)


def _untrusted_headers(client: Client) -> None:
    reply = _put(client, "/tika", fixtures.HTML.encode(), "text/html", "text/html")
    expect_status(reply, 200)
    expect(fixtures.PARAGRAPH in reply.text(), "the reply has no document text")
    expect(reply.header("x-content-type-options") == "nosniff", "no X-Content-Type-Options: nosniff")
    expect("sandbox" in reply.header("content-security-policy"), "no sandbox Content-Security-Policy")


SERVICE = Service(
    name="tika",
    default_port=9998,
    routes={
        ("GET", "/tika"): greeting,
        ("PUT", "/tika"): tika,
        ("PUT", "/meta"): meta,
        ("PUT", "/rmeta"): _rmeta("html"),
        **{("PUT", f"/rmeta/{handler}"): _rmeta(handler) for handler in RMETA},
        ("PUT", "/detect/stream"): detect_stream,
    },
    error=_error,
    failed_status=422,
    contract=(
        Check("greeting", _greeting),
        _text_check("markdown-to-text", MARKDOWN, "text/markdown", "text/plain", fixtures.PARAGRAPH),
        _text_check("markdown-to-html", MARKDOWN, "text/markdown", "text/html", f"{fixtures.PARAGRAPH}</p>"),
        _text_check("markdown-to-markdown", MARKDOWN, "text/markdown", "text/markdown", f"# {fixtures.HEADING}"),
        _text_check("no-accept-means-text", MARKDOWN, "text/markdown", "", fixtures.PARAGRAPH),
        _text_check("docx-to-text", fixtures.docx(), DOCX, "text/plain", fixtures.PARAGRAPH),
        _text_check("odt-to-text", fixtures.odt(), ODT, "text/plain", fixtures.PARAGRAPH),
        _text_check("pdf-to-text", fixtures.pdf(), "application/pdf", "text/plain", fixtures.PARAGRAPH),
        _text_check("type-from-content-disposition", MARKDOWN, "application/octet-stream", "text/markdown",
                    f"# {fixtures.HEADING}", "probe.md"),
        Check("meta-json", _meta_json),
        Check("meta-docx-type", _meta_docx_type),
        Check("rmeta-text", _rmeta_text),
        Check("rmeta-json", _rmeta_json),
        Check("rmeta-ignore", _rmeta_ignore),
        _detect_check("detect-by-file-name", b"plain words", DOCX, "probe.docx"),
        _detect_check("detect-pdf-by-magic", fixtures.pdf(), "application/pdf"),
        _detect_check("detect-odt-in-zip", fixtures.odt(), ODT),
        _detect_check("detect-png-by-magic", fixtures.PNG, "image/png", "picture.docx"),
        _detect_check("detect-unknown-binary", bytes(range(256)), "application/octet-stream"),
        Check("untrusted-content-headers", _untrusted_headers),
        status_check("unsupported-type-415", 415, lambda c: _put(c, "/tika", fixtures.PNG, "image/png", "text/plain")),
        status_check("not-acceptable-406", 406, lambda c: _put(c, "/tika", MARKDOWN, "text/markdown", "image/png")),
        status_check("broken-docx-422", 422, lambda c: _put(c, "/tika", b"PK\x03\x04broken", DOCX, "text/plain")),
        status_check("body-over-limit-413", 413, lambda c: c.oversized("PUT", "/tika", "text/plain")),
        status_check("unknown-rmeta-handler-404", 404, lambda c: _put(c, "/rmeta/xls", MARKDOWN, "text/markdown")),
        status_check("wrong-method-405", 405, lambda c: c.request("POST", "/tika", MARKDOWN)),
    ),
)
