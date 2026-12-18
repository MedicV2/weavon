use super::*;

/// The number of a section heading. Pandoc keeps an own `number` pair of
/// the heading: it shows that value and adds no generated number.
pub(in super::super) struct SectionNumber {
    pub(in super::super) shown: String,
    /// The generated number, written as an attribute before the pairs.
    pub(in super::super) added: Option<String>,
}

pub(in super::super) struct SectionCounters {
    set: Vec<(usize, i64)>,
    output_left: usize,
}

impl SectionCounters {
    pub(in super::super) fn new(offsets: &[i64], output_left: usize) -> Self {
        let set = offsets
            .iter()
            .enumerate()
            .map(|(index, offset)| (index + 1, *offset))
            .collect();
        Self { set, output_left }
    }

    fn count(&mut self, level: usize) {
        let kept = self.set.partition_point(|(at, _)| *at <= level);
        self.set.truncate(kept);
        match self.set.last_mut() {
            Some((at, value)) if *at == level => *value = value.wrapping_add(1),
            _ => self.set.push((level, 1)),
        }
    }

    fn number(&mut self, level: usize) -> Result<String> {
        let set = &self.set[..self.set.partition_point(|(at, _)| *at <= level)];
        let digits: usize = set
            .iter()
            .map(|(_, value)| value.to_string().len() - 1)
            .sum();
        let length = level
            .saturating_mul(2)
            .saturating_sub(1)
            .saturating_add(digits);
        self.output_left = self
            .output_left
            .checked_sub(length)
            .ok_or_else(|| Error::App("The HTML output exceeds the output limit.".into()))?;
        let mut text = String::with_capacity(length);
        let mut set = set.iter().peekable();
        for at in 1..=level {
            if at > 1 {
                text.push('.');
            }
            match set.next_if(|(set_at, _)| *set_at == at) {
                Some((_, value)) => text.push_str(&value.to_string()),
                None => text.push('0'),
            }
        }
        Ok(text)
    }
}

/// Returns the value of the first `number` pair.
fn own_number(attr: &Attr) -> Option<&Text> {
    attr.attributes
        .iter()
        .find_map(|(key, value)| (key == "number").then_some(value))
}

impl Html<'_> {
    /// Returns the attributes with the added section number before the
    /// pairs: `data-number` in HTML5, `number` in HTML4.
    #[inline(never)]
    pub(super) fn numbered_attrs(&self, attr: &Attr, added: Option<&str>) -> Attrs {
        let mut attrs = self.attrs(&Attr::new(
            attr.id.clone(),
            attr.classes.clone(),
            Vec::new(),
        ));
        if let Some(number) = added {
            attrs.push((self.number_key().to_owned(), number.to_owned()));
        }
        attrs.extend(self.key_values(&attr.attributes));
        attrs
    }

    pub(super) fn number_key(&self) -> &'static str {
        if self.html5() {
            "data-number"
        } else {
            "number"
        }
    }

    /// Counts a section heading and returns its number, when sections are numbered.
    pub(super) fn next_section_number(
        &mut self,
        level: i64,
        attr: &Attr,
    ) -> Result<Option<SectionNumber>> {
        let Some(depth) = self.count_section(level, attr) else {
            return Ok(None);
        };
        if let Some(own) = own_number(attr) {
            return Ok(Some(SectionNumber {
                shown: own.to_string(),
                added: None,
            }));
        }
        let generated = self.section_numbers.number(depth)?;
        Ok(Some(SectionNumber {
            shown: generated.clone(),
            added: Some(generated),
        }))
    }

    /// Returns the number of a heading that is not on the section path:
    /// its own `number` pair, when sections are numbered.
    pub(in super::super) fn loose_number(&self, attr: &Attr) -> Option<SectionNumber> {
        let own = own_number(attr).filter(|n| {
            self.options.number_sections && !n.is_empty() && !attr.has_class("unnumbered")
        })?;
        Some(SectionNumber {
            shown: own.to_string(),
            added: None,
        })
    }

    /// Pandoc counts the levels from the smallest heading level of
    /// the document, and its counters wrap around as 64-bit integers.
    fn count_section(&mut self, level: i64, attr: &Attr) -> Option<usize> {
        if !self.options.number_sections || attr.has_class("unnumbered") {
            return None;
        }
        // With an offset that is not zero, Pandoc counts from level 1 and a
        // heading of level 0 or lower gets an empty number. Without one, it
        // counts from the smallest level of the document.
        let absolute = !self.epub() && self.options.number_offset.iter().any(|offset| *offset != 0);
        let base = if absolute { 1 } else { self.min_level };
        if absolute && level < 1 {
            return Some(0);
        }
        let depth = i128::from(level) - i128::from(base) + 1;
        if depth < 1 {
            return None;
        }
        let depth = usize::try_from(depth).unwrap_or(usize::MAX);
        self.section_numbers.count(depth);
        Some(depth)
    }

    pub(super) fn number_and_inlines(
        &mut self,
        number: &str,
        inlines: &[Inline],
        depth: usize,
    ) -> Result<()> {
        if number.is_empty() {
            return self.inlines(inlines, depth);
        }
        let attrs = [("class".to_owned(), "header-section-number".to_owned())];
        // Pandoc escapes the number as an attribute value (also `"` and `'`),
        // without the presentation selector of U+21A9.
        let text = escape_attribute(number, false);
        self.open("span", &attrs);
        if self.wraps() {
            write_words(&mut self.out, &text);
        } else {
            self.out.text(&text);
        }
        self.close("span");
        if self.wraps() {
            self.out.space();
        } else {
            self.out.text(" ");
        }
        self.inlines(inlines, depth)
    }
}
