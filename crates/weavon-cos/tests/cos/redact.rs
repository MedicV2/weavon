use weavon_core::CancelToken;
use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosError, CosLimits, IncrementalWriter, LeakPlace, Limit, ObjRef, Object, Rect,
    RedactOptions, RedactStats, RedactTarget, RedactionReport, redact_pdf, verify_redaction,
};

use crate::common::{Pdf, contains, no_repair, zlib};
use crate::poppler::{pdftotext, words};

pub(crate) const SECRET: &str = "John Smith";

const PAGE_ONE: &[u8] = b"BT /F1 12 Tf 72 700 Td (Patient: John Smith, born 1970) Tj ET\n\
BT /F1 12 Tf 72 680 Td [(Doctor: Jo) 20 (hn Sm) -5 (ith of Leeds)] TJ ET\n\
BT /F1 12 Tf 72 660 Td <4A4F484E20534D495448206B6E6F7773> Tj ET\n\
q 1 0 0 1 72 500 cm /Fm1 Do Q\n";

const FORM: &[u8] = b"BT /F1 10 Tf 0 0 Td (Signed: John Smith) Tj ET";

const PAGE_TWO: &[u8] = b"BT /F1 12 Tf 72 700 Td (Left text) Tj 200 0 Td (Hidden words) Tj ET\n\
q 0 0 1 rg 300 300 100 50 re f Q\n\
q 50 0 0 50 300 400 cm /Im1 Do Q\n\
q 280 280 40 40 re W n 0 1 0 rg 0 0 612 792 re f Q\n\
BT /F1 12 Tf 72 100 Td (Footer stays) Tj ET\n";

fn secret_pdf() -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /Outlines 30 0 R /Metadata 40 0 R /MarkInfo <</Marked true>>>>",
    )
    .object(2, "<</Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 612 792]>>")
    .object(
        3,
        "<</Type /Page /Parent 2 0 R /Contents 5 0 R /Annots [20 0 R] \
         /Resources <</Font <</F1 9 0 R>> /XObject <</Fm1 10 0 R>>>>>>",
    )
    .object(
        4,
        "<</Type /Page /Parent 2 0 R /Contents 6 0 R /Annots [22 0 R 23 0 R] \
         /Resources <</Font <</F1 9 0 R>> /XObject <</Im1 11 0 R>>>>>>",
    )
    .stream(5, "/Filter /FlateDecode", &zlib(PAGE_ONE))
    .stream(6, "", PAGE_TWO)
    .object(9, "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding>>")
    .stream(
        10,
        "/Type /XObject /Subtype /Form /BBox [0 0 300 50] /Resources <</Font <</F1 9 0 R>>>>",
        FORM,
    )
    .stream(
        11,
        "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        b"\x00\xFF",
    )
    .object(
        20,
        "<</Type /Annot /Subtype /Text /Rect [400 700 420 720] /Contents (Call John Smith today) \
         /AP <</N 21 0 R>>>>",
    )
    .stream(
        21,
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources <</Font <</F1 9 0 R>>>>",
        b"BT /F1 4 Tf 0 5 Td (John Smith) Tj ET",
    )
    .object(22, "<</Type /Annot /Subtype /Square /Rect [310 310 330 330] /Contents (In the box)>>")
    .object(23, "<</Type /Annot /Subtype /Square /Rect [10 10 30 30] /Contents (Outside)>>")
    .object(30, "<</Type /Outlines /First 31 0 R /Last 31 0 R /Count 1>>")
    .object(31, "<</Title (Notes on John Smith) /Parent 30 0 R /Dest [3 0 R /Fit]>>")
    .stream(
        40,
        "/Type /Metadata /Subtype /XML",
        b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><dc:creator>John Smith</dc:creator></x:xmpmeta>",
    )
    .object(41, "<</Title (Report on John Smith) /Author (Jane Roe)>>");
    pdf.xref_table("/Root 1 0 R /Info 41 0 R");
    pdf.bytes
}

pub(crate) fn secret_target() -> RedactTarget {
    text_target(SECRET)
}

pub(crate) fn text_target(text: &str) -> RedactTarget {
    RedactTarget::Text {
        text: text.to_owned(),
        ignore_case: true,
    }
}

