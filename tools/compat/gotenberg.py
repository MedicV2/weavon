"""A Gotenberg-compatible shim: Office, HTML and Markdown files to PDF, and PDF merge, through Weavon.

Routes: GET /health, POST /forms/libreoffice/convert, POST /forms/chromium/convert/html,
POST /forms/chromium/convert/markdown and POST /forms/pdfengines/merge. Each response
carries the `Gotenberg-Trace` header of the request, or a new trace identifier.
The HTML and Markdown routes put each uploaded asset that the page names into the
page as a data URI, because Weavon runs with `--sandbox` and reads no other file.
"""

from __future__ import annotations

import base64
import io
import mimetypes
import re
import uuid
import zipfile
from pathlib import Path

import fixtures
from backend import BY_EXTENSION, BY_MIME, PDF, Backend, format_of
from core import (Check, Client, Form, HttpError, Reply, Request, Response, Service, Upload, expect, expect_status,
                  safe_name, status_check)

HEALTH = "/health"
OFFICE = "/forms/libreoffice/convert"
HTML_PAGE = "/forms/chromium/convert/html"
MARKDOWN_PAGE = "/forms/chromium/convert/markdown"
MERGE = "/forms/pdfengines/merge"
HTML = BY_MIME["text/html"]
MARKDOWN = BY_MIME["text/markdown"]
TO_HTML = re.compile(r'\{\{\s*toHTML\s+(?:\.DirPath\s+)?"([^"]+)"\s*\}\}')
ASSET_REFERENCE = re.compile(r"""(\b(?:src|href)\s*=\s*)(["'])([^"']*)\2""", re.IGNORECASE)


def _flag(form: Form, name: str) -> bool:
    value = (form.value(name) or "false").strip().lower()
    if value not in ("true", "false"):
        raise HttpError(400, f"the form field {name!r} must be true or false")
    return value == "true"


def _files(form: Form) -> tuple[Upload, ...]:
    if not form.files:
        raise HttpError(400, "the request has no form file")
    return form.files


def _attachment(request: Request, body: bytes, content_type: str = "application/pdf", suffix: str = "pdf") -> Response:
    wanted = request.header("gotenberg-output-filename").replace('"', "")
    stem = safe_name(wanted) if wanted else str(uuid.uuid4())
    return Response(200, body, content_type, (("Content-Disposition", f'attachment; filename="{stem}.{suffix}"'),))


def _archive(pdfs: list[Upload]) -> bytes:
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
        for upload in pdfs:
            archive.writestr(upload.name, upload.data)
    return buffer.getvalue()


def libreoffice(request: Request, backend: Backend) -> Response:
    form = request.form()
    files = sorted(_files(form), key=lambda upload: upload.name)
    merge = _flag(form, "merge")
    stems = [Path(upload.name).stem for upload in files]
    pdfs = []
    for upload, stem in zip(files, stems):
        source = BY_EXTENSION.get(Path(upload.name).suffix.lower())
        if source is None or source is PDF:
            raise HttpError(400, f"{upload.name}: Weavon does not read this file extension")
        name = f"{stem}.pdf" if stems.count(stem) == 1 else f"{upload.name}.pdf"
        pdfs.append(Upload(upload.field, name, PDF.mime, backend.convert([upload], source, "pdf")))
    if len(pdfs) == 1:
        return _attachment(request, pdfs[0].data)
    if merge:
        return _attachment(request, backend.convert(pdfs, PDF, "pdf"))
    return _attachment(request, _archive(pdfs), "application/zip", "zip")


def _index(form: Form) -> Upload:
    page = next((upload for upload in _files(form) if upload.name == "index.html"), None)
    if page is None:
        raise HttpError(400, "the request has no file named index.html")
    return page


def _inline(text: str, assets: dict[str, Upload]) -> str:
    def swap(match: re.Match[str]) -> str:
        asset = assets.get(match.group(3).removeprefix("./"))
        if asset is None:
            return match.group(0)
        media = mimetypes.guess_type(asset.name)[0] or asset.content_type
        data = base64.b64encode(asset.data).decode("ascii")
        return f"{match.group(1)}{match.group(2)}data:{media};base64,{data}{match.group(2)}"
    return ASSET_REFERENCE.sub(swap, text)


