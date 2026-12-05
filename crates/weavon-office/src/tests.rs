#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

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
    Context, HighlightMethod, Limits, LogMessage, PureHost, ReaderOptions, Result, WriterOptions,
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

#[test]
fn xlsx_reads_serials_sparse_cells_and_fonts() {
    let bytes = xlsx(
        r#"<c r="C3" t="s"><v>0</v></c><c r="D3" s="0"><v>43363</v></c><c r="D4"><v>35287</v></c><c r="E6" />"#,
        "<si><r><t>00</t></r><r><t>1</t></r></si>",
        "worksheets/sheet.xml",
    );
    let doc = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(
        doc.blocks[0],
        Block::header(
            2,
            Attr::new("sheet-1", vec![], vec![]),
            vec![
                Inline::Str("Data".into()),
                Inline::Space,
                Inline::Str("Set".into())
            ]
        )
    );
    let Block::Table(table) = &doc.blocks[1] else {
        panic!("table")
    };
    assert_eq!(table.col_specs.len(), 3);
    assert_eq!(table.bodies[0].body.len(), 1);
    assert_eq!(
        table.head.rows[0].cells[0].content,
        [Block::Plain(vec![
            Inline::Str("00".into()),
            Inline::Space,
            Inline::Str("1".into())
        ])]
    );
    assert_eq!(
        table.head.rows[0].cells[1].content,
        [Block::Plain(vec![Inline::Emph(vec![Inline::Strong(
            vec![Inline::Str("43363.0".into())]
        )])])]
    );
    assert_eq!(
        table.bodies[0].body[0].cells[1].content,
        [Block::Plain(vec![Inline::Str("35287.0".into())])]
    );
    assert_eq!(
        table.bodies[0].body[0].cells[2].content,
        [Block::Plain(vec![])]
    );
}

#[test]
fn xlsx_preserves_absolute_target_error() {
    let bytes = xlsx("", "", "/xl/worksheets/sheet.xml");
    let error = read("xlsx", &bytes, &mut Context::pure()).unwrap_err();
    assert_eq!(error.exit_code(), 64);
    assert!(
        error
            .to_string()
            .contains("Entry not found: xl//xl/worksheets/sheet.xml")
    );
}

#[test]
fn xlsx_checks_full_extent_before_filling_gaps() {
    let bytes = xlsx(
        r#"<c r="A1"><v>1</v></c><c r="XFD1048576"><v>2</v></c>"#,
        "",
        "worksheets/sheet.xml",
    );
    let error = read("xlsx", &bytes, &mut Context::pure()).unwrap_err();
    assert!(error.to_string().contains("cell limit"));
}

#[test]
fn xlsx_charges_decoded_shared_string_for_each_reference() {
    let strings = format!("<si><t>{}</t></si>", "x".repeat(1024));
    let mut cells = String::new();
    for row in 1..=32 {
        write!(cells, r#"<c r="A{row}" t="s"><v>0</v></c>"#).unwrap();
    }
    let bytes = xlsx(&cells, &strings, "worksheets/sheet.xml");
    let mut context = Context::pure();
    context.limits.max_input_size = 8 * 1024;
    assert!(
        read("xlsx", &bytes, &mut context)
            .unwrap_err()
            .to_string()
            .contains("Shared strings exceed")
    );
}

#[test]
fn xlsx_on_two_mib_stack() {
    on_small_stack(|| {
        let mut context = Context::pure();
        context.limits = Limits::restricted();
        context.limits.max_nesting_depth = 2100;
        let deep = |depth| {
            format!(
                "<si>{}<t>ignored</t>{}</si>",
                "<x>".repeat(depth),
                "</x>".repeat(depth)
            )
        };
        let cells = r#"<c r="A1" t="s"><v>0</v></c>"#;
        let doc = read(
            "xlsx",
            &xlsx(cells, &deep(2000), "worksheets/sheet.xml"),
            &mut context,
        )
        .unwrap();
        assert_eq!(doc.blocks.len(), 2);
        drop(doc);
        assert!(
            read(
                "xlsx",
                &xlsx(cells, &deep(2100), "worksheets/sheet.xml"),
                &mut context
            )
            .is_err()
        );
    });
}

#[test]
fn pptx_reader_on_two_mib_stack() {
    on_small_stack(|| {
        let mut context = Context::pure();
        context.limits.max_nesting_depth = 2100;
        let make = |depth| {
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
                        r#"<Relationships xmlns="{RELS}"><Relationship Id="slide" Type="{R}/slide" Target="slides/custom.xml" /></Relationships>"#
                    ),
                ),
                (
                    "ppt/slides/custom.xml",
                    &format!(
                        r#"<p:sld xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>OK</a:t></a:r></a:p></p:txBody></p:sp>{}{}</p:spTree></p:cSld></p:sld>"#,
                        "<p:grpSp>".repeat(depth),
                        "</p:grpSp>".repeat(depth)
                    ),
                ),
            ])
        };
        let doc = read("pptx", &make(2000), &mut context).unwrap();
        assert_eq!(doc.blocks, [untitled_slide_heading(), para("OK")]);
        drop(doc);
        assert!(read("pptx", &make(2100), &mut context).is_err());
    });
}

#[test]
fn pptx_writer_on_two_mib_stack() {
    on_small_stack(|| {
        let mut context = Context::pure();
        context.limits.max_nesting_depth = 180;
        let mut inline = Inline::Str("deep".into());
        for _ in 0..150 {
            inline = Inline::Emph(vec![inline]);
        }
        let doc = Pandoc {
            blocks: vec![Block::Para(vec![inline])],
            ..Pandoc::default()
        };
        let options = WriterOptions::default();
        let bytes = write(&doc, &options, &mut context).unwrap();
        assert_eq!(
            read("pptx", &bytes, &mut context).unwrap().blocks,
            [untitled_slide_heading(), para("deep")]
        );
        context.limits.max_nesting_depth = 150;
        assert!(
            write(&doc, &options, &mut context)
                .unwrap_err()
                .to_string()
                .contains("nested deeper")
        );
        drop(doc);
        context.limits.max_nesting_depth = Limits::default().max_nesting_depth;
        let mut block = para("deep block");
        for depth in 0..context.limits.max_nesting_depth - 1 {
            block = match depth % 3 {
                0 => Block::div(Attr::default(), vec![block]),
                1 => Block::BlockQuote(vec![block]),
                _ => Block::BulletList(vec![vec![block]]),
            };
        }
        let mut doc = Pandoc {
            blocks: vec![block],
            ..Pandoc::default()
        };
        let bytes = write(&doc, &options, &mut context).unwrap();
        assert_eq!(
            read("pptx", &bytes, &mut context).unwrap().blocks,
            [untitled_slide_heading(), para("deep block")]
        );
        doc.blocks = vec![Block::BlockQuote(std::mem::take(&mut doc.blocks))];
        assert!(
            write(&doc, &options, &mut context)
                .unwrap_err()
                .to_string()
                .contains("nested deeper")
        );
    });
}

