//! Cold HTML text helpers: smart punctuation, TeX math, raw TeX scanning,
//! legacy CP1252 remapping, and attribute number/CSS/URI utilities.

use std::collections::HashMap;
use std::rc::Rc;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

use weavon_ast::{Format, Inline, MathType, QuoteType, Text};
use weavon_core::shared::is_haskell_alphanum;
use weavon_core::{Extension, Extensions};
use weavon_tagsoup::is_haskell_alpha;

mod math;
mod scan;

use math::{MATH_ENVIRONMENTS, MATH_KINDS, MathEnd};
use scan::{
    blank_lines, brace_ends, count_tex_step, next_closes, number_end, skip_spaces,
    starts_blank_line,
};
pub use scan::{read_decimal, read_integer};

/// How a text token becomes inlines.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TextMode {
    /// Words, spaces and soft breaks.
    Normal,
    /// Inside `pre`: a newline is a line break and a space is a no-break space.
    Pre,
    /// An attribute value: as `Normal`, but without `legacy_character`.
    Attribute,
}

/// The white space characters of HTML text for Pandoc. A form feed and a
/// no-break space are parts of a word.
#[inline]
pub fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// Minimal `Inlines` monoid wrapper over a borrowed `Vec<Inline>` for cold text conversion.
struct Inlines(Vec<Inline>);

impl Inlines {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn push(&mut self, inline: Inline) {
        push_inline(&mut self.0, inline);
    }

    fn into_exact(self) -> Vec<Inline> {
        self.0
    }
}

fn push_inline(vec: &mut Vec<Inline>, inline: Inline) {
    let Some(last) = vec.last_mut() else {
        vec.push(inline);
        return;
    };
    match (last, inline) {
        (Inline::Space, Inline::Space)
        | (Inline::SoftBreak, Inline::Space | Inline::SoftBreak)
        | (Inline::LineBreak, Inline::Space | Inline::SoftBreak) => {}
        (last @ Inline::Space, Inline::SoftBreak) => *last = Inline::SoftBreak,
        (last @ (Inline::Space | Inline::SoftBreak), Inline::LineBreak) => {
            *last = Inline::LineBreak;
        }
        (Inline::Str(a), Inline::Str(b)) => a.push_str(&b),
        (Inline::Emph(a), Inline::Emph(b))
        | (Inline::Underline(a), Inline::Underline(b))
        | (Inline::Strong(a), Inline::Strong(b))
        | (Inline::Subscript(a), Inline::Subscript(b))
        | (Inline::Superscript(a), Inline::Superscript(b))
        | (Inline::Strikeout(a), Inline::Strikeout(b)) => a.extend(b),
        (_, inline) => vec.push(inline),
    }
}

/// Converts a text token via the full `Special` path (Pre mode, smart quotes,
/// TeX math, raw TeX, or legacy CP1252 bytes) and merges into `out`.
pub fn convert_text_cold(
    text: &str,
    mode: TextMode,
    extensions: Extensions,
    context: Option<QuoteType>,
    out: &mut Vec<Inline>,
) {
    let chars: Rc<[char]> = text.chars().collect();
    let mut special = Special::new(extensions, Rc::clone(&chars), 0);
    special.context = context;
    special.mode = mode;
    let mut local = Inlines(std::mem::take(out));
    convert(&chars, mode, &mut special, 0, &mut local);
    *out = local.0;
}

/// The largest number of quotations inside quotations that the `smart`
/// extension reads in one text. A deeper quotation mark is a plain mark.
const MAX_QUOTE_DEPTH: usize = 16;

/// The characters U+0080 to U+009F of text are the characters of Windows
/// code page 1252 with the same byte, as for Pandoc. A byte that the code page
/// does not define gives `?`.
fn legacy_character(c: char) -> char {
    #[rustfmt::skip]
    const CP1252: [char; 32] = [
        '\u{20ac}', '?', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}',
        '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '?', '\u{17d}', '?',
        '?', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}',
        '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '?', '\u{17e}', '\u{178}',
    ];
    match u32::from(c).checked_sub(0x80) {
        Some(offset) => CP1252.get(offset as usize).copied().unwrap_or(c),
        None => c,
    }
}

