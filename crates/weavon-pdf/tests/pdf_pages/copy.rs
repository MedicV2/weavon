use weavon_core::{CancelToken, Context, Error};
use weavon_pages::PageItem;
use weavon_pdf::{copy_pdf_page, pdf_page_count};

use super::{
    INSET, LETTER, PageSource, SCENE, array, document, font, only_page, pages_of, pdf, stream,
    three_pages,
};

fn copy(bytes: &[u8], number: usize) -> Vec<u8> {
    copy_pdf_page(bytes, number, &Context::pure()).expect("copy the page")
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn without_image_keys(items: &[PageItem]) -> Vec<PageItem> {
    let mut items = items.to_vec();
    for item in &mut items {
        if let PageItem::Image(image) = item {
            image.key.clear();
        }
    }
    items
}

fn assert_each_copy_shows_its_page(bytes: &[u8]) {
    for (index, page) in pages_of(bytes).iter().enumerate() {
        let copy = copy(bytes, index + 1);
        assert!(copy.starts_with(b"%PDF-1.7\n"), "page {}", index + 1);
        assert!(copy.ends_with(b"%%EOF\n"), "page {}", index + 1);
        let copied = only_page(&copy);
        assert_eq!(copied.boxes, page.boxes, "page {}", index + 1);
        assert_eq!(
            without_image_keys(&copied.items),
            without_image_keys(&page.items),
            "page {}",
            index + 1
        );
    }
}

#[test]
fn a_copy_shows_the_page_with_its_boxes_rotation_and_items() {
    let crop = format!("/CropBox {} /Rotate 90", array(INSET));
    let scene = |entries| PageSource {
        entries,
        content: SCENE,
    };
    assert_each_copy_shows_its_page(&document(
        &format!("/MediaBox {}", array(LETTER)),
        &[scene(""), scene(&crop), scene("/Rotate 270 /UserUnit 2")],
    ));
}

#[test]
fn a_copy_keeps_the_values_that_the_page_inherits() {
    let a4 = [0.0, 0.0, 595.0, 842.0];
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!(
            "<< /Type /Pages /Kids [3 0 R] /Count 2 /MediaBox {} /Rotate 90 >>",
            array(LETTER)
        )
        .into_bytes(),
        format!(
            "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 5 0 R] /Count 2 /MediaBox {} \
             /CropBox {} /Resources << /Font << /F#201 6 0 R >> >> >>",
            array(a4),
            array(INSET)
        )
        .into_bytes(),
        b"<< /Type /Page /Parent 3 0 R /Contents 7 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 3 0 R /Contents [7 0 R 8 0 R] /Rotate 180 >>".to_vec(),
        font().into_bytes(),
        stream("", b"BT /F#201 10 Tf 100 600 Td (Hello) Tj ET"),
        stream(
            "/Filter /ASCIIHexDecode",
            b"4254202F46233230312031302054662031303020353030205464202857C3B6726C642920546A204554>",
        ),
    ];
    assert_each_copy_shows_its_page(&pdf(&objects));
}

#[test]
fn a_copy_has_one_page_also_when_a_resource_refers_to_another_page() {
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 612 792] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /Font << /F1 7 0 R >> \
          /Properties << /Back << /Pg 4 0 R >> >> >> >>"
            .to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 6 0 R /Resources << /Font << /F1 7 0 R >> >> >>"
            .to_vec(),
        stream("", b"BT /F1 10 Tf 100 600 Td (Hello) Tj ET"),
        stream("", b"BT /F1 10 Tf 100 600 Td (Other page) Tj ET"),
        font().into_bytes(),
    ];
    let bytes = pdf(&objects);
    let copy = copy(&bytes, 1);
    assert_eq!(pdf_page_count(&copy).expect("a PDF file"), 1);
    assert!(!contains(&copy, b"Other page"));
    assert_eq!(only_page(&copy).items, pages_of(&bytes)[0].items);
}

#[test]
fn a_missing_page_a_large_copy_and_a_cancelled_copy_are_errors() {
    let bytes = three_pages();
    for number in [0, 4] {
        let missing = copy_pdf_page(&bytes, number, &Context::pure());
        assert!(matches!(missing, Err(Error::Pdf(_))), "page {number}");
    }
    let mut small = Context::pure();
    small.limits.max_output_size = 200;
    assert!(matches!(
        copy_pdf_page(&bytes, 1, &small),
        Err(Error::Pdf(_))
    ));
    let token = CancelToken::new();
    token.cancel();
    let mut cancelled = Context::pure();
    cancelled.set_cancel_token(Some(token));
    assert!(matches!(
        copy_pdf_page(&bytes, 1, &cancelled),
        Err(Error::Cancelled)
    ));
}
