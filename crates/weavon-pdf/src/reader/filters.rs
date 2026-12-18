//! The stream filters: `FlateDecode`, `LZWDecode`, `ASCIIHexDecode`,
//! `ASCII85Decode` and `RunLengthDecode`, with the PNG and TIFF
//! predictors.
//!
//! Each filter stops when its output passes `limit` bytes, so a small
//! compressed stream cannot expand without bound. The output grows step
//! by step: no buffer size comes from a value in the file. Each filter
//! output takes bytes from the decode budget of the document. This is
//! also true for the output of a filter in the middle of a chain and for
//! the partial output of a filter that fails.

use std::io::Read;
use std::rc::Rc;
use weavon_ast::slicing::CopyExt as _;

use flate2::read::{DeflateDecoder, ZlibDecoder};

use super::parser::{Dict, Object};

/// Why a stream did not decode.
#[derive(Debug)]
pub(crate) enum FilterError {
    /// The decoded data is larger than the limit.
    Limit,
    /// The filter is not supported or the data is not valid.
    Other(String),
}

type FilterResult = std::result::Result<Vec<u8>, FilterError>;
type StageResult = std::result::Result<(), FilterError>;

fn other(message: impl Into<String>) -> FilterError {
    FilterError::Other(message.into())
}

/// The largest number of filters in one stream.
pub(crate) const MAX_FILTERS: usize = 8;

/// Decodes `data` with each filter in order. `parms` has the decode
/// parameters of each filter.
///
/// The output of each filter is at most `max_stream` bytes. Each output,
/// complete or partial, takes its size from `budget`. A filter that finds
/// `budget` too small stops with [`FilterError::Limit`].
pub(crate) fn decode(
    data: &[u8],
    filters: &[Rc<str>],
    parms: &[Option<Dict>],
    max_stream: usize,
    budget: &mut usize,
) -> FilterResult {
    if filters.len() > MAX_FILTERS {
        return Err(other("too many stream filters"));
    }
    if filters.is_empty() {
        if data.len() > max_stream.min(*budget) {
            return Err(FilterError::Limit);
        }
        *budget -= data.len();
        return Ok(data.to_vec());
    }
    let mut current: Option<Vec<u8>> = None;
    for (index, filter) in filters.iter().enumerate() {
        let input = current.as_deref().unwrap_or(data);
        let parms = parms.get(index).and_then(Option::as_ref);
        let limit = max_stream.min(*budget);
        let mut output = Vec::new();
        let result = weavon_ast::match_name! { &**filter,
            "FlateDecode" | "Fl" => inflate(input, limit, &mut output),
            "LZWDecode" | "LZW" => {
                let early = parms
                    .and_then(|parms| parms.get("EarlyChange"))
                    .and_then(Object::as_i64)
                    .unwrap_or(1)
                    != 0;
                lzw(input, early, limit, &mut output)
            },
            "ASCIIHexDecode" | "AHx" => ascii_hex(input, limit, &mut output),
            "ASCII85Decode" | "A85" => ascii85(input, limit, &mut output),
            "RunLengthDecode" | "RL" => run_length(input, limit, &mut output),
            other_filter => Err(other(weavon_ast::join_text!(
                "the stream filter /",
                other_filter,
                " is not supported"
            ))),
        };
        *budget = budget.saturating_sub(output.len());
        result?;
        current = Some(weavon_ast::match_name! { &**filter,
            // The predictor output is never larger than its input, which
            // the budget already counts.
            "FlateDecode" | "Fl" | "LZWDecode" | "LZW" => predict(output, parms)?,
            _ => output,
        });
    }
    Ok(current.unwrap_or_default())
}

fn inflate(data: &[u8], limit: usize, out: &mut Vec<u8>) -> StageResult {
    let read = |reader: &mut dyn Read, out: &mut Vec<u8>| {
        reader.take(limit as u64 + 1).read_to_end(out).is_ok()
    };
    let ok = read(&mut ZlibDecoder::new(data), out);
    if !ok && out.is_empty() {
        // Some writers omit the zlib header.
        let raw_ok = read(&mut DeflateDecoder::new(data), out);
        if !raw_ok && out.is_empty() {
            return Err(other("the compressed stream data is not valid"));
        }
    }
    if out.len() > limit {
        return Err(FilterError::Limit);
    }
    Ok(())
}

fn int(parms: &Dict, key: &str, default: i64) -> i64 {
    parms.get(key).and_then(Object::as_i64).unwrap_or(default)
}

