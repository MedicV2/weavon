//! Tables: simple, pipe, multiline and grid tables, and the HTML form.

use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};
mod grid;

use grid::grid_span_lines;
use weavon_ast::SortCold as _;

use crate::Result;
use weavon_ast::{Alignment, Attr, Block, Cell, ColWidth, Inline, Row, Table, Text};
use weavon_core::{Extension, LogMessage};
use weavon_layout::{
    Doc, blankline, cblock, chomp, cr, empty, lblock, literal, nest, nowrap, rblock, real_length,
    vfill,
};

use crate::W;

/// The cells of a table in a plain grid: one header row and the body rows.
struct Grid<'t> {
    aligns: Vec<Alignment>,
    widths: Vec<f64>,
    head: Option<Vec<&'t Cell>>,
    body: Vec<Vec<&'t Cell>>,
    /// The index in `body` of the first row of the table foot.
    foot_start: Option<usize>,
    has_spans: bool,
}

fn grid(table: &Table) -> Grid<'_> {
    let aligns = table.col_specs.iter().map(|spec| spec.align).collect();
    let widths = table
        .col_specs
        .iter()
        .map(|spec| match spec.width {
            ColWidth::ColWidth(w) => w,
            ColWidth::ColWidthDefault => 0.0,
        })
        .collect();
    let all_rows = table
        .head
        .rows
        .iter()
        .chain(
            table
                .bodies
                .iter()
                .flat_map(|b| b.head.iter().chain(b.body.iter())),
        )
        .chain(table.foot.rows.iter());
    let has_spans = all_rows
        .flat_map(|row| row.cells.iter())
        .any(|cell| cell.row_span != 1 || cell.col_span != 1);
    let mut head_rows: Vec<Vec<&Cell>> = table
        .head
        .rows
        .iter()
        .map(|r| r.cells.iter().collect())
        .collect();
    let mut body: Vec<Vec<&Cell>> = Vec::new();
    for section in &table.bodies {
        for row in section.head.iter().chain(section.body.iter()) {
            body.push(row.cells.iter().collect());
        }
    }
    let foot_start = (!table.foot.rows.is_empty()).then_some(body.len());
    for row in &table.foot.rows {
        body.push(row.cells.iter().collect());
    }
    let head = if head_rows.is_empty() {
        None
    } else {
        Some(head_rows.remove_at(0))
    };
    Grid {
        aligns,
        widths,
        head,
        body,
        foot_start,
        has_spans,
    }
}

/// A cell at its first row and column of the table grid.
struct Placed<'t> {
    cell: &'t Cell,
    row: usize,
    col: usize,
    cols: usize,
}

/// A table on its grid of rows and columns, for the forms that show spans.
struct Layout<'t> {
    cells: Vec<Placed<'t>>,
    /// The index in `cells` of the cell that covers each row and column.
    owner: Vec<Vec<Option<usize>>>,
    head_rows: usize,
    /// The first row of the table foot.
    foot_start: Option<usize>,
}

