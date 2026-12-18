use super::*;
use weavon_ast::slicing::EditExt as _;

/// Returns the index of the heading block that holds `inlines` in the table
/// of contents order.
pub(super) fn heading_key(inlines: &[Inline]) -> usize {
    inlines.as_ptr() as usize
}

/// Returns the address of every heading in document order, including the
/// headings inside lists, figures, and the abstract, which the table of
/// contents does not list.
pub(super) fn heading_order(blocks: &[Block]) -> Vec<usize> {
    fn walk(blocks: &[Block], out: &mut Vec<usize>, depth: usize) {
        if depth > 64 {
            return;
        }
        for block in blocks {
            match block {
                Block::Header(b) => out.push(heading_key(&b.2)),
                Block::Div(b) => walk(&b.1, out, depth + 1),
                Block::BlockQuote(children) => walk(children, out, depth + 1),
                Block::BulletList(items) => {
                    for item in items {
                        walk(item, out, depth + 1);
                    }
                }
                Block::OrderedList(b) => {
                    for item in &b.1 {
                        walk(item, out, depth + 1);
                    }
                }
                Block::DefinitionList(items) => {
                    for (_, definitions) in items {
                        for definition in definitions {
                            walk(definition, out, depth + 1);
                        }
                    }
                }
                Block::Figure(b) => {
                    walk(&b.1.long, out, depth + 1);
                    walk(&b.2, out, depth + 1);
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(blocks, &mut out, 0);
    out
}

pub(super) fn heading_plain_text(inlines: &[Inline]) -> String {
    fn push_inlines(inlines: &[Inline], out: &mut String, depth: usize) {
        if depth > 32 {
            return;
        }
        for inline in inlines {
            match inline {
                Inline::Str(s) => out.push_str(s),
                Inline::Code(b) => out.push_str(&b.1),
                Inline::Space | Inline::SoftBreak | Inline::LineBreak => out.push(' '),
                Inline::Math(_, tex) => out.push_str(&tex_to_text(tex)),
                Inline::RawInline(_) | Inline::Note(_) => {}
                Inline::Emph(xs)
                | Inline::Strong(xs)
                | Inline::Underline(xs)
                | Inline::Strikeout(xs)
                | Inline::Superscript(xs)
                | Inline::Subscript(xs)
                | Inline::SmallCaps(xs) => push_inlines(xs, out, depth + 1),
                Inline::Quoted(kind, xs) => {
                    let (open, close) = match kind {
                        QuoteType::SingleQuote => ('\u{2018}', '\u{2019}'),
                        QuoteType::DoubleQuote => ('\u{201C}', '\u{201D}'),
                    };
                    out.push(open);
                    push_inlines(xs, out, depth + 1);
                    out.push(close);
                }
                Inline::Cite(b) => push_inlines(&b.1, out, depth + 1),
                Inline::Link(b) => push_inlines(&b.1, out, depth + 1),
                Inline::Span(b) => push_inlines(&b.1, out, depth + 1),
                Inline::Image(b) => push_inlines(&b.1, out, depth + 1),
            }
        }
    }
    let mut raw = String::new();
    push_inlines(inlines, &mut raw, 0);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn init_section_numbers(number_offset: &[i64]) -> Vec<i64> {
    if !number_offset.iter().any(|&v| v != 0) {
        return Vec::new();
    }
    let mut out = number_offset.to_vec();
    while out.last() == Some(&0) {
        out.pop();
    }
    out
}

impl<'d> Layout<'d, '_> {
    pub(super) fn anchor_here(&mut self, id: &str, x: f64) {
        self.anchor_at(id, x, self.y);
    }

    pub(super) fn anchor_at(&mut self, id: &str, x: f64, y: f64) {
        if !id.is_empty()
            && let Err(i) = self.anchors.binary_search_by(|(k, _)| k.as_str().cmp(id))
        {
            let place = (self.page_index(), x + self.col_dx, y);
            self.anchors.insert_at(i, (id.to_owned(), place));
        }
    }

    // Blocks.

    pub(super) fn title_block(&mut self, info: &DocInfo) -> Result<()> {
        let size = self.s.font_size;
        let (x, w) = self.content_box();
        let mut any = false;
        let mut part = |layout: &mut Self, text: &str, scale: f64, bold: bool, color: Rgb| {
            let mut style = layout.style(size * scale);
            style.bold = bold;
            style.color = color;
            let mut pieces = Vec::new();
            layout.words(&mut pieces, text, &style)?;
            any = true;
            layout.tagged("P", |layout| {
                layout.paragraph(
                    &pieces,
                    x,
                    w,
                    size * scale,
                    size * scale * 1.25,
                    Align::Center,
                    size * 0.35,
                )
            })
        };
        if let Some(title) = &info.title {
            part(self, title, 2.0, true, HEADING)?;
        }
        if let Some(subtitle) = &info.subtitle {
            part(self, subtitle, 1.3, false, MUTED)?;
        }
        if !info.authors.is_empty() {
            part(self, &info.authors.join(", "), 1.1, false, TEXT)?;
        }
        if let Some(date) = &info.date {
            part(self, date, 1.0, false, MUTED)?;
        }
        if any {
            self.has_title_on_page_1 = true;
            self.gap(size * 1.8);
        }
        Ok(())
    }

    pub(super) fn is_hidden_attr(&self, tag: &str, attr: &Attr) -> bool {
        self.resolve_element_box_rule(tag, attr).display == Some(Display::None)
    }

    pub(super) fn is_hidden_block(&self, block: &Block) -> bool {
        match block {
            Block::Div(b) => self.is_hidden_attr("div", &b.0),
            Block::Header(b) => {
                const HTAGS: [&str; 6] = ["h1", "h2", "h3", "h4", "h5", "h6"];
                let index = usize::try_from(b.0.clamp(1, 6)).unwrap_or(1) - 1;
                let rule = self.resolve_element_box_rule(HTAGS[index], &b.1);
                match rule.display {
                    Some(Display::None) => true,
                    Some(_) => false,
                    None => self.s.sheet.headings[index].display == Some(Display::None),
                }
            }
            Block::Table(table) => self.is_hidden_attr("table", &table.attr),
            Block::CodeBlock(b) => {
                self.is_hidden_attr("pre", &b.0) || self.is_hidden_attr("code", &b.0)
            }
            Block::Figure(b) => self.is_hidden_attr("figure", &b.0),
            Block::Para(_) | Block::Plain(_) => self.s.sheet.para.display == Some(Display::None),
            _ => false,
        }
    }

    pub(super) fn find_min_heading_level(&self, blocks: &[Block]) -> Option<i64> {
        let mut min_level: Option<i64> = None;
        fn walk(
            layout: &Layout<'_, '_>,
            blocks: &[Block],
            min_level: &mut Option<i64>,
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
                        let level = b.0.clamp(1, 6);
                        *min_level = Some(min_level.map_or(level, |cur| cur.min(level)));
                    }
                    Block::Div(b) => walk(layout, &b.1, min_level, depth + 1),
                    Block::BlockQuote(children) => walk(layout, children, min_level, depth + 1),
                    _ => {}
                }
            }
        }
        walk(self, blocks, &mut min_level, 0);
        min_level
    }

    pub(super) fn advance_section_number(
        &self,
        counters: &mut Vec<i64>,
        level: i64,
        attr: &Attr,
    ) -> Option<String> {
        if !self.s.number_sections || attr.classes.iter().any(|c| c == "unnumbered") {
            return None;
        }
        let base = self.min_heading_level;
        let depth = i128::from(level.clamp(1, 6)) - i128::from(base) + 1;
        let depth = usize::try_from(depth)
            .ok()
            .filter(|d| (1..=6).contains(d))?;
        if counters.len() < depth {
            counters.resize(depth, 0);
        }
        counters.truncate(depth);
        if let Some(last) = counters.last_mut() {
            *last = last.wrapping_add(1);
        }
        Some(
            counters
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join("."),
        )
    }

    pub(super) fn abstract_block(
        &mut self,
        doc: &'d weavon_ast::Pandoc,
        info: &DocInfo,
    ) -> Result<()> {
        let meta_val = doc.meta.0.get("abstract");
        let has_override = info
            .abstract_override
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if !has_override && meta_val.is_none() {
            return Ok(());
        }
        let meta_has_content = match meta_val {
            None | Some(MetaValue::MetaBool(_)) => false,
            Some(MetaValue::MetaBlocks(blocks)) => !blocks.is_empty(),
            Some(MetaValue::MetaInlines(inlines)) => !inlines.is_empty(),
            Some(other) => !stringify_meta(other).trim().is_empty(),
        };
        if !has_override && !meta_has_content {
            return Ok(());
        }
        let size = self.s.font_size;
        let (x, w) = self.content_box();
        let (ax, aw) = indent(x, w, 24.0);
        let aw = (aw - 24.0).max(MIN_WIDTH.min(w));
        let heading_text = info.abstract_title.as_deref().unwrap_or("Abstract");
        let mut hstyle = self.style(size * 1.05);
        hstyle.bold = true;
        hstyle.color = HEADING;
        let mut hpieces = Vec::new();
        self.words(&mut hpieces, heading_text, &hstyle)?;
        self.tagged("P", |layout| {
            layout.paragraph(
                &hpieces,
                ax,
                aw,
                size * 1.05,
                size * 1.05 * 1.3,
                Align::Center,
                size * 0.4,
            )
        })?;
        let abs_size = size * 0.95;
        let abs_lh = abs_size * self.s.line_height;
        let abs_style = self.style(abs_size);
        let align = self.s.text_align;
        let gap = self.para_gap();
        if let Some(override_text) = info.abstract_override.as_deref() {
            let mut pieces = Vec::new();
            self.words(&mut pieces, override_text, &abs_style)?;
            self.tagged("P", |layout| {
                layout.paragraph(&pieces, ax, aw, abs_size, abs_lh, align, gap)
            })?;
        } else if let Some(value) = meta_val {
            match value {
                MetaValue::MetaBlocks(blocks) => {
                    self.blocks(blocks, ax, aw, 1)?;
                }
                MetaValue::MetaInlines(inlines) => {
                    self.tagged("P", |layout| {
                        let mut pieces = Vec::new();
                        layout.inlines(inlines, &abs_style, 0, &mut pieces)?;
                        layout.paragraph(&pieces, ax, aw, abs_size, abs_lh, align, gap)
                    })?;
                }
                other => {
                    let text = stringify_meta(other).into_string();
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        let mut pieces = Vec::new();
                        self.words(&mut pieces, trimmed, &abs_style)?;
                        self.tagged("P", |layout| {
                            layout.paragraph(&pieces, ax, aw, abs_size, abs_lh, align, gap)
                        })?;
                    }
                }
            }
        }
        self.gap(size * 1.2);
        Ok(())
    }

    /// Returns the index of the heading that holds `inlines` in the table of
    /// contents order. Returns `None` when the table of contents is off.
    pub(super) fn heading_anchor(&self, inlines: &[Inline]) -> Option<usize> {
        self.heading_index.get(&heading_key(inlines)).copied()
    }

    pub(super) fn heading(
        &mut self,
        level: i64,
        attr: &Attr,
        inlines: &'d [Inline],
        source: Option<BlockFormat>,
        x: f64,
        w: f64,
    ) -> Result<()> {
        let index = usize::try_from(level.clamp(1, 6)).unwrap_or(1) - 1;
        let mut heading = self.s.headings[index].clone();
        if let Some(format) = source {
            heading.size = format.size;
            heading.line_height = format.line_height() / format.size;
            heading.before = format.before;
            heading.after = format.after;
            heading.align = format.align;
            heading.color = format.color.unwrap_or(heading.color);
        }
        let size = heading.size;
        let lh = size * heading.line_height;
        if index < self.s.heading_break && !self.at_top() {
            self.new_page()?;
            self.pending_gap = 0.0;
        }
        self.gap(heading.before);
        self.flush_gap();
        let mut style = self.style(size);
        style.bold = source.is_none_or(|format| format.bold);
        style.italic |= source.is_some_and(|format| format.italic);
        style.color = heading.color;
        if let Some(family) = &heading.family {
            style.set_family(self.ts.fonts_mut(), family);
        }
        style.emphasis = self.s.sheet.body.text_emphasis.flatten();
        let mut counters = std::mem::take(&mut self.section_numbers);
        let section_number = self.advance_section_number(&mut counters, level, attr);
        self.section_numbers = counters;
        let mut pieces = Vec::new();
        if let Some(num) = section_number.as_deref().filter(|s| !s.is_empty()) {
            self.words(&mut pieces, num, &style)?;
            pieces.push(Piece::Space(self.ts.intern(&style)?));
        }
        self.inlines(inlines, &style, 0, &mut pieces)?;
        let heading_dir = paragraph_base_direction(
            &pieces,
            attr_direction(attr).or_else(|| self.effective_dir()),
        );
        let mut cur_w = self.effective_width(x, w);
        let heading_align = heading.align;
        let mut lines = self.wrap_heading_lines(&pieces, cur_w, size, heading_align, heading_dir);
        // Keep the heading with at least two lines of the next block.
        let keep = lines.len() as f64 * lh + 2.5 * self.body_lh();
        self.ensure(keep)?;
        let next_w = self.effective_width(x, w);
        if (next_w - cur_w).abs() >= 0.5 {
            cur_w = next_w;
            lines = self.wrap_heading_lines(&pieces, cur_w, size, heading_align, heading_dir);
        }
        let boxed = source.filter(BlockFormat::boxed);
        if let Some(format) = &boxed {
            self.open_box(format, x, w, lh)?;
        }
        // The outline and the anchor go to the page of the first line, so
        // the notes of that line must fit first. A note follows the open
        // heading element.
        const TAGS: [&str; 6] = ["H1", "H2", "H3", "H4", "H5", "H6"];
        self.tags.begin(TAGS[index]);
        while let Some(first) = lines.first() {
            let (above, below) = first.line_vertical_extra(size, lh, &self.ts);
            if self.admit_notes(first, lh + above.max(0.0) + below.max(0.0))? {
                break;
            }
            let next_w = self.effective_width(x, w);
            if (next_w - cur_w).abs() >= 0.5 {
                cur_w = next_w;
                lines = self.wrap_heading_lines(&pieces, cur_w, size, heading_align, heading_dir);
            }
        }
        let page = self.page_index();
        let top = self.y;
        let sx = self.shift_x(x);
        let raw_title = heading_plain_text(inlines);
        let title = match section_number.as_deref().filter(|s| !s.is_empty()) {
            Some(num) if !raw_title.is_empty() => cat3(num, " ", &raw_title),
            _ => raw_title,
        };
        if !title.is_empty() {
            const HTAGS: [&str; 6] = ["h1", "h2", "h3", "h4", "h5", "h6"];
            let string_name = self
                .resolve_element_box_rule(HTAGS[index], attr)
                .string_set
                .or_else(|| heading.string_set.clone());
            if let Some(name) = string_name {
                self.record_string_set(&name, page, &title);
            }
            self.outlines.push(Outline {
                level: index + 1,
                title,
                page,
                x: sx + self.col_dx,
                y: top,
            });
        }
        self.anchor_at(&attr.id, sx, top);
        if attr.id.is_empty()
            && let Some(h_idx) = self.heading_anchor(inlines)
        {
            self.anchor_at(&cat_u("__weavon_toc_h_", h_idx as u64, ""), sx, top);
        }
        let mut idx = 0;
        while let Some(cur_line) = lines.get(idx) {
            let page_before = self.page;
            let (above, below) = cur_line.line_vertical_extra(size, lh, &self.ts);
            let (above, below) = (above.max(0.0), below.max(0.0));
            self.ensure(lh + above + below)?;
            let admitted = self.admit_notes(cur_line, lh + above + below)?;
            if self.page != page_before {
                let nw = self.effective_width(x, w);
                if (nw - cur_w).abs() >= 0.5 {
                    let remaining = self.lines_to_pieces(lines.get(idx..).unwrap_or(&[]));
                    cur_w = nw;
                    lines = self.wrap_heading_lines(
                        &remaining,
                        cur_w,
                        size,
                        heading_align,
                        heading_dir,
                    );
                    idx = 0;
                    continue;
                }
            }
            if !admitted {
                continue;
            }
            let line_top = self.y - above;
            self.draw_marked_line(cur_line, x, cur_w, line_top, lh, size, heading_align);
            self.y -= lh + above + below;
            self.check_size()?;
            idx += 1;
        }
        self.tags.end();
        if let Some(format) = &boxed {
            self.close_box(format);
        }
        self.gap(heading.after);
        Ok(())
    }

    pub(super) fn wrap_heading_lines(
        &mut self,
        pieces: &[Piece],
        w: f64,
        size: f64,
        align: Align,
        heading_dir: Direction,
    ) -> Vec<Line> {
        let mut lines = if knuth_plass::pieces_have_cjk(pieces) {
            knuth_plass::break_paragraph(
                pieces,
                BreakConfig {
                    width: w,
                    base_size: size,
                    align: align.resolve(heading_dir),
                    hyphens: Hyphens::None,
                    lang: self.s.lang,
                    protrusion: false,
                    expansion: false,
                    max_left_protrusion: 0.0,
                    max_right_protrusion: 0.0,
                    autospace: self.s.text_autospace,
                    spacing_trim: self.s.text_spacing_trim,
                    line_break: self.s.line_break,
                    word_break: self.s.word_break,
                    text_indent: 0.0,
                },
                &mut self.ts,
            )
        } else {
            wrap_with_soft_hyphens(pieces, w, false, &mut self.ts)
        };
        for line in &mut lines {
            line.base_dir = heading_dir;
        }
        lines
    }
}
