use weavon_core::{CancelToken, Context, Error, PureHost};
use weavon_pages::{
    Color, GlyphRun, Page, PageBoxes, PageItem, PageNumber, PathOp, Point, Rect, Stroke, VectorPath,
};

use crate::UnderstandOptions;
use crate::flow::{self, PageFacts};
use crate::inlines::Lexicon;
use crate::layout::Element;
use crate::{margins, runs, segments, tables};

fn page() -> Page {
    let media = Rect::new(0.0, 0.0, 612.0, 792.0).unwrap();
    Page::new(PageNumber::FIRST, PageBoxes::new(media))
}

fn text(page: &mut Page, x: f32, y: f32, text: &str) {
    let width = 5.0 * text.chars().count() as f32;
    let bbox = Rect::new(x, y, x + width, y + 10.0).unwrap();
    page.items
        .push(PageItem::GlyphRun(GlyphRun::new("Times", 10.0, text, bbox)));
}

fn rule(page: &mut Page, from: (f32, f32), to: (f32, f32)) {
    let ops = vec![
        PathOp::MoveTo {
            to: Point::new(from.0, from.1).unwrap(),
        },
        PathOp::LineTo {
            to: Point::new(to.0, to.1).unwrap(),
        },
    ];
    let mut path = VectorPath::new(ops, Rect::new(from.0, from.1, to.0, to.1).unwrap());
    path.stroke = Some(Stroke::new(Color::BLACK, 0.5));
    page.items.push(PageItem::Path(path));
}

fn cancelled() -> Context {
    let token = CancelToken::new();
    token.cancel();
    let mut context = Context::new(Box::new(PureHost::default()));
    context.set_cancel_token(Some(token));
    context
}

#[test]
fn the_scan_of_rule_crossings_stops_when_the_token_is_cancelled() {
    let mut page = page();
    rule(&mut page, (72.0, 100.0), (400.0, 100.0));
    rule(&mut page, (100.0, 80.0), (100.0, 160.0));

    let result = tables::grids(&page, &cancelled());

    assert!(matches!(result, Err(Error::Cancelled)));
}

#[test]
fn the_page_number_scan_stops_when_the_token_is_cancelled() {
    let mut page = page();
    text(&mut page, 300.0, 30.0, "7");
    text(&mut page, 72.0, 300.0, "Body text of the page.");

    let result = margins::split(
        runs::text_runs(&page),
        792.0,
        None,
        &UnderstandOptions::default(),
        &cancelled(),
    );

    assert!(matches!(result, Err(Error::Cancelled)));
}

#[test]
fn the_list_scan_stops_when_the_token_is_cancelled() {
    let mut page = page();
    text(&mut page, 72.0, 100.0, "a. First");
    text(&mut page, 72.0, 114.0, "b. Second");
    let elements = segments::segments(runs::text_runs(&page))
        .unwrap()
        .into_iter()
        .map(Element::Text)
        .collect();
    let context = cancelled();
    let facts = PageFacts {
        body: 10.0,
        summary: None,
        lexicon: &Lexicon::new(&[]),
        max_list_depth: 16,
        check_table_sums: false,
        context: &context,
    };

    let result = flow::blocks(elements, &facts);

    assert!(matches!(result, Err(Error::Cancelled)));
}
