//! Automatic identifiers of headings, and the sets that make them unique.
//!
//! The rules come from the oracle. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> uses the Unicode 15.1 tables
//! of GHC for the character classes, so a character that Unicode 16.0 or
//! later added is not a letter here.
//!
//! The Pandoc rules ([`auto_identifier`], [`IdentifierSet`]) apply to the
//! Markdown reader and to the other readers that Pandoc writes itself. The
//! CommonMark reader of Pandoc uses the `commonmark-extensions` package, which
//! has different rules ([`commonmark_auto_identifier`],
//! [`CommonmarkIdentifierSet`]).

use std::collections::{HashMap, HashSet};
use weavon_ast::slicing::EditExt as _;

use weavon_ast::ucd::{self, GeneralCategory};
use weavon_ast::{Attr, Inline, Text};

use super::emoji::replace_emoji_with_aliases;
use super::tables::PANDOC_ASCII;
use super::text::{Purpose, identifier_text, is_html_break};
use crate::{Extension, Extensions};

/// The class of a character that the identifier rules use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Class {
    /// The general category letter (L).
    Letter,
    /// The general category number (N).
    Number,
    /// The general category mark (M).
    Mark,
    /// The general category connector punctuation (Pc).
    Connector,
    /// The general category space separator (Zs).
    Space,
}

#[inline]
fn class(c: char) -> Option<Class> {
    if c.is_ascii() {
        return match c {
            'a'..='z' | 'A'..='Z' => Some(Class::Letter),
            '0'..='9' => Some(Class::Number),
            '_' => Some(Class::Connector),
            ' ' => Some(Class::Space),
            _ => None,
        };
    }
    class_of_category(ucd::general_category_15_1(c))
}

/// The class of a general category of Unicode 15.1, the version of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
fn class_of_category(category: GeneralCategory) -> Option<Class> {
    if category.is_letter() {
        Some(Class::Letter)
    } else if category.is_number() {
        Some(Class::Number)
    } else if category.is_mark() {
        Some(Class::Mark)
    } else {
        match category {
            GeneralCategory::ConnectorPunctuation => Some(Class::Connector),
            GeneralCategory::Space => Some(Class::Space),
            _ => None,
        }
    }
}

/// The `isSpace` function of GHC: the ASCII controls from tab to carriage return, and Zs.
pub fn is_haskell_space(c: char) -> bool {
    is_space(c)
}

/// The `isAlphaNum` function of GHC: Unicode General Categories L* and N*
/// (excluding `Other_Alphabetic` combining marks such as U+0345).
pub fn is_haskell_alphanum(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric()
    } else {
        matches!(class(c), Some(Class::Letter | Class::Number))
    }
}

/// The `isSpace` function of GHC: the ASCII controls from tab to carriage return, and Zs.
#[inline]
fn is_space(c: char) -> bool {
    if c.is_ascii() {
        matches!(c, ' ' | '\t'..='\r')
    } else {
        class(c) == Some(Class::Space)
    }
}

