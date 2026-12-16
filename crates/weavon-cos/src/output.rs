use std::collections::BTreeMap;
use std::io::Write;
use std::sync::Arc;

use weavon_core::byte_source::ByteSource;
use weavon_core::shared::Sha256Hasher;

use crate::error::{CosError, Result};
use crate::filters::flate_encode;
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Name, ObjRef, Object, PdfString};
use crate::serialize::{write_dict, write_object};
use crate::xref::Version;

const COPY_CHUNK: usize = 64 * 1024;
const MAX_TABLE_OFFSET: u64 = 9_999_999_999;
const BINARY_MARK: &[u8] = b"%\xE2\xE3\xCF\xD3\n";
const OBJECT_END: &[u8] = b"\nendobj\n";
const STREAM_START: &[u8] = b"\nstream\n";
const STREAM_END: &[u8] = b"\nendstream\nendobj\n";
const ID_LEN: usize = 16;
const PACK: usize = 100;
const PACKED_VERSION: Version = Version { major: 1, minor: 5 };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Plain,
    Packed,
}

pub(crate) enum Body<'s> {
    Object(Vec<u8>),
    Stream {
        dict: Vec<u8>,
        data: StreamBytes<'s>,
    },
}

pub(crate) enum StreamBytes<'s> {
    Source {
        src: &'s dyn ByteSource,
        offset: u64,
        len: u64,
    },
    Owned(Arc<[u8]>),
}

impl StreamBytes<'_> {
    fn len(&self) -> u64 {
        match self {
            StreamBytes::Source { len, .. } => *len,
            StreamBytes::Owned(data) => data.len() as u64,
        }
    }
}

impl Body<'_> {
    pub(crate) fn len(&self, num: u32) -> u64 {
        let head = header(num).len() as u64;
        let rest = match self {
            Body::Object(bytes) => (bytes.len() + OBJECT_END.len()) as u64,
            Body::Stream { dict, data } => ((dict.len() + STREAM_START.len() + STREAM_END.len())
                as u64)
                .saturating_add(data.len()),
        };
        head.saturating_add(rest)
    }
}

pub(crate) struct Trailer {
    pub(crate) root: ObjRef,
    pub(crate) info: Option<ObjRef>,
    /// The first string of the `/ID` of the source, which stays when the
    /// new file is the same document (ISO 32000-1, 14.4).
    pub(crate) first_id: Option<PdfString>,
}

fn header(num: u32) -> String {
    format!("{num} 0 obj\n")
}

pub(crate) fn write_file(
    bodies: &BTreeMap<u32, Body<'_>>,
    version: Version,
    trailer: &Trailer,
    layout: Layout,
    limits: &CosLimits,
    out: &mut dyn Write,
) -> Result<()> {
    match layout {
        Layout::Plain => plain(bodies, version, trailer, limits, out),
        Layout::Packed => packed(bodies, version, trailer, limits, out),
    }
}

fn file_header(version: Version) -> Vec<u8> {
    let mut head = format!("%PDF-{version}\n").into_bytes();
    head.extend_from_slice(BINARY_MARK);
    head
}

fn plain(
    bodies: &BTreeMap<u32, Body<'_>>,
    version: Version,
    trailer: &Trailer,
    limits: &CosLimits,
    out: &mut dyn Write,
) -> Result<()> {
    let header = file_header(version);
    let mut offsets = Vec::with_capacity(bodies.len());
    let mut end = header.len() as u64;
    for (&num, body) in bodies {
        offsets.push(end);
        end = end.saturating_add(body.len(num));
    }
    if offsets.last().is_some_and(|&last| last > MAX_TABLE_OFFSET) {
        return Err(CosError::Overflow(
            "an object offset has more than the 10 digits of a cross-reference table",
        ));
    }
    let size = bodies.len() + 1;
    let mut xref = format!("xref\n0 {size}\n0000000000 65535 f\r\n").into_bytes();
    for offset in &offsets {
        xref.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
    }
    let placeholder = PdfString::hex(vec![0; ID_LEN]);
    let tail_len = table_trailer(trailer, size, &placeholder, end).len() as u64;
    let total = end
        .saturating_add(xref.len() as u64)
        .saturating_add(tail_len);
    if total > limits.max_output_len {
        return Err(CosError::Limit(Limit::OutputLen));
    }
    let mut sink = Sink::new(out, limits);
    sink.emit(&header)?;
    for (&num, body) in bodies {
        sink.body(num, body)?;
    }
    sink.emit(&xref)?;
    let digest = sink.digest();
    sink.out
        .write_all(&table_trailer(trailer, size, &digest, end))?;
    limits.check()
}

