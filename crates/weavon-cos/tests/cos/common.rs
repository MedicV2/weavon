use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use weavon_core::CancelToken;
use weavon_core::byte_source::ByteSource;
use weavon_cos::{CosDoc, CosLimits, Page};

pub(crate) const CATALOG: &str = "<</Type /Catalog /Pages 2 0 R>>";
pub(crate) const PAGES: &str = "<</Type /Pages /Kids [] /Count 0>>";

pub(crate) fn zlib(data: &[u8]) -> Vec<u8> {
    zlib_at(data, Compression::default())
}

pub(crate) fn zlib_at(data: &[u8], level: Compression) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), level);
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

pub(crate) fn position(bytes: &[u8], needle: &[u8]) -> u64 {
    bytes
        .windows(needle.len())
        .position(|window| window == needle)
        .unwrap() as u64
}

pub(crate) fn no_repair() -> CosLimits {
    CosLimits {
        max_repair_len: 0,
        ..CosLimits::default()
    }
}

#[derive(Debug, Clone, Copy)]
enum Entry {
    Direct { offset: u64, generation: u16 },
    Compressed { stream: u32, index: u16 },
    Free { next: u32, generation: u16 },
    Unknown { kind: u8 },
}

pub(crate) struct Pdf {
    pub(crate) bytes: Vec<u8>,
    origin: u64,
    section: BTreeMap<u32, Entry>,
    size: u32,
    last_xref: Option<u64>,
}

impl Pdf {
    pub(crate) fn new() -> Self {
        let mut pdf = Pdf::at(0);
        pdf.bytes = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        pdf
    }

    pub(crate) fn at(origin: u64) -> Self {
        Pdf {
            bytes: Vec::new(),
            origin,
            section: BTreeMap::new(),
            size: 1,
            last_xref: None,
        }
    }

    pub(crate) fn with_catalog() -> Self {
        let mut pdf = Pdf::new();
        pdf.object(1, CATALOG).object(2, PAGES);
        pdf
    }

    pub(crate) fn len(&self) -> u64 {
        self.origin + self.bytes.len() as u64
    }

    fn record(&mut self, num: u32, entry: Entry) {
        self.size = self.size.max(num + 1);
        self.section.insert(num, entry);
    }

    pub(crate) fn object(&mut self, num: u32, body: &str) -> &mut Self {
        self.object_bytes(num, 0, body.as_bytes())
    }

    pub(crate) fn object_bytes(&mut self, num: u32, generation: u16, body: &[u8]) -> &mut Self {
        self.record(
            num,
            Entry::Direct {
                offset: self.len(),
                generation,
            },
        );
        self.bytes
            .extend_from_slice(format!("{num} {generation} obj\n").as_bytes());
        self.bytes.extend_from_slice(body);
        self.bytes.extend_from_slice(b"\nendobj\n");
        self
    }

    pub(crate) fn stream(&mut self, num: u32, dict: &str, data: &[u8]) -> &mut Self {
        self.stream_with_length(num, dict, &data.len().to_string(), data)
    }

    pub(crate) fn stream_with_length(
        &mut self,
        num: u32,
        dict: &str,
        length: &str,
        data: &[u8],
    ) -> &mut Self {
        let mut body = format!("<<{dict} /Length {length}>>\nstream\n").into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(b"\nendstream");
        self.object_bytes(num, 0, &body)
    }

    pub(crate) fn object_stream(&mut self, num: u32, objects: &[(u32, &str)]) -> &mut Self {
        let mut header = String::new();
        let mut body = String::new();
        for (index, (inner, text)) in objects.iter().enumerate() {
            header.push_str(&format!("{inner} {} ", body.len()));
            body.push_str(text);
            body.push(' ');
            self.record(
                *inner,
                Entry::Compressed {
                    stream: num,
                    index: index as u16,
                },
            );
        }
        let first = header.len();
        let data = zlib(format!("{header}{body}").as_bytes());
        let dict = format!(
            "/Type /ObjStm /N {} /First {first} /Filter /FlateDecode",
            objects.len()
        );
        self.stream(num, &dict, &data)
    }

    pub(crate) fn raw_object_stream(
        &mut self,
        num: u32,
        count: usize,
        first: usize,
        data: &str,
    ) -> &mut Self {
        let dict = format!("/Type /ObjStm /N {count} /First {first}");
        self.stream(num, &dict, data.as_bytes())
    }

    pub(crate) fn compressed(&mut self, num: u32, stream: u32, index: u16) -> &mut Self {
        self.record(num, Entry::Compressed { stream, index });
        self
    }

    pub(crate) fn free(&mut self, num: u32, generation: u16) -> &mut Self {
        self.free_linked(num, generation, 0)
    }

    pub(crate) fn free_linked(&mut self, num: u32, generation: u16, next: u32) -> &mut Self {
        self.record(num, Entry::Free { next, generation });
        self
    }

    pub(crate) fn unknown(&mut self, num: u32, kind: u8) -> &mut Self {
        self.record(num, Entry::Unknown { kind });
        self
    }

