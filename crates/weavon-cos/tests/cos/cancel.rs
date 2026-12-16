use std::fmt::Debug;

use flate2::Compression;
use weavon_core::CancelToken;
use weavon_core::byte_source::SliceSource;
use weavon_cos::{CosDoc, CosError, CosLimits, ObjRef};

use crate::common::{Pdf, Tripwire, no_repair, position, zlib_at};

const MIB: u64 = 1 << 20;
const AFTER_CANCEL: u64 = 128 << 10;

struct Run {
    source: Tripwire<SliceSource<Vec<u8>>>,
    limits: CosLimits,
}

fn run(bytes: Vec<u8>, start: u64, pass: usize, limits: CosLimits) -> Run {
    let token = CancelToken::new();
    let source = Tripwire::new(SliceSource(bytes), token.clone(), start + MIB, pass);
    Run {
        source,
        limits: CosLimits {
            cancel: Some(token),
            ..limits
        },
    }
}

fn assert_stopped<T: Debug>(run: &Run, result: Result<T, CosError>) {
    assert!(matches!(result, Err(CosError::Cancelled)), "{result:?}");
    assert!(
        run.source.bytes_after_cancel() <= AFTER_CANCEL,
        "read {} bytes after the cancel",
        run.source.bytes_after_cancel()
    );
}

fn file_with(num: u32, body: &[u8]) -> (Vec<u8>, u64) {
    let mut pdf = Pdf::with_catalog();
    let start = pdf.len();
    pdf.object_bytes(num, 0, body);
    pdf.xref_table("/Root 1 0 R");
    (pdf.bytes, start)
}

fn long_comment(before: &str, after: &str) -> Vec<u8> {
    let mut body = format!("{before}%").into_bytes();
    body.resize(body.len() + (4 << 20), b'x');
    body.extend_from_slice(after.as_bytes());
    body
}

#[test]
fn a_cancel_stops_a_long_comment_before_a_value_and_after_an_integer() {
    for body in [long_comment("", "\n(after)"), long_comment("5 ", "\n")] {
        let (bytes, start) = file_with(3, &body);
        let run = run(bytes, start, 1, no_repair());
        let doc = CosDoc::open(&run.source, run.limits.clone()).unwrap();
        assert_stopped(&run, doc.get_object(ObjRef::new(3, 0)));
    }
}

#[test]
fn a_cancel_stops_the_search_for_endstream() {
    let mut pdf = Pdf::with_catalog();
    pdf.stream_with_length(3, "", "1", &vec![b'a'; 4 << 20]);
    pdf.xref_table("/Root 1 0 R");
    let start = position(&pdf.bytes, b"stream\n") + 7;
    let run = run(pdf.bytes, start, 1, no_repair());
    let doc = CosDoc::open(&run.source, run.limits.clone()).unwrap();
    assert_stopped(&run, doc.get_object(ObjRef::new(3, 0)));
}

#[test]
fn a_cancel_stops_a_decode() {
    let stored = zlib_at(&vec![b'a'; 4 << 20], Compression::none());
    for (dict, data) in [("/Filter /FlateDecode", stored), ("", vec![b'a'; 4 << 20])] {
        let mut pdf = Pdf::with_catalog();
        pdf.stream(3, dict, &data);
        pdf.xref_table("/Root 1 0 R");
        let start = position(&pdf.bytes, b"stream\n") + 7;
        let run = run(pdf.bytes, start, 1, no_repair());
        let doc = CosDoc::open(&run.source, run.limits.clone()).unwrap();
        let stream = doc.get_object(ObjRef::new(3, 0)).unwrap();
        assert_stopped(&run, doc.decode_stream(stream.as_stream().unwrap()));
    }
}

#[test]
fn a_cancel_stops_the_repair_inside_an_object() {
    let mut pdf = Pdf::with_catalog();
    pdf.stream_with_length(3, "", "1", &vec![b'a'; 4 << 20]);
    let start = position(&pdf.bytes, b"stream\n") + 7;
    let run = run(pdf.bytes, start, 2, CosLimits::default());
    assert_stopped(&run, CosDoc::open(&run.source, run.limits.clone()));
}
