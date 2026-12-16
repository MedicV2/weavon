//! The stream filters (ISO 32000-1, 7.4) that the crate decodes.

use std::io::{self, BufRead, BufReader, Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

use crate::error::{CosError, Result};
use crate::lexer::{hex_digit, is_whitespace};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Name};

const CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Filter {
    Flate,
    AsciiHex,
    Ascii85,
    RunLength,
}

impl Filter {
    pub(crate) fn from_name(name: &Name) -> Result<Self> {
        Ok(match name.as_bytes() {
            b"FlateDecode" | b"Fl" => Filter::Flate,
            b"ASCIIHexDecode" | b"AHx" => Filter::AsciiHex,
            b"ASCII85Decode" | b"A85" => Filter::Ascii85,
            b"RunLengthDecode" | b"RL" => Filter::RunLength,
            _ => return Err(CosError::UnsupportedFilter(name.clone())),
        })
    }
}

pub(crate) fn decode(
    filter: Filter,
    input: &mut dyn Read,
    parms: Option<&Dict>,
    limits: &CosLimits,
    offset: u64,
) -> Result<Vec<u8>> {
    let cap = limits.max_decoded_len;
    let out = match filter {
        Filter::Flate => predict(flate(input, limits, offset)?, parms, limits, offset)?,
        Filter::AsciiHex => ascii_hex(&mut BufReader::new(input), cap, offset)?,
        Filter::Ascii85 => ascii85(&mut BufReader::new(input), cap, offset)?,
        Filter::RunLength => run_length(&mut BufReader::new(input), cap, offset)?,
    };
    Ok(out)
}

pub(crate) fn flate_encode(data: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data)?;
    Ok(encoder.finish()?)
}

pub(crate) struct Checked<'l, R> {
    inner: R,
    limits: &'l CosLimits,
}

impl<'l, R: Read> Checked<'l, R> {
    pub(crate) fn new(inner: R, limits: &'l CosLimits) -> Self {
        Checked { inner, limits }
    }
}

impl<R: Read> Read for Checked<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.limits.check()?;
        Ok(self.inner.read(buf).map_err(CosError::Io)?)
    }
}

pub(crate) fn read_capped(input: &mut dyn Read, limits: &CosLimits) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    pump(input, &mut out, limits)?;
    Ok(out)
}

fn pump(input: &mut dyn Read, out: &mut Vec<u8>, limits: &CosLimits) -> io::Result<()> {
    let mut chunk = vec![0; CHUNK];
    loop {
        limits.check()?;
        let count = match input.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        push(out, &chunk[..count], limits.max_decoded_len)?;
    }
}

/// Data that ends early after some output gives that output, because some
/// PDF writers leave out the Adler-32 checksum.
fn flate(input: &mut dyn Read, limits: &CosLimits, offset: u64) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    match pump(&mut ZlibDecoder::new(input), &mut out, limits) {
        Ok(()) => Ok(out),
        Err(error) => match error.downcast::<CosError>() {
            Ok(stop) => Err(stop),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof && !out.is_empty() => {
                Ok(out)
            }
            Err(_) => Err(CosError::malformed(offset, "the Flate data is not valid")),
        },
    }
}

fn next_byte(input: &mut dyn BufRead) -> Result<Option<u8>> {
    let byte = input.fill_buf()?.first().copied();
    if byte.is_some() {
        input.consume(1);
    }
    Ok(byte)
}

fn push(out: &mut Vec<u8>, bytes: &[u8], cap: u64) -> Result<()> {
    out.extend_from_slice(bytes);
    if out.len() as u64 > cap {
        return Err(CosError::Limit(Limit::DecodedLen));
    }
    Ok(())
}

