use std::io;

use weavon_ast::json::{JsonTape, JsonValue, parse_json_tape, value_to_json};
use weavon_core::Error;
use weavon_pages::Page;
use weavon_understand::{NdjsonWriter, PageUnderstanding, UnderstandOptions, understand_page};

use crate::common::{SERIF, context, lines, page, rule, summary_of, text};

fn kept() -> UnderstandOptions {
    let mut options = UnderstandOptions::default();
    options.keep_headers_footers = true;
    options
}

fn written(pages: &[(PageUnderstanding, Option<&str>)], source: &str) -> Vec<String> {
    let mut writer = NdjsonWriter::new(Vec::new(), source).unwrap();
    for (page, label) in pages {
        writer.write_page(page, *label).unwrap();
    }
    assert_eq!(writer.pages() as usize, pages.len());
    let text = String::from_utf8(writer.into_inner()).unwrap();
    text.lines().map(str::to_owned).collect()
}

fn parsed(records: &[String]) -> Vec<JsonTape<'_>> {
    records
        .iter()
        .map(|record| parse_json_tape(record, 64).unwrap())
        .collect()
}

fn at<'t>(record: &'t JsonTape<'_>, path: &[&str]) -> JsonValue<'t> {
    path.iter()
        .fold(record.root(), |value, key| value.lookup(key).unwrap())
}

fn text_at<'t>(record: &'t JsonTape<'_>, path: &[&str]) -> &'t str {
    at(record, path).as_str().unwrap()
}

fn number(record: &JsonTape<'_>, path: &[&str]) -> f64 {
    at(record, path).as_f64().unwrap()
}

fn titled_page(number: u32) -> Page {
    let mut page = page(number);
    text(&mut page, SERIF, 9.0, 72.0, 40.0, "Quarterly Report");
    text(&mut page, SERIF, 14.0, 72.0, 130.0, "Revenue");
    lines(&mut page, 72.0, 150.0, &["Revenue rose in each region."]);
    text(&mut page, SERIF, 9.0, 300.0, 760.0, &number.to_string());
    page
}

#[test]
fn each_record_names_its_page_its_box_and_its_analysis() {
    let summary = summary_of((5..=8).map(titled_page));
    let understood = understand_page(&titled_page(7), Some(&summary), &kept(), &context()).unwrap();

    let records = written(&[(understood.clone(), Some("vii"))], "reports/q#3.pdf");

    assert_eq!(records.len(), 1 + understood.blocks.len());
    let tapes = parsed(&records);
    let page = &tapes[0];
    assert_eq!(text_at(page, &["record"]), "page");
    assert_eq!(number(page, &["schema_version"]), 1.0);
    assert_eq!(text_at(page, &["coord_origin"]), "top-left");
    assert_eq!(number(page, &["page"]), 1.0);
    assert_eq!(number(page, &["original_page"]), 7.0);
    assert_eq!(text_at(page, &["page_label"]), "vii");
    assert_eq!(
        (number(page, &["page_w"]), number(page, &["page_h"])),
        (612.0, 792.0)
    );
    assert_eq!(text_at(page, &["locator"]), "reports/q%233.pdf#p7");
    assert_eq!(number(page, &["blocks"]) as usize, understood.blocks.len());
    assert_eq!(text_at(page, &["analysis_mode"]), "document_wide");
    assert_eq!(text_at(page, &["segmentation_version"]), "understand-1");
    let fingerprint = understood.analysis.fingerprint.unwrap().to_string();
    assert_eq!(
        text_at(page, &["analysis_id"]),
        format!("understand-1:{fingerprint}")
    );

    let blocks = &tapes[1..];
    let types: Vec<&str> = blocks
        .iter()
        .map(|record| text_at(record, &["element_type"]))
        .collect();
    assert_eq!(
        types,
        ["running_header", "heading", "paragraph", "running_footer"]
    );
    let furniture: Vec<bool> = blocks
        .iter()
        .map(|record| at(record, &["furniture"]).as_bool().unwrap())
        .collect();
    assert_eq!(furniture, [true, false, false, true]);
    assert_eq!(number(&blocks[1], &["level"]), 2.0);
    let lines = records[1..].iter().zip(blocks);
    for (index, ((line, record), block)) in lines.zip(&understood.blocks).enumerate() {
        assert_eq!(text_at(record, &["record"]), "block");
        assert_eq!(
            text_at(record, &["locator"]),
            format!("reports/q%233.pdf#p7/b{}", index + 1)
        );
        assert!(at(record, &["confidence"]).is_null());
        let bbox = block.source.bbox;
        let rounded = |value: f32| (f64::from(value) * 100.0).round() / 100.0;
        assert_eq!(number(record, &["bbox", "l"]), rounded(bbox.x0()));
        assert_eq!(number(record, &["bbox", "t"]), rounded(bbox.y0()));
        assert_eq!(number(record, &["bbox", "r"]), rounded(bbox.x1()));
        assert_eq!(number(record, &["bbox", "b"]), rounded(bbox.y1()));
        assert!(line.contains(&format!("\"block\":{}", value_to_json(&block.block))));
        assert!(record.root().lookup("table").is_none());
    }
}

