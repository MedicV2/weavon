//! The table parser of the Markdown reader: simple, multiline, grid and pipe tables.

use crate::block::{Ln, Parser, SPACE, ends_with_escape, is_hrule};
use weavon_ast::slicing::SliceExt as _;
use weavon_core::{Extension, Extensions};

use weavon_ast::{
    Alignment, Attr, Block, Caption, Cell, ColSpec, ColWidth, Inline, Row, Table, TableBody,
    TableFoot, TableHead,
};

mod closers;
mod pipes;

use closers::{
    InlineDollarCache, chunked_contains_byte, chunked_is_blank, chunked_rsplit_once_pi,
    closing_backslash_math, closing_backticks, closing_double_dollar, closing_inline_dollar,
    find_comment_end_checked, find_gt_checked, html_tag_end_checked,
};
use pipes::split_pipes_plain;
pub use pipes::{SmallBuf, split_pipes};

/// The callbacks that the main parser gives to the table parser.
pub trait CellParser {
    /// Parses the inline content of a cell or a caption. The text is raw Markdown and can contain newlines.
    fn inlines(&mut self, text: &str) -> Vec<Inline>;
    /// Parses already-trimmed cell text, optionally known to contain no backslashes.
    fn plain_trimmed_inlines(&mut self, trimmed: &str, _no_backslash: bool) -> Vec<Inline> {
        self.inlines(trimmed)
    }
    /// Parses the block content of a grid table cell. The text is raw Markdown with the cell indentation removed.
    fn blocks(&mut self, text: &str) -> Vec<Block>;
    /// Parses an attribute text such as `{#id .class key=value}` (with the braces). Returns None when the text is not valid attributes.
    fn attributes(&mut self, text: &str) -> Option<Attr>;
    /// Returns `false` once the parser deadline or an abort condition has tripped.
    fn can_read(&mut self) -> bool {
        true
    }
    /// The largest number of cells of one grid table.
    fn max_table_cells(&self) -> usize {
        usize::MAX
    }
    /// Stops the read with an error: a table is larger than `max_table_cells`.
    fn fail(&mut self, _message: String) {}
    /// Marks that the enclosing top-level block requires phase-2 processing.
    fn mark_phase2(&mut self) {}
}

pub struct TableOptions {
    pub extensions: Extensions,
    pub columns: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ColdTableForm {
    Grid,
    MultilineHeader,
    Simple,
    MultilineHeadless,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TableForm {
    Grid,
    MultilineHeader,
    Simple,
    MultilineHeadless,
    Pipe,
}

const TABLE_FORMS: [(TableForm, Extension); 5] = [
    (TableForm::Grid, Extension::GridTables),
    (TableForm::MultilineHeader, Extension::MultilineTables),
    (TableForm::Simple, Extension::SimpleTables),
    (TableForm::MultilineHeadless, Extension::MultilineTables),
    (TableForm::Pipe, Extension::PipeTables),
];

/// Callback for cold (non-pipe) table parsers supplied by `weavon-markdown`.
pub type ColdTableFn<L, P> =
    fn(ColdTableForm, &[L], &TableOptions, &mut P) -> Option<(Parts, usize)>;

/// Tries to parse a table at the start of `lines`.
/// `lines` are the remaining lines of the current block container, which the parse reads in place. Each line has no newline at the end; tabs are already expanded to spaces.
/// A caption line before the table (`Table: ...` or `: ...`) is part of the table.
/// Returns the table block and the number of lines that it uses (including the caption and the blank line after a caption or a table when Pandoc uses it), or None when no table starts here.
pub fn parse_table_with<L: AsRef<str>, P: CellParser>(
    lines: &[L],
    options: &TableOptions,
    parser: &mut P,
    cold: ColdTableFn<L, P>,
) -> Option<(Block, usize)> {
    let mut forms = TABLE_FORMS
        .into_iter()
        .filter_map(|(form, extension)| options.extensions.contains(extension).then_some(form))
        .peekable();
    forms.peek()?;
    let lines = table_candidate(lines)?;
    let captions = options.extensions.contains(Extension::TableCaptions);
    let mut pos = 0;
    let mut caption_text = None;
    if captions && let Some((text, used)) = caption_at(lines) {
        let after = used + count_blank(rest(lines, used));
        if after == used {
            return None;
        }
        caption_text = Some(text);
        pos = after;
    }
    let body = rest(lines, pos);
    let b0 = body
        .first()
        .and_then(|l| {
            let s = l.as_ref();
            s.as_bytes().get(indent(s)).copied()
        })
        .unwrap_or(0);
    let b1 = body
        .get(1)
        .and_then(|l| {
            let s = l.as_ref();
            s.as_bytes().get(indent(s)).copied()
        })
        .unwrap_or(0);
    let (form, (parts, used)) = forms.find_map(|form| {
        let found = match form {
            TableForm::Grid if b0 == b'+' => cold(ColdTableForm::Grid, body, options, parser),
            TableForm::MultilineHeader if b0 == b'-' => {
                cold(ColdTableForm::MultilineHeader, body, options, parser)
            }
            TableForm::Simple if b0 == b'-' || b1 == b'-' => {
                cold(ColdTableForm::Simple, body, options, parser)
            }
            TableForm::MultilineHeadless if b0 == b'-' => {
                cold(ColdTableForm::MultilineHeadless, body, options, parser)
            }
            TableForm::Pipe if matches!(b1, b'|' | b'-' | b':' | b'+') => {
                pipe_table(body, options, parser)
            }
            _ => None,
        };
        found.map(|parts| (form, parts))
    })?;
    pos += used;
    pos += count_blank(rest(lines, pos));
    if caption_text.is_none()
        && captions
        && let Some((text, used)) = caption_at(rest(lines, pos))
    {
        caption_text = Some(text);
        pos += used;
        pos += count_blank(rest(lines, pos));
    }
    let (mut attr, caption) = build_caption(caption_text.as_deref(), options, parser);
    if form == TableForm::Grid {
        parser.mark_phase2();
        attr.attributes
            .push((GRID_MARK.into(), weavon_ast::Text::default()));
    }
    let empty_head = parts
        .head
        .iter()
        .all(|row| row.cells.iter().all(|cell| cell.content.is_empty()));
    let head_rows = if empty_head { Vec::new() } else { parts.head };
    let table = Table {
        attr,
        caption,
        col_specs: parts.col_specs,
        head: TableHead {
            attr: Attr::default(),
            rows: head_rows,
        },
        bodies: vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body: parts.body,
        }],
        foot: TableFoot {
            attr: Attr::default(),
            rows: parts.foot,
        },
    };
    Some((Block::Table(Box::new(table)), pos))
}