fn convert(chars: &[char], mode: TextMode, special: &mut Special, depth: usize, out: &mut Inlines) {
    let legacy = |c: char| {
        if mode == TextMode::Attribute {
            c
        } else {
            legacy_character(c)
        }
    };
    let mut index = 0;
    let mut word = Text::default();
    let flush = |word: &mut Text, out: &mut Inlines| {
        if !word.is_empty() {
            out.push(Inline::Str(std::mem::take(word)));
        }
    };
    while let Some(&c) = chars.get(index) {
        if mode == TextMode::Pre && !special.starts(c) {
            index += 1;
            match c {
                '\n' => {
                    flush(&mut word, out);
                    out.push(Inline::LineBreak);
                }
                ' ' => word.push('\u{a0}'),
                _ => word.push(legacy(c)),
            }
            continue;
        }
        if is_space(c) {
            flush(&mut word, out);
            let mut newline = false;
            while let Some(&next) = chars.get(index).filter(|next| is_space(**next)) {
                newline |= next == '\n';
                index += 1;
            }
            out.push(if newline {
                Inline::SoftBreak
            } else {
                Inline::Space
            });
            continue;
        }
        if special.starts(c)
            && let Some((inline, next)) = special.parse(chars, index, depth)
        {
            flush(&mut word, out);
            out.push(inline);
            index = next;
            continue;
        }
        word.push(legacy(c));
        index += 1;
    }
    flush(&mut word, out);
}

const MAX_BRACKET_FAILURES: usize = 16;

/// The extensions that give a character of a text token a special meaning,
/// and the searches that failed in this text. A search for a closing
/// delimiter that reaches the end of the text fails for each later start
/// too, so it is not made a second time.
struct Special {
    extensions: Extensions,
    dollars: bool,
    single_backslash: bool,
    double_backslash: bool,
    raw_tex: bool,
    smart: bool,
    /// For each math delimiter kind: a content start before this index
    /// fails, because an earlier search failed at this index.
    math_failed_until: [usize; MATH_KINDS],
    /// For each `{` of the text, the index of its `}`. Made on first use.
    brace_ends: Option<Vec<Option<usize>>>,
    blank_lines: Option<Vec<usize>>,
    /// The end of each math search, by delimiter kind, index and whether an
    /// escape led to the index. A later search that reaches the same state
    /// has the same end, so each state is scanned once.
    math_ends: HashMap<(usize, usize, bool), MathEnd>,
    /// The `[` groups without an end that a `\ref` search found.
    bracket_failures: usize,
    scans: ArgumentScans,
    /// Test builds only: forget `scans` before each `\ref`, as the scan
    /// without a memory does.
    #[cfg(test)]
    plain: bool,
    no_environment_end: Vec<&'static str>,
    /// For each index of the text, the index of the first `}` at or after
    /// it. Made on first use.
    next_closes: Option<Vec<Option<usize>>>,
    /// The close of each quotation of the whole text token. Made on first use.
    quote_closes: Option<Rc<QuoteCloses>>,
    /// The innermost quotation around this text.
    context: Option<QuoteType>,
    /// The character after the end of this text, in the text around it.
    next: Option<char>,
    /// The mode of the text, also for the text inside a quotation.
    mode: TextMode,
    /// The whole text token, and the index of this text in it. A quotation
    /// search reads the whole token, because a nested quotation can end
    /// after the end of the quotation around it.
    full: Rc<[char]>,
    offset: usize,
}

/// The results of the `\ref` argument scans of one text, for each index that
/// a scan passed. A scan from an index has one result, so a later command
/// whose scan reaches the index stops there.
#[derive(Default)]
struct ArgumentScans {
    /// For an index inside a `[` group: the index after its `]`, or `None`.
    bracket_ends: HashMap<usize, Option<usize>>,
    /// For a `[`: the end of the run of bracket groups from it, and whether
    /// the run stops at a group without an end.
    bracket_runs: HashMap<usize, (usize, bool)>,
    /// For the index after the bracket groups: the end of the number and the
    /// brace groups, or `None` when a brace group has no end.
    tails: HashMap<usize, Option<usize>>,
}

impl Special {
    fn new(extensions: Extensions, full: Rc<[char]>, offset: usize) -> Self {
        Special {
            extensions,
            dollars: extensions.contains(Extension::TexMathDollars),
            single_backslash: extensions.contains(Extension::TexMathSingleBackslash),
            double_backslash: extensions.contains(Extension::TexMathDoubleBackslash),
            raw_tex: extensions.contains(Extension::RawTex),
            smart: extensions.contains(Extension::Smart),
            math_failed_until: [0; MATH_KINDS],
            brace_ends: None,
            blank_lines: None,
            math_ends: HashMap::new(),
            bracket_failures: 0,
            scans: ArgumentScans::default(),
            #[cfg(test)]
            plain: false,
            no_environment_end: Vec::new(),
            next_closes: None,
            quote_closes: None,
            context: None,
            next: None,
            mode: TextMode::Normal,
            full,
            offset,
        }
    }

