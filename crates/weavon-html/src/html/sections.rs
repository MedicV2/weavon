use super::*;

mod divs;
mod flat;
mod numbering;

pub(super) use divs::{DivPart, div_part, holds_a_section_div};
pub(super) use numbering::{SectionCounters, SectionNumber};

fn heading_tag(level: i64) -> Option<&'static str> {
    Some(match level {
        1 => "h1",
        2 => "h2",
        3 => "h3",
        4 => "h4",
        5 => "h5",
        6 => "h6",
        _ => return None,
    })
}

impl Html<'_> {
    /// Returns the level of the heading at the start of a block: a heading, or a
    /// div whose first block is such a block. Such a block closes the sections
    /// of its level and higher levels. The loop does not recurse, and each div
    /// is walked once in a conversion.
    #[inline]
    fn leading_heading_level(&self, block: &Block) -> Option<i64> {
        match block {
            Block::Header(b) => return Some(b.0),
            Block::Div(_) => {}
            _ => return None,
        }
        let mut known = self.leading_levels.write_ref();
        let mut walked: Vec<*const Block> = Vec::new();
        let mut current = block;
        let level = loop {
            match current {
                Block::Header(b) => {
                    let (level, ..) = &**b;
                    break Some(*level);
                }
                Block::Div(b) => {
                    let (_, content) = &**b;
                    let key: *const Block = current;
                    if let Some(&level) = known.get(&key) {
                        break level;
                    }
                    walked.push(key);
                    #[cfg(test)]
                    crate::table::steps::add(1);
                    match content.first() {
                        Some(first) => current = first,
                        None => break None,
                    }
                }
                _ => break None,
            }
        };
        for key in walked {
            known.insert(key, level);
        }
        level
    }

    /// Returns the level of a block that starts a section: a heading, or a div
    /// whose first block is a heading and that has no other heading of that level
    /// or a lower level.
    pub(super) fn section_level(&self, block: &Block) -> Option<i64> {
        match block {
            Block::Header(b) => {
                let (level, ..) = &**b;
                Some(*level)
            }
            Block::Div(b) => {
                let (_, content) = &**b;
                match content.split_first() {
                    Some((Block::Header(b), rest)) if !self.holds_a_second_section(b.0, rest) => {
                        let (level, ..) = &**b;
                        Some(*level)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Returns `true` when a block after the first heading of a div starts a
    /// section of the same level or a lower level.
    fn holds_a_second_section(&self, level: i64, rest: &[Block]) -> bool {
        rest.iter()
            .any(|b| self.leading_heading_level(b).is_some_and(|l| l <= level))
    }

    /// Returns, for each block that starts a section, the number of blocks of
    /// its section: up to the next block with a heading at its start of the
    /// same level or a lower level, or to the end of the list. A span does
    /// not change when the list is a part of a larger list, so the children
    /// of a section reuse the spans of their parent. One pass with a stack
    /// keeps the time linear.
    pub(super) fn section_spans<B: Borrow<Block>>(&self, blocks: &[B]) -> Vec<usize> {
        let mut ends = vec![blocks.len(); blocks.len()];
        // The open sections, from the outermost to the innermost.
        let mut open: Vec<(usize, i64)> = Vec::new();
        for (index, block) in blocks.iter().enumerate() {
            #[cfg(test)]
            crate::table::steps::add(1);
            let Some(level) = self.leading_heading_level(block.borrow()) else {
                continue;
            };
            while let Some(&(start, open_level)) = open.last() {
                if open_level < level {
                    break;
                }
                if let Some(end) = ends.get_mut(start) {
                    *end = index;
                }
                open.pop();
            }
            open.push((index, level));
        }
        for (index, end) in ends.iter_mut().enumerate() {
            *end = end.saturating_sub(index);
        }
        ends
    }

    /// Returns the number of units of `section_units` in a list of blocks:
    /// each heading with the blocks of its section counts as one.
    pub(super) fn section_unit_count(&self, blocks: &[Block]) -> usize {
        let spans = self.section_spans(blocks);
        let mut count = 0;
        let mut index = 0;
        while let Some(block) = blocks.get(index) {
            count += 1;
            index += match block {
                Block::Header(..) => spans.get(index).copied().unwrap_or(1).max(1),
                _ => 1,
            };
        }
        count
    }

    /// Writes blocks and groups each heading with the blocks after it into a section.
    /// Each nested section and each nested div of this path counts as one depth level.
    pub(crate) fn section_blocks(&mut self, blocks: &[Block], depth: usize) -> Result<()> {
        if self.can_render_flat_sections(blocks) {
            return self.render_flat_sections(blocks, depth);
        }
        self.section_units(blocks, None, depth, "\n", &[])
    }

    /// As `section_blocks`, with `separator` between the units: a block, or a
    /// section. `extra` are attributes after the own attributes of each unit
    /// (the attributes of a wrapper div). `spans` are the section spans of
    /// `blocks` when the caller has them.
    pub(super) fn section_units<B: Borrow<Block>>(
        &mut self,
        blocks: &[B],
        spans: Option<&[usize]>,
        depth: usize,
        separator: &str,
        extra: &[(String, String)],
    ) -> Result<()> {
        let depth = self.enter(depth)?;
        let computed;
        let spans = match spans {
            Some(spans) => spans,
            None => {
                computed = self.section_spans(blocks);
                &computed
            }
        };
        let mut first = true;
        let mut index = 0usize;
        while index < blocks.len() {
            if index.is_multiple_of(128) {
                self.check_deadline()?;
            }
            let Some(unit) = self.section_unit(blocks, spans, index) else {
                index += 1;
                continue;
            };
            match (first, separator) {
                (true, _) => {}
                (false, "\n") => self.out.newline(),
                (false, separator) => self.out.text(separator),
            }
            first = false;
            let is_section = unit.is_section();
            let next = index + unit.block_count();
            self.with_level(!is_section, |w| w.unit_at_level(unit, depth, extra))?;
            self.flush_after_block(is_section, extra)?;
            index = next;
        }
        Ok(())
    }

    pub(super) fn section_unit<'a, B: Borrow<Block>>(
        &mut self,
        blocks: &'a [B],
        spans: &'a [usize],
        index: usize,
    ) -> Option<Unit<'a, B>> {
        let block = blocks.get(index).map(Borrow::borrow)?;
        let unit = match block {
            Block::Header(b) => {
                let (level, attr, inlines) = &**b;
                let span = spans.get(index).copied().unwrap_or_default();
                let next = (index + span).clamp(index + 1, blocks.len());
                let section = LooseSection {
                    level: *level,
                    heading: attr,
                    inlines,
                    rest: blocks.get(index + 1..next).unwrap_or_default(),
                    rest_spans: spans.get(index + 1..next),
                };
                Unit::Heading(section)
            }
            Block::Div(b) => {
                let (attr, content) = &**b;
                match div_part(self, attr, content) {
                    DivPart::Block if self.hide_slide_notes(attr) => return None,
                    part => Unit::Div {
                        attr,
                        content,
                        part,
                    },
                }
            }
            other if self.block_present(other) => Unit::Block(other),
            other => {
                self.report_skipped_block(other);
                return None;
            }
        };
        Some(unit)
    }

    pub(super) fn unit_at_level<B: Borrow<Block>>(
        &mut self,
        unit: Unit<'_, B>,
        depth: usize,
        extra: &[(String, String)],
    ) -> Result<()> {
        match unit {
            Unit::Heading(section) => self.header_section(&section, depth, extra),
            Unit::Div {
                attr,
                content,
                part: DivPart::Block,
            } => self.div(attr, content, depth, true, extra.to_vec()),
            Unit::Div {
                part: DivPart::Heading(heading),
                ..
            } => {
                let section = LooseSection {
                    level: heading.level,
                    heading: &heading.attr,
                    inlines: heading.inlines,
                    rest: heading.rest,
                    rest_spans: None,
                };
                self.header_section(&section, depth, extra)
            }
            Unit::Div {
                part: DivPart::Section(own, heading),
                ..
            } => self.div_section(&own, &heading, depth, extra),
            Unit::Block(block) => {
                let depth = self.enter(depth)?;
                self.block_at_level(block, depth, extra.to_vec())
            }
        }
    }

    /// Writes a heading and the blocks of its section. Without a section
    /// element, `extra` goes to the heading and to each unit of the section.
    fn header_section<B: Borrow<Block>>(
        &mut self,
        section: &LooseSection<'_, B>,
        depth: usize,
        extra: &[(String, String)],
    ) -> Result<()> {
        let &LooseSection {
            level,
            heading: attr,
            inlines,
            rest: children_blocks,
            rest_spans,
        } = section;
        let number = self.next_section_number(level, attr)?;
        self.open_toc_entry(level, &attr.id, &attr.classes, number.as_ref(), inlines)?;
        let moves = attr
            .attributes
            .iter()
            .any(|(key, value)| is_section_key(key, value));
        if self.slides.is_none()
            && !self.section_divs()
            && !moves
            && extra.is_empty()
            && attr.classes.is_empty()
            && attr.attributes.is_empty()
            && number.is_none()
            && self.html5()
            && !self.epub()
            && self.options.identifier_prefix.is_empty()
            && let Some(tag) = heading_tag(level)
        {
            if attr.id.is_empty() {
                self.open_empty(tag);
            } else {
                self.open_str(tag, &[("id", attr.id.as_str())]);
            }
            self.inlines(inlines, depth)?;
            self.close(tag);
            self.flush_heading_notes(&attr.id, &[])?;
            self.stream_section_children(children_blocks, |w| {
                w.section_children(children_blocks, rest_spans, depth, extra)
            })?;
            self.toc_open.pop();
            return self.flush_leaf_section_notes(children_blocks, &[]);
        }
        // Pandoc moves the keys `role` and `epub:type` from a heading to its
        // section, and then writes the section element also without
        // `--section-divs`.
        let header_pairs: Vec<(Text, Text)> = attr
            .attributes
            .iter()
            .filter(|(key, value)| !is_section_key(key, value))
            .cloned()
            .collect();
        let header_attr = Attr::new("", attr.classes.clone(), header_pairs);
        if let Some(slides) = self.slides.filter(|slides| level <= slides.level) {
            let section_attr = Attr::new(
                attr.id.clone(),
                self.section_classes(level, &attr.classes, &[]),
                Vec::new(),
            );
            let mut attrs = self.numbered_attrs(
                &section_attr,
                number.as_ref().and_then(|n| n.added.as_deref()),
            );
            attrs.extend(self.key_values(&attr.attributes));
            attrs.extend(extra.iter().cloned());
            let slide = LooseSection {
                heading: &header_attr,
                ..*section
            };
            return self.slide_section(slides, &slide, &attrs, number.as_ref(), depth);
        }
        if self.section_divs() || moves {
            let section_attr = Attr::new(
                attr.id.clone(),
                self.section_classes(level, &attr.classes, &[]),
                attr.attributes.clone(),
            );
            let name = if self.html5() { "section" } else { "div" };
            let added = number.as_ref().and_then(|n| n.added.as_deref());
            // Pandoc computes the attributes of the section after its content.
            let (mut attrs, later) = self.warn_later(|w| w.numbered_attrs(&section_attr, added));
            attrs.extend(extra.iter().cloned());
            self.open(name, &attrs);
            self.out.newline();
            self.header(
                level,
                &header_attr,
                Attrs::new(),
                number.as_ref(),
                inlines,
                depth,
            )?;
            self.flush_after_block(false, &[])?;
            self.stream_section_children(children_blocks, |w| {
                w.section_children(children_blocks, rest_spans, depth, &[])
            })?;
            self.toc_open.pop();
            self.flush_leaf_section_notes(children_blocks, &[])?;
            self.out.newline();
            self.close(name);
            self.report_later(later);
            return Ok(());
        }
        let mut trailing = self.attrs(&Attr::new(attr.id.clone(), Vec::new(), Vec::new()));
        trailing.extend(extra.iter().cloned());
        self.header(
            level,
            &header_attr,
            trailing,
            number.as_ref(),
            inlines,
            depth,
        )?;
        self.flush_heading_notes(&attr.id, extra)?;
        self.stream_section_children(children_blocks, |w| {
            w.section_children(children_blocks, rest_spans, depth, extra)
        })?;
        self.toc_open.pop();
        self.flush_leaf_section_notes(children_blocks, extra)
    }

    pub(super) fn has_section_blocks<B: Borrow<Block>>(&self, blocks: &[B]) -> bool {
        if self.slides.is_some() {
            blocks.iter().any(|block| !slides::is_pause(block.borrow()))
        } else {
            !blocks.is_empty()
        }
    }

    /// Streams section children directly into the active sink, deferring the
    /// leading line break until content arrives so nested sections stay O(N).
    /// A block that produces no HTML still ends the heading line.
    pub(super) fn stream_section_children<B: Borrow<Block>>(
        &mut self,
        blocks: &[B],
        write: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let deferred = self.out.defer_cr();
        let result = write(self);
        let wrote = self.out.end_deferred_cr(deferred);
        result?;
        if !wrote && self.has_section_blocks(blocks) {
            self.out.newline();
        }
        Ok(())
    }

    /// Streams `write` directly into the active sink, emitting `cr` before its
    /// first non-empty event without recording a tape.
    pub(super) fn stream_then_lines(
        &mut self,
        write: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let deferred = self.out.defer_cr();
        let result = write(self);
        let _ = self.out.end_deferred_cr(deferred);
        result
    }

    /// Writes the children on a new line. A block that gives no HTML still
    /// ends the heading line. Slide pauses do not count as blocks.
    pub(super) fn then_section_children<B: Borrow<Block>>(&mut self, children: Tape, blocks: &[B]) {
        if children.is_empty() && self.has_section_blocks(blocks) {
            self.out.newline();
            self.out.recycle(children);
        } else {
            then_lines(&mut self.out, children);
        }
    }

    /// Records a section heading for the table of contents. The caller pops
    /// `toc_open` after the children of the section. `classes` are the
    /// classes of the heading: a class of a div does not remove its heading.
    /// The entry keeps a copy of the inlines without links and notes, made
    /// within the depth limit.
    #[inline(never)]
    fn open_toc_entry(
        &mut self,
        level: i64,
        id: &str,
        classes: &[Text],
        number: Option<&SectionNumber>,
        inlines: &[Inline],
    ) -> Result<()> {
        if self.epub()
            || (self.slides.is_some() && slides::untitled(inlines))
            || self.toc_hidden
            || !(self.options.table_of_contents && self.options.template.is_some())
        {
            self.toc_open.push(usize::MAX);
            return Ok(());
        }
        let inlines = without_links_and_notes(inlines, self.max_depth)?;
        self.toc_open.push(self.toc_entries.len());
        self.toc_entries.push(TocEntry {
            level,
            id: id.to_owned(),
            number: number.map(|n| n.shown.clone()),
            unlisted: classes.iter().any(|c| c == "unlisted"),
            inlines,
            parent: self
                .toc_open
                .iter()
                .rev()
                .nth(1)
                .copied()
                .filter(|p| self.slides.is_none() || *p != usize::MAX),
        });
        Ok(())
    }

    #[inline(never)]
    fn section_classes(&self, level: i64, header: &[Text], div: &[Text]) -> Vec<Text> {
        let mut classes = Vec::new();
        let slide = self.slides.filter(|slides| level <= slides.level);
        if let Some(slides) = slide {
            if level < slides.level {
                classes.push(weavon_core::shared::text_from("title-slide"));
            }
            classes.push(weavon_core::shared::text_from("slide"));
        }
        if self.section_divs() || slide.is_some() {
            if !self.html5() {
                classes.push(weavon_core::shared::text_from("section"));
            }
            classes.push(weavon_ast::join_text!("level", level).into());
        }
        classes.extend(header.iter().cloned());
        classes.extend(div.iter().cloned());
        classes
    }

    /// Returns the element and the attributes of a heading. HTML5 writes an
    /// added section number before the pairs.
    #[inline(never)]
    fn header_attrs(&self, level: i64, attr: &Attr, added: Option<&str>) -> (&'static str, Attrs) {
        let mut attrs = Attrs::new();
        let mut classes = if attr.classes.is_empty() {
            Vec::new()
        } else {
            unique_classes(&attr.classes)
        };
        let name = match heading_tag(level) {
            Some(tag) => tag,
            None if level >= 7 => {
                classes.insert(0, "heading".into_text());
                "p"
            }
            None => "p",
        };
        if !attr.id.is_empty() {
            attrs.push(("id".into(), self.prefixed(&attr.id)));
        }
        if !classes.is_empty() {
            attrs.push(("class".into(), classes.join(" ")));
        }
        if self.html5() {
            if let Some(number) = added {
                attrs.push(("data-number".into(), number.to_owned()));
            }
            if !attr.attributes.is_empty() {
                attrs.extend(self.key_values(&attr.attributes));
            }
        } else if !attr.attributes.is_empty() {
            let known: Vec<(Text, Text)> = attr
                .attributes
                .iter()
                .filter(|(key, _)| html4_keeps_heading_attribute(key.as_str()))
                .cloned()
                .collect();
            attrs.extend(self.key_values(&known));
        }
        (name, attrs)
    }

    /// Writes a heading. `trailing` are attributes after its own attributes.
    pub(super) fn header(
        &mut self,
        level: i64,
        attr: &Attr,
        trailing: Attrs,
        number: Option<&SectionNumber>,
        inlines: &[Inline],
        depth: usize,
    ) -> Result<()> {
        if trailing.is_empty()
            && number.is_none()
            && attr.classes.is_empty()
            && attr.attributes.is_empty()
            && self.html5()
            && !self.epub()
            && self.options.identifier_prefix.is_empty()
            && let Some(tag) = heading_tag(level)
        {
            if attr.id.is_empty() {
                self.open_empty(tag);
            } else {
                self.open_str(tag, &[("id", attr.id.as_str())]);
            }
            self.inlines(inlines, depth)?;
            self.close(tag);
            return Ok(());
        }
        let added = number.and_then(|n| n.added.as_deref());
        // Pandoc renders the text before the attributes, and so warns for it first.
        let ((name, mut attrs), later) = self.warn_later(|w| w.header_attrs(level, attr, added));
        attrs.extend(trailing);
        self.inline_element(name, &attrs, |w| match number {
            Some(number) => w.number_and_inlines(&number.shown, inlines, depth),
            None => w.inlines(inlines, depth),
        })?;
        self.report_later(later);
        Ok(())
    }

    /// Renders a div whose first class is `section` and whose first block is
    /// a heading, outside the section path. The div is the section of the
    /// heading: the first `section` class goes away, and the other names keep
    /// no special rule. Pandoc writes no element when the div adds nothing to
    /// the heading but an identifier; the identifier then follows the
    /// attributes of the heading.
    pub(super) fn loose_section(
        &mut self,
        div: &Attr,
        section: &LooseSection<'_>,
        depth: usize,
        extra: Attrs,
    ) -> Result<()> {
        let &LooseSection {
            level,
            heading,
            inlines,
            rest,
            rest_spans: _,
        } = section;
        let div_classes = div.classes.get(1..).unwrap_or_default();
        let classes = unique_classes(&self.section_classes(level, &[], div_classes));
        let number = self.loose_number(heading);
        let collapses = !self.section_divs()
            && (heading.id.is_empty() || div.id.is_empty() || heading.id == div.id)
            && heading.classes == div_classes
            && heading.attributes == div.attributes;
        // Without an element, `extra` goes to each block of the section.
        let mut trailing = Attrs::new();
        let mut inner_extra = Attrs::new();
        if collapses {
            let classes = list_difference(&classes, &heading.classes);
            let pairs = list_difference(&div.attributes, &heading.attributes);
            trailing = self.attrs(&Attr::new(div.id.clone(), classes, pairs));
            trailing.extend(extra.iter().cloned());
            inner_extra.clone_from(&extra);
        }
        let name = if self.html5() { "section" } else { "div" };
        let mut later = Vec::new();
        if !collapses {
            // Pandoc computes the attributes of the section after its content.
            let (mut attrs, warnings) = self.warn_later(|w| {
                w.attrs(&Attr::new(div.id.clone(), classes, div.attributes.clone()))
            });
            later = warnings;
            attrs.extend(extra);
            self.open(name, &attrs);
            self.out.newline();
        }
        self.header(
            level,
            heading,
            trailing.clone(),
            number.as_ref(),
            inlines,
            depth,
        )?;
        self.flush_after_block(false, &trailing)?;
        if collapses {
            if self.has_section_blocks(rest) {
                self.out.newline();
                if self.slides.is_some() && rest.iter().any(slides::is_pause) {
                    self.block_content(rest, depth, "\n", &inner_extra)?;
                } else {
                    self.lines(rest, depth, "\n", &inner_extra)?;
                }
                self.flush_loose_section_notes(rest, &inner_extra)?;
            } else if rest.is_empty() {
                self.flush_loose_section_notes(rest, &inner_extra)?;
            } else {
                let inner = self.record(|w| {
                    if w.slides.is_some() && rest.iter().any(slides::is_pause) {
                        w.block_content(rest, depth, "\n", &inner_extra)?;
                    } else {
                        w.lines(rest, depth, "\n", &inner_extra)?;
                    }
                    w.flush_loose_section_notes(rest, &inner_extra)
                })?;
                self.out.recycle(inner);
            }
            return Ok(());
        }
        self.stream_section_children(rest, |w| {
            if w.slides.is_some() && rest.iter().any(slides::is_pause) {
                w.block_content(rest, depth, "\n", &inner_extra)?;
            } else {
                w.lines(rest, depth, "\n", &inner_extra)?;
            }
            w.flush_loose_section_notes(rest, &inner_extra)
        })?;
        self.out.newline();
        self.close(name);
        self.report_later(later);
        Ok(())
    }
}

/// Returns the items of `items` without the first occurrence of each item of
/// `remove` (Haskell `\\`). A count map keeps the time linear.
fn list_difference<T: Clone + Eq + std::hash::Hash>(items: &[T], remove: &[T]) -> Vec<T> {
    let mut counts: HashMap<&T, usize> = HashMap::new();
    for item in remove {
        *counts.entry(item).or_default() += 1;
    }
    items
        .iter()
        .filter(|item| match counts.get_mut(item) {
            Some(count) if *count > 0 => {
                *count -= 1;
                false
            }
            _ => true,
        })
        .cloned()
        .collect()
}

/// Returns `true` for a heading attribute that Pandoc moves to the section.
/// `tools/attributes.py` found these keys with the oracle.
/// A `role` with a value that a heading permits stays on the heading.
fn is_section_key(key: &str, value: &str) -> bool {
    moves_to_section(key) && !(key == "role" && HEADING_ROLES.contains(&value))
}

/// The roles that stay on a heading, from the oracle probe of `tools/sections.py`.
const HEADING_ROLES: &[&str] = &[
    "button",
    "heading",
    "menuitem",
    "none",
    "presentation",
    "tab",
    "treeitem",
];

/// The first heading of a div on the section path, with the attributes that
/// the writer gives to the heading element.
pub(super) struct LeadingHeading<'a> {
    level: i64,
    attr: Attr,
    inlines: &'a [Inline],
    /// The blocks of the div after the heading.
    rest: &'a [Block],
}

pub(super) enum Unit<'a, B> {
    Heading(LooseSection<'a, B>),
    Div {
        attr: &'a Attr,
        content: &'a [Block],
        part: DivPart<'a>,
    },
    Block(&'a Block),
}

impl<B> Unit<'_, B> {
    fn is_section(&self) -> bool {
        match self {
            Unit::Div {
                attr,
                part: DivPart::Block,
                ..
            } => attr.has_class("section"),
            Unit::Heading(_) | Unit::Div { .. } => true,
            Unit::Block(_) => false,
        }
    }

    fn block_count(&self) -> usize {
        match self {
            Unit::Heading(section) => 1 + section.rest.len(),
            Unit::Div { .. } | Unit::Block(_) => 1,
        }
    }
}

/// A div with the class `section` first and a heading first, outside the section path.
pub(super) struct LooseSection<'a, B = Block> {
    pub(super) level: i64,
    pub(super) heading: &'a Attr,
    pub(super) inlines: &'a [Inline],
    /// The blocks of the div after the heading.
    pub(super) rest: &'a [B],
    /// The section spans of `rest`, when the caller has them.
    pub(super) rest_spans: Option<&'a [usize]>,
}

