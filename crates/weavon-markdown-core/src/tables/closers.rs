use super::*;

/// Scans `bytes` starting at `from` for the end of `<!-- ... -->` (`-->`),
/// returning the exclusive byte index after `-->`.
pub(super) fn find_comment_end_checked(
    bytes: &[u8],
    from: usize,
    parser: &mut dyn CellParser,
) -> Result<Option<usize>, ()> {
    let mut offset = from;
    while offset + 2 < bytes.len() {
        if !parser.can_read() {
            return Err(());
        }
        let end = (offset + 256).min(bytes.len());
        let search_end = (end + 2).min(bytes.len());
        let window = bytes.at(offset..search_end);
        let mut i = 0;
        while i + 2 < window.len() {
            if window.copy_at(i) == b'-' && window[i + 1] == b'-' && window[i + 2] == b'>' {
                crate::step(offset - from + i + 3);
                return Ok(Some(offset + i + 3));
            }
            i += 1;
        }
        offset = end;
    }
    crate::step(bytes.len().saturating_sub(from));
    Ok(None)
}

/// Scans `bytes` starting at `from` for the next unescaped `$$` closing a
/// display-math span, returning the exclusive byte index after `$$`.
pub(super) fn closing_double_dollar(
    bytes: &[u8],
    from: usize,
    parser: &mut dyn CellParser,
) -> Result<Option<usize>, ()> {
    let mut p = from;
    let mut steps = 0usize;
    while p + 1 < bytes.len() {
        if (steps & 255) == 0 && !parser.can_read() {
            return Err(());
        }
        steps += 1;
        crate::step(1);
        match bytes.copy_at(p) {
            b'\\' => {
                p = (p + 2).min(bytes.len());
            }
            b'$' if bytes[p + 1] == b'$' => {
                return Ok((p > from).then_some(p + 2));
            }
            _ => p += 1,
        }
    }
    Ok(None)
}

/// Per-line index built lazily on the first `{` seen inside inline `$...$`
/// math so nested braces and repeated unclosed `$` runs scan in O(N) total.
pub(super) struct InlineDollarCache {
    /// For each unescaped `{` byte offset `p`, stores `(close_rbrace + 1) as u32`
    /// (`0` when unmatched).
    close_brace: Vec<u32>,
    /// Non-`$` byte offsets at brace depth 0 already visited by an earlier scan.
    dead: Vec<bool>,
}

impl InlineDollarCache {
    fn build(line: &str, parser: &mut dyn CellParser) -> Result<Self, ()> {
        let bytes = line.as_bytes();
        let mut close_brace = vec![0u32; bytes.len()];
        let mut stack: Vec<usize> = Vec::new();
        let mut p = 0usize;
        let mut steps = 0usize;
        while p < bytes.len() {
            if (steps & 255) == 0 && !parser.can_read() {
                return Err(());
            }
            steps += 1;
            crate::step(1);
            match bytes[p] {
                b'\\' => {
                    p += 1;
                    if let Some(ch) = line.get(p..).and_then(|s| s.chars().next()) {
                        p += ch.len_utf8();
                    }
                }
                b'%' => {
                    // A TeX comment runs to end-of-line (even inside `{...}`), so any
                    // currently open `{` is unclosed on this single-line pipe-table row;
                    // cells later on the row can still have balanced `{...}` of their own.
                    stack.clear();
                    p += 1;
                }
                b'{' => {
                    stack.push(p);
                    p += 1;
                }
                b'}' => {
                    if let Some(open) = stack.pop() {
                        *close_brace.at_mut(open) = u32::try_from(p + 1).unwrap_or(0);
                    }
                    p += 1;
                }
                _ => p += 1,
            }
        }
        Ok(Self {
            close_brace,
            dead: vec![false; bytes.len()],
        })
    }
}