    fn take_section(&mut self) -> Vec<(u32, Entry)> {
        let mut section = std::mem::take(&mut self.section);
        if self.last_xref.is_none() {
            section.entry(0).or_insert(Entry::Free {
                next: 0,
                generation: 65535,
            });
        }
        section.into_iter().collect()
    }

    fn trailer(&self, extra: &str) -> String {
        let prev = self
            .last_xref
            .map(|prev| format!(" /Prev {prev}"))
            .unwrap_or_default();
        format!("/Size {}{prev} {extra}", self.size)
    }

    fn finish_section(&mut self, offset: u64) -> u64 {
        self.bytes
            .extend_from_slice(format!("startxref\n{offset}\n%%EOF\n").as_bytes());
        self.last_xref = Some(offset);
        offset
    }

    pub(crate) fn xref_table(&mut self, extra: &str) -> u64 {
        let offset = self.len();
        let entries = self.take_section();
        self.bytes.extend_from_slice(b"xref\n");
        for run in entries.chunk_by(|a, b| b.0 == a.0 + 1) {
            self.bytes
                .extend_from_slice(format!("{} {}\n", run[0].0, run.len()).as_bytes());
            for (_, entry) in run {
                let line = match *entry {
                    Entry::Direct { offset, generation } => {
                        format!("{offset:010} {generation:05} n\r\n")
                    }
                    Entry::Free { next, generation } => {
                        format!("{next:010} {generation:05} f\r\n")
                    }
                    Entry::Compressed { .. } => format!("{:010} {:05} f\r\n", 0, 0),
                    Entry::Unknown { .. } => panic!("a table has no row of an unknown type"),
                };
                self.bytes.extend_from_slice(line.as_bytes());
            }
        }
        let trailer = self.trailer(extra);
        self.bytes
            .extend_from_slice(format!("trailer\n<<{trailer}>>\n").as_bytes());
        self.finish_section(offset)
    }

    pub(crate) fn xref_stream(&mut self, num: u32, extra: &str, predictor: bool) -> u64 {
        let offset = self.write_xref_stream(num, extra, predictor);
        self.finish_section(offset)
    }

    fn write_xref_stream(&mut self, num: u32, extra: &str, predictor: bool) -> u64 {
        let offset = self.len();
        self.record(
            num,
            Entry::Direct {
                offset,
                generation: 0,
            },
        );
        let entries = self.take_section();
        let mut rows = Vec::new();
        let mut index = String::new();
        for run in entries.chunk_by(|a, b| b.0 == a.0 + 1) {
            index.push_str(&format!("{} {} ", run[0].0, run.len()));
            for (_, entry) in run {
                let (kind, second, third) = match *entry {
                    Entry::Direct { offset, generation } => (1u8, offset as u32, generation),
                    Entry::Compressed { stream, index } => (2, stream, index),
                    Entry::Free { next, generation } => (0, next, generation),
                    Entry::Unknown { kind } => (kind, 0, 0),
                };
                let mut row = vec![kind];
                row.extend_from_slice(&second.to_be_bytes());
                row.extend_from_slice(&third.to_be_bytes());
                rows.push(row);
            }
        }
        let (data, parms) = if predictor {
            (png_up(&rows), " /DecodeParms <</Predictor 12 /Columns 7>>")
        } else {
            (rows.concat(), "")
        };
        let trailer = self.trailer(extra);
        let dict = format!(
            "/Type /XRef {trailer} /W [1 4 2] /Index [{index}] /Filter /FlateDecode{parms}"
        );
        self.stream(num, &dict, &zlib(&data));
        offset
    }

    pub(crate) fn raw_xref_stream(&mut self, num: u32, dict: &str, data: &[u8]) -> u64 {
        let offset = self.len();
        self.stream(num, &format!("/Type /XRef {dict}"), data);
        self.section.clear();
        self.finish_section(offset)
    }

    pub(crate) fn hybrid(&mut self, stream_num: u32, extra: &str) -> u64 {
        let section = std::mem::take(&mut self.section);
        let (compressed, direct): (BTreeMap<_, _>, BTreeMap<_, _>) = section
            .into_iter()
            .partition(|(_, entry)| matches!(entry, Entry::Compressed { .. }));
        let hidden: Vec<u32> = compressed.keys().copied().collect();
        self.section = compressed;
        let first = self.last_xref.take();
        let stream_offset = self.write_xref_stream(stream_num, "", false);
        self.last_xref = first;
        self.section.extend(direct);
        self.section.extend(hidden.into_iter().map(|num| {
            (
                num,
                Entry::Free {
                    next: 0,
                    generation: 0,
                },
            )
        }));
        self.section.insert(
            stream_num,
            Entry::Direct {
                offset: stream_offset,
                generation: 0,
            },
        );
        self.xref_table(&format!("/XRefStm {stream_offset} {extra}"))
    }
}

fn png_up(rows: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut prior = vec![0u8; rows.first().map_or(0, Vec::len)];
    for row in rows {
        out.push(2);
        out.extend(
            row.iter()
                .zip(&prior)
                .map(|(byte, up)| byte.wrapping_sub(*up)),
        );
        prior.clone_from(row);
    }
    out
}

