use super::*;
use weavon_ast::slicing::EditExt as _;

fn line_baseline(top: f64, lh: f64, base: f64) -> f64 {
    top - (lh - base) / 2.0 - 0.78 * base
}

impl<'d> Layout<'d, '_> {
    // Lines.

    /// Draws the pending list marker and then one line with its top at
    /// `top`, so that text extraction gives the marker before the item text.
    /// The line does not move the flow position.
    #[expect(clippy::too_many_arguments, reason = "one line box needs each value")]
    pub(super) fn draw_marked_line(
        &mut self,
        line: &Line,
        x: f64,
        w: f64,
        top: f64,
        lh: f64,
        base: f64,
        align: Align,
    ) {
        if let Some(marker) = self.marker.take() {
            self.draw_marker(&marker, line_baseline(top, lh, base));
        }
        self.draw_line(line, x, w, top, lh, base, align);
    }

    /// Draws the background and border of a run of `width` points at `x`.
    /// The engine pill is the default; an author `code` box replaces its
    /// insets and adds a border.
    fn draw_pill(
        &mut self,
        style: &RunStyle,
        x: f64,
        width: f64,
        baseline: f64,
        size: f64,
        z: usize,
    ) {
        let Some(code) = style.code_box else {
            if let Some(fill_color) = style.bg {
                fill(
                    self.bg(z),
                    fill_color,
                    x - 1.5,
                    baseline - 0.28 * size,
                    width + 3.0,
                    size * 1.12,
                );
            }
            return;
        };
        if style.bg.is_none() && code.border.is_none() {
            return;
        }
        let (pad_x, pad_y) = (code.pad_x, code.pad_y);
        let (bx, by) = (x - pad_x, baseline - 0.28 * size - pad_y);
        let (bw, bh) = (width + 2.0 * pad_x, size * 1.12 + 2.0 * pad_y);
        let out = self.bg(z);
        if let Some(fill_color) = style.bg {
            if code.radius > 0.0 {
                fill_rounded_rect(out, fill_color, bx, by, bw, bh, code.radius);
            } else {
                fill(out, fill_color, bx, by, bw, bh);
            }
        }
        if let Some((color, border_width)) = code.border {
            if code.radius > 0.0 {
                stroke_rounded_rect(out, color, border_width, bx, by, bw, bh, code.radius);
            } else {
                stroke_rect_width(out, color, border_width, bx, by, bw, bh);
            }
        }
    }

    /// Draws one line with its top at `top`. The line does not move the
    /// flow position.
    #[expect(clippy::too_many_arguments, reason = "one line box needs each value")]
    pub(super) fn draw_line(
        &mut self,
        line: &Line,
        x: f64,
        w: f64,
        top: f64,
        lh: f64,
        base: f64,
        align: Align,
    ) {
        let x = self.shift_x(x);
        let baseline = line_baseline(top, lh, base);
        let align = if line.display() {
            Align::Center
        } else {
            match align.resolve(line.base_dir) {
                Align::Justify if !line.justified && line.base_dir == Direction::Rtl => {
                    Align::Right
                }
                other => other,
            }
        };
        let avail_left = (x + self.col_dx).max(0.0);
        let left_prot = line.left_protrusion.clamp(0.0, avail_left);
        let cursor = x + match align {
            Align::Left | Align::Justify | Align::Start => line.indent - left_prot,
            Align::Center => ((w - line.width) / 2.0).max(0.0),
            Align::Right | Align::End => (w - line.width).max(0.0),
        };
        let page = self.page_index();
        if !self.tags.is_artifact()
            && (line.base_dir == Direction::Rtl
                || line.segs.iter().any(|seg| seg.text.chars().any(is_rtl)))
        {
            self.tags
                .set_writing_mode(self.tags.top(), line.base_dir == Direction::Rtl);
        }
        let pill_z = self.frame_z + self.frames.len() + 1;
        let mut ld = LineDraw {
            baseline,
            lh,
            pill_z,
            cursor,
            active_tz: 100.0f64,
            areas: Vec::new(),
        };
        let ordered = visual_order(line);
        let mut pos = 0usize;
        while let Some((index, range, dir)) = ordered.get(pos) {
            let dir = *dir;
            let Some(seg) = line.segs.get(*index) else {
                pos += 1;
                continue;
            };
            let style = self.ts.style(seg.style).clone();
            let size = style.font_size();
            let y = baseline + style.rise * style.size;
            let want_tz = if seg.boxed.is_none() && seg.expandable {
                line.tz
            } else {
                100.0
            };
            let link_elem = style.link.and_then(|link| self.link_elem(link));
            let mark = link_elem.map_or(Mark::Content, Mark::Elem);
            let sd = SegDraw {
                seg,
                style: &style,
                size,
                y,
                want_tz,
                link_elem,
                mark,
                dir,
            };

            // Coalesce consecutive LTR text segments of the same style on a
            // justified or CJK-spaced line into one PDF `TJ` array so the line
            // emits a single text object (compact streams and seamless text extraction).
            if (line.justified || line.has_cjk_spacing)
                && seg.boxed.is_none()
                && !seg.discretionary_hyphen
                && dir == Direction::Ltr
                && pos + 1 < ordered.len()
                && let Some(end_pos) = self.draw_run_group(line, &ordered, pos, &sd, &mut ld)
            {
                pos = end_pos;
                continue;
            }

            let part = str_range(&seg.text, range.start, range.end);
            let width = if range.len() == seg.text.len() {
                seg.width
            } else if seg.prefer_cjk_font {
                self.ts.measure_prefer_cjk(part, seg.style)
            } else {
                self.ts.measure(part, seg.style)
            };
            let scaled_width = if seg.boxed.is_none() && seg.expandable {
                width * (want_tz / 100.0)
            } else {
                width
            };
            let extra = if range.end == seg.text.len() {
                seg.extra_advance
            } else {
                0.0
            };
            let advance = scaled_width + extra;
            if matches!(seg.boxed, None | Some(SegBox::Checkbox(_))) {
                self.draw_pill(&style, ld.cursor, advance, baseline, size, pill_z);
            }
            if (want_tz - ld.active_tz).abs() >= 0.005 {
                let fg = self.fg(mark);
                push_pdf_op(fg, &[want_tz], "Tz");
                ld.active_tz = want_tz;
            }
            self.draw_seg(&sd, &ld, part, range, advance);
            if !self.tags.is_artifact()
                && let Some(link) = style.link
            {
                match ld.areas.last_mut() {
                    Some((last, _, end)) if *last == link && (*end - ld.cursor).abs() < 0.01 => {
                        *end = ld.cursor + advance;
                    }
                    _ => ld.areas.push((link, ld.cursor, ld.cursor + advance)),
                }
            }
            ld.cursor += advance;
            pos += 1;
        }
        if (ld.active_tz - 100.0).abs() >= 0.005
            && let Some(p) = self.pages.get_mut(page)
        {
            p.fg.push_str("100 Tz\n");
        }
        if !self.tags.is_artifact() {
            let dx = self.col_dx;
            for (link, start, end) in ld.areas {
                if let Some(elem) = self.link_elem(link) {
                    let rect = [
                        start + dx,
                        baseline - 0.25 * base,
                        end + dx,
                        baseline + 0.85 * base,
                    ];
                    self.link_areas.push((page, rect, link, Some(elem)));
                }
            }
            for anchor in &line.anchors {
                if let Err(i) = self
                    .anchors
                    .binary_search_by(|(k, _)| k.as_str().cmp(anchor.as_str()))
                {
                    self.anchors
                        .insert_at(i, (anchor.clone(), (page, x + self.col_dx, top)));
                }
            }
        }
    }

    fn draw_run_group(
        &mut self,
        line: &Line,
        ordered: &[(usize, Range<usize>, Direction)],
        pos: usize,
        sd: &SegDraw<'_>,
        ld: &mut LineDraw,
    ) -> Option<usize> {
        let SegDraw {
            seg,
            style,
            size,
            y,
            want_tz,
            mark,
            ..
        } = *sd;
        let (baseline, pill_z) = (ld.baseline, ld.pill_z);
        let mut end_pos = pos + 1;
        while let Some(&(n_idx, _, n_dir)) = ordered.get(end_pos) {
            let Some(n_seg) = line.segs.get(n_idx) else {
                break;
            };
            if n_seg.boxed.is_some()
                || n_seg.discretionary_hyphen
                || n_dir != Direction::Ltr
                || n_seg.style != seg.style
                || n_seg.expandable != seg.expandable
                || n_seg.prefer_cjk_font != seg.prefer_cjk_font
            {
                break;
            }
            end_pos += 1;
        }
        if end_pos <= pos + 1 {
            return None;
        }
        if (want_tz - ld.active_tz).abs() >= 0.005 {
            let fg = self.fg(mark);
            push_pdf_op(fg, &[want_tz], "Tz");
            ld.active_tz = want_tz;
        }
        let start_cursor = ld.cursor;
        let mut group_total = 0.0;
        let mut pieces_to_show: Vec<(&str, f64, f64, f64, f64)> = Vec::with_capacity(end_pos - pos);
        let tz_scale = want_tz / 100.0;
        for &(g_idx, ref g_range, _) in ordered.get(pos..end_pos).unwrap_or(&[]) {
            let Some(g_seg) = line.segs.get(g_idx) else {
                continue;
            };
            let g_part = str_range(&g_seg.text, g_range.start, g_range.end);
            let full_range = g_range.len() == g_seg.text.len();
            let g_width = if full_range {
                g_seg.width
            } else if g_seg.prefer_cjk_font {
                self.ts.measure_prefer_cjk(g_part, g_seg.style)
            } else {
                self.ts.measure(g_part, g_seg.style)
            };
            let g_raw_width = if full_range { g_seg.raw_width } else { g_width };
            let g_lead = if g_range.start == 0 {
                g_seg.lead_shift
            } else {
                0.0
            };
            let g_scaled = if g_seg.expandable {
                g_width * tz_scale
            } else {
                g_width
            };
            let g_raw_scaled = if g_seg.expandable {
                g_raw_width * tz_scale
            } else {
                g_raw_width
            };
            let g_extra = if g_range.end == g_seg.text.len() {
                g_seg.extra_advance
            } else {
                0.0
            };
            pieces_to_show.push((g_part, ld.cursor, g_lead, g_raw_scaled, g_extra));
            ld.cursor += g_scaled + g_extra;
            group_total += g_scaled + g_extra;
        }
        self.draw_pill(style, start_cursor, group_total, baseline, size, pill_z);
        self.show_justified_text(
            mark,
            &pieces_to_show,
            style.font(),
            size,
            style.color,
            y,
            want_tz,
            line.has_cjk_spacing,
            seg.prefer_cjk_font,
        );
        if let Some(emphasis) = style.emphasis {
            let mut em_ops = String::new();
            for (g_part, gx, g_lead, _, _) in &pieces_to_show {
                cjk::draw_emphasis_marks(
                    &mut em_ops,
                    g_part,
                    &emphasis,
                    *gx + *g_lead,
                    y,
                    size,
                    want_tz,
                    style.color,
                    style.font(),
                    &mut self.ts.fonts,
                );
            }
            self.fg(Mark::Artifact).push_str(&em_ops);
        }
        let thickness = (size * 0.06).max(0.5);
        if style.underline {
            let fg = self.fg(mark);
            line_to(
                fg,
                style.color,
                thickness,
                start_cursor,
                y - size * 0.12,
                start_cursor + group_total,
            );
        }
        if style.strike {
            let fg = self.fg(mark);
            line_to(
                fg,
                style.color,
                thickness,
                start_cursor,
                y + size * 0.28,
                start_cursor + group_total,
            );
        }
        if !self.tags.is_artifact()
            && let Some(link) = style.link
        {
            match ld.areas.last_mut() {
                Some((last, _, end)) if *last == link && (*end - start_cursor).abs() < 0.01 => {
                    *end = start_cursor + group_total;
                }
                _ => ld
                    .areas
                    .push((link, start_cursor, start_cursor + group_total)),
            }
        }
        Some(end_pos)
    }

    fn draw_seg(
        &mut self,
        sd: &SegDraw<'_>,
        ld: &LineDraw,
        part: &str,
        range: &Range<usize>,
        advance: f64,
    ) {
        let SegDraw {
            seg,
            style,
            size,
            y,
            link_elem,
            mark,
            ..
        } = *sd;
        let (baseline, lh, cursor) = (ld.baseline, ld.lh, ld.cursor);
        match &seg.boxed {
            Some(SegBox::Image(image)) => {
                let bottom = baseline + image.edges(size, lh).0;
                let parent = link_elem.unwrap_or_else(|| self.tags.top());
                let rect = [cursor, bottom, cursor + advance, bottom + image.height];
                self.draw_image(image.index, rect, &image.alt, parent);
            }
            Some(SegBox::Math(piece)) => {
                let parent = link_elem.unwrap_or_else(|| self.tags.top());
                self.draw_formula(piece, (cursor, baseline), style.color, parent);
            }
            Some(SegBox::Checkbox(kind)) => {
                self.draw_checkbox(mark, *kind, size, advance, style.color, (cursor, y));
                let thickness = (size * 0.06).max(0.5);
                if style.underline {
                    let fg = self.fg(mark);
                    line_to(
                        fg,
                        style.color,
                        thickness,
                        cursor,
                        y - size * 0.12,
                        cursor + advance,
                    );
                }
                if style.strike {
                    let fg = self.fg(mark);
                    line_to(
                        fg,
                        style.color,
                        thickness,
                        cursor,
                        y + size * 0.28,
                        cursor + advance,
                    );
                }
            }
            Some(SegBox::Ruby(ruby)) => {
                let half_excess = ((ruby.ruby_width - ruby.base_width) * 0.5).max(0.0);
                let base_x = cursor + (half_excess - ruby.left_overhang).max(0.0);
                let ruby_x = if ruby.ruby_width >= ruby.base_width {
                    cursor - ruby.left_overhang
                } else {
                    cursor + (ruby.base_width - ruby.ruby_width) * 0.5
                };
                let ruby_y = y + size * 0.84;
                self.show_text(
                    mark,
                    &ruby.base,
                    style.font(),
                    size,
                    style.color,
                    (base_x, y),
                    Direction::Ltr,
                );
                self.show_text(
                    mark,
                    &ruby.annotation,
                    style.font(),
                    ruby.ruby_size,
                    style.color,
                    (ruby_x, ruby_y),
                    Direction::Ltr,
                );
            }
            None => self.draw_text_seg(sd, cursor, part, range, advance),
        }
    }

    fn draw_text_seg(
        &mut self,
        sd: &SegDraw<'_>,
        cursor: f64,
        part: &str,
        range: &Range<usize>,
        advance: f64,
    ) {
        let SegDraw {
            seg,
            style,
            size,
            y,
            want_tz,
            mark,
            dir,
            ..
        } = *sd;
        let draw_x = cursor
            + if range.start == 0 {
                seg.lead_shift
            } else {
                0.0
            };
        if seg.discretionary_hyphen {
            self.show_text_with_actual(
                mark,
                part,
                "\u{00AD}",
                style.font(),
                size,
                style.color,
                (draw_x, y),
                dir,
            );
        } else if seg.prefer_cjk_font {
            self.show_text_prefer_cjk(
                mark,
                part,
                style.font(),
                size,
                style.color,
                (draw_x, y),
                dir,
            );
        } else {
            self.show_text(
                mark,
                part,
                style.font(),
                size,
                style.color,
                (draw_x, y),
                dir,
            );
        }
        if let Some(emphasis) = style.emphasis {
            let mut em_ops = String::new();
            cjk::draw_emphasis_marks(
                &mut em_ops,
                part,
                &emphasis,
                draw_x,
                y,
                size,
                want_tz,
                style.color,
                style.font(),
                &mut self.ts.fonts,
            );
            self.fg(Mark::Artifact).push_str(&em_ops);
        }
        let thickness = (size * 0.06).max(0.5);
        if style.underline {
            let fg = self.fg(mark);
            line_to(
                fg,
                style.color,
                thickness,
                cursor,
                y - size * 0.12,
                cursor + advance,
            );
        }
        if style.strike {
            let fg = self.fg(mark);
            line_to(
                fg,
                style.color,
                thickness,
                cursor,
                y + size * 0.28,
                cursor + advance,
            );
        }
    }

    /// Places one line in the flow, with a page break first when needed.
    pub(super) fn emit_line(
        &mut self,
        line: &Line,
        x: f64,
        w: f64,
        lh: f64,
        base: f64,
        align: Align,
    ) -> Result<()> {
        let (above, below) = line.line_vertical_extra(base, lh, &self.ts);
        let (above, below) = (above.max(0.0), below.max(0.0));
        self.ensure(lh + above + below)?;
        let top = self.y - above;
        self.draw_marked_line(line, x, w, top, lh, base, align);
        self.y -= lh + above + below;
        self.check_size()
    }

    pub(super) fn draw_marker(&mut self, marker: &Marker, baseline: f64) {
        let style = self.ts.style(marker.style).clone();
        let size = style.font_size();
        let x_delta = self.page_geom(self.page).left - self.x_ref_left;
        match &marker.kind {
            MarkerKind::Text(text) => {
                let width = self.ts.measure(text, marker.style);
                let draw_x = match marker.pos {
                    MarkerPos::RightAligned { right, min_x } => (right - width).max(min_x),
                    MarkerPos::LeftAligned { x, .. } => x,
                } + x_delta;
                if marker.dir == Direction::Rtl {
                    let mut cursor = draw_x;
                    let font = style.font();
                    for run in reorder_bidi(text, Some(Direction::Rtl)) {
                        let Some(slice) = text.get(run.range) else {
                            continue;
                        };
                        self.show_text(
                            Mark::Elem(marker.elem),
                            slice,
                            font,
                            size,
                            style.color,
                            (cursor, baseline),
                            run.direction,
                        );
                        cursor += self.ts.fonts.measure_with_dir(slice, font, run.direction) * size;
                    }
                } else {
                    self.show_text(
                        Mark::Elem(marker.elem),
                        text,
                        style.font(),
                        size,
                        style.color,
                        (draw_x, baseline),
                        Direction::Ltr,
                    );
                }
            }
            MarkerKind::Checkbox(kind) => {
                let (width, draw_x) = match marker.pos {
                    MarkerPos::RightAligned { right, min_x } => {
                        let w = Checkbox::advance(size).min((right - min_x).max(0.01));
                        (w, (right - w).max(min_x) + x_delta)
                    }
                    MarkerPos::LeftAligned { x, max_w } => {
                        let w = Checkbox::advance(size).min(max_w.max(0.01));
                        (w, x + x_delta)
                    }
                };
                self.draw_checkbox(
                    Mark::Elem(marker.elem),
                    *kind,
                    size,
                    width,
                    style.color,
                    (draw_x, baseline),
                );
            }
        }
    }

    /// Draws a list marker that no text line took, at the current position.
    pub(super) fn place_marker(&mut self) -> Result<()> {
        let Some(marker) = self.marker.take() else {
            return Ok(());
        };
        self.flush_gap();
        let lh = self.body_lh();
        self.ensure(lh)?;
        let base = self.s.font_size;
        self.draw_marker(&marker, line_baseline(self.y, lh, base));
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct SegDraw<'a> {
    seg: &'a Seg,
    style: &'a RunStyle,
    size: f64,
    y: f64,
    want_tz: f64,
    link_elem: Option<usize>,
    mark: Mark,
    dir: Direction,
}

struct LineDraw {
    baseline: f64,
    lh: f64,
    pill_z: usize,
    cursor: f64,
    active_tz: f64,
    areas: Vec<(usize, f64, f64)>,
}
