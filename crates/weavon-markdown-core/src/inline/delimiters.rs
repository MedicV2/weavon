use super::*;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

impl Inl<'_, '_> {
    pub fn code_closer(&mut self, after: usize, n: usize) -> Option<usize> {
        if n == 0 {
            return None;
        }
        if !self.ix.tables.borrow().code_runs_ready {
            // Fast bounded scan for common short code spans before building the
            // full paragraph backtick-run index.
            let bytes = self.s.bytes();
            let hi = self.s.hi;
            let limit = (after + 1 + 128).min(hi);
            let mut k = after + 1;
            while k < limit {
                if bytes.copy_at(k) == b'`' {
                    let start = k;
                    let mut end = start + 1;
                    while end < bytes.len() && bytes[end] == b'`' {
                        end += 1;
                    }
                    if end - start == n {
                        return Some(start);
                    }
                    k = end;
                } else {
                    k += 1;
                }
            }
            if limit == hi {
                return None;
            }
            self.widened(Self::fill_backtick_runs);
        }
        let tables = self.ix.tables.borrow();
        let starts: &[usize] = if n <= 4 {
            &tables.code_runs_small[n - 1]
        } else {
            tables.code_runs_large.get(&n)?.as_slice()
        };
        let index = starts.partition_point(|s| *s <= after);
        starts.get(index).copied().filter(|k| *k < self.s.hi)
    }

    fn fill_backtick_runs(&mut self) {
        let mut tables = self.ix.tables.borrow_mut();
        for runs in &mut tables.code_runs_small {
            runs.clear();
        }
        if tables.code_runs_large.len() > MAX_RETAINED_CODE_RUN_LENGTHS {
            tables.code_runs_large = FastHashMap::default();
        } else {
            for runs in tables.code_runs_large.values_mut() {
                crate::step(1);
                runs.clear();
            }
        }
        let bytes = self.s.bytes();
        let hi = self.s.hi;
        let mut k = 0;
        while k < hi {
            if let Some(rel) = bytes[k..hi].iter().position(|&b| b == b'`') {
                let start = k + rel;
                let mut end = start + 1;
                while end < hi && bytes[end] == b'`' {
                    end += 1;
                }
                let len = end - start;
                if len <= 4 {
                    tables.code_runs_small.at_mut(len - 1).push(start);
                } else {
                    tables.code_runs_large.entry(len).or_default().push(start);
                }
                k = end;
            } else {
                break;
            }
        }
        tables.code_runs_ready = true;
    }

