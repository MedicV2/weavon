//! Estimates the token count of a text from its grapheme clusters.

use std::convert::Infallible;

/// Returns `true` if `ch` extends the preceding grapheme cluster (UAX #29
/// `Extend` / `SpacingMark`), including combining marks for Latin, Cyrillic,
/// Hebrew, Arabic, Indic scripts, Thai, Lao, Tibetan, Myanmar, Khmer, Kana,
/// variation selectors, emoji skin tone modifiers, and tag characters.
pub(super) fn is_grapheme_extend(ch: char) -> bool {
    let cp = ch as u32;
    if cp < 0x0300 {
        return false;
    }
    matches!(
        cp,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0711
            | 0x0730..=0x074A
            | 0x07A6..=0x07B0
            | 0x07EB..=0x07F3
            | 0x07FD
            | 0x0816..=0x0819
            | 0x081B..=0x0823
            | 0x0825..=0x0827
            | 0x0829..=0x082D
            | 0x0859..=0x085B
            | 0x0898..=0x089F
            | 0x08CA..=0x08E1
            | 0x08E3..=0x08FF
            | 0x0900..=0x0903
            | 0x093A..=0x094F
            | 0x0951..=0x0957
            | 0x0962..=0x0963
            | 0x0981..=0x0983
            | 0x09BC
            | 0x09BE..=0x09C4
            | 0x09C7..=0x09C8
            | 0x09CB..=0x09CD
            | 0x09D7
            | 0x09E2..=0x09E3
            | 0x09FE
            | 0x0A01..=0x0A03
            | 0x0A3C
            | 0x0A3E..=0x0A42
            | 0x0A47..=0x0A48
            | 0x0A4B..=0x0A4D
            | 0x0A51
            | 0x0A70..=0x0A71
            | 0x0A75
            | 0x0A81..=0x0A83
            | 0x0ABC
            | 0x0ABE..=0x0AC5
            | 0x0AC7..=0x0AC9
            | 0x0ACB..=0x0ACD
            | 0x0AE2..=0x0AE3
            | 0x0AFA..=0x0AFF
            | 0x0B01..=0x0B03
            | 0x0B3C
            | 0x0B3E..=0x0B44
            | 0x0B47..=0x0B48
            | 0x0B4B..=0x0B4D
            | 0x0B55..=0x0B57
            | 0x0B62..=0x0B63
            | 0x0B82
            | 0x0BBE..=0x0BC2
            | 0x0BC6..=0x0BC8
            | 0x0BCA..=0x0BCD
            | 0x0BD7
            | 0x0C00..=0x0C04
            | 0x0C3C
            | 0x0C3E..=0x0C44
            | 0x0C46..=0x0C48
            | 0x0C4A..=0x0C4D
            | 0x0C55..=0x0C56
            | 0x0C62..=0x0C63
            | 0x0C81..=0x0C83
            | 0x0CBC
            | 0x0CBE..=0x0CC4
            | 0x0CC6..=0x0CC8
            | 0x0CCA..=0x0CCD
            | 0x0CD5..=0x0CD6
            | 0x0CE2..=0x0CE3
            | 0x0D00..=0x0D03
            | 0x0D3B..=0x0D3C
            | 0x0D3E..=0x0D44
            | 0x0D46..=0x0D48
            | 0x0D4A..=0x0D4D
            | 0x0D57
            | 0x0D62..=0x0D63
            | 0x0D81..=0x0D83
            | 0x0DCA
            | 0x0DCF..=0x0DD4
            | 0x0DD6
            | 0x0DD8..=0x0DDF
            | 0x0DF2..=0x0DF3
            | 0x0E31
            | 0x0E33..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x0EB1
            | 0x0EB3..=0x0EBC
            | 0x0EC8..=0x0ECE
            | 0x0F18..=0x0F19
            | 0x0F35
            | 0x0F37
            | 0x0F39
            | 0x0F3E..=0x0F3F
            | 0x0F71..=0x0F84
            | 0x0F86..=0x0F87
            | 0x0F8D..=0x0F97
            | 0x0F99..=0x0FBC
            | 0x0FC6
            | 0x102B..=0x103E
            | 0x1056..=0x1059
            | 0x105E..=0x1060
            | 0x1062..=0x1064
            | 0x1067..=0x106D
            | 0x1071..=0x1074
            | 0x1082..=0x108D
            | 0x108F
            | 0x109A..=0x109D
            | 0x17B4..=0x17D3
            | 0x17DD
            | 0x1AB0..=0x1AFF
            | 0x1CD0..=0x1CF4
            | 0x1CF7..=0x1CFF
            | 0x1DC0..=0x1DFF
            | 0x200C
            | 0x20D0..=0x20FF
            | 0x2DE0..=0x2DFF
            | 0x302A..=0x302F
            | 0x3099..=0x309A
            | 0xA66F..=0xA672
            | 0xA674..=0xA67D
            | 0xA69E..=0xA69F
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0x1F3FB..=0x1F3FF
            | 0xE0020..=0xE007F
            | 0xE0100..=0xE01EF
    )
}

