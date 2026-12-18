use super::*;
use weavon_core::shared::text_from;

pub(super) fn grid_span_lines(
    g: &Grid<'_>,
    l: &Layout<'_>,
    docs: &[Doc],
    line_columns: usize,
    no_wrap: bool,
    header_rule: bool,
    output_limit: usize,
) -> Result<Vec<Text>> {
    let columns = g.aligns.len();
    if l.owner.is_empty() {
        return Ok(Vec::new());
    }
    if columns == 0 {
        return Ok(vec![text_from("|  |"); l.owner.len()]);
    }
    let widths = span_column_widths(g, l, docs, line_columns, no_wrap);
    if widths
        .iter()
        .copied()
        .fold(1usize, |total, width| total.saturating_add(width + 3))
        > output_limit
    {
        return Err(crate::table_size_error().into());
    }
    let texts: Vec<Vec<Text>> = l
        .cells
        .iter()
        .zip(docs)
        .map(|(p, doc)| doc_lines(doc, Some(span_width(&widths, p))))
        .collect();
    let heights = span_row_heights(l, &texts);
    let rows = l.owner.len();
    // Both the alignment line of a headless table (top border) and the
    // header separator (`===`) have a `+` wherever any row has a cell edge,
    // and each cell marks `:` on its own start/end column according to the
    // column alignment of its starting column.
    let top_edge: Vec<bool> = (0..columns)
        .map(|c| c > 0 && (0..rows).any(|r| !l.same(r, c - 1, c)))
        .collect();
    let mut align_left = vec![false; columns];
    let mut align_right = vec![false; columns];
    let mut mark_align = |start: usize, end: usize| match g
        .aligns
        .get(start)
        .copied()
        .unwrap_or(Alignment::AlignDefault)
    {
        Alignment::AlignLeft => *align_left.at_mut(start) = true,
        Alignment::AlignRight => *align_right.at_mut(end) = true,
        Alignment::AlignCenter => {
            *align_left.at_mut(start) = true;
            *align_right.at_mut(end) = true;
        }
        Alignment::AlignDefault => {}
    };
    for p in &l.cells {
        mark_align(p.col, p.col + p.cols - 1);
    }
    for row in &l.owner {
        for (c, slot) in row.iter().enumerate() {
            if slot.is_none() {
                mark_align(c, c);
            }
        }
    }
    let mut tops = Vec::with_capacity(rows);
    let mut y = 0;
    for height in &heights {
        tops.push(y);
        y += height + 1;
    }
    let table = SpanTable {
        l,
        docs,
        widths: &widths,
        texts: &texts,
        tops: &tops,
        top_edge: &top_edge,
        align_left: &align_left,
        align_right: &align_right,
    };
    span_rows(&table, &heights, header_rule, output_limit)
}

