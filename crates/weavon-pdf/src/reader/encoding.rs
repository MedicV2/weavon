//! The single-byte font encodings and the glyph names.
//!
//! The tables cover `WinAnsiEncoding`, `MacRomanEncoding`,
//! `StandardEncoding` and `PDFDocEncoding`. The glyph name table covers
//! the names of these encodings, the common ligatures, the Greek letters
//! and the `uniXXXX` and `uXXXX` forms.

use std::sync::OnceLock;
use weavon_ast::slicing::SliceExt as _;

use crate::cold_tables;

/// A named single-byte encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BaseEncoding {
    Standard,
    WinAnsi,
    MacRoman,
    PdfDoc,
}

impl BaseEncoding {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        weavon_ast::match_name! { name,
            "StandardEncoding" => Some(Self::Standard),
            "WinAnsiEncoding" => Some(Self::WinAnsi),
            "MacRomanEncoding" | "MacExpertEncoding" => Some(Self::MacRoman),
            "PDFDocEncoding" => Some(Self::PdfDoc),
            _ => None,
        }
    }

    /// Returns the character of a code.
    pub(crate) fn decode(self, code: u8) -> Option<char> {
        match self {
            Self::Standard => standard(code),
            Self::WinAnsi => win_ansi(code),
            Self::MacRoman => mac_roman(code),
            Self::PdfDoc => pdf_doc(code),
        }
    }
}

fn ascii(code: u8) -> Option<char> {
    (0x20..0x7F).contains(&code).then(|| char::from(code))
}

fn from_table(code: u8, start: u8, table: &[u16]) -> Option<char> {
    let index = usize::from(code.checked_sub(start)?);
    let value = *table.get(index)?;
    if value == 0 {
        None
    } else {
        char::from_u32(u32::from(value))
    }
}

type Span = (u16, u16);

struct EncTables {
    cp1252_high: [u16; 32],
    mac_roman_high: [u16; 128],
    standard_high: [u16; 96],
    pdf_doc_low: [u16; 8],
    pdf_doc_high: [u16; 33],
    ligatures: [(Span, Span); 10],
    glyphs: [(Span, char); 285],
    glyph_text: String,
}

#[inline(never)]
fn tables() -> &'static EncTables {
    static TABLES: OnceLock<Box<EncTables>> = OnceLock::new();
    TABLES.get_or_init(|| {
        let raw = cold_tables::bytes(cold_tables::ENC_TABLES);
        let mut p = 0usize;
        let mut next_u16 = || {
            let v = raw
                .get(p..p + 2)
                .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
            p += 2;
            v
        };
        let mut fill_u16 = |dst: &mut [u16]| {
            for slot in dst {
                *slot = next_u16();
            }
        };
        let mut cp1252_high = [0u16; 32];
        let mut mac_roman_high = [0u16; 128];
        let mut standard_high = [0u16; 96];
        let mut pdf_doc_low = [0u16; 8];
        let mut pdf_doc_high = [0u16; 33];
        fill_u16(&mut cp1252_high);
        fill_u16(&mut mac_roman_high);
        fill_u16(&mut standard_high);
        fill_u16(&mut pdf_doc_low);
        fill_u16(&mut pdf_doc_high);
        let mut ligatures = [((0u16, 0u16), (0u16, 0u16)); 10];
        for slot in &mut ligatures {
            *slot = ((next_u16(), next_u16()), (next_u16(), next_u16()));
        }
        let mut glyphs = [((0u16, 0u16), '\0'); 285];
        for slot in &mut glyphs {
            let s = next_u16();
            let e = next_u16();
            let ch = char::from_u32(u32::from(next_u16())).unwrap_or('\0');
            *slot = ((s, e), ch);
        }
        let glyph_text = raw
            .get(p..)
            .and_then(|b| std::str::from_utf8(b).ok())
            .unwrap_or_default()
            .to_owned();
        Box::new(EncTables {
            cp1252_high,
            mac_roman_high,
            standard_high,
            pdf_doc_low,
            pdf_doc_high,
            ligatures,
            glyphs,
            glyph_text,
        })
    })
}

fn glyph_name(t: &EncTables, (start, end): Span) -> &str {
    t.glyph_text
        .get(usize::from(start)..usize::from(end))
        .unwrap_or_default()
}

fn win_ansi(code: u8) -> Option<char> {
    match code {
        0x20..=0x7E => ascii(code),
        0x80..=0x9F => from_table(code, 0x80, &tables().cp1252_high),
        0xA0 => Some(' '),
        0xAD => Some('-'),
        0xA1..=0xFF => Some(char::from(code)),
        _ => None,
    }
}

fn mac_roman(code: u8) -> Option<char> {
    match code {
        0x20..=0x7E => ascii(code),
        0x80..=0xFF => from_table(code, 0x80, &tables().mac_roman_high),
        _ => None,
    }
}

fn standard(code: u8) -> Option<char> {
    match code {
        0x27 => Some('\u{2019}'),
        0x60 => Some('\u{2018}'),
        0x20..=0x7E => ascii(code),
        0xA0..=0xFF => from_table(code, 0xA0, &tables().standard_high),
        _ => None,
    }
}

