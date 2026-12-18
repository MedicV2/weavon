//! Tables as `longtable` or floating `tabular` environments.

use weavon_ast::{Alignment, Block, Cell, ColWidth, Inline, Row, Table};
use weavon_core::{CaptionPosition, Result};

use crate::LatexWriter;

/// The nesting levels that one table counts.
const TABLE_LEVELS: usize = 3;

/// One column of the output: its alignment and its width, when the table
/// has widths.
struct Column {
    align: Alignment,
    width: Option<f64>,
    explicit: bool,
}

impl LatexWriter<'_> {
    pub(crate) fn write_table(&mut self, table: &Table) -> Result<()> {
        // One table level uses the stack of several block levels.
        self.enter_levels(TABLE_LEVELS)?;
        let columns = columns(table, self.box_lines);
        let result = self.with_note_marks(|writer| writer.write_table_body(table, &columns));
        self.leave_levels(TABLE_LEVELS);
        result?;
        self.flush_pending_notes();
        Ok(())
    }

    fn write_table_body(&mut self, table: &Table, columns: &[Column]) -> Result<()> {
        let spec = column_spec(columns);
        let unnumbered = table.attr.has_class("unnumbered");
        let floating = table.attr.has_class("float");
        let repeat_caption = table.attr.has_class("repeat-caption");
        // A long caption with no inlines gives no caption, also with a short caption.
        let long_has_inlines = match table.caption.long.as_slice() {
            [] => false,
            [Block::Plain(inlines) | Block::Para(inlines)] => !inlines.is_empty(),
            _ => true,
        };
        let has_caption = long_has_inlines || (!table.attr.id.is_empty() && !unnumbered);
        let caption_above = self.options.table_caption_position == CaptionPosition::CaptionAbove;
        let uncaptioned = !has_caption || unnumbered;
        let has_head = table.head.rows.iter().any(|row| !row.cells.is_empty());
        // Record the caption first when it renders below so footnotes stay in
        // Pandoc's caption -> head -> body/foot order.
        let deferred_caption = if has_caption && !caption_above {
            Some(self.record(|w| w.write_caption(&table.caption, &table.attr.id))?)
        } else {
            None
        };
        self.usage.tables = true;
        if uncaptioned {
            self.out
                .text("{\\def\\LTcaptype{none} % do not increment counter");
            self.out.cr();
        }
        if floating {
            let placement = table.attr.get("latex-placement").unwrap_or_default();
            self.out.text_parts(&["\\begin{table}[", placement, "]"]);
            self.out.cr();
            self.out.text("\\centering");
            if has_caption && caption_above {
                self.out.cr();
                self.write_caption(&table.caption, &table.attr.id)?;
                self.out.text("\\tabularnewline");
            }
            self.out.cr();
            self.out.text_parts(&["\\begin{tabular}", &spec]);
            self.out.cr();
            self.write_table_head(table, columns, has_head)?;
            // Keep the note order the same as the order of the rows.
            self.out.cr();
            self.write_table_body_rows(table, columns)?;
            self.out.cr();
            self.write_table_foot(&table.foot.rows, columns)?;
            self.out.cr();
            self.out.text("\\end{tabular}");
            if let Some(caption) = deferred_caption {
                self.out.cr();
                self.emit(caption);
                self.out.text("\\tabularnewline");
            }
            self.out.cr();
            self.out.text("\\end{table}");
            if uncaptioned {
                self.out.cr();
                self.out.text("}");
            }
            return Ok(());
        }
        self.out.text_parts(&["\\begin{longtable}[]", &spec]);
        if has_caption && caption_above {
            self.out.cr();
            self.write_caption(&table.caption, &table.attr.id)?;
            self.out.ascii("\\tabularnewline");
            self.out.cr();
            self.write_table_head(table, columns, has_head)?;
            self.out.cr();
            self.out.ascii("\\endfirsthead");
            if repeat_caption {
                self.out.cr();
                self.write_repeated_caption(&table.caption)?;
                self.out.ascii("\\tabularnewline");
            }
            if has_head || repeat_caption {
                // The repeated head gives no second note mark.
                let was_repeating = std::mem::replace(&mut self.notes_as_groups, true);
                self.out.cr();
                let res = self.write_table_head(table, columns, has_head);
                self.notes_as_groups = was_repeating;
                res?;
            }
            self.out.cr();
            self.out.ascii("\\endhead");
        } else {
            self.out.cr();
            self.write_table_head(table, columns, has_head)?;
            self.out.cr();
            self.out.ascii("\\endhead");
        }
        if self.beamer {
            // Beamer has no foot that repeats on each page, but Pandoc evaluates
            // foot notes before body rows.
            let foot_rows = if table.foot.rows.is_empty() {
                None
            } else {
                Some(self.record(|w| w.write_rows(&table.foot.rows, columns, false))?)
            };
            self.out.cr();
            self.write_table_body_rows(table, columns)?;
            self.out.cr();
            if let Some(foot) = foot_rows {
                self.out.ascii("\\midrule\\noalign{}");
                self.out.cr();
                self.emit(foot);
                self.out.cr();
            }
            self.out.ascii("\\bottomrule\\noalign{}");
            if let Some(caption) = deferred_caption {
                self.out.cr();
                self.out.ascii("\\tabularnewline");
                self.out.cr();
                self.emit(caption);
            }
            self.out.cr();
            self.out.ascii("\\end{longtable}");
        } else {
            self.out.cr();
            self.write_table_foot(&table.foot.rows, columns)?;
            if let Some(caption) = deferred_caption {
                self.out.cr();
                self.out.ascii("\\tabularnewline");
                self.out.cr();
                self.emit(caption);
            }
            self.out.cr();
            self.out.ascii("\\endlastfoot");
            self.out.cr();
            self.write_table_body_rows(table, columns)?;
            self.out.cr();
            self.out.ascii("\\end{longtable}");
        }
        if uncaptioned {
            self.out.cr();
            self.out.ascii("}");
        }
        Ok(())
    }

    fn write_table_head(
        &mut self,
        table: &Table,
        columns: &[Column],
        has_head: bool,
    ) -> Result<()> {
        self.out.ascii("\\toprule\\noalign{}");
        if has_head {
            self.out.cr();
            self.write_rows(&table.head.rows, columns, true)?;
            self.out.cr();
            self.out.ascii("\\midrule\\noalign{}");
        }
        Ok(())
    }

    fn write_table_foot(&mut self, rows: &[Row], columns: &[Column]) -> Result<()> {
        if !rows.is_empty() {
            self.out.ascii("\\midrule\\noalign{}");
            self.out.cr();
            self.write_rows(rows, columns, false)?;
            self.out.cr();
        }
        self.out.ascii("\\bottomrule\\noalign{}");
        Ok(())
    }

    fn write_table_body_rows(&mut self, table: &Table, columns: &[Column]) -> Result<()> {
        let mut wrote = false;
        for body in &table.bodies {
            if !body.head.is_empty() {
                if wrote {
                    self.out.cr();
                }
                self.write_rows(&body.head, columns, false)?;
                wrote = true;
            }
            if !body.body.is_empty() {
                if wrote {
                    self.out.cr();
                }
                self.write_rows(&body.body, columns, false)?;
                wrote = true;
            }
        }
        Ok(())
    }

    fn write_rows(&mut self, rows: &[Row], columns: &[Column], header: bool) -> Result<()> {
        let any_sized = columns
            .iter()
            .any(|c| c.explicit && c.width.is_some_and(|w| w > 0.0));
        if !any_sized
            && !self.beamer
            && !self.options.prefer_ascii
            && !self
                .options
                .extensions
                .contains(weavon_core::Extension::EmptyParagraphs)
            && !self.skip_invalid
            && !self.in_soul
            && !self.in_caption
            && !self.links_as_spans
            && !self.options.listings
            && self.depth + 3 < self.max_depth
        {
            let cfg = weavon_latex_core::FastLatexConfig {
                wraps: self.options.wrap_text == weavon_core::WrapOption::WrapAuto,
                smart: self.smart,
                can_nest: true,
                plain_code_ok: true,
                plain_math_ok: true,
                plain_link_ok: true,
            };
            if let Some(res) = weavon_latex_core::try_write_simple_table_rows_fast(
                &mut self.out,
                &mut self.escape_buf,
                rows,
                columns.len(),
                cfg,
            ) {
                if res.saw_non_empty {
                    self.empty_line = false;
                }
                if res.saw_code {
                    self.saw_code = true;
                }
                if res.saw_url {
                    self.usage.url = true;
                }
                return Ok(());
            }
        }
        let simple_grid = rows
            .iter()
            .all(|row| row.cells.iter().all(|c| c.row_span <= 1 && c.col_span <= 1));
        if simple_grid {
            let count = columns.len();
            for (row_index, row) in rows.iter().enumerate() {
                if row_index > 0 {
                    self.out.cr();
                }
                let mut wrote_part = false;
                for index in 0..count {
                    if index > 0 {
                        if wrote_part {
                            self.out.space();
                        }
                        self.out.text("&");
                        wrote_part = true;
                    }
                    if let Some(cell) = row.cells.get(index) {
                        let slot = Slot {
                            cell,
                            column: index,
                            span: 1,
                            row_span: 1,
                        };
                        if !wrote_part {
                            let mark = self.out.mark();
                            self.write_cell(&slot, columns, header)?;
                            if self.out.wrote_since(mark) {
                                wrote_part = true;
                            }
                        } else {
                            let sep = self.out.defer_space();
                            let res = self.write_cell(&slot, columns, header);
                            self.out.end_deferred_sep(sep);
                            res?;
                        }
                    }
                }
                self.out.text(" \\\\");
            }
            return Ok(());
        }
        for (row_index, slots) in layout(rows, columns.len()).into_iter().enumerate() {
            if row_index > 0 {
                self.out.cr();
            }
            let mut wrote_part = false;
            for (index, slot) in slots.into_iter().enumerate() {
                if index > 0 {
                    if wrote_part {
                        self.out.space();
                    }
                    self.out.text("&");
                    wrote_part = true;
                }
                if let Some(slot) = slot {
                    if !wrote_part {
                        let mark = self.out.mark();
                        self.write_cell(&slot, columns, header)?;
                        if self.out.wrote_since(mark) {
                            wrote_part = true;
                        }
                    } else {
                        let sep = self.out.defer_space();
                        let res = self.write_cell(&slot, columns, header);
                        self.out.end_deferred_sep(sep);
                        res?;
                    }
                }
            }
            self.out.text(" \\\\");
        }
        Ok(())
    }

    /// Renders the blocks of a cell. A line break in a table with no widths
    /// gives a box of lines.
    fn write_cell_contents(&mut self, cell: &Cell, explicit_widths: bool) -> Result<()> {
        let boxing = self.box_lines || !explicit_widths;
        let was_boxing = std::mem::replace(&mut self.box_lines, boxing);
        let result = self.write_blocks(&cell.content);
        self.box_lines = was_boxing;
        result
    }

    fn write_cell(&mut self, slot: &Slot<'_>, columns: &[Column], header: bool) -> Result<()> {
        let Slot {
            cell,
            column,
            span,
            row_span,
        } = *slot;
        let spanned = &columns[column.min(columns.len().saturating_sub(1))..];
        let first = spanned.first();
        let align = match cell.align {
            Alignment::AlignDefault => first.map_or(Alignment::AlignDefault, |c| c.align),
            other => other,
        };
        let sized = first.is_some_and(|c| c.explicit && c.width.is_some_and(|w| w > 0.0));
        let simple = cell
            .content
            .iter()
            .all(|block| matches!(block, Block::Plain(_) | Block::Para(_)));
        let unboxed_line_break =
            !self.box_lines && blocks_have_line_break(&cell.content, MAX_SCAN_DEPTH);
        let minipage = !header && sized && (!simple || unboxed_line_break) && span == 1;
        let header_minipage = header && sized && span == 1;
        let in_minipage_env = minipage || header_minipage;
        if span > 1 {
            let width: Option<f64> = spanned
                .iter()
                .take(span)
                .map(|c| c.width)
                .sum::<Option<f64>>();
            let left = if column == 0 { "@{}" } else { "" };
            let right = if column + span == columns.len() {
                "@{}"
            } else {
                ""
            };
            let body = match width {
                Some(width) => format!(
                    ">{{{}\\arraybackslash}}p{{(\\linewidth - {}\\tabcolsep) * \\real{{{width:.4}}} + {}\\tabcolsep}}",
                    align_command(align),
                    2 * columns.len().saturating_sub(1),
                    2 * (span - 1)
                ),
                None => align_letter(align).to_string(),
            };
            self.out.text(&format!(
                "\\multicolumn{{{span}}}{{{left}{body}{right}}}{{%"
            ));
            self.out.cr();
        }
        if row_span > 1 {
            let width = if first.is_some_and(|c| c.width.is_some()) {
                "="
            } else {
                "*"
            };
            self.usage.multirow = true;
            let alignment = match align {
                Alignment::AlignCenter => "\\centering\\arraybackslash ",
                Alignment::AlignRight => "\\raggedright\\arraybackslash ",
                _ => "",
            };
            self.out
                .text(&format!("\\multirow{{{row_span}}}{{{width}}}{{{alignment}"));
        }
        if header_minipage {
            self.out
                .text_parts(&["\\begin{minipage}[b]{\\linewidth}", align_command(align)]);
            self.out.cr();
        }
        if minipage {
            self.out
                .text_parts(&["\\begin{minipage}[t]{\\linewidth}", align_command(align)]);
            self.out.cr();
        }
        // Display math needs a minipage in a cell, and a cell with no width
        // around it writes inline math also in a minipage.
        let inline_math = !in_minipage_env || self.box_lines;
        let was_in_cell = std::mem::replace(&mut self.in_cell, inline_math);
        let was_in_env = std::mem::replace(&mut self.in_minipage_env, in_minipage_env);
        let result = self.write_cell_contents(cell, first.is_some_and(|c| c.explicit));
        self.in_cell = was_in_cell;
        self.in_minipage_env = was_in_env;
        result?;
        if unboxed_line_break && in_minipage_env {
            self.out.text("\\strut");
        }
        if minipage {
            self.out.cr();
            self.out.text("\\end{minipage}");
        }
        if header_minipage {
            self.out.cr();
            self.out.text("\\end{minipage}");
        }
        if row_span > 1 {
            self.out.text("}");
        }
        if span > 1 {
            self.out.text("}");
        }
        Ok(())
    }
}