fn packed(
    bodies: &BTreeMap<u32, Body<'_>>,
    version: Version,
    trailer: &Trailer,
    limits: &CosLimits,
    out: &mut dyn Write,
) -> Result<()> {
    let header = file_header(version.max(PACKED_VERSION));
    let next = bodies.keys().last().map_or(1, |&num| num.saturating_add(1));
    let objects: Vec<(u32, &[u8])> = bodies
        .iter()
        .filter_map(|(&num, body)| match body {
            Body::Object(bytes) => Some((num, bytes.as_slice())),
            Body::Stream { .. } => None,
        })
        .collect();
    let mut packs = BTreeMap::new();
    let mut rows: BTreeMap<u32, [u64; 3]> = BTreeMap::new();
    for (place, chunk) in objects.chunks(PACK).enumerate() {
        limits.check()?;
        let num = next.saturating_add(u32::try_from(place).unwrap_or(u32::MAX));
        for (index, &(inner, _)) in chunk.iter().enumerate() {
            rows.insert(inner, [2, u64::from(num), index as u64]);
        }
        packs.insert(num, object_stream(chunk)?);
    }
    let xref_num = next.saturating_add(u32::try_from(packs.len()).unwrap_or(u32::MAX));
    if xref_num >= limits.max_objects {
        return Err(CosError::Limit(Limit::Objects));
    }
    let direct = bodies
        .iter()
        .filter(|(_, body)| matches!(body, Body::Stream { .. }))
        .chain(packs.iter());
    let mut end = header.len() as u64;
    for (&num, body) in direct.clone() {
        rows.insert(num, [1, end, 0]);
        end = end.saturating_add(body.len(num));
    }
    rows.insert(xref_num, [1, end, 0]);
    let size = xref_num + 1;
    let placeholder = PdfString::hex(vec![0; ID_LEN]);
    let xref = xref_stream(&rows, size, trailer, &placeholder)?;
    let total = end
        .saturating_add(xref.len(xref_num))
        .saturating_add(startxref(end).len() as u64);
    if total > limits.max_output_len {
        return Err(CosError::Limit(Limit::OutputLen));
    }
    let mut sink = Sink::new(out, limits);
    sink.emit(&header)?;
    for (&num, body) in direct {
        sink.body(num, body)?;
    }
    let digest = sink.digest();
    let xref = xref_stream(&rows, size, trailer, &digest)?;
    let mut tail = Vec::new();
    Sink::new(&mut tail, limits).body(xref_num, &xref)?;
    tail.extend_from_slice(startxref(end).as_bytes());
    sink.out.write_all(&tail)?;
    limits.check()
}

fn object_stream<'s>(chunk: &[(u32, &[u8])]) -> Result<Body<'s>> {
    let mut head = String::new();
    let mut body = Vec::new();
    for &(num, bytes) in chunk {
        head.push_str(&format!("{num} {} ", body.len()));
        body.extend_from_slice(bytes);
        body.push(b'\n');
    }
    let first = head.len();
    let mut data = head.into_bytes();
    data.extend_from_slice(&body);
    let data = flate_encode(&data)?;
    let mut dict = Dict::new();
    dict.insert("Type", Object::Name(Name::from("ObjStm")));
    dict.insert("N", Object::Int(chunk.len() as i64));
    dict.insert("First", Object::Int(first as i64));
    Ok(stream_body(dict, data))
}

fn stream_body<'s>(mut dict: Dict, data: Vec<u8>) -> Body<'s> {
    dict.insert("Filter", Object::Name(Name::from("FlateDecode")));
    dict.insert("Length", Object::Int(data.len() as i64));
    let mut bytes = Vec::new();
    write_dict(&dict, &mut bytes);
    Body::Stream {
        dict: bytes,
        data: StreamBytes::Owned(data.into()),
    }
}

