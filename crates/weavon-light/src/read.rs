mod haddock;
mod lists;
mod metadata;
mod muse;
mod spans;
mod t2t;
mod tables;
mod textile;

use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Alignment, Attr, Block, Inline, Meta, Pandoc};
use weavon_core::shared::{IdentifierSet, auto_identifier, default_abbreviations};
use weavon_core::{Extension, Limits, ReaderOptions};

use crate::inline::{Parser, T2tMacros, attributes, muse_literal_open, t2t_macro};
use crate::{Format, check_depth, expansion_budget};
use lists::{definition, list_marker};
use muse::{
    BlockRegion, MuseRegion, match_regions, muse_indent_mark, region_line, region_open, trim_line,
    trim_line_start,
};
use tables::table_start;

pub(crate) fn read(
    format: Format,
    input: &str,
    names: &[(usize, &str)],
    options: &ReaderOptions,
    limits: &Limits,
    t2t_macros: Option<&T2tMacros>,
    native: bool,
) -> Result<Pandoc> {
    let mut state = State {
        inline: Parser {
            format,
            options,
            limit: limits.max_nesting_depth,
            notes: Default::default(),
            links: Default::default(),
            active: Default::default(),
            budget: expansion_budget(input.len(), limits.max_input_size),
            decode_entities: true,
            t2t_macros,
            anchor_depth: None,
            closed: None,
            scan: None,
        },
        ids: IdentifierSet::new(),
        open_lists: 0,
        padding: limits.max_table_cells,
        meta: Meta::default(),
    };
    let mut lines: Vec<_> = input.lines().collect();
    if format == Format::Muse {
        lines = spans::join(input, lines, names, options, native)?;
    }
    let start = state
        .metadata(&lines)
        .map_err(|error| error.into_error(input, names, &lines))?;
    lines.drain(..start);
    if format == Format::T2t {
        strip_t2t_comments(&mut lines);
    }
    let amuse = options.extensions.contains(Extension::Amuse);
    // A Muse note is defined only outside regions.
    let mut in_region = vec![false; lines.len()];
    if format == Format::Muse {
        for (open, close) in match_regions(&lines).into_iter().enumerate() {
            if let Some(close) = close {
                in_region.at_mut(open..close).fill(true);
            }
        }
    }
    let mut current = 0;
    let mut content = Vec::new();
    while let Some(&line) = lines.get(current) {
        if let Some((id, body)) =
            note_definition(format, line).filter(|_| !in_region.copy_at(current))
        {
            let mut end = current + 1;
            while let Some(next) = lines.get(end)
                && note_definition(format, next).is_none()
                && (format == Format::Muse && !amuse || !next.trim().is_empty())
            {
                end += 1;
            }
            let start = body.as_ptr() as usize - input.as_ptr() as usize;
            let last = lines.get(end - 1).copied().unwrap_or("");
            let finish = last.as_ptr() as usize - input.as_ptr() as usize + last.len();
            if let Some(body) = input.get(start..finish) {
                state.inline.notes.insert(id, body.trim_end());
            }
            current = end;
        } else {
            if format == Format::Textile
                && let Some((id, url)) = reference(line)
            {
                state.inline.links.insert(id, url);
            } else {
                content.push(line);
            }
            current += 1;
        }
    }
    let blocks = state.blocks(&content, 0)?;
    Ok(Pandoc {
        meta: state.meta,
        blocks,
    })
}

struct State<'a> {
    inline: Parser<'a>,
    ids: IdentifierSet,
    padding: usize,
    meta: Meta,
    /// The count of open lists. A Muse line in a list is not in the first
    /// column.
    open_lists: usize,
}