def _page_pdf(request: Request, backend: Backend, page: Upload, text: str, assets: dict[str, Upload]) -> Response:
    html = Upload(page.field, page.name, HTML.mime, _inline(text, assets).encode("utf-8"))
    return _attachment(request, backend.convert([html], HTML, "pdf"))


def chromium_html(request: Request, backend: Backend) -> Response:
    form = request.form()
    page = _index(form)
    assets = {upload.name: upload for upload in form.files if upload is not page}
    return _page_pdf(request, backend, page, page.data.decode("utf-8", "replace"), assets)


def chromium_markdown(request: Request, backend: Backend) -> Response:
    form = request.form()
    page = _index(form)
    markdown = {upload.name: upload for upload in form.files if upload.name.lower().endswith(".md")}
    if not markdown:
        raise HttpError(400, "the request has no Markdown file")

    def render(match: re.Match[str]) -> str:
        upload = markdown.get(match.group(1))
        if upload is None:
            raise HttpError(400, f"index.html names {match.group(1)!r}, and the request has no such Markdown file")
        return backend.convert([upload], MARKDOWN, "html").decode("utf-8", "replace")

    text = TO_HTML.sub(render, page.data.decode("utf-8", "replace"))
    assets = {upload.name: upload for upload in form.files if upload is not page and upload.name not in markdown}
    return _page_pdf(request, backend, page, text, assets)


def merge(request: Request, backend: Backend) -> Response:
    files = sorted(_files(request.form()), key=lambda upload: upload.name)
    if other := [upload.name for upload in files if format_of(upload) is not PDF]:
        raise HttpError(400, f"only PDF files can be merged: {', '.join(other)}")
    return _attachment(request, backend.convert(files, PDF, "pdf"))


def health(_request: Request, backend: Backend) -> Response:
    return Response.json({"status": "up", "details": {"weavon": {"status": "up", "version": backend.version()}}})


def _trace(request: Request, response: Response) -> Response:
    return response.with_headers(("Gotenberg-Trace", request.header("gotenberg-trace") or str(uuid.uuid4())))


def _error(status: int, message: str) -> Response:
    return Response.text(message, status)


def expect_pdf(reply: Reply) -> None:
    expect_status(reply, 200)
    expect(reply.header("content-type").startswith("application/pdf"), f"content type {reply.header('content-type')!r}")
    expect(reply.body.startswith(b"%PDF-"), "the body does not start with %PDF-")
    expect(b"%%EOF" in reply.body[-1024:], "the body has no %%EOF marker at its end")


def _file(name: str, data: bytes) -> tuple[str, str, str, bytes]:
    return ("files", name, "application/octet-stream", data)


def _office(name: str, data: bytes) -> Check:
    return Check(f"libreoffice-{Path(name).suffix[1:]}-to-pdf", lambda c: expect_pdf(c.multipart(OFFICE, [_file(name, data)])))


def _health(client: Client) -> None:
    reply = client.request("GET", HEALTH)
    expect_status(reply, 200)
    expect(reply.json().get("status") == "up", f"health status {reply.json()!r}")


def _merged_office(client: Client) -> None:
    md = fixtures.MARKDOWN.encode()
    expect_pdf(client.multipart(OFFICE, [_file("a.md", md), _file("b.docx", fixtures.docx())], [("merge", "true")]))


def _zip_of_safe_names(client: Client) -> None:
    md = fixtures.MARKDOWN.encode()
    reply = client.multipart(OFFICE, [_file("../../escape.md", md), _file("..\\\\b.rtf", fixtures.rtf())])
    expect_status(reply, 200)
    expect(reply.header("content-type") == "application/zip", f"content type {reply.header('content-type')!r}")
    names = sorted(zipfile.ZipFile(io.BytesIO(reply.body)).namelist())
    expect(names == ["b.pdf", "escape.pdf"], f"archive names {names}")


def _html_with_asset(client: Client) -> None:
    files = [_file("index.html", fixtures.HTML.encode()), ("files", "dot.png", "image/png", fixtures.PNG)]
    expect_pdf(client.multipart(HTML_PAGE, files))


def _markdown_page(client: Client) -> None:
    page = fixtures.MARKDOWN_PAGE.encode()
    expect_pdf(client.multipart(MARKDOWN_PAGE, [_file("index.html", page), _file("body.md", fixtures.MARKDOWN.encode())]))


