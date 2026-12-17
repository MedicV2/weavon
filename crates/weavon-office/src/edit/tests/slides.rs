use weavon_core::locator::Part;
use weavon_core::revision::EditChange;

use super::pptx::{NOTES1, code, edit, paras, slide_ids};
use super::{
    TRANSITIONAL, changed_entries, deck, mapping, names, options, page, part, patched, shape,
    slide_part,
};
use crate::edit::{PptxEdit, edit_pptx};

const PRESENTATION_RELS: &str = "ppt/_rels/presentation.xml.rels";
const SLIDE1_RELS: &str = "ppt/slides/_rels/slide1.xml.rels";

fn duplicate(slide: u32, to: u32) -> PptxEdit {
    PptxEdit::DuplicateSlide {
        slide: Part::Page { page: page(slide) },
        to: page(to),
    }
}

fn section_ids(bytes: &[u8]) -> Vec<u32> {
    part(bytes, "ppt/presentation.xml")
        .split("<p14:sldId id=\"")
        .skip(1)
        .map(|item| item[..item.find('"').unwrap()].parse().unwrap())
        .collect()
}

fn with_rel(bytes: &[u8], rels: &str, rel: &str) -> Vec<u8> {
    let text = part(bytes, rels).replace("</Relationships>", &format!("{rel}</Relationships>"));
    patched(bytes, &[(rels, Some(&text))])
}