fn columns(table: &Table, boxing: bool) -> Vec<Column> {
    let count = table.col_specs.len();
    let explicit = table
        .col_specs
        .iter()
        .any(|spec| matches!(spec.width, ColWidth::ColWidth(_)));
    let all_simple = explicit || all_cells_simple(table, boxing);
    table
        .col_specs
        .iter()
        .map(|spec| {
            let width = match spec.width {
                ColWidth::ColWidth(width) => Some(width),
                ColWidth::ColWidthDefault if explicit => Some(0.0),
                ColWidth::ColWidthDefault if !all_simple && count > 0 => Some(1.0 / count as f64),
                ColWidth::ColWidthDefault => None,
            };
            Column {
                align: spec.align,
                width,
                explicit,
            }
        })
        .collect()
}

/// The nesting depth that the search for a line break looks into.
const MAX_SCAN_DEPTH: usize = 64;

/// Returns `true` when inlines hold a line break, also in notes.
fn inlines_have_line_break(inlines: &[Inline], depth: usize) -> bool {
    let Some(next) = depth.checked_sub(1) else {
        return false;
    };
    for inline in inlines {
        match inline {
            Inline::LineBreak => return true,
            Inline::Str(_)
            | Inline::Space
            | Inline::SoftBreak
            | Inline::Code(_)
            | Inline::Math(..)
            | Inline::RawInline(_) => {}
            Inline::Emph(inner)
            | Inline::Underline(inner)
            | Inline::Strong(inner)
            | Inline::Strikeout(inner)
            | Inline::Superscript(inner)
            | Inline::Subscript(inner)
            | Inline::SmallCaps(inner)
            | Inline::Quoted(_, inner) => {
                if inlines_have_line_break(inner, next) {
                    return true;
                }
            }
            Inline::Cite(b) => {
                if b.0.iter().any(|c| {
                    inlines_have_line_break(&c.prefix, next)
                        || inlines_have_line_break(&c.suffix, next)
                }) || inlines_have_line_break(&b.1, next)
                {
                    return true;
                }
            }
            Inline::Link(b) | Inline::Image(b) => {
                if inlines_have_line_break(&b.1, next) {
                    return true;
                }
            }
            Inline::Span(b) => {
                if inlines_have_line_break(&b.1, next) {
                    return true;
                }
            }
            Inline::Note(blocks) => {
                if blocks_have_line_break(blocks, next) {
                    return true;
                }
            }
        }
    }
    false
}

