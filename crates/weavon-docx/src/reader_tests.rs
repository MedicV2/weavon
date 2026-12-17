//! Reader rules found with black-box probes of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->: emoji runs,
//! horizontal rules, table rows, captions, list continuations, comment ends
//! and table styles. Each input is a small document written for the test.

use weavon_archive::zip::ArchiveWriter;
use weavon_ast::{Attr, Block, Inline, ListAttributes, Pandoc, Table};
use weavon_core::{BinaryWriter, Context, Extension, ReaderOptions, TrackChanges, WriterOptions};

const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NAMESPACES: &str = concat!(
    r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" "#,
    r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" "#,
    r#"xmlns:w16se="http://schemas.microsoft.com/office/word/2015/wordml/symex" "#,
    r#"xmlns:v="urn:schemas-microsoft-com:vml" "#,
    r#"xmlns:o="urn:schemas-microsoft-com:office:office" "#,
    r#"mc:Ignorable="w16se""#,
);

/// The optional parts of a test document.
#[derive(Default)]
pub(crate) struct Parts<'a> {
    pub(crate) styles: &'a str,
    pub(crate) numbering: &'a str,
    pub(crate) comments: &'a str,
    pub(crate) footnotes: &'a str,
    pub(crate) endnotes: &'a str,
}

