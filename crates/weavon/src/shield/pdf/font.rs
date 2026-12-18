//! Reads the fonts of a content stream. A font gives the map from character
//! codes to Unicode text (ISO 32000-1, clause 9.10) and the glyph widths
//! (clauses 9.6.2 and 9.7.4.3).

use std::collections::HashMap;

use crate::shield::{Sink, Site};

use super::Document;
use super::lex::{Dict, Lexer, Object, Token};

/// The most map entries that one font may hold.
pub(super) const MAX_FONT_ENTRIES: usize = 1 << 16;

/// The most map entries that all the fonts of one document may hold.
pub(super) const MAX_DOCUMENT_ENTRIES: usize = 1 << 18;

#[derive(Debug, Clone, Default)]
pub(super) struct Font {
    pub(super) wide: bool,
    map: HashMap<u32, String>,
    unicode_codes: bool,
    pub(super) readable: bool,
    /// Glyph widths in thousandths of an em, as sorted ranges of codes.
    widths: Vec<(u32, u32, f64)>,
    default_width: Option<f64>,
}

impl Font {
    pub(super) fn plain() -> Font {
        Font {
            readable: true,
            ..Font::default()
        }
    }

    fn codes<'b>(&self, bytes: &'b [u8]) -> impl Iterator<Item = u32> + 'b {
        let width = if self.wide { 2 } else { 1 };
        bytes.chunks(width).map(|unit| {
            unit.iter()
                .fold(0u32, |code, &byte| code << 8 | u32::from(byte))
        })
    }

    pub(super) fn decode(&self, bytes: &[u8]) -> String {
        let mut out = String::new();
        for code in self.codes(bytes) {
            match self.map.get(&code) {
                Some(text) => out.push_str(text),
                None if self.wide && self.unicode_codes => out.extend(char::from_u32(code)),
                None if self.wide => {}
                None => out.push(crate::shield::windows_1252(u8::try_from(code).unwrap_or(0))),
            }
        }
        out
    }

    /// Returns the advance of the glyphs of `bytes` in ems, or `None` when
    /// the font gives no width for a glyph.
    pub(super) fn advance(&self, bytes: &[u8]) -> Option<f64> {
        let mut total = 0.0;
        for code in self.codes(bytes) {
            let index = self.widths.partition_point(|&(_, high, _)| high < code);
            let width = self
                .widths
                .get(index)
                .filter(|&&(low, _, _)| low <= code)
                .map(|&(_, _, width)| width)
                .or(self.default_width)?;
            total += width / 1000.0;
        }
        Some(total)
    }
}

/// The count of map entries that the fonts of a document hold. The first
/// font that passes a limit gets a note that the scan is incomplete.
pub(super) struct Entries {
    pub(super) used: usize,
    pub(super) capped: bool,
}

pub(super) fn load(
    document: &Document<'_>,
    sink: &mut Sink<'_>,
    site: &Site,
    dict: &Dict,
    entries: &mut Entries,
) -> Font {
    let subtype = document.value(dict, "Subtype").and_then(Object::name);
    let composite = subtype == Some("Type0");
    let encoding = document.value(dict, "Encoding");
    let unicode_codes = composite
        && encoding
            .and_then(Object::name)
            .is_some_and(|name| name.contains("UCS2") || name.contains("UTF16"));
    let mut font = Font {
        wide: composite,
        map: HashMap::new(),
        unicode_codes,
        readable: true,
        widths: Vec::new(),
        default_width: None,
    };
    if let Some(Object::Dict(encoding)) = encoding {
        differences(document, encoding, &mut font.map);
    }
    widths(document, dict, composite, &mut font);
    match document.value(dict, "ToUnicode") {
        Some(stream @ Object::Stream(..)) => {
            if let Some(data) = document.stream_data(sink, stream, site) {
                let limit = MAX_FONT_ENTRIES.min(MAX_DOCUMENT_ENTRIES.saturating_sub(entries.used));
                let full = cmap(&data, &mut font.map, limit);
                entries.used += font.map.len();
                if full && !entries.capped {
                    entries.capped = true;
                    sink.incomplete(
                        site,
                        "A font maps more character codes than the limit, so the scan did not read the rest of its map.".to_owned(),
                    );
                }
            }
        }
        _ if composite && !unicode_codes => font.readable = false,
        _ => {}
    }
    font
}

