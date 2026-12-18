//! HTML character references: named entities and numeric references.
//!
//! The name table is the table of `commonmark` 0.3.1 (`Commonmark.Entity`,
//! BSD-3-Clause, from TagSoup). The Markdown and CommonMark readers of Pandoc
//! 3.14 decode references with this table.

use std::sync::OnceLock;

type Span = (u32, u32);

static BLOB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/entities.bwt"));

#[derive(Default)]
struct EntityTable {
    text: String,
    rows: Vec<(Span, Span)>,
}

impl EntityTable {
    fn load() -> Option<Self> {
        let bytes = crate::decompress_bwt(BLOB)?;
        let text = String::from_utf8(bytes).ok()?;
        let mut rows = Vec::new();
        let mut iter = text.split('\0');
        let mut offset = 0usize;
        while let Some(name) = iter.next() {
            if name.is_empty() && iter.next().is_none() {
                break;
            }
            let value = iter.next()?;
            let name_start = u32::try_from(offset).ok()?;
            let name_end = name_start.checked_add(u32::try_from(name.len()).ok()?)?;
            let val_start = name_end.checked_add(1)?;
            let val_end = val_start.checked_add(u32::try_from(value.len()).ok()?)?;
            offset = usize::try_from(val_end).ok()?.checked_add(1)?;
            rows.push(((name_start, name_end), (val_start, val_end)));
        }
        Some(Self { text, rows })
    }

    fn text(&self, (start, end): Span) -> &str {
        usize::try_from(start)
            .ok()
            .zip(usize::try_from(end).ok())
            .and_then(|(s, e)| self.text.get(s..e))
            .unwrap_or_default()
    }
}

fn table() -> &'static EntityTable {
    static TABLE: OnceLock<EntityTable> = OnceLock::new();
    TABLE.get_or_init(|| EntityTable::load().unwrap_or_default())
}

/// Returns the text of a named character reference.
///
/// `name` is the text after `&`, with the final `;` when the reference has
/// one. The table has each name with `;`, and the legacy names (for example
/// `amp` and `copy`) also without `;`. The Markdown and CommonMark readers of
/// Pandoc accept only the names with `;`.
///
/// ```
/// use weavon_core::shared::named_entity;
///
/// assert_eq!(named_entity("amp;"), Some("&"));
/// assert_eq!(named_entity("copy"), Some("\u{A9}"));
/// assert_eq!(named_entity("ngeqq;"), Some("\u{2267}\u{338}"));
/// assert_eq!(named_entity("nosuch;"), None);
/// ```
pub fn named_entity(name: &str) -> Option<&'static str> {
    weavon_ast::match_name! { name,
        "amp;" | "amp" | "AMP;" | "AMP" => return Some("&"),
        "lt;" | "lt" | "LT;" | "LT" => return Some("<"),
        "gt;" | "gt" | "GT;" | "GT" => return Some(">"),
        "quot;" | "quot" | "QUOT;" | "QUOT" => return Some("\""),
        "apos;" => return Some("'"),
        "nbsp;" | "nbsp" => return Some("\u{A0}"),
        _ => {}
    }
    let table = table();
    let index = table
        .rows
        .binary_search_by(|&(key, _)| table.text(key).cmp(name))
        .ok()?;
    table.rows.get(index).map(|&(_, value)| table.text(value))
}

/// Returns the preferred entity name of one non-ASCII character, without
/// `&` and `;`.
///
/// The name is the shortest name with `;` in the table of
/// [`named_entity`] whose text is the character alone. Of two names of
/// equal length, the first in byte order without case wins, then the first
/// in byte order: `die` for U+00A8, not `Dot`. These are the names of the
/// Markdown writer of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. An ASCII character, and a character
/// without a name, gives `None`.
///
/// ```
/// use weavon_core::shared::entity_name;
///
/// assert_eq!(entity_name('\u{A9}'), Some("COPY"));
/// assert_eq!(entity_name('\u{2192}'), Some("rarr"));
/// assert_eq!(entity_name('\u{A8}'), Some("die"));
/// assert_eq!(entity_name('&'), None);
/// assert_eq!(entity_name('\u{10FFFF}'), None);
/// ```
pub fn entity_name(c: char) -> Option<&'static str> {
    static NAMES: OnceLock<Vec<(char, Span)>> = OnceLock::new();
    let names = NAMES.get_or_init(preferred_names);
    let index = names.binary_search_by_key(&c, |&(key, _)| key).ok()?;
    let table = table();
    names
        .get(index)
        .map(|&(_, (start, end))| table.text((start, end - 1)))
}

