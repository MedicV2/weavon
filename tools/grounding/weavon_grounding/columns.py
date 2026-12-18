import hashlib
import json
from struct import pack, unpack_from, error as StructError

FIELDS = ("id", "address", "kind", "text", "attributes")
CONTINUATION = b"\xff" * 4


def encode(rows, suffix):
    if not rows:
        raise ValueError("No records to export.")
    columns = [[] for _ in FIELDS]
    for row in rows:
        attrs = {k: v for k, v in row.items() if k not in FIELDS[:-1]}
        for name, column in zip(FIELDS[:-1], columns):
            column.append(row[name].encode())
        columns[-1].append(json.dumps(attrs, ensure_ascii=False, sort_keys=True,
                                      separators=(",", ":"), allow_nan=False).encode())
    if suffix == ".parquet":
        return parquet(columns)
    if suffix in (".arrow", ".arrows"):
        return arrow(columns)
    raise ValueError("Use .arrow, .arrows, or .parquet.")


def decode(data):
    """Read this writer's format. Reject changes to the payload, metadata, or padding."""
    try:
        is_parquet = data.startswith(b"PAR1")
        columns = read_parquet(data) if is_parquet else read_arrow(data)
        rows = []
        for values in zip(*columns, strict=True):
            row = dict(zip(FIELDS[:-1], (v.decode() for v in values[:-1])))
            row.update(json.loads(values[-1]))
            rows.append(row)
        if data == encode(rows, ".parquet" if is_parquet else ".arrow"):
            return rows
    except (IndexError, KeyError, StructError, ValueError, TypeError, AttributeError, OverflowError):
        pass
    raise ValueError("Invalid or damaged grounding export.")


def align(buf, size, offset=0):
    buf.extend(bytes(-(len(buf) + offset) % size))


class Message:
    def __init__(self, kind, length):
        self.data = bytearray(4)
        self.header = self.table(0, [4, 6, 8, 16], "hBxI4xq", 4, kind, 0, length) + 8

    def patch_offset(self, slot):
        start = len(self.data)
        self.data[slot:slot + 4] = pack("<I", start - slot)
        return start

    def table(self, slot, fields, fmt, *args):
        body = pack("<" + fmt, *args)
        align(self.data, 2)
        vtable = len(self.data)
        self.data.extend(pack("<HH", 4 + 2 * len(fields), 4 + len(body)))
        for field in fields:
            self.data.extend(pack("<H", field))
        align(self.data, 8)
        start = self.patch_offset(slot)
        self.data.extend(pack("<i", start - vtable) + body)
        return start

    def vector(self, slot, count, payload, alignment=4):
        align(self.data, alignment, 4)
        start = self.patch_offset(slot)
        self.data.extend(pack("<I", count) + payload)
        return start + 4

    def string(self, slot, value):
        self.vector(slot, len(value), value + b"\0")

    def frame(self):
        align(self.data, 8)
        return CONTINUATION + pack("<I", len(self.data)) + self.data


def arrow(columns):
    count = len(columns[0])
    body = bytearray()
    buffers = bytearray()
    for column in columns:
        offsets = bytearray(4)
        end = 0
        for value in column:
            end += len(value)
            offsets.extend(pack("<i", end))
        for payload in (b"", offsets, b"".join(column)):
            buffers.extend(pack("<qq", len(body), len(payload)))
            body.extend(payload)
            align(body, 8)

    schema = Message(1, 0)
    root = schema.table(schema.header, [0, 4, 8], "II", 0, 0)
    fields = schema.vector(root + 4, len(FIELDS), bytes(4 * len(FIELDS)))
    for i, name in enumerate(FIELDS):
        field = schema.table(fields + i * 4, [4, 0, 8, 12], "IB3xI", 0, 5, 0)
        schema.string(field + 4, name.encode())
        schema.table(field + 12, [], "")
    metadata = schema.vector(root + 8, 1, bytes(4))
    pair = schema.table(metadata, [4, 8], "II", 0, 0)
    schema.string(pair + 4, b"weavon.sha256")
    schema.string(pair + 8, hashlib.sha256(body).hexdigest().encode())

    batch = Message(3, len(body))
    record = batch.table(batch.header, [8, 16, 20], "4xqII", count, 0, 0)
    batch.vector(record + 16, len(FIELDS), pack("<qq", count, 0) * len(FIELDS), 8)
    batch.vector(record + 20, len(FIELDS) * 3, buffers, 8)
    return schema.frame() + batch.frame() + body + CONTINUATION + bytes(4)


