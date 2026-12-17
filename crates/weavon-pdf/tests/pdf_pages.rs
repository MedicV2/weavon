//! Tests of `extract_pdf_pages` for each `/Rotate` value and with a crop box,
//! of `stream_pdf_pages` and its page selection, and of `copy_pdf_page`.

#![cfg(test)]

use weavon_core::{CancelToken, Context, Error, ReaderOptions};
use weavon_pages::{
    AnalysisMode, Color, FillRule, OverlayBox, OverlayKind, OverlayOptions, Page, PageItem, PathOp,
    Point, Rect, Rotation, render_overlay_svg, render_page_svg,
};
use weavon_pdf::{PdfPages, extract_pdf_pages, read_pdf};

const TOLERANCE: f32 = 0.01;

const LETTER: [f32; 4] = [0.0, 0.0, 612.0, 792.0];
const INSET: [f32; 4] = [72.0, 72.0, 540.0, 720.0];

fn font() -> String {
    let widths = vec!["600"; 95].join(" ");
    format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /TestSans /Encoding /WinAnsiEncoding \
         /FirstChar 32 /LastChar 126 /Widths [{widths}] \
         /FontDescriptor << /Type /FontDescriptor /FontName /TestSans /Flags 32 \
         /FontBBox [0 -250 600 750] /ItalicAngle 0 /Ascent 750 /Descent -250 \
         /CapHeight 700 /StemV 80 >> >>"
    )
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

fn pdf(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", index + 1).bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

fn array([x0, y0, x1, y1]: [f32; 4]) -> String {
    format!("[{x0} {y0} {x1} {y1}]")
}

#[derive(Clone, Copy)]
struct PageSource<'a> {
    entries: &'a str,
    content: &'a str,
}

fn document(pages_entries: &str, pages: &[PageSource<'_>]) -> Vec<u8> {
    let first_page = 6;
    let kids: Vec<String> = (0..pages.len())
        .map(|index| format!("{} 0 R", first_page + 2 * index))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} {pages_entries} >>",
            kids.join(" "),
            pages.len()
        )
        .into_bytes(),
        font().into_bytes(),
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &[0, 255, 255, 0],
        ),
        stream("/N 3", b""),
    ];
    for (index, PageSource { entries, content }) in pages.iter().enumerate() {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 3 0 R >> \
                 /XObject << /Im1 4 0 R >> /ColorSpace << /Profile [/ICCBased 5 0 R] \
                 /Spot [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                 /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] \
                 /Lab [/Lab << /WhitePoint [0.9505 1 1.089] >>] >> >> \
                 /Contents {} 0 R {entries} >>",
                first_page + 2 * index + 1
            )
            .into_bytes(),
        );
        objects.push(stream("", content.as_bytes()));
    }
    pdf(&objects)
}

const SCENE: &str = "BT /F1 10 Tf 100 600 Td (Hello) Tj ET\n\
                     BT /F1 10 Tf 10 10 Td (Corner) Tj ET\n\
                     0.5 w 100 500 m 400 500 l S\n\
                     100 300 m 100 450 l S\n\
                     0 0 1 rg 200 200 150 80 re f\n\
                     q 120 0 0 90 300 600 cm /Im1 Do Q\n";

const HELLO: [f32; 4] = [100.0, 597.5, 130.0, 607.5];
const CORNER: [f32; 4] = [10.0, 7.5, 46.0, 17.5];
const HORIZONTAL_RULE: [f32; 4] = [100.0, 500.0, 400.0, 500.0];
const VERTICAL_RULE: [f32; 4] = [100.0, 300.0, 100.0, 450.0];
const FILLED: [f32; 4] = [200.0, 200.0, 350.0, 280.0];
const IMAGE: [f32; 4] = [300.0, 600.0, 420.0, 690.0];

/// `/Rotate` turns the page clockwise (ISO 32000-1, Table 30).
fn shown(crop: [f32; 4], degrees: u16, (x, y): (f32, f32)) -> (f32, f32) {
    let [x0, y0, x1, y1] = crop;
    let (width, height) = (x1 - x0, y1 - y0);
    let (u, v) = (x - x0, y1 - y);
    match degrees {
        0 => (u, v),
        90 => (height - v, u),
        180 => (width - u, height - v),
        270 => (v, width - u),
        _ => panic!("not a quarter turn: {degrees}"),
    }
}