pub(crate) struct Counting<S> {
    inner: S,
    read: AtomicU64,
    widest: AtomicUsize,
}

impl<S: ByteSource> Counting<S> {
    pub(crate) fn new(inner: S) -> Self {
        Counting {
            inner,
            read: AtomicU64::new(0),
            widest: AtomicUsize::new(0),
        }
    }

    pub(crate) fn bytes_read(&self) -> u64 {
        self.read.load(Ordering::Relaxed)
    }

    pub(crate) fn widest_read(&self) -> usize {
        self.widest.load(Ordering::Relaxed)
    }
}

impl<S: ByteSource> ByteSource for Counting<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read_at(offset, buf)?;
        self.read.fetch_add(count as u64, Ordering::Relaxed);
        self.widest.fetch_max(buf.len(), Ordering::Relaxed);
        Ok(count)
    }
}

pub(crate) struct Tripwire<S> {
    inner: S,
    token: CancelToken,
    at: u64,
    passes_left: AtomicUsize,
    after: AtomicU64,
}

impl<S: ByteSource> Tripwire<S> {
    pub(crate) fn new(inner: S, token: CancelToken, at: u64, pass: usize) -> Self {
        Tripwire {
            inner,
            token,
            at,
            passes_left: AtomicUsize::new(pass),
            after: AtomicU64::new(0),
        }
    }

    pub(crate) fn bytes_after_cancel(&self) -> u64 {
        self.after.load(Ordering::Relaxed)
    }
}

impl<S: ByteSource> ByteSource for Tripwire<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let cancelled = self.token.is_cancelled();
        let count = self.inner.read_at(offset, buf)?;
        if cancelled {
            self.after.fetch_add(count as u64, Ordering::Relaxed);
        } else if (offset..offset + count as u64).contains(&self.at)
            && self.passes_left.fetch_sub(1, Ordering::Relaxed) == 1
        {
            self.token.cancel();
        }
        Ok(count)
    }
}

pub(crate) struct Failing<S> {
    pub(crate) inner: S,
    pub(crate) at: u64,
}

impl<S: ByteSource> ByteSource for Failing<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if (offset..offset + buf.len() as u64).contains(&self.at) {
            return Err(io::Error::other("the test source fails at this byte"));
        }
        self.inner.read_at(offset, buf)
    }
}

pub(crate) struct Sparse {
    pub(crate) head: Vec<u8>,
    pub(crate) tail: Vec<u8>,
    pub(crate) len: u64,
}

impl ByteSource for Sparse {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let tail_start = self.len - self.tail.len() as u64;
        let count = buf.len().min(self.len.saturating_sub(offset) as usize);
        for (place, byte) in buf[..count].iter_mut().enumerate() {
            let at = offset + place as u64;
            *byte = if at < self.head.len() as u64 {
                self.head[at as usize]
            } else if at >= tail_start {
                self.tail[(at - tail_start) as usize]
            } else {
                b' '
            };
        }
        Ok(count)
    }
}

pub(crate) struct Refusing {
    pub(crate) offered: u64,
}

impl Write for Refusing {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.offered += buf.len() as u64;
        Err(io::Error::other("the test output takes no byte"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn three_pages() -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R 11 0 R] /Count 3 /MediaBox [0 0 612 792] \
             /Resources 9 0 R /Rotate 90>>",
        )
        .object(3, "<</Type /Page /Parent 2 0 R /Contents 6 0 R>>")
        .object(
            11,
            "<</Type /Pages /Parent 2 0 R /Kids [4 0 R 5 0 R] /Count 2 /Rotate 180>>",
        )
        .object(
            4,
            "<</Type /Page /Parent 11 0 R /Contents 7 0 R /Rotate null>>",
        )
        .object(
            5,
            "<</Type /Page /Parent 11 0 R /Contents 8 0 R /MediaBox [0 0 100 100] \
             /Resources <</Font <</F1 10 0 R>>>>>>",
        )
        .stream(6, "", b"(page one) Tj")
        .stream(7, "/Filter /FlateDecode", &zlib(b"(page two) Tj"))
        .stream(8, "", b"(page three) Tj")
        .object(9, "<</ProcSet [/PDF /Text]>>")
        .object(10, "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
        .object(12, "<</Title (Three pages)>>");
    pdf.xref_table("/Root 1 0 R /Info 12 0 R");
    pdf.bytes
}

pub(crate) fn contents(doc: &CosDoc<'_>, page: &Page) -> Vec<u8> {
    let r = page.dict.get_ref(b"Contents").unwrap();
    let stream = doc.get_object(r).unwrap();
    doc.decode_stream(stream.as_stream().unwrap()).unwrap()
}

pub(crate) fn all_contents(doc: &CosDoc<'_>) -> Vec<Vec<u8>> {
    let pages = doc.pages().unwrap();
    pages.iter().map(|page| contents(doc, page)).collect()
}

pub(crate) fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|window| window == needle)
}
