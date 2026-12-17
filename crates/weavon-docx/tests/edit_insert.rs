//! The paragraph and table row inserts of `weavon_docx::edit`.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed step stops the test with a panic"
)]

mod edit_support;

use std::collections::BTreeSet;
use std::num::NonZeroU32;

use edit_support::{docx, paragraph};
use weavon_archive::zip::{Archive, ArchiveLimits};
use weavon_core::revision::{EditChange, Sha256Digest};
use weavon_docx::edit::{
    DocxEditError, DocxEditOutput, DocxInsert, ParagraphAnchor, StaleAddress, index_docx,
    insert_docx,
};

const SOURCE: &str = "deal.docx";
const DOCUMENT: &str = "word/document.xml";

fn insert(bytes: &[u8], insert: &DocxInsert) -> Result<DocxEditOutput, DocxEditError> {
    insert_docx(bytes, SOURCE, insert, ArchiveLimits::default())
}

fn document(bytes: &[u8]) -> String {
    let data = Archive::open(bytes, ArchiveLimits::default())
        .unwrap()
        .read(DOCUMENT)
        .unwrap()
        .unwrap();
    String::from_utf8(data).unwrap()
}

fn paragraphs(bytes: &[u8]) -> Vec<(String, Option<u32>)> {
    index_docx(bytes, SOURCE, ArchiveLimits::default())
        .unwrap()
        .paragraphs
        .into_iter()
        .filter(|p| p.part_path == DOCUMENT)
        .map(|p| (p.text, p.para_id))
        .collect()
}

