use weavon_ast::{Attr, Block};
use weavon_pages::Page;
use weavon_understand::{AnalysisMode, BlockKind};

use crate::common::{
    SERIF, SERIF_BOLD, lines, page, para, summary_of, text, texts, understand, words,
};

const BODY: [&str; 4] = [
    "Body text of the report is ten points high and fills",
    "most of each page, so the summary of the document",
    "gives ten points as the size of body text. A page",
    "with large text must not change that size.",
];

fn body_page(number: u32) -> Page {
    let mut page = page(number);
    lines(&mut page, 72.0, 100.0, &BODY);
    lines(&mut page, 72.0, 160.0, &BODY);
    page
}

fn quote_page(number: u32) -> Page {
    let mut page = page(number);
    text(
        &mut page,
        SERIF,
        14.0,
        72.0,
        300.0,
        "A Quiet Revolution in Layout",
    );
    text(
        &mut page,
        SERIF,
        14.0,
        72.0,
        340.0,
        "Every page keeps its own order, and the",
    );
    text(
        &mut page,
        SERIF,
        14.0,
        72.0,
        357.0,
        "reader finds it again.",
    );
    page
}

#[test]
fn a_fourteen_point_title_is_a_heading_when_the_document_body_is_ten_points() {
    let summary = summary_of([body_page(1), body_page(2), quote_page(3), body_page(4)]);

    let understood = understand(&quote_page(3), Some(&summary));

    assert_eq!(understood.mode, AnalysisMode::DocumentWide);
    assert_eq!(understood.body_font_size, Some(10.0));
    assert_eq!(
        understood.blocks[0].block,
        Block::header(2, Attr::default(), words("A Quiet Revolution in Layout"))
    );
    assert_eq!(
        understood.blocks[0].source.kind,
        BlockKind::Heading { level: 2 }
    );
    assert_eq!(
        understood.blocks[1].block,
        para("Every page keeps its own order, and the reader finds it again.")
    );
}

#[test]
fn without_a_summary_the_same_title_is_body_text_of_its_page() {
    let understood = understand(&quote_page(3), None);

    assert_eq!(understood.mode, AnalysisMode::PageLocal);
    assert_eq!(understood.body_font_size, Some(14.0));
    assert_eq!(
        understood.blocks[0].block,
        para("A Quiet Revolution in Layout")
    );
    assert_eq!(understood.blocks[0].source.kind, BlockKind::Paragraph);
}

#[test]
fn heading_levels_follow_the_size_ratio_to_body_text() {
    let mut page = page(1);
    text(&mut page, SERIF, 20.0, 72.0, 80.0, "Title of the Report");
    text(&mut page, SERIF, 14.0, 72.0, 120.0, "Main Section");
    text(&mut page, SERIF, 12.0, 72.0, 150.0, "Smaller Part");
    text(&mut page, SERIF_BOLD, 10.0, 72.0, 175.0, "Run-in Topic");
    lines(&mut page, 72.0, 192.0, &BODY);
    text(
        &mut page,
        SERIF,
        14.0,
        72.0,
        260.0,
        "A Heading That Wraps Onto",
    );
    text(&mut page, SERIF, 14.0, 72.0, 277.0, "A Second Line");
    lines(&mut page, 72.0, 300.0, &BODY);

    let understood = understand(&page, None);

    let kinds: Vec<BlockKind> = understood
        .blocks
        .iter()
        .map(|block| block.source.kind)
        .collect();
    assert_eq!(
        kinds,
        [
            BlockKind::Heading { level: 1 },
            BlockKind::Heading { level: 2 },
            BlockKind::Heading { level: 3 },
            BlockKind::Heading { level: 4 },
            BlockKind::Paragraph,
            BlockKind::Heading { level: 2 },
            BlockKind::Paragraph,
        ]
    );
    assert_eq!(
        texts(&understood)[5],
        "A Heading That Wraps Onto A Second Line"
    );
}

#[test]
fn the_headings_of_a_latex_article_get_levels_one_to_four_at_each_class_size() {
    let class_sizes = [
        (10.0, 17.28, 14.4, 12.0),
        (10.95, 17.28, 14.4, 12.0),
        (12.0, 20.74, 17.28, 14.4),
    ];
    for (body, title, section, subsection) in class_sizes {
        let mut page = page(1);
        text(&mut page, SERIF, title, 72.0, 120.0, "A Study of Layout");
        text(
            &mut page,
            SERIF_BOLD,
            section,
            72.0,
            160.0,
            "1 Introduction",
        );
        text(&mut page, SERIF_BOLD, subsection, 72.0, 190.0, "1.1 Scope");
        text(&mut page, SERIF_BOLD, body, 72.0, 220.0, "1.1.1 Limits");
        for (index, line) in BODY.iter().enumerate() {
            text(
                &mut page,
                SERIF,
                body,
                72.0,
                250.0 + 1.2 * body * index as f32,
                line,
            );
        }

        let understood = understand(&page, None);

        let kinds: Vec<BlockKind> = understood
            .blocks
            .iter()
            .map(|block| block.source.kind)
            .collect();
        assert_eq!(
            kinds,
            [
                BlockKind::Heading { level: 1 },
                BlockKind::Heading { level: 2 },
                BlockKind::Heading { level: 3 },
                BlockKind::Heading { level: 4 },
                BlockKind::Paragraph,
            ],
            "body size {body}"
        );
    }
}