/// The parts of a parsed table, before the caption is added.
pub struct Parts {
    /// One specification for each column.
    pub col_specs: Vec<ColSpec>,
    /// The head rows.
    pub head: Vec<Row>,
    /// The body rows.
    pub body: Vec<Row>,
    /// The foot rows.
    pub foot: Vec<Row>,
}

/// The hidden attribute of a grid table. A cell of a grid table holds blocks,
/// so an image alone in it is a figure; the resolve step removes the mark.
pub const GRID_MARK: &str = "\u{0}grid";

pub fn trim_space(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut lo = 0;
    while lo < bytes.len() && matches!(bytes[lo], b' ' | b'\t' | b'\n' | b'\r') {
        lo += 1;
    }
    let mut hi = bytes.len();
    while hi > lo && matches!(bytes[hi - 1], b' ' | b'\t' | b'\n' | b'\r') {
        hi -= 1;
    }
    s.get(lo..hi).unwrap_or("")
}

fn table_candidate<L: AsRef<str>>(lines: &[L]) -> Option<&[L]> {
    let is_dashes = |line: &L| {
        let bytes = trim_space(line.as_ref()).as_bytes();
        !bytes.is_empty()
            && matches!(bytes[0], b'-' | b':')
            && bytes.iter().all(|&b| matches!(b, b'-' | b' ' | b':'))
    };
    let first = lines.first()?;
    let text = first.as_ref();
    let trimmed = trim_space(text);
    let dash_start = is_dashes(first);
    let caption_first = caption_prefix(trimmed).is_some();
    if !(dash_start
        || text.as_bytes().contains(&b'|')
        || trimmed.starts_with('+')
        || caption_first
        || lines.get(1).is_some_and(is_dashes))
    {
        return None;
    }
    if dash_start {
        return Some(lines);
    }
    let paragraph = |line: &&L| !is_blank(line.as_ref());
    let end = lines.iter().take_while(paragraph).count();
    let next = end + count_blank(rest(lines, end));
    if caption_first && lines.get(next).is_some_and(is_dashes) {
        return Some(lines);
    }
    let end = next + rest(lines, next).iter().take_while(paragraph).count();
    lines.get(..(end + 1).min(lines.len()))
}

