//! Literal inline token boundaries used by the block and inline scans.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use weavon_core::shared::text_from;

use weavon_core::{Extension, Extensions};

use weavon_ast::Text;

use crate::block::{Ln, MATH_ENVIRONMENTS, starts_comment_or_pi};

mod regions;
mod same_line;

pub use regions::BracketRegion;
use same_line::same_line_tokens_stay_on_line;

/// A line index and a byte offset in that line.
pub type Position = (usize, usize);
type Stored = (usize, Reverse<usize>);

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Mark {
    Ticks(usize),
    Byte(u8),
    Unescaped(u8),
    Dollar,
    DoubleDollar,
    CommentEnd,
    MathEnd(usize, u8),
    TitleEnd(u8),
    Visible,
}

/// The active inline syntax and the blank-line rule of the calling block.
#[derive(Clone, Copy, Default)]
pub struct TokenRules {
    pub math: bool,
    pub raw_html: bool,
    pub comment_over_blank: bool,
    pub single_backslash_math: bool,
    pub double_backslash_math: bool,
    pub attributes: bool,
    pub all_symbols_escapable: bool,
    /// A math environment of raw TeX, such as `\begin{align}`, is an inline
    /// literal up to its `\end`.
    pub raw_tex: bool,
}

impl TokenRules {
    /// Takes the token syntax from the reader extensions.
    pub fn from_extensions(exts: Extensions, comment_over_blank: bool) -> Self {
        Self {
            math: exts.contains(Extension::TexMathDollars),
            raw_html: exts.contains(Extension::RawHtml),
            comment_over_blank,
            single_backslash_math: exts.contains(Extension::TexMathSingleBackslash),
            double_backslash_math: exts.contains(Extension::TexMathDoubleBackslash),
            attributes: exts.contains(Extension::BracketedSpans)
                || exts.contains(Extension::InlineCodeAttributes)
                || exts.contains(Extension::LinkAttributes),
            all_symbols_escapable: exts.contains(Extension::AllSymbolsEscapable),
            raw_tex: exts.contains(Extension::RawTex),
        }
    }
}

/// The lines of a slice, starting at line index `at`.
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub lines: &'a [Ln],
    pub at: usize,
}

impl<'a> View<'a> {
    fn text(self, j: usize) -> Option<&'a str> {
        self.lines.get(j.checked_sub(self.at)?).map(Ln::t)
    }

    fn byte(self, (j, i): Position) -> Option<u8> {
        self.text(j)?.as_bytes().get(i).copied()
    }

    fn stored(self, (j, i): Position) -> Stored {
        (
            j,
            Reverse(self.text(j).map_or(0, str::len).saturating_sub(i)),
        )
    }

    fn position(self, (j, Reverse(rest)): Stored) -> Position {
        (j, self.text(j).map_or(0, str::len).saturating_sub(rest))
    }

    fn advance(self, (j, i): Position, n: usize) -> Position {
        (j, i + n)
    }

    /// The index line after the last line of the view.
    fn end(self) -> usize {
        self.at + self.lines.len()
    }
}

/// Delimiter positions read once from a line slice. Failed lookups share the
/// same index, so an unmatched opener does not read the remaining text again.
/// A view of a part of the slice shares the index: an answer past the end
/// of the view is no answer for it.
#[derive(Default)]
pub struct TokenIndex {
    start: usize,
    read: usize,
    /// The positions of each mark that has a slot (see `slot`), in order.
    slots: [Vec<Stored>; SLOTS],
    /// The positions of the backtick runs, by run length.
    ticks: HashMap<usize, Vec<Stored>>,
    blanks: Vec<usize>,
    /// The opening parentheses (after `]`) that have a matching closing parenthesis.
    parens: HashSet<Stored>,
    paren_stack: Vec<(Stored, bool)>,
    /// The unescaped quotes with only white space after them up to the
    /// lines read so far: the first visible byte after them decides whether
    /// they end a link title.
    open_titles: Vec<(u8, Stored)>,
    /// The `\end{name}` markers of TeX, by name: all of them, and the ones
    /// with no TeX comment sign before them on their line.
    tex_ends: HashMap<Text, (Vec<Stored>, Vec<Stored>)>,
    /// The positions of the TeX comment signs of each line.
    tex_signs: HashMap<usize, Vec<usize>>,
}

