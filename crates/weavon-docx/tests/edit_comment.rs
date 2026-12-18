//! The comments of `weavon_docx::edit`.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed step stops the test with a panic"
)]

mod edit_support;

use std::num::NonZeroU32;

use edit_support::{
    Span, Story, assert_copies, content_types, docx, entry_text, paragraph, read_docx_with,
    relationship_part, spans, xml_part, zip,
};
use weavon_archive::zip::ArchiveLimits;
use weavon_core::TrackChanges;
use weavon_core::revision::Sha256Digest;
use weavon_docx::edit::{
    Attribution, CommentAnchor, DocxComment, DocxEditError, DocxEditOutput, EditScope, EditTarget,
    ParagraphAnchor, comment_docx,
};

const SOURCE: &str = "deal.docx";
const DATE: &str = "2026-12-17T09:30:00Z";
const BY_ADA: &str = r#"w:author="Ada" w:date="2026-12-17T09:30:00Z""#;
const CLAUSE: &str = "Notice shall be given in writing.";
const MAIN: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

fn ada() -> Attribution {
    Attribution::new("Ada", DATE).unwrap()
}

fn block(number: u32) -> NonZeroU32 {
    NonZeroU32::new(number).unwrap()
}

fn on_text(target: EditTarget, find: &str) -> CommentAnchor {
    CommentAnchor::Text {
        target,
        find: find.to_owned(),
    }
}

fn comment(
    bytes: &[u8],
    anchor: CommentAnchor,
    text: &str,
) -> Result<DocxEditOutput, DocxEditError> {
    comment_docx(
        bytes,
        SOURCE,
        &DocxComment::new(anchor, text, ada()),
        ArchiveLimits::default(),
    )
}

fn comment_span(class: &str, id: &str, text: &str) -> Span {
    let mut attributes = vec![("comment-id".to_owned(), id.to_owned())];
    if class == "comment-start" {
        attributes.push(("author".to_owned(), "Ada".to_owned()));
        attributes.push(("date".to_owned(), DATE.to_owned()));
    }
    Span {
        class: class.to_owned(),
        attributes,
        text: text.to_owned(),
    }
}