#[test]
fn a_source_that_no_locator_can_start_with_is_refused() {
    for source in ["", "bad\u{7}name.pdf"] {
        let result = NdjsonWriter::new(Vec::new(), source);

        assert!(matches!(result, Err(Error::Option(_))), "{source:?}");
    }
}

struct Refusing;

impl io::Write for Refusing {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("disk full"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_refused_write_is_an_io_error_and_counts_no_page() {
    let understood = understand_page(&titled_page(1), None, &kept(), &context()).unwrap();
    let mut writer = NdjsonWriter::new(Refusing, "doc.pdf").unwrap();

    let result = writer.write_page(&understood, None);

    assert!(matches!(result, Err(Error::Io(_))));
    assert_eq!(writer.pages(), 0);
}

fn grid(page: &mut Page, xs: &[f32], top: f32) {
    for row in 0..=3 {
        let y = top + 20.0 * row as f32;
        rule(page, xs[0], y, xs[xs.len() - 1], y);
    }
    for &x in xs {
        rule(page, x, top, x, top + 60.0);
    }
    for row in 0..3 {
        for (column, &x) in xs[..xs.len() - 1].iter().enumerate() {
            let cell = format!("r{row}c{column}");
            text(
                page,
                SERIF,
                10.0,
                x + 4.0,
                top + 14.0 + 20.0 * row as f32,
                &cell,
            );
        }
    }
}

fn table_page(number: u32, xs: &[f32], top: f32, intro: bool) -> PageUnderstanding {
    let mut page = page(number);
    if intro {
        lines(
            &mut page,
            72.0,
            100.0,
            &["The table below runs onto the next page."],
        );
    }
    grid(&mut page, xs, top);
    text(&mut page, SERIF, 9.0, 300.0, 760.0, &number.to_string());
    understand_page(&page, None, &kept(), &context()).unwrap()
}

fn continuations(records: &[JsonTape<'_>]) -> Vec<(u32, Option<String>)> {
    records
        .iter()
        .filter(|record| text_at(record, &["record"]) == "block")
        .filter(|record| text_at(record, &["element_type"]) == "table")
        .map(|record| {
            let continues = at(record, &["table", "continues"]);
            (
                number(record, &["original_page"]) as u32,
                continues.as_str().map(str::to_owned),
            )
        })
        .collect()
}

#[test]
fn a_table_that_starts_a_page_continues_the_table_that_ended_the_page_before() {
    let three = [72.0, 200.0, 300.0, 400.0];
    let shifted = [210.0, 290.0, 390.0, 500.0];
    let pages = [
        (table_page(10, &three, 300.0, true), None),
        (table_page(11, &three, 100.0, false), None),
        (table_page(12, &shifted, 100.0, false), None),
        (table_page(14, &shifted, 100.0, false), None),
    ];
    let kinds: Vec<&str> = pages[0]
        .0
        .blocks
        .iter()
        .map(|block| {
            if block.table.is_some() {
                "table"
            } else {
                "other"
            }
        })
        .collect();
    assert_eq!(kinds, ["other", "table", "other"]);

    let records = written(&pages, "doc.pdf");

    let tapes = parsed(&records);
    assert_eq!(
        continuations(&tapes),
        [
            (10, None),
            (11, Some("doc.pdf#p10/b2".to_owned())),
            (12, None),
            (14, None),
        ]
    );
    let table = tapes
        .iter()
        .find(|record| text_at(record, &["locator"]) == "doc.pdf#p11/b1")
        .unwrap();
    assert_eq!(number(table, &["table", "rows"]), 3.0);
    let third = at(table, &["table", "columns"]).items().nth(2).unwrap();
    assert_eq!(third.lookup("l").unwrap().as_f64(), Some(300.0));
}
