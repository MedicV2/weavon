//! Emoji and their aliases, from the `emojis` package 0.1.5 (BSD-3-Clause),
//! with data from GitHub `gemoji` (MIT).

use crate::shared::text_from;
use std::sync::OnceLock;
use weavon_ast::SortCold as _;

use weavon_ast::Text;

/// The largest number of characters of an emoji.
const MAX_EMOJI_CHARS: usize = 8;

/// The second character of each emoji that starts with an ASCII character,
/// for example `#` U+FE0F U+20E3. A test checks the list.
const AFTER_ASCII_START: [char; 2] = ['\u{FE0F}', '\u{20E3}'];

/// A string of [`Tables::text`]: its start and end byte offsets.
type Span = (u32, u32);

/// The emoji tables. `build.rs` packs them and compresses them with zlib;
/// [`tables`] inflates them on the first text that can hold an emoji.
#[derive(Default)]
struct Tables {
    /// The inflated blob: one line `{flag}{alias}\t{emoji}\n` for each row.
    text: String,
    /// The aliases of `emojis` 0.1.5 and their emoji, sorted by alias.
    by_alias: Vec<(Span, Span)>,
    /// Each emoji and its first alias, sorted by emoji: the index of the row
    /// of `by_alias` with them.
    alias_by_emoji: Vec<u32>,
    /// The first character of each emoji, sorted.
    starts: Vec<char>,
}

impl Tables {
    /// Reads the blob of `build.rs`: see `pack_emoji` there.
    fn parse(text: String) -> Option<Self> {
        let mut by_alias = Vec::new();
        let mut first_rows = Vec::new();
        let mut offset = 0usize;
        for line in text.split_terminator('\n') {
            let start = u32::try_from(offset).ok()?;
            offset = offset.checked_add(line.len() + 1)?;
            let (flag, rest) = line.split_at_checked(1)?;
            let (alias, emoji) = rest.split_once('\t')?;
            let alias_start = start.checked_add(1)?;
            let alias_end = alias_start.checked_add(u32::try_from(alias.len()).ok()?)?;
            let emoji_start = alias_end.checked_add(1)?;
            let emoji_end = emoji_start.checked_add(u32::try_from(emoji.len()).ok()?)?;
            match flag {
                "+" => first_rows.push(u32::try_from(by_alias.len()).ok()?),
                "-" => {}
                _ => return None,
            }
            by_alias.push(((alias_start, alias_end), (emoji_start, emoji_end)));
        }
        if !text.ends_with('\n') {
            return None;
        }
        let mut tables = Self {
            text,
            by_alias,
            alias_by_emoji: Vec::new(),
            starts: Vec::new(),
        };
        first_rows.sort_cold_by(|&a, &b| tables.row(a).1.cmp(tables.row(b).1));
        tables.starts = first_rows
            .iter()
            .filter_map(|&index| tables.row(index).1.chars().next())
            .collect();
        tables.starts.dedup();
        tables.alias_by_emoji = first_rows;
        Some(tables)
    }

    fn str(&self, (start, end): Span) -> &str {
        usize::try_from(start)
            .ok()
            .zip(usize::try_from(end).ok())
            .and_then(|(start, end)| self.text.get(start..end))
            .unwrap_or_default()
    }

    /// Returns the alias and the emoji of a row of `by_alias`.
    fn row(&self, index: u32) -> (&str, &str) {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.by_alias.get(index))
            .map_or(("", ""), |&(alias, emoji)| {
                (self.str(alias), self.str(emoji))
            })
    }
}

/// Returns the emoji tables. The first call inflates them.
fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        crate::decompress_bwt(include_bytes!(concat!(env!("OUT_DIR"), "/emoji.bwt")))
            .and_then(|raw| String::from_utf8(raw).ok())
            .and_then(Tables::parse)
            .unwrap_or_default()
    })
}