fn shown_box(crop: [f32; 4], degrees: u16, [x0, y0, x1, y1]: [f32; 4]) -> [f32; 4] {
    let (ax, ay) = shown(crop, degrees, (x0, y0));
    let (bx, by) = shown(crop, degrees, (x1, y1));
    [ax.min(bx), ay.min(by), ax.max(bx), ay.max(by)]
}

fn assert_box(actual: Rect, expected: [f32; 4], what: &str) {
    let edges = [actual.x0(), actual.y0(), actual.x1(), actual.y1()];
    let far = edges
        .iter()
        .zip(expected)
        .any(|(edge, want)| (edge - want).abs() > TOLERANCE);
    assert!(!far, "{what}: box {edges:?}, expected {expected:?}");
}

fn assert_point(actual: Point, (x, y): (f32, f32), what: &str) {
    let far = (actual.x() - x).abs() > TOLERANCE || (actual.y() - y).abs() > TOLERANCE;
    assert!(!far, "{what}: point {actual:?}, expected ({x}, {y})");
}

fn pages_of(bytes: &[u8]) -> Vec<Page> {
    let context = Context::pure();
    let pages = extract_pdf_pages(bytes, &context).expect("open the file");
    pages.collect::<Result<_, _>>().expect("read each page")
}

fn only_page(bytes: &[u8]) -> Page {
    let mut pages = pages_of(bytes);
    assert_eq!(pages.len(), 1);
    pages.remove(0)
}

fn scene_page(crop: Option<[f32; 4]>, degrees: u16) -> Page {
    let crop = crop.map_or_else(String::new, |crop| format!("/CropBox {}", array(crop)));
    let entries = format!("/MediaBox {} {crop} /Rotate {degrees}", array(LETTER));
    only_page(&document(
        "",
        &[PageSource {
            entries: &entries,
            content: SCENE,
        }],
    ))
}

