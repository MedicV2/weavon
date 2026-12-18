#!/usr/bin/env python3
import io
import pathlib
import zipfile

R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
RELS = "http://schemas.openxmlformats.org/package/2006/relationships"
NAMESPACES = (
    'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
    'xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" '
    'xmlns:w16se="http://schemas.microsoft.com/office/word/2015/wordml/symex" '
    'xmlns:v="urn:schemas-microsoft-com:vml" '
    'xmlns:o="urn:schemas-microsoft-com:office:office" '
    'mc:Ignorable="w16se"'
)

DOCUMENTS = {
    "bookmark": (
        '<w:p><w:r><w:rPr><w:rStyle w:val="Italic"/></w:rPr><w:t xml:space="preserve">One </w:t></w:r>'
        '<w:bookmarkStart w:id="0" w:name="_GoBack"/>'
        '<w:r><w:rPr><w:rStyle w:val="Italic"/><w:b/></w:rPr><w:t>two</w:t></w:r>'
        '<w:bookmarkEnd w:id="0"/></w:p>',
        {"styles": '<w:style w:type="character" w:styleId="Italic"><w:rPr><w:i/></w:rPr></w:style>'},
    ),
    "list-note-table": (
        '<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>'
        '<w:r><w:t>Item</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>'
        '<w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="auto"/></w:pBdr></w:pPr>'
        '<w:r><w:t>Rule</w:t></w:r></w:p>'
        '<w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>'
        '<w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>',
        {
            "numbering": '<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/>'
            '<w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>'
            '<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>',
            "footnotes": '<w:footnote w:id="1"><w:p><w:r><w:t>Note</w:t></w:r></w:p></w:footnote>',
        },
    ),
}


def docx(body, parts):
    files = {}
    rels = ""
    for kind, content in parts.items():
        rels += f'<Relationship Id="r{kind}" Type="{R}/{kind}" Target="{kind}.xml"/>'
        files[f"word/{kind}.xml"] = f"<w:{kind} {NAMESPACES}>{content}</w:{kind}>"
    files["_rels/.rels"] = (
        f'<Relationships xmlns="{RELS}"><Relationship Id="rId1" '
        f'Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>'
    )
    files["word/_rels/document.xml.rels"] = f'<Relationships xmlns="{RELS}">{rels}</Relationships>'
    files["word/document.xml"] = f"<w:document {NAMESPACES}><w:body>{body}</w:body></w:document>"
    return files


def write_zip(path, files, compression):
    with zipfile.ZipFile(path, "w") as archive:
        for name, text in files.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = compression
            archive.writestr(info, text)


CONTENT_TYPES = (
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    '<Default Extension="xml" ContentType="application/xml"/>'
    '<Override PartName="/word/document.xml" '
    'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
    "</Types>"
)

EDITABLE_BODY = (
    '<w:p w14:paraId="00000001"><w:r><w:t xml:space="preserve">One </w:t></w:r>'
    "<w:r><w:rPr><w:b/></w:rPr><w:t>two {{name}}</w:t></w:r></w:p>"
    '<w:p w14:paraId="00000002"><w:r><w:t>{{#show}}Visible{{/show}}</w:t></w:r></w:p>'
    "<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell1</w:t></w:r></w:p></w:tc>"
    "<w:tc><w:p><w:r><w:t>Cell2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"
)


def editable_docx_bytes():
    files = docx(EDITABLE_BODY, {})
    files["[Content_Types].xml"] = CONTENT_TYPES
    files["word/document.xml"] = (
        f'<w:document {NAMESPACES} xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">'
        f"<w:body>{EDITABLE_BODY}</w:body></w:document>"
    )
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as archive:
        for name, text in files.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(info, text)
    return buf.getvalue()


def main():
    fuzz_dir = pathlib.Path(__file__).resolve().parent
    out = fuzz_dir / "seeds" / "docx_read"
    out.mkdir(parents=True, exist_ok=True)
    for name, (body, parts) in DOCUMENTS.items():
        for suffix, compression in (("stored", zipfile.ZIP_STORED), ("deflated", zipfile.ZIP_DEFLATED)):
            write_zip(out / f"{name}-{suffix}.docx", docx(body, parts), compression)

    edit_out = fuzz_dir / "seeds" / "docx_edit"
    edit_out.mkdir(parents=True, exist_ok=True)
    raw = editable_docx_bytes()
    for mode, label in (
        (0, "index"),
        (1, "replace"),
        (2, "track"),
        (3, "comment-text"),
        (11, "comment-block"),
        (4, "insert-para"),
        (12, "insert-row"),
        (5, "fill"),
    ):
        (edit_out / f"{label}.bin").write_bytes(bytes([mode]) + raw)


if __name__ == "__main__":
    main()
