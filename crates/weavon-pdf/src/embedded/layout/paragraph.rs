use super::*;

/// Splits text into word and space pieces. A word with a line break
/// opportunity of UAX #14 inside, such as after a hyphen or between two CJK
/// characters, gets a [`Piece::Soft`] there.
pub(in super::super) fn push_words(out: &mut Vec<Piece>, text: &str, id: StyleId, caps: bool) {
    push_words_with(
        out,
        text,
        id,
        caps,
        LineBreakStrictness::Normal,
        WordBreak::Normal,
    );
}

pub(super) fn push_words_with(
    out: &mut Vec<Piece>,
    text: &str,
    id: StyleId,
    caps: bool,
    strictness: LineBreakStrictness,
    word_break: WordBreak,
) {
    let mut first = true;
    for word in text.split([' ', '\t', '\n', '\r']) {
        if !first {
            out.push(Piece::Space(id));
        }
        first = false;
        if word.is_empty() {
            continue;
        }
        let word: Cow<'_, str> = if caps {
            Cow::Owned(word.to_uppercase())
        } else {
            Cow::Borrowed(word)
        };
        let mut start = 0;
        if !word.is_ascii() || word.contains(['-', '/']) {
            for opportunity in line_break_opportunities_with(&word, strictness, word_break) {
                if opportunity.offset > start
                    && opportunity.offset < word.len()
                    && !str_to(&word, opportunity.offset).ends_with('\u{00AD}')
                {
                    push_chunk(out, str_range(&word, start, opportunity.offset), id);
                    out.push(Piece::Soft);
                    start = opportunity.offset;
                }
            }
        }
        push_chunk(out, str_from(&word, start), id);
    }
}

/// Splits any Unicode ballot-box characters (`☐`, `☑`, `☒`) out of `chunk`
/// into [`Piece::Checkbox`] items before text reaches the font shaper.
pub(super) fn push_chunk(out: &mut Vec<Piece>, chunk: &str, id: StyleId) {
    let mut text_start = 0;
    for (offset, c) in chunk.char_indices() {
        if let Some(kind) = Checkbox::from_char(c) {
            if offset > text_start {
                out.push(Piece::Text(
                    str_range(chunk, text_start, offset).to_owned(),
                    id,
                ));
            }
            out.push(Piece::Checkbox(kind, id));
            text_start = offset + c.len_utf8();
        }
    }
    if text_start < chunk.len() {
        out.push(Piece::Text(str_from(chunk, text_start).to_owned(), id));
    }
}

