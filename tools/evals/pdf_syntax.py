from __future__ import annotations

import re
import zlib
from dataclasses import dataclass, field

WHITESPACE = b"\x00\t\n\x0c\r "
DELIMITERS = b"()<>[]{}/%"
NUMBER = re.compile(rb"[+-]?(?:\d+\.?\d*|\.\d+)")
REF_TAIL = re.compile(rb"\s+(\d+)\s+R(?![^\x00\t\n\x0c\r ()<>\[\]{}/%])")
OBJECT_HEAD = re.compile(rb"(?<![0-9])(\d+)\s+(\d+)\s+obj(?![^\x00\t\n\x0c\r ()<>\[\]{}/%])")
ESCAPES = {ord("n"): b"\n", ord("r"): b"\r", ord("t"): b"\t", ord("b"): b"\b", ord("f"): b"\f"}
MAX_DEPTH = 64


class PdfError(Exception):
    pass


class TextUnavailable(PdfError):
    pass


class Name(str):
    pass


class Keyword(str):
    pass


@dataclass(frozen=True)
class Ref:
    num: int
    gen: int = 0


@dataclass
class Stream:
    dict: dict
    data: bytes


@dataclass
class Document:
    data: bytes
    objects: dict[int, object]
    positions: dict[int, int]
    definitions: list[tuple[int, int, object]]
    trailer: dict

    def get(self, value: object) -> object:
        for _ in range(MAX_DEPTH):
            if not isinstance(value, Ref):
                return value
            value = self.objects.get(value.num)
        raise PdfError("a reference chain is too long")

    def root(self) -> dict:
        root = self.get(self.trailer.get("Root"))
        if not isinstance(root, dict):
            raise PdfError("the trailer names no document catalog")
        return root


class Lexer:
    def __init__(self, data: bytes, position: int = 0) -> None:
        self.data, self.position = data, position

    def skip(self) -> None:
        data, length = self.data, len(self.data)
        while self.position < length:
            byte = data[self.position]
            if byte in WHITESPACE:
                self.position += 1
            elif byte == ord("%"):
                while self.position < length and data[self.position] not in b"\r\n":
                    self.position += 1
            else:
                return

    def value(self, depth: int = 0) -> object:
        if depth > MAX_DEPTH:
            raise PdfError("objects nest too deep")
        self.skip()
        data, start = self.data, self.position
        if start >= len(data):
            raise PdfError("the file ends inside an object")
        byte = data[start]
        if data.startswith(b"<<", start):
            self.position += 2
            result = {}
            while True:
                self.skip()
                if data.startswith(b">>", self.position):
                    self.position += 2
                    return result
                key = self.value(depth + 1)
                if not isinstance(key, Name):
                    raise PdfError(f"a dictionary key at byte {self.position} is not a name")
                result[str(key)] = self.value(depth + 1)
        if byte == ord("["):
            self.position += 1
            items = []
            while True:
                self.skip()
                if data.startswith(b"]", self.position):
                    self.position += 1
                    return items
                items.append(self.value(depth + 1))
        if byte == ord("("):
            return self.literal()
        if byte == ord("<"):
            end = data.index(b">", start)
            digits = re.sub(rb"\s", b"", data[start + 1 : end])
            self.position = end + 1
            return bytes.fromhex((digits + b"0" * (len(digits) % 2)).decode("ascii"))
        if byte == ord("/"):
            end = start + 1
            while end < len(data) and data[end] not in WHITESPACE and data[end] not in DELIMITERS:
                end += 1
            self.position = end
            return Name(re.sub(rb"#([0-9A-Fa-f]{2})", lambda m: bytes([int(m[1], 16)]), data[start + 1 : end]).decode("latin-1"))
        number = NUMBER.match(data, start)
        if number:
            self.position = number.end()
            text = number.group()
            if b"." in text:
                return float(text)
            tail = REF_TAIL.match(data, self.position)
            if tail:
                self.position = tail.end()
                return Ref(int(text), int(tail.group(1)))
            return int(text)
        end = start
        while end < len(data) and data[end] not in WHITESPACE and data[end] not in DELIMITERS:
            end += 1
        if end == start:
            raise PdfError(f"unexpected byte {data[start:start + 1]!r} at {start}")
        self.position = end
        word = data[start:end].decode("latin-1")
        return {"true": True, "false": False, "null": None}.get(word, Keyword(word))

    def literal(self) -> bytes:
        data, position, depth, out = self.data, self.position + 1, 1, bytearray()
        while position < len(data):
            byte = data[position]
            if byte == ord("\\"):
                following = data[position + 1 : position + 2]
                octal = re.match(rb"[0-7]{1,3}", data[position + 1 : position + 4])
                if octal:
                    out.append(int(octal.group(), 8) & 0xFF)
                    position += 1 + len(octal.group())
                    continue
                if following in (b"\r", b"\n"):
                    position += 3 if data[position + 1 : position + 3] == b"\r\n" else 2
                    continue
                out += ESCAPES.get(following[0], following) if following else b""
                position += 2
                continue
            if byte == ord("("):
                depth += 1
            elif byte == ord(")"):
                depth -= 1
                if depth == 0:
                    self.position = position + 1
                    return bytes(out)
            out.append(byte)
            position += 1
        raise PdfError("a string has no closing parenthesis")