#[inline]
fn is_letter(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphabetic()
    } else {
        class(c) == Some(Class::Letter)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AsciiFold {
    None,
    Pandoc,
    Commonmark,
}

fn ascii_form(mode: AsciiFold, c: char) -> Option<char> {
    if mode == AsciiFold::None || c.is_ascii() {
        return Some(c);
    }
    let cp = u16::try_from(u32::from(c)).ok()?;
    let index = PANDOC_ASCII
        .binary_search_by_key(&cp, |&[lo, hi, _]| u16::from_le_bytes([lo, hi]))
        .ok()?;
    let byte = PANDOC_ASCII.get(index)?[2];
    if mode == AsciiFold::Commonmark && (byte & 0x80) == 0 {
        return None;
    }
    Some(char::from(byte & 0x7F))
}

/// Maximum recursion depth before falling back to an explicit heap stack.
const MAX_STACK_DEPTH: usize = 32;

fn emoji_alias(attr: &Attr) -> Option<&str> {
    match (
        attr.id.as_str(),
        attr.classes.as_slice(),
        attr.attributes.as_slice(),
    ) {
        ("", [class], [(key, alias)]) if class == "emoji" && key == "data-emoji" => Some(alias),
        _ => None,
    }
}

fn estimate_capacity(inlines: &[Inline], depth: usize) -> usize {
    let mut cap = 0usize;
    for inline in inlines {
        cap = cap.saturating_add(match inline {
            Inline::Str(text) | Inline::Math(_, text) => text.len(),
            Inline::Code(b) => {
                let (_, text) = &**b;
                text.len()
            }
            Inline::Space | Inline::SoftBreak | Inline::LineBreak => 1,
            Inline::RawInline(b) if is_html_break(b) => 1,
            Inline::RawInline(..) | Inline::Note(_) => 0,
            Inline::Span(b) => {
                let (attr, content) = &**b;
                if let Some(alias) = emoji_alias(attr) {
                    alias.len().max(if depth < 4 {
                        estimate_capacity(content, depth + 1)
                    } else {
                        0
                    })
                } else if depth < 4 {
                    estimate_capacity(content, depth + 1)
                } else {
                    content.len().saturating_mul(6)
                }
            }
            Inline::Quoted(_, content)
            | Inline::Emph(content)
            | Inline::Underline(content)
            | Inline::Strong(content)
            | Inline::Strikeout(content)
            | Inline::Superscript(content)
            | Inline::Subscript(content)
            | Inline::SmallCaps(content) => {
                if depth < 4 {
                    estimate_capacity(content, depth + 1)
                } else {
                    content.len().saturating_mul(6)
                }
            }
            Inline::Cite(b) => {
                let (_, content) = &**b;
                if depth < 4 {
                    estimate_capacity(content, depth + 1)
                } else {
                    content.len().saturating_mul(6)
                }
            }
            Inline::Link(b) | Inline::Image(b) => {
                let (_, content, _) = &**b;
                if depth < 4 {
                    estimate_capacity(content, depth + 1)
                } else {
                    content.len().saturating_mul(6)
                }
            }
        });
    }
    cap
}

trait IdSink {
    fn push_str(&mut self, text: &str);
    fn push_space(&mut self);
}

struct PandocSink {
    out: Text,
    fold: AsciiFold,
    in_word: bool,
    pending_dash: bool,
    seen_letter: bool,
}

impl PandocSink {
    fn new(capacity: usize, fold: AsciiFold) -> Self {
        Self {
            out: Text::with_capacity(capacity),
            fold,
            in_word: false,
            pending_dash: false,
            seen_letter: false,
        }
    }

    #[inline]
    fn start_word(&mut self) {
        if !self.in_word {
            if self.pending_dash && self.seen_letter {
                self.out.push('-');
            }
            self.pending_dash = false;
            self.in_word = true;
        }
    }

    #[inline]
    fn push_ascii_byte(&mut self, b: u8) {
        match b {
            b'a'..=b'z' => {
                self.start_word();
                self.seen_letter = true;
                self.out.push(char::from(b));
            }
            b'A'..=b'Z' => {
                self.start_word();
                self.seen_letter = true;
                self.out.push(char::from(b | 0x20));
            }
            b'0'..=b'9' | b'_' | b'-' | b'.' => {
                self.start_word();
                if self.seen_letter {
                    self.out.push(char::from(b));
                }
            }
            b' ' | b'\t'..=b'\r' => self.push_space(),
            _ => {}
        }
    }

    fn push_lower_char(&mut self, c: char) {
        if is_space(c) {
            self.push_space();
            return;
        }
        let kept =
            matches!(c, '_' | '-' | '.') || matches!(class(c), Some(Class::Letter | Class::Number));
        if !kept {
            return;
        }
        self.start_word();
        if let Some(fc) = ascii_form(self.fold, c) {
            if self.seen_letter {
                self.out.push(fc);
            } else if is_letter(fc) {
                self.seen_letter = true;
                self.out.push(fc);
            }
        }
    }

    fn finish(self) -> Text {
        if self.seen_letter {
            self.out
        } else {
            Text::default()
        }
    }
}

impl IdSink for PandocSink {
    fn push_str(&mut self, text: &str) {
        if text.is_ascii() {
            for &b in text.as_bytes() {
                self.push_ascii_byte(b);
            }
            return;
        }
        for c in text.chars() {
            if c.is_ascii() {
                self.push_ascii_byte(c as u8);
            } else {
                for lc in c.to_lowercase() {
                    self.push_lower_char(lc);
                }
            }
        }
    }

    #[inline]
    fn push_space(&mut self) {
        if self.in_word {
            self.in_word = false;
            self.pending_dash = true;
        }
    }
}

struct GfmSink {
    out: Text,
    fold: AsciiFold,
}

impl GfmSink {
    fn new(capacity: usize, fold: AsciiFold) -> Self {
        Self {
            out: Text::with_capacity(capacity),
            fold,
        }
    }

    #[inline]
    fn push_ascii_byte(&mut self, b: u8) {
        match b {
            b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => self.out.push(char::from(b)),
            b'A'..=b'Z' => self.out.push(char::from(b | 0x20)),
            b' ' | b'\t'..=b'\r' => self.out.push('-'),
            _ => {}
        }
    }

    fn push_lower_char(&mut self, c: char) {
        if c == '-' || c == '_' {
            self.out.push(c);
        } else if is_space(c) {
            self.out.push('-');
        } else if class(c).is_some_and(|class| class != Class::Space)
            && let Some(fc) = ascii_form(self.fold, c)
        {
            self.out.push(fc);
        }
    }

    fn finish(self) -> Text {
        if self.out.is_empty() {
            Text::default()
        } else {
            self.out
        }
    }
}

impl IdSink for GfmSink {
    fn push_str(&mut self, text: &str) {
        if text.is_ascii() {
            for &b in text.as_bytes() {
                self.push_ascii_byte(b);
            }
            return;
        }
        for c in text.chars() {
            if c.is_ascii() {
                self.push_ascii_byte(c as u8);
            } else {
                for lc in c.to_lowercase() {
                    self.push_lower_char(lc);
                }
            }
        }
    }

    #[inline]
    fn push_space(&mut self) {
        self.out.push('-');
    }
}

fn feed_inlines(inlines: &[Inline], purpose: Purpose, sink: &mut dyn IdSink, depth: usize) {
    if depth >= MAX_STACK_DEPTH {
        feed_inlines_iterative(inlines, purpose, sink);
        return;
    }
    for inline in inlines {
        match inline {
            Inline::Str(text) if purpose == Purpose::PandocIdentifier && !text.is_ascii() => {
                sink.push_str(&replace_emoji_with_aliases(text));
            }
            Inline::Str(text) | Inline::Math(_, text) => {
                sink.push_str(text);
            }
            Inline::Code(b) => {
                let (_, text) = &**b;
                sink.push_str(text);
            }
            Inline::Space | Inline::SoftBreak | Inline::LineBreak => sink.push_space(),
            Inline::RawInline(b) if is_html_break(b) => {
                sink.push_space();
            }
            Inline::RawInline(..) | Inline::Note(_) => {}
            Inline::Span(b) => {
                let (attr, content) = &**b;
                match emoji_alias(attr).filter(|_| purpose != Purpose::Text) {
                    Some(alias) => sink.push_str(alias),
                    None => feed_inlines(content, purpose, sink, depth + 1),
                }
            }
            Inline::Quoted(_, content)
            | Inline::Emph(content)
            | Inline::Underline(content)
            | Inline::Strong(content)
            | Inline::Strikeout(content)
            | Inline::Superscript(content)
            | Inline::Subscript(content)
            | Inline::SmallCaps(content) => feed_inlines(content, purpose, sink, depth + 1),
            Inline::Cite(b) => {
                let (_, content) = &**b;
                feed_inlines(content, purpose, sink, depth + 1)
            }
            Inline::Link(b) | Inline::Image(b) => {
                let (_, content, _) = &**b;
                feed_inlines(content, purpose, sink, depth + 1)
            }
        }
    }
}

fn feed_inlines_iterative(inlines: &[Inline], purpose: Purpose, sink: &mut dyn IdSink) {
    let mut stack: Vec<&Inline> = inlines.iter().rev().collect();
    while let Some(inline) = stack.pop() {
        match inline {
            Inline::Str(text) if purpose == Purpose::PandocIdentifier && !text.is_ascii() => {
                sink.push_str(&replace_emoji_with_aliases(text));
            }
            Inline::Str(text) | Inline::Math(_, text) => {
                sink.push_str(text);
            }
            Inline::Code(b) => {
                let (_, text) = &**b;
                sink.push_str(text);
            }
            Inline::Space | Inline::SoftBreak | Inline::LineBreak => sink.push_space(),
            Inline::RawInline(b) if is_html_break(b) => {
                sink.push_space();
            }
            Inline::RawInline(..) | Inline::Note(_) => {}
            Inline::Span(b) => {
                let (attr, content) = &**b;
                match emoji_alias(attr).filter(|_| purpose != Purpose::Text) {
                    Some(alias) => sink.push_str(alias),
                    None => stack.extend(content.iter().rev()),
                }
            }
            Inline::Quoted(_, content)
            | Inline::Emph(content)
            | Inline::Underline(content)
            | Inline::Strong(content)
            | Inline::Strikeout(content)
            | Inline::Superscript(content)
            | Inline::Subscript(content)
            | Inline::SmallCaps(content) => stack.extend(content.iter().rev()),
            Inline::Cite(b) => {
                let (_, content) = &**b;
                stack.extend(content.iter().rev())
            }
            Inline::Link(b) | Inline::Image(b) => {
                let (_, content, _) = &**b;
                stack.extend(content.iter().rev())
            }
        }
    }
}

fn is_shallow_ascii_inlines(inlines: &[Inline], depth: usize) -> bool {
    if depth >= MAX_STACK_DEPTH {
        return false;
    }
    for inline in inlines {
        match inline {
            Inline::Str(text) | Inline::Math(_, text) => {
                if !text.is_ascii() {
                    return false;
                }
            }
            Inline::Code(b) => {
                let (_, text) = &**b;
                if !text.is_ascii() {
                    return false;
                }
            }
            Inline::Space
            | Inline::SoftBreak
            | Inline::LineBreak
            | Inline::RawInline(..)
            | Inline::Note(_) => {}
            Inline::Span(b) => {
                let (attr, content) = &**b;
                match emoji_alias(attr) {
                    Some(alias) => {
                        if !alias.is_ascii() {
                            return false;
                        }
                    }
                    None => {
                        if !is_shallow_ascii_inlines(content, depth + 1) {
                            return false;
                        }
                    }
                }
            }
            Inline::Quoted(_, content)
            | Inline::Emph(content)
            | Inline::Underline(content)
            | Inline::Strong(content)
            | Inline::Strikeout(content)
            | Inline::Superscript(content)
            | Inline::Subscript(content)
            | Inline::SmallCaps(content) => {
                if !is_shallow_ascii_inlines(content, depth + 1) {
                    return false;
                }
            }
            Inline::Cite(b) => {
                let (_, content) = &**b;
                if !is_shallow_ascii_inlines(content, depth + 1) {
                    return false;
                }
            }
            Inline::Link(b) | Inline::Image(b) => {
                let (_, content, _) = &**b;
                if !is_shallow_ascii_inlines(content, depth + 1) {
                    return false;
                }
            }
        }
    }
    true
}

/// Returns the automatic identifier of a heading with the Pandoc rules.
///
/// The `auto_identifiers` rules: the text is lowercased; letters, numbers,
/// `_`, `-` and `.` stay; each run of spaces becomes one `-`; characters up to
/// the first letter go. With `gfm_auto_identifiers`: letters, numbers, marks
/// and connector punctuation stay; each space becomes one `-`; nothing goes
/// from the start. With `ascii_identifiers`: a character outside ASCII becomes
/// the first character of its canonical decomposition, or goes when that is
/// not ASCII.
///
/// With either of the two extensions, an emoji span gives the alias of its
/// source (the `data-emoji` attribute of a span with no identifier, the one
/// class `emoji` and no other attribute), and each other emoji character in
/// plain text (`Str`) becomes its first alias. Thus `:thumbsup:` gives
/// `thumbsup`, and the character 👍 gives `+1`. An emoji in code, in math or
/// in the alias value of an emoji span does not become an alias.
///
/// The result can be empty. [`IdentifierSet::unique`] then gives `section`.
///
/// ```
/// use weavon_ast::Inline;
/// use weavon_core::shared::auto_identifier;
/// use weavon_core::{Extension, Extensions};
///
/// let heading = [Inline::Str("3.".into()), Inline::Space, Inline::Str("Čas".into())];
/// assert_eq!(auto_identifier(&heading, Extensions::default()), "čas");
/// let ascii = Extensions::from_list(&[Extension::AsciiIdentifiers]);
/// assert_eq!(auto_identifier(&heading, ascii), "cas");
/// let gfm = Extensions::from_list(&[Extension::GfmAutoIdentifiers]);
/// assert_eq!(auto_identifier(&heading, gfm), "3-čas");
/// ```
pub fn auto_identifier(inlines: &[Inline], extensions: Extensions) -> Text {
    let gfm = extensions.contains(Extension::GfmAutoIdentifiers);
    let ascii = extensions.contains(Extension::AsciiIdentifiers);
    let purpose = if gfm || ascii {
        Purpose::PandocIdentifier
    } else {
        Purpose::Text
    };
    let fold = if ascii {
        AsciiFold::Pandoc
    } else {
        AsciiFold::None
    };
    let capacity = estimate_capacity(inlines, 0);
    if gfm {
        let mut sink = GfmSink::new(capacity, fold);
        feed_inlines(inlines, purpose, &mut sink, 0);
        return sink.finish();
    }
    let mut sink = PandocSink::new(capacity, fold);
    feed_inlines(inlines, purpose, &mut sink, 0);
    sink.finish()
}

/// Returns the automatic identifier of a heading with the rules of the
/// CommonMark reader (`gfm_auto_identifiers` of `commonmark-extensions`).
///
/// The rules are the `gfm_auto_identifiers` rules of [`auto_identifier`],
/// also for emoji spans, with two differences. An emoji character becomes
/// its first alias in each inline that carries text, also in code and in
/// math. And `ascii_identifiers` uses the smaller table of
/// `commonmark-extensions` 0.2.7.3: for example `ǖ` goes, and the Pandoc
/// rules give `u`.
///
/// This function does not normalize the text. The CommonMark reader of Pandoc
/// normalizes its whole input to NFC before it parses, so the text of its
/// inlines is already in NFC. The Markdown reader does not normalize.
///
/// ```
/// use weavon_ast::Inline;
/// use weavon_core::shared::commonmark_auto_identifier;
/// use weavon_core::{Extension, Extensions};
///
/// let ascii = Extensions::from_list(&[Extension::AsciiIdentifiers]);
/// let heading = [Inline::Str("Ǖber é \u{1F604}".into())];
/// assert_eq!(commonmark_auto_identifier(&heading, ascii), "ber-e-smile");
/// ```
pub fn commonmark_auto_identifier(inlines: &[Inline], extensions: Extensions) -> Text {
    let ascii = extensions.contains(Extension::AsciiIdentifiers);
    let fold = if ascii {
        AsciiFold::Commonmark
    } else {
        AsciiFold::None
    };
    if is_shallow_ascii_inlines(inlines, 0) {
        let capacity = estimate_capacity(inlines, 0);
        let mut sink = GfmSink::new(capacity, fold);
        feed_inlines(inlines, Purpose::CommonmarkIdentifier, &mut sink, 0);
        return sink.finish();
    }
    let text = identifier_text(inlines, Purpose::CommonmarkIdentifier);
    let replaced = replace_emoji_with_aliases(&text);
    let mut sink = GfmSink::new(replaced.len(), fold);
    sink.push_str(&replaced);
    sink.finish()
}

fn push_usize(out: &mut String, mut n: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        if let Some(slot) = buf.get_mut(i) {
            *slot = b'0' + (n % 10) as u8;
        }
        n /= 10;
        if n == 0 {
            break;
        }
    }
    for &b in buf.get(i..).unwrap_or_default() {
        out.push(char::from(b));
    }
}

