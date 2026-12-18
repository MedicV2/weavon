//! Inline elements.

use std::collections::HashSet;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::{
    Attr, Block, Citation, CitationMode, Format, Inline, MathType, QuoteType, Target,
};
use weavon_core::{CiteMethod, Diagnostic, FormatId, LogMessage, MediaItem, Result, WrapOption};
use weavon_layout::Tape;
use weavon_vector::SvgLimits;

use crate::LatexWriter;
use crate::escape::{StringContext, escape_code_cow, escape_url_cow, to_label_cow};
use crate::highlight::{HighlightOutcome, highlight_escape};
use crate::shared::{Dimension, Direction, dimension, inlines_any, show_fl};
use weavon_core::shared::percent_decode;

mod citations;
mod emphasis;
mod media;

use citations::{SuffixPiece, is_space};
use emphasis::without_emphasis;

const NBSP: char = '\u{a0}';

impl LatexWriter<'_> {
    /// Renders a list of inlines directly into `self.out`.
    pub(crate) fn write_inlines(&mut self, inlines: &[Inline]) -> Result<()> {
        if !self.box_lines || !inlines.iter().any(|i| matches!(i, Inline::LineBreak)) {
            return self.write_inline_slice_unboxed(inlines);
        }
        self.write_inline_seq_boxed(inlines.iter())
    }

    fn write_inline_slice_unboxed(&mut self, inlines: &[Inline]) -> Result<()> {
        let len = inlines.len();
        let mut i = 0;
        // A bookmark leaves out the inlines that hold a note, an image or a
        // span with an identifier before it looks for a leading line break.
        while let Some(inline) = inlines.get(i) {
            if matches!(inline, Inline::LineBreak) {
                self.out.text("\\hfill\\break\n");
                self.empty_line = false;
            } else if !self.skip_invalid || !self.holds_invalid_in_bookmark(inline) {
                break;
            }
            i += 1;
        }
        let mut after_break = false;
        let mut previous: Option<&Inline> = None;
        let prefer_ascii = self.options.prefer_ascii;
        let wraps = self.options.wrap_text == WrapOption::WrapAuto;
        let under_depth = self.depth < self.max_depth;
        let fast_cfg = weavon_latex_core::FastLatexConfig {
            wraps,
            smart: self.smart,
            can_nest: self.depth + 2 < self.max_depth && !self.skip_invalid,
            plain_code_ok: self.depth + 1 < self.max_depth
                && !self.skip_invalid
                && !self.in_soul
                && !self.in_caption
                && !self.options.listings,
            plain_math_ok: self.depth + 1 < self.max_depth && !self.skip_invalid && !self.in_soul,
            plain_link_ok: self.depth + 2 < self.max_depth
                && !self.skip_invalid
                && !self.in_soul
                && !self.links_as_spans,
        };
        while i < len {
            // Register-local fast path for contiguous words, escaped text, spaces,
            // and simple emphasis/code/inline-math/link spans.
            if under_depth
                && !prefer_ascii
                && !matches!(previous, Some(Inline::Quoted(..)))
                && match &inlines[i] {
                    Inline::Str(text) => {
                        !text.is_empty() && !(after_break && text.starts_with(NBSP))
                    }
                    Inline::Space => true,
                    Inline::SoftBreak => wraps,
                    Inline::Emph(_) | Inline::Strong(_) => fast_cfg.can_nest,
                    Inline::Code(b) => fast_cfg.plain_code_ok && b.0.is_empty(),
                    Inline::Math(MathType::InlineMath, _) => fast_cfg.plain_math_ok,
                    Inline::Link(b) => fast_cfg.plain_link_ok && b.0.id.is_empty(),
                    _ => false,
                }
            {
                let start_i = i;
                let sink = self.out.flush_and_sink_mut();
                let res = weavon_latex_core::fast_plain_latex_run(
                    sink,
                    &mut self.escape_buf,
                    inlines,
                    &mut i,
                    fast_cfg,
                    &mut previous,
                    &mut after_break,
                );
                if res.saw_non_empty {
                    self.empty_line = false;
                }
                if res.saw_code {
                    self.saw_code = true;
                }
                if res.saw_url {
                    self.usage.url = true;
                }
                if i >= len {
                    break;
                }
                if i > start_i {
                    continue;
                }
            }
            let inline = inlines.at(i);
            if (matches!(previous, Some(Inline::Quoted(..)))
                || matches!(inline, Inline::Quoted(..)))
                && quote_meets_quote(previous, inline)
            {
                self.out.text_sized("\\,", 2);
            }
            if after_break
                && let Inline::Str(text) = inline
                && text.starts_with(NBSP)
            {
                self.out.text_sized("\\strut ", 7);
            }
            if under_depth {
                match inline {
                    Inline::Str(text) => {
                        self.empty_line = false;
                        if !prefer_ascii && is_plain_text(text) {
                            if let Some(next @ (Inline::Space | Inline::SoftBreak)) =
                                inlines.get(i + 1)
                                && (matches!(next, Inline::Space) || wraps)
                            {
                                self.out.text_sized_space(text, text.len());
                                previous = Some(next);
                                after_break = false;
                                i += 2;
                                continue;
                            }
                            self.out.text_sized(text, text.len());
                        } else {
                            self.write_escaped_text(StringContext::Text, text);
                        }
                        previous = Some(inline);
                        after_break = false;
                        i += 1;
                        continue;
                    }
                    Inline::Space => {
                        self.out.space();
                        previous = Some(inline);
                        after_break = false;
                        i += 1;
                        continue;
                    }
                    Inline::SoftBreak if wraps => {
                        self.out.space();
                        previous = Some(inline);
                        after_break = false;
                        i += 1;
                        continue;
                    }
                    _ => {}
                }
            }
            previous = Some(inline);
            after_break = matches!(inline, Inline::LineBreak);
            self.write_inline(inline)?;
            i += 1;
        }
        Ok(())
    }

    /// Renders a sequence of inlines, for example the lines of a line block
    /// with line breaks between them.
    pub(crate) fn write_inline_seq<'i>(
        &mut self,
        inlines: impl Iterator<Item = &'i Inline>,
    ) -> Result<()> {
        if !self.box_lines {
            return self.write_inline_seq_unboxed(inlines);
        }
        self.write_inline_seq_boxed(inlines)
    }

    pub(crate) fn write_inline_seq_boxed<'i>(
        &mut self,
        inlines: impl Iterator<Item = &'i Inline>,
    ) -> Result<()> {
        let mut items: Vec<&Inline> = inlines.collect();
        // A line break at the end of a boxed cell gives no line.
        while matches!(items.last(), Some(Inline::LineBreak)) {
            items.pop();
        }
        if items.iter().any(|i| matches!(i, Inline::LineBreak)) {
            // A cell of a column with no width cannot break lines: each line is a box.
            self.out.text("\\vtop{");
            let lines = items.split(|i| matches!(i, Inline::LineBreak));
            for (index, line) in lines.enumerate() {
                if index > 0 && line.is_empty() {
                    continue;
                }
                self.out.text("\\hbox{\\strut ");
                self.write_inline_seq_unboxed(line.iter().copied())?;
                self.out.text("}");
            }
            self.out.text("}");
            self.empty_line = false;
            return Ok(());
        }
        self.write_inline_seq_unboxed(items.into_iter())
    }

    pub(crate) fn write_inline_seq_unboxed<'i>(
        &mut self,
        inlines: impl Iterator<Item = &'i Inline>,
    ) -> Result<()> {
        let mut rest = inlines.peekable();
        // `\\` at the start of a paragraph is an error in LaTeX.
        while rest
            .next_if(|inline| matches!(inline, Inline::LineBreak))
            .is_some()
        {
            self.out.text("\\hfill\\break\n");
            // A line break after it needs no strut.
            self.empty_line = false;
        }
        let mut after_break = false;
        let mut previous: Option<&Inline> = None;
        for inline in rest {
            if (matches!(previous, Some(Inline::Quoted(..)))
                || matches!(inline, Inline::Quoted(..)))
                && quote_meets_quote(previous, inline)
            {
                self.out.text_sized("\\,", 2);
            }
            previous = Some(inline);
            if after_break
                && let Inline::Str(text) = inline
                && text.starts_with(NBSP)
            {
                // A tilde after a line break needs a strut to show its space.
                self.out.text_sized("\\strut ", 7);
            }
            after_break = matches!(inline, Inline::LineBreak);
            self.write_inline(inline)?;
        }
        Ok(())
    }

    fn write_command(&mut self, name: &str, inlines: &[Inline]) -> Result<()> {
        self.out.text_parts(&["\\", name, "{"]);
        self.write_inlines(inlines)?;
        self.out.text("}");
        Ok(())
    }

    pub(crate) fn write_inline(&mut self, inline: &Inline) -> Result<()> {
        if self.skip_notes && matches!(inline, Inline::Note(_)) {
            // The note stays as empty text, so the line does not start empty.
            self.empty_line = false;
            return Ok(());
        }
        if self.skip_invalid && self.holds_invalid_in_bookmark(inline) {
            return Ok(());
        }
        self.enter()?;
        let result = self.write_inline_inner(inline);
        self.leave();
        result
    }

    fn write_inline_inner(&mut self, inline: &Inline) -> Result<()> {
        // Code and raw text for other formats keep the start of a line, as in Pandoc.
        let keeps_line_start = match inline {
            Inline::LineBreak
            | Inline::Space
            | Inline::SoftBreak
            | Inline::Code(..)
            | Inline::Emph(_)
            | Inline::Strong(_)
            | Inline::Underline(_)
            | Inline::Strikeout(_)
            | Inline::Superscript(_)
            | Inline::Subscript(_)
            | Inline::SmallCaps(_)
            | Inline::Span(..)
            | Inline::Link(..)
            | Inline::Quoted(..)
            | Inline::Cite(..) => true,
            Inline::RawInline(b) => {
                let (format, _) = &**b;
                !self.is_raw_tex(format)
            }
            _ => false,
        };
        if !keeps_line_start {
            self.empty_line = false;
        }
        match inline {
            // Most words have no character that needs an escape.
            Inline::Str(text) if !self.options.prefer_ascii && is_plain_text(text) => {
                self.out.text_sized(text, text.len());
            }
            Inline::Str(text) => {
                self.write_escaped_text(StringContext::Text, text);
            }
            Inline::Emph(inlines) => self.write_emphasis("emph", inline, inlines)?,
            Inline::Strong(inlines) => self.write_emphasis("textbf", inline, inlines)?,
            Inline::Underline(inlines) => {
                self.usage.strikeout = true;
                self.write_emphasis("ul", inline, inlines)?;
            }
            Inline::Strikeout(inlines) => {
                self.usage.strikeout = true;
                self.write_emphasis("st", inline, inlines)?;
            }
            Inline::Superscript(inlines) => self.write_command("textsuperscript", inlines)?,
            Inline::Subscript(inlines) => self.write_command("textsubscript", inlines)?,
            Inline::SmallCaps(inlines) => self.write_command("textsc", inlines)?,
            Inline::Quoted(kind, inlines) => self.write_quoted(*kind, inlines)?,
            Inline::Cite(b) => {
                let (citations, inlines) = &**b;
                self.write_cite(citations, inlines)?;
            }
            Inline::Code(b) => {
                let (attr, code) = &**b;
                self.saw_code = true;
                if self.in_soul {
                    self.out.text("\\mbox{");
                    self.write_code(attr, code);
                    self.out.text("}");
                } else {
                    self.write_code(attr, code);
                }
            }
            Inline::Space => self.out.space(),
            Inline::SoftBreak => match self.options.wrap_text {
                WrapOption::WrapPreserve => self.out.cr(),
                WrapOption::WrapAuto | WrapOption::WrapNone => self.out.space(),
            },
            Inline::LineBreak => {
                if self.empty_line {
                    self.out.text("\\strut \\\\");
                } else {
                    self.out.text("\\\\");
                }
                self.empty_line = true;
                self.out.cr();
            }
            Inline::Math(kind, math) => {
                self.usage.cancel |= uses_cancel(math);
                if *kind == MathType::DisplayMath && has_display_environment(math) {
                    self.out.text(math);
                    return Ok(());
                }
                let math = handle_math_comment(math);
                let (open, close) =
                    match (*kind == MathType::InlineMath || self.in_cell, self.in_soul) {
                        (true, true) => ("$", "$"),
                        (false, true) => ("$$", "$$"),
                        (true, false) => ("\\(", "\\)"),
                        (false, false) => ("\\[", "\\]"),
                    };
                self.out.text_parts(&[open, &math, close]);
            }
            Inline::RawInline(b) => {
                let (format, text) = &**b;
                if self.is_raw_tex(format) {
                    self.out.text(text);
                } else {
                    self.warnings
                        .push(LogMessage::InlineNotRendered(weavon_native::show_inline(
                            inline,
                            self.max_depth,
                        )));
                }
            }
            Inline::Link(b) if self.links_as_spans => {
                let (attr, inlines, _) = &**b;
                self.write_span(attr, inlines)?;
            }
            Inline::Link(b) => {
                let (attr, inlines, target) = &**b;
                self.write_link(attr, inlines, target)?;
            }
            Inline::Image(b) => {
                let (attr, inlines, target) = &**b;
                self.write_image(attr, inlines, target);
            }
            Inline::Note(blocks) => self.write_note(blocks)?,
            Inline::Span(b) => {
                let (attr, inlines) = &**b;
                self.write_span(attr, inlines)?;
            }
        }
        Ok(())
    }

    pub(crate) fn is_raw_tex(&self, format: &Format) -> bool {
        *format == FormatId::Latex
            || *format == "tex"
            || (self.beamer && *format == FormatId::Beamer)
    }

    fn write_quoted(&mut self, kind: QuoteType, inlines: &[Inline]) -> Result<()> {
        if self.csquotes {
            let open = match kind {
                QuoteType::DoubleQuote => "\\enquote{",
                QuoteType::SingleQuote => "\\enquote*{",
            };
            self.out.text(open);
            self.write_inlines(inlines)?;
            self.out.text("}");
            return Ok(());
        }
        let (open, close) = match (kind, self.smart) {
            (QuoteType::DoubleQuote, true) => ("``", "''"),
            (QuoteType::DoubleQuote, false) => ("\u{201C}", "\u{201D}"),
            (QuoteType::SingleQuote, true) => ("`", "'"),
            (QuoteType::SingleQuote, false) => ("\u{2018}", "\u{2019}"),
        };
        self.out.text(open);
        if quoted_at_edge(inlines, <[_]>::first) {
            self.out.text("\\,");
        }
        self.write_inlines(inlines)?;
        if quoted_at_edge(inlines, <[_]>::last) {
            self.out.text("\\,");
        }
        self.out.text(close);
        Ok(())
    }

    fn write_code(&mut self, attr: &Attr, code: &str) {
        let protect = if self.in_caption && !self.in_soul {
            "\\protect"
        } else {
            ""
        };
        // Verbatim code cannot be in the argument of a command, so a heading
        // and a term get `\texttt`.
        let verbatim = !self.in_heading && !self.in_term;
        if self.options.listings && verbatim {
            self.usage.verbatim_in_note |= self.in_note;
            let inline = listings_inline(attr, code);
            self.out.text_parts(&[protect, &inline]);
            return;
        }
        let highlight = if verbatim {
            self.highlight_into(attr, code, true)
        } else {
            None
        };
        if highlight == Some(HighlightOutcome::Written) {
            self.usage.highlighting = true;
            self.out.text_parts(&[protect, &self.highlight_buf]);
            return;
        }
        if highlight.is_none()
            && self.options.highlight_style.is_some()
            && verbatim
            && (attr
                .classes
                .iter()
                .any(|class| crate::blocks::is_known_language(class))
                || crate::blocks::has_number_lines(attr))
        {
            self.usage.highlighting = true;
            let escaped = highlight_escape(code);
            self.out
                .text_parts(&[protect, "\\VERB|\\NormalTok{", &escaped, "}|"]);
            return;
        }
        let escaped = escape_code_cow(
            code,
            self.smart,
            self.options.prefer_ascii,
            &mut self.escape_buf,
        );
        self.out.text_parts(&[protect, "\\texttt{", escaped, "}"]);
    }

    fn write_link(&mut self, attr: &Attr, inlines: &[Inline], target: &Target) -> Result<()> {
        if attr.id.is_empty() {
            return self.write_link_target(inlines, target);
        }
        // The text comes before the anchor, so a heading in a note of the
        // text ends the heading state first.
        let link = self.record(|w| w.write_link_target(inlines, target))?;
        self.write_anchor(&attr.id);
        self.emit(link);
        Ok(())
    }

    fn write_link_target(&mut self, inlines: &[Inline], target: &Target) -> Result<()> {
        let url = &target.url;
        if let Some(identifier) = url.strip_prefix('#') {
            let label = to_label_cow(identifier);
            if self.in_cite && identifier.starts_with("ref-") {
                self.out.text_parts(&["\\citeproc{", &label, "}{"]);
            } else if self.beamer {
                self.out.text_parts(&["\\hyperlink{", &label, "}{"]);
            } else {
                self.out.text_parts(&["\\hyperref[", &label, "]{"]);
            }
            self.write_inlines(inlines)?;
            self.out.text("}");
        } else {
            if self.in_soul {
                self.out.text("\\mbox{");
            }
            let source = escape_url_cow(url);
            let uri_matches = |a: &str, b: &str| {
                if !a.contains('%') && !b.contains('%') {
                    a == b
                } else {
                    percent_decode(a) == percent_decode(b)
                }
            };
            match inlines {
                [Inline::Str(text)] if url.is_ascii() && uri_matches(text, url) => {
                    self.usage.url = true;
                    self.out.text_parts(&["\\url{", &source, "}"]);
                }
                [Inline::Str(text)]
                    if url
                        .strip_prefix("mailto:")
                        .is_some_and(|rest| uri_matches(text, rest)) =>
                {
                    self.usage.url = true;
                    self.out.text_parts(&["\\href{", &source, "}{\\nolinkurl{"]);
                    self.write_inlines(inlines)?;
                    self.out.text("}}");
                }
                _ => {
                    self.out.text_parts(&["\\href{", &source, "}{"]);
                    self.write_inlines(inlines)?;
                    self.out.text("}");
                }
            }
            if self.in_soul {
                self.out.text("}");
            }
        }
        Ok(())
    }

    pub(crate) fn write_anchor(&mut self, identifier: &str) {
        if identifier.is_empty() {
            return;
        }
        let label = to_label_cow(identifier);
        if self.in_heading {
            self.out
                .text_parts(&["\\protect\\hypertarget{", &label, "}{}"]);
        } else if label.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
            self.out
                .ascii_parts(&["\\protect\\phantomsection\\label{", &label, "}"]);
        } else {
            self.out
                .text_parts(&["\\protect\\phantomsection\\label{", &label, "}"]);
        }
    }

    fn write_note(&mut self, blocks: &[Block]) -> Result<()> {
        if self.notes_as_groups {
            self.out.text("{}");
            return Ok(());
        }
        let nested = self.in_note;
        self.in_note = true;
        if self.in_minipage || nested {
            let queued_before = self.pending_notes.len();
            let tape = self.record(|w| {
                w.out.open_nest(2);
                let res = w.write_blocks(blocks);
                w.out.close();
                res
            });
            self.in_note = nested;
            let tape = tape?;
            self.next_note_id += 1;
            let id = self.next_note_id;
            self.usage.deferred_notes = true;
            let place = queued_before.min(self.pending_notes.len());
            self.pending_notes.insert(place, (id, tape));
            self.out.text(&format!("\\pandocfootnotemark{{{id}}}"));
            return Ok(());
        }
        let open = if self.beamer && self.incremental {
            "\\footnote<.->[frame]{"
        } else if self.beamer {
            "\\footnote<\\value{beamerpauses}->[frame]{"
        } else {
            "\\footnote{"
        };
        self.out.text(open);
        self.out.open_nest(2);
        let result = self.write_blocks(blocks);
        self.out.close();
        self.in_note = nested;
        result?;
        self.out.text("}");
        Ok(())
    }

    fn write_span(&mut self, attr: &Attr, inlines: &[Inline]) -> Result<()> {
        for (class, command) in CSL_SPANS {
            if attr.has_class(class) {
                if *class == "csl-right-inline" {
                    // No space may come between the margin and the text.
                    self.out.text("%");
                }
                self.out.cr();
                self.out.text_parts(&["\\", command, "{"]);
                self.write_inlines(inlines)?;
                self.out.text("}");
                return Ok(());
            }
        }
        let mut commands: Vec<String> = Vec::new();
        if attr.has_class("csl-no-emph") {
            commands.push("textup".into());
        }
        if attr.has_class("csl-no-strong") || attr.has_class("csl-no-smallcaps") {
            commands.push("textnormal".into());
        }
        match attr.get("dir") {
            Some("rtl") => commands.push("RL".into()),
            Some("ltr") => commands.push("LR".into()),
            _ => {}
        }
        let soul = attr.id.is_empty()
            && attr.attributes.is_empty()
            && matches!(attr.classes.as_slice(), [class] if class == "mark");
        if soul {
            self.usage.strikeout = true;
            commands.push("hl".into());
        }
        if let Some(name) = attr.get("lang").and_then(crate::lang::babel_name) {
            commands.push(format!("foreignlanguage{{{name}}}"));
        }
        self.write_anchor(&attr.id);
        if commands.is_empty() {
            self.out.text("{");
        } else {
            for command in &commands {
                self.out.text_parts(&["\\", command, "{"]);
            }
        }
        let was_in_soul = self.in_soul;
        self.in_soul |= soul;
        let result = self.write_inlines(inlines);
        self.in_soul = was_in_soul;
        result?;
        let closes = commands.len().max(1);
        for _ in 0..closes {
            self.out.text("}");
        }
        Ok(())
    }
}

