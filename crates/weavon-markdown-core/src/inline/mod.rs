//! The inline phase: Pandoc's inline grammar for Markdown.

use weavon_core::shared::IntoText as _;

mod delimiters;
mod find;
mod links;
mod lookup;
mod parse;
mod slice;
mod spans;
mod text;

pub use links::{autolink_len, bare_email_len, cite_key, find_cite_key, is_email, split_citations};
pub use text::trim_inlines;
#[cfg(any(test, feature = "test-hooks"))]
pub use text::unescape;
pub use text::{
    AbbreviationEnds, decode_entities, decode_entities_cow, entity_at, is_comment_block,
    is_one_comment, merge, normalize, raw_content, unescape_cow,
};
use text::{SPECIAL_BYTE, drain_merged, join_in_place};
use weavon_ast::slicing::SliceExt as _;

pub use lookup::{Index, Tables, TablesCell, build_plain_table, build_seq_table};
use lookup::{MAX_RETAINED_CODE_RUN_LENGTHS, SEQ_FAST_STOP, find_slot};
pub use slice::Slice;

use crate::block::SPACE;
use std::borrow::Cow;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use weavon_ast::{
    Attr, Block, Citation, CitationMode, Format, Inline, MathType, QuoteType, Target, Text,
};
use weavon_core::Extension;

use crate::block::{Parser, escape_uri_cow};

pub use weavon_core::shared::{FastHashMap, FastHashSet, FxHasher};
pub type MemoMap = FastHashMap<MemoKey, usize>;

/// The format of a marker inline that the parser removes after merging.
const NOTHING: &str = "\u{0}nothing";

/// The number of characters that the raw TeX of one command can use.
pub const RAW_TEX_WINDOW: usize = 1024;

/// Comes before an escaped period in a `Str`, so that the word before it
/// is no abbreviation: Pandoc joins only a word that holds its period.
/// The end of the read removes it. A noncharacter, so that input text
/// holds it only by a rare mistake.
pub const ESCAPED_PERIOD: char = '\u{fdd0}';

/// The format of a raw HTML comment that `{=html}` gave, with
/// `--strip-comments`: it stays (oracle probes), and the end of the read
/// makes it `html` again.
pub const KEPT_HTML: &str = "\u{0}kept-html";

/// What ends a sequence of inlines.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stop {
    DoubleQuote,
    SingleQuote,
    Strikeout,
    Mark,
}

/// The kind of text that a window parse reads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// The text of a block, trimmed at both ends.
    Text,
    /// The text of a link or an image: trimmed, and it ends at a block tag.
    Label,
    /// The text of a bracketed span or an inline note: it keeps its white
    /// space at the ends, and it ends at a block tag.
    Content,
    /// The contents of a native span: it keeps its white space at the ends,
    /// and it ends at a block tag.
    Element,
}

pub struct Inl<'p, 's> {
    pub p: &'p mut Parser,
    pub s: Slice<'s>,
    pub i: usize,
    pub in_link: bool,
    /// The kind of text. Each kind but `Window::Text` ends at the first
    /// block tag that the parse reaches.
    pub window: Window,
    pub depth: usize,
    pub ix: Index,
    /// The number of open superscripts and subscripts.
    pub scripts: usize,
    /// A position where the text before it does not tell whether a word
    /// ends there, and the answer: the end of an emphasis ends a word, the
    /// end of a short script or of a raw TeX command does not (oracle:
    /// `*a*_b_` keeps the underscores, `\foo_b_` gives an emphasis).
    pub word_end: (usize, bool),
    /// The innermost quotation determines which quote can open next.
    pub quote: Option<QuoteType>,
    /// The shared result buffer of emphasis attempts.
    buf: Vec<Inline>,
    /// An empty list with capacity that `inline_into_buffer` reuses, so
    /// that each inline does not make a new list.
    spare: Vec<Inline>,
    /// The current closing sequence and its inline depth.
    sequence: Option<(MemoKey, usize)>,
    /// The most recent successful contents of each nested quote type.
    quote_suffixes: [Option<(MemoKey, usize)>; 2],
    /// The window end and the starts of the last `<` link destination that
    /// found no `>`. A scan from any of these starts stops at the same line end.
    angle_miss: (usize, Range<usize>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InlineDestination {
    Result,
    EmphasisBuffer,
}

/// A construct whose failure the memo keeps.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Construct {
    /// An emphasis opener: the delimiter and the length of its run.
    Emphasis(char, usize),
    /// A quote, script, strikeout or mark opener, by its stop.
    Opener(Stop),
    /// The contents of a delimited sequence from a position, by its stop.
    Contents(Stop),
}

/// The memo key: the construct, its start, and the context flags
/// (`Inl::memo_flags`). The text and the extensions are fixed for one `Inl`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct MemoKey {
    pub at: usize,
    construct: Construct,
    flags: u8,
}

