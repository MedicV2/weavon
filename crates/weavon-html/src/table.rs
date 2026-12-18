//! Tables: the normalization of rows and spans, and the HTML form.

use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Alignment, Attr, Block, Cell, ColSpec, ColWidth, Inline, Row, Table};
use weavon_core::shared::IntoText as _;
use weavon_core::{Error, Result};

use crate::html::{Attrs, Html};

/// A cell after normalization, with the column where it starts.
struct PlacedCell<'a> {
    column: usize,
    attr: &'a Attr,
    align: Alignment,
    row_span: usize,
    col_span: usize,
    content: &'a [Block],
}

/// A row after normalization.
struct PlacedRow<'a> {
    attr: &'a Attr,
    cells: Vec<PlacedCell<'a>>,
}

/// Places the cells of a group of rows on a grid of `columns` columns.
///
/// A span that leaves the group or the grid is cut, and a cell in the first
/// `row_heads` columns does not span past them. A free grid position gets an
/// empty cell. A cell that has no free position is dropped. The time is
/// linear in the number of cells and grid positions.
fn normalize(rows: &[Row], columns: usize, row_heads: usize) -> Vec<PlacedRow<'_>> {
    #[cfg(test)]
    steps::add(columns);
    let mut covered = vec![0usize; columns];
    let mut out = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let rows_left = rows.len() - index;
        let mut placed = Vec::with_capacity(columns);
        let mut column = 0;
        for cell in &row.cells {
            while column < columns && covered.copy_at(column) > 0 {
                column += 1;
            }
            if column >= columns {
                break;
            }
            let limit = if column < row_heads {
                row_heads.min(columns) - column
            } else {
                columns - column
            };
            let wanted = span(cell.col_span).min(limit);
            let col_span = free_run(covered.at(column..column + wanted));
            let row_span = span(cell.row_span).min(rows_left);
            for slot in covered.at_mut(column..column + col_span) {
                *slot = row_span;
            }
            placed.push(place(cell, column, row_span, col_span));
            column += col_span;
        }
        while column < columns {
            if covered.copy_at(column) == 0 {
                placed.push(PlacedCell {
                    column,
                    attr: &EMPTY_ATTR,
                    align: Alignment::AlignDefault,
                    row_span: 1,
                    col_span: 1,
                    content: &[],
                });
            }
            column += 1;
        }
        for count in &mut covered {
            *count = count.saturating_sub(1);
        }
        out.push(PlacedRow {
            attr: &row.attr,
            cells: placed,
        });
    }
    out
}

/// Returns the number of free positions at the start of `slots`.
fn free_run(slots: &[usize]) -> usize {
    let mut count = 0;
    for &covered in slots {
        #[cfg(test)]
        steps::add(1);
        if covered != 0 {
            break;
        }
        count += 1;
    }
    count
}

static EMPTY_ATTR: Attr = Attr {
    id: weavon_ast::Text::const_new(""),
    classes: Vec::new(),
    attributes: Vec::new(),
};

fn span(value: i64) -> usize {
    usize::try_from(value).unwrap_or(0).max(1)
}

