use std::collections::BTreeMap;

use weavon_core::locator::{BlockNo, Part};
use weavon_core::{BinaryReader, Context, Limits, ReaderOptions};

use super::pptx::{NOTES1, SLIDE1, code, edit, paras, set};
use super::{TRANSITIONAL, block, changed_entries, deck, page, part, patched};
use crate::edit::{FillMode, PptxEdit, TextTarget, edit_pptx, fill_pptx};
use crate::pptx::PptxReader;

const SLIDE3: &str = "ppt/slides/slide3.xml";
const EMPTY_PARAGRAPH: &str =
    r#"<a:p><a:pPr/><a:endParaRPr lang="en-US" sz="2000" dirty="0"/></a:p>"#;

fn with_slide(name: &str, from: &str, to: &str) -> Vec<u8> {
    let input = deck(TRANSITIONAL);
    let text = part(&input, name);
    assert_eq!(text.matches(from).count(), 1);
    patched(&input, &[(name, Some(&text.replace(from, to)))])
}

fn replace(page_number: u32, find: &str, with: &str, all: bool) -> PptxEdit {
    PptxEdit::ReplaceText {
        target: TextTarget::Part(Part::Page {
            page: page(page_number),
        }),
        find: find.to_owned(),
        replace: with.to_owned(),
        all,
    }
}

fn body_paragraph(paragraph: u32, text: &str) -> PptxEdit {
    PptxEdit::SetText {
        target: TextTarget::Shape {
            slide: page(1),
            shape: 3,
            paragraph: BlockNo::new(paragraph),
            notes: false,
        },
        text: text.to_owned(),
    }
}

fn read(bytes: &[u8]) -> String {
    let doc = PptxReader
        .read(bytes, &ReaderOptions::default(), &mut Context::pure())
        .unwrap();
    format!("{doc:?}")
}

#[test]
fn an_edit_changes_only_the_parts_whose_text_changes() {
    let input = deck(TRANSITIONAL);
    let outcome = edit(&input, &replace(1, "Quarterly", "Annual", false));
    assert_eq!(changed_entries(&input, outcome.bytes()), [SLIDE1]);
    assert_eq!(outcome.touched_parts(), [SLIDE1]);

    let same = edit(&input, &set(block(1, 1), "Quarterly Report"));
    assert!(changed_entries(&input, same.bytes()).is_empty());
    assert!(same.touched_parts().is_empty());
}

#[test]
fn set_text_removes_the_fields_of_the_paragraph() {
    let field = r#"<a:fld id="{B6F15528-21DE-4FAA-801E-634DDDAF4B2B}" type="slidenum"><a:rPr lang="en-US"/><a:t>FIELD7</a:t></a:fld>"#;
    let input = with_slide(
        SLIDE3,
        "<a:t>Third slide</a:t></a:r>",
        &format!("<a:t>Third slide</a:t></a:r>{field}"),
    );
    assert!(read(&input).contains("FIELD7"));
    let outcome = edit(&input, &set(block(3, 1), "Renamed"));
    let output = outcome.bytes();
    assert!(!part(output, SLIDE3).contains("a:fld"));
    assert_eq!(paras(output, SLIDE3), ["Renamed"]);
    let text = read(output);
    assert!(text.contains("Renamed"), "{text}");
    assert!(!text.contains("FIELD7"), "{text}");
}

#[test]
fn set_text_in_an_empty_paragraph_takes_its_run_properties() {
    let spaced = with_slide(
        SLIDE1,
        EMPTY_PARAGRAPH,
        r#"<a:p><a:pPr/><a:endParaRPr lang="en-US" sz="2000"><a:latin typeface="Arial"/></a:endParaRPr ></a:p>"#,
    );
    let output = edit(&spaced, &body_paragraph(2, "Filled")).into_bytes();
    assert_eq!(paras(&output, SLIDE1)[2], "Filled");
    assert!(part(&output, SLIDE1).contains(
        r#"<a:r><a:rPr lang="en-US" sz="2000"><a:latin typeface="Arial"/></a:rPr><a:t>Filled</a:t></a:r><a:endParaRPr"#
    ));

    let empty_run = with_slide(
        SLIDE1,
        EMPTY_PARAGRAPH,
        r#"<a:p><a:r><a:rPr lang="en-US" b="1"/><a:t/></a:r></a:p>"#,
    );
    let output = edit(&empty_run, &body_paragraph(2, "Filled")).into_bytes();
    assert_eq!(paras(&output, SLIDE1)[2], "Filled");
    assert!(
        part(&output, SLIDE1)
            .contains(r#"<a:p><a:r><a:rPr lang="en-US" b="1"/><a:t>Filled</a:t></a:r></a:p>"#)
    );
}

#[test]
fn text_that_grows_past_the_limits_is_refused_before_it_is_built() {
    let many = "{{name}}".repeat(16 << 10);
    let input = with_slide(SLIDE3, "Third slide", &many);
    let values = BTreeMap::from([("name".to_owned(), "x".repeat(1 << 20))]);
    let error = fill_pptx(&input, &values, FillMode::Strict, &super::options()).unwrap_err();
    assert_eq!(error.code(), "E_LIMIT");

    let letters = with_slide(SLIDE3, "Third slide", &"a".repeat(16 << 10));
    let wide = replace(3, "a", &"b".repeat(1 << 20), true);
    assert_eq!(code(&letters, &wide), "E_LIMIT");
    let long = set(block(3, 1), &"c".repeat(2 << 20));
    let limits = weavon_core::Limits {
        max_output_size: 1 << 20,
        ..weavon_core::Limits::default()
    };
    let error = edit_pptx(&input, &long, &super::options().with_limits(limits)).unwrap_err();
    assert_eq!(error.code(), "E_LIMIT");
}

#[test]
fn replace_text_counts_only_the_paragraphs_that_it_changes() {
    let input = deck(TRANSITIONAL);
    let slide = part(&input, SLIDE1).replace("Total: {{ amount }}", &"s".repeat(10_000));
    let notes = part(&input, NOTES1).replace("Speaker notes for {{name}}", &"n".repeat(10_000));
    let input = patched(&input, &[(SLIDE1, Some(&slide)), (NOTES1, Some(&notes))]);
    let limits = Limits {
        max_resource_size: 15_000,
        ..Limits::default()
    };
    for with in ["Annual", "Half-year"] {
        let edit = replace(1, "Quarterly", with, false);
        let outcome = edit_pptx(&input, &edit, &super::options().with_limits(limits)).unwrap();
        assert_eq!(paras(outcome.bytes(), SLIDE1)[0], format!("{with} Report"));
    }
}

#[test]
fn replacement_uses_the_drawing_namespace_of_the_slide() {
    let base = deck(TRANSITIONAL);
    for (binding, prefix) in [("xmlns:d", "d:"), ("xmlns", "")] {
        let slide = part(&base, SLIDE1)
            .replace("xmlns:a=", &format!("{binding}="))
            .replace("a:", prefix);
        let input = patched(&base, &[(SLIDE1, Some(&slide))]);
        let output = edit(&input, &replace(1, "Quarterly", "Annual", false));
        assert_eq!(
            part(output.bytes(), SLIDE1),
            slide.replace("Quarterly", "Annual")
        );
    }
}
