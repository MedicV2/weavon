from __future__ import annotations

import email.parser
import email.policy
import html
import http.client
import json
import socket
import sys
import threading
import traceback
import urllib.parse
import uuid
from collections.abc import Callable, Iterator, Mapping
from contextlib import contextmanager
from dataclasses import dataclass
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from backend import Backend

MAX_BODY = 64 << 20
MAX_PARTS = 256
DRAIN_SECONDS = 1.0
SAFETY_HEADERS = (
    ("X-Content-Type-Options", "nosniff"),
    ("Content-Security-Policy", "default-src 'none'; sandbox"),
    ("Cache-Control", "no-store"),
)


class HttpError(Exception):
    def __init__(self, status: int, message: str) -> None:
        super().__init__(message)
        self.status = status
        self.message = message


@dataclass(frozen=True)
class Upload:
    field: str
    name: str
    content_type: str
    data: bytes


@dataclass(frozen=True)
class Form:
    fields: Mapping[str, tuple[str, ...]]
    files: tuple[Upload, ...]

    def value(self, name: str) -> str | None:
        values = self.fields.get(name)
        return values[-1] if values else None


@dataclass(frozen=True)
class Request:
    method: str
    path: str
    query: Mapping[str, list[str]]
    headers: Mapping[str, str]
    body: bytes

    def header(self, name: str) -> str:
        return self.headers.get(name.lower(), "")

    def form(self) -> Form:
        return parse_multipart(self.header("content-type"), self.body)


@dataclass(frozen=True)
class Response:
    status: int
    body: bytes
    content_type: str
    headers: tuple[tuple[str, str], ...] = ()

    @staticmethod
    def json(value: object, status: int = 200, headers: tuple[tuple[str, str], ...] = ()) -> Response:
        return Response(status, json.dumps(value, ensure_ascii=False).encode("utf-8"), "application/json", headers)

    @staticmethod
    def text(value: str, status: int = 200, content_type: str = "text/plain; charset=UTF-8") -> Response:
        return Response(status, value.encode("utf-8"), content_type)

    def with_headers(self, *headers: tuple[str, str]) -> Response:
        return Response(self.status, self.body, self.content_type, self.headers + headers)


Handler = Callable[[Request, "Backend"], Response]


def _same(_request: Request, response: Response) -> Response:
    return response


@dataclass(frozen=True)
class Service:
    name: str
    default_port: int
    routes: Mapping[tuple[str, str], Handler]
    error: Callable[[int, str], Response]
    contract: tuple[Check, ...]
    failed_status: int
    finish: Callable[[Request, Response], Response] = _same


def html_page(fragment: str, title: str) -> str:
    return (f'<!DOCTYPE html>\n<html><head><meta charset="utf-8"><title>{html.escape(title)}</title></head>\n'
            f"<body>\n{fragment}</body></html>\n")


def safe_name(raw: str) -> str:
    name = raw.replace("\\", "/").rsplit("/", 1)[-1]
    name = "".join(ch for ch in name if ch.isprintable()).strip()
    if name in ("", ".", "..") or len(name.encode("utf-8")) > 255:
        raise HttpError(400, f"the upload name {raw!r} is not a valid file name")
    return name


def parse_multipart(content_type: str, body: bytes) -> Form:
    if not content_type.lower().startswith("multipart/form-data") or "boundary=" not in content_type:
        raise HttpError(400, "the request must be multipart/form-data with a boundary")
    head = f"Content-Type: {content_type}\r\nMIME-Version: 1.0\r\n\r\n".encode("latin-1", "replace")
    message = email.parser.BytesParser(policy=email.policy.HTTP).parsebytes(head + body)
    parts = message.get_payload() if message.is_multipart() else None
    if not isinstance(parts, list):
        raise HttpError(400, "the multipart body has no parts")
    if len(parts) > MAX_PARTS:
        raise HttpError(400, f"the multipart body has more than {MAX_PARTS} parts")
    fields: dict[str, list[str]] = {}
    files: list[Upload] = []
    for part in parts:
        name = part.get_param("name", header="content-disposition")
        if not isinstance(name, str):
            raise HttpError(400, "a multipart part has no form field name")
        data = part.get_payload(decode=True) or b""
        filename = part.get_filename()
        if filename is None:
            fields.setdefault(name, []).append(data.decode("utf-8", "replace"))
        else:
            files.append(Upload(name, safe_name(filename), part.get_content_type(), data))
    names = [upload.name for upload in files]
    if len(names) != len(set(names)):
        raise HttpError(400, "two uploads have the same file name")
    return Form({key: tuple(values) for key, values in fields.items()}, tuple(files))


