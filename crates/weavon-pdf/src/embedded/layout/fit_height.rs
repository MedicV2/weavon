use super::*;
use weavon_ast::{Format, Text};

impl<'d> Layout<'d, '_> {
    /// Computes the initial fit height of the first visible child or
    /// synchronized `.column` row inside a `.columns` wrapper before recording
    /// its anchor, skipping leading zero-height blocks such as HTML comments.
    pub(super) fn columns_first_unit_fit_height(
        &mut self,
        children: &'d [Block],
        gap: f64,
        cw: f64,
        extra_pad: f64,
        depth: usize,
    ) -> Result<(f64, bool)> {
        let mut index = 0;
        while let Some(cur) = children.get(index) {
            if is_column_div(cur) {
                let mut end = index;
                while children.get(end).is_some_and(is_column_div) {
                    end += 1;
                }
                if end - index >= 2 && cw >= (end - index) as f64 * MIN_COLUMN_WIDTH {
                    let count = end - index;
                    let max_gap =
                        ((cw - count as f64 * MIN_COLUMN_WIDTH) / (count - 1) as f64).max(0.0);
                    let gap = gap.min(max_gap);
                    let available = cw - gap * (count - 1) as f64;
                    let cols: Vec<(&Attr, &'d [Block])> = children
                        .get(index..end)
                        .unwrap_or(&[])
                        .iter()
                        .filter_map(|blk| match blk {
                            Block::Div(d) => Some((&d.0, d.1.as_slice())),
                            _ => None,
                        })
                        .collect();
                    let specs: Vec<Option<f64>> = cols
                        .iter()
                        .map(|(a, _)| column_width_spec(a, available))
                        .collect();
                    let widths = resolve_column_widths(&specs, available, MIN_COLUMN_WIDTH);
                    let mut max_h = self.body_lh();
                    let mut fb = false;
                    for (&(a, c), &col_w) in cols.iter().zip(&widths) {
                        let (h, b) =
                            self.column_initial_fit_height(a, c, col_w, extra_pad, depth)?;
                        max_h = max_h.max(h);
                        fb |= b;
                    }
                    return Ok((max_h, fb));
                }
            }
            let (h, fb) = self.block_initial_fit_height(cur, cw, extra_pad, depth)?;
            if h > 0.0 || fb {
                return Ok((h, fb));
            }
            index += 1;
        }
        Ok((0.0, false))
    }

    /// Computes the side-effect-free initial fit height of a task list item's
    /// first paragraph or single-image body at width `cw`.
    pub(super) fn task_first_fit_height(
        &mut self,
        rest_str: &str,
        rest_inlines: &'d [Inline],
        style: &RunStyle,
        id: StyleId,
        cw: f64,
        extra_pad: f64,
    ) -> Result<f64> {
        let lh = self.body_lh();
        if rest_str.is_empty()
            && let Some((attr, _, target)) = single_image(rest_inlines)
            && let Some(ih) = self.measure_block_image_height(attr, &target.url, cw, extra_pad)?
        {
            return Ok(ih);
        }
        let lines = if rest_str.is_empty() {
            self.measure_inlines_lines(rest_inlines, style, cw, 0)?
        } else {
            let mut pieces = Vec::new();
            push_words(&mut pieces, rest_str, id, style.caps);
            self.measure_inlines_into(rest_inlines, style, 0, &mut pieces)?;
            self.wrap_prose(&pieces, cw, self.s.font_size, self.s.text_align)
                .len()
        };
        Ok(if lines >= 2 { 2.0 * lh } else { lh })
    }

    /// Pure equivalent of `flow` for measuring table cells without mutating
    /// links, notes, formulas, anchors, or structure tags.
    pub(super) fn measure_flow(
        &mut self,
        blocks: &'d [Block],
        style: &RunStyle,
        depth: usize,
    ) -> Result<Vec<Piece>> {
        let mut out = Vec::new();
        self.flow_into(blocks, style, depth, &mut out, true)?;
        Ok(out)
    }

    /// Side-effect-free height of a table's first unbreakable row unit at width
    /// `w`, matching `table_row`'s whole-row page-break rule.
    pub(super) fn measure_table_first_row_height(
        &mut self,
        table: &'d Table,
        w: f64,
        extra_pad: f64,
        depth: usize,
    ) -> Result<f64> {
        self.measure_table_height(table, w, Some(extra_pad), depth)
    }

    /// Computes the minimum initial vertical height required by a `.column`
    /// item's first unbreakable unit (without mutating links, notes, formulas,
    /// or structure tags), plus whether it requires a fresh page.
    pub(super) fn column_initial_fit_height(
        &mut self,
        attr: &Attr,
        children: &'d [Block],
        w: f64,
        extra_pad: f64,
        depth: usize,
    ) -> Result<(f64, bool)> {
        let lh = self.body_lh();
        if Callout::from_block(&Block::div(attr.clone(), Vec::new())).is_some() {
            let pad = FrameKind::Callout {
                accent: TEXT,
                fill: TEXT,
            }
            .padding();
            return Ok((2.0 * pad + 2.0 * lh, false));
        }
        let style = self.resolve_div_style(attr);
        let pushed = if style.text.has_any() {
            self.mods.push(Mod::Style(style.text.clone()));
            1
        } else {
            0
        };
        let result = (|| -> Result<(f64, bool)> {
            let (pad_y, cw, box_min) = if style.has_box() {
                let (pad_y, pad_x) = style.resolved_padding();
                let hpad = pad_x.min((w - MIN_COLUMN_WIDTH.min(w * 0.5)).max(0.0) / 2.0);
                (pad_y, (w - 2.0 * hpad).max(1.0), 2.0 * pad_y + lh)
            } else {
                (0.0, w, 0.0)
            };
            let mut child_h = 0.0;
            let mut force_break = false;
            for child in children {
                let (h, fb) =
                    self.block_initial_fit_height(child, cw, extra_pad + pad_y, depth + 1)?;
                if h > 0.0 || fb {
                    child_h = h;
                    force_break = fb;
                    break;
                }
            }
            Ok(((2.0 * pad_y + child_h).max(box_min), force_break))
        })();
        self.mods.truncate(self.mods.len().saturating_sub(pushed));
        result
    }

    /// Side-effect-free estimate of the initial unbreakable fit height of
    /// `block` at width `w` when `extra_pad` of vertical frame padding will be
    /// opened around it.
    pub(super) fn block_initial_fit_height(
        &mut self,
        block: &'d Block,
        w: f64,
        extra_pad: f64,
        depth: usize,
    ) -> Result<(f64, bool)> {
        let lh = self.body_lh();
        if depth > self.max_depth {
            return Ok((lh, false));
        }
        match block {
            Block::Header(b) => {
                let (level, _, inlines) = &**b;
                let (idx, heading_lh, line_count) =
                    self.measure_heading_lines(*level, inlines, w)?;
                let force_break = idx < self.s.heading_break;
                let keep = line_count as f64 * heading_lh + 2.5 * lh;
                let before = if self.at_top() && extra_pad == 0.0 {
                    0.0
                } else {
                    self.s.headings.get(idx).map_or(0.0, |h| h.before)
                };
                Ok((before + keep, force_break))
            }
            Block::Para(inlines) | Block::Plain(inlines) => {
                let Some(format) = self.s.source.block(block).copied() else {
                    return self.para_fit_height(inlines, w, extra_pad, lh);
                };
                let (_, lh, _, w) = format.frame(0.0, w);
                let (height, force) = self.para_fit_height(inlines, w, extra_pad, lh)?;
                Ok((format.before + height, force))
            }
            Block::Figure(b) => {
                let (_, _, children) = &**b;
                match children.first() {
                    Some(first) => self.block_initial_fit_height(first, w, extra_pad, depth + 1),
                    None => Ok((0.0, false)),
                }
            }
            Block::CodeBlock(_) => {
                let size = self.s.font_size * 0.86;
                let code_lh = size * 1.38;
                let pad = FrameKind::Code {
                    fill: CODE_FILL,
                    border: CODE_BORDER,
                }
                .padding();
                Ok((2.0 * pad + code_lh, false))
            }
            Block::BlockQuote(children) => {
                let pad = FrameKind::Quote.padding();
                let (_, cw) = indent(0.0, w, 14.0);
                let (child_h, fb) = match children.first() {
                    Some(first) => {
                        self.block_initial_fit_height(first, cw, extra_pad + pad, depth + 1)?
                    }
                    None => (0.0, false),
                };
                Ok(((2.0 * pad + child_h).max(2.0 * lh), fb))
            }
            Block::BulletList(items) => self.bullet_list_fit_height(items, w, extra_pad, depth, lh),
            Block::OrderedList(b) => self.ordered_list_fit_height(b, w, extra_pad, depth, lh),
            Block::DefinitionList(items) => {
                let Some((term, _)) = items.first() else {
                    return Ok((0.0, false));
                };
                let mut style = self.style(self.s.font_size);
                style.bold = true;
                let lines = self.measure_inlines_lines(term, &style, w, 0)?;
                Ok((if lines >= 2 { 2.0 * lh } else { lh }, false))
            }
            Block::HorizontalRule => Ok((self.s.font_size, false)),
            Block::Table(table) => {
                if !table.caption.long.is_empty() {
                    return match table.caption.long.first() {
                        Some(first) => {
                            self.block_initial_fit_height(first, w, extra_pad, depth + 1)
                        }
                        None => Ok((lh, false)),
                    };
                }
                Ok((
                    self.measure_table_first_row_height(table, w, extra_pad, depth)?,
                    false,
                ))
            }
            Block::Div(b) => self.div_fit_height(b, w, extra_pad, depth, lh),
            Block::LineBlock(lines) => Ok((if lines.len() >= 2 { 2.0 * lh } else { lh }, false)),
            Block::RawBlock(b) => self.raw_block_fit_height(b, w, lh),
        }
    }

    fn para_fit_height(
        &mut self,
        inlines: &'d [Inline],
        w: f64,
        extra_pad: f64,
        lh: f64,
    ) -> Result<(f64, bool)> {
        if let Some((attr, _, target)) = single_image(inlines)
            && let Some(ih) = self.measure_block_image_height(attr, &target.url, w, extra_pad)?
        {
            return Ok((ih, false));
        }
        // Check for a leading block-sized inline image before any text.
        if let Some(Inline::Image(b)) = inlines
            .iter()
            .find(|i| !matches!(i, Inline::Space | Inline::SoftBreak))
        {
            let (attr, _, target) = &**b;
            if let Some(ih) = self.measure_block_image_height(attr, &target.url, w, extra_pad)?
                && ih > self.s.font_size * 1.15
            {
                return Ok((ih, false));
            }
        }
        let style = self.style(self.s.font_size);
        let lines = self.measure_inlines_lines(inlines, &style, w, 0)?;
        Ok((if lines >= 2 { 2.0 * lh } else { lh }, false))
    }

    fn bullet_list_fit_height(
        &mut self,
        items: &'d [Vec<Block>],
        w: f64,
        extra_pad: f64,
        depth: usize,
        lh: f64,
    ) -> Result<(f64, bool)> {
        let Some(first_item) = items.first() else {
            return Ok((0.0, false));
        };
        let style = self.style(self.s.font_size);
        let id = self.ts.intern(&style)?;
        let marker_size = self.ts.style(id).font_size();
        let bullet = if self.list_depth.is_multiple_of(2) {
            "\u{2022}"
        } else {
            "\u{2013}"
        };
        let bullet_w = self.ts.measure(bullet, id);
        let cb_w = Checkbox::advance(marker_size);
        let widest = items
            .iter()
            .map(|item| {
                if split_task_item(item).is_some() {
                    cb_w
                } else {
                    bullet_w
                }
            })
            .fold(0.0, f64::max);
        let gutter = (widest + 8.0).max(18.0);
        let stacked = w - gutter < MIN_LIST_BODY_WIDTH;
        let cw = if stacked { w } else { w - gutter };
        let (body_h, fb) = if let Some((_, rest_str, rest_inlines, _)) = split_task_item(first_item)
        {
            if !rest_str.is_empty() || !rest_inlines.is_empty() {
                (
                    self.task_first_fit_height(rest_str, rest_inlines, &style, id, cw, extra_pad)?,
                    false,
                )
            } else {
                match first_item.get(1) {
                    Some(first) => {
                        self.block_initial_fit_height(first, cw, extra_pad, depth + 1)?
                    }
                    None => (0.0, false),
                }
            }
        } else {
            match first_item.first() {
                Some(first) => self.block_initial_fit_height(first, cw, extra_pad, depth + 1)?,
                None => (if stacked { 0.0 } else { lh }, false),
            }
        };
        if stacked {
            Ok((lh + body_h, fb))
        } else {
            Ok((body_h, fb))
        }
    }

    fn ordered_list_fit_height(
        &mut self,
        b: &'d (ListAttributes, Vec<Vec<Block>>),
        w: f64,
        extra_pad: f64,
        depth: usize,
        lh: f64,
    ) -> Result<(f64, bool)> {
        let (attributes, items) = b;
        let Some(first_item) = items.first() else {
            return Ok((0.0, false));
        };
        let style = self.style(self.s.font_size);
        let id = self.ts.intern(&style)?;
        let widest = ordered_markers(attributes, items.len())
            .iter()
            .map(|text| self.ts.measure(text, id))
            .fold(0.0, f64::max);
        let gutter = (widest + 8.0).max(18.0);
        let stacked = w - gutter < MIN_LIST_BODY_WIDTH;
        let cw = if stacked { w } else { w - gutter };
        let (body_h, fb) = match first_item.first() {
            Some(first) => self.block_initial_fit_height(first, cw, extra_pad, depth + 1)?,
            None => (if stacked { 0.0 } else { lh }, false),
        };
        if stacked {
            Ok((lh + body_h, fb))
        } else {
            Ok((body_h, fb))
        }
    }

    fn div_fit_height(
        &mut self,
        b: &'d (Attr, Vec<Block>),
        w: f64,
        extra_pad: f64,
        depth: usize,
        lh: f64,
    ) -> Result<(f64, bool)> {
        let (attr, children) = b;
        if attr.classes.iter().any(|c| c == "columns") {
            let style = self.resolve_div_style(attr);
            let (pad_y, cw, box_min) = if style.has_box() {
                let (pad_y, pad_x) = style.resolved_padding();
                let hpad = pad_x.min((w - MIN_COLUMN_WIDTH.min(w * 0.5)).max(0.0) / 2.0);
                (pad_y, (w - 2.0 * hpad).max(1.0), 2.0 * pad_y + lh)
            } else {
                (0.0, w, 0.0)
            };
            let (child_h, fb) = self.columns_first_unit_fit_height(
                children,
                column_gap(attr),
                cw,
                extra_pad + pad_y,
                depth + 1,
            )?;
            return Ok(((2.0 * pad_y + child_h).max(box_min), fb));
        }
        self.column_initial_fit_height(attr, children, w, extra_pad, depth)
    }

    fn raw_block_fit_height(&mut self, b: &(Format, Text), w: f64, lh: f64) -> Result<(f64, bool)> {
        let (format, text) = b;
        if !latex_boundary::is_latex(&format.0) {
            return Ok((0.0, false));
        }
        let items = latex_boundary::parse(text, self.s.font_size);
        let unsupported = items.iter().any(|item| match item {
            Tex::Env { .. } | Tex::Unknown(_) => true,
            Tex::Package { name, .. } => !latex_boundary::is_supported_package(name),
            _ => false,
        });
        if unsupported && self.s.fallback == PdfFallbackMode::Fragment {
            return Ok((lh, false));
        }
        let mut pieces = Vec::new();
        let base = self.style(self.s.font_size);
        for item in items {
            match item {
                Tex::Run(run) => {
                    let mut style = base.clone();
                    style.bold = run.bold;
                    style.italic = run.italic;
                    style.mono = run.mono;
                    style.family = None;
                    self.words(&mut pieces, &run.text, &style)?;
                }
                Tex::Break => pieces.push(Piece::Break),
                Tex::PageBreak => {
                    if has_visible_piece(&pieces) {
                        let lines = self
                            .wrap_prose(&pieces, w, self.s.font_size, Align::Left)
                            .len();
                        return Ok((if lines >= 2 { 2.0 * lh } else { lh }, false));
                    }
                    return Ok((0.0, true));
                }
                Tex::VSpace(pts) => {
                    if has_visible_piece(&pieces) {
                        let lines = self
                            .wrap_prose(&pieces, w, self.s.font_size, Align::Left)
                            .len();
                        return Ok((if lines >= 2 { 2.0 * lh } else { lh }, false));
                    }
                    if pts > 0.0 {
                        return Ok((pts, false));
                    }
                }
                Tex::Package { .. } | Tex::Define { .. } | Tex::Env { .. } | Tex::Unknown(_) => {}
            }
        }
        if !has_visible_piece(&pieces) {
            Ok((0.0, false))
        } else {
            let lines = self
                .wrap_prose(&pieces, w, self.s.font_size, Align::Left)
                .len();
            Ok((if lines >= 2 { 2.0 * lh } else { lh }, false))
        }
    }
}