#[test]
fn duplicate_takes_a_free_id_after_the_largest_relationship_id() {
    let input = deck(TRANSITIONAL);
    let rels =
        part(&input, PRESENTATION_RELS).replace(r#"Id="rId5""#, r#"Id="rId18446744073709551615""#);
    let input = patched(&input, &[(PRESENTATION_RELS, Some(&rels))]);
    let outcome = edit(&input, &duplicate(1, 2));
    let output = outcome.bytes();
    assert!(part(output, PRESENTATION_RELS).contains(r#"Id="rId5""#));
    assert!(part(output, "ppt/presentation.xml").contains(r#"<p:sldId id="259" r:id="rId5"/>"#));
}

#[test]
fn duplicate_keeps_the_sections_in_the_order_of_the_slides() {
    for (to, ids) in [
        (1, [259, 256, 257, 258]),
        (2, [256, 259, 257, 258]),
        (3, [256, 257, 259, 258]),
        (4, [256, 257, 258, 259]),
    ] {
        let outcome = edit(&deck(TRANSITIONAL), &duplicate(1, to));
        assert_eq!(slide_ids(outcome.bytes()), ids, "to {to}");
        assert_eq!(section_ids(outcome.bytes()), ids, "to {to}");
    }
}

#[test]
fn a_move_to_the_same_position_keeps_every_entry() {
    let input = deck(TRANSITIONAL);
    let outcome = edit(
        &input,
        &PptxEdit::MoveSlide {
            slide: Part::Page { page: page(2) },
            to: page(2),
        },
    );
    assert!(changed_entries(&input, outcome.bytes()).is_empty());
    assert!(outcome.touched_parts().is_empty());
    assert!(outcome.receipt().moves.is_empty());
}

#[test]
fn a_target_in_single_quotes_takes_an_escaped_apostrophe() {
    let input = deck(TRANSITIONAL);
    let notes = "ppt/my'notes/notesSlide1.xml";
    let slide_rels = part(&input, SLIDE1_RELS).replace(
        r#"Target="../notesSlides/notesSlide1.xml""#,
        "Target='../my&apos;notes/notesSlide1.xml'",
    );
    let types = part(&input, "[Content_Types].xml").replace(
        "/ppt/notesSlides/notesSlide1.xml",
        "/ppt/my'notes/notesSlide1.xml",
    );
    let notes_rels = part(&input, "ppt/notesSlides/_rels/notesSlide1.xml.rels");
    let input = patched(
        &input,
        &[
            (SLIDE1_RELS, Some(&slide_rels)),
            ("[Content_Types].xml", Some(&types)),
            (notes, Some(&part(&input, NOTES1))),
            ("ppt/my'notes/_rels/notesSlide1.xml.rels", Some(&notes_rels)),
            (NOTES1, None),
            ("ppt/notesSlides/_rels/notesSlide1.xml.rels", None),
        ],
    );
    let outcome = edit(&input, &duplicate(1, 2));
    let output = outcome.bytes();
    assert!(
        part(output, "ppt/slides/_rels/slide4.xml.rels")
            .contains("Target='../my&#39;notes/notesSlide2.xml'")
    );
    assert_eq!(
        part(output, "ppt/my'notes/notesSlide2.xml"),
        part(&input, notes)
    );
}

#[test]
fn a_new_part_name_differs_from_each_name_in_any_case() {
    let input = deck(TRANSITIONAL);
    let slide3 = part(&input, "ppt/slides/slide3.xml");
    for extra in ["ppt/slides/Slide4.xml", "ppt/slides/_rels/slide4.xml.rels"] {
        let text = if extra.ends_with(".rels") {
            part(&input, "ppt/slides/_rels/slide3.xml.rels")
        } else {
            slide3.clone()
        };
        let input = patched(&input, &[(extra, Some(&text))]);
        let output = edit(&input, &duplicate(3, 4)).into_bytes();
        let left = names(&output);
        assert!(
            left.iter().any(|name| name == "ppt/slides/slide5.xml"),
            "{extra}"
        );
        assert!(
            !left.iter().any(|name| name == "ppt/slides/slide4.xml"),
            "{extra}"
        );
        assert_eq!(part(&output, extra), text);
        assert!(part(&output, PRESENTATION_RELS).contains(r#"Target="slides/slide5.xml""#));
    }
}

#[test]
fn duplicate_refuses_more_parts_that_belong_to_one_slide() {
    for (kind, target) in [
        (
            "http://schemas.microsoft.com/office/2014/relationships/chartEx",
            "../charts/chartEx1.xml",
        ),
        (
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/vmlDrawing",
            "../drawings/vmlDrawing1.vml",
        ),
        (
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/tags",
            "../tags/tag1.xml",
        ),
    ] {
        let rel = format!(r#"<Relationship Id="rId9" Type="{kind}" Target="{target}"/>"#);
        let input = with_rel(&deck(TRANSITIONAL), SLIDE1_RELS, &rel);
        assert_eq!(
            code(&input, &duplicate(1, 2)),
            "E_UNSUPPORTED_EDIT",
            "{kind}"
        );
    }
    let chart = format!(
        r#"<Relationship Id="rId9" Type="{}/chart" Target="../charts/chart1.xml"/>"#,
        TRANSITIONAL.rel
    );
    let input = with_rel(
        &deck(TRANSITIONAL),
        "ppt/notesSlides/_rels/notesSlide1.xml.rels",
        &chart,
    );
    assert_eq!(code(&input, &duplicate(1, 2)), "E_UNSUPPORTED_EDIT");
}

#[test]
fn delete_refuses_notes_that_another_part_links_to() {
    let rel = r#"<Relationship Id="rId9" Type="http://schemas.example.com/link" Target="../notesSlides/notesSlide1.xml"/>"#;
    let input = with_rel(&deck(TRANSITIONAL), "ppt/slides/_rels/slide2.xml.rels", rel);
    let delete = PptxEdit::DeleteSlide {
        slide: Part::Page { page: page(1) },
    };
    let error = edit_pptx(&input, &delete, &options()).unwrap_err();
    assert_eq!(error.code(), "E_UNSUPPORTED_EDIT");
    assert!(error.message().contains(NOTES1), "{}", error.message());
}

#[test]
fn delete_refuses_a_slide_that_a_relationship_part_in_upper_case_links_to() {
    let input = deck(TRANSITIONAL);
    let lower = "ppt/slides/_rels/slide2.xml.rels";
    let links = part(&input, lower);
    let delete = PptxEdit::DeleteSlide {
        slide: Part::Page { page: page(3) },
    };
    for name in [
        "ppt/slides/_rels/slide2.xml.RELS",
        "ppt/slides/_RELS/slide2.xml.rels",
    ] {
        let renamed = patched(&input, &[(lower, None), (name, Some(&links))]);
        let error = edit_pptx(&renamed, &delete, &options()).unwrap_err();
        assert_eq!(error.code(), "E_UNSUPPORTED_EDIT", "{name}");
        assert!(
            error.message().contains("ppt/slides/slide2.xml links to"),
            "{}",
            error.message()
        );
    }
}

const LAYOUT: &str = "ppt/slideLayouts/slideLayout1.xml";
const NEW_SLIDE: &str = "ppt/slides/slide4.xml";

fn insert(to: u32, title: &str, body: &[&str]) -> PptxEdit {
    PptxEdit::InsertSlide {
        to: page(to),
        title: title.to_owned(),
        body: body.iter().map(|line| (*line).to_owned()).collect(),
    }
}

#[test]
fn insert_slide_fills_the_placeholders_of_the_layout_of_the_slide_before() {
    let base = deck(TRANSITIONAL);
    let layout = slide_part(
        TRANSITIONAL,
        "sldLayout",
        &format!(
            "{}{}",
            shape(2, "Title 1", r#"<p:ph type="title"/>"#, "<a:p/>"),
            shape(3, "Body 2", r#"<p:ph type="body" idx="1"/>"#, "<a:p/>")
        ),
    );
    let input = patched(&base, &[(LAYOUT, Some(&layout))]);
    let outcome = edit(
        &input,
        &insert(2, "Plan & goals", &["First line", "Second line"]),
    );
    let output = outcome.bytes();
    assert_eq!(slide_ids(output), [256, 259, 257, 258]);
    assert_eq!(section_ids(output), [256, 259, 257, 258]);
    assert_eq!(
        paras(output, NEW_SLIDE),
        ["Plan & goals", "First line", "Second line"]
    );
    let slide = part(output, NEW_SLIDE);
    assert!(slide.contains(r#"<p:ph type="title"/>"#), "{slide}");
    assert!(slide.contains(r#"<p:ph type="body" idx="1"/>"#), "{slide}");
    let rels = part(output, "ppt/slides/_rels/slide4.xml.rels");
    assert!(rels.contains(r#"Target="../slideLayouts/slideLayout1.xml""#));
    assert_eq!(rels.matches("<Relationship ").count(), 1);
    assert_eq!(
        changed_entries(&input, output),
        [
            "[Content_Types].xml",
            PRESENTATION_RELS,
            "ppt/presentation.xml",
            "ppt/slides/_rels/slide4.xml.rels",
            NEW_SLIDE,
        ]
    );
    assert!(matches!(
        outcome.receipt().changes.as_slice(),
        [EditChange::Inserted { .. }]
    ));
    let moves = mapping(&outcome);
    assert!(moves.contains(&("deck.pptx#p2".into(), "deck.pptx#p3".into())));
    assert!(moves.contains(&("deck.pptx#p3/b1".into(), "deck.pptx#p4/b1".into())));
    assert!(!moves.iter().any(|(old, _)| old.starts_with("deck.pptx#p1")));
}

#[test]
fn insert_slide_writes_text_boxes_when_the_layout_has_no_placeholders() {
    let input = deck(TRANSITIONAL);
    let output = edit(&input, &insert(1, "Agenda", &["One\ntwo", "Three"])).into_bytes();
    assert_eq!(slide_ids(&output), [259, 256, 257, 258]);
    assert_eq!(paras(&output, NEW_SLIDE), ["Agenda", "One\ntwo", "Three"]);
    let slide = part(&output, NEW_SLIDE);
    assert_eq!(slide.matches(r#"txBox="1""#).count(), 2, "{slide}");
    assert!(!slide.contains("<p:ph"));
    let only_title = edit(&input, &insert(4, "End", &[])).into_bytes();
    assert_eq!(slide_ids(&only_title), [256, 257, 258, 259]);
    assert_eq!(paras(&only_title, NEW_SLIDE), ["End"]);
}

#[test]
fn insert_slide_refuses_a_bad_position_bad_text_or_a_deck_with_no_slide() {
    let input = deck(TRANSITIONAL);
    assert_eq!(code(&input, &insert(5, "Late", &[])), "E_INVALID_VALUE");
    assert_eq!(code(&input, &insert(1, "A\rB", &[])), "E_INVALID_VALUE");
    assert_eq!(
        code(&input, &insert(1, "Title", &["\u{1}"])),
        "E_INVALID_VALUE"
    );
    let mut presentation = part(&input, "ppt/presentation.xml");
    for id in [
        "256\" r:id=\"rId2",
        "257\" r:id=\"rId3",
        "258\" r:id=\"rId4",
    ] {
        presentation = presentation.replace(&format!("<p:sldId id=\"{id}\"/>"), "");
    }
    let empty = patched(&input, &[("ppt/presentation.xml", Some(&presentation))]);
    assert_eq!(code(&empty, &insert(1, "First", &[])), "E_UNSUPPORTED_EDIT");
}
