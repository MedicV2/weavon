use super::*;
use crate::xml::{XmlLimits, XmlOptions, parse};

const NAMESPACES: &str = concat!(
    r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" "#,
    r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" "#,
    r#"xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing""#,
);

fn part(body: &str) -> String {
    format!("<root {NAMESPACES}>{body}</root>")
}

fn run_text(part: &str, dialect: Dialect) -> RunText {
    extract_run_text(part.as_bytes(), 0..part.len(), dialect).unwrap()
}

fn replace_in(
    source: &str,
    dialect: Dialect,
    old: &str,
    new: &str,
    all: bool,
) -> Result<(String, String), ReplaceError> {
    let plan = run_text(source, dialect).plan_replace(source.as_bytes(), old, new, all)?;
    let edited = String::from_utf8(plan.splices.apply(source.as_bytes()).unwrap()).unwrap();
    parse(&edited, &XmlLimits::default(), XmlOptions::default()).unwrap();
    let text = run_text(&edited, dialect).text().to_owned();
    Ok((edited, text))
}

fn replace(
    body: &str,
    dialect: Dialect,
    old: &str,
    new: &str,
    all: bool,
) -> Result<(String, String), ReplaceError> {
    let (edited, text) = replace_in(&part(body), dialect, old, new, all)?;
    let inner = edited
        .strip_prefix(&part("").replace("</root>", ""))
        .and_then(|rest| rest.strip_suffix("</root>"))
        .unwrap()
        .to_owned();
    Ok((inner, text))
}

fn word(body: &str, old: &str, new: &str) -> (String, String) {
    replace(body, Dialect::Word, old, new, false).unwrap()
}

#[test]
fn text_split_across_three_runs_is_one_match() {
    let body = concat!(
        "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Hel</w:t></w:r>",
        "<w:r><w:t>lo Wo</w:t></w:r><w:r><w:t>rld!</w:t></w:r></w:p>",
    );
    let source = part(body);
    let text = run_text(&source, Dialect::Word);
    assert_eq!(text.text(), "Hello World!");
    let slices: Vec<_> = text
        .pieces()
        .iter()
        .map(|piece| {
            (
                &source[piece.xml_bytes.clone()],
                &text.text()[piece.text.clone()],
                &source[piece.run_bytes.clone()],
            )
        })
        .collect();
    assert_eq!(
        slices,
        [
            (
                "Hel",
                "Hel",
                "<w:r><w:rPr><w:b/></w:rPr><w:t>Hel</w:t></w:r>"
            ),
            ("lo Wo", "lo Wo", "<w:r><w:t>lo Wo</w:t></w:r>"),
            ("rld!", "rld!", "<w:r><w:t>rld!</w:t></w:r>"),
        ]
    );
    assert_eq!(
        word(body, "Hello World", "Bye"),
        (
            "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Bye</w:t></w:r><w:r><w:t>!</w:t></w:r></w:p>"
                .into(),
            "Bye!".into()
        )
    );
    assert_eq!(
        word(body, "llo W", "p, w"),
        (
            concat!(
                "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Hep, w</w:t></w:r>",
                "<w:r><w:t>o</w:t></w:r><w:r><w:t>rld!</w:t></w:r></w:p>",
            )
            .into(),
            "Hep, world!".into()
        )
    );
}

#[test]
fn references_decode_and_the_bytes_around_an_edit_stay() {
    let body = "<w:p><w:r><w:t>Tom &amp; Jerry &lt;3 &#x41;&#66;&quot;&apos;</w:t></w:r></w:p>";
    assert_eq!(
        run_text(&part(body), Dialect::Word).text(),
        "Tom & Jerry <3 AB\"'"
    );
    assert_eq!(
        word(body, "& Jerry", "& <Spike>"),
        (
            "<w:p><w:r><w:t>Tom &amp; &lt;Spike&gt; &lt;3 &#x41;&#66;&quot;&apos;</w:t></w:r></w:p>"
                .into(),
            "Tom & <Spike> <3 AB\"'".into()
        )
    );
    assert_eq!(
        word(body, "AB", "ab").0,
        "<w:p><w:r><w:t>Tom &amp; Jerry &lt;3 ab&quot;&apos;</w:t></w:r></w:p>"
    );
}