fn quoted_at_edge(mut inlines: &[Inline], edge: fn(&[Inline]) -> Option<&Inline>) -> bool {
    loop {
        match edge(inlines) {
            Some(Inline::Quoted(..)) => return true,
            Some(Inline::Span(b)) => {
                let (_, children) = &**b;
                inlines = children
            }
            _ => return false,
        }
    }
}

/// The span classes of citation processor output and their commands.
const CSL_SPANS: &[(&str, &str)] = &[
    ("csl-block", "CSLBlock"),
    ("csl-left-margin", "CSLLeftMargin"),
    ("csl-right-inline", "CSLRightInline"),
    ("csl-indent", "CSLIndent"),
];

/// Two quotes that meet need a thin space between them.
fn quote_meets_quote(previous: Option<&Inline>, current: &Inline) -> bool {
    const QUOTES: [char; 4] = ['\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}'];
    let ends_with_quote = match previous {
        Some(Inline::Str(text)) => text.ends_with(QUOTES),
        Some(Inline::Quoted(..)) => true,
        _ => false,
    };
    let starts_with_quote = match current {
        Inline::Str(text) => text.starts_with(QUOTES),
        Inline::Quoted(..) => true,
        _ => false,
    };
    let one_quoted =
        matches!(previous, Some(Inline::Quoted(..))) != matches!(current, Inline::Quoted(..));
    ends_with_quote && starts_with_quote && one_quoted
}