/// The number of marks that have a slot in `TokenIndex::slots`.
const SLOTS: usize = 17;

/// Returns the slot of `mark` in `TokenIndex::slots`. The index keeps only
/// the bytes that a scan looks for. `Ticks` has its own map and the scan for
/// `Visible` reads the text.
fn slot(mark: Mark) -> Option<usize> {
    Some(match mark {
        Mark::Byte(b'<') => 0,
        Mark::Byte(b'>') => 1,
        Mark::Byte(b'"') => 2,
        Mark::Byte(b'\'') => 3,
        Mark::Byte(b'}') => 4,
        Mark::Unescaped(b'"') => 5,
        Mark::Unescaped(b'\'') => 6,
        Mark::Dollar => 7,
        Mark::DoubleDollar => 8,
        Mark::CommentEnd => 9,
        Mark::MathEnd(1, b')') => 10,
        Mark::MathEnd(1, b']') => 11,
        Mark::MathEnd(2, b')') => 12,
        Mark::MathEnd(2, b']') => 13,
        Mark::TitleEnd(b'"') => 14,
        Mark::TitleEnd(b'\'') => 15,
        Mark::Byte(b']') => 16,
        _ => return None,
    })
}

/// The bytes that `TokenIndex::read_line` looks at. Other bytes only end a
/// run of backslashes.
const SPECIAL: [bool; 256] = {
    let mut table = [false; 256];
    let bytes = b"<>\"'}$\\()`]%";
    let mut k = 0;
    while k < bytes.len() {
        table[bytes[k] as usize] = true;
        k += 1;
    }
    table
};

impl TokenIndex {
    fn prepare(&mut self, view: View<'_>) {
        if view.at < self.start || self.read < view.at {
            *self = Self {
                start: view.at,
                read: view.at,
                ..Self::default()
            };
        }
    }

    fn push(&mut self, mark: Mark, at: Stored) {
        match (mark, slot(mark)) {
            (Mark::Ticks(n), _) => self.ticks.entry(n).or_default().push(at),
            (_, Some(k)) => self.slots[k].push(at),
            _ => debug_assert!(false, "{mark:?} has no slot"),
        }
    }

    fn list(&self, mark: Mark) -> &[Stored] {
        match (mark, slot(mark)) {
            (Mark::Ticks(n), _) => self.ticks.get(&n).map_or(&[][..], Vec::as_slice),
            (_, Some(k)) => &self.slots[k],
            _ => {
                debug_assert!(false, "{mark:?} has no slot");
                &[]
            }
        }
    }