/// Returns `true` when blocks hold a line break, also in notes.
fn blocks_have_line_break(blocks: &[Block], depth: usize) -> bool {
    let Some(next) = depth.checked_sub(1) else {
        return false;
    };
    for block in blocks {
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                if inlines_have_line_break(inlines, next) {
                    return true;
                }
            }
            Block::LineBlock(lines) => {
                if lines.iter().any(|l| inlines_have_line_break(l, next)) {
                    return true;
                }
            }
            Block::Header(b) => {
                if inlines_have_line_break(&b.2, next) {
                    return true;
                }
            }
            Block::BlockQuote(inner) => {
                if blocks_have_line_break(inner, next) {
                    return true;
                }
            }
            Block::Div(b) => {
                if blocks_have_line_break(&b.1, next) {
                    return true;
                }
            }
            Block::Figure(b) => {
                if blocks_have_line_break(&b.2, next)
                    || blocks_have_line_break(&b.1.long, next)
                    || b.1
                        .short
                        .as_deref()
                        .is_some_and(|s| inlines_have_line_break(s, next))
                {
                    return true;
                }
            }
            Block::BulletList(items) => {
                if items.iter().any(|item| blocks_have_line_break(item, next)) {
                    return true;
                }
            }
            Block::OrderedList(b) => {
                if b.1.iter().any(|item| blocks_have_line_break(item, next)) {
                    return true;
                }
            }
            Block::DefinitionList(items) => {
                if items.iter().any(|(term, defs)| {
                    inlines_have_line_break(term, next)
                        || defs.iter().any(|d| blocks_have_line_break(d, next))
                }) {
                    return true;
                }
            }
            Block::Table(table) => {
                let row_has = |rows: &[Row]| {
                    rows.iter().any(|r| {
                        r.cells
                            .iter()
                            .any(|c| blocks_have_line_break(&c.content, next))
                    })
                };
                if blocks_have_line_break(&table.caption.long, next)
                    || table
                        .caption
                        .short
                        .as_deref()
                        .is_some_and(|s| inlines_have_line_break(s, next))
                    || row_has(&table.head.rows)
                    || row_has(&table.foot.rows)
                    || table
                        .bodies
                        .iter()
                        .any(|b| row_has(&b.head) || row_has(&b.body))
                {
                    return true;
                }
            }
            Block::CodeBlock(_) | Block::RawBlock(_) | Block::HorizontalRule => {}
        }
    }
    false
}