/// The preferred name of each non-ASCII character with a name, sorted by
/// character. Each span includes the final `;`.
fn preferred_names() -> Vec<(char, Span)> {
    use weavon_ast::SortCold as _;

    let table = table();
    let mut rows: Vec<(char, Span)> = Vec::new();
    for &(name, value) in &table.rows {
        let name_text = table.text(name);
        let mut chars = table.text(value).chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            continue;
        };
        if c.is_ascii() || !name_text.ends_with(';') {
            continue;
        }
        rows.push((c, name));
    }
    let cmp_name = |a: Span, b: Span| {
        let a = table.text(a);
        let b = table.text(b);
        a.len()
            .cmp(&b.len())
            .then_with(|| {
                a.bytes()
                    .map(|x| x.to_ascii_lowercase())
                    .cmp(b.bytes().map(|x| x.to_ascii_lowercase()))
            })
            .then_with(|| a.cmp(b))
    };
    rows.sort_cold_by(|&(ca, sa), &(cb, sb)| ca.cmp(&cb).then_with(|| cmp_name(sa, sb)));
    rows.dedup_by_key(|&mut (c, _)| c);
    rows
}

/// Returns the character of a numeric character reference.
///
/// `digits` is the text between `&#` (or `&#x` when `hex` is true) and `;`.
/// It must have one or more digits of the radix, and any number of them.
/// Code point 0, a surrogate and a value above U+10FFFF give U+FFFD. A
/// CommonMark parser must also check the CommonMark limit on the number of
/// digits (7 decimal digits, 6 hexadecimal digits) before it calls this
/// function.
///
/// ```
/// use weavon_core::shared::numeric_entity;
///
/// assert_eq!(numeric_entity("65", false), Some('A'));
/// assert_eq!(numeric_entity("4e", true), Some('N'));
/// assert_eq!(numeric_entity("0", false), Some('\u{FFFD}'));
/// assert_eq!(numeric_entity("99999999999", false), Some('\u{FFFD}'));
/// assert_eq!(numeric_entity("", false), None);
/// assert_eq!(numeric_entity("x41", false), None);
/// ```
pub fn numeric_entity(digits: &str, hex: bool) -> Option<char> {
    let radix = if hex { 16 } else { 10 };
    if digits.is_empty() {
        return None;
    }
    let mut value: u32 = 0;
    for c in digits.chars() {
        let digit = c.to_digit(radix)?;
        value = value.saturating_mul(radix).saturating_add(digit);
    }
    Some(
        char::from_u32(value)
            .filter(|&c| c != '\0')
            .unwrap_or(char::REPLACEMENT_CHARACTER),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> impl Iterator<Item = (&'static str, &'static str)> {
        let table = table();
        table
            .rows
            .iter()
            .map(move |&(name, value)| (table.text(name), table.text(value)))
    }

    #[test]
    fn preferred_names_match_the_table_of_the_markdown_writer() {
        // The FNV-1a fingerprint of the table of `weavon-markdown-writer`
        // (`entities.rs`): each character as 4 little-endian bytes and each
        // name, with 0xFF after each field.
        let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
        let names = preferred_names();
        assert_eq!(names.len(), 1414);
        for &(c, _) in &names {
            let name = entity_name(c).unwrap_or_default();
            for byte in u32::from(c).to_le_bytes().into_iter().chain([0xFF]) {
                fp = (fp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
            for byte in name.bytes().chain([0xFF]) {
                fp = (fp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(fp, 0x350a_e4ac_7b78_40cf);
        for miss in ['\0', 'a', 'Z', '\u{9F}', '\u{10FFFF}'] {
            assert_eq!(entity_name(miss), None);
        }
    }

    #[test]
    fn table_is_sorted_for_binary_search() {
        let table = table();
        assert!(entries().zip(entries().skip(1)).all(|(a, b)| a.0 < b.0));
        assert_eq!(table.rows.len(), 2231);
    }

    // The fingerprint of the `[(&str, &str)]` table before it was packed.
    #[test]
    fn each_name_gives_its_text() {
        let fields = entries().flat_map(|(name, value)| [name, value]);
        let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
        for field in fields {
            for byte in field.bytes().chain([0xFF]) {
                fp = (fp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(fp, 0x8139_41D2_107E_9B8F);
        for (name, value) in entries() {
            assert_eq!(named_entity(name), Some(value));
            assert_eq!(named_entity(&format!("{name}\0")), None);
        }
        assert_eq!(named_entity(""), None);
        assert_eq!(named_entity("AMP"), Some("&"));
        assert_eq!(named_entity("zwnj;"), Some("\u{200C}"));
        assert_eq!(named_entity("zwnj;;"), None);
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, `-f markdown`: `&#xD800;` and `&#1114112;` give U+FFFD.
    #[test]
    fn invalid_code_points_give_the_replacement_character() {
        assert_eq!(numeric_entity("D800", true), Some('\u{FFFD}'));
        assert_eq!(numeric_entity("1114112", false), Some('\u{FFFD}'));
        assert_eq!(numeric_entity("10FFFF", true), Some('\u{10FFFF}'));
        assert_eq!(numeric_entity("FG", true), None);
    }
}