    fn read_line(&mut self, view: View<'_>) -> bool {
        let Some(ln) = view.lines.get(self.read.wrapping_sub(view.at)) else {
            return false;
        };
        let t = ln.t();
        let j = self.read;
        self.read += 1;
        if ln.is_blank()
            || (ln.has_cr() && !t.is_empty() && t.trim_matches([' ', '\t', '\r']).is_empty())
        {
            self.blanks.push(j);
        }
        let bytes = t.as_bytes();
        let at = |i| (j, Reverse(t.len() - i));
        if !self.open_titles.is_empty()
            && let Some(first) = bytes.iter().find(|b| !b.is_ascii_whitespace())
        {
            for (q, quote) in std::mem::take(&mut self.open_titles) {
                if *first == b')' {
                    self.push(Mark::TitleEnd(q), quote);
                }
            }
        }
        let len = bytes.len();
        crate::step(len);
        if !ln.has_token_special() {
            return true;
        }
        let mut i = 0;
        let mut slashes = 0usize;
        let mut commented = false;
        while i < len {
            let start_i = i;
            while i < len && !SPECIAL[usize::from(bytes[i])] {
                i += 1;
            }
            if i != start_i {
                slashes = 0;
            }
            if i >= len {
                break;
            }
            let b = bytes[i];
            let escaped = slashes % 2 == 1;
            if b == b'`' {
                let mut n = 1;
                while bytes.get(i + n) == Some(&b'`') {
                    n += 1;
                }
                self.push(Mark::Ticks(n), at(i));
                i += n;
                slashes = 0;
                continue;
            }
            match b {
                b'<' | b'}' | b']' => self.push(Mark::Byte(b), at(i)),
                b'>' => {
                    if i >= 2 && bytes[i - 2] == b'-' && bytes[i - 1] == b'-' {
                        self.push(Mark::CommentEnd, at(i - 2));
                    }
                    self.push(Mark::Byte(b'>'), at(i));
                }
                b'"' | b'\'' => {
                    self.push(Mark::Byte(b), at(i));
                    if !escaped {
                        self.push(Mark::Unescaped(b), at(i));
                        let after = bytes.get(i + 1..).unwrap_or(&[]);
                        let gap = after.iter().take_while(|c| c.is_ascii_whitespace()).count();
                        crate::step(gap);
                        match after.get(gap) {
                            Some(b')') => self.push(Mark::TitleEnd(b), at(i)),
                            None => self.open_titles.push((b, at(i))),
                            Some(_) => {}
                        }
                    }
                }
                b'$' if !escaped => {
                    self.push(Mark::Dollar, at(i));
                    if bytes.get(i + 1) == Some(&b'$') {
                        self.push(Mark::DoubleDollar, at(i));
                    }
                }
                b'%' if !escaped => {
                    self.tex_signs.entry(j).or_default().push(i);
                    commented = true;
                }
                b'\\' => {
                    if !escaped
                        && let Some(after) = t.get(i..).and_then(|r| r.strip_prefix("\\end{"))
                        && let Some(close) = after.find('}')
                        && let Some(name) = after.get(..close)
                        && !name.is_empty()
                        && !name.contains(['{', '\\'])
                    {
                        let ends = self.tex_ends.entry(text_from(name)).or_default();
                        ends.0.push(at(i));
                        if !commented {
                            ends.1.push(at(i));
                        }
                    }
                    for n in [1, 2] {
                        if bytes
                            .get(i..i + n)
                            .is_some_and(|s| s.iter().all(|c| *c == b'\\'))
                            && let Some(&c @ (b')' | b']')) = bytes.get(i + n)
                        {
                            self.push(Mark::MathEnd(n, c), at(i));
                        }
                    }
                }
                b'(' if !escaped => {
                    let after_bracket = i > 0 && bytes[i - 1] == b']';
                    self.paren_stack.push((at(i), after_bracket));
                }
                b')' if !escaped => {
                    if let Some((open, after_bracket)) = self.paren_stack.pop()
                        && after_bracket
                    {
                        self.parens.insert(open);
                    }
                }
                _ => {}
            }
            slashes = if b == b'\\' { slashes + 1 } else { 0 };
            i += 1;
        }
        true
    }

    /// Returns the first byte at or after `from` that is not a space, a tab
    /// or a carriage return. With `stop_at_blank`, a blank line after the
    /// line of `from` ends the scan. The scan reads the text: the bytes after
    /// an opener are almost never all white space.
    fn next_visible(view: View<'_>, from: Position, stop_at_blank: bool) -> Option<Position> {
        let (mut j, mut i) = if from.0 < view.at { (view.at, 0) } else { from };
        loop {
            let t = view.text(j)?.as_bytes();
            let gap = t
                .get(i..)
                .unwrap_or(&[])
                .iter()
                .take_while(|b| matches!(b, b' ' | b'\t' | b'\r'))
                .count();
            crate::step(gap + 1);
            if i + gap < t.len() {
                return Some((j, i + gap));
            }
            if stop_at_blank && j > from.0 && i == 0 {
                return None;
            }
            (j, i) = (j + 1, 0);
        }
    }

