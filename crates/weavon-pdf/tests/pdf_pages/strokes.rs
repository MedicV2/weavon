use weavon_pages::{Page, PageItem, PathOp, Point, Stroke};

use super::{PageSource, TOLERANCE, document, only_page};

fn page_of(content: &str) -> Page {
    only_page(&document(
        "/MediaBox [0 0 612 792]",
        &[PageSource {
            entries: "",
            content,
        }],
    ))
}

fn strokes(page: &Page) -> Vec<(bool, &Stroke)> {
    page.items
        .iter()
        .filter_map(|item| match item {
            PageItem::Path(path) => Some((path, path.stroke.as_ref()?)),
            _ => None,
        })
        .map(|(path, stroke)| {
            let points: Vec<Point> = path
                .ops
                .iter()
                .filter_map(|op| match *op {
                    PathOp::MoveTo { to } | PathOp::LineTo { to } => Some(to),
                    _ => None,
                })
                .collect();
            let level = |axis: fn(Point) -> f32| {
                points
                    .iter()
                    .all(|point| (axis(*point) - axis(points[0])).abs() <= TOLERANCE)
            };
            match (level(Point::y), level(Point::x)) {
                (true, false) => (true, stroke),
                (false, true) => (false, stroke),
                _ => panic!("a path that is not one horizontal or vertical line: {path:?}"),
            }
        })
        .collect()
}

#[test]
fn unequal_axis_scales_give_each_stroke_direction_its_own_width() {
    let page = page_of(
        "q 2 0 0 1 0 0 cm 1 w\n\
         50 100 m 150 100 l S\n\
         50 200 m 50 300 l S\n\
         100 400 50 50 re S\n\
         [3] 1 d 50 500 m 150 500 l S\n\
         200 500 m 200 600 l S Q",
    );
    let strokes = strokes(&page);
    assert_eq!(strokes.len(), 8, "{strokes:?}");
    for (horizontal, stroke) in &strokes {
        let (width, dash_scale) = if *horizontal { (1.0, 2.0) } else { (2.0, 1.0) };
        assert!(
            (stroke.width - width).abs() <= TOLERANCE,
            "horizontal {horizontal}: {stroke:?}"
        );
        if !stroke.dash.is_empty() {
            assert_eq!(stroke.dash, [3.0 * dash_scale], "{stroke:?}");
            assert_eq!(stroke.dash_phase, dash_scale, "{stroke:?}");
        }
    }
    let horizontal = strokes.iter().filter(|(horizontal, _)| *horizontal).count();
    assert_eq!(horizontal, 4, "{strokes:?}");
}

#[test]
fn a_stroke_that_reaches_into_the_crop_box_or_the_clip_stays() {
    let page = page_of(
        "4 w -1 100 m -1 200 l S\n\
         100 -1 m 200 -1 l S\n\
         -3 300 m -3 400 l S\n\
         q 0 0 300 300 re W n 301 100 m 301 200 l S Q",
    );
    let strokes = strokes(&page);
    let horizontal: Vec<bool> = strokes.iter().map(|(horizontal, _)| *horizontal).collect();
    assert_eq!(horizontal, [false, true, false], "{strokes:?}");
}
