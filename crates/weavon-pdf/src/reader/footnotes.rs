//! Footnote detection, inline reattachment (`Inline::Note`), and figure/table
//! caption pairing (`Block::Figure` and `Table.caption`) for untagged PDF pages.

use weavon_ast::SortCold as _;
use weavon_ast::{Attr, Block, Caption, Inline, Target};
use weavon_core::shared::{str_from, str_to, text_from};

use super::content::{PageGraphic, PageRule, TextRun};
use super::layout::{Line, PositionedBlock, median_line_pitch};
use super::text::{self, Ignore, assemble_with_scripts, clean};

/// A parsed footnote extracted from the bottom of a page or column.
pub(crate) struct FootnoteEntry {
    /// Normalized footnote marker (for example `"1"`, `"2"`, `"*"`, `"†"`).
    pub(crate) marker: String,
    /// Footnote content blocks (with the leading marker stripped) for `Inline::Note`.
    pub(crate) note_blocks: Vec<Block>,
    /// Original footnote paragraph (retaining the marker) if left unmatched.
    pub(crate) fallback_block: Block,
}

/// Converts Unicode superscript digits to ASCII digits.
fn ascii_digit_from_sup(ch: char) -> Option<char> {
    match ch {
        '\u{2070}' => Some('0'),
        '\u{00B9}' => Some('1'),
        '\u{00B2}' => Some('2'),
        '\u{00B3}' => Some('3'),
        '\u{2074}' => Some('4'),
        '\u{2075}' => Some('5'),
        '\u{2076}' => Some('6'),
        '\u{2077}' => Some('7'),
        '\u{2078}' => Some('8'),
        '\u{2079}' => Some('9'),
        _ => None,
    }
}

/// Normalizes a candidate footnote marker token (digits `1..=999` or standard
/// footnote symbols `*`, `†`, `‡`, `§`, `¶`).
pub(crate) fn normalize_marker(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .or_else(|| trimmed.strip_prefix('(').and_then(|s| s.strip_suffix(')')))
        .unwrap_or(trimmed);
    let inner = inner.trim_end_matches(['.', ')']).trim();
    if inner.is_empty() {
        return None;
    }
    if weavon_ast::is_name!(inner, "*" | "**" | "†" | "‡" | "§" | "¶" | "∗") {
        let normalized = if inner == "∗" { "*" } else { inner };
        return Some(normalized.to_owned());
    }
    let mut digits = String::new();
    for ch in inner.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else {
            digits.push(ascii_digit_from_sup(ch)?);
        }
    }
    if digits.is_empty() || digits.len() > 3 || digits.chars().all(|c| c == '0') {
        return None;
    }
    let num: u32 = digits.parse().ok()?;
    if num == 0 || num > 250 {
        return None;
    }
    Some(num.to_string())
}

/// Information about a footnote marker found at the start of a line.
struct LineMarker {
    marker: String,
    /// `true` when the first run of the line is a standalone marker run.
    first_run_only: bool,
}

/// Detects a footnote marker at the start of `line`.
fn footnote_line_marker(line: &Line<'_>) -> Option<LineMarker> {
    let first = *line.runs.first()?;
    let first_trim = first.text.trim();

    // Case 1: Leading standalone superscript or small marker run followed by text.
    if line.runs.len() >= 2
        && (line.is_superscript(first) || first.font_size <= line.size * 0.86)
        && let Some(marker) = normalize_marker(first_trim)
    {
        return Some(LineMarker {
            marker,
            first_run_only: true,
        });
    }

    // Case 2: Leading Unicode superscript or symbol attached directly to the text
    // (e.g. `¹See details.` or `†Equal contribution.`).
    let text = line.text();
    let trimmed = text.trim_start();
    if let Some(first_ch) = trimmed.chars().next() {
        if ascii_digit_from_sup(first_ch).is_some() {
            let sup_prefix: String = trimmed
                .chars()
                .take_while(|c| ascii_digit_from_sup(*c).is_some())
                .collect();
            let rest = str_from(trimmed, sup_prefix.len()).trim_start();
            if !rest.is_empty()
                && let Some(marker) = normalize_marker(&sup_prefix)
            {
                return Some(LineMarker {
                    marker,
                    first_run_only: first_trim == sup_prefix,
                });
            }
        }
        if matches!(first_ch, '*' | '†' | '‡' | '§' | '¶' | '∗') {
            let sym_len = first_ch.len_utf8();
            let rest = str_from(trimmed, sym_len);
            if !rest.trim().is_empty() {
                let raw = str_to(trimmed, sym_len);
                if let Some(marker) = normalize_marker(raw) {
                    return Some(LineMarker {
                        marker,
                        first_run_only: first_trim == raw,
                    });
                }
            }
        }
    }

    // Case 3: Leading whitespace-delimited marker token (`1 `, `1. `, `[1] `, `(1) `).
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let head = parts.next()?;
    let tail = parts.next()?.trim_start();
    if tail.is_empty() {
        return None;
    }
    let marker = normalize_marker(head)?;
    Some(LineMarker {
        marker,
        first_run_only: first_trim == head,
    })
}

