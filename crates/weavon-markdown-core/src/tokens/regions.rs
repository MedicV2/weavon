use super::*;
use weavon_ast::slicing::SliceExt as _;

/// Matched multi-line bracket spans for one non-blank paragraph region, cached
/// in `TokenIndex` coordinates and shared across nested containers so later
/// paragraphs reuse the scan in amortized O(1) time without binary searches.
pub struct BracketRegion {
    pub start: usize,
    pub end: usize,
    /// For each opening line `start + idx`, the farthest closing line
    /// `> start + idx` of any matched bracket opened on that line (`0` if none).
    pub max_close: Vec<usize>,
    /// Maximum closing line recorded anywhere in `max_close` (`0` if empty).
    pub max_close_all: usize,
    /// Non-overlapping `(tok_start, tok_end)` ranges of multi-line literal
    /// tokens skipped during the scan, in ascending order.
    pub tainted: Vec<(usize, usize)>,
    tainted_cursor: usize,
    last_at: usize,
}

impl BracketRegion {
    fn empty(start: usize, end: usize) -> Self {
        Self {
            start,
            end,
            max_close: Vec::new(),
            max_close_all: 0,
            tainted: Vec::new(),
            tainted_cursor: 0,
            last_at: start,
        }
    }

    /// Returns whether this cached region can be reused for a paragraph
    /// starting at `line` inside a view ending at `view_end`.
    pub fn covers(&mut self, line: usize, view_end: usize) -> Option<bool> {
        if line < self.start || line >= self.end {
            return None;
        }
        if self.end > view_end && self.max_close_all >= view_end {
            return None;
        }
        Some(!self.is_tainted(line))
    }

    /// Returns whether a multi-line literal token from before `line` crossed
    /// into `line`. Amortized O(1) for non-decreasing `line`.
    pub fn is_tainted(&mut self, line: usize) -> bool {
        if line < self.last_at {
            self.tainted_cursor = 0;
        }
        self.last_at = line;
        while self
            .tainted
            .get(self.tainted_cursor)
            .is_some_and(|&(_, te)| te < line)
        {
            self.tainted_cursor += 1;
            crate::step(1);
        }
        self.tainted
            .get(self.tainted_cursor)
            .is_some_and(|&(ts, _)| ts < line)
    }
}

impl TokenIndex {
    pub(super) fn attributes_end(
        &mut self,
        view: View<'_>,
        at: Position,
        rules: TokenRules,
    ) -> Option<Position> {
        // A missing brace ends the attempt before the attribute grammar runs.
        self.next(view, view.advance(at, 1), Mark::Byte(b'}'), true)?;
        let ident =
            |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.') || !c.is_ascii();
        let mut p = view.advance(at, 1);
        loop {
            p = self.skip_space(view, p)?;
            let c = Self::char_at(view, p)?;
            match c {
                '}' => return Some(view.advance(p, 1)),
                '#' | '.' => {
                    p.1 += 1;
                    let start = p;
                    while let Some(c) = Self::char_at(view, p).filter(|c| ident(*c)) {
                        p.1 += c.len_utf8();
                        crate::step(1);
                    }
                    if p == start {
                        return None;
                    }
                }
                '-' if view
                    .byte(view.advance(p, 1))
                    .is_some_and(|b| b.is_ascii_whitespace() || b == b'}') =>
                {
                    p.1 += 1
                }
                _ => {
                    let start = p;
                    while let Some(c) = Self::char_at(view, p).filter(|c| ident(*c)) {
                        p.1 += c.len_utf8();
                        crate::step(1);
                    }
                    if p == start || view.byte(p) != Some(b'=') {
                        return None;
                    }
                    p.1 += 1;
                    if let Some(q @ (b'"' | b'\'')) = view.byte(p) {
                        let mark = if rules.all_symbols_escapable {
                            Mark::Unescaped(q)
                        } else {
                            Mark::Byte(q)
                        };
                        let end = self.next(view, view.advance(p, 1), mark, true)?;
                        p = view.advance(end, 1);
                    } else {
                        while let Some(c) =
                            Self::char_at(view, p).filter(|c| !c.is_whitespace() && *c != '}')
                        {
                            p.1 += c.len_utf8();
                            if c == '\\'
                                && let Some(c) =
                                    Self::char_at(view, p).filter(|c| c.is_ascii_punctuation())
                            {
                                p.1 += c.len_utf8();
                            }
                            crate::step(1);
                        }
                    }
                }
            }
        }
    }

