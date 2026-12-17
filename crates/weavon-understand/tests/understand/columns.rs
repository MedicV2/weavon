use weavon_ast::{Block, Inline};
use weavon_pages::Page;
use weavon_understand::{
    AnalysisMode, BlockKind, UnderstandOptions, understand_page, understand_pages,
};

use crate::common::{
    SERIF, SERIF_BOLD, block_text, context, lines, page, summary_of, text, text_box, texts,
    understand, words,
};

const TITLE: &str = "Reading Order Without Tears";
const AUTHORS: &str = "Ada Example and Bo Sample";
const ABSTRACT: [&str; 3] = [
    "We read positioned pages back into a document tree. The method finds running text and columns,",
    "tables, lists and code from geometry alone, and it keeps the place of each block on its page as",
    "a box in the display space of the page.",
];
const LEFT: [&str; 5] = [
    "Pages from a typesetter keep each glyph at a",
    "fixed place, but they lose the order in which",
    "a person reads them. Two columns make this",
    "harder, because each line of the left column",
    "shares its height with a line on the right.",
];
const RIGHT_FIRST: [&str; 3] = [
    "The cut finds the gutter between the columns",
    "and reads the left column before the right",
    "one, from top to bottom.",
];
const RIGHT_SECOND: [&str; 2] = [
    "Full-width parts such as the title stay",
    "above the columns and come first.",
];

fn paper_page(number: u32) -> Page {
    let mut page = page(number);
    text(
        &mut page,
        SERIF,
        9.0,
        54.0,
        40.0,
        "Journal of Synthetic Tests",
    );
    text(&mut page, SERIF, 9.0, 550.0, 40.0, &number.to_string());
    text(&mut page, SERIF, 18.0, 184.5, 120.0, TITLE);
    text(&mut page, SERIF, 11.0, 237.25, 145.0, AUTHORS);
    text(&mut page, SERIF_BOLD, 10.0, 54.0, 175.0, "Abstract");
    lines(&mut page, 54.0, 190.0, &ABSTRACT);
    text(&mut page, SERIF_BOLD, 12.0, 54.0, 250.0, "1 Introduction");
    lines(&mut page, 54.0, 266.0, &LEFT);
    lines(&mut page, 318.0, 250.0, &RIGHT_FIRST);
    lines(&mut page, 333.0, 286.0, &RIGHT_SECOND[..1]);
    lines(&mut page, 318.0, 298.0, &RIGHT_SECOND[1..]);
    text(
        &mut page,
        SERIF,
        9.0,
        270.0,
        760.0,
        &format!("Page {number} of 4"),
    );
    page
}

fn body_texts() -> Vec<String> {
    vec![
        TITLE.to_owned(),
        AUTHORS.to_owned(),
        "Abstract".to_owned(),
        ABSTRACT.join(" "),
        "1 Introduction".to_owned(),
        LEFT.join(" "),
        RIGHT_FIRST.join(" "),
        RIGHT_SECOND.join(" "),
    ]
}

#[test]
fn a_two_column_paper_reads_spanning_parts_then_left_then_right() {
    let summary = summary_of((1..=4).map(paper_page));
    let understood = understand(&paper_page(3), Some(&summary));

    assert_eq!(understood.mode, AnalysisMode::DocumentWide);
    assert_eq!(texts(&understood), body_texts());
    let kinds: Vec<BlockKind> = understood
        .blocks
        .iter()
        .map(|block| block.source.kind)
        .collect();
    assert_eq!(
        kinds,
        [
            BlockKind::Heading { level: 1 },
            BlockKind::Paragraph,
            BlockKind::Heading { level: 4 },
            BlockKind::Paragraph,
            BlockKind::Heading { level: 3 },
            BlockKind::Paragraph,
            BlockKind::Paragraph,
            BlockKind::Paragraph,
        ]
    );
    assert_eq!(
        understood.blocks[0].source.bbox,
        text_box(SERIF, 18.0, 184.5, 120.0, TITLE)
    );
}

#[test]
fn without_a_summary_only_the_page_numbers_leave_the_margins() {
    let understood = understand(&paper_page(3), None);

    assert_eq!(understood.mode, AnalysisMode::PageLocal);
    let mut expected = vec!["Journal of Synthetic Tests".to_owned()];
    expected.extend(body_texts());
    assert_eq!(texts(&understood), expected);
}

#[test]
fn a_footnote_mark_on_a_line_across_the_header_band_edge_stays_in_its_line() {
    let mut page = page(1);
    let line = text(&mut page, SERIF, 10.0, 72.0, 100.0, "Results of the study");
    text(&mut page, SERIF, 7.0, line.x1(), 96.5, "1");

    let understood = understand(&page, None);

    let mut expected = words("Results of the study");
    expected.push(Inline::Superscript(vec![Inline::Str("1".into())]));
    assert_eq!(understood.blocks.len(), 1);
    assert_eq!(understood.blocks[0].block, Block::Para(expected));
}

#[test]
fn kept_running_text_comes_first_and_last_with_its_class() {
    let summary = summary_of((1..=4).map(paper_page));
    let mut options = UnderstandOptions::default();
    options.keep_headers_footers = true;
    let understood = understand_page(&paper_page(3), Some(&summary), &options, &context()).unwrap();

    let first = understood.blocks.first().unwrap();
    let last = understood.blocks.last().unwrap();
    assert_eq!(first.source.kind, BlockKind::RunningHeader);
    assert_eq!(block_text(&first.block), "Journal of Synthetic Tests 3");
    assert!(matches!(&first.block, Block::Div(div) if div.0.has_class("running-header")));
    assert_eq!(last.source.kind, BlockKind::RunningFooter);
    assert_eq!(block_text(&last.block), "Page 3 of 4");
    assert!(matches!(&last.block, Block::Div(div) if div.0.has_class("running-footer")));
    assert_eq!(
        last.source.bbox,
        text_box(SERIF, 9.0, 270.0, 760.0, "Page 3 of 4")
    );
    assert_eq!(understood.blocks.len(), body_texts().len() + 2);
}