fn xref_stream<'s>(
    rows: &BTreeMap<u32, [u64; 3]>,
    size: u32,
    trailer: &Trailer,
    id: &PdfString,
) -> Result<Body<'s>> {
    let width = |column: usize| {
        rows.values()
            .map(|row| byte_width(row[column]))
            .max()
            .unwrap_or(1)
    };
    let widths = [1, width(1), width(2)];
    let mut data = Vec::new();
    for num in 0..size {
        let row = match rows.get(&num) {
            Some(row) => *row,
            None if num == 0 => [0, 0, 65535],
            None => [0, 0, 0],
        };
        for (value, width) in row.iter().zip(widths) {
            data.extend_from_slice(&value.to_be_bytes()[8 - width..]);
        }
    }
    let mut dict = trailer_dict(trailer, size as usize, id);
    dict.insert("Type", Object::Name(Name::from("XRef")));
    dict.insert(
        "W",
        Object::Array(widths.iter().map(|&w| Object::Int(w as i64)).collect()),
    );
    Ok(stream_body(dict, flate_encode(&data)?))
}

fn byte_width(value: u64) -> usize {
    (8 - value.leading_zeros() as usize / 8).max(1)
}

fn startxref(offset: u64) -> String {
    format!("startxref\n{offset}\n%%EOF\n")
}

struct Sink<'o, 'l> {
    out: &'o mut dyn Write,
    limits: &'l CosLimits,
    hasher: Sha256Hasher,
    chunk: Vec<u8>,
}

impl<'o, 'l> Sink<'o, 'l> {
    fn new(out: &'o mut dyn Write, limits: &'l CosLimits) -> Self {
        Sink {
            out,
            limits,
            hasher: Sha256Hasher::new(),
            chunk: Vec::new(),
        }
    }

    fn emit(&mut self, bytes: &[u8]) -> Result<()> {
        self.hasher.update(bytes);
        self.out.write_all(bytes)?;
        Ok(())
    }

    fn body(&mut self, num: u32, body: &Body<'_>) -> Result<()> {
        self.limits.check()?;
        self.emit(header(num).as_bytes())?;
        match body {
            Body::Object(bytes) => {
                self.emit(bytes)?;
                self.emit(OBJECT_END)
            }
            Body::Stream { dict, data } => {
                self.emit(dict)?;
                self.emit(STREAM_START)?;
                match data {
                    StreamBytes::Source { src, offset, len } => self.copy(*src, *offset, *len)?,
                    StreamBytes::Owned(data) => self.emit(data)?,
                }
                self.emit(STREAM_END)
            }
        }
    }

    fn copy(&mut self, src: &dyn ByteSource, offset: u64, len: u64) -> Result<()> {
        let mut done = 0u64;
        let mut chunk = std::mem::take(&mut self.chunk);
        while done < len {
            self.limits.check()?;
            let count = usize::try_from(len - done).map_or(COPY_CHUNK, |rest| rest.min(COPY_CHUNK));
            chunk.resize(count, 0);
            src.read_exact_at(offset.saturating_add(done), &mut chunk)?;
            self.emit(&chunk)?;
            done += count as u64;
        }
        self.chunk = chunk;
        Ok(())
    }

    fn digest(&mut self) -> PdfString {
        let hasher = std::mem::replace(&mut self.hasher, Sha256Hasher::new());
        PdfString::hex(
            hasher
                .finish()
                .into_iter()
                .take(ID_LEN)
                .collect::<Vec<u8>>(),
        )
    }
}

fn trailer_dict(trailer: &Trailer, size: usize, id: &PdfString) -> Dict {
    let first = trailer.first_id.as_ref().unwrap_or(id);
    let mut dict = Dict::new();
    dict.insert("Size", Object::Int(size as i64));
    dict.insert("Root", Object::Ref(trailer.root));
    if let Some(info) = trailer.info {
        dict.insert("Info", Object::Ref(info));
    }
    dict.insert(
        "ID",
        Object::Array(vec![
            Object::String(first.clone()),
            Object::String(id.clone()),
        ]),
    );
    dict
}

fn table_trailer(trailer: &Trailer, size: usize, id: &PdfString, xref_offset: u64) -> Vec<u8> {
    let mut out = b"trailer\n".to_vec();
    write_object(&Object::Dict(trailer_dict(trailer, size, id)), &mut out);
    out.push(b'\n');
    out.extend_from_slice(startxref(xref_offset).as_bytes());
    out
}
