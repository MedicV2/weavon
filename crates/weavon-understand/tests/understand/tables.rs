use weavon_ast::{Alignment, Block, Cell, Table};
use weavon_core::Context;
use weavon_pages::{Page, Rect};
use weavon_understand::{
    BlockKind, PageUnderstanding, TableReport, UnderstandOptions, understand_page, understand_pages,
};

use crate::common::{
    SERIF, SERIF_BOLD, block_text, context, inline_text, lines, page, rule, text, text_box, texts,
    understand,
};

const ROWS: [[&str; 3]; 3] = [
    ["Item", "Qty", "Price"],
    ["Apples", "3", "1.25"],
    ["Pears", "12", "10.50"],
];

fn cells(page: &mut Page, left: f32, right_edges: [f32; 2], baseline: f32) {
    for (index, row) in ROWS.iter().enumerate() {
        let font = if index == 0 { SERIF_BOLD } else { SERIF };
        let y = baseline + 20.0 * index as f32;
        text(page, font, 10.0, left, y, row[0]);
        for (cell, right) in row[1..].iter().zip(right_edges) {
            let width = cell.chars().count() as f32 * 5.0;
            text(page, font, 10.0, right - width, y, cell);
        }
    }
}

fn cell_texts(cells: &[Cell]) -> Vec<String> {
    cells
        .iter()
        .map(|cell| match cell.content.as_slice() {
            [Block::Plain(inlines)] => inline_text(inlines),
            other => panic!("unexpected cell content {other:?}"),
        })
        .collect()
}

fn assert_fruit_table(table: &Table) {
    let aligns: Vec<Alignment> = table.col_specs.iter().map(|spec| spec.align).collect();
    assert_eq!(
        aligns,
        [
            Alignment::AlignLeft,
            Alignment::AlignRight,
            Alignment::AlignRight
        ]
    );
    assert_eq!(table.head.rows.len(), 1);
    assert_eq!(cell_texts(&table.head.rows[0].cells), ROWS[0]);
    let body: Vec<Vec<String>> = table.bodies[0]
        .body
        .iter()
        .map(|row| cell_texts(&row.cells))
        .collect();
    assert_eq!(body, [ROWS[1], ROWS[2]]);
}

fn only_table(understood: &weavon_understand::PageUnderstanding) -> (&Table, Rect) {
    let mut tables = understood
        .blocks
        .iter()
        .filter_map(|block| match &block.block {
            Block::Table(table) => Some((&**table, block.source.bbox)),
            _ => None,
        });
    let table = tables.next().unwrap();
    assert!(tables.next().is_none());
    table
}

#[test]
fn a_ruled_grid_is_a_table_with_a_header_row_and_column_alignments() {
    let mut page = page(1);
    for y in [100.0, 120.0, 140.0, 160.0] {
        rule(&mut page, 72.0, y, 400.0, y);
    }
    for x in [72.0, 200.0, 300.0, 400.0] {
        rule(&mut page, x, 100.0, x, 160.0);
    }
    cells(&mut page, 76.0, [296.0, 396.0], 114.0);

    let understood = understand(&page, None);

    let (table, bbox) = only_table(&understood);
    assert_fruit_table(table);
    assert_eq!(bbox, Rect::new(72.0, 100.0, 400.0, 160.0).unwrap());
    assert_eq!(understood.blocks[0].source.kind, BlockKind::Table);
}

#[test]
fn aligned_cells_without_rules_are_a_table_with_its_caption() {
    let mut page = page(1);
    let before = text(
        &mut page,
        SERIF,
        10.0,
        72.0,
        80.0,
        "Prices of fruit in the market this week.",
    );
    text(
        &mut page,
        SERIF,
        10.0,
        72.0,
        100.0,
        "Table 1: Fruit prices.",
    );
    cells(&mut page, 72.0, [250.0, 350.0], 120.0);
    let after = text(
        &mut page,
        SERIF,
        10.0,
        72.0,
        180.0,
        "All prices include tax.",
    );

    let understood = understand(&page, None);

    let kinds: Vec<BlockKind> = understood
        .blocks
        .iter()
        .map(|block| block.source.kind)
        .collect();
    assert_eq!(
        kinds,
        [BlockKind::Paragraph, BlockKind::Table, BlockKind::Paragraph]
    );
    let (table, bbox) = only_table(&understood);
    assert_fruit_table(table);
    let caption: Vec<String> = table.caption.long.iter().map(block_text).collect();
    assert_eq!(caption, ["Table 1: Fruit prices."]);
    let caption_box = text_box(SERIF, 10.0, 72.0, 100.0, "Table 1: Fruit prices.");
    let last_cell = text_box(SERIF, 10.0, 350.0 - 25.0, 160.0, "10.50");
    assert_eq!(bbox, caption_box.union(last_cell).unwrap());
    assert_eq!(understood.blocks[0].source.bbox, before);
    assert_eq!(understood.blocks[2].source.bbox, after);
}

