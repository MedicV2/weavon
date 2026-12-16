use std::num::NonZeroU32;

use weavon_archive::zip::{ArchiveLimits, ArchiveOverlay};
use weavon_core::locator::{Cell, ColNo, Locator, PageNo, RowNo};
use weavon_core::revision::EditChange;
use weavon_core::{Context, Limits};

use super::{
    check_formulas, child, embedded_workbook, entry_text, names, read_chart, sales_spec,
    sheet_cells, two_sheet_workbook, two_slide_deck, xml,
};
use crate::charts::{ChartFrame, ChartSpec, embed_pptx_chart, embed_xlsx_chart};
use crate::edit::{CellTarget, CellValue, EditOptions, XlsxEdit, edit_xlsx};
use crate::{SheetValue, extract_sheet_values};

fn at(col: u16, row: u32) -> Cell {
    Cell {
        col: ColNo::new(col).unwrap(),
        row: RowNo::new(row).unwrap(),
    }
}

fn page(number: u32) -> PageNo {
    PageNo::new(number).unwrap()
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|text| (*text).to_owned()).collect()
}

fn frames(slide: &str) -> Vec<(String, [u64; 4])> {
    let root = xml(slide);
    let tree = child(&root, &["cSld", "spTree"]).unwrap();
    tree.children_local("graphicFrame")
        .map(|frame| {
            let id = child(frame, &["nvGraphicFramePr", "cNvPr"])
                .and_then(|pr| pr.attr_unqualified("id"))
                .unwrap()
                .to_owned();
            let number = |path: &[&str], name: &str| -> u64 {
                child(frame, path)
                    .and_then(|el| el.attr_unqualified(name))
                    .unwrap()
                    .parse()
                    .unwrap()
            };
            let box_ = [
                number(&["xfrm", "off"], "x"),
                number(&["xfrm", "off"], "y"),
                number(&["xfrm", "ext"], "cx"),
                number(&["xfrm", "ext"], "cy"),
            ];
            (id, box_)
        })
        .collect()
}

#[test]
fn a_chart_joins_a_slide_of_an_existing_deck() {
    let deck = two_slide_deck();
    let before = names(&deck);
    let outcome = embed_pptx_chart(
        &deck,
        page(2),
        None,
        &sales_spec(),
        &EditOptions::new("deck.pptx"),
    )
    .unwrap();
    assert_eq!(
        outcome.touched_parts(),
        strings(&[
            "[Content_Types].xml",
            "ppt/slides/_rels/slide2.xml.rels",
            "ppt/slides/slide2.xml",
            "ppt/embeddings/Microsoft_Excel_Worksheet1.xlsx",
            "ppt/charts/chart1.xml",
            "ppt/charts/_rels/chart1.xml.rels",
        ])
    );
    assert_eq!(outcome.untouched_entries(), before.len() - 3);
    let bytes = outcome.bytes();
    let presentation = xml(&entry_text(bytes, "ppt/presentation.xml"));
    let size = child(&presentation, &["sldSz"]).unwrap();
    let side = |name| -> u64 { size.attr_unqualified(name).unwrap().parse().unwrap() };
    let (cx, cy) = (side("cx"), side("cy"));
    let shapes = frames(&entry_text(bytes, "ppt/slides/slide2.xml"));
    assert_eq!(shapes.len(), 1);
    assert_eq!(shapes[0].1, [cx / 12, cy / 6, cx / 12 * 10, cy / 3 * 2]);
    assert!(frames(&entry_text(bytes, "ppt/slides/slide1.xml")).is_empty());
    let chart = read_chart(&entry_text(bytes, "ppt/charts/chart1.xml"));
    assert_eq!(chart.title.as_deref(), Some("Sales"));
    check_formulas(
        &chart,
        &embedded_workbook(bytes, "ppt/charts/chart1.xml"),
        "Sheet1",
    );
}

