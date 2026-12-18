#!/usr/bin/env python3
import io
import pathlib
import zipfile

R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
RELS = "http://schemas.openxmlformats.org/package/2006/relationships"
S = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
P = "http://schemas.openxmlformats.org/presentationml/2006/main"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"

XLSX = {
    "_rels/.rels": f'<Relationships xmlns="{RELS}"><Relationship Id="rId1" '
    f'Type="{R}/officeDocument" Target="xl/workbook.xml" /></Relationships>',
    "xl/workbook.xml": f'<workbook xmlns="{S}" xmlns:r="{R}"><sheets>'
    '<sheet name="Data Set" r:id="rId1" /></sheets></workbook>',
    "xl/_rels/workbook.xml.rels": f'<Relationships xmlns="{RELS}">'
    f'<Relationship Id="rId1" Type="{R}/worksheet" Target="worksheets/sheet.xml" />'
    f'<Relationship Id="rId2" Type="{R}/sharedStrings" Target="sharedStrings.xml" />'
    f'<Relationship Id="rId3" Type="{R}/styles" Target="styles.xml" /></Relationships>',
    "xl/worksheets/sheet.xml": f'<worksheet xmlns="{S}"><sheetData><row>'
    '<c r="A1" t="s"><v>0</v></c><c r="C1" s="0"><v>45000.5</v></c>'
    '<c r="D1" t="inlineStr"><is><r><t>Rich</t></r></is></c></row></sheetData></worksheet>',
    "xl/sharedStrings.xml": f'<sst xmlns="{S}"><si><t>Name</t></si></sst>',
    "xl/styles.xml": f'<styleSheet xmlns="{S}"><fonts><font><b val="0" /><i /></font></fonts>'
    '<cellXfs><xf fontId="0" numFmtId="14" /></cellXfs></styleSheet>',
}

PPTX = {
    "ppt/presentation.xml": f'<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst>'
    '<p:sldId r:id="slide" /></p:sldIdLst></p:presentation>',
    "ppt/_rels/presentation.xml.rels": f'<Relationships xmlns="{RELS}"><Relationship Id="slide" '
    f'Type="{R}/slide" Target="slides/slide1.xml" /></Relationships>',
    "ppt/slides/slide1.xml": f'<p:sld xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree>'
    "<p:sp><p:txBody><a:p><a:r><a:t>Title</a:t></a:r></a:p></p:txBody></p:sp>"
    "<p:grpSp><p:sp><p:txBody><a:p><a:r><a:t>Grouped</a:t></a:r></a:p></p:txBody></p:sp></p:grpSp>"
    "</p:spTree></p:cSld></p:sld>",
}


def write_zip(path, files, compression):
    with zipfile.ZipFile(path, "w") as archive:
        for name, text in files.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = compression
            archive.writestr(info, text)


XLSX_EDIT = dict(
    XLSX,
    **{
        "[Content_Types].xml": '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/></Types>',
        "xl/worksheets/sheet.xml": f'<worksheet xmlns="{S}"><sheetData>'
        '<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="inlineStr"><is><t>{{title}}</t></is></c></row>'
        '<row r="2"><c r="A2"><v>10</v></c><c r="B2" t="inlineStr"><is><t>{{total}}</t></is></c></row>'
        "</sheetData></worksheet>",
    },
)

PPTX_EDIT = dict(
    PPTX,
    **{
        "_rels/.rels": f'<Relationships xmlns="{RELS}"><Relationship Id="rId1" '
        f'Type="{R}/officeDocument" Target="ppt/presentation.xml"/></Relationships>',
        "[Content_Types].xml": '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/ppt/slides/slide1.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/></Types>',
        "ppt/slides/slide1.xml": f'<p:sld xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree>'
        '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
        '<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title 1"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/>'
        "<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Title {{title}}</a:t></a:r></a:p></p:txBody></p:sp>"
        "</p:spTree></p:cSld></p:sld>",
    },
)


def zip_bytes(files):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as archive:
        for name, text in files.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(info, text)
    return buf.getvalue()


def main():
    seeds = pathlib.Path(__file__).resolve().parent / "seeds"
    for target, extension, files in (("xlsx_read", "xlsx", XLSX), ("pptx_read", "pptx", PPTX)):
        (seeds / target).mkdir(parents=True, exist_ok=True)
        for suffix, compression in (("stored", zipfile.ZIP_STORED), ("deflated", zipfile.ZIP_DEFLATED)):
            write_zip(seeds / target / f"package-{suffix}.{extension}", files, compression)

    xlsx_raw = zip_bytes(XLSX_EDIT)
    (seeds / "xlsx_edit").mkdir(parents=True, exist_ok=True)
    for mode, label in ((0, "set-cells"), (1, "replace"), (2, "insert-row"), (3, "delete-row"), (4, "fill")):
        (seeds / "xlsx_edit" / f"{label}.bin").write_bytes(bytes([mode]) + xlsx_raw)

    pptx_raw = zip_bytes(PPTX_EDIT)
    (seeds / "pptx_edit").mkdir(parents=True, exist_ok=True)
    for mode, label in ((0, "set-text"), (1, "replace"), (2, "duplicate"), (3, "insert"), (6, "fill")):
        (seeds / "pptx_edit" / f"{label}.bin").write_bytes(bytes([mode]) + pptx_raw)


if __name__ == "__main__":
    main()
