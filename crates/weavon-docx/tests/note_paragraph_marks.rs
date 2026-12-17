//! Tracked paragraph marks in footnotes and endnotes that the chosen changes
//! remove: a deleted mark with `--track-changes=accept` and an inserted mark
//! with `reject`. The text of such a paragraph moves to the next paragraph of
//! the same note. Text that no paragraph of the note takes becomes the last
//! paragraph of the note, and text from the body never moves into a note.
//! Moved text keeps the space that joins it to an empty paragraph.
//! Each expected shape is the output of
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> for the same document.

use weavon_archive::zip::ArchiveWriter;
use weavon_ast::{Block, Inline};
use weavon_core::{CompatMode, Context, Reader, ReaderOptions, TrackChanges};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const NAMESPACES: &str =
    r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

#[derive(Clone, Copy)]
enum Note {
    Foot,
    End,
}

impl Note {
    fn tag(self) -> &'static str {
        match self {
            Note::Foot => "footnote",
            Note::End => "endnote",
        }
    }
}

struct Case {
    note: Note,
    body: Vec<String>,
    note_paras: Vec<String>,
    want: &'static str,
}

fn para(style: &str, mark: &str, runs: &str) -> String {
    let style = if style.is_empty() {
        String::new()
    } else {
        format!(r#"<w:pStyle w:val="{style}"/>"#)
    };
    let mark = if mark.is_empty() {
        String::new()
    } else {
        format!(r#"<w:rPr><w:{mark} w:id="9" w:author="Ann"/></w:rPr>"#)
    };
    format!("<w:p><w:pPr>{style}{mark}</w:pPr>{runs}</w:p>")
}

fn text(value: &str) -> String {
    format!(r#"<w:r><w:t xml:space="preserve">{value}</w:t></w:r>"#)
}

fn reference(note: Note) -> String {
    format!(r#"<w:r><w:{}Reference w:id="1"/></w:r>"#, note.tag())
}

fn cases(m: &str) -> Vec<Case> {
    let (a, b, c) = (text("A"), text("B"), text("C"));
    let (n, n1, n2) = (text("N"), text("N1"), text("N2"));
    let foot = reference(Note::Foot);
    let a_foot = format!("{a}{foot}");
    let case = |note_paras, want| Case {
        note: Note::Foot,
        body: vec![para("", "", &a_foot), para("", "", &b)],
        note_paras,
        want,
    };
    vec![
        case(vec![para("", m, &n)], "P[A^(P[N])] P[B]"),
        case(
            vec![para("", m, &n1), para("", "", &n2)],
            "P[A^(P[N1 N2])] P[B]",
        ),
        case(
            vec![para("", "", &n1), para("", m, &n2)],
            "P[A^(P[N1] P[N2])] P[B]",
        ),
        case(
            vec![para("", m, &n1), para("", m, &n2)],
            "P[A^(P[N1 N2])] P[B]",
        ),
        case(
            vec![para("", m, &n1), para("Heading2", "", &text("H"))],
            "P[A^(H2[H] P[N1])] P[B]",
        ),
        case(
            vec![para("", m, &n1), para("", "", "")],
            "P[A^(P[N1 ])] P[B]",
        ),
        case(
            vec![para("", m, &n1), para("", m, "")],
            "P[A^(P[N1 ])] P[B]",
        ),
        case(
            vec![para("", m, &n1), para("", "", &text(" "))],
            "P[A^(P[N1 ])] P[B]",
        ),
        Case {
            note: Note::Foot,
            body: vec![
                para("", m, &a),
                para("", "", &format!("{b}{foot}")),
                para("", "", &c),
            ],
            note_paras: vec![para("", "", &n1), para("", "", &n2)],
            want: "P[A B^(P[N1] P[N2])] P[C]",
        },
        Case {
            note: Note::Foot,
            body: vec![para("", m, &a_foot), para("", "", &b)],
            note_paras: vec![para("", m, &n)],
            want: "P[A^(P[N]) B]",
        },
        Case {
            note: Note::End,
            body: vec![
                para("", "", &format!("{a}{}", reference(Note::End))),
                para("", "", &b),
            ],
            note_paras: vec![para("", m, &n)],
            want: "P[A^(P[N])] P[B]",
        },
    ]
}

fn docx(case: &Case) -> TestResult<Vec<u8>> {
    let tag = case.note.tag();
    let mut archive = ArchiveWriter::new();
    archive.write_deflated(
        "_rels/.rels",
        format!(
            r#"<Relationships xmlns="{PACKAGE}"><Relationship Id="rId1" Type="{RELATIONSHIPS}/officeDocument" Target="word/document.xml"/></Relationships>"#
        )
        .as_bytes(),
    )?;
    archive.write_deflated(
        "word/_rels/document.xml.rels",
        format!(
            r#"<Relationships xmlns="{PACKAGE}"><Relationship Id="rS" Type="{RELATIONSHIPS}/styles" Target="styles.xml"/><Relationship Id="rN" Type="{RELATIONSHIPS}/{tag}s" Target="{tag}s.xml"/></Relationships>"#
        )
        .as_bytes(),
    )?;
    archive.write_deflated(
        "word/styles.xml",
        format!(
            r#"<w:styles {NAMESPACES}><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/></w:style></w:styles>"#
        )
        .as_bytes(),
    )?;
    archive.write_deflated(
        &format!("word/{tag}s.xml"),
        format!(
            r#"<w:{tag}s {NAMESPACES}><w:{tag} w:id="1">{}</w:{tag}></w:{tag}s>"#,
            case.note_paras.concat()
        )
        .as_bytes(),
    )?;
    archive.write_deflated(
        "word/document.xml",
        format!(
            "<w:document {NAMESPACES}><w:body>{}</w:body></w:document>",
            case.body.concat()
        )
        .as_bytes(),
    )?;
    Ok(archive.finish()?)
}

fn shape(blocks: &[Block]) -> String {
    let one = |block: &Block| match block {
        Block::Para(inlines) | Block::Plain(inlines) => format!("P[{}]", inline_text(inlines)),
        Block::Header(h) => format!("H{}[{}]", h.0, inline_text(&h.2)),
        other => format!("{other:?}"),
    };
    blocks.iter().map(one).collect::<Vec<_>>().join(" ")
}

fn inline_text(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Str(text) => text.to_string(),
            Inline::Space => " ".to_owned(),
            Inline::Note(blocks) => format!("^({})", shape(blocks)),
            other => format!("{other:?}"),
        })
        .collect()
}

#[test]
fn a_removed_mark_in_a_note_keeps_the_text_in_the_note() -> TestResult {
    let Some(Reader::Binary(reader)) = weavon_docx::reader("docx") else {
        return Err("The DOCX reader reads bytes.".into());
    };
    let mut failures = Vec::new();
    for (track_changes, mark) in [
        (TrackChanges::AcceptChanges, "del"),
        (TrackChanges::RejectChanges, "ins"),
    ] {
        let mut options = ReaderOptions::default();
        options.track_changes = track_changes;
        for (index, case) in cases(mark).iter().enumerate() {
            let mut context = Context::pure().with_compat(CompatMode::Pandoc3_14);
            let doc = reader.read(&docx(case)?, &options, &mut context)?;
            let got = shape(&doc.blocks);
            if got != case.want {
                failures.push(format!(
                    "{mark} case {index}: want {}, got {got}",
                    case.want
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    Ok(())
}