/// Splits a region's lines into `(body_lines, footnote_lines)`.
pub(crate) fn split_footnote_lines<'r>(
    lines: Vec<Line<'r>>,
    rules: &[PageRule],
    body: f64,
    is_footnote_region: bool,
) -> (Vec<Line<'r>>, Vec<Line<'r>>) {
    let Some(first_line) = lines.first() else {
        return (lines, Vec::new());
    };
    if is_footnote_region {
        if footnote_line_marker(first_line).is_some() {
            return (Vec::new(), lines);
        }
        return (lines, Vec::new());
    }
    if lines.len() < 2 {
        return (lines, Vec::new());
    }

    let region_x0 = lines.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
    let region_x1 = lines
        .iter()
        .filter_map(|l| l.runs.last().map(|r| r.end_x.max(r.x)))
        .fold(f64::NEG_INFINITY, f64::max);
    let region_y_top = first_line.y;
    let region_y_bot = lines.last().map_or(region_y_top, |l| l.y);
    let region_h = (region_y_top - region_y_bot).max(1.0);

    // 1. Check for a horizontal footnote separator rule in the lower 75% of the region.
    let mut split_at: Option<usize> = None;
    for rule in rules {
        if !rule.horizontal {
            continue;
        }
        let rule_w = rule.x1 - rule.x0;
        if rule_w < 20.0 || rule.x1 < region_x0 - 10.0 || rule.x0 > region_x1 + 10.0 {
            continue;
        }
        if rule.y0 > region_y_top - 0.15 * region_h || rule.y0 < region_y_bot {
            continue;
        }
        // Find the first line strictly below this rule.
        if let Some(k) = lines.iter().position(|l| l.y < rule.y0)
            && k >= 1
            && lines.get(k).is_some_and(footnote_line_marker_some)
            && lines
                .get(k..)
                .is_some_and(|s| s.iter().all(|l| l.size <= body * 0.98))
        {
            split_at = Some(split_at.map_or(k, |prev| prev.min(k)));
        }
    }

    // 2. Fallback: smaller-font bottom block separated by a vertical gap.
    if split_at.is_none() {
        let pitch = median_line_pitch(&lines, body);
        let mut suffix_start = lines.len();
        while suffix_start > 1
            && lines
                .get(suffix_start - 1)
                .is_some_and(|l| l.size <= body * 0.88)
        {
            suffix_start -= 1;
        }
        if let (Some(prev), Some(cur)) = (
            suffix_start.checked_sub(1).and_then(|i| lines.get(i)),
            lines.get(suffix_start),
        ) && prev.y - cur.y >= 1.25 * pitch
            && footnote_line_marker(cur).is_some()
        {
            split_at = Some(suffix_start);
        }
    }

    if let Some(k) = split_at.filter(|&k| k <= lines.len()) {
        let mut body_lines = lines;
        let footnote_lines = body_lines.drain(k..).collect();
        (body_lines, footnote_lines)
    } else {
        (lines, Vec::new())
    }
}

fn footnote_line_marker_some(line: &Line<'_>) -> bool {
    footnote_line_marker(line).is_some()
}