fn span_column_widths(
    g: &Grid<'_>,
    l: &Layout<'_>,
    docs: &[Doc],
    line_columns: usize,
    no_wrap: bool,
) -> Vec<usize> {
    let columns = g.aligns.len();
    let room = |part: f64| {
        let chars = (line_columns as f64 * part).floor();
        let chars = if chars.is_finite() && chars > 0.0 {
            (chars as usize).min(crate::MAX_RUN)
        } else {
            0
        };
        chars.saturating_sub(3)
    };
    let explicit_w: Vec<usize> = g.widths.iter().map(|&w| room(w)).collect();
    let mut has_explicit: Vec<bool> = explicit_w.iter().map(|&w| w > 0).collect();
    for placed in &l.cells {
        if placed.cols > 1 {
            let span = placed.col..placed.col + placed.cols;
            if room(g.widths.at(span.clone()).iter().sum()) > 0 {
                for flag in has_explicit.at_mut(span) {
                    *flag = true;
                }
            }
        }
    }
    let relative = has_explicit.iter().any(|&h| h);
    let mut widths = vec![1usize; columns];
    if relative {
        for row in &l.owner {
            for (c, slot) in row.iter().enumerate() {
                if slot.is_none()
                    && let Some(&w) = explicit_w.get(c)
                {
                    widths[c] = widths[c].max(w.max(1));
                }
            }
        }
    }
    let mut default_nat = vec![1usize; columns];
    let mut default_min = vec![0usize; columns];
    for (placed, doc) in l.cells.iter().zip(docs) {
        if placed.cols == 1 {
            let nat = doc.offset().max(1);
            default_nat[placed.col] = default_nat[placed.col].max(nat);
            default_min[placed.col] = default_min[placed.col].max(doc.min_offset());
            let mut width = if relative && !no_wrap {
                doc.min_offset().max(1)
            } else {
                nat
            };
            if relative && let Some(&w) = explicit_w.get(placed.col) {
                width = width.max(w.max(1));
            }
            widths[placed.col] = widths[placed.col].max(width);
        }
    }
    for (placed, doc) in l.cells.iter().zip(docs) {
        if placed.cols > 1 {
            let span = placed.col..placed.col + placed.cols;
            let width = if relative {
                let min_w = if no_wrap {
                    doc.offset().max(1)
                } else {
                    doc.min_offset().max(1)
                };
                room(g.widths.at(span.clone()).iter().sum()).max(min_w)
            } else {
                doc.offset().max(1)
            };
            // Pandoc gives each spanned column the quotient plus the remainder.
            let share = width / placed.cols + width % placed.cols;
            let min_raw = doc.min_offset();
            let min_share = min_raw / placed.cols + min_raw % placed.cols;
            for c in span {
                widths[c] = widths[c].max(share);
                default_min[c] = default_min[c].max(min_share);
            }
        }
    }
    if relative {
        let (defaults, explicit): (Vec<usize>, Vec<usize>) =
            (0..columns).partition(|&c| !has_explicit.copy_at(c));
        if !defaults.is_empty() {
            if no_wrap {
                for &c in &defaults {
                    widths[c] = widths[c].max(default_nat[c]);
                }
            } else {
                let used: usize = explicit.iter().map(|&c| widths.copy_at(c)).sum();
                let left = line_columns
                    .saturating_sub(3 * columns + 1)
                    .saturating_sub(used);
                let wanted: Vec<usize> = defaults.iter().map(|&i| default_nat.copy_at(i)).collect();
                for (&c, fitted) in defaults.iter().zip(fit_widths(&wanted, left)) {
                    *widths.at_mut(c) = fitted.max(default_min.copy_at(c));
                }
            }
        }
    }
    if !relative && !no_wrap {
        widths = fit_grid_widths(&widths, line_columns);
        for (placed, doc) in l.cells.iter().zip(docs) {
            let width = doc.min_offset().max(1);
            let share = width / placed.cols + width % placed.cols;
            for slot in widths.at_mut(placed.col..placed.col + placed.cols) {
                *slot = (*slot).max(share);
            }
        }
    }
    widths
}

fn span_row_heights(l: &Layout<'_>, texts: &[Vec<Text>]) -> Vec<usize> {
    // The text of a cell that spans rows stays in its first row.
    let mut heights = vec![1usize; l.owner.len()];
    for (p, text) in l.cells.iter().zip(texts) {
        heights[p.row] = heights[p.row].max(text.len());
    }
    heights
}

struct SpanTable<'a> {
    l: &'a Layout<'a>,
    docs: &'a [Doc],
    widths: &'a [usize],
    texts: &'a [Vec<Text>],
    tops: &'a [usize],
    top_edge: &'a [bool],
    align_left: &'a [bool],
    align_right: &'a [bool],
}

fn span_width(widths: &[usize], p: &Placed<'_>) -> usize {
    widths.at(p.col..p.col + p.cols).iter().sum::<usize>() + 3 * (p.cols - 1)
}