    fn next(
        &mut self,
        view: View<'_>,
        from: Position,
        mark: Mark,
        stop_at_blank: bool,
    ) -> Option<Position> {
        self.prepare(view);
        let after = view.stored(from);
        let result = loop {
            if mark == Mark::Visible {
                break Self::next_visible(view, from, stop_at_blank);
            }
            let list = self.list(mark);
            let k = list.partition_point(|p| *p < after);
            if let Some(&p) = list.get(k) {
                let blank = self.blanks.partition_point(|b| *b <= from.0);
                if p.0 >= view.end()
                    || (stop_at_blank && self.blanks.get(blank).is_some_and(|b| *b < p.0))
                {
                    break None;
                }
                let found = view.position(p);
                // A title end that a shorter view shares can have its
                // parenthesis after the end of the view.
                if matches!(mark, Mark::TitleEnd(_))
                    && self
                        .skip_space(view, view.advance(found, 1))
                        .is_none_or(|after| view.byte(after) != Some(b')'))
                {
                    break None;
                }
                break Some(found);
            }
            if stop_at_blank && self.blanks.last().is_some_and(|b| *b > from.0) {
                break None;
            }
            if !self.read_line(view) {
                break None;
            }
        };
        #[cfg(test)]
        crate::check_cache(&result, || plain_next(view, from, mark, stop_at_blank));
        result
    }

    /// Returns the first `\end{name}` after the content of a math
    /// environment, which starts at `body`. The environment holds blank
    /// lines (oracle: `x \begin{align}a`, ``, `b\end{align} y` is one
    /// paragraph). A TeX comment sign after `body` on its line, or before a
    /// marker on a later line, holds the marker (oracle: `x
    /// \begin{align}%\end{align}`, `\end{align}` ends on line 2).
    fn next_tex_end(&mut self, view: View<'_>, body: Position, name: &str) -> Option<Position> {
        self.prepare(view);
        loop {
            crate::step(1);
            if let Some((all, plain)) = self.tex_ends.get(name) {
                let sign = self
                    .tex_signs
                    .get(&body.0)
                    .and_then(|signs| signs.get(signs.partition_point(|&k| k < body.1)).copied());
                let k = all.partition_point(|p| *p < view.stored(body));
                let on_line = all
                    .get(k)
                    .filter(|p| p.0 == body.0)
                    .map(|&p| view.position(p))
                    .filter(|p| sign.is_none_or(|sign| p.1 < sign));
                let found = on_line.or_else(|| {
                    let k = plain.partition_point(|p| p.0 <= body.0);
                    plain.get(k).map(|&p| view.position(p))
                });
                if let Some(found) = found {
                    return (found.0 < view.end()).then_some(found);
                }
            }
            if !self.read_line(view) {
                return None;
            }
        }
    }

    /// Reads the lines of `view` up to line `j`.
    pub fn read_through(&mut self, view: View<'_>, j: usize) {
        self.prepare(view);
        while self.read <= j && self.read_line(view) {}
    }

    /// Advances the frontier to at least `j` without scanning lines `< j`
    /// that were already consumed by completed blocks.
    pub fn skip_to(&mut self, view: View<'_>, j: usize) {
        self.prepare(view);
        if j > self.read {
            self.read = j;
            self.open_titles.clear();
            self.paren_stack.clear();
        }
    }

    /// Returns the first line that the index has not read.
    pub fn frontier(&self) -> usize {
        self.read
    }