fn all_cells_simple(table: &Table, boxing: bool) -> bool {
    let simple = |cell: &Cell| match cell.content.as_slice() {
        [] => true,
        [Block::Plain(_) | Block::Para(_)] if boxing => true,
        [Block::Plain(inlines) | Block::Para(inlines)] => {
            for inline in inlines {
                match inline {
                    Inline::Str(_)
                    | Inline::Space
                    | Inline::SoftBreak
                    | Inline::Code(_)
                    | Inline::Math(..)
                    | Inline::RawInline(_) => {}
                    Inline::LineBreak => return false,
                    _ => {
                        if inlines_have_line_break(std::slice::from_ref(inline), MAX_SCAN_DEPTH) {
                            return false;
                        }
                    }
                }
            }
            true
        }
        _ => false,
    };
    let count = table.col_specs.len();
    let check_rows = |rows: &[Row]| {
        for row in rows {
            for (idx, cell) in row.cells.iter().enumerate() {
                if cell.row_span > 1 || cell.col_span > 1 {
                    return layout(rows, count)
                        .iter()
                        .flatten()
                        .flatten()
                        .all(|slot| simple(slot.cell));
                }
                if idx < count && !simple(cell) {
                    return false;
                }
            }
        }
        true
    };
    check_rows(&table.head.rows)
        && check_rows(&table.foot.rows)
        && table
            .bodies
            .iter()
            .all(|body| check_rows(&body.head) && check_rows(&body.body))
}