/// The identifiers of one document with the Pandoc rules.
///
/// ```
/// use weavon_core::shared::IdentifierSet;
///
/// let mut ids = IdentifierSet::new();
/// ids.register("s-1");
/// assert_eq!(ids.unique("s"), "s");
/// assert_eq!(ids.unique("s"), "s-2");
/// assert_eq!(ids.unique(""), "section");
/// ```
#[derive(Debug, Clone, Default)]
pub struct IdentifierSet {
    used: HashSet<Text>,
    next_suffix: HashMap<Text, usize>,
    #[cfg(test)]
    probes: usize,
}

impl IdentifierSet {
    /// Makes an empty set.
    ///
    /// ```
    /// assert_eq!(weavon_core::shared::IdentifierSet::new().unique("a"), "a");
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// Records an explicit identifier, in document order. Returns `false` when
    /// the document already uses the identifier.
    ///
    /// The Markdown reader of Pandoc then warns, for example
    /// `Duplicate identifier 'x' at line 7 column 1`.
    ///
    /// ```
    /// let mut ids = weavon_core::shared::IdentifierSet::new();
    /// assert!(ids.register("a"));
    /// assert_eq!(ids.unique("a"), "a-1");
    /// assert!(!ids.register("a-1"));
    /// ```
    pub fn register(&mut self, id: &str) -> bool {
        if self.used.contains(id) {
            return false;
        }
        self.used.insert(super::text_from(id))
    }