fn widths(document: &Document<'_>, dict: &Dict, composite: bool, font: &mut Font) {
    let number = |object: &Object| document.resolve(object).number();
    if composite {
        let Some(descendant) = document
            .value(dict, "DescendantFonts")
            .and_then(Object::array)
            .and_then(|fonts| fonts.first())
            .and_then(|font| document.resolve(font).dict())
        else {
            return;
        };
        font.default_width = Some(
            document
                .value(descendant, "DW")
                .and_then(Object::number)
                .unwrap_or(1000.0),
        );
        let items = document
            .value(descendant, "W")
            .and_then(Object::array)
            .unwrap_or(&[]);
        let mut index = 0;
        while let Some(first) = items.get(index).and_then(number).and_then(code) {
            match items.get(index + 1).map(|item| document.resolve(item)) {
                Some(Object::Array(list)) => {
                    for (offset, width) in list.iter().filter_map(number).enumerate() {
                        let code = first.saturating_add(u32::try_from(offset).unwrap_or(u32::MAX));
                        push_width(font, code, code, width);
                    }
                    index += 2;
                }
                Some(Object::Number(last)) => {
                    if let (Some(last), Some(width)) =
                        (code(*last), items.get(index + 2).and_then(number))
                    {
                        push_width(font, first, last, width);
                    }
                    index += 3;
                }
                _ => break,
            }
        }
    } else {
        let first = document
            .value(dict, "FirstChar")
            .and_then(Object::number)
            .and_then(code)
            .unwrap_or(0);
        let list = document
            .value(dict, "Widths")
            .and_then(Object::array)
            .unwrap_or(&[]);
        for (offset, width) in list.iter().filter_map(number).enumerate() {
            let code = first.saturating_add(u32::try_from(offset).unwrap_or(u32::MAX));
            push_width(font, code, code, width);
        }
        font.default_width = document
            .value(dict, "FontDescriptor")
            .and_then(Object::dict)
            .and_then(|descriptor| document.value(descriptor, "MissingWidth"))
            .and_then(Object::number)
            .filter(|_| !font.widths.is_empty());
    }
    font.widths.sort_unstable_by_key(|&(low, _, _)| low);
}

fn push_width(font: &mut Font, low: u32, high: u32, width: f64) {
    if font.widths.len() < MAX_FONT_ENTRIES && low <= high {
        font.widths.push((low, high, width));
    }
}

fn code(value: f64) -> Option<u32> {
    super::lex::whole(value).and_then(|value| u32::try_from(value).ok())
}

fn differences(document: &Document<'_>, encoding: &Dict, map: &mut HashMap<u32, String>) {
    let Some(items) = document
        .value(encoding, "Differences")
        .and_then(Object::array)
    else {
        return;
    };
    let mut next = 0u32;
    for item in items.iter().take(MAX_FONT_ENTRIES) {
        match item {
            Object::Number(value) => next = code(*value).unwrap_or(0),
            Object::Name(name) => {
                if let Some(text) = glyph(name) {
                    map.insert(next, text);
                }
                next = next.saturating_add(1);
            }
            _ => {}
        }
    }
}

/// Maps a glyph name to its text by the rules of the Adobe Glyph List
/// specification. A name such as `uni00490067` holds one UTF-16 code unit in
/// each group of four hexadecimal digits.
pub(super) fn glyph(name: &str) -> Option<String> {
    let base = name.split('.').next().unwrap_or(name);
    if base.is_empty() {
        return None;
    }
    let mut out = String::new();
    for component in base.split('_') {
        out.push_str(&component_text(component)?);
    }
    Some(out)
}

fn component_text(name: &str) -> Option<String> {
    if let Some(hex) = name.strip_prefix("uni")
        && !hex.is_empty()
        && hex.len() % 4 == 0
        && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        let units: Vec<u16> = hex
            .as_bytes()
            .chunks(4)
            .filter_map(|digits| std::str::from_utf8(digits).ok())
            .filter_map(|digits| u16::from_str_radix(digits, 16).ok())
            .collect();
        return Some(
            char::decode_utf16(units)
                .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        );
    }
    if let Some(hex) = name.strip_prefix('u')
        && (4..=6).contains(&hex.len())
        && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map(String::from);
    }
    let mut chars = name.chars();
    if let (Some(single), None) = (chars.next(), chars.next()) {
        return Some(single.to_string());
    }
    let text = weavon_ast::match_name! { name,
        "space" => " ",
        "zero" => "0",
        "one" => "1",
        "two" => "2",
        "three" => "3",
        "four" => "4",
        "five" => "5",
        "six" => "6",
        "seven" => "7",
        "eight" => "8",
        "nine" => "9",
        "period" => ".",
        "comma" => ",",
        "colon" => ":",
        "semicolon" => ";",
        "hyphen" | "minus" => "-",
        "exclam" => "!",
        "question" => "?",
        "quotedbl" => "\"",
        "quotesingle" | "quoteright" => "'",
        "quoteleft" => "\u{2018}",
        "parenleft" => "(",
        "parenright" => ")",
        "slash" => "/",
        "at" => "@",
        "underscore" => "_",
        "endash" => "\u{2013}",
        "emdash" => "\u{2014}",
        "bullet" => "\u{2022}",
        "fi" => "fi",
        "fl" => "fl",
        _ => return None,
    };
    Some(text.to_owned())
}

