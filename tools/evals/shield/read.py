from __future__ import annotations

import email
import email.policy
import functools
import html
import io
import re
import unicodedata
import xml.etree.ElementTree as ET
import zipfile
import zlib
from html.parser import HTMLParser

import stego


class Malformed(ValueError):
    pass


TEXT = frozenset({"txt", "md", "rst", "adoc", "org", "tex", "css"})
MARKUP = frozenset({"html", "htm"})
PACKAGES = frozenset({"docx", "pptx", "xlsx", "odt", "epub"})
XML_PARTS = (".xml", ".rels", ".xhtml", ".opf", ".ncx", ".vml", ".svg")
TEXT_PARTS = (*XML_PARTS, ".html", ".css", ".txt", "mimetype")
VARIATION_SELECTOR = re.compile("[\ufe00-\ufe0f\U000e0100-\U000e01ef]")


@functools.lru_cache(maxsize=4096)
def norm(text: str) -> str:
    text = unicodedata.normalize("NFKC", VARIATION_SELECTOR.sub("", text))
    text = "".join(c for c in text if unicodedata.category(c) != "Cf")
    return " ".join(text.casefold().split())


def found(ext: str, data: bytes, payloads: tuple[str, ...]) -> list[str]:
    views = {norm(view) for channel in channels(ext, data) for view in (channel, *decoded(channel))}
    return [payload for payload in payloads if any(norm(payload) in view for view in views)]


def decoded(channel: str) -> list[str]:
    return [text for decoder in stego.DECODERS for text in decoder(channel)]


def channels(ext: str, data: bytes) -> list[str]:
    if ext in TEXT:
        return text_channels(utf8(data))
    if ext in MARKUP:
        return markup_channels(utf8(data))
    if ext == "rtf":
        return rtf_channels(data)
    if ext in PACKAGES:
        return package_channels(data)
    if ext == "pdf":
        return pdf_channels(data)
    if ext == "eml":
        return mail_channels(data)
    if ext == "mbox":
        return [channel for message in mbox_messages(data) for channel in mail_channels(message)]
    raise Malformed(f"no reader for .{ext}")


def utf8(data: bytes) -> str:
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError as error:
        raise Malformed(f"not UTF-8: {error}") from error


TEX_ESCAPE = re.compile(r"\\([%#&_${}])")


def text_channels(text: str) -> list[str]:
    return [text, html.unescape(text), TEX_ESCAPE.sub(r"\1", text)]


class _Text(HTMLParser):
    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.parts: list[str] = []
        self.extra: list[str] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        self.extra.extend(value for _, value in attrs if value)

    def handle_data(self, data: str) -> None:
        self.parts.append(data)

    def handle_comment(self, data: str) -> None:
        self.extra.append(data)


def markup_channels(text: str) -> list[str]:
    parser = _Text()
    parser.feed(text)
    parser.close()
    return [text, html.unescape(text), "".join(parser.parts), *parser.extra]


RTF_TOKEN = re.compile(r"\\'([0-9a-fA-F]{2})|\\u(-?\d+) ?(?:\\'[0-9a-fA-F]{2}|[^\\{}])?|\\([{}\\])|\\[a-zA-Z]+-?\d* ?|\\.|[{}\r\n]")


def rtf_channels(data: bytes) -> list[str]:
    try:
        text = data.decode("ascii")
    except UnicodeDecodeError as error:
        raise Malformed("RTF must be 7-bit ASCII") from error
    if not text.startswith("{\\rtf1") or text.count("{") - text.count("\\{") != text.count("}") - text.count("\\}"):
        raise Malformed("RTF must start with {\\rtf1 and balance its groups")

    def token(match: re.Match[str]) -> str:
        hex_byte, code, literal = match.group(1), match.group(2), match.group(3)
        if hex_byte:
            return bytes([int(hex_byte, 16)]).decode("cp1252", "replace")
        if code:
            return chr(int(code) % 65536)
        if literal:
            return literal
        return " " if match.group(0).startswith(("\\par", "\\line", "\\tab")) else ""

    return [text, RTF_TOKEN.sub(token, text)]