def _read_body(handler: BaseHTTPRequestHandler, limit: int) -> bytes:
    if "chunked" in handler.headers.get("Transfer-Encoding", "").lower():
        body = bytearray()
        while True:
            line = handler.rfile.readline(1024)
            try:
                size = int(line.split(b";", 1)[0].strip(), 16)
            except ValueError:
                raise HttpError(400, "the chunked body has a bad chunk size") from None
            if size == 0:
                while handler.rfile.readline(1024).strip():
                    pass
                return bytes(body)
            if len(body) + size > limit:
                raise HttpError(413, f"the request body is larger than {limit} bytes")
            body += handler.rfile.read(size)
            handler.rfile.readline(1024)
    raw = handler.headers.get("Content-Length", "0")
    if not raw.isdigit():
        raise HttpError(400, "the Content-Length header is not a number")
    if int(raw) > limit:
        raise HttpError(413, f"the request body is larger than {limit} bytes")
    return handler.rfile.read(int(raw))


def make_handler(service: Service, backend: Backend, limit: int) -> type[BaseHTTPRequestHandler]:
    from backend import BackendUnavailable, ConversionFailed

    class ShimHandler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        server_version = f"weavon-compat-{service.name}"

        def version_string(self) -> str:
            return self.server_version

        def log_message(self, format: str, *args: object) -> None:
            pass

        def _dispatch(self) -> None:
            url = urllib.parse.urlsplit(self.path)
            headers = {key.lower(): value for key, value in self.headers.items()}
            request = Request(self.command, url.path, urllib.parse.parse_qs(url.query), headers, b"")
            body_read = False
            try:
                route = service.routes.get((self.command, url.path))
                if route is None:
                    known = any(path == url.path for _, path in service.routes)
                    raise HttpError(405 if known else 404, f"{self.command} {url.path} is not a route of this server")
                request = Request(self.command, url.path, request.query, headers, _read_body(self, limit))
                body_read = True
                response = route(request, backend)
            except HttpError as error:
                response = service.error(error.status, error.message)
            except BackendUnavailable as error:
                response = service.error(503, str(error))
            except ConversionFailed as error:
                response = service.error(service.failed_status, str(error))
            except Exception:
                traceback.print_exc(file=sys.stderr)
                response = service.error(500, "the server failed to answer the request")
            self.close_connection = self.close_connection or not body_read
            self._send(service.finish(request, response))
            if not body_read:
                self._drain()

        def _send(self, response: Response) -> None:
            self.send_response(response.status)
            self.send_header("Content-Type", response.content_type)
            self.send_header("Content-Length", str(len(response.body)))
            for name, value in SAFETY_HEADERS + response.headers:
                self.send_header(name, value)
            if self.close_connection:
                self.send_header("Connection", "close")
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(response.body)

        def _drain(self) -> None:
            """Half-closes, then reads the unread body (64 reads at most, DRAIN_SECONDS each).

            A client that still sends then gets the answer, not a reset.
            """
            try:
                self.wfile.flush()
                self.connection.shutdown(socket.SHUT_WR)
                self.connection.settimeout(DRAIN_SECONDS)
                for _ in range(64):
                    if not self.connection.recv(1 << 16):
                        break
            except OSError:
                pass

        do_GET = do_PUT = do_POST = do_DELETE = do_HEAD = _dispatch

    return ShimHandler


class _Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 128


@dataclass
class Running:
    service: Service
    server: ThreadingHTTPServer
    thread: threading.Thread

    @property
    def url(self) -> str:
        host, port = self.server.server_address[:2]
        return f"http://{host}:{port}"


@contextmanager
def running(service: Service, backend: Backend, host: str = "127.0.0.1", port: int = 0,
            limit: int = MAX_BODY) -> Iterator[Running]:
    server = _Server((host, port), make_handler(service, backend, limit))
    thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05},
                              name=f"compat-{service.name}", daemon=True)
    thread.start()
    try:
        yield Running(service, server, thread)
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


