use super::*;

impl Html<'_> {
    pub(super) fn can_render_flat_sections(&self, blocks: &[Block]) -> bool {
        if self.cancel.is_some()
            || self.deadline.is_some()
            || self.slides.is_some()
            || self.section_divs()
            || self.options.number_sections
            || (self.options.table_of_contents && self.options.template.is_some())
            || self.reference_location() != ReferenceLocation::EndOfDocument
            || !self.html5()
            || self.epub()
            || !self.options.identifier_prefix.is_empty()
        {
            return false;
        }
        blocks.iter().all(|block| match block {
            Block::Header(b) => {
                heading_tag(b.0).is_some() && b.1.classes.is_empty() && b.1.attributes.is_empty()
            }
            Block::Para(xs) | Block::Plain(xs) => xs
                .first()
                .is_some_and(|x| matches!(x, Inline::Str(s) if !s.is_empty())),
            Block::Div(_) | Block::RawBlock(_) => false,
            _ => true,
        })
    }

    #[inline(never)]
    fn render_flat_header_fast(
        &mut self,
        level: i64,
        id: &str,
        inlines: &[Inline],
        heading_depth: usize,
    ) -> Result<()> {
        let cfg = weavon_html_core::FastInlineConfig {
            wraps: self.wraps(),
            can_nest: heading_depth + 2 < self.max_depth,
            html5: true,
            in_link: self.in_link,
            in_cite: self.in_cite,
            plain_fragment_ok: true,
        };
        if let Some((tag, next_i)) =
            weavon_html_core::render_simple_header_fast(&mut self.out, level, id, inlines, cfg)
        {
            self.inlines_from(inlines, next_i, heading_depth)?;
            self.close(tag);
        }
        Ok(())
    }

    #[inline(never)]
    fn render_flat_para_fast(&mut self, inlines: &[Inline], para_depth: usize) -> Result<()> {
        let cfg = weavon_html_core::FastInlineConfig {
            wraps: self.wraps(),
            can_nest: para_depth + 2 < self.max_depth,
            html5: true,
            in_link: self.in_link,
            in_cite: self.in_cite,
            plain_fragment_ok: true,
        };
        if let Some(next_i) = weavon_html_core::render_simple_para_fast(&mut self.out, inlines, cfg)
        {
            self.inlines_from(inlines, next_i, para_depth)?;
            self.out.text_sized("</p>", 4);
        }
        Ok(())
    }

    pub(super) fn render_flat_sections(&mut self, blocks: &[Block], depth: usize) -> Result<()> {
        let base_depth = self.enter(depth)?;
        let mut open_levels = [0i64; 8];
        let mut open_len = 0usize;
        let fast_ok =
            !self.obfuscating && !self.plain_paragraphs && base_depth + 10 < self.max_depth;
        for (index, block) in blocks.iter().enumerate() {
            if index > 0 {
                self.out.newline();
            }
            if let Block::Header(b) = block {
                let (level, attr, inlines) = &**b;
                while open_len > 0 && open_levels.copy_at(open_len - 1) >= *level {
                    open_len -= 1;
                }
                let heading_depth = base_depth + open_len;
                if fast_ok && heading_depth + 2 < self.max_depth {
                    self.render_flat_header_fast(*level, attr.id.as_str(), inlines, heading_depth)?;
                } else {
                    let tag = heading_tag(*level).unwrap_or("h1");
                    if attr.id.is_empty() {
                        self.open_empty(tag);
                    } else {
                        self.open_str(tag, &[("id", attr.id.as_str())]);
                    }
                    self.inlines(inlines, heading_depth)?;
                    self.close(tag);
                }
                let _ = self.enter(heading_depth)?;
                if open_len < open_levels.len() {
                    open_levels[open_len] = *level;
                    open_len += 1;
                }
            } else if fast_ok
                && let Block::Para(inlines) = block
                && base_depth + open_len + 3 < self.max_depth
            {
                self.render_flat_para_fast(inlines, base_depth + open_len + 1)?;
            } else if fast_ok
                && let Block::BlockQuote(inner) = block
                && let [Block::Para(inlines)] = inner.as_slice()
                && inlines
                    .first()
                    .is_some_and(|x| matches!(x, Inline::Str(s) if !s.is_empty()))
                && base_depth + open_len + 5 < self.max_depth
            {
                self.out.text_sized("<blockquote>", 12);
                self.out.newline();
                self.render_flat_para_fast(inlines, base_depth + open_len + 2)?;
                self.out.newline();
                self.out.text_sized("</blockquote>", 13);
            } else {
                self.block_with(block, base_depth + open_len, Vec::new())?;
            }
        }
        Ok(())
    }
}
