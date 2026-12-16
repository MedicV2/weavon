//! The two string encodings of MAPI properties, UTF-16LE for
//! `PtypString` and a code page for `PtypString8`.

const CODEPAGE_UTF8: u32 = 65_001;

/// The characters of Windows-1252 at 0x80 to 0x9F. The bytes that
/// Windows-1252 leaves undefined keep their Latin-1 control character.
const CP1252_HIGH: [char; 32] = [
    '\u{20AC}', '\u{81}', '\u{201A}', '\u{192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2C6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8D}', '\u{17D}', '\u{8F}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2DC}', '\u{2122}', '\u{161}', '\u{203A}', '\u{153}', '\u{9D}', '\u{17E}', '\u{178}',
];

pub(crate) fn utf16(bytes: &[u8]) -> String {
    let units = bytes
        .as_chunks()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&unit| unit != 0);
    char::decode_utf16(units)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

pub(crate) fn ansi(bytes: &[u8], codepage: Option<u32>) -> String {
    let bytes = bytes.split(|&byte| byte == 0).next().unwrap_or_default();
    if codepage == Some(CODEPAGE_UTF8) {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    bytes
        .iter()
        .map(|&byte| match byte {
            0x80..=0x9F => CP1252_HIGH[usize::from(byte - 0x80)],
            _ => char::from(byte),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_stops_at_nul_and_replaces_lone_surrogates() {
        let bytes = [0x48, 0, 0x69, 0, 0x00, 0xD8, 0x21, 0, 0, 0, 0x7A, 0];
        assert_eq!(utf16(&bytes), "Hi\u{FFFD}!");
    }

    #[test]
    fn ansi_reads_windows_1252_or_utf8() {
        assert_eq!(ansi(b"caf\xE9 \x80\x93\x96\0rest", Some(1252)), "café €“–");
        assert_eq!(ansi("café".as_bytes(), Some(CODEPAGE_UTF8)), "café");
    }
}