    /// Parses an emphasis opener. An emphasis writes its result into one
    /// buffer that nested emphasis shares, so that a failed attempt (a
    /// literal opener and its contents) is not copied again by each level
    /// around it. An emphasis loop reads the buffer directly.
    pub fn enclosure(&mut self, c: char, destination: InlineDestination, out: &mut Vec<Inline>) {
        // An underscore right after a word is text. The rest of the run can
        // open an emphasis (oracle: `a__b_` gives `a_` and an emphasis).
        if c == '_' && self.ext(Extension::IntrawordUnderscores) && self.after_word() {
            let start = self.i;
            self.i += 1;
            out.push(Inline::Str(self.text(start, self.i)));
            return;
        }
        let start = self.i;
        let target = c as u8;
        let mut n = 0;
        while self.cur_byte() == Some(target) {
            n += 1;
            self.i += 1;
        }
        if matches!(self.cur_byte(), None | Some(b' ' | b'\t')) || n > 3 {
            out.push(Inline::Str(self.text(start, self.i)));
            return;
        }
        // Fast path for simple plain-ASCII `*...*` / `**...**` spans: avoids
        // `self.buf` push/drain/merge and `inline_into_buffer` dispatch.
        if c == '*'
            && (n == 1 || n == 2)
            && destination == InlineDestination::Result
            && !self.at_limit()
            && !self.p.has_spans
        {
            let bytes = self.s.bytes();
            let hi = self.s.hi;
            let inner_start = self.i;
            let limit = (inner_start + 64).min(hi);
            let mut k = inner_start;
            while k < limit && bytes.copy_at(k) != b'*' {
                k += 1;
            }
            if k > inner_start
                && k < limit
                && bytes[k] == b'*'
                && k + n <= hi
                && (n == 1 || bytes.copy_at(k + 1) == b'*')
                && bytes.get(k + n) != Some(&b'*')
                && !matches!(bytes[inner_start], b' ' | b'\t' | b'\n')
                && !matches!(bytes[k - 1], b' ' | b'\t' | b'\n')
                && let Some(inner) = self.s.slice(inner_start..k)
                && let Some(parsed) = self.p.try_parse_plain_inlines(inner)
            {
                self.i = k + n;
                self.word_end = (self.i, true);
                out.push(if n == 1 {
                    Inline::Emph(parsed)
                } else {
                    Inline::Strong(parsed)
                });
                return;
            }
        }
        let construct = Construct::Emphasis(c, n);
        // An emphasis that failed here before runs to the end of the text
        // again, and an active sequence then fails and discards the result.
        if self.sequence.is_some() && self.failed_before(start, construct) {
            self.p.emphasis_failures += 1;
            self.i = self.s.len();
            return;
        }
        let mark = self.buf.len();
        let closed = match n {
            1 => self.one(c, None),
            2 => self.two(c, None),
            _ => self.three(c),
        };
        let failed = !closed && self.i >= self.s.len();
        if failed {
            self.p.emphasis_failures += 1;
            if self.scripts == 0 {
                self.remember_failure(start, construct);
            }
        }
        if destination == InlineDestination::Result {
            if self.buf.len() == mark + 1 {
                if let Some(item) = self.buf.pop() {
                    out.push(item);
                }
            } else {
                out.extend(self.buf.drain(mark..));
            }
        }
    }

    /// Tells whether a word of Pandoc ends at the current position: the
    /// text before it ends with a letter or a digit, or with a full stop
    /// that is not escaped. With `smart`, three full stops are an ellipsis
    /// and not a part of a word (oracle: `._b_` and `...._b_` keep the
    /// underscores, `..._b_` gives an ellipsis and an emphasis).
    pub fn after_word(&self) -> bool {
        if self.word_end.0 == self.i {
            return self.word_end.1;
        }
        let prev = self.prev();
        if prev != Some('.') {
            return is_alnum(prev);
        }
        let dots_start = (self.s.lo..self.i)
            .rev()
            .find(|&k| self.s.byte(k) != Some(b'.'))
            .map_or(self.s.lo, |k| k + 1);
        let backslashes = (self.s.lo..dots_start)
            .rev()
            .take_while(|&k| self.s.byte(k) == Some(b'\\'))
            .count();
        crate::step(self.i - dots_start + backslashes);
        // An escaped full stop is not a part of a word.
        let dots = self.i - dots_start - backslashes % 2;
        dots > 0 && !(self.ext(Extension::Smart) && dots.is_multiple_of(3))
    }

    /// Replaces the buffer from `mark` with `make` of the merged contents.
    fn close_emphasis(&mut self, mark: usize, make: fn(Vec<Inline>) -> Inline) {
        let contents = drain_merged(&mut self.buf, mark);
        self.buf.push(make(contents));
        self.word_end = (self.i, true);
    }

    fn one(&mut self, c: char, prefix: Option<Inline>) -> bool {
        let mark = self.buf.len();
        self.buf.extend(prefix);
        loop {
            if self.i >= self.s.len() {
                let mut t = Text::default();
                t.push(c);
                self.buf.insert_at(mark, Inline::Str(t));
                return false;
            }
            if self.ender_at(self.i, c, 1) {
                if self.peek(1) == Some(c) && !self.ender_at(self.i + 2, c, 1) {
                    self.i += 2;
                    self.two(c, None);
                    continue;
                }
                self.i += 1;
                self.close_emphasis(mark, Inline::Emph);
                return true;
            }
            if self.at_limit() {
                self.literal_to_ender(c, 1);
                continue;
            }
            self.inline_into_buffer();
        }
    }