    fn starts(&self, c: char) -> bool {
        match c {
            '$' => self.dollars,
            '\\' => self.single_backslash || self.double_backslash || self.raw_tex,
            '-' | '.' | '\'' | '"' => self.smart,
            _ => false,
        }
    }

    /// Parses a special construct at `index`. Returns the inline and the index after it.
    fn parse(&mut self, chars: &[char], index: usize, depth: usize) -> Option<(Inline, usize)> {
        match chars.get(index)? {
            '$' => self.dollar_math(chars, index),
            '\\' => {
                let mut found = None;
                if self.double_backslash {
                    found = self.backslash_math(chars, index, 2);
                }
                if found.is_none() && self.single_backslash {
                    found = self.backslash_math(chars, index, 1);
                }
                if found.is_none() && self.raw_tex {
                    found = self.raw_tex(chars, index);
                }
                found
            }
            _ => self.smart_punctuation(chars, index, depth),
        }
    }

    /// A command whose name starts with `ref` or `eqref`, with its arguments,
    /// and a math environment
    /// `\begin{name}...\end{name}`, as raw TeX.
    fn raw_tex(&mut self, chars: &[char], index: usize) -> Option<(Inline, usize)> {
        let mut at = index + 1;
        while chars.get(at).is_some_and(|&c| is_haskell_alpha(c)) {
            at += 1;
        }
        let name = collect(chars, index + 1, at);
        let end = if name == "begin" {
            self.environment(chars, at)?
        } else if name.starts_with("ref") || name.starts_with("eqref") {
            at = skip_spaces(chars, at);
            if chars.get(at) == Some(&'*') {
                at += 1;
            }
            if name == "refname" {
                skip_spaces(chars, at)
            } else {
                self.reference_arguments(chars, at)?
            }
        } else {
            return None;
        };
        let raw = Inline::raw_inline(Format::new("tex"), collect(chars, index, end));
        Some((raw, end))
    }

    /// Returns the end of the arguments of `\ref` that start at `at`, after
    /// the optional star. The arguments are spaces, groups in brackets with
    /// the spaces after each, an optional number, and then adjacent groups in
    /// braces. A brace group without an end fails. After a tab, no group
    /// follows.
    fn reference_arguments(&mut self, chars: &[char], mut at: usize) -> Option<usize> {
        let start = at;
        at = skip_spaces(chars, at);
        if chars.get(start..at).is_some_and(|run| run.contains(&'\t')) {
            return Some(at);
        }
        #[cfg(test)]
        if self.plain {
            self.scans = ArgumentScans::default();
        }
        if chars.get(at) == Some(&'[') && self.bracket_failures < MAX_BRACKET_FAILURES {
            let (end, failed) = self.bracket_run(chars, at);
            self.bracket_failures += usize::from(failed);
            at = end;
        }
        self.argument_tail(chars, at)
    }

    /// Returns the end of the bracket groups from the `[` at `start`, each
    /// with the spaces after it, and whether a group without an end stops
    /// the run.
    fn bracket_run(&mut self, chars: &[char], start: usize) -> (usize, bool) {
        let mut at = start;
        let mut visited = Vec::new();
        let run = loop {
            if let Some(run) = self.scans.bracket_runs.get(&at) {
                break *run;
            }
            if chars.get(at) != Some(&'[') {
                break (at, false);
            }
            count_tex_step();
            visited.push(at);
            match self.bracket_end(chars, at) {
                Some(end) => at = skip_spaces(chars, end),
                None => break (at, true),
            }
        };
        for at in visited {
            self.scans.bracket_runs.insert(at, run);
        }
        run
    }

    /// Returns the end of the optional number and the adjacent brace groups
    /// at `start`, or `None` when a brace group has no end.
    fn argument_tail(&mut self, chars: &[char], start: usize) -> Option<usize> {
        let mut at = number_end(chars, start).unwrap_or(start);
        let mut visited = vec![start];
        let end = loop {
            if let Some(end) = self.scans.tails.get(&at) {
                break *end;
            }
            count_tex_step();
            if chars.get(at) != Some(&'{') {
                break Some(at);
            }
            visited.push(at);
            match self.brace_end(chars, at) {
                Some(next) => at = next,
                None => break None,
            }
        };
        for at in visited {
            self.scans.tails.insert(at, end);
        }
        end
    }

    /// Returns the index after the `}` that closes the `{` at `at`.
    fn brace_end(&mut self, chars: &[char], at: usize) -> Option<usize> {
        let ends = self.brace_ends.get_or_insert_with(|| brace_ends(chars));
        ends.get(at).copied().flatten().map(|end| end + 1)
    }