#[test]
fn pptx_uses_shared_slide_level_for_nested_heading() {
    let doc = Pandoc {
        blocks: vec![
            header(4, "A"),
            Block::div(Attr::default(), vec![header(2, "B"), para("q")]),
        ],
        ..Pandoc::default()
    };
    let mut context = Context::pure();
    let bytes = write(&doc, &WriterOptions::default(), &mut context).unwrap();
    let round_trip = read("pptx", &bytes, &mut context).unwrap();
    assert_eq!(
        round_trip.blocks,
        [
            Block::header(
                2,
                Attr::new("slide-1", vec![], vec![]),
                vec![Inline::Str("A".into())]
            ),
            para("B"),
            para("q")
        ]
    );
}

#[test]
fn pptx_packages_math_links_notes_images_and_animation() {
    let image = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB";
    let doc = Pandoc {
        blocks: vec![
            header(2, "first"),
            Block::Para(vec![
                Inline::Math(MathType::DisplayMath, "x^2".into()),
                Inline::link(
                    Attr::default(),
                    vec![Inline::Str("next".into())],
                    Target::new("#second", ""),
                ),
                Inline::Note(vec![para("Endnote")]),
            ]),
            Block::BulletList(vec![vec![para("One")], vec![para("Two")]]),
            Block::div(
                Attr::new("", vec!["notes".into()], vec![]),
                vec![para("Speaker one")],
            ),
            Block::div(
                Attr::new("", vec!["notes".into()], vec![]),
                vec![para("Speaker two")],
            ),
            header(2, "second"),
            Block::Para(vec![Inline::image(
                Attr::default(),
                vec![],
                Target::new(image, ""),
            )]),
            Block::Para(vec![Inline::image(
                Attr::default(),
                vec![],
                Target::new(image, ""),
            )]),
        ],
        ..Pandoc::default()
    };
    let mut options = WriterOptions::default();
    options.incremental = true;
    options.table_of_contents = true;
    let host = PureHost {
        environment: BTreeMap::from([("SOURCE_DATE_EPOCH".into(), "1700000000".into())]),
        ..PureHost::default()
    };
    let mut context = Context::new(Box::new(host));
    let bytes = write(&doc, &options, &mut context).unwrap();
    assert_eq!(bytes, write(&doc, &options, &mut context).unwrap());
    let mut archive = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let names: HashSet<_> = archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        names
            .iter()
            .filter(|name| name.starts_with("ppt/media/"))
            .count(),
        1
    );
    assert_eq!(
        names
            .iter()
            .filter(|name| name.starts_with("ppt/slideLayouts/slideLayout"))
            .count(),
        7
    );
    assert_eq!(
        names
            .iter()
            .filter(|name| name.starts_with("ppt/slides/slide"))
            .count(),
        4
    );
    for path in names.iter().filter(|name| name.ends_with(".rels")) {
        let data = archive.read(path).unwrap().unwrap();
        let doc = parse(
            std::str::from_utf8(&data).unwrap(),
            &XmlLimits::default(),
            XmlOptions::default(),
        )
        .unwrap();
        let (base, file) = path.rsplit_once("_rels/").unwrap();
        let owner = format!("{base}{}", file.strip_suffix(".rels").unwrap());
        for rel in parse_relationships(&doc)
            .into_iter()
            .filter(|rel| !rel.external)
        {
            let target = resolve_target(&owner, &rel.target).unwrap();
            assert!(names.contains(&target), "{owner}: {target}");
        }
    }
    let get = |archive: &mut Archive<'_>, path| {
        String::from_utf8(archive.read(path).unwrap().unwrap()).unwrap()
    };
    let slide = get(&mut archive, "ppt/slides/slide2.xml");
    let slide_xml = parse(&slide, &XmlLimits::default(), XmlOptions::default()).unwrap();
    let mc = "http://schemas.openxmlformats.org/markup-compatibility/2006";
    let a14 = "http://schemas.microsoft.com/office/drawing/2010/main";
    let m = "http://schemas.openxmlformats.org/officeDocument/2006/math";
    let alternate = slide_xml
        .root
        .child(P, "cSld")
        .unwrap()
        .child(P, "spTree")
        .unwrap()
        .child(mc, "AlternateContent")
        .unwrap();
    let choice = alternate.child(mc, "Choice").unwrap();
    assert_eq!(choice.attr_unqualified("Requires"), Some("a14"));
    let body = choice.child(P, "sp").unwrap().child(P, "txBody").unwrap();
    let math = body
        .children_ns(A, "p")
        .next()
        .unwrap()
        .child(a14, "m")
        .unwrap();
    let alignment = math
        .child(m, "oMathPara")
        .unwrap()
        .child(m, "oMathParaPr")
        .unwrap()
        .child(m, "jc")
        .unwrap();
    assert_eq!(alignment.attr(m, "val"), Some("center"));
    assert!(slide.contains("<p:pRg st=\"1\" end=\"1\""));
    let timing = slide_xml.root.child(P, "timing").unwrap();
    fn child_timing(node: &weavon_archive::xml::XmlElement) -> &weavon_archive::xml::XmlElement {
        node.child(P, "par")
            .unwrap()
            .child(P, "cTn")
            .unwrap()
            .child(P, "childTnLst")
            .unwrap()
    }
    let seq = child_timing(timing.child(P, "tnLst").unwrap());
    let seq = seq.child(P, "seq").unwrap();
    let events = seq.child(P, "cTn").unwrap().child(P, "childTnLst").unwrap();
    let event = child_timing(events);
    let click = child_timing(event);
    let effect = click.child(P, "par").unwrap().child(P, "cTn").unwrap();
    assert_eq!(effect.attr_unqualified("nodeType"), Some("clickEffect"));
    assert_eq!(effect.attr_unqualified("grpId"), Some("0"));
    assert!(
        effect
            .child(P, "childTnLst")
            .unwrap()
            .child(P, "set")
            .is_some()
    );
    for (condition, event) in [("prevCondLst", "onPrev"), ("nextCondLst", "onNext")] {
        let condition = seq.child(P, condition).unwrap().child(P, "cond").unwrap();
        assert_eq!(condition.attr_unqualified("evt"), Some(event));
        assert!(
            condition
                .child(P, "tgtEl")
                .unwrap()
                .child(P, "sldTgt")
                .is_some()
        );
    }
    let build = timing.child(P, "bldLst").unwrap().child(P, "bldP").unwrap();
    assert_eq!(build.attr_unqualified("build"), Some("p"));
    assert_eq!(build.attr_unqualified("uiExpand"), Some("1"));
    let toc = "ppt/slides/slide1.xml";
    let toc_xml = part(&mut archive, toc);
    let toc_body = toc_xml
        .root
        .child(P, "cSld")
        .unwrap()
        .child(P, "spTree")
        .unwrap()
        .children_ns(P, "sp")
        .nth(1)
        .unwrap()
        .child(P, "txBody")
        .unwrap();
    let notes = toc_body
        .children_ns(A, "p")
        .last()
        .unwrap()
        .child(A, "r")
        .unwrap();
    assert_eq!(notes.child(A, "t").unwrap().text(), "Notes");
    let link = notes
        .child(A, "rPr")
        .unwrap()
        .child(A, "hlinkClick")
        .unwrap();
    let rels = part(&mut archive, "ppt/slides/_rels/slide1.xml.rels");
    let rel = parse_relationships(&rels)
        .into_iter()
        .find(|rel| Some(rel.id.as_str()) == link.attr(R, "id"))
        .unwrap();
    assert_eq!(
        resolve_target(toc, &rel.target).as_deref(),
        Some("ppt/slides/slide4.xml")
    );
    let notes = get(&mut archive, "ppt/notesSlides/notesSlide1.xml");
    assert!(notes.find("Speaker one").unwrap() < notes.find("Speaker two").unwrap());
    assert!(get(&mut archive, "ppt/slides/slide4.xml").contains("1. Endnote"));
    assert!(get(&mut archive, "docProps/core.xml").contains("2023-11-14T22:13:20Z"));
    let round_trip = read("pptx", &bytes, &mut context).unwrap();
    assert_eq!(context.media.len(), 1);
    assert!(round_trip.blocks.contains(&para("1. Endnote")));
}