    fn two(&mut self, c: char, prefix: Option<Inline>) -> bool {
        let mark = self.buf.len();
        self.buf.extend(prefix);
        loop {
            if self.ender_at(self.i, c, 2) {
                self.i += 2;
                self.close_emphasis(mark, Inline::Strong);
                return true;
            }
            if self.i >= self.s.len() {
                let mut t = Text::default();
                t.push(c);
                t.push(c);
                self.buf.insert_at(mark, Inline::Str(t));
                return false;
            }
            if self.at_limit() {
                self.literal_to_ender(c, 2);
                continue;
            }
            self.inline_into_buffer();
        }
    }

    fn three(&mut self, c: char) -> bool {
        let mark = self.buf.len();
        while self.i < self.s.len() && !self.ender_at(self.i, c, 1) {
            if self.at_limit() {
                self.literal_to_ender(c, 1);
                continue;
            }
            self.inline_into_buffer();
        }
        if self.ender_at(self.i, c, 3) {
            self.i += 3;
            self.close_emphasis(mark, |xs| Inline::Strong(vec![Inline::Emph(xs)]));
            return true;
        }
        if self.ender_at(self.i, c, 2) {
            self.i += 2;
            self.word_end = (self.i, true);
            let contents: Vec<Inline> = self.buf.drain(mark..).collect();
            return self.one(c, Some(Inline::Strong(contents)));
        }
        if self.ender_at(self.i, c, 1) {
            self.i += 1;
            self.word_end = (self.i, true);
            let contents: Vec<Inline> = self.buf.drain(mark..).collect();
            return self.two(c, Some(Inline::Emph(contents)));
        }
        let mut t = Text::default();
        t.push(c);
        t.push(c);
        t.push(c);
        self.buf.insert_at(mark, Inline::Str(t));
        false
    }

    pub fn code(&mut self, out: &mut Vec<Inline>) {
        let start = self.i;
        let mut run = 0;
        while self.s.byte(start + run) == Some(b'`') {
            run += 1;
        }
        // An unmatched run gives one literal backtick, and the rest of the
        // run is tried again as a shorter opener.
        for skip in 0..run {
            let n = run - skip;
            let open = start + skip;
            let Some(k) = self.code_closer(open + n - 1, n) else {
                continue;
            };
            let raw = self.slice(open + n, k);
            // Trim leading/trailing ASCII space or newline (newlines become spaces).
            let trimmed = raw.trim_matches([' ', '\n']);
            let body = if trimmed.contains('\n') {
                Text::new(trimmed.replace('\n', " "))
            } else {
                text_from(trimmed)
            };
            self.i = k + n;
            let attr = self.trailing_attr(Extension::InlineCodeAttributes);
            if skip > 0 {
                out.push(Inline::Str(self.text(start, start + skip)));
            }
            if let Some(format) = self.trailing_raw_attr() {
                out.push(Inline::raw_inline(self.p.raw_format(&format, &body), body));
            } else {
                out.push(Inline::code(attr.unwrap_or_default(), body));
            }
            return;
        }
        self.i = start + run;
        out.push(Inline::Str(self.text(start, start + run)));
    }

    fn trailing_raw_attr(&mut self) -> Option<Text> {
        if !self.ext(Extension::RawAttribute) || self.cur_byte() != Some(b'{') {
            return None;
        }
        let mut k = self.i + 1;
        while let Some(c) = self.s.char_at(k) {
            if !c.is_whitespace() {
                break;
            }
            k += c.len_utf8();
        }
        if self.s.byte(k) != Some(b'=') {
            return None;
        }
        let start = k + 1;
        k = start;
        while let Some(c) = self.s.char_at(k) {
            if !(c.is_alphanumeric() || c == '_' || c == '-') {
                break;
            }
            k += c.len_utf8();
        }
        let name_end = k;
        while let Some(c) = self.s.char_at(k) {
            if !c.is_whitespace() {
                break;
            }
            k += c.len_utf8();
        }
        if name_end == start || self.s.byte(k) != Some(b'}') {
            return None;
        }
        let name = self.text(start, name_end);
        self.i = k + 1;
        Some(name)
    }

    pub fn note_crossing(&mut self, crosses: bool) {
        if crosses && self.window == Window::Element && self.sequence.is_none() {
            self.p.crossing_closers += 1;
        }
    }
}
