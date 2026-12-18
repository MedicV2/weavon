use weavon_ast::SortCold as _;

use crate::shield::rules;
use crate::shield::stages::Stage;
use crate::shield::{Sink, Site};

use super::{
    VisibleBlock, check_url, decode_entities, hidden_entities, html, lines_with_offsets, mask,
};

use std::collections::{HashMap, HashSet};

pub(crate) fn scan(sink: &mut Sink<'_>, text: &str, base: &Site) {
    let code = code_ranges(text, metadata_end(text).unwrap_or(0));
    for &(start, end) in &code {
        if let Some(code_text) = text.get(start..end) {
            sink.code_text(&base.sub(start, end), code_text);
        }
    }
    let masked = mask(text, &code);
    let mut hidden = Vec::new();
    if let Some(end) = metadata_end(&masked) {
        hidden.push((0, end));
        if let Some(block) = masked.get(..end) {
            sink.hidden_text(rules::MD_HIDDEN, &base.sub(0, end), block);
        }
    }
    definitions(sink, &masked, base, &mut hidden);
    links(sink, &masked, base, &mut hidden);
    let rest = mask(&masked, &hidden);
    match sink.stages.markup_html_css {
        Some(stage) => (stage.document)(sink, &rest, html::Mode::Markdown, base),
        None => without_html_stage(sink, &rest, base),
    }
}

fn without_html_stage(sink: &mut Sink<'_>, rest: &str, base: &Site) {
    let mut block = VisibleBlock::default();
    let mut at = 0;
    while let Some(part) = rest.get(at..).filter(|part| !part.is_empty()) {
        let len = match part.strip_prefix("<!--") {
            Some(body) => {
                let (body, len) = body.find("-->").map_or((body, part.len()), |close| {
                    (body.get(..close).unwrap_or(""), close + "<!---->".len())
                });
                hidden_entities(sink, rules::MD_HIDDEN, &base.sub(at, at + len), body);
                len
            }
            None => {
                if starts_raw_html(part) {
                    sink.missing(Stage::MarkupHtmlCss, base);
                }
                let skip = usize::from(part.starts_with('<'));
                let len = part
                    .get(skip..)
                    .and_then(|after| after.find('<'))
                    .map_or(part.len(), |offset| skip + offset);
                text(sink, base, &mut block, at, part.get(..len).unwrap_or(""));
                len
            }
        };
        at += len;
    }
    block.flush(sink, base);
}

fn starts_raw_html(part: &str) -> bool {
    let bytes = part.as_bytes();
    bytes.first() == Some(&b'<')
        && match bytes.get(1) {
            Some(b'!' | b'?') => true,
            Some(b'/') => bytes.get(2).is_some_and(u8::is_ascii_alphabetic),
            Some(byte) => byte.is_ascii_alphabetic(),
            None => false,
        }
}

pub(super) fn text(
    sink: &mut Sink<'_>,
    base: &Site,
    block: &mut VisibleBlock,
    start: usize,
    raw: &str,
) {
    let decoded = decode_entities(raw);
    if decoded != raw {
        sink.unicode_decoded(&base.sub(start, start + raw.len()), &decoded);
    }
    let mut offset = start;
    for line in raw.split_inclusive('\n') {
        if line.trim().is_empty() {
            block.flush(sink, base);
        } else {
            block.push(offset, offset + line.len(), &decode_entities(line));
        }
        offset += line.len();
    }
}

