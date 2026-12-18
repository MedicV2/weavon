use super::*;
use weavon_ast::slicing::SliceExt as _;

/// Lookup table of bytes that may start a literal token in `same_line_tokens_stay_on_line`.
const SAME_LINE_TOKEN_STOP: [u8; 256] = {
    let mut t = [0u8; 256];
    let bytes = b"`$\\<]{";
    let mut i = 0;
    while i < bytes.len() {
        t[bytes[i] as usize] = 1;
        i += 1;
    }
    t
};

/// Conservative same-line check for `TokenIndex::reach`: returns `true` only
/// when every literal token starting on `t` is proven to close on `t` itself
/// (or not open a token at all), so `reach` can return `j` without populating
/// `TokenIndex`. Returns `false` for any multi-line or non-trivial construct.
pub(super) fn same_line_tokens_stay_on_line(t: &str, rules: TokenRules) -> bool {
    let bytes = t.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        while i + 4 <= len
            && (SAME_LINE_TOKEN_STOP[usize::from(bytes[i])]
                | SAME_LINE_TOKEN_STOP[usize::from(bytes[i + 1])]
                | SAME_LINE_TOKEN_STOP[usize::from(bytes[i + 2])]
                | SAME_LINE_TOKEN_STOP[usize::from(bytes[i + 3])])
                == 0
        {
            i += 4;
        }
        while i < len && SAME_LINE_TOKEN_STOP[usize::from(bytes[i])] == 0 {
            i += 1;
        }
        if i >= len {
            break;
        }
        let next = match bytes[i] {
            b'\\' => escape_stays(t, i, rules),
            b'`' => code_span_stays(bytes, i, rules),
            b'$' => dollar_math_stays(bytes, i, rules),
            b'<' => html_stays(t, i, rules),
            b']' => bracket_stays(bytes, i, rules),
            b'{' => {
                if !rules.attributes || i == 0 || !matches!(bytes[i - 1], b']' | b')' | b'`') {
                    Some(i + 1)
                } else {
                    None
                }
            }
            _ => Some(i + 1),
        };
        let Some(next) = next else {
            return false;
        };
        i = next;
    }
    true
}

#[inline(always)]
fn escape_stays(t: &str, i: usize, rules: TokenRules) -> Option<usize> {
    let bytes = t.as_bytes();
    if rules.raw_tex && t.get(i..).is_some_and(|r| r.starts_with("\\begin{")) {
        return None;
    }
    if (rules.double_backslash_math
        && bytes.get(i + 1) == Some(&b'\\')
        && matches!(bytes.get(i + 2), Some(b'(' | b'[')))
        || (rules.single_backslash_math && matches!(bytes.get(i + 1), Some(b'(' | b'[')))
    {
        return None;
    }
    Some(i + 2)
}

#[inline(always)]
fn code_span_stays(bytes: &[u8], i: usize, rules: TokenRules) -> Option<usize> {
    let len = bytes.len();
    let mut n = 1usize;
    while i + n < len && bytes[i + n] == b'`' {
        n += 1;
    }
    let mut k = i + n;
    let mut closed = None;
    while k < len {
        if bytes[k] == b'`' {
            let start = k;
            while k < len && bytes[k] == b'`' {
                k += 1;
            }
            if k - start == n {
                closed = Some(k);
                break;
            }
        } else {
            k += 1;
        }
    }
    let end = closed?;
    if rules.attributes && bytes.get(end) == Some(&b'{') {
        return None;
    }
    Some(end)
}