def parse_object(data: bytes, position: int) -> tuple[object, int]:
    lexer = Lexer(data, position)
    value = lexer.value()
    lexer.skip()
    if isinstance(value, dict) and data.startswith(b"stream", lexer.position):
        start = lexer.position + 6
        start += 2 if data[start : start + 2] == b"\r\n" else 1
        length = value.get("Length")
        end = start + length if isinstance(length, int) else -1
        if not (0 <= end <= len(data) and re.match(rb"\s*endstream", data[end : end + 20])):
            end = data.index(b"endstream", start)
            while end > start and data[end - 1] in b"\r\n":
                end -= 1
        value = Stream(value, data[start:end])
        lexer.position = data.index(b"endstream", end) + 9
        lexer.skip()
    if not data.startswith(b"endobj", lexer.position):
        raise PdfError(f"object at byte {position} has no endobj")
    return value, lexer.position + 6


def parse_pdf(data: bytes) -> Document:
    if not data.startswith(b"%PDF-"):
        raise PdfError("the file does not start with %PDF-")
    definitions: list[tuple[int, int, object]] = []
    trailers: list[tuple[int, dict]] = []
    position = 0
    while True:
        head = OBJECT_HEAD.search(data, position)
        trailer = data.find(b"trailer", position)
        if trailer != -1 and (head is None or trailer < head.start()):
            value = Lexer(data, trailer + 7).value()
            if isinstance(value, dict):
                trailers.append((trailer, value))
            position = trailer + 7
            continue
        if head is None:
            break
        value, position = parse_object(data, head.end())
        definitions.append((head.start(), int(head.group(1)), value))
        if isinstance(value, Stream) and value.dict.get("Type") == "XRef":
            trailers.append((head.start(), value.dict))
    objects: dict[int, object] = {}
    positions: dict[int, int] = {}
    for offset, number, value in definitions:
        objects[number], positions[number] = value, offset
    for offset, number, value in list(definitions):
        if isinstance(value, Stream) and value.dict.get("Type") == "ObjStm" and positions.get(number) == offset:
            for inner_number, inner in object_stream(value):
                definitions.append((offset, inner_number, inner))
                if positions.get(inner_number, -1) <= offset:
                    objects[inner_number], positions[inner_number] = inner, offset
    if not trailers:
        raise PdfError("the file has no trailer")
    return Document(data, objects, positions, definitions, trailers[-1][1])


def object_stream(stream: Stream) -> list[tuple[int, object]]:
    data = decode(stream)
    count, first = int(stream.dict.get("N", 0)), int(stream.dict.get("First", 0))
    header = [int(n) for n in data[:first].split()]
    return [(header[2 * i], Lexer(data, first + header[2 * i + 1]).value()) for i in range(count)]


def filters(stream: Stream) -> list[str]:
    value = stream.dict.get("Filter")
    return [] if value is None else [str(v) for v in (value if isinstance(value, list) else [value])]


def decode(stream: Stream) -> bytes:
    data = stream.data
    for name in filters(stream):
        if name in ("FlateDecode", "Fl"):
            data = zlib.decompressobj().decompress(data)
        elif name in ("ASCIIHexDecode", "AHx"):
            digits = re.sub(rb"\s", b"", data.split(b">", 1)[0])
            data = bytes.fromhex((digits + b"0" * (len(digits) % 2)).decode("ascii"))
        else:
            raise PdfError(f"the filter {name} is not supported")
    return data


def serialize(value: object) -> bytes:
    if value is None:
        return b"null"
    if value is True or value is False:
        return b"true" if value else b"false"
    if isinstance(value, Name):
        return b"/" + re.sub(rb"[^!-~]|[#()<>\[\]{}/%]", lambda m: b"#%02X" % m[0][0], value.encode("latin-1"))
    if isinstance(value, Keyword):
        return value.encode("latin-1")
    if isinstance(value, int):
        return str(value).encode()
    if isinstance(value, float):
        return (f"{value:.4f}".rstrip("0").rstrip(".") or "0").encode()
    if isinstance(value, bytes):
        return b"(" + value.replace(b"\\", b"\\\\").replace(b"(", b"\\(").replace(b")", b"\\)").replace(b"\r", b"\\r") + b")"
    if isinstance(value, Ref):
        return f"{value.num} {value.gen} R".encode()
    if isinstance(value, list):
        return b"[" + b" ".join(serialize(item) for item in value) + b"]"
    if isinstance(value, dict):
        return b"<<" + b" ".join(serialize(Name(key)) + b" " + serialize(item) for key, item in value.items()) + b">>"
    if isinstance(value, Stream):
        head = serialize({**value.dict, "Length": len(value.data)})
        return head + b"\nstream\n" + value.data + b"\nendstream"
    raise PdfError(f"cannot write {type(value).__name__}")