fn mark_end(id: u32) -> String {
    format!(r#"<w:commentRangeEnd w:id="{id}"/><w:r><w:commentReference w:id="{id}"/></w:r>"#)
}

fn new_comment(id: u32, text: &str) -> String {
    format!(
        r#"<w:comment w:id="{id}" {BY_ADA}><w:p><w:r><w:annotationRef/></w:r><w:r><w:t>{text}</w:t></w:r></w:p></w:comment>"#
    )
}

fn package(
    body: &str,
    relationships: Option<&[(&str, &str, &str)]>,
    overrides: &[(&str, &str)],
    parts: &[(&str, String)],
) -> Vec<u8> {
    let mut types = vec![(
        "/word/document.xml".to_owned(),
        format!("{MAIN}.document.main+xml"),
    )];
    types.extend(
        overrides
            .iter()
            .map(|(name, kind)| ((*name).to_owned(), format!("{MAIN}.{kind}+xml"))),
    );
    let package_rels = relationship_part(&[(
        "rId1".to_owned(),
        "officeDocument".to_owned(),
        "word/document.xml".to_owned(),
    )]);
    let document = xml_part("document", &format!("<w:body>{body}</w:body>"));
    let mut entries: Vec<(String, Vec<u8>)> = vec![
        (
            "[Content_Types].xml".to_owned(),
            content_types(&types).into_bytes(),
        ),
        ("_rels/.rels".to_owned(), package_rels.into_bytes()),
        ("word/document.xml".to_owned(), document.into_bytes()),
    ];
    if let Some(relationships) = relationships {
        let relationships: Vec<(String, String, String)> = relationships
            .iter()
            .map(|(id, kind, target)| ((*id).to_owned(), (*kind).to_owned(), (*target).to_owned()))
            .collect();
        entries.push((
            "word/_rels/document.xml.rels".to_owned(),
            relationship_part(&relationships).into_bytes(),
        ));
    }
    for (path, xml) in parts {
        entries.push(((*path).to_owned(), xml.clone().into_bytes()));
    }
    let entries: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    zip(&entries)
}

#[test]
fn a_comment_in_a_package_without_comments_adds_the_part_its_relationship_and_its_type() {
    let source = docx(&paragraph("000000A1", CLAUSE), &[]);
    let output = comment(
        &source,
        on_text(EditTarget::Block(block(1)), "given"),
        "Name the period.",
    )
    .unwrap();
    assert_eq!(
        output.modified_parts,
        [
            "[Content_Types].xml",
            "word/document.xml",
            "word/_rels/document.xml.rels"
        ]
    );
    assert_eq!(output.added_parts, ["word/comments.xml"]);
    let copies = assert_copies(
        &source,
        &output.bytes,
        &output.modified_parts,
        &output.added_parts,
    );
    assert_eq!(copies, output.untouched_entries);
    let document = entry_text(&output.bytes, "word/document.xml");
    let expected = [
        r#"<w:r><w:t xml:space="preserve">Notice shall be </w:t></w:r>"#,
        r#"<w:commentRangeStart w:id="0"/><w:r><w:t>given</w:t></w:r>"#,
        &mark_end(0),
        r#"<w:r><w:t xml:space="preserve"> in writing.</w:t></w:r></w:p>"#,
    ]
    .concat();
    assert!(document.contains(&expected), "{document}");
    assert_eq!(
        entry_text(&output.bytes, "word/comments.xml"),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<w:comments xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">{}</w:comments>",
            new_comment(0, "Name the period.")
        )
    );
    let rels = entry_text(&output.bytes, "word/_rels/document.xml.rels");
    assert!(
        rels.ends_with(concat!(
            r#"<Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/>"#,
            "</Relationships>"
        )),
        "{rels}"
    );
    let types = entry_text(&output.bytes, "[Content_Types].xml");
    assert!(
        types.ends_with(&format!(
            r#"<Override PartName="/word/comments.xml" ContentType="{MAIN}.comments+xml"/></Types>"#
        )),
        "{types}"
    );
    let document = read_docx_with(&output.bytes, TrackChanges::AllChanges);
    assert_eq!(
        spans(&document),
        [
            comment_span("comment-start", "0", "Name the period."),
            comment_span("comment-end", "0", ""),
        ]
    );
    assert_eq!(
        read_docx_with(&output.bytes, TrackChanges::AcceptChanges),
        read_docx_with(&source, TrackChanges::AcceptChanges)
    );
}

#[test]
fn a_comment_in_a_package_with_comments_keeps_each_comment() {
    let old = concat!(
        r#"<w:comment w:id="0" w:author="Bob" w:date="2026-01-02T00:00:00Z">"#,
        r#"<w:p><w:r><w:annotationRef/></w:r><w:r><w:t>Old remark</w:t></w:r></w:p></w:comment>"#,
    );
    let body = [
        r#"<w:p><w:commentRangeStart w:id="0"/><w:r><w:t>Notice</w:t></w:r>"#,
        r#"<w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r>"#,
        r#"<w:r><w:t xml:space="preserve"> shall be given in writing.</w:t></w:r></w:p>"#,
    ]
    .concat();
    let comments = xml_part("comments", old);
    let source = package(
        &body,
        Some(&[("rId1", "comments", "comments.xml")]),
        &[("/word/comments.xml", "comments")],
        &[("word/comments.xml", comments.clone())],
    );
    let output = comment(
        &source,
        on_text(EditTarget::WholeDocument(EditScope::Body), "writing"),
        "Or by email.",
    )
    .unwrap();
    assert_eq!(
        output.modified_parts,
        ["word/document.xml", "word/comments.xml"]
    );
    assert!(output.added_parts.is_empty());
    let (head, tail) = comments.split_at(comments.rfind("</w:comments>").unwrap());
    assert_eq!(
        entry_text(&output.bytes, "word/comments.xml"),
        [head, &new_comment(1, "Or by email."), tail].concat()
    );
    let document = entry_text(&output.bytes, "word/document.xml");
    let expected = [
        &body[..body.rfind("<w:r><w:t xml:space").unwrap()],
        r#"<w:r><w:t xml:space="preserve"> shall be given in </w:t></w:r>"#,
        r#"<w:commentRangeStart w:id="1"/><w:r><w:t>writing</w:t></w:r>"#,
        &mark_end(1),
        "<w:r><w:t>.</w:t></w:r></w:p>",
    ]
    .concat();
    assert!(document.contains(&expected), "{document}");
    let classes: Vec<(String, String)> =
        spans(&read_docx_with(&output.bytes, TrackChanges::AllChanges))
            .into_iter()
            .map(|span| (span.class, span.text))
            .collect();
    assert_eq!(
        classes,
        [
            ("comment-start".to_owned(), "Old remark".to_owned()),
            ("comment-end".to_owned(), String::new()),
            ("comment-start".to_owned(), "Or by email.".to_owned()),
            ("comment-end".to_owned(), String::new()),
        ]
    );
}

