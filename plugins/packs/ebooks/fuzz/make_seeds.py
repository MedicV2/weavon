#!/usr/bin/env python3
import pathlib
import struct
import zipfile

COMIC_INFO = (
    '<?xml version="1.0" encoding="utf-8"?>'
    "<ComicInfo><Title>Issue One</Title><Writer>Ana Ruiz</Writer>"
    '<Pages><Page Image="0" Type="FrontCover"/></Pages></ComicInfo>'
)

FDX = (
    '<?xml version="1.0" encoding="UTF-8"?>'
    '<FinalDraft DocumentType="Script" Version="5"><Content>'
    '<Paragraph Type="Scene Heading"><Text>INT. ROOM - DAY</Text></Paragraph>'
    '<Paragraph Type="Action"><Text>Rain falls.</Text></Paragraph>'
    '<Paragraph Type="Character"><Text>MARA</Text></Paragraph>'
    '<Paragraph Type="Dialogue"><Text>Hello.</Text></Paragraph>'
    "</Content></FinalDraft>"
)

XPS_NS = "http://schemas.microsoft.com/xps/2005/06"
RELS_NS = "http://schemas.openxmlformats.org/package/2006/relationships"


def write_zip(path, files):
    with zipfile.ZipFile(path, "w") as archive:
        for name, data in files.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(info, data)


def make_palmdoc():
    text = b"<html><body><h1>Chapter 1</h1><p>Hello Kindle.</p></body></html>"
    rec0 = bytearray(16)
    struct.pack_into(">HHIHH", rec0, 0, 1, 0, len(text), 1, 4096)
    mobi = bytearray(232)
    mobi[0:4] = b"MOBI"
    struct.pack_into(">IIIIII", mobi, 4, 232, 2, 65001, 1, 6, 0xFFFFFFFF)
    title = b"Sample Book"
    title_off = len(rec0) + len(mobi)
    struct.pack_into(">II", mobi, 68, title_off, len(title))
    rec0 += mobi + title

    header = bytearray(78)
    header[0:11] = b"Sample Book"
    header[60:68] = b"BOOKMOBI"
    struct.pack_into(">H", header, 76, 2)
    off0 = 78 + 16
    off1 = off0 + len(rec0)
    table = struct.pack(">II", off0, 0) + struct.pack(">II", off1, 1)
    return bytes(header) + table + bytes(rec0) + text


def make_xps_files():
    return {
        "_rels/.rels": f'<Relationships xmlns="{RELS_NS}"><Relationship Id="r1" '
        f'Type="{XPS_NS}/fixedrepresentation" Target="/FixedDocumentSequence.fdseq"/></Relationships>',
        "FixedDocumentSequence.fdseq": f'<FixedDocumentSequence xmlns="{XPS_NS}">'
        '<DocumentReference Source="/Documents/1/FixedDocument.fdoc"/></FixedDocumentSequence>',
        "Documents/1/FixedDocument.fdoc": f'<FixedDocument xmlns="{XPS_NS}">'
        '<PageContent Source="/Documents/1/Pages/1.fpage"/></FixedDocument>',
        "Documents/1/Pages/1.fpage": f'<FixedPage xmlns="{XPS_NS}" Width="816" Height="1056">'
        '<Glyphs OriginX="72" OriginY="72" FontRenderingEmSize="12" UnicodeString="Hello XPS"/>'
        "</FixedPage>",
    }


def make_cbz_files():
    return {
        "ComicInfo.xml": COMIC_INFO,
        "page1.jpg": b"\xff\xd8\xff\xd9",
    }


def main():
    out = pathlib.Path(__file__).resolve().parent / "seeds" / "ebooks_read"
    out.mkdir(parents=True, exist_ok=True)
    (out / "book.mobi").write_bytes(make_palmdoc())
    write_zip(out / "comic.cbz", make_cbz_files())
    write_zip(out / "doc.xps", make_xps_files())
    (out / "script.fdx").write_text(FDX, encoding="utf-8")


if __name__ == "__main__":
    main()
