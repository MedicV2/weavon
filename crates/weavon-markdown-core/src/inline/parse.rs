use super::*;
use weavon_ast::slicing::SliceExt as _;

impl Parser {
    /// Tells whether the text of a bracket label is a bracketed citation, as
    /// the inline parse reads it (oracle: `[see @x]` and `[\*@x]` are
    /// citations, `[*@x*]` and `[a@b.com]` are not). The check changes no
    /// state.
    pub fn is_citation_label(&mut self, label: &str) -> bool {
        if !label.contains('@') {
            return false;
        }
        let depth = self.depth;
        self.count_only(|p| {
            let empty = Slice::full("");
            let mut inl = Inl::new(p, empty, Index::default(), false, depth);
            let single = [label];
            let owned;
            let parts: &[&str] = if label.contains(';') {
                owned = split_citations(label);
                &owned
            } else {
                &single
            };
            let ok = inl.citations(parts).is_some();
            inl.recycle_buffers();
            ok
        })
    }

    /// Fast path for plain ASCII text containing no inline Markdown delimiters,
    /// smart punctuation sequences, hard line breaks, or matching abbreviations.
    /// Produces the exact same `Vec<Inline>` as `parse_inlines_in` with zero
    /// temporary allocations.
    pub fn try_parse_plain_inlines(&mut self, text: &str) -> Option<Vec<Inline>> {
        if self.abbreviation_ends.has_empty() {
            return None;
        }
        let raw_bytes = text.as_bytes();
        // Trim leading and trailing spaces/tabs; bail if leading/trailing
        // whitespace contains `\n` or `\r` so leading `  \n` line breaks go
        // through the full parser.
        let mut lo = 0usize;
        while lo < raw_bytes.len() && matches!(raw_bytes[lo], b' ' | b'\t') {
            lo += 1;
        }
        let mut hi = raw_bytes.len();
        while hi > lo && matches!(raw_bytes[hi - 1], b' ' | b'\t') {
            hi -= 1;
        }
        if self.trailing_space_break && raw_bytes.len() - hi >= 2 {
            return None;
        }
        if lo == hi {
            crate::step(text.len());
            return Some(Vec::new());
        }
        let trimmed = text.get(lo..hi)?;
        self.try_parse_plain_trimmed(trimmed, text.len())
    }

