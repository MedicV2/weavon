use weavon_core::byte_source::SliceSource;
use weavon_cos::{CosLimits, LeakPlace, ObjRef, RedactOptions, RedactTarget, verify_redaction};

use crate::common::{Pdf, no_repair, zlib};
use crate::redact::{SECRET, lowercase_count, places, redacted, report, secret_target};

const HELVETICA: &str =
    "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding>>";

fn flate_page(content: &[u8]) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>",
        )
        .object(
            3,
            "<</Type /Page /Parent 2 0 R /Contents 4 0 R /Resources <</Font <</F1 9 0 R>>>>>>",
        )
        .stream(4, "/Filter /FlateDecode", &zlib(content))
        .object(9, HELVETICA);
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

fn text(text: &str) -> RedactTarget {
    RedactTarget::Text {
        text: text.to_owned(),
        ignore_case: true,
    }
}

#[test]
fn an_xml_entity_in_the_xmp_hides_no_text_from_the_check_or_the_redaction() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R /Metadata 40 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>")
        .stream(
            40,
            "/Type /Metadata /Subtype /XML",
            b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><dc:title>Research &amp; Development</dc:title>\
              <dc:subject>R&#38;D and &#x52;&#x26;&#x44;</dc:subject></x:xmpmeta>",
        );
    pdf.xref_table("/Root 1 0 R");
    let patterns = ["Research & Development", "R&D"];
    let found = report(&pdf.bytes, &patterns);
    assert!(!found.clean, "{found:?}");
    for pattern in 0..patterns.len() {
        assert!(
            found.leaks.iter().any(|leak| leak.target == pattern
                && leak.place == LeakPlace::Stream(ObjRef::new(40, 0))),
            "{found:?}"
        );
    }
    let (out, stats) = redacted(
        &pdf.bytes,
        &[text(patterns[0]), text(patterns[1])],
        &RedactOptions::default(),
    );
    assert_eq!(stats.streams, 1, "{stats:?}");
    let after = report(&out, &patterns);
    assert!(after.clean, "{after:?}");
    assert_eq!(lowercase_count(&out, "research"), 0);
    assert_eq!(lowercase_count(&out, "<dc:subject> and </dc:subject>"), 1);
}

#[test]
fn a_character_reference_with_leading_zeros_hides_no_text_from_the_check_or_the_redaction() {
    let pattern = "Research & Development";
    for reference in ["&#000000000038;", "&#x000000000026;"] {
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R /Metadata 40 0 R>>")
            .object(2, "<</Type /Pages /Kids [] /Count 0>>")
            .stream(
                40,
                "/Type /Metadata /Subtype /XML",
                format!(
                    "<x:xmpmeta xmlns:x='adobe:ns:meta/'>\
                     <dc:title>Research {reference} Development</dc:title></x:xmpmeta>"
                )
                .as_bytes(),
            );
        pdf.xref_table("/Root 1 0 R");
        let found = report(&pdf.bytes, &[pattern]);
        assert!(
            places(&found).contains(&LeakPlace::Stream(ObjRef::new(40, 0))),
            "{reference}: {found:?}"
        );
        let (out, stats) = redacted(&pdf.bytes, &[text(pattern)], &RedactOptions::default());
        assert_eq!(stats.streams, 1, "{reference}: {stats:?}");
        let after = report(&out, &[pattern]);
        assert!(after.clean, "{reference}: {after:?}");
        assert_eq!(lowercase_count(&out, "research"), 0);
        assert_eq!(lowercase_count(&out, "<dc:title></dc:title>"), 1);
    }
}

#[test]
fn replacement_text_in_a_compressed_content_stream_fails_the_check() {
    let base = flate_page(
        b"/Span <</ActualText <FEFF004A006F0068006E00200053006D006900740068>>> BDC\n\
          BT /F1 12 Tf 72 700 Td (J. S.) Tj ET EMC",
    );
    let found = report(&base, &[SECRET]);
    assert!(!found.clean, "{found:?}");
    assert!(
        places(&found).contains(&LeakPlace::PageText { page: 1 }),
        "{found:?}"
    );
}

#[test]
fn a_form_past_the_depth_limit_or_content_that_does_not_parse_is_unchecked() {
    let hidden: &[u8] = b"BT /F1 10 Tf <4A6F686E20536D697468> Tj ET";
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>",
        )
        .object(
            3,
            "<</Type /Page /Parent 2 0 R /Contents 4 0 R \
             /Resources <</XObject <</X 10 0 R>> /Font <</F1 9 0 R>>>>>>",
        )
        .stream(4, "", b"/X Do")
        .object(9, HELVETICA);
    let depth = 12;
    for level in 0..depth {
        let data = if level + 1 == depth {
            zlib(hidden)
        } else {
            zlib(b"/X Do")
        };
        pdf.stream(
            10 + level,
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Filter /FlateDecode \
                 /Resources <</XObject <</X {} 0 R>> /Font <</F1 9 0 R>>>>",
                11 + level
            ),
            &data,
        );
    }
    pdf.xref_table("/Root 1 0 R");
    let limits = CosLimits {
        max_depth: 8,
        ..no_repair()
    };
    let found = verify_redaction(
        &SliceSource(pdf.bytes.as_slice()),
        &[secret_target()],
        limits,
    )
    .unwrap();
    assert!(!found.clean, "{found:?}");
    assert!(!found.unchecked.is_empty(), "{found:?}");
    let full = report(&pdf.bytes, &[SECRET]);
    assert!(
        places(&full).contains(&LeakPlace::PageText { page: 1 }),
        "{full:?}"
    );

    let broken = flate_page(b"BT /F1 12 Tf 72 700 Td <4A6F686E20536D697468> Tj ET (open");
    let found = report(&broken, &[SECRET]);
    assert!(!found.clean, "{found:?}");
    assert_eq!(found.unchecked, [ObjRef::new(4, 0)], "{found:?}");
}