@dataclass
class Writer:
    eol: bytes = b"\n"
    header: bytes = b"%PDF-1.7"
    chunks: list[bytes] = field(default_factory=list)

    def object_bytes(self, number: int, value: object) -> bytes:
        return f"{number} 0 obj".encode() + self.eol + serialize(value) + self.eol + b"endobj" + self.eol

    def xref(self, offsets: dict[int, int], start: int, trailer: dict, full: bool) -> bytes:
        """A classic cross-reference section; a full table lists each number from 0, with free entries for gaps."""
        entry_end = b" \n" if self.eol == b"\n" else b"\r\n"
        free = b"0000000000 65535 f" + entry_end
        if full:
            runs = [list(range(0, max(offsets) + 1))]
        else:
            runs = []
            for number in sorted(offsets):
                if runs and runs[-1][-1] == number - 1:
                    runs[-1].append(number)
                else:
                    runs.append([number])
        body = b"xref" + self.eol
        for run in runs:
            body += b"%d %d" % (run[0], len(run)) + self.eol
            body += b"".join(b"%010d 00000 n" % offsets[n] + entry_end if n in offsets else free for n in run)
        tail = b"trailer" + self.eol + serialize(trailer) + self.eol + b"startxref" + self.eol + str(start).encode()
        return body + tail + self.eol + b"%%EOF" + self.eol

    def write(self, objects: dict[int, object], trailer: dict) -> bytes:
        out = bytearray(self.header + self.eol + b"%\xe2\xe3\xcf\xd3" + self.eol)
        offsets = {}
        for number in sorted(objects):
            offsets[number] = len(out)
            out += self.object_bytes(number, objects[number])
        start = len(out)
        out += self.xref(offsets, start, {**trailer, "Size": max(objects) + 1}, full=True)
        return bytes(out)


def append_update(original: bytes, changed: dict[int, object], trailer_updates: dict | None = None) -> bytes:
    document = parse_pdf(original)
    previous = int(re.findall(rb"startxref\s+(\d+)", original)[-1])
    eol = b"\r\n" if b"\r\n" in original[:64] else b"\n"
    writer = Writer(eol)
    out = bytearray(original if original.endswith((b"\n", b"\r")) else original + eol)
    offsets = {}
    for number in sorted(changed):
        offsets[number] = len(out)
        out += writer.object_bytes(number, changed[number])
    size = max(max(document.objects), max(changed)) + 1
    trailer = {key: value for key, value in document.trailer.items() if key in ("Root", "Info", "ID")}
    trailer.update(trailer_updates or {})
    start = len(out)
    out += writer.xref(offsets, start, {**trailer, "Size": size, "Prev": previous}, full=False)
    return bytes(out)


def page_refs(document: Document) -> list[Ref]:
    pages = document.root().get("Pages")
    found: list[Ref] = []

    def walk(node: object, depth: int) -> None:
        if depth > MAX_DEPTH or not isinstance(node, Ref):
            raise PdfError("the page tree is too deep or has a direct page object")
        value = document.get(node)
        if not isinstance(value, dict):
            raise PdfError(f"page tree node {node.num} is not a dictionary")
        if value.get("Type") == "Pages" or "Kids" in value:
            for kid in document.get(value.get("Kids", [])):
                walk(kid, depth + 1)
        else:
            found.append(node)

    walk(pages, 0)
    return found


def inherited(document: Document, page: dict, key: str) -> object:
    node, depth = page, 0
    while isinstance(node, dict) and depth < MAX_DEPTH:
        if key in node:
            return document.get(node[key])
        node, depth = document.get(node.get("Parent")), depth + 1
    return None


def page_content(document: Document, page: dict) -> bytes:
    contents = document.get(page.get("Contents"))
    streams = contents if isinstance(contents, list) else [contents] if contents is not None else []
    return b"\n".join(decode(document.get(item)) for item in streams)


def content_tokens(data: bytes) -> list[object]:
    lexer, tokens = Lexer(data), []
    while True:
        lexer.skip()
        if lexer.position >= len(data):
            return tokens
        token = lexer.value()
        if token == "BI":
            end = data.find(b"EI", lexer.position)
            lexer.position = len(data) if end == -1 else end + 2
            continue
        tokens.append(token)