/// The index of the first piece at or after `from` that is not a space.
fn after_spaces(items: &[SuffixPiece<'_>], from: usize) -> usize {
    let rest = items.get(from..).unwrap_or_default();
    from + rest.iter().take_while(|piece| is_space(piece)).count()
}

/// Returns `true` when inlines hold code, down to `depth` levels.
fn contains_code(inlines: &[Inline], depth: usize) -> bool {
    inlines_any(
        inlines,
        depth,
        &|inline| matches!(inline, Inline::Code(..)),
        &|block| matches!(block, Block::CodeBlock(..)),
    )
}

/// `true` for a note that is not one paragraph.
fn is_complex_note(blocks: &[Block]) -> bool {
    !matches!(blocks, [Block::Plain(_) | Block::Para(_)])
}

impl LatexWriter<'_> {
    /// Notes, images and spans with an identifier cannot be in a PDF bookmark.
    pub(crate) fn holds_invalid_in_bookmark(&self, inline: &Inline) -> bool {
        inlines_any(
            std::slice::from_ref(inline),
            self.max_depth,
            &|inline| match inline {
                Inline::Note(_) => !self.notes_as_groups,
                Inline::Image(..) => true,
                Inline::Span(b) => !b.0.id.is_empty(),
                _ => false,
            },
            &|_| false,
        )
    }
}

