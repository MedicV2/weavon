use super::*;
use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::text_from;

/// Removes the closing hashes of an ATX heading and the spaces before them.
fn strip_closing_hashes(text: &str) -> &str {
    trim_end_unescaped(trim_end_unescaped(text, &['#']), &SPACE)
}

/// Tells whether `s` is a line of `=` or of `-` with only spaces after it.
pub fn is_setext_underline(s: &str) -> bool {
    let u = s.trim_end_matches(SPACE);
    !u.is_empty() && (u.chars().all(|c| c == '=') || u.chars().all(|c| c == '-'))
}

impl Parser {
    pub fn atx<'a>(&self, s: &'a str) -> Option<(i64, &'a str)> {
        let t = trim_end_unescaped(s, &SPACE);
        let level = t.len() - t.trim_start_matches('#').len();
        if level == 0 || indent(s) > 0 {
            return None;
        }
        let rest = t.get(level..)?;
        if self.ext(Extension::SpaceInAtxHeader) && !rest.is_empty() && !rest.starts_with(' ') {
            return None;
        }
        Some((
            i64::try_from(level).unwrap_or(1),
            rest.trim_start_matches(SPACE),
        ))
    }

    pub fn token_rules(&self, comment_over_blank: bool) -> TokenRules {
        TokenRules::from_extensions(self.exts, comment_over_blank)
    }

    pub fn header(
        &mut self,
        all: &[Ln],
        at: usize,
        fences: &mut FenceMemo,
        out: &mut Vec<Block>,
    ) -> Option<usize> {
        let lines = all.get(at..)?;
        let first = lines.first()?;
        let (level, content, used, atx) = if let Some((level, content)) = self.atx(first.t()) {
            // A block tag in the text makes the line a paragraph.
            if (first.has_lt() || first.has_bslash())
                && (self.cold.inline_block_tag)(self, content).is_some()
            {
                return None;
            }
            // A code span that opens in the heading and closes on a later
            // line of the same block holds those lines too.
            let extra = if first.has_token_start() {
                fences.tokens.reach(all, at, self.token_rules(true)) - at
            } else {
                0
            };
            if extra == 0 {
                (level, Cow::Borrowed(content), 1, true)
            } else {
                let mut text = content.to_string();
                for line in lines.get(1..=extra).unwrap_or(&[]) {
                    text.push('\n');
                    text.push_str(line.t().trim_start_matches(SPACE));
                }
                let trimmed_len = text.trim_end_matches(SPACE).len();
                text.truncate_at(trimmed_len);
                (level, Cow::Owned(text), 1 + extra, true)
            }
        } else {
            if self.no_final_newline && at + 2 == all.len() {
                return None;
            }
            let next = lines.get(1)?;
            let level = match is_setext_underline(next.t()).then(|| next.t().chars().next()) {
                Some(Some('=')) => 1,
                Some(_) => 2,
                None => return None,
            };
            if first.indent() >= 4 {
                return None;
            }
            (
                level,
                Cow::Borrowed(trim_end_unescaped(
                    first.t().trim_start_matches(SPACE),
                    &SPACE,
                )),
                2,
                false,
            )
        };
        let (text, attr, label) = self.header_attr(&content, atx);
        let text = if atx {
            strip_closing_hashes(&text)
        } else {
            text.as_ref()
        };
        let mut j = used;
        while lines.get(j).is_some_and(|l| l.is_blank()) {
            j += 1;
        }
        let next_line = lines.get(j).map_or(self.end_line, |l| l.n);
        let src_base = first.src.as_ptr() as usize;
        let text_ptr = text.as_ptr() as usize;
        let raw_text =
            if text_ptr >= src_base && text_ptr + text.len() <= src_base + first.src.len() {
                let start = text_ptr - src_base;
                HeaderRaw::Shared(Rc::clone(&first.src), start, start + text.len())
            } else {
                HeaderRaw::Owned(text_from(text))
            };
        if self.has_spans {
            (self.cold.span_expect_slice)(self, text);
        }
        let inlines = self.inline_or_placeholder(text);
        let has_lbracket = if used == 1 {
            first.has_lbracket()
        } else {
            text.as_bytes().contains(&b'[')
        };
        let pending_idx = self.pending_headers.len();
        self.pending_headers.push(PendingHeader {
            level,
            line: next_line,
            raw_text,
            label,
            has_lbracket,
        });
        let encoded_level = -(i64::try_from(pending_idx).unwrap_or(0) + 1);
        out.push(Block::header(encoded_level, attr, inlines));
        Some(used)
    }

    /// Tells whether an inline construct at the end of `before` takes the
    /// attributes that follow it: a code span, a bracketed span, or a link
    /// or an image.
    fn inline_takes_attr(&self, before: &str) -> bool {
        (before.ends_with('`') && self.ext(Extension::InlineCodeAttributes))
            || (before.ends_with(']')
                && (self.ext(Extension::BracketedSpans) || self.ext(Extension::LinkAttributes)))
            || (before.ends_with(')')
                && before.contains("](")
                && self.ext(Extension::LinkAttributes))
    }

    /// Splits the attributes from the text of a heading. An attribute
    /// block must end the text before closing hashes; an identifier of
    /// `mmd_header_identifiers` must end it after them.
    fn header_attr<'a>(&self, content: &'a str, atx: bool) -> (Cow<'a, str>, Attr, Option<Text>) {
        if self.ext(Extension::HeaderAttributes)
            && content.ends_with('}')
            && let Some(open) = content.rfind('{')
            && !self.inline_takes_attr(content.get(..open).unwrap_or(""))
            && let Some(attr) = self.parse_attr(content.get(open..).unwrap_or(""))
        {
            let text = trim_end_unescaped(content.get(..open).unwrap_or(""), &SPACE);
            return (Cow::Borrowed(text), attr, None);
        }
        let mmd = if atx {
            strip_closing_hashes(content)
        } else {
            content
        };
        if self.ext(Extension::MmdHeaderIdentifiers)
            && let Some((before, label)) = mmd_label(mmd)
            && !self.label_joins_link(before)
        {
            // Oracle probes: `[Chapter 1]` gives the identifier `chapter1`,
            // and `[ΟΣ]` gives `οσ` (per-character `toLower`, not final sigma).
            // An empty identifier gives an automatic one.
            let id: Text = label
                .chars()
                .filter(|c| !c.is_whitespace())
                .flat_map(char::to_lowercase)
                .collect();
            let attr = Attr::new(id, vec![], vec![]);
            return (
                Cow::Borrowed(before.trim_end_matches(SPACE)),
                attr,
                Some(text_from(label)),
            );
        }
        (Cow::Borrowed(content), Attr::default(), None)
    }

    /// Tells whether a heading label after `before` is the second part of a
    /// reference link or of an image (`[a][b]`, `[a] [b]`, `![b]`), which
    /// the inline parse reads first.
    fn label_joins_link(&self, before: &str) -> bool {
        before.ends_with(']')
            || before.strip_suffix('!').is_some_and(|text| {
                // An odd number of backslashes escapes the `!`.
                text.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 0
            })
            || (self.ext(Extension::SpacedReferenceLinks)
                && before.trim_end_matches(SPACE).ends_with(']'))
    }

    /// Gives a heading its identifier and restores its true level from `pending_headers`.
    pub fn finish_header(&mut self, level: &mut i64, attr: &mut Attr, inlines: &[Inline]) {
        if *level >= 0 {
            return;
        }
        let Ok(idx) = usize::try_from(-(*level) - 1) else {
            return;
        };
        let Some(pending) = self.pending_headers.get(idx) else {
            return;
        };
        *level = pending.level;
        let line = pending.line;
        let has_bracket = pending.has_lbracket && pending.raw_text.as_str().contains('[');
        if attr.id.is_empty() {
            if self.ext(Extension::AutoIdentifiers) {
                let mut id_buf = std::mem::take(&mut self.id_buf);
                if has_bracket {
                    let raw = pending.raw_text.as_str().to_string();
                    let first = self.first_pass_inlines(&raw);
                    if ascii_auto_identifier_into(&first, self.exts, &mut id_buf) {
                        attr.id = self.idset.unique(&id_buf);
                    } else {
                        let base = auto_identifier(&first, self.exts);
                        attr.id = self.idset.unique(&base);
                    }
                } else if ascii_auto_identifier_into(inlines, self.exts, &mut id_buf) {
                    attr.id = self.idset.unique(&id_buf);
                } else {
                    let base = auto_identifier(inlines, self.exts);
                    attr.id = self.idset.unique(&base);
                }
                self.id_buf = id_buf;
            }
        } else if !self.idset.register(&attr.id) {
            let pos = self.pos(line);
            self.warn(LogMessage::DuplicateIdentifier(attr.id.clone(), pos));
        }
        if self.ext(Extension::ImplicitHeaderReferences)
            && let Some(pending) = self.pending_headers.get(idx)
        {
            let record_first =
                |s: &str, mask: &mut u128, non_ascii: &mut bool, longest: &mut usize| {
                    let trimmed = s.trim_start();
                    if let Some(&b) = trimmed.as_bytes().first() {
                        *longest = (*longest).max(trimmed.len());
                        if b < 128 {
                            *mask |= 1u128 << b.to_ascii_lowercase();
                        } else {
                            *non_ascii = true;
                        }
                    }
                };
            record_first(
                pending.raw_text.as_str(),
                &mut self.header_first_bytes,
                &mut self.header_has_non_ascii,
                &mut self.longest_key,
            );
            if let Some(label) = pending.label.as_deref() {
                record_first(
                    label,
                    &mut self.header_first_bytes,
                    &mut self.header_has_non_ascii,
                    &mut self.longest_key,
                );
            }
            if self.header_refs_ready {
                let mut scratch = std::mem::take(&mut self.scratch);
                let mut insert_key = |raw: &str, id: &Text, scratch: &mut Text| {
                    normalize_key_into(raw, scratch);
                    if !scratch.is_empty() && !self.header_refs.contains_key(scratch.as_str()) {
                        let mut url = Text::with_capacity(1 + id.len());
                        url.push('#');
                        url.push_str(id);
                        self.header_refs
                            .insert(scratch.clone(), Target::new(url, ""));
                    }
                };
                if let Some(pending) = self.pending_headers.get(idx) {
                    let raw = pending.raw_text.as_str();
                    insert_key(raw, &attr.id, &mut scratch);
                    if let Some(label) = pending.label.as_deref() {
                        insert_key(label, &attr.id, &mut scratch);
                    }
                }
                self.scratch = scratch;
            } else {
                self.pending_header_refs.push((idx, attr.id.clone()));
            }
        }
    }

    /// Looks up an implicit header reference, materializing `header_refs`
    /// lazily on the first miss whose leading byte matches a heading.
    pub fn lookup_header_ref(&mut self, key: &str) -> Option<&Target> {
        if !self.header_refs_ready {
            if self.pending_header_refs.is_empty() {
                return None;
            }
            if let Some(&b) = key.as_bytes().first()
                && b < 128
                && (self.header_first_bytes & (1u128 << b)) == 0
            {
                return None;
            }
            self.materialize_header_refs();
        }
        self.header_refs.get(key)
    }

    #[cold]
    fn materialize_header_refs(&mut self) {
        self.header_refs_ready = true;
        let pending_refs = std::mem::take(&mut self.pending_header_refs);
        if pending_refs.is_empty() {
            return;
        }
        self.header_refs.reserve(pending_refs.len());
        let mut scratch = std::mem::take(&mut self.scratch);
        for (idx, id) in pending_refs {
            let Some(pending) = self.pending_headers.get(idx) else {
                continue;
            };
            normalize_key_into(pending.raw_text.as_str(), &mut scratch);
            if !scratch.is_empty() && !self.header_refs.contains_key(scratch.as_str()) {
                let mut url = Text::with_capacity(1 + id.len());
                url.push('#');
                url.push_str(&id);
                self.header_refs
                    .insert(scratch.clone(), Target::new(url, ""));
            }
            if let Some(label) = pending.label.as_deref() {
                normalize_key_into(label, &mut scratch);
                if !scratch.is_empty() && !self.header_refs.contains_key(scratch.as_str()) {
                    let mut url = Text::with_capacity(1 + id.len());
                    url.push('#');
                    url.push_str(&id);
                    self.header_refs
                        .insert(scratch.clone(), Target::new(url, ""));
                }
            }
        }
        self.scratch = scratch;
    }

    pub fn assign_meta_header_ids(&mut self, value: &mut MetaValue) {
        match value {
            MetaValue::MetaBlocks(xs) => self.assign_header_ids(xs),
            MetaValue::MetaList(xs) => xs.iter_mut().for_each(|x| self.assign_meta_header_ids(x)),
            MetaValue::MetaMap(map) => map
                .values_mut()
                .for_each(|x| self.assign_meta_header_ids(x)),
            _ => {}
        }
    }

    pub fn assign_header_ids(&mut self, blocks: &mut [Block]) {
        if self.pending_headers.is_empty() {
            return;
        }
        let pending = self.pending_headers.len();
        if self.idset.is_empty() && pending > 16 {
            self.idset.reserve(pending);
        }
        self.assign_header_ids_inner(blocks);
    }

    pub fn assign_top_header_ids(&mut self, blocks: &mut [Block], indices: &[usize]) {
        if self.pending_headers.is_empty() || indices.is_empty() {
            return;
        }
        let pending = self.pending_headers.len();
        if self.idset.is_empty() && pending > 16 {
            self.idset.reserve(pending);
        }
        for &idx in indices {
            if let Some(block) = blocks.get_mut(idx..idx + 1) {
                self.assign_header_ids_inner(block);
            }
        }
    }

    fn assign_header_ids_inner(&mut self, blocks: &mut [Block]) {
        for block in blocks.iter_mut() {
            match block {
                // The identifiers come before the inline phase, so that a
                // link can name a later heading. The inlines are read again
                // in document order, which numbers their notes and citations.
                Block::Header(b) => {
                    let (level, attr, inlines) = &mut **b;
                    if *level < 0 {
                        let has_raw = inlines.iter().any(|x| matches!(x, Inline::RawInline(..)));
                        if has_raw {
                            let resolved =
                                self.without_effects(|p| p.resolve_inlines(inlines.clone()));
                            self.finish_header(level, attr, &resolved);
                        } else {
                            self.finish_header(level, attr, inlines);
                        }
                    }
                }
                Block::BlockQuote(xs) => self.assign_header_ids_inner(xs),
                Block::Div(b) => {
                    let (_, xs) = &mut **b;
                    self.assign_header_ids_inner(xs)
                }
                Block::BulletList(items) => {
                    for item in items {
                        self.assign_header_ids_inner(item);
                    }
                }
                Block::OrderedList(b) => {
                    let (_, items) = &mut **b;
                    for item in items {
                        self.assign_header_ids_inner(item);
                    }
                }
                Block::DefinitionList(items) => {
                    for (_, defs) in items {
                        for def in defs {
                            self.assign_header_ids_inner(def);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