def hex_strings(text: bytes) -> list[bytes]:
    return [bytes.fromhex(h.decode()) for h in re.findall(rb"<([0-9A-Fa-f]*)>", text)]


def latin1(raw: bytes) -> str:
    return raw.decode("latin-1")


def to_unicode(cmap: bytes) -> tuple[int, dict[int, str]]:
    mapping: dict[int, str] = {}
    width = 1
    for block in re.findall(rb"beginbfchar(.*?)endbfchar", cmap, re.S):
        values = hex_strings(block)
        for source, target in zip(values[::2], values[1::2]):
            width = len(source)
            mapping[int.from_bytes(source, "big")] = target.decode("utf-16-be", "replace")
    for block in re.findall(rb"beginbfrange(.*?)endbfrange", cmap, re.S):
        for line in re.findall(rb"<[0-9A-Fa-f]+>\s*<[0-9A-Fa-f]+>\s*(?:<[0-9A-Fa-f]+>|\[[^\]]*\])", block):
            low, high, *targets = hex_strings(line)
            width = len(low)
            first, last = int.from_bytes(low, "big"), int.from_bytes(high, "big")
            for offset, code in enumerate(range(first, min(last, first + 65535) + 1)):
                if b"[" in line:
                    if offset < len(targets):
                        mapping[code] = targets[offset].decode("utf-16-be", "replace")
                else:
                    base = targets[0]
                    value = int.from_bytes(base, "big") + offset
                    mapping[code] = value.to_bytes(len(base), "big").decode("utf-16-be", "replace")
    return width, mapping


def font_decoder(document: Document, font: object):
    font = document.get(font)
    if not isinstance(font, dict):
        return latin1
    cmap = document.get(font.get("ToUnicode"))
    if isinstance(cmap, Stream):
        width, mapping = to_unicode(decode(cmap))
        return lambda raw: "".join(
            mapping.get(int.from_bytes(raw[i : i + width], "big"), "\ufffd") for i in range(0, len(raw), width)
        )
    if font.get("Subtype") == "Type0":
        raise TextUnavailable(f"a Type0 font {font.get('BaseFont')} has no ToUnicode map")
    return latin1


def resources_text(document: Document, content: bytes, resources: object, depth: int = 0) -> str:
    resources = document.get(resources) if resources is not None else {}
    fonts = document.get(resources.get("Font")) if isinstance(resources, dict) else None
    xobjects = document.get(resources.get("XObject")) if isinstance(resources, dict) else None
    fonts = fonts if isinstance(fonts, dict) else {}
    xobjects = xobjects if isinstance(xobjects, dict) else {}
    decoder = latin1
    pieces: list[str] = []
    operands: list[object] = []
    for token in content_tokens(content):
        if not isinstance(token, Keyword):
            operands.append(token)
            continue
        if token == "Tf" and len(operands) >= 2 and isinstance(operands[-2], Name):
            decoder = font_decoder(document, fonts.get(str(operands[-2])))
        elif token in ("Tj", "'", '"') and operands and isinstance(operands[-1], bytes):
            pieces.append(decoder(operands[-1]))
        elif token == "TJ" and operands and isinstance(operands[-1], list):
            pieces.append("".join(decoder(item) for item in operands[-1] if isinstance(item, bytes)))
        elif token in ("ET", "T*", "Td", "TD", "Tm"):
            pieces.append("\n")
        elif token == "Do" and operands and isinstance(operands[-1], Name) and depth < 8:
            xobject = document.get(xobjects.get(str(operands[-1])))
            if isinstance(xobject, Stream) and xobject.dict.get("Subtype") == "Form":
                pieces.append(resources_text(document, decode(xobject), xobject.dict.get("Resources", resources), depth + 1))
        operands = []
    return "".join(pieces)


def page_text(document: Document, page: dict) -> str:
    return resources_text(document, page_content(document, page), inherited(document, page, "Resources"))


def strings_in(value: object, depth: int = 0) -> list[bytes]:
    if depth > MAX_DEPTH:
        return []
    if isinstance(value, bytes):
        return [value]
    if isinstance(value, list):
        return [s for item in value for s in strings_in(item, depth + 1)]
    if isinstance(value, dict):
        return [s for item in value.values() for s in strings_in(item, depth + 1)]
    if isinstance(value, Stream):
        return strings_in(value.dict, depth + 1)
    return []


def text_forms(raw: bytes) -> list[str]:
    """A PDF string reads as PDFDocEncoding, here approximated by Latin-1, and also as UTF-16 when it has a byte order mark."""
    forms = [raw.decode("latin-1")]
    if raw[:2] in (b"\xfe\xff", b"\xff\xfe"):
        forms.append(raw.decode("utf-16", "replace"))
    return forms
