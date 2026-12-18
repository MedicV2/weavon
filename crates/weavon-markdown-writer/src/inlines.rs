//! Inline elements.

use crate::Result;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Citation, CitationMode, Format, Inline, MathType, QuoteType, Target, Text};
use weavon_core::shared::{IntoText, text_from};
use weavon_core::{Extension, FormatId, LogMessage, WrapOption};
use weavon_layout::{Doc, blankline, cr, empty, literal, space};

use crate::escape::is_interrupting_marker;
use weavon_core::shared::{is_haskell_alphanum, stringify};

use crate::{LinkRef, Variant, W};

mod critic;
mod images;
mod links;
mod scripts;

use critic::{critic_kind, critic_marks};
pub(crate) use images::alt_inlines;
use links::destination;
pub(crate) use links::reference_key;

enum SpanStyle {
    Underline,
    SmallCaps,
}

enum SpanForm {
    Span(&'static str),
    Delimited(&'static str, &'static str),
    Upper,
}

fn bare_citation_key(key: &str) -> bool {
    let is_key_char = |c| c == '_' || is_haskell_alphanum(c);
    let mut chars = key.trim_end_matches(is_haskell_space).chars().peekable();
    if !chars.next().is_some_and(|c| c == '*' || is_key_char(c)) {
        return false;
    }
    while let Some(c) = chars.next() {
        if is_key_char(c) {
            continue;
        }
        if !":.#$%&-+?<>~/".contains(c) {
            return false;
        }
        if matches!(c, ':' | '/') {
            while chars.next_if_eq(&'/').is_some() {}
        }
        if !chars.next().is_some_and(is_key_char) {
            return false;
        }
    }
    true
}

/// Returns `true` when the inlines after a shortcut reference `[text]` would
/// change its meaning: a link, a citation or a bracket text next to it, or a
/// parenthesis or a colon right after it.
fn continues_reference(rest: &[Inline]) -> bool {
    fn opens_bracket(inline: &Inline) -> bool {
        match inline {
            Inline::Link(..) | Inline::Cite(..) => true,
            Inline::Str(text) => text.starts_with('['),
            Inline::RawInline(b) => {
                let (_, text) = &**b;
                text.starts_with('[')
            }
            _ => false,
        }
    }
    match rest {
        [
            Inline::Space | Inline::SoftBreak | Inline::LineBreak,
            next,
            ..,
        ] => opens_bracket(next),
        [Inline::Str(text), ..] => text.starts_with(['[', '(', ':']),
        [Inline::RawInline(b), ..] => b.1.starts_with(['[', '(', ':']),
        [next, ..] => opens_bracket(next),
        [] => false,
    }
}

fn short_id_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.') || !b.is_ascii()
}

impl W<'_> {
    fn attr_parts(&self, attr: &Attr) -> Vec<String> {
        let mut parts = Vec::new();
        if !attr.id.is_empty() {
            let id = &attr.id;
            if (self.round_trip || self.opts.native_features) && !id.bytes().all(short_id_byte) {
                let value = id
                    .replace('&', "&amp;")
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\n', "&#10;")
                    .replace('\r', "&#13;")
                    .replace('\t', "&#9;");
                parts.push(weavon_ast::join_text!("id=\"", value, "\""));
            } else {
                parts.push(weavon_ast::join_text!("#", id));
            }
        }
        for class in attr.classes.iter().filter(|class| !class.is_empty()) {
            parts.push(weavon_ast::join_text!(".", class));
        }
        for (key, value) in &attr.attributes {
            parts.push(format!(
                "{key}=\"{}\"",
                value.replace('\\', "\\\\").replace('"', "\\\"")
            ));
        }
        parts
    }

    /// Returns the attributes in the brace form `{#id .class key="value"}`.
    pub(crate) fn attr_text(&self, attr: &Attr) -> Text {
        format!("{{{}}}", self.attr_parts(attr).join(" ")).into_text()
    }

    /// The brace form of attributes, with a line break permitted between parts.
    pub(crate) fn attr_doc(&self, attr: &Attr) -> Doc {
        let mut out = literal("{");
        for (index, part) in self.attr_parts(attr).into_iter().enumerate() {
            if index > 0 {
                out += space();
            }
            out += literal(part);
        }
        out + literal("}")
    }
}

/// Returns the length of the longest run of `c` in `text`.
pub(crate) fn longest_run(text: &str, c: char) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for ch in text.chars() {
        if ch == c {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

/// A text whose line breaks are breaks of the layout.
fn lines(text: &str) -> Doc {
    let mut out = empty();
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out += cr();
        }
        out += literal(line);
    }
    out
}

/// Returns `true` when the element ends a line or a word for the purpose of
/// line-start escapes.
fn is_separator(inline: Option<&Inline>) -> bool {
    matches!(
        inline,
        None | Some(Inline::Space | Inline::SoftBreak | Inline::LineBreak)
    )
}