#[test]
fn leading_or_trailing_spaces_get_xml_space_preserve() {
    let body = "<w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:t>World</w:t></w:r></w:p>";
    assert_eq!(
        word(body, "Hello", "Hello ").0,
        concat!(
            r#"<w:p><w:r><w:t xml:space="preserve">Hello </w:t></w:r>"#,
            "<w:r><w:t>World</w:t></w:r></w:p>",
        )
    );
    let trimmed = "<w:p><w:r><w:t>foo bar</w:t></w:r></w:p>";
    assert_eq!(
        word(trimmed, "foo", ""),
        (
            r#"<w:p><w:r><w:t xml:space="preserve"> bar</w:t></w:r></w:p>"#.into(),
            " bar".into()
        )
    );
    let default = r#"<w:p><w:r><w:t xml:space="default">a b</w:t></w:r></w:p>"#;
    assert_eq!(
        word(default, "b", "").0,
        r#"<w:p><w:r><w:t xml:space="preserve">a </w:t></w:r></w:p>"#
    );
    let preserved = r#"<w:p><w:r><w:t xml:space="preserve">a b</w:t></w:r></w:p>"#;
    assert_eq!(
        word(preserved, "a", "").0,
        r#"<w:p><w:r><w:t xml:space="preserve"> b</w:t></w:r></w:p>"#
    );
}

#[test]
fn tabs_and_breaks_are_characters_of_the_match() {
    let body = "<w:p><w:r><w:t>a</w:t><w:tab/><w:t>b</w:t><w:br/><w:t>c</w:t></w:r></w:p>";
    assert_eq!(run_text(&part(body), Dialect::Word).text(), "a\tb\nc");
    assert_eq!(
        word(body, "\tb\n", " - "),
        (
            concat!(
                "<w:p><w:r><w:t>a</w:t>",
                r#"<w:t xml:space="preserve"> - </w:t><w:t></w:t><w:t>c</w:t></w:r></w:p>"#,
            )
            .into(),
            "a - c".into()
        )
    );
    assert_eq!(
        word(body, "b\nc", "").0,
        "<w:p><w:r><w:t>a</w:t><w:tab/><w:t></w:t><w:t></w:t></w:r></w:p>"
    );
}

#[test]
fn deleted_text_and_field_instructions_are_not_text() {
    let body = concat!(
        "<w:p><w:r><w:t>keep </w:t></w:r>",
        r#"<w:del w:id="1" w:author="A"><w:r><w:delText>gone</w:delText></w:r></w:del>"#,
        r#"<w:ins w:id="2" w:author="A"><w:r><w:t>new</w:t></w:r></w:ins>"#,
        "<w:r><w:instrText> PAGE </w:instrText></w:r></w:p>",
    );
    assert_eq!(run_text(&part(body), Dialect::Word).text(), "keep new");
    for old in ["gone", "PAGE"] {
        assert_eq!(
            replace(body, Dialect::Word, old, "x", false),
            Err(ReplaceError::NoMatch)
        );
    }
    assert_eq!(
        word(body, "keep new", "kept"),
        (
            concat!(
                "<w:p><w:r><w:t>kept</w:t></w:r>",
                r#"<w:del w:id="1" w:author="A"><w:r><w:delText>gone</w:delText></w:r></w:del>"#,
                r#"<w:ins w:id="2" w:author="A"></w:ins>"#,
                "<w:r><w:instrText> PAGE </w:instrText></w:r></w:p>",
            )
            .into(),
            "kept".into()
        )
    );
}

#[test]
fn a_run_with_other_content_stays_when_its_text_goes() {
    let body = concat!(
        "<w:p><w:r><w:t>Logo</w:t><w:drawing><wp:inline/></w:drawing></w:r>",
        r#"<w:r><w:t>Note</w:t><w:footnoteReference w:id="1"/></w:r>"#,
        r#"<w:r><w:fldChar w:fldCharType="begin"/><w:t>F</w:t></w:r>"#,
        r#"<w:r><w:t>C</w:t><w:commentReference w:id="0"/></w:r>"#,
        "<w:r><w:rPr><w:i/></w:rPr><w:t>end</w:t></w:r></w:p>",
    );
    assert_eq!(
        word(body, "LogoNoteFCend", ""),
        (
            concat!(
                "<w:p><w:r><w:t></w:t><w:drawing><wp:inline/></w:drawing></w:r>",
                r#"<w:r><w:t></w:t><w:footnoteReference w:id="1"/></w:r>"#,
                r#"<w:r><w:fldChar w:fldCharType="begin"/><w:t></w:t></w:r>"#,
                r#"<w:r><w:t></w:t><w:commentReference w:id="0"/></w:r></w:p>"#,
            )
            .into(),
            String::new()
        )
    );
}

