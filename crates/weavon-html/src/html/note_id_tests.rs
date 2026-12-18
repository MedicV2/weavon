use super::*;
use weavon_core::CompatMode;

fn html(blocks: Vec<Block>, native: bool, location: ReferenceLocation) -> String {
    let doc = Pandoc {
        meta: Default::default(),
        blocks,
    };
    let mut options = WriterOptions::default();
    options.native_features = native;
    options.reference_location = location;
    options.wrap_text = WrapOption::WrapNone;
    let mut context = Context::pure();
    if native {
        context.set_compat_mode(CompatMode::Native);
    }
    write(&doc, &options, &mut context, Version::Html5)
        .unwrap()
        .into_string()
}

fn ids(page: &str) -> Vec<&str> {
    page.split(" id=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .collect()
}

fn heading(id: &str, text: &str) -> Block {
    Block::header(
        1,
        Attr::new(id, Vec::new(), Vec::new()),
        vec![Inline::Str(text.into())],
    )
}

fn noted(text: &str) -> Block {
    Block::Para(vec![
        Inline::Str(text.into()),
        Inline::Note(vec![Block::Para(vec![Inline::Str("A note.".into())])]),
    ])
}

fn link_to_footnotes() -> Block {
    Block::Para(vec![Inline::link(
        Attr::default(),
        vec![Inline::Str("Notes".into())],
        Target::new("#footnotes", ""),
    )])
}

#[test]
fn native_notes_section_leaves_the_footnotes_identifier_to_the_heading() {
    let blocks = || {
        vec![
            heading("footnotes", "Footnotes"),
            noted("Claim."),
            link_to_footnotes(),
        ]
    };
    let page = html(blocks(), true, ReferenceLocation::EndOfDocument);
    assert_eq!(
        ids(&page),
        ["footnotes", "fnref1", "footnotes-1", "fn1"],
        "{page}"
    );
    for part in [
        "<h1 id=\"footnotes\">Footnotes</h1>",
        "<a href=\"#footnotes\">Notes</a>",
        "<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\" role=\"doc-noteref\">",
        "<section id=\"footnotes-1\" class=\"footnotes footnotes-end-of-document\" role=\"doc-endnotes\">",
        "<a href=\"#fnref1\" class=\"footnote-back\" role=\"doc-backlink\">",
    ] {
        assert!(page.contains(part), "{part}\n{page}");
    }

    let compat = html(blocks(), false, ReferenceLocation::EndOfDocument);
    assert_eq!(compat.matches("id=\"footnotes\"").count(), 2, "{compat}");
}

#[test]
fn the_first_notes_section_reserves_identifiers_from_later_sections() {
    let page = html(
        vec![
            heading("intro", "Intro"),
            noted("Claim."),
            heading("footnotes", "Footnotes"),
        ],
        true,
        ReferenceLocation::EndOfSection,
    );
    assert_eq!(
        ids(&page),
        ["intro", "fnref1", "footnotes-1", "fn1", "footnotes"],
        "{page}"
    );
}

#[test]
fn native_numbered_notes_sections_skip_taken_identifiers() {
    let blocks = || {
        vec![
            heading("a", "A"),
            noted("First."),
            heading("footnotes-2", "Footnotes 2"),
            noted("Second."),
        ]
    };
    let page = html(blocks(), true, ReferenceLocation::EndOfSection);
    let found = ids(&page);
    for (index, id) in found.iter().enumerate() {
        assert!(!found[..index].contains(id), "{id} twice\n{page}");
    }
    assert!(
        page.contains("<aside id=\"footnotes\" class=\"footnotes footnotes-end-of-section\""),
        "{page}"
    );
    assert!(
        page.contains("<aside id=\"footnotes-1\" class=\"footnotes footnotes-end-of-section\""),
        "{page}"
    );
    assert!(
        page.contains("<h1 id=\"footnotes-2\">Footnotes 2</h1>"),
        "{page}"
    );

    let compat = html(blocks(), false, ReferenceLocation::EndOfSection);
    assert_eq!(compat.matches("id=\"footnotes-2\"").count(), 2, "{compat}");
}

#[test]
fn native_output_without_a_collision_matches_pandoc() {
    for location in [
        ReferenceLocation::EndOfDocument,
        ReferenceLocation::EndOfSection,
        ReferenceLocation::EndOfBlock,
    ] {
        let blocks = || {
            vec![
                heading("one", "One"),
                noted("First."),
                heading("two", "Two"),
                noted("Second."),
            ]
        };
        assert_eq!(
            html(blocks(), true, location),
            html(blocks(), false, location),
            "{location:?}"
        );
    }
}