/// Places each cell at the first free column of its row. A span stops at
/// the end of its table section, at the row-head column boundary, and at a
/// column that a cell above covers.
fn layout(table: &Table, columns: usize) -> Layout<'_> {
    let mut sections: Vec<(Vec<&Row>, usize)> = vec![(table.head.rows.iter().collect(), 0)];
    for body in &table.bodies {
        if !body.head.is_empty() {
            sections.push((body.head.iter().collect(), 0));
        }
        let row_head = usize::try_from(body.row_head_columns)
            .unwrap_or(0)
            .min(columns);
        sections.push((body.body.iter().collect(), row_head));
    }
    sections.push((table.foot.rows.iter().collect(), 0));
    let foot_rows = table.foot.rows.len();
    let mut out = Layout {
        cells: Vec::new(),
        owner: Vec::new(),
        head_rows: table.head.rows.len(),
        foot_start: None,
    };
    for (rows, row_head) in &sections {
        let start = out.owner.len();
        out.owner.extend(rows.iter().map(|_| vec![None; columns]));
        for (offset, row) in rows.iter().enumerate() {
            let r = start + offset;
            let mut c = 0;
            for cell in &row.cells {
                while out.owner.at(r).get(c).is_some_and(Option::is_some) {
                    c += 1;
                }
                if c >= columns {
                    break;
                }
                let limit = if c < *row_head { *row_head } else { columns };
                let wanted = usize::try_from(cell.col_span).unwrap_or(1).max(1);
                let cols = out.owner.at(r)[c..limit]
                    .iter()
                    .take(wanted)
                    .take_while(|o| o.is_none())
                    .count();
                let span_rows = usize::try_from(cell.row_span).unwrap_or(1).max(1);
                let span_rows = span_rows.min(rows.len() - offset);
                let index = out.cells.len();
                for line in out.owner.at_mut(r..r + span_rows) {
                    for slot in line.at_mut(c..c + cols) {
                        slot.get_or_insert(index);
                    }
                }
                out.cells.push(Placed {
                    cell,
                    row: r,
                    col: c,
                    cols,
                });
                c += cols;
            }
        }
    }
    if foot_rows > 0 {
        out.foot_start = Some(out.owner.len() - foot_rows);
    }
    out
}

impl<'t> Layout<'t> {
    /// The cell that starts at a position, else `blank`: the first row is
    /// the header and the other rows are the body.
    fn positions<'a>(&self, g: &Grid<'a>, blank: &'a Cell) -> Grid<'a>
    where
        't: 'a,
    {
        let rows: Vec<Vec<&'a Cell>> = self
            .owner
            .iter()
            .enumerate()
            .map(|(r, line)| {
                line.iter()
                    .enumerate()
                    .map(|(c, slot)| match slot.map(|i| self.cells.at(i)) {
                        Some(p) if p.row == r && p.col == c => p.cell,
                        _ => blank,
                    })
                    .collect()
            })
            .collect();
        let mut rows = rows.into_iter();
        let head = if self.head_rows > 0 {
            rows.next()
        } else {
            None
        };
        Grid {
            aligns: g.aligns.clone(),
            widths: g.widths.clone(),
            head,
            body: rows.collect(),
            foot_start: self.foot_start.map(|f| f - usize::from(self.head_rows > 0)),
            has_spans: false,
        }
    }

    /// Returns `true` when two positions belong to one cell.
    fn same(&self, row: usize, a: usize, b: usize) -> bool {
        let line = self.owner.at(row);
        line.at(a).is_some() && line.copy_at(a) == line.copy_at(b)
    }
}

/// The lines of each cell of one row.
type RowLines = Vec<Vec<Text>>;

/// The documents of the header cells and of the body cells.
type CellDocs = (Option<Vec<Doc>>, Vec<Vec<Doc>>);

/// Renders a cell document as lines at a width.
fn doc_lines(doc: &Doc, width: Option<usize>) -> Vec<Text> {
    let text = doc.render(width);
    let text = text.strip_suffix('\n').unwrap_or(&text);
    if text.is_empty() {
        Vec::new()
    } else {
        text.split('\n').map(Text::new).collect()
    }
}

/// Fits the natural widths of grid columns within a line of `columns`
/// characters.
fn fit_grid_widths(natural: &[usize], columns: usize) -> Vec<usize> {
    fit_widths(natural, columns.saturating_sub(3 * natural.len() + 1))
}

/// Fits the natural widths within `room` characters. Give each long column
/// the same share and redistribute the room that short columns do not use.
fn fit_widths(natural: &[usize], mut room: usize) -> Vec<usize> {
    let mut remaining = natural.len();
    let mut sorted = natural.to_vec();
    sorted.sort_cold();
    for width in sorted {
        let share = room / remaining;
        if width > share {
            break;
        }
        room -= width;
        remaining -= 1;
    }
    let share = room.checked_div(remaining).unwrap_or(usize::MAX);
    natural.iter().map(|width| (*width).min(share)).collect()
}