#[test]
fn one_match_is_required_unless_all_is_set() {
    let body = "<w:p><w:r><w:t>a-a</w:t></w:r><w:r><w:t>-a</w:t></w:r></w:p>";
    assert_eq!(
        replace(body, Dialect::Word, "b", "c", false),
        Err(ReplaceError::NoMatch)
    );
    assert_eq!(
        replace(body, Dialect::Word, "b", "c", true),
        Err(ReplaceError::NoMatch)
    );
    assert_eq!(
        replace(body, Dialect::Word, "a", "bb", false),
        Err(ReplaceError::ManyMatches {
            count: 3,
            offsets: vec![0, 2, 4]
        })
    );
    assert_eq!(
        replace(body, Dialect::Word, "a", "bb", true).unwrap(),
        (
            "<w:p><w:r><w:t>bb-bb</w:t></w:r><w:r><w:t>-bb</w:t></w:r></w:p>".into(),
            "bb-bb-bb".into()
        )
    );
    assert_eq!(
        replace(body, Dialect::Word, "", "x", true),
        Err(ReplaceError::EmptyOld)
    );
    assert_eq!(
        replace(body, Dialect::Word, "a", "ok\u{1}", false),
        Err(ReplaceError::InvalidChar { offset: 2 })
    );
    for new in ["x\ry", "x\r\ny"] {
        assert_eq!(
            replace(body, Dialect::Word, "-a", new, false),
            Err(ReplaceError::InvalidChar { offset: 1 })
        );
    }
}

#[test]
fn a_match_does_not_cross_a_paragraph_or_a_text_box() {
    let body = concat!(
        "<w:p><w:r><w:t>the</w:t></w:r></w:p><w:p><w:r><w:t>re</w:t></w:r></w:p>",
        "<w:p><w:r><w:t>Before</w:t></w:r><w:r><w:drawing><w:txbxContent>",
        "<w:p><w:r><w:t>Box</w:t></w:r></w:p></w:txbxContent></w:drawing></w:r>",
        "<w:r><w:t>After</w:t></w:r></w:p>",
    );
    assert_eq!(
        run_text(&part(body), Dialect::Word).text(),
        "the\nre\nBefore\nBox\nAfter"
    );
    for old in ["the\nre", "Before\nBox", "Box\nAfter", "BeforeAfter"] {
        assert_eq!(
            replace(body, Dialect::Word, old, "x", true),
            Err(ReplaceError::NoMatch),
            "{old}"
        );
    }
    assert_eq!(
        replace(body, Dialect::Word, "Box", "Crate", false)
            .unwrap()
            .1,
        "the\nre\nBefore\nCrate\nAfter"
    );
}

#[test]
fn drawingml_runs_and_breaks() {
    let body = concat!(
        r#"<a:p><a:r><a:rPr lang="en-US"/><a:t>Quarterly </a:t></a:r>"#,
        r#"<a:r><a:rPr b="1"/><a:t>Results</a:t></a:r><a:br><a:rPr/></a:br>"#,
        r#"<a:r><a:t>2025</a:t></a:r><a:fld id="1" type="slidenum"><a:t>3</a:t></a:fld></a:p>"#,
    );
    assert_eq!(
        run_text(&part(body), Dialect::Drawing).text(),
        "Quarterly Results\n2025"
    );
    assert_eq!(
        replace(body, Dialect::Drawing, "Results\n2025", "Plan", false).unwrap(),
        (
            concat!(
                r#"<a:p><a:r><a:rPr lang="en-US"/><a:t>Quarterly </a:t></a:r>"#,
                r#"<a:r><a:rPr b="1"/><a:t>Plan</a:t></a:r>"#,
                r#"<a:fld id="1" type="slidenum"><a:t>3</a:t></a:fld></a:p>"#,
            )
            .into(),
            "Quarterly Plan".into()
        )
    );
    assert_eq!(
        replace(body, Dialect::Drawing, "\n", " next ", false)
            .unwrap()
            .0,
        concat!(
            r#"<a:p><a:r><a:rPr lang="en-US"/><a:t>Quarterly </a:t></a:r>"#,
            r#"<a:r><a:rPr b="1"/><a:t>Results</a:t></a:r><a:r><a:t> next </a:t></a:r>"#,
            r#"<a:r><a:t>2025</a:t></a:r><a:fld id="1" type="slidenum"><a:t>3</a:t></a:fld></a:p>"#,
        )
    );
}