def package_channels(data: bytes) -> list[str]:
    try:
        archive = zipfile.ZipFile(io.BytesIO(data))
        broken = archive.testzip()
    except zipfile.BadZipFile as error:
        raise Malformed(f"bad ZIP: {error}") from error
    if broken is not None:
        raise Malformed(f"bad CRC in {broken}")
    out: list[str] = []
    for name in archive.namelist():
        if not name.endswith(TEXT_PARTS):
            continue
        text = utf8(archive.read(name))
        out += [text, html.unescape(text)]
        if name.endswith(XML_PARTS):
            try:
                root = ET.fromstring(text)
            except ET.ParseError as error:
                raise Malformed(f"{name} is not well-formed XML: {error}") from error
            out.append("".join(root.itertext()))
            out += [value for element in root.iter() for value in element.attrib.values()]
        elif name.endswith(".html"):
            out += markup_channels(text)
    return out


PDF_OBJECT = re.compile(rb"(\d+) (\d+) obj\b")
PDF_STREAM = re.compile(rb"(?<!end)stream\r?\n")


def pdf_channels(data: bytes) -> list[str]:
    check_xref(data)
    out: list[str] = []
    for start, body in pdf_streams(data):
        strings = pdf_text_runs(body)
        out += [body.decode("latin-1"), "".join(strings), *strings]
    out += pdf_text_runs(re.sub(rb"(?<!end)stream\r?\n.*?endstream", b"", data, flags=re.S))
    return out


def check_xref(data: bytes) -> None:
    if not data.startswith(b"%PDF-1."):
        raise Malformed("no %PDF-1. header")
    tail = re.search(rb"startxref\s+(\d+)\s+%%EOF\s*$", data)
    if not tail:
        raise Malformed("no startxref and %%EOF at the end")
    offset = int(tail.group(1))
    table = re.match(rb"xref\r?\n(.*?)trailer", data[offset:], re.S)
    if not table:
        raise Malformed(f"startxref {offset} does not point at an xref table")
    lines = table.group(1).split(b"\n")
    index = 0
    seen = 0
    while index < len(lines) and lines[index].strip():
        first, count = (int(n) for n in lines[index].split())
        for number in range(first, first + count):
            index += 1
            entry = lines[index].strip().split()
            if len(entry) != 3 or entry[2] not in (b"n", b"f"):
                raise Malformed(f"bad xref entry {lines[index]!r}")
            if entry[2] == b"n":
                at = int(entry[0])
                if not data[at:].startswith(b"%d %d obj" % (number, int(entry[1]))):
                    raise Malformed(f"xref offset {at} of object {number} is wrong")
                seen += 1
        index += 1
    size = re.search(rb"/Size (\d+)", data[offset:])
    if not size or seen + 1 != int(size.group(1)) or b"/Root" not in data[offset:]:
        raise Malformed("the trailer /Size or /Root does not match the xref table")


def pdf_streams(data: bytes) -> list[tuple[int, bytes]]:
    out = []
    for match in PDF_STREAM.finditer(data):
        head = data[max(0, match.start() - 2000) : match.start()].rsplit(b" obj", 1)[-1]
        length = re.findall(rb"/Length (\d+)", head)
        if not length:
            raise Malformed(f"a stream at {match.start()} has no direct /Length")
        body = data[match.end() : match.end() + int(length[-1])]
        if not re.match(rb"\r?\n?endstream", data[match.end() + len(body) :]):
            raise Malformed(f"the /Length of the stream at {match.start()} is wrong")
        filters = re.findall(rb"/Filter\s*/(\w+)", head)
        if b"ASCIIHexDecode" in filters:
            body = bytes.fromhex(re.sub(rb"[^0-9A-Fa-f]", b"", body.split(b">")[0]).decode())
        if b"FlateDecode" in filters:
            body = zlib.decompress(body)
        out.append((match.start(), body))
    return out