/// Scans `line` starting at `from` (the byte right after opening `$`) for a
/// matching inline-math closing `$`, matching Pandoc's `tex_math_dollars`
/// rules (no space after opener, no unescaped space before closer, no ASCII
/// digit after closer, balanced `{...}` groups, `%` comments, `\` escapes).
/// Returns the exclusive byte index after the closing `$`.
pub(super) fn closing_inline_dollar(
    line: &str,
    from: usize,
    cache: &mut Option<InlineDollarCache>,
    parser: &mut dyn CellParser,
) -> Result<Option<usize>, ()> {
    let bytes = line.as_bytes();
    let Some(first) = line.get(from..).and_then(|s| s.chars().next()) else {
        return Ok(None);
    };
    if first.is_whitespace() {
        return Ok(None);
    }
    let mut p = from;
    let mut after_escape = false;
    let mut steps = 0usize;
    while p < bytes.len() {
        if (steps & 255) == 0 && !parser.can_read() {
            return Err(());
        }
        steps += 1;
        crate::step(1);
        let b = bytes[p];
        if b != b'$'
            && let Some(c) = cache.as_mut()
        {
            if c.dead.copy_at(p) {
                return Ok(None);
            }
            c.dead[p] = true;
        }
        match b {
            b'\\' => {
                p += 1;
                if let Some(ch) = line.get(p..).and_then(|s| s.chars().next()) {
                    p += ch.len_utf8();
                }
                after_escape = true;
            }
            b'%' => {
                after_escape = false;
                if let Some(rel) = bytes[p + 1..].iter().position(|&ch| ch == b'\n') {
                    p += 1 + rel + 1;
                } else {
                    return Ok(None);
                }
            }
            b'{' => {
                let c = match cache.as_mut() {
                    Some(c) => c,
                    None => cache.insert(InlineDollarCache::build(line, parser)?),
                };
                *c.dead.at_mut(p) = true;
                let next = c.close_brace.copy_at(p) as usize;
                if next == 0 {
                    return Ok(None);
                }
                p = next;
                after_escape = false;
            }
            b'$' => {
                if p == from {
                    return Ok(None);
                }
                let before = line.get(..p).and_then(|s| s.chars().next_back());
                if (!after_escape && before.is_some_and(char::is_whitespace))
                    || bytes.get(p + 1).is_some_and(u8::is_ascii_digit)
                {
                    return Ok(None);
                }
                return Ok(Some(p + 1));
            }
            _ => {
                p += 1;
                after_escape = false;
            }
        }
    }
    Ok(None)
}

/// Scans `bytes` starting at `from` for the closing `\)` / `\]` (`slashes == 1`)
/// or `\\)` / `\\]` (`slashes == 2`), returning the exclusive byte index after it.
pub(super) fn closing_backslash_math(
    bytes: &[u8],
    from: usize,
    slashes: usize,
    close: u8,
    parser: &mut dyn CellParser,
) -> Result<Option<usize>, ()> {
    let mut p = from;
    let mut steps = 0usize;
    while p + slashes < bytes.len() {
        if (steps & 255) == 0 && !parser.can_read() {
            return Err(());
        }
        steps += 1;
        crate::step(1);
        if bytes.copy_at(p) == b'\\' {
            if slashes == 1 {
                if bytes.copy_at(p + 1) == close {
                    return Ok(Some(p + 2));
                }
                p = (p + 2).min(bytes.len());
            } else if bytes.get(p + 1) == Some(&b'\\') && bytes.get(p + 2) == Some(&close) {
                return Ok(Some(p + 3));
            } else {
                p = (p + 2).min(bytes.len());
            }
        } else {
            p += 1;
        }
    }
    Ok(None)
}

/// Scans a byte slice for `needle` in 256-byte chunks with `can_read()` checks.
fn find_byte_checked(
    bytes: &[u8],
    from: usize,
    needle: u8,
    parser: &mut dyn CellParser,
) -> Result<Option<usize>, ()> {
    let mut offset = from;
    while offset < bytes.len() {
        if !parser.can_read() {
            return Err(());
        }
        let end = (offset + 256).min(bytes.len());
        if let Some(rel) = bytes[offset..end].iter().position(|&ch| ch == needle) {
            crate::step(offset - from + rel + 1);
            return Ok(Some(offset + rel));
        }
        offset = end;
    }
    crate::step(bytes.len().saturating_sub(from));
    Ok(None)
}