/// Renders a grid table with cell text supplied by the calling writer.
///
/// Set `header_rule` to mark the header with an equals sign. Muse uses a
/// regular row separator. Table feet use equals signs in both formats.
///
/// # Errors
///
/// Returns an error if the table exceeds a limit or the cell writer fails.
pub fn render_grid_table<'t>(
    table: &'t Table,
    columns: usize,
    header_rule: bool,
    max_table_cells: usize,
    output_limit: usize,
    mut render_cell: impl FnMut(&'t Cell) -> weavon_core::Result<Doc>,
) -> weavon_core::Result<Text> {
    let column_count = table.col_specs.len();
    if column_count == 0 {
        return Ok(Text::default());
    }
    let rows = table.head.rows.len()
        + table
            .bodies
            .iter()
            .map(|body| body.head.len() + body.body.len())
            .sum::<usize>()
        + table.foot.rows.len();
    if rows.saturating_mul(column_count) > max_table_cells {
        return Err(crate::table_size_error());
    }
    let placed = layout(table, column_count);
    let mut docs = Vec::with_capacity(placed.cells.len());
    for cell in &placed.cells {
        docs.push(render_cell(cell.cell)?);
    }
    grid_span_lines(
        &grid(table),
        &placed,
        &docs,
        columns.min(crate::MAX_RUN),
        false,
        header_rule,
        output_limit,
    )
    .map(|lines| lines.join("\n").into_text())
    .map_err(Into::into)
}

/// The plain-text table forms.
#[derive(Clone, Copy)]
enum Kind {
    Simple,
    Pipe,
    Multiline,
    Grid,
}