/// `true` when math uses a command of the `cancel` package: `\\cancel`,
/// `\\bcancel` or `\\xcancel` (not `\\cancelto`).
fn uses_cancel(math: &str) -> bool {
    math.split('\\').skip(1).any(|rest| {
        let name_end = rest
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        weavon_ast::is_name!(&rest[..name_end], "cancel" | "bcancel" | "xcancel")
    })
}

/// Returns `true` if the math already starts with a display environment.
fn has_display_environment(math: &str) -> bool {
    let name = math
        .trim_start()
        .strip_prefix("\\begin{")
        .and_then(|tail| tail.split_once('}'));
    matches!(
        name.map(|(name, _)| name),
        Some(
            "equation"
                | "equation*"
                | "align"
                | "align*"
                | "gather"
                | "gather*"
                | "multline"
                | "multline*"
                | "flalign"
                | "flalign*"
                | "alignat"
                | "alignat*"
                | "eqnarray"
                | "dmath"
                | "dmath*"
                | "dgroup"
                | "dgroup*"
                | "subequations"
                | "displaymath"
        )
    )
}

/// Math that ends in a comment needs a newline before the closing delimiter.
fn handle_math_comment(math: &str) -> String {
    let last_line = math.rsplit('\n').next().unwrap_or(math);
    let mut previous = ' ';
    let mut comment = false;
    for c in last_line.chars() {
        if c == '%' && previous != '\\' {
            comment = true;
            break;
        }
        previous = c;
    }
    if comment {
        weavon_ast::join_text!(math, "\n")
    } else {
        math.to_owned()
    }
}

fn listings_inline(attr: &Attr, code: &str) -> String {
    let delimiter = "!\"'()*,-./:;?@_|~"
        .chars()
        .find(|c| !code.contains(*c))
        .unwrap_or('!');
    let mut escaped = String::with_capacity(code.len());
    for c in code.chars() {
        if "\\{}%~_&#^".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    let options: Vec<_> = crate::blocks::listings_language(attr)
        .map(|language| weavon_ast::join_text!("language=", language))
        .into_iter()
        .chain(
            crate::blocks::listings_attributes(attr)
                .map(|(key, value)| weavon_ast::join_text!(key, "=", value)),
        )
        .collect();
    let options = if options.is_empty() {
        String::new()
    } else {
        weavon_ast::join_text!("[", options.join(", "), "]")
    };
    format!("\\passthrough{{\\lstinline{options}{delimiter}{escaped}{delimiter}}}")
}

pub(crate) use weavon_latex_core::is_plain_text;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_comments_get_a_newline() {
        assert_eq!(handle_math_comment("x % c"), "x % c\n");
        assert_eq!(handle_math_comment("x \\% c"), "x \\% c");
        assert_eq!(handle_math_comment("a % b\nc"), "a % b\nc");
    }
}
