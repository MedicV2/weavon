use crate::Result;
use weavon_ast::SortCold as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{
    Alignment, Attr, Block, Caption, Cell, ColSpec, ColWidth, Row, Table, TableBody, TableFoot,
    TableHead,
};
use weavon_core::Error;
use weavon_core::shared::IntoText;
use weavon_scene::tree::PandocCell;

use super::parts::PartRels;
use super::{BodyItem, CellSources, Converter};
use crate::ns::DocxNs;
use crate::xml::ElemRef;

struct RawCell {
    blocks: Vec<Block>,
    col_span: usize,
    v_merge: VMerge,
    align: Alignment,
    /// The index of the `w:tc` in the table, in document order. `None` for
    /// a cell that the reader adds.
    source: Option<u32>,
}

impl RawCell {
    fn empty() -> Self {
        RawCell {
            blocks: Vec::new(),
            col_span: 1,
            v_merge: VMerge::None,
            align: Alignment::AlignDefault,
            source: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VMerge {
    None,
    Restart,
    Continue,
}

struct RawRow {
    is_header: bool,
    cells: Vec<RawCell>,
}

struct CellGrid {
    map: Vec<Vec<Option<usize>>>,
    row_spans: Vec<Vec<usize>>,
    skip: Vec<Vec<bool>>,
}

impl<'a, 'b> Converter<'a, 'b> {
    pub(super) fn parse_table(
        &mut self,
        tbl: ElemRef<'_>,
        ns: &DocxNs,
        part_path: &str,
        rels: PartRels<'_>,
    ) -> Result<(Box<Table>, Option<i64>, CellSources)> {
        // A list in a cell resets deeper lists in the enclosing document.
        // The cell keeps its own item counts.
        let mut list_level = None;
        let tbl_pr = ns.w_child(tbl, "tblPr");
        let native = self.context.compat_mode().is_native();
        let tbl_look_first_row =
            tbl_pr
                .and_then(|p| ns.w_child(p, "tblLook"))
                .is_some_and(|look| {
                    crate::xml::look_first_row(
                        ns.w_attr(look, "firstRow"),
                        ns.w_attr(look, "val"),
                        native,
                    )
                });
        let (grid_widths, grid_widths_valid) = self.table_grid(tbl, ns)?;

        let mut raw_rows: Vec<RawRow> = Vec::new();
        let mut table_explicit_cells = 0usize;
        let mut next_tc = 0u32;
        for tr in collect_table_children(tbl, ns, "tr") {
            let (row, explicit_cells) =
                self.read_table_row(tr, ns, part_path, rels, &mut list_level, &mut next_tc)?;
            table_explicit_cells = table_explicit_cells.saturating_add(explicit_cells);
            raw_rows.push(row);
        }

        let header_count = mark_header_rows(&mut raw_rows, tbl_look_first_row);
        let max_cols = self.fit_rows_to_grid(
            &mut raw_rows,
            header_count,
            &grid_widths,
            table_explicit_cells,
        )?;
        simplify_cells(&mut raw_rows);
        let grid = self.cell_grid(&raw_rows, header_count, max_cols);

        let col_aligns = column_alignments(&raw_rows, &grid, header_count, max_cols);
        let col_widths = if !grid_widths.is_empty() && grid_widths_valid {
            self.column_widths(&grid_widths, max_cols)
        } else {
            vec![ColWidth::ColWidthDefault; max_cols]
        };
        let col_specs: Vec<ColSpec> = col_aligns
            .into_iter()
            .zip(col_widths)
            .map(|(align, width)| ColSpec { align, width })
            .collect();

        let (head_rows, body_rows, sources) = output_rows(raw_rows, &grid, header_count);
        let head = TableHead {
            attr: Attr::default(),
            rows: head_rows,
        };
        let bodies = vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body: body_rows,
        }];

        // With `+styles`, Pandoc keeps the table style ID (not its name).
        let attr = tbl_pr
            .and_then(|p| ns.w_child(p, "tblStyle"))
            .and_then(|style| ns.w_attr(style, "val"))
            .filter(|_| self.keep_styles())
            .map_or_else(Attr::default, |style| {
                Attr::new(
                    "",
                    vec![],
                    vec![("custom-style".into_text(), style.into_text())],
                )
            });
        let table = Box::new(Table {
            attr,
            caption: Caption::default(),
            col_specs,
            head,
            bodies,
            foot: TableFoot::default(),
        });
        Ok((table, list_level, sources))
    }

    fn table_grid(&self, tbl: ElemRef<'_>, ns: &DocxNs) -> Result<(Vec<f64>, bool)> {
        let mut grid_widths: Vec<f64> = Vec::new();
        let mut grid_widths_valid = true;
        if let Some(grid) = ns.w_child(tbl, "tblGrid") {
            let max_cells = self.context.limits.max_table_cells;
            for col in ns.w_children(grid, "gridCol") {
                if grid_widths.len() >= max_cells {
                    return Err(Error::Parse(
                        weavon_ast::join_text!(
                            "DOCX table column count exceeded limit of ",
                            max_cells
                        )
                        .into_text(),
                    )
                    .into());
                }
                let w = ns.w_attr(col, "w").and_then(parse_grid_width);
                grid_widths_valid &= w.is_some();
                grid_widths.push(w.unwrap_or(0.0));
            }
        }
        Ok((grid_widths, grid_widths_valid))
    }

    fn read_table_row(
        &mut self,
        tr: ElemRef<'_>,
        ns: &DocxNs,
        part_path: &str,
        rels: PartRels<'_>,
        list_level: &mut Option<i64>,
        next_tc: &mut u32,
    ) -> Result<(RawRow, usize)> {
        let tr_pr = ns.w_child(tr, "trPr");
        let explicit_hdr = tr_pr
            .and_then(|p| ns.w_child(p, "tblHeader"))
            .is_some_and(|h| ns.toggle_val(h));
        let grid_count = |name| {
            tr_pr
                .and_then(|p| ns.w_child(p, name))
                .and_then(|g| ns.w_attr(g, "val"))
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0)
        };
        let grid_before = grid_count("gridBefore");
        let grid_after = grid_count("gridAfter");

        let mut cells = Vec::new();
        let mut explicit_cells = 0usize;
        if grid_before > 0 {
            self.charge_table_cells(grid_before)?;
            explicit_cells = explicit_cells.saturating_add(grid_before);
            cells.extend(std::iter::repeat_with(RawCell::empty).take(grid_before));
        }
        for tc in collect_table_children(tr, ns, "tc") {
            let mut cell = self.read_table_cell(tc, ns, part_path, rels, list_level)?;
            cell.source = Some(*next_tc);
            *next_tc = next_tc.saturating_add(1);
            explicit_cells = explicit_cells.saturating_add(cell.col_span);
            cells.push(cell);
        }
        if grid_after > 0 {
            self.charge_table_cells(grid_after)?;
            explicit_cells = explicit_cells.saturating_add(grid_after);
            cells.extend(std::iter::repeat_with(RawCell::empty).take(grid_after));
        }
        let row = RawRow {
            is_header: explicit_hdr,
            cells,
        };
        Ok((row, explicit_cells))
    }