/// Returns the lines from `start`, or no lines when `start` is past the end.
pub fn rest<L>(lines: &[L], start: usize) -> &[L] {
    lines.get(start..).unwrap_or(&[])
}

/// Returns true when the line has only spaces.
pub fn is_blank(line: &str) -> bool {
    line.trim_matches(SPACE).is_empty()
}

/// Counts the blank lines at the start of `lines`.
pub fn count_blank<L: AsRef<str>>(lines: &[L]) -> usize {
    lines
        .iter()
        .take_while(|line| is_blank(line.as_ref()))
        .count()
}

/// Counts the leading spaces of a line.
pub fn indent(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ').count()
}

/// Finds a caption paragraph at the start of `lines`. Returns the caption text and the number of lines.
fn caption_at<L: AsRef<str>>(lines: &[L]) -> Option<(String, usize)> {
    let first = lines.first()?.as_ref();
    if indent(first) > 3 {
        return None;
    }
    let body = first.trim_start_matches(SPACE);
    if body.starts_with(":::") {
        return None;
    }
    let text = caption_prefix(body)?;
    // Spaces at the end of a line stay: two of them make a line break.
    let mut parts = vec![text.trim_start_matches(SPACE)];
    let mut used = 1;
    for line in rest(lines, 1) {
        let line = line.as_ref();
        if is_blank(line) {
            break;
        }
        parts.push(line.trim_start_matches(SPACE));
        used += 1;
    }
    Some((parts.join("\n").trim_matches(SPACE).to_string(), used))
}

fn caption_prefix(text: &str) -> Option<&str> {
    text.strip_prefix("Table:")
        .or_else(|| text.strip_prefix("table:"))
        .or_else(|| text.strip_prefix(':'))
}

/// Builds the table attributes and the caption from the caption text.
fn build_caption(
    text: Option<&str>,
    options: &TableOptions,
    parser: &mut dyn CellParser,
) -> (Attr, Caption) {
    let Some(text) = text else {
        return (Attr::default(), Caption::default());
    };
    let (text, attr) = if options.extensions.contains(Extension::TableAttributes) {
        split_attributes(text, parser)
    } else {
        (text, Attr::default())
    };
    let caption = if text.is_empty() {
        Caption::default()
    } else {
        Caption {
            short: None,
            long: vec![Block::Plain(parser.inlines(text))],
        }
    };
    (attr, caption)
}

/// Splits valid `{...}` attributes from the end of a caption text.
fn split_attributes<'a>(text: &'a str, parser: &mut dyn CellParser) -> (&'a str, Attr) {
    if text.ends_with('}') {
        for (index, _) in text.match_indices('{') {
            let Some(candidate) = text.get(index..) else {
                continue;
            };
            if let Some(attr) = parser.attributes(candidate) {
                let before = text.get(..index).unwrap_or("").trim_end_matches(SPACE);
                return (before, attr);
            }
        }
    }
    (text, Attr::default())
}

/// Parses the separator line of a pipe table in a single byte pass.
/// Returns the alignment and the width (dashes and colons) of each column.
pub fn pipe_separator<P: CellParser>(
    line: &str,
    parser: &mut P,
) -> Option<SmallBuf<(Alignment, usize)>> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    // Pre-scan in 256-byte chunks: reject any invalid byte immediately and
    // require both `|` and `-` before allocating any column entries.
    let mut has_pipe = false;
    let mut has_dash = false;
    for chunk in bytes.chunks(256) {
        if !parser.can_read() {
            return None;
        }
        for &b in chunk {
            match b {
                b'|' => has_pipe = true,
                b'-' => has_dash = true,
                b' ' | b'+' | b':' => {}
                _ => return None,
            }
        }
    }
    if !has_pipe || !has_dash {
        return None;
    }
    let mut out = SmallBuf::new((Alignment::AlignDefault, 0));
    has_pipe = false;
    let mut i = 0usize;
    let mut next_check = 256usize;
    // Skip leading spaces, then an optional leading `|` or `+`.
    while i < len && bytes[i] == b' ' {
        i += 1;
        if i >= next_check {
            if !parser.can_read() {
                return None;
            }
            next_check = i + 256;
        }
    }
    if i >= len {
        return None;
    }
    if bytes[i] == b'|' {
        has_pipe = true;
        i += 1;
    } else if bytes[i] == b'+' {
        i += 1;
    }
    loop {
        while i < len && bytes[i] == b' ' {
            i += 1;
            if i >= next_check {
                if !parser.can_read() {
                    return None;
                }
                next_check = i + 256;
            }
        }
        if i >= len {
            break;
        }
        let cell_start = i;
        let left = bytes[i] == b':';
        if left {
            i += 1;
        }
        let dash_start = i;
        while i < len && bytes[i] == b'-' {
            i += 1;
            if i >= next_check {
                if !parser.can_read() {
                    return None;
                }
                next_check = i + 256;
            }
        }
        if i == dash_start {
            return None;
        }
        let right = i < len && bytes[i] == b':';
        if right {
            i += 1;
        }
        let width = i - cell_start;
        while i < len && bytes[i] == b' ' {
            i += 1;
            if i >= next_check {
                if !parser.can_read() {
                    return None;
                }
                next_check = i + 256;
            }
        }
        let align = match (left, right) {
            (true, true) => Alignment::AlignCenter,
            (true, false) => Alignment::AlignLeft,
            (false, true) => Alignment::AlignRight,
            (false, false) => Alignment::AlignDefault,
        };
        out.push((align, width));
        if i >= len {
            break;
        }
        match bytes[i] {
            b'|' => {
                has_pipe = true;
                i += 1;
            }
            b'+' => {
                i += 1;
            }
            _ => return None,
        }
    }
    if !has_pipe || out.as_slice().is_empty() {
        return None;
    }
    Some(out)
}

