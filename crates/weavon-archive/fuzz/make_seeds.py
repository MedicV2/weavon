#!/usr/bin/env python3
import io
import pathlib
import zipfile

RELS = "http://schemas.openxmlformats.org/package/2006/relationships"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
ROOT_RELS = (
    f'<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/officeDocument" '
    f'Target="word/document.xml"/><Relationship Id="rId2" Type="{R}/hyperlink" '
    'Target="https://example.org/a%20b" TargetMode="External"/></Relationships>'
)

ARCHIVES = {
    "package": {
        "_rels/.rels": ROOT_RELS,
        "word/document.xml": "<document><body>Text</body></document>",
        "media/": "",
        "media/image.png": "PNG",
    },
    "one-entry": {"mimetype": "application/epub+zip"},
}

NO_HTML_ENTITIES = b"\x00"
HTML_ENTITIES = b"\x01"

XML = {
    "relationships": NO_HTML_ENTITIES + ROOT_RELS.encode(),
    "entities": NO_HTML_ENTITIES
    + b'<?xml version="1.0"?><!DOCTYPE d [<!ENTITY e "one &amp; two">]>'
    + b'<d xmlns:a="urn:a" a:k="v">&e;<![CDATA[<x>]]><?pi data?><!-- c --></d>',
    "html-entities": HTML_ENTITIES + b"<p>caf&eacute; &#x263A; &#65;</p>",
}


def write_zip(path, files, compression):
    with zipfile.ZipFile(path, "w") as archive:
        for name, text in files.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = compression
            archive.writestr(info, text)


W_NS = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
A_NS = "http://schemas.openxmlformats.org/drawingml/2006/main"

OOXML_RUNS = {
    "word-runs": b"\x00"
    + (
        f'<w:p xmlns:w="{W_NS}"><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Hel</w:t></w:r>'
        "<w:r><w:t>lo</w:t><w:tab/><w:t>world</w:t></w:r></w:p>"
    ).encode(),
    "word-replace-all": b"\x0c"
    + (
        f'<w:p xmlns:w="{W_NS}"><w:r><w:t>alpha beta alpha</w:t></w:r></w:p>'
    ).encode(),
    "drawing-runs": b"\x03"
    + (
        f'<a:p xmlns:a="{A_NS}"><a:r><a:t>Slide </a:t></a:r><a:br/><a:r><a:t>text</a:t></a:r></a:p>'
    ).encode(),
}


def zip_bytes(files, compression):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as archive:
        for name, text in files.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = compression
            archive.writestr(info, text)
    return buf.getvalue()


def main():
    seeds = pathlib.Path(__file__).resolve().parent / "seeds"
    for sub in ("zip_read", "xml_parse", "zip_overlay", "ooxml_splice"):
        (seeds / sub).mkdir(parents=True, exist_ok=True)
    for name, files in ARCHIVES.items():
        for suffix, compression in (("stored", zipfile.ZIP_STORED), ("deflated", zipfile.ZIP_DEFLATED)):
            write_zip(seeds / "zip_read" / f"{name}-{suffix}.zip", files, compression)
    for name, data in XML.items():
        (seeds / "xml_parse" / f"{name}.xml").write_bytes(data)

    pkg_raw = zip_bytes(ARCHIVES["package"], zipfile.ZIP_DEFLATED)
    one_raw = zip_bytes(ARCHIVES["one-entry"], zipfile.ZIP_STORED)
    for mode, label, payload in (
        (0, "replace-part", pkg_raw),
        (1, "add-part", pkg_raw),
        (2, "remove-readd", pkg_raw),
        (3, "mimetype", one_raw),
    ):
        (seeds / "zip_overlay" / f"{label}.bin").write_bytes(bytes([mode]) + payload)

    for name, data in OOXML_RUNS.items():
        (seeds / "ooxml_splice" / f"{name}.bin").write_bytes(data)


if __name__ == "__main__":
    main()