@dataclass(frozen=True)
class Reply:
    status: int
    headers: Mapping[str, str]
    body: bytes

    def header(self, name: str) -> str:
        return self.headers.get(name.lower(), "")

    def json(self) -> object:
        return json.loads(self.body)

    def text(self) -> str:
        return self.body.decode("utf-8", "replace")


FilePart = tuple[str, str, str, bytes]


def encode_multipart(files: list[FilePart], fields: list[tuple[str, str]]) -> tuple[str, bytes]:
    boundary = uuid.uuid4().hex
    body = bytearray()
    for name, value in fields:
        body += f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"\r\n\r\n{value}\r\n'.encode()
    for name, filename, content_type, data in files:
        body += (f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"; filename="{filename}"\r\n'
                 f"Content-Type: {content_type}\r\n\r\n").encode()
        body += data + b"\r\n"
    body += f"--{boundary}--\r\n".encode()
    return f"multipart/form-data; boundary={boundary}", bytes(body)


class Client:
    def __init__(self, base_url: str, timeout: float = 60.0) -> None:
        url = urllib.parse.urlsplit(base_url)
        if url.scheme != "http" or url.hostname is None:
            raise ValueError(f"the contract client needs an http:// URL, not {base_url!r}")
        self.host = url.hostname
        self.port = url.port or 80
        self.timeout = timeout

    def request(self, method: str, path: str, body: bytes = b"", headers: Mapping[str, str] | None = None) -> Reply:
        connection = http.client.HTTPConnection(self.host, self.port, timeout=self.timeout)
        try:
            connection.request(method, path, body=body, headers=dict(headers or {}))
            response = connection.getresponse()
            return Reply(response.status, {k.lower(): v for k, v in response.getheaders()}, response.read())
        finally:
            connection.close()

    def multipart(self, path: str, files: list[FilePart], fields: list[tuple[str, str]] | None = None,
                  headers: Mapping[str, str] | None = None) -> Reply:
        content_type, body = encode_multipart(files, fields or [])
        return self.request("POST", path, body, {"Content-Type": content_type, **(headers or {})})

    def oversized(self, method: str, path: str, content_type: str) -> Reply:
        return self.request(method, path, headers={"Content-Type": content_type, "Content-Length": str(1 << 40)})


class ContractFailure(AssertionError):
    pass


def expect(condition: object, message: str) -> None:
    if not condition:
        raise ContractFailure(message)


def expect_status(reply: Reply, status: int) -> None:
    expect(reply.status == status, f"status {reply.status}, expected {status}: {reply.text()[:200]!r}")


@dataclass(frozen=True)
class Check:
    name: str
    run: Callable[[Client], None]


def status_check(name: str, status: int, send: Callable[[Client], Reply]) -> Check:
    return Check(name, lambda client: expect_status(send(client), status))


def detail_check(name: str, status: int, send: Callable[[Client], Reply]) -> Check:
    def run(client: Client) -> None:
        reply = send(client)
        expect_status(reply, status)
        expect(isinstance(reply.json().get("detail"), str), f"error body {reply.text()[:200]!r}")
    return Check(name, run)


@dataclass(frozen=True)
class SuiteResult:
    service: str
    passed: tuple[str, ...]
    failed: tuple[tuple[str, str], ...] = ()

    @property
    def total(self) -> int:
        return len(self.passed) + len(self.failed)

    def as_json(self) -> dict[str, object]:
        return {"passed": len(self.passed), "total": self.total,
                "failures": [{"check": name, "reason": reason} for name, reason in self.failed]}


def run_suite(service: Service, base_url: str) -> SuiteResult:
    client = Client(base_url)
    passed: list[str] = []
    failed: list[tuple[str, str]] = []
    for check in service.contract:
        try:
            check.run(client)
        except ContractFailure as failure:
            failed.append((check.name, str(failure)))
        except Exception as error:
            failed.append((check.name, f"{type(error).__name__}: {error}"))
        else:
            passed.append(check.name)
    return SuiteResult(service.name, tuple(passed), tuple(failed))
