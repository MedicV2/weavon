use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};

use weavon_core::byte_source::{ByteSource, SliceSource};
use weavon_core::{Context, Error};
use weavon_pages::{Page, PageItem, PageNumber};
use weavon_pdf::{PdfPages, extract_pdf_pages, stream_pdf_pages};

use super::{LETTER, PageSource, assert_box, document, font, pdf, shown_box, stream, three_pages};

const SIZE: f32 = 10.0;
const BASELINE: f32 = 600.0;
/// The glyph width, the ascent and the descent of `font()`, in thousandths
/// of the font size.
const WIDTH: f32 = 600.0;
const ASCENT: f32 = 750.0;
const DESCENT: f32 = 250.0;

fn numbered_pages(count: usize) -> Vec<u8> {
    let contents: Vec<String> = (1..=count)
        .map(|number| {
            let x = 72 + number;
            format!("BT /F1 {SIZE} Tf {x} {BASELINE} Td (Page {number}) Tj ET")
        })
        .collect();
    let pages: Vec<PageSource<'_>> = contents
        .iter()
        .map(|content| PageSource {
            entries: "",
            content,
        })
        .collect();
    document("/MediaBox [0 0 612 792]", &pages)
}

fn number(value: u32) -> PageNumber {
    PageNumber::new(value).expect("a page number above 0")
}

type Read = (Result<Vec<Page>, String>, Vec<String>);

fn read_all(pages: weavon_core::Result<PdfPages<'_>>) -> Read {
    let mut pages = match pages {
        Ok(pages) => pages,
        Err(error) => return (Err(error.to_string()), Vec::new()),
    };
    let read = pages
        .by_ref()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string());
    let diagnostics = pages
        .diagnostics()
        .iter()
        .map(|diagnostic| format!("{} {}", diagnostic.code, diagnostic.message))
        .collect();
    (read, diagnostics)
}

fn assert_same_pages(bytes: &[u8], what: &str) {
    let context = Context::pure();
    let memory = read_all(extract_pdf_pages(bytes, &context));
    assert!(
        matches!(&memory.0, Ok(pages) if !pages.is_empty()),
        "{what}: {memory:?}"
    );
    let source = SliceSource(bytes);
    let streamed = read_all(stream_pdf_pages(&source, &context));
    assert_eq!(streamed, memory, "{what}");
}

fn packed_document(content: &str) -> Vec<u8> {
    let packed = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>"
            .to_owned(),
        font(),
    ];
    let mut header = String::new();
    let mut body = String::new();
    for (index, object) in packed.iter().enumerate() {
        header.push_str(&format!("{} {} ", index + 1, body.len()));
        body.push_str(object);
        body.push('\n');
    }
    let mut out = b"%PDF-1.5\n".to_vec();
    let content_at = out.len();
    out.extend(b"5 0 obj\n");
    out.extend(stream("", content.as_bytes()));
    out.extend(b"\nendobj\n");
    let objects_at = out.len();
    out.extend(b"6 0 obj\n");
    let dict = format!("/Type /ObjStm /N 4 /First {}", header.len());
    out.extend(stream(&dict, format!("{header}{body}").as_bytes()));
    out.extend(b"\nendobj\n");
    let xref_at = out.len();
    // Each row of /W [1 4 2] has the type, then the offset or the number of
    // the object stream, then the generation or the index in the stream.
    let mut rows = vec![0, 0, 0, 0, 0, 0xFF, 0xFF];
    for index in 0..4u16 {
        rows.push(2);
        rows.extend(6u32.to_be_bytes());
        rows.extend(index.to_be_bytes());
    }
    for offset in [content_at, objects_at, xref_at] {
        rows.push(1);
        rows.extend(u32::try_from(offset).expect("a small file").to_be_bytes());
        rows.extend(0u16.to_be_bytes());
    }
    out.extend(b"7 0 obj\n");
    out.extend(stream("/Type /XRef /Size 8 /W [1 4 2] /Root 1 0 R", &rows));
    out.extend(format!("\nendobj\nstartxref\n{xref_at}\n%%EOF\n").bytes());
    out
}

fn large_objects() -> Vec<u8> {
    let widths = vec!["600"; 1500].join(" ");
    let wide_font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /TestSans /FirstChar 32 /LastChar 1531 \
         /Widths [{widths}] >>"
    );
    let content: String = (0..2000)
        .map(|line| {
            format!(
                "BT /F1 10 Tf 72 {} Td (Line {line}) Tj ET\n",
                700 - line % 600
            )
        })
        .collect();
    pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>"
            .to_vec(),
        wide_font.into_bytes(),
        format!("<< /Length 7 >>\nstream\n{content}\nendstream").into_bytes(),
    ])
}

#[test]
fn extract_provenance_keeps_the_file_page_numbers_and_boxes_of_pages_10_to_12() {
    let bytes = numbered_pages(15);
    let context = Context::pure();
    let source = SliceSource(bytes.as_slice());
    let mut pages = stream_pdf_pages(&source, &context).expect("open the file");
    assert_eq!(pages.page_count(), 15);
    pages
        .select(&[number(10), number(11), number(12)])
        .expect("select pages 10 to 12");
    let read: Vec<Page> = pages.collect::<Result<_, _>>().expect("read each page");
    assert_eq!(read.len(), 3);
    for (page, expected) in read.iter().zip(10u32..) {
        assert_eq!(page.number.get(), expected);
        let text = format!("Page {expected}");
        let [PageItem::GlyphRun(run)] = page.items.as_slice() else {
            panic!("page {expected}: items {:?}", page.items);
        };
        assert_eq!(run.text, text);
        let x = 72.0 + expected as f32;
        let width = WIDTH / 1000.0 * SIZE * text.len() as f32;
        let bottom = BASELINE - DESCENT / 1000.0 * SIZE;
        let top = BASELINE + ASCENT / 1000.0 * SIZE;
        let user = [x, bottom, x + width, top];
        assert_box(run.bbox, shown_box(LETTER, 0, user), &text);
    }
}

