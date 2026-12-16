use weavon_core::byte_source::SliceSource;
use weavon_core::shared::sha256;
use weavon_cos::{
    CosDoc, CosError, CosLimits, Dict, IncrementalWriter, Indirect, Limit, Name, ObjRef, Object,
    PdfString, XrefEntry, XrefKind,
};

use crate::common::{CATALOG, PAGES, Pdf, Refusing, Sparse, no_repair};

fn literal(text: &str) -> Object {
    Object::String(PdfString::literal(text.as_bytes().to_vec()))
}

fn value(doc: &CosDoc<'_>, r: ObjRef) -> Object {
    doc.get_object(r).unwrap().as_object().unwrap().clone()
}

fn update(base: &[u8], change: impl FnOnce(&mut IncrementalWriter<'_, '_>)) -> Vec<u8> {
    let source = SliceSource(base);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut writer = IncrementalWriter::new(&doc).unwrap();
    change(&mut writer);
    let mut out = Vec::new();
    writer.write_to(&mut out).unwrap();
    out
}

fn table_base() -> (Vec<u8>, u64) {
    let mut pdf = Pdf::with_catalog();
    pdf.object(3, "(old)")
        .object(4, "(gone)")
        .object(5, "<</Producer (test)>>");
    let xref = pdf.xref_table("/Root 1 0 R /Info 5 0 R /ID [<0102> <0304>]");
    (pdf.bytes, xref)
}

#[test]
fn an_update_keeps_each_source_byte_and_reads_back_each_change() {
    let (base, base_xref) = table_base();
    let mut added = (ObjRef::new(0, 0), ObjRef::new(0, 0));
    let out = update(&base, |writer| {
        writer.set_object(ObjRef::new(3, 0), literal("new"));
        writer.free_object(ObjRef::new(4, 0));
        added.0 = writer.add_object(Object::Int(42));
        let mut dict = Dict::new();
        dict.insert("Type", Object::Name(Name::from("Test")));
        added.1 = writer.add_stream(dict, b"payload".to_vec());
    });
    assert_eq!(&out[..base.len()], &base[..]);
    assert_eq!(sha256(&out[..base.len()]), sha256(&base));

    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert_eq!(added, (ObjRef::new(6, 0), ObjRef::new(7, 0)));
    assert_eq!(value(&doc, ObjRef::new(3, 0)), literal("new"));
    assert_eq!(value(&doc, ObjRef::new(4, 0)), Object::Null);
    assert_eq!(
        doc.xref_entry(4),
        Some(XrefEntry::Free {
            next: 0,
            generation: 1
        })
    );
    assert_eq!(
        doc.xref_entry(0),
        Some(XrefEntry::Free {
            next: 4,
            generation: 65535
        })
    );
    assert_eq!(value(&doc, added.0), Object::Int(42));
    let Indirect::Stream(stream) = doc.get_object(added.1).unwrap() else {
        panic!("object 7 is not a stream");
    };
    assert!(stream.dict.has_name(b"Type", b"Test"));
    assert_eq!(doc.decode_stream(&stream).unwrap(), b"payload");
    assert_eq!(
        value(&doc, ObjRef::new(5, 0))
            .as_dict()
            .unwrap()
            .get(b"Producer"),
        Some(&literal("test"))
    );
    assert!(
        value(&doc, ObjRef::new(1, 0))
            .as_dict()
            .unwrap()
            .has_name(b"Type", b"Catalog")
    );

    assert_eq!(doc.revisions().len(), 2);
    assert!(
        matches!(doc.revisions()[0].xref, XrefKind::Table { offset } if offset > base.len() as u64)
    );
    assert_eq!(doc.trailer().get_int(b"Prev"), Some(base_xref as i64));
    assert_eq!(doc.size(), 8);
    assert_eq!(
        (doc.root(), doc.info()),
        (Some(ObjRef::new(1, 0)), Some(ObjRef::new(5, 0)))
    );
    let (first, second) = doc.id().unwrap();
    assert_eq!(first.bytes, [1, 2]);
    assert_eq!(second.bytes.len(), 16);
}

#[test]
fn an_update_of_an_xref_stream_file_writes_an_xref_stream() {
    let mut pdf = Pdf::new();
    pdf.object(1, CATALOG)
        .object_stream(10, &[(2, PAGES), (3, "(packed)")]);
    let base_xref = pdf.xref_stream(11, "/Root 1 0 R", true);
    let base = pdf.bytes;
    let out = update(&base, |writer| {
        writer.set_object(ObjRef::new(3, 0), literal("unpacked"))
    });
    assert!(out.starts_with(&base));
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert!(matches!(doc.revisions()[0].xref, XrefKind::Stream { .. }));
    assert_eq!(doc.trailer().get_int(b"Prev"), Some(base_xref as i64));
    assert_eq!(value(&doc, ObjRef::new(3, 0)), literal("unpacked"));
    assert!(
        value(&doc, ObjRef::new(2, 0))
            .as_dict()
            .unwrap()
            .has_name(b"Type", b"Pages")
    );
    assert_eq!(doc.id().map(|(first, second)| first == second), Some(true));
}

