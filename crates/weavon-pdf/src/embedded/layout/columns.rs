use super::*;

/// Reads the optional `gap` or `column-gap` attribute (or inline CSS) on a
/// `.columns` div, defaulting to [`DEFAULT_COLUMN_GAP`].
pub(super) fn column_gap(attr: &Attr) -> f64 {
    let mut found: Option<f64> = None;
    for (key, value) in &attr.attributes {
        weavon_ast::match_name! { key.to_ascii_lowercase().as_str(),
            "gap" | "column-gap" => {
                if let Some(pts) = parse_non_negative_points(value) {
                    found = Some(pts);
                }
            },
            "style" => {
                for decl in value.split(';') {
                    let Some((name, val)) = decl.split_once(':') else {
                        continue;
                    };
                    let val = val.trim().trim_end_matches("!important").trim();
                    if matches!(
                        name.trim().to_ascii_lowercase().as_str(),
                        "gap" | "column-gap"
                    ) && let Some(pts) = parse_non_negative_points(val)
                    {
                        found = Some(pts);
                    }
                }
            },
            _ => {}
        }
    }
    found.unwrap_or(DEFAULT_COLUMN_GAP)
}

/// Parses a `.column` div's `width` attribute (or inline `style="width: ..."`).
/// Returns a positive finite fraction of `available`, or `None` when omitted
/// or invalid (`0%`, negative, NaN, infinite, non-numeric).
pub(super) fn column_width_spec(attr: &Attr, available: f64) -> Option<f64> {
    let mut raw: Option<&str> = None;
    for (key, value) in &attr.attributes {
        if key.eq_ignore_ascii_case("width") {
            raw = Some(value.as_str());
        } else if raw.is_none() && key.eq_ignore_ascii_case("style") {
            for decl in value.split(';') {
                let Some((name, val)) = decl.split_once(':') else {
                    continue;
                };
                if name.trim().eq_ignore_ascii_case("width") {
                    raw = Some(val.trim().trim_end_matches("!important").trim());
                }
            }
        }
    }
    let raw = raw?.trim();
    if let Some(percent) = raw.strip_suffix('%') {
        let value: f64 = percent.trim().parse().ok()?;
        return (value.is_finite() && value > 0.0).then_some(value / 100.0);
    }
    if let Ok(value) = raw.parse::<f64>() {
        if value.is_finite() && value > 0.0 && value <= 1.0 {
            return Some(value);
        }
        return None;
    }
    let pts = parse_points(raw).filter(|pts| pts.is_finite() && *pts > 0.0)?;
    (available.is_finite() && available > 0.0).then_some(pts / available)
}

/// Normalizes non-negative finite weights to fractions summing to `1.0`
/// without overflowing intermediate sums or products even for `1e308`-scale
/// weights.
pub(super) fn normalize_weights(weights: &[f64]) -> Option<Vec<f64>> {
    let max_w = weights
        .iter()
        .copied()
        .filter(|w| w.is_finite() && *w > 0.0)
        .fold(0.0f64, f64::max);
    if !(max_w.is_finite() && max_w > 0.0) {
        return None;
    }
    let scaled: Vec<f64> = weights
        .iter()
        .map(|&w| {
            if w.is_finite() && w > 0.0 {
                w / max_w
            } else {
                0.0
            }
        })
        .collect();
    let sum: f64 = scaled.iter().sum();
    if !(sum.is_finite() && sum > 0.0) {
        return None;
    }
    Some(scaled.into_iter().map(|w| w / sum).collect())
}

