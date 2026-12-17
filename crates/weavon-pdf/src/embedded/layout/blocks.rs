use super::*;

/// Returns `true` for a character of a right-to-left script.
/// Tells whether `pieces` contains at least one visible text or checkbox item,
/// matching `Layout::raw_text`.
pub(super) fn has_visible_piece(pieces: &[Piece]) -> bool {
    pieces.iter().any(|piece| {
        matches!(
            piece,
            Piece::Text(..) | Piece::Checkbox(..) | Piece::Ruby(_) | Piece::TocPage(..)
        )
    })
}

impl<'d> Layout<'d, '_> {
    pub(super) fn blocks(
        &mut self,
        blocks: &'d [Block],
        x: f64,
        w: f64,
        depth: usize,
    ) -> Result<()> {
        for (idx, block) in blocks.iter().enumerate() {
            if self.is_hidden_block(block) {
                continue;
            }
            let (mut bx, mut bw) = if depth == 0 {
                let (cx, cw) = self.content_box();
                self.x_ref_left = cx;
                self.w_ref = cw;
                (cx, cw)
            } else {
                (x, w)
            };
            let (br_before, br_inside, br_after) = self.block_breaks(block);
            if br_before.is_some() {
                self.apply_break_before(br_before)?;
                if depth == 0 {
                    let (cx, cw) = self.content_box();
                    self.x_ref_left = cx;
                    self.w_ref = cw;
                    bx = cx;
                    bw = cw;
                }
            }
            let lead = self.s.source.lead(block);
            if lead > 0.0 {
                self.flush_gap();
                self.y = (self.y - lead).max(self.content_bottom());
            }
            let keep_inside = br_inside == Some(BreakInside::Avoid);
            let keep_with_next = br_after == Some(BreakAfter::Avoid) && idx + 1 < blocks.len();
            if keep_inside || keep_with_next {
                let meas_w = self.effective_width(bx, bw);
                let mut req_h = self.measure_block_height(block, meas_w, depth)?;
                if keep_with_next && let Some(next_block) = blocks.get(idx + 1) {
                    let (next_h, _) =
                        self.block_initial_fit_height(next_block, meas_w, 0.0, depth)?;
                    req_h += next_h;
                }
                self.ensure_keep_together(req_h)?;
                if depth == 0 {
                    let (cx, cw) = self.content_box();
                    self.x_ref_left = cx;
                    self.w_ref = cw;
                    bx = cx;
                    bw = cw;
                }
            }
            self.block(block, bx, bw, depth)?;
            if br_after == Some(BreakAfter::Page)
                && idx + 1 < blocks.len()
                && !self.at_physical_page_top()
            {
                self.new_physical_page()?;
                self.pending_gap = 0.0;
            }
        }
        Ok(())
    }

    /// The run style of a paragraph, with the colour, the bold and the
    /// italic of its source.
    pub(super) fn para_style(&mut self, size: f64, source: Option<BlockFormat>) -> RunStyle {
        let mut style = self.style(size);
        if let Some(format) = source {
            style.color = format.color.unwrap_or(style.color);
            style.bold |= format.bold;
            style.italic |= format.italic;
        }
        style
    }

    pub(super) fn block(&mut self, block: &'d Block, x: f64, w: f64, depth: usize) -> Result<()> {
        self.ctx.check_deadline()?;
        if self.is_hidden_block(block) {
            return Ok(());
        }
        let size = self.s.font_size;
        let lh = self.body_lh();
        if depth > self.max_depth {
            let style = self.style(size);
            let mut pieces = Vec::new();
            self.words(
                &mut pieces,
                &stringify_blocks(slice::from_ref(block)),
                &style,
            )?;
            let gap = self.para_gap();
            return self.tagged("P", |layout| {
                layout.paragraph(&pieces, x, w, size, lh, Align::Left, gap)
            });
        }
        if self.marker.is_some() && !matches!(block, Block::Para(_) | Block::Plain(_)) {
            self.place_marker()?;
        }
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                let mut source = self.s.source.block(block).copied();
                let (size, lh, x, w) = source.map_or((size, lh, x, w), |f| f.frame(x, w));
                self.pending_gap += source.map_or(0.0, |f| f.before);
                let gap = match source {
                    Some(format) => format.after,
                    None if matches!(block, Block::Plain(_)) => size * 0.25,
                    None => self.para_gap(),
                };
                if let Some((attr, alt, target)) = single_image(inlines)
                    && self.figure_image(attr, alt, target, x, w, depth)?
                {
                    self.gap(gap);
                    return Ok(());
                }
                self.start_page_group(self.s.sheet.para.page.as_ref());
                let style = self.para_style(size, source);
                self.label_indent(source.as_mut(), block, &style)?;
                let align = source.map_or(self.s.text_align, |f| f.align);
                self.drawn_para_format = source;
                let span_dir = if self.effective_dir().is_none()
                    && let [Inline::Span(b)] = inlines.as_slice()
                {
                    attr_direction(&b.0)
                } else {
                    None
                };
                if let Some(d) = span_dir {
                    self.dir_stack.push(d);
                }
                let boxed = source.filter(BlockFormat::boxed);
                let result = self.tagged("P", |layout| {
                    let mut pieces = Vec::new();
                    layout.inlines(inlines, &style, 0, &mut pieces)?;
                    if let Some(format) = &boxed {
                        layout.open_box(format, x, w, lh)?;
                    }
                    layout.paragraph(&pieces, x, w, size, lh, align, gap)?;
                    if let Some(format) = &boxed {
                        layout.close_box(format);
                    }
                    Ok(())
                });
                self.drawn_para_format = None;
                if span_dir.is_some() {
                    self.dir_stack.pop();
                }
                result?;
            }
            Block::LineBlock(_) => {
                let style = self.style(size);
                self.tagged("P", |layout| {
                    let pieces = layout.flow(slice::from_ref(block), &style, depth)?;
                    let gap = layout.para_gap();
                    layout.paragraph(&pieces, x, w, size, lh, Align::Start, gap)
                })?;
            }
            Block::CodeBlock(b) => {
                let (attr, text) = &**b;
                self.tagged("Code", |layout| layout.code_block(attr, text, x, w))?;
            }
            Block::RawBlock(b) => {
                let (format, text) = &**b;
                self.raw_block(&format.0, text, x, w)?
            }
            Block::BlockQuote(children) => {
                let word = children.first().and_then(|c| self.s.source.block(c));
                self.tagged("BlockQuote", |layout| {
                    if word.is_some() {
                        return layout.blocks(children, x, w, depth + 1);
                    }
                    layout.begin_frame(FrameKind::Quote, x, w, 2.0 * lh)?;
                    let (cx, cw) = indent(x, w, 14.0);
                    layout.blocks(children, cx, cw, depth + 1)?;
                    layout.end_frame();
                    Ok(())
                })?;
            }
            Block::OrderedList(b) => {
                let (attributes, items) = &**b;
                let entries: Vec<(ListBody<'d>, MarkerKind)> = items
                    .iter()
                    .zip(ordered_markers(attributes, items.len()))
                    .map(|(item, marker)| (ListBody::Blocks(item), MarkerKind::Text(marker)))
                    .collect();
                self.list(items, entries, x, w, depth)?;
            }
            Block::BulletList(items) => {
                let bullet = if self.list_depth.is_multiple_of(2) {
                    "\u{2022}"
                } else {
                    "\u{2013}"
                };
                let entries: Vec<(ListBody<'d>, MarkerKind)> = items
                    .iter()
                    .map(|item| match split_task_item(item) {
                        Some((checkbox, rest_str, rest_inlines, is_plain)) => (
                            ListBody::Task {
                                rest_str,
                                rest_inlines,
                                is_plain,
                                tail: item.get(1..).unwrap_or(&[]),
                            },
                            MarkerKind::Checkbox(checkbox),
                        ),
                        None => (ListBody::Blocks(item), MarkerKind::Text(bullet.to_owned())),
                    })
                    .collect();
                self.list(items, entries, x, w, depth)?;
            }
            Block::DefinitionList(items) => {
                self.tags.begin("L");
                for (term, definitions) in items {
                    self.tags.begin("LI");
                    let mut style = self.style(size);
                    style.bold = true;
                    self.tagged("Lbl", |layout| {
                        let mut pieces = Vec::new();
                        layout.inlines(term, &style, 0, &mut pieces)?;
                        layout.paragraph(&pieces, x, w, size, lh, Align::Start, size * 0.2)
                    })?;
                    let (cx, cw) = indent(x, w, 18.0);
                    self.tagged("LBody", |layout| {
                        for definition in definitions {
                            layout.blocks(definition, cx, cw, depth + 1)?;
                        }
                        Ok(())
                    })?;
                    self.tags.end();
                    let gap = self.para_gap();
                    self.gap(gap);
                }
                self.tags.end();
            }
            Block::Header(b) => {
                let (level, attr, inlines) = &**b;
                let h_idx = usize::try_from((*level).clamp(1, 6)).unwrap_or(1) - 1;
                let page = self.s.sheet.headings[h_idx].page.clone();
                self.start_page_group(page.as_ref());
                let source = self.s.source.block(block).copied();
                self.heading(*level, attr, inlines, source, x, w)?
            }
            Block::HorizontalRule => self.horizontal_rule(x, w, size)?,
            Block::Table(table) => {
                self.tagged("Table", |layout| layout.table(table, x, w, depth))?
            }
            Block::Figure(b) => {
                let (attr, caption, children) = &**b;
                let fig_idx = self.figure_counter;
                self.figure_counter += 1;
                self.flush_gap();
                let sx = self.shift_x(x);
                self.anchor_here(&attr.id, sx);
                if attr.id.is_empty() {
                    self.anchor_here(&cat_u("__weavon_lof_", fig_idx as u64, ""), sx);
                }
                let caption_above = self.s.figure_caption_position == CaptionPosition::CaptionAbove;
                self.tagged("Div", |layout| {
                    if caption_above && !caption.long.is_empty() {
                        layout.caption(&caption.long, x, w, depth)?;
                    }
                    layout.blocks(children, x, w, depth + 1)?;
                    if !caption_above && !caption.long.is_empty() {
                        layout.caption(&caption.long, x, w, depth)?;
                    }
                    Ok(())
                })?;
            }
            Block::Div(b) => {
                let (attr, children) = &**b;
                self.div(attr, children, x, w, depth)?
            }
        }
        Ok(())
    }

    fn horizontal_rule(&mut self, x: f64, w: f64, size: f64) -> Result<()> {
        self.flush_gap();
        self.ensure(size)?;
        self.y -= size * 0.5;
        let y = self.y;
        let rx = self.shift_x(x);
        let ew = self.effective_width(x, w);
        line_to(self.fg(Mark::Artifact), RULE, 0.6, rx, y, rx + ew);
        self.y -= size * 0.5;
        let gap = self.para_gap();
        self.gap(gap);
        Ok(())
    }

    pub(super) fn raw_block(&mut self, format: &str, text: &str, x: f64, w: f64) -> Result<()> {
        if inline_html::is_html(format) {
            let trimmed = text.trim_start();
            if !trimmed.starts_with("<!--") && !trimmed.to_ascii_lowercase().starts_with("<style") {
                let names = inline_html::tag_names(text);
                if names.is_empty() {
                    self.html_ignored.push("html".into());
                }
                self.html_ignored.extend(names);
            }
            return Ok(());
        }
        if !latex_boundary::is_latex(format) {
            return Ok(());
        }
        let items = latex_boundary::parse(text, self.s.font_size);
        let unsupported = items.iter().any(|item| match item {
            Tex::Env { .. } | Tex::Unknown(_) => true,
            Tex::Package { name, .. } => !latex_boundary::is_supported_package(name),
            _ => false,
        });
        if unsupported && self.s.fallback == PdfFallbackMode::Fragment {
            match self.fragment(text, x, w)? {
                None => return Ok(()),
                Some(reason) => self.pending_diagnostics.push(
                    Diagnostic::warning(
                        "W_PDF_FRAGMENT_FAILED",
                        cat3(
                            "The raw LaTeX fragment did not compile, so the PDF skips it: ",
                            &reason,
                            ".",
                        ),
                    )
                    .with_help(
                        "Install lualatex, xelatex, or pdflatex, or fix the LaTeX of the fragment.",
                    ),
                ),
            }
        }
        let mut unknown = Vec::new();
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
                Tex::PageBreak | Tex::VSpace(_) => {
                    self.raw_text(&mut pieces, x, w)?;
                    match item {
                        Tex::PageBreak => {
                            if !self.at_top() {
                                self.new_page()?;
                            }
                            self.pending_gap = 0.0;
                        }
                        Tex::VSpace(points) => {
                            self.flush_gap();
                            if !self.at_top() {
                                self.y -= points.min(self.y - self.content_bottom()).max(0.0);
                            }
                        }
                        _ => {}
                    }
                }
                Tex::Package { name, .. } => {
                    if !latex_boundary::is_supported_package(&name) {
                        let help = if self.s.fallback == PdfFallbackMode::Fragment {
                            "Use --pdf-fallback=document or an external engine, for example --pdf-engine=lualatex."
                        } else {
                            "Use --pdf-fallback=fragment or an external engine, for example --pdf-engine=lualatex."
                        };
                        self.pending_diagnostics.push(
                            Diagnostic::warning(
                                "W_PDF_LATEX_PACKAGE_UNSUPPORTED",
                                cat3(
                                    "The embedded PDF engine does not support the LaTeX package ",
                                    &name,
                                    " and skips it.",
                                ),
                            )
                            .with_help(help),
                        );
                    }
                }
                Tex::Define { .. } => {}
                Tex::Env { name, .. } => unknown.push(cat3("begin{", &name, "}")),
                Tex::Unknown(name) => unknown.push(name),
            }
        }
        self.raw_text(&mut pieces, x, w)?;
        self.unsupported_latex(unknown);
        Ok(())
    }

    /// Draws the text of raw LaTeX as a paragraph.
    pub(super) fn raw_text(&mut self, pieces: &mut Vec<Piece>, x: f64, w: f64) -> Result<()> {
        if !has_visible_piece(pieces) {
            pieces.clear();
            return Ok(());
        }
        let pieces = std::mem::take(pieces);
        let (size, lh, gap) = (self.s.font_size, self.body_lh(), self.para_gap());
        self.tagged("P", |layout| {
            layout.paragraph(&pieces, x, w, size, lh, Align::Left, gap)
        })
    }

    /// Compiles raw LaTeX as a standalone fragment and places its first
    /// page as a vector figure. Returns the reason when it fails.
    pub(super) fn fragment(&mut self, source: &str, x: f64, w: f64) -> Result<Option<String>> {
        self.ctx.check_deadline()?;
        let preamble = self.s.preamble.clone();
        let mut key_bytes = Vec::with_capacity(preamble.len() + 1 + source.len());
        key_bytes.extend_from_slice(preamble.as_bytes());
        key_bytes.push(0);
        key_bytes.extend_from_slice(source.as_bytes());
        let key = sha256_hex(&key_bytes);

        let (index, natural) = if let Some(cached) = self.images.fragment_cached(&key).cloned() {
            match cached {
                Ok(hit) => hit,
                Err(reason) => return Ok(Some(reason)),
            }
        } else {
            let pdf = match latex_boundary::compile_fragment(self.ctx, &preamble, source) {
                Ok(pdf) => pdf,
                Err(reason) => {
                    self.images.cache_fragment(key, Err(reason.clone()));
                    return Ok(Some(reason));
                }
            };
            let limit = usize::try_from(self.ctx.limits.max_resource_size).unwrap_or(usize::MAX);
            let page = match page_import::import_first_page(&pdf, 20_000, limit) {
                Ok(page) => page,
                Err(reason) => {
                    let msg = cat2("the fragment PDF does not import: ", &reason);
                    self.images.cache_fragment(key, Err(msg.clone()));
                    return Ok(Some(msg));
                }
            };
            let [x1, y1, x2, y2] = page.bbox;
            let natural = (x2 - x1, y2 - y1);
            let Some(index) = self.images.add_form(Form::Page(Box::new(page)), natural) else {
                let msg = "the document has too many images".to_owned();
                self.images.cache_fragment(key, Err(msg.clone()));
                return Ok(Some(msg));
            };
            self.images.cache_fragment(key, Ok((index, natural)));
            (index, natural)
        };
        let style = self.style(self.s.font_size);
        let alt: String = source.trim().chars().take(1000).collect();
        let piece = ImagePiece {
            index,
            width: natural.0,
            height: natural.1,
            alt: ImageAlt::Text(alt),
            style: self.ts.intern(&style)?,
            size: style.font_size(),
            align: None,
            baseline: None,
        };
        self.tagged("Div", |layout| layout.block_image(&piece, x, w))?;
        let gap = self.para_gap();
        self.gap(gap);
        Ok(None)
    }
}