    /// Returns a unique identifier for `base` and records it.
    ///
    /// An empty `base` becomes `section`. When `base` is in use, the result is
    /// the first of `base-1`, `base-2` and so on that is not in use.
    ///
    /// ```
    /// let mut ids = weavon_core::shared::IdentifierSet::new();
    /// assert_eq!(ids.unique("x"), "x");
    /// assert_eq!(ids.unique("x"), "x-1");
    /// assert_eq!(ids.unique("x-1"), "x-1-1");
    /// ```
    pub fn unique(&mut self, base: &str) -> Text {
        let base = if base.is_empty() { "section" } else { base };
        if !self.used.contains(base) {
            let text = super::text_from(base);
            self.used.insert(text.clone());
            return text;
        }
        let next = match self.next_suffix.get_mut(base) {
            Some(next) => next,
            None => self.next_suffix.entry(super::text_from(base)).or_insert(1),
        };
        let mut candidate = String::with_capacity(base.len() + 12);
        candidate.push_str(base);
        candidate.push('-');
        let prefix_len = candidate.len();
        loop {
            #[cfg(test)]
            {
                self.probes += 1;
            }
            candidate.truncate_at(prefix_len);
            push_usize(&mut candidate, *next);
            *next += 1;
            if !self.used.contains(candidate.as_str()) {
                let text = super::text_from(&candidate);
                self.used.insert(text.clone());
                return text;
            }
        }
    }
}

