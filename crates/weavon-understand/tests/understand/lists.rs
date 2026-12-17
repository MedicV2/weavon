use weavon_ast::{Block, ListAttributes, ListNumberDelim, ListNumberStyle};
use weavon_pages::Rect;
use weavon_understand::{BlockKind, UnderstandOptions, understand_page};

use crate::common::{SERIF, SERIF_BOLD, context, page, para, plain, text, understand};

fn item(page: &mut weavon_pages::Page, x: f32, baseline: f32, marker: &str, body: &str) -> Rect {
    let marker = text(page, SERIF, 10.0, x, baseline, marker);
    let body = text(page, SERIF, 10.0, x + 14.0, baseline, body);
    marker.union(body).unwrap()
}

#[test]
fn bullets_and_numbers_nest_by_the_indent_of_their_markers() {
    let mut page = page(1);
    let bullets = [
        item(&mut page, 72.0, 100.0, "\u{2022}", "Apples"),
        item(&mut page, 90.0, 114.0, "\u{2013}", "Green"),
        item(&mut page, 90.0, 128.0, "\u{2013}", "Red"),
        item(&mut page, 72.0, 142.0, "\u{2022}", "Pears"),
    ];
    let between = text(&mut page, SERIF, 10.0, 72.0, 166.0, "Steps follow.");
    let numbers = [
        item(&mut page, 72.0, 190.0, "1.", "First"),
        item(&mut page, 92.0, 204.0, "a.", "Alpha"),
        item(&mut page, 92.0, 218.0, "b.", "Beta"),
        item(&mut page, 72.0, 232.0, "2.", "Second"),
    ];

    let understood = understand(&page, None);

    let lower_alpha = ListAttributes {
        start: 1,
        style: ListNumberStyle::LowerAlpha,
        delim: ListNumberDelim::Period,
    };
    let decimal = ListAttributes {
        style: ListNumberStyle::Decimal,
        ..lower_alpha
    };
    let blocks: Vec<&Block> = understood.blocks.iter().map(|block| &block.block).collect();
    assert_eq!(
        blocks,
        [
            &Block::BulletList(vec![
                vec![
                    plain("Apples"),
                    Block::BulletList(vec![vec![plain("Green")], vec![plain("Red")]]),
                ],
                vec![plain("Pears")],
            ]),
            &para("Steps follow."),
            &Block::ordered_list(
                decimal,
                vec![
                    vec![
                        plain("First"),
                        Block::ordered_list(
                            lower_alpha,
                            vec![vec![plain("Alpha")], vec![plain("Beta")]]
                        ),
                    ],
                    vec![plain("Second")],
                ],
            ),
        ]
    );
    let union = |boxes: [Rect; 4]| {
        boxes
            .into_iter()
            .reduce(|a, b| a.union(b).unwrap())
            .unwrap()
    };
    let sources: Vec<(BlockKind, Rect)> = understood
        .blocks
        .iter()
        .map(|block| (block.source.kind, block.source.bbox))
        .collect();
    assert_eq!(
        sources,
        [
            (BlockKind::BulletList, union(bullets)),
            (BlockKind::Paragraph, between),
            (BlockKind::OrderedList, union(numbers)),
        ]
    );
}

#[test]
fn roman_letter_and_parenthesis_markers_read_as_their_sequence() {
    let mut page = page(1);
    lines_of(
        &mut page,
        100.0,
        &[("i.", "One"), ("ii.", "Two"), ("iii.", "Three")],
    );
    text(&mut page, SERIF, 10.0, 72.0, 150.0, "Then letters.");
    lines_of(
        &mut page,
        174.0,
        &[("h.", "Hotel"), ("i.", "India"), ("j.", "Juliet")],
    );
    text(&mut page, SERIF, 10.0, 72.0, 224.0, "Then numbers.");
    lines_of(&mut page, 248.0, &[("(1)", "Left"), ("(2)", "Right")]);

    let understood = understand(&page, None);

    let attributes = |start, style, delim| ListAttributes {
        start,
        style,
        delim,
    };
    let items = |names: &[&str]| names.iter().map(|name| vec![plain(name)]).collect();
    let blocks: Vec<&Block> = understood.blocks.iter().map(|block| &block.block).collect();
    assert_eq!(
        blocks,
        [
            &Block::ordered_list(
                attributes(1, ListNumberStyle::LowerRoman, ListNumberDelim::Period),
                items(&["One", "Two", "Three"]),
            ),
            &para("Then letters."),
            &Block::ordered_list(
                attributes(8, ListNumberStyle::LowerAlpha, ListNumberDelim::Period),
                items(&["Hotel", "India", "Juliet"]),
            ),
            &para("Then numbers."),
            &Block::ordered_list(
                attributes(1, ListNumberStyle::Decimal, ListNumberDelim::TwoParens),
                items(&["Left", "Right"]),
            ),
        ]
    );
}