fn run<'p>(page: &'p Page, text: &str) -> &'p weavon_pages::GlyphRun {
    page.items
        .iter()
        .find_map(|item| match item {
            PageItem::GlyphRun(run) if run.text == text => Some(run),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no run {text:?} in {:?}", page.items))
}

#[test]
fn rotated_and_cropped_pages_put_each_item_at_its_shown_place() {
    for (crop_box, crop) in [(None, LETTER), (Some(INSET), INSET)] {
        for degrees in [0, 90, 180, 270] {
            let case = format!("crop {crop:?}, /Rotate {degrees}");
            let page = scene_page(crop_box, degrees);
            let rotation = Rotation::from_degrees(degrees.into());
            assert_eq!(Some(page.boxes.rotation()), rotation, "{case}");
            let (width, height) = (crop[2] - crop[0], crop[3] - crop[1]);
            let size = if degrees % 180 == 0 {
                (width, height)
            } else {
                (height, width)
            };
            assert_eq!(page.boxes.display_size(), size, "{case}");

            let [
                PageItem::GlyphRun(hello),
                PageItem::GlyphRun(corner),
                PageItem::Path(horizontal),
                PageItem::Path(vertical),
                PageItem::Path(filled),
                PageItem::Image(image),
            ] = page.items.as_slice()
            else {
                panic!("{case}: items {:?}", page.items);
            };

            assert_eq!(hello.text, "Hello", "{case}");
            assert_eq!(hello.font, "TestSans", "{case}");
            assert_eq!(hello.font_size, 10.0, "{case}");
            assert_eq!(hello.color, Color::BLACK, "{case}");
            assert!(!hello.is_invisible(), "{case}");
            assert_box(hello.bbox, shown_box(crop, degrees, HELLO), &case);
            assert_eq!(hello.glyphs.len(), 5, "{case}");
            for (index, glyph) in hello.glyphs.iter().enumerate() {
                let x = 100.0 + 6.0 * index as f32;
                assert_point(glyph.origin, shown(crop, degrees, (x, 600.0)), &case);
                assert!(
                    (glyph.advance - 6.0).abs() <= TOLERANCE,
                    "{case}: {glyph:?}"
                );
                let start = u32::try_from(index).expect("small index");
                assert_eq!(glyph.text_range, start..start + 1, "{case}");
            }

            assert_eq!(corner.text, "Corner", "{case}");
            assert_box(corner.bbox, shown_box(crop, degrees, CORNER), &case);
            assert_eq!(corner.clipped_out, crop_box.is_some(), "{case}");

            for (path, user) in [(horizontal, HORIZONTAL_RULE), (vertical, VERTICAL_RULE)] {
                assert_box(path.bbox, shown_box(crop, degrees, user), &case);
                assert_eq!(path.fill, None, "{case}");
                let stroke = path.stroke.as_ref().expect("a stroked rule");
                assert_eq!(stroke.width, 0.5, "{case}");
                let [PathOp::MoveTo { to: from }, PathOp::LineTo { to }] = path.ops.as_slice()
                else {
                    panic!("{case}: ops {:?}", path.ops);
                };
                assert_point(*from, shown(crop, degrees, (user[0], user[1])), &case);
                assert_point(*to, shown(crop, degrees, (user[2], user[3])), &case);
            }

            assert_box(filled.bbox, shown_box(crop, degrees, FILLED), &case);
            let fill = filled.fill.expect("a filled rectangle");
            let blue = Color::Rgba {
                r: 0,
                g: 0,
                b: 255,
                a: 255,
            };
            assert_eq!((fill.color, fill.rule), (blue, FillRule::NonZero), "{case}");
            assert_eq!(filled.stroke, None, "{case}");

            assert_eq!(image.key, "4 0 R", "{case}");
            assert_eq!((image.width, image.height), (2, 2), "{case}");
            assert_box(image.bbox, shown_box(crop, degrees, IMAGE), &case);
        }
    }
}

#[test]
fn page_svg_and_overlay_svg_show_the_items_in_display_space() {
    let page = scene_page(Some(INSET), 90);
    let hello = run(&page, "Hello");
    let svg = render_page_svg(&page, &OverlayOptions::default()).expect("render the page");
    assert!(svg.starts_with("<svg "), "{svg}");
    assert!(svg.contains("viewBox=\"0 0 648 468\""), "{svg}");
    assert!(svg.contains(">Hello</text>"), "{svg}");
    assert!(svg.contains("data-image=\"4 0 R\""), "{svg}");
    assert!(svg.trim_end().ends_with("</svg>"), "{svg}");

    let boxes = [OverlayBox::new("hello", OverlayKind::Paragraph, hello.bbox)];
    let overlay =
        render_overlay_svg(&page, &boxes, &OverlayOptions::default()).expect("render the boxes");
    let [x, y, ..] = shown_box(INSET, 90, HELLO);
    assert_eq!((x, y), (525.5, 28.0));
    assert!(
        overlay.contains("data-locator=\"hello\" data-kind=\"paragraph\" x=\"525.5\" y=\"28\" width=\"10\" height=\"30\""),
        "{overlay}"
    );
}

#[test]
fn a_page_takes_its_boxes_and_rotation_from_the_nearest_page_tree_node() {
    let a4 = [0.0, 0.0, 595.0, 842.0];
    let crop = [50.0, 60.0, 500.0, 800.0];
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!(
            "<< /Type /Pages /Kids [3 0 R] /Count 2 /MediaBox {} /Rotate 90 >>",
            array(LETTER)
        )
        .into_bytes(),
        format!(
            "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 5 0 R] /Count 2 /MediaBox {} \
             /CropBox {} /Resources << /Font << /F1 6 0 R >> >> >>",
            array(a4),
            array(crop)
        )
        .into_bytes(),
        b"<< /Type /Page /Parent 3 0 R /Contents 7 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 3 0 R /Contents 7 0 R /Rotate 180 >>".to_vec(),
        font().into_bytes(),
        stream("", b"BT /F1 10 Tf 100 600 Td (Hello) Tj ET"),
    ];
    let pages = pages_of(&pdf(&objects));
    let [inherited, own] = pages.as_slice() else {
        panic!("pages {pages:?}");
    };
    for (page, degrees) in [(inherited, 90), (own, 180)] {
        assert_eq!(Some(page.boxes.rotation()), Rotation::from_degrees(degrees));
        let edges = |rect: Rect| [rect.x0(), rect.y0(), rect.x1(), rect.y1()];
        assert_eq!(edges(page.boxes.media()), a4);
        assert_eq!(edges(page.boxes.crop()), crop);
        let degrees = u16::try_from(degrees).expect("a quarter turn");
        let hello = run(page, "Hello");
        assert_box(hello.bbox, shown_box(crop, degrees, HELLO), "inherited");
    }
}