def read_arrow(data):
    def pointer(slot):
        return slot + unpack_from("<I", data, slot)[0]

    batch = 8 + unpack_from("<I", data, 4)[0]
    body = batch + 8 + unpack_from("<I", data, batch + 4)[0]
    record = pointer(pointer(batch + 8) + 8)
    count = unpack_from("<Q", data, record + 8)[0]
    buffers = pointer(record + 20) + 4
    if not 0 < count <= len(data) // (4 * len(FIELDS)):
        raise ValueError
    columns = []
    for i in range(len(FIELDS)):
        offsets, size, payload, length = unpack_from("<4Q", data, buffers + 48 * i + 16)
        if size != 4 * (count + 1) or body + payload + length > len(data):
            raise ValueError
        ends = unpack_from(f"<{count + 1}I", data, body + offsets)
        start = body + payload
        if ends[0] or ends[-1] != length or any(a > b for a, b in zip(ends, ends[1:])):
            raise ValueError
        columns.append([data[start + a:start + b] for a, b in zip(ends, ends[1:])])
    return columns


def varint(value):
    out = bytearray()
    while value > 127:
        out.append(128 | (value & 127))
        value >>= 7
    out.append(value)
    return bytes(out)


def binary(value):
    return varint(len(value)) + value


def thrift(*fields):
    result = bytearray()
    previous = 0
    for number, kind, value in fields:
        delta = number - previous
        if not 1 <= delta <= 15:
            raise ValueError("The field needs a long Thrift header.")
        result.append(delta * 16 + kind)
        previous = number
        result.extend(varint(2 * value) if isinstance(value, int) else value)
    return bytes(result) + b"\0"


I32, I64, STRING, LIST, STRUCT = 5, 6, 8, 9, 12


def structs(items):
    return bytes([16 * len(items) + STRUCT]) + b"".join(items)


def page_header(count, size):
    header = thrift((1, I32, count), (2, I32, 0), (3, I32, 3), (4, I32, 3))
    return thrift((1, I32, 0), (2, I32, size), (3, I32, size), (5, STRUCT, header))


def parquet(columns):
    count = len(columns[0])
    file = bytearray(b"PAR1")
    schema = [thrift((4, STRING, binary(b"weavon")), (5, I32, len(FIELDS)))]
    chunks = []
    for name, column in zip(FIELDS, columns):
        key = binary(name.encode())
        schema.append(thrift((1, I32, 6), (3, I32, 0), (4, STRING, key), (6, I32, 0)))
        page = b"".join(pack("<I", len(v)) + v for v in column)
        offset = len(file)
        file.extend(page_header(count, len(page)))
        file.extend(page)
        size = len(file) - offset
        meta = thrift((1, I32, 6), (2, LIST, b"\x25\x00\x06"), (3, LIST, b"\x18" + key),
                      (4, I32, 0), (5, I64, count), (6, I64, size), (7, I64, size),
                      (9, I64, offset))
        chunks.append(thrift((2, I64, offset), (3, STRUCT, meta)))
    group = thrift((1, LIST, structs(chunks)), (2, I64, len(file) - 4), (3, I64, count))
    digest = binary(hashlib.sha256(file).hexdigest().encode())
    pair = thrift((1, STRING, binary(b"weavon.sha256")), (2, STRING, digest))
    footer = thrift((1, I32, 1), (2, LIST, structs(schema)), (3, I64, count),
                    (4, LIST, structs([group])), (5, LIST, structs([pair])))
    return bytes(file) + footer + pack("<I", len(footer)) + b"PAR1"


def read_parquet(data):
    pos = 4
    footer = len(data) - 8 - unpack_from("<I", data, len(data) - 8)[0]

    def integer():
        nonlocal pos
        value = 0
        for shift in range(0, 35, 7):
            part = data[pos]
            pos += 1
            value |= (part & 127) << shift
            if part < 128:
                return value >> 1
        raise ValueError

    def fields(nested=False):
        nonlocal pos
        values = {}
        tag = 0
        while data[pos]:
            delta, kind = divmod(data[pos], 16)
            pos += 1
            tag += delta
            if kind == I32:
                values[tag] = integer()
            elif kind == STRUCT and not nested:
                values[tag] = fields(True)
            else:
                raise ValueError
        pos += 1
        return values

    columns = []
    for _ in FIELDS:
        start = pos
        header = fields()
        size = header[2]
        count = header[5][1]
        if data[start:pos] != page_header(count, size):
            raise ValueError
        end = pos + size
        if end > footer or count > size // 4:
            raise ValueError
        column = []
        for _ in range(count):
            length = unpack_from("<I", data, pos)[0]
            pos += 4
            column.append(data[pos:pos + length])
            pos += length
        if pos != end:
            raise ValueError
        columns.append(column)
    if pos != footer:
        raise ValueError
    return columns