impl State<'_> {
    fn blocks(&mut self, lines: &[&str], depth: usize) -> Result<Vec<Block>> {
        check_depth(depth, self.inline.limit)?;
        let format = self.inline.format;
        let mut out = Vec::new();
        let mut regions: Vec<(usize, BlockRegion, Attr, Vec<Block>)> = Vec::new();
        let region_close = if format == Format::Muse {
            match_regions(lines)
        } else {
            Vec::new()
        };
        let mut boundary = vec![false; region_close.len()];
        for (open, close) in region_close.iter().enumerate() {
            if let Some(close) = *close {
                *boundary.at_mut(open) = true;
                *boundary.at_mut(close) = true;
            }
        }
        let mut last_pre_close = None;
        let last_example_close = (format == Format::Muse)
            .then(|| lines.iter().rposition(|line| line.contains("}}}")))
            .flatten();
        let mut i = 0;
        'lines: while let Some(&line) = lines.get(i) {
            let trim = line.trim();
            let depth = depth.saturating_add(regions.len());
            if trim.is_empty() {
                i += 1;
                continue;
            }
            if format == Format::T2t && t2t_comment(line) {
                i += 1;
                if trim == "%%%" {
                    while i < lines.len() && lines[i].trim_end() != "%%%" {
                        i += 1;
                    }
                    i = (i + 1).min(lines.len());
                }
                continue;
            }
            if format == Format::Muse && line.starts_with("; ") {
                i += 1;
                continue;
            }
            if format == Format::Muse {
                while let Some(&(close, ..)) = regions.last()
                    && close <= i
                    && let Some((_, region, attr, mut outer)) = regions.pop()
                {
                    region.close(attr, out, &mut outer);
                    out = outer;
                    if close == i {
                        i += 1;
                        continue 'lines;
                    }
                }
                if let Some(close) = region_close.copy_at(i)
                    && let Some((region, attr, _)) = region_open(line)
                {
                    check_depth(depth + 1, self.inline.limit)?;
                    regions.push((close, region, attr, std::mem::take(&mut out)));
                    i += 1;
                    continue;
                }
            }
            if format == Format::Muse
                && let Some(rest) = trim.strip_prefix("<comment>")
            {
                let (_, end) = collect_delimited(lines, i, rest, "</comment>");
                i = end.unwrap_or(lines.len());
                continue;
            }
            if horizontal_rule(format, trim) {
                out.push(Block::HorizontalRule);
                i += 1;
                continue;
            }
            let nested = format == Format::Muse && (!regions.is_empty() || self.open_lists > 0);
            if let Some(end) = self.heading_line(lines, i, line, depth, &mut out, nested)? {
                i = end;
                continue;
            }
            if let Some(end) =
                self.textile_line(lines, i, trim, depth, &mut out, &mut last_pre_close)?
            {
                i = end;
                continue;
            }
            if let Some(end) =
                self.muse_line(lines, i, trim, depth, &mut out, last_example_close)?
            {
                i = end;
                continue;
            }
            if let Some(end) = self.t2t_line(lines, i, line, depth, &mut out)? {
                i = end;
                continue;
            }
            if let Some(end) = self.haddock_line(lines, i, trim, depth, &mut out)? {
                i = end;
                continue;
            }
            if table_start(format, line)
                && let Some((end, block)) = self.table(lines, i, depth)?
            {
                out.push(block);
                i = end;
                continue;
            }
            if definition(format, line).is_some() {
                self.open_lists += 1;
                let (end, block) = self.definitions(lines, i, depth)?;
                self.open_lists -= 1;
                out.push(block);
                i = end;
                continue;
            }
            if list_marker(format, line).is_some() {
                self.open_lists += 1;
                let (end, blocks) = self.lists(lines, i, depth)?;
                self.open_lists -= 1;
                out.extend(blocks);
                i = end;
                continue;
            }
            let quoted = format == Format::Muse
                && regions.is_empty()
                && (2..6).contains(&(line.len() - line.trim_start_matches(' ').len()));
            let start = i;
            i = if format == Format::Muse {
                muse_paragraph_end(lines, i + 1, &boundary, nested)
            } else {
                paragraph_end(format, lines, i + 1)
            };
            let text = lines
                .get(start..i)
                .unwrap_or_default()
                .iter()
                .filter(|line| format != Format::T2t || !t2t_comment(line))
                .map(|line| muse_indent_mark(format, line))
                .collect::<Vec<_>>()
                .join("\n");
            let xs = self.muse_text(&text, depth)?;
            if format == Format::Textile {
                split_textile_html(xs, &mut out);
            } else {
                let para = if format == Format::T2t
                    && lines
                        .get(i)
                        .and_then(|line| list_marker(format, line))
                        .is_some()
                    || format == Format::Haddock
                        && matches!(xs.as_slice(), [Inline::Span(b)]
                            if b.0.has_class("anchor") && b.1.is_empty())
                {
                    Block::Plain(xs)
                } else {
                    Block::Para(xs)
                };
                if quoted {
                    out.push(Block::BlockQuote(vec![para]));
                } else {
                    out.push(para);
                }
            }
        }
        while let Some((_, region, attr, mut outer)) = regions.pop() {
            region.close(attr, out, &mut outer);
            out = outer;
        }
        Ok(out)
    }

    fn heading_line(
        &mut self,
        lines: &[&str],
        mut i: usize,
        line: &str,
        depth: usize,
        out: &mut Vec<Block>,
        nested: bool,
    ) -> Result<Option<usize>> {
        let format = self.inline.format;
        if let Some((level, mut attr, title)) = heading(format, line).filter(|_| !nested) {
            let extensions = self.inline.options.extensions;
            i += 1;
            let xs = if format == Format::Muse && extensions.contains(Extension::Amuse) {
                let start = i;
                while let Some(next) = lines.get(i)
                    && !trim_line(format, next).is_empty()
                    && heading(format, next).is_none()
                {
                    i += 1;
                }
                // The leading space keeps the title out of the first column.
                let mut text = weavon_ast::join_text!(" ", trim_line(format, title));
                for line in lines.get(start..i).unwrap_or_default() {
                    text.push('\n');
                    text.push_str(muse_indent_mark(format, line));
                }
                self.muse_text(&text, depth)?
            } else {
                self.inline.parse(trim_line(format, title), depth)?
            };
            if matches!(format, Format::Muse | Format::Textile) {
                if attr.id.is_empty() && extensions.contains(Extension::AutoIdentifiers) {
                    attr.id = self.ids.unique(&auto_identifier(&xs, extensions));
                } else if !attr.id.is_empty() {
                    self.ids.register(&attr.id);
                }
            }
            out.push(Block::header(level, attr, xs));
            return Ok(Some(i));
        }
        Ok(None)
    }
}