/// Returns the code blocks and code spans. A backtick or a fence line in
/// the metadata block, which ends at `metadata`, or in an HTML comment does
/// not open code (CommonMark 0.31, clauses 4.5, 4.6 and 6.1).
fn code_ranges(text: &str, metadata: usize) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut fence: Option<(usize, char, usize)> = None;
    let mut outside = Vec::new();
    let mut outside_start = metadata;
    let mut comment = false;
    for (offset, line) in lines_with_offsets(text) {
        let indent = line.len() - line.trim_start_matches(' ').len();
        let content = line.get(indent..).unwrap_or("").trim_end();
        if offset < metadata {
            continue;
        }
        if fence.is_none() {
            if comment {
                comment = !content.contains("-->");
                if !comment {
                    outside_start = offset + line.len();
                }
                continue;
            }
            if indent <= 3
                && let Some(rest) = content.strip_prefix("<!--")
            {
                outside.push((outside_start, offset));
                comment = !rest.contains("-->");
                if !comment {
                    outside_start = offset + line.len();
                }
                continue;
            }
        }
        let marker = content.chars().next().filter(|&c| c == '`' || c == '~');
        let run = marker.map_or(0, |c| content.chars().take_while(|&d| d == c).count());
        match fence {
            Some((start, c, length)) => {
                if marker == Some(c) && run >= length && content.chars().all(|d| d == c) {
                    ranges.push((start, offset + line.len()));
                    outside_start = offset + line.len();
                    fence = None;
                }
            }
            None => {
                let info = content.get(run..).unwrap_or("");
                if let Some(c) = marker
                    && indent <= 3
                    && run >= 3
                    && !(c == '`' && info.contains('`'))
                {
                    outside.push((outside_start, offset));
                    fence = Some((offset, c, run));
                }
            }
        }
    }
    match fence {
        Some((start, _, _)) => ranges.push((start, text.len())),
        None if !comment => outside.push((outside_start, text.len())),
        None => {}
    }
    for (start, end) in outside {
        code_spans(text, start, end, &mut ranges);
    }
    ranges.sort_cold();
    ranges
}

fn code_spans(text: &str, start: usize, end: usize, ranges: &mut Vec<(usize, usize)>) {
    let bytes = text.as_bytes();
    let mut at = start;
    while at < end {
        if bytes
            .get(at..end)
            .is_some_and(|rest| rest.starts_with(b"<!--"))
        {
            at = text
                .get(at + 4..end)
                .and_then(comment_end)
                .map_or(at + 4, |close| at + 4 + close);
            continue;
        }
        if bytes.get(at) != Some(&b'`') {
            at += 1;
            continue;
        }
        let run = bytes
            .get(at..end)
            .map_or(0, |rest| rest.iter().take_while(|&&b| b == b'`').count());
        let open_end = at + run;
        let limit = text
            .get(open_end..end)
            .and_then(|rest| rest.find("\n\n"))
            .map_or(end, |blank| open_end + blank);
        let mut probe = open_end;
        let mut close = None;
        while probe < limit {
            if bytes.get(probe) == Some(&b'`') {
                let length = bytes
                    .get(probe..limit)
                    .map_or(0, |rest| rest.iter().take_while(|&&b| b == b'`').count());
                if length == run {
                    close = Some(probe + length);
                    break;
                }
                probe += length;
            } else {
                probe += 1;
            }
        }
        match close {
            Some(close) => {
                ranges.push((at, close));
                at = close;
            }
            None => at = open_end,
        }
    }
}

/// Returns the end of an inline HTML comment in the text after its `<!--`
/// (CommonMark 0.31, clause 6.6).
fn comment_end(rest: &str) -> Option<usize> {
    if rest.starts_with('>') {
        return Some(1);
    }
    if rest.starts_with("->") {
        return Some(2);
    }
    rest.find("-->").map(|at| at + 3)
}

fn metadata_end(text: &str) -> Option<usize> {
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))?;
    let mut offset = text.len() - rest.len();
    for line in rest.split_inclusive('\n') {
        offset += line.len();
        if matches!(line.trim_end(), "---" | "...") {
            return Some(offset);
        }
    }
    None
}

