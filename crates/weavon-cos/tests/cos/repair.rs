use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosError, CosLimits, Limit, ObjRef, Object, PdfString, XrefEntry, XrefKind,
};

use crate::common::{CATALOG, Counting, PAGES, Pdf, no_repair};

fn literal(text: &str) -> Object {
    Object::String(PdfString::literal(text.as_bytes().to_vec()))
}

fn value(doc: &CosDoc<'_>, num: u32) -> Object {
    doc.get_object(ObjRef::new(num, 0))
        .unwrap()
        .as_object()
        .unwrap()
        .clone()
}

fn replace_last(bytes: &mut Vec<u8>, from: &[u8], to: &[u8]) {
    let at = bytes
        .windows(from.len())
        .rposition(|window| window == from)
        .unwrap();
    bytes.splice(at..at + from.len(), to.iter().copied());
}

#[test]
fn a_damaged_startxref_value_is_repaired_by_a_scan() {
    let mut pdf = Pdf::with_catalog();
    pdf.object(3, "(first)");
    pdf.xref_table("/Root 1 0 R /Info 3 0 R");
    pdf.object(3, "(second)");
    let xref = pdf.xref_table("/Root 1 0 R /Info 3 0 R");
    let mut bytes = pdf.bytes;
    replace_last(
        &mut bytes,
        format!("startxref\n{xref}").as_bytes(),
        b"startxref\n7",
    );
    let source = SliceSource(bytes);
    assert!(matches!(
        CosDoc::open(&source, no_repair()),
        Err(CosError::Malformed { .. })
    ));
    let doc = CosDoc::open(&source, CosLimits::default()).unwrap();
    assert_eq!(doc.revisions().len(), 1);
    assert_eq!(doc.revisions()[0].xref, XrefKind::Repaired);
    assert_eq!(doc.root(), Some(ObjRef::new(1, 0)));
    assert_eq!(doc.info(), Some(ObjRef::new(3, 0)));
    assert_eq!(doc.trailer().get_int(b"Size"), Some(4));
    assert_eq!(value(&doc, 3), literal("second"));
}

#[test]
fn a_repair_scan_refuses_a_file_that_an_older_trailer_encrypts() {
    let mut pdf = Pdf::with_catalog();
    pdf.object(9, "<</Filter /Standard /V 2>>");
    pdf.xref_table("/Root 1 0 R /Encrypt 9 0 R");
    pdf.object(3, "(plain)");
    let xref = pdf.xref_table("/Root 1 0 R");
    let mut bytes = pdf.bytes;
    replace_last(
        &mut bytes,
        format!("startxref\n{xref}").as_bytes(),
        b"startxref\n7",
    );
    let source = SliceSource(bytes);
    assert!(matches!(
        CosDoc::open(&source, CosLimits::default()),
        Err(CosError::Encrypted)
    ));
}

#[test]
fn a_repair_scan_refuses_a_file_that_an_older_xref_stream_encrypts() {
    let mut pdf = Pdf::with_catalog();
    pdf.object(9, "<</Filter /Standard /V 2>>");
    pdf.xref_stream(10, "/Root 1 0 R /Encrypt 9 0 R", false);
    pdf.object(3, "(plain)");
    pdf.xref_stream(11, "/Root 1 0 R", false);
    let source = SliceSource(damaged_startxref(pdf.bytes));
    assert!(matches!(
        CosDoc::open(&source, CosLimits::default()),
        Err(CosError::Encrypted)
    ));
}

fn damaged_startxref(mut bytes: Vec<u8>) -> Vec<u8> {
    let at = bytes
        .windows(b"startxref".len())
        .rposition(|window| window == b"startxref")
        .unwrap();
    bytes.truncate(at);
    bytes.extend_from_slice(b"startxref\n7\n%%EOF\n");
    bytes
}

#[test]
fn a_file_with_no_xref_and_no_trailer_finds_its_catalog() {
    let mut bytes = b"%PDF-1.4\n".to_vec();
    bytes.extend_from_slice(
        format!("1 0 obj\n{PAGES}\nendobj\n7 0 obj\n{CATALOG}endobj\n").as_bytes(),
    );
    bytes
        .extend_from_slice(b"2 0 obj<</Type /Pages /Kids [] /Count 0>>endobj 3 0 obj (x) endobj\n");
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, CosLimits::default()).unwrap();
    assert_eq!(doc.root(), Some(ObjRef::new(7, 0)));
    assert_eq!(value(&doc, 3), literal("x"));
    assert!(
        value(&doc, 2)
            .as_dict()
            .unwrap()
            .has_name(b"Type", b"Pages")
    );
}