/// Resolves column width specifications into positive finite widths summing
/// to `available`, with each column clamped to at least `min_w`.
pub(super) fn resolve_column_widths(specs: &[Option<f64>], available: f64, min_w: f64) -> Vec<f64> {
    let n = specs.len();
    if n == 0 {
        return Vec::new();
    }
    let equal = || vec![available / n as f64; n];
    if !available.is_finite() || available <= 0.0 {
        return equal();
    }
    let specified_sum: f64 = specs.iter().flatten().sum();
    let missing = specs.iter().filter(|s| s.is_none()).count();
    let fallback_weight = if missing == 0 {
        0.0
    } else if specified_sum.is_finite() && specified_sum < 1.0 - 1e-9 {
        (1.0 - specified_sum) / missing as f64
    } else {
        1.0 / n as f64
    };
    let weights: Vec<f64> = specs
        .iter()
        .map(|spec| spec.unwrap_or(fallback_weight))
        .collect();
    let Some(norm) = normalize_weights(&weights) else {
        return equal();
    };
    let floor = min_w.min(available / n as f64);
    let mut locked = vec![false; n];
    let mut widths: Vec<f64> = norm.iter().map(|&frac| available * frac).collect();
    for _ in 0..n {
        let mut changed = false;
        for (width, is_locked) in widths.iter_mut().zip(&mut locked) {
            if !*is_locked && (!width.is_finite() || *width < floor) {
                *width = floor;
                *is_locked = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
        let locked_total: f64 = widths
            .iter()
            .zip(&locked)
            .filter_map(|(&w, &is_locked)| is_locked.then_some(w))
            .sum();
        let remaining = (available - locked_total).max(0.0);
        let unlocked_indices: Vec<usize> = locked
            .iter()
            .enumerate()
            .filter_map(|(idx, &is_locked)| (!is_locked).then_some(idx))
            .collect();
        if unlocked_indices.is_empty() {
            break;
        }
        let free_weights: Vec<f64> = unlocked_indices
            .iter()
            .filter_map(|&idx| weights.get(idx).copied())
            .collect();
        if let Some(free_norm) = normalize_weights(&free_weights) {
            for (idx, frac) in unlocked_indices.into_iter().zip(free_norm) {
                if let Some(slot) = widths.get_mut(idx) {
                    *slot = remaining * frac;
                }
            }
        } else {
            let share = remaining / unlocked_indices.len() as f64;
            for idx in unlocked_indices {
                if let Some(slot) = widths.get_mut(idx) {
                    *slot = share;
                }
            }
        }
    }
    let width_sum: f64 = widths.iter().sum();
    if widths
        .iter()
        .all(|width| width.is_finite() && *width >= floor - 0.01)
        && (width_sum - available).abs() <= 0.1
    {
        widths
    } else {
        equal()
    }
}

impl<'d> Layout<'d, '_> {
    /// Lays out a Pandoc `.columns` fenced div. Contiguous runs of two or
    /// more `.column` child divs lay out side by side with synchronized
    /// tops and advance below the tallest column; single `.column` children,
    /// non-`.column` blocks, and narrow widths fall back cleanly to vertical
    /// stacking.
    pub(super) fn columns_div(
        &mut self,
        attr: &Attr,
        children: &'d [Block],
        x: f64,
        w: f64,
        depth: usize,
    ) -> Result<()> {
        self.flush_gap();
        let gap = column_gap(attr);
        let style = self.resolve_div_style(attr);
        let pushed = self.push_div_mods(attr, &style, true);
        let (pad_y, cw_est, has_box) = if style.has_box() {
            let (pad_y, pad_x) = style.resolved_padding();
            let hpad = pad_x.min((w - MIN_COLUMN_WIDTH.min(w * 0.5)).max(0.0) / 2.0);
            (pad_y, (w - 2.0 * hpad).max(1.0), true)
        } else {
            (0.0, w, false)
        };
        let (initial_h, force_break) =
            match self.columns_first_unit_fit_height(children, gap, cw_est, pad_y, depth + 1) {
                Ok(fit) => fit,
                Err(err) => {
                    self.mods.truncate(self.mods.len().saturating_sub(pushed));
                    return Err(err);
                }
            };
        if force_break && !self.at_top() {
            if let Err(err) = self.new_page() {
                self.mods.truncate(self.mods.len().saturating_sub(pushed));
                return Err(err);
            }
            self.pending_gap = 0.0;
        }
        let min_override = if has_box {
            Some((2.0 * pad_y + initial_h).max(2.0 * pad_y + self.body_lh()) + 0.05)
        } else {
            if initial_h > 0.0
                && let Err(err) = self.ensure(initial_h + 0.05)
            {
                self.mods.truncate(self.mods.len().saturating_sub(pushed));
                return Err(err);
            }
            None
        };
        let (cx, cw, framed) = self.open_div_box(attr, &style, x, w, min_override, pushed)?;
        let result = self.tagged("Div", |layout| {
            let mut index = 0;
            while index < children.len() {
                layout.ctx.check_deadline()?;
                let mut end = index;
                while children.get(end).is_some_and(is_column_div) {
                    if (end - index).is_multiple_of(256) {
                        layout.ctx.check_deadline()?;
                    }
                    end += 1;
                }
                if end - index >= 2 {
                    let cols: Vec<(&Attr, &'d [Block])> = children
                        .get(index..end)
                        .unwrap_or(&[])
                        .iter()
                        .filter_map(|block| match block {
                            Block::Div(b) => Some((&b.0, b.1.as_slice())),
                            _ => None,
                        })
                        .collect();
                    layout.columns_row(&cols, gap, cx, cw, depth + 1)?;
                    index = end;
                } else {
                    if let Some(child) = children.get(index) {
                        layout.block(child, cx, cw, depth + 1)?;
                    }
                    index += 1;
                }
            }
            Ok(())
        });
        if framed {
            self.end_frame();
        }
        self.mods.truncate(self.mods.len().saturating_sub(pushed));
        result
    }

    /// Lays out one synchronized row of two or more `.column` divs.
    pub(super) fn columns_row(
        &mut self,
        cols: &[(&Attr, &'d [Block])],
        gap: f64,
        x: f64,
        w: f64,
        depth: usize,
    ) -> Result<()> {
        let count = cols.len();
        if count < 2 || w < count as f64 * MIN_COLUMN_WIDTH {
            for &(col_attr, col_children) in cols {
                self.ctx.check_deadline()?;
                self.tagged("Div", |layout| {
                    layout.column_item(col_attr, col_children, x, w, depth)
                })?;
            }
            return Ok(());
        }
        let max_gap = ((w - count as f64 * MIN_COLUMN_WIDTH) / (count - 1) as f64).max(0.0);
        let gap = gap.min(max_gap);
        let available = w - gap * (count - 1) as f64;
        let specs: Vec<Option<f64>> = cols
            .iter()
            .map(|(col_attr, _)| column_width_spec(col_attr, available))
            .collect();
        let widths = resolve_column_widths(&specs, available, MIN_COLUMN_WIDTH);

        self.flush_gap();
        let lh = self.body_lh();
        let mut min_height = lh;
        let mut force_break = false;
        for (&(col_attr, col_children), &col_w) in cols.iter().zip(&widths) {
            self.ctx.check_deadline()?;
            let (col_h, col_break) =
                self.column_initial_fit_height(col_attr, col_children, col_w, 0.0, depth)?;
            min_height = min_height.max(col_h);
            force_break |= col_break;
        }
        if force_break && !self.at_top() {
            self.new_page()?;
            self.pending_gap = 0.0;
        } else {
            self.ensure(min_height + 0.05)?;
        }

        let (start_pos, outer_frames, prev_frame_z, prev_outer_pad) = self.detach_outer_frames();
        let mut furthest = start_pos;

        let mut col_x = x;
        for (idx, (&(col_attr, col_children), &col_w)) in cols.iter().zip(&widths).enumerate() {
            self.ctx.check_deadline()?;
            if idx > 0 {
                self.switch_pos(start_pos);
            }
            self.tagged("Div", |layout| {
                layout.column_item(col_attr, col_children, col_x, col_w, depth)
            })?;
            let end = self.flow_pos();
            if end.is_after(furthest) {
                furthest = end;
            }
            col_x += col_w + gap;
        }

        self.restore_outer_frames(
            outer_frames,
            prev_frame_z,
            prev_outer_pad,
            start_pos,
            furthest,
        );
        if furthest.is_after(start_pos) {
            let after_gap = self.para_gap();
            self.gap(after_gap);
        }
        Ok(())
    }

    pub(super) fn column_item(
        &mut self,
        attr: &Attr,
        children: &'d [Block],
        x: f64,
        w: f64,
        depth: usize,
    ) -> Result<()> {
        if let Some(callout) = Callout::from_block(&Block::div(attr.clone(), Vec::new())) {
            return self.callout_body(&callout, children, x, w, depth);
        }
        self.styled_div(attr, children, x, w, depth)
    }
}
