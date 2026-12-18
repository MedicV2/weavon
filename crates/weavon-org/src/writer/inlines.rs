use crate::CrateResult as Result;
use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{CitationMode, Inline, MathType, QuoteType, Target};
use weavon_core::{Extension, LogMessage, WrapOption};
use weavon_layout::{Doc, after_break, cr, hang, literal, space};

use super::Render;
use crate::shared::{raw_format, scheme};

impl Render<'_> {
    pub(super) fn inlines(&mut self, inlines: &[Inline], depth: usize) -> Result<Doc> {
        self.depth(depth)?;
        let mut doc = Doc::default();
        for (position, inline) in inlines.iter().enumerate() {
            // A line must not start with a list marker or a footnote reference.
            let glued = match inlines.get(position + 1) {
                Some(Inline::Note(_)) => true,
                Some(Inline::Str(mark)) => list_word(mark),
                _ => false,
            };
            if matches!(inline, Inline::Space | Inline::SoftBreak) && glued {
                doc += literal(" ");
            } else {
                doc += self.inline(inline, depth)?;
            }
        }
        Ok(doc)
    }

    fn inline(&mut self, inline: &Inline, depth: usize) -> Result<Doc> {
        let smart = self.enabled(Extension::Smart) || self.enabled(Extension::SmartQuotes);
        let rendered = match inline {
            Inline::Str(text) => {
                let special =
                    self.enabled(Extension::SpecialStrings) || self.enabled(Extension::Smart);
                let text = if special && text.contains(['—', '–', '…', '’', '\u{ad}']) {
                    Cow::Owned(
                        text.replace('—', "---")
                            .replace('–', "--")
                            .replace('…', "...")
                            .replace('’', "'")
                            .replace('\u{ad}', "\\-"),
                    )
                } else {
                    Cow::Borrowed(&**text)
                };
                let escape = text.starts_with(['*', '#', '|']);
                if escape {
                    after_break("\u{200b}") + literal(text)
                } else {
                    literal(text)
                }
            }
            Inline::Space => space(),
            Inline::SoftBreak if self.options.wrap_text == WrapOption::WrapPreserve => cr(),
            Inline::SoftBreak => space(),
            Inline::LineBreak => literal("\\\\") + cr(),
            Inline::Emph(body) => self.delimit("/", body, "/", depth)?,
            Inline::Strong(body) => self.delimit("*", body, "*", depth)?,
            Inline::Underline(body) => self.delimit("_", body, "_", depth)?,
            Inline::Strikeout(body) => self.delimit("+", body, "+", depth)?,
            Inline::Superscript(body) => self.delimit("^{", body, "}", depth)?,
            Inline::Subscript(body) => self.delimit("_{", body, "}", depth)?,
            Inline::SmallCaps(body) => self.inlines(body, depth + 1)?,
            // An empty span with an id is an anchor. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes it
            // only for a span without classes or attributes; native mode
            // keeps the anchor of each such span.
            Inline::Span(b)
                if b.1.is_empty()
                    && !b.0.id.is_empty()
                    && (self.options.native_features
                        || b.0.classes.is_empty() && b.0.attributes.is_empty()) =>
            {
                literal(weavon_data::concat3("<<", &b.0.id, ">>"))
            }
            Inline::Span(b) => {
                let (_, body) = &**b;
                self.inlines(body, depth + 1)?
            }
            Inline::Code(b) => {
                let (_, s) = &**b;
                let marker = if s.contains('=') && !s.contains('~') {
                    '~'
                } else {
                    '='
                };
                literal(weavon_data::concat3(
                    (marker).encode_utf8(&mut [0; 4]),
                    s,
                    (marker).encode_utf8(&mut [0; 4]),
                ))
            }
            Inline::Quoted(kind, body) => {
                let (start, end) = match (kind, smart) {
                    (QuoteType::SingleQuote, false) => ("‘", "’"),
                    (QuoteType::DoubleQuote, false) => ("“", "”"),
                    (QuoteType::SingleQuote, true) => ("'", "'"),
                    (QuoteType::DoubleQuote, true) => ("\"", "\""),
                };
                self.delimit(start, body, end, depth)?
            }
            Inline::Math(kind, body) => {
                let (start, end) = match kind {
                    MathType::InlineMath => ("\\(", "\\)"),
                    MathType::DisplayMath => ("\\[", "\\]"),
                };
                literal(weavon_data::concat3(start, body, end))
            }
            Inline::RawInline(b) if raw_format(&b.0) => literal(&b.1),
            Inline::RawInline(_) => {
                self.context
                    .report(LogMessage::InlineNotRendered(weavon_native::show_inline(
                        inline,
                        self.context
                            .limits
                            .max_nesting_depth
                            .min(crate::shared::STACK_LIMIT),
                    )));
                Doc::default()
            }
            Inline::Link(b) => {
                let (_, body, target) = &**b;
                self.link(body, target, depth)?
            }
            Inline::Image(b) => {
                let (_, _, target) = &**b;
                literal(weavon_data::concat3("[[", &url(target), "]]"))
            }
            Inline::Note(blocks) => {
                let index = self.notes.len();
                let label = weavon_data::wrap_u64("[fn:", (index + 1) as u64, "]");
                self.notes.push(Doc::default());
                let note = self.blocks(blocks, depth + 1)?;
                *self.notes.at_mut(index) = hang(
                    label.len() + 1,
                    literal(weavon_data::concat2(&label, " ")),
                    note,
                );
                literal(label)
            }
            Inline::Cite(b) if self.enabled(Extension::Citations) && !b.0.is_empty() => {
                let (citations, _) = &**b;
                let style = match citations.as_slice() {
                    [citation, ..] if citation.mode == CitationMode::AuthorInText => "/t",
                    [citation] if citation.mode == CitationMode::SuppressAuthor => "/na",
                    _ => "",
                };
                let mut doc = literal(weavon_data::concat3("[cite", style, ":"));
                for (index, citation) in citations.iter().enumerate() {
                    if index > 0 {
                        doc += literal(";") + space();
                    }
                    if !citation.prefix.is_empty() {
                        doc += self.inlines(&citation.prefix, depth + 1)? + space();
                    }
                    doc += literal(weavon_data::concat2("@", &citation.id));
                    doc += self.citation_suffix(&citation.suffix, depth)?;
                }
                doc + literal("]")
            }
            Inline::Cite(b) => {
                let (_, body) = &**b;
                self.inlines(body, depth + 1)?
            }
        };
        Ok(rendered)
    }

    /// Writes a citation suffix. A suffix that does not start with white space
    /// loses its leading comma, and a comma separates it from the key unless it
    /// starts with a locator such as `p. 12`.
    fn citation_suffix(&mut self, suffix: &[Inline], depth: usize) -> Result<Doc> {
        if matches!(suffix.first(), Some(Inline::Space | Inline::SoftBreak)) {
            let start = suffix
                .iter()
                .position(|inline| !matches!(inline, Inline::Space | Inline::SoftBreak))
                .unwrap_or(suffix.len());
            if start == suffix.len() {
                return Ok(Doc::default());
            }
            let suffix = locator_space(suffix.get(start..).unwrap_or_default());
            return Ok(space() + self.inlines(&suffix, depth + 1)?);
        }
        let mut suffix = suffix.to_vec();
        if let Some(Inline::Str(first)) = suffix.first_mut()
            && let Some(rest) = first.strip_prefix(',')
        {
            if rest.is_empty() {
                suffix.remove(0);
            } else {
                *first = weavon_core::shared::text_from(rest);
            }
        }
        let start = suffix
            .iter()
            .position(|inline| !matches!(inline, Inline::Space | Inline::SoftBreak))
            .unwrap_or(suffix.len());
        if start == suffix.len() {
            return Ok(Doc::default());
        }
        let text = self.inlines(
            &locator_space(suffix.get(start..).unwrap_or_default()),
            depth + 1,
        )?;
        if locator(&text.render(None)) {
            Ok(space() + text)
        } else {
            Ok(space() + literal(",") + space() + text)
        }
    }

    fn delimit(&mut self, start: &str, body: &[Inline], end: &str, depth: usize) -> Result<Doc> {
        Ok(literal(start) + self.inlines(body, depth + 1)? + literal(end))
    }

    fn link(&mut self, body: &[Inline], target: &Target, depth: usize) -> Result<Doc> {
        let destination = url(target);
        let description = self.inlines(body, depth + 1)?;
        let text = description.render(None);
        if text == target.url && !text.contains(char::is_whitespace) {
            return Ok(literal(weavon_data::concat3("[[", &destination, "]]")));
        }
        let trailing_bracket = text.ends_with(']');
        let content = text.strip_suffix(']').unwrap_or(&text);
        let mut escaped = String::with_capacity(text.len());
        let mut chars = content.chars().peekable();
        while let Some(c) = chars.next() {
            escaped.push(c);
            if c == ']'
                && (chars.peek() == Some(&']') || (chars.peek().is_none() && trailing_bracket))
            {
                escaped.push('\u{200b}');
            }
        }
        let end = if trailing_bracket {
            "\u{200b}]]]"
        } else {
            "]]"
        };
        Ok(literal(weavon_data::concat5(
            "[[",
            &destination,
            "][",
            &escaped,
            end,
        )))
    }
}