#[test]
fn a_comment_across_runs_splits_each_end_run_with_its_properties() {
    let source = docx(
        concat!(
            r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Hel</w:t></w:r>"#,
            r#"<w:r><w:rPr><w:i/></w:rPr><w:t>lo World</w:t></w:r></w:p>"#,
        ),
        &[],
    );
    let output = comment(
        &source,
        on_text(EditTarget::Block(block(1)), "llo Wo"),
        "Check.",
    )
    .unwrap();
    let document = entry_text(&output.bytes, "word/document.xml");
    let expected = [
        r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>He</w:t></w:r><w:commentRangeStart w:id="0"/>"#,
        r#"<w:r><w:rPr><w:b/></w:rPr><w:t>l</w:t></w:r>"#,
        r#"<w:r><w:rPr><w:i/></w:rPr><w:t>lo Wo</w:t></w:r>"#,
        &mark_end(0),
        r#"<w:r><w:rPr><w:i/></w:rPr><w:t>rld</w:t></w:r></w:p>"#,
    ]
    .concat();
    assert!(document.contains(&expected), "{document}");
    assert_eq!(
        read_docx_with(&output.bytes, TrackChanges::AcceptChanges),
        read_docx_with(&source, TrackChanges::AcceptChanges)
    );
}

#[test]
fn a_paragraph_comment_marks_the_content_after_the_paragraph_properties() {
    let body = concat!(
        r#"<w:p w14:paraId="000000A1"><w:pPr><w:jc w:val="center"/></w:pPr>"#,
        r#"<w:r><w:t>Title</w:t></w:r></w:p>"#,
    );
    let source = docx(body, &[]);
    let anchor = CommentAnchor::Paragraph(ParagraphAnchor::ParaId {
        para_id: 0xA1,
        expect_text_sha256: Sha256Digest::of(b"Title"),
    });
    let output = comment(&source, anchor, "Shorter.").unwrap();
    let document = entry_text(&output.bytes, "word/document.xml");
    let expected = [
        r#"<w:p w14:paraId="000000A1"><w:pPr><w:jc w:val="center"/></w:pPr>"#,
        r#"<w:commentRangeStart w:id="0"/><w:r><w:t>Title</w:t></w:r>"#,
        &mark_end(0),
        "</w:p>",
    ]
    .concat();
    assert!(document.contains(&expected), "{document}");
}

#[test]
fn a_paragraph_comment_with_another_text_digest_is_refused() {
    let source = docx(&paragraph("000000A1", "Title"), &[]);
    let anchor = CommentAnchor::Paragraph(ParagraphAnchor::ParaId {
        para_id: 0xA1,
        expect_text_sha256: Sha256Digest::of(b"Old title"),
    });
    let error = comment(&source, anchor, "Shorter.").unwrap_err();
    assert!(matches!(error, DocxEditError::Stale(_)), "{error:?}");
}