/// A character class that `find` searches for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Find {
    Char(char),
    /// A `'` that can close a single quote.
    QuoteCloser,
    /// An unescaped dollar or percent sign.
    MathBoundary,
    /// An unescaped TeX group delimiter.
    MathBrace,
    /// Unescaped space or newline in a script.
    ScriptSpace,
    /// Two `$` characters.
    DoubleDollar,
    /// A blank line inside the text.
    BlankLine,
    /// Two `~` characters.
    DoubleTilde,
    /// Two `=` characters.
    DoubleEquals,
    /// A character with an even number of backslashes before it.
    Unescaped(char),
    /// A white-space character.
    Space,
    /// A run of the emphasis delimiter that can close an emphasis.
    Ender(char, usize),
}

/// An `\end{name}` in the text, with the TeX comment before it.
#[derive(Clone, Copy, Debug)]
pub struct EnvEnd {
    /// The position of its backslash.
    pub at: usize,
    /// The last `%` before it on its line that no backslash escapes. Raw
    /// TeX that starts before this sign holds the marker in a comment.
    pub comment: Option<usize>,
    /// The index of the next marker of the name with no such sign, or the
    /// length of the list.
    pub next_plain: usize,
}

/// A math span that `math_span` found.
pub struct MathSpan {
    /// The span is `$$…$$`.
    display: bool,
    /// The body, without the dollars.
    body: Range<usize>,
    /// The closing `$` follows a TeX comment line: the body loses its
    /// trailing spaces.
    after_comment: bool,
    /// The position after the closing dollars.
    end: usize,
}

#[derive(Clone, Copy)]
struct MathEnd {
    dollar: usize,
    after_comment: bool,
}

pub fn is_alnum(c: Option<char>) -> bool {
    c.is_some_and(char::is_alphanumeric)
}

pub fn is_space(c: Option<char>) -> bool {
    matches!(c, Some(' ' | '\t' | '\n') | None)
}

impl<'p, 's> Inl<'p, 's> {
    pub fn new(p: &'p mut Parser, s: Slice<'s>, ix: Index, in_link: bool, depth: usize) -> Self {
        let buf = p.emphasis_buffers.pop().unwrap_or_default();
        let spare = p.inline_buffers.pop().unwrap_or_default();
        Inl {
            p,
            i: s.lo,
            s,
            in_link,
            window: Window::Text,
            depth,
            ix,
            scripts: 0,
            word_end: (usize::MAX, false),
            quote: None,
            buf,
            spare,
            sequence: None,
            quote_suffixes: [None; 2],
            angle_miss: (0, 0..0),
        }
    }

    pub fn recycle_buffers(mut self) {
        self.buf.clear();
        self.p.emphasis_buffers.push(self.buf);
        self.spare.clear();
        self.p.inline_buffers.push(self.spare);
        self.ix.memo.clear();
        self.p.memo_buffers.push(self.ix.memo);
    }

    fn memo_key(&self, at: usize, construct: Construct) -> MemoKey {
        MemoKey {
            at,
            construct,
            flags: self.memo_flags(),
        }
    }

    /// Returns true when an earlier attempt of `construct` at `at` failed in
    /// the current context, at the current depth or deeper.
    pub fn failed_before(&self, at: usize, construct: Construct) -> bool {
        if self.ix.memo.is_empty() {
            return false;
        }
        self.ix
            .memo
            .get(&self.memo_key(at, construct))
            .is_some_and(|depth| self.depth <= *depth)
    }

