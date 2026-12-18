use std::cmp::Ordering;
use std::ops::Range;

use super::model::{Kind, Scalar};
use crate::entity::{EntityKind, extract_entities};
use crate::fold::fold;

const MAX_DIGITS: usize = 30;
const MAX_STRING_BYTES: usize = 4096;
const SIGNS: [&str; 10] = [
    "US$", "HK$", "C$", "A$", "S$", "$", "\u{20AC}", "\u{A3}", "\u{A5}", "\u{20B9}",
];
const CODES: [&str; 19] = [
    "AUD", "BRL", "CAD", "CHF", "CNY", "DKK", "EUR", "GBP", "HKD", "INR", "JPY", "KRW", "MXN",
    "NOK", "NZD", "SEK", "SGD", "USD", "ZAR",
];
const SCALES: [(&str, u32); 4] = [
    ("thousand", 3),
    ("million", 6),
    ("billion", 9),
    ("trillion", 12),
];
const GROUP_SPACES: [char; 4] = [' ', '\u{A0}', '\u{202F}', '\u{2009}'];
const TRUE_WORDS: [&str; 7] = ["yes", "y", "true", "x", "[x]", "\u{2611}", "\u{2612}"];
const FALSE_WORDS: [&str; 5] = ["no", "n", "false", "[ ]", "\u{2610}"];

#[derive(Debug, Clone, Copy)]
pub(super) struct Decimal {
    mantissa: i128,
    scale: u32,
}

impl Decimal {
    fn new(mantissa: i128, scale: u32) -> Option<Self> {
        (scale <= 36).then_some(Decimal { mantissa, scale })
    }

    pub(super) fn zero() -> Self {
        Decimal {
            mantissa: 0,
            scale: 0,
        }
    }

    pub(super) fn one() -> Self {
        Decimal {
            mantissa: 1,
            scale: 0,
        }
    }

    fn rescaled(self, scale: u32) -> Option<i128> {
        self.mantissa
            .checked_mul(10i128.checked_pow(scale - self.scale)?)
    }

    pub(super) fn checked_add(self, other: Decimal) -> Option<Decimal> {
        let scale = self.scale.max(other.scale);
        Decimal::new(
            self.rescaled(scale)?.checked_add(other.rescaled(scale)?)?,
            scale,
        )
    }

    pub(super) fn checked_mul(self, other: Decimal) -> Option<Decimal> {
        Decimal::new(
            self.mantissa.checked_mul(other.mantissa)?,
            self.scale + other.scale,
        )
    }

    pub(super) fn negated(self) -> Decimal {
        Decimal {
            mantissa: -self.mantissa,
            ..self
        }
    }

    pub(super) fn rounds_to(self, written: Decimal) -> bool {
        let scale = self.scale.max(written.scale);
        let (Some(exact), Some(shown), Some(step)) = (
            self.rescaled(scale),
            written.rescaled(scale),
            10i128.checked_pow(scale - written.scale),
        ) else {
            return false;
        };
        exact
            .abs_diff(shown)
            .checked_mul(2)
            .is_some_and(|twice| twice <= step.unsigned_abs())
    }

    fn normalized(self) -> Decimal {
        let mut out = self;
        while out.scale > 0 && out.mantissa % 10 == 0 {
            out.mantissa /= 10;
            out.scale -= 1;
        }
        out
    }

    pub(super) fn is_integer(self) -> bool {
        self.normalized().scale == 0
    }
}

impl PartialEq for Decimal {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Decimal {}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let parts = |d: Decimal| {
            let unit = 10i128.pow(d.scale);
            (d.mantissa / unit, d.mantissa % unit)
        };
        let ((a_whole, a_fraction), (b_whole, b_fraction)) = (parts(*self), parts(*other));
        let scale = self.scale.max(other.scale);
        a_whole.cmp(&b_whole).then_with(|| {
            (a_fraction * 10i128.pow(scale - self.scale))
                .cmp(&(b_fraction * 10i128.pow(scale - other.scale)))
        })
    }
}

impl std::fmt::Display for Decimal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = self.normalized();
        let digits = value.mantissa.unsigned_abs().to_string();
        let sign = if value.mantissa < 0 { "-" } else { "" };
        let scale = value.scale as usize;
        if scale == 0 {
            return write!(f, "{sign}{digits}");
        }
        let padded = format!("{digits:0>width$}", width = scale + 1);
        let (whole, fraction) = padded.split_at(padded.len() - scale);
        write!(f, "{sign}{whole}.{fraction}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Value {
    Number(Decimal),
    Text(String),
    Bool(bool),
}

