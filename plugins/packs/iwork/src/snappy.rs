//! The compression of an `.iwa` file.
//!
//! An `.iwa` file is a sequence of chunks. Each chunk has the type byte
//! `0x00`, a 3-byte little-endian length, and that many bytes of one raw
//! Snappy stream. Unlike the Snappy framing format, a chunk has no
//! checksum. The streams decompress independently, and the file is the
//! concatenation of their output.
//!
//! A raw Snappy stream starts with its decompressed length as a varint.
//! Each element after it is a literal or a copy of earlier output of the
//! same stream. The low 2 bits of the tag byte give the element type.

use weavon_plugin_sdk::Failure;

use crate::proto::{take, varint};
use crate::{MAX_CHUNK_BYTES, MAX_CHUNKS};

const CHUNK_HEADER: usize = 4;

struct Stream<'a> {
    len: usize,
    elements: &'a [u8],
}

fn streams(data: &[u8], cap: u64) -> Result<(Vec<Stream<'_>>, usize), Failure> {
    let mut streams = Vec::new();
    let mut total: u64 = 0;
    let mut pos = 0;
    while pos < data.len() {
        if streams.len() == MAX_CHUNKS {
            return Err(Failure::Limit);
        }
        let header = take(data, &mut pos, CHUNK_HEADER as u64)?;
        let [0, low, middle, high] = *header else {
            return Err(Failure::Malformed);
        };
        let chunk = take(
            data,
            &mut pos,
            u64::from(u32::from_le_bytes([low, middle, high, 0])),
        )?;
        let mut start = 0;
        let len = varint(chunk, &mut start)?;
        total = total.saturating_add(len);
        if len > MAX_CHUNK_BYTES || total > cap {
            return Err(Failure::Limit);
        }
        streams.push(Stream {
            len: usize::try_from(len).map_err(|_| Failure::Limit)?,
            elements: chunk.get(start..).unwrap_or_default(),
        });
    }
    Ok((streams, usize::try_from(total).map_err(|_| Failure::Limit)?))
}

pub(crate) fn decompress(data: &[u8], cap: u64) -> Result<Vec<u8>, Failure> {
    let (streams, total) = streams(data, cap)?;
    let mut out = Vec::new();
    out.try_reserve_exact(total).map_err(|_| Failure::Limit)?;
    for stream in streams {
        decompress_stream(&stream, &mut out)?;
    }
    Ok(out)
}

fn decompress_stream(stream: &Stream<'_>, out: &mut Vec<u8>) -> Result<(), Failure> {
    let input = stream.elements;
    let start = out.len();
    let end = start + stream.len;
    let mut pos = 0;
    while pos < input.len() {
        let tag = *input.get(pos).ok_or(Failure::Malformed)?;
        pos += 1;
        let (len, offset) = match tag & 3 {
            0 => {
                let len = literal_len(input, &mut pos, tag)?;
                if len > end - out.len() {
                    return Err(Failure::Malformed);
                }
                out.extend_from_slice(take(input, &mut pos, len as u64)?);
                continue;
            }
            1 => {
                let offset = (usize::from(tag >> 5) << 8) | le(take(input, &mut pos, 1)?);
                (4 + usize::from((tag >> 2) & 7), offset)
            }
            2 => (1 + usize::from(tag >> 2), le(take(input, &mut pos, 2)?)),
            _ => (1 + usize::from(tag >> 2), le(take(input, &mut pos, 4)?)),
        };
        copy(out, start, end, offset, len)?;
    }
    if out.len() == end {
        Ok(())
    } else {
        Err(Failure::Malformed)
    }
}

/// Reads the length of a literal. A tag value below 60 holds the length
/// minus one. For a value from 60 to 63, a little-endian integer after the
/// tag holds the length minus one, and its byte count is the value minus 59.
fn literal_len(input: &[u8], pos: &mut usize, tag: u8) -> Result<usize, Failure> {
    let short = usize::from(tag >> 2);
    let minus_one = if short < 60 {
        short
    } else {
        le(take(input, pos, (short - 59) as u64)?)
    };
    minus_one.checked_add(1).ok_or(Failure::Malformed)
}

fn le(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .rev()
        .fold(0, |value, byte| (value << 8) | usize::from(*byte))
}

/// A Snappy copy can be longer than its offset, so its source can overlap
/// the bytes that it writes.
fn copy(
    out: &mut Vec<u8>,
    start: usize,
    end: usize,
    offset: usize,
    len: usize,
) -> Result<(), Failure> {
    if offset == 0 || offset > out.len() - start || len > end - out.len() {
        return Err(Failure::Malformed);
    }
    let from = out.len() - offset;
    let mut left = len;
    while left > 0 {
        let run = left.min(out.len() - from);
        out.extend_from_within(from..from + run);
        left -= run;
    }
    Ok(())
}