/// Reverses a PNG or TIFF predictor. The output is never larger than the
/// input.
fn predict(data: Vec<u8>, parms: Option<&Dict>) -> FilterResult {
    let Some(parms) = parms else {
        return Ok(data);
    };
    let predictor = int(parms, "Predictor", 1);
    if predictor <= 1 {
        return Ok(data);
    }
    let colors = int(parms, "Colors", 1);
    let bits = int(parms, "BitsPerComponent", 8);
    let columns = int(parms, "Columns", 1);
    if !(1..=32).contains(&colors)
        || ![1, 2, 4, 8, 16].contains(&bits)
        || !(1..=1 << 20).contains(&columns)
    {
        return Err(other("the predictor parameters are not valid"));
    }
    let (colors, bits, columns) = (colors as usize, bits as usize, columns as usize);
    let pixel_bits = colors * bits;
    let pixel_bytes = (pixel_bits / 8).max(1);
    let row_len = (pixel_bits * columns).div_ceil(8);
    match predictor {
        2 => tiff(data, colors, bits, row_len),
        10..=15 => Ok(png(&data, pixel_bytes, row_len)),
        _ => Err(other(weavon_ast::join_text!(
            "the predictor ",
            predictor,
            " is not supported"
        ))),
    }
}

fn png(data: &[u8], pixel_bytes: usize, row_len: usize) -> Vec<u8> {
    // A row is never longer than the data, so the buffers stay small.
    let row_len = row_len.min(data.len());
    let mut out = Vec::new();
    let mut previous = vec![0u8; row_len];
    let mut row = vec![0u8; row_len];
    for chunk in data.chunks(row_len + 1) {
        let Some((&filter, source)) = chunk.split_first() else {
            break;
        };
        let count = source.len();
        for (index, &src_byte) in source.iter().enumerate() {
            let left = index
                .checked_sub(pixel_bytes)
                .and_then(|j| row.get(j).copied())
                .unwrap_or(0);
            let up = previous.get(index).copied().unwrap_or(0);
            let corner = index
                .checked_sub(pixel_bytes)
                .and_then(|j| previous.get(j).copied())
                .unwrap_or(0);
            let predicted = match filter {
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => 0,
            };
            if let Some(slot) = row.get_mut(index) {
                *slot = src_byte.wrapping_add(predicted);
            }
        }
        if let Some(r) = row.get(..count) {
            out.extend_from_slice(r);
            if let Some(p) = previous.get_mut(..count) {
                p.copy_all(r);
            }
        }
    }
    out
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let estimate = i16::from(left) + i16::from(up) - i16::from(corner);
    let to_left = (estimate - i16::from(left)).abs();
    let to_up = (estimate - i16::from(up)).abs();
    let to_corner = (estimate - i16::from(corner)).abs();
    if to_left <= to_up && to_left <= to_corner {
        left
    } else if to_up <= to_corner {
        up
    } else {
        corner
    }
}

fn tiff(mut data: Vec<u8>, colors: usize, bits: usize, row_len: usize) -> FilterResult {
    if row_len == 0 {
        return Ok(data);
    }
    match bits {
        8 => {
            for row in data.chunks_mut(row_len) {
                for index in colors..row.len() {
                    row[index] = row[index].wrapping_add(row[index - colors]);
                }
            }
        }
        16 => {
            let step = colors * 2;
            for row in data.chunks_mut(row_len) {
                let mut index = step;
                while index + 1 < row.len() {
                    let left = u16::from_be_bytes([
                        row.get(index - step).copied().unwrap_or(0),
                        row.get(index - step + 1).copied().unwrap_or(0),
                    ]);
                    let value = u16::from_be_bytes([
                        row.get(index).copied().unwrap_or(0),
                        row.get(index + 1).copied().unwrap_or(0),
                    ]);
                    let sum = value.wrapping_add(left).to_be_bytes();
                    if let Some(dst) = row.get_mut(index..index + 2) {
                        dst.copy_from_slice(&sum);
                    }
                    index += 2;
                }
            }
        }
        _ => return Err(other("the TIFF predictor supports 8 and 16 bits only")),
    }
    Ok(data)
}

fn push_checked(out: &mut Vec<u8>, bytes: &[u8], limit: usize) -> Result<(), FilterError> {
    if out.len() + bytes.len() > limit {
        return Err(FilterError::Limit);
    }
    out.extend_from_slice(bytes);
    Ok(())
}

