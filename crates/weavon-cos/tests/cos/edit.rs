use std::io::Write;

use weavon_core::CancelToken;
use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosError, CosLimits, InfoKey, Object, PageRange, PageRangeError, PdfString, Rect,
    Rotation, StringForm, Turn, crop_pages, parse_object, reorder_pages, rotate_pages, set_info,
};

use crate::common::{Pdf, all_contents, contains, no_repair, three_pages};

type Edit<'a> = dyn Fn(&CosDoc<'_>, &mut dyn Write) -> Result<(), CosError> + 'a;

fn edited(base: &[u8], edit: &Edit<'_>) -> Vec<u8> {
    let source = SliceSource(base);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    edit(&doc, &mut out).unwrap();
    assert_eq!(&out[..base.len()], base);
    let reopened = SliceSource(out.as_slice());
    let edited = CosDoc::open(&reopened, no_repair()).unwrap();
    assert_eq!(edited.revisions().len(), doc.revisions().len() + 1);
    out
}

fn edit_error(base: &[u8], edit: &Edit<'_>) -> CosError {
    let source = SliceSource(base);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    let error = edit(&doc, &mut out).unwrap_err();
    assert!(out.is_empty(), "{} bytes before the error", out.len());
    error
}

fn page_values(bytes: &[u8], key: &[u8]) -> Vec<Option<Object>> {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = doc.pages().unwrap();
    pages.iter().map(|page| page.get(key).cloned()).collect()
}

fn rotations(bytes: &[u8]) -> Vec<Option<Object>> {
    page_values(bytes, b"Rotate")
}

fn ints(values: &[i64]) -> Vec<Option<Object>> {
    values
        .iter()
        .map(|&value| Some(Object::Int(value)))
        .collect()
}

fn range(text: &str) -> PageRange {
    text.parse().unwrap()
}

fn object(text: &str) -> Object {
    parse_object(text.as_bytes(), &CosLimits::default()).unwrap()
}

#[test]
fn a_rotation_is_a_multiple_of_90_modulo_360() {
    assert_eq!(Rotation::from_degrees(-90), Some(Rotation::Deg270));
    assert_eq!(Rotation::from_degrees(450), Some(Rotation::Deg90));
    assert_eq!(Rotation::from_degrees(-720), Some(Rotation::Deg0));
    assert_eq!(Rotation::from_degrees(180), Some(Rotation::Deg180));
    assert_eq!(Rotation::from_degrees(45), None);
    assert_eq!(Rotation::from_degrees(i64::MIN), None);
}

#[test]
fn a_relative_turn_adds_to_the_inherited_rotation() {
    let base = three_pages();
    assert_eq!(rotations(&base), ints(&[90, 180, 180]));
    let out = edited(&base, &|doc, out| {
        rotate_pages(doc, &range("1,3"), Turn::By(Rotation::Deg90), out)
    });
    assert_eq!(rotations(&out), ints(&[180, 180, 270]));

    let out = edited(&out, &|doc, out| {
        rotate_pages(doc, &range("1-"), Turn::By(Rotation::Deg270), out)
    });
    assert_eq!(rotations(&out), ints(&[90, 90, 180]));
}

#[test]
fn a_relative_turn_of_a_page_with_rotate_null_starts_from_the_ancestor() {
    let out = edited(&three_pages(), &|doc, out| {
        rotate_pages(doc, &range("2"), Turn::By(Rotation::Deg90), out)
    });
    assert_eq!(rotations(&out), ints(&[90, 270, 180]));
}

#[test]
fn an_absolute_turn_sets_the_rotation() {
    let out = edited(&three_pages(), &|doc, out| {
        rotate_pages(doc, &PageRange::all(), Turn::To(Rotation::Deg0), out)
    });
    assert_eq!(rotations(&out), ints(&[0, 0, 0]));
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert_eq!(
        all_contents(&doc),
        [&b"(page one) Tj"[..], b"(page two) Tj", b"(page three) Tj"]
    );
}

#[test]
fn a_relative_turn_of_a_rotation_that_is_not_a_quarter_turn_is_refused() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
        .object(3, "<</Type /Page /Parent 2 0 R /Rotate 45>>");
    pdf.xref_table("/Root 1 0 R");
    let error = edit_error(&pdf.bytes, &|doc, out| {
        rotate_pages(doc, &range("1"), Turn::By(Rotation::Deg90), out)
    });
    assert!(
        matches!(error, CosError::Page { number: 1, .. }),
        "{error:?}"
    );
    let out = edited(&pdf.bytes, &|doc, out| {
        rotate_pages(doc, &range("1"), Turn::To(Rotation::Deg90), out)
    });
    assert_eq!(rotations(&out), ints(&[90]));
}