    fn math_group_end(&mut self, chars: &[char], open: usize) -> Option<usize> {
        let end = self.brace_end(chars, open)?;
        let lines = self.blank_lines.get_or_insert_with(|| blank_lines(chars));
        (lines.get(end) == lines.get(open)).then_some(end)
    }

    /// Returns the index after the `]` that closes the `[` at `at`. A brace
    /// group and an escaped character inside are skipped.
    fn bracket_end(&mut self, chars: &[char], open: usize) -> Option<usize> {
        let mut at = open + 1;
        let mut visited = Vec::new();
        let end = loop {
            if let Some(end) = self.scans.bracket_ends.get(&at) {
                break *end;
            }
            count_tex_step();
            visited.push(at);
            match chars.get(at) {
                None => break None,
                Some(']') => break Some(at + 1),
                Some('{') => match self.brace_end(chars, at) {
                    Some(next) => at = next,
                    None => break None,
                },
                Some('\\') => at += 2,
                Some(_) => at += 1,
            }
        };
        for at in visited {
            self.scans.bracket_ends.insert(at, end);
        }
        end
    }

    /// Returns the end of a math environment after `\begin` at `at`: spaces,
    /// `{name}` with a name of `MATH_ENVIRONMENTS`, and the content up to the
    /// first `\end{name}`, in which a backslash escapes the next character.
    fn environment(&mut self, chars: &[char], mut at: usize) -> Option<usize> {
        while matches!(chars.get(at), Some(' ' | '\t')) {
            at += 1;
        }
        if chars.get(at) != Some(&'{') {
            return None;
        }
        count_tex_step();
        let name_end = self
            .next_closes
            .get_or_insert_with(|| next_closes(chars))
            .get(at)
            .copied()
            .flatten()?;
        let name = collect(chars, at + 1, name_end);
        let name = *MATH_ENVIRONMENTS.iter().find(|known| **known == name)?;
        if self.no_environment_end.contains(&name) {
            return None;
        }
        let closer: Vec<char> = name.chars().collect();
        let mut at = name_end + 1;
        while let Some(&c) = chars.get(at) {
            if c != '\\' {
                at += 1;
                continue;
            }
            if chars.get(at + 1..at + 4) == Some(&['e', 'n', 'd']) {
                let mut brace = at + 4;
                while chars.get(brace).is_some_and(|c| is_space(*c)) {
                    brace += 1;
                }
                let name_start = brace + 1;
                let name_end = name_start + closer.len();
                if chars.get(brace) == Some(&'{')
                    && chars.get(name_start..name_end) == Some(closer.as_slice())
                    && chars.get(name_end) == Some(&'}')
                {
                    return Some(name_end + 1);
                }
            }
            at += 2;
        }
        self.no_environment_end.push(name);
        None
    }

    /// Dashes, ellipses and quotation marks of the `smart` extension.
    fn smart_punctuation(
        &mut self,
        chars: &[char],
        index: usize,
        depth: usize,
    ) -> Option<(Inline, usize)> {
        let at = |offset: usize| chars.get(index + offset).copied();
        let text = |text: &str, length: usize| Some((Inline::Str(text_from(text)), index + length));
        match at(0)? {
            '-' if at(1) == Some('-') && at(2) == Some('-') => text("\u{2014}", 3),
            '-' if at(1) == Some('-') => text("\u{2013}", 2),
            '.' if at(1) == Some('.') && at(2) == Some('.') => text("\u{2026}", 3),
            quote @ ('\'' | '"') => self.smart_quote(chars, index, quote, depth),
            _ => None,
        }
    }

    /// A quotation inside one text token, or a single typographic quote
    /// mark. A mark opens a quotation after the start, white space or other
    /// punctuation that `smart` reads, before a character that is not white
    /// space, and outside a quotation of its kind. The first double mark
    /// after it closes; the first single mark that no letter or digit follows
    /// closes, but not directly after the open mark.
    /// An open mark without a close is a left double mark or an apostrophe.
    fn smart_quote(
        &mut self,
        chars: &[char],
        index: usize,
        quote: char,
        depth: usize,
    ) -> Option<(Inline, usize)> {
        let before = index.checked_sub(1).and_then(|at| chars.get(at)).copied();
        let after = chars.get(index + 1).copied().or(self.next);
        let kind = if quote == '"' {
            QuoteType::DoubleQuote
        } else {
            QuoteType::SingleQuote
        };
        let opens = opens_after(before)
            && after.is_some_and(|c| !is_space(c))
            && self.context != Some(kind);
        if opens && depth < MAX_QUOTE_DEPTH {
            let table = match &self.quote_closes {
                Some(table) => Rc::clone(table),
                None => {
                    let table = Rc::new(QuoteCloses::new(&self.full, &self.construct_ends()));
                    self.quote_closes = Some(Rc::clone(&table));
                    table
                }
            };
            if let Some(end) = table
                .close(self.offset + index, quote)
                .map(|close| close - self.offset)
                .filter(|end| *end < chars.len())
            {
                let mut inner = Inlines::new();
                let body = chars.get(index + 1..end).unwrap_or_default();
                let mut special = Special::new(
                    self.extensions,
                    Rc::clone(&self.full),
                    self.offset + index + 1,
                );
                special.quote_closes = Some(table);
                special.context = Some(kind);
                special.next = Some(quote);
                special.mode = self.mode;
                convert(body, self.mode, &mut special, depth + 1, &mut inner);
                return Some((Inline::Quoted(kind, inner.into_exact()), end + 1));
            }
        }
        let mark = match (quote, opens) {
            ('"', true) => "\u{201c}",
            ('"', false) => "\u{201d}",
            _ => "\u{2019}",
        };
        Some((Inline::Str(text_from(mark)), index + 1))
    }
}

