use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

impl<'s> Inl<'_, 's> {
    /// Returns the exclusive end index from `from` up to the next `>` (included),
    /// but not past the next `<`. A tag or an automatic link fits in this window.
    fn tag_window_end(&mut self, from: usize) -> usize {
        let end = if self.s.starts_with_at(from + 1, "!--") {
            self.find_pattern("-->", from + 4)
                .map_or(from + 4, |k| k + 3)
        } else if self.s.byte(from + 1) == Some(b'?') {
            self.find(Find::Char('>'), from + 2)
                .map_or(from + 2, |k| k + 1)
        } else {
            // Fast bounded scan for common short autolinks and tags without
            // running four separate paragraph-wide `find` scans.
            let bytes = self.s.bytes();
            let hi = self.s.hi;
            let limit = (from + 1 + 256).min(hi);
            let mut k = from + 1;
            while k < limit {
                match bytes.copy_at(k) {
                    b'>' => return (k + 1).min(hi),
                    b'<' => return k.min(hi),
                    b'"' | b'\'' => break,
                    _ => k += 1,
                }
            }
            if k == hi {
                return hi;
            }
            loop {
                let gt = self.find(Find::Char('>'), k).unwrap_or(self.s.len());
                let lt = self.find(Find::Char('<'), k).unwrap_or(self.s.len());
                let dq = self.find(Find::Char('"'), k).unwrap_or(self.s.len());
                let sq = self.find(Find::Char('\''), k).unwrap_or(self.s.len());
                let quote = dq.min(sq);
                if quote < gt && quote < lt {
                    let mark = if quote == dq { '"' } else { '\'' };
                    match self.find(Find::Char(mark), quote + 1) {
                        Some(close) => k = close + 1,
                        None => break if gt < lt { gt + 1 } else { lt },
                    }
                    continue;
                }
                break if gt < lt { gt + 1 } else { lt };
            }
        };
        end.min(self.s.len())
    }

    /// Returns the start of the `</span>` tag that closes the `<span>` tag at `open`.
    /// One pass over the tags of the text matches each opening tag.
    fn span_close(&mut self, open: usize) -> Option<usize> {
        if self.ix.tables.borrow().spans.is_none() {
            let spans = self.widened(|inl| inl.span_tags(0, |_, _| false));
            self.ix.tables.borrow_mut().spans = Some(spans);
        }
        let close = self.ix.tables.borrow().spans.as_ref()?.get(&open).copied();
        #[cfg(test)]
        crate::check_cache(&close, || {
            let mut plain = None;
            self.widened(|inl| {
                inl.span_tags(open, |o, c| {
                    if o == open {
                        plain = Some(c);
                    }
                    o == open
                })
            });
            plain
        });
        close.filter(|c| *c < self.s.hi)
    }

    /// Matches the `<span>` tags from `from` on, with the token boundaries of
    /// the inline parse: a tag in an escape, a code span, a math span, a
    /// comment or an attribute value does not count. `done` gets each
    /// opening tag and the start of its closing tag; the scan stops when it
    /// returns true.
    fn span_tags(
        &mut self,
        from: usize,
        mut done: impl FnMut(usize, usize) -> bool,
    ) -> FastHashMap<usize, usize> {
        let mut matches = FastHashMap::default();
        let mut stack: Vec<usize> = Vec::new();
        let text = self.slice(self.s.lo, self.s.hi);
        let lines: Vec<crate::block::Ln> = text
            .split('\n')
            .map(|t| crate::block::Ln::new(t, 0))
            .collect();
        let mut offsets = Vec::with_capacity(lines.len());
        let mut offset = 0;
        for line in &lines {
            offsets.push(offset);
            offset += line.t().len() + 1;
        }
        let view = crate::tokens::View {
            lines: &lines,
            at: 0,
        };
        let rules = crate::tokens::TokenRules::from_extensions(self.p.exts, true);
        let mut tokens = crate::tokens::TokenIndex::default();
        let mut k = from;
        let mut j = 0;
        while let Some(b) = self.s.byte(k) {
            crate::step(1);
            let byte = k - self.s.lo;
            while offsets.get(j + 1).is_some_and(|start| *start <= byte) {
                j += 1;
            }
            let here = (j, byte - offsets.copy_at(j));
            let to_pos = |(line, at): (usize, usize)| self.s.lo + offsets.copy_at(line) + at;
            if let Some(end) = tokens.end(view, here, rules) {
                k = to_pos(end);
                continue;
            }
            match b {
                b'\\' => k = self.s.next_pos(k + 1),
                b'<' => {
                    let Some(end) = tokens.tag_end(view, here) else {
                        k += 1;
                        continue;
                    };
                    let end_byte = offsets.copy_at(end.0) + end.1;
                    let tag = text.get(byte..end_byte).unwrap_or("");
                    let lower = tag.to_ascii_lowercase();
                    if names_tag(&lower, "</span") {
                        if let Some(o) = stack.pop() {
                            matches.insert(o, k);
                            if done(o, k) {
                                break;
                            }
                        }
                    } else if names_tag(&lower, "<span") && !tag.ends_with("/>") {
                        stack.push(k);
                    }
                    k = to_pos(end);
                }
                _ => k = self.s.next_pos(k),
            }
        }
        matches
    }

    fn fill_brackets(&mut self) {
        const BRACKET_SCAN: [bool; 256] = {
            let mut t = [false; 256];
            t[b'\\' as usize] = true;
            t[b'`' as usize] = true;
            t[b'<' as usize] = true;
            t[b'$' as usize] = true;
            t[b'[' as usize] = true;
            t[b']' as usize] = true;
            t
        };
        let mut matches = {
            let mut tables = self.ix.tables.borrow_mut();
            let mut buf = std::mem::take(&mut tables.brackets);
            buf.clear();
            buf.resize(self.s.len(), u32::MAX);
            buf
        };
        let mut stack = {
            let mut tables = self.ix.tables.borrow_mut();
            let mut s = std::mem::take(&mut tables.pair_stack);
            s.clear();
            s
        };
        let bytes = self.s.bytes();
        let hi = self.s.hi;
        let mut k = 0;
        while k < hi {
            while k < hi && !BRACKET_SCAN[usize::from(bytes.copy_at(k))] {
                k += 1;
            }
            if k >= hi {
                break;
            }
            match bytes[k] {
                b'\\' => {
                    k = self.s.next_pos(k + 1);
                    continue;
                }
                b'`' => {
                    let mut n = 0;
                    while k + n < hi && bytes[k + n] == b'`' {
                        n += 1;
                    }
                    k = (1..=n)
                        .rev()
                        .find_map(|size| self.code_closer(k + n - 1, size).map(|end| end + size))
                        .unwrap_or(k + n);
                    continue;
                }
                b'<' => {
                    let end = self.tag_window_end(k);
                    let slice = self.slice(k, end);
                    if let Some(advance) = (self.p.cold.html_tag_len)(slice)
                        .or_else(|| autolink_len(slice, self.p.cold.html_tag_len))
                    {
                        k += advance;
                        continue;
                    }
                }
                // A `]` in math is no bracket (oracle: `[link $(0,1]$](url)`
                // and `[a $$x $ y] z$$ b](u)`).
                b'$' if self.ext(Extension::TexMathDollars) => {
                    if let Some(span) = self.math_span(k) {
                        k = span.end;
                        continue;
                    }
                }
                b'[' => stack.push(k),
                b']' => {
                    if let Some(open) = stack.pop()
                        && let Some(slot) = matches.get_mut(open)
                    {
                        *slot = u32::try_from(k).unwrap_or(u32::MAX);
                    }
                }
                _ => {}
            }
            k += 1;
        }
        let mut tables = self.ix.tables.borrow_mut();
        tables.brackets = matches;
        tables.pair_stack = stack;
        tables.brackets_ready = true;
    }

    pub fn trailing_attr(&mut self, extension: Extension) -> Option<Attr> {
        if !self.ext(extension) || self.cur_byte() != Some(b'{') {
            return None;
        }
        let (attr, end) = self.attrs_at(self.i)?;
        self.i = end;
        Some(attr)
    }

    /// Parses an attribute block `{#id .class key=value}` that starts at
    /// `from`, and returns it with the position after the `}`. The parser
    /// reads the text in place; a quoted value ends at the next unescaped
    /// quote, which the cached search finds.
    #[inline]
    pub fn attrs_at(&mut self, from: usize) -> Option<(Attr, usize)> {
        (self.p.cold.inline_attrs_at)(self, from)
    }

    pub fn matching_bracket(&mut self, open: usize) -> Option<usize> {
        if !self.ix.tables.borrow().brackets_ready {
            self.widened(Self::fill_brackets);
        }
        let close = *self.ix.tables.borrow().brackets.get(open)?;
        self.inside(close)
    }

    /// Fast bounded scan for a simple `[...]` starting at `open` (known to be
    /// outside code/math/HTML) before materializing the full bracket table.
    pub(super) fn fast_simple_bracket_close(&self, open: usize) -> Option<usize> {
        let bytes = self.s.bytes();
        let limit = (open + 1 + 96).min(self.s.hi);
        let mut k = open + 1;
        while k < limit {
            match bytes.copy_at(k) {
                b']' => return Some(k),
                b'\\' | b'`' | b'<' | b'$' | b'[' => return None,
                _ => k += 1,
            }
        }
        None
    }

    pub fn bracket(&mut self, image: bool, out: &mut Vec<Inline>) -> bool {
        let open = if image { self.i + 1 } else { self.i };
        let close = if !self.ix.tables.borrow().brackets_ready
            && let Some(c) = self.fast_simple_bracket_close(open)
        {
            c
        } else if let Some(c) = self.matching_bracket(open) {
            c
        } else {
            let crosses = self
                .ix
                .tables
                .borrow()
                .brackets
                .get(open)
                .copied()
                .is_some_and(|k| k != u32::MAX);
            self.note_crossing(crosses);
            return false;
        };
        // Inside a link, a bracket can only be a note, a citation or a wiki
        // link. Without a copy of each label, nested brackets stay linear.
        if self.in_link
            && !image
            && self.s.byte(close + 1) != Some(b'{')
            && !matches!(self.s.byte(open + 1), Some(b'^' | b'['))
            && if close - open <= 128 {
                !self.slice(open + 1, close).as_bytes().contains(&b'@')
            } else {
                self.find(Find::Char('@'), open + 1)
                    .is_none_or(|at| at > close)
            }
        {
            return false;
        }
        if !image && self.ext(Extension::Footnotes) && self.s.byte(open + 1) == Some(b'^') {
            match self.note_bracket(open, close, out) {
                NoteBracket::Read => return true,
                NoteBracket::Rejected => return false,
                NoteBracket::NotNote => {}
            }
        }
        if image && self.ext(Extension::Footnotes) && self.s.byte(open + 1) == Some(b'^') {
            return false;
        }
        let after = self.s.byte(close + 1);
        if after == Some(b'(') && self.inline_link(image, open, close, out) {
            return true;
        }
        if !image
            && after == Some(b'{')
            && self.ext(Extension::BracketedSpans)
            && let Some((attr, end)) = self.attrs_at(close + 1)
        {
            let inline = self.bracketed_span(attr, open + 1..close);
            self.i = end;
            out.push(inline);
            return true;
        }
        if image
            && after == Some(b'{')
            && self.ext(Extension::LinkAttributes)
            && let Some((_, end)) = self.attrs_at(close + 1)
        {
            self.count_label_notes(open);
            let mut local = vec![Inline::Str("!".into())];
            local.extend(self.bracket_text(open + 1..close));
            self.i = end;
            out.extend(merge(local));
            return true;
        }
        if (self.ext(Extension::WikilinksTitleAfterPipe)
            || self.ext(Extension::WikilinksTitleBeforePipe))
            && (!self.in_link || image)
            && close > open + 2
            && self.s.byte(open + 1) == Some(b'[')
            && self.s.byte(close - 1) == Some(b']')
        {
            self.wikilink_bracket(image, open, close, out);
            return true;
        }
        if self.reference_link(image, open, close, out) {
            return true;
        }
        if !image
            && (after != Some(b'[') || self.s.byte(close + 2) == Some(b']'))
            && self.ext(Extension::Citations)
            && if close - open <= 128 {
                self.slice(open + 1, close).as_bytes().contains(&b'@')
            } else {
                self.find(Find::Char('@'), open + 1)
                    .is_some_and(|at| at < close)
            }
        {
            let label = self.slice(open + 1, close);
            let cites = if label.contains(';') {
                let parts = split_citations(label);
                self.citations(&parts)
            } else {
                self.citations(&[label])
            };
            if let Some(cites) = cites {
                let fallback = raw_content(self.slice(self.i, close + 1));
                self.i = close + 1;
                out.push(Inline::cite(cites, fallback));
                return true;
            }
        }
        if image || self.in_link {
            return false;
        }
        self.plain_bracket(open, close, out);
        true
    }

    #[inline]
    fn note_bracket(&mut self, open: usize, close: usize, out: &mut Vec<Inline>) -> NoteBracket {
        let key_str = self.slice(open + 2, close);
        if self.p.in_note {
            if let Some((k, _)) = self.p.notes.get_key_value(key_str) {
                self.p.used_notes.push(Rc::clone(k));
            }
            return NoteBracket::Rejected;
        }
        if let Some((k, (body, bytes))) = self.p.notes.get_key_value(key_str) {
            let bytes = *bytes;
            let key_rc = Rc::clone(k);
            self.i = close + 1;
            self.p.used_notes.push(key_rc);
            if self.p.counting {
                self.p.note_number += 1;
                return NoteBracket::Read;
            }
            if let Some(left) = self.p.expansion_left.checked_sub(bytes) {
                self.p.expansion_left = left;
            } else {
                let _ = self.p.charge_expansion(bytes);
                return NoteBracket::Read;
            }
            let entry = match body {
                crate::block::NoteBody::Blocks(blocks) => Ok(blocks.clone()),
                crate::block::NoteBody::PlainLine(src, start, end) => {
                    Err((Rc::clone(src), *start, *end))
                }
            };
            match entry {
                Ok(blocks) => {
                    let note = self.note(blocks);
                    out.push(note);
                }
                Err((src, start, end)) => {
                    self.p.note_number += 1;
                    let text = src.get(start..end).unwrap_or("");
                    let saved_depth = self.p.depth;
                    self.p.depth = self.depth;
                    let inlines = self.p.parse_inlines(text);
                    self.p.depth = saved_depth;
                    out.push(Inline::Note(vec![Block::Para(inlines)]));
                }
            }
            return NoteBracket::Read;
        }
        // A reference to a note with no definition is text, and it
        // takes a note number.
        let valid_missing = !key_str.is_empty()
            && !key_str.contains(|c: char| c.is_whitespace() || matches!(c, '^' | '[' | ']'));
        if valid_missing {
            let mut text = Text::with_capacity(key_str.len() + 3);
            text.push_str("[^");
            text.push_str(key_str);
            text.push(']');
            self.i = close + 1;
            self.p.note_number += 1;
            out.push(Inline::Str(text));
            return NoteBracket::Read;
        }
        NoteBracket::NotNote
    }

    #[inline]
    fn wikilink_bracket(&mut self, image: bool, open: usize, close: usize, out: &mut Vec<Inline>) {
        let inner = self.slice(open + 2, close - 1);
        let (url, title) = match inner.split_once('|') {
            Some((a, b)) if self.ext(Extension::WikilinksTitleAfterPipe) => (a, b),
            Some((a, b)) => (b, a),
            None => (inner, inner),
        };
        self.i = close + 1;
        let text = self.sub(title.trim_matches(SPACE), true);
        let attr = Attr::new("", vec!["wikilink".into()], vec![]);
        let target = Target::new(url.trim_matches(SPACE), "");
        out.push(if image {
            Inline::image(attr, text, target)
        } else {
            Inline::link(attr, text, target)
        });
    }

    /// A bracket that is not a link keeps its brackets, and its content
    /// is parsed on its own, so that a delimiter inside cannot close an
    /// emphasis outside. The label of a reference link with no definition
    /// is text in the same way, so that `[a][b](u)` has no link.
    #[inline]
    fn plain_bracket(&mut self, open: usize, close: usize, out: &mut Vec<Inline>) {
        let mut local = self.bracket_text(open + 1..close);
        let mut last = close;
        // An empty second label stays for the next parse when the empty
        // reference exists: `[a][]` is the text `[a]` and a link.
        let second = self
            .second_label(close)
            .filter(|&(start, end)| end > start + 1 || !self.p.refs.contains_key(""));
        if let Some((start, label_end)) = second {
            if start > close + 1
                && !self
                    .s
                    .slice(close + 1..start)
                    .is_some_and(|sl| sl.contains('\n'))
            {
                local.push(Inline::Space);
            }
            local.extend(self.bracket_text(start + 1..label_end));
            last = label_end;
        }
        // With link attributes, a reference link with no definition keeps
        // its text and loses its attributes; a single bracket only when
        // bracketed spans are off.
        let end = if self.s.byte(last + 1) == Some(b'{')
            && self.ext(Extension::LinkAttributes)
            && (second.is_some() || !self.ext(Extension::BracketedSpans))
        {
            self.attrs_at(last + 1).map(|(_, end)| end)
        } else {
            None
        };
        self.i = end.unwrap_or(last + 1);
        out.extend(merge(local));
    }

    pub fn window(&self, range: Range<usize>) -> Slice<'s> {
        Slice {
            all: self.s.all,
            lo: range.start,
            hi: range.end,
        }
    }

    pub fn shared_index(&mut self) -> Index {
        let memo = self.p.memo_buffers.pop().unwrap_or_default();
        Index {
            tables: Rc::clone(&self.ix.tables),
            memo,
        }
    }

    fn bracketed_span(&mut self, mut attr: Attr, range: Range<usize>) -> Inline {
        let limit = self.p.max_depth.saturating_sub(self.depth) + 1;
        let mut wrappers = Vec::new();
        attr.classes.retain(|class| {
            let wrap = weavon_ast::match_name! { class.as_str(),
                "smallcaps" => Inline::SmallCaps as fn(Vec<Inline>) -> Inline,
                "underline" | "ul" => Inline::Underline,
                _ => return true,
            };
            if wrappers.len() == limit {
                return true;
            }
            wrappers.push(wrap);
            false
        });
        let keep_span = attr != Attr::default();
        let extra_depth = (wrappers.len() + usize::from(keep_span)).saturating_sub(1);
        self.depth += extra_depth;
        let inner = self.sub_window(range, false, Window::Content);
        self.depth -= extra_depth;
        let Some(first) = wrappers.first().copied() else {
            return make_span(attr, inner);
        };
        let inner = wrappers[1..]
            .iter()
            .rev()
            .fold(inner, |content, wrap| vec![wrap(content)]);
        let inline = first(inner);
        if keep_span {
            Inline::span(attr, vec![inline])
        } else {
            inline
        }
    }

    /// Parses the window `range` of this buffer as a separate text.
    pub fn sub_window(&mut self, range: Range<usize>, in_link: bool, kind: Window) -> Vec<Inline> {
        crate::step(1);
        if matches!(kind, Window::Label | Window::Text)
            && self.depth < self.p.max_depth
            && !self.p.has_spans
            && let Some(text) = self.s.slice(range.clone())
            && let Some(fast) = self.p.try_parse_plain_inlines(text)
        {
            return fast;
        }
        let window = self.window(range);
        let ix = self.shared_index();
        self.p
            .parse_window(window, ix, in_link || self.in_link, kind, self.depth)
    }

    pub fn sub(&mut self, text: &str, in_link: bool) -> Vec<Inline> {
        self.p
            .parse_inlines_in(text, in_link || self.in_link, self.depth, true)
    }

    pub fn angle(&mut self, out: &mut Vec<Inline>) -> bool {
        let win_end = self.tag_window_end(self.i);
        let rest = self.slice(self.i, win_end);
        if let Some((len, email)) = links::autolink_info(rest, self.p.cold.html_tag_len) {
            let Some(raw) = rest.get(..len) else {
                return false;
            };
            self.i += len;
            if self.in_link {
                out.push(Inline::Str(text_from(raw)));
                return true;
            }
            let Some(body) = raw.get(1..len - 1) else {
                return false;
            };
            let inner = if body.as_bytes().contains(&b'&') {
                text_from(decode_entities_cow(body).as_ref())
            } else {
                text_from(body)
            };
            let (class, url) = if !email {
                ("uri", text_from(escape_uri_cow(&inner).as_ref()))
            } else {
                let esc = escape_uri_cow(&inner);
                let mut u = Text::with_capacity(7 + esc.len());
                u.push_str("mailto:");
                u.push_str(&esc);
                ("email", u)
            };
            let mut attr = Attr::new("", vec![class.into_text()], vec![]);
            if let Some(extra) = self.trailing_attr(Extension::LinkAttributes) {
                attr = extra;
            }
            out.push(Inline::link(
                attr,
                vec![Inline::Str(inner)],
                Target::new(url, ""),
            ));
            return true;
        }
        if !self.ext(Extension::RawHtml) && !self.ext(Extension::NativeSpans) {
            return false;
        }
        if self.window != Window::Text && (self.p.cold.ends_inline_text)(self.p, rest) {
            self.s.hi = self.i;
            self.p.block_tag_cuts += 1;
            return true;
        }
        let Some(len) = (self.p.cold.html_tag_len)(rest) else {
            return false;
        };
        let Some(tag_slice) = rest.get(..len) else {
            return false;
        };
        if self.ext(Extension::NativeSpans)
            && names_tag(&tag_slice.to_ascii_lowercase(), "<span")
            && !tag_slice.ends_with("/>")
        {
            let tag_end = self.i + len;
            if let Some(close) = self.span_close(self.i) {
                let close_end = self
                    .find(Find::Char('>'), close)
                    .map_or(self.s.len(), |k| k + 1);
                let counts =
                    |p: &Parser| (p.emphasis_failures, p.block_tag_cuts, p.crossing_closers);
                let failures = counts(self.p);
                let content = self.sub_window(tag_end..close, false, Window::Element);
                // An emphasis with no closer, a bracket or a quote whose
                // closer follows would take the closing tag, and a block tag
                // ends the content before it, so the tags stay raw HTML.
                if counts(self.p) == failures {
                    let attr = (self.p.cold.html_attr)(tag_slice);
                    self.i = close_end;
                    out.push(make_span(attr, content));
                    return true;
                }
            }
        }
        if !self.ext(Extension::RawHtml) {
            return false;
        }
        self.i += len;
        out.push(Inline::raw_inline(
            Format::new("html"),
            text_from(tag_slice),
        ));
        true
    }
}

/// Tells whether the lowercase tag text `lower` starts with `start` (`<span`
/// or `</span`) and the tag name ends there.
fn names_tag(lower: &str, start: &str) -> bool {
    lower.strip_prefix(start).is_some_and(|rest| {
        rest.chars()
            .next()
            .is_none_or(|c| c.is_whitespace() || matches!(c, '/' | '>'))
    })
}

/// Makes a span, or `Underline` or `SmallCaps` for the classes that Pandoc maps to them.
fn make_span(attr: Attr, inner: Vec<Inline>) -> Inline {
    if attr.id.is_empty() && attr.attributes.is_empty() {
        match attr.classes.as_slice() {
            [c] if c == "underline" || c == "ul" => return Inline::Underline(inner),
            [c] if c == "smallcaps" => return Inline::SmallCaps(inner),
            _ => {}
        }
    }
    if attr.id.is_empty()
        && attr.classes.is_empty()
        && let [(k, v)] = attr.attributes.as_slice()
        && k == "style"
        && v.replace(' ', "").trim_end_matches(';') == "font-variant:small-caps"
    {
        return Inline::SmallCaps(inner);
    }
    Inline::span(attr, inner)
}

enum NoteBracket {
    Read,
    Rejected,
    NotNote,
}