impl W<'_> {
    /// Renders a list of inlines that starts at the start of a line.
    pub(crate) fn inlines(&mut self, inlines: &[Inline]) -> Result<Doc> {
        self.inline_list(inlines, true)
    }

    /// Renders a list of inlines. `line_start` is `true` when the first
    /// element is at the start of a line.
    pub(crate) fn inline_list(&mut self, inlines: &[Inline], line_start: bool) -> Result<Doc> {
        self.inline_list_with_breaks(inlines, line_start, line_start)
    }

    /// Renders a list of inlines where `line_start` applies to the first
    /// element and `breaks_start_line` applies after any `LineBreak`.
    pub(crate) fn inline_list_with_breaks(
        &mut self,
        inlines: &[Inline],
        line_start: bool,
        breaks_start_line: bool,
    ) -> Result<Doc> {
        self.enter()?;
        let result = self.inline_list_inner(inlines, line_start, breaks_start_line);
        self.leave();
        let out = result?;
        let in_list = self.list_level > 0;
        Ok(weavon_layout::freeze_space_before(out, |word| {
            is_interrupting_marker(word, in_list)
        }))
    }

    fn inline_list_inner(
        &mut self,
        inlines: &[Inline],
        line_start: bool,
        breaks_start_line: bool,
    ) -> Result<Doc> {
        let mut out = empty();
        let mut at_start = line_start;
        // The index of the next inline to render; a CriticMarkup form can
        // use more than one inline.
        let mut skip = 0;
        for (index, inline) in inlines.iter().enumerate() {
            if index < skip {
                continue;
            }
            let inline = match inline {
                Inline::LineBreak | Inline::SoftBreak if self.breaks_as_spaces => &Inline::Space,
                _ => inline,
            };
            let next = inlines.get(index + 1);
            if let Some((old, new)) = self.critic_substitution(inline, next) {
                skip = index + 2;
                at_start = false;
                out += self.critic_pair(old, new)?;
                continue;
            }
            if let Some((range, note, end)) = self.critic_comment(inlines, index) {
                skip = end + 1;
                at_start = false;
                out += self.critic_note(range, note)?;
                // The end mark can hold other marks, such as the end of
                // another comment or a bookmark anchor. They stay.
                if let Some(Inline::Span(mark)) = inlines.get(end)
                    && !mark.1.is_empty()
                {
                    out += self.inline_list(&mark.1, false)?;
                }
                continue;
            }
            let doc = match inline {
                Inline::Str(text) => self.render_str(text, at_start, next),
                Inline::SoftBreak
                    if self.opts.wrap_text == WrapOption::WrapPreserve
                        && (!self.in_heading || self.heading_has_breaks)
                        && !(!self.plain() && self.has(Extension::HardLineBreaks)) =>
                {
                    cr()
                }
                Inline::Space | Inline::SoftBreak if self.in_script => literal("\\ "),
                Inline::Space | Inline::SoftBreak => space(),
                Inline::LineBreak => self.line_break(),
                other => self.inline(other, inlines.at(index + 1..))?,
            };
            // Pandoc separates math from a following digit or empty text
            // with an HTML comment in each form of the math, also when it
            // converts the math.
            let digit_after = matches!(inline, Inline::Math(..))
                && matches!(next, Some(Inline::Str(s))
                    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()));
            let doc = if !digit_after || self.variant == Variant::Markua {
                doc
            } else {
                self.append_math_separator(doc)
            };
            at_start = matches!(inline, Inline::LineBreak) && breaks_start_line && !self.in_heading;
            out += doc;
        }
        Ok(out)
    }

    #[inline(never)]
    fn render_str(&self, text: &str, at_start: bool, next: Option<&Inline>) -> Doc {
        let upper;
        let text = if self.upper {
            upper = text.to_uppercase();
            &upper
        } else {
            text
        };
        let escaped = self.escape_text(text);
        let mut escaped = if at_start {
            self.escape_line_start(text, escaped, is_separator(next))
        } else {
            escaped
        };
        if text.ends_with('!')
            && matches!(next, Some(Inline::Link(..) | Inline::Span(..)))
            && escaped.ends_with('!')
        {
            let prefix = escaped.at(..escaped.len() - 1);
            escaped = weavon_ast::join_text!(prefix, "\\!").into_text();
        }
        literal(escaped)
    }

    #[inline(never)]
    fn append_math_separator(&mut self, doc: Doc) -> Doc {
        if self.has(Extension::RawAttribute) {
            doc + literal("`<!-- -->`{=html}")
        } else if self.has(Extension::RawHtml) {
            doc + literal(self.separator_comment())
        } else {
            self.messages
                .push(LogMessage::InlineNotRendered(weavon_native::show_inline(
                    &Inline::raw_inline(Format::new("html"), "<!-- -->".into_text()),
                    self.max_depth,
                )));
            doc
        }
    }

    pub(crate) fn line_break(&self) -> Doc {
        if self.in_heading && self.variant == Variant::Commonmark && !self.plain() {
            return if self.has(Extension::HardLineBreaks) {
                cr()
            } else {
                literal("\\") + cr()
            };
        }
        if self.in_heading {
            return if self.in_script {
                literal("\\ ")
            } else {
                space()
            };
        }
        if self.plain() || self.variant == Variant::Markua || self.has(Extension::HardLineBreaks) {
            return cr();
        }
        if self.variant == Variant::Commonmark || self.has(Extension::EscapedLineBreaks) {
            literal("\\") + cr()
        } else {
            literal("  ") + cr()
        }
    }

    fn inline(&mut self, inline: &Inline, rest: &[Inline]) -> Result<Doc> {
        let plain = self.plain();
        if self.in_toc {
            // An entry of the table of contents has no notes and no links.
            match inline {
                Inline::Note(_) => return Ok(empty()),
                Inline::Link(b) => {
                    let (_, content, _) = &**b;
                    return self.inline_list(content, false);
                }
                _ => {}
            }
        }
        Ok(match inline {
            Inline::Str(_) | Inline::Space | Inline::SoftBreak | Inline::LineBreak => empty(),
            Inline::Emph(content) if matches!(content.as_slice(), [Inline::Emph(_)]) => {
                // Pandoc writes directly nested emphasis as no emphasis.
                match content.as_slice() {
                    [Inline::Emph(inner)] => self.inline_list(inner, false)?,
                    _ => empty(),
                }
            }
            Inline::Emph(content) => {
                let mark = match (plain, self.has(Extension::Gutenberg) && !self.in_math) {
                    (false, _) => "*",
                    (true, true) => "_",
                    (true, false) => "",
                };
                self.delimited(content, mark, mark)?
            }
            Inline::Strong(content) if plain && self.has(Extension::Gutenberg) => {
                let outer = std::mem::replace(&mut self.upper, true);
                let inner = self.delimited(content, "", "");
                self.upper = outer;
                inner?
            }
            Inline::Strong(content) => {
                let mark = if plain { "" } else { "**" };
                self.delimited(content, mark, mark)?
            }
            Inline::Strikeout(content) => {
                if self.variant == Variant::Markua || self.has(Extension::Strikeout) {
                    self.delimited(content, "~~", "~~")?
                } else if self.has(Extension::RawHtml) {
                    self.delimited(content, "<s>", "</s>")?
                } else {
                    self.delimited(content, "", "")?
                }
            }
            Inline::Superscript(content) => self.script(content, true)?,
            Inline::Subscript(content) => self.script(content, false)?,
            Inline::SmallCaps(content) => self.styled_span(SpanStyle::SmallCaps, content)?,
            Inline::Underline(content) if content.is_empty() => empty(),
            Inline::Underline(content) => self.styled_span(SpanStyle::Underline, content)?,
            Inline::Quoted(kind, content) => {
                let inner = self.inline_list(content, false)?;
                self.wrap_quoted(*kind, inner)
            }
            Inline::Cite(b) => {
                let (citations, fallback) = &**b;
                self.cite(citations, fallback)?
            }
            Inline::Code(b) => {
                let (attr, text) = &**b;
                self.code(attr, text)
            }
            Inline::Math(kind, text) => self.math(*kind, text)?,
            Inline::RawInline(b) => {
                let (format, text) = &**b;
                self.inline_raw(inline, format, text)
            }
            Inline::Link(b) => {
                let (attr, content, target) = &**b;
                let collapsed = !self.shortcut_references() || continues_reference(rest);
                self.link(attr, content, target, collapsed)?
            }
            Inline::Image(b) => {
                let (attr, content, target) = &**b;
                self.image(attr, content, target)?
            }
            Inline::Note(blocks) => self.inline_note(inline, blocks)?,
            Inline::Span(b) => {
                let (attr, content) = &**b;
                self.span(attr, content)?
            }
        })
    }

    #[inline(never)]
    fn wrap_quoted(&self, kind: QuoteType, inner: Doc) -> Doc {
        let ascii = self.has(Extension::Smart) || self.variant == Variant::Markua;
        let (open, close) = match (kind, ascii, self.opts.prefer_ascii) {
            (QuoteType::SingleQuote, true, _) => ("'", "'"),
            (QuoteType::DoubleQuote, true, _) => ("\"", "\""),
            (QuoteType::SingleQuote, false, true) => ("&lsquo;", "&rsquo;"),
            (QuoteType::DoubleQuote, false, true) => ("&ldquo;", "&rdquo;"),
            (QuoteType::SingleQuote, false, false) => ("\u{2018}", "\u{2019}"),
            (QuoteType::DoubleQuote, false, false) => ("\u{201C}", "\u{201D}"),
        };
        literal(open) + inner + literal(close)
    }

    #[inline(never)]
    fn inline_raw(&mut self, inline: &Inline, format: &Format, text: &str) -> Doc {
        let name = format.as_str().to_lowercase();
        self.raw_inline(&name, text).unwrap_or_else(|| {
            self.messages
                .push(LogMessage::InlineNotRendered(weavon_native::show_inline(
                    inline,
                    self.max_depth,
                )));
            empty()
        })
    }

    #[inline(never)]
    fn inline_note(&mut self, inline: &Inline, blocks: &[weavon_ast::Block]) -> Result<Doc> {
        let key = crate::note_key(inline);
        let body = if self.note_keys.contains(&key) {
            crate::NoteBody::Inner(key)
        } else {
            // The copy of a deeper tree could overflow the stack.
            let room = self.max_depth.saturating_sub(self.depth);
            if crate::deeper_than(blocks, room) {
                return Err(crate::depth_error().into());
            }
            #[cfg(test)]
            {
                self.note_copies += 1;
            }
            crate::NoteBody::Owned(blocks.to_vec())
        };
        self.note_count += 1;
        let number = self.note_count;
        self.notes.push(crate::PendingNote {
            body,
            state: crate::NoteState {
                number,
                depth: self.depth,
                upper: self.upper,
                breaks_as_spaces: (self.in_heading && !self.heading_has_breaks)
                    || self.breaks_as_spaces,
            },
        });
        Ok(
            if self.has(Extension::Footnotes) || self.variant == Variant::Markua {
                literal(format!("[^{}{number}]", self.opts.identifier_prefix))
            } else {
                literal(format!("[{}{number}]", self.opts.identifier_prefix))
            },
        )
    }

    /// Renders content between delimiters. Outer breakable spaces and line
    /// breaks go outside non-HTML delimiters, and empty content gives nothing.
    fn delimited(&mut self, content: &[Inline], open: &str, close: &str) -> Result<Doc> {
        if content.is_empty() {
            return Ok(empty());
        }
        let inner = self.inline_list(content, false)?;
        if open.starts_with('<') {
            return Ok(literal(open) + inner + literal(close));
        }
        let (lead, mid, trail) = weavon_layout::split_edges(inner);
        Ok(lead + (literal(open) + mid + literal(close)) + trail)
    }

    /// Returns the attributes with the identifier prefix of the options
    /// before the identifier.
    pub(crate) fn prefixed<'x>(&self, attr: &'x Attr) -> std::borrow::Cow<'x, Attr> {
        if self.opts.identifier_prefix.is_empty() || attr.id.is_empty() {
            return std::borrow::Cow::Borrowed(attr);
        }
        let mut out = attr.clone();
        out.id = weavon_ast::join_text!(self.opts.identifier_prefix, attr.id).into_text();
        std::borrow::Cow::Owned(out)
    }

    /// Returns `true` when links and images take attributes in braces.
    pub(crate) fn link_attributes(&self) -> bool {
        self.has(Extension::LinkAttributes) || self.has(Extension::Attributes)
    }

    /// Renders lines of inlines joined with hard line breaks.
    pub(crate) fn inline_lines(&mut self, parts: &[&[Inline]]) -> Result<Doc> {
        let mut out = empty();
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                out += self.line_break();
            }
            out += self.inline_list(part, true)?;
        }
        Ok(out)
    }

    pub(crate) fn code(&self, attr: &Attr, text: &str) -> Doc {
        if self.plain() {
            return literal(text);
        }
        let ticks = "`".repeat(longest_run(text, '`') + 1);
        let pad = if text.contains('`') { " " } else { "" };
        let out = literal(format!("{ticks}{pad}{text}{pad}{ticks}"));
        if self.variant == Variant::Markua {
            return out + self.markua_attrs(attr, "", "").map_or_else(empty, literal);
        }
        if !attr.is_empty()
            && (self.has(Extension::InlineCodeAttributes) || self.has(Extension::Attributes))
        {
            return out + self.attr_doc(&self.prefixed(attr));
        }
        out
    }

    fn math(&mut self, kind: MathType, text: &str) -> Result<Doc> {
        let display = kind == MathType::DisplayMath;
        if self.variant == Variant::Markua {
            return Ok(if display {
                let text = text.strip_suffix('\n').unwrap_or(text);
                blankline()
                    + literal("{format: latex}")
                    + cr()
                    + literal("```")
                    + cr()
                    + literal(text)
                    + cr()
                    + literal("```")
                    + blankline()
            } else {
                literal(weavon_ast::join_text!("`", text, "`$"))
            });
        }
        let text = if display { text } else { text.trim() };
        let syntax = [
            Extension::TexMathGfm,
            Extension::TexMathDollars,
            Extension::TexMathSingleBackslash,
            Extension::TexMathDoubleBackslash,
        ]
        .into_iter()
        .find(|extension| self.has(*extension));
        Ok(match (syntax, display) {
            (None, _) => return self.math_fallback(kind, text),
            (Some(Extension::TexMathGfm), true) => {
                let text = text.trim_matches('\n');
                cr() + literal("``` math") + cr() + literal(text) + cr() + literal("```") + cr()
            }
            (Some(Extension::TexMathGfm), false) => {
                literal(weavon_ast::join_text!("$`", text, "`$"))
            }
            (Some(Extension::TexMathDollars), true) => {
                literal(weavon_ast::join_text!("$$", text, "$$"))
            }
            (Some(Extension::TexMathDollars), false) => {
                literal(weavon_ast::join_text!("$", text, "$"))
            }
            (Some(Extension::TexMathSingleBackslash), true) => {
                literal(weavon_ast::join_text!("\\[", text, "\\]"))
            }
            (Some(Extension::TexMathSingleBackslash), false) => {
                literal(weavon_ast::join_text!("\\(", text, "\\)"))
            }
            (Some(_), true) => literal(weavon_ast::join_text!("\\\\[", text, "\\\\]")),
            (Some(_), false) => literal(weavon_ast::join_text!("\\\\(", text, "\\\\)")),
        })
    }

    /// Writes math when the format has no math syntax: the conversion of
    /// `weavon-math` as inlines, or the TeX in dollars with a warning.
    fn math_fallback(&mut self, kind: MathType, tex: &str) -> Result<Doc> {
        let display = kind == MathType::DisplayMath;
        let remaining = self.max_depth.saturating_sub(self.depth);
        let inlines = match weavon_math::to_inlines(kind, tex, remaining) {
            Ok(inlines) => inlines,
            Err(error) => {
                self.messages.push(LogMessage::CouldNotConvertTexMath(
                    text_from(tex),
                    error.detail(tex).into_text(),
                ));
                let delimiter = if display { "$$" } else { "$" };
                vec![Inline::Str(
                    format!("{delimiter}{tex}{delimiter}").into_text(),
                )]
            }
        };
        let outer_math = std::mem::replace(&mut self.in_math, !display);
        let outer_upper = std::mem::replace(&mut self.upper, false);
        let body = self.inline_list(&inlines, false);
        self.in_math = outer_math;
        self.upper = outer_upper;
        let body = body?;
        Ok(if display { cr() + body + cr() } else { body })
    }

    pub(crate) fn raw_inline(&self, format: &str, text: &str) -> Option<Doc> {
        if self.plain() && format == FormatId::Plain {
            return Some(literal(text));
        }
        let own = match self.variant {
            Variant::Commonmark => {
                matches!(
                    FormatId::from_name(format),
                    Some(
                        FormatId::Markdown
                            | FormatId::Commonmark
                            | FormatId::Gfm
                            | FormatId::CommonmarkX
                    )
                )
            }
            Variant::Markdown => format.starts_with("markdown"),
            _ => false,
        };
        if own {
            return Some(literal(text));
        }
        if self.has(Extension::RawAttribute) {
            let ticks = "`".repeat(longest_run(text, '`') + 1);
            return Some(literal(format!("{ticks}{text}{ticks}{{={format}}}")));
        }
        let html = matches!(
            FormatId::from_name(format),
            Some(FormatId::Html | FormatId::Html4 | FormatId::Html5)
        );
        let tex = format == FormatId::Latex || format == "tex";
        if html && self.has(Extension::RawHtml) && self.has(Extension::XMdxSafe) {
            return Some(literal(crate::mdx::sanitize_html(text)));
        }
        (html && self.has(Extension::RawHtml) || tex && self.has(Extension::RawTex))
            .then(|| literal(text))
    }

    fn cite(&mut self, citations: &[Citation], fallback: &[Inline]) -> Result<Doc> {
        if !self.has(Extension::Citations) || citations.is_empty() {
            return self.inline_list(fallback, false);
        }
        let first_in_text = citations
            .first()
            .is_some_and(|c| c.mode == CitationMode::AuthorInText);
        let mut parts = Vec::new();
        let mut in_text_suffix = empty();
        for (index, citation) in citations.iter().enumerate() {
            let in_text = index == 0 && first_in_text;
            let mut part = empty();
            if !citation.prefix.is_empty() && !in_text {
                part += self.inline_list(&citation.prefix, false)? + space();
            }
            let dash = if citation.mode == CitationMode::SuppressAuthor {
                "-"
            } else {
                ""
            };
            part += if bare_citation_key(&citation.id) {
                literal(format!("{dash}@{}", citation.id))
            } else {
                literal(format!("{dash}@{{{}}}", citation.id))
            };
            let suffix = citation.suffix.as_slice();
            if in_text {
                // The suffix of an author-in-text citation opens the bracket
                // group of the other citations.
                in_text_suffix = self.inline_list(suffix, false)?;
            } else if !suffix.is_empty() {
                let separated = match suffix.first() {
                    Some(Inline::Space | Inline::SoftBreak) => true,
                    Some(Inline::Str(s)) => s.starts_with([',', ';', ':', '.']),
                    _ => false,
                };
                if !separated {
                    part += space();
                }
                part += self.inline_list(suffix, false)?;
            }
            parts.push(part);
        }
        let join = |parts: Vec<Doc>| {
            let mut out = empty();
            for (index, part) in parts.into_iter().enumerate() {
                if index > 0 {
                    out += literal("; ");
                }
                out += part;
            }
            out
        };
        if !first_in_text {
            return Ok(literal("[") + join(parts) + literal("]"));
        }
        let mut rest = parts.into_iter();
        let key = rest.next().unwrap_or_else(empty);
        let rest = join(rest.collect());
        let group = match (in_text_suffix.is_empty(), rest.is_empty()) {
            (true, true) => return Ok(key),
            (false, false) => in_text_suffix + literal(";") + space() + rest,
            (false, true) => in_text_suffix,
            (true, false) => rest,
        };
        Ok(key + space() + literal("[") + group + literal("]"))
    }

    fn styled_span(&mut self, style: SpanStyle, content: &[Inline]) -> Result<Doc> {
        let native = self.has(Extension::NativeSpans);
        let raw = self.has(Extension::RawHtml);
        let bracketed = self.has(Extension::BracketedSpans);
        let form = match style {
            SpanStyle::Underline if self.plain() => SpanForm::Delimited("", ""),
            SpanStyle::Underline if bracketed => SpanForm::Delimited("[", "]{.underline}"),
            SpanStyle::Underline if native => SpanForm::Span("underline"),
            SpanStyle::Underline if raw => SpanForm::Delimited("<u>", "</u>"),
            SpanStyle::Underline => SpanForm::Delimited("*", "*"),
            SpanStyle::SmallCaps if !self.plain() && (native || raw) => SpanForm::Span("smallcaps"),
            SpanStyle::SmallCaps => SpanForm::Upper,
        };
        match form {
            SpanForm::Span(class) => {
                let attr = Attr::new("", vec![class.into_text()], Vec::new());
                self.span(&attr, content)
            }
            SpanForm::Delimited(open, close) => {
                if matches!(style, SpanStyle::Underline) && open == "*" {
                    return self.underline_emph_fallback(content);
                }
                self.delimited(content, open, close)
            }
            SpanForm::Upper => {
                let outer = std::mem::replace(&mut self.upper, true);
                let inner = self.inline_list(content, false);
                self.upper = outer;
                inner
            }
        }
    }

    #[inline(never)]
    fn underline_emph_fallback(&mut self, content: &[Inline]) -> Result<Doc> {
        if let [Inline::Emph(inner)] = content {
            return self.inline_list(inner, false);
        }
        let before_notes = self.note_count;
        let before_messages = self.messages.len();
        let first = self.delimited(content, "*", "*")?;
        let added_math_warn = self
            .messages
            .at(before_messages..)
            .iter()
            .any(|m| matches!(m, LogMessage::CouldNotConvertTexMath(..)));
        if (self.note_count != before_notes || added_math_warn)
            && self.image_label_depth < 3
            && self.image_label_repeats < 64
        {
            self.image_label_depth += 1;
            self.image_label_repeats += 1;
            let messages = self.messages.len();
            let second = self.delimited(content, "*", "*");
            let repeated_messages = self.messages.split_from(messages);
            self.messages
                .extend(repeated_messages.into_iter().filter(|message| {
                    !matches!(
                        message,
                        LogMessage::BlockNotRendered(_) | LogMessage::InlineNotRendered(_)
                    )
                }));
            self.image_label_depth -= 1;
            return second;
        }
        Ok(first)
    }

    #[inline(never)]
    fn wrap_markua_span(&self, attr: &Attr, inner: Doc) -> Doc {
        let attrs = self.markua_attrs(attr, "", "").map_or_else(empty, literal);
        literal("`") + inner + literal("`") + attrs
    }

    #[inline(never)]
    fn html_span_open(&self, attr: &Attr) -> Doc {
        crate::html::html_open_tag("span", &self.html_attr_parts(attr))
    }

    #[inline(never)]
    fn wrap_span(&self, attr: &Attr, inner: Doc) -> Doc {
        let before = match attr.classes.first().map(Text::as_str) {
            Some("csl-block" | "csl-left-margin" | "csl-indent") if attr.classes.len() == 1 => cr(),
            _ => empty(),
        };
        if self.plain() {
            return before + inner;
        }
        if self.variant == Variant::Markua {
            return before + self.wrap_markua_span(attr, inner);
        }
        if self.has(Extension::BracketedSpans) {
            return before
                + literal("[")
                + inner
                + literal("]")
                + self.attr_doc(&self.prefixed(attr));
        }
        if self.has(Extension::NativeSpans) || self.has(Extension::RawHtml) {
            return before + self.html_span_open(attr) + inner + literal("</span>");
        }
        before + inner
    }

    pub(crate) fn span(&mut self, attr: &Attr, content: &[Inline]) -> Result<Doc> {
        if !self.plain()
            && self.has(Extension::XCriticmarkup)
            && let Some(kind) = critic_kind(attr)
            && !(kind == "mark" && self.in_critic_highlight)
        {
            let (open, close) = critic_marks(kind);
            let inner = self.inline_list(content, false)?;
            return Ok(literal(open) + inner + literal(close));
        }
        if attr.id.is_empty()
            && attr.classes.as_slice() == ["emoji"]
            && matches!(content, [Inline::Str(_)])
        {
            if self.has(Extension::Emoji)
                && let Some(name) = attr.get("data-emoji")
            {
                return Ok(literal(weavon_ast::join_text!(":", name, ":")));
            }
            return self.inline_list(content, false);
        }
        if self.has(Extension::Mark)
            && attr.id.is_empty()
            && attr.attributes.is_empty()
            && attr.classes.as_slice() == ["mark"]
        {
            let inner = self.inline_list(content, false)?;
            return Ok(literal("==") + inner + literal("=="));
        }
        if attr.is_empty() && self.variant != Variant::Markua {
            return self.inline_list(content, false);
        }
        let inner = self.inline_list(content, false)?;
        Ok(self.wrap_span(attr, inner))
    }
}