impl SpanTable<'_> {
    fn span_border(
        &self,
        y: usize,
        above: Option<usize>,
        below: Option<usize>,
        fill: char,
        aligns: bool,
    ) -> Text {
        let l = self.l;
        let columns = self.widths.len();
        let owner = |c: usize| {
            let row = above.or(below)?;
            let index = l.owner.at(row)[c]?;
            let shown = match (above, below) {
                (Some(a), Some(b)) => l.owner.at(a)[c] == l.owner.at(b)[c],
                _ => above == below,
            };
            shown.then_some(index)
        };
        let vertical = |row: Option<usize>, c: usize| row.is_some_and(|r| !l.same(r, c - 1, c));
        let mut out = Text::default();
        let mut c = 0;
        while c < columns {
            let shown = owner(c);
            let junction = |filled: bool| {
                if c == 0 {
                    if filled { '+' } else { '|' }
                } else {
                    let before = owner(c - 1);
                    let edge = if aligns {
                        self.top_edge.copy_at(c)
                    } else {
                        vertical(above, c) || vertical(below, c)
                    };
                    match (before, shown) {
                        (Some(_), Some(_)) => '|',
                        (None, None) if !edge => fill,
                        _ => '+',
                    }
                }
            };
            match shown {
                Some(index) => {
                    let p = l.cells.at(index);
                    out.push(junction(false));
                    let text = self.texts[index]
                        .get(y - self.tops[p.row])
                        .map_or("", Text::as_str);
                    let raw_width = span_width(self.widths, p);
                    let width = if raw_width == 0 && !self.docs.at(index).is_empty() {
                        1
                    } else {
                        raw_width
                    };
                    out.push(' ');
                    out.push_str(&pad_text(Alignment::AlignLeft, width, text));
                    out.push(' ');
                    c = p.col + p.cols;
                }
                None => {
                    out.push(if fill == ' ' { '|' } else { junction(true) });
                    let left = if aligns && self.align_left.copy_at(c) {
                        ':'
                    } else {
                        fill
                    };
                    let right = if aligns && self.align_right.copy_at(c) {
                        ':'
                    } else {
                        fill
                    };
                    out.push(left);
                    out.extend(std::iter::repeat_n(fill, self.widths.copy_at(c)));
                    out.push(right);
                    c += 1;
                }
            }
        }
        out.push(if fill == ' ' || owner(columns - 1).is_some() {
            '|'
        } else {
            '+'
        });
        out
    }
}

fn span_rows(
    table: &SpanTable<'_>,
    heights: &[usize],
    header_rule: bool,
    output_limit: usize,
) -> Result<Vec<Text>> {
    let l = table.l;
    let rows = l.owner.len();
    let fill_after = |r: usize| {
        let foot_edge = l.foot_start.is_some_and(|f| r + 1 == f || r + 1 == rows);
        if header_rule && r + 1 == l.head_rows || foot_edge {
            '='
        } else {
            '-'
        }
    };
    let mut lines = Vec::new();
    let mut remaining = output_limit;
    let mut push_line = |text: Text| -> Result<()> {
        remaining = remaining
            .checked_sub(text.len() + usize::from(!lines.is_empty()))
            .ok_or_else(crate::table_size_error)?;
        lines.push(text);
        Ok(())
    };
    push_line(table.span_border(
        0,
        None,
        (rows > 0).then_some(0),
        '-',
        !header_rule || l.head_rows == 0,
    ))?;
    for (r, &height) in heights.iter().enumerate() {
        for k in 0..height {
            push_line(table.span_border(table.tops.copy_at(r) + k, Some(r), Some(r), ' ', false))?;
        }
        let below = (r + 1 < rows).then_some(r + 1);
        let aligns = header_rule && r + 1 == l.head_rows;
        push_line(table.span_border(
            table.tops.copy_at(r) + height,
            Some(r),
            below,
            fill_after(r),
            aligns,
        ))?;
    }
    Ok(lines)
}