fn strip_shared_margin(text: &str) -> String {
    let margin = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0);
    text.lines()
        .map(|line| line.get(margin..).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

fn close_quote(frames: &mut Vec<Vec<Block>>) {
    if let Some(frame) = frames.pop()
        && let Some(parent) = frames.last_mut()
    {
        parent.push(Block::BlockQuote(frame));
    }
}

fn joined(first: &str, other: &[&str]) -> String {
    if other.is_empty() {
        first.into()
    } else if first.is_empty() {
        other.join("\n")
    } else {
        weavon_data::concat3(first, "\n", &(other.join("\n")))
    }
}

fn textile_alignment_rank(align: Alignment) -> u8 {
    match align {
        Alignment::AlignLeft => 0,
        Alignment::AlignRight => 1,
        Alignment::AlignCenter => 2,
        Alignment::AlignDefault => 3,
    }
}

fn collect_delimited(
    lines: &[&str],
    start: usize,
    first: &str,
    close: &str,
) -> (String, Option<usize>) {
    let mut out = String::new();
    for (offset, line) in std::iter::once(first)
        .chain(lines.get(start + 1..).unwrap_or_default().iter().copied())
        .enumerate()
    {
        if close == "\n@" && offset > 0 && line.trim() == "@" {
            return (out, Some(start + offset + 1));
        }
        if let Some((body, _)) = line.split_once(close) {
            if offset > 0 {
                out.push('\n');
            }
            out.push_str(body);
            return (out, Some(start + offset + 1));
        }
        if offset > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }
    (out, None)
}

fn expand_tabs(text: &str, tab_stop: i64) -> String {
    let tab_stop = usize::try_from(tab_stop).unwrap_or(4).clamp(1, 32);
    let mut out = String::new();
    let mut column = 0;
    for c in text.chars() {
        if c == '\t' {
            let spaces = tab_stop - column % tab_stop;
            out.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else {
            out.push(c);
            column = if c == '\n' { 0 } else { column + 1 };
        }
    }
    out
}

fn t2t_comment(line: &str) -> bool {
    line.starts_with('%') && t2t_macro(line).is_none()
}

fn strip_t2t_comments(lines: &mut Vec<&str>) {
    let mut comment = false;
    let mut fence = None;
    lines.retain_mut(|line| {
        let trimmed = line.trim_end();
        if let Some(current) = fence {
            if trimmed == current {
                fence = None;
            }
            return true;
        }
        if trimmed == "%%%" {
            comment = !comment;
            *line = "%";
            return comment;
        }
        if comment {
            return false;
        }
        if ["```", "\"\"\"", "'''"].contains(&trimmed) {
            fence = Some(trimmed);
        }
        true
    });
}

fn note_definition(format: Format, line: &str) -> Option<(&str, &str)> {
    let (id, body) = match format {
        Format::Textile => {
            let (id, body) = line.strip_prefix("fn")?.split_once('.')?;
            (id.trim_end_matches('^'), body)
        }
        Format::Muse => {
            let (open, close) = if line.starts_with('[') {
                ('[', ']')
            } else {
                ('{', '}')
            };
            let (id, body) = line.strip_prefix(open)?.split_once(close)?;
            let text = body.trim_start_matches([' ', '\t']);
            return (!id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()) && text != body)
                .then(|| {
                    (
                        weavon_core::shared::str_to(line, id.len() + 2),
                        weavon_core::shared::str_from(body, body.len() - text.len() - 1),
                    )
                });
        }
        _ => return None,
    };
    (!id.is_empty()
        && id.bytes().all(|c| c.is_ascii_digit())
        && body.starts_with(char::is_whitespace))
    .then_some((id, body.trim_start()))
}

fn reference(line: &str) -> Option<(&str, &str)> {
    let (id, url) = line.strip_prefix('[')?.split_once(']')?;
    let url = url.trim_end();
    if !id.is_empty()
        && id.chars().all(|c| c.is_alphanumeric() || "-_".contains(c))
        && !url.contains(char::is_whitespace)
        && url.starts_with(|c: char| c.is_alphanumeric() || "/#".contains(c))
    {
        Some((id, url))
    } else {
        None
    }
}

fn heading(format: Format, line: &str) -> Option<(i64, Attr, &str)> {
    match format {
        Format::Textile => {
            let rest = line.strip_prefix('h')?;
            let level = rest.bytes().next()?.checked_sub(b'0')?;
            if !(1..=6).contains(&level) {
                return None;
            }
            let (attr, rest) = attributes(weavon_core::shared::str_from(rest, 1));
            let text = rest.strip_prefix('.')?;
            text.starts_with(char::is_whitespace)
                .then_some((i64::from(level), attr, text))
        }
        Format::T2t => {
            let line = line.trim();
            let marker = line.chars().next()?;
            if !matches!(marker, '=' | '+') {
                return None;
            }
            let count = line.bytes().take_while(|&c| c == marker as u8).count();
            if count > 5 {
                return None;
            }
            let (text, anchor) =
                if let Some((text, id)) = line.strip_suffix(']').and_then(|s| s.rsplit_once('[')) {
                    if id.chars().all(|c| c.is_alphanumeric() || "_-".contains(c)) {
                        (text, id)
                    } else {
                        return None;
                    }
                } else {
                    (line, "")
                };
            let body = text
                .get(count..)?
                .strip_suffix(weavon_core::shared::str_to(line, count))?
                .trim();
            if body.is_empty() || body.starts_with(marker) || body.ends_with(marker) {
                return None;
            }
            Some((count as i64, Attr::new(anchor, vec![], vec![]), body))
        }
        Format::Muse | Format::Haddock => {
            let marker = if format == Format::Muse { b'*' } else { b'=' };
            let count = line.bytes().take_while(|&c| c == marker).count();
            let title = weavon_core::shared::str_from(line, count);
            let spaced = trim_line_start(format, title).len() < title.len();
            ((1..=6).contains(&count) && spaced).then_some((count as i64, Attr::default(), title))
        }
        _ => None,
    }
}

fn horizontal_rule(format: Format, line: &str) -> bool {
    match format {
        Format::Textile | Format::Muse => {
            line.len() >= if format == Format::Textile { 3 } else { 4 }
                && line.bytes().all(|c| c == b'-')
        }
        Format::T2t => line.len() >= 20 && line.bytes().all(|c| matches!(c, b'-' | b'_' | b'=')),
        Format::Haddock => line.len() >= 3 && line.bytes().all(|c| c == b'_'),
        _ => false,
    }
}

fn textile_block(line: &str) -> Option<(&str, Attr, bool, &str)> {
    for name in ["p", "bc", "pre", "bq", "###", "table"] {
        if let Some(rest) = line.strip_prefix(name) {
            let (attr, tail) = attributes(rest);
            if matches!(name, "bc" | "pre") && !attr.is_empty() {
                continue;
            }
            if let Some(body) = tail.strip_prefix('.') {
                let (extended, body) = body.strip_prefix('.').map_or((false, body), |s| (true, s));
                if extended && !weavon_ast::is_name!(name, "bc" | "pre" | "p") {
                    continue;
                }
                if body.is_empty() || body.starts_with(char::is_whitespace) {
                    return Some((name, attr, extended, body.trim_start()));
                }
            }
        }
    }
    None
}

fn block_html(line: &str) -> bool {
    line.strip_prefix('<')
        .map(|s| s.trim_start_matches('/'))
        .is_some_and(|s| {
            let name = s.split([' ', '>', '\t']).next().unwrap_or("");
            weavon_ast::is_name!(
                name,
                "div"
                    | "p"
                    | "section"
                    | "table"
                    | "ul"
                    | "ol"
                    | "blockquote"
                    | "hr"
                    | "script"
                    | "style"
            )
        })
}

fn split_textile_html(xs: Vec<Inline>, out: &mut Vec<Block>) {
    let mut para = Vec::new();
    for x in xs {
        if let Inline::RawInline(b) = &x
            && block_html(&b.1)
        {
            let (tag, raw) = &**b;
            while matches!(para.last(), Some(Inline::Space | Inline::LineBreak)) {
                para.pop();
            }
            if !para.is_empty() {
                out.push(Block::Para(std::mem::take(&mut para)));
            }
            out.push(Block::raw_block(tag.clone(), raw.clone()));
        } else if !para.is_empty() || !matches!(x, Inline::Space | Inline::LineBreak) {
            para.push(x);
        }
    }
    if !para.is_empty() {
        out.push(Block::Para(para));
    }
}

fn paragraph_end(format: Format, lines: &[&str], mut i: usize) -> usize {
    while let Some(line) = lines.get(i) {
        if line.trim().is_empty() || paragraph_ends(format, line) {
            break;
        }
        i += 1;
    }
    i
}

fn paragraph_ends(format: Format, line: &str) -> bool {
    match format {
        Format::Textile => {
            list_marker(format, line).is_some()
                || definition(format, line).is_some()
                || line.starts_with("<pre>")
                || block_html(line.trim())
        }
        Format::T2t => {
            horizontal_rule(format, line.trim())
                || line.starts_with('\t')
                || line.starts_with("```")
                || line.starts_with("\"\"\"")
                || heading(format, line).is_some()
                || table_start(format, line)
                || list_marker(format, line).is_some()
        }
        Format::Muse => {
            heading(format, line).is_some() || region_line(line) || muse_block_start(line)
        }
        _ => false,
    }
}

/// Returns `true` when a Muse line starts a block other than a heading or a
/// region.
fn muse_block_start(line: &str) -> bool {
    let format = Format::Muse;
    table_start(format, line)
        || list_marker(format, line).is_some()
        || line.starts_with("<example>")
        || line.trim_start().starts_with("{{{")
        || muse_literal_open(line.trim()).is_some_and(|(_, rest)| rest.is_empty())
        || MuseRegion::from_open_tag(line.trim()).is_some()
        || line.starts_with("> ")
        || line.starts_with("; ")
        || line.trim().starts_with("<comment>")
}

/// Returns the end of a Muse paragraph from line `i`. Only a region tag
/// with a match in `boundary` ends it, and a heading line ends it only when
/// the paragraph is not `nested` in a region or a list.
fn muse_paragraph_end(lines: &[&str], mut i: usize, boundary: &[bool], nested: bool) -> usize {
    while let Some(line) = lines.get(i) {
        if line.trim().is_empty()
            || boundary.get(i).copied().unwrap_or(false)
            || muse_block_start(line)
            || !nested && heading(Format::Muse, line).is_some()
        {
            break;
        }
        i += 1;
    }
    i
}

fn classed_code(classes: &[&str], text: &str) -> Inline {
    Inline::code(
        Attr::new(
            "",
            classes
                .iter()
                .map(|s| weavon_core::shared::text_from(s))
                .collect(),
            vec![],
        ),
        weavon_core::shared::text_from(text),
    )
}

pub(crate) fn is_abbreviation(word: &str, options: &ReaderOptions) -> bool {
    options.abbreviations.contains(word) || default_abbreviations().contains(&word)
}