/// The white space of Haskell's `isSpace`.
pub(crate) fn is_haskell_space(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t'..='\r' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{202f}'
            | '\u{205f}' | '\u{3000}'
    )
}

#[cfg(test)]
mod tests {
    use weavon_ast::{Attr, Block, Inline};
    use weavon_core::{WriterOptions, default_extensions};

    use crate::{Variant, W};

    /// Nested emphasis, `n` levels of `Emph` and `Strong` in turn, with a
    /// space at each end of the innermost text.
    fn nested(n: usize) -> Vec<Inline> {
        let mut inner = vec![Inline::Space, Inline::Str("x".into()), Inline::Space];
        for level in 0..n {
            inner = vec![if level % 2 == 0 {
                Inline::Emph(inner)
            } else {
                Inline::Strong(inner)
            }];
        }
        inner
    }

    #[test]
    fn deeply_nested_delimited_inlines_render_linearly() {
        std::thread::Builder::new()
            .stack_size(1 << 28)
            .spawn(|| {
                for n in [1000, 4000] {
                    let list = nested(n);
                    let options = options("markdown");
                    let mut w = W::new(&options, Variant::Markdown, 2 * n + 10);
                    let text = w
                        .inline_list(&list, true)
                        .map(|doc| weavon_layout::nowrap(doc).render(None));
                    assert!(
                        text.is_ok_and(|t| t.starts_with(" **")
                            && t.ends_with("** ")
                            && t.contains('x')),
                        "{n}"
                    );
                    std::mem::forget(list);
                }
            })
            .map(|thread| thread.join().is_ok())
            .map_or_else(|_| unreachable!("the thread starts"), |ok| assert!(ok));
    }

