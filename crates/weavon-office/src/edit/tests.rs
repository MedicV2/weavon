use std::collections::BTreeMap;

use weavon_archive::zip::{Archive, ArchiveLimits, ArchiveOverlay, ArchiveWriter};
use weavon_core::locator::{BlockNo, Locator, PageNo, Part};

use super::{EditOptions, EditOutcome};

mod cell_text;
mod diagnostics;
mod formulas;
mod pptx;
mod sheets;
mod slides;
mod text;
mod verify;
mod xlsx;

#[derive(Clone, Copy)]
struct Names {
    p: &'static str,
    a: &'static str,
    r: &'static str,
    rel: &'static str,
    s: &'static str,
}

const TRANSITIONAL: Names = Names {
    p: "http://schemas.openxmlformats.org/presentationml/2006/main",
    a: "http://schemas.openxmlformats.org/drawingml/2006/main",
    r: "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    rel: "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    s: "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
};

const STRICT: Names = Names {
    p: "http://purl.oclc.org/ooxml/presentationml/main",
    a: "http://purl.oclc.org/ooxml/drawingml/main",
    r: "http://purl.oclc.org/ooxml/officeDocument/relationships",
    rel: "http://purl.oclc.org/ooxml/officeDocument/relationships",
    s: "http://purl.oclc.org/ooxml/spreadsheetml/main",
};

const PACKAGE_RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const PML: &str = "application/vnd.openxmlformats-officedocument.presentationml";
const SML: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89";

enum Entry {
    Deflated(String, String),
    Stored(String, Vec<u8>),
}

fn zip(entries: Vec<Entry>) -> Vec<u8> {
    let mut writer = ArchiveWriter::new();
    for entry in entries {
        match entry {
            Entry::Deflated(name, text) => writer.write_deflated(&name, text.as_bytes()).unwrap(),
            Entry::Stored(name, bytes) => writer.write_stored(&name, &bytes).unwrap(),
        }
    }
    writer.finish().unwrap()
}

fn xml(name: &str, text: String) -> Entry {
    Entry::Deflated(
        name.to_owned(),
        format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{text}"#),
    )
}