    pub(super) fn link_end(
        &mut self,
        view: View<'_>,
        at: Position,
        rules: TokenRules,
    ) -> Option<Position> {
        // An inline link cannot cross a blank line, so reading past the next
        // blank line after `at.0` cannot close a valid link.
        while self.blanks.last().is_none_or(|&b| b <= at.0) && self.read_line(view) {}
        let outer = view.advance(at, 1);
        let mut p = self.skip_space(view, view.advance(at, 2))?;
        if view.byte(p) != Some(b'<') && !self.parens.contains(&view.stored(outer)) {
            return None;
        }
        if view.byte(p) == Some(b'<') {
            let end = self.next(view, view.advance(p, 1), Mark::Byte(b'>'), true)?;
            if end.0 != p.0 {
                return None;
            }
            p = view.advance(end, 1);
        } else {
            let mut depth = 0usize;
            loop {
                let Some(c) = view.byte(p) else {
                    let next = self.skip_space(view, (p.0 + 1, 0))?;
                    if matches!(view.byte(next), Some(b'"' | b'\'' | b')')) {
                        p = next;
                        break;
                    }
                    p = next;
                    continue;
                };
                crate::step(1);
                match c {
                    b'\\' => p.1 += 2,
                    b'(' => {
                        depth += 1;
                        p.1 += 1;
                    }
                    b')' if depth == 0 => break,
                    b')' => {
                        depth -= 1;
                        p.1 += 1;
                    }
                    b' ' => {
                        let next = self.skip_space(view, p)?;
                        if matches!(view.byte(next), Some(b'"' | b'\'' | b')')) {
                            p = next;
                            break;
                        }
                        p = next;
                    }
                    _ => p.1 += 1,
                }
            }
        }
        p = self.skip_space(view, p)?;
        if let Some(q @ (b'"' | b'\'')) = view.byte(p) {
            let end = self.next(view, view.advance(p, 1), Mark::TitleEnd(q), true)?;
            p = self.skip_space(view, view.advance(end, 1))?;
        }
        if view.byte(p) != Some(b')') {
            return None;
        }
        let blank = self.blanks.partition_point(|j| *j <= at.0);
        if self.blanks.get(blank).is_some_and(|j| *j < p.0) {
            return None;
        }
        Some(self.after_attributes(view, view.advance(p, 1), rules))
    }

    /// Returns the last line reached by complete tokens that start on line `j`.
    pub fn reach(&mut self, view: View<'_>, mut j: usize, rules: TokenRules) -> usize {
        if let Some(ln) = j.checked_sub(view.at).and_then(|k| view.lines.get(k)) {
            if !ln.has_token_start() {
                return j;
            }
            let t = ln.t();
            if t.len() <= 256 && same_line_tokens_stay_on_line(t, rules) {
                crate::step(t.len());
                return j;
            }
        }
        self.prepare(view);
        let mut i = 0;
        loop {
            let Some(ln) = view.lines.get(j.wrapping_sub(view.at)) else {
                return j;
            };
            if i == 0 && !ln.has_token_start() {
                return j;
            }
            let t = ln.t();
            while i < t.len() {
                crate::step(1);
                // Only these bytes start a token or a tag: `end` and
                // `tag_end` find nothing at another byte.
                let bytes = t.as_bytes();
                if !matches!(bytes.get(i), Some(b'`' | b'$' | b'\\' | b'<' | b']' | b'{')) {
                    let skip = bytes
                        .get(i..)
                        .unwrap_or(&[])
                        .iter()
                        .position(|b| matches!(b, b'`' | b'$' | b'\\' | b'<' | b']' | b'{'))
                        .unwrap_or(t.len() - i);
                    crate::step(skip);
                    i += skip;
                    continue;
                }
                if let Some(end) = self.end(view, (j, i), rules) {
                    (j, i) = end;
                    break;
                }
                if rules.raw_html
                    && t.as_bytes().get(i) == Some(&b'<')
                    && let Some(end) = self.tag_end(view, (j, i))
                {
                    (j, i) = end;
                    break;
                }
                i += if t.as_bytes().get(i) == Some(&b'\\') {
                    2
                } else {
                    1
                };
            }
            if view.text(j).is_none_or(|t| i >= t.len()) {
                return j;
            }
        }
    }

