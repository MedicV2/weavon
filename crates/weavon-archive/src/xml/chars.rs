//! XML character class checks.

use weavon_ast::slicing::SliceExt as _;

pub(super) fn is_xml_whitespace(text: &str) -> bool {
    text.bytes()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
}

/// Fast single-pass 32-byte SWAR scan for the first XML 1.0 illegal character
/// in a valid UTF-8 string.
pub fn first_invalid_xml_char(text: &str) -> Option<(usize, char)> {
    const LO: u64 = 0x2020_2020_2020_2020;
    const HI: u64 = 0x8080_8080_8080_8080;

    let bytes = text.as_bytes();
    let len = bytes.len();
    let (words, tail) = bytes.as_chunks::<8>();
    let (quads, rem_words) = words.as_chunks::<4>();

    for (qi, &[c0, c1, c2, c3]) in quads.iter().enumerate() {
        let w0 = u64::from_ne_bytes(c0);
        let w1 = u64::from_ne_bytes(c1);
        let w2 = u64::from_ne_bytes(c2);
        let w3 = u64::from_ne_bytes(c3);
        let bad = ((w0 | w0.wrapping_sub(LO))
            | (w1 | w1.wrapping_sub(LO))
            | (w2 | w2.wrapping_sub(LO))
            | (w3 | w3.wrapping_sub(LO)))
            & HI;
        if bad != 0
            && let Err(found) = check_xml_quad(bytes, qi * 32, [c0, c1, c2, c3], [w0, w1, w2, w3])
        {
            return Some(found);
        }
    }

    let rem_start = quads.len() * 32;
    for (wi, &chunk) in rem_words.iter().enumerate() {
        let w = u64::from_ne_bytes(chunk);
        if ((w | w.wrapping_sub(LO)) & HI) != 0
            && let Err(found) = check_xml_word(bytes, rem_start + wi * 8, chunk)
        {
            return Some(found);
        }
    }

    let tail_start = len - tail.len();
    check_xml_char_slice(bytes, tail_start, len)
}

#[inline(never)]
fn check_xml_quad(
    bytes: &[u8],
    base: usize,
    chunks: [[u8; 8]; 4],
    words: [u64; 4],
) -> Result<(), (usize, char)> {
    const LO: u64 = 0x2020_2020_2020_2020;
    const HI: u64 = 0x8080_8080_8080_8080;
    for k in 0..4 {
        let w = words[k];
        if ((w | w.wrapping_sub(LO)) & HI) != 0 {
            check_xml_word(bytes, base + k * 8, chunks[k])?;
        }
    }
    Ok(())
}

#[inline(always)]
fn check_xml_word(bytes: &[u8], base: usize, chunk: [u8; 8]) -> Result<(), (usize, char)> {
    for (j, &b) in chunk.iter().enumerate() {
        if b < 0x20 {
            if !matches!(b, 0x09 | 0x0A | 0x0D) {
                return Err((base + j, char::from(b)));
            }
        } else if b == 0xEF
            && let Some(found) = check_nonchar_ef(bytes, base + j)
        {
            return Err(found);
        }
    }
    Ok(())
}

#[cold]
#[inline(never)]
fn check_nonchar_ef(bytes: &[u8], i: usize) -> Option<(usize, char)> {
    if i + 2 < bytes.len() && bytes.copy_at(i + 1) == 0xBF && matches!(bytes[i + 2], 0xBE | 0xBF) {
        let ch = if bytes[i + 2] == 0xBE {
            '\u{FFFE}'
        } else {
            '\u{FFFF}'
        };
        return Some((i, ch));
    }
    None
}

#[cold]
#[inline(never)]
fn check_xml_char_slice(bytes: &[u8], mut i: usize, end: usize) -> Option<(usize, char)> {
    while i < end {
        let b = bytes.copy_at(i);
        if b < 0x20 {
            if !matches!(b, 0x09 | 0x0A | 0x0D) {
                return Some((i, char::from(b)));
            }
        } else if b == 0xEF
            && let Some(found) = check_nonchar_ef(bytes, i)
        {
            return Some(found);
        }
        i += 1;
    }
    None
}