#[test]
fn two_columns_of_prose_are_columns_and_not_a_table() {
    let left = [
        "The first column of this page has prose",
        "with many words on each line, and its",
        "baselines align with the baselines of",
        "the second column, as a table row does.",
    ];
    let right = [
        "The second column also has prose with",
        "many words on each line, so the lines",
        "of the two columns are not the cells of",
        "a table with two columns and four rows.",
    ];
    let mut page = page(1);
    lines(&mut page, 54.0, 100.0, &left);
    lines(&mut page, 318.0, 100.0, &right);

    let understood = understand(&page, None);

    assert!(
        understood
            .blocks
            .iter()
            .all(|block| block.source.kind == BlockKind::Paragraph)
    );
    assert_eq!(texts(&understood), [left.join(" "), right.join(" ")]);
}

#[test]
fn two_columns_of_prose_in_short_lines_are_columns_and_not_a_table() {
    let left = ["Cold rain fell", "over the town."];
    let right = ["Dark clouds hung", "over the hills."];
    let mut page = page(1);
    lines(&mut page, 54.0, 100.0, &left);
    lines(&mut page, 318.0, 100.0, &right);

    let understood = understand(&page, None);

    assert_eq!(table_count(&page_blocks(&understood)), 0);
    assert_eq!(texts(&understood), [left.join(" "), right.join(" ")]);
}

#[test]
fn two_columns_of_short_cells_are_a_table() {
    let tables = [
        [["colour", "red"], ["size", "large"]],
        [["Apples", "3"], ["Pears", "12"]],
        [["Red wine", "a dark drink"], ["White wine", "a pale drink"]],
        [
            ["The job runs.", "It ends at noon."],
            ["The team owns it.", "It has no owner."],
        ],
    ];
    for rows in tables {
        let mut page = page(1);
        lines(&mut page, 54.0, 100.0, &rows.map(|[key, _]| key));
        lines(&mut page, 318.0, 100.0, &rows.map(|[_, value]| value));

        let understood = understand(&page, None);

        assert_eq!(table_count(&page_blocks(&understood)), 1, "{rows:?}");
    }
}

#[test]
fn a_ruled_table_box_holds_cell_text_that_crosses_the_grid_edge() {
    let mut page = page(1);
    for y in [100.0, 120.0, 140.0, 160.0] {
        rule(&mut page, 72.0, y, 400.0, y);
    }
    for x in [72.0, 200.0, 300.0, 400.0] {
        rule(&mut page, x, 100.0, x, 160.0);
    }
    cells(&mut page, 64.0, [296.0, 396.0], 114.0);

    let understood = understand(&page, None);

    let (table, bbox) = only_table(&understood);
    assert_fruit_table(table);
    assert_eq!(bbox, Rect::new(64.0, 100.0, 400.0, 160.0).unwrap());
}

fn ruled_fruit_table(page: &mut Page) {
    for y in [100.0, 120.0, 140.0, 160.0] {
        rule(page, 72.0, y, 400.0, y);
    }
    for x in [72.0, 200.0, 300.0, 400.0] {
        rule(page, x, 100.0, x, 160.0);
    }
    cells(page, 76.0, [296.0, 396.0], 114.0);
}

fn context_with_cells(max_table_cells: usize) -> Context {
    let mut context = context();
    context.limits.max_table_cells = max_table_cells;
    context
}

fn table_count(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .filter(|block| matches!(block, Block::Table(_)))
        .count()
}

fn page_blocks(understood: &PageUnderstanding) -> Vec<Block> {
    understood
        .blocks
        .iter()
        .map(|block| block.block.clone())
        .collect()
}

