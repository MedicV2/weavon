use super::*;

impl Html<'_> {
    pub(crate) fn revealjs(&self) -> bool {
        self.slides
            .is_some_and(|slides| slides.format == SlideFormat::RevealJs)
    }

    pub(super) fn push_incremental(&mut self, flag: bool) {
        self.incremental_flags
            .push(std::mem::replace(&mut self.incremental, flag));
    }

    pub(super) fn pop_incremental(&mut self) {
        if let Some(flag) = self.incremental_flags.pop() {
            self.incremental = flag;
        }
    }

    pub(super) fn revealjs_code_block(&mut self, attr: &Attr, code: &str, extra: &Attrs) {
        let mut attr = attr.clone();
        if let Some(language) = attr.classes.first_mut() {
            *language = weavon_ast::join_text!("language-", language).into();
        }
        if extra.is_empty() {
            self.out.text("<pre>");
        } else {
            // Attributes from an explicit wrapper can wrap.
            self.open("pre", extra);
        }
        self.out.text("<code");
        for (key, value) in self.attrs(&attr) {
            let value = escape_attribute(&value, false);
            self.out
                .text(&weavon_ast::join_text!(" ", key, "=\"", value, "\""));
        }
        self.out.text(">");
        self.out.open_flush();
        self.out.text(&escape_attribute(code, false));
        self.out.close();
        self.out.text("</code></pre>");
    }

    pub(super) fn list_item_class(&self) -> Attrs {
        if self.incremental && self.revealjs() {
            vec![("class".into(), "fragment".into())]
        } else {
            Attrs::new()
        }
    }

    #[inline(never)]
    pub(super) fn slide_section<B: Borrow<Block>>(
        &mut self,
        slides: Slides,
        section: &LooseSection<'_, B>,
        attrs: &Attrs,
        number: Option<&SectionNumber>,
        depth: usize,
    ) -> Result<()> {
        let title = section.level < slides.level;
        let split = if title {
            section
                .rest
                .iter()
                .position(|block| self.section_level(block.borrow()).is_some())
                .unwrap_or(section.rest.len())
        } else {
            section.rest.len()
        };
        let (blocks, descendants) = section.rest.split_at(split);
        let name = if self.html5() { "section" } else { "div" };
        let untitled = slides::untitled(section.inlines);
        let wrap =
            title && self.revealjs() && self.slide_group_depth == 0 && !descendants.is_empty();
        if wrap {
            self.out.text("<section>\n");
        }
        self.open(name, attrs);
        self.out.newline();
        if !untitled {
            let level = if slides.format == SlideFormat::Slidy {
                1
            } else {
                section.level
            };
            self.header(
                level,
                section.heading,
                Attrs::new(),
                number,
                section.inlines,
                depth,
            )?;
        }
        self.flush_after_block(false, &[])?;
        let children = self.record(|w| {
            w.section_content(
                blocks,
                section.rest_spans.and_then(|spans| spans.get(..split)),
                depth,
                "\n",
                &[],
            )
        })?;
        if (untitled && !children.is_empty()) || (title && children.is_empty()) {
            self.out.newline();
            self.emit(children);
        } else {
            self.then_section_children(children, blocks);
        }
        self.flush_leaf_section_notes(section.rest, &[])?;
        self.out.newline();
        self.close(name);
        if title {
            self.slide_group_depth += 1;
            let result = self.stream_then_lines(|w| {
                w.section_units(
                    descendants,
                    section.rest_spans.and_then(|spans| spans.get(split..)),
                    depth,
                    "\n",
                    &[],
                )
            });
            self.slide_group_depth -= 1;
            result?;
            if wrap {
                self.out.text("</section>");
            } else {
                self.out.cr();
            }
        }
        self.toc_open.pop();
        Ok(())
    }

    pub(super) fn section_children<B: Borrow<Block>>(
        &mut self,
        blocks: &[B],
        spans: Option<&[usize]>,
        depth: usize,
        extra: &[(String, String)],
    ) -> Result<()> {
        if self.slides.is_some() {
            self.section_content(blocks, spans, depth, "\n", extra)
        } else {
            self.section_units(blocks, spans, depth, "\n", extra)
        }
    }

    pub(super) fn section_content<B: Borrow<Block>>(
        &mut self,
        blocks: &[B],
        spans: Option<&[usize]>,
        depth: usize,
        separator: &str,
        extra: &[(String, String)],
    ) -> Result<()> {
        let Some(slides) = self.slides else {
            return self.section_units(blocks, spans, depth, separator, extra);
        };
        let computed;
        let spans = match spans {
            Some(spans) => spans,
            None => {
                computed = self.section_spans(blocks);
                &computed
            }
        };
        // A heading owns its following blocks. Its section handles any pauses
        // there, even when there is no section element around those blocks.
        let mut index = 0;
        let mut pauses = std::iter::from_fn(|| {
            while let Some(block) = blocks.get(index).map(Borrow::borrow) {
                let start = index;
                index += if matches!(block, Block::Header(..)) {
                    spans.get(index).copied().unwrap_or(1).max(1)
                } else {
                    1
                };
                if slides::is_pause(block) {
                    return Some(start);
                }
            }
            None
        });
        let Some(first) = pauses.next() else {
            return self.section_units(blocks, Some(spans), depth, separator, extra);
        };
        self.pause_groups(
            blocks,
            (first, pauses),
            depth,
            (separator, slides.format.fragment_class()),
            |writer, group, span, depth| {
                writer.section_units(group, spans.get(span), depth, separator, extra)
            },
        )
    }

    pub(super) fn block_content(
        &mut self,
        blocks: &[Block],
        depth: usize,
        separator: &str,
        extra: &[(String, String)],
    ) -> Result<()> {
        let mut pauses = blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| slides::is_pause(block).then_some(index));
        let Some((slides, first)) = self.slides.zip(pauses.next()) else {
            return self.lines(blocks, depth, separator, extra);
        };
        self.pause_groups(
            blocks,
            (first, pauses),
            depth,
            (separator, slides.format.fragment_class()),
            |writer, group, _, depth| writer.lines(group, depth, separator, extra),
        )
    }

    fn pause_groups<B: Borrow<Block>>(
        &mut self,
        blocks: &[B],
        (first, pauses): (usize, impl Iterator<Item = usize>),
        depth: usize,
        (separator, class): (&str, &str),
        mut render: impl FnMut(&mut Self, &[B], std::ops::Range<usize>, usize) -> Result<()>,
    ) -> Result<()> {
        let mark = self.out.mark();
        render(self, blocks.at(..first), 0..first, depth)?;
        let attrs = [("class".into(), class.into())];
        let mut start = first + 1;
        for end in pauses.chain(std::iter::once(blocks.len())) {
            if let Some(group) = blocks.get(start..end).filter(|group| !group.is_empty()) {
                let inner = self.enter(depth)?;
                let body = self.record(|w| render(w, group, start..end, inner))?;
                if self.out.wrote_since(mark) {
                    self.out.text(separator);
                }
                if separator.is_empty() {
                    self.open("div", &attrs);
                    self.emit(body);
                    self.close("div");
                } else if body.is_empty() {
                    self.out.recycle(body);
                    self.open("div", &attrs);
                    self.out.newline();
                    self.close("div");
                } else {
                    self.block_element_of("div", &attrs, body);
                }
            }
            start = end + 1;
        }
        Ok(())
    }
}
