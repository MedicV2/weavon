use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Alignment, Block, Cell, ColWidth, Row, Table};
use weavon_layout as layout;
use weavon_layout::{Doc, literal};

use super::State;
use super::blocks::textile_native_code;
use crate::{Format, output_limit};

impl<'a, 'd> State<'a, 'd> {
    pub(super) fn table(&mut self, table: &'d Table) -> Result<Doc> {
        let columns = table.col_specs.len();
        if columns == 0 {
            return Ok(Doc::default());
        }
        let mode = match self.format {
            Format::Textile if !native_textile_table(table) => return self.html_table(table),
            Format::Textile => TableMode::Textile,
            Format::Haddock => return self.grid_table(table, true, None),
            Format::Muse
                if columns < 2
                    || table
                        .col_specs
                        .iter()
                        .any(|col| col.width != ColWidth::ColWidthDefault) =>
            {
                return self.grid_table(table, false, None);
            }
            Format::Muse => TableMode::Muse,
            Format::T2t => TableMode::T2t,
            Format::Vimdoc => TableMode::Vimdoc,
            Format::Opml => return Ok(Doc::default()),
        };
        let rows = table
            .head
            .rows
            .iter()
            .map(|row| (row, true))
            .chain(table.bodies.iter().flat_map(|body| {
                body.head
                    .iter()
                    .map(|row| (row, true))
                    .chain(body.body.iter().map(|row| (row, false)))
            }))
            .chain(table.foot.rows.iter().map(|row| (row, false)));
        let mut cells = Vec::new();
        let mut muse_docs: Option<Vec<(*const Cell, Doc)>> =
            (mode == TableMode::Muse).then(Vec::new);
        let mut headers = Vec::new();
        let mut generated = 0usize;
        let mut remaining = self.budget;
        for (row, header) in rows {
            generated = generated.saturating_add(columns.saturating_sub(row.cells.len()));
            if generated > self.context.limits.max_table_cells {
                return Err(crate::BoxError::from(output_limit()));
            }
            let mut rendered = Vec::new();
            for cell in row.cells.iter().take(columns) {
                let doc = self.blocks(&cell.content)?;
                let mut content = doc.render_limited(remaining).ok_or_else(output_limit)?;
                remaining -= content.len();
                if mode == TableMode::T2t {
                    if matches!(cell.content.as_slice(), [Block::Plain(_)])
                        && let Some(stripped) = content.strip_suffix("\\\\\n")
                    {
                        content = stripped.to_owned();
                    }
                    content = content.replace('\n', " ");
                }
                if let Some(docs) = &mut muse_docs {
                    docs.push((std::ptr::from_ref(cell), doc));
                }
                rendered.push(content);
            }
            headers.push(header);
            cells.push(rendered);
        }
        let caption = self
            .blocks(&table.caption.long)?
            .render_limited(remaining)
            .ok_or_else(output_limit)?;
        if let Some(docs) = muse_docs
            && cells.iter().flatten().any(|s| s.contains('\n'))
        {
            return self.grid_table(table, false, Some(docs));
        }
        let mut widths = vec![0usize; columns];
        for row in &mut cells {
            for (width, content) in widths.iter_mut().zip(row.iter()) {
                *width = (*width).max(display_width(content));
            }
            row.resize_with(columns, String::new);
        }
        let aligns = table
            .col_specs
            .iter()
            .map(|spec| spec.align)
            .collect::<Vec<_>>();
        let result = match mode {
            TableMode::Textile => cells
                .iter()
                .zip(&headers)
                .map(|(row, header)| {
                    let mut line = String::from("|");
                    for (i, field) in row.iter().enumerate() {
                        let prefix = if *header {
                            "_. "
                        } else {
                            match aligns.copy_at(i) {
                                Alignment::AlignLeft => "<. ",
                                Alignment::AlignCenter => "=. ",
                                Alignment::AlignRight => ">. ",
                                Alignment::AlignDefault => "",
                            }
                        };
                        line.push_str(prefix);
                        line.push_str(field.trim_end_matches('\n'));
                        line.push('|');
                    }
                    line
                })
                .collect::<Vec<_>>()
                .join("\n"),
            TableMode::T2t => {
                for (width, align) in widths.iter_mut().zip(&aligns) {
                    *width += if *align == Alignment::AlignDefault {
                        0
                    } else if *align == Alignment::AlignCenter {
                        4
                    } else {
                        2
                    };
                }
                self.check_table_width(&widths, cells.len(), 1)?;
                let mut lines = Vec::new();
                if !caption.is_empty() {
                    lines.push(caption);
                }
                for row in cells {
                    lines.push(weavon_data::concat3(
                        "|",
                        &(row
                            .iter()
                            .enumerate()
                            .map(|(i, s)| pad(s, widths.copy_at(i), aligns.copy_at(i)))
                            .collect::<Vec<_>>()
                            .join("|")),
                        "|",
                    ));
                }
                lines.join("\n")
            }
            TableMode::Muse => {
                self.check_table_width(&widths, cells.len(), 4)?;
                let mut lines = Vec::new();
                for (row, header) in cells.iter().zip(&headers) {
                    let rendered = row
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            if i + 1 == columns {
                                s.clone()
                            } else {
                                pad(s, widths.copy_at(i), Alignment::AlignLeft)
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(if *header {
                            " || "
                        } else if headers.first() == Some(&true) {
                            " |  "
                        } else {
                            " | "
                        });
                    lines.push(weavon_data::concat2(" ", &rendered));
                }
                if !caption.is_empty() {
                    lines.push(weavon_data::concat3(" |+ ", &caption, " +|"));
                }
                lines.join("\n")
            }
            TableMode::Vimdoc => self.vim_table(table, &cells, &headers, &caption, widths)?,
        };
        if result.len() > self.budget {
            return Err(crate::BoxError::from(output_limit()));
        }
        Ok(literal(result))
    }

    fn grid_table(
        &mut self,
        table: &'d Table,
        haddock: bool,
        mut prepared: Option<Vec<(*const Cell, Doc)>>,
    ) -> Result<Doc> {
        let mut remaining = self.budget;
        let mut result = weavon_markdown_writer::render_grid_table(
            table,
            self.columns,
            haddock,
            self.context.limits.max_table_cells,
            self.budget,
            |cell| {
                if let Some(prepared) = &mut prepared {
                    let key = std::ptr::from_ref(cell);
                    let doc = prepared
                        .iter()
                        .position(|&(k, _)| k == key)
                        .map(|idx| prepared.swap_remove(idx).1)
                        .unwrap_or_default();
                    return Ok(doc);
                }
                let doc = self.blocks(&cell.content)?;
                let text = doc.render_limited(remaining).ok_or_else(output_limit)?;
                remaining -= text.len();
                Ok(doc)
            },
        )?;
        if haddock {
            let caption = self
                .blocks(&table.caption.long)?
                .render_limited(remaining)
                .ok_or_else(output_limit)?;
            if !caption.is_empty() {
                result.push_str("\n\n");
                result.push_str(&caption);
            }
        }
        if result.len() > self.budget {
            return Err(crate::BoxError::from(output_limit()));
        }
        Ok(literal(result))
    }

    fn check_table_width(&self, widths: &[usize], rows: usize, separator: usize) -> Result<()> {
        let bytes = widths
            .iter()
            .copied()
            .fold(1usize, usize::saturating_add)
            .saturating_add(widths.len().saturating_mul(separator))
            .saturating_mul(rows);
        if bytes > self.budget {
            return Err(crate::BoxError::from(output_limit()));
        }
        Ok(())
    }

    fn html_table(&mut self, table: &'d Table) -> Result<Doc> {
        let columns = table.col_specs.len();
        let rows = table.head.rows.len()
            + table
                .bodies
                .iter()
                .map(|body| body.head.len() + body.body.len())
                .sum::<usize>()
            + table.foot.rows.len();
        if rows.saturating_mul(columns) > self.context.limits.max_table_cells {
            return Err(crate::BoxError::from(output_limit()));
        }

        let mut out = literal("<table>");
        if !table.caption.long.is_empty() {
            let mut caption = Doc::default();
            for block in &table.caption.long {
                caption = caption.above(self.block(block)?);
            }
            out = out.above(literal("<caption>") + caption + literal("</caption>"));
        }
        if table
            .col_specs
            .iter()
            .any(|spec| spec.width != ColWidth::ColWidthDefault)
        {
            for spec in &table.col_specs {
                let percent = match spec.width {
                    ColWidth::ColWidthDefault => 0.0,
                    ColWidth::ColWidth(width) => (width * 100.0).floor(),
                };
                out = out.above(literal(format!("<col width=\"{percent:.0}%\" />")));
            }
        }

        let mut spans = vec![0; columns];
        let mut head = table.head.rows.iter();
        if let Some(row) = head.next()
            && row.cells.iter().any(|cell| !cell.content.is_empty())
        {
            out = out
                .above(literal("<thead>"))
                .above(self.textile_table_row(table, row, &mut spans, "th")?)
                .above(literal("</thead>"));
        }
        out = out.above(literal("<tbody>"));
        for row in head {
            out = out.above(self.textile_table_row(table, row, &mut spans, "td")?);
        }
        for body in &table.bodies {
            spans.fill(0);
            for row in body.head.iter().chain(&body.body) {
                out = out.above(self.textile_table_row(table, row, &mut spans, "td")?);
            }
        }
        spans.fill(0);
        for row in &table.foot.rows {
            out = out.above(self.textile_table_row(table, row, &mut spans, "td")?);
        }
        Ok(out.above(literal("</tbody>")).above(literal("</table>")))
    }

    fn textile_table_row(
        &mut self,
        table: &Table,
        row: &'d Row,
        spans: &mut [i64],
        tag: &str,
    ) -> Result<Doc> {
        let mut out = literal("<tr>");
        let mut cells = row.cells.iter();
        for (column, spec) in table.col_specs.iter().enumerate() {
            let align = match spec.align {
                Alignment::AlignCenter => "center",
                Alignment::AlignRight => "right",
                _ => "left",
            };
            let mut content = Doc::default();
            if spans.copy_at(column) == 0
                && let Some(cell) = cells.next()
            {
                let width = usize::try_from(cell.col_span.max(1)).unwrap_or(usize::MAX);
                let end = column.saturating_add(width).min(spans.len());
                spans[column..end].fill(cell.row_span.max(1));
                content = self.blocks(&cell.content)?;
                content += match cell.content.last() {
                    Some(Block::Para(_)) => layout::cr(),
                    Some(Block::CodeBlock(b)) if textile_native_code(&b.1) => layout::blankline(),
                    _ => Doc::default(),
                };
            }
            spans[column] = spans[column].saturating_sub(1).max(0);
            out = out.above(
                literal(weavon_data::concat5("<", tag, " align=\"", align, "\">"))
                    + content
                    + literal(weavon_data::concat3("</", tag, ">")),
            );
        }
        Ok(out.above(literal("</tr>")))
    }
}

pub(super) fn wrap_cell(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        let doc = layout::hsep(line.split_whitespace().map(literal));
        let line = doc.render(Some(width));
        out.extend(line.split('\n').map(str::to_owned));
    }
    out
}