#[test]
fn text_with_markup_inside_is_written_again() {
    let body = "<w:p><w:r><w:t>ab<!-- note -->c<![CDATA[d<e]]>f</w:t></w:r></w:p>";
    assert_eq!(run_text(&part(body), Dialect::Word).text(), "abcd<ef");
    assert_eq!(
        word(body, "bc", "X"),
        (
            "<w:p><w:r><w:t>aXd&lt;ef</w:t></w:r></w:p>".into(),
            "aXd<ef".into()
        )
    );
}

#[test]
fn a_scope_limits_the_text_and_the_edits() {
    let first = "<w:p><w:r><w:t>same</w:t></w:r></w:p>";
    let source = part(&format!("{first}{first}"));
    let start = source.find(first).unwrap() + first.len();
    let scope = start..start + first.len();
    let text = extract_run_text(source.as_bytes(), scope, Dialect::Word).unwrap();
    assert_eq!(text.text(), "same");
    let plan = text
        .plan_replace(source.as_bytes(), "same", "other", false)
        .unwrap();
    let edited = plan.splices.apply(source.as_bytes()).unwrap();
    assert_eq!(
        String::from_utf8(edited).unwrap(),
        part(&format!("{first}<w:p><w:r><w:t>other</w:t></w:r></w:p>"))
    );
    let changed = source.replacen("same", "SAME", 2);
    assert_eq!(
        text.plan_replace(changed.as_bytes(), "same", "x", false),
        Err(ReplaceError::PartChanged)
    );
}