#[test]
fn an_embedded_column_chart_keeps_its_data_on_conversion() {
    use weavon_ast::{Block, Inline};
    use weavon_core::{CompatMode, Reader, ReaderOptions};

    let outcome = embed_pptx_chart(
        &two_slide_deck(),
        page(2),
        None,
        &sales_spec(),
        &EditOptions::new("deck.pptx"),
    )
    .unwrap();
    let Reader::Binary(reader) = crate::reader("pptx").unwrap() else {
        panic!("expected PPTX reader");
    };
    for mode in [CompatMode::Native, CompatMode::Pandoc3_14] {
        let doc = reader
            .read(
                outcome.bytes(),
                &ReaderOptions::default(),
                &mut Context::pure().with_compat(mode),
            )
            .unwrap();
        let Some(Block::Div(chart)) = doc.blocks.last() else {
            panic!("chart data was dropped in {mode:?}");
        };
        let (attr, blocks) = chart.as_ref();
        assert_eq!(attr.classes.len(), 1);
        assert_eq!(attr.classes[0].as_str(), "chart");
        assert_eq!(attr.get("type"), Some("bar"));
        let [Block::Table(table)] = blocks.as_slice() else {
            panic!("expected chart data table");
        };
        let plain = |text: &str| vec![Block::Plain(vec![Inline::Str(text.into())])];
        assert_eq!(table.caption.long, plain("Sales"));
        let head = &table.head.rows[0].cells;
        assert_eq!(head[1].content, plain("North"));
        assert_eq!(head[2].content, plain("South"));
        let rows = &table.bodies[0].body;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].cells[0].content, plain("Q2"));
        assert_eq!(rows[1].cells[1].content, plain("20"));
        assert_eq!(rows[1].cells[2].content, plain("15"));
    }
}

#[test]
fn a_slide_size_past_the_range_of_u64_math_gives_a_clamped_frame() {
    let deck = two_slide_deck();
    let text = entry_text(&deck, "ppt/presentation.xml").replace(
        r#"<p:sldSz cx="9144000""#,
        r#"<p:sldSz cx="18446744073709551615""#,
    );
    assert!(text.contains("18446744073709551615"));
    let mut overlay = ArchiveOverlay::open(&deck, ArchiveLimits::default()).unwrap();
    overlay
        .replace("ppt/presentation.xml", text.into_bytes())
        .unwrap();
    let deck = overlay.write().unwrap().bytes;
    let options = EditOptions::new("deck.pptx");
    let outcome = embed_pptx_chart(&deck, page(1), None, &sales_spec(), &options).unwrap();
    let shapes = frames(&entry_text(outcome.bytes(), "ppt/slides/slide1.xml"));
    let max = u64::from(u32::MAX);
    let cy = 6_858_000;
    assert_eq!(shapes.len(), 1);
    assert_eq!(shapes[0].1, [max, cy / 6, max, cy / 3 * 2]);
}

