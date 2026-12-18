use weavon_ast::slicing::SliceExt as _;

#[inline(always)]
fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

#[inline]
pub(super) fn skip_ws(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && is_ws(bytes[pos]) {
        pos += 1;
    }
    pos
}

#[inline]
pub(super) fn parse_ascii_u32(s: &str) -> Option<u32> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 10 {
        return None;
    }
    if bytes.len() > 1 && bytes[0] == b'0' {
        // Leading zeros distinguish `"01"` from `"1"` as string keys.
        return None;
    }
    let mut val = 0u64;
    for &b in bytes {
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        val = val * 10 + u64::from(d);
    }
    u32::try_from(val).ok()
}

#[inline]
pub(super) fn parse_ascii_i64(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 18 {
        return s.parse::<i64>().ok();
    }
    let (neg, digits) = match bytes[0] {
        b'-' => (true, bytes.at(1..)),
        b'+' => (false, bytes.at(1..)),
        _ => (false, bytes),
    };
    if digits.is_empty() {
        return None;
    }
    let mut val = 0i64;
    for &b in digits {
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        val = val * 10 + i64::from(d);
    }
    Some(if neg { -val } else { val })
}

/// Scans an XML start tag's attributes starting at `pos` (just after the tag name).
/// Invokes `on_attr(name, val_start, val_end)` for each attribute.
/// Returns `Some((after_tag_pos, is_self_closing))` on clean attribute syntax without
/// `&` entities or `xmlns` (unless `allow_xmlns`), or `None` to trigger fallback.
pub(super) fn scan_tag_attrs(
    bytes: &[u8],
    mut pos: usize,
    allow_xmlns: bool,
    mut on_attr: impl FnMut(&[u8], usize, usize) -> bool,
) -> Option<(usize, bool)> {
    let len = bytes.len();
    let mut first_key: Option<&[u8]> = None;
    let mut seen_inline: [&[u8]; 8] = [&[]; 8];
    let mut seen_len = 0usize;
    let mut seen_overflow: Vec<&[u8]> = Vec::new();
    loop {
        pos = skip_ws(bytes, pos);
        if pos >= len {
            return None;
        }
        let b = bytes[pos];
        if b == b'>' {
            return Some((pos + 1, false));
        }
        if b == b'/' {
            if pos + 1 < len && bytes[pos + 1] == b'>' {
                return Some((pos + 2, true));
            }
            return None;
        }
        let ks = pos;
        while pos < len {
            let kb = bytes[pos];
            if kb <= b'>' && matches!(kb, b' ' | b'\t' | b'\r' | b'\n' | b'=' | b'/' | b'>' | b'<')
            {
                break;
            }
            pos += 1;
        }
        let ke = pos;
        if ke == ks {
            return None;
        }
        let key = bytes.at(ks..ke);
        if let Some(first) = first_key {
            if key == first
                || (seen_len > 0
                    && (seen_inline.at(..seen_len).contains(&key) || seen_overflow.contains(&key)))
            {
                return None;
            }
            if seen_len < seen_inline.len() {
                seen_inline[seen_len] = key;
                seen_len += 1;
            } else {
                seen_overflow.push(key);
            }
        } else {
            first_key = Some(key);
        }
        if !allow_xmlns
            && key.len() >= 5
            && key[0] == b'x'
            && &key[..5] == b"xmlns"
            && (key.len() == 5 || key[5] == b':')
        {
            return None;
        }
        pos = skip_ws(bytes, pos);
        if pos >= len || bytes[pos] != b'=' {
            return None;
        }
        pos = skip_ws(bytes, pos + 1);
        if pos >= len {
            return None;
        }
        let quote = bytes[pos];
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        pos += 1;
        let vs = pos;
        while pos < len {
            let vb = bytes[pos];
            if vb == quote {
                break;
            }
            if vb == b'&' || vb == b'<' {
                return None;
            }
            pos += 1;
        }
        if pos >= len {
            return None;
        }
        let ve = pos;
        pos += 1;
        if !on_attr(key, vs, ve) {
            return None;
        }
    }
}

type ByteSpan = (usize, usize);

/// Reads a single `w:local` (or unqualified `local`) attribute value span from a start tag.
#[inline]
pub(super) fn scan_single_w_attr(
    bytes: &[u8],
    pos: usize,
    w_key: &[u8],
    plain_key: &[u8],
) -> Option<(usize, bool, Option<ByteSpan>)> {
    let mut qualified: Option<(usize, usize)> = None;
    let mut unqualified: Option<(usize, usize)> = None;
    let (after, empty) = scan_tag_attrs(bytes, pos, false, |key, vs, ve| {
        if key == w_key && qualified.is_none() {
            qualified = Some((vs, ve));
        } else if key == plain_key && unqualified.is_none() {
            unqualified = Some((vs, ve));
        }
        true
    })?;
    Some((after, empty, qualified.or(unqualified)))
}

#[inline]
pub(super) fn read_tag_name(bytes: &[u8], start: usize) -> Option<(&[u8], usize)> {
    let len = bytes.len();
    if start >= len || matches!(bytes[start], b'!' | b'?') {
        return None;
    }
    let mut pos = start;
    while pos < len {
        let b = bytes[pos];
        if b <= b'>' {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>') {
                break;
            }
            if b == b'<' {
                return None;
            }
        }
        pos += 1;
    }
    (pos > start).then(|| (bytes.at(start..pos), pos))
}

#[inline]
pub(super) fn consume_close_tag(bytes: &[u8], pos: usize, expected: &[u8]) -> Option<usize> {
    let end = pos + expected.len();
    if end >= bytes.len() || bytes.at(pos..end) != expected {
        return None;
    }
    let after = skip_ws(bytes, end);
    (after < bytes.len() && bytes[after] == b'>').then_some(after + 1)
}

/// Skips an arbitrary balanced element whose opening tag has already been consumed.
pub(super) fn skip_balanced_element<'a>(
    bytes: &'a [u8],
    mut pos: usize,
    open_name: &'a [u8],
    max_depth: usize,
) -> Option<usize> {
    let limit = max_depth.min(32);
    if limit == 0 {
        return None;
    }
    let mut stack: [&'a [u8]; 32] = [b""; 32];
    stack[0] = open_name;
    let mut depth = 1usize;
    let len = bytes.len();
    while pos < len {
        // Advance to next '<'. Bail out on '&' so malformed entity references fall back.
        while pos < len && bytes[pos] != b'<' {
            if bytes[pos] == b'&' {
                return None;
            }
            pos += 1;
        }
        if pos + 1 >= len {
            return None;
        }
        if bytes[pos + 1] == b'/' {
            let (close_name, after_name) = read_tag_name(bytes, pos + 2)?;
            let after_ws = skip_ws(bytes, after_name);
            if after_ws >= len || bytes[after_ws] != b'>' {
                return None;
            }
            depth -= 1;
            if close_name != stack.copy_at(depth) {
                return None;
            }
            pos = after_ws + 1;
            if depth == 0 {
                return Some(pos);
            }
        } else {
            let (child_name, after_name) = read_tag_name(bytes, pos + 1)?;
            let (after_tag, empty) = scan_tag_attrs(bytes, after_name, false, |_, _, _| true)?;
            pos = after_tag;
            if !empty {
                if depth >= limit {
                    return None;
                }
                stack[depth] = child_name;
                depth += 1;
            }
        }
    }
    None
}