    /// `n` notes, each in a paragraph of the note before it.
    fn note_chain(n: usize) -> Vec<Block> {
        let mut body = vec![Block::Para(vec![Inline::Str("end".into())])];
        for _ in 0..n {
            body = vec![Block::Para(vec![
                Inline::Str("n".into()),
                Inline::Note(body),
            ])];
        }
        body
    }

    #[test]
    fn nested_notes_are_copied_and_walked_once() {
        std::thread::Builder::new()
            .stack_size(1 << 28)
            .spawn(|| {
                for n in [1_000, 8_000] {
                    let blocks = note_chain(n);
                    let options = options("markdown");
                    let mut w = W::new(&options, Variant::Markdown, 4 * n + 10);
                    crate::NOTE_WALK.with(|count| count.set(0));
                    let text = w.document_doc(&blocks).map(|doc| doc.render(None));
                    let walked = crate::NOTE_WALK.with(std::cell::Cell::get);
                    let text = text.unwrap_or_default();
                    assert!(text.starts_with("n[^1]\n\n[^1]: n[^2]\n"), "{n}");
                    assert!(text.trim_end().ends_with(&format!("[^{n}]: end")), "{n}");
                    // The writer copies and checks the first note only. The
                    // inner notes take their content from it.
                    assert_eq!(w.note_copies, 1, "{n}");
                    // The depth check walks the 2n lists of the chain once,
                    // and each note finds its inner note in its own 2 lists.
                    // A walk for each inner note would visit about n² lists.
                    assert!(walked <= 4 * n + 8, "{n}: {walked} lists");
                    std::mem::forget(blocks);
                }
            })
            .map(|thread| thread.join().is_ok())
            .map_or_else(|_| unreachable!("the thread starts"), |ok| assert!(ok));
    }