#[test]
fn a_second_chart_on_a_slide_gets_new_ids_and_part_numbers() {
    let options = EditOptions::new("deck.pptx");
    let first = embed_pptx_chart(&two_slide_deck(), page(1), None, &sales_spec(), &options)
        .unwrap()
        .into_bytes();
    let frame = ChartFrame::new(
        100,
        200,
        NonZeroU32::new(3_000_000).unwrap(),
        NonZeroU32::new(2_000_000).unwrap(),
    );
    let mut spec = sales_spec();
    spec.title = Some("Second".to_owned());
    let outcome = embed_pptx_chart(&first, page(1), Some(frame), &spec, &options).unwrap();
    assert_eq!(
        outcome.touched_parts(),
        strings(&[
            "[Content_Types].xml",
            "ppt/slides/_rels/slide1.xml.rels",
            "ppt/slides/slide1.xml",
            "ppt/embeddings/Microsoft_Excel_Worksheet2.xlsx",
            "ppt/charts/chart2.xml",
            "ppt/charts/_rels/chart2.xml.rels",
        ])
    );
    let bytes = outcome.bytes();
    let shapes = frames(&entry_text(bytes, "ppt/slides/slide1.xml"));
    assert_eq!(shapes.len(), 2);
    assert_ne!(shapes[0].0, shapes[1].0);
    assert_eq!(shapes[1].1, [100, 200, 3_000_000, 2_000_000]);
    let rels = xml(&entry_text(bytes, "ppt/slides/_rels/slide1.xml.rels"));
    let charts: Vec<(&str, &str)> = rels
        .children_local("Relationship")
        .filter(|rel| {
            rel.attr_unqualified("Type")
                .is_some_and(|t| t.ends_with("/chart"))
        })
        .map(|rel| {
            (
                rel.attr_unqualified("Id").unwrap(),
                rel.attr_unqualified("Target").unwrap(),
            )
        })
        .collect();
    assert_eq!(charts.len(), 2);
    assert_ne!(charts[0].0, charts[1].0);
    assert_eq!(
        [charts[0].1, charts[1].1],
        ["../charts/chart1.xml", "../charts/chart2.xml"]
    );
    let second = read_chart(&entry_text(bytes, "ppt/charts/chart2.xml"));
    assert_eq!(second.title.as_deref(), Some("Second"));
    check_formulas(
        &second,
        &embedded_workbook(bytes, "ppt/charts/chart2.xml"),
        "Sheet1",
    );
}

#[test]
fn a_chart_joins_a_sheet_of_an_existing_workbook() {
    let book = two_sheet_workbook(false);
    let outcome = embed_xlsx_chart(
        &book,
        "Data",
        at(3, 3),
        &sales_spec(),
        &EditOptions::new("book.xlsx"),
    )
    .unwrap();
    assert_eq!(
        outcome.touched_parts(),
        strings(&[
            "[Content_Types].xml",
            "xl/worksheets/sheet2.xml",
            "xl/charts/chart1.xml",
            "xl/drawings/drawing1.xml",
            "xl/drawings/_rels/drawing1.xml.rels",
            "xl/worksheets/_rels/sheet2.xml.rels",
        ])
    );
    assert_eq!(outcome.untouched_entries(), names(&book).len() - 2);
    let bytes = outcome.bytes();
    let chart = read_chart(&entry_text(bytes, "xl/charts/chart1.xml"));
    check_formulas(&chart, bytes, "Data");
    assert_eq!(chart.series[0].name_ref, "Data!$D$3");
    assert_eq!(
        chart.series[0].category_ref.as_deref(),
        Some("Data!$C$4:$C$6")
    );
    let cells = sheet_cells(bytes, "Data");
    assert_eq!(cells[0][0], SheetValue::String("Title".to_owned()));
    assert_eq!(cells[2][2], SheetValue::Empty);
    let summary = sheet_cells(bytes, "Summary");
    assert_eq!(summary[1][0], SheetValue::String("Note".to_owned()));
    let drawing = xml(&entry_text(bytes, "xl/drawings/drawing1.xml"));
    let anchor = child(&drawing, &["twoCellAnchor", "from"]).unwrap();
    let number = |name| child(anchor, &[name]).unwrap().text().to_string();
    assert_eq!(
        (number("col"), number("row")),
        ("6".to_owned(), "2".to_owned())
    );
    let sheet = entry_text(bytes, "xl/worksheets/sheet2.xml");
    let drawing_at = sheet.find("<drawing ").unwrap();
    assert!(sheet.find("<pageMargins").unwrap() < drawing_at);
    assert!(drawing_at < sheet.find("<extLst").unwrap());
}

