use std::borrow::Cow;

use weavon_core::shared::{nfc, nfc_with_spans};

use crate::fold_table::{COMPOSING, RANGES, TARGETS};

/// Returns `toNFKC_Casefold(text)` of Unicode 18.0.0. The result is in NFKC,
/// has full case folding, and has no default ignorable code points.
///
/// The index folds each text and each query with this function, so
/// `ＳＴＲＡßＥ`, `strasse` and `Straße` find each other.
///
/// ```
/// assert_eq!(weavon_index::fold("ＳＴＲＡßＥ ﬁle\u{AD}name"), "strasse filename");
/// ```
pub fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let mut mapped = String::with_capacity(text.len());
    for c in text.chars() {
        push_folded(c, &mut mapped);
    }
    if !mapped.chars().any(composes) {
        return mapped;
    }
    match nfc(&mapped) {
        Cow::Borrowed(_) => mapped,
        Cow::Owned(composed) => composed,
    }
}

fn push_folded(c: char, out: &mut String) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
        return;
    }
    match mapping(c) {
        Some(target) => out.push_str(target),
        None => out.push(c),
    }
}

/// Hiragana, Katakana, CJK unified ideographs and Hangul syllables have no
/// `NFKC_Casefold` mapping and no composing character.
const UNMAPPED: [(u32, u32); 4] = [
    (0x3041, 0x3096),
    (0x30A1, 0x30FA),
    (0x4E00, 0x9FFF),
    (0xAC00, 0xD7A3),
];

fn is_unmapped(code: u32) -> bool {
    UNMAPPED
        .iter()
        .any(|&(first, last)| (first..=last).contains(&code))
}

fn mapping(c: char) -> Option<&'static str> {
    let code = u32::from(c);
    if is_unmapped(code) {
        return None;
    }
    table_mapping(code)
}