    /// Like [`Parser::try_parse_plain_inlines`], for text already trimmed of
    /// leading/trailing ASCII whitespace (e.g. pipe table cells).
    pub fn try_parse_plain_trimmed(
        &mut self,
        trimmed: &str,
        raw_len: usize,
    ) -> Option<Vec<Inline>> {
        if self.abbreviation_ends.has_empty() {
            return None;
        }
        let bytes = trimmed.as_bytes();
        if bytes.is_empty() {
            crate::step(raw_len);
            return Some(Vec::new());
        }
        if bytes[0] == b'\n' || bytes[bytes.len() - 1] == b'\n' {
            return None;
        }
        let allow_newline = !self.ext(Extension::HardLineBreaks)
            && !self.ext(Extension::IgnoreLineBreaks)
            && !self.ext(Extension::EastAsianLineBreaks);
        let smart = self.ext(Extension::Smart);
        let old_dashes = smart && self.ext(Extension::OldDashes);
        let only_dot = self.abbreviation_ends.is_only_dot();

        let len = bytes.len();
        if len > (u32::MAX >> 1) as usize || !self.can_read() {
            return None;
        }
        // Single-pass validation with direct disjoint borrow of `self.plain_spans`
        // (zero allocation on bail, exact `Vec` capacity on hit, single-word fast path).
        let spans = &mut self.plain_spans;
        let plain_table = &self.plain_table;
        let abbrev_ends = &self.abbreviation_ends;
        let mut i = 0usize;
        let mut inline_count = 0usize;
        let mut spans_ready = false;
        while i < len {
            let word_start = i;
            loop {
                while i < len && plain_table[usize::from(bytes[i])] == 0 {
                    i += 1;
                }
                if i >= len {
                    break;
                }
                let cls = plain_table[usize::from(bytes[i])];
                if cls <= 2 {
                    break;
                }
                if cls == 3 {
                    return None;
                }
                if cls == 4 {
                    // `'-'` with `Smart` enabled.
                    if bytes.get(i + 1) == Some(&b'-')
                        || (old_dashes && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
                    {
                        return None;
                    }
                } else {
                    // `'.'` with `Smart` enabled.
                    if bytes.get(i + 1) == Some(&b'.') && bytes.get(i + 2) == Some(&b'.') {
                        return None;
                    }
                }
                i += 1;
            }
            let word_end = i;
            if i == len {
                if !spans_ready {
                    crate::step(raw_len);
                    return Some(vec![Inline::Str(weavon_core::shared::text_from(trimmed))]);
                }
                inline_count += 1;
                spans.push((word_start as u32, (word_end as u32) << 1));
                break;
            }
            let mut has_newline = false;
            if bytes.copy_at(i) == b' ' && i + 1 < len && bytes[i + 1] > b' ' {
                i += 1;
            } else {
                let mut spaces_before_nl = 0usize;
                while i < len {
                    match bytes[i] {
                        b' ' | b'\t' => {
                            if !has_newline {
                                spaces_before_nl += 1;
                            }
                            i += 1;
                        }
                        b'\n' => {
                            if !allow_newline || (!has_newline && spaces_before_nl >= 2) {
                                return None;
                            }
                            if has_newline && i >= 2 && matches!(bytes[i - 1], b' ' | b'\t') {
                                return None;
                            }
                            has_newline = true;
                            i += 1;
                        }
                        _ => break,
                    }
                }
            }
            if smart && !has_newline {
                let last_byte = bytes.copy_at(word_end - 1);
                let maybe = if only_dot {
                    last_byte == b'.'
                } else {
                    abbrev_ends.may_end_ascii(last_byte)
                };
                if maybe {
                    let mut tail_start = word_end;
                    while tail_start > word_start {
                        let c = bytes.copy_at(tail_start - 1);
                        if c.is_ascii_alphanumeric() || c == b'.' {
                            tail_start -= 1;
                        } else {
                            break;
                        }
                    }
                    if abbrev_ends.contains(trimmed.at(tail_start..word_end)) {
                        return None;
                    }
                }
            }
            if !spans_ready {
                spans.clear();
                spans_ready = true;
            }
            spans.push((
                word_start as u32,
                ((word_end as u32) << 1) | u32::from(has_newline),
            ));
            inline_count += 2;
        }

        crate::step(raw_len);
        let mut out = Vec::with_capacity(inline_count);
        let word_count = spans.len();
        for (idx, &(ws, we_nl)) in spans.iter().enumerate() {
            let start = ws as usize;
            let end = (we_nl >> 1) as usize;
            out.push(Inline::Str(weavon_core::shared::text_from(
                trimmed.at(start..end),
            )));
            if idx + 1 < word_count {
                out.push(if (we_nl & 1) != 0 {
                    Inline::SoftBreak
                } else {
                    Inline::Space
                });
            }
        }
        Some(out)
    }

    /// Parses raw Markdown text into inlines.
    pub fn parse_inlines(&mut self, text: &str) -> Vec<Inline> {
        self.parse_inlines_with_plain(text, true)
    }

    /// Parses raw Markdown text into inlines, skipping `try_parse_plain_inlines`
    /// when the caller already knows the text is not plain ASCII.
    pub fn parse_inlines_skip_plain(&mut self, text: &str) -> Vec<Inline> {
        self.parse_inlines_with_plain(text, false)
    }

    fn parse_inlines_with_plain(&mut self, text: &str, try_plain: bool) -> Vec<Inline> {
        // A paragraph text with a source map records its inline spans.
        if self.has_spans
            && let Some(map) = (self.cold.span_take_text)(self, text)
        {
            let saved = self.inline_sink.replace(crate::block::InlineSink {
                base: text.as_ptr() as usize,
                entries: Vec::new(),
            });
            let out = self.parse_inlines_in(text, false, self.depth, try_plain);
            if let Some(sink) = std::mem::replace(&mut self.inline_sink, saved) {
                (self.cold.span_add_inlines)(self, map, sink);
            }
            return out;
        }
        self.parse_inlines_in(text, false, self.depth, try_plain)
    }

    pub(super) fn parse_inlines_in(
        &mut self,
        text: &str,
        in_link: bool,
        depth: usize,
        try_plain: bool,
    ) -> Vec<Inline> {
        if try_plain
            && !in_link
            && depth < self.max_depth
            && let Some(fast) = self.try_parse_plain_inlines(text)
        {
            return fast;
        }
        crate::step(text.len());
        let slice = Slice::full(text);
        // The tables of the last parse serve again when no window kept them.
        let tables = match self.spare_tables.take() {
            Some(tables) if Rc::strong_count(&tables) == 1 && Rc::weak_count(&tables) == 0 => {
                tables.reset();
                tables
            }
            _ => Rc::default(),
        };
        let memo = self.memo_buffers.pop().unwrap_or_default();
        let ix = Index {
            tables: Rc::clone(&tables),
            memo,
        };
        let out = self.parse_window(slice, ix, in_link, Window::Text, depth);
        self.spare_tables = Some(tables);
        out
    }

    pub(super) fn parse_window(
        &mut self,
        slice: Slice<'_>,
        ix: Index,
        in_link: bool,
        kind: Window,
        depth: usize,
    ) -> Vec<Inline> {
        let len = slice.hi - slice.lo;
        let cap = ((len * 2) / 5 + 4).max(4);
        let mut inl = Inl::new(self, slice, ix, in_link, depth);
        inl.window = kind;
        let (mut out, needs_join, maybe_abbrev) = inl.seq_into_tracked(Vec::with_capacity(cap));
        inl.recycle_buffers();
        if needs_join {
            join_in_place(&mut out);
        }
        if matches!(kind, Window::Text | Window::Label) {
            while matches!(out.last(), Some(Inline::Space | Inline::SoftBreak)) {
                out.pop();
            }
            let lead = out
                .iter()
                .take_while(|x| matches!(x, Inline::Space | Inline::SoftBreak))
                .count();
            if lead > 0 {
                out.drain(..lead);
            }
        }
        if self.ext(Extension::EastAsianLineBreaks) {
            out.retain(|x| !matches!(x, Inline::RawInline(b) if b.0.as_str() == NOTHING));
        }
        if self.ext(Extension::Smart)
            && (maybe_abbrev || needs_join || self.abbreviation_ends.has_empty())
        {
            return (self.cold.join_abbreviations)(
                out,
                &self.abbreviations,
                &self.abbreviation_ends,
            );
        }
        out
    }
}
