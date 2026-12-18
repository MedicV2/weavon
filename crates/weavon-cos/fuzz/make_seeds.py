#!/usr/bin/env python3
import pathlib
import zlib

CONTENT = b"BT /F1 12 Tf 72 720 Td (Hello COS) Tj ET\n"


def stream(dictionary, data):
    return b"<< %s /Length %d >>\nstream\n" % (dictionary, len(data)) + data + b"\nendstream"


def classic_pdf(objects, trailer):
    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for index, body in enumerate(objects):
        offsets.append(len(out))
        out += b"%d 0 obj\n" % (index + 1) + body + b"\nendobj\n"
    start = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    for offset in offsets:
        out += b"%010d 00000 n \n" % offset
    out += b"trailer\n<< /Size %d %s >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, trailer, start)
    return bytes(out)


def page_pdf(content_stream):
    return classic_pdf(
        [
            b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R] >> >>",
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
            b"/Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R /Annots [6 0 R] >>",
            content_stream,
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /V (Ada) /Rect [10 10 100 30] /P 3 0 R >>",
        ],
        b"/Root 1 0 R /ID [<01020304> <05060708>]",
    )


def xref_stream_pdf():
    objstm_body = b"3 0 << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>"
    objstm = stream(b"/Type /ObjStm /N 1 /First 4", objstm_body)
    out = bytearray(b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for num, body in (
        (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (4, objstm),
    ):
        offsets.append((num, len(out)))
        out += b"%d 0 obj\n" % num + body + b"\nendobj\n"
    xref_pos = len(out)
    rows = bytearray()
    rows += bytes([0, 0, 0, 255])
    rows += bytes([1, (offsets[0][1] >> 8) & 0xFF, offsets[0][1] & 0xFF, 0])
    rows += bytes([1, (offsets[1][1] >> 8) & 0xFF, offsets[1][1] & 0xFF, 0])
    rows += bytes([2, 0, 4, 0])
    rows += bytes([1, (offsets[2][1] >> 8) & 0xFF, offsets[2][1] & 0xFF, 0])
    rows += bytes([1, (xref_pos >> 8) & 0xFF, xref_pos & 0xFF, 0])
    compressed = zlib.compress(bytes(rows))
    xref_obj = stream(
        b"/Type /XRef /Size 6 /Root 1 0 R /W [1 2 1] /Filter /FlateDecode",
        compressed,
    )
    out += b"5 0 obj\n" + xref_obj + b"\nendobj\n"
    out += b"startxref\n%d\n%%%%EOF\n" % xref_pos
    return bytes(out)


def main():
    out = pathlib.Path(__file__).resolve().parent / "seeds" / "cos_parse"
    out.mkdir(parents=True, exist_ok=True)
    direct = b"<< /Key [1 -2 3.14 true false null /Name#20A (lit \\(str\\)) <4869> 1 0 R] >>"
    (out / "direct-object.bin").write_bytes(b"\x00" + direct)
    plain = page_pdf(stream(b"/Filter /FlateDecode", zlib.compress(CONTENT)))
    (out / "classic-doc.bin").write_bytes(b"\x01" + plain)
    (out / "repair-doc.bin").write_bytes(b"\x02" + plain.replace(b"startxref", b"corrupted"))
    (out / "optimize-doc.bin").write_bytes(b"\x1f" + plain)
    (out / "xref-objstm.bin").write_bytes(b"\x01" + xref_stream_pdf())


if __name__ == "__main__":
    main()