pub(super) fn parse(
    scalar: &Scalar,
    text: &str,
    decimal_comma: bool,
) -> Option<(Value, Range<usize>)> {
    let mut span = trimmed(text, scalar.kind != Kind::String);
    let body = &text[span.clone()];
    if body.is_empty() {
        return None;
    }
    let value = match scalar.kind {
        Kind::Number | Kind::Integer => {
            let number = match parse_number(body, decimal_comma, scalar.money) {
                Some(number) => number,
                None => {
                    let end = before_remark(body)?;
                    span.end = span.start + end;
                    parse_number(&body[..end], decimal_comma, scalar.money)?
                }
            };
            if scalar.kind == Kind::Integer && !number.is_integer() {
                return None;
            }
            if !scalar.choices.is_empty()
                && !scalar
                    .choices
                    .iter()
                    .any(|choice| parse_number(choice, false, false) == Some(number))
            {
                return None;
            }
            Value::Number(number)
        }
        Kind::Date => Value::Text(parse_date(body)?),
        Kind::Boolean => Value::Bool(parse_bool(body)?),
        Kind::String => return parse_string(scalar, text, span),
    };
    Some((value, span))
}

fn parse_string(scalar: &Scalar, text: &str, span: Range<usize>) -> Option<(Value, Range<usize>)> {
    let body = &text[span.clone()];
    if body.len() > MAX_STRING_BYTES {
        return None;
    }
    let span = match &scalar.pattern {
        Some(pattern) if !pattern.is_match(body) => {
            let found = pattern.find_words(body);
            let first = found.first()?;
            if found
                .iter()
                .any(|other| body[other.clone()] != body[first.clone()])
            {
                return None;
            }
            span.start + first.start..span.start + first.end
        }
        _ => span,
    };
    let body = &text[span.clone()];
    if scalar.choices.is_empty() {
        return Some((Value::Text(body.to_owned()), span));
    }
    let folded = fold(body);
    let choice = scalar
        .choices
        .iter()
        .find(|choice| fold(choice) == folded)?;
    Some((Value::Text(choice.clone()), span))
}

fn before_remark(body: &str) -> Option<usize> {
    let open = body.rfind('(')?;
    let before = body[..open].trim_end();
    (!before.is_empty() && before.len() < open && is_remark(&body[open..])).then_some(before.len())
}

pub(super) fn is_remark(text: &str) -> bool {
    text.trim_start()
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .is_some_and(|inner| !inner.contains(['(', ')']))
}

pub(super) fn trimmed(text: &str, strip_period: bool) -> Range<usize> {
    let start = text.len() - text.trim_start().len();
    let mut end = text.trim_end().len();
    if end > start
        && (text[..end].ends_with([',', ';']) || strip_period && text[..end].ends_with('.'))
    {
        end -= 1;
    }
    start..end.max(start)
}

fn parse_bool(text: &str) -> Option<bool> {
    let folded = fold(text);
    if TRUE_WORDS.contains(&folded.as_str()) {
        Some(true)
    } else if FALSE_WORDS.contains(&folded.as_str()) {
        Some(false)
    } else {
        None
    }
}

pub(super) fn parse_date(text: &str) -> Option<String> {
    let text = text.strip_prefix("the ").unwrap_or(text);
    if let [date] = extract_entities(text).as_slice()
        && date.kind == EntityKind::Date
        && date.span == (0..text.len())
    {
        return Some(date.key.clone());
    }
    let parts: Vec<&str> = text.split(['/', '.', '-']).collect();
    let [a, b, c] = parts.as_slice() else {
        return None;
    };
    let field = |part: &str, width: Range<usize>| {
        (width.contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse::<u32>().ok())
            .flatten()
    };
    let (year, month, day) = if let Some(year) = field(a, 4..5) {
        (year, field(b, 1..3)?, field(c, 1..3)?)
    } else {
        let (first, second, year) = (field(a, 1..3)?, field(b, 1..3)?, field(c, 4..5)?);
        match (first > 12, second > 12) {
            (true, false) => (year, second, first),
            (false, true) => (year, first, second),
            _ if first == second => (year, first, second),
            _ => return None,
        }
    };
    let key = format!("{year:04}-{month:02}-{day:02}");
    match extract_entities(&key).as_slice() {
        [date] if date.key == key => Some(key),
        _ => None,
    }
}