pub(crate) fn redacted(
    base: &[u8],
    targets: &[RedactTarget],
    options: &RedactOptions,
) -> (Vec<u8>, RedactStats) {
    let source = SliceSource(base);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    let stats = redact_pdf(&doc, targets, options, &mut out).unwrap();
    let reopened = SliceSource(out.as_slice());
    let new = CosDoc::open(&reopened, no_repair()).unwrap();
    assert_eq!(
        new.revisions().len(),
        1,
        "a redaction keeps no earlier revision"
    );
    (out, stats)
}

pub(crate) fn report(bytes: &[u8], texts: &[&str]) -> RedactionReport {
    let targets: Vec<RedactTarget> = texts.iter().map(|text| text_target(text)).collect();
    verify_redaction(&SliceSource(bytes), &targets, no_repair()).unwrap()
}

pub(crate) fn places(report: &RedactionReport) -> Vec<LeakPlace> {
    report.leaks.iter().map(|leak| leak.place).collect()
}

pub(crate) fn lowercase_count(bytes: &[u8], needle: &str) -> usize {
    let lower = bytes.to_ascii_lowercase();
    let needle = needle.to_ascii_lowercase();
    lower
        .windows(needle.len())
        .filter(|window| *window == needle.as_bytes())
        .count()
}

pub(crate) fn one_page(content: &[u8]) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>",
        )
        .object(
            3,
            "<</Type /Page /Parent 2 0 R /Contents 4 0 R /Resources <</Font <</F1 5 0 R>>>>>>",
        )
        .stream(4, "", content)
        .object(
            5,
            "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding>>",
        );
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

#[test]
fn a_black_box_over_intact_text_fails_the_check() {
    let base = one_page(b"BT /F1 12 Tf 72 700 Td (Patient: John Smith) Tj ET");
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut writer = IncrementalWriter::new(&doc).unwrap();
    let cover = writer.add_stream(
        weavon_cos::Dict::new(),
        b"q 0 g 120 695 80 16 re f Q".to_vec(),
    );
    let page = doc.pages().unwrap()[0].clone();
    let mut page_dict = page.dict.clone();
    page_dict.insert(
        "Contents",
        Object::Array(vec![Object::Ref(ObjRef::new(4, 0)), Object::Ref(cover)]),
    );
    writer.set_object(page.r, Object::Dict(page_dict));
    let mut covered = Vec::new();
    writer.write_to(&mut covered).unwrap();

    let found = report(&covered, &[SECRET]);
    assert!(!found.clean);
    let places = places(&found);
    assert!(
        places.contains(&LeakPlace::PageText { page: 1 }),
        "{places:?}"
    );
    assert!(
        places
            .iter()
            .any(|place| matches!(place, LeakPlace::Bytes { .. })),
        "{places:?}"
    );
    if let Some(text) = pdftotext(&covered) {
        assert!(
            text.contains(SECRET),
            "the box hides nothing from a text reader: {text:?}"
        );
    }

    let (out, stats) = redacted(&covered, &[secret_target()], &RedactOptions::default());
    assert_eq!(stats.glyphs, SECRET.chars().count() as u64);
    assert!(report(&out, &[SECRET]).clean);
}

#[test]
fn a_redaction_passes_the_check_and_keeps_the_other_text() {
    let base = secret_pdf();
    let before = report(&base, &[SECRET]);
    assert!(!before.clean);
    let places = places(&before);
    for expected in [
        LeakPlace::PageText { page: 1 },
        LeakPlace::Object(ObjRef::new(41, 0)),
        LeakPlace::Object(ObjRef::new(20, 0)),
        LeakPlace::Object(ObjRef::new(31, 0)),
        LeakPlace::Stream(ObjRef::new(10, 0)),
        LeakPlace::Stream(ObjRef::new(40, 0)),
    ] {
        assert!(
            places.contains(&expected),
            "{expected:?} is not in {places:?}"
        );
    }

    let (out, stats) = redacted(&base, &[secret_target()], &RedactOptions::default());
    let after = report(&out, &[SECRET, "john", "smith"]);
    assert!(after.clean, "{after:?}");
    assert_eq!(lowercase_count(&out, "john"), 0);
    assert_eq!(lowercase_count(&out, "smith"), 0);
    assert!(stats.glyphs >= 4 * 10, "{stats:?}");
    assert!(stats.strings >= 3, "{stats:?}");
    assert!(stats.streams >= 1, "{stats:?}");

    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let info = doc.resolve(doc.trailer().get(b"Info").unwrap()).unwrap();
    let title = info
        .dict()
        .unwrap()
        .get(b"Title")
        .unwrap()
        .as_string()
        .unwrap()
        .bytes
        .clone();
    assert_eq!(title, b"Report on ");
    let catalog = doc.get_object(doc.root().unwrap()).unwrap();
    assert!(catalog.dict().unwrap().get(b"MarkInfo").is_some());
    let Some(text) = pdftotext(&out) else {
        return;
    };
    for kept in [
        "Patient:",
        ", born 1970",
        "Doctor:",
        "of Leeds",
        "knows",
        "Footer stays",
        "Left text",
    ] {
        assert!(text.contains(kept), "{kept} is not in {text:?}");
    }
    assert!(!text.to_lowercase().contains("john"), "{text:?}");
}

