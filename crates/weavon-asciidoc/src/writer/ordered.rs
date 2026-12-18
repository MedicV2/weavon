//! The test that puts `{empty}` before a paragraph whose text starts like an
//! ordered list item.
//!
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> tests the first ten
//! characters of the paragraph text, unwrapped. A marker is a number, one
//! letter or a roman numeral, with `.` or `)` after it and an optional `(`
//! before it. A blank (a space or a tab) follows the marker. An upper-case
//! marker with `.` needs two blanks when it can be read as one letter, so
//! `A. x` and `IIIII. x` stay as they are.
//!
//! Asciidoctor reads some of those as lists all the same, and native mode
//! escapes them too. Its ordered list line starts with dots, a number of any
//! length with `.`, one letter with `.`, or the letters `IVXivx` in any case
//! and number with `)`, and a blank follows. Its bullet list line starts with
//! `-` or `•` and a blank, which Pandoc does not escape either. The writer
//! already escapes a `*` bullet as `++*++`.

use weavon_ast::Inline;
use weavon_ast::slicing::SliceExt as _;

/// The parts of a roman numeral in the order that they may appear. A part
/// with `true` may repeat.
const ROMAN: [(&str, u32, bool); 13] = [
    ("m", 1000, true),
    ("cm", 900, false),
    ("d", 500, false),
    ("cd", 400, false),
    ("c", 100, true),
    ("xc", 90, false),
    ("l", 50, false),
    ("xl", 40, false),
    ("x", 10, true),
    ("ix", 9, false),
    ("v", 5, false),
    ("iv", 4, false),
    ("i", 1, true),
];

/// The values that one roman letter has.
const LETTER_VALUES: [u32; 7] = [1, 5, 10, 50, 100, 500, 1000];

/// Whether a paragraph with these inlines can start with a marker. It saves
/// rendering the paragraph twice. A paragraph that starts with a `Str` whose
/// first letters and digits cannot begin a marker, as in `The`, cannot. More
/// text after them never makes them a marker. Asciidoctor reads any run of
/// `IVXivx` as a roman numeral.
pub(super) fn may_start_ordered(inlines: &[Inline]) -> bool {
    let Some(Inline::Str(text)) = inlines.first() else {
        return true;
    };
    let run = text
        .find(|ch: char| !ch.is_ascii_alphanumeric())
        .map_or(text.as_str(), |end| text.at(..end));
    let bytes = run.as_bytes();
    let has = |test: fn(&u8) -> bool| bytes.iter().any(test);
    let asciidoctor_roman = bytes.iter().all(|ch| b"IVXivx".contains(ch));
    let hopeless = !asciidoctor_roman
        && (bytes.len() > 8 && !bytes.iter().all(u8::is_ascii_digit)
            || has(u8::is_ascii_digit) && has(u8::is_ascii_alphabetic)
            || has(u8::is_ascii_uppercase) && has(u8::is_ascii_lowercase)
            || bytes.len() > 1
                && bytes
                    .iter()
                    .any(|ch| ch.is_ascii_alphabetic() && !b"ivxlcdmIVXLCDM".contains(ch)));
    !hopeless
}

/// Whether `text`, the rendered paragraph, starts with an ordered list marker
/// and the blanks that it needs.
pub(super) fn starts_ordered(text: &str) -> bool {
    let head = text
        .char_indices()
        .nth(10)
        .map_or(text, |(end, _)| text.at(..end));
    let rest = head.strip_prefix('(').unwrap_or(head);
    let length = rest
        .find(|ch: char| !ch.is_ascii_alphanumeric())
        .unwrap_or(rest.len());
    let (number, rest) = rest.split_at(length);
    let mut tail = rest.chars();
    let period = match tail.next() {
        Some('.') => true,
        Some(')') => false,
        _ => return false,
    };
    let rest = tail.as_str();
    let Some(one_letter) = letter_like(number) else {
        return false;
    };
    let blanks = if period && one_letter { 2 } else { 1 };
    rest.len() >= blanks
        && rest
            .bytes()
            .take(blanks)
            .all(|ch| matches!(ch, b' ' | b'\t'))
}