fn place(cell: &Cell, column: usize, row_span: usize, col_span: usize) -> PlacedCell<'_> {
    PlacedCell {
        column,
        attr: &cell.attr,
        align: cell.align,
        row_span,
        col_span,
        content: &cell.content,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GridKind {
    Complex,
    AllBlank,
    Simple,
}

/// Classifies `rows` in a single pass: `Complex` if any row does not form a
/// simple `columns`-wide grid without spans, `AllBlank` if simple and every
/// cell is a default blank cell, or `Simple` otherwise.
fn classify_grid(rows: &[Row], columns: usize) -> GridKind {
    let mut all_blank = true;
    for row in rows {
        if row.cells.len() != columns {
            return GridKind::Complex;
        }
        for cell in &row.cells {
            if cell.row_span > 1 || cell.col_span > 1 {
                return GridKind::Complex;
            }
            if all_blank
                && (!cell.content.is_empty()
                    || !cell.attr.is_empty()
                    || cell.align != Alignment::AlignDefault)
            {
                all_blank = false;
            }
        }
    }
    if all_blank {
        GridKind::AllBlank
    } else {
        GridKind::Simple
    }
}

/// Returns `true` when `rows` already form a simple `columns`-wide grid with no
/// row or column spans, so normalization is the identity transform.
fn is_simple_grid(rows: &[Row], columns: usize) -> bool {
    rows.iter().all(|row| {
        row.cells.len() == columns
            && row
                .cells
                .iter()
                .all(|cell| cell.row_span <= 1 && cell.col_span <= 1)
    })
}

/// Returns `true` when each cell of the rows is a default cell: no content,
/// no attributes, the default alignment and no span. Pandoc leaves out a
/// table head or foot of such rows.
fn all_blank(rows: &[PlacedRow<'_>]) -> bool {
    rows.iter().all(|row| {
        row.cells.iter().all(|cell| {
            cell.content.is_empty()
                && cell.attr.is_empty()
                && cell.align == Alignment::AlignDefault
                && cell.row_span == 1
                && cell.col_span == 1
        })
    })
}

impl Html<'_> {
    #[inline(never)]
    fn try_fast_simple_table(&mut self, table: &Table, depth: usize, extra: &Attrs) -> bool {
        if !extra.is_empty()
            || self.deadline.is_some()
            || self.obfuscating
            || self.slides.is_some()
            || depth + 3 >= self.max_depth
        {
            return false;
        }
        let html5 = self.html5();
        let wraps = self.wraps();
        let limit = if wraps {
            usize::try_from(self.options.columns).unwrap_or(72)
        } else {
            usize::MAX
        };
        let mut buf = std::mem::take(&mut self.math_buf);
        let handled = weavon_html_core::try_render_simple_table_fast(
            &mut self.out,
            &mut buf,
            table,
            self.max_table_cells,
            html5,
            wraps,
            limit,
        );
        self.math_buf = buf;
        handled
    }

    /// Writes a table.
    /// `extra` are attributes after the own attributes of the table.
    #[inline(never)]
    pub(crate) fn table(&mut self, table: &Table, depth: usize, extra: Attrs) -> Result<()> {
        if self.try_fast_simple_table(table, depth, &extra) {
            return Ok(());
        }
        let columns = table.col_specs.len();
        self.check_table_cells(table)?;
        let col_specs = &table.col_specs;
        let has_widths = col_specs
            .iter()
            .any(|spec| matches!(spec.width, ColWidth::ColWidth(_)));
        let total_width: f64 = if has_widths {
            col_specs
                .iter()
                .map(|spec| match spec.width {
                    ColWidth::ColWidth(width) => width,
                    ColWidth::ColWidthDefault => 0.0,
                })
                .sum()
        } else {
            0.0
        };
        // Pandoc computes the attributes of the table after its content.
        let later = if table.attr.is_empty()
            && extra.is_empty()
            && !(has_widths && total_width > 0.0 && total_width < 1.0)
        {
            self.out.text_sized("<table>", 7);
            Vec::new()
        } else {
            let (mut table_attrs, later) = self.warn_later(|w| {
                if has_widths
                    && total_width > 0.0
                    && total_width < 1.0
                    && table.attr.get("style").is_none()
                {
                    let percent = (total_width * 100.0).floor() as i64;
                    let mut attr = table.attr.clone();
                    attr.attributes.insert_at(
                        0,
                        (
                            "style".into_text(),
                            weavon_ast::join_text!("width:", percent, "%;").into(),
                        ),
                    );
                    w.attrs(&attr)
                } else {
                    w.attrs(&table.attr)
                }
            });
            table_attrs.extend(extra);
            self.open("table", &table_attrs);
            later
        };
        self.out.newline();
        if !table.caption.long.is_empty() {
            self.inline_element("caption", &[], |w| w.caption_body(&table.caption, depth))?;
            self.out.newline();
        }
        if has_widths {
            self.table_colgroup(col_specs);
        }
        if !table.head.rows.is_empty() {
            self.table_head(table, columns, depth)?;
        }
        self.table_bodies(table, columns, depth)?;
        if !table.foot.rows.is_empty() {
            self.table_foot(table, columns, depth)?;
        }
        self.out.newline();
        self.out.text_sized("</table>", 8);
        if !later.is_empty() {
            self.report_later(later);
        }
        Ok(())
    }

    fn table_colgroup(&mut self, col_specs: &[ColSpec]) {
        self.out.cr();
        self.out.text_sized("<colgroup>", 10);
        self.out.newline();
        let html5 = self.html5();
        let mut buf = String::with_capacity(16);
        for spec in col_specs {
            self.out.cr();
            match spec.width {
                ColWidth::ColWidth(width) => {
                    let floored = (width * 100.0).floor();
                    buf.clear();
                    if floored.is_finite() && (0.0..=1000.0).contains(&floored) {
                        use std::fmt::Write as _;
                        if html5 {
                            let _ = write!(buf, "width: {}%", floored as u32);
                            self.void_str("col", &[("style", buf.as_str())]);
                        } else {
                            let _ = write!(buf, "{}%", floored as u32);
                            self.void_str("col", &[("width", buf.as_str())]);
                        }
                    } else {
                        let percent = format!("{floored:.0}%");
                        if html5 {
                            let style = weavon_ast::join_text!("width: ", percent);
                            self.void_str("col", &[("style", style.as_str())]);
                        } else {
                            self.void_str("col", &[("width", percent.as_str())]);
                        }
                    }
                }
                ColWidth::ColWidthDefault => {
                    self.out.text_sized("<col />", 7);
                }
            }
        }
        self.out.cr();
        self.out.text_sized("</colgroup>", 11);
        self.out.newline();
    }

    fn table_head(&mut self, table: &Table, columns: usize, depth: usize) -> Result<()> {
        let col_specs = &table.col_specs;
        match classify_grid(&table.head.rows, columns) {
            GridKind::AllBlank => {}
            GridKind::Simple => {
                self.out.cr();
                if table.head.attr.is_empty() {
                    self.out.text_sized("<thead>", 7);
                    self.out.newline();
                    self.rows_raw(&table.head.rows, col_specs, usize::MAX, depth)?;
                    self.out.cr();
                    self.out.text_sized("</thead>", 8);
                } else {
                    let (attrs, head_later) = self.warn_later(|w| w.attrs(&table.head.attr));
                    self.section_element("thead", &attrs, |w| {
                        w.rows_raw(&table.head.rows, col_specs, usize::MAX, depth)
                    })?;
                    self.report_later(head_later);
                }
                self.out.newline();
            }
            GridKind::Complex => {
                let head = normalize(&table.head.rows, columns, 0);
                if !all_blank(&head) {
                    self.out.cr();
                    let (attrs, head_later) = self.warn_later(|w| w.attrs(&table.head.attr));
                    self.section_element("thead", &attrs, |w| {
                        w.rows(&head, col_specs, usize::MAX, depth)
                    })?;
                    self.report_later(head_later);
                    self.out.newline();
                }
            }
        }
        Ok(())
    }

    fn table_bodies(&mut self, table: &Table, columns: usize, depth: usize) -> Result<()> {
        let col_specs = &table.col_specs;
        for body in &table.bodies {
            let row_heads = usize::try_from(body.row_head_columns).unwrap_or(0);
            self.out.cr();
            if body.attr.is_empty() {
                self.out.text_sized("<tbody>", 7);
                self.out.newline();
                if !body.head.is_empty() {
                    if is_simple_grid(&body.head, columns) {
                        self.rows_raw(&body.head, col_specs, usize::MAX, depth)?;
                    } else {
                        let rows = normalize(&body.head, columns, 0);
                        self.rows(&rows, col_specs, usize::MAX, depth)?;
                    }
                    self.out.blankline();
                }
                if !body.body.is_empty() {
                    if is_simple_grid(&body.body, columns) {
                        self.rows_raw(&body.body, col_specs, row_heads, depth)?;
                    } else {
                        let rows = normalize(&body.body, columns, row_heads);
                        self.rows(&rows, col_specs, row_heads, depth)?;
                    }
                }
                self.out.cr();
                self.out.text_sized("</tbody>", 8);
            } else {
                let (attrs, body_later) = self.warn_later(|w| w.attrs(&body.attr));
                self.section_element("tbody", &attrs, |w| {
                    if !body.head.is_empty() {
                        if is_simple_grid(&body.head, columns) {
                            w.rows_raw(&body.head, col_specs, usize::MAX, depth)?;
                        } else {
                            let rows = normalize(&body.head, columns, 0);
                            w.rows(&rows, col_specs, usize::MAX, depth)?;
                        }
                        w.out.blankline();
                    }
                    if !body.body.is_empty() {
                        if is_simple_grid(&body.body, columns) {
                            w.rows_raw(&body.body, col_specs, row_heads, depth)?;
                        } else {
                            let rows = normalize(&body.body, columns, row_heads);
                            w.rows(&rows, col_specs, row_heads, depth)?;
                        }
                    }
                    Ok(())
                })?;
                self.report_later(body_later);
            }
        }
        Ok(())
    }

    fn table_foot(&mut self, table: &Table, columns: usize, depth: usize) -> Result<()> {
        let col_specs = &table.col_specs;
        match classify_grid(&table.foot.rows, columns) {
            GridKind::AllBlank => {}
            GridKind::Simple => {
                if table.foot.attr.is_empty() {
                    self.out.text_sized("<tfoot>", 7);
                    self.out.newline();
                    self.rows_raw(&table.foot.rows, col_specs, 0, depth)?;
                    self.out.cr();
                    self.out.text_sized("</tfoot>", 8);
                } else {
                    let (attrs, foot_later) = self.warn_later(|w| w.attrs(&table.foot.attr));
                    self.section_element("tfoot", &attrs, |w| {
                        w.rows_raw(&table.foot.rows, col_specs, 0, depth)
                    })?;
                    self.report_later(foot_later);
                }
                self.out.newline();
            }
            GridKind::Complex => {
                let foot = normalize(&table.foot.rows, columns, 0);
                if !all_blank(&foot) {
                    let (attrs, foot_later) = self.warn_later(|w| w.attrs(&table.foot.attr));
                    self.section_element("tfoot", &attrs, |w| w.rows(&foot, col_specs, 0, depth))?;
                    self.report_later(foot_later);
                    self.out.newline();
                }
            }
        }
        Ok(())
    }

    /// Returns an error when the grid of the table has more positions than
    /// the limit. Normalization gives each grid position a cell.
    fn check_table_cells(&self, table: &Table) -> Result<()> {
        let rows = table.head.rows.len()
            + table.foot.rows.len()
            + table
                .bodies
                .iter()
                .map(|body| body.head.len() + body.body.len())
                .sum::<usize>();
        if rows.saturating_mul(table.col_specs.len()) > self.max_table_cells {
            return Err(Error::App(
                "The HTML table exceeds the table cell limit.".into_text(),
            ));
        }
        Ok(())
    }

    /// Writes an element whose children each start on a new line.
    fn section_element(
        &mut self,
        name: &str,
        attrs: &[(String, String)],
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.open(name, attrs);
        self.out.newline();
        body(self)?;
        self.out.cr();
        self.close(name);
        Ok(())
    }

    /// Renders a single `<tr>...</tr>` row, preserving Pandoc's warning order.
    fn render_row(
        &mut self,
        attr: &Attr,
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.check_deadline()?;
        self.out.cr();
        let later = if attr.is_empty() {
            self.out.text_sized("<tr>", 4);
            Vec::new()
        } else {
            let (row_attrs, later) = self.warn_later(|w| w.attrs(attr));
            self.open("tr", &row_attrs);
            later
        };
        self.out.newline();
        body(self)?;
        self.out.cr();
        self.out.text_sized("</tr>", 5);
        self.report_later(later);
        Ok(())
    }

    /// Renders already-normalized rows directly without intermediate grid allocation.
    #[inline(never)]
    fn try_fast_raw_row(
        &mut self,
        row: &Row,
        col_specs: &[ColSpec],
        row_heads: usize,
        depth: usize,
    ) -> bool {
        if self.deadline.is_some()
            || self.obfuscating
            || self.slides.is_some()
            || depth + 2 >= self.max_depth
        {
            return false;
        }
        let html5 = self.html5();
        let wraps = self.wraps();
        let limit = if wraps {
            usize::try_from(self.options.columns).unwrap_or(72)
        } else {
            usize::MAX
        };
        let mut buf = std::mem::take(&mut self.math_buf);
        let handled = weavon_html_core::try_render_raw_row_fast(
            &mut self.out,
            &mut buf,
            row,
            col_specs,
            row_heads,
            html5,
            wraps,
            limit,
        );
        self.math_buf = buf;
        handled
    }

    fn rows_raw(
        &mut self,
        rows: &[Row],
        col_specs: &[ColSpec],
        row_heads: usize,
        depth: usize,
    ) -> Result<()> {
        for row in rows {
            if self.try_fast_raw_row(row, col_specs, row_heads, depth) {
                continue;
            }
            self.render_row(&row.attr, |w| {
                for (column, cell) in row.cells.iter().enumerate() {
                    w.render_cell(
                        column,
                        &cell.attr,
                        cell.align,
                        1,
                        1,
                        &cell.content,
                        col_specs,
                        row_heads,
                        depth,
                    )?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Renders rows. A cell is a heading cell when its column is before `row_heads`.
    fn rows(
        &mut self,
        rows: &[PlacedRow<'_>],
        col_specs: &[ColSpec],
        row_heads: usize,
        depth: usize,
    ) -> Result<()> {
        for row in rows {
            self.render_row(row.attr, |w| {
                for cell in &row.cells {
                    w.render_cell(
                        cell.column,
                        cell.attr,
                        cell.align,
                        cell.row_span,
                        cell.col_span,
                        cell.content,
                        col_specs,
                        row_heads,
                        depth,
                    )?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    fn render_plain_cell(
        &mut self,
        is_th: bool,
        open_full: &str,
        align_frag: Option<&str>,
        close_tag: &str,
        inlines: &[Inline],
        depth: usize,
    ) -> Result<()> {
        let cell_depth = self.enter(depth)?;
        let wraps = self.wraps();
        let limit = if wraps {
            usize::try_from(self.options.columns).unwrap_or(72)
        } else {
            usize::MAX
        };
        let mut buf = std::mem::take(&mut self.math_buf);
        let fast_ok = cell_depth < self.max_depth
            && weavon_html_core::try_render_plain_cell_fast(
                &mut self.out,
                &mut buf,
                open_full,
                close_tag,
                inlines,
                wraps,
                limit,
            );
        self.math_buf = buf;
        if fast_ok {
            return Ok(());
        }
        let can_merge_open = align_frag.is_none()
            || !wraps
            || match inlines {
                [Inline::Str(first), Inline::Space | Inline::SoftBreak, ..] => {
                    first
                        .bytes()
                        .all(|b| (0x21..=0x7e).contains(&b) && !matches!(b, b'&' | b'<' | b'>'))
                        && open_full.len() + first.len() <= limit
                }
                _ => false,
            };
        if can_merge_open {
            self.out.text_sized(open_full, open_full.len());
        } else if let Some(frag) = align_frag {
            self.out
                .text_sized_space(if is_th { "<th" } else { "<td" }, 3);
            self.out.text_sized(frag, frag.len());
        }
        self.lone_plain(inlines, cell_depth)?;
        self.out.text_sized(close_tag, 5);
        Ok(())
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the cell, its spans, its content and the column data are separate inputs"
    )]
    fn render_cell(
        &mut self,
        column: usize,
        attr: &Attr,
        cell_align: Alignment,
        row_span: usize,
        col_span: usize,
        content: &[Block],
        col_specs: &[ColSpec],
        row_heads: usize,
        depth: usize,
    ) -> Result<()> {
        self.out.cr();
        let is_th = column < row_heads;
        let name = if is_th { "th" } else { "td" };
        let align = match cell_align {
            Alignment::AlignDefault => col_specs
                .get(column)
                .map_or(Alignment::AlignDefault, |spec| spec.align),
            other => other,
        };
        if attr.is_empty() && col_span <= 1 && row_span <= 1 {
            let (open_full, align_frag): (&str, Option<&str>) = match (is_th, self.html5(), align) {
                (true, true, Alignment::AlignLeft) => (
                    "<th style=\"text-align: left;\">",
                    Some("style=\"text-align: left;\">"),
                ),
                (true, true, Alignment::AlignRight) => (
                    "<th style=\"text-align: right;\">",
                    Some("style=\"text-align: right;\">"),
                ),
                (true, true, Alignment::AlignCenter) => (
                    "<th style=\"text-align: center;\">",
                    Some("style=\"text-align: center;\">"),
                ),
                (false, true, Alignment::AlignLeft) => (
                    "<td style=\"text-align: left;\">",
                    Some("style=\"text-align: left;\">"),
                ),
                (false, true, Alignment::AlignRight) => (
                    "<td style=\"text-align: right;\">",
                    Some("style=\"text-align: right;\">"),
                ),
                (false, true, Alignment::AlignCenter) => (
                    "<td style=\"text-align: center;\">",
                    Some("style=\"text-align: center;\">"),
                ),
                (true, false, Alignment::AlignLeft) => {
                    ("<th align=\"left\">", Some("align=\"left\">"))
                }
                (true, false, Alignment::AlignRight) => {
                    ("<th align=\"right\">", Some("align=\"right\">"))
                }
                (true, false, Alignment::AlignCenter) => {
                    ("<th align=\"center\">", Some("align=\"center\">"))
                }
                (false, false, Alignment::AlignLeft) => {
                    ("<td align=\"left\">", Some("align=\"left\">"))
                }
                (false, false, Alignment::AlignRight) => {
                    ("<td align=\"right\">", Some("align=\"right\">"))
                }
                (false, false, Alignment::AlignCenter) => {
                    ("<td align=\"center\">", Some("align=\"center\">"))
                }
                (true, _, Alignment::AlignDefault) => ("<th>", None),
                (false, _, Alignment::AlignDefault) => ("<td>", None),
            };
            let close_tag = if is_th { "</th>" } else { "</td>" };
            if !self.obfuscating
                && self.slides.is_none()
                && let [Block::Plain(inlines)] = content
            {
                return self
                    .render_plain_cell(is_th, open_full, align_frag, close_tag, inlines, depth);
            }
            if let Some(frag) = align_frag {
                self.out
                    .text_sized_space(if is_th { "<th" } else { "<td" }, 3);
                self.out.text_sized(frag, frag.len());
            } else {
                self.out.text_sized(open_full, 4);
            }
            if let [Block::Plain(inlines)] = content
                && self.slides.is_none()
            {
                let cell_depth = self.enter(depth)?;
                self.lone_plain(inlines, cell_depth)?;
            } else {
                self.blocks(content, depth)?;
            }
            self.out.text_sized(close_tag, 5);
            return Ok(());
        }
        let mut attrs = Vec::new();
        if col_span > 1 {
            attrs.push(("colspan".to_owned(), col_span.to_string()));
        }
        if row_span > 1 {
            attrs.push(("rowspan".to_owned(), row_span.to_string()));
        }
        let align = match align {
            Alignment::AlignLeft => Some("left"),
            Alignment::AlignRight => Some("right"),
            Alignment::AlignCenter => Some("center"),
            Alignment::AlignDefault => None,
        };
        // The alignment comes before the key-value pairs of the cell, or
        // takes the value of a pair with the same key, as in Pandoc.
        let mut pairs: Vec<(weavon_ast::Text, weavon_ast::Text)> = attr.attributes.clone();
        if let Some(align) = align {
            let generated = if self.html5() {
                (
                    weavon_ast::Text::from("style"),
                    weavon_ast::join_text!("text-align: ", align, ";").into(),
                )
            } else {
                (
                    weavon_ast::Text::from("align"),
                    weavon_ast::Text::from(align),
                )
            };
            match pairs.iter_mut().find(|(key, _)| *key == generated.0) {
                Some(pair) if self.html5() => pair.1 = merge_alignment(align, &pair.1).into(),
                Some(pair) => pair.1 = generated.1,
                None => pairs.insert_at(0, generated),
            }
        }
        let cell_attr = Attr::new(attr.id.clone(), attr.classes.clone(), pairs);
        // Pandoc computes the attributes of a cell after its content.
        let (cell_attrs, later) = self.warn_later(|w| w.attrs(&cell_attr));
        attrs.extend(cell_attrs);
        self.inline_element(name, &attrs, |w| w.blocks(content, depth))?;
        self.report_later(later);
        Ok(())
    }
}

/// Returns the `style` value of an aligned HTML5 cell with its own `style`.
/// The `text-align` declaration takes the place of the first one in the
/// style, or comes first. A style that does not parse gives no declarations.
fn merge_alignment(align: &str, style: &str) -> String {
    let mut declarations = css_declarations(style);
    let value = align.to_owned();
    match declarations
        .iter_mut()
        .find(|(property, _)| property == "text-align")
    {
        Some(declaration) => declaration.1 = value,
        None => declarations.insert(0, ("text-align".to_owned(), value)),
    }
    declarations
        .iter()
        .map(|(property, value)| weavon_ast::join_text!(property, ": ", value, ";"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parses the declarations of a `style` value as Pandoc does. Each declaration
/// is a property, a colon and a value, with an optional semicolon and spaces
/// after it. The parse stops at a colon where a property must start. A
/// declaration that starts and does not end makes the result empty.
fn css_declarations(style: &str) -> Vec<(String, String)> {
    let trim = |text: &str| {
        text.trim_matches(|c: char| c.is_ascii_whitespace())
            .to_owned()
    };
    let mut declarations = Vec::new();
    let mut rest = style;
    while !rest.is_empty() && !rest.starts_with(':') {
        let Some((property, after)) = rest.split_once(':') else {
            return Vec::new();
        };
        let end = after.find([':', ';']).unwrap_or(after.len());
        if end == 0 {
            return Vec::new();
        }
        let (value, after) = after.split_at(end);
        declarations.push((trim(property), trim(value)));
        let after = after.strip_prefix(';').unwrap_or(after);
        rest = after.trim_start_matches(|c: char| c.is_ascii_whitespace());
    }
    declarations
}

/// A step counter of `normalize`, only in test builds.
#[cfg(test)]
pub(crate) mod steps {
    use std::cell::Cell;

    thread_local!(static STEPS: Cell<usize> = const { Cell::new(0) });

    pub(crate) fn add(count: usize) {
        STEPS.with(|steps| steps.set(steps.get() + count));
    }

    /// Returns the steps since the last call and sets the counter to zero.
    pub(crate) fn take() -> usize {
        STEPS.with(|steps| steps.replace(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_core::Context;

    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes an aligned cell with these styles as
    /// `style="text-align: right;"` (no declaration), `"text-align: right; a: b;"`
    /// and `"text-align: right; \u{a0}a: \u{a0}b\u{a0};"`.
    #[test]
    fn css_declarations_follow_the_oracle_at_the_edges() {
        let pair = |p: &str, v: &str| (p.to_owned(), v.to_owned());
        assert_eq!(css_declarations("a:;b:c"), vec![]);
        assert_eq!(css_declarations("a::b"), vec![]);
        assert_eq!(css_declarations("a:b; :c"), vec![pair("a", "b")]);
        assert_eq!(
            css_declarations("\u{a0}a:\u{a0}b\u{a0}"),
            vec![pair("\u{a0}a", "\u{a0}b\u{a0}")]
        );
    }

    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> replaces an own `align` pair of an aligned HTML4 cell, and
    /// keeps it as `data-align` in HTML5.
    #[test]
    fn an_aligned_cell_with_an_align_pair() {
        let tree = r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Table","c":[["",[],[]],[null,[]],[[{"t":"AlignRight"},{"t":"ColWidthDefault"}]],[["",[],[]],[]],[[["",[],[]],0,[],[[["",[],[]],[[["",[],[["align","left"]]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"p"}]}]]]]]]],[["",[],[]],[]]]}]}"#;
        let doc = weavon_ast::json::from_json(tree).unwrap();
        let write = |format: &str| {
            crate::writer(format)
                .unwrap()
                .write(
                    &doc,
                    &weavon_core::WriterOptions::default(),
                    &mut weavon_core::Context::pure(),
                )
                .unwrap()
        };
        let table = |cell: &str| {
            weavon_core::Output::Text(
                format!("<table>\n<tbody>\n<tr>\n{cell}\n</tr>\n</tbody>\n</table>").into(),
            )
        };
        assert_eq!(write("html4"), table(r#"<td align="right">p</td>"#));
        assert_eq!(
            write("html"),
            table(r#"<td style="text-align: right;" data-align="left">p</td>"#)
        );
    }

    fn cell(row_span: i64, col_span: i64) -> Cell {
        Cell {
            row_span,
            col_span,
            ..Cell::default()
        }
    }

    fn row(cells: Vec<Cell>) -> Row {
        Row {
            attr: Attr::default(),
            cells,
        }
    }

    fn shape(rows: &[PlacedRow<'_>]) -> Vec<Vec<(usize, usize, usize)>> {
        rows.iter()
            .map(|r| {
                r.cells
                    .iter()
                    .map(|c| (c.column, c.row_span, c.col_span))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn cuts_spans_and_fills_free_positions() {
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes this body as "r" (rowspan 3), "y" (colspan 2),
        // two empty cells, then "z" and "w"; the third cell of the last row is dropped.
        let rows = vec![
            row(vec![cell(3, 1), cell(1, 5)]),
            row(vec![]),
            row(vec![cell(1, 1), cell(1, 1), cell(1, 1)]),
        ];
        let placed = normalize(&rows, 3, 0);
        assert_eq!(
            shape(&placed),
            vec![
                vec![(0, 3, 1), (1, 1, 2)],
                vec![(1, 1, 1), (2, 1, 1)],
                vec![(1, 1, 1), (2, 1, 1)],
            ]
        );
    }

    #[test]
    fn normalization_takes_linear_steps() {
        let steps_for = |count: usize| {
            let rows = vec![row(vec![cell(1, 1); count])];
            steps::take();
            let placed = normalize(&rows, count, 0);
            assert_eq!(placed.first().map(|r| r.cells.len()), Some(count));
            steps::take()
        };
        let small = steps_for(10_000);
        let large = steps_for(40_000);
        // Linear work gives a ratio of 4; the old quadratic scan gave 16.
        assert!(large <= small * 5, "{small} steps, then {large} steps");
        // A wide span scans only the positions that it takes.
        let rows = vec![row(vec![cell(1, i64::MAX); 3])];
        steps::take();
        normalize(&rows, 100_000, 0);
        assert!(steps::take() < 300_100);
    }

    #[test]
    fn a_row_span_stops_at_the_end_of_the_group_and_bad_spans_become_one() {
        let rows = vec![row(vec![cell(5, 0), cell(-1, 1)])];
        assert_eq!(
            shape(&normalize(&rows, 2, 0)),
            vec![vec![(0, 1, 1), (1, 1, 1)]]
        );
        assert_eq!(shape(&normalize(&rows, 0, 0)), vec![Vec::new()]);
    }

    fn write_table(
        rows: usize,
        columns: usize,
        context: &mut Context,
    ) -> Result<weavon_core::Output> {
        let table = Table {
            col_specs: vec![weavon_ast::ColSpec::default(); columns],
            bodies: vec![weavon_ast::TableBody {
                body: vec![row(Vec::new()); rows],
                ..weavon_ast::TableBody::default()
            }],
            ..Table::default()
        };
        let doc = weavon_ast::Pandoc {
            meta: Default::default(),
            blocks: vec![Block::Table(Box::new(table))],
        };
        crate::writer("html")
            .unwrap()
            .write(&doc, &weavon_core::WriterOptions::default(), context)
    }

    /// Review Neon 1.3.4: a sparse table of 10,000 columns and 10,000 empty
    /// rows has 100,000,000 grid positions. The writer stops before it
    /// gives each position a cell.
    #[test]
    fn a_table_grid_past_the_cell_limit_is_an_error() {
        let error = write_table(10_000, 10_000, &mut Context::pure()).unwrap_err();
        assert!(error.to_string().contains("table cell limit"), "{error}");
        let mut context = Context::pure();
        context.limits.max_table_cells = 6;
        assert!(write_table(2, 3, &mut context).is_ok());
        assert!(write_table(3, 3, &mut context).is_err());
    }
}