#[test]
fn rotate_counts_modulo_360_and_the_crop_box_stays_inside_the_media_box() {
    let page = |entries: &str| {
        let entries = format!("/MediaBox {} {entries}", array(LETTER));
        only_page(&document(
            "",
            &[PageSource {
                entries: &entries,
                content: "",
            }],
        ))
    };
    for (rotate, degrees) in [("-90", 270), ("450", 90), ("720", 0), ("45", 0)] {
        let rotation = page(&format!("/Rotate {rotate}")).boxes.rotation();
        assert_eq!(rotation.degrees(), degrees, "/Rotate {rotate}");
    }
    let edges = |rect: Rect| [rect.x0(), rect.y0(), rect.x1(), rect.y1()];
    let wide = page("/CropBox [-50 -50 700 900]").boxes.crop();
    assert_eq!(edges(wide), LETTER);
    let reversed = page("/CropBox [540 720 72 72]").boxes.crop();
    assert_eq!(edges(reversed), INSET);
    let outside = page("/CropBox [700 800 900 1000]").boxes.crop();
    assert_eq!(edges(outside), LETTER);
}

#[test]
fn a_broken_crop_box_and_rotate_count_as_absent() {
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R /CropBox 4 0 R /Rotate 4 0 R \
          /Resources << /Font << /F1 6 0 R >> >> >>"
            .to_vec(),
        b"<< /Broken".to_vec(),
        stream("", b"BT /F1 10 Tf 100 600 Td (Hello) Tj ET"),
        font().into_bytes(),
    ];
    let bytes = pdf(&objects);
    let page = only_page(&bytes);
    let edges = |rect: Rect| [rect.x0(), rect.y0(), rect.x1(), rect.y1()];
    assert_eq!(edges(page.boxes.crop()), LETTER);
    assert_eq!(page.boxes.rotation(), Rotation::Deg0);
    let mut context = Context::pure();
    read_pdf(&bytes, &ReaderOptions::default(), &mut context).expect("read the file");
}

#[test]
fn curves_keep_their_control_points_in_display_space() {
    let content = "10 10 m 20 30 40 30 50 10 c 60 20 70 10 v 80 20 90 10 y h S";
    let page = only_page(&document(
        "/MediaBox [0 0 612 792]",
        &[PageSource {
            entries: "",
            content,
        }],
    ));
    let [PageItem::Path(path)] = page.items.as_slice() else {
        panic!("items {:?}", page.items);
    };
    let at = |x: f32, y: f32| Point::new(x, 792.0 - y).expect("a finite point");
    let expected = [
        PathOp::MoveTo { to: at(10.0, 10.0) },
        PathOp::CubicTo {
            c1: at(20.0, 30.0),
            c2: at(40.0, 30.0),
            to: at(50.0, 10.0),
        },
        PathOp::CubicTo {
            c1: at(50.0, 10.0),
            c2: at(60.0, 20.0),
            to: at(70.0, 10.0),
        },
        PathOp::CubicTo {
            c1: at(80.0, 20.0),
            c2: at(90.0, 10.0),
            to: at(90.0, 10.0),
        },
        PathOp::Close,
    ];
    assert_eq!(path.ops, expected);
}

#[test]
fn hidden_text_keeps_its_text_and_reads_as_invisible() {
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /Font << /F1 4 0 R >> \
          /ExtGState << /Clear << /ca 0 >> >> >> >>"
            .to_vec(),
        font().into_bytes(),
        stream(
            "",
            b"q BT /F1 10 Tf 3 Tr 100 600 Td (Unpainted) Tj ET Q\n\
              q /Clear gs BT /F1 10 Tf 100 580 Td (Clear) Tj ET Q\n\
              BT /F1 10 Tf 100 560 Td (Shown) Tj ET",
        ),
    ];
    let page = only_page(&pdf(&objects));
    assert!(run(&page, "Unpainted").is_invisible());
    assert_eq!(run(&page, "Clear").opacity, 0.0);
    assert!(run(&page, "Clear").is_invisible());
    assert!(!run(&page, "Shown").is_invisible());
}

