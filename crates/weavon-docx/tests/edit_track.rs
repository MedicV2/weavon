//! The tracked changes of `weavon_docx::edit`.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed step stops the test with a panic"
)]

mod edit_support;

use std::num::NonZeroU32;

use edit_support::{
    Span, Story, assert_copies, block_texts, docx, entry_text, paragraph, read_docx_with, spans,
    text_box_paragraph,
};
use weavon_archive::zip::{ArchiveError, ArchiveLimits};
use weavon_core::TrackChanges;
use weavon_docx::edit::{
    Attribution, DocxEditError, DocxEditOutput, EditScope, EditTarget, TextEdit, edit_docx_text,
};

const SOURCE: &str = "deal.docx";
const DATE: &str = "2026-12-17T09:30:00Z";
const BY_ADA: &str = r#"w:author="Ada" w:date="2026-12-17T09:30:00Z""#;

fn ada() -> Attribution {
    Attribution::new("Ada", DATE).unwrap()
}

fn block(number: u32) -> EditTarget {
    EditTarget::Block(NonZeroU32::new(number).unwrap())
}

fn edit(bytes: &[u8], edit: &TextEdit) -> DocxEditOutput {
    edit_docx_text(bytes, SOURCE, edit, ArchiveLimits::default()).unwrap()
}

fn tracked(source: &[u8], plain: TextEdit) -> (String, DocxEditOutput) {
    let untracked = edit(source, &plain);
    let output = edit(source, &plain.with_tracked_changes(ada()));
    assert_eq!(
        read_docx_with(&output.bytes, TrackChanges::AcceptChanges),
        read_docx_with(&untracked.bytes, TrackChanges::AcceptChanges),
        "the accepted edit is the plain edit"
    );
    assert_eq!(
        block_texts(&read_docx_with(&output.bytes, TrackChanges::RejectChanges)),
        block_texts(&read_docx_with(source, TrackChanges::RejectChanges)),
        "the rejected edit is the source"
    );
    let document = entry_text(&output.bytes, "word/document.xml");
    (document, output)
}