fn ascii_hex(input: &mut dyn BufRead, cap: u64, offset: u64) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut high: Option<u8> = None;
    while let Some(byte) = next_byte(input)? {
        if byte == b'>' {
            break;
        }
        if is_whitespace(byte) {
            continue;
        }
        let digit = hex_digit(byte).ok_or_else(|| {
            CosError::malformed(
                offset,
                "ASCIIHexDecode data has a byte that is not a hex digit",
            )
        })?;
        match high.take() {
            Some(first) => push(&mut out, &[first << 4 | digit], cap)?,
            None => high = Some(digit),
        }
    }
    if let Some(first) = high {
        push(&mut out, &[first << 4], cap)?;
    }
    Ok(out)
}

fn ascii85(input: &mut dyn BufRead, cap: u64, offset: u64) -> Result<Vec<u8>> {
    let malformed = |reason| CosError::malformed(offset, reason);
    let mut out = Vec::new();
    let mut group = [0u8; 5];
    let mut filled = 0;
    while let Some(byte) = next_byte(input)? {
        match byte {
            b'~' => {
                if next_significant(input)? != Some(b'>') {
                    return Err(malformed("ASCII85Decode data has a ~ that no > follows"));
                }
                break;
            }
            b'z' if filled == 0 => push(&mut out, &[0; 4], cap)?,
            b'!'..=b'u' => {
                group[filled] = byte - b'!';
                filled += 1;
                if filled == 5 {
                    let value = base85(&group)
                        .ok_or_else(|| malformed("an ASCII85Decode group is too large"))?;
                    push(&mut out, &value.to_be_bytes(), cap)?;
                    filled = 0;
                }
            }
            _ if is_whitespace(byte) => {}
            _ => {
                return Err(malformed(
                    "ASCII85Decode data has a byte outside the alphabet",
                ));
            }
        }
    }
    match filled {
        0 => {}
        1 => {
            return Err(malformed(
                "ASCII85Decode data ends in a group of one character",
            ));
        }
        _ => {
            group[filled..].fill(b'u' - b'!');
            let value =
                base85(&group).ok_or_else(|| malformed("an ASCII85Decode group is too large"))?;
            push(&mut out, &value.to_be_bytes()[..filled - 1], cap)?;
        }
    }
    Ok(out)
}

fn next_significant(input: &mut dyn BufRead) -> Result<Option<u8>> {
    loop {
        match next_byte(input)? {
            Some(byte) if is_whitespace(byte) => {}
            other => return Ok(other),
        }
    }
}

fn base85(group: &[u8; 5]) -> Option<u32> {
    let value = group
        .iter()
        .fold(0u64, |value, &digit| value * 85 + u64::from(digit));
    u32::try_from(value).ok()
}

fn run_length(input: &mut dyn BufRead, cap: u64, offset: u64) -> Result<Vec<u8>> {
    let short = || CosError::malformed(offset, "RunLengthDecode data ends inside a run");
    let mut out = Vec::new();
    while let Some(length) = next_byte(input)? {
        match length {
            128 => break,
            0..=127 => {
                for _ in 0..=length {
                    let byte = next_byte(input)?.ok_or_else(short)?;
                    push(&mut out, &[byte], cap)?;
                }
            }
            _ => {
                let byte = next_byte(input)?.ok_or_else(short)?;
                push(&mut out, &vec![byte; 257 - usize::from(length)], cap)?;
            }
        }
    }
    Ok(out)
}