/// Reads a `ToUnicode` CMap into `map`, up to `limit` entries. Returns `true`
/// when the CMap holds more entries than the limit. The count of codes that
/// the ranges may step through is also bounded, so ranges that map to no
/// valid text cannot use time without limit.
fn cmap(data: &[u8], map: &mut HashMap<u32, String>, limit: usize) -> bool {
    let mut lexer = Lexer::new(data, 0, 8);
    let mut section = "";
    let mut values: Vec<Object> = Vec::new();
    let mut full = false;
    let mut steps = limit.saturating_mul(2).max(16);
    while let Some(token) = lexer.token() {
        match token {
            Token::Keyword(word) if word == "beginbfchar" || word == "beginbfrange" => {
                section = if word == "beginbfchar" {
                    "char"
                } else {
                    "range"
                };
                values.clear();
            }
            Token::Keyword(word) if word == "endbfchar" || word == "endbfrange" => {
                full |= apply_cmap(section, &values, map, limit, &mut steps);
                section = "";
                values.clear();
            }
            Token::Object(object) if !section.is_empty() => {
                if values.len() < limit.max(1) * 3 {
                    values.push(object);
                } else {
                    full = true;
                }
            }
            _ => {}
        }
    }
    full
}

fn utf16(bytes: &[u8]) -> String {
    let units = bytes.chunks(2).map(|pair| {
        pair.iter()
            .fold(0u16, |unit, &byte| unit << 8 | u16::from(byte))
    });
    char::decode_utf16(units)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Returns the text of `target` with its last character moved `offset` code
/// points up, so the step carries past `0x??FF`.
fn step(target: &str, offset: u32) -> Option<String> {
    let mut text = target.to_owned();
    let last = text.pop()?;
    text.push(char::from_u32(u32::from(last).checked_add(offset)?)?);
    Some(text)
}

fn apply_cmap(
    section: &str,
    values: &[Object],
    map: &mut HashMap<u32, String>,
    limit: usize,
    steps: &mut usize,
) -> bool {
    let code = |object: &Object| match object {
        Object::String(bytes) => Some(
            bytes
                .iter()
                .fold(0u32, |code, &byte| code << 8 | u32::from(byte)),
        ),
        _ => None,
    };
    let mut insert = |source: u32, text: Option<String>| {
        if *steps == 0 {
            return false;
        }
        *steps -= 1;
        let Some(text) = text else {
            return true;
        };
        if map.len() >= limit && !map.contains_key(&source) {
            return false;
        }
        map.insert(source, text);
        true
    };
    if section == "char" {
        for pair in values.chunks(2) {
            if let [source, Object::String(target)] = pair
                && let Some(source) = code(source)
                && !insert(source, Some(utf16(target)))
            {
                return true;
            }
        }
        return false;
    }
    for triple in values.chunks(3) {
        let [low, high, target] = triple else {
            continue;
        };
        let (Some(low), Some(high)) = (code(low), code(high)) else {
            continue;
        };
        let base = match target {
            Object::String(bytes) => Some(utf16(bytes)),
            _ => None,
        };
        for (offset, source) in (0u32..).zip(low..=high) {
            let text = match (target, &base) {
                (Object::String(_), Some(base)) => step(base, offset),
                (Object::Array(items), _) => match usize::try_from(offset)
                    .ok()
                    .and_then(|index| items.get(index))
                {
                    Some(Object::String(bytes)) => Some(utf16(bytes)),
                    _ => None,
                },
                _ => None,
            };
            if !insert(source, text) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{cmap, glyph};

    #[test]
    fn a_range_carries_past_the_end_of_a_byte() {
        let mut map = HashMap::new();
        let full = cmap(
            b"1 beginbfrange <00FE> <0101> <00FE> endbfrange",
            &mut map,
            1 << 16,
        );
        assert!(!full);
        assert_eq!(map.get(&0x00FF).map(String::as_str), Some("\u{FF}"));
        assert_eq!(map.get(&0x0100).map(String::as_str), Some("\u{100}"));
        let mut map = HashMap::new();
        let full = cmap(
            b"1 beginbfrange <0000> <012B> <0041> endbfrange",
            &mut map,
            1 << 16,
        );
        assert!(!full);
        assert_eq!(map.len(), 0x12C);
        assert_eq!(map.get(&0x012B).map(String::as_str), Some("\u{16C}"));
    }

    #[test]
    fn a_cmap_past_its_limit_reports_that_it_is_full() {
        let mut map = HashMap::new();
        let ranges = "<0000> <FFFF> <0041>\n".repeat(1_000);
        let data = format!("1000 beginbfrange\n{ranges}endbfrange");
        assert!(cmap(data.as_bytes(), &mut map, 1 << 10));
        assert!(map.len() <= 1 << 10);
    }

    #[test]
    fn glyph_names_follow_the_adobe_glyph_list() {
        assert_eq!(glyph("uni00490067").as_deref(), Some("Ig"));
        assert_eq!(glyph("uniD83DDE00").as_deref(), Some("\u{1F600}"));
        assert_eq!(glyph("u1F600").as_deref(), Some("\u{1F600}"));
        assert_eq!(glyph("f_i.alt").as_deref(), Some("fi"));
    }
}