    /// Returns the exclusive end of a literal token at `at`.
    pub fn end(&mut self, view: View<'_>, at: Position, rules: TokenRules) -> Option<Position> {
        let (j, i) = at;
        let bytes = view.text(j)?.as_bytes();
        // Only these bytes start a literal token. The index is a cache, so
        // a check that does not use it needs no `prepare`.
        if !matches!(bytes.get(i)?, b'`' | b'$' | b'\\' | b'<' | b']' | b'{') {
            return None;
        }
        self.prepare(view);
        match *bytes.get(i)? {
            b'`' => {
                let n = bytes.get(i..)?.iter().take_while(|b| **b == b'`').count();
                for len in (1..=n).rev() {
                    if let Some(end) = self.next(view, (j, i + n), Mark::Ticks(len), true) {
                        let end = view.advance(end, len);
                        return Some(self.after_attributes(view, end, rules));
                    }
                }
                Some((j, i + n))
            }
            b'$' if rules.math => {
                let double = bytes.get(i + 1) == Some(&b'$');
                let n = if double { 2 } else { 1 };
                if !double && bytes.get(i + 1).is_none_or(|b| matches!(b, b' ' | b'\t')) {
                    return None;
                }
                let mark = if double {
                    Mark::DoubleDollar
                } else {
                    Mark::Dollar
                };
                let end = self.next(view, (j, i + n), mark, true)?;
                if double {
                    let visible = self.next(view, (j, i + n), Mark::Visible, false)?;
                    if visible >= end {
                        return None;
                    }
                } else {
                    let text = view.text(end.0)?.as_bytes();
                    if end.1 == 0
                        || matches!(text.get(end.1 - 1), None | Some(b' ' | b'\t'))
                        || text.get(end.1 + 1).is_some_and(u8::is_ascii_digit)
                    {
                        return None;
                    }
                }
                Some(view.advance(end, n))
            }
            b'\\' => {
                if rules.raw_tex
                    && let Some(name) = math_environment(view.text(j)?.get(i..)?)
                {
                    let body = (j, i + "\\begin{}".len() + name.len());
                    let end = self.next_tex_end(view, body, name)?;
                    return Some(view.advance(end, "\\end{}".len() + name.len()));
                }
                let n = if rules.double_backslash_math
                    && bytes.get(i + 1) == Some(&b'\\')
                    && matches!(bytes.get(i + 2), Some(b'(' | b'['))
                {
                    2
                } else if rules.single_backslash_math
                    && matches!(bytes.get(i + 1), Some(b'(' | b'['))
                {
                    1
                } else {
                    return None;
                };
                let close = if bytes.get(i + n) == Some(&b'(') {
                    b')'
                } else {
                    b']'
                };
                let end = self.next(view, (j, i + n + 1), Mark::MathEnd(n, close), true)?;
                Some(view.advance(end, n + 1))
            }
            b'<' if rules.raw_html => {
                let rest = view.text(j)?.get(i..)?;
                if starts_comment_or_pi(rest) {
                    let comment = rest.starts_with("<!--");
                    let n = if comment { 4 } else { 2 };
                    let mark = if comment {
                        Mark::CommentEnd
                    } else {
                        Mark::Byte(b'>')
                    };
                    let end = self.next(view, (j, i + n), mark, !rules.comment_over_blank)?;
                    Some(view.advance(end, if comment { 3 } else { 1 }))
                } else {
                    None
                }
            }
            b']' if bytes.get(i + 1) == Some(&b'(') => self.link_end(view, at, rules),
            b'{' if rules.attributes
                && i > 0
                && matches!(bytes.get(i - 1), Some(b']' | b')' | b'`')) =>
            {
                self.attributes_end(view, at, rules)
            }
            _ => None,
        }
    }

    fn after_attributes(&mut self, view: View<'_>, end: Position, rules: TokenRules) -> Position {
        if rules.attributes && view.byte(end) == Some(b'{') {
            self.attributes_end(view, end, rules).unwrap_or(end)
        } else {
            end
        }
    }