#[test]
fn a_removed_glyph_keeps_the_place_of_the_next_text() {
    let base = one_page(b"BT /F1 12 Tf 72 700 Td (Patient: John Smith, born 1970) Tj ET");
    let (out, _) = redacted(&base, &[secret_target()], &RedactOptions::default());
    let (Some(before), Some(after)) = (words(&base), words(&out)) else {
        return;
    };
    let born = |words: &[crate::poppler::Word]| {
        words
            .iter()
            .find(|word| word.text == "born")
            .map(|word| word.x_min)
    };
    let (before, after) = (born(&before).unwrap(), born(&after).unwrap());
    assert!(
        (before - after).abs() < 0.01,
        "born moved from {before} to {after}"
    );
}

#[test]
fn a_secret_of_an_earlier_revision_fails_the_check_and_passes_after_redaction() {
    let base = one_page(b"BT /F1 12 Tf 72 700 Td (Secret: John Smith) Tj ET");
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut writer = IncrementalWriter::new(&doc).unwrap();
    writer.set_stream(
        ObjRef::new(4, 0),
        weavon_cos::Dict::new(),
        b"BT /F1 12 Tf 72 700 Td (Nothing to see) Tj ET".to_vec(),
    );
    let mut updated = Vec::new();
    writer.write_to(&mut updated).unwrap();

    let found = report(&updated, &[SECRET]);
    assert!(!found.clean);
    let places = places(&found);
    assert!(
        !places.contains(&LeakPlace::PageText { page: 1 }),
        "the page shows the new text"
    );
    assert!(
        places.contains(&LeakPlace::Stream(ObjRef::new(4, 0))),
        "{places:?}"
    );
    assert!(
        places
            .iter()
            .any(|place| matches!(place, LeakPlace::Bytes { .. }))
    );

    let (out, stats) = redacted(&updated, &[secret_target()], &RedactOptions::default());
    assert_eq!(
        stats.glyphs, 0,
        "the page of the last revision has no secret"
    );
    assert!(report(&out, &[SECRET]).clean);
    assert_eq!(lowercase_count(&out, "john"), 0);
}

#[test]
fn a_secret_in_an_object_stream_or_in_utf16_fails_the_check() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>")
        .object_stream(10, &[(3, "<</Title (Notes of JOHN SMITH)>>")])
        .compressed(3, 10, 0)
        .object(
            4,
            "<</Subject <FEFF004A006F0068006E00200053006D006900740068>>>",
        );
    pdf.xref_stream(11, "/Root 1 0 R /Info 3 0 R", false);
    let found = report(&pdf.bytes, &[SECRET]);
    let places = places(&found);
    for expected in [
        LeakPlace::Object(ObjRef::new(3, 0)),
        LeakPlace::Stream(ObjRef::new(10, 0)),
        LeakPlace::Object(ObjRef::new(4, 0)),
    ] {
        assert!(
            places.contains(&expected),
            "{expected:?} is not in {places:?}"
        );
    }
    assert!(
        places
            .iter()
            .any(|place| matches!(place, LeakPlace::Bytes { .. })),
        "the hexadecimal UTF-16"
    );

    let (out, _) = redacted(&pdf.bytes, &[secret_target()], &RedactOptions::default());
    assert!(report(&out, &[SECRET]).clean);
}