def _merge_pdfs(client: Client) -> None:
    expect_pdf(client.multipart(MERGE, [_file("b.pdf", fixtures.pdf(("second",))), _file("a.pdf", fixtures.pdf())]))


def _trace_echoed(client: Client) -> None:
    for reply in (client.request("GET", HEALTH, headers={"Gotenberg-Trace": "contract-trace"}),
                  client.request("GET", "/missing", headers={"Gotenberg-Trace": "contract-trace"})):
        expect(reply.header("gotenberg-trace") == "contract-trace", f"trace {reply.header('gotenberg-trace')!r}")


def _trace_generated(client: Client) -> None:
    expect(client.request("GET", HEALTH).header("gotenberg-trace"), "a response without a request trace has no trace")


def _output_filename(client: Client) -> None:
    reply = client.multipart(OFFICE, [_file("a.md", b"# A\n")], headers={"Gotenberg-Output-Filename": "report"})
    expect_pdf(reply)
    disposition = reply.header("content-disposition")
    expect(disposition == 'attachment; filename="report.pdf"', f"content disposition {disposition!r}")


def _untrusted_headers(client: Client) -> None:
    reply = client.multipart(OFFICE, [_file("a.md", b"# A\n")])
    expect_pdf(reply)
    expect(reply.header("x-content-type-options") == "nosniff", "no X-Content-Type-Options: nosniff")
    expect("sandbox" in reply.header("content-security-policy"), "no sandbox Content-Security-Policy")


SERVICE = Service(
    name="gotenberg",
    default_port=3000,
    routes={
        ("GET", HEALTH): health,
        ("POST", OFFICE): libreoffice,
        ("POST", HTML_PAGE): chromium_html,
        ("POST", MARKDOWN_PAGE): chromium_markdown,
        ("POST", MERGE): merge,
    },
    error=_error,
    failed_status=400,
    finish=_trace,
    contract=(
        Check("health", _health),
        _office("probe.docx", fixtures.docx()),
        _office("probe.odt", fixtures.odt()),
        _office("probe.rtf", fixtures.rtf()),
        _office("probe.md", fixtures.MARKDOWN.encode()),
        Check("libreoffice-merge-to-one-pdf", _merged_office),
        Check("libreoffice-many-files-to-zip-with-safe-names", _zip_of_safe_names),
        Check("chromium-html-with-asset", _html_with_asset),
        Check("chromium-markdown", _markdown_page),
        Check("pdfengines-merge", _merge_pdfs),
        Check("trace-header-echoed", _trace_echoed),
        Check("trace-header-generated", _trace_generated),
        Check("output-filename-header", _output_filename),
        Check("untrusted-content-headers", _untrusted_headers),
        status_check("unsupported-extension-400", 400, lambda c: c.multipart(OFFICE, [_file("tool.exe", b"MZ")])),
        status_check("broken-docx-400", 400, lambda c: c.multipart(OFFICE, [_file("probe.docx", b"PK\x03\x04broken")])),
        status_check("no-files-400", 400, lambda c: c.multipart(OFFICE, [], [("merge", "true")])),
        status_check("not-multipart-400", 400,
                     lambda c: c.request("POST", OFFICE, b"{}", {"Content-Type": "application/json"})),
        status_check("html-without-index-400", 400,
                     lambda c: c.multipart(HTML_PAGE, [_file("page.html", fixtures.HTML.encode())])),
        status_check("markdown-names-missing-file-400", 400,
                     lambda c: c.multipart(MARKDOWN_PAGE, [_file("index.html", fixtures.MARKDOWN_PAGE.encode()),
                                                           _file("other.md", b"# Other\n")])),
        status_check("merge-rejects-non-pdf-400", 400,
                     lambda c: c.multipart(MERGE, [_file("a.pdf", fixtures.pdf()), _file("b.md", b"# B\n")])),
        status_check("body-over-limit-413", 413, lambda c: c.oversized("POST", OFFICE, "multipart/form-data; boundary=x")),
        status_check("unknown-route-404", 404, lambda c: c.request("GET", "/forms/unknown")),
        status_check("wrong-method-405", 405, lambda c: c.request("GET", OFFICE)),
    ),
)