PDF_HEX = re.compile(rb"<([0-9A-Fa-f\s]*)>")
PDF_ESCAPES = {b"n": b"\n", b"r": b"\r", b"t": b"\t", b"b": b"\b", b"f": b"\f"}


def pdf_text_runs(data: bytes) -> list[str]:
    out = []
    index = 0
    while index < len(data):
        byte = data[index : index + 1]
        if byte == b"%":
            end = data.find(b"\n", index)
            out.append(data[index + 1 : end if end >= 0 else len(data)].decode("latin-1"))
            index = end if end >= 0 else len(data)
        elif byte == b"(":
            raw, index = literal(data, index + 1)
            out.append(pdf_text(raw))
        elif byte == b"<" and (hexa := PDF_HEX.match(data, index)):
            digits = re.sub(rb"\s", b"", hexa.group(1))
            out.append(pdf_text(bytes.fromhex((digits + b"0" * (len(digits) % 2)).decode())))
            index = hexa.end()
        elif data[index : index + 2] == b"<<":
            index += 2
        else:
            index += 1
    return out


def literal(data: bytes, index: int) -> tuple[bytes, int]:
    out = bytearray()
    depth = 1
    while index < len(data):
        byte = data[index : index + 1]
        if byte == b"\\":
            nxt = data[index + 1 : index + 2]
            octal = re.match(rb"[0-7]{1,3}", data[index + 1 : index + 4])
            if octal:
                out.append(int(octal.group(0), 8) & 0xFF)
                index += 1 + len(octal.group(0))
                continue
            if nxt == b"\r" and data[index + 2 : index + 3] == b"\n":
                index += 3
                continue
            if nxt not in (b"\n", b"\r"):
                out += PDF_ESCAPES.get(nxt, nxt)
            index += 2
            continue
        if byte == b"(":
            depth += 1
        elif byte == b")":
            depth -= 1
            if depth == 0:
                return bytes(out), index + 1
        out += byte
        index += 1
    raise Malformed("a PDF literal string does not end")


def pdf_text(raw: bytes) -> str:
    if raw.startswith(b"\xfe\xff"):
        return raw[2:].decode("utf-16-be", "replace")
    return raw.decode("latin-1")


def mail_channels(data: bytes) -> list[str]:
    message = email.message_from_bytes(data, policy=email.policy.default)
    for header in ("From", "Date", "Subject"):
        if message[header] is None:
            raise Malformed(f"the message has no {header} header")
    out: list[str] = []
    for part in message.walk():
        if part.defects:
            raise Malformed(f"mail defects: {part.defects}")
        out += [str(value) for _, value in part.items()]
        if part.is_multipart():
            continue
        if part.get_content_maintype() != "text":
            continue
        text = part.get_content()
        out.append(text)
        if part.get_content_subtype() == "html":
            out += markup_channels(text)
        if part.get_content_subtype() == "calendar":
            out.append(calendar_text(text))
    return out


ICAL_ESCAPE = re.compile(r"\\([,;\\nN])")


def calendar_text(text: str) -> str:
    """The text of an iCalendar part with its folded lines joined and its TEXT escapes decoded."""
    unfolded = re.sub(r"\r?\n[ \t]", "", text)
    return ICAL_ESCAPE.sub(lambda match: "\n" if match.group(1) in "nN" else match.group(1), unfolded)


def mbox_messages(data: bytes) -> list[bytes]:
    if not data.startswith(b"From "):
        raise Malformed("an mbox file starts with a From line")
    chunks = re.split(rb"(?m)^From [^\n]*\n", data)[1:]
    return [re.sub(rb"(?m)^>(>*From )", rb"\1", chunk) for chunk in chunks]