/// Makes a pipe table row with exactly `count` cells: missing cells are empty and extra cells are dropped.
fn pipe_row<P: CellParser>(
    line: &str,
    cells: &[(usize, usize)],
    count: usize,
    no_backslash: bool,
    parser: &mut P,
) -> Row {
    let mut row_cells = Vec::with_capacity(count);
    for index in 0..count {
        let slice = cells
            .get(index)
            .and_then(|&(s, e)| line.get(s..e))
            .unwrap_or("");
        let trimmed = trim_space(slice);
        let content = if trimmed.is_empty() {
            Vec::new()
        } else {
            vec![Block::Plain(
                parser.plain_trimmed_inlines(trimmed, no_backslash),
            )]
        };
        row_cells.push(Cell {
            attr: Attr::default(),
            align: Alignment::AlignDefault,
            row_span: 1,
            col_span: 1,
            content,
        });
    }
    Row {
        attr: Attr::default(),
        cells: row_cells,
    }
}

/// Parses a pipe table.
pub fn pipe_table<L: AsRef<str>, P: CellParser>(
    lines: &[L],
    options: &TableOptions,
    parser: &mut P,
) -> Option<(Parts, usize)> {
    let header_line = lines.first()?.as_ref();
    if indent(header_line) > 3 {
        return None;
    }
    // The separator check is cheap and fails for most lines, so it comes first.
    let separator_line = lines.get(1)?.as_ref();
    let separator = pipe_separator(separator_line, parser)?;
    let sep = separator.as_slice();
    let raw_html = options.extensions.contains(Extension::RawHtml);
    let tex_math_dollars = options.extensions.contains(Extension::TexMathDollars);
    let count = sep.len();
    let mut cells_buf = SmallBuf::new((0usize, 0usize));
    let header_plain =
        match split_pipes_plain(header_line, raw_html, tex_math_dollars, &mut cells_buf) {
            Some(true) => true,
            Some(false) => return None,
            None => {
                if !split_pipes(header_line, options.extensions, parser, &mut cells_buf) {
                    return None;
                }
                false
            }
        };
    let head = vec![pipe_row(
        header_line,
        cells_buf.as_slice(),
        count,
        header_plain,
        parser,
    )];
    let mut body: Vec<Row> = Vec::with_capacity(lines.len().saturating_sub(2).min(8));
    let mut pos = 2;
    let mut scanned_pi_end = false;
    while let Some(line) = lines.get(pos) {
        if !parser.can_read() {
            return None;
        }
        let line = line.as_ref();
        if is_blank(line) {
            break;
        }
        if let Some(found) = split_pipes_plain(line, raw_html, tex_math_dollars, &mut cells_buf) {
            if !found {
                break;
            }
            body.push(pipe_row(line, cells_buf.as_slice(), count, true, parser));
            pos += 1;
            continue;
        }
        let mut end = pos;
        let mut joined = String::new();
        if raw_html && !scanned_pi_end && (line.len() > 256 || line.as_bytes().contains(&b'<')) {
            let tail = match chunked_rsplit_once_pi(line, parser) {
                Ok(tail) => tail,
                Err(()) => return None,
            };
            if let Some(tail) = tail
                && tail.starts_with(|ch: char| ch.is_ascii_alphabetic())
                && !match chunked_contains_byte(tail.as_bytes(), b'>', parser) {
                    Ok(found) => found,
                    Err(()) => return None,
                }
            {
                for (scanned_lines, next) in lines.at(pos + 1..).iter().enumerate() {
                    if (scanned_lines & 255) == 0 && !parser.can_read() {
                        return None;
                    }
                    let offset = pos + 1 + scanned_lines;
                    let next = next.as_ref();
                    crate::step(next.len() + 1);
                    match chunked_is_blank(next, parser) {
                        Ok(true) => break,
                        Ok(false) => {}
                        Err(()) => return None,
                    }
                    match chunked_contains_byte(next.as_bytes(), b'>', parser) {
                        Ok(true) => {
                            end = offset;
                            for (join_idx, part) in lines.at(pos..=end).iter().enumerate() {
                                if (join_idx & 255) == 0 && !parser.can_read() {
                                    return None;
                                }
                                if !joined.is_empty() {
                                    joined.push('\n');
                                }
                                joined.push_str(part.as_ref());
                            }
                            break;
                        }
                        Ok(false) => {}
                        Err(()) => return None,
                    }
                }
                scanned_pi_end = end == pos;
            }
        }
        let row = if joined.is_empty() { line } else { &joined };
        if !split_pipes(row, options.extensions, parser, &mut cells_buf) {
            break;
        }
        body.push(pipe_row(row, cells_buf.as_slice(), count, false, parser));
        pos = end + 1;
    }
    let used = lines.get(..pos).unwrap_or(&[]);
    let wide = used.iter().any(|line| {
        let s = line.as_ref();
        s.len() > options.columns && s.chars().count() > options.columns
    });
    let total: usize = sep.iter().map(|(_, width)| width).sum();
    let col_specs = sep
        .iter()
        .map(|(align, width)| ColSpec {
            align: *align,
            width: if wide && total > 0 {
                ColWidth::ColWidth(*width as f64 / total as f64)
            } else {
                ColWidth::ColWidthDefault
            },
        })
        .collect();
    let parts = Parts {
        col_specs,
        head,
        body,
        foot: Vec::new(),
    };
    Some((parts, pos))
}