pub(super) fn display_width(text: &str) -> usize {
    layout::real_length(text)
}

pub(super) fn pad(text: &str, width: usize, align: Alignment) -> String {
    let gap = width.saturating_sub(display_width(text));
    let left = match align {
        Alignment::AlignRight => gap,
        Alignment::AlignCenter => gap / 2,
        _ => 0,
    };
    weavon_data::concat3(&(" ".repeat(left)), text, &(" ".repeat(gap - left)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TableMode {
    Textile,
    Muse,
    T2t,
    Vimdoc,
}

fn native_textile_table(table: &Table) -> bool {
    table.caption.long.is_empty()
        && table.attr.is_empty()
        && table.head.rows.len() <= 1
        && table.foot.rows.is_empty()
        && table.bodies.len() <= 1
        && table
            .col_specs
            .iter()
            .all(|col| col.width == ColWidth::ColWidthDefault)
        && table
            .head
            .rows
            .iter()
            .chain(
                table
                    .bodies
                    .iter()
                    .flat_map(|body| body.head.iter().chain(&body.body)),
            )
            .all(|row| {
                row.attr.is_empty()
                    && row.cells.iter().all(|cell| {
                        cell.attr.is_empty()
                            && cell.row_span == 1
                            && cell.col_span == 1
                            && matches!(
                                cell.content.as_slice(),
                                [] | [Block::Plain(_)] | [Block::Para(_)]
                            )
                    })
            })
}

pub(super) fn relative_width(fraction: f64, columns: usize) -> usize {
    if !fraction.is_finite() || fraction <= 0.0 {
        return 1;
    }
    ((fraction * columns as f64)
        .floor()
        .clamp(1.0, columns as f64) as usize)
        .saturating_sub(3)
        .max(1)
}
