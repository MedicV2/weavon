use super::*;

/// Returns the index after the spaces and tabs at `at`.
pub(super) fn skip_spaces(chars: &[char], mut at: usize) -> usize {
    while matches!(chars.get(at), Some(' ' | '\t')) {
        at += 1;
    }
    at
}

/// Returns the end of a number argument of a TeX command at `at`: an
/// optional `-`, then ASCII digits with an optional `.` and digits, or a `.`
/// and digits. The digits are a whole word: a letter or a digit that is not
/// ASCII after them fails the number. A `.` that no word follows ends the
/// number before it.
pub(super) fn number_end(chars: &[char], start: usize) -> Option<usize> {
    let word_end = |from: usize| {
        let mut at = from;
        while chars.get(at).is_some_and(|&c| is_haskell_alphanum(c)) {
            at += 1;
        }
        at
    };
    let digits = |from: usize| {
        let end = word_end(from);
        let all_digits = chars
            .get(from..end)
            .is_some_and(|word| word.iter().all(char::is_ascii_digit));
        (end > from && all_digits).then_some(end)
    };
    let mut at = start;
    if chars.get(at) == Some(&'-') {
        at += 1;
    }
    if chars.get(at) == Some(&'.') {
        return digits(at + 1);
    }
    let end = digits(at)?;
    if chars.get(end) != Some(&'.') || word_end(end + 1) == end + 1 {
        return Some(end);
    }
    digits(end + 1)
}

/// For each index of the text, the index of the first `}` at or after it.
pub(super) fn next_closes(chars: &[char]) -> Vec<Option<usize>> {
    let mut closes = vec![None; chars.len()];
    let mut next = None;
    for (at, c) in chars.iter().enumerate().rev() {
        if *c == '}' {
            next = Some(at);
        }
        count_tex_step();
        if let Some(slot) = closes.get_mut(at) {
            *slot = next;
        }
    }
    closes
}

/// Returns, for each `{` of the text, the index of the `}` that closes it.
/// A backslash escapes the next character.
pub(super) fn brace_ends(chars: &[char]) -> Vec<Option<usize>> {
    let mut ends = vec![None; chars.len()];
    let mut open: Vec<usize> = Vec::new();
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        match c {
            '\\' => at += 1,
            '{' => open.push(at),
            '}' => {
                if let Some(start) = open.pop()
                    && let Some(slot) = ends.get_mut(start)
                {
                    *slot = Some(at);
                }
            }
            _ => {}
        }
        at += 1;
    }
    ends
}

/// Whether the newline at `at` starts a blank line: only spaces and tabs
/// follow it before the next line break.
pub(super) fn starts_blank_line(chars: &[char], at: usize) -> bool {
    let mut next = at + 1;
    while chars.get(next).is_some_and(|c| matches!(c, ' ' | '\t')) {
        next += 1;
    }
    matches!(chars.get(next), Some('\n' | '\r'))
}

/// For each index of the text, the number of blank lines before it. A brace
/// group of math with a blank line fails, also when a backslash comes before
/// the newline.
pub(super) fn blank_lines(chars: &[char]) -> Vec<usize> {
    let mut lines = Vec::with_capacity(chars.len() + 1);
    let mut count = 0;
    for (at, c) in chars.iter().enumerate() {
        lines.push(count);
        if *c == '\n' && chars.get(skip_spaces(chars, at + 1)) == Some(&'\n') {
            count += 1;
        }
    }
    lines.push(count);
    lines
}

pub(super) fn count_tex_step() {
    #[cfg(test)]
    TEX_STEPS.with(|steps| steps.set(steps.get() + 1));
}

/// Reads a whole attribute value as an integer, as Pandoc does for `start`,
/// `rowspan` and `colspan`. The oracle accepts white space around the value,
/// parentheses, a minus sign before the digits (also after white space),
/// decimal digits and the prefixes `0x` and `0o`. A value outside 64 bits
/// wraps. Each other value, also one with a plus sign, gives `None`.
pub fn read_integer(text: &str) -> Option<i64> {
    let mut chars = text.chars().peekable();
    let skip_space = |chars: &mut std::iter::Peekable<std::str::Chars<'_>>| {
        while chars.next_if(|c| is_haskell_space(*c)).is_some() {}
    };
    let mut open = 0usize;
    skip_space(&mut chars);
    while chars.next_if_eq(&'(').is_some() {
        open += 1;
        skip_space(&mut chars);
    }
    let negative = chars.next_if_eq(&'-').is_some();
    if negative {
        skip_space(&mut chars);
    }
    let mut radix = 10;
    let mut value: i64 = 0;
    let mut digits = 0usize;
    if chars.next_if_eq(&'0').is_some() {
        digits = 1;
        if let Some(prefix) = chars.next_if(|c| matches!(c, 'x' | 'X' | 'o' | 'O')) {
            radix = if matches!(prefix, 'x' | 'X') { 16 } else { 8 };
            digits = 0;
        }
    }
    while let Some(digit) = chars.peek().and_then(|c| c.to_digit(radix)) {
        chars.next();
        digits += 1;
        value = value
            .wrapping_mul(i64::from(radix))
            .wrapping_add(i64::from(digit));
    }
    if digits == 0 {
        return None;
    }
    skip_space(&mut chars);
    while open > 0 && chars.next_if_eq(&')').is_some() {
        open -= 1;
        skip_space(&mut chars);
    }
    (open == 0 && chars.next().is_none()).then(|| {
        if negative {
            value.wrapping_neg()
        } else {
            value
        }
    })
}

/// Reads a whole value as a decimal number, as the oracle reads a width in
/// percent: white space around it, an optional minus sign, digits, an
/// optional fraction with digits on both sides of the point, and an optional
/// exponent.
pub fn read_decimal(text: &str) -> Option<f64> {
    let text = text.trim_matches(is_haskell_space);
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let mantissa_end = unsigned.find(['e', 'E']).unwrap_or(unsigned.len());
    let (mantissa, exponent) = unsigned.split_at(mantissa_end);
    let digits = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
    let mantissa_ok = match mantissa.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(mantissa),
    };
    let exponent_ok = exponent.is_empty() || {
        let rest = exponent.at(1..);
        digits(rest.strip_prefix(['+', '-']).unwrap_or(rest))
    };
    if !(mantissa_ok && exponent_ok) {
        return None;
    }
    text.parse::<f64>().ok()
}