/// Whether Asciidoctor reads the first line of `text`, the rendered paragraph,
/// as an ordered list item or a `-` or `•` bullet list item.
pub(super) fn asciidoctor_list(text: &str) -> bool {
    let line = text.split('\n').next().unwrap_or_default();
    let line = line.trim_start_matches([' ', '\t']);
    let bytes = line.as_bytes();
    let dots = bytes.iter().take_while(|ch| **ch == b'.').count();
    let marker = if dots > 0 {
        Some(dots)
    } else if bytes.first() == Some(&b'-') {
        Some(1)
    } else if line.starts_with('\u{2022}') {
        Some('\u{2022}'.len_utf8())
    } else {
        let run = bytes
            .iter()
            .take_while(|ch| ch.is_ascii_alphanumeric())
            .count();
        let (word, delimiter) = (bytes.at(..run), bytes.get(run));
        let digits = run > 0 && word.iter().all(u8::is_ascii_digit);
        let roman = run > 0 && word.iter().all(|ch| b"IVXivx".contains(ch));
        match delimiter {
            Some(b'.') if digits || run == 1 && word[0].is_ascii_alphabetic() => Some(run + 1),
            Some(b')') if roman => Some(run + 1),
            _ => None,
        }
    };
    marker.is_some_and(|end| matches!(bytes.get(end), Some(b' ' | b'\t')))
}

/// Reads a number, a letter or a roman numeral. The result tells whether the
/// marker is upper case and can be read as one letter, or `None` when the
/// text is no marker.
fn letter_like(number: &str) -> Option<bool> {
    let bytes = number.as_bytes();
    if !bytes.is_empty() && bytes.iter().all(u8::is_ascii_digit) {
        return Some(false);
    }
    let upper = bytes.iter().all(u8::is_ascii_uppercase);
    if !upper && !bytes.iter().all(u8::is_ascii_lowercase) {
        return None;
    }
    if bytes.len() == 1 {
        return Some(upper);
    }
    let value = roman(&number.to_ascii_lowercase())?;
    Some(upper && LETTER_VALUES.contains(&value))
}

/// The value of a lower-case roman numeral, or `None` when `text` is empty or
/// is no numeral.
fn roman(text: &str) -> Option<u32> {
    let mut rest = text;
    let mut value = 0;
    for (part, worth, repeats) in ROMAN {
        while let Some(after) = rest.strip_prefix(part) {
            rest = after;
            value += worth;
            if !repeats {
                break;
            }
        }
    }
    (rest.is_empty() && !text.is_empty()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::{asciidoctor_list, may_start_ordered, roman, starts_ordered};
    use weavon_ast::Inline;

    #[test]
    fn plain_words_cannot_start_a_marker() {
        let starts = |text: &str| may_start_ordered(&[Inline::Str(text.into())]);
        for text in ["The", "x2", "ab", "cab.", "1234567a9", "Mix"] {
            assert!(!starts(text), "{text:?}");
        }
        for text in [
            "1.",
            "iv",
            "A",
            "(a)",
            "MCM",
            "",
            "123456789",
            "\u{2610}",
            "Iv",
            "xxxxxxxxx",
        ] {
            assert!(starts(text), "{text:?}");
        }
        assert!(may_start_ordered(&[Inline::Space]));
    }

    #[test]
    fn roman_numerals_follow_the_part_order() {
        assert_eq!(roman("mcmxcix"), Some(1999));
        assert_eq!(roman("cmd"), Some(1400));
        assert_eq!(roman("lxlxvi"), Some(106));
        assert_eq!(roman("ivx"), None);
        assert_eq!(roman("iiv"), None);
        assert_eq!(roman(""), None);
    }

    #[test]
    fn markers() {
        for text in [
            "1. x",
            "0. x",
            "12345678. x",
            "a. x",
            "iv. x",
            "IV. x",
            "1) x",
            "(a) x",
            "(1. x",
            "B) x",
            "A.  x",
            "A.\t\tx",
            "1.\tx",
            "1.  ",
            "MMMMM. x",
        ] {
            assert!(starts_ordered(text), "{text:?}");
        }
        for text in [
            "1.",
            "1.x",
            "1.\nx",
            "1.\u{a0}x",
            "123456789. x",
            "A. x",
            "A.\tx",
            "I. x",
            "IIIII. x",
            "aa. x",
            "1a. x",
            "#. x",
            " 1. x",
            "1.) x",
            "(1 x",
            "XLVIIIII.  x",
        ] {
            assert!(!starts_ordered(text), "{text:?}");
        }
    }

    #[test]
    fn asciidoctor_markers() {
        for text in [
            "1. x",
            "123456789. x",
            "A. x",
            "z.\tx",
            "IV) x",
            "xvi) x",
            ". x",
            "..... x",
            "...... x",
            "Iv) x",
            "\u{2022} x",
            "  1. x",
            "1. x\n2. y",
            "- x",
            "-\tx",
        ] {
            assert!(asciidoctor_list(text), "{text:?}");
        }
        for text in [
            "1.x",
            "1.",
            "ab. x",
            "iv. x",
            "(a) x",
            "A) x",
            "1) x",
            "\u{2022}\u{2022} x",
            ".x",
            "x\n1. y",
            "",
            "-",
            "-x",
            "-- x",
            "x\n- y",
        ] {
            assert!(!asciidoctor_list(text), "{text:?}");
        }
    }
}