    pub fn remember_failure(&mut self, at: usize, construct: Construct) {
        let depth = self.depth;
        let entry = self
            .ix
            .memo
            .entry(self.memo_key(at, construct))
            .or_default();
        *entry = (*entry).max(depth);
    }
}

impl<'s> Inl<'_, 's> {
    /// Returns the character at byte offset `self.i + byte_offset`.
    /// Callers must pass an offset known to land on a UTF-8 character boundary
    /// (for example after ASCII delimiter bytes).
    #[inline]
    pub fn peek(&self, byte_offset: usize) -> Option<char> {
        self.s.char_at(self.i + byte_offset)
    }

    #[inline]
    pub fn cur(&self) -> Option<char> {
        self.s.char_at(self.i)
    }

    #[inline]
    pub fn cur_byte(&self) -> Option<u8> {
        self.s.byte(self.i)
    }

    #[inline]
    pub fn prev(&self) -> Option<char> {
        self.s.char_before(self.i)
    }

    #[inline(always)]
    pub fn ext(&self, e: Extension) -> bool {
        self.p.ext(e)
    }

    #[inline]
    pub fn starts_with(&self, pat: &str) -> bool {
        self.s.starts_with_at(self.i, pat)
    }

    #[inline]
    pub fn slice(&self, from: usize, to: usize) -> &'s str {
        crate::step(to.saturating_sub(from));
        self.s.slice(from..to).unwrap_or("")
    }

    #[inline]
    pub fn text(&self, from: usize, to: usize) -> Text {
        weavon_core::shared::text_from(self.slice(from, to))
    }

    /// Runs `f` on the whole buffer, so that a table holds for each window.
    pub fn widened<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let (lo, hi) = (self.s.lo, self.s.hi);
        self.s.lo = 0;
        self.s.hi = self.s.all.len();
        let out = f(self);
        self.s.lo = lo;
        self.s.hi = hi;
        out
    }

    /// Returns `k` when it is a match inside the window.
    fn inside(&self, k: u32) -> Option<usize> {
        let k = usize::try_from(k).ok()?;
        (k < self.s.hi && k != u32::MAX as usize).then_some(k)
    }

    fn ender_at(&self, at: usize, c: char, n: usize) -> bool {
        let target = c as u8;
        for k in 0..n {
            if self.s.byte(at + k) != Some(target) {
                return false;
            }
        }
        c == '*' || !self.ext(Extension::IntrawordUnderscores) || !is_alnum(self.s.char_at(at + n))
    }

    fn at_stop(&self, stop: Stop) -> bool {
        match stop {
            Stop::DoubleQuote => self.cur_byte() == Some(b'"'),
            Stop::SingleQuote => self.cur_byte() == Some(b'\'') && !is_alnum(self.peek(1)),
            Stop::Strikeout => self.starts_with("~~"),
            Stop::Mark => self.starts_with("=="),
        }
    }

    pub fn seq(&mut self) -> Vec<Inline> {
        self.seq_into_tracked(Vec::new()).0
    }

    /// Lookahead check for a class-1 byte (`!`, `.`, `-`, `=`) in `seq_into_tracked`.
    #[inline]
    fn is_plain_lookahead(bytes: &[u8], k: usize, hi: usize, flags: u8) -> bool {
        const SMART: u8 = 1 << 0;
        const OLD_DASHES: u8 = 1 << 1;
        const CITATIONS: u8 = 1 << 2;
        const MARK: u8 = 1 << 3;
        match bytes.copy_at(k) {
            b'.' => k + 2 >= hi || bytes.copy_at(k + 1) != b'.' || bytes.copy_at(k + 2) != b'.',
            b'-' => {
                let next = if k + 1 < hi { bytes.copy_at(k + 1) } else { 0 };
                ((flags & CITATIONS) == 0 || next != b'@')
                    && ((flags & SMART) == 0
                        || (next != b'-' && ((flags & OLD_DASHES) == 0 || !next.is_ascii_digit())))
            }
            b'!' => k + 1 >= hi || bytes.copy_at(k + 1) != b'[',
            b'=' => (flags & MARK) == 0 || k + 1 >= hi || bytes.copy_at(k + 1) != b'=',
            _ => false,
        }
    }

    /// Parses inlines into `out`, tracking whether `join_in_place` or
    /// `join_abbreviations` may still have work to do.
    fn seq_into_tracked(&mut self, mut out: Vec<Inline>) -> (Vec<Inline>, bool, bool) {
        let bytes = self.s.bytes();
        let allow_fast = !self.at_limit() && !self.ext(Extension::AutolinkBareUris);
        let smart = self.ext(Extension::Smart);
        let only_dot = self.p.abbreviation_ends.is_only_dot();
        let look_flags = u8::from(smart)
            | (u8::from(smart && self.ext(Extension::OldDashes)) << 1)
            | (u8::from(self.ext(Extension::Citations)) << 2)
            | (u8::from(self.ext(Extension::Mark)) << 3);
        let simple_nl = !self.ext(Extension::HardLineBreaks)
            && !self.ext(Extension::IgnoreLineBreaks)
            && !self.ext(Extension::EastAsianLineBreaks);
        let mut prev_kind = 0u8; // 0 = other, 1 = Str, 2 = ws
        let mut needs_join = false;
        let mut maybe_abbrev = false;
        while self.i < self.s.hi && self.p.can_read() {
            let hi = self.s.hi;
            if allow_fast {
                let seq_table = &self.p.seq_table;
                let b = bytes.copy_at(self.i);
                let cls = seq_table[usize::from(b)];
                if cls == 0 || (cls == 1 && Self::is_plain_lookahead(bytes, self.i, hi, look_flags))
                {
                    let start = self.i;
                    let mut k = start + 1;
                    loop {
                        while k < hi && seq_table[usize::from(bytes.copy_at(k))] == 0 {
                            k += 1;
                        }
                        if k < hi
                            && seq_table[usize::from(bytes[k])] == 1
                            && Self::is_plain_lookahead(bytes, k, hi, look_flags)
                        {
                            k += 1;
                            continue;
                        }
                        break;
                    }
                    self.i = k;
                    crate::step(1 + (k - start));
                    let slice = self.s.all.get(start..k).unwrap_or("");
                    if prev_kind == 1
                        && let Some(Inline::Str(prev)) = out.last_mut()
                    {
                        prev.push_str(slice);
                    } else {
                        out.push(Inline::Str(weavon_core::shared::text_from(slice)));
                        prev_kind = 1;
                    }
                    if smart {
                        let last_b = bytes.copy_at(k - 1);
                        if only_dot {
                            if last_b == b'.' && k < hi && matches!(bytes[k], b' ' | b'\t') {
                                maybe_abbrev = true;
                            }
                        } else if self.p.abbreviation_ends.may_end_ascii(last_b) {
                            maybe_abbrev = true;
                        }
                    }
                    if k + 1 < hi {
                        let sep = bytes.copy_at(k);
                        if sep == b' ' && !matches!(bytes[k + 1], b' ' | b'\t' | b'\n') {
                            self.i = k + 1;
                            crate::step(1);
                            out.push(Inline::Space);
                            prev_kind = 2;
                        } else if sep == b'\n' && simple_nl && !matches!(bytes[k + 1], b' ' | b'\t')
                        {
                            self.i = k + 1;
                            crate::step(1);
                            out.push(Inline::SoftBreak);
                            prev_kind = 2;
                        }
                    }
                    continue;
                }
                if b == b' '
                    && self.i + 1 < hi
                    && !matches!(bytes[self.i + 1], b' ' | b'\t' | b'\n')
                {
                    self.i += 1;
                    crate::step(1);
                    if prev_kind == 2 {
                        needs_join = true;
                    }
                    out.push(Inline::Space);
                    prev_kind = 2;
                    continue;
                }
                if b == b'\n'
                    && simple_nl
                    && self.i + 1 < hi
                    && !matches!(bytes[self.i + 1], b' ' | b'\t')
                {
                    self.i += 1;
                    crate::step(1);
                    if prev_kind == 2 {
                        needs_join = true;
                    }
                    out.push(Inline::SoftBreak);
                    prev_kind = 2;
                    continue;
                }
            }
            let start = self.i;
            let before = out.len();
            self.inline(InlineDestination::Result, &mut out);
            if self.i == start {
                self.i = self.s.next_pos(self.i);
            }
            let added = out.len() - before;
            if added == 1 {
                let kind = text::inline_merge_kind(&out[before]);
                if kind != 0 && kind == prev_kind {
                    needs_join = true;
                }
                match &out[before] {
                    Inline::Str(s) => {
                        if s.is_empty() {
                            needs_join = true;
                        }
                        if smart {
                            maybe_abbrev = true;
                        }
                    }
                    Inline::Emph(_)
                    | Inline::Strong(_)
                    | Inline::Underline(_)
                    | Inline::Strikeout(_)
                    | Inline::Superscript(_)
                    | Inline::Subscript(_)
                    | Inline::Quoted(..)
                        if smart =>
                    {
                        maybe_abbrev = true;
                    }
                    _ => {}
                }
                prev_kind = kind;
            } else if added > 1 {
                needs_join = true;
                if smart {
                    maybe_abbrev = true;
                }
                prev_kind = 0;
            }
        }
        (out, needs_join, maybe_abbrev)
    }

    /// Returns the context flags that change the result of a sequence: inside
    /// a link, inside a superscript or a subscript, inside a single quote,
    /// inside a double quote. Each context has its own bit.
    fn memo_flags(&self) -> u8 {
        u8::from(self.in_link)
            | (u8::from(self.scripts > 0) << 1)
            | (u8::from(self.quote == Some(QuoteType::SingleQuote)) << 2)
            | (u8::from(self.quote == Some(QuoteType::DoubleQuote)) << 3)
    }

    /// Parses inlines up to `stop` and returns them when the stop is found.
    ///
    /// A sequence that starts at a position with the same stop and flags
    /// always ends the same way. When one such sequence finds no stop, each
    /// position where it read an inline is remembered: a sequence that
    /// starts there reads the same inlines. A later sequence that reaches or
    /// starts at one of them fails at once. Thus each position is read at
    /// most one time for each stop.
    pub fn seq_closing(&mut self, stop: Stop) -> Option<Vec<Inline>> {
        let begin = self.i;
        let mut visited = Vec::new();
        // A failed sequence is not in the result, so its note numbers do not count.
        let note_number = self.p.note_number;
        // The contents go into the shared buffer, so that a nested emphasis
        // that fails does not copy its contents into this sequence.
        let mark = self.buf.len();
        let span_mark = self.p.inline_sink.as_ref().map(|sink| sink.entries.len());
        let key = self.memo_key(begin, Construct::Contents(stop));
        let outer = self.sequence.replace((key, self.depth));
        // Reuse a quote suffix only for a direct child of another sequence.
        // With fewer bytes than remaining levels, depth cannot change its end.
        let nested_quote = match (stop, outer) {
            (Stop::SingleQuote | Stop::DoubleQuote, Some((parent, depth)))
                if depth + 1 == self.depth
                    && self.s.hi.saturating_sub(begin)
                        < self.p.max_depth.saturating_sub(self.depth) =>
            {
                Some((usize::from(stop == Stop::DoubleQuote), parent, depth))
            }
            _ => None,
        };
        let found = loop {
            if !self.p.can_read() || self.failed_before(self.i, Construct::Contents(stop)) {
                break false;
            }
            if self.at_stop(stop) {
                break true;
            }
            if self.i >= self.s.len() {
                break false;
            }
            // A failed outer sequence discards this quote. Skip its known
            // suffix when the outer sequence must fail just after its closer.
            if let Some((slot, parent, depth)) = nested_quote
                && let Some((suffix, end)) = self.quote_suffixes[slot]
                && self.i == suffix.at
                && suffix.flags == key.flags
                && self.buf.len() > mark
                && end < self.s.hi
                && self
                    .ix
                    .memo
                    .get(&MemoKey {
                        at: end + 1,
                        ..parent
                    })
                    .is_some_and(|&d| d >= depth)
            {
                self.i = end;
                break true;
            }
            visited.push(self.i);
            if self.at_limit() {
                match self.literal_stop(stop) {
                    Some(end) => self.literal_to(end),
                    None => break false,
                }
                continue;
            }
            self.inline_into_buffer();
        };
        self.sequence = outer;
        if found {
            if let Some((slot, _, _)) = nested_quote {
                self.quote_suffixes[slot] = Some((key, self.i));
            }
            return Some(self.buf.drain(mark..).collect());
        }
        self.buf.truncate(mark);
        if let (Some(len), Some(sink)) = (span_mark, self.p.inline_sink.as_mut()) {
            sink.entries.truncate(len);
        }
        self.p.note_number = note_number;
        self.remember_failure(begin, Construct::Contents(stop));
        for at in visited {
            self.remember_failure(at, Construct::Contents(stop));
        }
        None
    }

    /// Returns true at the depth limit. There `inline` gives each character
    /// as literal text, so a loop only looks for its own closer. The loops
    /// find the closer with `find`, so that the passes of many failed
    /// attempts over the rest of the text do not read each character again.
    fn at_limit(&self) -> bool {
        self.depth >= self.p.max_depth
    }

    /// Appends the text up to `end` to the buffer as one literal `Str`.
    fn literal_to(&mut self, end: usize) {
        if end > self.i {
            let text = self.text(self.i, end);
            self.buf.push(Inline::Str(text));
            self.i = end;
        }
    }

    /// Returns the position of `stop` when the text from here is literal.
    /// The caller checked that the current position is no stop.
    fn literal_stop(&mut self, stop: Stop) -> Option<usize> {
        let from = self.s.next_pos(self.i);
        match stop {
            Stop::DoubleQuote => self.find(Find::Char('"'), from),
            Stop::SingleQuote => self.find(Find::QuoteCloser, from),
            Stop::Strikeout => self.find(Find::DoubleTilde, from),
            Stop::Mark => self.find(Find::DoubleEquals, from),
        }
    }

    /// Moves a literal emphasis loop to the next ender of `n` characters, or
    /// to the end of the text. The caller checked that the current position
    /// is no ender. An active sequence fails at the end of the text and
    /// discards the result, so no text is made for it.
    fn literal_to_ender(&mut self, c: char, n: usize) {
        let from = self.s.next_pos(self.i);
        match self.find(Find::Ender(c, n), from) {
            Some(end) => self.literal_to(end),
            None if self.sequence.is_some() => self.i = self.s.len(),
            None => self.literal_to(self.s.len()),
        }
    }

    /// Parses one inline and appends it to `out`.
    fn inline(&mut self, destination: InlineDestination, out: &mut Vec<Inline>) {
        if !self.p.can_read() {
            self.i = self.s.len();
            return;
        }
        let Some(c) = self.cur() else {
            return;
        };
        crate::step(1);
        if self.at_limit() {
            self.i += c.len_utf8();
            let mut t = Text::default();
            t.push(c);
            out.push(Inline::Str(t));
            return;
        }
        self.depth += 1;
        let (start, before) = (self.i, out.len());
        if matches!(c, '*' | '_') {
            self.enclosure(c, destination, out);
        } else {
            self.inline_inner(c, out);
        }
        self.depth -= 1;
        if let Some(sink) = self.p.inline_sink.as_mut()
            && sink.base == self.s.all.as_ptr() as usize
            && out.len() == before + 1
            && let Some(inline) = out.last()
            && !matches!(inline, Inline::Str(_) | Inline::Space | Inline::SoftBreak)
        {
            sink.entries
                .push((weavon_core::NodeKind::of_inline(inline), start, self.i));
        }
    }

    /// Parses one inline inside an emphasis and appends it to the emphasis buffer.
    fn inline_into_buffer(&mut self) {
        let hi = self.s.hi;
        if self.i < hi
            && !self.at_limit()
            && !self.ext(Extension::AutolinkBareUris)
            && self.p.can_read()
        {
            let bytes = self.s.bytes();
            let b = bytes.copy_at(self.i);
            if !SEQ_FAST_STOP[usize::from(b)] {
                let start = self.i;
                let mut k = start + 1;
                if self.ext(Extension::XCriticmarkup) {
                    while k < hi && !SPECIAL_BYTE[usize::from(bytes.copy_at(k))] && bytes[k] != b'{'
                    {
                        k += 1;
                    }
                } else {
                    while k < hi && !SPECIAL_BYTE[usize::from(bytes.copy_at(k))] {
                        k += 1;
                    }
                }
                self.i = k;
                crate::step(1 + (k - start));
                self.buf.push(Inline::Str(weavon_core::shared::text_from(
                    self.s.all.get(start..k).unwrap_or(""),
                )));
                return;
            }
            if b == b' ' && self.i + 1 < hi && !matches!(bytes[self.i + 1], b' ' | b'\t' | b'\n') {
                self.i += 1;
                crate::step(1);
                self.buf.push(Inline::Space);
                return;
            }
        }
        let start = self.i;
        // A nested call takes an empty list and gives back its own one.
        let mut out = std::mem::take(&mut self.spare);
        self.inline(InlineDestination::EmphasisBuffer, &mut out);
        self.buf.append(&mut out);
        self.spare = out;
        if self.i == start {
            self.i = self.s.next_pos(self.i);
        }
    }

    fn inline_inner(&mut self, c: char, out: &mut Vec<Inline>) {
        let handled = match c {
            ' ' | '\t' => return self.whitespace(out),
            '\n' => return self.newline(out),
            '\\' => return self.escape(out),
            '`' => return self.code(out),
            '[' => self.bracket(false, out),
            '!' if self.peek(1) == Some('[') => {
                if self.ext(Extension::XEmbeds) && (self.p.cold.inline_embed)(self, out) {
                    return;
                }
                let ok = self.bracket(true, out);
                if !ok {
                    self.count_label_notes(self.i + 1);
                }
                ok
            }
            '^' => (self.p.cold.inline_caret)(self, out),
            '~' => (self.p.cold.inline_tilde)(self, out),
            '<' => self.angle(out),
            '$' if self.ext(Extension::TexMathDollars) => self.dollar_math(out),
            '&' => (self.p.cold.inline_entity)(self, out),
            '@' if self.ext(Extension::Citations) || self.ext(Extension::ExampleLists) => {
                (self.p.cold.inline_at_sign)(self, out)
            }
            '"' if self.ext(Extension::Smart) && self.after_word() => {
                self.i += 1;
                return out.push(Inline::Str("\u{201d}".into_text()));
            }
            '"' if self.ext(Extension::Smart) => {
                if !(self.p.cold.inline_double_quoted)(self, out) {
                    self.i += 1;
                    out.push(Inline::Str("\u{201d}".into_text()));
                }
                return;
            }
            '\'' if self.ext(Extension::Smart) => {
                return (self.p.cold.inline_single_quote)(self, out);
            }
            '-' if self.peek(1) == Some('@')
                && self.ext(Extension::Citations)
                && !is_alnum(self.prev()) =>
            {
                (self.p.cold.inline_suppress_cite)(self, out)
            }
            '-' if self.ext(Extension::Smart) => (self.p.cold.inline_dash)(self, out),
            '.' if self.ext(Extension::Smart) && self.starts_with("...") => {
                self.i += 3;
                out.push(Inline::Str("\u{2026}".into_text()));
                true
            }
            '=' if self.ext(Extension::Mark) && self.starts_with("==") => {
                (self.p.cold.inline_mark)(self, out)
            }
            ':' if self.ext(Extension::Emoji) => (self.p.cold.inline_emoji)(self, out),
            '#' if self.ext(Extension::XTags) => (self.p.cold.inline_tag)(self, out),
            '{' if self.ext(Extension::XCriticmarkup) => (self.p.cold.inline_critic)(self, out),
            _ => false,
        };
        if handled {
            return;
        }
        if self.ext(Extension::AutolinkBareUris) && (self.p.cold.inline_bare_uri)(self, out) {
            return;
        }
        self.str_run(out);
    }
}
