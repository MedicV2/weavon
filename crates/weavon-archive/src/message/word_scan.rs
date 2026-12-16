const ONES: u64 = splat(0x01);
const HIGH: u64 = splat(0x80);
const CASE_BIT: u64 = splat(0x20);

const fn splat(byte: u8) -> u64 {
    u64::from_le_bytes([byte; 8])
}

pub(super) fn find(bytes: &[u8], needle: u8) -> Option<usize> {
    first(bytes, |word| {
        let differ = word ^ splat(needle);
        differ.wrapping_sub(ONES) & !differ & HIGH
    })
}

pub(super) fn base64_prefix_len(bytes: &[u8]) -> usize {
    first(bytes, not_base64).unwrap_or(bytes.len())
}

/// At `opt-level = "z"` an iterator chain here does not inline, and each
/// word then costs a call.
fn first(bytes: &[u8], hits: impl Fn(u64) -> u64) -> Option<usize> {
    let (words, tail) = bytes.as_chunks::<8>();
    let mut start = 0;
    for word in words {
        let found = hits(u64::from_le_bytes(*word));
        if found != 0 {
            return Some(start + (found.trailing_zeros() / 8) as usize);
        }
        start += 8;
    }
    let mut last = [0; 8];
    last[..tail.len()].copy_from_slice(tail);
    let at = start + (hits(u64::from_le_bytes(last)).trailing_zeros() / 8) as usize;
    (at < bytes.len()).then_some(at)
}

fn not_base64(word: u64) -> u64 {
    let low = word & !HIGH;
    let letters = in_range(low | CASE_BIT, b'a', b'z');
    let slash_or_digit = in_range(low, b'/', b'9');
    let plus = in_range(low, b'+', b'+');
    (word | !(letters | slash_or_digit | plus)) & HIGH
}

fn in_range(low: u64, min: u8, max: u8) -> u64 {
    low.wrapping_add(splat(0x80 - min)) & !low.wrapping_add(splat(0x7F - max))
}