/// The attributes of the section element of a div. Pandoc writes the
/// section number between the two lists of pairs.
pub(super) struct SectionAttr {
    id: Text,
    classes: Vec<Text>,
    /// The pairs of the div whose key is not on the heading; a repeated key
    /// keeps its last pair, at the place of that pair.
    div_pairs: Vec<(Text, Text)>,
    /// The pairs of the heading, also `role` and `epub:type`.
    heading_pairs: Vec<(Text, Text)>,
}

#[cfg(test)]
mod tests {
    use weavon_ast::{Attr, Block, Inline, Meta, Pandoc};
    use weavon_core::{Context, Output, WriterOptions};

    fn render_html5(doc: &Pandoc, options: &WriterOptions) -> String {
        let writer = crate::writer("html5").expect("html5 writer");
        let mut ctx = Context::pure();
        match writer.write(doc, options, &mut ctx).expect("write html5") {
            Output::Text(text) => text.into_string(),
            other => panic!("expected text output, got {other:?}"),
        }
    }

    #[test]
    fn deeply_nested_html_sections_stream_without_recording_tapes() {
        const DEPTH: usize = 64;

        // 64 nested `<div class="section">` sections with increasing heading levels.
        let mut inner = vec![Block::Para(vec![Inline::Str("leaf".into())])];
        for level in (1..=DEPTH).rev() {
            let mut children = Vec::with_capacity(1 + inner.len());
            children.push(Block::header(
                level as i64,
                Attr::new(format!("s{level}"), Vec::new(), Vec::new()),
                vec![Inline::Str(format!("H{level}").into())],
            ));
            children.extend(inner);
            inner = vec![Block::div(
                Attr::new(format!("d{level}"), vec!["section".into()], Vec::new()),
                children,
            )];
        }

        let doc = Pandoc {
            meta: Meta::default(),
            blocks: inner,
        };
        let mut options = WriterOptions::default();
        options.section_divs = true;

        let _ = crate::html::take_record_calls();
        let html = render_html5(&doc, &options);
        let recordings = crate::html::take_record_calls();

        assert_eq!(
            recordings, 0,
            "nested HTML sections should stream directly without tape recording"
        );
        assert_eq!(html.matches("<section ").count(), DEPTH);
        assert_eq!(html.matches("</section>").count(), DEPTH);
        assert!(html.contains("<p id=\"s64\" class=\"heading\">H64</p>\n<p>leaf</p>\n</section>"));

        // Also test 64 nested heading levels (`1..=64`) with `--section-divs` enabled.
        let heading_blocks: Vec<Block> = (1..=DEPTH as i64)
            .map(|level| {
                Block::header(
                    level,
                    Attr::new(format!("h{level}"), Vec::new(), Vec::new()),
                    vec![Inline::Str(format!("L{level}").into())],
                )
            })
            .chain(std::iter::once(Block::Para(vec![Inline::Str(
                "body".into(),
            )])))
            .collect();
        let heading_doc = Pandoc {
            meta: Meta::default(),
            blocks: heading_blocks,
        };
        let _ = crate::html::take_record_calls();
        let heading_html = render_html5(&heading_doc, &options);
        let heading_recordings = crate::html::take_record_calls();

        assert_eq!(heading_recordings, 0);
        assert_eq!(heading_html.matches("<section ").count(), DEPTH);
        assert_eq!(heading_html.matches("</section>").count(), DEPTH);
        assert!(heading_html.contains("<p class=\"heading\">L64</p>\n<p>body</p>\n</section>"));
    }
}