    fn read_table_cell(
        &mut self,
        tc: ElemRef<'_>,
        ns: &DocxNs,
        part_path: &str,
        rels: PartRels<'_>,
        list_level: &mut Option<i64>,
    ) -> Result<RawCell> {
        let tc_pr = ns.w_child(tc, "tcPr");
        let col_span = tc_pr
            .and_then(|p| ns.w_child(p, "gridSpan"))
            .and_then(|g| ns.w_attr(g, "val"))
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(1)
            .max(1);
        self.charge_table_cells(col_span)?;

        let v_merge = tc_pr
            .and_then(|p| ns.w_child(p, "vMerge"))
            .map(|vm| match ns.w_attr(vm, "val") {
                Some("restart") => VMerge::Restart,
                _ => VMerge::Continue,
            })
            .unwrap_or(VMerge::None);

        let items = self.parse_body_children(tc, ns, part_path, rels)?;
        let cell_list_level = items
            .iter()
            .filter_map(|item| match item {
                BodyItem::Para(para) => self.para_list_info(para).map(|(_, level, _)| level),
                BodyItem::Table(_, level, _) => *level,
            })
            .min();
        *list_level = (*list_level).into_iter().chain(cell_list_level).min();
        let align = infer_cell_alignment(&items);
        let blocks = self.build_blocks(items, false, true)?;
        Ok(RawCell {
            blocks,
            col_span,
            v_merge,
            align,
            source: None,
        })
    }

    fn fit_rows_to_grid(
        &mut self,
        raw_rows: &mut [RawRow],
        header_count: usize,
        grid_widths: &[f64],
        explicit_cells: usize,
    ) -> Result<usize> {
        let row_width = raw_rows
            .get(header_count)
            .or_else(|| raw_rows.first())
            .map_or(0, |row| {
                row.cells
                    .iter()
                    .fold(0usize, |width, cell| width.saturating_add(cell.col_span))
            });
        let max_cols = if grid_widths.is_empty() {
            row_width
        } else {
            row_width.min(grid_widths.len())
        };
        let grid_slots = raw_rows.len().saturating_mul(max_cols);
        let implicit_grid_cells = grid_slots.saturating_sub(explicit_cells);
        if implicit_grid_cells > 0 {
            self.charge_table_cells(implicit_grid_cells)?;
        }
        for row in raw_rows {
            let mut width = 0usize;
            row.cells.retain_mut(|cell| {
                let room = max_cols.saturating_sub(width);
                cell.col_span = cell.col_span.min(room);
                width += cell.col_span;
                room > 0
            });
            for _ in width..max_cols {
                row.cells.push(RawCell::empty());
            }
        }
        Ok(max_cols)
    }