#[test]
fn a_repair_scan_lists_the_objects_of_each_object_stream() {
    let mut pdf = Pdf::new();
    pdf.object(1, CATALOG)
        .object_stream(10, &[(2, PAGES), (3, "(packed)")]);
    pdf.xref_stream(11, "/Root 1 0 R", true);
    let mut bytes = pdf.bytes;
    replace_last(&mut bytes, b"startxref", b"startxrex");
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, CosLimits::default()).unwrap();
    assert_eq!(
        doc.xref_entry(3),
        Some(XrefEntry::Compressed {
            stream: 10,
            index: 1
        })
    );
    assert_eq!(value(&doc, 3), literal("packed"));
    assert_eq!(doc.root(), Some(ObjRef::new(1, 0)));
}

#[test]
fn a_wrong_catalog_offset_falls_back_to_the_scan() {
    let mut pdf = Pdf::with_catalog();
    pdf.xref_table("/Root 1 0 R");
    let mut bytes = pdf.bytes;
    let catalog = bytes
        .windows(7)
        .position(|window| window == b"1 0 obj")
        .unwrap();
    let entry = format!("{catalog:010} 00000 n");
    replace_last(
        &mut bytes,
        entry.as_bytes(),
        format!("{:010} 00000 n", catalog + 1).as_bytes(),
    );
    let source = SliceSource(bytes);
    assert!(matches!(
        CosDoc::open(&source, no_repair()),
        Err(CosError::Malformed { .. })
    ));
    let doc = CosDoc::open(&source, CosLimits::default()).unwrap();
    assert_eq!(doc.revisions()[0].xref, XrefKind::Repaired);
    assert!(
        value(&doc, 1)
            .as_dict()
            .unwrap()
            .has_name(b"Type", b"Catalog")
    );
}

#[test]
fn a_scan_with_no_catalog_is_malformed() {
    let source = SliceSource(&b"%PDF-1.4\n1 0 obj (only) endobj\n"[..]);
    assert!(matches!(
        CosDoc::open(&source, CosLimits::default()),
        Err(CosError::Malformed { .. })
    ));
}

fn damaged(pdf: Pdf) -> Vec<u8> {
    let mut bytes = pdf.bytes;
    bytes.extend_from_slice(b"%%EOF\n");
    bytes
}

#[test]
fn a_flood_of_trailer_keywords_reads_a_bounded_part_of_the_file() {
    let mut pdf = Pdf::with_catalog();
    pdf.bytes
        .extend_from_slice("trailer x\n".repeat(50_000).as_bytes());
    let bytes = damaged(pdf);
    let source = Counting::new(SliceSource(bytes.as_slice()));
    let doc = CosDoc::open(&source, CosLimits::default()).unwrap();
    assert_eq!(doc.root(), Some(ObjRef::new(1, 0)));
    let len = bytes.len() as u64;
    assert!(
        source.bytes_read() < 2 * len,
        "read {} bytes of {len}",
        source.bytes_read()
    );
}

#[test]
fn the_repair_stops_at_the_first_object_stream_that_passes_max_objects() {
    let limits = || CosLimits {
        max_objects: 10,
        ..CosLimits::default()
    };
    let mut pdf = Pdf::with_catalog();
    let header = format!("{}4 4 5 8 ", "3 0 ".repeat(8));
    let packed = format!("{header}(a) (b) (c)");
    pdf.raw_object_stream(10, 10, header.len(), &packed);
    let source = SliceSource(damaged(pdf));
    let doc = CosDoc::open(&source, limits()).unwrap();
    assert_eq!(value(&doc, 4), literal("b"));

    let mut pdf = Pdf::with_catalog();
    let header: String = (100..108).map(|num| format!("{num} 0 ")).collect();
    pdf.raw_object_stream(10, 8, header.len(), &format!("{header}(x)"));
    let big = format!("200 0 (big){}", " ".repeat(4 << 20));
    pdf.raw_object_stream(11, 1, 6, &big);
    let bytes = damaged(pdf);
    let len = bytes.len() as u64;
    let source = Counting::new(SliceSource(bytes));
    assert!(matches!(
        CosDoc::open(&source, limits()),
        Err(CosError::Limit(Limit::Objects))
    ));
    assert!(
        source.bytes_read() < len * 3 / 2,
        "read {} bytes of {len}",
        source.bytes_read()
    );
}

#[test]
fn a_trailer_candidate_that_passes_a_limit_stops_the_repair() {
    let mut pdf = Pdf::with_catalog();
    pdf.bytes.extend_from_slice(b"trailer\n");
    pdf.bytes.extend_from_slice("[".repeat(300).as_bytes());
    let source = SliceSource(damaged(pdf));
    assert!(matches!(
        CosDoc::open(&source, CosLimits::default()),
        Err(CosError::Limit(Limit::Depth))
    ));
}
