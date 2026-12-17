//! The password of revisions 5 and 6 (ISO 32000-2, 7.6.4.3.3, Algorithm
//! 2.A). The algorithm applies SASLprep (RFC 4013) to the password and
//! keeps at most `PASSWORD_LIMIT` bytes of UTF-8.

use weavon_core::shared::nfc;

/// The full compatibility decomposition (NFKD) of each character whose
/// NFKD is not its canonical decomposition, from the Unicode Character
/// Database 18.0.0. `tools/compat_table.py` writes the file and gives its
/// format.
const COMPAT: &[u8] = include_bytes!("compat.bin");

fn read_leb128(bytes: &mut &[u8]) -> u32 {
    let mut value = 0u32;
    let mut shift = 0u32;
    while let Some((&byte, rest)) = bytes.split_first() {
        *bytes = rest;
        value |= u32::from(byte & 0x7f).wrapping_shl(shift);
        shift += 7;
        if byte < 0x80 {
            break;
        }
    }
    value
}

fn sorted_nfkd_table() -> Vec<(u32, String)> {
    let data = weavon_data::inflate_zlib(COMPAT).unwrap_or_default();
    let mut columns = [&data[..]; 4];
    let count = read_leb128(&mut columns[0]);
    for at in 1..4 {
        let mut column = columns[at - 1];
        for _ in 0..count {
            read_leb128(&mut column);
        }
        columns[at] = column;
    }
    let [gaps, lengths, deltas, others] = &mut columns;
    let mut table = Vec::new();
    let (mut code, mut first) = (0u32, 0u32);
    for _ in 0..count {
        code = code.wrapping_add(read_leb128(gaps));
        let length = read_leb128(lengths);
        let delta = read_leb128(deltas);
        first = first.wrapping_add_signed((delta >> 1) as i32 ^ -((delta & 1) as i32));
        let mut nfkd = String::new();
        for at in 0..length {
            let c = if at == 0 { first } else { read_leb128(others) };
            nfkd.extend(char::from_u32(c));
        }
        table.push((code, nfkd));
    }
    table
}

pub(super) fn map_and_normalize(given: &[u8]) -> Option<Vec<u8>> {
    let table = sorted_nfkd_table();
    let mut mapped = String::new();
    for c in std::str::from_utf8(given).ok()?.chars() {
        match c {
            // RFC 4013, 2.1, maps table B.1 of RFC 3454 to nothing.
            '\u{ad}'
            | '\u{34f}'
            | '\u{1806}'
            | '\u{180b}'..='\u{180d}'
            | '\u{200b}'..='\u{200d}'
            | '\u{2060}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' => {}
            // RFC 4013, 2.1, maps table C.1.2 of RFC 3454 to U+0020. RFC 4013
            // gives no order for the zero width space, which is also in B.1,
            // and the reader takes the B.1 mapping.
            '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}' => mapped.push(' '),
            c => match table.get(table.partition_point(|(code, _)| *code < u32::from(c))) {
                Some((code, nfkd)) if *code == u32::from(c) => mapped.push_str(nfkd),
                _ => mapped.push(c),
            },
        }
    }
    let normal = nfc(&mapped);
    let mut end = normal.len().min(super::PASSWORD_LIMIT);
    while !normal.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = normal.into_owned().into_bytes();
    out.truncate(end);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::map_and_normalize;

    fn prep(given: &str) -> String {
        String::from_utf8(map_and_normalize(given.as_bytes()).expect("UTF-8")).expect("UTF-8")
    }

    #[test]
    fn map_and_normalize_applies_the_mapping_and_nfkc() {
        for (given, want) in [
            ("password", "password"),
            ("\u{fb01}le", "file"),
            ("cafe\u{301}", "caf\u{e9}"),
            ("\u{ff21}\u{2460}\u{2163}", "A1IV"),
            ("\u{1e9b}\u{323}", "\u{1e69}"),
            ("I\u{ad}X", "IX"),
            ("a\u{200b}b", "ab"),
            ("user\u{a0}name\u{3000}", "user name "),
            ("\u{1d400}\u{3131}\u{1161}", "A\u{ac00}"),
        ] {
            assert_eq!(prep(given), want, "{given:?}");
        }
        assert_eq!(map_and_normalize(b"\xff"), None);
    }

    #[test]
    fn map_and_normalize_cuts_the_password_on_a_character_boundary() {
        assert_eq!(prep(&"a".repeat(130)), "a".repeat(127));
        assert_eq!(prep(&"\u{e4}".repeat(70)), "\u{e4}".repeat(63));
        assert_eq!(prep(&"\u{fb03}".repeat(50)), "ffi".repeat(42) + "f");
    }
}
