use weavon_core::byte_source::SliceSource;
use weavon_cos::{CosDoc, CosError, Indirect, ObjRef, Object, PdfString};

use crate::common::{CATALOG, PAGES, Pdf, no_repair};

fn object_stream_file(first: usize, data: &str, objects: &[u32]) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(1, CATALOG).object(2, PAGES);
    for (index, &num) in objects.iter().enumerate() {
        pdf.compressed(num, 10, index as u16);
    }
    pdf.raw_object_stream(10, objects.len(), first, data);
    pdf.xref_stream(11, "/Root 1 0 R", false);
    pdf.bytes
}

fn get(bytes: &[u8], num: u32) -> Result<Indirect, CosError> {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair())?;
    doc.get_object(ObjRef::new(num, 0))
}

#[test]
fn each_object_of_an_object_stream_reads_from_its_own_bytes() {
    let bytes = object_stream_file(8, "3 0 4 7 (three) 44", &[3, 4]);
    assert_eq!(
        get(&bytes, 3).unwrap(),
        Indirect::Object(Object::String(PdfString::literal(b"three".to_vec())))
    );
    assert_eq!(get(&bytes, 4).unwrap(), Indirect::Object(Object::Int(44)));
}

#[test]
fn a_damaged_object_stream_header_is_malformed() {
    let cases: [(&str, usize, &str, &[u32], u32); 5] = [
        (
            "the entry names another object",
            8,
            "3 0 4 7 (three) 44",
            &[4, 3],
            4,
        ),
        (
            "an object runs into the next one",
            8,
            "3 0 4 5 [1 2 3]",
            &[3, 4],
            3,
        ),
        (
            "an object leaves bytes to the next one",
            8,
            "3 0 4 5 [1 2 3]",
            &[3, 4],
            4,
        ),
        (
            "/First points into the header",
            0,
            "3 0 4 7 (three) 44",
            &[3, 4],
            3,
        ),
        ("the offsets go down", 8, "3 3 4 0 44 (three)", &[3, 4], 3),
    ];
    for (case, first, data, objects, num) in cases {
        let bytes = object_stream_file(first, data, objects);
        let error = get(&bytes, num).unwrap_err();
        assert!(
            matches!(error, CosError::Malformed { .. }),
            "{case} gave {error:?}"
        );
    }
}