fn lines_of(page: &mut weavon_pages::Page, baseline: f32, items: &[(&str, &str)]) {
    for (index, (marker, body)) in items.iter().enumerate() {
        let baseline = baseline + 14.0 * index as f32;
        let marker = text(page, SERIF, 10.0, 72.0, baseline, marker);
        text(page, SERIF, 10.0, marker.x1() + 4.0, baseline, body);
    }
}

#[test]
fn a_line_that_starts_with_a_letter_and_a_period_is_not_a_list_alone() {
    let mut page = page(1);
    text(
        &mut page,
        SERIF,
        10.0,
        72.0,
        100.0,
        "A. Smith wrote the first draft.",
    );

    let understood = understand(&page, None);

    assert_eq!(
        understood.blocks[0].block,
        para("A. Smith wrote the first draft.")
    );
}

#[test]
fn hyphen_and_star_bullets_after_a_paragraph_start_a_list() {
    let mut page = page(1);
    text(&mut page, SERIF, 10.0, 72.0, 100.0, "Bring these:");
    text(&mut page, SERIF, 10.0, 72.0, 112.0, "- a map");
    text(&mut page, SERIF, 10.0, 72.0, 124.0, "* a lamp");

    let understood = understand(&page, None);

    let blocks: Vec<&Block> = understood.blocks.iter().map(|block| &block.block).collect();
    assert_eq!(
        blocks,
        [
            &para("Bring these:"),
            &Block::BulletList(vec![vec![plain("a map")], vec![plain("a lamp")]]),
        ]
    );
}

#[test]
fn an_item_number_out_of_sequence_starts_a_new_list() {
    let mut page = page(1);
    lines_of(
        &mut page,
        100.0,
        &[("1.", "First"), ("3.", "Third"), ("4.", "Fourth")],
    );

    let understood = understand(&page, None);

    let decimal = |start| ListAttributes {
        start,
        style: ListNumberStyle::Decimal,
        delim: ListNumberDelim::Period,
    };
    let blocks: Vec<&Block> = understood.blocks.iter().map(|block| &block.block).collect();
    assert_eq!(
        blocks,
        [
            &Block::ordered_list(decimal(1), vec![vec![plain("First")]]),
            &Block::ordered_list(
                decimal(3),
                vec![vec![plain("Third")], vec![plain("Fourth")]]
            ),
        ]
    );
}

#[test]
fn a_marker_in_runs_of_other_styles_leaves_no_trace_in_the_item() {
    let mut page = page(1);
    text(&mut page, SERIF, 10.0, 72.0, 100.0, "1");
    text(&mut page, "Times-Italic", 10.0, 77.0, 100.0, ".");
    text(&mut page, SERIF, 10.0, 82.0, 100.0, " First");
    text(&mut page, SERIF_BOLD, 10.0, 72.0, 114.0, "2.");
    text(&mut page, SERIF, 10.0, 82.0, 114.0, " Second");

    let understood = understand(&page, None);

    let decimal = ListAttributes {
        start: 1,
        style: ListNumberStyle::Decimal,
        delim: ListNumberDelim::Period,
    };
    let blocks: Vec<&Block> = understood.blocks.iter().map(|block| &block.block).collect();
    assert_eq!(
        blocks,
        [&Block::ordered_list(
            decimal,
            vec![vec![plain("First")], vec![plain("Second")]]
        )]
    );
}

#[test]
fn items_below_the_depth_limit_keep_their_own_numbers() {
    let mut page = page(1);
    item(&mut page, 72.0, 100.0, "1.", "First");
    item(&mut page, 92.0, 114.0, "a.", "Alpha");
    item(&mut page, 92.0, 128.0, "b.", "Beta");
    item(&mut page, 72.0, 142.0, "2.", "Second");
    let mut context = context();
    context.limits.max_nesting_depth = 2;

    let understood = understand_page(&page, None, &UnderstandOptions::default(), &context).unwrap();

    let list = |start, style, names: &[&str]| {
        Block::ordered_list(
            ListAttributes {
                start,
                style,
                delim: ListNumberDelim::Period,
            },
            names.iter().map(|name| vec![plain(name)]).collect(),
        )
    };
    let blocks: Vec<&Block> = understood.blocks.iter().map(|block| &block.block).collect();
    assert_eq!(
        blocks,
        [
            &list(1, ListNumberStyle::Decimal, &["First"]),
            &list(1, ListNumberStyle::LowerAlpha, &["Alpha", "Beta"]),
            &list(2, ListNumberStyle::Decimal, &["Second"]),
        ]
    );
}
