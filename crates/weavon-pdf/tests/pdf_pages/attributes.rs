use weavon_pages::{PageItem, PathOp, Rect, Rotation};

use super::{
    HELLO, INSET, LETTER, PageSource, TOLERANCE, array, assert_box, assert_point, document, font,
    only_page, pages_of, pdf, run, shown_box, stream,
};

fn edges(rect: Rect) -> [f32; 4] {
    [rect.x0(), rect.y0(), rect.x1(), rect.y1()]
}

#[test]
fn user_unit_scales_the_page_and_each_item() {
    let content = "BT /F1 10 Tf 100 600 Td (Hello) Tj ET\n\
                   2 w [3] 1 d 100 500 m 400 500 l S\n\
                   q 120 0 0 90 300 600 cm /Im1 Do Q";
    let page = only_page(&document(
        "",
        &[PageSource {
            entries: "/MediaBox [0 0 612 792] /UserUnit 2",
            content,
        }],
    ));
    assert_eq!(page.boxes.display_size(), (1224.0, 1584.0));
    assert_eq!(edges(page.boxes.media()), [0.0, 0.0, 1224.0, 1584.0]);

    let hello = run(&page, "Hello");
    assert_eq!(hello.font_size, 20.0);
    assert_box(hello.bbox, [200.0, 369.0, 260.0, 389.0], "Hello");
    for glyph in &hello.glyphs {
        assert!((glyph.advance - 12.0).abs() <= TOLERANCE, "{glyph:?}");
    }

    let [_, PageItem::Path(rule), PageItem::Image(image)] = page.items.as_slice() else {
        panic!("items {:?}", page.items);
    };
    let [PathOp::MoveTo { to: from }, PathOp::LineTo { to }] = rule.ops.as_slice() else {
        panic!("ops {:?}", rule.ops);
    };
    assert_point(*from, (200.0, 584.0), "rule start");
    assert_point(*to, (800.0, 584.0), "rule end");
    let stroke = rule.stroke.as_ref().expect("a stroked rule");
    assert_eq!((stroke.width, stroke.dash.as_slice()), (4.0, &[6.0][..]));
    assert_eq!(stroke.dash_phase, 2.0);
    assert_box(image.bbox, [600.0, 204.0, 840.0, 384.0], "image");
}

#[test]
fn a_null_page_attribute_keeps_the_inherited_value() {
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!(
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox {} /CropBox {} /Rotate 90 \
             /Resources << /Font << /F1 5 0 R >> >> >>",
            array(LETTER),
            array(INSET)
        )
        .into_bytes(),
        b"<< /Type /Page /Parent 2 0 R /Contents 6 0 R /MediaBox null /CropBox null \
          /Rotate null /Resources null >>"
            .to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 6 0 R /MediaBox 7 0 R /CropBox 7 0 R \
          /Rotate 7 0 R /Resources 7 0 R >>"
            .to_vec(),
        font().into_bytes(),
        stream("", b"BT /F1 10 Tf 100 600 Td (Hello) Tj ET"),
        b"null".to_vec(),
    ];
    for page in pages_of(&pdf(&objects)) {
        let case = format!("page {}", page.number.get());
        assert_eq!(page.boxes.rotation(), Rotation::Deg90, "{case}");
        assert_eq!(edges(page.boxes.media()), LETTER, "{case}");
        assert_eq!(edges(page.boxes.crop()), INSET, "{case}");
        assert_box(run(&page, "Hello").bbox, shown_box(INSET, 90, HELLO), &case);
    }
}
