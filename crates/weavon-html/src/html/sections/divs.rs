use super::*;

/// Returns `true` when a block is a div with the class `section` first, or a
/// div that holds one at any depth. The walk uses a stack, so it does not recurse.
pub(in super::super) fn holds_a_section_div(blocks: &[Block]) -> bool {
    let mut stack: Vec<&Block> = blocks.iter().collect();
    while let Some(block) = stack.pop() {
        if let Block::Div(b) = block {
            let (attr, content) = &**b;
            if attr.classes.first().is_some_and(|c| c == "section") {
                return true;
            }
            stack.extend(content.iter());
        }
    }
    false
}

/// The part that a div plays on the section path.
pub(in super::super) enum DivPart<'a> {
    /// A `div` (or a `section` element for the class `section` in HTML5)
    /// whose blocks group their own sections.
    Block,
    /// The div adds nothing to its first heading but an identifier, so the
    /// heading starts its own section with these attributes.
    Heading(LeadingHeading<'a>),
    /// The div is the section element of its first heading.
    Section(SectionAttr, LeadingHeading<'a>),
}

/// Decides the part of a div on the section path. `tools/sections.py`
/// records the oracle matrix of this decision in `sections.jsonl`, and the
/// test `the_section_matrix_replays_with_no_difference` replays it.
/// With numbered sections, the generated number replaces the `number` pairs of the div.
pub(in super::super) fn div_part<'a>(
    writer: &Html<'_>,
    div: &Attr,
    content: &'a [Block],
) -> DivPart<'a> {
    let numbered = writer.options.number_sections;
    if never_a_section(div) {
        return DivPart::Block;
    }
    let Some((Block::Header(b), rest)) = content.split_first() else {
        return DivPart::Block;
    };
    let (level, header, inlines) = &**b;
    if writer.holds_a_second_section(*level, rest) {
        return DivPart::Block;
    }
    let level = *level;
    let classes: Vec<&Text> = div.classes.iter().filter(|c| *c != "section").collect();
    // The section takes the classes of the heading and then of the div, each name once.
    let merged_classes: Vec<Text> = unique_classes(
        &header
            .classes
            .iter()
            .chain(classes.iter().copied())
            .cloned()
            .collect::<Vec<_>>(),
    );
    let header_keys: HashSet<&str> = header.attributes.iter().map(|(k, _)| k.as_str()).collect();
    // Each key keeps its last pair, at the place of that pair.
    let mut seen = HashSet::new();
    let mut div_pairs: Vec<(Text, Text)> = div
        .attributes
        .iter()
        .rev()
        .filter(|(key, _)| !(numbered && key == "number" && !header.has_class("unnumbered")))
        .filter(|(key, _)| !header_keys.contains(key.as_str()) && seen.insert(key.as_str()))
        .cloned()
        .collect();
    div_pairs.reverse();
    let same_id = div.id.is_empty() || header.id.is_empty() || div.id == header.id;
    if same_id
        && div_pairs.is_empty()
        && !header.has_class("section")
        && merged_classes == header.classes
    {
        let mut attr = header.clone();
        if attr.id.is_empty() {
            attr.id.clone_from(&div.id);
        }
        return DivPart::Heading(LeadingHeading {
            level,
            attr,
            inlines,
            rest,
        });
    }
    // A heading with the identifier of the div gives it to the section only.
    let (section_id, header_id) = if div.id.is_empty() || div.id == header.id {
        (header.id.clone(), Text::default())
    } else {
        (div.id.clone(), header.id.clone())
    };
    // The class `section` of the heading does not go to the section.
    let section_classes = header
        .classes
        .iter()
        .filter(|c| *c != "section")
        .chain(classes.iter().copied())
        .cloned()
        .collect();
    // The keys `role` and `epub:type` go to the section only.
    let heading_pairs = header
        .attributes
        .iter()
        .filter(|(key, value)| !is_section_key(key, value))
        .cloned()
        .collect();
    DivPart::Section(
        SectionAttr {
            id: section_id,
            classes: section_classes,
            div_pairs,
            heading_pairs: header.attributes.clone(),
        },
        LeadingHeading {
            level,
            attr: Attr::new(header_id, header.classes.clone(), heading_pairs),
            inlines,
            rest,
        },
    )
}

impl Html<'_> {
    /// Renders a div that is the section element of its first heading.
    pub(super) fn div_section(
        &mut self,
        section: &SectionAttr,
        heading: &LeadingHeading<'_>,
        depth: usize,
        extra: &[(String, String)],
    ) -> Result<()> {
        let &LeadingHeading {
            level,
            attr: ref header,
            inlines,
            rest,
        } = heading;
        let number = self.next_section_number(level, header)?;
        let id = if section.id.is_empty() {
            &header.id
        } else {
            &section.id
        };
        self.open_toc_entry(level, id, &header.classes, number.as_ref(), inlines)?;
        if let Some(slides) = self.slides.filter(|slides| level <= slides.level) {
            let slide = LooseSection {
                level,
                heading: header,
                inlines,
                rest,
                rest_spans: None,
            };
            let attrs = self.div_section_attrs(section, level, number.as_ref(), extra);
            return self.slide_section(slides, &slide, &attrs, number.as_ref(), depth);
        }
        let name = if self.html5() { "section" } else { "div" };
        // Pandoc computes the attributes of the section after its content.
        let (attrs, later) =
            self.warn_later(|w| w.div_section_attrs(section, level, number.as_ref(), extra));
        self.open(name, &attrs);
        self.out.newline();
        self.header(level, header, Attrs::new(), number.as_ref(), inlines, depth)?;
        self.flush_after_block(false, &[])?;
        self.stream_section_children(rest, |w| w.section_children(rest, None, depth, &[]))?;
        self.toc_open.pop();
        self.flush_leaf_section_notes(rest, &[])?;
        self.out.newline();
        self.close(name);
        self.report_later(later);
        Ok(())
    }

    fn div_section_attrs(
        &self,
        section: &SectionAttr,
        level: i64,
        number: Option<&SectionNumber>,
        extra: &[(String, String)],
    ) -> Attrs {
        let classes = self.section_classes(level, &section.classes, &[]);
        let own = Attr::new(section.id.clone(), classes, section.div_pairs.clone());
        let mut attrs = self.numbered_attrs(&own, None);
        if let Some(added) = number.and_then(|n| n.added.as_ref()) {
            attrs.push((self.number_key().to_owned(), added.clone()));
        }
        attrs.extend(self.key_values(&section.heading_pairs));
        attrs.extend(extra.iter().cloned());
        attrs
    }
}
