use weavon_ast::Block;
use weavon_pages::{GlyphRun, Page, PageItem, Rect, Transform2D, WritingDirection};

use crate::common::{SERIF, page, para, text, texts, understand};

fn run(page: &mut Page, direction: WritingDirection, x0: f32, x1: f32, baseline: f32, text: &str) {
    let bbox = Rect::new(x0, baseline - 8.0, x1, baseline + 2.0).unwrap();
    let mut run = GlyphRun::new(SERIF, 10.0, text, bbox);
    run.direction = direction;
    page.items.push(PageItem::GlyphRun(run));
}

#[test]
fn right_to_left_runs_read_from_the_right_edge() {
    let rtl = WritingDirection::HorizontalRtl;
    let ltr = WritingDirection::HorizontalLtr;
    let mut page = page(1);
    run(&mut page, rtl, 120.0, 150.0, 100.0, "שלום");
    run(&mut page, rtl, 84.0, 114.0, 100.0, "עולם");
    run(&mut page, rtl, 120.0, 150.0, 160.0, "שלום");
    run(&mut page, ltr, 97.0, 112.0, 160.0, "DEF");
    run(&mut page, ltr, 76.0, 91.0, 160.0, "ABC");
    run(&mut page, rtl, 40.0, 70.0, 160.0, "עולם");
    run(&mut page, ltr, 72.0, 97.0, 220.0, "Hello");
    run(&mut page, rtl, 103.0, 123.0, 220.0, "עולם");
    run(&mut page, rtl, 129.0, 149.0, 220.0, "שלום");
    run(&mut page, ltr, 155.0, 180.0, 220.0, "world");

    let understood = understand(&page, None);

    let blocks: Vec<&Block> = understood.blocks.iter().map(|block| &block.block).collect();
    assert_eq!(
        blocks,
        [
            &para("שלום עולם"),
            &para("שלום ABC DEF עולם"),
            &para("Hello שלום עולם world"),
        ]
    );
}

fn vertical(page: &mut Page, direction: WritingDirection, x: f32, y: f32, text: &str) -> Rect {
    let bbox = Rect::new(x, y, x + 10.0, y + 10.0 * text.chars().count() as f32).unwrap();
    let mut run = GlyphRun::new(SERIF, 10.0, text, bbox);
    run.direction = direction;
    page.items.push(PageItem::GlyphRun(run));
    bbox
}

#[test]
fn vertical_lines_read_top_down_and_right_to_left_in_tiers() {
    let rl = WritingDirection::VerticalRl;
    let mut page = page(1);
    let title = text(&mut page, SERIF, 10.0, 400.0, 60.0, "Title");
    let upper = [
        vertical(&mut page, rl, 500.0, 100.0, "今日は天気が"),
        vertical(&mut page, rl, 488.0, 100.0, "良いので散歩"),
        vertical(&mut page, rl, 476.0, 100.0, "に行きます。"),
    ];
    let lower = [
        vertical(&mut page, rl, 500.0, 200.0, "公園には花が"),
        vertical(&mut page, rl, 488.0, 200.0, "咲いていた。"),
    ];
    text(&mut page, SERIF, 10.0, 400.0, 400.0, "Note");

    let understood = understand(&page, None);

    assert_eq!(
        texts(&understood),
        [
            "Title",
            "今日は天気が良いので散歩に行きます。",
            "公園には花が咲いていた。",
            "Note",
        ]
    );
    let union = |boxes: &[Rect]| boxes.iter().copied().reduce(|a, b| a.union(b).unwrap());
    let sources: Vec<Rect> = understood
        .blocks
        .iter()
        .map(|block| block.source.bbox)
        .collect();
    assert_eq!(sources[0], title);
    assert_eq!(Some(sources[1]), union(&upper));
    assert_eq!(Some(sources[2]), union(&lower));
}

#[test]
fn vertical_lines_from_left_to_right_read_left_line_first() {
    let lr = WritingDirection::VerticalLr;
    let mut page = page(1);
    vertical(&mut page, lr, 100.0, 100.0, "左から");
    vertical(&mut page, lr, 112.0, 100.0, "右へ読む");

    let understood = understand(&page, None);

    assert_eq!(texts(&understood), ["左から右へ読む"]);
}

#[test]
fn a_vertical_line_keeps_slanted_glyphs_and_drops_a_leaning_line() {
    let rl = WritingDirection::VerticalRl;
    let mut page = page(1);
    vertical(&mut page, rl, 500.0, 100.0, "縦書きの行");
    vertical(&mut page, rl, 300.0, 100.0, "傾いた行");
    let slanted = Transform2D::new([1.0, 0.5, 0.0, 1.0, 0.0, 0.0]).unwrap();
    let leaning = Transform2D::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]).unwrap();
    for (item, transform) in page.items.iter_mut().zip([slanted, leaning]) {
        if let PageItem::GlyphRun(run) = item {
            run.transform = transform;
        }
    }

    let understood = understand(&page, None);

    assert_eq!(texts(&understood), ["縦書きの行"]);
}