impl Parser {
    pub fn table(&mut self, lines: &[Ln], out: &mut Vec<Block>) -> Option<usize> {
        let first = lines.first()?;
        let b0 = first
            .t()
            .as_bytes()
            .get(first.indent())
            .copied()
            .unwrap_or(0);
        let b1 = lines
            .get(1)
            .and_then(|l| l.t().as_bytes().get(l.indent()).copied())
            .unwrap_or(0);
        let is_table_caption_prefix = matches!(b0, b'T' | b't')
            && first
                .t()
                .get(first.indent()..)
                .is_some_and(|s| s.starts_with("Table:") || s.starts_with("table:"));
        if !matches!(b0, b'+' | b'-' | b':')
            && !matches!(b1, b'-' | b'|' | b':' | b'+')
            && !is_table_caption_prefix
        {
            return None;
        }
        let options = TableOptions {
            extensions: self.exts,
            columns: self.columns,
        };
        if matches!(b0, b'*' | b'-' | b'_')
            && is_hrule(first.t())
            && lines.get(1).is_some_and(|l| l.is_blank())
        {
            return None;
        }
        // Direct pipe-table fast path when neither Grid, Multiline, Simple, nor
        // a leading caption can match (b1 is `|`, `:`, or `+`, and b0 cannot start
        // any other table form or caption).
        if self.ext(Extension::PipeTables)
            && matches!(b1, b'|' | b':' | b'+')
            && !matches!(b0, b'+' | b'-' | b':')
            && !is_table_caption_prefix
        {
            let (parts, used) = pipe_table(lines, &options, self)?;
            let mut pos = used + count_blank(rest(lines, used));
            let mut caption_text = None;
            if self.ext(Extension::TableCaptions)
                && let Some((text, cap_used)) = caption_at(rest(lines, pos))
            {
                caption_text = Some(text);
                pos += cap_used;
                pos += count_blank(rest(lines, pos));
            }
            let (attr, caption) = build_caption(caption_text.as_deref(), &options, self);
            let empty_head = parts
                .head
                .iter()
                .all(|row| row.cells.iter().all(|cell| cell.content.is_empty()));
            let head_rows = if empty_head { Vec::new() } else { parts.head };
            let table = Table {
                attr,
                caption,
                col_specs: parts.col_specs,
                head: TableHead {
                    attr: Attr::default(),
                    rows: head_rows,
                },
                bodies: vec![TableBody {
                    attr: Attr::default(),
                    row_head_columns: 0,
                    head: Vec::new(),
                    body: parts.body,
                }],
                foot: TableFoot {
                    attr: Attr::default(),
                    rows: parts.foot,
                },
            };
            out.push(Block::Table(Box::new(table)));
            return Some(pos.max(1));
        }
        let (block, used) = parse_table_with(lines, &options, self, |form, body, opts, p| {
            (p.cold.try_cold_table)(form, body, opts, p)
        })?;
        out.push(block);
        Some(used.max(1))
    }
}