pub(crate) fn docx(body: &str, parts: &Parts<'_>) -> Vec<u8> {
    let mut archive = ArchiveWriter::new();
    let mut rels = String::new();
    for (kind, name, root, content) in [
        ("styles", "styles.xml", "styles", parts.styles),
        ("numbering", "numbering.xml", "numbering", parts.numbering),
        ("comments", "comments.xml", "comments", parts.comments),
        ("footnotes", "footnotes.xml", "footnotes", parts.footnotes),
        ("endnotes", "endnotes.xml", "endnotes", parts.endnotes),
    ] {
        if !content.is_empty() {
            rels.push_str(&format!(
                r#"<Relationship Id="r{kind}" Type="{R}/{kind}" Target="{name}"/>"#
            ));
            let xml = format!("<w:{root} {NAMESPACES}>{content}</w:{root}>");
            archive
                .write_deflated(&format!("word/{name}"), xml.as_bytes())
                .unwrap();
        }
    }
    let package =
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#;
    let root_rels = format!(
        r#"{package}<Relationship Id="rId1" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    archive
        .write_deflated("_rels/.rels", root_rels.as_bytes())
        .unwrap();
    archive
        .write_deflated(
            "word/_rels/document.xml.rels",
            format!("{package}{rels}</Relationships>").as_bytes(),
        )
        .unwrap();
    let document = format!("<w:document {NAMESPACES}><w:body>{body}</w:body></w:document>");
    archive
        .write_deflated("word/document.xml", document.as_bytes())
        .unwrap();
    archive.finish().unwrap()
}

pub(crate) fn read_with(bytes: &[u8], options: &ReaderOptions) -> Vec<Block> {
    crate::oracle_dump::read_docx(bytes, options, &mut Context::pure())
        .unwrap()
        .blocks
}

fn read(body: &str, parts: &Parts<'_>) -> Vec<Block> {
    read_with(&docx(body, parts), &ReaderOptions::default())
}

/// Writes `blocks` with the DOCX writer and reads the result again, as the
/// upstream round-trip commands do.
fn round_trip(blocks: Vec<Block>, options: &ReaderOptions) -> Vec<Block> {
    let doc = Pandoc {
        blocks,
        ..Pandoc::default()
    };
    let bytes = crate::writer::DocxWriter
        .write(&doc, &WriterOptions::default(), &mut Context::pure())
        .unwrap();
    read_with(&bytes, options)
}

fn text(value: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    for (index, word) in value.split(' ').enumerate() {
        if index > 0 {
            out.push(Inline::Space);
        }
        out.push(Inline::Str(word.into()));
    }
    out
}

fn para(value: &str) -> Block {
    Block::Para(text(value))
}

pub(crate) fn run(value: &str) -> String {
    format!(r#"<w:r><w:t xml:space="preserve">{value}</w:t></w:r>"#)
}

pub(crate) fn paragraph(properties: &str, value: &str) -> String {
    format!("<w:p><w:pPr>{properties}</w:pPr>{}</w:p>", run(value))
}

const BORDER: &str =
    r#"<w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="auto"/></w:pBdr>"#;

#[test]
fn checkbox_accepts_boolean_and_numeric_states() {
    for (state, symbol) in [("1", "☒"), ("true", "☒"), ("0", "☐"), ("false", "☐")] {
        let body = format!(
            r#"<w:p><w:sdt xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"
               mc:Ignorable="w14">
               <w:sdtPr><w14:checkbox><w14:checked w14:val="{state}"/></w14:checkbox></w:sdtPr>
               <w:sdtContent><w:r><w:t>{symbol}</w:t></w:r></w:sdtContent>
               </w:sdt></w:p>"#
        );
        assert_eq!(
            read(&body, &Parts::default()),
            vec![para(symbol)],
            "{state}"
        );
    }
}

#[test]
fn goback_bookmark_preserves_character_style_run_boundary() {
    let body = r#"<w:p>
  <w:r><w:rPr><w:rStyle w:val="Italic"/></w:rPr><w:t xml:space="preserve">One </w:t></w:r>
  <w:bookmarkStart w:id="0" w:name="_GoBack"/>
  <w:r><w:rPr><w:rStyle w:val="Italic"/><w:b/></w:rPr><w:t>two</w:t></w:r>
  <w:bookmarkEnd w:id="0"/>
  <w:r><w:rPr><w:rStyle w:val="Italic"/></w:rPr><w:t>.</w:t></w:r>
</w:p>"#;
    let parts = Parts {
        styles: r#"<w:style w:type="character" w:styleId="Italic"><w:rPr><w:i/></w:rPr></w:style>"#,
        ..Parts::default()
    };
    assert_eq!(
        read(body, &parts),
        [Block::Para(vec![
            Inline::Emph(text("One")),
            Inline::Space,
            Inline::Emph(vec![Inline::Strong(text("two")), Inline::Str(".".into())]),
        ])]
    );
}

#[test]
fn a_passed_deadline_stops_the_reader_at_a_paragraph() {
    let bytes = docx(&paragraph("", "text"), &Parts::default());
    let mut context = Context::pure();
    context.set_deadline(Some(std::time::Instant::now()));
    let error =
        crate::oracle_dump::read_docx(&bytes, &ReaderOptions::default(), &mut context).unwrap_err();
    assert_eq!(error.to_string(), "The conversion deadline passed.");
}

#[test]
fn many_goback_bookmarks_in_one_paragraph_keep_each_word() {
    let pair = format!(
        r#"{}<w:bookmarkStart w:id="0" w:name="_GoBack"/>"#,
        run("a ")
    );
    let body = format!("<w:p>{}</w:p>", pair.repeat(50_000));
    let blocks = read(&body, &Parts::default());
    let [Block::Para(inlines)] = blocks.as_slice() else {
        panic!("{blocks:?}");
    };
    assert_eq!(inlines.len(), 2 * 50_000 - 1);
}

#[test]
fn goback_bookmark_drops_empty_para_merges_words_and_preserves_multi_child_strong() {
    let body = r#"<w:p>
  <w:bookmarkStart w:id="0" w:name="_GoBack"/>
  <w:bookmarkEnd w:id="0"/>
</w:p>
<w:p>
  <w:r><w:t>hel</w:t></w:r>
  <w:bookmarkStart w:id="1" w:name="_GoBack"/>
  <w:bookmarkEnd w:id="1"/>
  <w:r><w:t>lo</w:t></w:r>
</w:p>
<w:p>
  <w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">foo </w:t></w:r>
  <w:r><w:rPr><w:b/><w:i/></w:rPr><w:t xml:space="preserve">are </w:t></w:r>
  <w:bookmarkStart w:id="2" w:name="_GoBack"/>
  <w:bookmarkEnd w:id="2"/>
  <w:r><w:rPr><w:b/></w:rPr><w:t>very</w:t></w:r>
</w:p>"#;
    assert_eq!(
        read(body, &Parts::default()),
        [
            para("hello"),
            Block::Para(vec![Inline::Strong(vec![
                Inline::Str("foo".into()),
                Inline::Space,
                Inline::Emph(text("are")),
                Inline::Space,
                Inline::Str("very".into()),
            ])]),
        ]
    );
}

/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does not end on this input. Weavon stops at the note
/// cycle (I-DOCX-01).
#[test]
fn notes_with_the_same_id_expand_until_the_reference_cycles() {
    let footnotes = r#"<w:footnote w:id="1"><w:p><w:r><w:t>foot</w:t><w:endnoteReference w:id="1"/></w:r></w:p></w:footnote>"#;
    let endnotes = r#"<w:endnote w:id="1"><w:p><w:r><w:t>end</w:t><w:footnoteReference w:id="1"/></w:r></w:p></w:endnote>"#;
    let body = r#"<w:p><w:r><w:footnoteReference w:id="1"/><w:endnoteReference w:id="2"/><w:endnoteReference w:id="1"/></w:r></w:p>"#;
    let note = |word: &str, nested| {
        Inline::Note(vec![Block::Para(vec![Inline::Str(word.into()), nested])])
    };
    let empty = || Inline::Note(Vec::new());
    assert_eq!(
        read(
            body,
            &Parts {
                footnotes,
                endnotes,
                ..Parts::default()
            }
        ),
        [Block::Para(vec![
            note("foot", note("end", empty())),
            empty(),
            note("end", note("foot", empty())),
        ])]
    );
}

#[test]
fn run_with_alternate_content_is_its_fallback() {
    let emoji = |code: &str, fallback: &str| {
        format!(
            r#"<w:r><w:rPr><mc:AlternateContent><mc:Choice Requires="w16se"/><mc:Fallback><w:rFonts w:ascii="Segoe UI Emoji" w:hAnsi="Segoe UI Emoji"/></mc:Fallback></mc:AlternateContent></w:rPr><mc:AlternateContent><mc:Choice Requires="w16se"><w16se:symEx w16se:font="Segoe UI Emoji" w16se:char="{code}"/></mc:Choice><mc:Fallback><w:t>{fallback}</w:t></mc:Fallback></mc:AlternateContent></w:r>"#
        )
    };
    let body = [
        format!(
            "<w:p>{}{}{}</w:p>",
            run("Colored:"),
            emoji("2764", "\u{2764}"),
            emoji("1F60F", "\u{1F60F}")
        ),
        // The other children of the run and its properties do not count.
        r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>P</w:t><mc:AlternateContent><mc:Choice Requires="w16se"><w:t>C</w:t></mc:Choice><mc:Fallback><w:t>Q</w:t></mc:Fallback></mc:AlternateContent><w:t>R</w:t></w:r></w:p>"#.into(),
        // Without a fallback, the run is an ordinary run.
        r#"<w:p><w:r><w:t>P</w:t><mc:AlternateContent><mc:Choice Requires="w16se"><w:t>C</w:t></mc:Choice></mc:AlternateContent><w:t>R</w:t></w:r></w:p>"#.into(),
        // The first `w:rFonts` at any depth gives the symbol font.
        r#"<w:p><w:r><w:rPr><mc:AlternateContent><mc:Choice Requires="w16se"/><mc:Fallback><w:rFonts w:ascii="Wingdings" w:hAnsi="Wingdings"/></mc:Fallback></mc:AlternateContent></w:rPr><w:t>&#xF04A;</w:t></w:r></w:p>"#.into(),
        r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="Symbol"/><mc:AlternateContent><mc:Choice Requires="w16se"/><mc:Fallback><w:rFonts w:ascii="Wingdings"/></mc:Fallback></mc:AlternateContent></w:rPr><w:t>&#xF04A;</w:t></w:r></w:p>"#.into(),
    ]
    .concat();
    assert_eq!(
        read(&body, &Parts::default()),
        [
            para("Colored:\u{2764}\u{1F60F}"),
            para("Q"),
            para("PR"),
            para("\u{263A}"),
            para("\u{03D1}"),
        ]
    );
}

#[test]
fn bottom_border_adds_a_horizontal_rule_after_the_paragraph() {
    let styles = r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Ruled"><w:name w:val="Ruled"/><w:pPr><w:pBdr><w:bottom w:val="single"/></w:pBdr></w:pPr></w:style><w:style w:type="paragraph" w:styleId="BlockText"><w:name w:val="Block Text"/></w:style>"#;
    let numbering = r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="*"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#;
    let item = r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#;
    let body = [
        paragraph(BORDER, "a1"),
        paragraph(r#"<w:pBdr><w:bottom w:val="none"/></w:pBdr>"#, "none"),
        paragraph(r#"<w:pBdr><w:top w:val="single"/></w:pBdr>"#, "top"),
        paragraph(
            &format!(r#"<w:pStyle w:val="Heading1"/>{BORDER}"#),
            "Heading",
        ),
        paragraph(r#"<w:pStyle w:val="Ruled"/>"#, "styled"),
        format!("<w:p><w:pPr>{BORDER}</w:pPr></w:p>"),
        paragraph(&format!("{item}{BORDER}"), "li1"),
        paragraph(item, "li2"),
        paragraph(&format!(r#"<w:pStyle w:val="BlockText"/>{BORDER}"#), "q1"),
        paragraph(r#"<w:pStyle w:val="BlockText"/>"#, "q2"),
    ]
    .concat();
    let parts = Parts {
        styles,
        numbering,
        ..Parts::default()
    };
    assert_eq!(
        read(&body, &parts),
        [
            para("a1"),
            Block::HorizontalRule,
            para("none"),
            Block::HorizontalRule,
            para("top"),
            Block::header(1, Attr::new("heading", vec![], vec![]), text("Heading")),
            para("styled"),
            Block::HorizontalRule,
            Block::BulletList(vec![
                vec![para("li1"), Block::HorizontalRule],
                vec![para("li2")],
            ]),
            Block::BlockQuote(vec![para("q1")]),
            Block::HorizontalRule,
            Block::BlockQuote(vec![para("q2")]),
        ]
    );
}

#[test]
fn vml_rule_paragraph_is_a_horizontal_rule() {
    let rule = r#"<w:r><w:pict><v:rect style="width:0;height:1.5pt" o:hralign="center" o:hrstd="t" o:hr="t"/></w:pict></w:r>"#;
    let body = [
        format!("<w:p>{rule}</w:p>"),
        // Paragraph properties, other content or another shape: no rule.
        format!("<w:p><w:pPr></w:pPr>{rule}</w:p>"),
        format!("<w:p>{rule}{rule}</w:p>"),
        r#"<w:p><w:r><w:pict><v:line o:hr="t"/></w:pict></w:r></w:p>"#.into(),
        format!("<w:p>{}{rule}</w:p>", run("text")),
    ]
    .concat();
    assert_eq!(
        read(&body, &Parts::default()),
        [Block::HorizontalRule, para("text")]
    );
    assert_eq!(
        round_trip(vec![Block::HorizontalRule], &ReaderOptions::default()),
        [Block::HorizontalRule]
    );
}

/// Returns the text of each cell of the head rows and of the body rows.
fn table_text(block: &Block) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    let Block::Table(table) = block else {
        return (Vec::new(), Vec::new());
    };
    let rows = |rows: &[weavon_ast::Row]| {
        rows.iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|cell| weavon_core::shared::stringify_blocks(&cell.content).into_string())
                    .collect()
            })
            .collect()
    };
    let Table { head, bodies, .. } = table.as_ref();
    let body: Vec<_> = bodies.iter().flat_map(|body| body.body.clone()).collect();
    (rows(&head.rows), rows(&body))
}

fn cell(value: &str) -> String {
    format!("<w:tc><w:p>{}</w:p></w:tc>", run(value))
}

fn table_row(header: Option<bool>, cells: &[&str]) -> String {
    let properties = match header {
        Some(true) => r#"<w:trPr><w:tblHeader/></w:trPr>"#,
        Some(false) => r#"<w:trPr><w:tblHeader w:val="0"/></w:trPr>"#,
        None => "",
    };
    let cells: String = cells.iter().map(|value| cell(value)).collect();
    format!("<w:tr>{properties}{cells}</w:tr>")
}

#[test]
fn native_keeps_explicit_table_direction_without_reordering_cells() {
    use weavon_core::CompatMode;

    let row = table_row(None, &["first", "second"]);
    let grid = r#"<w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="1000"/></w:tblGrid>"#;
    for (property, direction) in [
        ("<w:bidiVisual/>", Some("rtl")),
        (r#"<w:bidiVisual w:val="0"/>"#, Some("ltr")),
        ("", None),
    ] {
        let body = format!("<w:tbl><w:tblPr>{property}</w:tblPr>{grid}{row}</w:tbl>");
        for (mode, expected) in [
            (CompatMode::Native, direction),
            (CompatMode::Pandoc3_14, None),
        ] {
            let doc = read_in_mode(&body, mode);
            let Block::Table(table) = &doc.blocks[0] else {
                panic!("expected a table");
            };
            assert_eq!(table.attr.get("dir"), expected);
            let (head, rows) = table_text(&doc.blocks[0]);
            assert!(head.is_empty());
            assert_eq!(rows, [vec!["first", "second"]]);
        }
    }
}

#[test]
fn head_has_the_rows_before_the_first_header_row_and_each_header_row() {
    let grid = r#"<w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid>"#;
    // The `w:tblHeader` flag of each row (`1` true, `0` false, `-` absent),
    // then the rows of the head and the rows of the body.
    let cases = [
        ("0,1,-", "1 2", "3"),
        ("-,-,1", "1 2 3", ""),
        ("1,0,1", "1 3", "2"),
        ("-,1,-,1", "1 2 4", "3"),
        ("1,-", "1", "2"),
        ("0,0", "", "1 2"),
    ];
    for (flags, head, body) in cases {
        let rows: String = flags
            .split(',')
            .enumerate()
            .map(|(index, flag)| {
                let flag = match flag {
                    "1" => Some(true),
                    "0" => Some(false),
                    _ => None,
                };
                table_row(flag, &[&(index + 1).to_string()])
            })
            .collect();
        let blocks = read(&format!("<w:tbl>{grid}{rows}</w:tbl>"), &Parts::default());
        let (head_rows, body_rows) = table_text(&blocks[0]);
        let first = |rows: Vec<Vec<String>>| {
            rows.into_iter()
                .map(|row| row[0].clone())
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(first(head_rows), head, "{flags}");
        assert_eq!(first(body_rows), body, "{flags}");
    }
}

#[test]
fn rows_take_the_width_of_the_first_body_row() {
    let grid = r#"<w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="1000"/><w:gridCol w:w="1000"/></w:tblGrid>"#;
    let empty = String::new;
    // A short row gets empty cells; the grid limits the width.
    let blocks = read(
        &format!(
            "<w:tbl>{grid}{}{}{}</w:tbl>",
            table_row(Some(true), &["h"]),
            table_row(None, &["a", "b", "c", "x"]),
            table_row(None, &["d"]),
        ),
        &Parts::default(),
    );
    let (head, body) = table_text(&blocks[0]);
    assert_eq!(head, [vec!["h".to_owned(), empty(), empty()]]);
    assert_eq!(
        body,
        [
            vec!["a".to_owned(), "b".into(), "c".into()],
            vec!["d".to_owned(), empty(), empty()],
        ]
    );
    // Without a header row, the first row gives the width.
    let blocks = read(
        &format!(
            "<w:tbl>{grid}{}{}</w:tbl>",
            table_row(None, &["one"]),
            table_row(None, &["y", "z"]),
        ),
        &Parts::default(),
    );
    let Block::Table(table) = &blocks[0] else {
        panic!("{blocks:?}");
    };
    assert_eq!(table.col_specs.len(), 1);
    assert_eq!(table_text(&blocks[0]).1, [vec!["one"], vec!["y"]]);
}

#[test]
fn newline_in_run_text_is_a_soft_break() {
    let body = [
        "<w:p><w:r><w:t>question\n</w:t></w:r><w:r><w:t>2\n</w:t></w:r></w:p>",
        "<w:p><w:r><w:t>e \n f</w:t></w:r></w:p>",
        "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>p\n</w:t></w:r><w:r><w:t> q</w:t></w:r></w:p>",
    ]
    .concat();
    let soft = |a: &str, b: &str| {
        Block::Para(vec![
            Inline::Str(a.into()),
            Inline::SoftBreak,
            Inline::Str(b.into()),
        ])
    };
    assert_eq!(
        read(&body, &Parts::default()),
        [
            soft("question", "2"),
            soft("e", "f"),
            Block::Para(vec![
                Inline::Strong(vec![Inline::Str("p".into())]),
                Inline::SoftBreak,
                Inline::Str("q".into()),
            ]),
        ]
    );
}

const CAPTION_STYLES: &str = r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/></w:style><w:style w:type="paragraph" w:styleId="BodyText"><w:name w:val="Body Text"/></w:style>"#;

fn simple_field(instruction: &str, value: &str) -> String {
    format!(
        r#"<w:fldSimple w:instr="{instruction}">{}</w:fldSimple>"#,
        run(value)
    )
}

#[test]
fn caption_drops_the_label_of_a_simple_table_or_figure_field() {
    let caption = |content: String| {
        format!(r#"<w:p><w:pPr><w:pStyle w:val="Caption"/></w:pPr>{content}</w:p>"#)
    };
    let bookmark = r#"<w:bookmarkStart w:id="0" w:name="_Ref1"/>"#;
    let complex = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> SEQ Table \* ARABIC </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>2</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
    let body = [
        caption(format!(
            "{bookmark}{}{}{}<w:bookmarkEnd w:id=\"0\"/>",
            run("Tabelle "),
            simple_field(r" SEQ Table \* ARABIC ", "1"),
            run(" My table!")
        )),
        caption(format!(
            "{}{}{}",
            run("Figure "),
            simple_field(" SEQ Figure ", "1"),
            run(" Blue.")
        )),
        // Another sequence name or a complex field keeps the label.
        caption(format!(
            "{}{}{}",
            run("Figur "),
            simple_field(" SEQ Figur ", "1"),
            run(" Red.")
        )),
        caption(format!("{}{complex}{}", run("Table "), run(": complex"))),
        // Only the first label field counts.
        caption(format!(
            "{}{}{}{}",
            run("A "),
            simple_field(" SEQ Table ", "4"),
            run(" B "),
            simple_field(" SEQ Figure ", "5"),
        )),
        format!(
            r#"<w:p><w:hyperlink w:anchor="_Ref1">{}</w:hyperlink></w:p>"#,
            run("See")
        ),
    ]
    .concat();
    let parts = Parts {
        styles: CAPTION_STYLES,
        ..Parts::default()
    };
    let anchor = Inline::span(Attr::new("_Ref1", vec!["anchor".into()], vec![]), vec![]);
    let mut labelled = vec![anchor, Inline::Space];
    labelled.extend(text("My table!"));
    assert_eq!(
        read(&body, &parts),
        [
            Block::Para(labelled),
            para("Blue."),
            para("Figur 1 Red."),
            para("Table 2: complex"),
            para("B 5"),
            Block::Para(vec![Inline::link(
                Attr::default(),
                text("See"),
                weavon_ast::Target {
                    url: "#_Ref1".into(),
                    title: weavon_ast::Text::default(),
                },
            )]),
        ]
    );
}

#[test]
fn only_a_caption_style_makes_a_table_caption() {
    let table = format!(
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid>{}</w:tbl>"#,
        table_row(None, &["a"])
    );
    let label = |style: &str| {
        format!(
            r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr>{}{}{}</w:p>"#,
            run("Table "),
            simple_field(" SEQ Table ", "1"),
            run(" Caption text.")
        )
    };
    let parts = Parts {
        styles: CAPTION_STYLES,
        ..Parts::default()
    };
    let blocks = read(&format!("{table}{}", label("BodyText")), &parts);
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[1], para("Table 1 Caption text."));
    let blocks = read(&format!("{table}{}", label("Caption")), &parts);
    let [Block::Table(table)] = blocks.as_slice() else {
        panic!("{blocks:?}");
    };
    assert_eq!(table.caption.long, [para("Caption text.")]);
}

#[test]
fn continuation_paragraph_joins_the_open_item_with_the_same_indent() {
    let numbering = r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="*"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl><w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/><w:lvlText w:val="-"/><w:pPr><w:ind w:left="1440" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#;
    let item = |level: u8, value: &str| {
        paragraph(
            &format!(r#"<w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="1"/></w:numPr>"#),
            value,
        )
    };
    let indented =
        |left: u16, value: &str| paragraph(&format!(r#"<w:ind w:left="{left}"/>"#), value);
    let parts = Parts {
        numbering,
        ..Parts::default()
    };
    let body = [
        item(0, "one"),
        item(1, "nested"),
        indented(1440, "nested sub"),
        indented(720, "back"),
        item(1, "again"),
    ]
    .concat();
    assert_eq!(
        read(&body, &parts),
        [Block::BulletList(vec![vec![
            para("one"),
            Block::BulletList(vec![vec![para("nested"), para("nested sub")]]),
            para("back"),
            Block::BulletList(vec![vec![para("again")]]),
        ]])]
    );
    // Another indent ends the list.
    let body = [item(0, "one"), item(1, "nested"), indented(1000, "other")].concat();
    assert_eq!(
        read(&body, &parts),
        [
            Block::BulletList(vec![vec![
                para("one"),
                Block::BulletList(vec![vec![para("nested")]]),
            ]]),
            Block::BlockQuote(vec![para("other")]),
        ]
    );
    // The direct indent of the item paragraph counts, not the level indent.
    let body = [
        paragraph(
            r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:ind w:left="540"/>"#,
            "item",
        ),
        indented(540, "goal"),
    ]
    .concat();
    assert_eq!(
        read(&body, &parts),
        [Block::BulletList(vec![vec![para("item"), para("goal")]])]
    );
    let list = vec![Block::BulletList(vec![
        vec![
            para("one"),
            para("sub"),
            Block::BulletList(vec![vec![para("nested"), para("nested sub")]]),
            para("back"),
        ],
        vec![para("two")],
    ])];
    assert_eq!(round_trip(list.clone(), &ReaderOptions::default()), list);
}

fn comment_end(id: &str, inner: Vec<Inline>) -> Inline {
    Inline::span(
        Attr::new(
            "",
            vec!["comment-end".into()],
            vec![("comment-id".into(), id.into())],
        ),
        inner,
    )
}

#[test]
fn adjacent_comment_ends_nest() {
    let comments: String = (1..=3)
        .map(|id| {
            format!(
                r#"<w:comment w:id="{id}" w:author="A">{}</w:comment>"#,
                paragraph("", "c")
            )
        })
        .collect();
    let start = |id: u8| format!(r#"<w:commentRangeStart w:id="{id}"/>"#);
    let end = |id: u8| {
        format!(r#"<w:commentRangeEnd w:id="{id}"/><w:r><w:commentReference w:id="{id}"/></w:r>"#)
    };
    let body = [
        format!(
            "<w:p>{}{}{}{}{}{}{}</w:p>",
            start(1),
            start(2),
            start(3),
            run("A"),
            end(1),
            end(2),
            end(3)
        ),
        format!(
            "<w:p>{}{}{}{}{}{}</w:p>",
            start(1),
            start(2),
            run("B"),
            end(1),
            run("x"),
            end(2)
        ),
    ]
    .concat();
    let parts = Parts {
        comments: &comments,
        ..Parts::default()
    };
    let mut options = ReaderOptions::default();
    options.track_changes = TrackChanges::AllChanges;
    let blocks = read_with(&docx(&body, &parts), &options);
    let ends = |block: &Block| {
        match block {
        Block::Para(inlines) => inlines
            .iter()
            .filter(|inline| {
                !matches!(inline, Inline::Span(b) if b.0.classes.as_slice() == ["comment-start"])
            })
            .cloned()
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    }
    };
    assert_eq!(
        ends(&blocks[0]),
        [
            Inline::Str("A".into()),
            comment_end("1", vec![comment_end("2", vec![comment_end("3", vec![])])]),
        ]
    );
    assert_eq!(
        ends(&blocks[1]),
        [
            Inline::Str("B".into()),
            comment_end("1", vec![]),
            Inline::Str("x".into()),
            comment_end("2", vec![]),
        ]
    );

    let comment_start = |id: &str, value: &str| {
        Inline::span(
            Attr::new(
                id,
                vec!["comment-start".into()],
                vec![("author".into(), "Mike".into())],
            ),
            text(value),
        )
    };
    let end_span =
        |id: &str, inner| Inline::span(Attr::new(id, vec!["comment-end".into()], vec![]), inner);
    let mut source = vec![
        comment_start("1", "comment"),
        Inline::Space,
        comment_start("2", "reply"),
        Inline::Space,
    ];
    source.extend(text("content "));
    source.push(end_span("1", vec![end_span("2", vec![])]));
    let blocks = round_trip(vec![Block::Para(source)], &options);
    assert_eq!(
        ends(&blocks[0]).last(),
        Some(&comment_end("1", vec![comment_end("2", vec![])]))
    );
}

#[test]
fn styles_extension_keeps_the_table_style_id() {
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableContemporary"/></w:tblPr><w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid>{}</w:tbl>"#,
        table_row(None, &["a"])
    );
    let styles = r#"<w:style w:type="table" w:styleId="TableContemporary"><w:name w:val="Table Contemporary"/></w:style>"#;
    let bytes = docx(
        &table,
        &Parts {
            styles,
            ..Parts::default()
        },
    );
    let attr = |options: &ReaderOptions| match read_with(&bytes, options).first() {
        Some(Block::Table(table)) => table.attr.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(attr(&ReaderOptions::default()), Attr::default());
    let mut options = ReaderOptions::default();
    options.extensions.enable(Extension::Styles);
    assert_eq!(
        attr(&options),
        Attr::new(
            "",
            vec![],
            vec![("custom-style".into(), "TableContemporary".into())]
        )
    );
}

#[test]
fn ordered_list_attributes_survive_the_new_list_rules() {
    let numbering = r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="3"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#;
    let item = |value: &str| {
        paragraph(
            r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#,
            value,
        )
    };
    let body = [
        item("one"),
        paragraph(r#"<w:ind w:left="720"/>"#, "more"),
        item("two"),
    ]
    .concat();
    assert_eq!(
        read(
            &body,
            &Parts {
                numbering,
                ..Parts::default()
            }
        ),
        [Block::ordered_list(
            ListAttributes {
                start: 3,
                style: weavon_ast::ListNumberStyle::Decimal,
                delim: weavon_ast::ListNumberDelim::Period,
            },
            vec![vec![para("one"), para("more")], vec![para("two")]],
        )]
    );
}

const INDENT_STYLES: &str = r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Ind"><w:name w:val="Ind"/><w:pPr><w:ind w:left="720"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Ind1000"><w:name w:val="Ind1000"/><w:pPr><w:ind w:left="1000"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Zero"><w:name w:val="Zero"/><w:pPr><w:ind w:left="0"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Huge"><w:name w:val="Huge"/><w:pPr><w:ind w:left="9223372036854775807" w:hanging="-1"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/></w:style>"#;

/// List 1 has a level indent of 720; list 2 has no level indent.
const INDENT_NUMBERING: &str = r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="*"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="*"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>"#;

fn indent_parts() -> Parts<'static> {
    Parts {
        styles: INDENT_STYLES,
        numbering: INDENT_NUMBERING,
        ..Parts::default()
    }
}

fn list_item(list: u8, properties: &str, value: &str) -> String {
    paragraph(
        &format!(r#"{properties}<w:numPr><w:ilvl w:val="0"/><w:numId w:val="{list}"/></w:numPr>"#),
        value,
    )
}

fn style(id: &str) -> String {
    format!(r#"<w:pStyle w:val="{id}"/>"#)
}

fn indent(left: i64) -> String {
    format!(r#"<w:ind w:left="{left}"/>"#)
}

#[test]
fn unmatched_extreme_list_indent_does_not_overflow() {
    let huge = r#"<w:ind w:left="9223372036854775807" w:hanging="-1"/>"#;
    let body = [
        list_item(1, "", "i"),
        paragraph(huge, "big"),
        paragraph(&style("Huge"), "styled"),
    ]
    .concat();
    assert_eq!(
        read(&body, &indent_parts()),
        [
            Block::BulletList(vec![vec![para("i")]]),
            Block::BlockQuote(vec![para("big")]),
            para("styled"),
        ]
    );
}

#[test]
fn continuation_matches_the_resolved_indent_of_the_open_item() {
    // The properties of the item, of the follow-up paragraph, and whether
    // the follow-up joins the item.
    let cases: [(u8, String, String, bool); 11] = [
        (1, String::new(), style("Ind"), true),
        (1, indent(0), indent(0), true),
        (1, indent(0), style("Zero"), true),
        (1, indent(0), style("Ind"), false),
        (
            1,
            String::new(),
            format!("{}{}", style("Ind"), indent(0)),
            false,
        ),
        (2, String::new(), String::new(), false),
        (2, String::new(), indent(0), false),
        (2, String::new(), style("Zero"), false),
        // The level indent comes before the indent of the item style.
        (1, style("Ind1000"), indent(1000), false),
        (1, style("Ind1000"), indent(720), true),
        (2, style("Ind1000"), indent(1000), true),
    ];
    for (list, item, follow_up, joins) in cases {
        let body = [list_item(list, &item, "i"), paragraph(&follow_up, "c")].concat();
        let blocks = read(&body, &indent_parts());
        let expected = if joins {
            vec![Block::BulletList(vec![vec![para("i"), para("c")]])]
        } else {
            vec![Block::BulletList(vec![vec![para("i")]])]
        };
        assert_eq!(blocks[..1], expected[..], "{item} / {follow_up}");
        assert_eq!(
            blocks.len(),
            if joins { 1 } else { 2 },
            "{item} / {follow_up}"
        );
    }
}

#[test]
fn ruled_paragraphs_keep_their_rule_on_list_drop_cap_and_caption_paths() {
    let drop_cap = r#"<w:framePr w:dropCap="drop"/>"#;
    let table = format!(
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid>{}</w:tbl>"#,
        table_row(None, &["a"])
    );
    let caption = |properties: &str, content: String| {
        format!(
            r#"<w:p><w:pPr>{}{properties}</w:pPr>{content}</w:p>"#,
            style("Caption")
        )
    };
    let label = || format!("{}{}", run("Table "), simple_field(" SEQ Table ", "1"));
    let read_caption = |body: String| match read(&body, &indent_parts()).as_slice() {
        [Block::Table(table)] => table.caption.long.clone(),
        other => panic!("{other:?}"),
    };

    // An empty ruled paragraph between items ends the list.
    let body = [
        list_item(1, "", "a"),
        format!("<w:p><w:pPr>{BORDER}</w:pPr></w:p>"),
        list_item(1, "", "b"),
    ]
    .concat();
    assert_eq!(
        read(&body, &indent_parts()),
        [
            Block::BulletList(vec![vec![para("a")]]),
            Block::HorizontalRule,
            Block::BulletList(vec![vec![para("b")]]),
        ]
    );

    // The rule of the target follows the merged paragraph; the rule of the
    // drop cap comes before it.
    let merged = |cap: &str, target: &str| {
        read(
            &[paragraph(cap, "B"), paragraph(target, "ody")].concat(),
            &indent_parts(),
        )
    };
    assert_eq!(
        merged(drop_cap, BORDER),
        [para("Body"), Block::HorizontalRule]
    );
    assert_eq!(
        merged(&format!("{drop_cap}{BORDER}"), ""),
        [Block::HorizontalRule, para("Body")]
    );
    assert_eq!(
        merged(&format!("{drop_cap}{BORDER}"), BORDER),
        [Block::HorizontalRule, para("Body"), Block::HorizontalRule]
    );
    assert_eq!(
        read(
            &[
                paragraph(&format!("{drop_cap}{BORDER}"), "B"),
                list_item(1, "", "ody")
            ]
            .concat(),
            &indent_parts()
        ),
        [
            Block::HorizontalRule,
            Block::BulletList(vec![vec![para("Body")]])
        ]
    );

    // A caption keeps its rule, before or after the table.
    let ruled = vec![para("Cap"), Block::HorizontalRule];
    assert_eq!(
        read_caption(format!("{}{table}", caption(BORDER, run("Cap")))),
        ruled
    );
    assert_eq!(
        read_caption(format!("{table}{}", caption(BORDER, run("Cap")))),
        ruled
    );
    // A caption with only a label, or with no content, is empty.
    assert_eq!(read_caption(format!("{}{table}", caption("", label()))), []);
    assert_eq!(read_caption(format!("{table}{}", caption("", label()))), []);
    assert_eq!(
        read_caption(format!("{table}{}", caption("", String::new()))),
        []
    );
    assert_eq!(
        read_caption(format!("{}{table}", caption(BORDER, label()))),
        [Block::HorizontalRule]
    );
    assert_eq!(
        read_caption(format!("{table}{}", caption(BORDER, String::new()))),
        [Block::HorizontalRule]
    );
}

fn merge_cell(value: &str, merge: &str, span: usize) -> String {
    let merge = match merge {
        "r" => r#"<w:vMerge w:val="restart"/>"#,
        "c" => "<w:vMerge/>",
        _ => "",
    };
    let span = if span > 1 {
        format!(r#"<w:gridSpan w:val="{span}"/>"#)
    } else {
        String::new()
    };
    format!(
        "<w:tc><w:tcPr>{span}{merge}</w:tcPr><w:p>{}</w:p></w:tc>",
        run(value)
    )
}

/// The text and row span of each cell of the head rows and of the body rows.
type SpanRows = Vec<Vec<(String, i64)>>;

fn row_spans(block: &Block) -> (SpanRows, SpanRows) {
    let Block::Table(table) = block else {
        panic!("{block:?}");
    };
    let rows = |rows: &[weavon_ast::Row]| {
        rows.iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|cell| {
                        (
                            weavon_core::shared::stringify_blocks(&cell.content).into_string(),
                            cell.row_span,
                        )
                    })
                    .collect()
            })
            .collect()
    };
    let body: Vec<_> = table
        .bodies
        .iter()
        .flat_map(|body| body.body.clone())
        .collect();
    (rows(&table.head.rows), rows(&body))
}

#[test]
fn vertical_merges_survive_the_header_row_order() {
    let grid = r#"<w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>"#;
    // Each row: header flag, then (text, merge, span) of each cell.
    type Spec<'a> = &'a [(bool, &'a [(&'a str, &'a str, usize)])];
    let table = |rows: Spec<'_>| {
        let rows: String = rows
            .iter()
            .map(|(header, cells)| {
                let properties = if *header {
                    "<w:trPr><w:tblHeader/></w:trPr>"
                } else {
                    ""
                };
                let cells: String = cells
                    .iter()
                    .map(|(value, merge, span)| merge_cell(value, merge, *span))
                    .collect();
                format!("<w:tr>{properties}{cells}</w:tr>")
            })
            .collect();
        row_spans(&read(&format!("<w:tbl>{grid}{rows}</w:tbl>"), &Parts::default())[0])
    };
    let cells = |values: &[(&str, i64)]| -> Vec<(String, i64)> {
        values.iter().map(|(v, s)| ((*v).to_owned(), *s)).collect()
    };

    // A continuation row stays with the header row before it.
    let (head, body) = table(&[
        (true, &[("H1", "r", 1), ("h1", "", 1)]),
        (false, &[("", "c", 1), ("x", "", 1)]),
        (true, &[("H2", "", 1), ("h2", "", 1)]),
        (false, &[("B", "", 1), ("b", "", 1)]),
    ]);
    assert_eq!(
        head,
        [
            cells(&[("H1", 2), ("h1", 1)]),
            cells(&[("x", 1)]),
            cells(&[("H2", 1), ("h2", 1)])
        ]
    );
    assert_eq!(body, [cells(&[("B", 1), ("b", 1)])]);

    // A header continuation joins the header row above it after the move.
    let (head, body) = table(&[
        (true, &[("H1", "", 1), ("h1", "", 1)]),
        (false, &[("B0", "r", 1), ("b0", "", 1)]),
        (true, &[("H2", "c", 1), ("h2", "", 1)]),
        (false, &[("B", "", 1), ("b", "", 1)]),
    ]);
    assert_eq!(head, [cells(&[("H1", 2), ("h1", 1)]), cells(&[("h2", 1)])]);
    assert_eq!(
        body,
        [cells(&[("B0", 1), ("b0", 1)]), cells(&[("B", 1), ("b", 1)])]
    );

    // A body continuation after a moved header row goes with it.
    let (head, body) = table(&[
        (true, &[("H1", "r", 1), ("h1", "", 1)]),
        (false, &[("B0", "", 1), ("b0", "", 1)]),
        (true, &[("H2", "c", 1), ("h2", "", 1)]),
        (false, &[("B", "c", 1), ("b", "", 1)]),
    ]);
    assert_eq!(
        head,
        [
            cells(&[("H1", 3), ("h1", 1)]),
            cells(&[("h2", 1)]),
            cells(&[("b", 1)])
        ]
    );
    assert_eq!(body, [cells(&[("B0", 1), ("b0", 1)])]);

    // A body continuation after a body row stays in the body.
    let (head, body) = table(&[
        (true, &[("H1", "r", 1), ("h1", "", 1)]),
        (false, &[("B0", "", 1), ("b0", "", 1)]),
        (false, &[("B1", "c", 1), ("b1", "", 1)]),
        (true, &[("H2", "", 1), ("h2", "", 1)]),
    ]);
    assert_eq!(
        head,
        [
            cells(&[("H1", 1), ("h1", 1)]),
            cells(&[("H2", 1), ("h2", 1)])
        ]
    );
    assert_eq!(body, [cells(&[("B0", 2), ("b0", 1)]), cells(&[("b1", 1)])]);

    // A continuation joins the cell above it without `w:vMerge`.
    let (_, body) = table(&[
        (false, &[("B0", "r", 1), ("b0", "", 1)]),
        (false, &[("B1", "", 1), ("b1", "", 1)]),
        (false, &[("", "c", 1), ("x", "", 1)]),
    ]);
    assert_eq!(
        body,
        [
            cells(&[("B0", 1), ("b0", 1)]),
            cells(&[("B1", 2), ("b1", 1)]),
            cells(&[("x", 1)])
        ]
    );

    // A cell that spans the column from the left ends the merge.
    let (_, body) = table(&[
        (false, &[("A", "", 1), ("B", "", 1)]),
        (false, &[("C", "", 2)]),
        (false, &[("D", "", 1), ("E", "c", 1)]),
    ]);
    assert_eq!(body[0], cells(&[("A", 1), ("B", 1)]));
    assert_eq!(body[1], cells(&[("C", 1)]));
    assert_eq!(body[2][0], ("D".to_owned(), 1));
}

#[test]
fn discarded_cells_and_columns_do_not_change_the_kept_cells() {
    let table = |widths: &[&str], rows: &[&[&str]]| {
        let grid: String = widths
            .iter()
            .map(|w| format!(r#"<w:gridCol w:w="{w}"/>"#))
            .collect();
        let rows: String = rows
            .iter()
            .map(|row| {
                let cells: String = row
                    .iter()
                    .map(|value| {
                        // `a|b` is a cell with two paragraphs.
                        let paragraphs: String = value
                            .split('|')
                            .map(|part| format!("<w:p>{}</w:p>", run(part)))
                            .collect();
                        format!("<w:tc>{paragraphs}</w:tc>")
                    })
                    .collect();
                format!("<w:tr>{cells}</w:tr>")
            })
            .collect();
        let blocks = read(
            &format!("<w:tbl><w:tblGrid>{grid}</w:tblGrid>{rows}</w:tbl>"),
            &Parts::default(),
        );
        let [Block::Table(table)] = blocks.as_slice() else {
            panic!("{blocks:?}");
        };
        table.as_ref().clone()
    };
    let widths = |table: &Table| -> Vec<Option<f64>> {
        table
            .col_specs
            .iter()
            .map(|spec| match spec.width {
                weavon_ast::ColWidth::ColWidth(w) => Some(w),
                weavon_ast::ColWidth::ColWidthDefault => None,
            })
            .collect()
    };

    // A discarded two-paragraph cell does not stop `Plain` cells.
    let kept = table(&["2000"], &[&["a", "b|c"], &["d", "e"]]);
    assert_eq!(
        kept.bodies[0].body[0].cells[0].content,
        [Block::Plain(text("a"))]
    );
    assert_eq!(widths(&kept), [Some(2000.0 / 9360.0)]);

    // The formula counts the whole grid; a zero width is the default.
    let two = 2000.0 / 9350.0;
    assert_eq!(widths(&table(&["2000", "0"], &[&["a"]])), [Some(two)]);
    assert_eq!(
        widths(&table(&["0", "2000"], &[&["a", "b"]])),
        [None, Some(two)]
    );
    assert_eq!(
        widths(&table(&["2000", "0"], &[&["a", "b"]])),
        [Some(two), None]
    );
    assert_eq!(widths(&table(&["8000", "8000"], &[&["a"]])), [Some(0.5)]);
    assert_eq!(
        widths(&table(&["2000", "-500"], &[&["a", "b"]])),
        [Some(two), Some(-500.0 / 9350.0)]
    );
    assert_eq!(
        widths(&table(&["2000", " 300"], &[&["a", "b"]])),
        [Some(two), Some(300.0 / 9350.0)]
    );
    // A width that is not an integer makes all the widths default.
    for bad in ["2000.5", "+300", "1e3", "abc", ""] {
        assert_eq!(
            widths(&table(&["2000", bad], &[&["a", "b"]])),
            [None, None],
            "{bad}"
        );
    }
}

#[test]
fn first_alternate_content_without_fallback_keeps_the_run() {
    let body = r#"<w:p><w:r><w:t>P</w:t><mc:AlternateContent><mc:Choice Requires="w16se"><w:t>C</w:t></mc:Choice></mc:AlternateContent><mc:AlternateContent><mc:Choice Requires="w16se"><w:t>D</w:t></mc:Choice><mc:Fallback><w:t>Q</w:t></mc:Fallback></mc:AlternateContent><w:t>R</w:t></w:r></w:p>"#;
    assert_eq!(read(body, &Parts::default()), [para("PR")]);

    let body = r#"<w:p><w:r><w:t>P</w:t><mc:AlternateContent><mc:Choice Requires="v"><w:t>C</w:t></mc:Choice></mc:AlternateContent><mc:AlternateContent><mc:Fallback><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>Box</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent><w:t>R</w:t></w:r></w:p>"#;
    assert_eq!(read(body, &Parts::default()), [para("PR")]);
}

#[test]
fn comment_end_nests_in_the_anchor_before_it_and_in_the_title() {
    let comments: String = (1..=2)
        .map(|id| {
            format!(
                r#"<w:comment w:id="{id}" w:author="A">{}</w:comment>"#,
                paragraph("", "c")
            )
        })
        .collect();
    let start = |id: u8| format!(r#"<w:commentRangeStart w:id="{id}"/>"#);
    let end = |id: u8| {
        format!(r#"<w:commentRangeEnd w:id="{id}"/><w:r><w:commentReference w:id="{id}"/></w:r>"#)
    };
    let bookmark = r#"<w:bookmarkStart w:id="10" w:name="bA"/><w:bookmarkEnd w:id="10"/>"#;
    let link = format!(
        r#"<w:p><w:hyperlink w:anchor="bA">{}</w:hyperlink></w:p>"#,
        run("L")
    );
    let styles = r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/></w:style>"#;
    let parts = Parts {
        styles,
        comments: &comments,
        ..Parts::default()
    };
    let mut options = ReaderOptions::default();
    options.track_changes = TrackChanges::AllChanges;
    let read_doc = |body: String| {
        crate::oracle_dump::read_docx(&docx(&body, &parts), &options, &mut Context::pure()).unwrap()
    };
    let without_starts = |inlines: &[Inline]| -> Vec<Inline> {
        inlines
            .iter()
            .filter(|inline| {
                !matches!(inline, Inline::Span(b) if b.0.classes.as_slice() == ["comment-start"])
            })
            .cloned()
            .collect()
    };
    let anchor = |inner| Inline::span(Attr::new("bA", vec!["anchor".into()], vec![]), inner);

    let doc = read_doc(format!(
        "<w:p>{}{}{bookmark}{}</w:p>{link}",
        start(1),
        run("A"),
        end(1)
    ));
    let Block::Para(inlines) = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks);
    };
    assert_eq!(
        without_starts(inlines),
        [
            Inline::Str("A".into()),
            anchor(vec![comment_end("1", vec![])])
        ]
    );

    // Other content between the anchor and the end: no nesting.
    let doc = read_doc(format!(
        "<w:p>{}{}{bookmark}{}{}</w:p>{link}",
        start(1),
        run("A"),
        run("y"),
        end(1)
    ));
    let Block::Para(inlines) = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks);
    };
    assert_eq!(
        without_starts(inlines),
        [
            Inline::Str("A".into()),
            anchor(vec![]),
            Inline::Str("y".into()),
            comment_end("1", vec![])
        ]
    );

    let doc = read_doc(format!(
        r#"<w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr>{}{}{}{}{}</w:p>{}"#,
        start(1),
        start(2),
        run("T"),
        end(1),
        end(2),
        paragraph("", "x")
    ));
    let Some(weavon_ast::MetaValue::MetaInlines(title)) = doc.meta.get("title") else {
        panic!("{:?}", doc.meta);
    };
    assert_eq!(
        without_starts(title),
        [
            Inline::Str("T".into()),
            comment_end("1", vec![comment_end("2", vec![])])
        ]
    );
}

#[test]
fn table_in_endnote_observes_document_sect_pr_page_width() {
    let body = concat!(
        r#"<w:p><w:r><w:endnoteReference w:id="1"/></w:r></w:p>"#,
        r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/>"#,
        r#"<w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:gutter="0"/>"#,
        r#"</w:sectPr>"#,
    );
    let endnotes = concat!(
        r#"<w:endnote w:id="1">"#,
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="9016"/></w:tblGrid>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"</w:tbl></w:endnote>"#,
    );
    let parts = Parts {
        endnotes,
        ..Parts::default()
    };
    let blocks = read(body, &parts);
    let [Block::Para(inlines)] = blocks.as_slice() else {
        panic!("expected single paragraph, got {blocks:?}");
    };
    let [Inline::Note(note_blocks)] = inlines.as_slice() else {
        panic!("expected single note, got {inlines:?}");
    };
    let [Block::Table(table)] = note_blocks.as_slice() else {
        panic!("expected table inside endnote, got {note_blocks:?}");
    };
    assert_eq!(
        table.col_specs[0].width,
        weavon_ast::ColWidth::ColWidth(9016.0 / (11906.0 - 1440.0 - 1440.0))
    );
}

#[test]
fn linked_footnotes_use_their_own_relations_and_keep_parent_runs() {
    let link = |label: &str, url: &str| {
        Inline::link(
            Attr::default(),
            text(label),
            weavon_ast::Target::new(url, ""),
        )
    };
    let first = vec![
        Inline::Strong(text("Before")),
        Inline::Note(vec![Block::Para(vec![link(
            "Footnote",
            "https://example.test/note",
        )])]),
        Inline::Emph(text("After")),
    ];
    let second = vec![link("Body", "https://example.test/body")];
    let blocks = vec![Block::Para(first), Block::Para(second)];
    assert_eq!(
        round_trip(blocks.clone(), &ReaderOptions::default()),
        blocks
    );
}

/// The styles of the heading and metadata tests.
const HEADING_STYLES: &str = concat!(
    r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Author"><w:name w:val="Author"/></w:style>"#,
);

/// Reads `body` with [`HEADING_STYLES`] in the compatibility mode `mode`.
fn read_in_mode(body: &str, mode: weavon_core::CompatMode) -> Pandoc {
    let parts = Parts {
        styles: HEADING_STYLES,
        ..Parts::default()
    };
    let mut context = Context::pure().with_compat(mode);
    crate::oracle_dump::read_docx(&docx(body, &parts), &ReaderOptions::default(), &mut context)
        .unwrap()
}

fn heading(id: &str, inlines: Vec<Inline>) -> Block {
    Block::header(1, Attr::new(id, vec![], vec![]), inlines)
}

#[test]
fn native_positional_tabs_keep_words_separate() {
    let bytes = docx(
        r#"<w:p><w:r><w:t>Employee</w:t><w:ptab w:alignment="right" w:relativeTo="margin" w:leader="none"/><w:t>42</w:t></w:r></w:p>
           <w:p><w:r><w:t>Department</w:t><w:tab/><w:t>Support</w:t></w:r></w:p>"#,
        &Parts::default(),
    );
    let mut context = Context::pure();
    context.set_compat_mode(weavon_core::CompatMode::Native);
    let native =
        crate::oracle_dump::read_docx(&bytes, &ReaderOptions::default(), &mut context).unwrap();
    assert_eq!(
        native.blocks,
        [para("Employee 42"), para("Department Support")]
    );
    assert_eq!(
        read_with(&bytes, &ReaderOptions::default()),
        [para("Employee42"), para("Department Support")]
    );
}

/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> keeps the edge spaces of a heading and keeps an empty
/// heading, which takes an identifier. A heading after it gets the next
/// identifier, and a link to its bookmark follows. Native mode trims the
/// edges and drops the empty heading.
#[test]
fn heading_edges_and_empty_headings_follow_pandoc_in_compat_mode() {
    let style = r#"<w:pStyle w:val="Heading1"/>"#;
    let body = [
        format!(
            "<w:p><w:pPr>{style}</w:pPr>{}<w:r><w:tab/></w:r></w:p>",
            run(" Intro")
        ),
        format!("<w:p><w:pPr>{style}</w:pPr></w:p>"),
        format!(
            r#"<w:p><w:pPr>{style}</w:pPr><w:bookmarkStart w:id="1" w:name="_s"/>{}<w:bookmarkEnd w:id="1"/></w:p>"#,
            run("Section ")
        ),
        format!(
            r#"<w:p><w:hyperlink w:anchor="_s">{}</w:hyperlink></w:p>"#,
            run("go")
        ),
    ]
    .concat();
    let link = |target: &str| {
        Block::Para(vec![Inline::link(
            Attr::default(),
            text("go"),
            weavon_ast::Target::new(target, ""),
        )])
    };
    let compat = read_in_mode(&body, weavon_core::CompatMode::Pandoc3_14);
    assert_eq!(
        compat.blocks,
        vec![
            heading(
                "intro",
                vec![Inline::Space, Inline::Str("Intro".into()), Inline::Space]
            ),
            heading("section", vec![]),
            heading(
                "section-1",
                vec![Inline::Str("Section".into()), Inline::Space]
            ),
            link("#section-1"),
        ]
    );

    let native = read_in_mode(&body, weavon_core::CompatMode::Native);
    let headings: Vec<&Block> = native
        .blocks
        .iter()
        .filter(|block| matches!(block, Block::Header(..)))
        .collect();
    assert_eq!(headings.len(), 2, "{:?}", native.blocks);
    assert_eq!(headings[0], &heading("intro", text("Intro")));
}

/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> keeps an empty heading and an empty leading metadata
/// paragraph with a bottom border, and gives no horizontal rule for them.
/// The next heading gets the identifier `section-1`. Native mode drops the
/// empty heading and gives the rule.
#[test]
fn empty_headings_with_a_bottom_border_stay_in_compat_mode() {
    let border =
        r#"<w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="auto"/></w:pBdr>"#;
    let body = [
        format!(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/>{border}</w:pPr></w:p>"#),
        paragraph(r#"<w:pStyle w:val="Heading1"/>"#, "Section"),
    ]
    .concat();
    let compat = read_in_mode(&body, weavon_core::CompatMode::Pandoc3_14);
    assert_eq!(
        compat.blocks,
        vec![
            heading("section", vec![]),
            heading("section-1", text("Section")),
        ]
    );
    let native = read_in_mode(&body, weavon_core::CompatMode::Native);
    assert_eq!(
        native.blocks,
        vec![Block::HorizontalRule, heading("section", text("Section"))]
    );

    let body = [
        format!(r#"<w:p><w:pPr><w:pStyle w:val="Title"/>{border}</w:pPr></w:p>"#),
        paragraph("", "Body"),
    ]
    .concat();
    let compat = read_in_mode(&body, weavon_core::CompatMode::Pandoc3_14);
    assert_eq!(
        compat.meta.0.get("title"),
        Some(&weavon_ast::MetaValue::MetaInlines(vec![]))
    );
    assert_eq!(compat.blocks, vec![Block::Para(text("Body"))]);
}

/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> keeps the edge spaces of the leading metadata paragraphs and
/// a metadata paragraph with only a space. Native mode trims them.
#[test]
fn leading_metadata_paragraphs_keep_their_edges_in_compat_mode() {
    let body = [
        paragraph(r#"<w:pStyle w:val="Title"/>"#, "My Title "),
        paragraph(r#"<w:pStyle w:val="Author"/>"#, " "),
        paragraph("", "Body "),
    ]
    .concat();
    let inlines = |doc: &Pandoc, key: &str| match doc.meta.0.get(key) {
        Some(weavon_ast::MetaValue::MetaInlines(inlines)) => Some(inlines.clone()),
        _ => None,
    };
    let compat = read_in_mode(&body, weavon_core::CompatMode::Pandoc3_14);
    let mut title = text("My Title");
    title.push(Inline::Space);
    assert_eq!(inlines(&compat, "title"), Some(title));
    assert_eq!(inlines(&compat, "author"), Some(vec![Inline::Space]));
    assert_eq!(
        compat.blocks,
        vec![para("Body")],
        "body paragraphs are trimmed"
    );

    let native = read_in_mode(&body, weavon_core::CompatMode::Native);
    assert_eq!(inlines(&native, "title"), Some(text("My Title")));
    assert_eq!(inlines(&native, "author"), None);
}

/// Regression: native mode kept the bookmark of a heading as an anchor span,
/// so a DOCX file of Pandoc gave `# []{#_742ac… .anchor}My Heading`, and a
/// hyperlink went to the bookmark. As in Pandoc, the anchor goes and the
/// hyperlink goes to the heading identifier. A bookmark that a `REF` field
/// uses stays, because the field instruction names it.
#[test]
fn native_headings_drop_bookmarks_that_no_field_uses() {
    let hash = "_742ac2f065067f1d1e4f73990e31bb5ea7f62c0";
    let heading_paragraph = |name: &str, id: u32, text: &str| {
        format!(
            r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="{id}" w:name="{name}"/><w:r><w:t>{text}</w:t></w:r><w:bookmarkEnd w:id="{id}"/></w:p>"#
        )
    };
    let body = [
        heading_paragraph(hash, 1, "My Heading"),
        format!(
            r#"<w:p><w:hyperlink w:anchor="{hash}"><w:r><w:t>the heading</w:t></w:r></w:hyperlink></w:p>"#
        ),
        heading_paragraph("_Ref42", 2, "Kept"),
        concat!(
            r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> REF _Ref42 \h </w:instrText></w:r>"#,
            r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Kept</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
        )
        .to_owned(),
    ]
    .concat();
    for mode in [
        weavon_core::CompatMode::Native,
        weavon_core::CompatMode::Pandoc3_14,
    ] {
        let doc = read_in_mode(&body, mode);
        assert_eq!(
            doc.blocks[0],
            heading(
                "my-heading",
                vec![
                    Inline::Str("My".into()),
                    Inline::Space,
                    Inline::Str("Heading".into())
                ]
            ),
            "{mode:?}"
        );
        let Block::Para(link) = &doc.blocks[1] else {
            panic!("{mode:?}: {:?}", doc.blocks[1])
        };
        assert!(
            matches!(&link[0], Inline::Link(b) if b.2.url == "#my-heading"),
            "{mode:?}: {link:?}"
        );
    }
    let native = read_in_mode(&body, weavon_core::CompatMode::Native);
    let Block::Header(kept) = &native.blocks[2] else {
        panic!("{:?}", native.blocks[2])
    };
    assert!(
        matches!(&kept.2[0], Inline::Span(b) if b.0.id == "_Ref42" && b.0.has_class("anchor")),
        "{:?}",
        kept.2
    );
}

#[test]
fn list_item_preserves_continuation_code_blocks_blockquotes_and_paragraphs() {
    let numbering = r#"
  <w:abstractNum w:abstractNumId="0">
    <w:lvl w:ilvl="0">
      <w:numFmt w:val="bullet"/>
      <w:lvlText w:val="•"/>
      <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>
    </w:lvl>
  </w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#;
    let body = concat!(
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>item one</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:pStyle w:val="SourceCode"/><w:ind w:left="720" w:firstLine="0"/></w:pPr><w:r><w:t>x = 1</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:pStyle w:val="SourceCode"/><w:ind w:left="720" w:firstLine="0"/></w:pPr><w:r><w:t>y = 2</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:pStyle w:val="BlockText"/><w:ind w:left="720" w:firstLine="0"/></w:pPr><w:r><w:t>quoted</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:ind w:left="720" w:firstLine="0"/></w:pPr><w:r><w:t>after</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>item two</w:t></w:r></w:p>"#,
    );
    let styles = r#"
  <w:style w:type="paragraph" w:styleId="SourceCode"><w:name w:val="Source Code"/></w:style>
  <w:style w:type="paragraph" w:styleId="BlockText"><w:name w:val="Block Text"/></w:style>"#;
    let blocks = read(
        body,
        &Parts {
            styles,
            numbering,
            ..Parts::default()
        },
    );
    assert_eq!(
        blocks,
        vec![Block::BulletList(vec![
            vec![
                Block::Para(vec![
                    Inline::Str("item".into()),
                    Inline::Space,
                    Inline::Str("one".into()),
                ]),
                Block::code_block(Attr::default(), "x = 1\ny = 2".into()),
                Block::BlockQuote(vec![Block::Para(vec![Inline::Str("quoted".into())])]),
                Block::Para(vec![Inline::Str("after".into())]),
            ],
            vec![Block::Para(vec![
                Inline::Str("item".into()),
                Inline::Space,
                Inline::Str("two".into()),
            ])],
        ])]
    );
}

#[test]
fn fast_paragraph_enforces_exact_footnote_nesting_depth_limit() {
    // Chain of 12 footnotes: fn1 -> fn2 -> ... -> fn12.
    let mut footnotes = String::new();
    for id in 1..12 {
        footnotes.push_str(&format!(
            r#"<w:footnote w:id="{id}"><w:p><w:r><w:footnoteReference w:id="{}"/></w:r></w:p></w:footnote>"#,
            id + 1
        ));
    }
    footnotes
        .push_str(r#"<w:footnote w:id="12"><w:p><w:r><w:t>leaf</w:t></w:r></w:p></w:footnote>"#);
    // Direct `<w:p>` takes the fast paragraph path; `<w:p >` takes the fallback path.
    let fast_bytes = docx(
        r#"<w:p><w:r><w:footnoteReference w:id="1"/></w:r></w:p>"#,
        &Parts {
            footnotes: &footnotes,
            ..Parts::default()
        },
    );
    let fallback_bytes = docx(
        r#"<w:p ><w:r><w:footnoteReference w:id="1"/></w:r></w:p>"#,
        &Parts {
            footnotes: &footnotes,
            ..Parts::default()
        },
    );

    let mut ctx_fast = Context::pure();
    ctx_fast.limits.max_nesting_depth = 12;
    let fast_res =
        crate::oracle_dump::read_docx(&fast_bytes, &ReaderOptions::default(), &mut ctx_fast);

    let mut ctx_fallback = Context::pure();
    ctx_fallback.limits.max_nesting_depth = 12;
    let fallback_res = crate::oracle_dump::read_docx(
        &fallback_bytes,
        &ReaderOptions::default(),
        &mut ctx_fallback,
    );

    assert!(
        fast_res.is_err(),
        "fast paragraph must reject 12 nested footnotes at depth limit 12"
    );
    assert!(
        fallback_res.is_err(),
        "fallback paragraph must reject 12 nested footnotes at depth limit 12"
    );
}

#[test]
fn native_mode_comments_match_fallback_across_notes_bailouts_and_fast_tables() {
    let comments =
        r#"<w:comment w:id="1" w:author="Ada"><w:p><w:r><w:t>note</w:t></w:r></w:p></w:comment>"#;
    let footnotes = concat!(
        r#"<w:footnote w:id="1"><w:p><w:r><w:t>simple</w:t></w:r></w:p></w:footnote>"#,
        r#"<w:footnote w:id="2"><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>complex</w:t></w:r></w:p><w:p><w:r><w:t>two</w:t></w:r></w:p></w:footnote>"#,
    );
    let parts = Parts {
        comments,
        footnotes,
        ..Parts::default()
    };
    let mut options = ReaderOptions::default();
    options.track_changes = TrackChanges::AllChanges;
    let read_native = |body: &str| {
        let mut ctx = Context::pure().with_compat(weavon_core::CompatMode::Native);
        crate::oracle_dump::read_docx(&docx(body, &parts), &options, &mut ctx)
            .unwrap()
            .blocks
    };

    // Case 1: speculative fast paragraph with complex note whose later run triggers bailout.
    let fast_bail_body = concat!(
        r#"<w:commentRangeStart w:id="1"/>"#,
        r#"<w:p><w:r><w:footnoteReference w:id="2"/></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve"> edge </w:t></w:r></w:p>"#,
        r#"<w:commentRangeEnd w:id="1"/>"#,
    );
    let fallback_bail_body = fast_bail_body.replacen("<w:p>", "<w:p >", 1);
    let fast_bail = read_native(fast_bail_body);
    let fallback_bail = read_native(&fallback_bail_body);
    assert_eq!(fast_bail, fallback_bail);
    assert!(
        weavon_ast::json::to_json(&Pandoc {
            blocks: fast_bail,
            ..Pandoc::default()
        })
        .contains("comment-start")
    );

    // Case 2: pending comment before paragraph containing a simple note.
    let fast_simple_note_body = concat!(
        r#"<w:commentRangeStart w:id="1"/>"#,
        r#"<w:p><w:r><w:footnoteReference w:id="1"/></w:r><w:r><w:t>after</w:t></w:r></w:p>"#,
        r#"<w:commentRangeEnd w:id="1"/>"#,
    );
    let fallback_simple_note_body = fast_simple_note_body.replacen("<w:p>", "<w:p >", 1);
    let fast_simple = read_native(fast_simple_note_body);
    let fallback_simple = read_native(&fallback_simple_note_body);
    assert_eq!(fast_simple, fallback_simple);
    let Block::Para(outer_inlines) = &fast_simple[0] else {
        panic!("expected paragraph, got {:?}", fast_simple[0]);
    };
    assert!(
        matches!(outer_inlines.first(), Some(Inline::Note(_))),
        "pending comment must attach inside the simple note (matching fallback), not shift onto the enclosing paragraph: {outer_inlines:?}"
    );

    // Case 3: pending comment immediately before a fast table must stay at exact same scope
    // as the fallback table (inside the first table cell, not moved to the following paragraph).
    let fast_table_body = concat!(
        r#"<w:commentRangeStart w:id="1"/>"#,
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        r#"<w:p><w:r><w:t>next</w:t></w:r></w:p>"#,
    );
    let fallback_table_body = fast_table_body.replacen("<w:tbl>", "<w:tbl >", 1);
    let fast_table = read_native(fast_table_body);
    let fallback_table = read_native(&fallback_table_body);
    assert_eq!(fast_table, fallback_table);
    assert_eq!(
        fast_table[1],
        Block::Para(vec![Inline::Str("next".into())]),
        "comment before table must not shift to the following paragraph"
    );
}

#[test]
fn deferred_heading_bookmarks_preserve_str_boundaries_and_duplicate_precedence() {
    let styles =
        r#"<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style>"#;
    let parts = Parts {
        styles,
        ..Parts::default()
    };
    let read_compat = |body: &str| {
        let mut ctx = Context::pure().with_compat(weavon_core::CompatMode::Pandoc3_14);
        crate::oracle_dump::read_docx(&docx(body, &parts), &ReaderOptions::default(), &mut ctx)
            .unwrap()
            .blocks
    };

    // 1. Bookmark between `Foo` and `Bar` must NOT merge into `Str("FooBar")`.
    let split_fast = concat!(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr>"#,
        r#"<w:r><w:t>Foo</w:t></w:r><w:bookmarkStart w:id="0" w:name="mid"/><w:bookmarkEnd w:id="0"/><w:r><w:t>Bar</w:t></w:r></w:p>"#,
    );
    let split_fallback = split_fast.replacen("<w:p>", "<w:p >", 1);
    let fast_blocks = read_compat(split_fast);
    let fallback_blocks = read_compat(&split_fallback);
    assert_eq!(fast_blocks, fallback_blocks);
    let [Block::Header(h)] = fast_blocks.as_slice() else {
        panic!("expected header, got {fast_blocks:?}");
    };
    assert_eq!(
        h.2,
        vec![Inline::Str("Foo".into()), Inline::Str("Bar".into())]
    );

    // 2. Duplicate bookmark name across fast heading (`#first`) and fallback heading (`#second`)
    // must keep document-order precedence (`#second`), matching the fallback path.
    let dup_fast = concat!(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="1" w:name="dup"/><w:r><w:t>First</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>"#,
        r#"<w:p ><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="2" w:name="dup"/><w:r><w:t>Second</w:t></w:r><w:bookmarkEnd w:id="2"/></w:p>"#,
        r#"<w:p><w:hyperlink w:anchor="dup"><w:r><w:t>go</w:t></w:r></w:hyperlink></w:p>"#,
    );
    let dup_fallback = dup_fast.replacen("<w:p>", "<w:p >", 1);
    let dup_fast_blocks = read_compat(dup_fast);
    let dup_fallback_blocks = read_compat(&dup_fallback);
    assert_eq!(dup_fast_blocks, dup_fallback_blocks);
    let Block::Para(link_inlines) = &dup_fast_blocks[2] else {
        panic!("expected link paragraph, got {:?}", dup_fast_blocks[2]);
    };
    assert!(
        matches!(link_inlines.as_slice(), [Inline::Link(b)] if b.2.url == "#second"),
        "expected duplicate bookmark link to target #second, got {link_inlines:?}"
    );
}

#[test]
fn fast_table_low_cell_budget_rejects_cleanly() {
    let mut body = String::from("<w:tbl>");
    for _ in 0..200 {
        body.push_str("<w:tr>");
        for _ in 0..10 {
            body.push_str("<w:tc><w:p><w:r><w:t>x</w:t></w:r></w:p></w:tc>");
        }
        body.push_str("</w:tr>");
    }
    body.push_str("</w:tbl>");
    let bytes = docx(&body, &Parts::default());
    let mut ctx = Context::pure();
    ctx.limits.max_table_cells = 10;
    let res = crate::oracle_dump::read_docx(&bytes, &ReaderOptions::default(), &mut ctx);
    assert!(
        res.is_err(),
        "expected budget rejection for 2000-cell table"
    );
}

#[test]
fn table_header_val_none_is_invariant_to_xml_whitespace() {
    let compact = concat!(
        r#"<w:tbl><w:tr><w:trPr><w:tblHeader w:val="none"/></w:trPr>"#,
        r#"<w:tc><w:p><w:r><w:t>H</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    let spaced = compact.replacen("<w:tbl>", "<w:tbl> ", 1);
    assert_eq!(
        read(compact, &Parts::default()),
        read(&spaced, &Parts::default())
    );
}