fn url(target: &Target) -> String {
    let url = &target.url;
    let prefix = if url.is_empty()
        || scheme(url)
        || url.starts_with(['#', '/'])
        || url.starts_with("./")
        || url.starts_with("../")
    {
        ""
    } else {
        "file:"
    };
    weavon_data::concat2(prefix, &(url.replace('[', "\\[").replace(']', "\\]")))
}

/// Returns `true` when text starts with a locator: a word with a digit, or a
/// locator label such as `p.` or `chap.` before a word with a digit.
/// Pandoc writes the no-break space after a locator label, as in `p. 12`,
/// as a normal space.
fn locator_space(suffix: &[Inline]) -> Vec<Inline> {
    let mut suffix = suffix.to_vec();
    if let Some(Inline::Str(first)) = suffix.first_mut()
        && let Some((label, rest)) = first.split_once('\u{a0}')
        && !label.is_empty()
        && locator(first)
    {
        *first = weavon_core::shared::text_owned(weavon_data::concat3(label, " ", rest));
    }
    suffix
}

fn locator(text: &str) -> bool {
    let digit = |word: &str| word.bytes().any(|b| b.is_ascii_digit());
    let mut words = text.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    digit(first)
        || (weavon_data::cold::contains_line(
            weavon_data::cold::ORG_LOCATORS,
            first.strip_suffix('.').unwrap_or(first),
        ) && words.next().is_some_and(digit))
}

fn list_word(word: &str) -> bool {
    word == "-"
        || word
            .strip_suffix(['.', ')'])
            .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}