#[test]
fn colour_operators_read_the_colour_space_of_the_resources() {
    let content = "BT /F1 10 Tf\n\
                   /Profile cs 1 0 0 sc 100 600 Td (Profile) Tj\n\
                   /Spot cs 0.25 sc 0 -20 Td (Spot) Tj\n\
                   /Lab cs 50 20 -30 sc 0 -20 Td (Lab) Tj\n\
                   0 0 1 0 k 0 -20 Td (Cmyk) Tj\n\
                   /DeviceGray cs 0.5 sc 0 -20 Td (Gray) Tj ET\n\
                   /Spot CS 1 SC 100 100 m 200 100 l S";
    let page = only_page(&document(
        "/MediaBox [0 0 612 792]",
        &[PageSource {
            entries: "",
            content,
        }],
    ));
    let red = Color::Rgba {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    assert_eq!(run(&page, "Profile").color, red);
    let black_ink = |k| Color::Cmyk {
        c: 0,
        m: 0,
        y: 0,
        k,
    };
    assert_eq!(run(&page, "Spot").color, black_ink(64));
    assert_eq!(run(&page, "Lab").color, Color::BLACK);
    let yellow = Color::Cmyk {
        c: 0,
        m: 0,
        y: 255,
        k: 0,
    };
    assert_eq!(run(&page, "Cmyk").color, yellow);
    assert_eq!(run(&page, "Gray").color, Color::Gray { level: 128 });
    let stroke = page.items.iter().find_map(|item| match item {
        PageItem::Path(path) => path.stroke.as_ref(),
        _ => None,
    });
    assert_eq!(stroke.map(|stroke| stroke.color), Some(black_ink(255)));
}

fn sized_lines(large_lines: usize, body_lines: usize) -> String {
    let mut content = String::new();
    let mut y = 700;
    for (count, size, length) in [(large_lines, 14, 40), (body_lines, 10, 60)] {
        for _ in 0..count {
            let text = "x".repeat(length);
            content.push_str(&format!("BT /F1 {size} Tf 72 {y} Td ({text}) Tj ET\n"));
            y -= 20;
        }
    }
    content
}

#[test]
fn the_document_summary_keeps_body_size_when_one_page_has_larger_text() {
    let large_page = sized_lines(3, 0);
    let body_page = sized_lines(1, 3);
    let pages = [&large_page, &body_page, &body_page, &body_page].map(|content| PageSource {
        entries: "",
        content,
    });
    let bytes = document("/MediaBox [0 0 612 792]", &pages);
    let context = Context::pure();
    let mut pages = extract_pdf_pages(&bytes, &context).expect("open the file");
    assert_eq!(pages.page_count(), 4);
    pages.next().expect("page 1").expect("read page 1");
    let local = pages.summary();
    assert_eq!(local.mode(), AnalysisMode::PageLocalStream);
    assert_eq!(local.dominant_body_font_size(), Some(14.0));

    let whole = pages.finish().expect("read the rest");
    assert_eq!(whole.mode(), AnalysisMode::DocumentSummary);
    assert_eq!(whole.page_count(), 4);
    assert_eq!(whole.dominant_body_font_size(), Some(10.0));
    assert!(whole.is_heading_candidate(14.0));
    assert!(!whole.is_heading_candidate(10.0));
}

fn three_pages() -> Vec<u8> {
    let content = "BT /F1 10 Tf 100 600 Td (Hello) Tj ET";
    let page = PageSource {
        entries: "",
        content,
    };
    document("/MediaBox [0 0 612 792]", &[page; 3])
}

fn cancelled(pages: PdfPages<'_>) -> bool {
    let read: Result<Vec<Page>, Error> = pages.collect();
    matches!(read, Err(Error::Cancelled))
}

#[test]
fn a_cancelled_context_gives_no_page() {
    let bytes = three_pages();
    let token = CancelToken::new();
    token.cancel();
    let mut context = Context::pure();
    context.set_cancel_token(Some(token));
    let stopped = match extract_pdf_pages(&bytes, &context) {
        Ok(pages) => cancelled(pages),
        Err(error) => matches!(error, Error::Cancelled),
    };
    assert!(stopped);
}

#[test]
fn cancelling_between_pages_stops_before_the_next_page() {
    let bytes = three_pages();
    let token = CancelToken::new();
    let mut context = Context::pure();
    context.set_cancel_token(Some(token.clone()));
    let mut pages = extract_pdf_pages(&bytes, &context).expect("open the file");
    let first = pages.next().expect("page 1").expect("read page 1");
    assert_eq!(first.number.get(), 1);
    token.cancel();
    assert!(matches!(pages.next(), Some(Err(Error::Cancelled))));
    assert!(pages.next().is_none());
}

#[path = "pdf_pages/attributes.rs"]
mod attributes;
#[path = "pdf_pages/clip.rs"]
mod clip;
#[path = "pdf_pages/copy.rs"]
mod copy;
#[path = "pdf_pages/encode.rs"]
mod encode;
#[path = "pdf_pages/fonts.rs"]
mod fonts;
#[path = "pdf_pages/limits.rs"]
mod limits;
#[path = "pdf_pages/paint.rs"]
mod paint;
#[path = "pdf_pages/source.rs"]
mod source;
#[path = "pdf_pages/strokes.rs"]
mod strokes;
#[path = "pdf_pages/summary.rs"]
mod summary;