    #[test]
    fn nested_notes_keep_the_numbers_of_pandoc() {
        // `pandoc -f native -t markdown`: the inner notes of the first note
        // come after the second note.
        let note = |inlines: Vec<Inline>| Inline::Note(vec![Block::Para(inlines)]);
        let s = |text: &str| Inline::Str(text.into());
        let blocks = vec![Block::Para(vec![
            s("a"),
            note(vec![s("b"), note(vec![s("c"), note(vec![s("d")])])]),
            s("e"),
            note(vec![s("f"), note(vec![s("g")])]),
        ])];
        let options = options("markdown");
        let mut w = W::new(&options, Variant::Markdown, 128);
        let text = w.document_doc(&blocks).map(|doc| doc.render(None));
        assert_eq!(
            text.unwrap_or_default(),
            "a[^1]e[^2]\n\n[^1]: b[^3]\n\n[^2]: f[^4]\n\n[^3]: c[^5]\n\n[^4]: g\n\n[^5]: d\n"
        );
    }

    #[test]
    fn a_note_counts_the_nesting_depth_of_its_position() {
        let quotes = |n: usize, inner: Vec<Block>| {
            (0..n).fold(inner, |inner, _| vec![Block::BlockQuote(inner)])
        };
        let body = quotes(100, vec![Block::Para(vec![Inline::Str("x".into())])]);
        let options = options("markdown");
        // The note alone is within the limit.
        let alone = vec![Block::Para(vec![Inline::Note(body.clone())])];
        assert!(
            W::new(&options, Variant::Markdown, 128)
                .document_doc(&alone)
                .is_ok()
        );
        // Behind 60 quotes, the note content goes past the limit.
        let deep = quotes(60, alone);
        let result = W::new(&options, Variant::Markdown, 128).document_doc(&deep);
        assert!(result.is_err_and(|e| e.to_string().contains("nested too deeply")));
    }