/// The identifiers of one document with the rules of the CommonMark reader.
///
/// The CommonMark reader of Pandoc counts all explicit heading identifiers of
/// the document before it makes the first automatic one, so a later explicit
/// heading identifier changes an earlier automatic one. Identifiers of other
/// elements (spans, links, code, divs) do not count. Thus the set starts from
/// all explicit heading identifiers ([`CommonmarkIdentifierSet::with_explicit`]).
///
/// Each base has a count. The first use of a base gives the base, and each
/// next use gives `base-1`, `base-2` and so on. An explicit identifier sets
/// the count of its text to zero. The result can be equal to an identifier
/// that is already in the document, and an empty base stays empty.
///
/// ```
/// use weavon_core::shared::CommonmarkIdentifierSet;
///
/// // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, `-f commonmark_x`: `# x`, `# x`, `# y {#x}`, `# z {#x-1}`, `# x`
/// // gives `x-1`, `x-2`, `x`, `x-1`, `x-3`.
/// let mut ids = CommonmarkIdentifierSet::with_explicit(["x", "x-1"]);
/// assert_eq!(ids.unique("x"), "x-1");
/// assert_eq!(ids.unique("x"), "x-2");
/// assert_eq!(ids.unique("x"), "x-3");
/// assert_eq!(ids.unique(""), "");
/// assert_eq!(ids.unique(""), "-1");
/// ```
#[derive(Debug, Clone, Default)]
pub struct CommonmarkIdentifierSet {
    counts: HashMap<Text, usize>,
}