    fn cell_grid(&self, raw_rows: &[RawRow], header_count: usize, max_cols: usize) -> CellGrid {
        let num_rows = raw_rows.len();
        let mut map: Vec<Vec<Option<usize>>> = vec![vec![None; max_cols]; num_rows];
        let mut row_spans: Vec<Vec<usize>> = raw_rows
            .iter()
            .map(|r| vec![1usize; r.cells.len()])
            .collect();
        let mut skip: Vec<Vec<bool>> = raw_rows
            .iter()
            .map(|r| vec![false; r.cells.len()])
            .collect();

        for (r_idx, row) in raw_rows.iter().enumerate() {
            let mut col = 0usize;
            for (c_idx, cell) in row.cells.iter().enumerate() {
                for offset in 0..cell.col_span {
                    if col + offset < max_cols {
                        map[r_idx][col + offset] = Some(c_idx);
                    }
                }
                col += cell.col_span;
            }
        }

        let compat_sections = [(0usize, header_count), (header_count, num_rows)];
        let native_sections = [(0, num_rows)];
        let sections: &[_] = if self.shadow.is_some() {
            &native_sections
        } else {
            &compat_sections
        };
        for &(start_r, end_r) in sections {
            for c_pos in 0..max_cols {
                let mut anchor: Option<(usize, usize)> = None;
                for r_idx in start_r..end_r {
                    let Some(c_idx) = map.at(r_idx)[c_pos] else {
                        anchor = None;
                        continue;
                    };
                    if c_pos > 0 && map.at(r_idx)[c_pos - 1] == Some(c_idx) {
                        // A cell that spans this column from the left ends
                        // the merge in this column.
                        anchor = None;
                        continue;
                    }
                    // A continuation joins the cell above it, whatever the
                    // merge value of that cell.
                    match raw_rows.at(r_idx).cells[c_idx].v_merge {
                        VMerge::Restart | VMerge::None => {
                            anchor = Some((r_idx, c_idx));
                        }
                        VMerge::Continue => {
                            if let Some((ar, ac)) = anchor {
                                row_spans[ar][ac] += 1;
                                skip.at_mut(r_idx)[c_idx] = true;
                            }
                        }
                    }
                }
            }
        }
        CellGrid {
            map,
            row_spans,
            skip,
        }
    }

    fn column_widths(&self, grid_widths: &[f64], max_cols: usize) -> Vec<ColWidth> {
        // Exact <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> ColWidth formula, over the whole grid:
        // fracs = [w / (page_width - 10*(n-1))], normalized by sum(fracs) if sum(fracs) > 1.0.
        // The table keeps the first `max_cols` of them; a zero width is the default.
        let columns = grid_widths.len();
        let base = if self.shadow.is_some() {
            self.page_width
        } else {
            (self.page_width - 10.0 * ((columns.saturating_sub(1)) as f64)).max(1.0)
        };
        let mut fracs: Vec<f64> = grid_widths.iter().map(|&w| w / base).collect();
        let total: f64 = fracs.iter().sum();
        if total > 1.0 {
            for f in &mut fracs {
                *f /= total;
            }
        }
        fracs.truncate(max_cols);
        fracs
            .into_iter()
            .map(|f| {
                if f == 0.0 {
                    ColWidth::ColWidthDefault
                } else {
                    ColWidth::ColWidth(f)
                }
            })
            .collect()
    }

    fn charge_table_cells(&mut self, count: usize) -> Result<()> {
        self.table_cells_used = self.table_cells_used.saturating_add(count);
        if self.table_cells_used > self.context.limits.max_table_cells {
            return Err(Error::Parse(
                weavon_ast::join_text!(
                    "DOCX table cell count exceeded limit of ",
                    self.context.limits.max_table_cells
                )
                .into_text(),
            )
            .into());
        }
        Ok(())
    }
}