#[test]
fn a_second_update_chains_over_the_first() {
    let (base, _) = table_base();
    let once = update(&base, |writer| {
        writer.set_object(ObjRef::new(3, 0), literal("once"))
    });
    let twice = update(&once, |writer| {
        writer.add_object(literal("twice"));
    });
    assert!(twice.starts_with(&once));
    let source = SliceSource(twice.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert_eq!(doc.revisions().len(), 3);
    let offsets: Vec<u64> = doc
        .revisions()
        .iter()
        .map(|revision| match revision.xref {
            XrefKind::Table { offset } => offset,
            other => panic!("not a table: {other:?}"),
        })
        .collect();
    assert_eq!(doc.trailer().get_int(b"Prev"), Some(offsets[1] as i64));
    assert_eq!(
        doc.revisions()[1].trailer.get_int(b"Prev"),
        Some(offsets[2] as i64)
    );
    assert_eq!(value(&doc, ObjRef::new(3, 0)), literal("once"));
    assert_eq!(value(&doc, ObjRef::new(6, 0)), literal("twice"));
    let id = |doc: &CosDoc<'_>| {
        doc.id()
            .map(|(first, second)| (first.clone(), second.clone()))
    };
    let once_source = SliceSource(once.as_slice());
    let once_doc = CosDoc::open(&once_source, no_repair()).unwrap();
    assert_eq!(id(&doc).unwrap().0, id(&once_doc).unwrap().0);
    assert_ne!(id(&doc).unwrap().1, id(&once_doc).unwrap().1);
}

#[test]
fn the_writer_writes_the_same_bytes_each_time() {
    let (base, _) = table_base();
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut writer = IncrementalWriter::new(&doc).unwrap();
    writer.add_object(Object::Bool(true));
    let (mut first, mut second) = (Vec::new(), Vec::new());
    writer.write_to(&mut first).unwrap();
    writer.write_to(&mut second).unwrap();
    assert_eq!(first, second);
}

#[test]
fn a_source_with_no_final_end_of_line_gets_one_before_the_update() {
    let (mut base, _) = table_base();
    assert_eq!(base.pop(), Some(b'\n'));
    let out = update(&base, |writer| {
        writer.set_object(ObjRef::new(3, 0), literal("after"))
    });
    assert!(out.starts_with(&base));
    assert_eq!(out[base.len()], b'\n');
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert_eq!(value(&doc, ObjRef::new(3, 0)), literal("after"));
}

#[test]
fn a_repaired_file_takes_no_update() {
    let (mut base, _) = table_base();
    let at = base
        .windows(9)
        .rposition(|window| window == b"startxref")
        .unwrap();
    base.truncate(at);
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, CosLimits::default()).unwrap();
    assert_eq!(doc.revisions()[0].xref, XrefKind::Repaired);
    assert!(matches!(
        IncrementalWriter::new(&doc),
        Err(CosError::DamagedXref)
    ));
}