#[test]
fn a_page_list_that_does_not_fit_writes_no_byte() {
    let error = edit_error(&three_pages(), &|doc, out| {
        rotate_pages(doc, &range("4"), Turn::By(Rotation::Deg90), out)
    });
    assert!(matches!(
        error,
        CosError::Pages(PageRangeError::OutOfRange { page: 4, count: 3 })
    ));
}

#[test]
fn an_edit_of_a_page_with_indirect_null_values_starts_from_the_ancestor() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R] /Count 1 /Rotate 90 /MediaBox [0 0 50 50]>>",
        )
        .object(
            3,
            "<</Type /Page /Parent 2 0 R /Rotate 7 0 R /MediaBox 8 0 R>>",
        )
        .object(7, "null");
    pdf.xref_table("/Root 1 0 R");
    let out = edited(&pdf.bytes, &|doc, out| {
        rotate_pages(doc, &range("1"), Turn::By(Rotation::Deg90), out)
    });
    assert_eq!(rotations(&out), ints(&[180]));
    let crop = Rect::new(10.0, 10.0, 90.0, 90.0).unwrap();
    let out = edited(&pdf.bytes, &|doc, out| {
        crop_pages(doc, &range("1"), crop, out)
    });
    assert_eq!(
        page_values(&out, b"CropBox"),
        [Some(object("[10 10 50 50]"))]
    );
}

#[test]
fn a_reorder_moves_each_page_under_the_root_with_its_inherited_attributes() {
    let base = three_pages();
    let out = edited(&base, &|doc, out| reorder_pages(doc, &range("3,1,2"), out));
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = doc.pages().unwrap();
    assert_eq!(
        pages.iter().map(|page| page.r.num).collect::<Vec<_>>(),
        [5, 3, 4]
    );
    assert_eq!(
        all_contents(&doc),
        [&b"(page three) Tj"[..], b"(page one) Tj", b"(page two) Tj"]
    );
    assert_eq!(rotations(&out), ints(&[180, 90, 180]));
    assert_eq!(
        page_values(&out, b"MediaBox"),
        [
            Some(object("[0 0 100 100]")),
            Some(object("[0 0 612 792]")),
            Some(object("[0 0 612 792]"))
        ]
    );
    assert_eq!(
        page_values(&out, b"Resources")[1..],
        [Some(object("9 0 R")), Some(object("9 0 R"))]
    );
    let update = &out[base.len() - 1..];
    for (num, written) in [(2, true), (3, false), (4, true), (5, true), (11, false)] {
        assert_eq!(
            contains(update, format!("\n{num} 0 obj").as_bytes()),
            written,
            "{num}"
        );
    }
}

#[test]
fn a_reorder_must_list_each_page_once() {
    let error = edit_error(&three_pages(), &|doc, out| {
        reorder_pages(doc, &range("2,1"), out)
    });
    assert!(matches!(error, CosError::Invalid(_)), "{error:?}");
    let error = edit_error(&three_pages(), &|doc, out| {
        reorder_pages(doc, &range("1,2,3,1"), out)
    });
    assert!(
        matches!(error, CosError::Pages(PageRangeError::Duplicate(1))),
        "{error:?}"
    );
}

#[test]
fn a_rectangle_has_finite_coordinates_and_an_area() {
    assert_eq!(
        Rect::new(10.0, 20.0, 0.0, 5.0).unwrap().coords(),
        [0.0, 5.0, 10.0, 20.0]
    );
    assert_eq!(Rect::new(0.0, 0.0, 0.0, 10.0), None);
    assert_eq!(Rect::new(0.0, 0.0, 10.0, 0.0), None);
    assert_eq!(Rect::new(f64::NAN, 0.0, 10.0, 10.0), None);
    assert_eq!(Rect::new(0.0, 0.0, f64::INFINITY, 10.0), None);
    let a = Rect::new(0.0, 0.0, 10.0, 10.0).unwrap();
    let b = Rect::new(5.0, 5.0, 20.0, 20.0).unwrap();
    assert_eq!(a.intersect(b).unwrap().coords(), [5.0, 5.0, 10.0, 10.0]);
    let c = Rect::new(10.0, 0.0, 20.0, 10.0).unwrap();
    assert_eq!(a.intersect(c), None);
}

#[test]
fn a_crop_box_is_clipped_to_the_media_box_of_each_page() {
    let crop = Rect::new(50.0, 50.0, 500.5, 700.0).unwrap();
    let out = edited(&three_pages(), &|doc, out| {
        crop_pages(doc, &range("1,3"), crop, out)
    });
    assert_eq!(
        page_values(&out, b"CropBox"),
        [
            Some(object("[50 50 500.5 700]")),
            None,
            Some(object("[50 50 100 100]"))
        ]
    );
    assert_eq!(
        page_values(&out, b"MediaBox"),
        page_values(&three_pages(), b"MediaBox")
    );
}