impl CommonmarkIdentifierSet {
    /// Makes the set from all explicit heading identifiers of the document.
    ///
    /// Do not give identifiers of other elements: in `# x` followed by `[y]{#x}`,
    /// the heading gets `x`.
    ///
    /// ```
    /// let mut ids = weavon_core::shared::CommonmarkIdentifierSet::with_explicit(["a"]);
    /// assert_eq!(ids.unique("a"), "a-1");
    /// ```
    pub fn with_explicit<'a>(ids: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            counts: ids
                .into_iter()
                .map(|id| (super::text_from(id), 0))
                .collect(),
        }
    }

    /// Returns the identifier for `base` and counts the use.
    ///
    /// ```
    /// let mut ids = weavon_core::shared::CommonmarkIdentifierSet::default();
    /// assert_eq!(ids.unique("a"), "a");
    /// assert_eq!(ids.unique("a"), "a-1");
    /// ```
    pub fn unique(&mut self, base: &str) -> Text {
        match self.counts.get_mut(base) {
            Some(count) => {
                *count += 1;
                super::text_owned(weavon_ast::join_text!(base, "-", count))
            }
            None => {
                let text = super::text_from(base);
                self.counts.insert(text.clone(), 0);
                text
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use super::super::classes_reference::CLASSES;
    use super::*;

    /// The class of `code` in the generated table of Unicode 15.1.
    fn reference_class(code: u32) -> Option<Class> {
        let index = CLASSES
            .binary_search_by(|&(low, high, _)| {
                if high < code {
                    Ordering::Less
                } else if low > code {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            })
            .ok()?;
        CLASSES.get(index).map(|&(_, _, class)| class)
    }

    // `weavon_ast::ucd` replaces the table of `tools/shared_tables.py`.
    #[test]
    fn classes_are_the_ones_of_the_generated_table_for_each_scalar_value() {
        let mut checked = 0;
        for c in (0..=0x10_FFFF).filter_map(char::from_u32) {
            assert_eq!(class(c), reference_class(u32::from(c)), "{c:?}");
            checked += 1;
        }
        assert_eq!(checked, 0x11_0000 - 0x800);
    }

    #[test]
    fn class_table_is_sorted_for_binary_search() {
        assert!(CLASSES.iter().all(|&(low, high, _)| low <= high));
        assert!(CLASSES.windows(2).all(|pair| pair[0].1 < pair[1].0));
        assert!(PANDOC_ASCII.windows(2).all(
            |p| u16::from_le_bytes([p[0][0], p[0][1]]) < u16::from_le_bytes([p[1][0], p[1][1]])
        ));
        assert_eq!(
            PANDOC_ASCII.iter().filter(|e| (e[2] & 0x80) != 0).count(),
            381
        );
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, `-f markdown`: U+1C89 is new in Unicode 16.0 and goes; U+0131 gives `i`.
    #[test]
    fn classes_follow_unicode_15_1() {
        let plain = Extensions::default();
        let ascii = Extensions::from_list(&[Extension::AsciiIdentifiers]);
        let heading = |text: &str| vec![Inline::Str(text.into())];
        assert_eq!(auto_identifier(&heading("a\u{1C89}b"), plain), "ab");
        assert_eq!(auto_identifier(&heading("\u{131}"), ascii), "i");
        assert_eq!(auto_identifier(&heading("\u{2003}x"), plain), "x");
        assert_eq!(auto_identifier(&heading("a\u{2003}b"), plain), "a-b");
    }

    // A search for a free suffix that starts at `-1` each time makes about size * size / 2 probes.
    #[test]
    fn suffix_search_is_linear_in_the_number_of_identifiers() {
        let size = 4000;
        let mut ids = IdentifierSet::new();
        for n in 1..size {
            ids.register(&format!("x-{n}"));
        }
        for _ in 0..size {
            ids.unique("");
            ids.unique("x");
        }
        assert!(
            (size..=3 * size).contains(&ids.probes),
            "{} probes",
            ids.probes
        );
    }

    #[test]
    fn commonmark_counts_ignore_used_identifiers() {
        let mut ids = CommonmarkIdentifierSet::with_explicit(["a", "a"]);
        assert_eq!(ids.unique("a"), "a-1");
        assert_eq!(ids.unique("a-1"), "a-1");
    }

    fn emoji_span(alias: &str, emoji: &str) -> Inline {
        Inline::span(
            weavon_ast::Attr {
                id: weavon_ast::Text::default(),
                classes: vec!["emoji".into()],
                attributes: vec![("data-emoji".into(), alias.into())],
            },
            vec![Inline::Str(emoji.into())],
        )
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, `-f gfm`: `# :satisfied:` gives `satisfied`, `# :thumbsup: z` gives
    // `thumbsup-z`, and `# 👍 r` gives `1-r`. `-f markdown+emoji` gives `z`.
    #[test]
    fn an_emoji_span_gives_the_alias_of_the_source() {
        let gfm = Extensions::from_list(&[Extension::GfmAutoIdentifiers]);
        let ascii = Extensions::from_list(&[Extension::AsciiIdentifiers]);
        let thumbs = [
            emoji_span("thumbsup", "\u{1F44D}"),
            Inline::Space,
            Inline::Str("z".into()),
        ];
        assert_eq!(
            auto_identifier(&[emoji_span("satisfied", "\u{1F606}")], gfm),
            "satisfied"
        );
        assert_eq!(auto_identifier(&thumbs, gfm), "thumbsup-z");
        assert_eq!(auto_identifier(&thumbs, ascii), "thumbsup-z");
        assert_eq!(auto_identifier(&thumbs, Extensions::default()), "z");
        assert_eq!(commonmark_auto_identifier(&thumbs, gfm), "thumbsup-z");
        let raw = [
            Inline::Str("\u{1F44D}".into()),
            Inline::Space,
            Inline::Str("r".into()),
        ];
        assert_eq!(commonmark_auto_identifier(&raw, gfm), "1-r");
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->: "# Use `👍` $👍$ r👍" and "# [x]{.emoji data-emoji=😆} f".
    #[test]
    fn the_pandoc_rules_change_emoji_only_in_str() {
        let gfm = Extensions::from_list(&[Extension::GfmAutoIdentifiers]);
        let ascii = Extensions::from_list(&[Extension::AsciiIdentifiers]);
        let heading = [
            Inline::Str("Use".into()),
            Inline::Space,
            Inline::code(weavon_ast::Attr::default(), "\u{1F44D}".into()),
            Inline::Space,
            Inline::Math(weavon_ast::MathType::InlineMath, "\u{1F44D}".into()),
            Inline::Space,
            Inline::Str("r\u{1F44D}".into()),
        ];
        assert_eq!(auto_identifier(&heading, gfm), "use---r1"); // -f markdown+gfm_auto_identifiers
        assert_eq!(auto_identifier(&heading, ascii), "use-r1"); // -f markdown+ascii_identifiers
        assert_eq!(commonmark_auto_identifier(&heading, gfm), "use-1-1-r1"); // -f commonmark_x
        let span = [
            emoji_span("\u{1F606}", "x"),
            Inline::Space,
            Inline::Str("f".into()),
        ];
        assert_eq!(auto_identifier(&span, gfm), "-f");
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, `-f markdown`: `# x`, `# x`, `# y {#x}` warns `Duplicate identifier 'x'`.
    #[test]
    fn register_reports_a_duplicate() {
        let mut ids = IdentifierSet::new();
        ids.unique("x");
        assert!(!ids.register("x"));
        assert!(ids.register("y"));
    }

    #[test]
    fn ascii_class_fast_path_matches_table() {
        for byte in 0u8..=127u8 {
            let c = char::from(byte);
            let from_table = reference_class(u32::from(c));
            assert_eq!(class(c), from_table, "byte {byte:#x}");
            assert_eq!(
                is_space(c),
                ('\t'..='\r').contains(&c) || from_table == Some(Class::Space),
                "is_space byte {byte:#x}"
            );
            assert_eq!(
                is_letter(c),
                from_table == Some(Class::Letter),
                "is_letter byte {byte:#x}"
            );
        }
        for quote in ['\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}'] {
            assert_eq!(class(quote), None);
            assert!(!is_space(quote));
        }
    }

    #[test]
    fn ascii_identifiers_preserve_separators_for_dropped_non_ascii_words() {
        let ascii = Extensions::from_list(&[Extension::AsciiIdentifiers]);
        let heading = |text: &str| vec![Inline::Str(text.into())];
        assert_eq!(auto_identifier(&heading("a 中 b"), ascii), "a--b");
        assert_eq!(auto_identifier(&heading("a 中"), ascii), "a-");
        assert_eq!(auto_identifier(&heading("3. 中 a"), ascii), "a");
        assert_eq!(auto_identifier(&heading("123 ! - _"), ascii), "");
        assert_eq!(auto_identifier(&heading("a! ! b"), ascii), "a-b");
        assert_eq!(auto_identifier(&heading("a - b"), ascii), "a---b");
    }

    #[test]
    fn deep_heading_inlines_match_flat() {
        let mut inner = vec![
            Inline::Str("Hello".into()),
            Inline::Space,
            Inline::Str("World".into()),
        ];
        for _ in 0..80 {
            inner = vec![Inline::Emph(inner)];
        }
        assert_eq!(
            auto_identifier(&inner, Extensions::default()),
            "hello-world"
        );
        assert_eq!(
            auto_identifier(
                &inner,
                Extensions::from_list(&[Extension::GfmAutoIdentifiers])
            ),
            "hello-world"
        );
        assert_eq!(
            commonmark_auto_identifier(&inner, Extensions::default()),
            "hello-world"
        );
    }
}
