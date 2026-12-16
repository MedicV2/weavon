use std::collections::BTreeMap;
use std::ops::Range;

use super::{EntityKind, Found, Scan, digits_end, is_space, spaces_end};
use crate::error::IndexError;

const SIGNS: [(&str, &str); 10] = [
    ("US$", "usd"),
    ("HK$", "hkd"),
    ("C$", "cad"),
    ("A$", "aud"),
    ("S$", "sgd"),
    ("$", "usd"),
    ("\u{20AC}", "eur"),
    ("\u{A3}", "gbp"),
    ("\u{A5}", "jpy"),
    ("\u{20B9}", "inr"),
];
const CODES: [&str; 19] = [
    "AUD", "BRL", "CAD", "CHF", "CNY", "DKK", "EUR", "GBP", "HKD", "INR", "JPY", "KRW", "MXN",
    "NOK", "NZD", "SEK", "SGD", "USD", "ZAR",
];
const SCALES: [(&str, usize); 4] = [
    ("thousand", 3),
    ("million", 6),
    ("billion", 9),
    ("trillion", 12),
];

struct Number {
    negative: bool,
    whole: String,
    fraction: String,
    span: Range<usize>,
}

pub(super) fn amounts(scan: &Scan<'_>, found: &mut Found<'_>) -> Result<(), IndexError> {
    let mut taken: BTreeMap<usize, usize> = BTreeMap::new();
    let mut push = |span: Range<usize>, code: &str, number: &Number, scale: usize| {
        if taken
            .range(..span.end)
            .next_back()
            .is_some_and(|(_, &end)| end > span.start)
        {
            return Ok(());
        }
        taken.insert(span.start, span.end);
        found.push(scan.entity(
            EntityKind::Amount,
            format!("{code} {}", value(number, scale)),
            span,
        ))
    };
    for (sign, code) in SIGNS {
        for (start, _) in scan.text.match_indices(sign) {
            if !scan.boundary_before(start) {
                continue;
            }
            let at = start + sign.len();
            let at = if scan.text[at..].starts_with(' ') {
                at + 1
            } else {
                at
            };
            let Some(mut number) = number_at(scan, at) else {
                continue;
            };
            let start = match minus_before(scan, start) {
                Some(_) if number.negative => continue,
                Some(minus) => {
                    number.negative = true;
                    minus
                }
                None => start,
            };
            let (scale, end) = scale_after(scan, number.span.end);
            push(start..end, code, &number, scale)?;
        }
    }
    for code in CODES {
        for (start, _) in scan.text.match_indices(code) {
            if !scan.boundary_before(start) || !scan.boundary_after(start + code.len()) {
                continue;
            }
            let lower = code.to_ascii_lowercase();
            let at = spaces_end(scan.text, start + code.len());
            if at > start + code.len()
                && let Some(number) = number_at(scan, at)
            {
                let (scale, end) = scale_after(scan, number.span.end);
                push(start..end, &lower, &number, scale)?;
            } else if let Some((number, scale)) = number_before(scan, start) {
                push(
                    number.span.start..start + code.len(),
                    &lower,
                    &number,
                    scale,
                )?;
            }
        }
    }
    Ok(())
}

fn minus_before(scan: &Scan<'_>, at: usize) -> Option<usize> {
    let minus = at.checked_sub(1)?;
    (scan.text[..at].ends_with('-') && scan.boundary_before(minus)).then_some(minus)
}

fn number_at(scan: &Scan<'_>, at: usize) -> Option<Number> {
    let text = scan.text;
    let negative = text[at..].starts_with('-');
    let digits = at + usize::from(negative);
    let first = digits_end(text, digits);
    let mut whole = text[digits..first].to_owned();
    let mut end = first;
    while first > digits && text[end..].starts_with(',') && first - digits <= 3 {
        let group = digits_end(text, end + 1);
        if group - end - 1 != 3 {
            break;
        }
        whole.push_str(&text[end + 1..group]);
        end = group;
    }
    let mut fraction = String::new();
    if text[end..].starts_with('.') {
        let fraction_end = digits_end(text, end + 1);
        if fraction_end > end + 1 {
            fraction.push_str(&text[end + 1..fraction_end]);
            end = fraction_end;
        }
    }
    if end == digits {
        return None;
    }
    let more_groups = text[end..].starts_with(',') && digits_end(text, end + 1) > end + 1;
    if more_groups || !scan.boundary_after(end) {
        return None;
    }
    Some(Number {
        negative,
        whole,
        fraction,
        span: at..end,
    })
}

fn scale_after(scan: &Scan<'_>, end: usize) -> (usize, usize) {
    let at = spaces_end(scan.text, end);
    if at == end {
        return (0, end);
    }
    SCALES
        .iter()
        .find(|(word, _)| {
            scan.lower[at..].starts_with(word) && scan.boundary_after(at + word.len())
        })
        .map_or((0, end), |&(word, power)| (power, at + word.len()))
}

fn number_before(scan: &Scan<'_>, code: usize) -> Option<(Number, usize)> {
    let head = scan.text[..code].trim_end_matches(is_space);
    if head.len() == code {
        return None;
    }
    let (head, scale) = SCALES
        .iter()
        .find_map(|&(word, power)| {
            let rest = scan.lower[..head.len()].strip_suffix(word)?;
            (rest.len() < head.len() && rest.ends_with(' ')).then(|| (rest.trim_end(), power))
        })
        .unwrap_or((head, 0));
    let numeric = head.len()
        - head
            .bytes()
            .rev()
            .take_while(|b| b.is_ascii_digit() || matches!(b, b',' | b'.'))
            .count();
    let mut start = numeric
        + head[numeric..]
            .bytes()
            .take_while(|b| !b.is_ascii_digit())
            .count();
    if head[numeric..start].ends_with('.') {
        start -= 1;
    }
    let start = minus_before(scan, start).unwrap_or(start);
    if !scan.boundary_before(start) {
        return None;
    }
    let number = number_at(scan, start).filter(|number| number.span.end == head.len())?;
    Some((number, scale))
}

fn value(number: &Number, scale: usize) -> String {
    let mut whole = number.whole.clone();
    let mut fraction = number.fraction.clone();
    let moved = scale.min(fraction.len());
    whole.push_str(&fraction[..moved]);
    fraction.drain(..moved);
    whole.extend(std::iter::repeat_n('0', scale - moved));
    let whole = whole.trim_start_matches('0');
    let fraction = fraction.trim_end_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let sign = if number.negative && (whole != "0" || !fraction.is_empty()) {
        "-"
    } else {
        ""
    };
    if fraction.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    }
}
