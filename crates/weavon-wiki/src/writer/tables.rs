use crate::CrateResult as Result;
use weavon_ast::{Alignment, Block, Row, Table};
use weavon_layout::literal;

use super::{Writer, html_attr};
use crate::{Wiki, cell_error};

impl Writer<'_> {
    fn charge(&mut self, cells: usize) -> Result<()> {
        self.cells_left = self.cells_left.checked_sub(cells).ok_or_else(cell_error)?;
        Ok(())
    }

    pub(super) fn table(&mut self, table: &Table, depth: usize) -> Result<String> {
        self.depth(depth)?;
        let width = table.col_specs.len();
        let mut rows = Vec::new();
        for row in &table.head.rows {
            rows.push((row, width));
        }
        for body in &table.bodies {
            for row in &body.head {
                rows.push((row, width));
            }
            for row in &body.body {
                rows.push((row, usize::try_from(body.row_head_columns).unwrap_or(0)));
            }
        }
        for row in &table.foot.rows {
            rows.push((row, width));
        }
        for (row, _) in &rows {
            for cell in &row.cells {
                let cols = usize::try_from(cell.col_span.max(1)).map_err(|_| cell_error())?;
                let lines = usize::try_from(cell.row_span.max(1)).map_err(|_| cell_error())?;
                self.charge(cols.checked_mul(lines).ok_or_else(cell_error)? - 1)?;
            }
        }
        let caption = if self.wiki == Wiki::Media {
            let mut out = String::new();
            for (index, block) in table.caption.long.iter().enumerate() {
                let prev = self.media_trim_start;
                if index == 0 {
                    self.media_trim_start = false;
                }
                let part = self.block(block, depth);
                self.media_trim_start = prev;
                out.push_str(&part?);
            }
            out
        } else if self.wiki != Wiki::Jira {
            self.blocks(&table.caption.long, depth)?
        } else {
            String::new()
        };
        if self.wiki == Wiki::Media {
            let mut attr = table.attr.clone();
            attr.classes
                .insert(0, weavon_core::shared::text_from("wikitable"));
            let mut out = weavon_data::concat3("{|", &html_attr(&attr), "\n");
            if !caption.trim().is_empty() {
                weavon_data::push3(&mut out, "|+ ", caption.trim_end_matches('\n'), "\n");
            }
            let mut occupancy = vec![0; width];
            for (index, (row, heads)) in rows.iter().enumerate() {
                weavon_data::push3(&mut out, "|-", &html_attr(&row.attr), "\n");
                self.media_row(&mut out, table, row, *heads, &mut occupancy, index, depth)?;
            }
            out.push_str("|}\n\n");
            return Ok(out);
        }
        self.pipe_table(table, &rows, &caption, depth)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the output, the table, the row and the occupancy are separate inputs"
    )]
    fn media_row(
        &mut self,
        out: &mut String,
        table: &Table,
        row: &Row,
        head_columns: usize,
        occupancy: &mut [usize],
        index: usize,
        depth: usize,
    ) -> Result<()> {
        let mut column = 0;
        for cell in &row.cells {
            while column < occupancy.len() && occupancy[column] > index {
                column += 1;
            }
            let marker = if column < head_columns { '!' } else { '|' };
            let align = if cell.align == Alignment::AlignDefault {
                table
                    .col_specs
                    .get(column)
                    .map_or(Alignment::AlignDefault, |c| c.align)
            } else {
                cell.align
            };
            let mut attr = cell.attr.clone();
            if cell.row_span > 1 {
                attr.attributes.push((
                    weavon_core::shared::text_from("rowspan"),
                    cell.row_span.to_string().into(),
                ));
            }
            if cell.col_span > 1 {
                attr.attributes.push((
                    weavon_core::shared::text_from("colspan"),
                    cell.col_span.to_string().into(),
                ));
            }
            if let Some(align) = alignment_name(align) {
                attr.attributes.push((
                    weavon_core::shared::text_from("style"),
                    weavon_core::shared::text_owned(weavon_data::concat3(
                        "text-align: ",
                        align,
                        ";",
                    )),
                ));
            }
            let body = self.blocks(&cell.content, depth)?;
            let body = body.trim_end_matches('\n');
            out.push(marker);
            if !attr.is_empty() {
                out.push_str(&html_attr(&attr));
                out.push('|');
            }
            if !body.is_empty() {
                out.push(' ');
                out.push_str(body);
            }
            out.push('\n');
            let next = column.saturating_add(cell.col_span.max(1) as usize);
            let last = next.min(occupancy.len());
            if column < last {
                occupancy
                    .get_mut(column..last)
                    .unwrap_or_default()
                    .fill(index.saturating_add(cell.row_span.max(1) as usize));
            }
            column = next;
        }
        Ok(())
    }

    fn pipe_table(
        &mut self,
        table: &Table,
        rows: &[(&Row, usize)],
        caption: &str,
        depth: usize,
    ) -> Result<String> {
        let width = table.col_specs.len();
        let mut widths = vec![0; width];
        let mut rendered = Vec::new();
        let mut occupancy = vec![0; width];
        for (index, (row, _)) in rows.iter().enumerate() {
            let mut cells = Vec::new();
            for cell in &row.cells {
                while occupancy.get(cells.len()).is_some_and(|&end| end > index) {
                    cells.push((String::new(), 0));
                }
                let column = cells.len();
                if column == width {
                    break;
                }
                let previous = std::mem::replace(&mut self.in_doku_cell, !self.in_list);
                let state = self.take_doku_state();
                let text = self.blocks(&cell.content, depth);
                self.in_doku_cell = previous;
                (self.doku_quote_depth, self.doku_list_depth) = state;
                let text = text?;
                let body = if matches!(self.wiki, Wiki::Doku | Wiki::Jira) {
                    if let Some(last) = cell.content.last() {
                        self.strip_block_suffix(last, &text)
                    } else {
                        text.trim_end_matches('\n')
                    }
                } else {
                    text.trim_end_matches('\n')
                };
                let body = if self.wiki == Wiki::Doku {
                    let body = if matches!(cell.content.last(), Some(Block::Plain(_))) {
                        body.strip_suffix("\\\\\n").unwrap_or(body)
                    } else {
                        body
                    };
                    let normalized = body.replace("\\\\\n", "\\\\ ");
                    normalized.replace('\n', "\\\\ ")
                } else {
                    body.replace("\n\n", "\n")
                };
                let offset = literal(&body).offset();
                if let Some(spec) = table.col_specs.get(column) {
                    let pad = match spec.align {
                        Alignment::AlignCenter => 4,
                        Alignment::AlignDefault => 0,
                        _ => 2,
                    };
                    widths[column] = widths[column].max(offset + pad);
                }
                cells.push((body, offset));
                let next = column
                    .saturating_add(cell.col_span.max(1) as usize)
                    .min(width);
                occupancy
                    .get_mut(column..next)
                    .unwrap_or_default()
                    .fill(index.saturating_add(cell.row_span.max(1) as usize));
                cells.resize(next, (String::new(), 0));
            }
            let padding = occupancy
                .get(cells.len()..)
                .unwrap_or_default()
                .iter()
                .filter(|&&end| end <= index)
                .count();
            self.charge(padding)?;
            cells.resize(width, (String::new(), 0));
            rendered.push((index == 0 && !table.head.rows.is_empty(), cells));
        }
        let mut out = String::new();
        if !caption.trim().is_empty() {
            let cap = if let Some(last) = table.caption.long.last() {
                self.strip_block_suffix(last, caption)
            } else {
                caption.trim_end()
            };
            weavon_data::push2(&mut out, cap, "\n");
        }
        for (heading, row) in rendered {
            let mark = match (self.wiki, heading) {
                (Wiki::Doku, true) => "^",
                (Wiki::Jira, true) => "||",
                _ => "|",
            };
            out.push_str(mark);
            for (column, (body, offset)) in row.into_iter().enumerate() {
                if self.wiki == Wiki::Jira {
                    out.push(' ');
                    out.push_str(&body);
                    out.push(' ');
                } else {
                    let gap = widths[column].saturating_sub(offset);
                    let left = match table.col_specs[column].align {
                        Alignment::AlignRight => gap,
                        Alignment::AlignCenter => gap / 2,
                        _ => 0,
                    };
                    if self.wiki == Wiki::Doku {
                        self.output_size(
                            out.len()
                                .saturating_add(body.len())
                                .saturating_add(gap)
                                .saturating_add(mark.len() + 2),
                        )?;
                    }
                    out.push_str(&" ".repeat(left));
                    out.push_str(&body);
                    out.push_str(&" ".repeat(gap - left));
                }
                out.push_str(mark);
            }
            out.push('\n');
        }
        out.push('\n');
        Ok(out)
    }
}

fn alignment_name(align: Alignment) -> Option<&'static str> {
    match align {
        Alignment::AlignLeft => Some("left"),
        Alignment::AlignRight => Some("right"),
        Alignment::AlignCenter => Some("center"),
        Alignment::AlignDefault => None,
    }
}