/// Undoes the predictor of the decode parameters (ISO 32000-1, 7.4.4.4).
fn predict(
    data: Vec<u8>,
    parms: Option<&Dict>,
    limits: &CosLimits,
    offset: u64,
) -> Result<Vec<u8>> {
    let malformed = |reason| CosError::malformed(offset, reason);
    let Some(parms) = parms else {
        return Ok(data);
    };
    let predictor = parms.get_int(b"Predictor").unwrap_or(1);
    if predictor <= 1 {
        return Ok(data);
    }
    let colors = parms.get_int(b"Colors").unwrap_or(1);
    let bpc = parms.get_int(b"BitsPerComponent").unwrap_or(8);
    let columns = parms.get_int(b"Columns").unwrap_or(1);
    if !(1..=32).contains(&colors)
        || ![1, 2, 4, 8, 16].contains(&bpc)
        || !(1..=1 << 20).contains(&columns)
    {
        return Err(malformed(
            "the predictor has a Colors, BitsPerComponent or Columns value out of range",
        ));
    }
    let (colors, bpc, columns) = (colors as usize, bpc as usize, columns as usize);
    let row_len = (colors * bpc * columns).div_ceil(8);
    let stride = match predictor {
        2 => row_len,
        10..=15 => row_len + 1,
        _ => return Err(malformed("the predictor is not 1, 2 or 10 to 15")),
    };
    if !data.len().is_multiple_of(stride) {
        return Err(malformed("the predictor data ends inside a row"));
    }
    if predictor == 2 {
        tiff(data, row_len, colors, bpc, columns, limits)
    } else {
        png(&data, row_len, (colors * bpc).div_ceil(8), limits, offset)
    }
}

fn group_len(stride: usize) -> usize {
    (CHUNK / stride).max(1) * stride
}

fn png(
    data: &[u8],
    row_len: usize,
    bpp: usize,
    limits: &CosLimits,
    offset: u64,
) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    for group in data.chunks(group_len(row_len + 1)) {
        limits.check()?;
        for row in group.chunks_exact(row_len + 1) {
            let (kind, raw) = (row[0], &row[1..]);
            let start = out.len();
            out.extend_from_slice(raw);
            for i in start..out.len() {
                let column = i - start;
                let left = if column >= bpp { out[i - bpp] } else { 0 };
                let up = if start > 0 { out[i - row_len] } else { 0 };
                let up_left = if start > 0 && column >= bpp {
                    out[i - row_len - bpp]
                } else {
                    0
                };
                let base = match kind {
                    0 => 0,
                    1 => left,
                    2 => up,
                    3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                    4 => paeth(left, up, up_left),
                    _ => {
                        return Err(CosError::malformed(
                            offset,
                            "a PNG predictor row has a type above 4",
                        ));
                    }
                };
                out[i] = out[i].wrapping_add(base);
            }
        }
    }
    Ok(out)
}

fn paeth(left: u8, up: u8, up_left: u8) -> u8 {
    let estimate = i16::from(left) + i16::from(up) - i16::from(up_left);
    let distance = |value: u8| (estimate - i16::from(value)).abs();
    if distance(left) <= distance(up) && distance(left) <= distance(up_left) {
        left
    } else if distance(up) <= distance(up_left) {
        up
    } else {
        up_left
    }
}

fn tiff(
    mut data: Vec<u8>,
    row_len: usize,
    colors: usize,
    bpc: usize,
    columns: usize,
    limits: &CosLimits,
) -> Result<Vec<u8>> {
    let mask = (1u32 << bpc) - 1;
    for group in data.chunks_mut(group_len(row_len)) {
        limits.check()?;
        for row in group.chunks_exact_mut(row_len) {
            for index in colors..colors * columns {
                let value = component(row, index, bpc) + component(row, index - colors, bpc);
                set_component(row, index, bpc, value & mask);
            }
        }
    }
    Ok(data)
}

fn component(row: &[u8], index: usize, bpc: usize) -> u32 {
    (index * bpc..(index + 1) * bpc).fold(0, |value, bit| {
        value << 1 | u32::from(row[bit / 8] >> (7 - bit % 8) & 1)
    })
}

fn set_component(row: &mut [u8], index: usize, bpc: usize, value: u32) {
    for (place, bit) in (index * bpc..(index + 1) * bpc).enumerate() {
        let mask = 1u8 << (7 - bit % 8);
        if value >> (bpc - 1 - place) & 1 == 1 {
            row[bit / 8] |= mask;
        } else {
            row[bit / 8] &= !mask;
        }
    }
}