#[test]
fn a_later_revision_that_reuses_the_length_or_the_filter_object_of_an_old_stream_hides_nothing() {
    let secret = zlib(b"Notes on John Smith");
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /PieceInfo <</A <</Private 4 0 R>>>>>>",
    )
    .object(2, "<</Type /Pages /Kids [] /Count 0>>")
    .stream_with_length(4, "/Filter 6 0 R", "5 0 R", &secret)
    .object(5, &secret.len().to_string())
    .object(6, "/FlateDecode");
    pdf.xref_table("/Root 1 0 R");
    pdf.stream(4, "", b"clean").object(6, "null");
    pdf.xref_table("/Root 1 0 R");
    let found = report(&pdf.bytes, &[SECRET]);
    assert!(!found.clean, "{found:?}");
    assert!(
        found.unchecked.contains(&ObjRef::new(4, 0)),
        "the old stream has a filter of another revision: {found:?}"
    );

    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /PieceInfo <</A <</Private 4 0 R>>>>>>",
    )
    .object(2, "<</Type /Pages /Kids [] /Count 0>>")
    .stream_with_length(4, "/Filter /FlateDecode", "5 0 R", &secret)
    .object(5, &secret.len().to_string());
    pdf.xref_table("/Root 1 0 R");
    pdf.stream(4, "", b"clean").object(5, ">>");
    pdf.xref_table("/Root 1 0 R");
    let found = report(&pdf.bytes, &[SECRET]);
    assert!(!found.clean, "{found:?}");
    assert!(
        places(&found).contains(&LeakPlace::Stream(ObjRef::new(4, 0))),
        "{found:?}"
    );
    assert!(found.unchecked.contains(&ObjRef::new(5, 0)), "{found:?}");
}

#[test]
fn an_orphan_stream_whose_filter_object_a_later_revision_replaces_is_unchecked() {
    let secret = zlib(b"Notes on John Smith");
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /PieceInfo <</A <</Private 4 0 R>>>>>>",
    )
    .object(2, "<</Type /Pages /Kids [] /Count 0>>")
    .stream(4, "/Filter 6 0 R", &secret)
    .object(6, "/FlateDecode");
    pdf.xref_table("/Root 1 0 R");
    let found = report(&pdf.bytes, &[SECRET]);
    assert!(
        places(&found).contains(&LeakPlace::Stream(ObjRef::new(4, 0))),
        "{found:?}"
    );
    assert!(found.unchecked.is_empty(), "{found:?}");
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(6, "null");
    pdf.xref_table("/Root 1 0 R");
    let found = report(&pdf.bytes, &[SECRET]);
    assert!(!found.clean, "{found:?}");
    assert_eq!(found.unchecked, [ObjRef::new(4, 0)], "{found:?}");

    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /PieceInfo <</A <</Private 4 0 R>>>>>>",
    )
    .object(2, "<</Type /Pages /Kids [] /Count 0>>")
    .stream_with_length(4, "/Filter 6 0 R", "5 0 R", &zlib(b"Notes on Jane Roe"))
    .object(5, &zlib(b"Notes on Jane Roe").len().to_string())
    .object(6, "/FlateDecode");
    pdf.xref_table("/Root 1 0 R");
    let found = report(&pdf.bytes, &[SECRET]);
    assert!(found.clean, "{found:?}");

    let objects = zlib(b"2 0 <</Type /Pages /Kids [] /Count 0>>");
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .compressed(2, 5, 0)
        .stream_with_length(
            5,
            "/Type /ObjStm /N 1 /First 4 /Filter /FlateDecode",
            "6 0 R",
            &objects,
        )
        .object(6, &objects.len().to_string());
    pdf.xref_stream(7, "/Root 1 0 R", false);
    let found = report(&pdf.bytes, &[SECRET]);
    assert!(found.clean, "{found:?}");
}

#[test]
fn the_check_keeps_a_bounded_list_of_byte_offsets() {
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /PieceInfo <</A <</Private 4 0 R>>>>>>",
    )
    .object(2, "<</Type /Pages /Kids [] /Count 0>>")
    .stream(4, "", &b"John Smith ".repeat(1000));
    pdf.xref_table("/Root 1 0 R");
    let found = report(&pdf.bytes, &[SECRET]);
    assert!(!found.clean);
    let offsets = found
        .leaks
        .iter()
        .filter(|leak| matches!(leak.place, LeakPlace::Bytes { .. }))
        .count();
    assert_eq!(offsets, 32, "{offsets} byte offsets");
}