#[test]
fn understand_pages_joins_the_pages_with_one_source_for_each_block() {
    let pages: Vec<Page> = (1..=4).map(paper_page).collect();
    let summary = summary_of(pages.iter().cloned());
    let understood = understand_pages(
        &pages,
        Some(&summary),
        &UnderstandOptions::default(),
        &context(),
    )
    .unwrap();

    let blocks = &understood.document().blocks;
    let per_page = body_texts().len();
    assert_eq!(blocks.len(), 4 * per_page);
    assert_eq!(understood.sources().len(), blocks.len());
    for (index, source) in understood.sources().iter().enumerate() {
        assert_eq!(source.page.get() as usize, index / per_page + 1);
    }
    assert_eq!(block_text(&blocks[per_page]), TITLE);
}

#[test]
fn three_columns_read_left_to_right() {
    let columns = [
        [
            "Each column of this page holds",
            "one paragraph of five or six",
            "words on each of its lines.",
        ],
        [
            "The second column starts at the",
            "same height as the first one",
            "and its lines share baselines.",
        ],
        [
            "The third column is the last",
            "one to read on this page of",
            "the three column layout test.",
        ],
    ];
    let mut page = page(1);
    for (column, x) in columns.iter().zip([54.0, 238.0, 422.0]) {
        lines(&mut page, x, 100.0, column);
    }

    let understood = understand(&page, None);

    let expected: Vec<String> = columns.iter().map(|column| column.join(" ")).collect();
    assert_eq!(texts(&understood), expected);
}

#[test]
fn only_a_real_roman_numeral_in_the_margin_is_a_page_number() {
    let cases = [
        ("Civil", false),
        ("Mix", false),
        ("Mild", false),
        ("Lid", false),
        ("iiii", false),
        ("i", true),
        ("iv", true),
        ("xii", true),
        ("XLII", true),
    ];
    for (word, page_number) in cases {
        let mut page = page(1);
        text(&mut page, SERIF, 9.0, 290.0, 40.0, word);
        text(&mut page, SERIF, 10.0, 72.0, 300.0, "Body text.");

        let understood = understand(&page, None);

        let kept = texts(&understood).iter().any(|text| text == word);
        assert_eq!(kept, !page_number, "{word}");
    }
}

#[test]
fn columns_with_lines_at_alternate_heights_read_one_column_at_a_time() {
    let left = [
        "Left entry one is a line of its own.",
        "Left entry two sits a line lower.",
        "Left entry three ends the column.",
    ];
    let right = [
        "Right entry one starts lower down.",
        "Right entry two shares no height.",
        "Right entry three ends the page.",
    ];
    let title = "Two Columns at Alternate Heights";
    let footer = "A full-width closing line below both columns ends the page for the reader here.";
    let mut page = page(1);
    text(&mut page, SERIF_BOLD, 14.0, 54.0, 100.0, title);
    for (index, (left, right)) in left.iter().zip(right).enumerate() {
        let baseline = 160.0 + 24.0 * index as f32;
        text(&mut page, SERIF, 10.0, 54.0, baseline, left);
        text(&mut page, SERIF, 10.0, 318.0, baseline + 12.0, right);
    }
    text(&mut page, SERIF, 10.0, 54.0, 260.0, footer);

    let understood = understand(&page, None);

    let expected: Vec<&str> = [title]
        .into_iter()
        .chain(left)
        .chain(right)
        .chain([footer])
        .collect();
    assert_eq!(texts(&understood), expected);
}

#[test]
fn a_term_above_a_deeply_indented_definition_stays_in_one_column() {
    let entries = [
        (
            "Reading order",
            [
                "The order in which a person reads the blocks of a",
                "page, from the top left to the bottom right.",
            ],
        ),
        (
            "Gutter space",
            [
                "The empty band between two columns of running",
                "text on one page of the document.",
            ],
        ),
    ];
    let mut page = page(1);
    let mut baseline = 100.0;
    let mut expected = Vec::new();
    for (term, definition) in entries {
        text(&mut page, SERIF_BOLD, 10.0, 54.0, baseline, term);
        lines(&mut page, 160.0, baseline + 12.0, &definition);
        baseline += 36.0;
        expected.extend([term.to_owned(), definition.join(" ")]);
    }

    let understood = understand(&page, None);

    assert_eq!(texts(&understood), expected);
}

#[test]
fn a_running_title_in_touching_runs_leaves_each_page() {
    let titled = |number| {
        let mut page = page(number);
        let stem = text(&mut page, SERIF, 9.0, 72.0, 40.0, "Stream");
        text(&mut page, SERIF, 9.0, stem.x1(), 40.0, "ing Report");
        text(&mut page, SERIF, 10.0, 72.0, 300.0, "Body text.");
        page
    };
    let summary = summary_of((1..=4).map(titled));

    for number in 1..=4 {
        let understood = understand(&titled(number), Some(&summary));

        assert_eq!(texts(&understood), ["Body text."], "page {number}");
    }
}
