use crate::CrateResult as Result;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Alignment, Block, Cell, ColSpec, Row, Table, TableBody};

use super::{State, t2t_comment, textile_alignment_rank};
use crate::Format;

impl State<'_> {
    pub(super) fn table(
        &mut self,
        lines: &[&str],
        start: usize,
        depth: usize,
    ) -> Result<Option<(usize, Block)>> {
        let format = self.inline.format;
        let mut i = start;
        let mut rows = Vec::new();
        let mut muse_heads = Vec::new();
        let mut cols = Vec::<ColSpec>::new();
        let mut caption = None;
        let mut header = false;
        let mut width = 0;
        let textile_rows = if format == Format::Textile {
            let Some(rows) = textile_rows(lines, start) else {
                return Ok(None);
            };
            rows
        } else {
            Vec::new()
        };
        while let Some(&line) = lines.get(i) {
            if let Some(text) = muse_caption(line).filter(|_| format == Format::Muse) {
                caption = Some(Block::Plain(self.inline.parse(text, depth + 1)?));
                i += 1;
                continue;
            }
            if format == Format::Textile && rows.len() == textile_rows.len() {
                break;
            }
            let mut multiline = None;
            let first = rows.is_empty();
            let row_index = rows.len();
            let end = textile_rows.get(row_index).copied().unwrap_or(i + 1);
            if end > i + 1 {
                multiline = Some(lines.get(i..end).unwrap_or_default().join("\n"));
            }
            let Some((text, heading, separator)) =
                table_row(format, multiline.as_deref().unwrap_or(line))
            else {
                break;
            };
            if heading && !first && format == Format::T2t {
                break;
            }
            let mut row = Row::default();
            let fields = if format == Format::T2t {
                let Some(fields) = t2t_fields(text) else {
                    break;
                };
                fields
            } else if format == Format::Muse {
                muse_fields(text, separator)
            } else {
                text.split(separator).collect()
            };
            i = end;
            for (col, field) in fields.into_iter().enumerate() {
                let (align, value) = match format {
                    Format::Textile => {
                        let (heading, align, value) = textile_field(field.trim());
                        header |= heading && first;
                        (align, value)
                    }
                    Format::T2t => {
                        let left = field.len() - field.trim_start_matches(' ').len();
                        let right = field.len() - field.trim_end_matches(' ').len();
                        let align = match left.cmp(&right) {
                            std::cmp::Ordering::Less => Alignment::AlignLeft,
                            std::cmp::Ordering::Greater => Alignment::AlignRight,
                            std::cmp::Ordering::Equal => Alignment::AlignCenter,
                        };
                        (align, field.trim())
                    }
                    _ => (Alignment::AlignDefault, field.trim()),
                };
                if !(format == Format::T2t && heading) {
                    if let Some(spec) = cols.get_mut(col) {
                        if format == Format::T2t && spec.align != align {
                            spec.align = Alignment::AlignDefault;
                        } else if format == Format::Textile
                            && textile_alignment_rank(align) < textile_alignment_rank(spec.align)
                        {
                            spec.align = align;
                        }
                    } else {
                        cols.push(ColSpec {
                            align: if first || matches!(format, Format::T2t | Format::Textile) {
                                align
                            } else {
                                Alignment::AlignDefault
                            },
                            ..Default::default()
                        });
                    }
                }
                let blocks = if value.is_empty() {
                    vec![]
                } else if format == Format::Textile && value.contains('\n') {
                    let mut blocks = self.blocks(&value.lines().collect::<Vec<_>>(), depth + 1)?;
                    if let [Block::Para(xs)] = blocks.as_mut_slice() {
                        blocks[0] = Block::Plain(std::mem::take(xs));
                    }
                    blocks
                } else {
                    vec![Block::Plain(self.inline.parse(value, depth + 1)?)]
                };
                row.cells.push(Cell {
                    content: blocks,
                    ..Default::default()
                });
            }
            header |= heading && first;
            width = width.max(row.cells.len());
            muse_heads.push(heading && format == Format::Muse);
            rows.push(row);
            if format == Format::T2t {
                while lines.get(i).is_some_and(|s| t2t_comment(s)) {
                    i += 1;
                }
            }
        }
        if format == Format::T2t && header && rows.len() == 1 {
            return Ok(None);
        }
        cols.resize(width, ColSpec::default());
        for row in &mut rows {
            self.padding = self
                .padding
                .checked_sub(width - row.cells.len())
                .ok_or_else(|| crate::app_err("The table needs too many padding cells."))?;
            row.cells.resize_with(width, Cell::default);
        }
        if rows.is_empty() && caption.is_none() {
            return Ok(None);
        }
        let mut table = Table {
            col_specs: cols,
            ..Default::default()
        };
        table.caption.long.extend(caption);
        if format == Format::Muse {
            let mut heads = muse_heads.into_iter();
            let (head, body) = rows
                .into_iter()
                .partition(|_| heads.next().unwrap_or(false));
            table.head.rows = head;
            rows = body;
        } else if header && !rows.is_empty() {
            table.head.rows.push(rows.remove_at(0));
        }
        table.bodies.push(TableBody {
            body: rows,
            ..Default::default()
        });
        Ok(Some((i, Block::Table(Box::new(table)))))
    }
}