fn is_indic_linker(ch: char) -> bool {
    matches!(
        ch,
        '\u{094D}'
            | '\u{09CD}'
            | '\u{0A4D}'
            | '\u{0ACD}'
            | '\u{0B4D}'
            | '\u{0BCD}'
            | '\u{0C4D}'
            | '\u{0CCD}'
            | '\u{0D4D}'
            | '\u{0DCA}'
            | '\u{1039}'
            | '\u{17D2}'
    )
}

fn is_indic_consonant(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0915..=0x0939
            | 0x0958..=0x095F
            | 0x0995..=0x09B9
            | 0x09DC..=0x09DF
            | 0x0A15..=0x0A39
            | 0x0A59..=0x0A5E
            | 0x0A95..=0x0AB9
            | 0x0B15..=0x0B39
            | 0x0B5C..=0x0B5F
            | 0x0B95..=0x0BB9
            | 0x0C15..=0x0C39
            | 0x0C95..=0x0CB9
            | 0x0D15..=0x0D3A
            | 0x0D9A..=0x0DC6
            | 0x1000..=0x1021
            | 0x1780..=0x17A2
    )
}

fn is_regional_indicator(ch: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&ch)
}

fn is_extended_pictographic(ch: char) -> bool {
    matches!(
        ch as u32,
        0x00A9
            | 0x00AE
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x2199
            | 0x21A9..=0x21AA
            | 0x231A..=0x231B
            | 0x2328
            | 0x23CF
            | 0x23E9..=0x23F3
            | 0x23F8..=0x23FA
            | 0x24C2
            | 0x25AA..=0x25AB
            | 0x25B6
            | 0x25C0
            | 0x25FB..=0x25FE
            | 0x2600..=0x27BF
            | 0x2934..=0x2935
            | 0x2B05..=0x2B07
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
            | 0x1F000..=0x1F1E5
            | 0x1F200..=0x1FAFF
    )
}

/// Upper bound on Unicode scalar values in a single grapheme cluster so
/// adversarial ZWJ or combining-mark chains cannot collapse into one cluster.
pub(super) const MAX_GRAPHEME_SCALARS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HangulClass {
    None,
    L,
    V,
    T,
    Lv,
    Lvt,
}

fn hangul_class(ch: char) -> HangulClass {
    let cp = ch as u32;
    if matches!(cp, 0x1100..=0x115F | 0xA960..=0xA97C) {
        HangulClass::L
    } else if matches!(cp, 0x1160..=0x11A7 | 0xD7B0..=0xD7C6) {
        HangulClass::V
    } else if matches!(cp, 0x11A8..=0x11FF | 0xD7CB..=0xD7FB) {
        HangulClass::T
    } else if (0xAC00..=0xD7A3).contains(&cp) {
        if (cp - 0xAC00).is_multiple_of(28) {
            HangulClass::Lv
        } else {
            HangulClass::Lvt
        }
    } else {
        HangulClass::None
    }
}

fn hangul_joins(prev: HangulClass, next: HangulClass) -> bool {
    matches!(
        (prev, next),
        (
            HangulClass::L,
            HangulClass::L | HangulClass::V | HangulClass::Lv | HangulClass::Lvt
        ) | (
            HangulClass::Lv | HangulClass::V,
            HangulClass::V | HangulClass::T
        ) | (HangulClass::Lvt | HangulClass::T, HangulClass::T)
    )
}