impl CellParser for Parser {
    fn inlines(&mut self, text: &str) -> Vec<Inline> {
        let t = trim_space(text);
        if t.is_empty() {
            Vec::new()
        } else if ends_with_escape(t) {
            // The text ends without a line break, so its final backslash
            // is text and not an escaped line break.
            vec![self.placeholder(&format!("{t}\\"))]
        } else {
            self.inline_or_placeholder(t)
        }
    }

    fn plain_trimmed_inlines(&mut self, trimmed: &str, no_backslash: bool) -> Vec<Inline> {
        if trimmed.is_empty() {
            Vec::new()
        } else if !no_backslash && ends_with_escape(trimmed) {
            vec![self.placeholder(&format!("{trimmed}\\"))]
        } else if self.depth + 8 < self.max_depth && !self.ext(Extension::RebaseRelativePaths) {
            if let Some(fast) = self.try_parse_plain_trimmed(trimmed, trimmed.len()) {
                return fast;
            }
            if !trimmed
                .as_bytes()
                .iter()
                .any(|&b| matches!(b, b'[' | b'@' | b'\\' | b'$' | b'<' | b'^' | b'{'))
            {
                return self.parse_inlines_skip_plain(trimmed);
            }
            vec![self.placeholder_non_plain(trimmed)]
        } else {
            vec![self.placeholder(trimmed)]
        }
    }

    fn blocks(&mut self, text: &str) -> Vec<Block> {
        let mut lines: Vec<Ln> = text.split('\n').map(|t| Ln::new(t, 0)).collect();
        lines.push(Ln::new("", 0));
        Parser::blocks(self, &lines).unwrap_or_default()
    }

    fn attributes(&mut self, text: &str) -> Option<Attr> {
        self.parse_attr(text.trim_matches(SPACE))
    }

    fn can_read(&mut self) -> bool {
        Parser::can_read(self)
    }

    fn max_table_cells(&self) -> usize {
        self.max_table_cells
    }

    fn fail(&mut self, message: String) {
        Parser::fail(self, weavon_core::Error::App(message.into()));
    }

    fn mark_phase2(&mut self) {
        self.phase2_extra += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CountingParser {
        can_read_calls: usize,
    }

    impl CellParser for CountingParser {
        fn inlines(&mut self, _text: &str) -> Vec<Inline> {
            Vec::new()
        }

        fn blocks(&mut self, _text: &str) -> Vec<Block> {
            Vec::new()
        }

        fn attributes(&mut self, _text: &str) -> Option<Attr> {
            None
        }

        fn can_read(&mut self) -> bool {
            self.can_read_calls += 1;
            true
        }
    }

    #[test]
    fn pipe_separator_rejects_invalid_byte_on_first_chunk() {
        let mut line = String::with_capacity(1024 * 1024 + 2);
        line.push_str("+x");
        line.extend(std::iter::repeat_n('-', 1024 * 1024));
        let mut parser = CountingParser { can_read_calls: 0 };
        assert!(pipe_separator(&line, &mut parser).is_none());
        assert_eq!(parser.can_read_calls, 1);
    }

    #[test]
    fn pipe_separator_requires_pipe_and_dash_and_parses_valid_line() {
        let mut parser = CountingParser { can_read_calls: 0 };
        assert!(pipe_separator("|   |   |", &mut parser).is_none());
        assert!(pipe_separator("---+---", &mut parser).is_none());
        let cols = pipe_separator("|:---|:---:|---:|", &mut parser).expect("valid pipe separator");
        assert_eq!(
            cols.as_slice(),
            &[
                (Alignment::AlignLeft, 4),
                (Alignment::AlignCenter, 5),
                (Alignment::AlignRight, 4),
            ]
        );
    }
}