fn textile_rows(lines: &[&str], start: usize) -> Option<Vec<usize>> {
    let mut ends = Vec::new();
    let mut i = start;
    while let Some(line) = lines.get(i).filter(|line| !line.trim().is_empty()) {
        let start = line.trim_start().strip_prefix('|')?;
        if start.trim_start().starts_with("^.") || start.trim_start().starts_with("~.") {
            return None;
        }
        while !lines.get(i)?.trim_end().ends_with('|') || lines[i].trim() == "|" {
            i += 1;
            if lines.get(i)?.trim().is_empty() {
                return None;
            }
        }
        i += 1;
        ends.push(i);
    }
    Some(ends)
}

fn textile_field(field: &str) -> (bool, Alignment, &str) {
    let (header, value) = field
        .strip_prefix('_')
        .map_or((false, field), |rest| (true, rest));
    let (align, value) = match value.as_bytes().first() {
        Some(b'>') => (
            Alignment::AlignRight,
            weavon_core::shared::str_from(value, 1),
        ),
        Some(b'<') => (
            Alignment::AlignLeft,
            weavon_core::shared::str_from(value, 1),
        ),
        Some(b'=') => (
            Alignment::AlignCenter,
            weavon_core::shared::str_from(value, 1),
        ),
        _ => (Alignment::AlignDefault, value),
    };
    let mut rest = value;
    loop {
        let suffix = match rest.as_bytes().first() {
            Some(b'{') => rest.split_once('}').map(|(_, rest)| rest),
            Some(b'(') => rest.split_once(')').map(|(_, rest)| rest),
            Some(b'\\' | b'/') => {
                let digits = weavon_core::shared::str_from(rest, 1)
                    .bytes()
                    .take_while(u8::is_ascii_digit)
                    .count();
                (digits != 0).then(|| weavon_core::shared::str_from(rest, 1 + digits))
            }
            _ => None,
        };
        let Some(suffix) = suffix else { break };
        rest = suffix;
    }
    rest.strip_prefix('.')
        .filter(|text| {
            (header || align != Alignment::AlignDefault || rest != field)
                && (text.is_empty() || text.starts_with(char::is_whitespace))
        })
        .map_or((false, Alignment::AlignDefault, field), |text| {
            (header, align, text.trim_start())
        })
}

fn muse_caption(line: &str) -> Option<&str> {
    Some(line.trim().strip_prefix("|+ ")?.strip_suffix(" +|")?.trim())
}

/// Returns the start of each run of `bars` that separates two Muse cells.
/// A separator has white space before it and white space or the line end
/// after it, and closed inline markup does not cover it.
fn muse_separators(line: &str, bars: &str) -> Vec<usize> {
    let candidates: Vec<usize> = line
        .match_indices(bars)
        .map(|(pos, _)| pos)
        .filter(|&pos| {
            let before = line.at(..pos).chars().next_back();
            let after = line.at(pos + bars.len()..).chars().next();
            before.is_some_and(|c| c == ' ' || c == '\t')
                && after.is_none_or(|c| c == ' ' || c == '\t')
        })
        .collect();
    if candidates.is_empty() {
        return candidates;
    }
    let closed = crate::inline::muse_closed_ranges(line);
    candidates
        .into_iter()
        .filter(|&pos| !closed.iter().any(|&(start, end)| start < pos && pos < end))
        .collect()
}

fn muse_fields<'a>(line: &'a str, bars: &str) -> Vec<&'a str> {
    let mut fields = Vec::new();
    let mut start = 0;
    for pos in muse_separators(line, bars) {
        fields.push(line.at(start..pos));
        start = pos + bars.len();
    }
    fields.push(line.at(start..));
    fields
}

fn t2t_fields(mut text: &str) -> Option<Vec<&str>> {
    let mut fields = Vec::new();
    while let Some(pipe) = text.find(" |") {
        let (field, tail) = text.split_at(pipe + 1);
        fields.push(field);
        text = tail.trim_start_matches('|');
        if text.is_empty() {
            return Some(fields);
        }
        if !text.starts_with(' ') {
            return None;
        }
    }
    fields.push(text);
    Some(fields)
}

pub(super) fn table_start(format: Format, line: &str) -> bool {
    if format == Format::Textile {
        line.trim_start().starts_with('|')
    } else if format == Format::Muse {
        muse_caption(line).is_some() || table_row(format, line).is_some()
    } else if format == Format::T2t {
        table_row(format, line).is_some_and(|(text, _, _)| t2t_fields(text).is_some())
    } else {
        false
    }
}

fn table_row(format: Format, line: &str) -> Option<(&str, bool, &'static str)> {
    match format {
        Format::Textile => Some((
            line.trim().strip_prefix('|')?.strip_suffix('|')?,
            false,
            "|",
        )),
        Format::Muse => ["|||", "||", "|"]
            .into_iter()
            .find(|bars| !muse_separators(line, bars).is_empty())
            .map(|bars| (line, bars == "||", bars)),
        Format::T2t => {
            let line = line.trim_start_matches(' ');
            let (line, header) = if line.starts_with("|| ") {
                (weavon_core::shared::str_from(line, 2), true)
            } else {
                (line.strip_prefix('|')?, false)
            };
            let trimmed = line.trim_end_matches(' ');
            let text = if trimmed.ends_with('|') {
                trimmed
            } else {
                line
            };
            line.starts_with(' ').then_some((text, header, "|"))
        }
        _ => None,
    }
}