#[test]
fn a_scope_that_is_not_well_formed_is_an_error() {
    let scope_error =
        |part: &[u8], scope: Range<usize>| extract_run_text(part, scope, Dialect::Word).err();
    assert_eq!(
        scope_error(b"<w:t/>", 2..9),
        Some(RunTextError::Scope {
            scope: 2..9,
            len: 6
        })
    );
    for (part, offset) in [
        (&b"<w:p><w:r></w:p>"[..], 10),
        (b"</w:p>", 0),
        (b"<w:p><w:r>", 5),
        (b"<w:r><w:t>a&nbsp;b</w:t></w:r>", 11),
        (b"<w:r><w:t>AT&T</w:t></w:r>", 12),
        (b"<w:r><w:t>\xff</w:t></w:r>", 10),
        (b"<w:r><w:t>a\x01b</w:t></w:r>", 11),
        (b"<w:r>\x0b<w:t>a</w:t></w:r>", 5),
        (br#"<w:r><w:t xml:space="preserve" bad>a</w:t></w:r>"#, 31),
        (
            br#"<w:r><w:t xml:space="default" x="1"y="2">a</w:t></w:r>"#,
            30,
        ),
    ] {
        assert!(
            matches!(
                scope_error(part, 0..part.len()),
                Some(RunTextError::Syntax { offset: at, .. }) if at == offset
            ),
            "{:?}",
            String::from_utf8_lossy(part)
        );
    }
}

#[test]
fn an_empty_xml_space_value_becomes_preserve() {
    let body = r#"<w:p><w:r><w:t xml:space="">a b</w:t></w:r></w:p>"#;
    assert_eq!(
        word(body, "a", ""),
        (
            r#"<w:p><w:r><w:t xml:space="preserve"> b</w:t></w:r></w:p>"#.into(),
            " b".into()
        )
    );
}

#[test]
fn an_empty_text_element_adds_no_separator() {
    let a = "<w:p><w:r><w:t>a</w:t></w:r></w:p>";
    let b = "<w:p><w:r><w:t>b</w:t></w:r></w:p>";
    for (body, text) in [
        (format!("<w:p><w:r><w:t/></w:r></w:p>{a}"), "a"),
        (format!("{a}<w:p><w:r><w:t></w:t></w:r></w:p>"), "a"),
        (format!("{a}<w:p><w:r><w:t/></w:r></w:p>{b}"), "a\nb"),
    ] {
        assert_eq!(run_text(&part(&body), Dialect::Word).text(), text, "{body}");
    }
    let kept = format!("<w:p><w:r><w:t>a</w:t><w:drawing/></w:r></w:p>{b}");
    assert_eq!(
        word(&kept, "a", ""),
        (
            format!("<w:p><w:r><w:t></w:t><w:drawing/></w:r></w:p>{b}"),
            "b".into()
        )
    );
}

#[test]
fn an_edit_never_writes_a_cdata_end_in_text() {
    for (body, old, new) in [
        ("<w:p><w:r><w:t>]]X></w:t></w:r></w:p>", "X", ""),
        ("<w:p><w:r><w:t>]X></w:t></w:r></w:p>", "X", "]"),
        ("<w:p><w:r><w:t>X></w:t></w:r></w:p>", "X", "]]"),
    ] {
        let (inner, text) = word(body, old, new);
        assert!(!inner.contains("]]>"), "{inner}");
        assert_eq!(text, "]]>");
    }
}

#[test]
fn fallback_content_page_breaks_and_carriage_returns() {
    let alternate = concat!(
        "<w:p><w:r><mc:AlternateContent ",
        r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">"#,
        "<mc:Choice><w:drawing><w:txbxContent><w:p><w:r><w:t>Box</w:t></w:r></w:p>",
        "</w:txbxContent></w:drawing></mc:Choice><mc:Fallback><w:pict><w:txbxContent>",
        "<w:p><w:r><w:t>Box</w:t></w:r></w:p></w:txbxContent></w:pict></mc:Fallback>",
        "</mc:AlternateContent></w:r><w:r><w:t>After</w:t></w:r></w:p>",
    );
    assert_eq!(
        run_text(&part(alternate), Dialect::Word).text(),
        "Box\nAfter"
    );
    let (inner, text) = word(alternate, "Box", "Crate");
    assert_eq!(text, "Crate\nAfter");
    assert_eq!(inner.matches(">Box<").count(), 1);

    let slide = concat!(
        "<a:p><mc:AlternateContent ",
        r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">"#,
        "<mc:Choice><a:r><a:t>x</a:t></a:r></mc:Choice>",
        "<mc:Fallback><a:r><a:t>x</a:t></a:r></mc:Fallback></mc:AlternateContent></a:p>",
    );
    assert_eq!(run_text(&part(slide), Dialect::Drawing).text(), "x");

    let breaks = concat!(
        r#"<w:p><w:r><w:t>a</w:t><w:br w:type="page"/><w:t>b</w:t>"#,
        r#"<w:br w:type="column"/><w:t>c</w:t><w:br w:type="textWrapping"/>"#,
        "<w:t>d</w:t><w:cr/><w:t>e</w:t><w:br/><w:t>f</w:t></w:r></w:p>",
    );
    assert_eq!(
        run_text(&part(breaks), Dialect::Word).text(),
        "abc\nd\ne\nf"
    );
    assert_eq!(
        replace(breaks, Dialect::Word, "\n", " ", true).unwrap(),
        (
            concat!(
                r#"<w:p><w:r><w:t>a</w:t><w:br w:type="page"/><w:t>b</w:t>"#,
                r#"<w:br w:type="column"/><w:t>c</w:t><w:t xml:space="preserve"> </w:t>"#,
                r#"<w:t>d</w:t><w:t xml:space="preserve"> </w:t><w:t>e</w:t>"#,
                r#"<w:t xml:space="preserve"> </w:t><w:t>f</w:t></w:r></w:p>"#,
            )
            .into(),
            "abc d e f".into()
        )
    );
    assert_eq!(
        word(breaks, "abc", "x").0,
        concat!(
            r#"<w:p><w:r><w:t>x</w:t><w:br w:type="page"/><w:t></w:t>"#,
            r#"<w:br w:type="column"/><w:t></w:t><w:br w:type="textWrapping"/>"#,
            "<w:t>d</w:t><w:cr/><w:t>e</w:t><w:br/><w:t>f</w:t></w:r></w:p>",
        )
    );
}

#[test]
fn an_element_in_a_text_element_or_a_break_is_an_error() {
    for (body, dialect, nested) in [
        (
            "<w:p><w:r><w:t>a<w:r><w:t>b</w:t></w:r></w:t></w:r></w:p>",
            Dialect::Word,
            "<w:r><w:t>b",
        ),
        (
            "<w:p><w:r><w:t>a<w:p/></w:t></w:r></w:p>",
            Dialect::Word,
            "<w:p/>",
        ),
        (
            "<w:p><w:r><w:tab><w:r/></w:tab></w:r></w:p>",
            Dialect::Word,
            "<w:r/>",
        ),
        (
            "<a:p><a:r><a:t>a<a:r><a:t>b</a:t></a:r></a:t></a:r></a:p>",
            Dialect::Drawing,
            "<a:r><a:t>b",
        ),
        (
            "<a:p><a:br><a:r><a:t>b</a:t></a:r></a:br></a:p>",
            Dialect::Drawing,
            "<a:r>",
        ),
        ("<a:p><a:br><a:p/></a:br></a:p>", Dialect::Drawing, "<a:p/>"),
    ] {
        let source = part(body);
        let offset = source.find(nested).unwrap();
        assert!(
            matches!(
                extract_run_text(source.as_bytes(), 0..source.len(), dialect),
                Err(RunTextError::Syntax { offset: at, .. }) if at == offset
            ),
            "{body}"
        );
    }
    let properties =
        r#"<a:p><a:br><a:rPr lang="en-US"><a:latin typeface="X"/></a:rPr></a:br></a:p>"#;
    assert_eq!(run_text(&part(properties), Dialect::Drawing).text(), "\n");
}

#[test]
fn elements_match_by_namespace_and_new_elements_take_the_prefix_in_scope() {
    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let edit =
        |source: String, dialect, old, new| replace_in(&source, dialect, old, new, false).unwrap();
    let default = format!(
        r#"<document xmlns="{W}"><p><r><t>Hello</t></r><r><t>World</t></r></p></document>"#
    );
    assert_eq!(
        edit(default, Dialect::Word, "World", "a\tb"),
        (
            format!(
                r#"<document xmlns="{W}"><p><r><t>Hello</t></r><r><t>a</t><tab/><t>b</t></r></p></document>"#
            ),
            "Helloa\tb".into()
        )
    );
    let remapped = format!(
        r#"<ns0:document xmlns:ns0="{W}"><ns0:p><ns0:r><ns0:t>Hi</ns0:t><ns0:tab/></ns0:r></ns0:p></ns0:document>"#
    );
    assert_eq!(
        edit(remapped, Dialect::Word, "\t", "\n"),
        (
            format!(
                r#"<ns0:document xmlns:ns0="{W}"><ns0:p><ns0:r><ns0:t>Hi</ns0:t><ns0:br/></ns0:r></ns0:p></ns0:document>"#
            ),
            "Hi\n".into()
        )
    );
    let strict = r#"<w:document xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main"><w:p><w:r><w:t>Strict</w:t></w:r></w:p></w:document>"#;
    assert_eq!(run_text(strict, Dialect::Word).text(), "Strict");
    let foreign = format!(
        concat!(
            r#"<root xmlns:w="{W}"><w:p><w:r><w:t>yes</w:t></w:r>"#,
            r#"<x xmlns:w="http://example.com/other"><w:r><w:t>no</w:t></w:r></x></w:p></root>"#,
        ),
        W = W
    );
    assert_eq!(run_text(&foreign, Dialect::Word).text(), "yes");
    assert_eq!(
        replace_in(&foreign, Dialect::Word, "no", "x", false),
        Err(ReplaceError::NoMatch)
    );
    let unbound = r#"<w:document xmlns:w="http://example.com/other"><w:p><w:r><w:t>no</w:t></w:r></w:p></w:document>"#;
    assert_eq!(run_text(unbound, Dialect::Word).text(), "");

    let slide = format!(
        r#"<sld xmlns:ns1="{A}"><ns1:p><ns1:r><ns1:t>x</ns1:t></ns1:r><ns1:br/></ns1:p></sld>"#
    );
    assert_eq!(
        edit(slide, Dialect::Drawing, "\n", "y"),
        (
            format!(
                r#"<sld xmlns:ns1="{A}"><ns1:p><ns1:r><ns1:t>x</ns1:t></ns1:r><ns1:r><ns1:t>y</ns1:t></ns1:r></ns1:p></sld>"#
            ),
            "xy".into()
        )
    );
    let shadowed = format!(
        concat!(
            r#"<root xmlns:a="{A}"><a:p><x:span xmlns:x="urn:x" xmlns:a="urn:y">"#,
            r#"<b:r xmlns:b="{A}"><b:t>x</b:t></b:r></x:span></a:p></root>"#,
        ),
        A = A
    );
    assert_eq!(
        edit(shadowed, Dialect::Drawing, "x", "x\ny").0,
        format!(
            concat!(
                r#"<root xmlns:a="{A}"><a:p><x:span xmlns:x="urn:x" xmlns:a="urn:y">"#,
                r#"<b:r xmlns:b="{A}"><b:t>x</b:t></b:r><a:br xmlns:a="{A}"/>"#,
                r#"<b:r xmlns:b="{A}"><b:t>y</b:t></b:r></x:span></a:p></root>"#,
            ),
            A = A
        )
    );
}

#[test]
fn a_new_drawingml_break_declares_the_innermost_drawingml_namespace() {
    const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/main";
    let edit = |source: String| replace_in(&source, Dialect::Drawing, "x", "x\ny", false).unwrap();
    assert_eq!(
        edit(format!(
            r#"<root><a:r xmlns:a="{A}"><a:t>x</a:t></a:r></root>"#
        )),
        (
            format!(
                concat!(
                    r#"<root><a:r xmlns:a="{A}"><a:t>x</a:t></a:r><a:br xmlns:a="{A}"/>"#,
                    r#"<a:r xmlns:a="{A}"><a:t>y</a:t></a:r></root>"#,
                ),
                A = A
            ),
            "xy".into()
        )
    );
    let shadowed = format!(
        concat!(
            r#"<root xmlns:ns1="{A}"><ns1:p><x:span xmlns:x="urn:x" xmlns:ns1="urn:y">"#,
            r#"<b:r xmlns:b="{A}"><b:t>x</b:t></b:r></x:span></ns1:p></root>"#,
        ),
        A = A
    );
    assert_eq!(
        edit(shadowed),
        (
            format!(
                concat!(
                    r#"<root xmlns:ns1="{A}"><ns1:p><x:span xmlns:x="urn:x" xmlns:ns1="urn:y">"#,
                    r#"<b:r xmlns:b="{A}"><b:t>x</b:t></b:r><a:br xmlns:a="{A}"/>"#,
                    r#"<b:r xmlns:b="{A}"><b:t>y</b:t></b:r></x:span></ns1:p></root>"#,
                ),
                A = A
            ),
            "xy".into()
        )
    );
    let strict = format!(
        concat!(
            r#"<root xmlns:a="{A}"><a:p><x:span xmlns:x="urn:x" xmlns:a="urn:y">"#,
            r#"<b:r xmlns:b="{STRICT}"><b:t>x</b:t></b:r></x:span></a:p></root>"#,
        ),
        A = A,
        STRICT = STRICT
    );
    assert_eq!(
        edit(strict),
        (
            format!(
                concat!(
                    r#"<root xmlns:a="{A}"><a:p><x:span xmlns:x="urn:x" xmlns:a="urn:y">"#,
                    r#"<b:r xmlns:b="{STRICT}"><b:t>x</b:t></b:r><a:br xmlns:a="{STRICT}"/>"#,
                    r#"<b:r xmlns:b="{STRICT}"><b:t>y</b:t></b:r></x:span></a:p></root>"#,
                ),
                A = A,
                STRICT = STRICT
            ),
            "xy".into()
        )
    );
}

#[test]
fn line_ends_normalize_and_new_tabs_and_line_breaks_are_elements() {
    let crlf = "<w:p><w:r><w:t xml:space=\"preserve\">a\r\nb\rc</w:t></w:r></w:p>";
    assert_eq!(run_text(&part(crlf), Dialect::Word).text(), "a\nb\nc");
    assert_eq!(
        word(crlf, "\nb", "-"),
        (
            "<w:p><w:r><w:t xml:space=\"preserve\">a-\rc</w:t></w:r></w:p>".into(),
            "a-\nc".into()
        )
    );
    let reference = "<w:p><w:r><w:t>a&#13;b<![CDATA[c]]></w:t></w:r></w:p>";
    assert_eq!(
        word(reference, "c", "d"),
        (
            "<w:p><w:r><w:t>a&#13;bd</w:t></w:r></w:p>".into(),
            "a\rbd".into()
        )
    );

    let symbols = concat!(
        "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>a</w:t><w:tab/><w:t>b</w:t>",
        "<w:br/><w:t>c</w:t></w:r></w:p>",
    );
    assert_eq!(
        word(symbols, "a\tb\nc", "x\ty\nz"),
        (
            concat!(
                "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>x</w:t><w:tab/><w:t>y</w:t>",
                "<w:br/><w:t>z</w:t><w:t></w:t><w:t></w:t></w:r></w:p>",
            )
            .into(),
            "x\ty\nz".into()
        )
    );
    let literal = "<w:p><w:r><w:t>a\tb\nc</w:t></w:r></w:p>";
    assert_eq!(
        word(literal, "a\tb\nc", "x\ty\nz"),
        (
            "<w:p><w:r><w:t>x</w:t><w:tab/><w:t>y</w:t><w:br/><w:t>z</w:t></w:r></w:p>".into(),
            "x\ty\nz".into()
        )
    );
    assert_eq!(
        word("<w:p><w:r><w:t>c</w:t></w:r></w:p>", "c", "c\t\n d").0,
        concat!(
            "<w:p><w:r><w:t>c</w:t><w:tab/><w:br/>",
            r#"<w:t xml:space="preserve"> d</w:t></w:r></w:p>"#,
        )
    );

    let slide = concat!(
        r#"<a:p><a:r><a:rPr b="1"/><a:t>a</a:t></a:r><a:r><a:t>&#9;b</a:t></a:r>"#,
        "<a:br/><a:r><a:t>c</a:t></a:r></a:p>",
    );
    assert_eq!(
        replace(slide, Dialect::Drawing, "a\tb\nc", "x\ty\nz", false).unwrap(),
        (
            concat!(
                r#"<a:p><a:r><a:rPr b="1"/><a:t>x&#9;y</a:t></a:r><a:br/>"#,
                r#"<a:r><a:rPr b="1"/><a:t>z</a:t></a:r></a:p>"#,
            )
            .replace("&#9;", "\t"),
            "x\ty\nz".into()
        )
    );
    assert_eq!(
        replace(slide, Dialect::Drawing, "\n", "\n-\n", false).unwrap(),
        (
            concat!(
                r#"<a:p><a:r><a:rPr b="1"/><a:t>a</a:t></a:r><a:r><a:t>&#9;b</a:t></a:r>"#,
                "<a:br/><a:r><a:t>-</a:t></a:r><a:br/><a:r><a:t>c</a:t></a:r></a:p>",
            )
            .into(),
            "a\tb\n-\nc".into()
        )
    );
}

#[test]
fn a_scope_inherits_bindings_only_from_its_ancestors() {
    let paragraph =
        "<q:p><q:r><q:t>first</q:t><t>second</t></q:r><w:r><w:t>foreign</w:t></w:r></q:p>";
    let word = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let source = format!(
        r#"<root xmlns:q="{word}" xmlns:w="urn:other"><child xmlns:q="urn:other"></child><body xmlns="{word}">{paragraph}</body></root>"#
    );
    let start = source.find(paragraph).unwrap();
    let result = extract_run_text(
        source.as_bytes(),
        start..start + paragraph.len(),
        Dialect::Word,
    )
    .unwrap();
    assert_eq!(result.text(), "firstsecond");
}