/// Returns the exclusive byte end of a complete HTML opening or closing tag at
/// `start`, using the same grammar as `html_tag_len` (including single- and
/// double-quoted attribute values that may contain `|` or `>`).
pub(super) fn html_tag_end_checked(
    line: &str,
    start: usize,
    no_more_gt: &mut bool,
    next_gt: &mut usize,
    no_more_dquote: &mut bool,
    no_more_squote: &mut bool,
    parser: &mut dyn CellParser,
) -> Result<Option<usize>, ()> {
    let rest = line.get(start..).unwrap_or("");
    let Some(after_lt) = rest.strip_prefix('<') else {
        return Ok(None);
    };
    let (closing, body) = match after_lt.strip_prefix('/') {
        Some(b) => (true, b),
        None => (false, after_lt),
    };
    let name_end = body
        .char_indices()
        .take_while(|(_, c)| c.is_alphanumeric() || matches!(c, '-' | ':' | '_'))
        .last()
        .map_or(0, |(i, c)| i + c.len_utf8());
    let Some(name) = body.get(..name_end) else {
        return Ok(None);
    };
    if !name.starts_with(char::is_alphabetic)
        || name.ends_with(':')
        || !matches!(
            body.get(name_end..).and_then(|s| s.chars().next()),
            Some(' ' | '>' | '/' | '\n')
        )
    {
        return Ok(None);
    }
    let bytes = line.as_bytes();
    let mut p = start + 1 + usize::from(closing) + name_end;
    if bytes.get(p) == Some(&b'>') {
        return Ok(Some(p + 1));
    }
    // Reject immediately if no closing `>` exists anywhere in the rest of the line,
    // advancing `next_gt` monotonically so repeated unclosed `<tag` scans stay O(N).
    if *next_gt < p {
        match find_gt_checked(bytes.at(p..), parser)? {
            Some(rel) => *next_gt = p + rel,
            None => {
                *no_more_gt = true;
                return Ok(None);
            }
        }
    }
    let mut steps = 0usize;
    loop {
        while let Some(ch) = line.get(p..).and_then(|s| s.chars().next()) {
            if !ch.is_whitespace() {
                break;
            }
            p += ch.len_utf8();
            steps += 1;
            if (steps & 255) == 0 && !parser.can_read() {
                return Err(());
            }
        }
        let Some(ch) = line.get(p..).and_then(|s| s.chars().next()) else {
            return Ok(None);
        };
        if ch == '>' {
            return Ok(Some(p + 1));
        }
        if ch == '/' && bytes.get(p + 1) == Some(&b'>') {
            return Ok(Some(p + 2));
        }
        if !(ch.is_alphabetic() || ch == '_') {
            return Ok(None);
        }
        while let Some(c) = line.get(p..).and_then(|s| s.chars().next()) {
            if !(c.is_alphanumeric() || matches!(c, '-' | ':' | '_' | '.')) {
                break;
            }
            p += c.len_utf8();
            steps += 1;
            crate::step(1);
            if (steps & 255) == 0 && !parser.can_read() {
                return Err(());
            }
        }
        let mut after = p;
        while let Some(c) = line.get(after..).and_then(|s| s.chars().next()) {
            if !c.is_whitespace() {
                break;
            }
            after += c.len_utf8();
        }
        if bytes.get(after) == Some(&b'=') {
            p = after + 1;
            while let Some(c) = line.get(p..).and_then(|s| s.chars().next()) {
                if !c.is_whitespace() {
                    break;
                }
                p += c.len_utf8();
            }
            if let Some(&q @ (b'"' | b'\'')) = bytes.get(p) {
                let no_more_q = if q == b'"' {
                    &mut *no_more_dquote
                } else {
                    &mut *no_more_squote
                };
                if *no_more_q {
                    return Ok(None);
                }
                match find_byte_checked(bytes, p + 1, q, parser)? {
                    Some(close) => p = close + 1,
                    None => {
                        *no_more_q = true;
                        return Ok(None);
                    }
                }
            } else {
                let val_start = p;
                while let Some(c) = line.get(p..).and_then(|s| s.chars().next()) {
                    if c.is_whitespace() || matches!(c, '<' | '>') {
                        break;
                    }
                    p += c.len_utf8();
                    steps += 1;
                    crate::step(1);
                    if (steps & 255) == 0 && !parser.can_read() {
                        return Err(());
                    }
                }
                if p == val_start {
                    return Ok(None);
                }
            }
        }
    }
}