    /// Returns the exclusive end of a complete HTML tag, using the same
    /// grammar as `html_tag_len` (including `_` in tag names, valid attribute
    /// names, quoted values via `TokenIndex::next`, and unquoted values that
    /// may contain `=` or quotes).
    pub fn tag_end(&mut self, view: View<'_>, at: Position) -> Option<Position> {
        let rest = view.text(at.0)?.get(at.1..)?;
        let after_lt = rest.strip_prefix('<')?;
        let (closing, body) = match after_lt.strip_prefix('/') {
            Some(b) => (true, b),
            None => (false, after_lt),
        };
        let name_end = body
            .char_indices()
            .take_while(|(_, c)| c.is_alphanumeric() || matches!(c, '-' | ':' | '_'))
            .last()
            .map_or(0, |(i, c)| i + c.len_utf8());
        let name = body.get(..name_end)?;
        if !name.starts_with(char::is_alphabetic)
            || name.ends_with(':')
            || !matches!(
                body.get(name_end..)?.chars().next(),
                None | Some(' ' | '>' | '/' | '\n')
            )
        {
            return None;
        }
        // Fast reject when no closing `>` exists anywhere after `<`.
        self.next(view, view.advance(at, 1), Mark::Byte(b'>'), false)?;
        let mut p = view.advance(at, 1 + usize::from(closing) + name_end);
        loop {
            p = self.skip_tag_space(view, p)?;
            let c = Self::char_at(view, p)?;
            if c == '>' {
                return Some(view.advance(p, 1));
            }
            if c == '/' && view.byte(view.advance(p, 1)) == Some(b'>') {
                return Some(view.advance(p, 2));
            }
            if !(c.is_alphabetic() || c == '_') {
                return None;
            }
            while let Some(ch) = Self::char_at(view, p)
                .filter(|ch| ch.is_alphanumeric() || matches!(ch, '-' | ':' | '_' | '.'))
            {
                p.1 += ch.len_utf8();
                crate::step(1);
            }
            let after = self.skip_tag_space(view, p)?;
            if view.byte(after) == Some(b'=') {
                p = self.skip_tag_space(view, view.advance(after, 1))?;
                if let Some(q @ (b'"' | b'\'')) = view.byte(p) {
                    let end = self.next(view, view.advance(p, 1), Mark::Byte(q), false)?;
                    p = view.advance(end, 1);
                } else {
                    let start = p;
                    while let Some(ch) = Self::char_at(view, p)
                        .filter(|ch| !ch.is_whitespace() && !matches!(ch, '<' | '>'))
                    {
                        p.1 += ch.len_utf8();
                        crate::step(1);
                    }
                    if p == start {
                        return None;
                    }
                }
            } else {
                p = after;
            }
        }
    }

    fn skip_tag_space(&self, view: View<'_>, mut p: Position) -> Option<Position> {
        loop {
            let t = view.text(p.0)?;
            while let Some(c) = t.get(p.1..)?.chars().next().filter(|c| c.is_whitespace()) {
                p.1 += c.len_utf8();
                crate::step(1);
            }
            if p.1 < t.len() {
                return Some(p);
            }
            p = (p.0 + 1, 0);
        }
    }

    fn skip_space(&self, view: View<'_>, mut p: Position) -> Option<Position> {
        loop {
            let t = view.text(p.0)?;
            while t
                .as_bytes()
                .get(p.1)
                .is_some_and(|b| b.is_ascii_whitespace())
            {
                p.1 += 1;
                crate::step(1);
            }
            if p.1 < t.len() {
                return Some(p);
            }
            p = (p.0 + 1, 0);
        }
    }

    fn char_at(view: View<'_>, p: Position) -> Option<char> {
        view.text(p.0)?.get(p.1..)?.chars().next()
    }
}

/// Returns the name of the math environment whose `\begin` starts `s`.
fn math_environment(s: &str) -> Option<&str> {
    let after = s.strip_prefix("\\begin{")?;
    let name = after.get(..after.find('}')?)?;
    MATH_ENVIRONMENTS
        .contains(&name.trim_end_matches('*'))
        .then_some(name)
}

