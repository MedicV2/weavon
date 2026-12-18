//! Cold pipe-table, HTML-block, and trailing-attribute scanners split out of `weavon-commonmark`.

use weavon_ast::Text;
use weavon_core::shared::text_from;

use crate::attrs;
use crate::sourcepos::{Anchor, CellPos, Point};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Center,
    Default,
}

#[derive(Default)]
pub struct ParsedCell {
    pub text: Text,
    pub offset: usize,
    pub escapes: Vec<usize>,
}

/// Splits `{...}` attributes from the end of a heading.
pub fn trailing_attributes(
    content: &str,
    unescape: fn(&[u8]) -> String,
) -> (&str, Option<attrs::Pairs>) {
    let trimmed = content.trim_end_matches([' ', '\t']);
    if !trimmed.ends_with('}') {
        return (content, None);
    }
    let mut search = trimmed.len();
    while let Some(open) = trimmed.get(..search).and_then(|t| t.rfind('{')) {
        // Attributes directly after a word belong to the word, not to the heading.
        let separated = open == 0
            || trimmed
                .get(..open)
                .is_some_and(|t| t.ends_with([' ', '\t']));
        if separated
            && let Some((end, pairs)) = attrs::parse_attributes(trimmed, open, unescape)
            && end == trimmed.len()
        {
            return (trimmed.get(..open).unwrap_or(""), Some(pairs));
        }
        search = open;
    }
    (content, None)
}

// CommonMark 0.31.2 section 4.6 type-6 HTML block tags, grouped by role.
const BLOCK_TAGS: &[&str] = &[
    // Document and sectioning
    "html",
    "head",
    "title",
    "base",
    "link",
    "body",
    "main",
    "header",
    "footer",
    "nav",
    "section",
    "article",
    "aside",
    "address",
    "search",
    "div",
    "p",
    "hr",
    "blockquote",
    "figure",
    "figcaption",
    "details",
    "summary",
    "dialog",
    // Headings
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    // Lists
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "menu",
    "menuitem",
    // Tables
    "table",
    "caption",
    "colgroup",
    "col",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    // Forms and media
    "form",
    "fieldset",
    "legend",
    "optgroup",
    "option",
    "iframe",
    "param",
    "track",
    // Legacy HTML4 block tags
    "basefont",
    "center",
    "dir",
    "frame",
    "frameset",
    "noframes",
];

pub fn html_block_start(
    rest: &str,
    scan_open_tag: fn(&[u8], usize) -> Option<usize>,
    scan_closing_tag: fn(&[u8], usize) -> Option<usize>,
) -> Option<u8> {
    let lower: String = rest
        .chars()
        .take(16)
        .collect::<String>()
        .to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for tag in ["script", "pre", "textarea", "style"] {
        if let Some(after) = lower.strip_prefix('<').and_then(|r| r.strip_prefix(tag))
            && matches!(after.as_bytes().first(), None | Some(b' ' | b'\t' | b'>'))
        {
            return Some(1);
        }
    }
    if lower.starts_with("<!--") {
        return Some(2);
    }
    if lower.starts_with("<?") {
        return Some(3);
    }
    if lower.starts_with("<!") && bytes.get(2).is_some_and(u8::is_ascii_alphabetic) {
        return Some(4);
    }
    if rest.starts_with("<![CDATA[") {
        return Some(5);
    }
    let name_start = if lower.starts_with("</") { 2 } else { 1 };
    let name_len = bytes.get(name_start..).map_or(0, |r| {
        r.iter().take_while(|b| b.is_ascii_alphanumeric()).count()
    });
    let name = lower.get(name_start..name_start + name_len).unwrap_or("");
    if weavon_ast::is_name!(name, in BLOCK_TAGS) {
        let after = bytes.get(name_start + name_len..).unwrap_or(&[]);
        if matches!(after.first(), None | Some(b' ' | b'\t' | b'>')) || after.starts_with(b"/>") {
            return Some(6);
        }
    }
    let b = rest.as_bytes();
    let end = scan_open_tag(b, 0).or_else(|| scan_closing_tag(b, 0))?;
    if b.get(end..)
        .is_some_and(|r| r.iter().all(|&c| c == b' ' || c == b'\t'))
    {
        return Some(7);
    }
    None
}

pub fn html_block_ends(kind: u8, line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    match kind {
        1 => ["</script>", "</pre>", "</textarea>", "</style>"]
            .iter()
            .any(|t| lower.contains(t)),
        2 => line.contains("-->"),
        3 => line.contains("?>"),
        4 => line.contains('>'),
        5 => line.contains("]]>"),
        _ => false,
    }
}