/// Iterator over extended-grapheme-safe slices of a UTF-8 string.
pub(super) struct Graphemes<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Iterator for Graphemes<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        let rest = self.text.get(self.pos..)?;
        let first = rest.chars().next()?;
        let start = self.pos;
        let mut end = start + first.len_utf8();
        let bytes = self.text.as_bytes();
        if first.is_ascii() && first != '\r' {
            if bytes.get(end).is_none_or(|&b| b < 0x80) {
                self.pos = end;
                return self.text.get(start..end);
            }
        } else if first == '\r' && bytes.get(end) == Some(&b'\n') {
            end += 1;
            self.pos = end;
            return self.text.get(start..end);
        }
        let mut emoji_ext = is_extended_pictographic(first);
        let mut after_emoji_zwj = false;
        let mut after_indic_linker = is_indic_linker(first);
        let mut ri_odd = is_regional_indicator(first);
        let mut last_hangul = hangul_class(first);
        let mut scalars = 1usize;
        for next in self.text.get(end..).unwrap_or("").chars() {
            if scalars >= MAX_GRAPHEME_SCALARS || matches!(next, '\r' | '\n') {
                break;
            }
            if next == '\u{200D}' {
                end += next.len_utf8();
                scalars += 1;
                after_emoji_zwj = emoji_ext;
                emoji_ext = false;
                ri_odd = false;
                last_hangul = HangulClass::None;
                continue;
            }
            if after_emoji_zwj {
                after_emoji_zwj = false;
                if is_extended_pictographic(next) {
                    end += next.len_utf8();
                    scalars += 1;
                    emoji_ext = true;
                    after_indic_linker = false;
                    ri_odd = false;
                    last_hangul = HangulClass::None;
                    continue;
                }
            }
            if is_grapheme_extend(next) {
                end += next.len_utf8();
                scalars += 1;
                if is_indic_linker(next) {
                    after_indic_linker = true;
                }
                ri_odd = false;
                last_hangul = HangulClass::None;
                continue;
            }
            if after_indic_linker && is_indic_consonant(next) {
                end += next.len_utf8();
                scalars += 1;
                after_indic_linker = false;
                emoji_ext = false;
                ri_odd = false;
                last_hangul = HangulClass::None;
                continue;
            }
            if ri_odd && is_regional_indicator(next) {
                end += next.len_utf8();
                scalars += 1;
                ri_odd = false;
                emoji_ext = false;
                after_indic_linker = false;
                last_hangul = HangulClass::None;
                continue;
            }
            let next_hangul = hangul_class(next);
            if hangul_joins(last_hangul, next_hangul) {
                end += next.len_utf8();
                scalars += 1;
                last_hangul = next_hangul;
                emoji_ext = false;
                after_indic_linker = false;
                ri_odd = false;
                continue;
            }
            break;
        }
        self.pos = end;
        self.text.get(start..end)
    }
}

pub(super) fn grapheme_clusters(text: &str) -> Graphemes<'_> {
    Graphemes { text, pos: 0 }
}

pub(super) fn grapheme_offsets(text: &str) -> Vec<usize> {
    let mut offsets = Vec::new();
    let mut pos = 0;
    for cluster in grapheme_clusters(text) {
        offsets.push(pos);
        pos += cluster.len();
    }
    offsets
}

