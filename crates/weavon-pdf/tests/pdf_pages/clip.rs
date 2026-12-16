use weavon_core::Context;
use weavon_pages::{Page, PageItem};
use weavon_pdf::extract_pdf_pages;

use super::{PageSource, document, font, pdf, run, stream};

fn page_and_body_size(bytes: &[u8]) -> (Page, Option<f32>) {
    let context = Context::pure();
    let mut pages = extract_pdf_pages(bytes, &context).expect("open the file");
    let page = pages.next().expect("one page").expect("read the page");
    (page, pages.summary().dominant_body_font_size())
}

fn graphics(page: &Page) -> usize {
    page.items
        .iter()
        .filter(|item| !matches!(item, PageItem::GlyphRun(_)))
        .count()
}

#[test]
fn content_outside_the_clip_path_is_hidden() {
    let content = "q 0 0 10 10 re W n\n\
                   BT /F1 20 Tf 100 100 Td (Hidden) Tj ET\n\
                   200 200 m 300 200 l S\n\
                   q 120 0 0 90 300 600 cm /Im1 Do Q\n\
                   BT /F1 20 Tf 2 2 Td (Inside) Tj ET Q\n\
                   BT /F1 10 Tf 100 300 Td (Shown) Tj ET";
    let bytes = document(
        "/MediaBox [0 0 612 792]",
        &[PageSource {
            entries: "",
            content,
        }],
    );
    let (page, _) = page_and_body_size(&bytes);
    assert!(run(&page, "Hidden").is_invisible());
    assert!(!run(&page, "Inside").is_invisible());
    assert!(!run(&page, "Shown").is_invisible());
    assert_eq!(graphics(&page), 0, "items {:?}", page.items);
}

#[test]
fn the_summary_does_not_count_clipped_text() {
    let content = "0 0 10 10 re W* n BT /F1 10 Tf 100 100 Td (Hidden) Tj ET";
    let bytes = document(
        "/MediaBox [0 0 612 792]",
        &[PageSource {
            entries: "",
            content,
        }],
    );
    let (page, body_size) = page_and_body_size(&bytes);
    assert!(run(&page, "Hidden").is_invisible());
    assert_eq!(body_size, None);
}

#[test]
fn content_outside_the_box_of_a_form_is_hidden() {
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 6 0 R \
          /Resources << /Font << /F1 4 0 R >> /XObject << /Fm1 5 0 R >> >> >>"
            .to_vec(),
        font().into_bytes(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
             /Resources << /Font << /F1 4 0 R >> >>",
            b"BT /F1 10 Tf 100 100 Td (Hidden) Tj ET\n\
              200 200 m 300 200 l S\n\
              BT /F1 10 Tf 2 2 Td (Inside) Tj ET",
        ),
        stream(
            "",
            b"q 1 0 0 1 50 50 cm /Fm1 Do Q BT /F1 10 Tf 100 300 Td (Shown) Tj ET",
        ),
    ];
    let (page, _) = page_and_body_size(&pdf(&objects));
    assert!(run(&page, "Hidden").is_invisible());
    assert!(!run(&page, "Inside").is_invisible());
    assert!(!run(&page, "Shown").is_invisible());
    assert_eq!(graphics(&page), 0, "items {:?}", page.items);
}