/// Returns `true` for a character that NFC can reorder or join with the
/// character before it. A text of mapped characters without one is in NFC,
/// as `tools/nfkc_casefold.py` checks.
fn composes(c: char) -> bool {
    let code = u32::from(c);
    code >= 0x300
        && !is_unmapped(code)
        && COMPOSING
            .binary_search_by(|&(first, last)| {
                if last < code {
                    std::cmp::Ordering::Less
                } else if first > code {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .is_ok()
}

pub(crate) struct FoldRange {
    first: u32,
    offset: u32,
    span: u16,
    len: u8,
}

impl FoldRange {
    pub(crate) const fn new(first: u32, span: u16, offset: u32, len: u8) -> Self {
        FoldRange {
            first,
            offset,
            span,
            len,
        }
    }
}

fn table_mapping(code: u32) -> Option<&'static str> {
    let index = RANGES
        .partition_point(|range| range.first <= code)
        .checked_sub(1)?;
    let range = RANGES.get(index)?;
    if code - range.first > u32::from(range.span) {
        return None;
    }
    let start = range.offset as usize;
    TARGETS.get(start..start + usize::from(range.len))
}

pub(crate) struct FoldedText {
    pub(crate) text: String,
    raw_at: Vec<u32>,
}

impl FoldedText {
    pub(crate) fn new(raw: &str) -> Self {
        let mut mapped = String::with_capacity(raw.len());
        let mut mapped_raw = Vec::with_capacity(raw.len() + 1);
        for (offset, c) in raw.char_indices() {
            push_folded(c, &mut mapped);
            mapped_raw.resize(mapped.len(), offset as u32);
        }
        mapped_raw.push(raw.len() as u32);
        match nfc_with_spans(&mapped) {
            None => FoldedText {
                text: mapped,
                raw_at: mapped_raw,
            },
            Some((text, spans)) => {
                let mut raw_at = Vec::with_capacity(text.len() + 1);
                for (offset, c) in text.char_indices() {
                    let source = spans.source_start(offset).min(mapped.len());
                    let at = mapped_raw.get(source).copied().unwrap_or(raw.len() as u32);
                    raw_at.resize(offset + c.len_utf8(), at);
                }
                raw_at.push(raw.len() as u32);
                FoldedText { text, raw_at }
            }
        }
    }

    pub(crate) fn raw_offset(&self, offset: usize) -> usize {
        self.raw_at
            .get(offset)
            .or(self.raw_at.last())
            .map_or(0, |&at| at as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::{COMPOSING, FoldedText, UNMAPPED, composes, fold, table_mapping};

    #[test]
    fn the_unmapped_blocks_have_no_mapping_and_no_composing_character() {
        for (first, last) in UNMAPPED {
            for code in first..=last {
                assert_eq!(table_mapping(code), None, "U+{code:04X}");
                assert!(
                    !COMPOSING.iter().any(|&(a, b)| (a..=b).contains(&code)),
                    "U+{code:04X}"
                );
            }
        }
    }

    #[test]
    fn skipping_nfc_gives_the_same_text_as_nfc() {
        let slow = |text: &str| {
            let mut mapped = String::new();
            for c in text.chars() {
                super::push_folded(c, &mut mapped);
            }
            super::nfc(&mapped).into_owned()
        };
        for code in (0x80..0x3_0000).step_by(3) {
            let Some(c) = char::from_u32(code) else {
                continue;
            };
            for next in ["", "a", "\u{301}", "\u{3099}", "\u{1161}", "\u{0334}"] {
                let text = format!("{c}{next}");
                assert_eq!(fold(&text), slow(&text), "{text:?}");
            }
        }
    }

    #[test]
    fn composing_characters_are_the_ones_that_nfc_joins() {
        for c in [
            '\u{301}',
            '\u{3099}',
            '\u{1161}',
            '\u{11A8}',
            '\u{16D67}',
            '\u{0F71}',
        ] {
            assert!(composes(c), "{c:?}");
        }
        for c in [
            'a', '\u{E9}', '\u{30C7}', '\u{4E00}', '\u{AC00}', '\u{1100}',
        ] {
            assert!(!composes(c), "{c:?}");
        }
        assert_eq!(fold("\u{30C6}\u{3099}"), "\u{30C7}");
        assert_eq!(fold("\u{1100}\u{1161}\u{11A8}"), "\u{AC01}");
        assert_eq!(fold("E\u{301}\u{323}"), "\u{1EB9}\u{301}");
    }

    #[test]
    fn fold_applies_nfkc_case_folding_and_drops_ignorables() {
        assert_eq!(fold("Straße"), "strasse");
        assert_eq!(fold("ＡＢＣ１２３"), "abc123");
        assert_eq!(fold("ﬁnance"), "finance");
        assert_eq!(fold("Ⅻ ㎏ ①"), "xii kg 1");
        assert_eq!(
            fold("soft\u{AD}hyphen zero\u{200B}width"),
            "softhyphen zerowidth"
        );
        assert_eq!(fold("ｶﾀｶﾅ"), "カタカナ");
        assert_eq!(fold("ΣΊΣΥΦΟΣ"), "σίσυφοσ");
        assert_eq!(fold("A\u{30A}"), "\u{E5}");
        assert_eq!(fold("\u{1E9B}"), "\u{1E61}");
        assert_eq!(fold("北京大学"), "北京大学");
    }

    #[test]
    fn folded_offsets_point_into_the_raw_text() {
        let raw = "Ａx ﬁne e\u{301}t";
        let folded = FoldedText::new(raw);
        assert_eq!(folded.text, "ax fine \u{E9}t");
        let fine = folded.text.find("fine").unwrap();
        assert_eq!(&raw[folded.raw_offset(fine)..], "ﬁne e\u{301}t");
        let accent = folded.text.find('\u{E9}').unwrap();
        assert_eq!(&raw[folded.raw_offset(accent)..], "e\u{301}t");
        assert_eq!(folded.raw_offset(folded.text.len()), raw.len());
    }
}