fn ascii_hex(data: &[u8], limit: usize, out: &mut Vec<u8>) -> StageResult {
    let mut high: Option<u8> = None;
    for &byte in data {
        if byte == b'>' {
            break;
        }
        let value = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            b'A'..=b'F' => byte - b'A' + 10,
            _ if super::parser::is_white(byte) => continue,
            _ => return Err(other("the ASCIIHexDecode data is not valid")),
        };
        match high.take() {
            Some(first) => push_checked(out, &[first << 4 | value], limit)?,
            None => high = Some(value),
        }
    }
    if let Some(first) = high {
        push_checked(out, &[first << 4], limit)?;
    }
    Ok(())
}

fn ascii85(data: &[u8], limit: usize, out: &mut Vec<u8>) -> StageResult {
    let data = data.strip_prefix(b"<~").unwrap_or(data);
    let mut group = [0u8; 5];
    let mut count = 0usize;
    let mut index = 0usize;
    while index < data.len() {
        let byte = data[index];
        index += 1;
        match byte {
            b'~' => break,
            b'z' if count == 0 => push_checked(out, &[0; 4], limit)?,
            b'!'..=b'u' => {
                if let Some(slot) = group.get_mut(count) {
                    *slot = byte - b'!';
                }
                count += 1;
                if count == 5 {
                    push_checked(out, &base85_word(&group)?, limit)?;
                    count = 0;
                }
            }
            _ if super::parser::is_white(byte) => {}
            _ => return Err(other("the ASCII85Decode data is not valid")),
        }
    }
    if count == 1 {
        return Err(other("the ASCII85Decode data ends in a partial group"));
    }
    if count > 1 {
        for slot in group.iter_mut().skip(count) {
            *slot = 84;
        }
        let word = base85_word(&group)?;
        push_checked(out, word.get(..count - 1).unwrap_or_default(), limit)?;
    }
    Ok(())
}

fn base85_word(group: &[u8; 5]) -> Result<[u8; 4], FilterError> {
    let value = group
        .iter()
        .fold(0u64, |value, &digit| value * 85 + u64::from(digit));
    let value = u32::try_from(value).map_err(|_| other("an ASCII85 group is too large"))?;
    Ok(value.to_be_bytes())
}

fn run_length(data: &[u8], limit: usize, out: &mut Vec<u8>) -> StageResult {
    let mut index = 0usize;
    while let Some(&length) = data.get(index) {
        index += 1;
        match length {
            128 => break,
            0..=127 => {
                let end = (index + usize::from(length) + 1).min(data.len());
                push_checked(out, data.get(index..end).unwrap_or_default(), limit)?;
                index = end;
            }
            _ => {
                let Some(&byte) = data.get(index) else {
                    break;
                };
                index += 1;
                let count = 257 - usize::from(length);
                if out.len() + count > limit {
                    return Err(FilterError::Limit);
                }
                out.resize(out.len() + count, byte);
            }
        }
    }
    Ok(())
}

/// Decodes LZW data. The table holds each code as its prefix code and its
/// last byte, so it never holds more than 4096 small entries.
fn lzw(data: &[u8], early: bool, limit: usize, out: &mut Vec<u8>) -> StageResult {
    const CLEAR: usize = 256;
    const END: usize = 257;
    let mut table: Vec<(u16, u8)> = (0..=255u8).map(|byte| (u16::MAX, byte)).collect();
    table.push((u16::MAX, 0));
    table.push((u16::MAX, 0));
    let mut scratch = Vec::new();
    let mut previous: Option<usize> = None;
    let mut width = 9u32;
    let mut buffer = 0u32;
    let mut buffered = 0u32;
    let mut bytes = data.iter();
    loop {
        while buffered < width {
            let Some(&byte) = bytes.next() else {
                return Ok(());
            };
            buffer = (buffer << 8) | u32::from(byte);
            buffered += 8;
        }
        let code = ((buffer >> (buffered - width)) & ((1 << width) - 1)) as usize;
        buffered -= width;
        if code == CLEAR {
            table.truncate(258);
            width = 9;
            previous = None;
            continue;
        }
        if code == END {
            return Ok(());
        }
        scratch.clear();
        if code < table.len() {
            expand(&table, code, &mut scratch);
        } else if let Some(previous) = previous
            && code == table.len()
        {
            expand(&table, previous, &mut scratch);
            let first = scratch.first().copied().unwrap_or(0);
            scratch.push(first);
        } else {
            return Err(other("the LZWDecode data is not valid"));
        }
        if let Some(previous) = previous
            && table.len() < 4096
        {
            table.push((previous as u16, scratch.first().copied().unwrap_or(0)));
        }
        previous = Some(code);
        push_checked(out, &scratch, limit)?;
        let next = table.len() + usize::from(early);
        width = match next {
            0..512 => 9,
            512..1024 => 10,
            1024..2048 => 11,
            _ => 12,
        };
    }
}