pub(crate) fn pdf_doc(code: u8) -> Option<char> {
    match code {
        0x09 | 0x0A | 0x0D => Some(char::from(code)),
        0x18..=0x1F => from_table(code, 0x18, &tables().pdf_doc_low),
        0x20..=0x7E => ascii(code),
        0x80..=0xA0 => from_table(code, 0x80, &tables().pdf_doc_high),
        0xA1..=0xFF => Some(char::from(code)),
        _ => None,
    }
}

fn hex_char(digits: &str) -> Option<char> {
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    char::from_u32(u32::from_str_radix(digits, 16).ok()?)
}

/// Returns the text of a glyph name, or `None` for an unknown name.
pub(crate) fn glyph_text(name: &str) -> Option<String> {
    let base = name.split('.').next().unwrap_or(name);
    let t = tables();
    if let Some(&(_, text)) = t
        .ligatures
        .iter()
        .find(|&&(glyph, _)| glyph_name(t, glyph) == base)
    {
        return Some(glyph_name(t, text).to_owned());
    }
    if let Ok(index) = t
        .glyphs
        .binary_search_by(|&(glyph, _)| glyph_name(t, glyph).cmp(base))
    {
        return Some(t.glyphs.at(index).1.to_string());
    }
    // The Adobe Glyph List specification splits a name at each underscore
    // before it reads the `uni` and `u` forms of each component.
    if base.contains('_') {
        let parts: Option<String> = base.split('_').map(glyph_text).collect();
        return parts;
    }
    if let Some(digits) = base.strip_prefix("uni")
        && digits.len() >= 4
        && digits.len() % 4 == 0
    {
        let units: Option<Vec<u16>> = digits
            .as_bytes()
            .chunks(4)
            .map(|chunk| u16::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok())
            .collect();
        return units.map(|units| {
            char::decode_utf16(units)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        });
    }
    if let Some(digits) = base.strip_prefix('u')
        && (4..=6).contains(&digits.len())
    {
        return hex_char(digits).map(String::from);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_table_is_sorted_and_matches_pre_pack_fingerprint() {
        let t = tables();
        assert!(
            t.glyphs
                .windows(2)
                .all(|pair| glyph_name(t, pair[0].0) < glyph_name(t, pair[1].0))
        );
        let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
        for &(span, c) in &t.glyphs {
            let name = t
                .glyph_text
                .get(usize::from(span.0)..usize::from(span.1))
                .expect("valid span");
            assert_eq!(glyph_text(name).as_deref(), Some(c.to_string().as_str()));
            for byte in name.bytes().chain([0xFF]) {
                fp = (fp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
            for byte in u32::from(c).to_le_bytes().into_iter().chain([0xFF]) {
                fp = (fp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(fp, 0xb7c8_e3ad_3334_c0e9);
        let mut lfp: u64 = 0xcbf2_9ce4_8422_2325;
        for &(k, v) in &t.ligatures {
            let ks = t
                .glyph_text
                .get(usize::from(k.0)..usize::from(k.1))
                .expect("span");
            let vs = t
                .glyph_text
                .get(usize::from(v.0)..usize::from(v.1))
                .expect("span");
            assert_eq!(glyph_text(ks).as_deref(), Some(vs));
            for byte in ks.bytes().chain([0xFF]).chain(vs.bytes()).chain([0xFF]) {
                lfp = (lfp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(lfp, 0xac7f_8c18_ab20_8686);
    }

    #[test]
    fn decodes_glyph_names() {
        assert_eq!(glyph_text("emdash").as_deref(), Some("—"));
        assert_eq!(glyph_text("fi").as_deref(), Some("fi"));
        assert_eq!(glyph_text("uni03B1").as_deref(), Some("α"));
        assert_eq!(glyph_text("u1F600").as_deref(), Some("😀"));
        assert_eq!(glyph_text("a.sc").as_deref(), Some("a"));
        assert_eq!(glyph_text("T_h").as_deref(), Some("Th"));
        assert_eq!(glyph_text("g123"), None);
    }

    #[test]
    fn splits_glyph_names_into_components_before_the_uni_form() {
        assert_eq!(glyph_text("uni0066_uni0069").as_deref(), Some("fi"));
        assert_eq!(
            glyph_text("uni0915_uni094D_uni0937.alt").as_deref(),
            Some("\u{915}\u{94D}\u{937}")
        );
        assert_eq!(glyph_text("u1F44D_u1F3FB").as_deref(), Some("👍🏻"));
    }

    #[test]
    fn decodes_base_encodings() {
        assert_eq!(BaseEncoding::WinAnsi.decode(0x93), Some('“'));
        assert_eq!(BaseEncoding::MacRoman.decode(0x8E), Some('é'));
        assert_eq!(BaseEncoding::Standard.decode(0x27), Some('’'));
        assert_eq!(BaseEncoding::Standard.decode(0xD0), Some('—'));
        assert_eq!(BaseEncoding::PdfDoc.decode(0xA0), Some('€'));
    }
}
