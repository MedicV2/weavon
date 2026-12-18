use super::*;
use weavon_ast::slicing::SliceExt as _;

impl<'d> Layout<'d, '_> {
    /// Lays out a CSS Flexbox (`display: flex`) Div container.
    pub(super) fn flex_div(
        &mut self,
        attr: &Attr,
        style: &DivStyle,
        children: &'d [Block],
        x: f64,
        w: f64,
        depth: usize,
    ) -> Result<()> {
        if let Some(mt) = style.margin_top {
            self.gap(mt);
        }
        self.flush_gap();
        let pushed = self.push_div_mods(attr, style, false);
        let (cx, cw, framed) = self.open_div_box(attr, style, x, w, None, pushed)?;

        let col_gap = style.column_gap.unwrap_or(0.0).clamp(0.0, cw * 0.5);
        let row_gap = style.row_gap.unwrap_or(0.0).clamp(0.0, 144.0);
        let direction = style.flex_direction;
        let wrap = style.flex_wrap;
        let justify = style.justify_content;
        let align = style.align_items;

        let result = self.tagged("Div", |layout| match direction {
            FlexDirection::Column => {
                let visible: Vec<&Block> = children
                    .iter()
                    .filter(|child| !layout.is_hidden_block(child))
                    .collect();
                for (idx, child) in visible.iter().enumerate() {
                    layout.ctx.check_deadline()?;
                    if idx > 0 {
                        layout.pending_gap = 0.0;
                        if row_gap > 0.0 {
                            layout.y = (layout.y - row_gap).max(layout.content_bottom());
                        }
                    }
                    let child_style = layout.flex_item_style(child);
                    let item_w = child_style
                        .width
                        .and_then(|b| b.resolve(cw))
                        .or_else(|| child_style.flex_basis.and_then(|b| b.resolve(cw)))
                        .map_or(cw, |bw| bw.clamp(MIN_COLUMN_WIDTH.min(cw), cw));
                    let item_x = match align {
                        AlignItems::Center => cx + (cw - item_w) * 0.5,
                        AlignItems::FlexEnd => cx + (cw - item_w),
                        AlignItems::Stretch | AlignItems::FlexStart => cx,
                    };
                    let (br_before, br_inside, br_after) = layout.block_breaks(child);
                    layout.apply_break_before(br_before)?;
                    if br_inside == Some(BreakInside::Avoid) {
                        let h = layout.measure_block_height(child, item_w, depth + 1)?;
                        layout.ensure_keep_together(h)?;
                    }
                    layout.block(child, item_x, item_w, depth + 1)?;
                    if br_after == Some(BreakAfter::Page)
                        && idx + 1 < visible.len()
                        && !layout.at_physical_page_top()
                    {
                        layout.new_physical_page()?;
                        layout.pending_gap = 0.0;
                    }
                }
                Ok(())
            }
            FlexDirection::Row => {
                let rows = layout.partition_flex_rows(children, cw, col_gap, wrap, depth + 1)?;
                for (row_idx, row_indices) in rows.iter().enumerate() {
                    layout.ctx.check_deadline()?;
                    if row_idx > 0 {
                        layout.pending_gap = row_gap;
                    }
                    layout.flex_row(
                        children,
                        row_indices,
                        cx,
                        cw,
                        col_gap,
                        justify,
                        align,
                        depth + 1,
                    )?;
                }
                Ok(())
            }
        });

        if framed {
            self.end_frame();
        } else {
            let gap = style.margin_bottom.unwrap_or_else(|| self.para_gap());
            self.gap(gap);
        }
        self.mods.truncate(self.mods.len().saturating_sub(pushed));
        result
    }

    pub(super) fn flex_item_style(&self, block: &Block) -> DivStyle {
        match block {
            Block::Div(b) => self.resolve_div_style(&b.0),
            _ => DivStyle {
                flex_shrink: 1.0,
                ..DivStyle::default()
            },
        }
    }

    /// Estimates the natural (single-line max-content) width of a flex item,
    /// capped at `max_w`.
    pub(super) fn measure_flex_item_natural_width(
        &mut self,
        block: &'d Block,
        max_w: f64,
        depth: usize,
    ) -> Result<f64> {
        let base_style = self.style(self.s.font_size);
        match block {
            Block::Div(b) => {
                let (attr, children) = &**b;
                let style = self.resolve_div_style(attr);
                let (_, pad_x) = style.resolved_padding();
                let mut widest = 0.0f64;
                for child in children {
                    let pieces = self.measure_flow(slice::from_ref(child), &base_style, depth)?;
                    let lines = wrap(&pieces, f64::INFINITY, &mut self.ts);
                    let w = lines.iter().map(|l| l.width).fold(0.0, f64::max);
                    widest = widest.max(w);
                }
                Ok((widest + 2.0 * pad_x).clamp(MIN_COLUMN_WIDTH.min(max_w), max_w))
            }
            other => {
                let pieces = self.measure_flow(slice::from_ref(other), &base_style, depth)?;
                let lines = wrap(&pieces, f64::INFINITY, &mut self.ts);
                let w = lines.iter().map(|l| l.width).fold(0.0, f64::max);
                Ok(w.clamp(MIN_COLUMN_WIDTH.min(max_w), max_w))
            }
        }
    }

    /// Partitions flex children into rows according to `flex-wrap`, `gap`, and
    /// each item's hypothetical base width.
    pub(super) fn partition_flex_rows(
        &mut self,
        children: &'d [Block],
        cw: f64,
        col_gap: f64,
        wrap: FlexWrap,
        depth: usize,
    ) -> Result<Vec<Vec<usize>>> {
        if children.is_empty() {
            return Ok(Vec::new());
        }
        if wrap == FlexWrap::Nowrap {
            let visible: Vec<usize> = (0..children.len())
                .filter(|&idx| !self.is_hidden_block(children.at(idx)))
                .collect();
            return Ok(if visible.is_empty() {
                Vec::new()
            } else {
                vec![visible]
            });
        }
        let mut rows: Vec<Vec<usize>> = Vec::new();
        let mut current: Vec<usize> = Vec::new();
        let mut used_w = 0.0f64;
        for (idx, child) in children.iter().enumerate() {
            self.ctx.check_deadline()?;
            if self.is_hidden_block(child) {
                continue;
            }
            let style = self.flex_item_style(child);
            let explicit_basis = style
                .flex_basis
                .and_then(|b| b.resolve(cw))
                .or_else(|| style.width.and_then(|w| w.resolve(cw)));
            let hyp_w = match explicit_basis {
                Some(b) if b > 0.0 => b.max(style.min_width.unwrap_or(0.0)).min(cw),
                Some(_) if style.flex_grow > 0.0 => {
                    style.min_width.unwrap_or(MIN_COLUMN_WIDTH).min(cw)
                }
                _ => {
                    let nat = self.measure_flex_item_natural_width(child, cw, depth)?;
                    nat.max(style.min_width.unwrap_or(0.0)).min(cw)
                }
            };
            let needed = if current.is_empty() {
                hyp_w
            } else {
                used_w + col_gap + hyp_w
            };
            if !current.is_empty() && needed > cw + 0.01 {
                rows.push(std::mem::take(&mut current));
                current.push(idx);
                used_w = hyp_w;
            } else {
                current.push(idx);
                used_w = needed;
            }
        }
        if !current.is_empty() {
            rows.push(current);
        }
        Ok(rows)
    }

    /// Resolves final `(x, width)` for each item in a flex row.
    #[expect(
        clippy::too_many_arguments,
        reason = "flex row solver needs container geometry, gap and alignment"
    )]
    pub(super) fn resolve_flex_row_boxes(
        &mut self,
        children: &'d [Block],
        row_indices: &[usize],
        cx: f64,
        cw: f64,
        col_gap: f64,
        justify: JustifyContent,
        depth: usize,
    ) -> Result<Vec<(f64, f64)>> {
        let k = row_indices.len();
        if k == 0 {
            return Ok(Vec::new());
        }
        let max_gap = if k > 1 {
            ((cw - k as f64 * MIN_COLUMN_WIDTH.min(cw / k as f64)) / (k - 1) as f64).max(0.0)
        } else {
            0.0
        };
        let gap = col_gap.min(max_gap);
        let avail = (cw - gap * (k.saturating_sub(1)) as f64).max(1.0);
        let floor = MIN_COLUMN_WIDTH.min(avail / k as f64);

        let mut bases = Vec::with_capacity(k);
        let mut grows = Vec::with_capacity(k);
        let mut shrinks = Vec::with_capacity(k);
        let mut min_ws = Vec::with_capacity(k);

        for &idx in row_indices {
            let Some(child) = children.get(idx) else {
                continue;
            };
            let style = self.flex_item_style(child);
            let explicit = style
                .flex_basis
                .and_then(|b| b.resolve(cw))
                .or_else(|| style.width.and_then(|w| w.resolve(cw)));
            let grow = if style.flex_grow.is_finite() {
                style.flex_grow.clamp(0.0, MAX_FLEX_FACTOR)
            } else {
                0.0
            };
            let shrink = if style.flex_shrink.is_finite() {
                style.flex_shrink.clamp(0.0, MAX_FLEX_FACTOR)
            } else {
                0.0
            };
            let base = match explicit {
                Some(b) => b,
                None if grow > 0.0 => 0.0,
                None => self.measure_flex_item_natural_width(child, avail, depth)?,
            };
            bases.push(base);
            grows.push(grow);
            shrinks.push(shrink);
            min_ws.push(style.min_width.unwrap_or(floor).min(avail));
        }

        let sum_base: f64 = bases.iter().sum();
        let mut widths = bases.clone();
        if sum_base < avail - 0.01 {
            let total_grow: f64 = grows.iter().sum();
            if total_grow.is_finite() && total_grow > 0.0 {
                let free = avail - sum_base;
                for (width, grow) in widths.iter_mut().zip(grows) {
                    *width += free * (grow / total_grow);
                }
            }
        } else if sum_base > avail + 0.01 {
            let overflow = sum_base - avail;
            let weights = shrinks
                .iter()
                .zip(&bases)
                .map(|(shrink, base)| shrink * base.max(floor));
            let weighted_sum: f64 = weights.clone().sum();
            if weighted_sum.is_finite() && weighted_sum > 0.0 {
                for (width, weight) in widths.iter_mut().zip(weights) {
                    let share = weight / weighted_sum;
                    *width = (*width - overflow * share).max(floor);
                }
            }
            // Final proportional clamp if floor clamping still leaves sum > avail.
            let total_w: f64 = widths.iter().sum();
            if total_w > avail + 0.01 && total_w > 0.0 {
                let scale = avail / total_w;
                for w in &mut widths {
                    *w = (*w * scale).max(1.0);
                }
            }
        }
        for (width, min_width) in widths.iter_mut().zip(min_ws) {
            *width = width.max(min_width.min(avail)).min(avail);
        }
        let total_w: f64 = widths.iter().sum();
        if total_w > avail + 0.01 && total_w > 0.0 {
            let scale = avail / total_w;
            for w in &mut widths {
                *w *= scale;
            }
        }

        let used_items: f64 = widths.iter().sum();
        let remaining = (avail - used_items).max(0.0);
        let (mut cursor_x, step_gap) = match justify {
            JustifyContent::FlexStart => (cx, gap),
            JustifyContent::Center => (cx + remaining * 0.5, gap),
            JustifyContent::FlexEnd => (cx + remaining, gap),
            JustifyContent::SpaceBetween => {
                if k > 1 {
                    (cx, gap + remaining / (k - 1) as f64)
                } else {
                    (cx, gap)
                }
            }
            JustifyContent::SpaceAround => {
                let extra = remaining / k as f64;
                (cx + extra * 0.5, gap + extra)
            }
            JustifyContent::SpaceEvenly => {
                let extra = remaining / (k + 1) as f64;
                (cx + extra, gap + extra)
            }
        };

        let mut boxes = Vec::with_capacity(k);
        for w in widths {
            boxes.push((cursor_x, w));
            cursor_x += w + step_gap;
        }
        Ok(boxes)
    }

    /// Lays out one synchronized row of flex items, respecting
    /// `break-inside: avoid` per row and equalizing card heights when
    /// `align-items: stretch`.
    #[expect(
        clippy::too_many_arguments,
        reason = "flex row rendering takes children, indices, geometry and alignment"
    )]
    pub(super) fn flex_row(
        &mut self,
        children: &'d [Block],
        row_indices: &[usize],
        cx: f64,
        cw: f64,
        col_gap: f64,
        justify: JustifyContent,
        align: AlignItems,
        depth: usize,
    ) -> Result<()> {
        let boxes =
            self.resolve_flex_row_boxes(children, row_indices, cx, cw, col_gap, justify, depth)?;
        if boxes.is_empty() {
            return Ok(());
        }

        // Measure full row height to keep the row intact (`break-inside: avoid`).
        let mut row_h = self.body_lh();
        for (&idx, &(_, item_w)) in row_indices.iter().zip(&boxes) {
            self.ctx.check_deadline()?;
            if let Some(child) = children.get(idx) {
                let h = self.measure_block_height(child, item_w, depth)?;
                row_h = row_h.max(h);
            }
        }
        self.ensure_keep_together(row_h)?;

        let (start_pos, outer_frames, prev_frame_z, prev_outer_pad) = self.detach_outer_frames();
        let mut furthest = start_pos;

        let stretch = align == AlignItems::Stretch;
        let mut deferred_frames: Vec<(Frame, f64)> = Vec::new();

        for (slot, (&idx, &(item_x, item_w))) in row_indices.iter().zip(&boxes).enumerate() {
            self.ctx.check_deadline()?;
            if slot > 0 {
                self.switch_pos(start_pos);
            }
            let Some(child) = children.get(idx) else {
                continue;
            };
            if self.is_hidden_block(child) {
                continue;
            }
            match child {
                Block::Div(b)
                    if stretch
                        && depth <= self.max_depth
                        && !b.0.classes.iter().any(|c| c == "columns")
                        && Callout::from_block(&Block::div(b.0.clone(), Vec::new())).is_none() =>
                {
                    let (item_attr, item_children) = &**b;
                    let item_style = self.resolve_div_style(item_attr);
                    if item_style.display == Some(Display::None) {
                        continue;
                    }
                    if item_style.display == Some(Display::Flex) {
                        self.tagged("Div", |layout| layout.block(child, item_x, item_w, depth))?;
                    } else {
                        let prev = self.push_ancestors(item_attr);
                        let mut deferred = None;
                        let res = self.tagged("Div", |layout| {
                            deferred = layout.styled_div_with(
                                item_attr,
                                &item_style,
                                item_children,
                                item_x,
                                item_w,
                                depth,
                                true,
                            )?;
                            Ok(())
                        });
                        self.pop_ancestors(prev);
                        res?;
                        if let Some(frame) = deferred {
                            deferred_frames.push((frame, self.y));
                        }
                    }
                }
                _ => {
                    self.tagged("Div", |layout| layout.block(child, item_x, item_w, depth))?;
                }
            }
            let end = self.flow_pos();
            if end.is_after(furthest) {
                furthest = end;
            }
        }

        // Draw any deferred stretched card frames with equalized bottom edge.
        if !deferred_frames.is_empty() {
            let saved_page = self.page;
            let saved_dx = self.col_dx;
            self.switch_page(start_pos.page);
            self.col_dx = start_pos.col_dx;
            let uniform_bottom = if furthest.page == start_pos.page && furthest.col == start_pos.col
            {
                Some(furthest.y)
            } else {
                None
            };
            for (frame, own_bottom) in deferred_frames {
                let target_bottom = uniform_bottom.unwrap_or(own_bottom);
                self.draw_frame(frame, frame.top, target_bottom);
            }
            self.switch_page(saved_page);
            self.col_dx = saved_dx;
        }

        self.restore_outer_frames(
            outer_frames,
            prev_frame_z,
            prev_outer_pad,
            start_pos,
            furthest,
        );
        Ok(())
    }
}
