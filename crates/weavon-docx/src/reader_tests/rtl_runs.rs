use super::{Parts, docx, text};
use weavon_ast::{Attr, Block, Inline};
use weavon_core::{CompatMode, Context, ReaderOptions};

#[test]
fn right_to_left_runs_preserve_direction_and_style_overrides() {
    let parts = Parts {
        styles: r#"<w:style w:type="character" w:styleId="Hebrew"><w:rPr><w:rtl/></w:rPr></w:style>"#,
        ..Parts::default()
    };
    let run = |props: &str, value: &str| {
        format!(r#"<w:r><w:rPr>{props}</w:rPr><w:t xml:space="preserve">{value}</w:t></w:r>"#)
    };
    let rtl = "<w:rtl/>";
    let style = r#"<w:rStyle w:val="Hebrew"/>"#;
    let marked = Inline::span(
        Attr::new("", vec![], vec![("dir".into(), "rtl".into())]),
        text("שלום (12)"),
    );
    for (body, mut expected) in [
        (run(rtl, "שלום ") + &run(rtl, "(12)"), vec![marked.clone()]),
        (run(style, "שלום (12)"), vec![marked.clone()]),
        (
            run(&format!(r#"{style}<w:rtl w:val="false"/>"#), "שלום (12)"),
            text("שלום (12)"),
        ),
        (
            run(&format!("<w:b/><w:bCs/>{rtl}"), "שלום (12)"),
            vec![Inline::Strong(vec![marked.clone()])],
        ),
    ] {
        let bytes = docx(
            &format!("<w:p>{body}{}</w:p>", super::run(" confirmed")),
            &parts,
        );
        expected.push(Inline::Space);
        expected.extend(text("confirmed"));
        for mode in [CompatMode::Pandoc3_14, CompatMode::Native] {
            let mut context = Context::pure().with_compat(mode);
            let doc =
                crate::oracle_dump::read_docx(&bytes, &ReaderOptions::default(), &mut context)
                    .unwrap();
            assert_eq!(doc.blocks, [Block::Para(expected.clone())]);
        }
    }
}