pub(super) fn parse_number(text: &str, decimal_comma: bool, money: bool) -> Option<Decimal> {
    let mut rest = text.trim();
    let mut negative = false;
    if let Some(inner) = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        negative = true;
        rest = inner.trim();
    }
    let (mut minus, mut currency) = (false, false);
    loop {
        if !minus && let Some(inner) = strip_minus(rest) {
            minus = true;
            rest = inner;
        } else if !currency && let Some(inner) = strip_currency_prefix(rest) {
            currency = true;
            rest = inner;
        } else {
            break;
        }
    }
    if negative && minus {
        return None;
    }
    negative |= minus;
    if let Some(inner) = strip_currency_suffix(rest) {
        currency = true;
        rest = inner;
    }
    let mut power = 0u32;
    if let Some(inner) = rest.strip_suffix('%')
        && !money
    {
        rest = inner.trim_end();
    } else if let Some((head, word)) = rest.rsplit_once(char::is_whitespace)
        && word.chars().all(char::is_alphabetic)
    {
        let lower = word.to_lowercase();
        match SCALES.iter().find(|(name, _)| *name == lower) {
            Some(&(_, scale)) => power = scale,
            None if money || currency => return None,
            None => {}
        }
        rest = head.trim_end();
    }
    let number = digits(rest, decimal_comma)?;
    let number = if power == 0 {
        number
    } else {
        number.checked_mul(Decimal::new(10i128.checked_pow(power)?, 0)?)?
    };
    Some(if negative { number.negated() } else { number })
}

fn strip_minus(text: &str) -> Option<&str> {
    text.strip_prefix('-')
        .or_else(|| text.strip_prefix('\u{2212}'))
        .map(str::trim_start)
}

fn strip_currency_prefix(text: &str) -> Option<&str> {
    SIGNS
        .iter()
        .find_map(|sign| text.strip_prefix(sign))
        .or_else(|| {
            CODES.iter().find_map(|code| {
                text.strip_prefix(code)
                    .filter(|rest| rest.starts_with(char::is_whitespace))
            })
        })
        .map(str::trim_start)
}

fn strip_currency_suffix(text: &str) -> Option<&str> {
    SIGNS
        .iter()
        .find_map(|sign| text.strip_suffix(sign))
        .or_else(|| {
            CODES.iter().find_map(|code| {
                text.strip_suffix(code)
                    .filter(|rest| rest.ends_with(char::is_whitespace))
            })
        })
        .map(str::trim_end)
}

fn lone_mark_is_decimal(text: &str, at: usize, is_document_decimal_mark: bool) -> bool {
    let digits_after = text.len() - at - 1;
    digits_after != 3 || text[..at] == *"0" || is_document_decimal_mark
}

fn digits(text: &str, decimal_comma: bool) -> Option<Decimal> {
    if text.is_empty()
        || !text.starts_with(|c: char| c.is_ascii_digit())
        || !text.ends_with(|c: char| c.is_ascii_digit())
        || !text.chars().all(|c| {
            c.is_ascii_digit() || matches!(c, ',' | '.' | '\'') || GROUP_SPACES.contains(&c)
        })
    {
        return None;
    }
    let last_comma = text.rfind(',');
    let last_dot = text.rfind('.');
    let commas = text.matches(',').count();
    let dots = text.matches('.').count();
    let decimal_at = match (last_comma, last_dot) {
        (Some(comma), Some(dot)) => {
            let (at, count) = if comma > dot {
                (comma, commas)
            } else {
                (dot, dots)
            };
            (count == 1).then_some(Some(at))?
        }
        (Some(at), None) | (None, Some(at)) => {
            let mark_is_comma = last_comma.is_some();
            let count = if mark_is_comma { commas } else { dots };
            let decimal = lone_mark_is_decimal(text, at, mark_is_comma == decimal_comma);
            (count == 1 && decimal).then_some(at)
        }
        (None, None) => None,
    };
    let (whole, fraction) = match decimal_at {
        Some(at) => (&text[..at], &text[at + 1..]),
        None => (text, ""),
    };
    if !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let groups: Vec<&str> = whole
        .split(|c: char| matches!(c, ',' | '.' | '\'') || GROUP_SPACES.contains(&c))
        .collect();
    let grouped = groups.len() > 1;
    let marks: Vec<char> = whole.chars().filter(|c| !c.is_ascii_digit()).collect();
    if grouped
        && (marks.iter().any(|&mark| mark != marks[0])
            || !(1..=3).contains(&groups[0].len())
            || groups[1..].iter().any(|group| group.len() != 3))
    {
        return None;
    }
    let digits: String = groups.concat() + fraction;
    let digits = digits.trim_start_matches('0');
    if digits.len() > MAX_DIGITS {
        return None;
    }
    let mantissa = if digits.is_empty() {
        0
    } else {
        digits.parse().ok()?
    };
    Decimal::new(mantissa, fraction.len() as u32)
}

