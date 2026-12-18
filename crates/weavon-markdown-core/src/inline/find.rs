use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

#[inline(always)]
fn next_accepted(
    bytes: &[u8],
    from: usize,
    limit: usize,
    is_candidate: impl Fn(u8) -> bool,
    mut accept: impl FnMut(usize) -> bool,
) -> Option<usize> {
    let mut k = from;
    while k < limit {
        let at = k + bytes[k..limit].iter().position(|&b| is_candidate(b))?;
        if accept(at) {
            return Some(at);
        }
        k = at + 1;
    }
    None
}

impl<'s> Inl<'_, 's> {
    /// Returns the first byte index at or after `from` where `kind` matches.
    pub fn find(&mut self, kind: Find, from: usize) -> Option<usize> {
        let hi = self.s.hi;
        self.widened(|inl| inl.find_in_buffer(kind, from))
            .filter(|k| *k < hi)
    }

    pub fn find_in_buffer(&mut self, kind: Find, from: usize) -> Option<usize> {
        if let Some(slot) = find_slot(kind) {
            let bit = 1u32 << slot;
            let known_empty = {
                let tables = self.ix.tables.borrow();
                if (tables.finds_valid & bit) != 0 {
                    let (start, result) = tables.finds_fast[slot];
                    if from >= start && result.is_none_or(|r| r >= from) {
                        return result;
                    }
                    if result.is_none() && from < start {
                        start
                    } else {
                        self.s.len()
                    }
                } else {
                    self.s.len()
                }
            };
            let result = self.scan_find(kind, from, known_empty);
            let mut tables = self.ix.tables.borrow_mut();
            tables.finds_fast[slot] = (from, result);
            tables.finds_valid |= bit;
            return result;
        }
        let known_empty = {
            let tables = self.ix.tables.borrow();
            match tables.finds_extra.get(&kind) {
                Some(&(start, result)) if from >= start && result.is_none_or(|r| r >= from) => {
                    return result;
                }
                Some(&(start, None)) if from < start => start,
                _ => self.s.len(),
            }
        };
        let result = self.scan_find(kind, from, known_empty);
        self.ix
            .tables
            .borrow_mut()
            .finds_extra
            .insert(kind, (from, result));
        result
    }

    fn scan_find(&self, kind: Find, from: usize, limit: usize) -> Option<usize> {
        let bytes = self.s.bytes();
        let limit = limit.min(self.s.hi);
        if from >= limit {
            return None;
        }
        let region = bytes.at(from..limit);
        let found = match kind {
            Find::Char(c) if c.is_ascii() => {
                let target = c as u8;
                region
                    .iter()
                    .position(|&b| b == target)
                    .map(|rel| from + rel)
            }
            Find::Char(c) => self.s.all.get(from..limit)?.find(c).map(|rel| from + rel),
            Find::QuoteCloser => next_accepted(
                bytes,
                from,
                limit,
                |b| b == b'\'',
                |at| !is_alnum(self.s.char_at(at + 1)),
            ),
            Find::MathBoundary => next_accepted(
                bytes,
                from,
                limit,
                |b| matches!(b, b'$' | b'%' | b'{'),
                |at| !self.escaped(at),
            ),
            Find::MathBrace => next_accepted(
                bytes,
                from,
                limit,
                |b| matches!(b, b'{' | b'}' | b'%'),
                |at| !self.escaped(at),
            ),
            Find::ScriptSpace => next_accepted(
                bytes,
                from,
                limit,
                |b| matches!(b, b' ' | b'\n' | b'\t'),
                |at| !self.escaped(at),
            ),
            Find::DoubleDollar => next_accepted(
                bytes,
                from,
                limit,
                |b| b == b'$',
                |at| self.s.byte(at + 1) == Some(b'$') && !self.escaped(at),
            ),
            Find::BlankLine => next_accepted(
                bytes,
                from,
                limit,
                |b| b == b'\n',
                |at| self.s.byte(at + 1) == Some(b'\n'),
            ),
            Find::DoubleTilde => next_accepted(
                bytes,
                from,
                limit,
                |b| b == b'~',
                |at| self.s.byte(at + 1) == Some(b'~'),
            ),
            Find::DoubleEquals => next_accepted(
                bytes,
                from,
                limit,
                |b| b == b'=',
                |at| self.s.byte(at + 1) == Some(b'='),
            ),
            Find::Unescaped(c) if c.is_ascii() => {
                let target = c as u8;
                next_accepted(bytes, from, limit, |b| b == target, |at| !self.escaped(at))
            }
            Find::Unescaped(c) => {
                let mut k = from;
                let mut hit = None;
                while let Some(rel) = self.s.all.get(k..limit).and_then(|s| s.find(c)) {
                    let at = k + rel;
                    if !self.escaped(at) {
                        hit = Some(at);
                        break;
                    }
                    k = at + c.len_utf8();
                }
                hit
            }
            Find::Space => {
                let mut k = from;
                let mut hit = None;
                while k < limit {
                    let b = bytes[k];
                    if b < 0x80 {
                        if b.is_ascii_whitespace() {
                            hit = Some(k);
                            break;
                        }
                        k += 1;
                    } else if let Some(ch) = self.s.char_at(k) {
                        if ch.is_whitespace() {
                            hit = Some(k);
                            break;
                        }
                        k += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                hit
            }
            Find::Ender(c, n) => {
                let target = c as u8;
                next_accepted(
                    bytes,
                    from,
                    limit,
                    |b| b == target,
                    |at| self.ender_at(at, c, n),
                )
            }
        };
        let scanned = found.map_or(limit - from, |at| at - from + 1);
        crate::step(scanned);
        found
    }

    /// Returns the first byte index at or after `from` where the literal `pat` starts.
    pub fn find_pattern(&mut self, pat: &str, from: usize) -> Option<usize> {
        let end = self.s.hi.checked_sub(pat.len())?;
        self.widened(|inl| inl.find_pattern_in_buffer(pat, from))
            .filter(|k| *k <= end)
    }

    pub fn find_pattern_in_buffer(&mut self, pat: &str, from: usize) -> Option<usize> {
        let tables = Rc::clone(&self.ix.tables);
        if let Some(&(start, result)) = tables.borrow().patterns.get(pat)
            && from >= start
            && result.is_none_or(|r| r >= from)
        {
            return result;
        }
        let limit = match tables.borrow().patterns.get(pat) {
            Some(&(start, None)) if from < start => self
                .s
                .ceil_char_boundary(start.saturating_add(pat.len().saturating_sub(1))),
            _ => self.s.hi,
        };
        let result = self
            .s
            .all
            .get(from..limit)
            .and_then(|haystack| haystack.find(pat))
            .map(|rel| from + rel);
        let scanned = result.map_or(limit.saturating_sub(from), |at| at - from + 1);
        crate::step(scanned);
        tables
            .borrow_mut()
            .patterns
            .insert(text_from(pat), (from, result));
        result
    }
}