impl W<'_> {
    /// Lays out a grid table whose cells can span rows and columns.
    pub(super) fn span_grid_lines(&mut self, g: &Grid<'_>, l: &Layout<'_>) -> Result<Vec<Text>> {
        // Pandoc evaluates grid-table sections in head -> foot -> body order.
        let mut docs: Vec<Option<Doc>> = vec![None; l.cells.len()];
        let is_foot = |p: &Placed<'_>| l.foot_start.is_some_and(|f| p.row >= f);
        for (index, placed) in l.cells.iter().enumerate() {
            if placed.row < l.head_rows {
                *docs.at_mut(index) = Some(self.cell_doc(placed.cell)?);
            }
        }
        for (index, placed) in l.cells.iter().enumerate() {
            if is_foot(placed) {
                *docs.at_mut(index) = Some(self.cell_doc(placed.cell)?);
            }
        }
        for (index, placed) in l.cells.iter().enumerate() {
            if placed.row >= l.head_rows && !is_foot(placed) {
                *docs.at_mut(index) = Some(self.cell_doc(placed.cell)?);
            }
        }
        let docs: Vec<Doc> = docs.into_iter().map(Option::unwrap_or_default).collect();
        let no_wrap = matches!(self.opts.wrap_text, weavon_core::WrapOption::WrapNone)
            || (!self.plain() && self.has(Extension::HardLineBreaks));
        grid_span_lines(
            g,
            l,
            &docs,
            crate::run_length(self.opts.columns),
            no_wrap,
            true,
            usize::MAX,
        )
    }

    fn grid_cell_docs(&mut self, g: &Grid<'_>) -> Result<CellDocs> {
        let mut head = None;
        if let Some(row) = &g.head {
            let mut cells = Vec::new();
            for cell in row {
                cells.push(self.cell_doc(cell)?);
            }
            head = Some(cells);
        }
        let foot_start = g.foot_start.unwrap_or(g.body.len());
        let mut foot_rows = Vec::with_capacity(g.body.len().saturating_sub(foot_start));
        for row in g.body.at(foot_start..) {
            let mut cells = Vec::new();
            for cell in row {
                cells.push(self.cell_doc(cell)?);
            }
            foot_rows.push(cells);
        }
        let mut body = Vec::with_capacity(g.body.len());
        for row in g.body.at(..foot_start) {
            let mut cells = Vec::new();
            for cell in row {
                cells.push(self.cell_doc(cell)?);
            }
            body.push(cells);
        }
        body.extend(foot_rows);
        Ok((head, body))
    }

    pub(super) fn grid_lines(&mut self, g: &Grid<'_>) -> Result<Vec<Text>> {
        if g.head.is_none() && g.body.is_empty() {
            return Ok(Vec::new());
        }
        let columns = g.aligns.len();
        if columns == 0 {
            let count = usize::from(g.head.is_some()) + g.body.len();
            return Ok(vec![text_from("|  |"); count]);
        }
        let docs = self.grid_cell_docs(g)?;
        let no_wrap = matches!(self.opts.wrap_text, weavon_core::WrapOption::WrapNone)
            || (!self.plain() && self.has(Extension::HardLineBreaks));
        let relative =
            Self::relative_widths(g, &docs, self.opts.columns, 3, 0, no_wrap).map(|mut widths| {
                // Columns without a positive explicit width share the remaining room.
                let col_room = self.opts.columns.max(0) as f64;
                let (defaults, explicit): (Vec<usize>, Vec<usize>) =
                    (0..widths.len()).partition(|&i| {
                        g.widths.get(i).is_none_or(|&w| {
                            let chars = (col_room * w).floor();
                            !chars.is_finite() || chars <= 3.0
                        })
                    });
                if defaults.is_empty() {
                    return widths;
                }
                let natural =
                    Self::natural_widths(&docs.0, &docs.1, columns, |doc| doc.offset().max(1));
                if no_wrap {
                    for &index in &defaults {
                        if let (Some(width), Some(&nat)) =
                            (widths.get_mut(index), natural.get(index))
                        {
                            *width = (*width).max(nat);
                        }
                    }
                    return widths;
                }
                let used: usize = explicit.iter().filter_map(|&i| widths.get(i)).sum();
                let room = crate::run_length(self.opts.columns)
                    .saturating_sub(3 * columns + 1)
                    .saturating_sub(used);
                let minimum = Self::natural_widths(&docs.0, &docs.1, columns, Doc::min_offset);
                let wanted: Vec<usize> = defaults
                    .iter()
                    .map(|&i| natural.get(i).copied().unwrap_or(0))
                    .collect();
                for (&index, fitted) in defaults.iter().zip(fit_widths(&wanted, room)) {
                    if let Some(width) = widths.get_mut(index) {
                        *width = fitted.max(minimum.get(index).copied().unwrap_or(0));
                    }
                }
                widths
            });
        let widths = relative.unwrap_or_else(|| {
            let natural =
                Self::natural_widths(&docs.0, &docs.1, columns, |doc| doc.offset().max(1));
            if no_wrap {
                return natural;
            }
            let mut widths = fit_grid_widths(&natural, crate::run_length(self.opts.columns));
            let minimum =
                Self::natural_widths(&docs.0, &docs.1, columns, |doc| doc.min_offset().max(1));
            for (width, minimum) in widths.iter_mut().zip(minimum) {
                *width = (*width).max(minimum).max(1);
            }
            widths
        });
        let (head, body) = Self::rows_lines(&docs, Some(&widths), true);
        let border = |fill: char, aligns: bool| -> Text {
            let mut out = text_from("+");
            for (index, width) in widths.iter().enumerate() {
                let align = g
                    .aligns
                    .get(index)
                    .copied()
                    .unwrap_or(Alignment::AlignDefault);
                let (left, right) = match (aligns, align) {
                    (true, Alignment::AlignLeft) => (':', fill),
                    (true, Alignment::AlignRight) => (fill, ':'),
                    (true, Alignment::AlignCenter) => (':', ':'),
                    _ => (fill, fill),
                };
                out.push(left);
                out.extend(std::iter::repeat_n(fill, *width));
                out.push(right);
                out.push('+');
            }
            out
        };
        let make_row = |cells: &[Vec<Text>], row_docs: &[Doc]| -> Vec<Text> {
            let height = cells.iter().map(Vec::len).max().unwrap_or(0).max(1);
            (0..height)
                .map(|line| {
                    let mut out = text_from("|");
                    for index in 0..columns {
                        let raw_width = widths.get(index).copied().unwrap_or(1);
                        let non_empty = row_docs.get(index).is_some_and(|doc| !doc.is_empty());
                        let width = if raw_width == 0 && non_empty {
                            1
                        } else {
                            raw_width
                        };
                        let text = cells
                            .get(index)
                            .and_then(|c| c.get(line))
                            .map_or("", Text::as_str);
                        out.push_str(&weavon_ast::join_text!(
                            " ",
                            pad_text(Alignment::AlignLeft, width, text),
                            " |"
                        ));
                    }
                    out
                })
                .collect()
        };
        let mut lines = Vec::new();
        match (&head, &docs.0) {
            (Some(cells), Some(head_docs)) => {
                lines.push(border('-', false));
                lines.extend(make_row(cells, head_docs));
                lines.push(border('=', true));
            }
            _ => lines.push(border('-', true)),
        }
        for (index, (row, row_docs)) in body.iter().zip(&docs.1).enumerate() {
            let foot_end = g.foot_start.is_some() && index + 1 == body.len();
            if g.foot_start == Some(index)
                && (index > 0 || g.head.is_none())
                && let Some(last) = lines.last_mut()
            {
                *last = border('=', false);
            }
            lines.extend(make_row(row, row_docs));
            lines.push(border(if foot_end { '=' } else { '-' }, false));
        }
        Ok(lines)
    }
}