#[test]
fn text_in_a_font_with_its_own_codes_fails_the_check_and_leaves_with_the_redaction() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>",
        )
        .object(
            3,
            "<</Type /Page /Parent 2 0 R /Contents 4 0 R /Resources <</Font <</F1 5 0 R>>>>>>",
        )
        .stream(
            4,
            "",
            b"BT /F1 12 Tf 72 700 Td <0102030405060708090A> Tj ET",
        )
        .object(
            5,
            "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 1 /LastChar 10 \
             /Widths [500 500 500 500 250 500 500 500 500 500] /Encoding <</Type /Encoding \
             /Differences [1 /J /o /h /n /space /S /m /i /t /h]>>>>",
        );
    pdf.xref_table("/Root 1 0 R");
    let found = report(&pdf.bytes, &[SECRET]);
    assert_eq!(places(&found), [LeakPlace::PageText { page: 1 }]);
    let (out, stats) = redacted(&pdf.bytes, &[secret_target()], &RedactOptions::default());
    assert_eq!(stats.glyphs, 10);
    assert!(report(&out, &[SECRET]).clean);
}

#[test]
fn a_region_removes_the_glyphs_paths_images_and_annotations_that_it_overlaps() {
    let region = Rect::new(250.0, 290.0, 420.0, 720.0).unwrap();
    let target = RedactTarget::Region {
        page: 2,
        rect: region,
    };
    let mut options = RedactOptions::default();
    options.label = Some("REDACTED".to_owned());
    let (out, stats) = redacted(&secret_pdf(), &[target], &options);
    assert_eq!(
        stats.glyphs,
        "Hidden words".chars().count() as u64,
        "{stats:?}"
    );
    assert_eq!(stats.images, 1, "{stats:?}");
    assert_eq!(
        stats.paths, 3,
        "the blue box, the clip and the green page: {stats:?}"
    );
    assert_eq!(stats.annotations, 1, "{stats:?}");

    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let page = &doc.pages().unwrap()[1];
    let annots = page.dict.get(b"Annots").unwrap().as_array().unwrap();
    assert_eq!(annots.len(), 1);
    let mut content = Vec::new();
    for r in page.dict.get(b"Contents").unwrap().as_array().unwrap() {
        let found = doc.get_object(r.as_reference().unwrap()).unwrap();
        content.extend(doc.decode_stream(found.as_stream().unwrap()).unwrap());
    }
    let content = String::from_utf8_lossy(&content);
    assert!(
        !content.contains("/Im1 Do") && !content.contains("0 0 1 rg\n300 300 100 50 re\nf"),
        "{content}"
    );
    assert!(
        content.contains("280 280 40 40 re\nW\nn\n0 1 0 rg\nQ"),
        "the clip stays: {content}"
    );
    assert!(content.contains("250 290 170 430 re\nf"), "{content}");
    assert!(content.contains("(REDACTED) Tj"), "{content}");
    let Some(text) = pdftotext(&out) else {
        return;
    };
    assert!(!text.contains("Hidden"), "{text:?}");
    assert!(
        text.contains("Left text") && text.contains("Footer stays") && text.contains("REDACTED"),
        "{text:?}"
    );
    assert!(
        text.contains("Patient:"),
        "page 1 does not change: {text:?}"
    );
}

#[test]
fn a_form_used_twice_is_redacted_only_where_a_region_covers_it() {
    let content = b"q 1 0 0 1 72 600 cm /Fm1 Do Q q 1 0 0 1 72 100 cm /Fm1 Do Q";
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>",
        )
        .object(
            3,
            "<</Type /Page /Parent 2 0 R /Contents 4 0 R \
             /Resources <</Font <</F1 9 0 R>> /XObject <</Fm1 10 0 R>>>>>>",
        )
        .stream(4, "", content)
        .object(9, "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
        .stream(
            10,
            "/Type /XObject /Subtype /Form /BBox [0 0 300 50] /Resources <</Font <</F1 9 0 R>>>>",
            b"BT /F1 10 Tf 0 0 Td (Stamp text) Tj ET",
        );
    pdf.xref_table("/Root 1 0 R");
    let region = Rect::new(60.0, 590.0, 400.0, 640.0).unwrap();
    let (out, stats) = redacted(
        &pdf.bytes,
        &[RedactTarget::Region {
            page: 1,
            rect: region,
        }],
        &RedactOptions::default(),
    );
    assert_eq!(stats.glyphs, 10);
    if let Some(text) = pdftotext(&out) {
        assert_eq!(text.matches("Stamp text").count(), 1, "{text:?}");
    }
}