pub fn parse_dividers(line: &str) -> Option<Vec<Align>> {
    let trimmed = line.trim_matches([' ', '\t']);
    let has_lead = trimmed.starts_with('|');
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let has_trail = inner.ends_with('|') && !inner.is_empty();
    let inner = if has_trail {
        inner.get(..inner.len() - 1).unwrap_or("")
    } else {
        inner
    };
    let mut aligns = Vec::new();
    for part in inner.split('|') {
        let p = part.trim_matches([' ', '\t']);
        let left = p.starts_with(':');
        let right = p.ends_with(':') && p.len() > 1;
        let dashes = p.trim_start_matches(':').trim_end_matches(':');
        if dashes.is_empty() || !dashes.bytes().all(|b| b == b'-') {
            return None;
        }
        if p.len() > dashes.len() + usize::from(left) + usize::from(right) {
            return None;
        }
        aligns.push(match (left, right) {
            (true, true) => Align::Center,
            (true, false) => Align::Left,
            (false, true) => Align::Right,
            (false, false) => Align::Default,
        });
    }
    if !has_lead && !has_trail && aligns.len() < 2 {
        return None;
    }
    Some(aligns)
}

pub fn cell_positions(line: &str, cells: &mut [ParsedCell], mut point: Point) -> Vec<CellPos> {
    let mut previous = 0;
    cells
        .iter_mut()
        .map(|cell| {
            for ch in line.get(previous..cell.offset).unwrap_or("").chars() {
                point.col += if ch == '\t' {
                    4 - (point.col - 1) % 4
                } else {
                    1
                };
            }
            previous = cell.offset;
            CellPos {
                anchor: Anchor { offset: 0, point },
                escapes: std::mem::take(&mut cell.escapes),
            }
        })
        .collect()
}

/// Splits a table row into cells. A `\|` stays in the cell as `|`.
pub fn parse_cells(line: &str, sourcepos: bool) -> Option<Vec<ParsedCell>> {
    let trimmed = line.trim_matches([' ', '\t']);
    if trimmed == "|" {
        return None;
    }
    let leading = line.len() - line.trim_start_matches([' ', '\t']).len();
    let bytes = trimmed.as_bytes();
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut escapes = Vec::new();
    let mut pipes = 0;
    let mut i = 0;
    let mut start = 0;
    if bytes.first() == Some(&b'|') {
        pipes += 1;
        i = 1;
        start = 1;
    }
    let mut seg_start = start;
    let mut ended_with_pipe = false;
    while i < bytes.len() {
        ended_with_pipe = false;
        match bytes.get(i) {
            Some(b'\\') if bytes.get(i + 1) == Some(&b'|') => {
                current.push_str(trimmed.get(seg_start..i).unwrap_or(""));
                if sourcepos {
                    escapes.push(current.len());
                }
                current.push('|');
                i += 2;
                seg_start = i;
            }
            Some(b'|') => {
                if current.is_empty() {
                    let seg = trimmed.get(seg_start..i).unwrap_or("");
                    cells.push(make_cell(
                        seg,
                        leading + start,
                        std::mem::take(&mut escapes),
                    ));
                } else {
                    current.push_str(trimmed.get(seg_start..i).unwrap_or(""));
                    cells.push(make_cell(
                        &current,
                        leading + start,
                        std::mem::take(&mut escapes),
                    ));
                    current.clear();
                }
                start = i + 1;
                pipes += 1;
                i += 1;
                seg_start = i;
                ended_with_pipe = true;
            }
            _ => i += 1,
        }
    }
    if !ended_with_pipe {
        let tail = trimmed.get(seg_start..).unwrap_or("");
        if current.is_empty() {
            cells.push(make_cell(tail, leading + start, escapes));
        } else {
            current.push_str(tail);
            cells.push(make_cell(&current, leading + start, escapes));
        }
    }
    if pipes == 0 {
        return None;
    }
    Some(cells)
}

fn make_cell(text: &str, offset: usize, mut escapes: Vec<usize>) -> ParsedCell {
    let body = text.trim_start_matches([' ', '\t']);
    let leading = text.len() - body.len();
    for at in &mut escapes {
        *at -= leading;
    }
    ParsedCell {
        escapes,
        text: text_from(body.trim_end_matches([' ', '\t'])),
        offset: offset + leading,
    }
}