#[test]
fn a_file_with_no_complete_footer_takes_no_update() {
    let (base, _) = table_base();
    let cut = base.strip_suffix(b"%%EOF\n").unwrap().to_vec();
    let mut junk = base.clone();
    junk.extend_from_slice(b"junk\n");
    for bytes in [cut, junk] {
        let source = SliceSource(bytes.as_slice());
        let doc = CosDoc::open(&source, no_repair()).unwrap();
        assert!(matches!(
            IncrementalWriter::new(&doc),
            Err(CosError::DamagedXref)
        ));
    }
    let mut spaced = base;
    spaced.extend_from_slice(b"\r\n\0 ");
    let source = SliceSource(spaced.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert!(IncrementalWriter::new(&doc).is_ok());
}

fn free_list(doc: &CosDoc<'_>) -> Vec<u32> {
    let mut list = vec![0];
    while let Some(XrefEntry::Free { next, .. }) = doc.xref_entry(*list.last().unwrap()) {
        if next == 0 || list.len() > 16 {
            break;
        }
        list.push(next);
    }
    list
}

#[test]
fn an_update_keeps_the_free_list_of_the_source() {
    let mut pdf = Pdf::with_catalog();
    pdf.object(3, "(three)")
        .object(5, "(five)")
        .free_linked(0, 65535, 4)
        .free_linked(4, 1, 6)
        .free(6, 1);
    pdf.xref_table("/Root 1 0 R");
    let base = pdf.bytes;
    let source = SliceSource(base.as_slice());
    assert_eq!(
        free_list(&CosDoc::open(&source, no_repair()).unwrap()),
        [0, 4, 6]
    );

    let freed = update(&base, |writer| writer.free_object(ObjRef::new(5, 0)));
    let source = SliceSource(freed.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert_eq!(free_list(&doc), [0, 5, 4, 6]);

    let reused = update(&base, |writer| {
        writer.set_object(ObjRef::new(6, 1), literal("six"));
        writer.free_object(ObjRef::new(5, 0));
    });
    let source = SliceSource(reused.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert_eq!(free_list(&doc), [0, 5, 4]);
    assert_eq!(value(&doc, ObjRef::new(6, 1)), literal("six"));
}

#[test]
fn an_object_number_past_the_u32_range_is_refused_before_any_output() {
    let (base, _) = table_base();
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut writer = IncrementalWriter::new(&doc).unwrap();
    writer.set_object(ObjRef::new(u32::MAX - 1, 0), Object::Int(1));
    let mut out = Vec::new();
    writer.write_to(&mut out).unwrap();
    let updated = SliceSource(out.as_slice());
    let updated = CosDoc::open(&updated, no_repair()).unwrap();
    assert_eq!(updated.size(), u32::MAX);
    assert_eq!(
        value(&updated, ObjRef::new(u32::MAX - 1, 0)),
        Object::Int(1)
    );

    writer.add_object(Object::Int(2));
    let mut refusing = Refusing { offered: 0 };
    assert!(matches!(
        writer.write_to(&mut refusing),
        Err(CosError::Overflow(_))
    ));
    assert_eq!(refusing.offered, 0);

    let mut pdf = Pdf::new();
    pdf.object(1, CATALOG).object(2, PAGES);
    pdf.xref_stream(3, "/Root 1 0 R", false);
    let source = SliceSource(pdf.bytes.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut writer = IncrementalWriter::new(&doc).unwrap();
    writer.set_object(ObjRef::new(u32::MAX - 1, 0), Object::Int(1));
    let mut refusing = Refusing { offered: 0 };
    assert!(matches!(
        writer.write_to(&mut refusing),
        Err(CosError::Overflow(_))
    ));
    assert_eq!(refusing.offered, 0);
}

#[test]
fn an_offset_past_ten_digits_is_refused_for_a_table_before_any_output() {
    let origin = 10_000_000_000;
    let mut pdf = Pdf::at(origin);
    pdf.object(1, CATALOG).object(2, PAGES);
    pdf.xref_table("/Root 1 0 R");
    let source = Sparse {
        head: b"%PDF-1.7\n".to_vec(),
        len: origin + pdf.bytes.len() as u64,
        tail: pdf.bytes,
    };
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut writer = IncrementalWriter::new(&doc).unwrap();
    writer.add_object(Object::Int(1));
    let mut refusing = Refusing { offered: 0 };
    assert!(matches!(
        writer.write_to(&mut refusing),
        Err(CosError::Overflow(_))
    ));
    assert_eq!(refusing.offered, 0);
}

#[test]
fn two_updates_that_free_different_objects_get_different_ids() {
    let (with_id, _) = table_base();
    let mut pdf = Pdf::with_catalog();
    pdf.object(3, "(three)").object(4, "(four)");
    pdf.xref_table("/Root 1 0 R");
    let without_id = pdf.bytes;
    for base in [with_id, without_id] {
        let ids: Vec<(PdfString, PdfString)> = [3, 4]
            .map(|num| update(&base, |writer| writer.free_object(ObjRef::new(num, 0))))
            .iter()
            .map(|out| {
                let source = SliceSource(out.as_slice());
                let doc = CosDoc::open(&source, no_repair()).unwrap();
                let (first, second) = doc.id().unwrap();
                (first.clone(), second.clone())
            })
            .collect();
        assert_ne!(ids[0].1, ids[1].1);
    }
}

#[test]
fn an_update_past_the_output_cap_is_refused_before_any_output() {
    let mut stream_base = Pdf::with_catalog();
    stream_base.object(3, "(old)");
    stream_base.xref_stream(11, "/Root 1 0 R", true);
    for base in [table_base().0, stream_base.bytes] {
        let source = SliceSource(base.as_slice());
        let doc = CosDoc::open(&source, no_repair()).unwrap();
        let mut writer = IncrementalWriter::new(&doc).unwrap();
        writer.add_object(Object::Int(7));
        let mut full = Vec::new();
        writer.write_to(&mut full).unwrap();
        let exact = full.len() as u64;

        for (cap, fits) in [(exact, true), (exact - 1, false)] {
            let limits = CosLimits {
                max_output_len: cap,
                ..no_repair()
            };
            let doc = CosDoc::open(&source, limits).unwrap();
            let mut writer = IncrementalWriter::new(&doc).unwrap();
            writer.add_object(Object::Int(7));
            let mut out = Vec::new();
            let result = writer.write_to(&mut out);
            if fits {
                assert_eq!(out, full);
            } else {
                assert!(
                    matches!(result, Err(CosError::Limit(Limit::OutputLen))),
                    "{result:?}"
                );
                assert!(out.is_empty(), "{} bytes before the error", out.len());
            }
        }
    }
}