#[test]
fn nested_forms_past_the_depth_limit_are_refused_and_a_form_cycle_is_dropped() {
    let build =
        |depth: u32, cycle: bool| {
            let mut pdf = Pdf::new();
            pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
            .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>")
            .object(
                3,
                "<</Type /Page /Parent 2 0 R /Contents 4 0 R /Resources <</XObject <</X 10 0 R>> \
                 /Font <</F1 9 0 R>>>>>>",
            )
            .stream(4, "", b"/X Do")
            .object(9, "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>");
            for level in 0..depth {
                let next = if level + 1 == depth && cycle {
                    10
                } else {
                    11 + level
                };
                let data = if level + 1 == depth && !cycle {
                    b"BT /F1 10 Tf (John Smith) Tj ET".to_vec()
                } else {
                    b"/X Do".to_vec()
                };
                pdf.stream(
                    10 + level,
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                     /Resources <</XObject <</X {next} 0 R>> /Font <</F1 9 0 R>>>>"
                    ),
                    &data,
                );
            }
            pdf.xref_table("/Root 1 0 R");
            pdf.bytes
        };
    let deep = build(12, false);
    let limits = CosLimits {
        max_depth: 8,
        ..no_repair()
    };
    let source = SliceSource(deep.as_slice());
    let doc = CosDoc::open(&source, limits).unwrap();
    let mut out = Vec::new();
    let error = redact_pdf(
        &doc,
        &[secret_target()],
        &RedactOptions::default(),
        &mut out,
    )
    .unwrap_err();
    assert!(matches!(error, CosError::Limit(Limit::Depth)), "{error:?}");
    assert!(out.is_empty());
    let (out, _) = redacted(&deep, &[secret_target()], &RedactOptions::default());
    assert!(report(&out, &[SECRET]).clean);

    let cycle = build(3, true);
    let (out, _) = redacted(&cycle, &[secret_target()], &RedactOptions::default());
    assert!(report(&out, &[SECRET]).clean);
}

#[test]
fn a_stream_that_the_check_cannot_decode_is_unchecked() {
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /PieceInfo <</A 4 0 R /B 5 0 R>>>>",
    )
    .object(2, "<</Type /Pages /Kids [] /Count 0>>")
    .stream(4, "/Filter /PrivateDecode", b"\x80\x0b\x60\x50")
    .stream(
        5,
        "/Type /XObject /Subtype /Image /Filter /DCTDecode",
        b"\xFF\xD8\xFF\xD9",
    );
    pdf.xref_table("/Root 1 0 R");
    let found = report(&pdf.bytes, &[SECRET]);
    assert!(!found.clean);
    assert!(found.leaks.is_empty());
    assert_eq!(
        found.unchecked,
        [ObjRef::new(4, 0)],
        "image data is not text"
    );
    let (out, stats) = redacted(&pdf.bytes, &[secret_target()], &RedactOptions::default());
    assert_eq!(stats.unchecked, 1, "{stats:?}");
    assert_eq!(report(&out, &[SECRET]).unchecked.len(), 1);

    let plain = one_page(b"BT /F1 12 Tf 72 700 Td (Nothing to see) Tj ET");
    let found = report(&plain, &[SECRET]);
    assert!(
        found.clean && found.leaks.is_empty() && found.unchecked.is_empty(),
        "{found:?}"
    );
    let (_, stats) = redacted(&plain, &[secret_target()], &RedactOptions::default());
    assert_eq!(stats.unchecked, 0, "{stats:?}");
}