/// Parses footnote lines into structured [`FootnoteEntry`] values.
pub(crate) fn parse_footnotes(lines: &[Line<'_>]) -> Vec<FootnoteEntry> {
    if lines.is_empty() {
        return Vec::new();
    }
    let mut groups: Vec<(LineMarker, Vec<&Line<'_>>)> = Vec::new();
    for line in lines {
        if let Some(lm) = footnote_line_marker(line) {
            groups.push((lm, vec![line]));
        } else if let Some((_, group_lines)) = groups.last_mut() {
            group_lines.push(line);
        }
    }
    let mut out = Vec::with_capacity(groups.len());
    for (lm, group_lines) in groups {
        let all_tagged: Vec<(&TextRun, bool)> = group_lines
            .iter()
            .flat_map(|line| line.tagged_runs())
            .collect();
        let fallback_inlines = assemble_with_scripts(&all_tagged, Ignore::default());

        // Build note inlines with the leading marker stripped.
        let mut stripped_tagged: Vec<(&TextRun, bool)> = Vec::new();
        for (li, line) in group_lines.iter().enumerate() {
            let tagged = line.tagged_runs();
            if li == 0 && lm.first_run_only {
                stripped_tagged.extend(tagged.into_iter().skip(1));
            } else {
                stripped_tagged.extend(tagged);
            }
        }
        let mut note_inlines = assemble_with_scripts(&stripped_tagged, Ignore::default());
        if !lm.first_run_only {
            strip_leading_footnote_marker(&mut note_inlines);
        }
        let note_inlines = clean(note_inlines);
        if note_inlines.is_empty() {
            continue;
        }
        out.push(FootnoteEntry {
            marker: lm.marker,
            note_blocks: vec![Block::Para(note_inlines)],
            fallback_block: Block::Para(fallback_inlines),
        });
    }
    out
}

fn pop_front_inline(inlines: &mut Vec<Inline>) {
    if !inlines.is_empty() {
        inlines.drain(..1);
    }
}

/// Removes a leading footnote marker token from the first inline.
fn strip_leading_footnote_marker(inlines: &mut Vec<Inline>) {
    if matches!(inlines.first(), Some(Inline::Superscript(_))) {
        pop_front_inline(inlines);
        if matches!(inlines.first(), Some(Inline::Space)) {
            pop_front_inline(inlines);
        }
        return;
    }
    let Some(Inline::Str(first)) = inlines.first_mut() else {
        return;
    };
    let s = first.as_str();
    let mut cut = 0usize;
    if let Some(ch) = s.chars().next() {
        if ascii_digit_from_sup(ch).is_some() {
            cut = s
                .chars()
                .take_while(|c| ascii_digit_from_sup(*c).is_some())
                .map(char::len_utf8)
                .sum();
        } else if matches!(ch, '*' | '†' | '‡' | '§' | '¶' | '∗') {
            cut = ch.len_utf8();
        } else if normalize_marker(s).is_some() {
            cut = s.len();
        }
    }
    if cut > 0 {
        first.drain(..cut);
        if first.is_empty() {
            pop_front_inline(inlines);
            if matches!(inlines.first(), Some(Inline::Space)) {
                pop_front_inline(inlines);
            }
        }
    }
}

/// Reattaches page footnotes into matching inline references as `Inline::Note`,
/// appending any unmatched footnotes cleanly at the end of the page.
pub(crate) fn attach_footnotes(blocks: &mut Vec<Block>, footnotes: Vec<FootnoteEntry>) {
    if footnotes.is_empty() {
        return;
    }
    let mut used = vec![false; footnotes.len()];
    rewrite_blocks(blocks, &footnotes, &mut used);

    let unmatched: Vec<Block> = footnotes
        .into_iter()
        .zip(used)
        .filter_map(|(entry, was_used)| (!was_used).then_some(entry.fallback_block))
        .collect();
    if !unmatched.is_empty() {
        blocks.push(Block::div(
            Attr::new("", vec![text_from("footnotes")], vec![]),
            unmatched,
        ));
    }
}

fn find_unused_footnote(marker: &str, footnotes: &[FootnoteEntry], used: &[bool]) -> Option<usize> {
    footnotes
        .iter()
        .zip(used)
        .position(|(f, &is_used)| !is_used && f.marker == marker)
}

fn rewrite_blocks(blocks: &mut [Block], footnotes: &[FootnoteEntry], used: &mut [bool]) {
    for block in blocks {
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                rewrite_inlines(inlines, footnotes, used);
            }
            Block::Header(b) => rewrite_inlines(&mut b.2, footnotes, used),
            Block::LineBlock(lines) => {
                for line in lines {
                    rewrite_inlines(line, footnotes, used);
                }
            }
            Block::BlockQuote(inner) => rewrite_blocks(inner, footnotes, used),
            Block::Div(b) => rewrite_blocks(&mut b.1, footnotes, used),
            Block::Figure(b) => {
                rewrite_blocks(&mut b.1.long, footnotes, used);
                rewrite_blocks(&mut b.2, footnotes, used);
            }
            Block::BulletList(items) => {
                for item in items {
                    rewrite_blocks(item, footnotes, used);
                }
            }
            Block::OrderedList(b) => {
                for item in &mut b.1 {
                    rewrite_blocks(item, footnotes, used);
                }
            }
            Block::Table(table) => {
                rewrite_blocks(&mut table.caption.long, footnotes, used);
                for row in table
                    .head
                    .rows
                    .iter_mut()
                    .chain(
                        table
                            .bodies
                            .iter_mut()
                            .flat_map(|body| body.head.iter_mut().chain(body.body.iter_mut())),
                    )
                    .chain(table.foot.rows.iter_mut())
                {
                    for cell in &mut row.cells {
                        rewrite_blocks(&mut cell.content, footnotes, used);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Returns `true` when `prefix` ends with a single isolated ASCII letter
/// preceded by start-of-string, whitespace, digit, or a math operator / opening
/// delimiter (for example `x`, `a`, `a+b`, `(x`, `2x`), indicating a math
/// exponent (`x²`, `a² + b²`) rather than a footnote reference.
fn is_math_exponent_base(prefix: &str) -> bool {
    let mut chars = prefix.chars().rev();
    let Some(last) = chars.next() else {
        return false;
    };
    if !last.is_ascii_alphabetic() {
        return false;
    }
    match chars.next() {
        None => true,
        Some(prev) => {
            prev.is_whitespace()
                || prev.is_ascii_digit()
                || matches!(
                    prev,
                    '+' | '-'
                        | '−'
                        | '×'
                        | '·'
                        | '*'
                        | '/'
                        | '='
                        | '<'
                        | '>'
                        | '('
                        | '['
                        | '{'
                        | ','
                        | '^'
                )
        }
    }
}

/// Returns the plain text of the token immediately preceding a superscript
/// inline (looking past at most one space/break), or `None` when preceded by
/// closing quotation punctuation or nothing.
fn preceding_inline_text(out: &[Inline]) -> Option<String> {
    let mut iter = out.iter().rev();
    let last = match iter.next()? {
        Inline::Space | Inline::SoftBreak | Inline::LineBreak => iter.next()?,
        other => other,
    };
    if matches!(last, Inline::Quoted(..)) {
        return None;
    }
    let s = text::plain(std::slice::from_ref(last));
    let trimmed = s.trim_end();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Splits a trailing inline footnote marker from a word (Unicode superscript
/// digits `¹²³`, footnote symbols `†‡§¶*`, or bracketed `[1]`).
fn split_trailing_inline_marker<'a>(
    word: &'a str,
    footnotes: &[FootnoteEntry],
    used: &[bool],
) -> Option<(&'a str, usize)> {
    // 1. Trailing Unicode superscript digits (e.g. `results.¹`), skipping math
    //    exponents like `x²` or `a² + b²`.
    let sup_len: usize = word
        .chars()
        .rev()
        .take_while(|c| ascii_digit_from_sup(*c).is_some())
        .map(char::len_utf8)
        .sum();
    if sup_len > 0 && sup_len < word.len() {
        let split = word.len() - sup_len;
        let prefix = str_to(word, split);
        if !is_math_exponent_base(prefix)
            && let Some(marker) = normalize_marker(str_from(word, split))
            && let Some(idx) = find_unused_footnote(&marker, footnotes, used)
        {
            return Some((prefix, idx));
        }
    }
    // 2. Trailing footnote symbol (`†`, `‡`, `§`, `¶`, `*`, `∗`).
    if let Some(last) = word.chars().next_back()
        && matches!(last, '†' | '‡' | '§' | '¶' | '*' | '∗')
        && word.len() > last.len_utf8()
    {
        let split = word.len() - last.len_utf8();
        if let Some(marker) = normalize_marker(str_from(word, split))
            && let Some(idx) = find_unused_footnote(&marker, footnotes, used)
        {
            return Some((str_to(word, split), idx));
        }
    }
    // 3. Trailing bracketed `[N]` (e.g. `claim.[1]`).
    if word.ends_with(']')
        && let Some(open) = word.rfind('[')
        && open > 0
        && let Some(marker) = normalize_marker(str_from(word, open))
        && let Some(idx) = find_unused_footnote(&marker, footnotes, used)
    {
        return Some((str_to(word, open), idx));
    }
    None
}

fn rewrite_inlines(inlines: &mut Vec<Inline>, footnotes: &[FootnoteEntry], used: &mut [bool]) {
    let mut out = Vec::with_capacity(inlines.len());
    for inline in std::mem::take(inlines) {
        match inline {
            Inline::Superscript(inner) => {
                let raw = text::plain(&inner);
                let parts: Vec<&str> = raw
                    .split([',', ';'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                let mut matched = Vec::new();
                let mut all_numeric = !parts.is_empty();
                if !parts.is_empty() {
                    let mut all_ok = true;
                    for part in &parts {
                        if let Some(m) = normalize_marker(part)
                            && let Some(idx) = find_unused_footnote(&m, footnotes, used)
                            && !matched.contains(&idx)
                        {
                            all_numeric &=
                                !part.starts_with('[') && m.bytes().all(|b| b.is_ascii_digit());
                            matched.push(idx);
                        } else {
                            all_ok = false;
                            break;
                        }
                    }
                    if !all_ok {
                        matched.clear();
                    }
                }
                let math_exponent = all_numeric
                    && preceding_inline_text(&out)
                        .as_deref()
                        .is_some_and(is_math_exponent_base);
                if !matched.is_empty() && !math_exponent {
                    for idx in matched {
                        if let Some(u) = used.get_mut(idx) {
                            *u = true;
                        }
                        if let Some(f) = footnotes.get(idx) {
                            out.push(Inline::Note(f.note_blocks.clone()));
                        }
                    }
                } else {
                    out.push(Inline::Superscript(inner));
                }
            }
            Inline::Str(text) => {
                if let Some((prefix, idx)) = split_trailing_inline_marker(&text, footnotes, used) {
                    if let Some(u) = used.get_mut(idx) {
                        *u = true;
                    }
                    if !prefix.is_empty() {
                        out.push(Inline::Str(text_from(prefix)));
                    }
                    if let Some(f) = footnotes.get(idx) {
                        out.push(Inline::Note(f.note_blocks.clone()));
                    }
                } else {
                    out.push(Inline::Str(text));
                }
            }
            Inline::Emph(mut inner) => {
                rewrite_inlines(&mut inner, footnotes, used);
                out.push(Inline::Emph(inner));
            }
            Inline::Strong(mut inner) => {
                rewrite_inlines(&mut inner, footnotes, used);
                out.push(Inline::Strong(inner));
            }
            Inline::Underline(mut inner) => {
                rewrite_inlines(&mut inner, footnotes, used);
                out.push(Inline::Underline(inner));
            }
            Inline::Strikeout(mut inner) => {
                rewrite_inlines(&mut inner, footnotes, used);
                out.push(Inline::Strikeout(inner));
            }
            Inline::SmallCaps(mut inner) => {
                rewrite_inlines(&mut inner, footnotes, used);
                out.push(Inline::SmallCaps(inner));
            }
            Inline::Quoted(quote, mut inner) => {
                rewrite_inlines(&mut inner, footnotes, used);
                out.push(Inline::Quoted(quote, inner));
            }
            Inline::Span(mut b) => {
                rewrite_inlines(&mut b.1, footnotes, used);
                out.push(Inline::Span(b));
            }
            Inline::Link(mut b) => {
                rewrite_inlines(&mut b.1, footnotes, used);
                out.push(Inline::Link(b));
            }
            other => out.push(other),
        }
    }
    *inlines = out;
}

// Figure-caption and table-caption pairing.

/// The kind of a caption paragraph (`Figure N:` or `Table N:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptionKind {
    Figure,
    Table,
}

/// Returns `true` when plain text `text` looks like a `Figure N:` or `Table N:`
/// caption (used by table scanning so captions are never absorbed as rows).
pub(crate) fn is_caption_text(text: &str) -> bool {
    parse_caption_text(text, false).is_some()
}

fn parse_caption_inlines(inlines: &[Inline]) -> Option<CaptionKind> {
    let raw = text::plain(inlines);
    let starts_styled = matches!(inlines.first(), Some(Inline::Strong(_) | Inline::Emph(_)));
    parse_caption_text(&raw, starts_styled)
}

fn parse_caption_text(raw: &str, starts_styled: bool) -> Option<CaptionKind> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 800 {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let (kind, rest) = if let Some(r) = lower.strip_prefix("figure ") {
        (CaptionKind::Figure, r)
    } else if let Some(r) = lower.strip_prefix("fig. ") {
        (CaptionKind::Figure, r)
    } else if let Some(r) = lower.strip_prefix("fig ") {
        (CaptionKind::Figure, r)
    } else if let Some(r) = lower.strip_prefix("table ") {
        (CaptionKind::Table, r)
    } else if let Some(r) = lower.strip_prefix("tab. ") {
        (CaptionKind::Table, r)
    } else {
        let r = lower.strip_prefix("tbl. ")?;
        (CaptionKind::Table, r)
    };
    let rest = rest.trim_start();
    // Parse identifier token (e.g. `1`, `2.1`, `3a`, `S1`, `A.2`, `IV`).
    let id_len = rest
        .bytes()
        .take_while(|&b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        .count();
    if id_len == 0 || id_len > 14 {
        return None;
    }
    let raw_id = str_to(rest, id_len);
    let after = str_from(rest, id_len);
    // Notice `Fig. 2.` leaves a trailing `.` inside `raw_id`.
    let has_trailing_dot = raw_id.ends_with('.');
    let id = raw_id.trim_end_matches('.');
    if id.is_empty() {
        return None;
    }
    let valid_id = id.bytes().any(|b| b.is_ascii_digit())
        || id
            .bytes()
            .all(|b| matches!(b, b'i' | b'v' | b'x' | b'l' | b'c'));
    if !valid_id {
        return None;
    }
    let after_trim = after.trim_start();
    let has_delim = has_trailing_dot
        || after_trim.is_empty()
        || after_trim.starts_with(':')
        || after_trim.starts_with('.')
        || after_trim.starts_with('—')
        || after_trim.starts_with('–')
        || after_trim.starts_with('-');
    if has_delim || starts_styled {
        Some(kind)
    } else {
        None
    }
}

/// Returns `true` when horizontal ranges `[a0, a1]` and `[b0, b1]` overlap
/// within `pad`.
fn h_overlaps(a: [f64; 4], b: [f64; 4], pad: f64) -> bool {
    a[0] <= b[2] + pad && a[2] >= b[0] - pad
}

/// Merges overlapping or nearby non-image vector graphic boxes into composite
/// diagram bounding boxes so multi-shape figures pair cleanly.
fn cluster_graphics(
    graphics: &[PageGraphic],
    table_bboxes: &[[f64; 4]],
    media_box: [f64; 4],
) -> Vec<PageGraphic> {
    let page_w = (media_box[2] - media_box[0]).abs().max(1.0);
    let page_h = (media_box[3] - media_box[1]).abs().max(1.0);
    let mut images = Vec::new();
    let mut vectors = Vec::new();
    for &g in graphics {
        let w = g.bbox[2] - g.bbox[0];
        let h = g.bbox[3] - g.bbox[1];
        // Ignore full-page background fills/borders.
        if w >= 0.90 * page_w && h >= 0.90 * page_h {
            continue;
        }
        if g.is_image {
            images.push(g);
            continue;
        }
        // Exclude vector rects that belong to an already-recovered table.
        let inside_table = table_bboxes.iter().any(|tb| {
            g.bbox[0] >= tb[0] - 4.0
                && g.bbox[2] <= tb[2] + 4.0
                && g.bbox[1] >= tb[1] - 4.0
                && g.bbox[3] <= tb[3] + 4.0
        });
        if !inside_table {
            vectors.push(g);
        }
    }

    // Merge overlapping/adjacent vector graphics into composite diagram boxes.
    vectors.sort_cold_by(|a, b| b.bbox[3].total_cmp(&a.bbox[3]));
    let mut merged: Vec<PageGraphic> = Vec::new();
    for g in vectors {
        let pad = 8.0;
        if let Some(existing) = merged.iter_mut().find(|m| {
            g.bbox[0] <= m.bbox[2] + pad
                && g.bbox[2] >= m.bbox[0] - pad
                && g.bbox[1] <= m.bbox[3] + pad
                && g.bbox[3] >= m.bbox[1] - pad
        }) {
            existing.bbox[0] = existing.bbox[0].min(g.bbox[0]);
            existing.bbox[1] = existing.bbox[1].min(g.bbox[1]);
            existing.bbox[2] = existing.bbox[2].max(g.bbox[2]);
            existing.bbox[3] = existing.bbox[3].max(g.bbox[3]);
        } else {
            merged.push(g);
        }
    }
    images.extend(merged);
    images
}

fn merge_bbox(dst: &mut [f64; 4], src: [f64; 4]) {
    dst[0] = dst[0].min(src[0]);
    dst[1] = dst[1].min(src[1]);
    dst[2] = dst[2].max(src[2]);
    dst[3] = dst[3].max(src[3]);
}

/// Pairs nearby `Table N:` captions into `Block::Table.caption` and nearby
/// `Figure N:` / `Fig. N.` captions with extracted image/graphic bounding boxes
/// into `Block::Figure`.
pub(crate) fn pair_captions(
    blocks: &mut Vec<PositionedBlock>,
    graphics: &[PageGraphic],
    media_box: [f64; 4],
    body: f64,
) {
    if blocks.is_empty() {
        return;
    }

    // 1. Table-caption pairing: match each `Table N:` caption with the
    //    vertically closest adjacent `Block::Table` (above or below), breaking
    //    exact distance ties in favor of caption-above-table.
    let mut remove = vec![false; blocks.len()];
    let mut table_has_caption = vec![false; blocks.len()];
    let max_table_gap = (6.0 * body).max(48.0);
    // Candidate tuple: (vertical_dist, prefer_above_rank, table_idx, cap_idx).
    let mut pairs: Vec<(f64, u8, usize, usize)> = Vec::new();
    for (cap_idx, cap_block) in blocks.iter().enumerate() {
        let is_table_cap = match &cap_block.block {
            Block::Para(inlines) => parse_caption_inlines(inlines) == Some(CaptionKind::Table),
            _ => false,
        };
        if !is_table_cap {
            continue;
        }
        let cap_bbox = cap_block.bbox;
        // Table immediately below this caption (`cap_idx + 1`): caption sits above table.
        if let Some(next_block) = blocks.get(cap_idx + 1)
            && let Block::Table(ref table) = next_block.block
            && table.caption.long.is_empty()
            && h_overlaps(cap_bbox, next_block.bbox, 28.0)
        {
            let gap = cap_bbox[1] - next_block.bbox[3];
            if (-10.0..=max_table_gap).contains(&gap) {
                pairs.push((gap.max(0.0), 0, cap_idx + 1, cap_idx));
            }
        }
        // Table immediately above this caption (`cap_idx - 1`): caption sits below table.
        if let Some(prev_idx) = cap_idx.checked_sub(1)
            && let Some(prev_block) = blocks.get(prev_idx)
            && let Block::Table(ref table) = prev_block.block
            && table.caption.long.is_empty()
            && h_overlaps(cap_bbox, prev_block.bbox, 28.0)
        {
            let gap = prev_block.bbox[1] - cap_bbox[3];
            if (-10.0..=max_table_gap).contains(&gap) {
                pairs.push((gap.max(0.0), 1, prev_idx, cap_idx));
            }
        }
    }
    pairs.sort_cold_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
            .then(a.3.cmp(&b.3))
    });
    for (_, _, table_idx, cap_idx) in pairs {
        if table_has_caption.get(table_idx).copied().unwrap_or(true)
            || remove.get(cap_idx).copied().unwrap_or(true)
        {
            continue;
        }
        let Some(cap_block) = blocks.get_mut(cap_idx) else {
            continue;
        };
        let cap_bbox = cap_block.bbox;
        let cap_inlines = match &mut cap_block.block {
            Block::Para(inlines) => std::mem::take(inlines),
            _ => Vec::new(),
        };
        if let Some(tbl_block) = blocks.get_mut(table_idx)
            && let Block::Table(ref mut table) = tbl_block.block
            && table.caption.long.is_empty()
            && !cap_inlines.is_empty()
        {
            table.caption = Caption {
                short: None,
                long: vec![Block::Plain(cap_inlines)],
            };
            merge_bbox(&mut tbl_block.bbox, cap_bbox);
            if let Some(slot) = table_has_caption.get_mut(table_idx) {
                *slot = true;
            }
            if let Some(slot) = remove.get_mut(cap_idx) {
                *slot = true;
            }
        }
    }
    if remove.iter().any(|&r| r) {
        let mut idx = 0usize;
        blocks.retain(|_| {
            let keep = !remove.get(idx).copied().unwrap_or(false);
            idx += 1;
            keep
        });
    }

    // 2. Figure-caption pairing against extracted image/graphic bounding boxes.
    let table_bboxes: Vec<[f64; 4]> = blocks
        .iter()
        .filter(|b| matches!(b.block, Block::Table(_)))
        .map(|b| b.bbox)
        .collect();
    let candidates = cluster_graphics(graphics, &table_bboxes, media_box);
    if candidates.is_empty() {
        return;
    }

    let mut used_graphic = vec![false; candidates.len()];
    let max_fig_gap = (12.0 * body).max(140.0);
    for i in 0..blocks.len() {
        let Some(cap_bbox) = blocks.get(i).and_then(|b| match &b.block {
            Block::Para(inlines) if parse_caption_inlines(inlines) == Some(CaptionKind::Figure) => {
                Some(b.bbox)
            }
            _ => None,
        }) else {
            continue;
        };
        let mut best: Option<(usize, bool, f64)> = None; // (cand_idx, is_image, gap)
        for (gi, (g, &is_used)) in candidates.iter().zip(&used_graphic).enumerate() {
            if is_used || !h_overlaps(g.bbox, cap_bbox, 36.0) {
                continue;
            }
            // Graphic above caption (`g_y0 - cap_y1`) or below caption (`cap_y0 - g_y1`).
            let gap_above = g.bbox[1] - cap_bbox[3];
            let gap_below = cap_bbox[1] - g.bbox[3];
            let (gap, lo_y, hi_y) = if (-16.0..=max_fig_gap).contains(&gap_above) {
                (gap_above.max(0.0), cap_bbox[3], g.bbox[1])
            } else if (-16.0..=max_fig_gap).contains(&gap_below) {
                (gap_below.max(0.0), g.bbox[3], cap_bbox[1])
            } else {
                continue;
            };
            // Reject if another body block sits strictly between the graphic and caption.
            let blocked = blocks.iter().enumerate().any(|(bi, other)| {
                bi != i
                    && h_overlaps(other.bbox, g.bbox, 0.0)
                    && other.bbox[1] > lo_y + 2.0
                    && other.bbox[3] < hi_y - 2.0
            });
            if blocked {
                continue;
            }
            let better = match best {
                None => true,
                Some((_, best_img, best_gap)) => {
                    (g.is_image && !best_img && gap <= best_gap + 24.0)
                        || (g.is_image == best_img && gap < best_gap)
                }
            };
            if better {
                best = Some((gi, g.is_image, gap));
            }
        }
        if let Some((gi, _, _)) = best
            && let Some(cand) = candidates.get(gi)
            && let Some(blk) = blocks.get_mut(i)
        {
            if let Some(u) = used_graphic.get_mut(gi) {
                *u = true;
            }
            let g_bbox = cand.bbox;
            let cap_inlines = match &mut blk.block {
                Block::Para(inlines) => std::mem::take(inlines),
                _ => Vec::new(),
            };
            if !cap_inlines.is_empty() {
                blk.block = Block::figure(
                    Attr::default(),
                    Caption {
                        short: None,
                        long: vec![Block::Plain(cap_inlines)],
                    },
                    vec![Block::Plain(vec![Inline::image(
                        Attr::default(),
                        Vec::new(),
                        Target::new("", ""),
                    )])],
                );
                merge_bbox(&mut blk.bbox, g_bbox);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_exponent_base_distinguishes_variables_from_words_and_punctuation() {
        for math in [
            "x", "y", "z", "n", "m", "a", "b", "a+b", "(x", "2x", "f = x",
        ] {
            assert!(
                is_math_exponent_base(math),
                "expected math base for {math:?}"
            );
        }
        for prose in [
            "claim",
            "study.",
            "results,",
            "note;",
            "(see text)",
            "[ref]",
            "\"quote\"",
        ] {
            assert!(
                !is_math_exponent_base(prose),
                "expected prose/punctuation host for {prose:?}"
            );
        }
    }
}