/// Returns the token weight of a dense-script or emoji grapheme cluster
/// (0 for Latin/Cyrillic/Arabic/Hebrew/Indic/ASCII text).
fn dense_script_weight(cluster: &str) -> usize {
    let Some(first) = cluster.chars().next() else {
        return 0;
    };
    let cp = first as u32;
    if cp < 0x0E00 {
        return 0;
    }
    let is_dense = matches!(
        cp,
        0x0E00..=0x0EFF
            | 0x1000..=0x109F
            | 0x1100..=0x11FF
            | 0x1780..=0x17FF
            | 0x3000..=0x9FFF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7FF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x2FA1F
    );
    if is_dense {
        return 1;
    }
    if matches!(cp, 0x2600..=0x27BF | 0x1F000..=0x1FAFF) {
        if cluster.contains('\u{200D}') { 2 } else { 1 }
    } else {
        0
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct TokenCounter {
    total_chars: usize,
    dense_units: usize,
    other_chars: usize,
    other_non_ws_chars: usize,
    other_words: usize,
    in_other_word: bool,
}

impl TokenCounter {
    pub(super) fn push(&mut self, cluster: &str) {
        let char_count = cluster.chars().count();
        if char_count == 0 {
            return;
        }
        self.total_chars += char_count;
        let dense = dense_script_weight(cluster);
        if dense > 0 {
            self.dense_units += dense;
            self.in_other_word = false;
            return;
        }
        let is_ws = cluster.chars().all(char::is_whitespace);
        self.other_chars += char_count;
        if is_ws {
            self.in_other_word = false;
        } else {
            self.other_non_ws_chars += char_count;
            if !self.in_other_word {
                self.other_words += 1;
                self.in_other_word = true;
            }
        }
    }

    pub(super) fn tokens(self) -> usize {
        if self.total_chars == 0 {
            return 0;
        }
        if self.dense_units == 0 {
            let by_chars = self.other_chars.div_ceil(4);
            let by_words = (self.other_words * 4).div_ceil(3);
            return (by_chars + by_words).div_ceil(2).max(1);
        }
        let dense_tokens = (self.dense_units * 5).div_ceil(4);
        let other_tokens = if self.other_non_ws_chars > 0 {
            let by_chars = self.other_chars.div_ceil(4);
            let by_words = (self.other_words * 4).div_ceil(3);
            (by_chars + by_words).div_ceil(2)
        } else {
            0
        };
        (dense_tokens + other_tokens).max(1)
    }
}

/// Returns the largest of three token counts of a text: [`estimate_tokens`],
/// a quarter of its UTF-8 bytes, and a count of 1 for each ASCII word and
/// each other ASCII character that is not whitespace, plus the bytes after
/// the first byte of each non-ASCII character that is not whitespace.
pub fn upper_token_estimate(text: &str) -> usize {
    let Ok(tokens) = upper_token_estimate_with_check(text, &mut || Ok::<_, Infallible>(()));
    tokens
}

pub(crate) fn upper_token_estimate_with_check<E>(
    text: &str,
    check: &mut dyn FnMut() -> Result<(), E>,
) -> Result<usize, E> {
    let mut words_and_marks = 0;
    let mut in_word = false;
    for (index, c) in text.chars().enumerate() {
        if index.is_multiple_of(CHECK_INTERVAL) {
            check()?;
        }
        let word = c.is_ascii_alphanumeric();
        words_and_marks += match c {
            _ if word => usize::from(!in_word),
            _ if c.is_whitespace() => 0,
            _ if c.is_ascii() => 1,
            _ => c.len_utf8() - 1,
        };
        in_word = word;
    }
    Ok(text
        .len()
        .div_ceil(4)
        .max(words_and_marks)
        .max(estimate_tokens_with_check(text, check)?))
}

/// Returns a deterministic token estimate for a text.
///
/// For Latin and other space-delimited scripts, the estimate is the mean of
/// a count by characters (`(chars + 3) / 4`) and a count by words (four tokens
/// for each three words). CJK ideographs, Japanese kana, Korean Hangul,
/// spaceless Southeast Asian scripts (Thai, Lao, Khmer, Myanmar), and emoji
/// are counted per grapheme cluster at ~1.25 tokens per unit so chunk budgets
/// match real tokenizers. An empty text gives 0.
pub fn estimate_tokens(text: &str) -> usize {
    let Ok(tokens) = estimate_tokens_with_check(text, &mut || Ok::<_, Infallible>(()));
    tokens
}

const CHECK_INTERVAL: usize = 1 << 16;

fn estimate_tokens_with_check<E>(
    text: &str,
    check: &mut dyn FnMut() -> Result<(), E>,
) -> Result<usize, E> {
    let mut counter = TokenCounter::default();
    for (index, cluster) in grapheme_clusters(text).enumerate() {
        if index.is_multiple_of(CHECK_INTERVAL) {
            check()?;
        }
        counter.push(cluster);
    }
    Ok(counter.tokens())
}