/// Returns the emoji of an alias, as the `emoji` extension uses it for `:alias:`.
///
/// ```
/// use weavon_core::shared::emoji_from_alias;
///
/// assert_eq!(emoji_from_alias("smile"), Some("\u{1F604}"));
/// assert_eq!(emoji_from_alias("nosuch"), None);
/// ```
pub fn emoji_from_alias(alias: &str) -> Option<&'static str> {
    count_lookup();
    let tables = tables();
    let index = tables
        .by_alias
        .binary_search_by(|&(key, _)| tables.str(key).cmp(alias))
        .ok()?;
    tables
        .by_alias
        .get(index)
        .map(|&(_, emoji)| tables.str(emoji))
}

/// Returns the first alias of an emoji.
///
/// ```
/// use weavon_core::shared::alias_from_emoji;
///
/// assert_eq!(alias_from_emoji("\u{1F606}"), Some("laughing"));
/// assert_eq!(alias_from_emoji("a"), None);
/// ```
pub fn alias_from_emoji(emoji: &str) -> Option<&'static str> {
    count_lookup();
    let tables = tables();
    let index = tables
        .alias_by_emoji
        .binary_search_by(|&index| tables.row(index).1.cmp(emoji))
        .ok()?;
    tables
        .alias_by_emoji
        .get(index)
        .map(|&index| tables.row(index).0)
}

/// Replaces each emoji in a text with its first alias.
///
/// At each position the longest emoji wins, so a flag or a sequence with a
/// joiner becomes one alias. Other characters stay.
///
/// ```
/// use weavon_core::shared::replace_emoji_with_aliases;
///
/// assert_eq!(replace_emoji_with_aliases("a \u{1F604}!"), "a smile!");
/// ```
pub fn replace_emoji_with_aliases(text: &str) -> Text {
    if text.is_ascii() {
        // Each emoji has a character that is not ASCII.
        return text_from(text);
    }
    let mut out = Text::with_capacity(text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        match longest_emoji(rest) {
            Some((length, alias)) => {
                out.push_str(alias);
                rest = rest.get(length..).unwrap_or_default();
            }
            None => {
                out.push(first);
                rest = rest.get(first.len_utf8()..).unwrap_or_default();
            }
        }
    }
    out
}

/// Returns the byte length and the alias of the longest emoji at the start of `text`.
fn longest_emoji(text: &str) -> Option<(usize, &'static str)> {
    let mut chars = text.chars();
    let first = chars.next()?;
    if first.is_ascii() && !chars.next().is_some_and(|c| AFTER_ASCII_START.contains(&c)) {
        return None;
    }
    tables().starts.binary_search(&first).ok()?;
    let mut ends = [0; MAX_EMOJI_CHARS];
    let mut count = 0;
    for (slot, (index, c)) in ends.iter_mut().zip(text.char_indices()) {
        *slot = index + c.len_utf8();
        count += 1;
    }
    ends.get(..count)?.iter().rev().find_map(|&end| {
        let candidate = text.get(..end)?;
        alias_from_emoji(candidate).map(|alias| (end, alias))
    })
}