fn rels(n: Names, list: &[(&str, &str, &str)]) -> String {
    let items: String = list
        .iter()
        .map(|(id, kind, target)| {
            let kind = if kind.starts_with("http") {
                (*kind).to_owned()
            } else {
                format!("{}/{kind}", n.rel)
            };
            format!(r#"<Relationship Id="{id}" Type="{kind}" Target="{target}"/>"#)
        })
        .collect();
    format!(r#"<Relationships xmlns="{PACKAGE_RELS}">{items}</Relationships>"#)
}

fn shape(id: u32, name: &str, placeholder: &str, paragraphs: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr/><p:nvPr>{placeholder}</p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{paragraphs}</p:txBody></p:sp>"#
    )
}

fn run(props: &str, text: &str) -> String {
    format!(r#"<a:r><a:rPr lang="en-US"{props}/><a:t>{text}</a:t></a:r>"#)
}

fn slide_part(n: Names, root: &str, shapes: &str) -> String {
    format!(
        r#"<p:{root} xmlns:a="{a}" xmlns:r="{r}" xmlns:p="{p}"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld></p:{root}>"#,
        a = n.a,
        r = n.r,
        p = n.p
    )
}

fn deck(n: Names) -> Vec<u8> {
    let title = shape(
        2,
        "Title 1",
        r#"<p:ph type="title"/>"#,
        &format!(
            "<a:p>{}{}{}</a:p>",
            run(r#" b="1""#, "Quarterly "),
            run(r#" i="1""#, "Rep"),
            run("", "ort")
        ),
    );
    let body = shape(
        3,
        "Body 2",
        r#"<p:ph idx="1"/>"#,
        &format!(
            r#"<a:p><a:pPr lvl="1"/>{}{}{}</a:p><a:p><a:pPr/><a:endParaRPr lang="en-US" sz="2000" dirty="0"/></a:p><a:p>{}</a:p>"#,
            run(r#" sz="2400""#, "Hello {{"),
            run(r#" sz="1800""#, "na"),
            run("", "me}}!"),
            run("", "Total: {{ amount }}")
        ),
    );
    let picture = r#"<p:pic><p:nvPicPr><p:cNvPr id="4" name="Picture 3"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId2"/></p:blipFill><p:spPr/></p:pic>"#;
    let slide1 = slide_part(n, "sld", &format!("{title}{body}{picture}"));
    let table = format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="5" name="Table 4"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tr h="370840"><a:tc><a:txBody><a:bodyPr/><a:p>{}</a:p></a:txBody></a:tc><a:tc><a:txBody><a:bodyPr/><a:p>{}</a:p></a:txBody></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
        run("", "Cell A"),
        run("", "Cell B")
    );
    let alternate = format!(
        r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice Requires="p14">{}</mc:Choice><mc:Fallback>{}</mc:Fallback></mc:AlternateContent>"#,
        shape(
            6,
            "Choice",
            "",
            &format!("<a:p>{}</a:p>", run("", "Choice text"))
        ),
        shape(
            6,
            "Fallback",
            "",
            &format!("<a:p>{}</a:p>", run("", "Fallback text"))
        )
    );
    let link = shape(
        7,
        "Link",
        "",
        r#"<a:p><a:r><a:rPr lang="en-US"><a:hlinkClick r:id="rId2" action="ppaction://hlinksldjump"/></a:rPr><a:t>Go to the end</a:t></a:r></a:p>"#,
    );
    let slide2 = slide_part(n, "sld", &format!("{table}{alternate}{link}"));
    let slide3 = slide_part(
        n,
        "sld",
        &shape(
            2,
            "Title 1",
            "",
            &format!("<a:p>{}</a:p>", run("", "Third slide")),
        ),
    );
    let notes = slide_part(
        n,
        "notes",
        &format!(
            "{}{}",
            shape(2, "Slide Image", r#"<p:ph type="sldImg"/>"#, ""),
            shape(
                3,
                "Notes",
                r#"<p:ph type="body" idx="1"/>"#,
                &format!("<a:p>{}</a:p>", run("", "Speaker notes for {{name}}"))
            )
        ),
    );
    let presentation = format!(
        r#"<p:presentation xmlns:a="{a}" xmlns:r="{r}" xmlns:p="{p}"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:notesMasterIdLst><p:notesMasterId r:id="rId6"/></p:notesMasterIdLst><p:sldIdLst>
  <p:sldId id="256" r:id="rId2"/>
  <p:sldId id="257" r:id="rId3"/>
  <p:sldId id="258" r:id="rId4"/>
</p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/><p:custShowLst><p:custShow name="Short" id="0"><p:sldLst><p:sld r:id="rId2"/><p:sld r:id="rId4"/></p:sldLst></p:custShow></p:custShowLst><p:extLst><p:ext uri="{{521415D9-36F7-43E2-AB2F-B90AF26B5E84}}"><p14:sectionLst xmlns:p14="http://schemas.microsoft.com/office/powerpoint/2010/main"><p14:section name="Intro" id="{{6A7B1C2D-0000-4000-8000-000000000001}}"><p14:sldIdLst><p14:sldId id="256"/></p14:sldIdLst></p14:section><p14:section name="Rest" id="{{6A7B1C2D-0000-4000-8000-000000000002}}"><p14:sldIdLst><p14:sldId id="257"/><p14:sldId id="258"/></p14:sldIdLst></p14:section></p14:sectionLst></p:ext></p:extLst></p:presentation>"#,
        a = n.a,
        r = n.r,
        p = n.p
    );
    let types = format!(
        r#"<Types xmlns="{TYPES}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/ppt/presentation.xml" ContentType="{PML}.presentation.main+xml"/><Override PartName="/ppt/slides/slide1.xml" ContentType="{PML}.slide+xml"/><Override PartName="/ppt/slides/slide2.xml" ContentType="{PML}.slide+xml"/><Override PartName="/ppt/slides/slide3.xml" ContentType="{PML}.slide+xml"/><Override PartName="/ppt/notesSlides/notesSlide1.xml" ContentType="{PML}.notesSlide+xml"/><Override PartName="/ppt/notesMasters/notesMaster1.xml" ContentType="{PML}.notesMaster+xml"/><Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="{PML}.slideLayout+xml"/><Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="{PML}.slideMaster+xml"/><Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/></Types>"#
    );
    let layout = slide_part(n, "sldLayout", "");
    let master = slide_part(n, "sldMaster", "");
    let notes_master = slide_part(n, "notesMaster", "");
    zip(vec![
        xml("[Content_Types].xml", types),
        xml(
            "_rels/.rels",
            rels(n, &[("rId1", "officeDocument", "ppt/presentation.xml")]),
        ),
        xml("ppt/presentation.xml", presentation),
        xml(
            "ppt/_rels/presentation.xml.rels",
            rels(
                n,
                &[
                    ("rId1", "slideMaster", "slideMasters/slideMaster1.xml"),
                    ("rId2", "slide", "slides/slide1.xml"),
                    ("rId3", "slide", "slides/slide2.xml"),
                    ("rId4", "slide", "slides/slide3.xml"),
                    ("rId5", "theme", "theme/theme1.xml"),
                    ("rId6", "notesMaster", "notesMasters/notesMaster1.xml"),
                ],
            ),
        ),
        xml("ppt/slides/slide1.xml", slide1),
        xml(
            "ppt/slides/_rels/slide1.xml.rels",
            rels(
                n,
                &[
                    ("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"),
                    ("rId2", "image", "../media/image1.png"),
                    ("rId3", "notesSlide", "../notesSlides/notesSlide1.xml"),
                ],
            ),
        ),
        xml("ppt/slides/slide2.xml", slide2),
        xml(
            "ppt/slides/_rels/slide2.xml.rels",
            rels(
                n,
                &[
                    ("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"),
                    ("rId2", "slide", "slide3.xml"),
                ],
            ),
        ),
        xml("ppt/slides/slide3.xml", slide3),
        xml(
            "ppt/slides/_rels/slide3.xml.rels",
            rels(
                n,
                &[("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")],
            ),
        ),
        xml("ppt/notesSlides/notesSlide1.xml", notes),
        xml(
            "ppt/notesSlides/_rels/notesSlide1.xml.rels",
            rels(
                n,
                &[
                    ("rId1", "notesMaster", "../notesMasters/notesMaster1.xml"),
                    ("rId2", "slide", "../slides/slide1.xml"),
                ],
            ),
        ),
        xml("ppt/notesMasters/notesMaster1.xml", notes_master),
        xml(
            "ppt/notesMasters/_rels/notesMaster1.xml.rels",
            rels(n, &[("rId1", "theme", "../theme/theme1.xml")]),
        ),
        xml("ppt/slideLayouts/slideLayout1.xml", layout),
        xml(
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            rels(
                n,
                &[("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")],
            ),
        ),
        xml("ppt/slideMasters/slideMaster1.xml", master),
        xml(
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            rels(
                n,
                &[
                    ("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"),
                    ("rId2", "theme", "../theme/theme1.xml"),
                ],
            ),
        ),
        xml(
            "ppt/theme/theme1.xml",
            format!(
                r#"<a:theme xmlns:a="{}" name="Office"><a:themeElements/></a:theme>"#,
                n.a
            ),
        ),
        Entry::Stored("ppt/media/image1.png".to_owned(), PNG.to_vec()),
    ])
}

fn sheet_part(n: Names, body: &str) -> String {
    format!(
        r#"<worksheet xmlns="{}" xmlns:r="{}">{body}<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/></worksheet>"#,
        n.s, n.r
    )
}

fn inline(cell: &str, text: &str) -> String {
    format!(r#"<c r="{cell}" t="inlineStr"><is><t>{text}</t></is></c>"#)
}

fn workbook(n: Names, formulas: bool) -> Vec<u8> {
    let c2 = if formulas {
        r#"<c r="C2"><f>B2*2</f><v>0</v></c>"#
    } else {
        r#"<c r="C2"><v>0</v></c>"#
    };
    let sales = sheet_part(
        n,
        &format!(
            r#"<dimension ref="A1:C5"/><sheetViews><sheetView workbookViewId="0"/></sheetViews><sheetFormatPr defaultRowHeight="15"/><cols><col min="4" max="4" width="12" style="2" customWidth="1"/></cols><sheetData>
<row r="1" spans="1:3"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" s="1"><v>45000</v></c></row>
<row r="2" spans="1:3"><c r="A2" s="1" t="s"><v>2</v></c><c r="B2" s="2" t="s"><v>3</v></c>{c2}</row>
<row r="5" spans="1:3" s="2" customFormat="1">{}</row>
</sheetData><mergeCells count="1"><mergeCell ref="A7:B8"/></mergeCells>"#,
            inline("A5", "Note: {{ name }} owes {{amount}}")
        ),
    );
    let (shared, array) = if formulas {
        (
            r#"<c r="C2"><f t="shared" ref="C2:C3" si="0">B2*2</f><v>20</v></c>"#,
            r#"<c r="D4"><f t="array" ref="D4:D5">B2:B3*2</f><v>20</v></c>"#,
        )
    } else {
        (r#"<c r="C2"><v>20</v></c>"#, r#"<c r="D4"><v>20</v></c>"#)
    };
    let child = if formulas {
        r#"<c r="C3"><f t="shared" si="0"/><v>10</v></c>"#
    } else {
        r#"<c r="C3"><v>10</v></c>"#
    };
    let data = sheet_part(
        n,
        &format!(
            r#"<dimension ref="A1:D5"/><sheetData><row r="1">{}{}</row><row r="2"><c r="A2" t="inlineStr"><is><t>x</t></is></c><c r="B2"><v>10</v></c>{shared}</row><row r="3"><c r="B3"><v>5</v></c>{child}</row><row r="4">{array}</row><row r="5"><c r="D5"><v>10</v></c></row></sheetData><tableParts count="1"><tablePart r:id="rId1"/></tableParts>"#,
            inline("A1", "Key"),
            inline("B1", "Value")
        ),
    );
    let report = sheet_part(
        n,
        &format!(
            r#"<dimension ref="A1:C6"/><sheetData>
  <row r="1">{}</row>
  <row r="3" spans="1:3"><c r="A3"><v>1</v></c><c r="C3" s="2"><v>3</v></c></row>
  <row r="6"><c r="B6" t="b"><v>1</v></c></row>
</sheetData><mergeCells count="2"><mergeCell ref="A3:B4"/><mergeCell ref="A6:C6"/></mergeCells>"#,
            inline("A1", "Title")
        ),
    );
    let workbook = format!(
        r#"<workbook xmlns="{}" xmlns:r="{}"><fileVersion appName="xl"/><workbookPr/><bookViews><workbookView/></bookViews><sheets><sheet name="Sales" sheetId="1" r:id="rId1"/><sheet name="Data Sheet" sheetId="2" r:id="rId2"/><sheet name="Report" sheetId="3" r:id="rId3"/></sheets><definedNames><definedName name="Total">'Data Sheet'!$B$2</definedName><definedName name="Local" localSheetId="0">Sales!$A$2</definedName><definedName name="Columns">'Data Sheet'!$A:$A</definedName></definedNames><calcPr calcId="191029"/></workbook>"#,
        n.s, n.r
    );
    let strings = format!(
        r#"<sst xmlns="{}" count="4" uniqueCount="4"><si><t>Region</t></si><si><t>Amount</t></si><si><r><rPr><b/></rPr><t xml:space="preserve">Hello </t></r><r><t>{{{{name}}}}</t></r></si><si><t>{{{{amount}}}}</t></si></sst>"#,
        n.s
    );
    let styles = format!(
        r#"<styleSheet xmlns="{}"><fonts count="1"><font><sz val="11"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="3"><xf/><xf numFmtId="3" applyNumberFormat="1"/><xf numFmtId="4" applyNumberFormat="1"/></cellXfs></styleSheet>"#,
        n.s
    );
    let table = format!(
        r#"<table xmlns="{}" id="1" name="Table1" displayName="Table1" ref="A1:B3" totalsRowShown="0"><autoFilter ref="A1:B3"/><tableColumns count="2"><tableColumn id="1" name="Key"/><tableColumn id="2" name="Value"/></tableColumns></table>"#,
        n.s
    );
    let mut book_rels = vec![
        ("rId1", "worksheet", "worksheets/sheet1.xml"),
        ("rId2", "worksheet", "worksheets/sheet2.xml"),
        ("rId3", "worksheet", "worksheets/sheet3.xml"),
        ("rId4", "styles", "styles.xml"),
        ("rId5", "sharedStrings", "sharedStrings.xml"),
        ("rId6", "theme", "theme/theme1.xml"),
    ];
    let mut overrides = String::new();
    let mut entries = vec![];
    if formulas {
        book_rels.push(("rId7", "calcChain", "calcChain.xml"));
        overrides.push_str(&format!(
            r#"<Override PartName="/xl/calcChain.xml" ContentType="{SML}.calcChain+xml"/>"#
        ));
        entries.push(xml(
            "xl/calcChain.xml",
            format!(
                r#"<calcChain xmlns="{}"><c r="C2" i="1"/><c r="C2" i="2"/><c r="C3" i="2"/><c r="D4" i="2" a="1"/></calcChain>"#,
                n.s
            ),
        ));
    }
    let types = format!(
        r#"<Types xmlns="{TYPES}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="{SML}.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="{SML}.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="{SML}.worksheet+xml"/><Override PartName="/xl/worksheets/sheet3.xml" ContentType="{SML}.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="{SML}.styles+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="{SML}.sharedStrings+xml"/><Override PartName="/xl/tables/table1.xml" ContentType="{SML}.table+xml"/><Override PartName="/xl/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>{overrides}</Types>"#
    );
    let mut all = vec![
        xml("[Content_Types].xml", types),
        xml(
            "_rels/.rels",
            rels(n, &[("rId1", "officeDocument", "xl/workbook.xml")]),
        ),
        xml("xl/workbook.xml", workbook),
        xml("xl/_rels/workbook.xml.rels", rels(n, &book_rels)),
        xml("xl/worksheets/sheet1.xml", sales),
        xml("xl/worksheets/sheet2.xml", data),
        xml(
            "xl/worksheets/_rels/sheet2.xml.rels",
            rels(n, &[("rId1", "table", "../tables/table1.xml")]),
        ),
        xml("xl/worksheets/sheet3.xml", report),
        xml("xl/tables/table1.xml", table),
        xml("xl/styles.xml", styles),
        xml("xl/sharedStrings.xml", strings),
        xml(
            "xl/theme/theme1.xml",
            format!(
                r#"<a:theme xmlns:a="{}" name="Office"><a:themeElements/></a:theme>"#,
                n.a
            ),
        ),
    ];
    all.extend(entries);
    zip(all)
}

fn patched(bytes: &[u8], changes: &[(&str, Option<&str>)]) -> Vec<u8> {
    let mut overlay = ArchiveOverlay::open(bytes, ArchiveLimits::default()).unwrap();
    for (name, text) in changes {
        let has = overlay.part(name).unwrap().is_some();
        match (text, has) {
            (Some(text), true) => overlay.replace(*name, text.as_bytes().to_vec()).unwrap(),
            (Some(text), false) => overlay.add(*name, text.as_bytes().to_vec()).unwrap(),
            (None, _) => overlay.remove(name).unwrap(),
        }
    }
    overlay.write().unwrap().bytes
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut archive = Archive::open(bytes, ArchiveLimits::default()).unwrap();
    String::from_utf8(archive.read(name).unwrap().unwrap()).unwrap()
}

fn names(bytes: &[u8]) -> Vec<String> {
    Archive::open(bytes, ArchiveLimits::default())
        .unwrap()
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

fn changed_entries(before: &[u8], after: &[u8]) -> Vec<String> {
    let records = |bytes: &[u8]| -> BTreeMap<String, Vec<u8>> {
        let archive = Archive::open(bytes, ArchiveLimits::default()).unwrap();
        archive
            .raw_entries()
            .map(|entry| {
                let entry = entry.unwrap();
                let mut record = entry.local_header().to_vec();
                record.extend_from_slice(entry.data());
                record.extend_from_slice(entry.data_descriptor().unwrap_or_default());
                (String::from_utf8_lossy(entry.name()).into_owned(), record)
            })
            .collect()
    };
    let (old, new) = (records(before), records(after));
    let mut changed: Vec<String> = old
        .keys()
        .chain(new.keys())
        .filter(|name| old.get(*name) != new.get(*name))
        .cloned()
        .collect();
    changed.sort();
    changed.dedup();
    changed
}

fn options() -> EditOptions {
    EditOptions::new("deck.pptx")
}

fn page(number: u32) -> PageNo {
    PageNo::new(number).unwrap()
}

fn block(page_number: u32, block_number: u32) -> Part {
    Part::Block {
        page: page(page_number),
        block: BlockNo::new(block_number).unwrap(),
    }
}

fn loc(text: &str) -> Locator {
    text.parse().unwrap()
}

fn mapping(outcome: &EditOutcome) -> Vec<(String, String)> {
    outcome
        .receipt()
        .moves
        .iter()
        .map(|movement| (movement.old.to_string(), movement.new.to_string()))
        .collect()
}
