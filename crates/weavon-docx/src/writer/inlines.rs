use std::fmt::Write;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

use crate::Result;
use weavon_ast::{Attr, Citation, Inline, MathType, QuoteType, Target};
use weavon_core::LogMessage;
use weavon_core::shared::stringify;

use super::styles::{Kind, Styles};
use super::xml::{Xml, bookmark_end, size_error};
use super::{CrossRef, Renderer};
use crate::csl;

mod fields;

pub(super) use self::fields::{ref_target, split_equation_number};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum RtlMode {
    #[default]
    Off,
    Inherited,
    Explicit,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Run<'a> {
    style: Option<&'a str>,
    lang: Option<&'a str>,
    rtl: RtlMode,
    native_lang: bool,
    marks: u8,
    bold: usize,
    italic: bool,
    vertical: Option<&'static str>,
}

const UNDERLINE: u8 = 1;
const STRIKE: u8 = 2;
const SMALL_CAPS: u8 = 4;
const MARK: u8 = 8;

impl<'a> Run<'a> {
    pub(super) fn styled<'b>(self, name: &'b str) -> Run<'b>
    where
        'a: 'b,
    {
        Run {
            style: Some(name),
            ..self
        }
    }

    pub(super) fn with_language(self, lang: Option<&'a str>) -> Self {
        Self { lang, ..self }
    }

    pub(super) fn with_inherited_rtl(self, rtl: bool) -> Self {
        Self {
            rtl: if rtl {
                RtlMode::Inherited
            } else {
                RtlMode::Off
            },
            ..self
        }
    }

    pub(super) fn with_native_lang(self, native_lang: bool) -> Self {
        Self {
            native_lang,
            ..self
        }
    }

    /// Returns the run with one more level of bold.
    pub(super) fn strong(self) -> Self {
        Self {
            bold: self.bold + 1,
            ..self
        }
    }

    pub(super) fn with_attr(self, attr: &'a Attr) -> Self {
        Self {
            rtl: attr.get("dir").map_or(self.rtl, |dir| {
                if dir == "rtl" {
                    RtlMode::Explicit
                } else {
                    RtlMode::Off
                }
            }),
            lang: attr.get("lang").or(self.lang),
            ..self
        }
    }

    pub(super) fn with_container_attr(self, attr: &'a Attr) -> Self {
        Self {
            rtl: attr.get("dir").map_or(self.rtl, |dir| {
                if dir == "rtl" {
                    RtlMode::Inherited
                } else {
                    RtlMode::Off
                }
            }),
            lang: attr.get("lang").or(self.lang),
            ..self
        }
    }

    fn start(self, out: &mut Xml, east_asia: bool, rtl: bool) {
        out.raw("<w:r>");
        if self.style.is_none()
            && self.lang.is_none()
            && !rtl
            && !east_asia
            && self.marks == 0
            && self.bold == 0
            && !self.italic
            && self.vertical.is_none()
        {
            return;
        }
        out.raw("<w:rPr>");
        if let Some(style) = self.style {
            out.raw(r#"<w:rStyle w:val=""#);
            out.escaped(style);
            out.raw("\" />");
        }
        if east_asia {
            out.raw(r#"<w:rFonts w:hint="eastAsia" />"#);
        }
        for _ in 0..self.bold {
            out.raw("<w:b />");
        }
        for _ in 0..self.bold {
            out.raw("<w:bCs />");
        }
        if self.italic {
            out.raw("<w:i />");
            out.raw("<w:iCs />");
        }
        if self.marks & SMALL_CAPS != 0 {
            out.raw("<w:smallCaps />");
        }
        if self.marks & STRIKE != 0 {
            out.raw("<w:strike />");
        }
        if self.marks & MARK != 0 {
            out.raw(r#"<w:highlight w:val="yellow" />"#);
        }
        if self.marks & UNDERLINE != 0 {
            out.raw(r#"<w:u w:val="single" />"#);
        }
        if let Some(vertical) = self.vertical {
            let _ = write!(out, "<w:vertAlign w:val=\"{vertical}\" />");
        }
        if rtl {
            out.raw("<w:rtl />");
        }
        if let Some(lang) = self.lang {
            out.raw(r#"<w:lang w:val=""#);
            out.escaped(lang);
            out.raw("\"");
            if self.native_lang {
                if is_east_asian_lang(lang) {
                    out.raw(r#" w:eastAsia=""#);
                    out.escaped(lang);
                    out.raw("\"");
                }
                if rtl || is_bidi_or_cs_lang(lang) {
                    out.raw(r#" w:bidi=""#);
                    out.escaped(lang);
                    out.raw("\"");
                }
            }
            out.raw(" />");
        }
        out.raw("</w:rPr>");
    }

    pub(super) fn markup(self, out: &mut Xml, xml: &str) {
        self.start(out, false, self.rtl == RtlMode::Explicit);
        out.raw(xml);
        out.raw("</w:r>");
    }

    /// Writes text in runs as Pandoc does: a word with an East Asian
    /// character gets its own run with the East Asian font hint; the other
    /// words and the white space between words share runs.
    ///
    /// In native RTL mode, strongly LTR words do not carry `<w:rtl />` so
    /// WordprocessingML bidi rules are respected while RTL words keep `<w:rtl />`.
    pub(super) fn text(self, out: &mut Xml, value: &str) {
        if !self.native_lang || self.rtl == RtlMode::Off {
            let emit_rtl = self.rtl != RtlMode::Off;
            let mut start = 0;
            let mut index = 0;
            while index < value.len() {
                let rest = value.at(index..);
                let end = rest
                    .char_indices()
                    .find(|(_, ch)| is_space(*ch) != rest.starts_with(is_space))
                    .map_or(value.len(), |(offset, _)| index + offset);
                if value[index..end]
                    .chars()
                    .any(|ch| is_east_asian(ch, self.native_lang))
                {
                    if start < index {
                        self.text_run(out, value.at(start..index), false, emit_rtl);
                    }
                    self.text_run(out, value.at(index..end), true, emit_rtl);
                    start = end;
                }
                index = end;
            }
            if start < value.len() || value.is_empty() {
                self.text_run(out, value.at(start..), false, emit_rtl);
            }
            return;
        }

        let default_rtl = self.rtl == RtlMode::Explicit;
        let mut run_start = 0;
        let mut run_rtl: Option<bool> = None;
        let mut index = 0;
        while index < value.len() {
            let rest = value.at(index..);
            let end = rest
                .char_indices()
                .find(|(_, ch)| is_space(*ch) != rest.starts_with(is_space))
                .map_or(value.len(), |(offset, _)| index + offset);
            let token = value.at(index..end);
            if token.chars().any(|ch| is_east_asian(ch, true)) {
                if run_start < index {
                    self.text_run(
                        out,
                        value.at(run_start..index),
                        false,
                        run_rtl.unwrap_or(default_rtl),
                    );
                }
                self.text_run(out, token, true, token.chars().any(is_rtl_char));
                run_start = end;
                run_rtl = None;
            } else {
                let has_ltr = token.chars().any(is_strongly_ltr_char);
                let token_rtl = if has_ltr {
                    Some(false)
                } else if token.chars().any(is_rtl_char) {
                    Some(true)
                } else {
                    None
                };
                if let Some(dir) = token_rtl {
                    if let Some(cur) = run_rtl {
                        if cur != dir {
                            if run_start < index {
                                self.text_run(out, value.at(run_start..index), false, cur);
                            }
                            run_start = index;
                            run_rtl = Some(dir);
                        }
                    } else {
                        run_rtl = Some(dir);
                    }
                }
            }
            index = end;
        }
        if run_start < value.len() || value.is_empty() {
            self.text_run(
                out,
                value.at(run_start..),
                false,
                run_rtl.unwrap_or(default_rtl),
            );
        }
    }

    fn text_run(self, out: &mut Xml, value: &str, east_asia: bool, rtl: bool) {
        self.start(out, east_asia, rtl);
        out.raw(r#"<w:t xml:space="preserve">"#);
        out.escaped(value);
        out.raw("</w:t></w:r>");
    }
}

impl Renderer<'_> {
    pub(super) fn inlines(
        &mut self,
        out: &mut Xml,
        inlines: &[Inline],
        run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        let pieces: Vec<_> = inlines.iter().map(Piece::Inline).collect();
        self.pieces(out, &pieces, run, depth)
    }

    /// Writes inlines as Pandoc does: `Str Str` and `Str Space Str` join
    /// into one run, and each other inline gives its own runs.
    pub(super) fn pieces(
        &mut self,
        out: &mut Xml,
        pieces: &[Piece<'_>],
        run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        if !pieces.is_empty() {
            self.depth(depth)?;
        }
        let mut rest = pieces;
        while let Some((piece, tail)) = rest.split_first() {
            if piece.text().is_some() {
                let mut count = 1;
                loop {
                    match rest.get(count..) {
                        Some([next, ..]) if next.text().is_some() => count += 1,
                        Some([Piece::Inline(Inline::Space), next, ..]) if next.text().is_some() => {
                            count += 2;
                        }
                        _ => break,
                    }
                }
                let limit = self.budget.remaining();
                let mut value = String::new();
                for piece in rest.at(..count) {
                    let text = piece.text().unwrap_or(" ");
                    if text.len() > limit.saturating_sub(value.len()) {
                        return Err(size_error());
                    }
                    value.push_str(text);
                }
                if !value.is_empty() {
                    self.tracked(out, |_, out| {
                        run.text(out, &value);
                        Ok(())
                    })?;
                }
                rest = rest.at(count..);
            } else {
                if let (Piece::Inline(Inline::Span(mark)), Some(Piece::Inline(Inline::Span(note)))) =
                    (piece, tail.first())
                    && self.ranged_comment(out, mark, note, run, depth + 1)?
                {
                    rest = tail.at(1..);
                    self.budget.check()?;
                    continue;
                }
                if let Piece::Inline(inline) = piece {
                    self.inline(out, inline, run, depth + 1)?;
                    if matches!(inline, Inline::Span(b) if b.0.classes == ["csl-left-margin"])
                        && matches!(tail.first(), Some(Piece::Inline(Inline::Span(b)))
                            if b.0.classes == ["csl-right-inline"])
                    {
                        run.text(out, "\t");
                    }
                }
                rest = tail;
            }
            self.budget.check()?;
        }
        Ok(())
    }

    fn inline(
        &mut self,
        out: &mut Xml,
        inline: &Inline,
        mut run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        if self.collab.tracking
            && matches!(
                inline,
                Inline::Str(_)
                    | Inline::Space
                    | Inline::SoftBreak
                    | Inline::LineBreak
                    | Inline::Code(..)
                    | Inline::Image(..)
                    | Inline::Math(..)
                    | Inline::Note(_)
            )
            && self.has_change()
        {
            return self.tracked(out, |this, out| this.inline(out, inline, run, depth));
        }
        match inline {
            Inline::Str(value) => run.text(out, value),
            Inline::Space | Inline::SoftBreak => run.text(out, " "),
            Inline::LineBreak => run.markup(out, "<w:br />"),
            Inline::RawInline(b) => {
                let (format, xml) = &**b;
                if format.0 == "openxml" {
                    out.raw(xml);
                }
            }
            Inline::Emph(children) => {
                run.italic = !run.italic;
                return self.inlines(out, children, run, depth);
            }
            Inline::Strong(children) => {
                run.bold += 1;
                return self.inlines(out, children, run, depth);
            }
            Inline::Underline(children) => {
                run.marks |= UNDERLINE;
                return self.inlines(out, children, run, depth);
            }
            Inline::Strikeout(children) => {
                run.marks |= STRIKE;
                return self.inlines(out, children, run, depth);
            }
            Inline::SmallCaps(children) => {
                run.marks |= SMALL_CAPS;
                return self.inlines(out, children, run, depth);
            }
            Inline::Superscript(children) => {
                run.vertical = Some("superscript");
                return self.inlines(out, children, run, depth);
            }
            Inline::Subscript(children) => {
                run.vertical = Some("subscript");
                return self.inlines(out, children, run, depth);
            }
            Inline::Quoted(kind, children) => {
                let (left, right) = match kind {
                    QuoteType::SingleQuote => ("‘", "’"),
                    QuoteType::DoubleQuote => ("“", "”"),
                };
                let mut pieces = vec![Piece::Text(left)];
                pieces.extend(children.iter().map(Piece::Inline));
                pieces.push(Piece::Text(right));
                return self.pieces(out, &pieces, run, depth);
            }
            Inline::Cite(b) => {
                let (citations, children) = &**b;
                if self.live_citations && !citations.is_empty() {
                    let instruction = self.citation_instruction(citations, children)?;
                    return self.field(out, &instruction, children, run, depth);
                }
                return self.inlines(out, children, run, depth);
            }
            Inline::Span(b) => {
                let (attr, children) = &**b;
                return self.span(out, attr, children, run, depth);
            }
            Inline::Code(b) => {
                let (attr, code) = &**b;
                let bookmark = self.bookmark(out, &attr.id);
                self.code(out, attr, code, run.with_attr(attr))?;
                bookmark_end(out, bookmark);
            }
            Inline::Link(b) => {
                let (attr, children, target) = &**b;
                return self.link(out, attr, children, target, run, depth);
            }
            Inline::Image(b) => {
                let (attr, children, target) = &**b;
                return self.image(out, attr, children, target, run, depth);
            }
            Inline::Math(kind, tex) => self.math(out, *kind, tex, run, depth)?,
            Inline::Note(blocks) => return self.note(out, blocks, depth),
        }
        Ok(())
    }

    pub(super) fn span(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        children: &[Inline],
        run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        if self.native && attr.has_class("word-field") {
            let saved = attr.get("field-key").and_then(|key| {
                let shadow = &self.replay.as_ref()?.shadow;
                shadow
                    .live_fields
                    .get(key)
                    .or_else(|| shadow.zotero_fields.get(key))
                    .cloned()
            });
            let fresh = self.field_instruction(attr);
            let given = attr
                .get("instruction")
                .map(|instruction| self.retarget(instruction));
            if let Some(instruction) = given.as_deref().or(saved.as_deref()).or(fresh.as_deref())
                && instruction.split_whitespace().next().is_some_and(|word| {
                    ["REF", "PAGEREF", "SEQ", "ADDIN"]
                        .iter()
                        .any(|kind| kind.eq_ignore_ascii_case(word))
                })
            {
                return self.field(out, instruction, children, run, depth);
            }
        }
        if attr.has_class("comment-start") || attr.has_class("comment-end") {
            return self.comment(out, attr, children, run, depth);
        }
        if self.comment_span(out, attr, children, run, depth)?
            || self.tracked_span(out, attr, children, run, depth)?
        {
            return Ok(());
        }
        self.plain_span(out, attr, children, run, depth)
    }

    /// Writes a span with no comment or tracked change meaning.
    pub(super) fn plain_span(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        children: &[Inline],
        run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        if self.live_citations && attr.id.starts_with("eq:") {
            let styled_run = run.with_attr(attr);
            if let [Inline::Math(MathType::DisplayMath, tex)] = children
                && let Some((formula, number)) = split_equation_number(tex)
            {
                self.math(out, MathType::DisplayMath, formula, styled_run, depth)?;
                styled_run.markup(out, "<w:tab />");
                let bookmark = self.bookmark(out, &attr.id);
                styled_run.text(out, &number);
                bookmark_end(out, bookmark);
                return Ok(());
            }
            if let [Inline::Math(MathType::DisplayMath, tex), rest @ ..] = children
                && !rest.is_empty()
            {
                self.math(out, MathType::DisplayMath, tex, styled_run, depth)?;
                let bookmark = self.bookmark(out, &attr.id);
                self.span_content(out, attr, rest, run, depth)?;
                bookmark_end(out, bookmark);
                return Ok(());
            }
        }
        let bookmark = self.bookmark(out, &attr.id);
        self.span_content(out, attr, children, run, depth)?;
        bookmark_end(out, bookmark);
        Ok(())
    }

    /// Writes the content of a span with its mark, its character style and
    /// its language, without the span bookmark.
    pub(super) fn span_content(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        children: &[Inline],
        mut run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        if attr.has_class("mark") {
            run.marks |= MARK;
        }
        let style = attr
            .get("custom-style")
            .map(|name| self.styles.custom(Kind::Character, name, &self.budget))
            .transpose()?;
        let run = run.with_attr(attr);
        self.inlines(
            out,
            children,
            style.as_deref().map_or(run, |style| run.styled(style)),
            depth,
        )
    }

    fn link(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        children: &[Inline],
        target: &Target,
        run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        if let Some(instruction) = self.cross_reference(target, children) {
            let bookmark = self.bookmark(out, &attr.id);
            self.field(out, &instruction, children, run.with_attr(attr), depth)?;
            bookmark_end(out, bookmark);
            return Ok(());
        }
        let bookmark = self.bookmark(out, &attr.id);
        out.raw("<w:hyperlink");
        if let Some(anchor) = target.url.strip_prefix('#') {
            out.raw(" w:anchor=\"");
            out.escaped(&self.bookmark_target(anchor));
            out.raw("\"");
        } else {
            let id = self.hyperlink_id(&target.url)?;
            let _ = write!(out, " r:id=\"rId{id}\"");
        }
        if !target.title.is_empty() {
            out.raw(" w:tooltip=\"");
            out.escaped(&target.title);
            out.raw("\"");
        }
        out.raw(">");
        let content_start = out.len();
        let style = self.styles.id(Kind::Character, "Hyperlink").to_owned();
        self.inlines(out, children, run.styled(&style).with_attr(attr), depth)?;
        out.close_element("w:hyperlink", content_start)?;
        bookmark_end(out, bookmark);
        Ok(())
    }

    pub(super) fn code(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        code: &str,
        run: Run<'_>,
    ) -> Result<()> {
        if code.len() > self.budget.remaining() {
            return Err(size_error());
        }
        if self.styles.highlighting()
            && let Some(result) = self.registry.highlight_classes(
                &attr.classes,
                code,
                self.context.limits.max_nesting_depth,
            )
        {
            self.styles.mark_highlighting();
            match result {
                Ok(code) => {
                    for (index, line) in code.lines.iter().enumerate() {
                        if index > 0 {
                            Run::default().markup(out, "<w:br />");
                        }
                        for (token, text) in line {
                            let style = Styles::token(*token);
                            Run::default().styled(&style).text(out, text);
                        }
                        self.budget.check()?;
                    }
                    return Ok(());
                }
                Err(message) => self
                    .context
                    .report(LogMessage::CouldNotHighlight(message.into_text())),
            }
        }
        let run = run.styled(self.styles.id(Kind::Character, "VerbatimChar"));
        for (index, line) in code.split('\n').enumerate() {
            if index > 0 {
                Run::default().markup(out, "<w:br />");
            }
            run.text(out, line);
            self.budget.check()?;
        }
        Ok(())
    }

    pub(super) fn math(
        &mut self,
        out: &mut Xml,
        kind: MathType,
        tex: &str,
        run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        if tex.len() > self.budget.remaining() {
            return Err(size_error());
        }
        let max_depth = self.context.limits.max_nesting_depth.saturating_sub(depth);
        match weavon_math::to_omml(kind, tex, max_depth) {
            Ok(xml) => {
                if kind == MathType::DisplayMath {
                    out.raw(
                        r#"<m:oMathPara><m:oMathParaPr><m:jc m:val="center" /></m:oMathParaPr>"#,
                    );
                }
                out.raw(&xml);
                if kind == MathType::DisplayMath {
                    out.raw("</m:oMathPara>");
                }
            }
            Err(error) => {
                self.context.report(LogMessage::CouldNotConvertTexMath(
                    text_from(tex),
                    error.detail(tex).into_text(),
                ));
                let delimiter = if kind == MathType::DisplayMath {
                    "$$"
                } else {
                    "$"
                };
                run.text(out, &weavon_data::concat3(delimiter, tex, delimiter));
            }
        }
        Ok(())
    }
}

/// An inline, or text that Pandoc adds as a `Str`, such as a quotation mark.
pub(super) enum Piece<'a> {
    Inline(&'a Inline),
    Text(&'static str),
}

impl Piece<'_> {
    fn text(&self) -> Option<&str> {
        match self {
            Piece::Inline(Inline::Str(text)) => Some(text),
            Piece::Text(text) => Some(text),
            Piece::Inline(_) => None,
        }
    }
}

/// Returns `true` for the white space of Haskell's `isSpace`: the ASCII
/// spaces, the no-break space and the other space separators.
fn is_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t'..='\r' | '\u{a0}')
        || (ch > '\u{ff}' && ch.is_whitespace() && !matches!(ch, '\u{2028}' | '\u{2029}'))
}

fn primary_lang_subtag(lang: &str) -> &str {
    lang.split(['-', '_']).next().unwrap_or("")
}

fn is_east_asian_lang(lang: &str) -> bool {
    let primary = primary_lang_subtag(lang);
    primary.eq_ignore_ascii_case("zh")
        || primary.eq_ignore_ascii_case("ja")
        || primary.eq_ignore_ascii_case("ko")
}

fn is_bidi_or_cs_lang(lang: &str) -> bool {
    weavon_ast::is_name!(
        primary_lang_subtag(lang).to_ascii_lowercase().as_str(),
        "ar" | "he"
            | "iw"
            | "fa"
            | "ur"
            | "ps"
            | "sd"
            | "yi"
            | "dv"
            | "ug"
            | "syr"
            | "th"
            | "hi"
            | "bn"
            | "ta"
            | "te"
            | "ml"
            | "kn"
            | "gu"
            | "mr"
            | "pa"
            | "ne"
            | "si"
            | "my"
            | "km"
            | "lo"
            | "bo"
    )
}

fn is_rtl_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0590..=0x05FF
            | 0x0600..=0x06FF
            | 0x0700..=0x074F
            | 0x0750..=0x077F
            | 0x0780..=0x07BF
            | 0x07C0..=0x07FF
            | 0x0800..=0x085F
            | 0x0860..=0x08FF
            | 0xFB1D..=0xFDFF
            | 0xFE70..=0xFEFF
            | 0x10800..=0x10FFF
            | 0x1E800..=0x1E95F
            | 0x1EE00..=0x1EEFF
    )
}

fn is_strongly_ltr_char(ch: char) -> bool {
    ch.is_alphabetic() && !is_rtl_char(ch)
}

fn is_east_asian(ch: char, native: bool) -> bool {
    // Matches <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->'s East Asian font-hint ranges so Hiragana, Katakana,
    // CJK punctuation, and Hangul runs are not split differently from Pandoc
    // when using an identical `--reference-doc`.
    let pandoc_east_asian = matches!(
        ch,
        '\u{4E00}'..='\u{A4CF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FE10}'..='\u{FE1F}'
            | '\u{FE30}'..='\u{FE6F}'
            | '\u{FF00}'..='\u{FFEE}'
            | '\u{1B000}'..='\u{1B16F}'
            | '\u{20000}'..='\u{2EBEF}'
            | '\u{2F800}'..='\u{2FA1F}'
            | '\u{30000}'..='\u{3134F}'
    );
    pandoc_east_asian
        || (native
            && matches!(
                ch,
                '\u{1100}'..='\u{11FF}' | '\u{A960}'..='\u{A97F}' | '\u{D7B0}'..='\u{D7FF}'
            ))
}
