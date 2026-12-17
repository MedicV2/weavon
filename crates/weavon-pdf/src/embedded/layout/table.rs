use super::*;

#[derive(Clone, Copy)]
pub(super) struct TableGeometry<'a> {
    pub(super) lefts: &'a [f64],
    pub(super) widths: &'a [f64],
    pub(super) size: f64,
    pub(super) lh: f64,
    pub(super) pad: Pad,
}

#[derive(Clone, Copy)]
pub(super) struct WordTable {
    pub(super) size: f64,
    pub(super) lh: f64,
    pub(super) pad: Pad,
}

#[derive(Clone, Copy)]
pub(super) struct LineBox {
    before: f64,
    after: f64,
    size: f64,
    lh: f64,
    align: Align,
}

impl LineBox {
    fn plain(size: f64, lh: f64, align: Align) -> Self {
        Self {
            before: 0.0,
            after: 0.0,
            size,
            lh,
            align,
        }
    }

    fn height(&self) -> f64 {
        self.before + self.lh + self.after
    }
}

pub(super) struct WordPara {
    pieces: Range<usize>,
    line: LineBox,
}

impl CellLayout {
    fn line_box(&self, k: usize, size: f64, lh: f64) -> LineBox {
        let plain = LineBox::plain(size, lh, self.align);
        self.boxes.get(k).copied().unwrap_or(plain)
    }
}

enum LineTops {
    Shared(Vec<f64>),
    Cells(Vec<Vec<f64>>),
}

impl LineTops {
    fn of(&self, cell: usize) -> &[f64] {
        match self {
            Self::Shared(tops) => tops,
            Self::Cells(cells) => cells.get(cell).map_or(&[], Vec::as_slice),
        }
    }
}