fn texts(bytes: &[u8]) -> Vec<String> {
    paragraphs(bytes)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

fn assert_fresh_ids(source: &[u8], output: &[u8], new: usize) {
    let old: BTreeSet<u32> = paragraphs(source).into_iter().filter_map(|p| p.1).collect();
    let ids: Vec<u32> = paragraphs(output).into_iter().filter_map(|p| p.1).collect();
    let unique: BTreeSet<u32> = ids.iter().copied().collect();
    assert_eq!(unique.len(), ids.len(), "two paragraphs share a w14:paraId");
    assert_eq!(unique.difference(&old).count(), new);
}

fn para_id(text: &str) -> u32 {
    u32::from_str_radix(text, 16).unwrap()
}

fn after_para_id(bytes: &[u8], id: &str) -> ParagraphAnchor {
    let index = index_docx(bytes, SOURCE, ArchiveLimits::default()).unwrap();
    let text_sha256 = index
        .paragraphs
        .iter()
        .find(|p| p.para_id == Some(para_id(id)))
        .unwrap()
        .text_sha256;
    ParagraphAnchor::ParaId {
        para_id: para_id(id),
        expect_text_sha256: text_sha256,
    }
}

fn styled_paragraphs() -> Vec<u8> {
    docx(
        concat!(
            r#"<w:p w14:paraId="000000A1" w14:textId="77777777"><w:pPr><w:pStyle w:val="Heading1"/><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr><w:pPrChange w:id="7" w:author="A"><w:pPr/></w:pPrChange></w:pPr>"#,
            r#"<w:bookmarkStart w:id="1" w:name="intro"/><w:r><w:rPr><w:b/></w:rPr><w:t>Intro</w:t></w:r><w:bookmarkEnd w:id="1"/><w:r><w:t> more</w:t></w:r></w:p>"#,
            r#"<w:p w14:paraId="000000A2" w14:textId="77777777"><w:r><w:t>Body</w:t></w:r></w:p>"#,
            r#"<w:p/>"#,
        ),
        &[],
    )
}

#[test]
fn a_new_paragraph_follows_its_anchor_with_its_properties_and_a_fresh_para_id() {
    let source = styled_paragraphs();
    let output = insert(
        &source,
        &DocxInsert::Paragraph {
            after: after_para_id(&source, "000000A1"),
            text: "New\tline\nnext & last".to_owned(),
        },
    )
    .unwrap();
    assert_eq!(
        texts(&output.bytes),
        ["Intro more", "New\tline\nnext & last", "Body", ""]
    );
    assert_fresh_ids(&source, &output.bytes, 1);
    let xml = document(&output.bytes);
    let start = xml.find("New").unwrap();
    let new = &xml[xml[..start].rfind("<w:p ").unwrap()..];
    let new = &new[..new.find("</w:p>").unwrap()];
    assert!(
        new.contains(r#"<w:pPr><w:pStyle w:val="Heading1"/></w:pPr>"#),
        "{new}"
    );
    assert!(new.contains(r#"<w:rPr><w:b/></w:rPr>"#), "{new}");
    assert!(new.contains("<w:tab/>") && new.contains("<w:br/>"), "{new}");
    assert!(
        !new.contains("bookmark") && !new.contains("sectPr"),
        "{new}"
    );
    assert_eq!(output.modified_parts, [DOCUMENT]);
    assert!(matches!(
        output.receipt.changes.as_slice(),
        [EditChange::Inserted { locator, after }]
            if locator.to_string() == "deal.docx#b2"
                && *after == Sha256Digest::of("New\tline\nnext & last".as_bytes())
    ));
    assert_eq!(output.receipt.moves.len(), 2);
}

#[test]
fn a_new_paragraph_can_follow_an_empty_paragraph_by_block_number() {
    let source = styled_paragraphs();
    let output = insert(
        &source,
        &DocxInsert::Paragraph {
            after: ParagraphAnchor::Block(NonZeroU32::new(3).unwrap()),
            text: "Tail".to_owned(),
        },
    )
    .unwrap();
    assert_eq!(texts(&output.bytes), ["Intro more", "Body", "", "Tail"]);
    assert!(document(&output.bytes).contains("<w:p/><w:p><w:r><w:t>Tail</w:t></w:r></w:p>"));
}

fn table() -> Vec<u8> {
    let cell = |props: &str, id: &str, text: &str| {
        format!(
            r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/>{props}</w:tcPr><w:p w14:paraId="{id}" w14:textId="77777777"><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:i/></w:rPr><w:t>{text}</w:t></w:r></w:p></w:tc>"#
        )
    };
    let body = format!(
        concat!(
            "{}",
            r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>"#,
            r#"<w:tr w14:paraId="0000AA01" w14:textId="77777777"><w:trPr><w:cnfStyle w:val="100000000000"/><w:tblHeader/></w:trPr>{}{}</w:tr>"#,
            r#"<w:tr>{}{}</w:tr>"#,
            r#"<w:tr>{}{}</w:tr>"#,
            "</w:tbl>{}"
        ),
        paragraph("000000B1", "Before"),
        cell("", "000000D1", "Name"),
        cell("", "000000D2", "Qty"),
        cell(r#"<w:vMerge w:val="restart"/>"#, "000000D3", "Apple"),
        cell("", "000000D4", "3"),
        cell("<w:vMerge/>", "000000D5", ""),
        cell("", "000000D6", "4"),
        paragraph("000000B2", "After"),
    );
    docx(&body, &[])
}

fn row(after_row: u32, cells: &[&str]) -> DocxInsert {
    DocxInsert::TableRow {
        table: NonZeroU32::MIN,
        after_row,
        cells: cells.iter().map(|cell| (*cell).to_owned()).collect(),
    }
}

#[test]
fn a_new_table_row_copies_the_row_before_without_its_header_mark() {
    let source = table();
    let output = insert(&source, &row(1, &["Pear", "5"])).unwrap();
    assert_eq!(
        texts(&output.bytes),
        [
            "Before", "Name", "Qty", "Pear", "5", "Apple", "3", "", "4", "After"
        ]
    );
    assert_fresh_ids(&source, &output.bytes, 2);
    let xml = document(&output.bytes);
    let rows: Vec<&str> = xml.split("</w:tr>").collect();
    assert_eq!(rows.len(), 5);
    let new = rows[1];
    assert!(
        new.starts_with("<w:tr>"),
        "the new row keeps no w14:paraId: {new}"
    );
    assert!(
        !new.contains("tblHeader") && !new.contains("cnfStyle"),
        "{new}"
    );
    assert!(new.contains(r#"<w:tcW w:w="2000" w:type="dxa"/>"#), "{new}");
    assert!(
        new.contains(r#"<w:jc w:val="center"/>"#) && new.contains("<w:i/>"),
        "{new}"
    );
    assert_eq!(
        output.receipt.changes.len(),
        2,
        "one inserted change for each new paragraph"
    );
}

#[test]
fn a_new_table_row_can_go_first_or_last_and_drops_a_vertical_merge() {
    let source = table();
    let first = insert(&source, &row(0, &["Kind", "Count"])).unwrap();
    assert_eq!(texts(&first.bytes)[1..5], ["Kind", "Count", "Name", "Qty"]);
    let last = insert(&source, &row(3, &["Plum", "6"])).unwrap();
    assert_eq!(texts(&last.bytes)[6..9], ["4", "Plum", "6"]);
    let xml = document(&last.bytes);
    let new = xml.split("</w:tr>").nth(3).unwrap();
    assert!(!new.contains("vMerge"), "{new}");
}

#[test]
fn an_insert_refuses_a_bad_place_or_bad_text() {
    let source = table();
    let table_fault = |error: DocxEditError| {
        assert!(matches!(error, DocxEditError::TableRow { .. }), "{error:?}");
    };
    table_fault(insert(&source, &row(4, &["A", "B"])).unwrap_err());
    table_fault(insert(&source, &row(1, &["A"])).unwrap_err());
    table_fault(insert(&source, &row(2, &["A", "B"])).unwrap_err());
    table_fault(
        insert(
            &source,
            &DocxInsert::TableRow {
                table: NonZeroU32::new(2).unwrap(),
                after_row: 1,
                cells: vec!["A".to_owned(), "B".to_owned()],
            },
        )
        .unwrap_err(),
    );
    assert!(matches!(
        insert(&source, &row(1, &["A\u{1}", "B"])).unwrap_err(),
        DocxEditError::Replace(_)
    ));
    let missing = insert(
        &source,
        &DocxInsert::Paragraph {
            after: ParagraphAnchor::ParaId {
                para_id: 0x0FFF,
                expect_text_sha256: Sha256Digest::of(b""),
            },
            text: "x".to_owned(),
        },
    )
    .unwrap_err();
    assert!(matches!(
        missing,
        DocxEditError::Stale(stale) if matches!(*stale, StaleAddress::MissingParaId { .. })
    ));
}
