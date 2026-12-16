use std::ops::Range;

use super::headers::line_at;
use super::word_scan;

pub(super) struct Split {
    pub(super) parts: Vec<Range<usize>>,
    pub(super) closed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delimiter {
    Open,
    Close,
}

fn delimiter(line: &[u8], boundary: &[u8]) -> Option<Delimiter> {
    let rest = line.strip_prefix(b"--")?.strip_prefix(boundary)?;
    let padding = |bytes: &[u8]| bytes.iter().all(|&byte| byte == b' ' || byte == b'\t');
    match rest.strip_prefix(b"--") {
        Some(after) if padding(after) => Some(Delimiter::Close),
        _ if padding(rest) => Some(Delimiter::Open),
        _ => None,
    }
}

fn next_dash_line(body: &[u8], mut from: usize) -> Option<usize> {
    loop {
        let dash = from + word_scan::find(body.get(from..)?, b'-')?;
        if matches!(body[..dash].last(), None | Some(b'\n')) {
            return Some(dash);
        }
        from = dash + 1;
    }
}

/// The line break before a delimiter belongs to the delimiter (RFC 2046
/// section 5.1.1).
pub(super) fn split(body: &[u8], boundary: &[u8], max_parts: usize) -> Option<Split> {
    let mut parts = Vec::new();
    let mut open: Option<usize> = None;
    let mut position = 0;
    while let Some(line_start) = next_dash_line(body, position) {
        let (line, next) = line_at(body, line_start);
        if let Some(kind) = delimiter(line, boundary) {
            if let Some(start) = open {
                let end = body[..line_start]
                    .strip_suffix(b"\n")
                    .map_or(0, |text| text.strip_suffix(b"\r").unwrap_or(text).len());
                parts.push(start..end.max(start));
            }
            if kind == Delimiter::Close || parts.len() > max_parts {
                let closed = kind == Delimiter::Close;
                return Some(Split { parts, closed });
            }
            open = Some(next);
        }
        position = next;
    }
    let start = open?;
    parts.push(start..body.len());
    Some(Split {
        parts,
        closed: false,
    })
}