#[test]
fn a_comment_on_an_empty_paragraph_opens_the_paragraph() {
    let source = docx(
        &[paragraph("000000A1", "One"), "<w:p/>".to_owned()].concat(),
        &[],
    );
    let anchor = CommentAnchor::Paragraph(ParagraphAnchor::Block(block(2)));
    let output = comment(&source, anchor, "Fill this.").unwrap();
    let document = entry_text(&output.bytes, "word/document.xml");
    let expected = [
        r#"<w:p><w:commentRangeStart w:id="0"/>"#,
        &mark_end(0),
        "</w:p>",
    ]
    .concat();
    assert!(document.contains(&expected), "{document}");
}

#[test]
fn a_comment_outside_the_main_document_part_is_refused() {
    let source = docx(
        &paragraph("000000A1", CLAUSE),
        &[Story::Header(&paragraph("000000E1", "Draft header"))],
    );
    for target in [
        EditTarget::Part("word/header1.xml".to_owned()),
        EditTarget::WholeDocument(EditScope::AllParts),
    ] {
        let error = comment(&source, on_text(target, "header"), "No.").unwrap_err();
        assert_eq!(
            error,
            DocxEditError::CommentOutsideBody {
                part: "word/header1.xml".to_owned()
            }
        );
    }
}

#[test]
fn a_comment_needs_exactly_one_match() {
    let source = docx(&paragraph("000000A1", "Alpha and Alpha"), &[]);
    let target = || EditTarget::Block(block(1));
    let error = comment(&source, on_text(target(), "Beta"), "No.").unwrap_err();
    assert_eq!(error, DocxEditError::NoMatch);
    let error = comment(&source, on_text(target(), "Alpha"), "No.").unwrap_err();
    assert!(
        matches!(error, DocxEditError::ManyMatches { count: 2, .. }),
        "{error:?}"
    );
}

#[test]
fn a_new_comment_id_is_above_each_id_of_the_comments_part() {
    let old =
        r#"<w:comment w:id="9" w:author="Bob"><w:p><w:r><w:t>Old</w:t></w:r></w:p></w:comment>"#;
    let source = package(
        &paragraph("000000A1", CLAUSE),
        Some(&[("rId1", "comments", "comments.xml")]),
        &[("/word/comments.xml", "comments")],
        &[("word/comments.xml", xml_part("comments", old))],
    );
    let output = comment(
        &source,
        on_text(EditTarget::Block(block(1)), "Notice"),
        "Hi.",
    )
    .unwrap();
    let document = entry_text(&output.bytes, "word/document.xml");
    assert!(
        document.contains(r#"<w:commentRangeStart w:id="10"/>"#),
        "{document}"
    );
}

#[test]
fn a_package_without_a_relationship_part_gets_one() {
    let source = package(&paragraph("000000A1", CLAUSE), None, &[], &[]);
    let output = comment(
        &source,
        on_text(EditTarget::Block(block(1)), "Notice"),
        "Hi.",
    )
    .unwrap();
    assert_eq!(
        output.modified_parts,
        ["[Content_Types].xml", "word/document.xml"]
    );
    assert_eq!(
        output.added_parts,
        ["word/comments.xml", "word/_rels/document.xml.rels"]
    );
    assert_eq!(
        entry_text(&output.bytes, "word/_rels/document.xml.rels"),
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/>"#,
            "</Relationships>",
        )
    );
    assert_eq!(
        spans(&read_docx_with(&output.bytes, TrackChanges::AllChanges))[0],
        comment_span("comment-start", "0", "Hi.")
    );
}