fn staggered_rows() -> Page {
    let mut page = page(1);
    text(&mut page, SERIF, 10.0, 72.0, 100.0, "Alpha");
    text(&mut page, SERIF, 10.0, 200.0, 100.0, "Beta");
    text(&mut page, SERIF, 10.0, 72.0, 114.0, "Gamma");
    text(&mut page, SERIF, 10.0, 330.0, 114.0, "Delta");
    page
}

#[test]
fn a_borderless_table_over_the_cell_limit_stays_text() {
    let page = staggered_rows();
    let options = UnderstandOptions::default();

    let open = understand_page(&page, None, &options, &context()).unwrap();
    let limited = understand_page(&page, None, &options, &context_with_cells(1)).unwrap();

    assert_eq!(table_count(&page_blocks(&open)), 1);
    assert_eq!(table_count(&page_blocks(&limited)), 0);
    assert_eq!(texts(&limited).join(" "), "Alpha Beta Gamma Delta");
}

#[test]
fn ruled_and_borderless_tables_of_a_page_share_the_cell_limit() {
    let mut page = page(1);
    ruled_fruit_table(&mut page);
    cells(&mut page, 72.0, [250.0, 350.0], 220.0);

    let open = understand_page(&page, None, &UnderstandOptions::default(), &context()).unwrap();
    let limited = understand_page(
        &page,
        None,
        &UnderstandOptions::default(),
        &context_with_cells(12),
    )
    .unwrap();

    assert_eq!(table_count(&page_blocks(&open)), 2);
    assert_eq!(table_count(&page_blocks(&limited)), 1);
}

#[test]
fn the_cell_limit_of_understand_pages_counts_the_tables_of_all_pages() {
    let pages: Vec<Page> = (1..=2)
        .map(|_| {
            let mut page = page(1);
            ruled_fruit_table(&mut page);
            page
        })
        .collect();

    let understood = understand_pages(
        &pages,
        None,
        &UnderstandOptions::default(),
        &context_with_cells(12),
    )
    .unwrap();

    assert_eq!(table_count(&understood.document().blocks), 1);
}

fn only_report(understood: &PageUnderstanding) -> &TableReport {
    let mut reports = understood
        .blocks
        .iter()
        .filter_map(|block| block.table.as_ref());
    let report = reports.next().unwrap();
    assert!(reports.next().is_none());
    report
}

fn boxes(edges: &[(f32, f32)], top: f32, bottom: f32) -> Vec<Rect> {
    edges
        .iter()
        .map(|&(x0, x1)| Rect::new(x0, top, x1, bottom).unwrap())
        .collect()
}

#[test]
fn the_report_of_a_ruled_table_gives_the_box_of_each_grid_column() {
    let mut page = page(1);
    ruled_fruit_table(&mut page);

    let understood = understand(&page, None);

    let report = only_report(&understood);
    assert_eq!(
        report.columns,
        boxes(
            &[(72.0, 200.0), (200.0, 300.0), (300.0, 400.0)],
            100.0,
            160.0
        )
    );
    assert_eq!((report.rows, report.header_rows), (3, 1));
    assert!(report.columns_in_order);
    let others = understood
        .blocks
        .iter()
        .filter(|block| block.source.kind != BlockKind::Table);
    assert!(others.into_iter().all(|block| block.table.is_none()));
}

#[test]
fn the_report_of_a_borderless_table_gives_the_span_of_each_text_column() {
    let mut page = page(1);
    cells(&mut page, 72.0, [250.0, 350.0], 120.0);

    let understood = understand(&page, None);

    let report = only_report(&understood);
    assert_eq!(
        report.columns,
        boxes(
            &[(72.0, 102.0), (235.0, 250.0), (325.0, 350.0)],
            112.0,
            162.0
        )
    );
    assert_eq!((report.rows, report.header_rows), (3, 1));
    assert!(report.columns_in_order);
}

#[test]
fn a_cell_whose_text_reaches_past_an_earlier_column_is_out_of_order() {
    let mut page = page(1);
    ruled_fruit_table(&mut page);
    let wide = "overflow".repeat(9);
    let cell = text(&mut page, SERIF, 10.0, 40.0, 134.0, &wide);
    assert!(cell.x0() < 76.0 && (200.0..300.0).contains(&cell.center().x()));

    let understood = understand(&page, None);

    assert!(!only_report(&understood).columns_in_order);
}