#[test]
fn a_second_chart_on_a_sheet_joins_its_drawing() {
    let options = EditOptions::new("book.xlsx");
    let first = embed_xlsx_chart(
        &two_sheet_workbook(false),
        "Data",
        at(3, 3),
        &sales_spec(),
        &options,
    )
    .unwrap()
    .into_bytes();
    let outcome = embed_xlsx_chart(&first, "data", at(3, 20), &sales_spec(), &options).unwrap();
    assert_eq!(
        outcome.touched_parts(),
        strings(&[
            "[Content_Types].xml",
            "xl/worksheets/sheet2.xml",
            "xl/drawings/drawing1.xml",
            "xl/drawings/_rels/drawing1.xml.rels",
            "xl/charts/chart2.xml",
        ])
    );
    let bytes = outcome.bytes();
    let drawing = xml(&entry_text(bytes, "xl/drawings/drawing1.xml"));
    let ids: Vec<&str> = drawing
        .children_local("twoCellAnchor")
        .map(|anchor| {
            child(anchor, &["graphicFrame", "nvGraphicFramePr", "cNvPr"])
                .and_then(|pr| pr.attr_unqualified("id"))
                .unwrap()
        })
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    let chart = read_chart(&entry_text(bytes, "xl/charts/chart2.xml"));
    assert_eq!(chart.series[0].name_ref, "Data!$D$20");
    check_formulas(&chart, bytes, "Data");
    check_formulas(
        &read_chart(&entry_text(bytes, "xl/charts/chart1.xml")),
        bytes,
        "Data",
    );
}