pub(super) fn writes_decimal_comma<'a>(texts: impl Iterator<Item = &'a str>) -> bool {
    let mut votes = 0i64;
    for text in texts {
        let bytes = text.as_bytes();
        for (at, &mark) in bytes.iter().enumerate() {
            if !matches!(mark, b',' | b'.')
                || !at
                    .checked_sub(1)
                    .is_some_and(|before| bytes[before].is_ascii_digit())
            {
                continue;
            }
            let after = bytes[at + 1..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            let next = bytes.get(at + 1 + after);
            let closed = next.is_none_or(|b| !b.is_ascii_digit() && !matches!(b, b',' | b'.'))
                || next.is_some_and(|&b| (b == b',' || b == b'.') && b == mark);
            if !closed || after == 0 {
                continue;
            }
            let other = if mark == b',' { b'.' } else { b',' };
            let earlier_other = bytes[..at]
                .iter()
                .rev()
                .take_while(|b| b.is_ascii_digit() || **b == other)
                .any(|&b| b == other);
            let decimal = match after {
                3 => earlier_other,
                1 | 2 => next.is_none_or(|&b| b != mark),
                _ => false,
            };
            if decimal {
                votes += if mark == b',' { 1 } else { -1 };
            }
        }
    }
    votes > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(text: &str) -> Option<String> {
        parse_number(text, false, false).map(|n| n.to_string())
    }

    #[test]
    fn numbers_are_read_exactly() {
        for (text, want) in [
            ("1,296.00", "1296"),
            ("$1,296.00", "1296"),
            ("US$ 1,296.50", "1296.5"),
            ("(450.00)", "-450"),
            ("-$12.5", "-12.5"),
            ("\u{2212}3", "-3"),
            ("1,234,567.891", "1234567.891"),
            ("1.234,56", "1234.56"),
            ("1 234 567,89", "1234567.89"),
            ("1'234.50", "1234.5"),
            ("1,296.00 USD", "1296"),
            ("EUR 12,50", "12.5"),
            ("8%", "8"),
            ("4.5 million", "4500000"),
            ("24 months", "24"),
            ("0.125", "0.125"),
            ("0", "0"),
            ("1,234", "1234"),
            ("12.000", "12"),
            ("1,2345", "1.2345"),
        ] {
            assert_eq!(number(text).as_deref(), Some(want), "{text}");
        }
        for text in [
            "",
            "12a",
            "1,23,4",
            "1.2.3",
            "1,234.5,6",
            "$",
            "abc",
            "1 2",
            "--1",
            "(-1)",
            "12 34 56 apples",
        ] {
            assert_eq!(number(text), None, "{text}");
        }
        assert_eq!(
            parse_number("1.234", true, false)
                .map(|n| n.to_string())
                .as_deref(),
            Some("1234")
        );
        assert_eq!(
            parse_number("1,234", true, false)
                .map(|n| n.to_string())
                .as_deref(),
            Some("1.234")
        );
        assert_eq!(parse_number("$24 months", false, true), None);
        assert_eq!(parse_number("12%", false, true), None);
    }

    #[test]
    fn decimal_arithmetic_is_exact() {
        let d = |text: &str| parse_number(text, false, false).unwrap();
        assert_eq!(d("0.1").checked_add(d("0.2")).unwrap(), d("0.3"));
        assert_eq!(d("2").checked_mul(d("19.99")).unwrap(), d("39.98"));
        assert!(
            d("3")
                .checked_mul(d("0.3333"))
                .unwrap()
                .rounds_to(d("1.00"))
        );
        assert!(
            !d("3")
                .checked_mul(d("0.3333"))
                .unwrap()
                .rounds_to(d("1.0000"))
        );
        assert!(d("2.345").rounds_to(d("2.35")));
        assert!(!d("2.344").rounds_to(d("2.35")));
        assert_eq!(d("1296.50").to_string(), "1296.5");
        assert_eq!(d("0.05").to_string(), "0.05");
        assert_eq!(d("-0.5").to_string(), "-0.5");
    }

    #[test]
    fn dates_are_read_when_their_order_is_clear() {
        for (text, want) in [
            ("2024-03-05", Some("2024-03-05")),
            ("March 5, 2024", Some("2024-03-05")),
            ("5 March 2024", Some("2024-03-05")),
            ("the 5th day of March, 2024", Some("2024-03-05")),
            ("25/03/2024", Some("2024-03-25")),
            ("03/25/2024", Some("2024-03-25")),
            ("05.05.2024", Some("2024-05-05")),
            ("2024/3/5", Some("2024-03-05")),
            ("03/05/2024", None),
            ("2024-02-30", None),
            ("March 2024", None),
            ("due March 5, 2024", None),
        ] {
            assert_eq!(parse_date(text).as_deref(), want, "{text}");
        }
    }

    #[test]
    fn the_document_votes_for_its_decimal_mark() {
        assert!(writes_decimal_comma(
            ["Total 1.234,56 EUR", "Tax 12,50"].into_iter()
        ));
        assert!(!writes_decimal_comma(
            ["Total 1,234.56", "Tax 12.50"].into_iter()
        ));
        assert!(!writes_decimal_comma(
            ["Qty 1,234", "Section 4.2"].into_iter()
        ));
        assert!(!writes_decimal_comma(["1,234 and 5,678"].into_iter()));
    }
}