    fn options(format: &str) -> WriterOptions {
        let mut options = WriterOptions::default();
        options.extensions = default_extensions(format);
        options
    }

    #[test]
    fn reference_links_lookup_is_linear_at_scale() {
        use weavon_ast::Target;
        let mut opts = options("markdown");
        opts.reference_links = true;

        // 1. Many distinct links + repeated targets in one document.
        let n = 4_000usize;
        let mut inlines = Vec::with_capacity(n * 2);
        for i in 0..n {
            if i > 0 {
                inlines.push(Inline::Space);
            }
            inlines.push(Inline::link(
                Attr::default(),
                vec![Inline::Str(format!("link-{i}").into())],
                Target::new(format!("https://example.com/{i}"), ""),
            ));
        }
        let blocks = vec![Block::Para(inlines)];
        let mut w = W::new(&opts, Variant::Markdown, 128);
        let rendered = w.document_doc(&blocks).expect("render").render(None);
        assert!(rendered.contains("[link-0]"));
        assert!(rendered.contains(&format!("[link-{}]: https://example.com/{}", n - 1, n - 1)));
        let pending_probes = w.pending_target_index.probes.get();
        let label_probes = w.ref_label_index.probes.get();
        let target_probes = w.ref_target_index.probes.get();
        assert!(
            pending_probes <= 4 * n && label_probes <= 4 * n && target_probes <= 4 * n,
            "expected O(1) lookups per reference link for n={n}: pending={pending_probes}, label={label_probes}, target={target_probes}"
        );

        // 2. Many colliding text labels plus pre-claimed numeric labels to exercise
        //    both `ref_targets` and `next_free_number`.
        let m = 2_000usize;
        let mut colliding = Vec::with_capacity(m * 3);
        for i in 1..=500usize {
            colliding.push(Inline::link(
                Attr::default(),
                vec![Inline::Str(i.to_string().into())],
                Target::new(format!("https://num.example/{i}"), ""),
            ));
            colliding.push(Inline::Space);
        }
        for i in 0..m {
            if i > 0 {
                colliding.push(Inline::Space);
            }
            colliding.push(Inline::link(
                Attr::default(),
                vec![Inline::Str("same".into())],
                Target::new(format!("https://same.example/{i}"), ""),
            ));
        }
        let blocks2 = vec![Block::Para(colliding)];
        let mut w2 = W::new(&opts, Variant::Markdown, 128);
        let rendered2 = w2.document_doc(&blocks2).expect("render").render(None);
        assert!(rendered2.contains("[500]: https://num.example/500"));
        assert!(rendered2.contains("[501]: https://same.example/1"));
        let total = 500 + m;
        assert!(
            w2.ref_label_index.probes.get() <= 6 * total
                && w2.ref_target_index.probes.get() <= 6 * total
                && w2.pending_target_index.probes.get() <= 6 * total,
            "expected linear probes under colliding labels: label={}, target={}, pending={}",
            w2.ref_label_index.probes.get(),
            w2.ref_target_index.probes.get(),
            w2.pending_target_index.probes.get()
        );
    }
}