fn ids(xml: &str) -> Vec<u32> {
    xml.split(" w:id=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap().parse().unwrap())
        .collect()
}

fn revision(class: &str, text: &str) -> Span {
    Span {
        class: class.to_owned(),
        attributes: vec![
            ("author".to_owned(), "Ada".to_owned()),
            ("date".to_owned(), DATE.to_owned()),
        ],
        text: text.to_owned(),
    }
}

fn cross_run() -> Vec<u8> {
    docx(
        concat!(
            r#"<w:p w14:paraId="000000C1">"#,
            r#"<w:r><w:rPr><w:b/></w:rPr><w:t>Hel</w:t></w:r>"#,
            r#"<w:r><w:rPr><w:i/></w:rPr><w:t>lo World</w:t></w:r></w:p>"#,
        ),
        &[],
    )
}

#[test]
fn a_match_across_runs_is_a_deletion_in_each_run_and_one_insertion() {
    let source = cross_run();
    let (document, output) = tracked(&source, TextEdit::new(block(1), "Hello", "Greetings"));
    let expected = [
        r#"<w:p w14:paraId="000000C1">"#,
        &format!(r#"<w:del w:id="0" {BY_ADA}>"#),
        r#"<w:r><w:rPr><w:b/></w:rPr><w:delText>Hel</w:delText></w:r></w:del>"#,
        &format!(r#"<w:ins w:id="1" {BY_ADA}>"#),
        r#"<w:r><w:rPr><w:b/></w:rPr><w:t>Greetings</w:t></w:r></w:ins>"#,
        &format!(r#"<w:del w:id="2" {BY_ADA}>"#),
        r#"<w:r><w:rPr><w:i/></w:rPr><w:delText>lo</w:delText></w:r></w:del>"#,
        r#"<w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve"> World</w:t></w:r></w:p>"#,
    ]
    .concat();
    assert!(document.contains(&expected), "{document}");
    assert_eq!(output.modified_parts, ["word/document.xml"]);
    assert!(output.added_parts.is_empty());
    assert_eq!(output.receipt.changes.len(), 1);
    assert_eq!(
        spans(&read_docx_with(&output.bytes, TrackChanges::AllChanges)),
        [
            revision("deletion", "Hel"),
            revision("insertion", "Greetings"),
            revision("deletion", "lo"),
        ]
    );
}

#[test]
fn a_match_inside_one_run_splits_the_run_with_its_properties() {
    let source = docx(
        concat!(
            r#"<w:p><w:r><w:rPr><w:u w:val="single"/></w:rPr>"#,
            r#"<w:t xml:space="preserve">Notice shall be given in writing.</w:t></w:r></w:p>"#,
        ),
        &[],
    );
    let (document, _) = tracked(&source, TextEdit::new(block(1), "given", "sent"));
    let run = r#"<w:r><w:rPr><w:u w:val="single"/></w:rPr>"#;
    let expected = [
        run,
        r#"<w:t xml:space="preserve">Notice shall be </w:t></w:r>"#,
        &format!(r#"<w:del w:id="0" {BY_ADA}>"#),
        run,
        "<w:delText>given</w:delText></w:r></w:del>",
        &format!(r#"<w:ins w:id="1" {BY_ADA}>"#),
        run,
        "<w:t>sent</w:t></w:r></w:ins>",
        run,
        r#"<w:t xml:space="preserve"> in writing.</w:t></w:r>"#,
    ]
    .concat();
    assert!(document.contains(&expected), "{document}");
}

#[test]
fn an_empty_new_text_is_a_deletion_only() {
    let source = cross_run();
    let (document, output) = tracked(&source, TextEdit::new(block(1), " World", ""));
    assert!(!document.contains("<w:ins "), "{document}");
    assert_eq!(
        spans(&read_docx_with(&output.bytes, TrackChanges::AllChanges)),
        [revision("deletion", " World")]
    );
}

#[test]
fn new_ids_are_above_each_id_of_each_text_part() {
    let source = docx(
        concat!(
            r#"<w:p><w:bookmarkStart w:id="7" w:name="here"/>"#,
            r#"<w:r><w:t>Alpha</w:t></w:r><w:bookmarkEnd w:id="7"/></w:p>"#,
        ),
        &[
            Story::Header(
                r#"<w:p><w:ins w:id="12" w:author="Bob"><w:r><w:t>Head</w:t></w:r></w:ins></w:p>"#,
            ),
            Story::Footnotes(
                r#"<w:footnote w:id="40"><w:p><w:r><w:t>Note</w:t></w:r></w:p></w:footnote>"#,
            ),
        ],
    );
    let (document, _) = tracked(&source, TextEdit::new(block(1), "Alpha", "Beta"));
    assert_eq!(ids(&document), [7, 41, 42, 7]);
}

#[test]
fn new_ids_take_free_ids_from_zero_when_the_largest_id_is_used() {
    let source = docx(
        concat!(
            r#"<w:p><w:bookmarkStart w:id="0" w:name="a"/><w:bookmarkEnd w:id="0"/>"#,
            r#"<w:bookmarkStart w:id="2147483647" w:name="b"/>"#,
            r#"<w:r><w:t>Alpha</w:t></w:r><w:bookmarkEnd w:id="2147483647"/></w:p>"#,
        ),
        &[],
    );
    let (document, _) = tracked(&source, TextEdit::new(block(1), "Alpha", "Beta"));
    assert_eq!(ids(&document), [0, 0, 2_147_483_647, 1, 2, 2_147_483_647]);
}

#[test]
fn a_copied_property_change_gets_a_new_id_and_the_insertion_has_none() {
    let source = docx(
        concat!(
            r#"<w:p><w:r><w:rPr><w:b/><w:rPrChange w:id="5" w:author="Bob" w:date="2026-01-02T00:00:00Z">"#,
            r#"<w:rPr/></w:rPrChange></w:rPr><w:t>one two three</w:t></w:r></w:p>"#,
        ),
        &[],
    );
    let (document, _) = tracked(&source, TextEdit::new(block(1), "two", "2"));
    let all = ids(&document);
    assert_eq!(all, [5, 6, 7, 8, 9]);
    assert!(
        document.contains(&format!(
            r#"<w:ins w:id="8" {BY_ADA}><w:r><w:rPr><w:b/></w:rPr><w:t>2</w:t></w:r></w:ins>"#
        )),
        "{document}"
    );
}

#[test]
fn a_field_character_and_a_page_break_mark_stay_outside_the_deletion() {
    let source = docx(
        concat!(
            r#"<w:p><w:r><w:lastRenderedPageBreak/><w:t>Total</w:t>"#,
            r#"<w:fldChar w:fldCharType="begin"/></w:r></w:p>"#,
        ),
        &[],
    );
    let (document, _) = tracked(&source, TextEdit::new(block(1), "Total", "Sum"));
    let expected = [
        "<w:p><w:r><w:lastRenderedPageBreak/></w:r>",
        &format!(r#"<w:del w:id="0" {BY_ADA}><w:r><w:delText>Total</w:delText></w:r></w:del>"#),
        &format!(r#"<w:ins w:id="1" {BY_ADA}><w:r><w:t>Sum</w:t></w:r></w:ins>"#),
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r></w:p>"#,
    ]
    .concat();
    assert!(document.contains(&expected), "{document}");
}

#[test]
fn a_tab_in_a_match_is_a_deleted_tab() {
    let source = docx(
        r#"<w:p><w:r><w:t>Name</w:t><w:tab/><w:t>Value</w:t></w:r></w:p>"#,
        &[],
    );
    let (document, _) = tracked(&source, TextEdit::new(block(1), "e\tV", "e: V"));
    let expected = [
        "<w:p><w:r><w:t>Nam</w:t></w:r>",
        &format!(r#"<w:del w:id="0" {BY_ADA}>"#),
        "<w:r><w:delText>e</w:delText><w:tab/><w:delText>V</w:delText></w:r></w:del>",
        &format!(r#"<w:ins w:id="1" {BY_ADA}><w:r><w:t>e: V</w:t></w:r></w:ins>"#),
        "<w:r><w:t>alue</w:t></w:r></w:p>",
    ]
    .concat();
    assert!(document.contains(&expected), "{document}");
}

#[test]
fn replace_all_tracks_each_match_in_a_text_box_and_in_its_paragraph() {
    let source = docx(
        &text_box_paragraph(
            "000000D1",
            "Alpha outside",
            &paragraph("000000D2", "Alpha inside"),
        ),
        &[],
    );
    let (document, output) = tracked(
        &source,
        TextEdit::new(EditTarget::WholeDocument(EditScope::Body), "Alpha", "Beta")
            .with_replace_all(true),
    );
    assert_eq!(document.matches("<w:del ").count(), 2, "{document}");
    assert_eq!(document.matches("<w:ins ").count(), 2, "{document}");
    assert_eq!(output.receipt.changes.len(), 2);
}

#[test]
fn a_revision_of_another_author_keeps_its_markup() {
    let bob = r#"w:author="Bob" w:date="2026-01-02T00:00:00Z""#;
    let source = docx(
        &[
            format!(r#"<w:p><w:ins w:id="3" {bob}><w:r><w:t>Hello World</w:t></w:r></w:ins>"#),
            format!(
                r#"<w:del w:id="4" {bob}><w:r><w:delText> old</w:delText></w:r></w:del></w:p>"#
            ),
        ]
        .concat(),
        &[],
    );
    let (document, output) = tracked(&source, TextEdit::new(block(1), "World", "Earth"));
    let expected = [
        format!(r#"<w:p><w:ins w:id="3" {bob}><w:r><w:t xml:space="preserve">Hello </w:t></w:r>"#),
        format!(r#"<w:del w:id="5" {BY_ADA}><w:r><w:delText>World</w:delText></w:r></w:del>"#),
        format!(r#"<w:ins w:id="6" {BY_ADA}><w:r><w:t>Earth</w:t></w:r></w:ins></w:ins>"#),
        format!(r#"<w:del w:id="4" {bob}><w:r><w:delText> old</w:delText></w:r></w:del></w:p>"#),
    ]
    .concat();
    assert!(document.contains(&expected), "{document}");
    let authors: Vec<String> = spans(&read_docx_with(&output.bytes, TrackChanges::AllChanges))
        .into_iter()
        .map(|span| format!("{} {}", span.class, span.attributes[0].1))
        .collect();
    assert_eq!(
        authors,
        [
            "insertion Bob",
            "deletion Ada",
            "insertion Ada",
            "deletion Bob"
        ]
    );
}

#[test]
fn each_entry_outside_the_edit_is_a_byte_copy() {
    let source = docx(
        &paragraph("000000A1", "Alpha"),
        &[Story::Header(&paragraph("000000E1", "Alpha"))],
    );
    let output = edit(
        &source,
        &TextEdit::new(block(1), "Alpha", "Beta").with_tracked_changes(ada()),
    );
    assert_eq!(output.modified_parts, ["word/document.xml"]);
    let copies = assert_copies(&source, &output.bytes, &output.modified_parts, &[]);
    assert_eq!(copies, output.untouched_entries);
    assert_eq!(
        entry_text(&output.bytes, "word/header1.xml"),
        entry_text(&source, "word/header1.xml")
    );
}

#[test]
fn a_tracked_edit_stops_at_the_entry_limit() {
    let source = docx(&paragraph("000000A1", &"x ".repeat(100)), &[]);
    let limits = ArchiveLimits {
        max_entry: 4_096,
        ..ArchiveLimits::default()
    };
    let plain = TextEdit::new(block(1), "x", "y").with_replace_all(true);
    edit_docx_text(&source, SOURCE, &plain, limits).unwrap();
    let error =
        edit_docx_text(&source, SOURCE, &plain.with_tracked_changes(ada()), limits).unwrap_err();
    assert!(
        matches!(
            &error,
            DocxEditError::Archive(ArchiveError::EntryTooLarge { name, limit: 4_096 })
                if name.as_str() == "word/document.xml"
        ),
        "{error:?}"
    );
}

#[test]
fn revisions_in_a_default_namespace_get_qualified_distinct_ids() {
    let source = docx(
        &format!(
            r#"<p xmlns="{}"><r><t>Hello world</t></r></p>"#,
            edit_support::W
        ),
        &[],
    );
    let first = edit(
        &source,
        &TextEdit::new(block(1), "world", "earth").with_tracked_changes(ada()),
    );
    let second = edit(
        &first.bytes,
        &TextEdit::new(block(1), "Hello", "Hi").with_tracked_changes(ada()),
    );
    let xml = entry_text(&second.bytes, "word/document.xml");
    let mut found = ids(&xml);
    found.sort_unstable();
    assert_eq!(found, [0, 1, 2, 3], "{xml}");
    assert_eq!(xml.matches(BY_ADA).count(), 4);
}

#[test]
fn replacement_uses_the_namespace_inherited_from_the_parent() {
    for (binding, prefix) in [("xmlns", ""), ("xmlns:ns0", "ns0:")] {
        let body = format!(
            r#"<w:sdtContent {binding}="{}"><{prefix}p><{prefix}r><{prefix}t>Hello</{prefix}t></{prefix}r></{prefix}p></w:sdtContent>"#,
            edit_support::W
        );
        let output = edit(&docx(&body, &[]), &TextEdit::new(block(1), "Hello", "Hi"));
        assert!(
            entry_text(&output.bytes, "word/document.xml").contains(&body.replace("Hello", "Hi"))
        );
    }
}

#[test]
fn revision_splits_keep_run_properties_after_comments_and_processing_instructions() {
    for before in ["<!-- format -->", "<?format bold?>"] {
        let props = r#"<w:rPr><w:b/><w:color w:val="FF0000"/></w:rPr>"#;
        let source = docx(
            &format!("<w:p><w:r>{before}{props}<w:t>Hello world today</w:t></w:r></w:p>"),
            &[],
        );
        let output = edit(
            &source,
            &TextEdit::new(block(1), "world", "earth").with_tracked_changes(ada()),
        );
        let xml = entry_text(&output.bytes, "word/document.xml");
        assert_eq!(xml.matches(props).count(), 4, "{xml}");
        assert_eq!(xml.matches(before).count(), 1);
    }
}