impl<'d> Layout<'d, '_> {
    pub(super) fn table(&mut self, table: &'d Table, x: f64, w: f64, depth: usize) -> Result<()> {
        let tbl_idx = self.table_counter;
        self.table_counter += 1;
        self.flush_gap();
        let sx = self.shift_x(x);
        self.anchor_here(&table.attr.id, sx);
        if table.attr.id.is_empty() {
            self.anchor_here(&cat_u("__weavon_lot_", tbl_idx as u64, ""), sx);
        }
        let caption_below = self.s.table_caption_position == CaptionPosition::CaptionBelow;
        if !caption_below && !table.caption.long.is_empty() {
            self.caption(&table.caption.long, x, w, depth)?;
            self.flush_gap();
        }
        let word = self.word_table(table);
        let base_size = self.s.font_size * 0.9;
        let base_pad = 4.0;
        let sections = collect_table_sections(table);
        let est_cols = estimate_table_columns(table, &sections);

        // For tables up to 24 columns, probe cell metrics side-effect-free so
        // wide portrait tables (including merged-column reports) can tighten
        // padding or step font size smoothly without duplicating links/notes.
        let (eff_size, eff_pad) = match word {
            Some(word) => (word.size, word.pad.x() / 2.0),
            None if est_cols > 1 && est_cols <= 24 => {
                let probe =
                    self.build_table_flows(table, &sections, base_size, base_pad, depth, true)?;
                select_table_density(probe.columns, &probe.minimum, w, base_size, base_pad)
            }
            None => (base_size, base_pad),
        };
        let size = eff_size;
        let lh = word.map_or(size * 1.35, |word| word.lh);

        let BuiltTableFlows {
            flows,
            columns,
            truncated_columns,
            natural,
            minimum,
            spanned_metrics,
        } = self.build_table_flows(table, &sections, size, eff_pad, depth, false)?;
        if columns == 0 {
            return Ok(());
        }

        let minimum_total: f64 = minimum.iter().map(|m| m + 2.0 * eff_pad).sum();
        let too_narrow = columns > 1 && (w / columns as f64) < (size * 2.5);
        let finite_overflow = minimum_total.is_finite() && columns > 4 && minimum_total > w * 1.15;

        // Partition tables that still cannot fit legibly in one portrait width
        // into horizontal column bands, respecting column spans whenever a
        // span-safe cut exists and cleanly clipping ultra-wide banner spans.
        let bands: Vec<Range<usize>> = if too_narrow || (columns > 6 && minimum_total > w * 1.25) {
            plan_table_bands(columns, &minimum, &flows, w, eff_pad, size)
        } else {
            std::iter::once(0..columns).collect()
        };

        if truncated_columns || bands.len() > 1 || too_narrow || finite_overflow {
            self.pending_diagnostics.push(
                Diagnostic::warning(
                    "W_PDF_TABLE_OVERFLOW",
                    {
                        let mut nw = String::new();
                        push_num(&mut nw, w);
                        cat_us(
                            "Table with ",
                            columns as u64,
                            " columns exceeds the available width (",
                            &nw,
                            "pt); columns were wrapped or split across horizontal bands.",
                        )
                    },
                )
                .with_help("Use landscape orientation (-V geometry:landscape) or fewer columns for wide tables."),
            );
        }

        let head_count = table.head.rows.len().min(flows.len());
        let frame_pad = self.reserved_bottom_pad();
        let page_room = (self.top() - self.bottom() - 2.0 * frame_pad).max(1.0);

        for (band_idx, band) in bands.iter().enumerate() {
            if band_idx > 0 {
                let gap = self.para_gap();
                self.gap(gap);
                self.flush_gap();
            }
            let band_cols = band.len();
            let pad = word.map_or_else(
                || {
                    let pad = if (w / band_cols as f64) < 12.0 {
                        (w / band_cols as f64 * 0.15).clamp(0.5, eff_pad)
                    } else {
                        eff_pad
                    };
                    Pad::even(pad, pad)
                },
                |word| word.pad,
            );
            let widths = if bands.len() == 1 {
                self.table_widths(table, &natural, &minimum, w, pad.x())
            } else {
                let mut band_nat = natural.get(band.clone()).unwrap_or(&[]).to_vec();
                let mut band_min = minimum.get(band.clone()).unwrap_or(&[]).to_vec();
                let band_spans: Vec<(usize, usize, f64, f64)> = spanned_metrics
                    .iter()
                    .filter_map(|&(col, span, nat, min_w)| {
                        let end = col + span;
                        if end <= band.start || col >= band.end {
                            return None;
                        }
                        let cs = col.max(band.start);
                        let ce = end.min(band.end);
                        let lspan = ce - cs;
                        if lspan > 1 {
                            Some((cs - band.start, lspan, nat, min_w))
                        } else {
                            None
                        }
                    })
                    .collect();
                distribute_spanned_widths(&band_spans, &mut band_nat, &mut band_min, pad.x());
                shared_widths_slice(&band_nat, &band_min, w, pad.x())
            };
            let mut lefts = Vec::with_capacity(band_cols);
            let mut left = x;
            for width in &widths {
                lefts.push(left);
                left += width;
            }

            let layouts = self.band_row_layouts(&flows, band, &widths, pad, size);

            let head_height: f64 = layouts
                .get(..head_count)
                .unwrap_or(&[])
                .iter()
                .map(|row| {
                    let lines = row.cells.iter().map(|cell| cell.lines.len()).max();
                    lines.unwrap_or(0).max(1) as f64 * lh + pad.y()
                })
                .sum();
            let repeat_count = if page_room - head_height >= lh + pad.y() {
                head_count
            } else {
                0
            };
            let geometry = TableGeometry {
                lefts: &lefts,
                widths: &widths,
                size,
                lh,
                pad,
            };
            for (index, row) in layouts.iter().enumerate() {
                self.ctx.check_deadline()?;
                let repeat = if index >= head_count {
                    layouts.get(..repeat_count).unwrap_or(&[])
                } else {
                    &[]
                };
                self.table_row(row, &geometry, repeat)?;
            }
        }
        if caption_below && !table.caption.long.is_empty() {
            self.gap(size * 0.45);
            self.flush_gap();
            self.caption(&table.caption.long, x, w, depth)?;
        }
        if word.is_none() {
            let gap = self.para_gap();
            self.gap(gap);
        }
        Ok(())
    }

    pub(super) fn word_table(&self, table: &Table) -> Option<WordTable> {
        let source = self.s.source.table(table)?;
        Some(WordTable {
            size: self.s.font_size,
            lh: self.body_lh(),
            pad: source.pad,
        })
    }

    /// The column widths of `table`. The grid of its Word source gives them.
    /// Else the column specs and the content give them.
    pub(super) fn table_widths(
        &self,
        table: &Table,
        natural: &[f64],
        minimum: &[f64],
        w: f64,
        padding: f64,
    ) -> Vec<f64> {
        self.s
            .source
            .table(table)
            .and_then(|source| source.widths(natural.len(), w))
            .unwrap_or_else(|| column_widths(table, natural, minimum, w, padding))
    }

    fn band_row_layouts(
        &mut self,
        flows: &[(Vec<CellFlow>, Vec<SpannedGap>)],
        band: &Range<usize>,
        widths: &[f64],
        pad: Pad,
        size: f64,
    ) -> Vec<RowLayout> {
        let mut layouts: Vec<RowLayout> = Vec::with_capacity(flows.len());
        for (cells, spanned_gaps) in flows {
            let row_elem = self.tags.create("TR", self.tags.top());
            let mut cell_layouts = Vec::new();
            for cell in cells {
                let cell_end = cell.col + cell.col_span;
                if cell_end <= band.start || cell.col >= band.end {
                    continue;
                }
                let clipped_start = cell.col.max(band.start);
                let clipped_end = cell_end.min(band.end);
                let local_col = clipped_start - band.start;
                let local_span = clipped_end - clipped_start;
                let width: f64 = widths
                    .get(local_col..local_col + local_span)
                    .unwrap_or(&[])
                    .iter()
                    .sum();
                let elem = self
                    .tags
                    .create(if cell.header.is_some() { "TH" } else { "TD" }, row_elem);
                let mut attributes = String::from("/O /Table");
                match cell.header {
                    Some(HeaderScope::Column) => attributes.push_str(" /Scope /Column"),
                    Some(HeaderScope::Row) => attributes.push_str(" /Scope /Row"),
                    None => {}
                }
                if local_span > 1 {
                    {
                        attributes.push_str(" /ColSpan ");
                        push_u64(&mut attributes, local_span as u64);
                    }
                }
                if cell.row_span > 1 {
                    {
                        attributes.push_str(" /RowSpan ");
                        push_u64(&mut attributes, cell.row_span as u64);
                    }
                }
                if cell.header.is_some() || local_span > 1 || cell.row_span > 1 {
                    self.tags.set_attributes(elem, attributes);
                }
                let (cell_lines, boxes) = self.wrap_cell(cell, (width - pad.x()).max(1.0), size);
                cell_layouts.push(CellLayout {
                    col: local_col,
                    span: local_span,
                    row_span: cell.row_span,
                    align: cell.align,
                    fill: cell.fill,
                    edges: cell.edges,
                    valign: cell.valign,
                    lines: cell_lines,
                    boxes,
                    elem,
                });
            }
            let local_gaps: Vec<SpannedGap> = spanned_gaps
                .iter()
                .filter_map(|g| {
                    let g_end = g.col + g.col_span;
                    if g_end <= band.start || g.col >= band.end {
                        return None;
                    }
                    let cs = g.col.max(band.start);
                    let ce = g_end.min(band.end);
                    Some(SpannedGap {
                        col: cs - band.start,
                        col_span: ce - cs,
                        rows_left: g.rows_left,
                        fill: g.fill,
                        edges: g.edges,
                    })
                })
                .collect();
            layouts.push(RowLayout {
                cells: cell_layouts,
                spanned_gaps: local_gaps,
            });
        }
        layouts
    }

    pub(super) fn build_table_flows(
        &mut self,
        table: &'d Table,
        sections: &[Vec<(&'d Row, RowHeads)>],
        size: f64,
        pad: f64,
        depth: usize,
        measure: bool,
    ) -> Result<BuiltTableFlows> {
        let mut flows: Vec<(Vec<CellFlow>, Vec<SpannedGap>)> = Vec::new();
        let mut columns = table.col_specs.len().min(MAX_TABLE_COLUMNS);
        let mut truncated_columns = table.col_specs.len() > MAX_TABLE_COLUMNS;
        let mut natural = vec![0.0f64; columns];
        let mut minimum = vec![0.0f64; columns];
        let mut spanned_metrics: Vec<(usize, usize, f64, f64)> = Vec::new();
        let base_style = self.style(size);
        let settings = self.s;
        let source = settings.source.table(table);
        let mut tree_row = 0;

        for section in sections {
            let sec_len = section.len();
            let mut active_spans: Vec<SpannedGap> = Vec::new();
            for (row_idx, &(row, heads)) in section.iter().enumerate() {
                tree_row += 1;
                self.ctx.check_deadline()?;
                let remaining_in_section = sec_len - row_idx;
                let max_occ = active_spans
                    .iter()
                    .map(|span| span.col + span.col_span)
                    .max()
                    .unwrap_or(0);
                let mut occupied_col = vec![false; max_occ];
                for span in &active_spans {
                    if let Some(slots) = occupied_col.get_mut(span.col..span.col + span.col_span) {
                        slots.fill(true);
                    }
                }

                let row_rule = self.resolve_element_box_rule("tr", &row.attr);
                let row_text = DivTextStyle::of(&row_rule);
                let mut col = 0usize;
                let mut cells = Vec::new();
                let mut new_spans = Vec::new();
                for (index, cell) in row.cells.iter().enumerate() {
                    while occupied_col.get(col).copied().unwrap_or(false) {
                        col += 1;
                    }
                    if col >= MAX_TABLE_COLUMNS {
                        truncated_columns = true;
                        break;
                    }
                    let requested_span = usize::try_from(cell.col_span.max(1)).unwrap_or(1);
                    if col.saturating_add(requested_span) > MAX_TABLE_COLUMNS {
                        truncated_columns = true;
                    }
                    let mut col_span = requested_span.min(MAX_TABLE_COLUMNS - col);
                    // Avoid overlapping an already occupied `rowspan` column to the right.
                    for offset in 1..col_span {
                        if occupied_col.get(col + offset).copied().unwrap_or(false) {
                            col_span = offset;
                            break;
                        }
                    }
                    let row_span = usize::try_from(cell.row_span.max(1))
                        .unwrap_or(1)
                        .min(remaining_in_section);
                    let end_col = col + col_span;
                    if end_col > columns {
                        columns = end_col;
                        natural.resize(columns, 0.0);
                        minimum.resize(columns, 0.0);
                    }
                    let mut align = match cell.align {
                        Alignment::AlignDefault => table
                            .col_specs
                            .get(col)
                            .map_or(Align::Start, |spec| Align::from_alignment(&spec.align)),
                        ref other => Align::from_alignment(other),
                    };
                    if let Some(inline_style) = cell
                        .attr
                        .attributes
                        .iter()
                        .find(|(k, _)| k == "style")
                        .map(|(_, v)| css::inline_style(v))
                        && let Some(a) = inline_style.text_align
                    {
                        align = a;
                    }
                    let header = match self.s.html.cell_role(cell) {
                        Some(CellRole::Data) => None,
                        Some(CellRole::ColumnHeader) => Some(HeaderScope::Column),
                        Some(CellRole::RowHeader) => Some(HeaderScope::Row),
                        None => heads.scope(col),
                    };
                    let cell_tag = if header.is_some() { "th" } else { "td" };
                    let cell_rule = self.resolve_element_box_rule(cell_tag, &cell.attr);
                    let mut cell_style = base_style.clone();
                    cell_style.bold = header.is_some();
                    self.apply_text_classes(&row.attr, &mut cell_style);
                    self.apply_text_style(&row_text, &mut cell_style);
                    self.apply_text_classes(&cell.attr, &mut cell_style);
                    self.apply_text_style(&DivTextStyle::of(&cell_rule), &mut cell_style);
                    // A background of the cell or its row replaces the header
                    // tint, and a transparent cell shows its row.
                    let fill = match (cell_rule.fill, row_rule.fill) {
                        (None, None) => header.map(|_| TABLE_HEAD),
                        (cell_fill, row_fill) => cell_fill.flatten().or(row_fill.flatten()),
                    };
                    let word = source.map(|t| (t, t.cell(tree_row - 1, index).unwrap_or_default()));
                    let fill = match word {
                        Some((t, cell)) if t.fills => cell.fill,
                        _ => fill,
                    };
                    let edges = word.filter(|(t, _)| t.borders).map(|(_, cell)| cell.edges);
                    let valign = word.map_or(0.0, |(_, cell)| cell.valign);
                    let plain = source.map(|_| LineBox::plain(size, self.body_lh(), align));
                    let (pieces, paras) =
                        self.cell_flow(&cell.content, &cell_style, plain, depth, measure)?;
                    let measure_cfg = self.table_cell_break_config(f64::INFINITY, size, align);
                    let (cell_nat, cell_min) =
                        knuth_plass::measure_cell_bounds(&pieces, measure_cfg, &mut self.ts);
                    if col_span == 1 {
                        if let Some(slot) = natural.get_mut(col) {
                            *slot = slot.max(cell_nat);
                        }
                        if let Some(slot) = minimum.get_mut(col) {
                            *slot = slot.max(cell_min);
                        }
                    } else {
                        spanned_metrics.push((col, col_span, cell_nat, cell_min));
                    }
                    if row_span > 1 {
                        new_spans.push(SpannedGap {
                            col,
                            col_span,
                            rows_left: row_span - 1,
                            fill,
                            edges,
                        });
                    }
                    cells.push(CellFlow {
                        col,
                        col_span,
                        row_span,
                        align,
                        header,
                        fill,
                        edges,
                        valign,
                        pieces,
                        paras,
                    });
                    col += col_span;
                }
                if max_occ > columns {
                    columns = max_occ.min(MAX_TABLE_COLUMNS);
                    natural.resize(columns, 0.0);
                    minimum.resize(columns, 0.0);
                }
                flows.push((cells, active_spans.clone()));
                active_spans.retain_mut(|span| {
                    span.rows_left = span.rows_left.saturating_sub(1);
                    span.rows_left > 0
                });
                active_spans.extend(new_spans);
            }
        }
        distribute_spanned_widths(&spanned_metrics, &mut natural, &mut minimum, 2.0 * pad);
        Ok(BuiltTableFlows {
            flows,
            columns,
            truncated_columns,
            natural,
            minimum,
            spanned_metrics,
        })
    }

    /// Draws one table row. A row that does not fit goes to the next page,
    /// and a row taller than a page splits between pages. After each page
    /// break, the header rows in `repeat` draw again.
    pub(super) fn table_row(
        &mut self,
        row: &RowLayout,
        geometry: &TableGeometry<'_>,
        repeat: &[RowLayout],
    ) -> Result<()> {
        let pads = geometry.pad.y();
        let total = row
            .cells
            .iter()
            .map(|cell| cell.lines.len())
            .max()
            .unwrap_or(0)
            .max(1);
        let page = self.top() - self.bottom() - 2.0 * self.reserved_bottom_pad() - pads;
        let page_lines = row_fit(row, geometry, 0, page);
        let mut start = 0;
        // After a page break, the row draws at least one line once no earlier
        // note continues, so the loop always ends.
        let mut fresh = false;
        loop {
            let fit = row_fit(row, geometry, start, self.y - self.content_bottom() - pads);
            let remaining = total - start;
            let whole = remaining as f64 <= fit;
            let whole_row_fits_on_new_page = start == 0 && remaining as f64 <= page_lines;
            if !whole && !fresh && !self.at_top() && (fit < 1.0 || whole_row_fits_on_new_page) {
                self.table_break(geometry, repeat)?;
                fresh = true;
                continue;
            }
            let count = if whole {
                remaining
            } else {
                (fit.max(1.0) as usize).min(remaining)
            };
            let Some(count) = self.admit_row_notes(row, geometry, start, count, fresh)? else {
                self.table_break(geometry, repeat)?;
                fresh = true;
                continue;
            };
            self.table_segment(row, geometry, start, start + count)?;
            start += count;
            if start >= total {
                return Ok(());
            }
            self.table_break(geometry, repeat)?;
            fresh = true;
        }
    }

    /// Returns how many of the `count` lines from `start` stay on this page
    /// with room for the notes that they call, or `None` when the row must
    /// go to the next page. With `force`, the lines stay unless an earlier
    /// note continues on the next pages.
    fn admit_row_notes(
        &mut self,
        row: &RowLayout,
        geometry: &TableGeometry<'_>,
        start: usize,
        count: usize,
        force: bool,
    ) -> Result<Option<usize>> {
        let calls_in = |layout: &Self, to: usize| {
            layout.note_calls(row.cells.iter().flat_map(|cell| {
                let end = to.min(cell.lines.len());
                cell.lines.get(start.min(end)..end).unwrap_or(&[])
            }))
        };
        if calls_in(self, start + count).is_empty() {
            return Ok(Some(count));
        }
        for lines in (1..=count).rev() {
            let calls = calls_in(self, start + lines);
            let (_, height) = self.segment_metrics(row, geometry, start, start + lines);
            if calls.is_empty() || self.reserve_notes(&calls, height, false)? {
                return Ok(Some(lines));
            }
        }
        if force {
            let calls = calls_in(self, start + count);
            let (_, height) = self.segment_metrics(row, geometry, start, start + count);
            if self.reserve_notes(&calls, height, true)? {
                return Ok(Some(count));
            }
        }
        Ok(None)
    }

    /// Starts a new page and draws the header rows again. The repeated
    /// rows are artifact content, as the first copy is the document content.
    pub(super) fn table_break(
        &mut self,
        geometry: &TableGeometry<'_>,
        repeat: &[RowLayout],
    ) -> Result<()> {
        self.new_page()?;
        self.tags.begin_artifact();
        let result = repeat
            .iter()
            .try_for_each(|header| self.table_row(header, geometry, &[]));
        self.tags.end_artifact();
        result
    }

    pub(super) fn table_segment(
        &mut self,
        row: &RowLayout,
        geometry: &TableGeometry<'_>,
        from: usize,
        to: usize,
    ) -> Result<()> {
        let TableGeometry {
            lefts,
            widths,
            size,
            lh,
            pad,
        } = *geometry;
        let top = self.y;
        let (cell_tops, height) = self.segment_metrics(row, geometry, from, to);
        let mut grid = String::new();
        let mut fills = String::new();
        for (index, cell) in row.cells.iter().enumerate() {
            let tops = cell_tops.of(index);
            let cell_x = lefts.get(cell.col).copied().unwrap_or(0.0);
            let cell_w: f64 = widths
                .get(cell.col..cell.col + cell.span)
                .unwrap_or(&[])
                .iter()
                .sum();
            if let Some(color) = cell.fill {
                let x = self.shift_x(cell_x);
                fill(&mut fills, color, x, top - height, cell_w, height);
            }
            let end = to.min(cell.lines.len());
            let lines = cell.lines.get(from.min(end)..end).unwrap_or(&[]);
            let used = (lines.len().checked_sub(1))
                .and_then(|last| Some((tops.get(last)?, cell.line_box(from + last, size, lh))))
                .map_or(pad.top, |(offset, line)| offset + line.lh + line.after);
            let drop = cell.valign * (height - pad.bottom - used);
            self.tags.push(cell.elem);
            for (offset, line) in lines.iter().enumerate() {
                let line_top = tops
                    .get(offset)
                    .map_or(top - pad.top - offset as f64 * lh, |offset| top - offset);
                let line_box = cell.line_box(from + offset, size, lh);
                self.draw_line(
                    line,
                    cell_x + pad.start,
                    cell_w - pad.x(),
                    line_top - drop,
                    line_box.lh,
                    line_box.size,
                    line_box.align,
                );
            }
            self.tags.end();
            let rect = [self.shift_x(cell_x), top - height, cell_w, height];
            let whole = cell.row_span <= 1;
            match &cell.edges {
                Some(edges) => stroke_edges(&mut grid, edges, rect, true, whole),
                None if whole => {
                    let [x, y, w, h] = rect;
                    stroke_rect(&mut grid, GRID, x, y, w, h);
                }
                None => {
                    let [x, y, w, h] = rect;
                    stroke_cell_edges(&mut grid, GRID, x, y, w, h, true, false);
                }
            }
        }
        for gap in &row.spanned_gaps {
            let cell_x = lefts.get(gap.col).copied().unwrap_or(0.0);
            let cell_w: f64 = widths
                .get(gap.col..gap.col + gap.col_span)
                .unwrap_or(&[])
                .iter()
                .sum();
            if let Some(color) = gap.fill {
                let x = self.shift_x(cell_x);
                fill(&mut fills, color, x, top - height, cell_w, height);
            }
            let rect = [self.shift_x(cell_x), top - height, cell_w, height];
            match &gap.edges {
                Some(edges) => stroke_edges(&mut grid, edges, rect, false, gap.rows_left == 1),
                None => {
                    let [x, y, w, h] = rect;
                    stroke_cell_edges(&mut grid, GRID, x, y, w, h, false, gap.rows_left == 1);
                }
            }
        }
        if !fills.is_empty() {
            let z = self.frame_z + self.frames.len() + 1;
            self.bg(z).push_str(&fills);
        }
        self.fg(Mark::Artifact).push_str(&grid);
        self.y -= height;
        self.check_size()
    }

    fn segment_metrics(
        &self,
        row: &RowLayout,
        geometry: &TableGeometry<'_>,
        from: usize,
        to: usize,
    ) -> (LineTops, f64) {
        let TableGeometry { size, lh, pad, .. } = *geometry;
        if row.cells.iter().any(|cell| !cell.boxes.is_empty()) {
            let mut height = pad.y();
            let tops = row
                .cells
                .iter()
                .map(|cell| {
                    let end = to.min(cell.lines.len());
                    let lines = cell.lines.get(from.min(end)..end).unwrap_or(&[]);
                    let mut cursor = pad.top;
                    let tops = (from..).zip(lines).map(|(k, line)| {
                        let line_box = cell.line_box(k, size, lh);
                        let (above, below) =
                            line.line_vertical_extra(line_box.size, line_box.lh, &self.ts);
                        cursor += line_box.before + above.max(0.0);
                        let top = cursor;
                        cursor += line_box.lh + below.max(0.0) + line_box.after;
                        top
                    });
                    let tops = tops.collect();
                    height = height.max(cursor + pad.bottom);
                    tops
                })
                .collect();
            return (LineTops::Cells(tops), height);
        }
        let line_count = to.saturating_sub(from);
        let mut line_above = vec![0.0f64; line_count];
        let mut line_below = vec![0.0f64; line_count];
        for cell in &row.cells {
            let end = to.min(cell.lines.len());
            for (offset, line) in cell
                .lines
                .get(from.min(end)..end)
                .unwrap_or(&[])
                .iter()
                .enumerate()
            {
                let (above, below) = line.line_vertical_extra(size, lh, &self.ts);
                if let Some(slot) = line_above.get_mut(offset) {
                    *slot = slot.max(above.max(0.0));
                }
                if let Some(slot) = line_below.get_mut(offset) {
                    *slot = slot.max(below.max(0.0));
                }
            }
        }
        let mut line_offsets = Vec::with_capacity(line_count);
        let mut cursor = pad.top;
        for offset in 0..line_count {
            let above = line_above.get(offset).copied().unwrap_or(0.0);
            let below = line_below.get(offset).copied().unwrap_or(0.0);
            cursor += above;
            line_offsets.push(cursor);
            cursor += lh + below;
        }
        let height = (cursor + pad.bottom).max(line_count as f64 * lh + pad.y());
        (LineTops::Shared(line_offsets), height)
    }

    fn cell_flow(
        &mut self,
        blocks: &'d [Block],
        style: &RunStyle,
        plain: Option<LineBox>,
        depth: usize,
        measure: bool,
    ) -> Result<(Vec<Piece>, Vec<WordPara>)> {
        let mut out = Vec::new();
        let mut paras = Vec::new();
        let source = &self.s.source;
        let Some(plain) = plain.filter(|_| blocks.iter().any(|b| source.block(b).is_some())) else {
            self.flow_into(blocks, style, depth, &mut out, measure)?;
            return Ok((out, paras));
        };
        for block in blocks {
            let mark = out.len();
            if !paras.is_empty() {
                out.push(Piece::Break);
            }
            let start = out.len();
            let format = source.block(block).copied();
            let line = format.map_or(plain, |f| LineBox {
                before: f.before,
                after: f.after,
                size: f.size,
                lh: f.line_height(),
                align: f.align,
            });
            let style = match format {
                Some(format) => &self.para_style(format.size, Some(format)),
                None => style,
            };
            self.flow_into(slice::from_ref(block), style, depth, &mut out, measure)?;
            if out.len() == start {
                out.truncate(mark);
            } else {
                paras.push(WordPara {
                    pieces: start..out.len(),
                    line,
                });
            }
        }
        Ok((out, paras))
    }

    fn wrap_cell(&mut self, cell: &CellFlow, w: f64, size: f64) -> (Vec<Line>, Vec<LineBox>) {
        let dir = paragraph_base_direction(&cell.pieces, self.effective_dir());
        if cell.paras.is_empty() {
            let lines = self.wrap_table_cell(&cell.pieces, w, size, cell.align, dir);
            return (lines, Vec::new());
        }
        let (mut lines, mut boxes) = (Vec::new(), Vec::new());
        for WordPara { pieces, line: para } in &cell.paras {
            let pieces = cell.pieces.get(pieces.clone()).unwrap_or_default();
            let wrapped = self.wrap_table_cell(pieces, w, para.size, para.align, dir);
            let last = wrapped.len().saturating_sub(1);
            for (k, line) in wrapped.into_iter().enumerate() {
                lines.push(line);
                boxes.push(LineBox {
                    before: if k == 0 { para.before } else { 0.0 },
                    after: if k == last { para.after } else { 0.0 },
                    ..*para
                });
            }
        }
        (lines, boxes)
    }

    pub(super) fn cell_height(&mut self, cell: &CellFlow, w: f64, size: f64, lh: f64) -> f64 {
        let (lines, boxes) = self.wrap_cell(cell, w, size);
        if boxes.is_empty() {
            lines.len() as f64 * lh
        } else {
            boxes.iter().map(LineBox::height).sum()
        }
    }
}

fn row_fit(row: &RowLayout, geometry: &TableGeometry<'_>, start: usize, room: f64) -> f64 {
    let TableGeometry { size, lh, .. } = *geometry;
    if row.cells.iter().all(|cell| cell.boxes.is_empty()) {
        return (room / lh).floor();
    }
    let mut fit = f64::INFINITY;
    for cell in &row.cells {
        let mut used = 0.0;
        for k in start..cell.lines.len() {
            used += cell.line_box(k, size, lh).height();
            if used > room {
                fit = fit.min((k - start) as f64);
                break;
            }
        }
    }
    fit
}