impl Special {
    /// For each index of the whole text token at which math or raw TeX
    /// starts, the index after it. The constructs are read from the start in
    /// order, as the conversion reads them, so an index inside a construct
    /// has no entry. A quotation mark inside a construct does not close a
    /// quotation.
    fn construct_ends(&self) -> Vec<Option<usize>> {
        let full = Rc::clone(&self.full);
        let mut special = Special::new(self.extensions, Rc::clone(&full), 0);
        special.smart = false;
        let mut ends = vec![None; full.len()];
        let mut at = 0;
        while let Some(&c) = full.get(at) {
            let end = special
                .starts(c)
                .then(|| special.parse(&full, at, 0))
                .flatten()
                .map(|(_, end)| end);
            if let Some(slot) = ends.get_mut(at) {
                *slot = end;
            }
            at = end.unwrap_or(at + 1);
        }
        ends
    }
}

/// Whether a quotation mark can open after `before`: the start, white
/// space, or a character at which the inline parser of Pandoc stops.
fn opens_after(before: Option<char>) -> bool {
    before.is_none_or(|c| {
        is_space(c)
            || matches!(
                c,
                '-' | '.'
                    | '$'
                    | '\\'
                    | '\''
                    | '"'
                    | '\u{201c}'
                    | '\u{201d}'
                    | '\u{2018}'
                    | '\u{2019}'
            )
    })
}

/// Whether the mark at `at` can open a quotation of its kind inside a
/// quotation of the other kind.
fn opens_inside(chars: &[char], at: usize) -> bool {
    let before = at.checked_sub(1).and_then(|before| chars.get(before));
    opens_after(before.copied()) && chars.get(at + 1).is_some_and(|c| !is_space(*c))
}

/// For each mark of a text that opens a quotation, the index of its close
/// mark. A quotation of the other kind inside it is skipped, so that its
/// marks do not close the outer quotation; such a nested quotation can end
/// after the end of the quotation around it, and then that one has no close.
/// Math and raw TeX are skipped too.
pub(crate) struct QuoteCloses {
    /// `walk[kind][at]`: the close mark of kind `kind` (0 double, 1 single)
    /// that a search from `at` finds.
    walk: [Vec<Option<usize>>; 2],
    chars_len: usize,
    single_closes: Vec<bool>,
}

impl QuoteCloses {
    fn new(chars: &[char], construct_ends: &[Option<usize>]) -> Self {
        let length = chars.len();
        let closes = |at: usize, quote: char| {
            chars.get(at) == Some(&quote)
                && (quote == '"' || !chars.get(at + 1).is_some_and(|&c| is_haskell_alphanum(c)))
        };
        let single_closes: Vec<bool> = (0..=length).map(|at| closes(at, '\'')).collect();
        let mut walk = [vec![None; length + 1], vec![None; length + 1]];
        for at in (0..length).rev() {
            for (kind, quote, other) in [(0, '"', 1), (1, '\'', 0)] {
                let found = if closes(at, quote) {
                    Some(at)
                } else if let Some(end) = construct_ends.get(at).copied().flatten() {
                    walk.at(kind).get(end).copied().flatten()
                } else {
                    let other_mark = if other == 0 { '"' } else { '\'' };
                    let nested = (chars.get(at) == Some(&other_mark) && opens_inside(chars, at))
                        .then(|| Self::close_in(&walk, &single_closes, at, other))
                        .flatten();
                    let next = nested.map_or(at + 1, |close| close + 1);
                    walk.at(kind).get(next).copied().flatten()
                };
                walk[kind][at] = found;
            }
        }
        QuoteCloses {
            walk,
            chars_len: length,
            single_closes,
        }
    }