#[test]
fn a_crop_box_outside_the_media_box_is_refused() {
    let crop = Rect::new(200.0, 200.0, 300.0, 300.0).unwrap();
    let error = edit_error(&three_pages(), &|doc, out| {
        crop_pages(doc, &range("1-3"), crop, out)
    });
    assert!(
        matches!(error, CosError::Page { number: 3, .. }),
        "{error:?}"
    );
}

#[test]
fn a_page_with_no_valid_media_box_takes_no_crop_box() {
    for media in [
        "",
        "/MediaBox [0 0 10]",
        "/MediaBox [0 0 0 10]",
        "/MediaBox [0 0 (a) 10]",
    ] {
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
            .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
            .object(3, &format!("<</Type /Page /Parent 2 0 R {media}>>"));
        pdf.xref_table("/Root 1 0 R");
        let crop = Rect::new(0.0, 0.0, 5.0, 5.0).unwrap();
        let error = edit_error(&pdf.bytes, &|doc, out| {
            crop_pages(doc, &range("1"), crop, out)
        });
        assert!(matches!(error, CosError::Page { number: 1, .. }), "{media}");
    }
}

fn info(bytes: &[u8]) -> Vec<(Vec<u8>, Object)> {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let info = doc.get_object(doc.info().unwrap()).unwrap();
    let dict = info.as_object().unwrap().as_dict().unwrap().clone();
    dict.iter()
        .map(|(key, value)| (key.as_bytes().to_vec(), value.clone()))
        .collect()
}

fn utf16(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xFE, 0xFF];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    bytes
}

#[test]
fn the_info_update_sets_and_removes_entries() {
    let out = edited(&three_pages(), &|doc, out| {
        set_info(
            doc,
            &[
                (InfoKey::Title, None),
                (InfoKey::Author, Some("Ada (Lovelace)")),
                (InfoKey::Subject, Some("Zoë 日本 🙂")),
            ],
            out,
        )
    });
    assert_eq!(
        info(&out),
        [
            (
                b"Author".to_vec(),
                Object::String(PdfString::literal(b"Ada (Lovelace)".to_vec()))
            ),
            (
                b"Subject".to_vec(),
                Object::String(PdfString::hex(utf16("Zoë 日本 🙂")))
            ),
        ]
    );
}

#[test]
fn a_file_with_no_info_gets_a_new_info_dictionary() {
    let mut pdf = Pdf::with_catalog();
    pdf.xref_table("/Root 1 0 R");
    let out = edited(&pdf.bytes, &|doc, out| {
        set_info(doc, &[(InfoKey::Producer, Some("weavon"))], out)
    });
    let found = info(&out);
    assert_eq!(found.len(), 1);
    let Object::String(producer) = &found[0].1 else {
        panic!("{found:?}");
    };
    assert_eq!(
        (producer.bytes.as_slice(), producer.form),
        (&b"weavon"[..], StringForm::Literal)
    );
}

#[test]
fn an_info_reference_to_an_old_generation_gets_a_new_object() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 1 R] /Count 1>>")
        .object_bytes(3, 1, b"<</Type /Page /Parent 2 0 R /Contents 4 0 R>>")
        .stream(4, "", b"(live page) Tj");
    pdf.xref_table("/Root 1 0 R /Info 3 0 R");
    let out = edited(&pdf.bytes, &|doc, out| {
        set_info(doc, &[(InfoKey::Title, Some("new"))], out)
    });
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert_eq!(all_contents(&doc), [b"(live page) Tj"]);
    assert_ne!(doc.info().unwrap().num, 3);
    assert_eq!(
        info(&out),
        [(
            b"Title".to_vec(),
            Object::String(PdfString::literal(b"new".to_vec()))
        )]
    );
}

#[test]
fn a_cancelled_token_stops_each_page_edit_before_any_output() {
    let bytes = three_pages();
    let source = SliceSource(bytes.as_slice());
    let token = CancelToken::new();
    let limits = CosLimits {
        cancel: Some(token.clone()),
        ..no_repair()
    };
    let doc = CosDoc::open(&source, limits).unwrap();
    token.cancel();
    let crop = Rect::new(0.0, 0.0, 5.0, 5.0).unwrap();
    let edits: [&Edit<'_>; 3] = [
        &|doc, out| rotate_pages(doc, &range("1"), Turn::To(Rotation::Deg90), out),
        &|doc, out| crop_pages(doc, &range("1"), crop, out),
        &|doc, out| set_info(doc, &[(InfoKey::Title, Some("t"))], out),
    ];
    for edit in edits {
        let mut out = Vec::new();
        assert!(matches!(edit(&doc, &mut out), Err(CosError::Cancelled)));
        assert!(out.is_empty());
    }
}
