use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Alignment, Row, Table};
use weavon_layout::literal;

use super::{Dialect, Piece, Renderer};
use crate::cell_error;

impl Renderer<'_> {
    pub(super) fn table(
        &mut self,
        table: &Table,
        source: Vec<(&Row, usize)>,
        values: Vec<Piece>,
        caption: String,
    ) -> Result<Piece> {
        let x = self.dialect == Dialect::XWiki;
        let width = table.col_specs.len();
        if width == 0 {
            return Ok(Piece::block(caption, 2));
        }
        let caption = if x { String::new() } else { caption };
        let mut values = values.into_iter();
        let mut rows = Vec::new();
        let mut widths = vec![1; width];
        let mut occupied_until = vec![0; width];
        for (r, (source_row, group_end)) in source.into_iter().enumerate() {
            let mut row = Vec::new();
            for (cell, piece) in source_row
                .cells
                .iter()
                .zip(values.by_ref().take(source_row.cells.len()))
            {
                while row.len() < width && occupied_until.copy_at(row.len()) > r {
                    self.pad_row(&mut row, 1)?;
                }
                let column = row.len();
                if column == width {
                    continue;
                }
                let span = span_length(cell.col_span, width - column);
                let span = occupied_until
                    .get(column..column + span)
                    .unwrap_or_default()
                    .iter()
                    .take_while(|&&end| end <= r)
                    .count();
                occupied_until
                    .get_mut(column..column + span)
                    .unwrap_or_default()
                    .fill(r + span_length(cell.row_span, group_end - r));
                let text = if x
                    && (cell.content.len() > 1 || piece.text.contains('\n') || piece.after > 1)
                {
                    weavon_data::concat3("(((", &piece.text, "\n)))")
                } else if x {
                    piece.text
                } else if r < table.head.rows.len() {
                    piece.text.replace('\n', " ")
                } else if cell.content.len() > 1 {
                    let mut text = piece.text;
                    if piece.after > 1 {
                        text.push('\n');
                    }
                    text
                } else {
                    let mut text = piece.text.replace('\n', "\\n");
                    if piece.after > 1 {
                        text.push('\n');
                    }
                    text
                };
                let length = literal(text.replace('\n', " ")).offset();
                let padding = if r >= table.head.rows.len() {
                    match table.col_specs.at(column).align {
                        Alignment::AlignLeft | Alignment::AlignRight => 2,
                        Alignment::AlignCenter => 4,
                        Alignment::AlignDefault => 0,
                    }
                } else {
                    0
                };
                widths[column] = widths[column].max(length + padding);
                row.push((text, length));
                self.pad_row(&mut row, span - 1)?;
            }
            let missing = width - row.len();
            self.pad_row(&mut row, missing)?;
            rows.push(row);
        }
        let has_head = rows
            .first()
            .is_some_and(|row| !row.iter().all(|(text, _)| text.is_empty()))
            && !table.head.rows.is_empty();
        if table.head.rows.is_empty() {
            self.cells = self.cells.checked_sub(width).ok_or_else(cell_error)?;
            rows.insert(0, vec![(String::new(), 0); width]);
        }
        if !x && !has_head && rows.len() > 1 {
            rows[0] = rows[1].clone();
        }
        let mut out = caption;
        for (r, row) in rows.into_iter().enumerate() {
            if r > 0 || !out.is_empty() {
                out.push('\n');
            }
            if x {
                let marker = if r == 0 { "|=" } else { "|" };
                for (column, (cell, _)) in row.into_iter().enumerate() {
                    self.output_size(
                        out.len()
                            .saturating_add(cell.len())
                            .saturating_add(marker.len() + usize::from(column > 0)),
                    )?;
                    if column > 0 {
                        out.push(' ');
                    }
                    out.push_str(marker);
                    out.push_str(&cell);
                }
            } else {
                out.push('|');
                for (column, (cell, length)) in row.into_iter().enumerate() {
                    let align = table.col_specs.at(column).align;
                    let gap = widths.copy_at(column) - length;
                    let left = match align {
                        Alignment::AlignRight => gap,
                        Alignment::AlignCenter => gap / 2,
                        _ => 0,
                    };
                    self.output_size(out.len().saturating_add(cell.len()).saturating_add(gap + 1))?;
                    out.push_str(&" ".repeat(left));
                    out.push_str(&cell);
                    out.push_str(&" ".repeat(gap - left));
                    out.push('|');
                }
                if r == 0 {
                    out.push_str("\n|");
                    for (column, &width) in widths.iter().enumerate() {
                        let align = table.col_specs.at(column).align;
                        let left = matches!(align, Alignment::AlignLeft | Alignment::AlignCenter);
                        let right = matches!(align, Alignment::AlignRight | Alignment::AlignCenter);
                        self.output_size(out.len().saturating_add(width + 1))?;
                        let mut separator = "-".repeat(width);
                        if left {
                            separator.replace_range(..1, ":");
                        }
                        if right {
                            separator.replace_range(width - 1.., ":");
                        }
                        out.push_str(&separator);
                        out.push('|');
                    }
                }
            }
        }
        self.output_size(out.len())?;
        Ok(Piece::block(out, 2))
    }

    fn pad_row(&mut self, row: &mut Vec<(String, usize)>, missing: usize) -> Result<()> {
        self.cells = self.cells.checked_sub(missing).ok_or_else(cell_error)?;
        row.resize_with(row.len() + missing, || (String::new(), 0));
        Ok(())
    }
}

pub(super) fn table_rows(table: &Table) -> Vec<(&Row, usize)> {
    let mut rows = Vec::new();
    // Row spans stop at the end of their row group.
    for group in std::iter::once(table.head.rows.as_slice())
        .chain(
            table
                .bodies
                .iter()
                .flat_map(|body| [body.head.as_slice(), body.body.as_slice()]),
        )
        .chain(std::iter::once(table.foot.rows.as_slice()))
    {
        let end = rows.len() + group.len();
        rows.extend(group.iter().map(|row| (row, end)));
    }
    rows
}

fn span_length(length: i64, max: usize) -> usize {
    usize::try_from(length.max(1))
        .unwrap_or(usize::MAX)
        .min(max)
}