#[test]
fn a_strict_package_gets_a_strict_comments_part() {
    let body = format!("<w:body>{}</w:body>", paragraph("000000A1", CLAUSE));
    let document = xml_part("document", &body).replace(
        "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
        "http://purl.oclc.org/ooxml/wordprocessingml/main",
    );
    let types = content_types(&[(
        "/word/document.xml".to_owned(),
        format!("{MAIN}.document.main+xml"),
    )]);
    let root = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="word/document.xml"/>"#,
        "</Relationships>",
    );
    let source = zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root.as_bytes()),
        ("word/document.xml", document.as_bytes()),
    ]);
    let output = comment(
        &source,
        on_text(EditTarget::Block(block(1)), "Notice"),
        "Hi.",
    )
    .unwrap();
    assert!(
        entry_text(&output.bytes, "word/comments.xml")
            .contains(r#"<w:comments xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main">"#)
    );
    assert!(
        entry_text(&output.bytes, "word/_rels/document.xml.rels")
            .contains(r#"Type="http://purl.oclc.org/ooxml/officeDocument/relationships/comments""#)
    );
}

#[test]
fn an_author_with_markup_characters_is_escaped() {
    let source = docx(&paragraph("000000A1", CLAUSE), &[]);
    let by = Attribution::new("A&B \"Legal\" <team>", "2026-12-17").unwrap();
    let anchor = on_text(EditTarget::Block(block(1)), "Notice");
    let output = comment_docx(
        &source,
        SOURCE,
        &DocxComment::new(anchor, "Tab\there\nand a line.", by),
        ArchiveLimits::default(),
    )
    .unwrap();
    let comments = entry_text(&output.bytes, "word/comments.xml");
    assert!(
        comments.contains(concat!(
            r#"w:author="A&amp;B &quot;Legal&quot; &lt;team&gt;" w:date="2026-12-17T00:00:00Z">"#,
            r#"<w:p><w:r><w:annotationRef/></w:r><w:r><w:t>Tab</w:t><w:tab/><w:t>here</w:t>"#,
            r#"<w:br/><w:t>and a line.</w:t></w:r>"#,
        )),
        "{comments}"
    );
}

#[test]
fn an_empty_comments_part_with_one_tag_takes_the_comment() {
    let empty = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n",
        r#"<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#,
    );
    let source = package(
        &paragraph("000000A1", CLAUSE),
        Some(&[("rId1", "comments", "comments.xml")]),
        &[("/word/comments.xml", "comments")],
        &[("word/comments.xml", empty.to_owned())],
    );
    let output = comment(
        &source,
        on_text(EditTarget::Block(block(1)), "Notice"),
        "Hi.",
    )
    .unwrap();
    assert_eq!(
        entry_text(&output.bytes, "word/comments.xml"),
        format!(
            "{}>{}</w:comments>",
            empty.trim_end_matches("/>"),
            new_comment(0, "Hi.")
        )
    );
}

#[test]
fn content_types_without_a_rels_default_get_one_for_a_new_relationship_part() {
    let source = package(&paragraph("000000A1", CLAUSE), None, &[], &[]);
    let types = entry_text(&source, "[Content_Types].xml");
    let default = r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#;
    let types = types.replace(
        default,
        r#"<Override PartName="/_rels/.rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
    );
    let source = zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", entry_text(&source, "_rels/.rels").as_bytes()),
        (
            "word/document.xml",
            entry_text(&source, "word/document.xml").as_bytes(),
        ),
    ]);
    let output = comment(
        &source,
        on_text(EditTarget::Block(block(1)), "Notice"),
        "Hi.",
    )
    .unwrap();
    let written = entry_text(&output.bytes, "[Content_Types].xml");
    assert_eq!(
        written,
        types.replace(
            "</Types>",
            &format!(
                r#"<Override PartName="/word/comments.xml" ContentType="{MAIN}.comments+xml"/>{default}</Types>"#
            )
        )
    );
}

