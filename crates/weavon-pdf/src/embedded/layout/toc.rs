use super::*;
use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::IntoText;

impl<'d> Layout<'d, '_> {
    pub(super) fn toc_block(&mut self, doc: &'d weavon_ast::Pandoc, info: &DocInfo) -> Result<()> {
        let mut entries: Vec<(usize, String, String)> = Vec::new();
        let mut counters = init_section_numbers(&self.s.number_offset);
        let max_level = self.s.toc_depth.clamp(1, 6) as i64;
        fn collect(
            layout: &Layout<'_, '_>,
            blocks: &[Block],
            max_level: i64,
            counters: &mut Vec<i64>,
            entries: &mut Vec<(usize, String, String)>,
            depth: usize,
        ) {
            if depth > layout.max_depth {
                return;
            }
            for block in blocks {
                if layout.is_hidden_block(block) {
                    continue;
                }
                match block {
                    Block::Header(b) => {
                        let (level, attr, inlines) = &**b;
                        let number = layout.advance_section_number(counters, *level, attr);
                        if *level <= max_level && !attr.classes.iter().any(|c| c == "unlisted") {
                            let raw_title = heading_plain_text(inlines);
                            if !raw_title.is_empty() {
                                let label = match number {
                                    Some(num) if !num.is_empty() => cat3(&num, " ", &raw_title),
                                    _ => raw_title,
                                };
                                let anchor =
                                    match (attr.id.is_empty(), layout.heading_anchor(inlines)) {
                                        (false, _) => attr.id.to_string(),
                                        (true, Some(idx)) => {
                                            cat_u("__weavon_toc_h_", idx as u64, "")
                                        }
                                        (true, None) => continue,
                                    };
                                entries.push((
                                    usize::try_from((*level).clamp(1, 6)).unwrap_or(1),
                                    label,
                                    anchor,
                                ));
                            }
                        }
                    }
                    Block::Div(b) => collect(layout, &b.1, max_level, counters, entries, depth + 1),
                    Block::BlockQuote(children) => {
                        collect(layout, children, max_level, counters, entries, depth + 1)
                    }
                    _ => {}
                }
            }
        }
        collect(self, &doc.blocks, max_level, &mut counters, &mut entries, 0);
        if entries.is_empty() {
            return Ok(());
        }
        let title = info.toc_title.as_deref().unwrap_or("Contents");
        let min_lvl = entries.iter().map(|(l, _, _)| *l).min().unwrap_or(1);
        let mapped: Vec<(usize, String, String)> = entries
            .into_iter()
            .map(|(l, label, anchor)| (l.saturating_sub(min_lvl), label, anchor))
            .collect();
        self.render_index_list(title, &mapped)
    }

    pub(super) fn lof_block(&mut self, doc: &'d weavon_ast::Pandoc) -> Result<()> {
        let mut entries: Vec<(usize, String, String)> = Vec::new();
        let mut fig_idx = 0usize;
        fn collect(
            layout: &Layout<'_, '_>,
            blocks: &[Block],
            fig_idx: &mut usize,
            entries: &mut Vec<(usize, String, String)>,
            depth: usize,
        ) {
            if depth > layout.max_depth {
                return;
            }
            for block in blocks {
                if layout.is_hidden_block(block) {
                    continue;
                }
                match block {
                    Block::Figure(b) => {
                        let (attr, caption, _) = &**b;
                        let idx = *fig_idx;
                        *fig_idx += 1;
                        let text = stringify_blocks(&caption.long);
                        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                        let label = if text.is_empty() {
                            cat_u("Figure ", (idx + 1) as u64, "")
                        } else {
                            cat_us("Figure ", (idx + 1) as u64, ": ", &text, "")
                        };
                        let anchor = if attr.id.is_empty() {
                            cat_u("__weavon_lof_", idx as u64, "")
                        } else {
                            attr.id.to_string()
                        };
                        entries.push((0, label, anchor));
                    }
                    Block::Para(inlines) | Block::Plain(inlines) => {
                        if let Some((attr, alt, target)) = single_image(inlines)
                            && target.title.starts_with("fig:")
                        {
                            let idx = *fig_idx;
                            *fig_idx += 1;
                            let alt_text = image_alt(alt, &target.title);
                            let label = if alt_text.is_empty() {
                                cat_u("Figure ", (idx + 1) as u64, "")
                            } else {
                                cat_us("Figure ", (idx + 1) as u64, ": ", &alt_text, "")
                            };
                            let anchor = if attr.id.is_empty() {
                                cat_u("__weavon_lof_", idx as u64, "")
                            } else {
                                attr.id.to_string()
                            };
                            entries.push((0, label, anchor));
                        }
                    }
                    Block::Div(b) => collect(layout, &b.1, fig_idx, entries, depth + 1),
                    Block::BlockQuote(children) => {
                        collect(layout, children, fig_idx, entries, depth + 1)
                    }
                    _ => {}
                }
            }
        }
        collect(self, &doc.blocks, &mut fig_idx, &mut entries, 0);
        if entries.is_empty() {
            return Ok(());
        }
        self.render_index_list("List of Figures", &entries)
    }

    pub(super) fn lot_block(&mut self, doc: &'d weavon_ast::Pandoc) -> Result<()> {
        let mut entries: Vec<(usize, String, String)> = Vec::new();
        let mut tbl_idx = 0usize;
        fn collect(
            layout: &Layout<'_, '_>,
            blocks: &[Block],
            tbl_idx: &mut usize,
            entries: &mut Vec<(usize, String, String)>,
            depth: usize,
        ) {
            if depth > layout.max_depth {
                return;
            }
            for block in blocks {
                if layout.is_hidden_block(block) {
                    continue;
                }
                match block {
                    Block::Table(table) => {
                        let idx = *tbl_idx;
                        *tbl_idx += 1;
                        let text = stringify_blocks(&table.caption.long);
                        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !text.is_empty() {
                            let anchor = if table.attr.id.is_empty() {
                                cat_u("__weavon_lot_", idx as u64, "")
                            } else {
                                table.attr.id.to_string()
                            };
                            entries.push((
                                0,
                                cat_us("Table ", (idx + 1) as u64, ": ", &text, ""),
                                anchor,
                            ));
                        }
                    }
                    Block::Div(b) => collect(layout, &b.1, tbl_idx, entries, depth + 1),
                    Block::BlockQuote(children) => {
                        collect(layout, children, tbl_idx, entries, depth + 1)
                    }
                    _ => {}
                }
            }
        }
        collect(self, &doc.blocks, &mut tbl_idx, &mut entries, 0);
        if entries.is_empty() {
            return Ok(());
        }
        self.render_index_list("List of Tables", &entries)
    }

    pub(super) fn render_index_list(
        &mut self,
        heading: &str,
        entries: &[(usize, String, String)],
    ) -> Result<()> {
        let size = self.s.font_size;
        let lh = self.body_lh();
        let (x, w) = self.content_box();
        self.x_ref_left = x;
        self.w_ref = w;
        self.tags.begin("TOC");
        let mut hstyle = self.style(size * 1.25);
        hstyle.bold = true;
        hstyle.color = HEADING;
        let mut hpieces = Vec::new();
        self.words(&mut hpieces, heading, &hstyle)?;
        self.tagged("P", |layout| {
            layout.paragraph(
                &hpieces,
                x,
                w,
                size * 1.25,
                size * 1.25 * 1.3,
                Align::Left,
                size * 0.45,
            )
        })?;
        for (indent_level, label, anchor) in entries {
            self.used_target_anchors.insert(anchor.clone());
            let (ix, iw) = indent(x, w, (*indent_level as f64) * 14.0);
            let link_idx = self.links.len();
            self.links.push(LinkInfo {
                target: LinkTarget::Anchor(anchor.clone()),
                text: label.clone(),
            });
            let mut lstyle = self.style(size);
            lstyle.link = Some(link_idx);
            lstyle.color = LINK;
            let mut pieces = Vec::new();
            self.words(&mut pieces, label, &lstyle)?;
            if let Some(&page_idx) = self.anchor_pages.get(anchor) {
                let mut pstyle = self.style(size);
                pstyle.color = MUTED;
                match self.toc_link_leader() {
                    Some(leader) => {
                        let id = self.ts.intern(&pstyle)?;
                        pieces.push(Piece::TocPage((page_idx + 1).to_string(), id, leader));
                    }
                    None => {
                        let page_str = cat_u(" \u{2026} ", (page_idx + 1) as u64, "");
                        self.words(&mut pieces, &page_str, &pstyle)?;
                    }
                }
            }
            self.tagged("TOCI", |layout| {
                layout.paragraph(&pieces, ix, iw, size, lh, Align::Left, size * 0.25)
            })?;
        }
        self.tags.end();
        self.gap(size * 1.2);
        Ok(())
    }

    /// Wraps a table of contents entry and draws each line that ends in its
    /// page number with a leader before the number, so the number ends at the
    /// right edge. The stored lines stay without leaders, so a wrap for a new
    /// page width starts from the entry text alone. A line with less than one
    /// em of room gets a plain space.
    pub(super) fn fill_toc_leaders(
        &mut self,
        pieces: &[Piece],
        x: f64,
        w: f64,
        base: f64,
        lh: f64,
        align: Align,
    ) -> Result<()> {
        let pages: Vec<(String, LeaderKind)> = pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::TocPage(text, _, kind) => Some((text.clone(), *kind)),
                _ => None,
            })
            .collect();
        let base_dir = paragraph_base_direction(pieces, self.effective_dir());
        let mut cur_w = self.effective_width(x, w);
        let mut lines = self.wrap_prose_with_dir(pieces, x, cur_w, base, align, base_dir);
        let mut idx = 0;
        while let Some(cur_line) = lines.get(idx) {
            let (above, below) = cur_line.line_vertical_extra(base, lh, &self.ts);
            let (above, below) = (above.max(0.0), below.max(0.0));
            let page_before = self.page;
            self.ensure(lh + above + below)?;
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
            let line = self.with_leader(cur_line.clone(), &pages, cur_w, base);
            let top = self.y - above;
            self.draw_marked_line(&line, x, cur_w, top, lh, base, align);
            self.y -= lh + above + below;
            self.check_size()?;
            idx += 1;
        }
        Ok(())
    }

    /// Inserts a leader before the page number that ends `line`. The number
    /// can share a segment with the text before it in the same style, so the
    /// last segment is split there.
    pub(super) fn with_leader(
        &mut self,
        mut line: Line,
        pages: &[(String, LeaderKind)],
        width: f64,
        base: f64,
    ) -> Line {
        let Some(last) = line.segs.last().filter(|seg| seg.boxed.is_none()) else {
            return line;
        };
        let Some((page_text, kind)) = pages
            .iter()
            .find(|(page, _)| last.text.trim_end().ends_with(page.as_str()))
        else {
            return line;
        };
        let text = last.text.trim_end();
        let prefix = text
            .get(..text.len() - page_text.len())
            .unwrap_or("")
            .to_owned();
        let (style, kind, page_text) = (last.style, *kind, page_text.clone());
        let page = Seg::text(page_text, style, &mut self.ts);
        line.segs.pop();
        if !prefix.is_empty() {
            line.segs.push(Seg::text(prefix, style, &mut self.ts));
        }
        let page_width = page.width;
        line.segs.push(page);
        let index = line.segs.len() - 1;
        let before: f64 = line
            .segs
            .iter()
            .take(index)
            .map(|seg| seg.width + seg.extra_advance)
            .sum();
        let available = width - line.indent - before - page_width;
        let gap = base * 0.5;
        let mut leader = if available - gap < base {
            Seg::text(" ".to_owned(), style, &mut self.ts)
        } else {
            Seg::leader(kind, style, available - gap, &mut self.ts)
        };
        leader.extra_advance = (available - leader.width).max(0.0);
        line.width = before + leader.width + leader.extra_advance + page_width;
        line.segs.insert_at(index, leader);
        line.justified = false;
        line.tz = 100.0;
        line
    }

    /// Returns the leader of the `::after` rule that a table of contents link
    /// matches with its `toc-link` class. Returns `None` when no rule applies,
    /// and `render_index_list` then keeps its fixed ellipsis and page number.
    pub(super) fn toc_link_leader(&self) -> Option<LeaderKind> {
        let attr = Attr::new("", vec!["toc-link".into_text()], vec![]);
        self.s
            .sheet
            .link_pseudo
            .iter()
            .rev()
            .find(|rule| {
                rule.leader.is_some()
                    && rule.matches(
                        LinkPseudoPos::After,
                        &attr,
                        true,
                        &self.ancestor_classes,
                        &self.ancestor_ids,
                    )
            })
            .and_then(|rule| rule.leader)
    }
}