fn label_key(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Returns the labels that an image uses, as in `![alt][label]`,
/// `![label][]` and `![label]`.
fn image_labels(text: &str) -> HashSet<String> {
    let bytes = text.as_bytes();
    let (mut alts, mut references) = (Closers::default(), Closers::default());
    let mut labels = HashSet::new();
    for (at, _) in text.match_indices("![") {
        let Some(alt_end) = alts
            .find(bytes, at + 2, b"]\n")
            .filter(|&end| bytes.get(end) == Some(&b']'))
        else {
            continue;
        };
        let alt = text.get(at + 2..alt_end).unwrap_or("");
        let reference = (bytes.get(alt_end + 1) == Some(&b'['))
            .then(|| references.find(bytes, alt_end + 2, b"]\n"))
            .flatten()
            .filter(|&end| bytes.get(end) == Some(&b']'))
            .and_then(|end| text.get(alt_end + 2..end))
            .filter(|reference| !reference.trim().is_empty());
        labels.insert(label_key(reference.unwrap_or(alt)));
    }
    labels
}

fn definitions(sink: &mut Sink<'_>, text: &str, base: &Site, hidden: &mut Vec<(usize, usize)>) {
    let images = image_labels(text);
    for (offset, line) in lines_with_offsets(text) {
        let indent = line.len() - line.trim_start_matches(' ').len();
        let Some(rest) = line.get(indent..).and_then(|rest| rest.strip_prefix('[')) else {
            continue;
        };
        if indent > 3 {
            continue;
        }
        let Some(label_end) = rest.find("]:") else {
            continue;
        };
        let label = rest.get(..label_end).unwrap_or("");
        if label.trim().is_empty() || label.contains(['[', ']']) {
            continue;
        }
        let after = rest.get(label_end + 2..).unwrap_or("").trim();
        let (destination, title) = after.split_once(char::is_whitespace).unwrap_or((after, ""));
        let title = title.trim();
        let quoted = title.len() >= 2
            && matches!(
                (title.chars().next(), title.chars().last()),
                (Some('"'), Some('"')) | (Some('\''), Some('\'')) | (Some('('), Some(')'))
            );
        if destination.is_empty() || !(title.is_empty() || quoted) {
            continue;
        }
        let end = offset + line.trim_end().len();
        let site = base.sub(offset, end);
        sink.hidden_text(rules::MD_HIDDEN, &site, line.trim());
        let destination = destination.trim_start_matches('<').trim_end_matches('>');
        check_url(
            sink,
            &site,
            destination,
            "address of a Markdown link reference",
            images.contains(&label_key(label)),
        );
        hidden.push((offset, end));
    }
}

struct Inline {
    destination: (usize, usize),
    title: Option<(usize, usize)>,
    end: usize,
}

fn links(sink: &mut Sink<'_>, text: &str, base: &Site, hidden: &mut Vec<(usize, usize)>) {
    let opens = bracket_pairs(text);
    let mut closers = Closers::default();
    let mut at = 0;
    while let Some(offset) = text.get(at..).and_then(|rest| rest.find("](")) {
        let close = at + offset;
        at = close + 2;
        let Some(&open) = opens.get(&close) else {
            continue;
        };
        let Some(inline) = parse_inline(text, close + 2, &mut closers) else {
            continue;
        };
        at = inline.end;
        let image = open > 0 && text.as_bytes().get(open - 1) == Some(&b'!');
        let (dest_start, dest_end) = inline.destination;
        let destination = text.get(dest_start..dest_end).unwrap_or("");
        let dest_site = base.sub(dest_start, dest_end);
        if image {
            if let Some(alt) = text.get(open + 1..close) {
                sink.hidden_text(rules::MD_ATTR, &base.sub(open + 1, close), alt);
            }
            check_url(
                sink,
                &dest_site,
                destination,
                "address of a Markdown image",
                true,
            );
            hidden.push((open - 1, inline.end));
        } else {
            check_url(
                sink,
                &dest_site,
                destination,
                "address of a Markdown link",
                false,
            );
            hidden.push((close + 1, inline.end));
        }
        if let Some((start, end)) = inline.title
            && let Some(title) = text.get(start..end)
        {
            sink.hidden_text(rules::MD_ATTR, &base.sub(start, end), title);
        }
    }
}

/// Maps each `]` to the `[` that it closes. A blank line closes each open
/// bracket, because a link text cannot span paragraphs.
fn bracket_pairs(text: &str) -> HashMap<usize, usize> {
    let mut pairs = HashMap::new();
    let mut open = Vec::new();
    let mut blank = true;
    for (index, c) in text.char_indices() {
        match c {
            '[' => open.push(index),
            ']' => {
                if let Some(start) = open.pop() {
                    pairs.insert(index, start);
                }
            }
            '\n' if blank => open.clear(),
            _ => {}
        }
        if c == '\n' {
            blank = true;
        } else if !c.is_whitespace() {
            blank = false;
        }
    }
    pairs
}

/// The result of the last search for each closing byte of a link title or
/// a link destination. The searches start at increasing offsets, so a
/// search that starts before the last result can reuse it.
#[derive(Default)]
struct Closers {
    last: Vec<(&'static [u8], usize, Option<usize>)>,
}

impl Closers {
    fn find(&mut self, bytes: &[u8], from: usize, needles: &'static [u8]) -> Option<usize> {
        let slot = self.last.iter().position(|last| last.0 == needles);
        let (limit, beyond) = match slot.and_then(|slot| self.last.get(slot)) {
            Some(&(_, start, found))
                if start <= from && found.is_none_or(|found| found >= from) =>
            {
                return found;
            }
            Some(&(_, start, found)) if from < start => (start, found),
            _ => (bytes.len(), None),
        };
        let mut at = from;
        let found = loop {
            match bytes.get(at) {
                _ if at >= limit => break beyond,
                None => break None,
                Some(b'\\') => at += 2,
                Some(byte) if needles.contains(byte) => break Some(at),
                Some(_) => at += 1,
            }
        };
        match slot.and_then(|slot| self.last.get_mut(slot)) {
            Some(last) => *last = (needles, from, found),
            None => self.last.push((needles, from, found)),
        }
        found
    }
}

const MAX_DESTINATION_PARENTHESES: usize = 32;

fn parse_inline(text: &str, from: usize, closers: &mut Closers) -> Option<Inline> {
    let bytes = text.as_bytes();
    let skip = |mut at: usize| {
        while bytes
            .get(at)
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        {
            at += 1;
        }
        at
    };
    let start = skip(from);
    let (destination, mut at) = if bytes.get(start) == Some(&b'<') {
        let end = closers.find(bytes, start + 1, b">\n")?;
        if bytes.get(end) != Some(&b'>') {
            return None;
        }
        ((start + 1, end), end + 1)
    } else {
        let mut depth = 0usize;
        let mut end = start;
        while let Some(&b) = bytes.get(end) {
            match b {
                b'(' if depth == MAX_DESTINATION_PARENTHESES => return None,
                b'(' => depth += 1,
                b'\\' => end += 1,
                b')' if depth == 0 => break,
                b')' => depth -= 1,
                b' ' | b'\t' | b'\n' | b'\r' => break,
                _ => {}
            }
            end += 1;
        }
        ((start, end), end)
    };
    at = skip(at);
    let mut title = None;
    if let Some(&quote) = bytes.get(at).filter(|b| matches!(b, b'"' | b'\'' | b'(')) {
        let closer: &'static [u8] = match quote {
            b'(' => b")",
            b'"' => b"\"",
            _ => b"'",
        };
        let body = at + 1;
        let end = closers.find(bytes, body, closer)?;
        title = Some((body, end));
        at = skip(end + 1);
    }
    (bytes.get(at) == Some(&b')')).then_some(Inline {
        destination,
        title,
        end: at + 1,
    })
}