#[test]
fn default_namespaces_on_comments_and_paragraphs_use_bound_attribute_prefixes() {
    let body = format!(r#"<p xmlns="{}"><r><t>Title</t></r></p>"#, edit_support::W);
    let comments = format!(
        r#"<comments xmlns="{0}" xmlns:q="{0}"><comment q:id="5" q:author="Ed"><p><r><t>Old</t></r></p></comment></comments>"#,
        edit_support::W
    );
    let source = package(
        &body,
        Some(&[("rId1", "comments", "comments.xml")]),
        &[("/word/comments.xml", "comments")],
        &[("word/comments.xml", comments)],
    );
    let output = comment(
        &source,
        on_text(EditTarget::Block(block(1)), "Title"),
        "Note",
    )
    .unwrap();
    let document = entry_text(&output.bytes, "word/document.xml");
    assert_eq!(document.matches(r#" w:id="6""#).count(), 3, "{document}");
    let xml = entry_text(&output.bytes, "word/comments.xml");
    assert!(
        xml.contains(&format!(r#"q:id="6" q:author="Ada" q:date="{DATE}""#)),
        "{xml}"
    );
}

#[test]
fn single_quoted_overrides_reserve_part_names() {
    let types = content_types(&[
        (
            "/word/document.xml".into(),
            format!("{MAIN}.document.main+xml"),
        ),
        ("/word/Comments.xml".into(), format!("{MAIN}.comments+xml")),
    ])
    .replace('"', "'");
    let root = relationship_part(&[(
        "rId1".into(),
        "officeDocument".into(),
        "word/document.xml".into(),
    )]);
    let document = xml_part(
        "document",
        "<w:body><w:p><w:r><w:t>Title</w:t></w:r></w:p></w:body>",
    );
    let source = zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root.as_bytes()),
        ("word/document.xml", document.as_bytes()),
    ]);
    let output = comment(
        &source,
        on_text(EditTarget::Block(block(1)), "Title"),
        "Note",
    )
    .unwrap();
    let types = entry_text(&output.bytes, "[Content_Types].xml");
    assert!(types.contains("/word/comments1.xml"), "{types}");
}

#[test]
fn a_dangling_comments_relationship_stops_the_edit() {
    let source = package(
        &paragraph("000000A1", CLAUSE),
        Some(&[("rId2", "comments", "missing.xml")]),
        &[],
        &[],
    );
    let result = comment(
        &source,
        on_text(EditTarget::Block(block(1)), "Notice"),
        "Note",
    );
    assert!(matches!(result, Err(DocxEditError::MalformedPart { .. })));
}

#[test]
fn a_default_namespace_needs_local_bindings_for_the_comment_ids() {
    let types = content_types(&[(
        "/word/document.xml".to_owned(),
        format!("{MAIN}.document.main+xml"),
    )]);
    let root = relationship_part(&[(
        "rId1".into(),
        "officeDocument".into(),
        "word/document.xml".into(),
    )]);
    for (extra, prefix) in [("", "w"), (r#" xmlns:w="urn:other""#, "w1")] {
        let word = edit_support::W;
        let props = "<rPr><b/></rPr>";
        let document = format!(
            r#"<document xmlns="{word}"{extra}><body><p><r><!-- fmt -->{props}<t>Hello world today</t></r></p></body></document>"#
        );
        let source = zip(&[
            ("[Content_Types].xml", types.as_bytes()),
            ("_rels/.rels", root.as_bytes()),
            ("word/document.xml", document.as_bytes()),
        ]);
        let output = comment(
            &source,
            on_text(EditTarget::Block(block(1)), "world"),
            "Note",
        )
        .unwrap();
        let xml = entry_text(&output.bytes, "word/document.xml");
        assert_eq!(
            xml.matches(&format!(r#" xmlns:{prefix}="{word}""#)).count(),
            3,
            "{xml}"
        );
        assert_eq!(
            xml.matches(&format!(r#" {prefix}:id="0""#)).count(),
            3,
            "{xml}"
        );
        assert_eq!(xml.matches(props).count(), 3, "{xml}");
        assert_eq!(xml.matches("<!-- fmt -->").count(), 1);
    }
}