#[test]
fn pptx_reference_lookup_prefers_explicit_resource() {
    let mut doc = Pandoc::default();
    doc.meta
        .insert("title", MetaValue::MetaString("Title".into()));
    let mut options = WriterOptions::default();
    let reference = write(&doc, &options, &mut Context::pure()).unwrap();
    let host = PureHost {
        files: BTreeMap::from([
            ("assets/example.pptx".into(), reference),
            ("data/reference.pptx".into(), b"invalid reference".to_vec()),
        ]),
        ..PureHost::default()
    };
    let mut context = Context::new(Box::new(host));
    context.state.user_data_dir = Some("data".into());
    context.state.resource_path = vec!["assets".into()];
    assert!(write(&doc, &options, &mut context).is_err());
    options.reference_doc = Some("example.pptx".into());
    let bytes = write(&doc, &options, &mut context).unwrap();
    let result = read("pptx", &bytes, &mut context).unwrap();
    assert_eq!(result.blocks.len(), 1);
}

#[test]
fn pptx_reference_skips_unsafe_zip_entries() {
    let mut doc = Pandoc::default();
    doc.blocks.push(para("Slide body"));
    let mut options = WriterOptions::default();
    let original = write(&doc, &options, &mut Context::pure()).unwrap();
    let limits = ArchiveLimits::from_limits(&Limits::default());
    let mut archive = Archive::open(&original, limits).unwrap();
    let mut reference = ArchiveWriter::new();
    for name in archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    {
        let bytes = archive.read(&name).unwrap().unwrap();
        reference.write_stored(&name, &bytes).unwrap();
    }
    let unsafe_names = [
        "../outside.txt",
        "/absolute.txt",
        "C:drive.txt",
        "ppt//bad.txt",
    ];
    for name in unsafe_names {
        reference.write_stored(name, b"unsafe").unwrap();
    }
    reference.write_stored("custom/safe.txt", b"safe").unwrap();
    let host = PureHost {
        files: BTreeMap::from([("reference.pptx".into(), reference.finish().unwrap())]),
        ..PureHost::default()
    };
    let mut context = Context::new(Box::new(host));
    options.reference_doc = Some("reference.pptx".into());
    let output = write(&doc, &options, &mut context).unwrap();
    let mut result = Archive::open(&output, limits).unwrap();
    assert_eq!(result.read("custom/safe.txt").unwrap().unwrap(), b"safe");
    for name in unsafe_names {
        assert!(!result.contains(name), "{name}");
    }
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

#[test]
fn xlsx_accepts_dense_sheet_with_zero_padding_budget() {
    let mut cells = String::new();
    for row in 1..=450 {
        for col in 1..=450 {
            let (first, second) = ((col - 1) / 26, (col - 1) % 26);
            let second = char::from(b'A' + second as u8);
            let first = if first == 0 {
                String::new()
            } else {
                char::from(b'A' + (first - 1) as u8).to_string()
            };
            write!(cells, r#"<c r="{first}{second}{row}"><v>1</v></c>"#).unwrap();
        }
    }
    let bytes = xlsx(&cells, "", "worksheets/sheet.xml");
    let mut context = Context::pure();
    context.limits.max_table_cells = 0;
    let doc = read("xlsx", &bytes, &mut context).unwrap();
    let Block::Table(table) = &doc.blocks[1] else {
        panic!("table")
    };
    let rows = table.head.rows.iter().chain(&table.bodies[0].body);
    assert_eq!(rows.clone().count(), 450);
    assert!(rows.clone().all(|row| row.cells.len() == 450));
    assert_eq!(
        rows.last().unwrap().cells[449].content,
        [Block::Plain(vec![Inline::Str("1.0".into())])]
    );
}

#[test]
fn xlsx_trims_trailing_rows_without_visible_text() {
    let bytes = xlsx(
        concat!(
            r#"<c r="A1" /><c r="A2"><v>2</v></c><c r="B2" s="0" />"#,
            r#"<c r="A3" s="0" /><c r="A4" s="0" t="str"><v> </v></c>"#,
            r#"<c r="C5" t="str"><v> &#xA; </v></c>"#,
        ),
        "",
        "worksheets/sheet.xml",
    );
    let doc = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    let Block::Table(table) = &doc.blocks[1] else {
        panic!("table")
    };
    assert_eq!(table.head.rows[0].cells[0].content, [Block::Plain(vec![])]);
    assert_eq!(table.col_specs.len(), 3);
    assert_eq!(table.bodies[0].body.len(), 1);
    assert_eq!(
        table.bodies[0].body[0].cells[1].content,
        [Block::Plain(vec![Inline::Emph(vec![Inline::Strong(
            vec![]
        )])])]
    );
}

#[test]
fn pptx_charges_only_generated_cells() {
    let mut table = weavon_ast::Table {
        head: TableHead {
            rows: vec![
                Row {
                    cells: vec![Cell::default(); 2],
                    ..Row::default()
                };
                2
            ],
            ..TableHead::default()
        },
        ..weavon_ast::Table::default()
    };
    let mut context = Context::pure();
    context.limits.max_table_cells = 0;
    let options = WriterOptions::default();
    let document = |table| Pandoc {
        blocks: vec![Block::Table(Box::new(table))],
        ..Pandoc::default()
    };
    let bytes = write(&document(table.clone()), &options, &mut context).unwrap();
    let doc = read("pptx", &bytes, &mut context).unwrap();
    let [Block::Header(..), Block::Table(dense)] = doc.blocks.as_slice() else {
        panic!("table")
    };
    assert_eq!(dense.head.rows[0].cells.len(), 2);
    assert_eq!(dense.bodies[0].body[0].cells.len(), 2);

    table.head.rows[0].cells = vec![Cell {
        col_span: 2,
        row_span: 2,
        ..Cell::default()
    }];
    table.head.rows[1].cells.truncate(1);
    let doc = document(table);
    context.limits.max_table_cells = 2;
    assert!(
        write(&doc, &options, &mut context)
            .unwrap_err()
            .to_string()
            .contains("cell limit")
    );
    context.limits.max_table_cells = 3;
    let bytes = write(&doc, &options, &mut context).unwrap();

    let mut pkg = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let mut output = ArchiveWriter::new();
    for name in pkg
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    {
        let mut bytes = pkg.read(&name).unwrap().unwrap();
        if name == "ppt/slides/slide1.xml" {
            let slide = std::str::from_utf8(&bytes).unwrap();
            let (before, after) = slide.split_once("<a:tc>").unwrap();
            let (_, after) = after.split_once("</a:tc>").unwrap();
            bytes = format!("{before}{after}").into_bytes();
        }
        output.write_deflated(&name, &bytes).unwrap();
    }
    let bytes = output.finish().unwrap();
    context.limits.max_table_cells = 0;
    assert!(
        read("pptx", &bytes, &mut context)
            .unwrap_err()
            .to_string()
            .contains("cell limit")
    );
    context.limits.max_table_cells = 1;
    assert!(read("pptx", &bytes, &mut context).is_ok());
}

#[test]
fn pptx_highlights_code_with_the_selected_style() {
    let doc = Pandoc {
        blocks: vec![Block::code_block(
            Attr::new("", vec!["python".into()], vec![]),
            "def f():\n    return 2".into(),
        )],
        ..Pandoc::default()
    };
    let mut options = WriterOptions::default();
    let slide = |options: &WriterOptions| {
        let mut context = Context::pure();
        let bytes = write(&doc, options, &mut context).unwrap();
        let mut archive =
            Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
        String::from_utf8(archive.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap()
    };
    let pygments = slide(&options);
    assert!(pygments.contains(r#"<a:pPr lvl="0" indent="0"><a:buNone />"#));
    assert!(pygments.contains(r#"<a:rPr b="1"><a:solidFill><a:srgbClr val="007020" /></a:solidFill><a:latin typeface="Courier" /></a:rPr><a:t>def</a:t>"#));
    assert!(pygments.contains("<a:br />"));
    options.highlight_method = HighlightMethod::Style("monochrome".into());
    assert_ne!(slide(&options), pygments);
    options.highlight_method = HighlightMethod::None;
    let plain = slide(&options);
    assert!(!plain.contains("srgbClr"));
    assert!(plain.contains("<a:t>def f():\n    return 2</a:t>"));
}

#[test]
fn pptx_master_styles_and_ordered_list_indents() {
    let doc = Pandoc {
        blocks: vec![Block::ordered_list(
            ListAttributes::default(),
            vec![vec![
                para("Outer"),
                Block::ordered_list(
                    ListAttributes {
                        start: 4,
                        ..ListAttributes::default()
                    },
                    vec![vec![para("Inner")]],
                ),
            ]],
        )],
        ..Pandoc::default()
    };
    let mut context = Context::pure();
    let bytes = write(&doc, &WriterOptions::default(), &mut context).unwrap();
    let mut pkg = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let master = part(&mut pkg, "ppt/slideMasters/slideMaster1.xml");
    let styles = master.root.child(P, "txStyles").unwrap();
    assert!(styles.child(P, "titleStyle").is_some());
    assert!(styles.child(P, "otherStyle").is_some());
    let body = styles.child(P, "bodyStyle").unwrap();
    for level in 1..=9 {
        let para = body.child(A, &format!("lvl{level}pPr")).unwrap();
        assert_eq!(
            para.attr_unqualified("marL")
                .unwrap()
                .parse::<usize>()
                .unwrap(),
            342_900 * level
        );
        assert_eq!(para.attr_unqualified("indent"), Some("-285750"));
        assert!(para.child(A, "buChar").is_some());
    }
    let main = "ppt/presentation.xml";
    let rels = parse_relationships(&part(&mut pkg, "ppt/_rels/presentation.xml.rels"));
    let types = part(&mut pkg, "[Content_Types].xml");
    for kind in ["presProps", "viewProps", "tableStyles"] {
        let rel = rels.iter().find(|rel| rel.kind.ends_with(kind)).unwrap();
        let path = resolve_target(main, &rel.target).unwrap();
        assert!(pkg.contains(&path));
        assert!(
            types
                .root
                .elements()
                .any(|node| node.attr_unqualified("PartName") == Some(&format!("/{path}")))
        );
    }
    let theme = part(&mut pkg, "ppt/theme/theme1.xml");
    assert_eq!(theme.root.attr_unqualified("name"), Some("Weavon"));
    let slide = String::from_utf8(pkg.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap();
    assert!(slide.contains(
        r#"<a:pPr lvl="0" indent="-342900" marL="342900"><a:buAutoNum type="arabicPeriod" />"#
    ));
    assert!(slide.contains(r#"<a:pPr lvl="1" indent="-342900" marL="685800"><a:buAutoNum type="arabicPeriod" startAt="4" />"#));
}

#[test]
fn pptx_falls_back_to_the_missing_named_layout() {
    let mut context = Context::pure();
    let doc = Pandoc {
        blocks: vec![header(1, "Section"), header(2, "Content"), para("Text")],
        ..Pandoc::default()
    };
    let mut options = WriterOptions::default();
    options.slide_level = Some(2);
    let bytes = write(&doc, &options, &mut context).unwrap();
    let mut package = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let mut modified = ArchiveWriter::new();
    for name in package
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    {
        let bytes = package.read(&name).unwrap().unwrap();
        if name.starts_with("ppt/slideLayouts/slideLayout") {
            let xml = std::str::from_utf8(&bytes)
                .unwrap()
                .replace("Section Header", "Former Section Header");
            modified.write_deflated(&name, xml.as_bytes()).unwrap();
        } else {
            modified.write_deflated(&name, &bytes).unwrap();
        }
    }
    let host = PureHost {
        files: BTreeMap::from([
            ("ref.pptx".into(), modified.finish().unwrap()),
            ("bad.pptx".into(), b"invalid ZIP".to_vec()),
        ]),
        ..PureHost::default()
    };
    let mut context = Context::new(Box::new(host));
    options.reference_doc = Some("bad.pptx".into());
    let error = write(&doc, &options, &mut context).unwrap_err();
    assert_eq!(error.exit_code(), 64);
    assert_eq!(
        error.to_string(),
        "Could not parse reference-doc \"bad.pptx\": Did not find end of central directory signature"
    );
    options.reference_doc = Some("ref.pptx".into());
    let bytes = write(&doc, &options, &mut context).unwrap();
    assert!(
        matches!(context.log(), [LogMessage::PowerpointTemplateWarning(message)] if message == "Couldn't find layout named \"Section Header\" in provided reference doc. Falling back to the default included with pandoc.")
    );
    let mut package = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let slide = "ppt/slides/slide1.xml";
    let rels = parse_relationships(&part(&mut package, "ppt/slides/_rels/slide1.xml.rels"));
    let layout = resolve_target(slide, &rels[0].target).unwrap();
    let layout_xml = part(&mut package, &layout);
    assert_eq!(
        layout_xml
            .root
            .child(P, "cSld")
            .unwrap()
            .attr_unqualified("name"),
        Some("Section Header")
    );
    let rels = parse_relationships(&part(
        &mut package,
        &weavon_archive::opc::rels_part_for(&layout),
    ));
    let master = resolve_target(&layout, &rels[0].target).unwrap();
    assert!(
        part(&mut package, &master)
            .root
            .child(P, "txStyles")
            .is_some()
    );
    let rels = parse_relationships(&part(&mut package, "ppt/_rels/presentation.xml.rels"));
    assert!(rels.iter().any(
        |rel| resolve_target("ppt/presentation.xml", &rel.target).as_deref() == Some(&master)
    ));
}

#[test]
fn pptx_toc_handles_minimum_heading_level_and_keeps_column_notes() {
    let class = |name: &str| Attr::new("", vec![name.into()], vec![]);
    let doc = Pandoc {
        blocks: vec![
            header(i64::MIN, "Minimum level"),
            para("Before columns"),
            Block::div(
                class("columns"),
                vec![Block::div(
                    class("column"),
                    vec![
                        Block::div(class("notes"), vec![para("Column notes")]),
                        para("Column text"),
                    ],
                )],
            ),
        ],
        ..Pandoc::default()
    };
    let mut options = WriterOptions::default();
    options.table_of_contents = true;
    options.slide_level = Some(2);
    let mut context = Context::pure();
    let bytes = write(&doc, &options, &mut context).unwrap();
    let mut package = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let toc = String::from_utf8(package.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap();
    assert!(toc.contains(r#"<a:pPr lvl="0" />"#));
    assert!(toc.contains("Minimum level"));
    assert!(!toc.contains(">Notes<"));
    let notes = String::from_utf8(
        package
            .read("ppt/notesSlides/notesSlide1.xml")
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert!(notes.contains("Column notes"));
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

#[test]
fn pptx_reference_orders_manifest_and_presentation_relationships() {
    let doc = Pandoc {
        blocks: vec![
            header(1, "First"),
            para("Text"),
            header(1, "Second"),
            para("Text"),
        ],
        ..Pandoc::default()
    };
    let bytes = write_with_reference(&doc);
    let limits = ArchiveLimits::from_limits(&Limits::default());
    let mut archive = Archive::open(&bytes, limits).unwrap();
    let rels = parse_relationships(&part(&mut archive, "ppt/_rels/presentation.xml.rels"));
    let pairs: Vec<_> = rels
        .iter()
        .map(|rel| (rel.id.as_str(), rel.target.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            ("rId2", "slides/slide1.xml"),
            ("rId3", "slides/slide2.xml"),
            ("rId1", "slideMasters/slideMaster1.xml"),
            ("rId4", "presProps.xml"),
            ("rId5", "viewProps.xml"),
            ("rId6", "tableStyles.xml"),
        ]
    );
    let manifest = part(&mut archive, "[Content_Types].xml");
    let paths: Vec<_> = manifest
        .root
        .elements()
        .filter_map(|el| el.attr_unqualified("PartName"))
        .collect();
    assert_eq!(paths[0], "/docProps/app.xml");
    assert_eq!(paths[1], "/ppt/slideLayouts/slideLayout7.xml");
    assert_eq!(paths[7], "/ppt/slideLayouts/slideLayout1.xml");
    assert_eq!(
        &paths[paths.len() - 6..],
        [
            "/docProps/core.xml",
            "/docProps/custom.xml",
            "/ppt/presentation.xml",
            "/ppt/viewProps.xml",
            "/ppt/slides/slide1.xml",
            "/ppt/slides/slide2.xml",
        ]
    );
}

#[test]
fn pptx_reference_serializes_the_master_and_presentation_xml() {
    let doc = Pandoc {
        blocks: vec![para("Body")],
        ..Pandoc::default()
    };
    let bytes = write_with_reference(&doc);
    let limits = ArchiveLimits::from_limits(&Limits::default());
    let mut archive = Archive::open(&bytes, limits).unwrap();
    for path in [
        "ppt/presentation.xml",
        "ppt/slideMasters/slideMaster1.xml",
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        "ppt/viewProps.xml",
    ] {
        let xml = String::from_utf8(archive.read(path).unwrap().unwrap()).unwrap();
        assert!(xml.starts_with(r#"<?xml version="1.0" encoding="UTF-8"?>"#));
        assert!(!xml.replace(" />", "").contains("/>"));
    }
    let main = part(&mut archive, "ppt/presentation.xml");
    let slides = main.root.child(P, "sldIdLst").unwrap();
    assert!(slides.ns_decls.is_empty());
    assert_eq!(
        slides.child(P, "sldId").unwrap().attr(R, "id"),
        Some("rId2")
    );
}

#[test]
fn pptx_reference_uses_layout_placeholders_and_formats_body_headings() {
    let doc = Pandoc {
        blocks: vec![
            header(1, "Title"),
            para("Body"),
            header(2, "Heading"),
            para("More"),
        ],
        ..Pandoc::default()
    };
    let bytes = write_with_reference(&doc);
    let limits = ArchiveLimits::from_limits(&Limits::default());
    let mut archive = Archive::open(&bytes, limits).unwrap();
    let slide = String::from_utf8(archive.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap();
    assert!(slide.contains(&format!(
        r#"<p:sld xmlns:a="{A}" xmlns:r="{R}" xmlns:p="{P}">"#
    )));
    assert!(slide.contains(r#"<p:ph type="title" idx="0" />"#));
    assert!(slide.contains(r#"<p:cNvPr id="27" name="Body &amp; Content" />"#));
    assert!(slide.contains(r#"<p:ph type="obj" idx="1" /></p:nvPr></p:nvSpPr><p:spPr />"#));
    assert!(slide.contains(r#"<a:spcBef><a:spcPts val="3000" /></a:spcBef>"#));
    assert!(slide.contains(r#"<a:rPr b="1" /><a:t>Heading</a:t>"#));
    assert!(!slide.contains(" sz="));
    assert!(!slide.contains("clrMapOvr"));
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

#[test]
fn pptx_source_date_epoch_gives_byte_identical_archives() {
    use weavon_core::CompatMode;

    let doc = Pandoc {
        blocks: vec![header(1, "Same"), para("bytes")],
        ..Pandoc::default()
    };
    let options = WriterOptions::default();
    let mut first = clock_context(CompatMode::Native, 1_000, None);
    first.set_source_date_epoch(Some(1_700_000_000));
    let mut second = clock_context(CompatMode::Native, 2_000_000, None);
    second.set_source_date_epoch(Some(1_700_000_000));
    let pptx = write(&doc, &options, &mut first).unwrap();
    assert_eq!(write(&doc, &options, &mut second).unwrap(), pptx);
    let core = core_xml(&pptx);
    assert!(core.contains(
        r#"<dcterms:created xsi:type="dcterms:W3CDTF">2023-11-14T22:13:20Z</dcterms:created>"#
    ));
    assert!(core.contains(
        r#"<dcterms:modified xsi:type="dcterms:W3CDTF">2023-11-14T22:13:20Z</dcterms:modified>"#
    ));

    // In native mode the host variable gives the same fixed time.
    for seconds in [5, 86_400 * 900] {
        let mut context = clock_context(CompatMode::Native, seconds, Some("1700000000"));
        assert_eq!(write(&doc, &options, &mut context).unwrap(), pptx);
    }

    // The fixed time of the context comes before the host variable.
    let mut pinned = clock_context(CompatMode::Native, 5, Some("1700000000"));
    pinned.set_source_date_epoch(Some(0));
    let pinned = write(&doc, &options, &mut pinned).unwrap();
    assert!(core_xml(&pinned).contains("1970-01-01T00:00:00Z"));

    // With no fixed time, the host clock gives the time.
    let unpinned = |seconds| {
        let mut context = clock_context(CompatMode::Native, seconds, None);
        write(&doc, &options, &mut context).unwrap()
    };
    assert_ne!(unpinned(0), unpinned(86_400 * 400));
}

#[test]
fn pptx_compat_mode_reads_source_date_epoch_as_before() {
    use weavon_core::CompatMode;

    let doc = Pandoc {
        blocks: vec![para("x")],
        ..Pandoc::default()
    };
    let options = WriterOptions::default();
    let mut first = clock_context(CompatMode::Pandoc3_13, 1, Some("86400"));
    let mut second = clock_context(CompatMode::Pandoc3_13, 2, Some("86400"));
    let pptx = write(&doc, &options, &mut first).unwrap();
    assert_eq!(write(&doc, &options, &mut second).unwrap(), pptx);
    assert!(core_xml(&pptx).contains("1970-01-02T00:00:00Z"));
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

#[test]
fn xlsx_native_resolves_absolute_targets() {
    let bytes = xlsx(r#"<c r="A1"><v>1</v></c>"#, "", "/xl/worksheets/sheet.xml");
    let doc = read("xlsx", &bytes, &mut native()).unwrap();
    assert_eq!(first_row(&doc), [plain(&["1.0"])]);
    // An absolute target outside the package root is still an error.
    let bytes = xlsx("", "", "/../sheet.xml");
    assert!(read("xlsx", &bytes, &mut native()).is_err());
}

#[test]
fn xlsx_native_reads_inline_strings_and_rich_text_runs() {
    let cells = concat!(
        r#"<c r="A1" t="inlineStr"><is><t>Hello world</t></is></c>"#,
        r#"<c r="B1" t="inlineStr"><is><r><t>Hel</t></r><r><rPr><b /></rPr><t>lo</t></r></is></c>"#,
        r#"<c r="C1" t="s"><v>0</v></c>"#,
    );
    let strings =
        r#"<si><r><t xml:space="preserve">Big </t></r><r><t>Data</t></r><rPh><t>x</t></rPh></si>"#;
    let bytes = xlsx(cells, strings, "worksheets/sheet.xml");
    let doc = read("xlsx", &bytes, &mut native()).unwrap();
    assert_eq!(
        first_row(&doc),
        [
            plain(&["Hello", "world"]),
            plain(&["Hello"]),
            plain(&["Big", "Data"]),
        ]
    );
    // Compat mode keeps the output of Pandoc: no inline strings, and the
    // runs (with the phonetic run) joined with a space.
    let doc = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(
        first_row(&doc),
        [plain(&[]), plain(&[]), plain(&["Big", "Data", "x"])]
    );
}

#[test]
fn native_xlsx_uses_the_font_of_the_cell_format() {
    let bytes = xlsx_with_styles(
        r#"<c r="A1" s="1"><v>1</v></c><c r="B1" s="2"><v>2</v></c>"#,
        "",
        "worksheets/sheet.xml",
        concat!(
            r#"<fonts><font/><font><b/></font></fonts>"#,
            r#"<cellXfs><xf fontId="0"/><xf fontId="0" numFmtId="2"/><xf fontId="1" applyFont="1"/></cellXfs>"#,
        ),
    );
    let bold = |value: &str| {
        vec![Block::Plain(vec![Inline::Strong(vec![Inline::Str(
            value.into(),
        )])])]
    };
    let expected = [plain(&["1.0"]), bold("2.0")];
    let doc = read("xlsx", &bytes, &mut native()).unwrap();
    assert_eq!(first_row(&doc), expected);
    let rows =
        crate::extract_sheet_rows(&bytes, None, None, None, &mut native(), |_| Ok(vec![0, 1]))
            .unwrap();
    assert_eq!(rows[0].cells[0].content, expected[0]);
    assert_eq!(rows[0].cells[1].content, expected[1]);
    let compat = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(first_row(&compat), [bold("1.0"), plain(&["2.0"])]);
}

#[test]
fn xlsx_native_preserves_cached_string_results() {
    let cells = concat!(
        r#"<c r="A1" t="str"><f>TEXT(B1,"00000")</f><v>00123</v></c>"#,
        r#"<c r="B1"><v>123</v></c>"#,
    );
    let bytes = xlsx(cells, "", "worksheets/sheet.xml");
    let expected = [plain(&["00123"]), plain(&["123.0"])];
    let doc = read("xlsx", &bytes, &mut native()).unwrap();
    assert_eq!(first_row(&doc), expected);
    let rows =
        crate::extract_sheet_rows(&bytes, None, None, None, &mut native(), |_| Ok(vec![0, 1]))
            .unwrap();
    assert_eq!(rows[0].cells[0].content, expected[0]);
    let compat = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(first_row(&compat), [plain(&["123.0"]), plain(&["123.0"])]);
}

#[test]
fn xlsx_native_charges_inline_strings_to_the_text_budget() {
    let mut cells = String::new();
    for row in 1..=32 {
        write!(
            cells,
            r#"<c r="A{row}" t="inlineStr"><is><t>{}</t></is></c>"#,
            "x".repeat(1024)
        )
        .unwrap();
    }
    let bytes = xlsx(&cells, "", "worksheets/sheet.xml");
    let mut context = native();
    context.limits.max_input_size = 8 * 1024;
    assert!(
        read("xlsx", &bytes, &mut context)
            .unwrap_err()
            .to_string()
            .contains("Cell text exceeds")
    );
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

#[test]
fn pptx_native_reads_nested_group_shapes() {
    let group_props = r#"<p:nvGrpSpPr><p:cNvPr id="9" name="G" /></p:nvGrpSpPr><p:grpSpPr />"#;
    let tree = format!(
        "{}<p:grpSp>{group_props}{}<p:grpSp>{group_props}{}</p:grpSp></p:grpSp>{}",
        text_shape("before"),
        text_shape("outer"),
        text_shape("inner"),
        text_shape("after"),
    );
    let bytes = grouped_pptx(&tree);
    let doc = read("pptx", &bytes, &mut native()).unwrap();
    assert_eq!(
        doc.blocks,
        [
            untitled_slide_heading(),
            para("before"),
            para("outer"),
            para("inner"),
            para("after"),
        ]
    );
    // Compat mode ignores group shapes, as Pandoc does.
    let doc = read("pptx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(
        doc.blocks,
        [untitled_slide_heading(), para("before"), para("after")]
    );
}

#[test]
fn pptx_native_reads_deep_group_shapes_on_two_mib_stack() {
    on_small_stack(|| {
        let mut context = native();
        context.limits.max_nesting_depth = 2100;
        let tree = format!(
            "{}{}{}",
            "<p:grpSp>".repeat(2000),
            text_shape("deep"),
            "</p:grpSp>".repeat(2000)
        );
        let doc = read("pptx", &grouped_pptx(&tree), &mut context).unwrap();
        assert_eq!(doc.blocks, [untitled_slide_heading(), para("deep")]);
    });
}

#[test]
fn pptx_reference_keeps_the_notes_master_only_for_speaker_notes() {
    let with_notes = Pandoc {
        blocks: vec![
            header(1, "Chapter"),
            para("Body"),
            Block::div(
                Attr::new("", vec!["notes".into()], vec![]),
                vec![para("Speaker notes")],
            ),
        ],
        ..Pandoc::default()
    };
    let reference = write(&with_notes, &WriterOptions::default(), &mut Context::pure()).unwrap();
    let mut context = Context::new(Box::new(PureHost {
        files: [("reference.pptx".into(), reference)].into(),
        ..PureHost::default()
    }));
    let mut options = WriterOptions::default();
    options.reference_doc = Some("reference.pptx".into());
    let mut no_notes = Pandoc {
        blocks: vec![para("Body")],
        ..Pandoc::default()
    };
    no_notes
        .meta
        .insert("date", MetaValue::MetaString("2023-11-14".into()));
    for (doc, keep_notes) in [(&no_notes, false), (&with_notes, true)] {
        let bytes = write(doc, &options, &mut context).unwrap();
        let mut archive = Archive::open(&bytes, ArchiveLimits::default()).unwrap();
        assert_eq!(
            archive.contains("ppt/notesMasters/notesMaster1.xml"),
            keep_notes
        );
        assert_eq!(
            archive.contains("ppt/notesMasters/_rels/notesMaster1.xml.rels"),
            keep_notes
        );
        let main = part(&mut archive, "ppt/presentation.xml");
        assert_eq!(main.root.child(P, "notesMasterIdLst").is_some(), keep_notes);
        let rels = parse_relationships(&part(&mut archive, "ppt/_rels/presentation.xml.rels"));
        assert_eq!(
            rels.iter().any(|rel| rel.kind.ends_with("/notesMaster")),
            keep_notes
        );
        if !keep_notes {
            let slide =
                String::from_utf8(archive.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap();
            assert!(slide.contains(r#"<a:pPr lvl="0" indent="0" marL="0"><a:buNone /></a:pPr>"#));
            assert!(slide.contains("<a:t>2023-11-14</a:t>"));
        }
    }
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

#[test]
fn native_pptx_round_trip_preserves_layout_notes_columns_and_merges() {
    let source = native_presentation();
    let mut ctx = shadow_context();
    let doc = read("pptx", &source, &mut ctx).unwrap();
    let original = pptx_parts(&source);
    let shadow = ctx.office_shadow.as_ref().unwrap();
    assert_eq!(shadow.family, weavon_core::OfficeFamily::Pptx);
    assert_eq!(shadow.slides.len(), 3);
    assert_eq!(
        shadow.slides[0].layout_name.as_deref(),
        Some("Custom Split")
    );
    assert!(
        pptx_xml(&original, shadow.slides[0].notes_path.as_deref().unwrap())
            .contains("Speaker notes")
    );
    let Block::Header(heading) = &doc.blocks[0] else {
        panic!("Expected a slide heading");
    };
    assert_eq!(heading.1.get("layout"), Some("Custom Split"));
    let Block::Div(columns) = &doc.blocks[1] else {
        panic!("Expected columns");
    };
    assert!(columns.0.has_class("columns"));
    assert_eq!(columns.1.len(), 2);
    let Block::Div(notes) = &doc.blocks[2] else {
        panic!("Expected notes");
    };
    assert!(notes.0.has_class("notes"));
    let Block::Div(columns) = &doc.blocks[4] else {
        panic!("Expected columns");
    };
    assert_eq!(columns.1.len(), 3);
    let Block::Table(table) = &doc.blocks[6] else {
        panic!("Expected a table");
    };
    assert_eq!(table.head.rows[0].cells[0].col_span, 2);
    assert_eq!(table.head.rows[0].cells[0].row_span, 2);
    let table_xml = pptx_xml(&original, "ppt/slides/slide3.xml");
    for marker in [
        r#"gridSpan="2""#,
        r#"rowSpan="2""#,
        r#"hMerge="1""#,
        r#"vMerge="1""#,
    ] {
        assert!(table_xml.contains(marker), "{marker}");
    }
    let output = write(&doc, &WriterOptions::default(), &mut ctx).unwrap();
    assert_eq!(source, output);
}

#[test]
fn native_pptx_partial_edit_selects_the_named_layout_and_replays_other_slides() {
    let source = native_presentation();
    let original = pptx_parts(&source);
    let mut ctx = shadow_context();
    let mut doc = read("pptx", &source, &mut ctx).unwrap();
    let layout_path = ctx.office_shadow.as_ref().unwrap().slides[0]
        .layout_path
        .clone()
        .unwrap();
    let Block::Header(heading) = &mut doc.blocks[0] else {
        panic!("Expected a heading");
    };
    heading.2 = vec![Inline::Str("Edited slide".into())];
    heading.1.attributes[0].1 = "custom split".into();
    let output = write(&doc, &WriterOptions::default(), &mut ctx).unwrap();
    let changed = pptx_parts(&output);
    let first = pptx_xml(&changed, "ppt/slides/slide1.xml");
    assert!(first.contains("Edited slide"));
    assert_ne!(
        changed["ppt/slides/slide1.xml"],
        original["ppt/slides/slide1.xml"]
    );
    let rels = pptx_xml(&changed, "ppt/slides/_rels/slide1.xml.rels");
    assert!(rels.contains(layout_path.rsplit('/').next().unwrap()));
    for (path, bytes) in &original {
        if [
            "ppt/slideMasters/",
            "ppt/slideLayouts/",
            "ppt/theme/",
            "ppt/notesMasters/",
        ]
        .iter()
        .any(|prefix| path.starts_with(prefix))
            || matches!(
                path.as_str(),
                "ppt/slides/slide2.xml" | "ppt/slides/slide3.xml"
            )
        {
            assert_eq!(&changed[path], bytes, "{path}");
        }
    }
    let mut reread = shadow_context();
    let _ = read("pptx", &output, &mut reread).unwrap();
    assert_eq!(
        reread.office_shadow.as_ref().unwrap().slides[0]
            .layout_name
            .as_deref(),
        Some("Custom Split")
    );
    assert!(
        pptx_xml(
            &changed,
            reread.office_shadow.as_ref().unwrap().slides[0]
                .notes_path
                .as_deref()
                .unwrap()
        )
        .contains("Speaker notes")
    );
}

#[test]
fn compat_pptx_read_and_write_do_not_use_the_shadow() {
    let source = native_presentation();
    let mut ctx = Context::pure();
    ctx.set_preserve_office_shadow(true);
    let doc = read("pptx", &source, &mut ctx).unwrap();
    assert!(ctx.office_shadow.is_none());
    let expected = write(&doc, &WriterOptions::default(), &mut ctx).unwrap();
    let mut other = shadow_context();
    let _ = read("pptx", &source, &mut other).unwrap();
    ctx.office_shadow = other.office_shadow.take();
    let actual = write(&doc, &WriterOptions::default(), &mut ctx).unwrap();
    assert_eq!(pptx_parts(&expected), pptx_parts(&actual));
}

#[test]
fn pptx_native_mode_rasterizes_svg_to_2x_png_and_compat_keeps_svg() {
    use weavon_archive::media::image_size_and_mime;
    use weavon_core::MediaItem;

    let svg =
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50">
<defs><filter id="fx"/></defs>
<rect x="2" y="2" width="96" height="46" fill="#0ea5e9" filter="url(#fx)"/>
</svg>"##;

    let slide_with_svg = |title: &str| {
        vec![
            header(1, title),
            Block::Para(vec![Inline::image(
                Attr::default(),
                vec![Inline::Str("diagram".into())],
                Target::new("media/diagram-1.svg", ""),
            )]),
        ]
    };
    let mut blocks = slide_with_svg("Slide One");
    blocks.extend(slide_with_svg("Slide Two"));
    let doc = Pandoc {
        blocks,
        ..Pandoc::default()
    };

    // Native mode rasterizes SVG once into a 2x PNG (200x100) and reuses it across slides.
    let mut native_ctx = native();
    native_ctx.media.insert(
        "media/diagram-1.svg",
        MediaItem {
            mime_type: "image/svg+xml".into(),
            contents: svg.to_vec(),
        },
    );
    let native_pptx = write(&doc, &WriterOptions::default(), &mut native_ctx).unwrap();
    let parts = pptx_parts(&native_pptx);
    let png_entries: Vec<_> = parts
        .keys()
        .filter(|path| path.starts_with("ppt/media/") && path.ends_with(".png"))
        .cloned()
        .collect();
    assert_eq!(
        png_entries.len(),
        1,
        "expected 1 deduplicated PNG: {png_entries:?}"
    );
    assert!(
        !parts.keys().any(|path| path.ends_with(".svg")),
        "native PPTX should not embed raw SVG when rasterization succeeds"
    );
    let (dims, mime) = image_size_and_mime(&parts[&png_entries[0]], None);
    assert_eq!(mime, Some("image/png"));
    assert_eq!(dims, Some((200, 100)));
    let types = pptx_xml(&parts, "[Content_Types].xml");
    assert!(
        types.contains(&format!(
            "PartName=\"/{}\" ContentType=\"image/png\"",
            png_entries[0]
        )),
        "{types}"
    );
    assert!(
        native_ctx
            .diagnostics()
            .iter()
            .any(|d| d.code == "W_SVG_FEATURE_UNSUPPORTED"),
        "expected W_SVG_FEATURE_UNSUPPORTED, got {:?}",
        native_ctx.diagnostics()
    );

    // Compat mode keeps the original SVG untouched without rasterizing.
    let mut compat_ctx = Context::pure();
    compat_ctx.media.insert(
        "media/diagram-1.svg",
        MediaItem {
            mime_type: "image/svg+xml".into(),
            contents: svg.to_vec(),
        },
    );
    let compat_pptx = write(&doc, &WriterOptions::default(), &mut compat_ctx).unwrap();
    let compat_parts = pptx_parts(&compat_pptx);
    let svg_entry = compat_parts
        .keys()
        .find(|path| path.starts_with("ppt/media/") && path.ends_with(".svg"))
        .cloned()
        .expect("compat PPTX should keep original SVG");
    assert_eq!(compat_parts[&svg_entry], svg);
    assert!(compat_ctx.diagnostics().is_empty());
}

#[test]
fn pptx_shadow_is_opt_in_and_uses_one_archive_budget() {
    let source = native_presentation();
    let mut ctx = native();
    let without = read("pptx", &source, &mut ctx).unwrap();
    assert!(ctx.office_shadow.is_none());

    ctx.set_preserve_office_shadow(true);
    let parts = pptx_parts(&source);
    ctx.limits.max_archive_size = parts.values().map(|part| part.len() as u64).sum();
    let with = read("pptx", &source, &mut ctx).unwrap();
    assert_eq!(with, without);
    assert_eq!(ctx.office_shadow.as_ref().unwrap().package.entries, parts);
}

#[test]
fn pptx_edit_keeps_slide_ids_and_core_properties_and_prunes_sections() {
    const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";
    let mut parts = pptx_parts(&native_presentation());
    let main_path = "ppt/presentation.xml";
    let sections = format!(
        concat!(
            r#"<p:extLst><p:ext uri="{{521415D9-36F7-43E2-AB2F-B90AF26B5E84}}"><p14:sectionLst xmlns:p14="{0}">"#,
            r#"<p14:section name="Main" id="{{1C865E1D-7ADE-4A4B-909C-1600DC1F0C2D}}">"#,
            r#"<p14:sldIdLst><p14:sldId id="510"/><p14:sldId id="900"/><p14:sldId id="705"/></p14:sldIdLst>"#,
            "</p14:section></p14:sectionLst></p:ext></p:extLst></p:presentation>",
        ),
        P14
    );
    let main = pptx_xml(&parts, main_path)
        .replace(r#"id="256""#, r#"id="510""#)
        .replace(r#"id="257""#, r#"id="900""#)
        .replace(r#"id="258""#, r#"id="705""#)
        .replace("</p:presentation>", &sections);
    parts.insert(main_path.into(), main.into_bytes());
    let core_path = "docProps/core.xml";
    let core = pptx_xml(&parts, core_path)
        .replace("<dc:title></dc:title>", "<dc:title>Source title</dc:title>")
        .replace(
            "<dc:creator></dc:creator>",
            "<dc:creator>Source author</dc:creator>",
        );
    parts.insert(core_path.into(), core.as_bytes().to_vec());

    let mut zip = ArchiveWriter::new();
    for (path, bytes) in &parts {
        zip.write_deflated(path, bytes).unwrap();
    }
    let mut ctx = shadow_context();
    let mut doc = read("pptx", &zip.finish().unwrap(), &mut ctx).unwrap();
    doc.blocks.drain(3..5);
    doc.blocks
        .extend([header(2, "New slide"), para("New content")]);
    let output = write(&doc, &WriterOptions::default(), &mut ctx).unwrap();
    let mut zip = Archive::open(&output, ArchiveLimits::default()).unwrap();
    let main = part(&mut zip, main_path);

    let ids = |node: &weavon_archive::xml::XmlElement, ns: &str| {
        node.children_ns(ns, "sldId")
            .map(|slide| {
                slide
                    .attr_unqualified("id")
                    .unwrap()
                    .parse::<u32>()
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(main.root.child(P, "sldIdLst").unwrap(), P),
        [510, 705, 901]
    );
    let section_slides = main
        .root
        .child(P, "extLst")
        .unwrap()
        .child(P, "ext")
        .unwrap()
        .child(P14, "sectionLst")
        .unwrap()
        .child(P14, "section")
        .unwrap()
        .child(P14, "sldIdLst")
        .unwrap();
    assert_eq!(ids(section_slides, P14), [510, 705]);
    assert_eq!(zip.read(core_path).unwrap().unwrap(), core.as_bytes());
    for path in ["ppt/slides/slide1.xml", "ppt/slides/slide3.xml"] {
        assert_eq!(zip.read(path).unwrap().unwrap(), parts[path]);
    }
    assert!(!zip.contains("ppt/slides/slide2.xml"));
}