/// Returns `true` when the cell holds at most one `Plain` or `Para` block
/// without any hard line break (unless `breaks_as_spaces` turns breaks into
/// spaces). Checks inline containers and note bodies recursively.
fn is_simple_cell(cell: &Cell, breaks_as_spaces: bool) -> bool {
    let inlines = match cell.content.as_slice() {
        [] => return true,
        [Block::Plain(inlines) | Block::Para(inlines)] => inlines,
        _ => return false,
    };
    if breaks_as_spaces {
        return true;
    }
    enum Work<'a> {
        Inlines(&'a [Inline]),
        Blocks(&'a [Block]),
    }
    let mut stack = vec![Work::Inlines(inlines)];
    while let Some(item) = stack.pop() {
        match item {
            Work::Inlines(list) => {
                for inline in list {
                    match inline {
                        Inline::LineBreak => return false,
                        Inline::Emph(c)
                        | Inline::Underline(c)
                        | Inline::Strong(c)
                        | Inline::Strikeout(c)
                        | Inline::Superscript(c)
                        | Inline::Subscript(c)
                        | Inline::SmallCaps(c)
                        | Inline::Quoted(_, c) => stack.push(Work::Inlines(c)),
                        Inline::Link(b) | Inline::Image(b) => stack.push(Work::Inlines(&b.1)),
                        Inline::Span(b) => stack.push(Work::Inlines(&b.1)),
                        Inline::Cite(b) => {
                            for cit in &b.0 {
                                stack.push(Work::Inlines(&cit.prefix));
                                stack.push(Work::Inlines(&cit.suffix));
                            }
                            stack.push(Work::Inlines(&b.1));
                        }
                        Inline::Note(blocks) => stack.push(Work::Blocks(blocks)),
                        _ => {}
                    }
                }
            }
            Work::Blocks(blocks) => {
                for block in blocks {
                    match block {
                        Block::Plain(c) | Block::Para(c) => stack.push(Work::Inlines(c)),
                        Block::LineBlock(lines) => {
                            for line in lines {
                                stack.push(Work::Inlines(line));
                            }
                        }
                        Block::Header(b) => stack.push(Work::Inlines(&b.2)),
                        Block::BlockQuote(bs) => stack.push(Work::Blocks(bs)),
                        Block::BulletList(items) => {
                            for item in items {
                                stack.push(Work::Blocks(item));
                            }
                        }
                        Block::OrderedList(b) => {
                            for item in &b.1 {
                                stack.push(Work::Blocks(item));
                            }
                        }
                        Block::DefinitionList(items) => {
                            for (term, defs) in items {
                                stack.push(Work::Inlines(term));
                                for def in defs {
                                    stack.push(Work::Blocks(def));
                                }
                            }
                        }
                        Block::Div(b) => stack.push(Work::Blocks(&b.1)),
                        Block::Figure(b) => {
                            stack.push(Work::Blocks(&b.1.long));
                            stack.push(Work::Blocks(&b.2));
                        }
                        Block::Table(table) => {
                            stack.push(Work::Blocks(&table.caption.long));
                            for row in &table.head.rows {
                                for c in &row.cells {
                                    stack.push(Work::Blocks(&c.content));
                                }
                            }
                            for body in &table.bodies {
                                for row in body.head.iter().chain(&body.body) {
                                    for c in &row.cells {
                                        stack.push(Work::Blocks(&c.content));
                                    }
                                }
                            }
                            for row in &table.foot.rows {
                                for c in &row.cells {
                                    stack.push(Work::Blocks(&c.content));
                                }
                            }
                        }
                        Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => {}
                    }
                }
            }
        }
    }
    true
}

impl W<'_> {
    pub(crate) fn table(&mut self, block: &Block, table: &Table) -> Result<Doc> {
        let blank = Cell {
            attr: Attr::default(),
            align: Alignment::AlignDefault,
            row_span: 1,
            col_span: 1,
            content: Vec::new(),
        };
        let columns = table.col_specs.len();
        let rows = table.head.rows.len()
            + table
                .bodies
                .iter()
                .map(|b| b.head.len() + b.body.len())
                .sum::<usize>()
            + table.foot.rows.len();
        if rows.saturating_mul(columns) > self.max_table_cells {
            return Err(crate::table_size_error().into());
        }
        let placed = layout(table, columns);
        let many_heads = table.head.rows.len() > 1;
        let regular = |g: &Grid<'_>| {
            g.head
                .iter()
                .chain(g.body.iter())
                .all(|row| row.len() == columns)
        };
        let first = grid(table);
        // With no span, Pandoc fills short rows with empty cells, and the
        // header rows after the first one go to the body.
        let g = if !first.has_spans && (many_heads || !regular(&first)) {
            placed.positions(&first, &blank)
        } else {
            first
        };
        let rows_ok = regular(&g);
        let all_simple = g
            .head
            .iter()
            .chain(g.body.iter())
            .flatten()
            .all(|cell| is_simple_cell(cell, self.breaks_as_spaces));
        let no_widths = g.widths.iter().all(|w| *w == 0.0);
        // Markua has no table extensions and always writes pipe tables.
        let pipe = self.has(Extension::PipeTables) || self.variant == crate::Variant::Markua;
        let plain_ok = rows_ok && !g.has_spans;
        // Only grid and pipe tables can show a table foot.
        let no_foot = g.foot_start.is_none();
        let (kind, indented) = if !plain_ok {
            (None, false)
        } else if !no_foot && self.has(Extension::GridTables) {
            (Some(Kind::Grid), false)
        } else if all_simple && no_widths && no_foot && self.has(Extension::SimpleTables) {
            (Some(Kind::Simple), true)
        } else if all_simple && no_widths && pipe {
            (Some(Kind::Pipe), false)
        } else if no_foot
            && !g.body.is_empty()
            && self.has(Extension::MultilineTables)
            && g.head
                .iter()
                .chain(g.body.iter())
                .flatten()
                .all(|c| c.content.iter().all(|b| matches!(b, Block::Plain(_))))
        {
            (Some(Kind::Multiline), true)
        } else if self.has(Extension::GridTables) {
            (Some(Kind::Grid), false)
        } else if all_simple && pipe {
            (Some(Kind::Pipe), false)
        } else {
            (None, false)
        };
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes the caption before the cells, so the notes of
        // the caption come first. An HTML table also writes the caption in
        // Markdown first: its notes stay in the note list.
        let caption_doc = self.caption_doc(table)?;
        let Some(kind) = kind else {
            return self.table_fallback(
                block,
                &g,
                &placed,
                &blank,
                caption_doc,
                columns,
                plain_ok,
                pipe,
            );
        };
        let body = match kind {
            Kind::Simple => self.simple_doc(&g)?,
            Kind::Multiline => self.multiline_doc(&g)?,
            Kind::Pipe => {
                let lines = self.pipe_lines(&g)?;
                if lines.is_empty() {
                    return Ok(caption_doc);
                }
                literal(lines.join("\n")) + cr()
            }
            Kind::Grid => {
                let lines = if many_heads {
                    self.span_grid_lines(&g, &placed)?
                } else {
                    self.grid_lines(&g)?
                };
                if lines.is_empty() {
                    return Ok(caption_doc);
                }
                literal(lines.join("\n")) + cr()
            }
        };
        let has_head = g
            .head
            .as_ref()
            .is_some_and(|cells| !cells.iter().all(|c| c.content.is_empty()));
        Ok(Self::wrap_table_doc(
            kind,
            indented,
            has_head,
            body,
            caption_doc,
        ))
    }

    #[inline(never)]
    fn wrap_table_doc(
        kind: Kind,
        indented: bool,
        has_head: bool,
        body: Doc,
        caption_doc: Doc,
    ) -> Doc {
        if indented {
            let lead = if matches!(kind, Kind::Simple) && has_head {
                cr()
            } else {
                empty()
            };
            lead + nest(2, body + caption_doc) + blankline()
        } else {
            body + caption_doc + blankline()
        }
    }

    #[inline(never)]
    #[allow(
        clippy::too_many_arguments,
        reason = "the grid, the layout, the caption and the table flags are separate inputs"
    )]
    fn table_fallback(
        &mut self,
        block: &Block,
        g: &Grid<'_>,
        placed: &Layout<'_>,
        blank: &Cell,
        caption_doc: Doc,
        columns: usize,
        plain_ok: bool,
        pipe: bool,
    ) -> Result<Doc> {
        let spans_ok = !plain_ok && columns > 0;
        let lines = if spans_ok && self.has(Extension::GridTables) {
            self.span_grid_lines(g, placed)?
        } else if self.has(Extension::RawHtml) {
            // A blank line would end the HTML block in Markdown.
            let html = self.html_text(std::slice::from_ref(block))?;
            return Ok(literal(crate::blocks::mark_blank_lines(&html)) + blankline());
        } else if spans_ok && pipe {
            let flat = placed.positions(g, blank);
            let flat_simple = flat
                .head
                .iter()
                .chain(flat.body.iter())
                .flatten()
                .all(|cell| is_simple_cell(cell, self.breaks_as_spaces));
            if flat_simple {
                self.pipe_lines(&flat)?
            } else {
                return Ok(self.table_placeholder(block, caption_doc));
            }
        } else {
            return Ok(self.table_placeholder(block, caption_doc));
        };
        if lines.is_empty() {
            return Ok(caption_doc);
        }
        Ok(literal(lines.join("\n")) + cr() + caption_doc)
    }

    #[inline(never)]
    fn table_placeholder(&mut self, block: &Block, caption_doc: Doc) -> Doc {
        let depth = self.max_depth.saturating_sub(self.depth);
        let message = if crate::deeper_than(std::slice::from_ref(block), depth) {
            "...".into_text()
        } else {
            weavon_native::show_block(block, depth)
        };
        self.messages.push(LogMessage::BlockNotRendered(message));
        literal("[TABLE]") + caption_doc
    }

    /// Builds the caption that follows a table, with the blank lines around
    /// it: the lines of the caption joined by line breaks, then the
    /// attributes of the table.
    fn caption_doc(&mut self, table: &Table) -> Result<Doc> {
        // Pandoc escapes no list marker at the start of a caption line.
        let lines = self.caption_lines(&table.caption.long, (false, false))?;
        if lines.empty {
            return Ok(blankline());
        }
        let mut caption = lines.doc;
        if !table.attr.is_empty() {
            caption = caption.spaced(self.attr_doc(&self.prefixed(&table.attr)));
        }
        Ok(if self.has(Extension::TableCaptions) {
            blankline() + literal(": ") + caption + blankline()
        } else {
            blankline() + caption + blankline()
        })
    }

    /// Builds the document of the content of a cell.
    fn cell_doc(&mut self, cell: &Cell) -> Result<Doc> {
        self.in_table = true;
        let doc = self.block_list(&cell.content);
        self.in_table = false;
        doc
    }

    /// Builds the documents of all cells once, so that a table can render
    /// them at more than one width without building nested tables again.
    fn cell_docs(&mut self, g: &Grid<'_>) -> Result<CellDocs> {
        let mut head = None;
        if let Some(row) = &g.head {
            let mut cells = Vec::new();
            for cell in row {
                cells.push(self.cell_doc(cell)?);
            }
            head = Some(cells);
        }
        let mut body = Vec::new();
        for row in &g.body {
            let mut cells = Vec::new();
            for cell in row {
                cells.push(self.cell_doc(cell)?);
            }
            body.push(cells);
        }
        Ok((head, body))
    }

    /// Renders the cell documents at the column widths.
    fn rows_lines(
        docs: &CellDocs,
        widths: Option<&[usize]>,
        keep_empty_head: bool,
    ) -> (Option<RowLines>, Vec<RowLines>) {
        let width_of = |index: usize| widths.and_then(|w| w.get(index).copied());
        let row_lines = |row: &[Doc]| -> RowLines {
            row.iter()
                .enumerate()
                .map(|(index, doc)| doc_lines(doc, width_of(index)))
                .collect()
        };
        let head = docs
            .0
            .as_deref()
            .filter(|cells| keep_empty_head || cells.iter().any(|c| !c.is_empty()))
            .map(row_lines);
        let body = docs.1.iter().map(|row| row_lines(row)).collect();
        (head, body)
    }

    fn natural_widths<T>(
        head: &Option<Vec<T>>,
        body: &[Vec<T>],
        columns: usize,
        cell_width: impl Fn(&T) -> usize,
    ) -> Vec<usize> {
        let mut widths = vec![0usize; columns];
        for row in head.iter().chain(body.iter()) {
            for (index, cell) in row.iter().enumerate() {
                if let Some(slot) = widths.get_mut(index) {
                    *slot = (*slot).max(cell_width(cell));
                }
            }
        }
        widths
    }

    /// Lays out one simple or multiline row using aligned layout blocks.
    fn aligned_row_doc(g: &Grid<'_>, widths: &[usize], cells: &[Doc]) -> Doc {
        let mut row = empty();
        for (index, cell) in cells.iter().enumerate() {
            if index > 0 {
                row += vfill(" ");
            }
            let width = widths.get(index).copied().unwrap_or(0);
            let align = g
                .aligns
                .get(index)
                .copied()
                .unwrap_or(Alignment::AlignDefault);
            row += match align {
                Alignment::AlignRight => rblock(width, cell.clone()),
                Alignment::AlignCenter => cblock(width, cell.clone()),
                Alignment::AlignLeft | Alignment::AlignDefault => lblock(width, cell.clone()),
            };
        }
        row
    }

    fn simple_doc(&mut self, g: &Grid<'_>) -> Result<Doc> {
        let mut docs = self.cell_docs(g)?;
        if g.head
            .as_ref()
            .is_some_and(|cells| cells.iter().all(|c| c.content.is_empty()))
            || docs
                .0
                .as_deref()
                .is_some_and(|cells| cells.iter().all(Doc::is_empty))
        {
            docs.0 = None;
        }
        let columns = g.aligns.len();
        // The document width includes spaces that the renderer trims.
        let widths: Vec<usize> = Self::natural_widths(&docs.0, &docs.1, columns, Doc::offset)
            .iter()
            .map(|w| w + 2)
            .collect();
        let dashes: String = widths
            .iter()
            .map(|w| "-".repeat(*w))
            .collect::<Vec<_>>()
            .join(" ");
        let mut out = empty();
        match &docs.0 {
            Some(cells) => {
                out += Self::aligned_row_doc(g, &widths, cells)
                    + cr()
                    + literal(dashes.clone())
                    + cr();
            }
            None => {
                out += literal(dashes.clone()) + cr();
            }
        }
        for row in &docs.1 {
            out += Self::aligned_row_doc(g, &widths, row) + cr();
        }
        if docs.0.is_none() {
            out += literal(dashes) + cr();
        }
        Ok(out)
    }

    /// The column widths from the relative widths of the table: a part of
    /// `room` characters less `border`, and at least the longest word (or
    /// unwrapped line when `no_wrap` is set) of the column plus `pad`.
    fn relative_widths(
        g: &Grid<'_>,
        docs: &CellDocs,
        room: i64,
        border: usize,
        pad: usize,
        no_wrap: bool,
    ) -> Option<Vec<usize>> {
        if g.widths.iter().all(|w| *w == 0.0) {
            return None;
        }
        let columns = g.aligns.len();
        let words = if no_wrap {
            Self::natural_widths(&docs.0, &docs.1, columns, Doc::offset)
        } else {
            Self::natural_widths(&docs.0, &docs.1, columns, Doc::min_offset)
        };
        Some(
            g.widths
                .iter()
                .zip(words)
                .map(|(w, word)| {
                    let chars = (room.max(0) as f64 * w).floor();
                    let chars = if chars.is_finite() && chars > 0.0 {
                        (chars as usize).min(crate::MAX_RUN)
                    } else {
                        0
                    };
                    chars.saturating_sub(border).max(word + pad).max(1)
                })
                .collect(),
        )
    }

    fn multiline_doc(&mut self, g: &Grid<'_>) -> Result<Doc> {
        let mut docs = self.cell_docs(g)?;
        if g.head
            .as_ref()
            .is_some_and(|cells| cells.iter().all(|c| c.content.is_empty()))
            || docs
                .0
                .as_deref()
                .is_some_and(|cells| cells.iter().all(Doc::is_empty))
        {
            docs.0 = None;
        }
        let no_wrap = crate::line_width_for(self.opts, self.variant).is_none();
        let relative =
            Self::relative_widths(g, &docs, self.opts.columns.saturating_sub(1), 0, 2, no_wrap);
        let columns = g.aligns.len();
        let widths: Vec<usize> = match &relative {
            Some(widths) => widths.clone(),
            None => Self::natural_widths(&docs.0, &docs.1, columns, Doc::offset)
                .iter()
                .map(|w| w + 2)
                .collect(),
        };
        let total = widths.iter().sum::<usize>() + widths.len().saturating_sub(1);
        let dashes: String = widths
            .iter()
            .map(|w| "-".repeat(*w))
            .collect::<Vec<_>>()
            .join(" ");
        // A headless table has no header line, so its borders show the columns.
        let border: String = if docs.0.is_some() {
            "-".repeat(total)
        } else {
            dashes.clone()
        };
        let mut out = literal(border.clone()) + cr();
        if let Some(cells) = &docs.0 {
            out += Self::aligned_row_doc(g, &widths, cells) + cr() + literal(dashes) + cr();
        }
        for (index, row) in docs.1.iter().enumerate() {
            if index > 0 {
                out += blankline();
            }
            out += Self::aligned_row_doc(g, &widths, row) + cr();
        }
        if docs.1.len() == 1 {
            out += blankline();
        }
        out += literal(border) + cr();
        Ok(out)
    }

    fn pipe_lines(&mut self, g: &Grid<'_>) -> Result<Vec<Text>> {
        let docs = self.cell_docs(g)?;
        let columns = g.aligns.len();
        let natural: Vec<usize> = Self::natural_widths(&docs.0, &docs.1, columns, Doc::offset)
            .iter()
            .map(|w| (*w).max(3))
            .collect();
        // Cells are padded when the sum of natural widths fits the line; the
        // separator switches to relative column widths once natural widths plus
        // two padding spaces per column exceed the line.
        let line_cols = crate::run_length(self.opts.columns);
        let natural_sum: usize = natural.iter().sum();
        let padded = natural_sum <= line_cols;
        let has_rel = !matches!(
            self.variant,
            crate::Variant::Commonmark | crate::Variant::Markua
        ) && g.widths.iter().any(|w| *w > 0.0);
        let sep_widths: Vec<usize> =
            if has_rel && natural_sum.saturating_add(columns + 1) > line_cols {
                let room = self
                    .opts
                    .columns
                    .saturating_sub(i64::try_from(columns).unwrap_or(i64::MAX))
                    .saturating_sub(1);
                g.widths
                    .iter()
                    .map(|w| {
                        let chars = (room as f64 * w).floor();
                        if chars.is_finite() && chars > 0.0 {
                            (chars as usize).min(crate::MAX_RUN)
                        } else {
                            0
                        }
                    })
                    .collect()
            } else if padded {
                natural.clone()
            } else {
                vec![2; columns]
            };
        let align_of = |index: usize| {
            g.aligns
                .get(index)
                .copied()
                .unwrap_or(Alignment::AlignDefault)
        };
        let make_row = |cells: &[Doc]| -> Text {
            if columns == 0 {
                return text_from("||");
            }
            let mut row = literal("|");
            for index in 0..columns {
                let cell = cells.get(index).cloned().unwrap_or_else(empty);
                if padded {
                    let trimmed = chomp(cell);
                    let width = natural.get(index).copied().unwrap_or(3) + 2;
                    row += match align_of(index) {
                        Alignment::AlignRight => rblock(width, trimmed + literal(" ")),
                        Alignment::AlignCenter => {
                            cblock(width, literal(" ") + trimmed + literal(" "))
                        }
                        Alignment::AlignLeft | Alignment::AlignDefault => {
                            lblock(width, literal(" ") + trimmed + literal(" "))
                        }
                    } + vfill("");
                } else {
                    row += literal(" ") + nowrap(chomp(cell)) + literal(" ");
                }
                row += literal("|");
            }
            row.render(None).into_text()
        };
        let mut sep = if columns == 0 {
            text_from("||")
        } else {
            text_from("|")
        };
        for (index, width) in sep_widths.iter().enumerate() {
            let cell = match align_of(index) {
                Alignment::AlignLeft => weavon_ast::join_text!(":", "-".repeat(width + 1)),
                Alignment::AlignRight => weavon_ast::join_text!("-".repeat(width + 1), ":"),
                Alignment::AlignCenter => weavon_ast::join_text!(":", "-".repeat(*width), ":"),
                Alignment::AlignDefault => "-".repeat(width + 2),
            };
            sep.push_str(&cell);
            sep.push('|');
        }
        let empty_head = vec![empty(); columns];
        let mut lines = vec![make_row(docs.0.as_deref().unwrap_or(&empty_head)), sep];
        for row in &docs.1 {
            lines.push(make_row(row));
        }
        Ok(lines)
    }
}

/// Pads one line of text to a width with the alignment.
fn pad_text(align: Alignment, width: usize, text: &str) -> Text {
    let gap = width.saturating_sub(real_length(text));
    match align {
        Alignment::AlignRight => format!("{}{text}", " ".repeat(gap)).into(),
        Alignment::AlignCenter => {
            let left = gap / 2;
            format!("{}{text}{}", " ".repeat(left), " ".repeat(gap - left)).into()
        }
        Alignment::AlignLeft | Alignment::AlignDefault => {
            format!("{text}{}", " ".repeat(gap)).into_text()
        }
    }
}