/// A cell at its place in the grid of the table.
#[derive(Clone, Copy)]
struct Slot<'t> {
    cell: &'t Cell,
    column: usize,
    span: usize,
    row_span: i64,
}

/// Places the cells of rows on a grid of `count` columns, as Pandoc
/// normalizes a table. Each row gives one entry for each cell start, and
/// `None` for a place that a row span covers or that has no cell. Cells
/// after the last column are dropped.
fn layout(rows: &[Row], count: usize) -> Vec<Vec<Option<Slot<'_>>>> {
    let mut covered: Vec<i64> = vec![0; count];
    let mut out = Vec::with_capacity(rows.len());
    for (row_index, row) in rows.iter().enumerate() {
        let remaining = i64::try_from(rows.len() - row_index).unwrap_or(i64::MAX);
        let mut slots = Vec::new();
        let mut column = 0usize;
        let mut source = row.cells.iter();
        while column < count {
            if let Some(slot) = covered.get_mut(column)
                && *slot > 0
            {
                *slot -= 1;
                slots.push(None);
                column += 1;
                continue;
            }
            let Some(cell) = source.next() else {
                slots.push(None);
                column += 1;
                continue;
            };
            let row_span = cell.row_span.min(remaining);
            let span = usize::try_from(cell.col_span.max(1))
                .unwrap_or(1)
                .min(count - column)
                .max(1);
            if row_span > 1 {
                for slot in covered.iter_mut().skip(column).take(span) {
                    *slot = row_span - 1;
                }
            }
            slots.push(Some(Slot {
                cell,
                column,
                span,
                row_span,
            }));
            column += span;
        }
        out.push(slots);
    }
    out
}

