use super::*;

impl<'d> Layout<'d, '_> {
    /// Pure, side-effect-free measurement of the full vertical height of a
    /// slice of blocks at width `w`.
    pub(super) fn measure_blocks_height(
        &mut self,
        blocks: &'d [Block],
        w: f64,
        depth: usize,
    ) -> Result<f64> {
        let mut total = 0.0f64;
        let mut pending = 0.0f64;
        for block in blocks {
            self.ctx.check_deadline()?;
            if total > 0.0 {
                total += pending;
            }
            let (h, after_gap) = self.measure_block_height_with_gap(block, w, depth)?;
            total += h;
            pending = after_gap;
        }
        Ok(total)
    }

    /// Pure full-height measurement of one block (excluding trailing margin).
    pub(super) fn measure_block_height(
        &mut self,
        block: &'d Block,
        w: f64,
        depth: usize,
    ) -> Result<f64> {
        let (h, _) = self.measure_block_height_with_gap(block, w, depth)?;
        Ok(h)
    }

    pub(super) fn measure_block_height_with_gap(
        &mut self,
        block: &'d Block,
        w: f64,
        depth: usize,
    ) -> Result<(f64, f64)> {
        if self.is_hidden_block(block) {
            return Ok((0.0, 0.0));
        }
        let lh = self.body_lh();
        let para_gap = self.para_gap();
        if depth > self.max_depth {
            return Ok((lh, para_gap));
        }
        match block {
            Block::Para(inlines) | Block::Plain(inlines) => {
                let gap = if matches!(block, Block::Plain(_)) {
                    self.s.font_size * 0.25
                } else {
                    para_gap
                };
                if let Some((attr, _, target)) = single_image(inlines)
                    && let Some(ih) = self.measure_block_image_height(attr, &target.url, w, 0.0)?
                {
                    return Ok((ih, gap));
                }
                let style = self.style(self.s.font_size);
                let mut pieces = Vec::new();
                self.measure_inlines_into(inlines, &style, 0, &mut pieces)?;
                let lines = self.wrap_prose(&pieces, w, self.s.font_size, self.s.text_align);
                let h: f64 = lines
                    .iter()
                    .map(|line| {
                        let (a, b) = line.line_vertical_extra(self.s.font_size, lh, &self.ts);
                        lh + a.max(0.0) + b.max(0.0)
                    })
                    .sum();
                Ok((h, gap))
            }
            Block::LineBlock(lines) => Ok((lines.len() as f64 * lh, para_gap)),
            Block::Header(b) => {
                let (level, _, inlines) = &**b;
                let (idx, heading_lh, line_count) =
                    self.measure_heading_lines(*level, inlines, w)?;
                Ok((
                    line_count as f64 * heading_lh,
                    self.s.headings.get(idx).map_or(0.0, |h| h.after),
                ))
            }
            Block::CodeBlock(b) => {
                let (attr, text) = &**b;
                let size = self.s.font_size * 0.86;
                let code_lh = size * 1.38;
                let pad = FrameKind::Code {
                    fill: CODE_FILL,
                    border: CODE_BORDER,
                }
                .padding();
                let inset = (pad + 2.0).min((w - 1.0).max(0.0) / 2.0);
                let mut inner_w = (w - 2.0 * inset).max(1.0);
                if has_number_lines(attr) {
                    let line_count = text.split('\n').count().max(1);
                    let digits = code_line_number_digits(code_start_from(attr), line_count);
                    let char_width = self.ts.fonts.measure(" ", Font::MONO) * size;
                    let raw_gutter = (digits as f64 + 1.5) * char_width;
                    if raw_gutter < inner_w * 0.4 {
                        inner_w = (inner_w - raw_gutter).max(1.0);
                    }
                }
                let mut style = self.style(size);
                style.mono = true;
                let id = self.ts.intern(&style)?;
                let mut total_lines = 0usize;
                for raw_line in text.split('\n') {
                    let expanded = raw_line.replace('\t', "    ");
                    let pieces = vec![Piece::Text(expanded, id)];
                    let wrapped = wrap(&pieces, inner_w, &mut self.ts);
                    total_lines += wrapped.len().max(1);
                }
                Ok((2.0 * pad + total_lines.max(1) as f64 * code_lh, para_gap))
            }
            Block::BlockQuote(children) => {
                let pad = FrameKind::Quote.padding();
                let (_, cw) = indent(0.0, w, 14.0);
                let inner_h = self.measure_blocks_height(children, cw, depth + 1)?;
                Ok((2.0 * pad + inner_h, para_gap))
            }
            Block::BulletList(items) => {
                let h = self.measure_list_height(items, w, 22.0, depth)?;
                Ok((h, para_gap))
            }
            Block::OrderedList(b) => {
                let (_, items) = &**b;
                let h = self.measure_list_height(items, w, 26.0, depth)?;
                Ok((h, para_gap))
            }
            Block::DefinitionList(items) => {
                let (_, cw) = indent(0.0, w, 18.0);
                let mut h = 0.0f64;
                let mut term_style = self.style(self.s.font_size);
                term_style.bold = true;
                for (term, defs) in items {
                    let term_lines = self.measure_inlines_lines(term, &term_style, w, 0)?;
                    h += term_lines.max(1) as f64 * lh + self.s.font_size * 0.2;
                    for def in defs {
                        h += self.measure_blocks_height(def, cw, depth + 1)?;
                    }
                    h += para_gap;
                }
                Ok((h, para_gap))
            }
            Block::HorizontalRule => Ok((self.s.font_size, para_gap)),
            Block::Figure(b) => {
                let (_, caption, children) = &**b;
                let mut h = self.measure_blocks_height(children, w, depth + 1)?;
                if !caption.long.is_empty() {
                    h += self.measure_blocks_height(&caption.long, w, depth + 1)?;
                }
                Ok((h, para_gap))
            }
            Block::Table(table) => {
                let mut h = 0.0f64;
                if !table.caption.long.is_empty() {
                    h += self.measure_blocks_height(&table.caption.long, w, depth + 1)?;
                }
                h += self.measure_table_total_height(table, w, depth)?;
                let word = self.word_table(table).is_some();
                Ok((h, if word { 0.0 } else { para_gap }))
            }
            Block::Div(b) => self.measure_div_height(b, w, depth, lh, para_gap),
            Block::RawBlock(_) => {
                let (h, _) = self.block_initial_fit_height(block, w, 0.0, depth)?;
                Ok((h, para_gap))
            }
        }
    }

    fn measure_div_height(
        &mut self,
        b: &'d (Attr, Vec<Block>),
        w: f64,
        depth: usize,
        lh: f64,
        para_gap: f64,
    ) -> Result<(f64, f64)> {
        let (attr, children) = b;
        if Callout::from_block(&Block::div(attr.clone(), Vec::new())).is_some() {
            let pad = FrameKind::Callout {
                accent: TEXT,
                fill: TEXT,
            }
            .padding();
            let cw = if w - 20.0 >= MIN_WIDTH { w - 20.0 } else { w };
            let inner_h = self.measure_blocks_height(children, cw, depth + 1)?;
            return Ok((2.0 * pad + lh + self.s.font_size * 0.3 + inner_h, para_gap));
        }
        let style = self.resolve_div_style(attr);
        let pushed = if style.text.has_any() {
            self.mods.push(Mod::Style(style.text.clone()));
            1
        } else {
            0
        };
        let prev = self.push_ancestors(attr);
        let measured = self.measure_div_box(&style, children, w, depth, para_gap);
        self.pop_ancestors(prev);
        self.mods.truncate(self.mods.len().saturating_sub(pushed));
        measured
    }

    fn measure_div_box(
        &mut self,
        style: &DivStyle,
        children: &'d [Block],
        w: f64,
        depth: usize,
        para_gap: f64,
    ) -> Result<(f64, f64)> {
        let (pad_y, cw) = if style.has_box() {
            let (pad_y, pad_x) = style.resolved_padding();
            let hpad = pad_x.min((w - MIN_COLUMN_WIDTH.min(w * 0.5)).max(0.0) / 2.0);
            (pad_y, (w - 2.0 * hpad).max(1.0))
        } else {
            (0.0, w)
        };
        let inner_h = if style.display == Some(Display::Flex) {
            let col_gap = style.column_gap.unwrap_or(0.0).clamp(0.0, cw * 0.5);
            let row_gap = style.row_gap.unwrap_or(0.0).clamp(0.0, 144.0);
            match style.flex_direction {
                FlexDirection::Column => {
                    let mut ch = 0.0f64;
                    let mut visible_idx = 0usize;
                    for child in children {
                        if self.is_hidden_block(child) {
                            continue;
                        }
                        if visible_idx > 0 {
                            ch += row_gap;
                        }
                        visible_idx += 1;
                        let cs = self.flex_item_style(child);
                        let iw = cs
                            .width
                            .and_then(|b| b.resolve(cw))
                            .or_else(|| cs.flex_basis.and_then(|b| b.resolve(cw)))
                            .map_or(cw, |bw| bw.clamp(MIN_COLUMN_WIDTH.min(cw), cw));
                        ch += self.measure_block_height(child, iw, depth + 1)?;
                    }
                    ch
                }
                FlexDirection::Row => {
                    let rows = self.partition_flex_rows(
                        children,
                        cw,
                        col_gap,
                        style.flex_wrap,
                        depth + 1,
                    )?;
                    let mut ch = 0.0f64;
                    for (r_idx, row_indices) in rows.iter().enumerate() {
                        if r_idx > 0 {
                            ch += row_gap;
                        }
                        let boxes = self.resolve_flex_row_boxes(
                            children,
                            row_indices,
                            0.0,
                            cw,
                            col_gap,
                            style.justify_content,
                            depth + 1,
                        )?;
                        let mut rh = 0.0f64;
                        for (&ci, &(_, iw)) in row_indices.iter().zip(&boxes) {
                            if let Some(child) = children.get(ci) {
                                rh = rh.max(self.measure_block_height(child, iw, depth + 1)?);
                            }
                        }
                        ch += rh;
                    }
                    ch
                }
            }
        } else {
            self.measure_blocks_height(children, cw, depth + 1)?
        };
        let mt = style.margin_top.unwrap_or(0.0);
        let gap = style.margin_bottom.unwrap_or(para_gap);
        Ok((mt + 2.0 * pad_y + inner_h, gap))
    }

    pub(super) fn measure_heading_lines(
        &mut self,
        level: i64,
        inlines: &'d [Inline],
        w: f64,
    ) -> Result<(usize, f64, usize)> {
        let idx = usize::try_from(level.clamp(1, 6)).unwrap_or(1) - 1;
        let heading = self.s.headings[idx].clone();
        let heading_lh = heading.size * heading.line_height;
        let mut style = self.style(heading.size);
        style.bold = true;
        style.color = heading.color;
        if let Some(family) = &heading.family {
            style.set_family(self.ts.fonts_mut(), family);
        }
        let mut pieces = Vec::new();
        self.measure_inlines_into(inlines, &style, 0, &mut pieces)?;
        let line_count =
            wrap_with_soft_hyphens(&pieces, w, self.s.hyphens != Hyphens::None, &mut self.ts)
                .len()
                .max(1);
        Ok((idx, heading_lh, line_count))
    }

    pub(super) fn measure_list_height(
        &mut self,
        items: &'d [Vec<Block>],
        w: f64,
        gutter: f64,
        depth: usize,
    ) -> Result<f64> {
        let cw = (w - gutter).max(MIN_LIST_BODY_WIDTH.min(w));
        let mut h = 0.0f64;
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                h += self.s.font_size * 0.25;
            }
            h += self.measure_blocks_height(item, cw, depth + 1)?;
        }
        Ok(h)
    }

    /// Measures a table's total height (`first_row_extra_pad == None`) or
    /// first unbreakable row height (`first_row_extra_pad == Some(extra_pad)`).
    pub(super) fn measure_table_height(
        &mut self,
        table: &'d Table,
        w: f64,
        first_row_extra_pad: Option<f64>,
        depth: usize,
    ) -> Result<f64> {
        let word = self.word_table(table);
        let (base_size, base_pad) = word.map_or((self.s.font_size * 0.9, 4.0), |word| {
            (word.size, word.pad_x)
        });
        let sections = collect_table_sections(table);
        if sections.is_empty() {
            return Ok(0.0);
        }
        let mut built =
            self.build_table_flows(table, &sections, base_size, base_pad, depth, true)?;
        if built.columns == 0 || built.flows.is_empty() {
            return Ok(0.0);
        }
        let (eff_size, eff_pad) = match word {
            Some(_) => (base_size, base_pad),
            None => select_table_density(built.columns, &built.minimum, w, base_size, base_pad),
        };
        if (eff_size - base_size).abs() > 0.05 {
            built = self.build_table_flows(table, &sections, eff_size, eff_pad, depth, true)?;
        }
        let table_lh = word.map_or(eff_size * 1.35, |word| word.lh);
        let pad_y = word.map_or(eff_pad, |word| word.pad_y);
        let widths = self.table_widths(table, &built.natural, &built.minimum, w, 2.0 * eff_pad);
        if let Some(extra_pad) = first_row_extra_pad {
            let total = built
                .flows
                .first()
                .map(|(cells, _)| {
                    cells
                        .iter()
                        .map(|cell| {
                            let width: f64 = widths
                                .get(cell.col..cell.col + cell.col_span)
                                .unwrap_or(&[])
                                .iter()
                                .sum();
                            let cell_dir =
                                paragraph_base_direction(&cell.pieces, self.effective_dir());
                            self.wrap_table_cell(
                                &cell.pieces,
                                (width - 2.0 * eff_pad).max(1.0),
                                eff_size,
                                cell.align,
                                cell_dir,
                            )
                            .len()
                        })
                        .max()
                        .unwrap_or(0)
                })
                .unwrap_or(0)
                .max(1);
            let page_lines = ((self.top()
                - self.bottom()
                - 2.0 * (self.reserved_bottom_pad() + extra_pad)
                - 2.0 * pad_y)
                / table_lh)
                .floor();
            return Ok(if (total as f64) <= page_lines {
                total as f64 * table_lh + 2.0 * pad_y
            } else {
                table_lh + 2.0 * pad_y
            });
        }
        let mut total = 0.0f64;
        for (cells, _) in &built.flows {
            let mut max_lines = 1usize;
            for cell in cells {
                let cw: f64 = widths
                    .get(cell.col..cell.col + cell.col_span)
                    .unwrap_or(&[])
                    .iter()
                    .sum();
                let cell_dir = paragraph_base_direction(&cell.pieces, self.effective_dir());
                let lines = self
                    .wrap_table_cell(
                        &cell.pieces,
                        (cw - 2.0 * eff_pad).max(1.0),
                        eff_size,
                        cell.align,
                        cell_dir,
                    )
                    .len();
                max_lines = max_lines.max(lines);
            }
            total += max_lines as f64 * table_lh + 2.0 * pad_y;
        }
        Ok(total)
    }

    pub(super) fn measure_table_total_height(
        &mut self,
        table: &'d Table,
        w: f64,
        depth: usize,
    ) -> Result<f64> {
        self.measure_table_height(table, w, None, depth)
    }

    pub(super) fn measure_block_image_height(
        &mut self,
        attr: &Attr,
        url: &str,
        w: f64,
        extra_pad: f64,
    ) -> Result<Option<f64>> {
        if self.is_hidden_attr("img", attr) {
            return Ok(None);
        }
        let Some(index) = self.images.load(self.ctx, url)? else {
            return Ok(None);
        };
        let (_, content_w) = self.content_box();
        let content_h = self.top() - self.bottom();
        let natural = self.images.get(index).natural;
        let (req_w, req_h) = requested_size(attr, natural, (content_w, content_h));
        let frame_pad = (self.total_frame_pad() + extra_pad).min(self.max_frame_pad());
        let page_room = (self.top() - self.bottom() - 2.0 * frame_pad).max(1.0);
        let (_, ih) = fit((req_w, req_h), w, page_room);
        Ok(Some(ih))
    }

    pub(super) fn measure_inlines_lines(
        &mut self,
        inlines: &'d [Inline],
        style: &RunStyle,
        w: f64,
        depth: usize,
    ) -> Result<usize> {
        let mut pieces = Vec::new();
        self.measure_inlines_into(inlines, style, depth, &mut pieces)?;
        Ok(self
            .wrap_prose(&pieces, w, style.size, self.s.text_align)
            .len())
    }

    pub(super) fn measure_inlines_into(
        &mut self,
        inlines: &'d [Inline],
        style: &RunStyle,
        depth: usize,
        out: &mut Vec<Piece>,
    ) -> Result<()> {
        self.inline_pieces(inlines, style, depth, out, true)
    }
}