    fn close_in(
        walk: &[Vec<Option<usize>>; 2],
        single_closes: &[bool],
        at: usize,
        kind: usize,
    ) -> Option<usize> {
        // A single quotation is not empty.
        if kind == 1 && single_closes.get(at + 1).copied().unwrap_or(false) {
            return None;
        }
        walk.at(kind).get(at + 1).copied().flatten()
    }

    /// The index of the close mark of the quotation that the mark `quote` at
    /// `at` opens.
    fn close(&self, at: usize, quote: char) -> Option<usize> {
        let kind = usize::from(quote == '\'');
        (at < self.chars_len)
            .then(|| Self::close_in(&self.walk, &self.single_closes, at, kind))
            .flatten()
    }
}

#[cfg(test)]
thread_local! {
    /// The steps of the math searches on this thread.
    pub(crate) static MATH_STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The steps of the raw TeX argument scans on this thread.
    pub(crate) static TEX_STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn collect(chars: &[char], from: usize, to: usize) -> Text {
    chars
        .get(from..to)
        .unwrap_or_default()
        .iter()
        .copied()
        .collect()
}

/// Escapes the characters that Pandoc escapes in a URL.
pub fn escape_uri_cold(url: &str) -> Text {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let needs_escape = |b: u8| {
        b <= 0x20
            || b >= 0x80
            || matches!(
                b,
                b'<' | b'>' | b'|' | b'"' | b'{' | b'}' | b'[' | b']' | b'^' | b'`'
            )
    };
    if !url.bytes().any(needs_escape) {
        return text_from(url);
    }
    let mut out = Text::with_capacity(url.len());
    for c in url.chars() {
        if is_haskell_space(c)
            || matches!(c, '<' | '>' | '|' | '"' | '{' | '}' | '[' | ']' | '^' | '`')
        {
            let mut buffer = [0u8; 4];
            for byte in c.encode_utf8(&mut buffer).bytes() {
                out.push('%');
                out.push(char::from(HEX[usize::from(byte >> 4)]));
                out.push(char::from(HEX[usize::from(byte & 0x0F)]));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// White space as `isSpace` of Haskell: the Latin-1 spaces, and the space
/// separators above U+0377.
pub fn is_haskell_space(c: char) -> bool {
    matches!(c, ' ' | '\t'..='\r' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}')
        || matches!(c, '\u{202f}' | '\u{205f}' | '\u{3000}')
}

/// Returns the value of one property of a `style` attribute.
pub fn style_property(style: &str, property: &str) -> Option<Text> {
    style.split(';').find_map(|declaration| {
        let (name, value) = declaration.split_once(':')?;
        (name.trim().eq_ignore_ascii_case(property)).then(|| text_from(value.trim()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inlines(text: &str, extensions: &[Extension]) -> Vec<Inline> {
        let mut out = Vec::new();
        convert_text_cold(
            text,
            TextMode::Normal,
            Extensions::from_list(extensions),
            None,
            &mut out,
        );
        out
    }

    fn word(text: &str) -> Inline {
        Inline::Str(weavon_ast::Text::new(text))
    }
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> with `html+raw_tex`: the raw TeX part of `\ref` with a
    // number argument, and of `\refname`, which takes no argument.
    #[test]
    fn a_reference_takes_a_number_that_is_a_whole_word() {
        let raw = |text: &str| Inline::raw_inline(Format::new("tex"), weavon_ast::Text::new(text));
        for (input, tex, rest) in [
            ("\\ref1", "\\ref1", ""),
            ("\\ref12x", "\\ref", "12x"),
            ("\\ref1.5", "\\ref1.5", ""),
            ("\\ref1.x", "\\ref", "1.x"),
            ("\\ref1.,", "\\ref1", ".,"),
            ("\\ref-.5", "\\ref-.5", ""),
            ("\\ref--1", "\\ref", "--1"),
            ("\\ref1.2.3", "\\ref1.2", ".3"),
            ("\\ref1\u{e9}", "\\ref", "1\u{e9}"),
            ("\\ref\u{661}", "\\ref", "\u{661}"),
            ("\\ref1{a}", "\\ref1{a}", ""),
            ("\\ref[a]1", "\\ref[a]1", ""),
            ("\\ref[a]x", "\\ref[a]", "x"),
            ("\\refname{x}", "\\refname", "{x}"),
            ("\\refname*{x}", "\\refname*", "{x}"),
            ("\\refnamex{y}", "\\refnamex{y}", ""),
        ] {
            let mut expected = vec![raw(tex)];
            if !rest.is_empty() {
                expected.push(word(rest));
            }
            assert_eq!(inlines(input, &[Extension::RawTex]), expected, "{input}");
        }
        assert_eq!(
            inlines("\\ref[a] x", &[Extension::RawTex]),
            vec![raw("\\ref[a] "), word("x")]
        );
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->: an apostrophe inside a nested quotation does not close the
    // quotation around it. In the second input the nested single quotation
    // ends at the last mark, after the double quotation, so the double marks
    // are plain marks.
    #[test]
    fn a_nested_quotation_is_read_before_the_outer_close() {
        let smart = |text: &str| inlines(text, &[Extension::Smart]);
        let single = |inner| Inline::Quoted(QuoteType::SingleQuote, inner);
        assert_eq!(
            smart(r#"'He said "dogs' names".'"#),
            vec![single(vec![
                word("He"),
                Inline::Space,
                word("said"),
                Inline::Space,
                Inline::Quoted(
                    QuoteType::DoubleQuote,
                    vec![word("dogs\u{2019}"), Inline::Space, word("names")]
                ),
                word("."),
            ])]
        );
        assert_eq!(
            smart(r#"'x "'a" y'"#),
            vec![single(vec![
                word("x"),
                Inline::Space,
                word("\u{201c}\u{2019}a\u{201d}"),
                Inline::Space,
                word("y"),
            ])]
        );
    }

    fn rejected_groups(count: usize) -> String {
        format!("{}{}$2", r"$\text{".repeat(count), "}".repeat(count))
    }

    fn math_steps(text: &str) -> u64 {
        MATH_STEPS.with(|steps| steps.set(0));
        inlines(text, &[Extension::TexMathDollars]);
        MATH_STEPS.with(std::cell::Cell::get)
    }

    // Each dollar starts a search that the digit after the last dollar
    // rejects. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> gives one `Str` for each count.
    #[test]
    fn a_rejected_math_search_is_not_scanned_again() {
        let text = rejected_groups(3);
        assert_eq!(
            inlines(&text, &[Extension::TexMathDollars]),
            vec![word(&text)]
        );
        let (small, large) = (
            math_steps(&rejected_groups(500)),
            math_steps(&rejected_groups(2000)),
        );
        assert!(
            large <= small * 6,
            "{small} steps for 500 groups, {large} for 2000"
        );
        let escapes = |count: usize| format!("${}$2", r"\$".repeat(count));
        let (small, large) = (math_steps(&escapes(500)), math_steps(&escapes(2000)));
        assert!(
            large <= small * 6,
            "{small} steps for 500 escapes, {large} for 2000"
        );
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> gives one `Str` for `nested` and
    // a `Math` at the end of `unclosed`.
    #[test]
    fn a_math_search_skips_each_brace_group_once() {
        let nested = |count: usize| format!("{}{}$2", "${".repeat(count), "}".repeat(count));
        let unclosed = |count: usize| format!("{}$x$", "${a ".repeat(count));
        assert_eq!(
            inlines(&nested(2), &[Extension::TexMathDollars]),
            vec![word("${${}}$2")]
        );
        assert_eq!(
            inlines(&unclosed(20), &[Extension::TexMathDollars]).last(),
            Some(&Inline::Math(MathType::InlineMath, "x".into()))
        );
        for family in [nested, unclosed] {
            let (small, large) = (math_steps(&family(500)), math_steps(&family(2000)));
            assert!(
                large <= small * 6,
                "{small} steps for 500 groups, {large} for 2000"
            );
        }
    }

    fn special_inlines(text: &str, extensions: &[Extension], plain: bool) -> Vec<Inline> {
        let chars: Rc<[char]> = text.chars().collect();
        let mut special = Special::new(Extensions::from_list(extensions), Rc::clone(&chars), 0);
        special.plain = plain;
        let mut out = Inlines::new();
        convert(&chars, TextMode::Normal, &mut special, 0, &mut out);
        out.into_exact()
    }

    fn tex_steps(text: &str, plain: bool) -> u64 {
        TEX_STEPS.with(|steps| steps.set(0));
        special_inlines(text, &[Extension::RawTex], plain);
        TEX_STEPS.with(std::cell::Cell::get)
    }

    // Each `\ref` reads the bracket groups up to the last `{`, which has no
    // end, so each command fails. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> gives one `Str`.
    #[test]
    fn a_failed_reference_does_not_scan_its_brackets_again() {
        let nested = |count: usize| format!("{}x]{{", r"\ref[".repeat(count));
        let run = |count: usize| {
            format!(
                r"\ref[{}[a]{}{{",
                r"\ref[".repeat(count),
                " [a]".repeat(count)
            )
        };
        let digits = |count: usize| format!("{}x]{}{{", r"\ref[".repeat(count), "1".repeat(count));
        assert_eq!(
            inlines(&nested(2), &[Extension::RawTex]),
            vec![word(r"\ref[\ref[x]{")]
        );
        for family in [nested, run, digits] {
            let (small, large) = (
                tex_steps(&family(500), false),
                tex_steps(&family(2000), false),
            );
            assert!(
                large <= small * 5,
                "{small} steps for 500 commands, {large} for 2000"
            );
            let (small, large) = (tex_steps(&family(100), true), tex_steps(&family(400), true));
            assert!(large > small * 10, "the plain scan is not linear");
        }
    }

    // `\begin{` without a `}`: each environment name scan fails. Pandoc
    // 3.14 gives one `Str`.
    #[test]
    fn a_failed_environment_name_does_not_scan_the_rest_again() {
        let open = |count: usize| r"\begin{".repeat(count);
        assert_eq!(
            inlines(&open(2), &[Extension::RawTex]),
            vec![word(r"\begin{\begin{")]
        );
        let (small, large) = (tex_steps(&open(500), false), tex_steps(&open(2000), false));
        assert!(
            large <= small * 5,
            "{small} steps for 500 names, {large} for 2000"
        );
    }

    // The scans with a memory give the result of the scans without one.
    #[test]
    fn the_argument_memory_keeps_the_result() {
        let pieces = [
            r"\ref", r"\eqref", "[", "]", "{", "}", " ", "\t", "x", "1", ".", "*", r"\", "-",
        ];
        let mut seed: u64 = 7;
        for _ in 0..4000 {
            let mut text = String::new();
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            for _ in 0..(seed >> 59) * 2 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                text.push_str(pieces[(seed >> 33) as usize % pieces.len()]);
            }
            assert_eq!(
                special_inlines(&text, &[Extension::RawTex], false),
                special_inlines(&text, &[Extension::RawTex], true),
                "{text:?}"
            );
        }
    }

    #[test]
    fn reads_math_with_the_extensions() {
        let math = |kind, text: &str| Inline::Math(kind, weavon_ast::Text::new(text));
        assert_eq!(
            inlines("$x^2$ $$y$$ $ no $ $5", &[Extension::TexMathDollars]),
            vec![
                math(MathType::InlineMath, "x^2"),
                Inline::Space,
                math(MathType::DisplayMath, "y"),
                Inline::Space,
                word("$"),
                Inline::Space,
                word("no"),
                Inline::Space,
                word("$"),
                Inline::Space,
                word("$5"),
            ]
        );
        assert_eq!(
            inlines("\\( z \\) \\[y\\]", &[Extension::TexMathSingleBackslash]),
            vec![
                math(MathType::InlineMath, "z"),
                Inline::Space,
                math(MathType::DisplayMath, "y")
            ]
        );
        assert_eq!(
            inlines("\\\\(x\\\\)", &[Extension::TexMathDoubleBackslash]),
            vec![math(MathType::InlineMath, "x")]
        );
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, `<ol start="VALUE">`: the start number, or 1 for `None`.
    #[test]
    fn reads_integers_as_the_oracle() {
        let cases: &[(&str, Option<i64>)] = &[
            ("0x2", Some(2)),
            ("0X3", Some(3)),
            ("0o7", Some(7)),
            ("0xA", Some(10)),
            ("00012", Some(12)),
            ("- 2", Some(-2)),
            ("((2))", Some(2)),
            (" ( 2 ) ", Some(2)),
            ("(- 2)", Some(-2)),
            ("\u{a0}2", Some(2)),
            ("\u{2003}2", Some(2)),
            ("\n2", Some(2)),
            ("-0x2", Some(-2)),
            ("0xffffffffffffffff", Some(-1)),
            ("99999999999999999999", Some(7_766_279_631_452_241_919)),
            ("9223372036854775808", Some(i64::MIN)),
            ("-9223372036854775809", Some(i64::MAX)),
            ("+2", None),
            ("0b11", None),
            ("0x", None),
            ("1_0", None),
            ("2.0", None),
            ("2e0", None),
            ("\u{662}", None),
            ("--2", None),
            ("-(2)", None),
            ("(2", None),
            ("3 4", None),
            ("0x1G", None),
            ("-", None),
            ("", None),
        ];
        for (text, expected) in cases {
            assert_eq!(read_integer(text), *expected, "{text:?}");
        }
    }

    #[test]
    fn escapes_urls_and_reads_styles() {
        assert_eq!(escape_uri_cold(" sp ace "), "%20sp%20ace%20");
        assert_eq!(
            style_property("color:red; Width: 25% ;", "width").as_deref(),
            Some("25%")
        );
        assert_eq!(style_property("color:red", "width"), None);
    }
}