#[test]
fn selected_pages_come_in_the_order_of_the_selection() {
    let bytes = numbered_pages(3);
    let context = Context::pure();
    let source = SliceSource(bytes.as_slice());
    let mut pages = stream_pdf_pages(&source, &context).expect("open the file");
    pages.select(&[number(3), number(1)]).expect("select");
    let numbers: Vec<u32> = pages
        .map(|page| page.expect("read the page").number.get())
        .collect();
    assert_eq!(numbers, [3, 1]);
}

#[test]
fn a_selection_above_the_page_count_is_an_option_error_and_keeps_the_pages() {
    let bytes = numbered_pages(3);
    let context = Context::pure();
    let mut pages = extract_pdf_pages(&bytes, &context).expect("open the file");
    let error = pages.select(&[number(2), number(4)]).expect_err("page 4");
    assert!(matches!(error, Error::Option(_)), "{error:?}");
    assert_eq!(pages.count(), 3);
}

#[test]
fn streamed_pages_are_the_pages_of_the_file_in_memory() {
    let mut junk_before_header = b"junk before the header\n".to_vec();
    junk_before_header.extend(three_pages());
    let mut broken_xref = three_pages();
    let at = broken_xref.len() - b"%%EOF\n".len();
    broken_xref.splice(at - 4..at, b"999\n".iter().copied());
    let encrypted = include_bytes!("../fixtures/encrypted/owner-only-rc4-128.pdf");
    let cases: [(&str, Vec<u8>); 7] = [
        ("numbered pages", numbered_pages(40)),
        (
            "object and cross-reference streams",
            packed_document("BT /F1 10 Tf 100 600 Td (Packed) Tj ET"),
        ),
        ("large objects and a wrong /Length", large_objects()),
        ("bytes before the header", junk_before_header),
        ("broken cross-reference data", broken_xref),
        ("encrypted with an owner password only", encrypted.to_vec()),
        (
            "rotated and cropped",
            document(
                "/MediaBox [0 0 612 792] /CropBox [72 72 540 720] /Rotate 90",
                &[PageSource {
                    entries: "",
                    content: "BT /F1 10 Tf 100 600 Td (Turned) Tj ET 100 500 m 400 500 l S",
                }],
            ),
        ),
    ];
    for (what, bytes) in &cases {
        assert_same_pages(bytes, what);
    }
}

#[test]
fn a_stream_with_a_wrong_length_ends_at_the_same_place_from_a_source() {
    for size in 900..=1200 {
        let text = "BT /F1 10 Tf 100 600 Td (Padded) Tj ET\n%";
        let content = format!("{text}{}", "x".repeat(size - text.len()));
        let bytes = pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> \
              /Contents 5 0 R >>"
                .to_vec(),
            font().into_bytes(),
            format!("<< /Length 7 >>\nstream\n{content}\nendstream").into_bytes(),
        ]);
        assert_same_pages(&bytes, &format!("content of {size} bytes"));
    }
}

struct Recording<'a> {
    bytes: &'a [u8],
    largest: AtomicUsize,
    reads: AtomicUsize,
}

impl ByteSource for Recording<'_> {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let read = SliceSource(self.bytes).read_at(offset, buf)?;
        self.largest.fetch_max(read, Ordering::Relaxed);
        Ok(read)
    }
}

#[test]
fn the_reader_takes_the_file_in_windows_that_are_small_parts_of_it() {
    let bytes = numbered_pages(300);
    let source = Recording {
        bytes: &bytes,
        largest: AtomicUsize::new(0),
        reads: AtomicUsize::new(0),
    };
    let context = Context::pure();
    let pages = stream_pdf_pages(&source, &context).expect("open the file");
    assert_eq!(pages.count(), 300);
    let largest = source.largest.load(Ordering::Relaxed);
    assert!(
        largest * 4 < bytes.len(),
        "a read of {largest} bytes from a file of {} bytes",
        bytes.len()
    );
}

struct Failing;

impl ByteSource for Failing {
    fn len(&self) -> u64 {
        1 << 20
    }

    fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("the disk is gone"))
    }
}

#[test]
fn a_source_that_does_not_read_is_a_parse_error() {
    let context = Context::pure();
    let error = stream_pdf_pages(&Failing, &context).err().expect("no file");
    let Error::Parse(message) = error else {
        panic!("{error:?}");
    };
    assert!(message.contains("the disk is gone"), "{message}");
}

#[test]
fn page_blocks_read_the_source_in_linear_work() {
    let reads = |count| {
        let bytes = numbered_pages(count);
        let source = Recording {
            bytes: &bytes,
            largest: AtomicUsize::new(0),
            reads: AtomicUsize::new(0),
        };
        let context = Context::pure();
        let pages = stream_pdf_pages(&source, &context).unwrap();
        let mut seen = 0;
        for page in pages.into_page_blocks() {
            let (number, blocks) = page.unwrap();
            seen += 1;
            assert_eq!(number.get() as usize, seen);
            assert_eq!(
                weavon_core::shared::stringify_blocks(&blocks),
                format!("Page {seen}")
            );
        }
        assert_eq!(seen, count);
        source.reads.load(Ordering::Relaxed)
    };
    let small = reads(100);
    let large = reads(400);
    assert!(large <= 5 * small, "{small} reads grew to {large}");
}
