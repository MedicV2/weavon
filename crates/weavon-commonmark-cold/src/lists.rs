//! Cold fancy-list, Roman-numeral, and GFM alert helpers split out of `weavon-commonmark`.

use crate::marks::{is_lower, is_mark, is_upper};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumStyle {
    Decimal,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

#[inline]
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || is_mark(c)
}

fn parse_number(digits: &[u8]) -> Option<i64> {
    std::str::from_utf8(digits).ok()?.parse().ok()
}

pub fn fancy_marker(
    rest: &[u8],
    series: Option<(NumStyle, u8)>,
    roman_one: bool,
) -> Option<(NumStyle, u8, i64, usize)> {
    let paren = rest.first() == Some(&b'(');
    if series.is_some_and(|(_, d)| (d == b'(') != paren) {
        return None;
    }
    let start = usize::from(paren);
    let tail = rest.get(start..)?;
    let (word, end) = if let Some(first) = tail.first()
        && *first < 0x80
    {
        let mut w = 0;
        while w < tail.len() && tail[w].is_ascii_alphanumeric() {
            w += 1;
        }
        if tail.get(w).is_some_and(|&b| b >= 0x80) {
            let text = utf8_prefix(tail);
            let word_len: usize = text
                .chars()
                .take_while(|&c| is_word_char(c))
                .map(char::len_utf8)
                .sum();
            (text.get(..word_len)?, start + word_len)
        } else {
            // Fast delimiter reject before parsing numbers/Roman numerals.
            let delim_ok = matches!(
                (paren, tail.get(w)),
                (true, Some(b')')) | (false, Some(b'.' | b')'))
            );
            if !delim_ok || w == 0 {
                return None;
            }
            (std::str::from_utf8(&tail[..w]).ok()?, start + w)
        }
    } else {
        let text = utf8_prefix(tail);
        let word_len: usize = text
            .chars()
            .take_while(|&c| is_word_char(c))
            .map(char::len_utf8)
            .sum();
        let end = start + word_len;
        let delim_ok = matches!(
            (paren, rest.get(end)),
            (true, Some(b')')) | (false, Some(b'.' | b')'))
        );
        if !delim_ok || word_len == 0 {
            return None;
        }
        (text.get(..word_len)?, end)
    };
    let delim = match (paren, rest.get(end)) {
        (true, Some(b')')) => b'(',
        (false, Some(&d @ (b'.' | b')'))) => d,
        _ => return None,
    };
    if series.is_some_and(|(_, d)| d != delim) {
        return None;
    }
    let (style, number) = match series {
        Some((style, _)) => (style, number_in_style(word, style)?),
        None => {
            let candidates: &[NumStyle] = &[
                NumStyle::Decimal,
                NumStyle::LowerAlpha,
                NumStyle::UpperAlpha,
                NumStyle::LowerRoman,
                NumStyle::UpperRoman,
            ];
            if roman_one && word == "i" {
                (NumStyle::LowerRoman, 1)
            } else if roman_one && word == "I" {
                (NumStyle::UpperRoman, 1)
            } else {
                candidates
                    .iter()
                    .find_map(|&style| number_in_style(word, style).map(|n| (style, n)))?
            }
        }
    };
    if delim == b'.' && matches!(style, NumStyle::UpperAlpha | NumStyle::UpperRoman) {
        let after = rest.get(end + 1..).unwrap_or(&[]);
        let spaces = after.iter().take_while(|&&b| b == b' ').count();
        if !(after.is_empty() || spaces > 1 || after.first() == Some(&b'\t')) {
            return None;
        }
    }
    Some((style, delim, number, end + 1))
}

fn number_in_style(word: &str, style: NumStyle) -> Option<i64> {
    match style {
        NumStyle::Decimal => {
            (!word.is_empty() && word.len() < 10 && word.bytes().all(|b| b.is_ascii_digit()))
                .then(|| parse_number(word.as_bytes()))
                .flatten()
        }
        NumStyle::LowerAlpha => letter_number(word, is_lower, 'a'),
        NumStyle::UpperAlpha => letter_number(word, is_upper, 'A'),
        NumStyle::LowerRoman => roman(word.as_bytes(), false),
        NumStyle::UpperRoman => roman(word.as_bytes(), true),
    }
}

/// The number of a marker of one letter of the class, `1 + ord c - ord first`, as
/// `pLowerAlpha` and `pUpperAlpha` of `Commonmark/Extensions/FancyList.hs` give it.
fn letter_number(word: &str, class: fn(char) -> bool, first: char) -> Option<i64> {
    let mut chars = word.chars();
    let letter = chars.next().filter(|&c| class(c))?;
    chars
        .next()
        .is_none()
        .then(|| 1 + i64::from(u32::from(letter)) - i64::from(u32::from(first)))
}

/// The longest prefix of the bytes that is UTF-8 text.
fn utf8_prefix(bytes: &[u8]) -> &str {
    match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => bytes
            .get(..error.valid_up_to())
            .and_then(|valid| std::str::from_utf8(valid).ok())
            .unwrap_or(""),
    }
}

/// Reads a Roman numeral in the way of the `commonmark-extensions` parser.
pub fn roman(word: &[u8], upper: bool) -> Option<i64> {
    if word.is_empty() || word.len() >= 10 {
        return None;
    }
    let lower: Vec<u8> = word.to_ascii_lowercase();
    if word.iter().any(|b| b.is_ascii_uppercase() != upper) {
        return None;
    }
    let s = lower.as_slice();
    let mut p = 0;
    let mut total = 0;
    let count = |p: &mut usize, c: u8| {
        let mut n = 0;
        while s.get(*p) == Some(&c) {
            *p += 1;
            n += 1;
        }
        n
    };
    let pair = |p: &mut usize, a: u8, b: u8| {
        if s.get(*p) == Some(&a) && s.get(*p + 1) == Some(&b) {
            *p += 2;
            true
        } else {
            false
        }
    };
    let one = |p: &mut usize, a: u8| {
        if s.get(*p) == Some(&a) {
            *p += 1;
            true
        } else {
            false
        }
    };
    total += 1000 * count(&mut p, b'm');
    if pair(&mut p, b'c', b'm') {
        total += 900;
    }
    if one(&mut p, b'd') {
        total += 500;
    }
    if pair(&mut p, b'c', b'd') {
        total += 400;
    }
    total += 100 * count(&mut p, b'c');
    if pair(&mut p, b'x', b'c') {
        total += 90;
    }
    if one(&mut p, b'l') {
        total += 50;
    }
    if pair(&mut p, b'x', b'l') {
        total += 40;
    }
    total += 10 * count(&mut p, b'x');
    if pair(&mut p, b'i', b'x') {
        total += 9;
    }
    if one(&mut p, b'v') {
        total += 5;
    }
    if pair(&mut p, b'i', b'v') {
        total += 4;
    }
    total += count(&mut p, b'i');
    (p == s.len() && total > 0).then_some(total)
}

/// Returns the title of an alert type, for example `Note` for `NOTE`.
pub fn alert_title(name: &str) -> Option<&'static str> {
    weavon_ast::match_name! { name.to_uppercase().as_str(),
        "NOTE" => Some("Note"),
        "TIP" => Some("Tip"),
        "IMPORTANT" => Some("Important"),
        "WARNING" => Some("Warning"),
        "CAUTION" => Some("Caution"),
        _ => None,
    }
}