/// Scans `bytes` for the next `>` in bounded chunks, aborting with `Err(())`
/// when `parser.can_read()` expires.
pub(super) fn find_gt_checked(
    bytes: &[u8],
    parser: &mut dyn CellParser,
) -> Result<Option<usize>, ()> {
    let mut offset = 0usize;
    while offset < bytes.len() {
        if !parser.can_read() {
            return Err(());
        }
        let end = (offset + 256).min(bytes.len());
        if let Some(rel) = bytes[offset..end].iter().position(|&ch| ch == b'>') {
            return Ok(Some(offset + rel));
        }
        offset = end;
    }
    Ok(None)
}

/// Finds the start of a run of exactly `run` backticks at or after `from`,
/// aborting with `Err(())` when `parser.can_read()` expires.
pub(super) fn closing_backticks(
    bytes: &[u8],
    from: usize,
    run: usize,
    parser: &mut dyn CellParser,
) -> Result<Option<usize>, ()> {
    let mut index = from;
    while index < bytes.len() {
        if !parser.can_read() {
            return Err(());
        }
        let chunk_end = (index + 256).min(bytes.len());
        let Some(rel) = bytes[index..chunk_end].iter().position(|&ch| ch == b'`') else {
            index = chunk_end;
            continue;
        };
        index += rel;
        let mut length = 1;
        while bytes.get(index + length) == Some(&b'`') {
            length += 1;
            if (length & 255) == 0 && !parser.can_read() {
                return Err(());
            }
        }
        if length == run {
            return Ok(Some(index));
        }
        index += length;
    }
    Ok(None)
}

/// Scans `bytes` in 256-byte chunks for `needle`, aborting with `Err(())` when
/// `parser.can_read()` expires.
pub(super) fn chunked_contains_byte(
    bytes: &[u8],
    needle: u8,
    parser: &mut dyn CellParser,
) -> Result<bool, ()> {
    for chunk in bytes.chunks(256) {
        if !parser.can_read() {
            return Err(());
        }
        if chunk.contains(&needle) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Checks whether `line` contains only ASCII `SPACE` bytes in 256-byte chunks,
/// aborting with `Err(())` when `parser.can_read()` expires.
pub(super) fn chunked_is_blank(line: &str, parser: &mut dyn CellParser) -> Result<bool, ()> {
    for chunk in line.as_bytes().chunks(256) {
        if !parser.can_read() {
            return Err(());
        }
        if chunk
            .iter()
            .any(|&b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Finds the last `<?` in `line` by scanning backwards in 256-byte chunks,
/// returning the slice after `<?` or aborting with `Err(())` when
/// `parser.can_read()` expires.
pub(super) fn chunked_rsplit_once_pi<'a>(
    line: &'a str,
    parser: &mut dyn CellParser,
) -> Result<Option<&'a str>, ()> {
    let bytes = line.as_bytes();
    if bytes.len() <= 256 {
        if bytes.len() < 2 {
            return Ok(None);
        }
        if !parser.can_read() {
            return Err(());
        }
        return Ok(line.rsplit_once("<?").map(|(_, tail)| tail));
    }
    let mut hi = bytes.len();
    while hi >= 2 {
        if !parser.can_read() {
            return Err(());
        }
        let lo = hi.saturating_sub(256);
        let chunk_lo = if lo == 0 {
            0
        } else {
            let mut k = lo;
            while k < hi && !line.is_char_boundary(k) {
                k += 1;
            }
            k
        };
        let chunk_hi = if hi == bytes.len() {
            hi
        } else {
            let mut k = hi;
            while k > chunk_lo && !line.is_char_boundary(k) {
                k -= 1;
            }
            k
        };
        if let Some(sub) = line.get(chunk_lo..chunk_hi)
            && let Some(rel) = sub.rfind("<?")
        {
            return Ok(line.get(chunk_lo + rel + 2..));
        }
        hi = if lo == 0 { 0 } else { lo + 1 };
    }
    Ok(None)
}