fn mark_header_rows(raw_rows: &mut [RawRow], tbl_look_first_row: bool) -> usize {
    if tbl_look_first_row && let Some(first) = raw_rows.first_mut() {
        first.is_header = true;
    }
    // Pandoc puts in the head the rows before the first header row, then
    // each header row. The body keeps the other rows, in order.
    let first_header = raw_rows.iter().position(|r| r.is_header).unwrap_or(0);
    for row in &mut raw_rows[..first_header] {
        row.is_header = true;
    }
    // A row that continues a vertical merge stays with the header row
    // before it in the document.
    let mut previous_is_header = false;
    for row in raw_rows.iter_mut() {
        row.is_header |=
            previous_is_header && row.cells.iter().any(|c| c.v_merge == VMerge::Continue);
        previous_is_header = row.is_header;
    }
    raw_rows.sort_cold_by_key(|row| !row.is_header);
    raw_rows.iter().take_while(|r| r.is_header).count()
}

fn simplify_cells(raw_rows: &mut [RawRow]) {
    let all_simple_cells = raw_rows.iter().all(|r| {
        r.cells.iter().all(|c| {
            c.blocks.is_empty()
                || (c.blocks.len() == 1 && matches!(c.blocks[0], Block::Para(_) | Block::Plain(_)))
        })
    });
    if !all_simple_cells {
        return;
    }
    for row in raw_rows {
        for cell in &mut row.cells {
            if let Some(Block::Para(inlines)) = cell.blocks.first_mut() {
                let taken = std::mem::take(inlines);
                *cell.blocks.at_mut(0) = Block::Plain(taken);
            }
        }
    }
}

fn column_alignments(
    raw_rows: &[RawRow],
    grid: &CellGrid,
    header_count: usize,
    max_cols: usize,
) -> Vec<Alignment> {
    let num_rows = raw_rows.len();
    let mut col_aligns = vec![Alignment::AlignDefault; max_cols];
    let align_row = if header_count < num_rows {
        header_count
    } else {
        0
    };
    if align_row < num_rows {
        for (c_pos, slot) in col_aligns.iter_mut().enumerate() {
            if let Some(c_idx) = grid.map.at(align_row)[c_pos] {
                *slot = raw_rows[align_row].cells[c_idx].align;
            }
        }
    }
    col_aligns
}

/// Returns the head rows, the body rows, and the `w:tc` of each cell.
fn output_rows(
    raw_rows: Vec<RawRow>,
    grid: &CellGrid,
    header_count: usize,
) -> (Vec<Row>, Vec<Row>, CellSources) {
    let mut head_rows = Vec::new();
    let mut body_rows = Vec::new();
    let mut sources = Vec::new();
    for (r_idx, row) in raw_rows.into_iter().enumerate() {
        let mut out_cells = Vec::new();
        for (c_idx, cell) in row.cells.into_iter().enumerate() {
            if grid.skip.at(r_idx)[c_idx] {
                continue;
            }
            if let (Some(tc), Ok(r), Ok(c)) = (
                cell.source,
                u32::try_from(r_idx),
                u32::try_from(out_cells.len()),
            ) {
                sources.push((PandocCell::new(r, c), tc));
            }
            out_cells.push(Cell {
                attr: Attr::default(),
                align: cell.align,
                row_span: grid.row_spans.at(r_idx)[c_idx] as i64,
                col_span: cell.col_span as i64,
                content: cell.blocks,
            });
        }
        let ast_row = Row {
            attr: Attr::default(),
            cells: out_cells,
        };
        if r_idx < header_count {
            head_rows.push(ast_row);
        } else {
            body_rows.push(ast_row);
        }
    }
    (head_rows, body_rows, sources)
}

/// Reads a `w:gridCol/@w:w` value as Pandoc does: an optional minus sign and
/// decimal digits, with optional surrounding white space.
fn parse_grid_width(value: &str) -> Option<f64> {
    let value = value.trim();
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse::<f64>().ok()
}

pub(super) fn collect_table_children<'a>(
    parent: ElemRef<'a>,
    ns: &DocxNs,
    local: &str,
) -> Vec<ElemRef<'a>> {
    let mut out = Vec::new();
    for child in parent.elements() {
        if ns.is_w(child, local) {
            out.push(child);
        } else if ns.is_w(child, "sdt") {
            if let Some(content) = ns.w_child(child, "sdtContent") {
                out.extend(collect_table_children(content, ns, local));
            }
        } else if ns.is_w(child, "customXml") || ns.is_w(child, "smartTag") {
            out.extend(collect_table_children(child, ns, local));
        }
    }
    out
}

/// The alignment of a cell: the direct `w:jc` of its first paragraph. A
/// cell that starts with a table has the default alignment.
fn infer_cell_alignment(items: &[BodyItem]) -> Alignment {
    match items.first() {
        Some(BodyItem::Para(p)) => p.props.direct_jc.unwrap_or(Alignment::AlignDefault),
        _ => Alignment::AlignDefault,
    }
}