#[inline(always)]
fn dollar_math_stays(bytes: &[u8], i: usize, rules: TokenRules) -> Option<usize> {
    let len = bytes.len();
    if !rules.math {
        return Some(i + 1);
    }
    if bytes.get(i + 1) == Some(&b'$') {
        return None;
    }
    if bytes.get(i + 1).is_none_or(|c| matches!(c, b' ' | b'\t')) {
        return Some(i + 1);
    }
    let mut k = i + 1;
    let mut slashes = 0usize;
    let mut found = None;
    while k < len {
        let c = bytes[k];
        if c == b'$' && slashes.is_multiple_of(2) {
            found = Some(k);
            break;
        }
        slashes = if c == b'\\' { slashes + 1 } else { 0 };
        k += 1;
    }
    let end = found?;
    if end > i + 1
        && !matches!(bytes[end - 1], b' ' | b'\t')
        && !bytes.get(end + 1).is_some_and(u8::is_ascii_digit)
    {
        Some(end + 1)
    } else {
        Some(i + 1)
    }
}

#[inline(always)]
fn html_stays(t: &str, i: usize, rules: TokenRules) -> Option<usize> {
    let bytes = t.as_bytes();
    let len = bytes.len();
    if !rules.raw_html {
        return Some(i + 1);
    }
    if starts_comment_or_pi(t.get(i..).unwrap_or("")) {
        return None;
    }
    let mut p = i + 1;
    if bytes.get(p) == Some(&b'/') {
        p += 1;
    }
    let Some(&first) = bytes.get(p) else {
        return Some(i + 1);
    };
    if first >= 128 {
        return None;
    }
    if !first.is_ascii_alphabetic() {
        return Some(i + 1);
    }
    let mut name_end = p + 1;
    while name_end < len {
        let c = bytes[name_end];
        if c >= 128 {
            return None;
        }
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b':' | b'_') {
            name_end += 1;
        } else {
            break;
        }
    }
    if bytes.copy_at(name_end - 1) == b':'
        || !matches!(bytes.get(name_end), None | Some(b' ' | b'>' | b'/' | b'\n'))
    {
        return Some(i + 1);
    }
    None
}

#[inline(always)]
fn bracket_stays(bytes: &[u8], i: usize, rules: TokenRules) -> Option<usize> {
    let len = bytes.len();
    if bytes.get(i + 1) != Some(&b'(') {
        return Some(i + 1);
    }
    let mut p = i + 2;
    while p < len && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if p >= len {
        return None;
    }
    if bytes[p] == b'<' {
        p += 1;
        while p < len && bytes[p] != b'>' {
            p += 1;
        }
        if p >= len {
            return None;
        }
        p += 1;
    } else {
        let mut depth = 0usize;
        while p < len {
            match bytes[p] {
                b'\\' => {
                    p += 2;
                    if p > len {
                        return None;
                    }
                }
                b'(' => {
                    depth += 1;
                    p += 1;
                }
                b')' if depth == 0 => break,
                b')' => {
                    depth -= 1;
                    p += 1;
                }
                b' ' => {
                    while p < len && bytes[p].is_ascii_whitespace() {
                        p += 1;
                    }
                    if p >= len {
                        return None;
                    }
                    if matches!(bytes[p], b'"' | b'\'' | b')') {
                        break;
                    }
                }
                _ => p += 1,
            }
        }
        if p >= len || depth != 0 {
            return None;
        }
    }
    while p < len && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if let Some(&q @ (b'"' | b'\'')) = bytes.get(p) {
        let mut k = p + 1;
        let mut slashes = 0usize;
        let mut close_paren = None;
        while k < len {
            let c = bytes[k];
            if matches!(c, b'(' | b')') {
                return None;
            }
            if c == q && slashes.is_multiple_of(2) {
                let mut after = k + 1;
                while after < len && bytes[after].is_ascii_whitespace() {
                    after += 1;
                }
                if bytes.get(after) == Some(&b')') {
                    close_paren = Some(after);
                    break;
                }
            }
            slashes = if c == b'\\' { slashes + 1 } else { 0 };
            k += 1;
        }
        p = close_paren?;
    }
    if bytes.get(p) != Some(&b')') {
        return None;
    }
    let end = p + 1;
    if rules.attributes && bytes.get(end) == Some(&b'{') {
        return None;
    }
    Some(end)
}