#[test]
fn a_redaction_refuses_a_target_that_is_not_valid() {
    let base = secret_pdf();
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let rect = Rect::new(0.0, 0.0, 10.0, 10.0).unwrap();
    let mut gray = RedactOptions::default();
    gray.fill = Some([0.5, f64::NAN, 0.5]);
    let mut label = RedactOptions::default();
    label.label = Some("\u{6A5F}\u{5BC6}".to_owned());
    let cases = [
        (
            vec![RedactTarget::Text {
                text: " \n".to_owned(),
                ignore_case: false,
            }],
            RedactOptions::default(),
        ),
        (
            vec![RedactTarget::Region { page: 0, rect }],
            RedactOptions::default(),
        ),
        (
            vec![RedactTarget::Region { page: 3, rect }],
            RedactOptions::default(),
        ),
        (vec![secret_target()], gray),
        (vec![RedactTarget::Region { page: 1, rect }], label),
    ];
    for (targets, options) in cases {
        let mut out = Vec::new();
        let error = redact_pdf(&doc, &targets, &options, &mut out).unwrap_err();
        assert!(
            matches!(error, CosError::Invalid(_) | CosError::Page { .. }),
            "{error:?}"
        );
        assert!(out.is_empty());
    }
    let error = verify_redaction(
        &SliceSource(base.as_slice()),
        &[text_target(" ")],
        no_repair(),
    )
    .unwrap_err();
    assert!(matches!(error, CosError::Invalid(_)), "{error:?}");
}

#[test]
fn a_cancel_stops_a_redaction_and_a_check() {
    let base = secret_pdf();
    let token = CancelToken::new();
    let limits = CosLimits {
        cancel: Some(token.clone()),
        ..no_repair()
    };
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, limits.clone()).unwrap();
    token.cancel();
    let mut out = Vec::new();
    let error = redact_pdf(
        &doc,
        &[secret_target()],
        &RedactOptions::default(),
        &mut out,
    )
    .unwrap_err();
    assert!(matches!(error, CosError::Cancelled), "{error:?}");
    assert!(out.is_empty());
    let error = verify_redaction(&source, &[secret_target()], limits).unwrap_err();
    assert!(matches!(error, CosError::Cancelled), "{error:?}");
}

#[test]
fn the_output_cap_stops_a_redaction_before_any_byte() {
    let base = secret_pdf();
    let (full, _) = redacted(&base, &[secret_target()], &RedactOptions::default());
    let limits = CosLimits {
        max_output_len: full.len() as u64 - 1,
        ..no_repair()
    };
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, limits).unwrap();
    let mut out = Vec::new();
    let error = redact_pdf(
        &doc,
        &[secret_target()],
        &RedactOptions::default(),
        &mut out,
    )
    .unwrap_err();
    assert!(
        matches!(error, CosError::Limit(Limit::OutputLen)),
        "{error:?}"
    );
    assert!(out.is_empty());
    assert!(!contains(&full, b"Smith"));
}

#[test]
fn text_drawn_out_of_order_fails_the_check_and_leaves_with_the_redaction() {
    let base = one_page(
        b"BT /F1 12 Tf 120 700 Td (Smith) Tj ET\nBT /F1 12 Tf 72 700 Td (John ) Tj ET\n\
          BT /F1 12 Tf 72 680 Td (Next line) Tj ET",
    );
    assert!(!contains(&base, SECRET.as_bytes()));
    let found = report(&base, &[SECRET]);
    assert_eq!(places(&found), [LeakPlace::PageText { page: 1 }]);
    let (out, stats) = redacted(&base, &[secret_target()], &RedactOptions::default());
    assert_eq!(stats.glyphs, 10);
    assert!(report(&out, &[SECRET]).clean);
    if let Some(text) = pdftotext(&out) {
        assert!(
            text.contains("Next line") && !text.contains("Smith"),
            "{text:?}"
        );
    }
}

#[test]
fn replacement_text_of_marked_content_fails_the_check_and_leaves_with_its_glyphs() {
    let base = one_page(
        b"/Span <</ActualText (John Smith) /Lang (en)>> BDC\n\
          BT /F1 12 Tf 72 700 Td (J. S.) Tj ET\nEMC\nBT /F1 12 Tf 72 680 Td (Kept) Tj ET",
    );
    let found = report(&base, &[SECRET]);
    assert!(
        places(&found).contains(&LeakPlace::Stream(ObjRef::new(4, 0))),
        "{found:?}"
    );
    let (out, stats) = redacted(&base, &[secret_target()], &RedactOptions::default());
    assert_eq!(stats.strings, 1, "{stats:?}");
    assert!(report(&out, &[SECRET]).clean);
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let page = &doc.pages().unwrap()[0];
    let found = doc
        .get_object(page.dict.get_ref(b"Contents").unwrap())
        .unwrap();
    let content = doc.decode_stream(found.as_stream().unwrap()).unwrap();
    assert!(
        contains(&content, b"/Span <</Lang (en)>> BDC"),
        "{}",
        String::from_utf8_lossy(&content)
    );
}
