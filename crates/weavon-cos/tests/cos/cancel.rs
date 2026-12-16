use std::fmt::Debug;
use std::io::{self, Write};

use flate2::Compression;
use weavon_core::CancelToken;
use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosError, CosLimits, IncrementalWriter, InfoKey, ObjRef, Object, PageRange, Rotation,
    Turn, extract_pages, merge_documents, repair_document, rotate_pages, set_info,
};

use crate::common::{Pdf, Tripwire, no_repair, position, three_pages, zlib_at};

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

struct CancelAtEnd {
    token: CancelToken,
    end: usize,
    written: usize,
}

impl Write for CancelAtEnd {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.written += buf.len();
        if self.written >= self.end {
            self.token.cancel();
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type WriteFile = fn(&CosDoc<'_>, &CosLimits, &mut dyn Write) -> Result<(), CosError>;

#[test]
fn a_cancel_in_the_last_write_of_a_file_is_an_error() {
    let writes: [(&str, WriteFile); 6] = [
        ("extract", |doc, _, out| {
            extract_pages(doc, &PageRange::all(), out)
        }),
        ("merge", |doc, limits, out| {
            merge_documents(&[doc, doc], limits, out)
        }),
        ("repair", |doc, _, out| repair_document(doc, out)),
        ("rotate", |doc, _, out| {
            rotate_pages(doc, &PageRange::all(), Turn::By(Rotation::Deg90), out)
        }),
        ("set info", |doc, _, out| {
            set_info(doc, &[(InfoKey::Title, Some("title"))], out)
        }),
        ("update", |doc, _, out| {
            IncrementalWriter::new(doc)?.write_to(out)
        }),
    ];
    let bytes = three_pages();
    for (name, write) in writes {
        let token = CancelToken::new();
        let limits = CosLimits {
            cancel: Some(token.clone()),
            ..CosLimits::default()
        };
        let source = SliceSource(bytes.as_slice());
        let doc = CosDoc::open(&source, limits.clone()).unwrap();
        let mut full = Vec::new();
        write(&doc, &limits, &mut full).unwrap();
        let mut sink = CancelAtEnd {
            token,
            end: full.len(),
            written: 0,
        };
        let result = write(&doc, &limits, &mut sink);
        assert!(
            matches!(result, Err(CosError::Cancelled)),
            "{name}: {result:?}"
        );
        assert_eq!(sink.written, full.len(), "{name}");
    }
}

#[test]
fn a_cancel_during_the_copy_of_the_source_writes_no_byte_of_the_update() {
    let bytes = three_pages();
    let token = CancelToken::new();
    let limits = CosLimits {
        cancel: Some(token.clone()),
        ..CosLimits::default()
    };
    let source = SliceSource(bytes.as_slice());
    let doc = CosDoc::open(&source, limits).unwrap();
    let mut writer = IncrementalWriter::new(&doc).unwrap();
    writer.add_object(Object::Int(7));
    let mut sink = CancelAtEnd {
        token,
        end: bytes.len(),
        written: 0,
    };
    let result = writer.write_to(&mut sink);
    assert!(matches!(result, Err(CosError::Cancelled)), "{result:?}");
    assert_eq!(sink.written, bytes.len());
}
