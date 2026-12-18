use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;
use std::thread;

use weavon_archive::opc::{parse_relationships, resolve_target};
use weavon_archive::xml::{XmlDoc, XmlLimits, XmlOptions, parse};
use weavon_archive::zip::{Archive, ArchiveLimits, ArchiveWriter};
use weavon_ast::{
    Attr, Block, Cell, Inline, ListAttributes, MathType, MetaValue, Pandoc, Row, TableHead, Target,
};
use weavon_core::{
    Context, ConversionLimits, HighlightMethod, Limits, LogMessage, PureHost, ReaderOptions,
    Result, WriterOptions,
};

use crate::package::{A, P, R, RELS};

const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

fn zipped(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = ArchiveWriter::new();
    for (name, data) in parts {
        zip.write_deflated(name, data.as_bytes()).unwrap();
    }
    zip.finish().unwrap()
}

fn xlsx(cells: &str, strings: &str, target: &str) -> Vec<u8> {
    xlsx_with_styles(
        cells,
        strings,
        target,
        r#"<fonts><font><b val="0" /><i /></font></fonts><cellXfs><xf fontId="4" /></cellXfs>"#,
    )
}

fn xlsx_with_styles(cells: &str, strings: &str, target: &str, styles: &str) -> Vec<u8> {
    zipped(&[
        (
            "_rels/.rels",
            &format!(
                r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/officeDocument" Target="xl/workbook.xml" /></Relationships>"#
            ),
        ),
        (
            "xl/workbook.xml",
            &format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Data Set" r:id="rId1" /></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            &format!(
                r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/worksheet" Target="{target}" /><Relationship Id="rId2" Type="{R}/sharedStrings" Target="sharedStrings.xml" /><Relationship Id="rId3" Type="{R}/styles" Target="styles.xml" /></Relationships>"#
            ),
        ),
        (
            "xl/worksheets/sheet.xml",
            &format!(
                r#"<worksheet xmlns="{S}"><sheetData><row>{cells}</row></sheetData></worksheet>"#
            ),
        ),
        (
            "xl/sharedStrings.xml",
            &format!(r#"<sst xmlns="{S}">{strings}</sst>"#),
        ),
        (
            "xl/styles.xml",
            &format!(r#"<styleSheet xmlns="{S}">{styles}</styleSheet>"#),
        ),
    ])
}

fn read(format: &str, bytes: &[u8], context: &mut Context) -> Result<Pandoc> {
    let weavon_core::Reader::Binary(reader) = crate::reader(format).unwrap() else {
        panic!("binary reader")
    };
    let mut options = ReaderOptions::default();
    options.native_features = context.compat_mode().is_native();
    reader.read(bytes, &options, context)
}

fn write(doc: &Pandoc, options: &WriterOptions, context: &mut Context) -> Result<Vec<u8>> {
    let weavon_core::Writer::Binary(writer) = crate::writer("pptx").unwrap() else {
        panic!("binary writer")
    };
    let mut options = options.clone();
    options.native_features = context.compat_mode().is_native();
    writer.write(doc, &options, context)
}

fn on_small_stack(run: impl FnOnce() + Send + 'static) {
    thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

fn header(level: i64, text: &str) -> Block {
    Block::header(
        level,
        Attr::new(text, vec![], vec![]),
        vec![Inline::Str(text.into())],
    )
}

fn para(text: &str) -> Block {
    Block::Para(vec![Inline::Str(text.into())])
}

fn untitled_slide_heading() -> Block {
    Block::header(
        2,
        Attr::new("slide-1", vec![], vec![]),
        vec![Inline::Str("Slide 1".into())],
    )
}

fn compat_untitled_slide_heading() -> Block {
    Block::header(
        2,
        Attr::new("slide-1", vec![], vec![]),
        vec![
            Inline::Str("Slide".into()),
            Inline::Space,
            Inline::Str("1".into()),
        ],
    )
}

fn part(archive: &mut Archive<'_>, path: &str) -> XmlDoc {
    let bytes = archive.read(path).unwrap().unwrap();
    parse(
        std::str::from_utf8(&bytes).unwrap(),
        &XmlLimits::default(),
        XmlOptions::default(),
    )
    .unwrap()
}

fn write_with_reference(doc: &Pandoc) -> Vec<u8> {
    let reference = write(
        &Pandoc::default(),
        &WriterOptions::default(),
        &mut Context::pure(),
    )
    .unwrap();
    let limits = ArchiveLimits::from_limits(&Limits::default());
    let mut input = Archive::open(&reference, limits).unwrap();
    let mut template = ArchiveWriter::new();
    for path in input
        .entry_names()
        .into_iter()
        .rev()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    {
        let xml = String::from_utf8(input.read(&path).unwrap().unwrap()).unwrap();
        let xml = match path.as_str() {
            "ppt/slideLayouts/slideLayout2.xml" => xml.replace(
                r#"id="3" name="obj""#,
                r#"id="27" name="Body &amp; Content""#,
            ),
            "ppt/slideMasters/slideMaster1.xml"
            | "ppt/slideMasters/_rels/slideMaster1.xml.rels" => {
                xml.split_once("?>").unwrap().1.replace(" />", "/>")
            }
            _ => xml,
        };
        template.write_deflated(&path, xml.as_bytes()).unwrap();
    }
    let host = PureHost {
        files: [("reference.pptx".into(), template.finish().unwrap())].into(),
        ..PureHost::default()
    };
    let mut options = WriterOptions::default();
    options.reference_doc = Some("reference.pptx".into());
    write(doc, &options, &mut Context::new(Box::new(host))).unwrap()
}

fn clock_context(mode: weavon_core::CompatMode, seconds: i64, epoch: Option<&str>) -> Context {
    let mut environment = BTreeMap::new();
    if let Some(epoch) = epoch {
        environment.insert("SOURCE_DATE_EPOCH".into(), epoch.into());
    }
    let host = PureHost {
        time: weavon_core::Timestamp {
            unix_seconds: seconds,
            ..weavon_core::Timestamp::default()
        },
        environment,
        ..PureHost::default()
    };
    Context::new(Box::new(host)).with_compat(mode)
}

fn core_xml(pptx: &[u8]) -> String {
    let mut zip = Archive::open(pptx, ArchiveLimits::default()).unwrap();
    String::from_utf8(zip.read("docProps/core.xml").unwrap().unwrap()).unwrap()
}

fn native() -> Context {
    Context::pure().with_compat(weavon_core::CompatMode::Native)
}

/// Returns the contents of the cells in the first row of the first table.
fn first_row(doc: &Pandoc) -> Vec<Vec<Block>> {
    let Some(Block::Table(table)) = doc.blocks.get(1) else {
        panic!("table")
    };
    table.head.rows[0]
        .cells
        .iter()
        .map(|cell| cell.content.clone())
        .collect()
}

fn plain(words: &[&str]) -> Vec<Block> {
    let mut inlines = Vec::new();
    for (index, word) in words.iter().enumerate() {
        if index > 0 {
            inlines.push(Inline::Space);
        }
        inlines.push(Inline::Str((*word).into()));
    }
    vec![Block::Plain(inlines)]
}

fn grouped_pptx(tree: &str) -> Vec<u8> {
    zipped(&[
        (
            "ppt/presentation.xml",
            &format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst><p:sldId r:id="slide" /></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            &format!(
                r#"<Relationships xmlns="{RELS}"><Relationship Id="slide" Type="{R}/slide" Target="slides/slide1.xml" /></Relationships>"#
            ),
        ),
        (
            "ppt/slides/slide1.xml",
            &format!(
                r#"<p:sld xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree>{tree}</p:spTree></p:cSld></p:sld>"#
            ),
        ),
    ])
}

fn text_shape(text: &str) -> String {
    format!(r#"<p:sp><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#)
}

fn pptx_parts(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut archive = Archive::open(bytes, ArchiveLimits::default()).unwrap();
    archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
        .into_iter()
        .map(|path| {
            let bytes = archive.read(&path).unwrap().unwrap();
            (path, bytes)
        })
        .collect()
}

fn pptx_xml<'a>(parts: &'a BTreeMap<String, Vec<u8>>, path: &str) -> &'a str {
    std::str::from_utf8(&parts[path]).unwrap()
}

fn pptx_columns(labels: &[&str]) -> Block {
    Block::div(
        Attr::new("", vec!["columns".into()], vec![]),
        labels
            .iter()
            .map(|label| {
                Block::div(
                    Attr::new("", vec!["column".into()], vec![]),
                    vec![para(label)],
                )
            })
            .collect(),
    )
}

fn native_presentation() -> Vec<u8> {
    let table = crate::package::table(
        3,
        [
            Row {
                cells: vec![
                    Cell {
                        col_span: 2,
                        row_span: 2,
                        content: vec![para("Merged")],
                        ..Cell::default()
                    },
                    Cell {
                        content: vec![para("Top")],
                        ..Cell::default()
                    },
                ],
                ..Row::default()
            },
            Row {
                cells: vec![Cell {
                    content: vec![para("Bottom")],
                    ..Cell::default()
                }],
                ..Row::default()
            },
        ],
    );
    let doc = Pandoc {
        blocks: vec![
            header(2, "Two columns"),
            pptx_columns(&["Left", "Right"]),
            Block::div(
                Attr::new("", vec!["notes".into()], vec![]),
                vec![para("Speaker notes")],
            ),
            header(2, "Three columns"),
            pptx_columns(&["One", "Two", "Three"]),
            header(2, "Table"),
            table,
        ],
        ..Pandoc::default()
    };
    let bytes = write(&doc, &WriterOptions::default(), &mut native()).unwrap();
    let mut parts = pptx_parts(&bytes);
    let mut zip = ArchiveWriter::new();
    for (path, bytes) in &mut parts {
        if path.starts_with("ppt/slideLayouts/") && !path.ends_with(".rels") {
            let xml = std::str::from_utf8(bytes).unwrap();
            *bytes = xml
                .replace(r#"name="Two Content""#, r#"name="Custom Split""#)
                .into_bytes();
        }
        if path == "ppt/theme/theme1.xml" {
            let xml = std::str::from_utf8(bytes).unwrap();
            *bytes = xml.replace("0A6F75", "276B58").into_bytes();
        }
        zip.write_deflated(path, bytes).unwrap();
    }
    zip.finish().unwrap()
}

fn shadow_context() -> Context {
    let mut context = native();
    context.set_preserve_office_shadow(true);
    context
}

fn words(text: &str) -> Vec<Inline> {
    let mut inlines = Vec::new();
    for (index, word) in text.split(' ').enumerate() {
        if index > 0 {
            inlines.push(Inline::Space);
        }
        inlines.push(Inline::Str(word.into()));
    }
    inlines
}

fn plain_item(text: &str) -> Vec<Block> {
    vec![Block::Plain(words(text))]
}

mod pptx;
mod pptx_slide_visibility;
mod pptx_smartart;
mod pptx_table_header;
mod xlsx;