fn column_spec(columns: &[Column]) -> String {
    if columns.is_empty() {
        return "{@{}l@{}}".to_owned();
    }
    if columns.iter().all(|c| c.width.is_none()) {
        let letters: String = columns.iter().map(|c| align_letter(c.align)).collect();
        return format!("{{@{{}}{letters}@{{}}}}");
    }
    let separators = 2 * columns.len().saturating_sub(1);
    let lines: Vec<String> = columns
        .iter()
        .map(|c| {
            format!(
                "  >{{{}\\arraybackslash}}p{{(\\linewidth - {separators}\\tabcolsep) * \\real{{{:.4}}}}}",
                align_command(c.align),
                c.width.unwrap_or(0.0)
            )
        })
        .collect();
    format!("{{@{{}}\n{}@{{}}}}", lines.join("\n"))
}

fn align_letter(align: Alignment) -> char {
    match align {
        Alignment::AlignLeft | Alignment::AlignDefault => 'l',
        Alignment::AlignRight => 'r',
        Alignment::AlignCenter => 'c',
    }
}

fn align_command(align: Alignment) -> &'static str {
    match align {
        Alignment::AlignLeft | Alignment::AlignDefault => "\\raggedright",
        Alignment::AlignRight => "\\raggedleft",
        Alignment::AlignCenter => "\\centering",
    }
}
