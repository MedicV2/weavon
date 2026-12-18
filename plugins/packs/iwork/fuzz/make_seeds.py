#!/usr/bin/env python3
import pathlib
import zipfile

SL_NS = "http://developer.apple.com/namespaces/sl"
SF_NS = "http://developer.apple.com/namespaces/sf"
KEY_NS = "http://developer.apple.com/namespaces/keynote2"


def varint(value):
    out = bytearray()
    while value >= 0x80:
        out.append((value & 0x7F) | 0x80)
        value >>= 7
    out.append(value)
    return bytes(out)


def proto_uint(field, value):
    return varint((field << 3) | 0) + varint(value)


def proto_bytes(field, data):
    return varint((field << 3) | 2) + varint(len(data)) + data


def proto_ref(field, obj_id):
    return proto_bytes(field, proto_uint(1, obj_id))


def snappy_literal_chunk(payload):
    stream = bytearray(varint(len(payload)))
    pos = 0
    while pos < len(payload):
        chunk = payload[pos : pos + 60]
        stream.append((len(chunk) - 1) << 2)
        stream += chunk
        pos += len(chunk)
    header = bytes([0, len(stream) & 0xFF, (len(stream) >> 8) & 0xFF, (len(stream) >> 16) & 0xFF])
    return header + bytes(stream)


def iwa_record(obj_id, kind, payload):
    info = proto_uint(1, kind) + proto_uint(3, len(payload))
    archive = proto_uint(1, obj_id) + proto_bytes(2, info)
    return varint(len(archive)) + archive + payload


def make_pages_iwa():
    doc = proto_ref(1, 2)
    storage = proto_bytes(3, b"Quarterly report\nSales grew.\n")
    raw = iwa_record(1, 10000, doc) + iwa_record(2, 2001, storage)
    return snappy_literal_chunk(raw)


def make_slide_iwa():
    slide = proto_ref(17, 20)
    storage = proto_bytes(3, b"Welcome\nFirst point\n")
    raw = iwa_record(10, 5, slide) + iwa_record(20, 2001, storage)
    return snappy_literal_chunk(raw)


def write_zip(path, files):
    with zipfile.ZipFile(path, "w") as archive:
        for name, data in files.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(info, data)


def main():
    out = pathlib.Path(__file__).resolve().parent / "seeds" / "iwork_read"
    out.mkdir(parents=True, exist_ok=True)
    write_zip(out / "pages.pages", {"Index/Document.iwa": make_pages_iwa()})
    write_zip(out / "keynote.key", {"Index/Slide.iwa": make_slide_iwa()})
    write_zip(
        out / "legacy.pages",
        {
            "index.xml": f'<sl:document xmlns:sl="{SL_NS}" xmlns:sf="{SF_NS}">'
            "<sf:p>Legacy Pages paragraph.</sf:p></sl:document>",
        },
    )
    write_zip(
        out / "legacy.key",
        {
            "index.apxl": f'<key:presentation xmlns:key="{KEY_NS}" xmlns:sf="{SF_NS}">'
            "<sf:p>Legacy Keynote slide.</sf:p></key:presentation>",
        },
    )


if __name__ == "__main__":
    main()