#[cfg(test)]
fn plain_next(view: View<'_>, from: Position, mark: Mark, stop_at_blank: bool) -> Option<Position> {
    for (offset, line) in view.lines.iter().enumerate() {
        let j = view.at + offset;
        if j < from.0 {
            continue;
        }
        let t = line.t();
        if j > from.0 && stop_at_blank && t.trim_matches([' ', '\t', '\r']).is_empty() {
            return None;
        }
        let bytes = t.as_bytes();
        let mut i = 0;
        let mut slashes = 0usize;
        while let Some(&b) = bytes.get(i) {
            let escaped = slashes % 2 == 1;
            let run = if b == b'`' {
                bytes
                    .get(i..)
                    .unwrap_or(&[])
                    .iter()
                    .take_while(|c| **c == b'`')
                    .count()
            } else {
                0
            };
            let matches = match mark {
                Mark::Ticks(n) => run == n && n > 0 && (i == 0 || bytes.get(i - 1) != Some(&b'`')),
                Mark::Byte(c) => b == c,
                Mark::Unescaped(c) => b == c && !escaped,
                Mark::Dollar => b == b'$' && !escaped,
                Mark::DoubleDollar => b == b'$' && bytes.get(i + 1) == Some(&b'$') && !escaped,
                Mark::CommentEnd => bytes.get(i..i + 3) == Some(b"-->"),
                Mark::MathEnd(n, c) => {
                    bytes
                        .get(i..i + n)
                        .is_some_and(|s| s.iter().all(|b| *b == b'\\'))
                        && bytes.get(i + n) == Some(&c)
                }
                Mark::TitleEnd(q) => {
                    b == q && !escaped && {
                        let mut p = (j, i + 1);
                        loop {
                            let Some(line) = view.text(p.0) else {
                                break false;
                            };
                            while line
                                .as_bytes()
                                .get(p.1)
                                .is_some_and(|b| b.is_ascii_whitespace())
                            {
                                p.1 += 1;
                            }
                            if p.1 < line.len() {
                                break view.byte(p) == Some(b')');
                            }
                            p = (p.0 + 1, 0);
                        }
                    }
                }
                Mark::Visible => !matches!(b, b' ' | b'\t' | b'\r'),
            };
            if (j, i) >= from && matches {
                return Some((j, i));
            }
            slashes = if b == b'\\' { slashes + 1 } else { 0 };
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexed_delimiters_match_plain_scans() {
        let parts = [
            "a", "`", "``", "```", "$", "$$", "\\", "\\)", "\\]", "<!--", "-->", "<b", "</div>",
            "\\\\)", "\\\\]", "\\\"", "\"", "'", "(", ")", "{", "}", "]", " ", "\n", "\n\n",
        ];
        let mut state = 20_261_115_u64;
        for _ in 0..5_000 {
            let mut text = String::new();
            for _ in 0..12 {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                text.push_str(parts[(state >> 33) as usize % parts.len()]);
            }
            let lines: Vec<Ln> = text
                .split('\n')
                .enumerate()
                .map(|(j, t)| Ln::new(t, j as u32))
                .collect();
            let view = View {
                lines: &lines,
                at: 0,
            };
            let mut index = TokenIndex::default();
            // A shorter view shares the index that the full view read.
            let shorter = View {
                lines: lines.get(..lines.len() - 1).unwrap_or(&[]),
                at: 0,
            };
            for (j, line) in lines.iter().enumerate() {
                for i in [0, line.t().len() / 2, line.t().len()] {
                    for mark in [
                        Mark::Ticks(1),
                        Mark::Ticks(2),
                        Mark::Ticks(3),
                        Mark::Dollar,
                        Mark::DoubleDollar,
                        Mark::CommentEnd,
                        Mark::Byte(b'>'),
                        Mark::Byte(b']'),
                        Mark::Byte(b'"'),
                        Mark::Unescaped(b'"'),
                        Mark::MathEnd(1, b')'),
                        Mark::MathEnd(2, b']'),
                        Mark::TitleEnd(b'"'),
                        Mark::Visible,
                    ] {
                        for stop in [false, true] {
                            for v in [view, shorter] {
                                if j >= v.end() {
                                    continue;
                                }
                                let actual = index.next(v, (j, i), mark, stop);
                                let plain = plain_next(v, (j, i), mark, stop);
                                assert_eq!(
                                    actual,
                                    plain,
                                    "{text:?} at {j}:{i}, {mark:?}, blank {stop}, {} lines",
                                    v.lines.len()
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