#[cfg(test)]
thread_local! {
    static LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn count_lookup() {
    #[cfg(test)]
    LOOKUPS.set(LOOKUPS.get() + 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::packed;

    fn by_alias() -> impl Iterator<Item = (&'static str, &'static str)> {
        let tables = tables();
        tables
            .by_alias
            .iter()
            .map(|&(alias, emoji)| (tables.str(alias), tables.str(emoji)))
    }

    /// The emoji and the first alias of each row of `alias_by_emoji`.
    fn by_emoji() -> impl Iterator<Item = (&'static str, &'static str)> {
        let tables = tables();
        tables.alias_by_emoji.iter().map(|&index| {
            let (alias, emoji) = tables.row(index);
            (emoji, alias)
        })
    }

    #[test]
    fn tables_are_sorted_and_the_length_limit_holds() {
        let tables = tables();
        assert_eq!(tables.by_alias.len(), 1913);
        assert_eq!(tables.starts.len(), 1415);
        assert!(
            tables
                .alias_by_emoji
                .iter()
                .all(|&row| usize::try_from(row).is_ok_and(|row| row < tables.by_alias.len()))
        );
        assert!(by_alias().zip(by_alias().skip(1)).all(|(a, b)| a.0 < b.0));
        assert!(by_emoji().zip(by_emoji().skip(1)).all(|(a, b)| a.0 < b.0));
        assert!(tables.starts.windows(2).all(|pair| pair[0] < pair[1]));
        let longest = by_emoji().map(|(emoji, _)| emoji.chars().count()).max();
        assert_eq!(longest, Some(MAX_EMOJI_CHARS));
    }

    // The ASCII fast paths skip only text that cannot start an emoji.
    #[test]
    fn each_emoji_with_an_ascii_start_has_a_known_second_character() {
        for (_, emoji) in by_alias() {
            let mut chars = emoji.chars();
            if chars.next().is_some_and(|c| c.is_ascii()) {
                let second = chars.next();
                assert!(
                    second.is_some_and(|c| AFTER_ASCII_START.contains(&c)),
                    "{emoji:?}"
                );
            }
        }
        assert_eq!(replace_emoji_with_aliases("#\u{FE0F}\u{20E3} 1"), "hash 1");
        assert_eq!(replace_emoji_with_aliases("# 1 *"), "# 1 *");
    }

    // A blob with a bad flag or a cut line gives no tables.
    #[test]
    fn a_damaged_blob_gives_no_tables() {
        assert!(Tables::parse("+a\tb\n".to_owned()).is_some());
        assert!(Tables::parse("*a\tb\n".to_owned()).is_none());
        assert!(Tables::parse("+a\tb".to_owned()).is_none());
        assert!(Tables::parse("+ab\n".to_owned()).is_none());
    }

    // The fingerprints of the two `[(&str, &str)]` tables before they were packed.
    #[test]
    fn each_alias_and_each_emoji_round_trip() {
        let fields = by_alias().flat_map(|(alias, emoji)| [alias, emoji]);
        assert_eq!(packed::fingerprint(fields), 0x4E02_6639_3D33_522F);
        let fields = by_emoji().flat_map(|(emoji, alias)| [emoji, alias]);
        assert_eq!(packed::fingerprint(fields), 0xBD36_AD21_256B_93A9);
        assert_eq!(tables().alias_by_emoji.len(), 1870);
        for (alias, emoji) in by_alias() {
            assert_eq!(emoji_from_alias(alias), Some(emoji));
            assert_eq!(emoji_from_alias(&format!("{alias}\0")), None);
        }
        for (emoji, alias) in by_emoji() {
            assert_eq!(alias_from_emoji(emoji), Some(alias));
            assert_eq!(emoji_from_alias(alias), Some(emoji));
            assert_eq!(alias_from_emoji(&format!("{emoji}\0")), None);
        }
        assert_eq!(emoji_from_alias(""), None);
        assert_eq!(alias_from_emoji(""), None);
    }

    #[test]
    fn replacement_is_linear_in_the_length_of_the_text() {
        let size = 20000;
        let text = "a\u{301}\u{1F604}".repeat(size);
        LOOKUPS.set(0);
        let out = replace_emoji_with_aliases(&text);
        assert_eq!(out, "a\u{301}smile".repeat(size));
        // Only the emoji can start a match: one lookup for each other character.
        let chars = size;
        assert!(
            LOOKUPS.get() <= MAX_EMOJI_CHARS * chars,
            "{} lookups",
            LOOKUPS.get()
        );
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, `-f gfm`: `# 🇫🇷 x` gives `fr-x`, and `# 👍🏽` keeps no alias for the skin tone.
    #[test]
    fn longest_emoji_wins() {
        assert_eq!(replace_emoji_with_aliases("\u{1F1EB}\u{1F1F7} x"), "fr x");
        assert_eq!(
            replace_emoji_with_aliases("\u{1F44D}\u{1F3FD}"),
            "+1\u{1F3FD}"
        );
        assert_eq!(replace_emoji_with_aliases(""), "");
    }
}