fn expand(table: &[(u16, u8)], code: usize, out: &mut Vec<u8>) {
    let start = out.len();
    let mut current = code;
    // Each code has fewer than 4096 bytes, as each table entry adds one.
    for _ in 0..4096 {
        let Some(&(prefix, byte)) = table.get(current) else {
            break;
        };
        out.push(byte);
        if prefix == u16::MAX {
            break;
        }
        current = usize::from(prefix);
    }
    if let Some(tail) = out.get_mut(start..) {
        tail.reverse();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zlib(bytes: &[u8]) -> Vec<u8> {
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn run(data: &[u8], filters: &[&str], parms: &[Option<Dict>], limit: usize) -> FilterResult {
        let filters: Vec<Rc<str>> = filters.iter().map(|&name| name.into()).collect();
        let mut budget = usize::MAX;
        decode(data, &filters, parms, limit, &mut budget)
    }

    #[test]
    fn flate_stops_at_the_limit() {
        let bomb = zlib(&vec![0u8; 1 << 20]);
        assert!(matches!(
            run(&bomb, &["FlateDecode"], &[], 1000),
            Err(FilterError::Limit)
        ));
    }

    #[test]
    fn middle_and_failed_outputs_take_from_the_budget() {
        // The first filter inflates 4,000 bytes. The second filter fails
        // on them. The budget still loses the 4,000 bytes.
        let inflated = zlib(&[b'x'; 4000]);
        let filters: [Rc<str>; 2] = ["FlateDecode".into(), "ASCIIHexDecode".into()];
        let mut budget = 1 << 20;
        assert!(matches!(
            decode(&inflated, &filters, &[], 1 << 20, &mut budget),
            Err(FilterError::Other(_))
        ));
        assert_eq!(budget, (1 << 20) - 4000);
        // A predictor that fails after the inflate also keeps the charge.
        let mut parms = Dict::new();
        parms.insert("Predictor".into(), Object::Int(99));
        let mut budget = 1 << 20;
        assert!(
            decode(
                &inflated,
                &filters[..1],
                &[Some(parms)],
                1 << 20,
                &mut budget
            )
            .is_err()
        );
        assert_eq!(budget, (1 << 20) - 4000);
        // A used-up budget stops the next stream.
        let mut budget = 3000;
        assert!(matches!(
            decode(&inflated, &filters[..1], &[], 1 << 20, &mut budget),
            Err(FilterError::Limit)
        ));
        assert_eq!(budget, 0);
    }

    #[test]
    fn png_up_predictor_restores_rows() {
        // Two rows of three bytes, the second with the Up filter.
        let filtered = [0, 1, 2, 3, 2, 1, 1, 1];
        let mut parms = Dict::new();
        parms.insert("Predictor".into(), Object::Int(12));
        parms.insert("Columns".into(), Object::Int(3));
        let out = run(&zlib(&filtered), &["FlateDecode"], &[Some(parms)], 100).unwrap();
        assert_eq!(out, [1, 2, 3, 2, 3, 4]);
    }

    #[test]
    fn ascii_filters_decode() {
        let hex = run(b"48 65 6C6C6F>", &["AHx"], &[], 100).unwrap();
        assert_eq!(hex, b"Hello");
        let a85 = run(b"87cURDZ~>", &["A85"], &[], 100).unwrap();
        assert_eq!(a85, b"Hello");
        let rle = run(&[2, b'a', b'b', b'c', 254, b'x', 128], &["RL"], &[], 100).unwrap();
        assert_eq!(rle, b"abcxxx");
    }

    #[test]
    fn lzw_decodes_the_reference_example() {
        // The example of the PDF reference: 45 45 45 45 45 65 45 45 45 66.
        let data = [0x80, 0x0B, 0x60, 0x50, 0x22, 0x0C, 0x0C, 0x85, 0x01];
        let out = run(&data, &["LZWDecode"], &[], 100).unwrap();
        assert_eq!(out, [45, 45, 45, 45, 45, 65, 45, 45, 45, 66]);
    }

    #[test]
    fn unsupported_filters_are_errors() {
        assert!(matches!(
            run(b"x", &["DCTDecode"], &[], 100),
            Err(FilterError::Other(_))
        ));
    }
}