impl<'d> Layout<'d, '_> {
    #[expect(
        clippy::too_many_arguments,
        reason = "one paragraph box needs each value"
    )]
    pub(super) fn paragraph(
        &mut self,
        pieces: &[Piece],
        x: f64,
        w: f64,
        base: f64,
        lh: f64,
        align: Align,
        gap: f64,
    ) -> Result<()> {
        self.flush_gap();
        // An image that is too tall for a text line goes on its own line,
        // between the text before it and the text after it.
        let mut start = 0;
        for (index, piece) in pieces.iter().enumerate() {
            if index.is_multiple_of(256) {
                self.ctx.check_deadline()?;
            }
            if let Piece::Image(image) = piece
                && image.height > image.inline_cap()
            {
                self.text_lines(
                    pieces.get(start..index).unwrap_or(&[]),
                    x,
                    w,
                    base,
                    lh,
                    align,
                )?;
                self.block_image(image, x, w)?;
                start = index + 1;
            }
        }
        let tail = pieces.get(start..).unwrap_or(&[]);
        // A table of contents entry ends its page number with a leader fill.
        if tail.iter().any(|piece| matches!(piece, Piece::TocPage(..))) {
            self.fill_toc_leaders(tail, x, w, base, lh, align)?;
        } else {
            self.text_lines(tail, x, w, base, lh, align)?;
        }
        self.gap(gap);
        Ok(())
    }

    pub(super) fn wrap_prose(
        &mut self,
        pieces: &[Piece],
        w: f64,
        base: f64,
        align: Align,
    ) -> Vec<Line> {
        let left = self.page_geom(self.page).left;
        self.wrap_prose_at(pieces, left, w, base, align)
    }

    pub(super) fn wrap_prose_at(
        &mut self,
        pieces: &[Piece],
        x: f64,
        w: f64,
        base: f64,
        align: Align,
    ) -> Vec<Line> {
        let base_dir = paragraph_base_direction(pieces, self.effective_dir());
        self.wrap_prose_with_dir(pieces, x, w, base, align, base_dir)
    }

    pub(super) fn wrap_prose_with_dir(
        &mut self,
        pieces: &[Piece],
        x: f64,
        w: f64,
        base: f64,
        align: Align,
        base_dir: Direction,
    ) -> Vec<Line> {
        let resolved_align = align.resolve(base_dir);
        let sx = self.shift_x(x);
        let page_w = self.page_geom(self.page).width;
        let max_left_protrusion = (sx + self.col_dx).max(0.0);
        let max_right_protrusion = (page_w - (sx + self.col_dx + w)).max(0.0);
        let mut lines = knuth_plass::break_paragraph(
            pieces,
            BreakConfig {
                width: w,
                base_size: base,
                align: resolved_align,
                hyphens: if resolved_align == Align::Center {
                    Hyphens::None
                } else {
                    self.s.hyphens
                },
                lang: self.s.lang,
                protrusion: self.s.protrusion && base_dir != Direction::Rtl,
                expansion: self.s.expansion,
                max_left_protrusion,
                max_right_protrusion,
                autospace: self.s.text_autospace,
                spacing_trim: self.s.text_spacing_trim,
                line_break: self.s.line_break,
                word_break: self.s.word_break,
                text_indent: self
                    .drawn_para_format
                    .map_or(self.s.text_indent.max(0.0), |format| format.first_line),
            },
            &mut self.ts,
        );
        for line in &mut lines {
            line.base_dir = base_dir;
        }
        lines
    }

    pub(super) fn table_cell_break_config(
        &self,
        width: f64,
        base: f64,
        align: Align,
    ) -> BreakConfig {
        BreakConfig {
            width,
            base_size: base,
            align,
            hyphens: if align == Align::Center {
                Hyphens::None
            } else {
                self.s.hyphens
            },
            lang: self.s.lang,
            protrusion: false,
            expansion: self.s.expansion,
            max_left_protrusion: 0.0,
            max_right_protrusion: 0.0,
            autospace: self.s.text_autospace,
            spacing_trim: self.s.text_spacing_trim,
            line_break: self.s.line_break,
            word_break: self.s.word_break,
            text_indent: 0.0,
        }
    }

    pub(super) fn wrap_table_cell(
        &mut self,
        pieces: &[Piece],
        w: f64,
        base: f64,
        align: Align,
        cell_dir: Direction,
    ) -> Vec<Line> {
        let resolved_align = align.resolve(cell_dir);
        let cfg = self.table_cell_break_config(w, base, resolved_align);
        let mut lines = knuth_plass::break_paragraph(pieces, cfg, &mut self.ts);
        for line in &mut lines {
            line.base_dir = cell_dir;
        }
        lines
    }

    /// Reconstructs remaining wrapped lines back into inline pieces so a
    /// paragraph breaking onto a page with a different width (`@page :first`,
    /// `:left`, `:right`) can re-wrap cleanly without overflowing `/MediaBox`.
    pub(super) fn lines_to_pieces(&self, lines: &[Line]) -> Vec<Piece> {
        let mut out = Vec::new();
        let mut join_prev_word = false;
        for (line_idx, line) in lines.iter().enumerate() {
            for anchor in &line.anchors {
                out.push(Piece::Anchor(anchor.clone()));
            }
            let mut ended_with_disc_hyphen = false;
            let mut last_style = None;
            let mut first_seg_of_line = true;
            for seg in &line.segs {
                if seg.discretionary_hyphen {
                    ended_with_disc_hyphen = true;
                    continue;
                }
                last_style = Some(seg.style);
                match &seg.boxed {
                    Some(SegBox::Image(im)) => {
                        join_prev_word = false;
                        out.push(Piece::Image(ImagePiece {
                            index: im.index,
                            width: seg.width,
                            height: im.height,
                            alt: im.alt.clone(),
                            style: seg.style,
                            size: self.ts.style(seg.style).font_size(),
                            align: im.align,
                            baseline: im.baseline,
                        }));
                    }
                    Some(SegBox::Math(m)) => {
                        join_prev_word = false;
                        out.push(Piece::Math(*m));
                    }
                    Some(SegBox::Checkbox(kind)) => {
                        join_prev_word = false;
                        out.push(Piece::Checkbox(*kind, seg.style));
                    }
                    Some(SegBox::Ruby(ruby)) => {
                        join_prev_word = false;
                        out.push(Piece::Ruby(ruby.clone()));
                    }
                    None => {
                        if first_seg_of_line && join_prev_word {
                            let (first_word, rest) = match seg.text.split_once(' ') {
                                Some((head, tail)) => (head, Some(tail)),
                                None => (seg.text.as_str(), None),
                            };
                            if let Some(Piece::Text(prev, prev_style)) = out.last_mut()
                                && *prev_style == seg.style
                                && !first_word.is_empty()
                            {
                                let mut combined = std::mem::take(prev);
                                combined.push_str(first_word);
                                out.pop();
                                push_words(&mut out, &combined, seg.style, false);
                                if let Some(tail) = rest {
                                    out.push(Piece::Space(seg.style));
                                    push_words(&mut out, tail, seg.style, false);
                                }
                            } else {
                                push_words(&mut out, &seg.text, seg.style, false);
                            }
                            join_prev_word = false;
                        } else {
                            push_words(&mut out, &seg.text, seg.style, false);
                        }
                    }
                }
                first_seg_of_line = false;
            }
            if line.hard_break_after {
                out.push(Piece::Break);
                join_prev_word = false;
            } else if line_idx + 1 < lines.len() {
                if ended_with_disc_hyphen {
                    join_prev_word = true;
                } else if line.join_without_space {
                    out.push(Piece::Soft);
                    join_prev_word = false;
                } else if let Some(style) = last_style {
                    out.push(Piece::Space(style));
                    join_prev_word = false;
                }
            }
        }
        out
    }

    pub(super) fn text_lines(
        &mut self,
        pieces: &[Piece],
        x: f64,
        w: f64,
        base: f64,
        lh: f64,
        align: Align,
    ) -> Result<()> {
        let base_dir = paragraph_base_direction(pieces, self.effective_dir());
        let mut cur_w = self.effective_width(x, w);
        let mut lines = self.wrap_prose_with_dir(pieces, x, cur_w, base, align, base_dir);
        if lines.len() >= 2 {
            self.ensure(2.0 * lh)?;
            let next_w = self.effective_width(x, w);
            if (next_w - cur_w).abs() >= 0.5 {
                cur_w = next_w;
                lines = self.wrap_prose_with_dir(pieces, x, cur_w, base, align, base_dir);
            }
        }
        let mut idx = 0usize;
        while let Some(cur_line) = lines.get(idx) {
            if idx.is_multiple_of(32) {
                self.ctx.check_deadline()?;
            }
            let (above, below) = cur_line.line_vertical_extra(base, lh, &self.ts);
            let (above, below) = (above.max(0.0), below.max(0.0));
            let page_before = self.page;
            self.ensure(lh + above + below)?;
            let admitted = self.admit_notes(cur_line, lh + above + below)?;
            if self.page != page_before {
                let next_w = self.effective_width(x, w);
                if (next_w - cur_w).abs() >= 0.5 {
                    let remaining = self.lines_to_pieces(lines.get(idx..).unwrap_or(&[]));
                    cur_w = next_w;
                    lines = self.wrap_prose_with_dir(&remaining, x, cur_w, base, align, base_dir);
                    idx = 0;
                    continue;
                }
            }
            if !admitted {
                continue;
            }
            let top = self.y - above;
            self.draw_marked_line(cur_line, x, cur_w, top, lh, base, align);
            self.y -= lh + above + below;
            self.check_size()?;
            idx += 1;
        }
        Ok(())
    }
}