    /// Scans the non-blank paragraph region starting at `start` of `view` and
    /// records for each opening line `o` the farthest closing line `c > o` of
    /// any matched bracket opened on line `o`, skipping literal inline tokens
    /// (escapes, code spans with attributes, `$`/`$$` math, HTML comments/PIs,
    /// and inline HTML tags).
    pub fn bracket_region(
        &mut self,
        view: View<'_>,
        start: usize,
        rules: TokenRules,
    ) -> BracketRegion {
        self.prepare(view);
        if self
            .next(view, (start, 0), Mark::Byte(b']'), false)
            .is_none()
        {
            return BracketRegion::empty(start, view.end());
        }
        let scan_rules = TokenRules {
            comment_over_blank: true,
            ..rules
        };
        let mut stack: Vec<usize> = Vec::new();
        let mut max_close: Vec<usize> = Vec::new();
        let mut max_close_all: usize = 0;
        let mut tainted: Vec<(usize, usize)> = Vec::new();
        let mut j = start;
        let mut i = 0usize;
        while let Some(t) = view.text(j) {
            if i == 0 && j > start && view.lines.get(j - view.at).is_some_and(Ln::is_blank) {
                break;
            }
            let bytes = t.as_bytes();
            while i < bytes.len() {
                crate::step(1);
                match bytes[i] {
                    b'\\' => {
                        i += 2;
                    }
                    b'[' => {
                        stack.push(j);
                        i += 1;
                    }
                    b']' => {
                        if let Some(open) = stack.pop()
                            && open < j
                        {
                            let idx = open - start;
                            if idx >= max_close.len() {
                                max_close.resize(idx + 1, 0);
                            }
                            if j > max_close.copy_at(idx) {
                                max_close[idx] = j;
                            }
                            if j > max_close_all {
                                max_close_all = j;
                            }
                        }
                        i += 1;
                    }
                    b'`' | b'$' => {
                        if let Some(end) = self.end(view, (j, i), scan_rules) {
                            if end.0 > j {
                                tainted.push((j, end.0));
                            }
                            (j, i) = end;
                            break;
                        }
                        i += 1;
                    }
                    b'<' if scan_rules.raw_html => {
                        if let Some(end) = self.end(view, (j, i), scan_rules) {
                            if end.0 > j {
                                tainted.push((j, end.0));
                            }
                            (j, i) = end;
                            break;
                        }
                        let rest = t.get(i..).unwrap_or("");
                        if !crate::block::is_block_tag_name(rest)
                            && let Some(end) = self.tag_end(view, (j, i))
                        {
                            if end.0 > j {
                                tainted.push((j, end.0));
                            }
                            (j, i) = end;
                            break;
                        }
                        i += 1;
                    }
                    _ => {
                        let skip = bytes[i + 1..]
                            .iter()
                            .position(|b| matches!(b, b'\\' | b'[' | b']' | b'`' | b'$' | b'<'))
                            .map_or(bytes.len() - i, |k| k + 1);
                        let extra = skip.saturating_sub(1);
                        crate::step(extra);
                        i += skip;
                    }
                }
            }
            if view.text(j).is_none_or(|t| i >= t.len()) {
                j += 1;
                i = 0;
            }
        }
        BracketRegion {
            start,
            end: j,
            max_close,
            max_close_all,
            tainted,
            tainted_cursor: 0,
            last_at: start,
        }
    }
}