#[test]
fn a_series_color_becomes_a_fill() {
    let mut spec = sales_spec();
    spec.series[0].color_rgb = Some([0x25, 0x63, 0xEB]);
    let bytes = crate::charts::build_xlsx_with_chart(&spec, "Colors", &Limits::default()).unwrap();
    let chart = entry_text(&bytes, "xl/charts/chart1.xml");
    assert_eq!(chart.matches(r#"<a:srgbClr val="2563EB"/>"#).count(), 1);
}

fn with_part(bytes: &[u8], name: &str, text: &str) -> Vec<u8> {
    let mut overlay = ArchiveOverlay::open(bytes, ArchiveLimits::default()).unwrap();
    if overlay.part(name).unwrap().is_some() {
        overlay.replace(name, text.as_bytes().to_vec()).unwrap();
    } else {
        overlay.add(name, text.as_bytes().to_vec()).unwrap();
    }
    overlay.write().unwrap().bytes
}

fn relationship_ids(bytes: &[u8], rels: &str) -> Vec<String> {
    xml(&entry_text(bytes, rels))
        .children_local("Relationship")
        .map(|rel| rel.attr_unqualified("Id").unwrap().to_owned())
        .collect()
}

const MC: &str = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2010/11/main""#;

fn alternate_content(requires: &[&str], inner: &str) -> String {
    let nested = requires.iter().rev().fold(inner.to_owned(), |inner, prefix| {
        format!(
            r#"<mc:AlternateContent><mc:Choice Requires="{prefix}">{inner}</mc:Choice></mc:AlternateContent>"#
        )
    });
    nested.replacen(
        "<mc:AlternateContent>",
        &format!("<mc:AlternateContent {MC}>"),
        1,
    )
}

fn check_drawing_goes_before_controls(requires: &[&str]) {
    let book = two_sheet_workbook(false);
    let controls = alternate_content(
        requires,
        r#"<controls><control shapeId="1025" name="Button 1"/></controls>"#,
    );
    let sheet = entry_text(&book, "xl/worksheets/sheet2.xml")
        .replace("<extLst>", &format!("{controls}<extLst>"));
    let book = with_part(&book, "xl/worksheets/sheet2.xml", &sheet);
    let options = EditOptions::new("book.xlsx");
    let outcome = embed_xlsx_chart(&book, "Data", at(3, 3), &sales_spec(), &options).unwrap();
    let sheet = entry_text(outcome.bytes(), "xl/worksheets/sheet2.xml");
    assert_eq!(sheet.matches("<drawing ").count(), 1);
    assert!(sheet.find("<drawing ").unwrap() < sheet.find("<mc:AlternateContent").unwrap());
}

#[test]
fn a_drawing_goes_before_controls_in_alternate_content() {
    check_drawing_goes_before_controls(&["x14"]);
}

#[test]
fn a_drawing_goes_before_controls_in_nested_alternate_content() {
    check_drawing_goes_before_controls(&["x15", "x14"]);
}

fn check_drawing_takes_the_next_chart(requires: &[&str]) {
    let options = EditOptions::new("book.xlsx");
    let first = embed_xlsx_chart(
        &two_sheet_workbook(false),
        "Data",
        at(3, 3),
        &sales_spec(),
        &options,
    )
    .unwrap()
    .into_bytes();
    let sheet = entry_text(&first, "xl/worksheets/sheet2.xml");
    let start = sheet.find("<drawing ").unwrap();
    let end = start + sheet[start..].find("/>").unwrap() + 2;
    let wrapped = format!(
        "{}{}{}",
        &sheet[..start],
        alternate_content(requires, &sheet[start..end]),
        &sheet[end..]
    );
    let first = with_part(&first, "xl/worksheets/sheet2.xml", &wrapped);
    let outcome = embed_xlsx_chart(&first, "Data", at(3, 20), &sales_spec(), &options).unwrap();
    assert!(
        !outcome
            .touched_parts()
            .iter()
            .any(|part| part.contains("drawing2"))
    );
    let bytes = outcome.bytes();
    assert_eq!(
        entry_text(bytes, "xl/worksheets/sheet2.xml")
            .matches("<drawing ")
            .count(),
        1
    );
    let drawing = xml(&entry_text(bytes, "xl/drawings/drawing1.xml"));
    assert_eq!(drawing.children_local("twoCellAnchor").count(), 2);
    check_formulas(
        &read_chart(&entry_text(bytes, "xl/charts/chart2.xml")),
        bytes,
        "Data",
    );
}

#[test]
fn a_drawing_in_alternate_content_takes_the_next_chart() {
    check_drawing_takes_the_next_chart(&["x14"]);
}

#[test]
fn a_drawing_in_nested_alternate_content_takes_the_next_chart() {
    check_drawing_takes_the_next_chart(&["x15", "x14"]);
}

#[test]
fn an_orphan_relationship_part_keeps_its_part_number_taken() {
    let orphan = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart" Target="../charts/chart9.xml"/></Relationships>"#;
    let deck = with_part(
        &two_slide_deck(),
        "ppt/charts/_rels/chart1.xml.rels",
        orphan,
    );
    let options = EditOptions::new("deck.pptx");
    let outcome = embed_pptx_chart(&deck, page(1), None, &sales_spec(), &options).unwrap();
    let bytes = outcome.bytes();
    assert_eq!(
        relationship_ids(bytes, "ppt/charts/_rels/chart2.xml.rels"),
        ["rId1"]
    );
    assert_eq!(
        relationship_ids(bytes, "ppt/charts/_rels/chart1.xml.rels"),
        ["rId1"]
    );
    check_formulas(
        &read_chart(&entry_text(bytes, "ppt/charts/chart2.xml")),
        &embedded_workbook(bytes, "ppt/charts/chart2.xml"),
        "Sheet1",
    );

    let book = with_part(
        &two_sheet_workbook(false),
        "xl/drawings/_rels/drawing1.xml.rels",
        orphan,
    );
    let options = EditOptions::new("book.xlsx");
    let outcome = embed_xlsx_chart(&book, "Data", at(3, 3), &sales_spec(), &options).unwrap();
    assert_eq!(
        relationship_ids(outcome.bytes(), "xl/drawings/_rels/drawing2.xml.rels"),
        ["rId1"]
    );
}

#[test]
fn a_chart_on_a_slide_is_a_change_of_the_slide() {
    let deck = two_slide_deck();
    let options = EditOptions::new("deck.pptx");
    let outcome = embed_pptx_chart(&deck, page(2), None, &sales_spec(), &options).unwrap();
    match outcome.receipt().changes.as_slice() {
        [
            EditChange::Replaced {
                locator,
                before,
                after,
            },
        ] => {
            assert_eq!(locator.to_string(), "deck.pptx#p2");
            assert_ne!(before, after);
        }
        other => panic!("the receipt has {other:?}"),
    }
}

#[test]
fn a_worksheet_drawing_must_be_transitional_spreadsheet_drawing_ml() {
    let options = EditOptions::new("book.xlsx");
    let first = embed_xlsx_chart(
        &two_sheet_workbook(false),
        "Data",
        at(3, 3),
        &sales_spec(),
        &options,
    )
    .unwrap()
    .into_bytes();
    let drawing = entry_text(&first, "xl/drawings/drawing1.xml");
    let transitional = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
    for other in [
        "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing",
        "urn:example:drawing",
    ] {
        assert!(drawing.contains(transitional));
        let book = with_part(
            &first,
            "xl/drawings/drawing1.xml",
            &drawing.replace(transitional, other),
        );
        let error =
            embed_xlsx_chart(&book, "Data", at(3, 20), &sales_spec(), &options).unwrap_err();
        assert_eq!(error.code(), "E_PARSE", "{other}");
    }
}

fn window(bytes: &[u8], sheet: &str, area: (usize, usize, usize, usize)) -> Vec<Vec<SheetValue>> {
    extract_sheet_values(
        bytes,
        Some(sheet),
        Some(area),
        None,
        None,
        &mut Context::pure(),
    )
    .unwrap()
    .rows
}

fn quarters(count: usize) -> ChartSpec {
    let mut spec = sales_spec();
    spec.categories = (1..=count).map(|n| format!("Q{n}")).collect();
    for series in &mut spec.series {
        series.values = (1..=count).map(|n| n as f64).collect();
    }
    spec
}

#[test]
fn a_chart_far_from_the_first_cell_of_a_sheet_verifies() {
    for limits in [Limits::default(), Limits::restricted()] {
        let options = EditOptions::new("book.xlsx").with_limits(limits);
        let book = two_sheet_workbook(false);
        let low = embed_xlsx_chart(&book, "Data", at(3, 100_000), &sales_spec(), &options)
            .unwrap()
            .into_bytes();
        let chart = read_chart(&entry_text(&low, "xl/charts/chart1.xml"));
        assert_eq!(chart.series[0].name_ref, "Data!$D$100000");
        assert_eq!(
            window(&low, "Data", (100_000, 3, 100_003, 5))[3],
            [
                SheetValue::String("Q3".to_owned()),
                SheetValue::Number("30".to_owned()),
                SheetValue::Number("25".to_owned()),
            ]
        );
        assert_eq!(
            window(&low, "Data", (1, 1, 1, 1))[0][0],
            SheetValue::String("Title".to_owned())
        );

        let wide = embed_xlsx_chart(&book, "Data", at(16_382, 1), &quarters(15), &options)
            .unwrap()
            .into_bytes();
        let chart = read_chart(&entry_text(&wide, "xl/charts/chart1.xml"));
        assert_eq!(chart.series[1].name_ref, "Data!$XFD$1");
        assert_eq!(
            window(&wide, "Data", (16, 16_382, 16, 16_384))[0],
            [
                SheetValue::String("Q15".to_owned()),
                SheetValue::Number("15".to_owned()),
                SheetValue::Number("15".to_owned()),
            ]
        );

        let cell: Locator = "book.xlsx#Data/C100000:C100000".parse().unwrap();
        let edit = XlsxEdit::SetCells {
            target: CellTarget::Part(cell.part().clone()),
            values: vec![vec![CellValue::Number(7.0)]],
        };
        let sparse = edit_xlsx(&book, &edit, &options).unwrap();
        assert_eq!(
            window(sparse.bytes(), "Data", (100_000, 3, 100_000, 3))[0],
            [SheetValue::Number("7".to_owned())]
        );
    }
}
