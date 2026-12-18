//! Block elements.

use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::{
    Attr, Block, Caption, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, QuoteType, Text,
};
use weavon_core::shared::stringify;
use weavon_core::{Extension, LogMessage, Result, TopLevelDivision};

use crate::LatexWriter;
use crate::escape::{StringContext, to_label};
use crate::highlight::highlight_escape;
use crate::inlines::is_plain_text;
use crate::shared::{blocks_any, inlines_any};

mod figures;
mod languages;
mod lists;

use languages::code_lines;
pub(crate) use languages::{
    has_number_lines, is_known_language, listings_attributes, listings_language,
};

/// A line break that joins lines of a line block or paragraphs of a caption.
static LINE_BREAK: Inline = Inline::LineBreak;
static SPACE: Inline = Inline::Space;

impl LatexWriter<'_> {
    /// Wraps the output of `body` in the environments of `attr`'s `lang` and `dir`.
    pub(crate) fn write_language_and_direction(
        &mut self,
        attr: &Attr,
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.write_environments(attr.get("lang"), attr.get("dir"), body)
    }

    fn write_environments(
        &mut self,
        lang: Option<&str>,
        dir: Option<&str>,
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let dir = match dir {
            Some("rtl") => Some("RTL"),
            Some("ltr") => Some("LTR"),
            _ => None,
        };
        let lang = lang.and_then(crate::lang::babel_name);
        if let Some(dir) = dir {
            self.out.text_parts(&["\\begin{", dir, "}"]);
            self.out.cr();
        }
        if let Some(name) = lang {
            self.out.text_parts(&["\\begin{otherlanguage}{", name, "}"]);
            self.out.blankline();
        }
        let result = body(self);
        if lang.is_some() {
            self.out.blankline();
            self.out.text("\\end{otherlanguage}");
        }
        if let Some(dir) = dir {
            self.out.cr();
            self.out.text_parts(&["\\end{", dir, "}"]);
        }
        result
    }

    /// Writes one item of a `vsep` sequence into `self.out`.
    ///
    /// Streams directly without temporary tapes by deferring the separating
    /// blank line in [`LatexSink`] until the first event that emits output.
    pub(crate) fn write_vsep_item(
        &mut self,
        wrote: &mut bool,
        render: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        if !*wrote {
            let mark = self.out.mark();
            render(self)?;
            if self.out.wrote_since(mark) {
                *wrote = true;
            }
            return Ok(());
        }
        let sep = self.out.defer_blankline();
        let result = render(self);
        self.out.end_deferred_sep(sep);
        result
    }

    /// Renders a slice of blocks into `self.out`, separated by blank lines.
    pub(crate) fn write_blocks(&mut self, blocks: &[Block]) -> Result<()> {
        let mut wrote = false;
        self.write_blocks_after(&mut wrote, blocks)
    }

    /// Renders an iterator of blocks into `self.out`, separated by blank lines.
    pub(crate) fn write_blocks_iter<'b>(
        &mut self,
        blocks: impl IntoIterator<Item = &'b Block>,
    ) -> Result<()> {
        let mut wrote = false;
        self.write_blocks_after(&mut wrote, blocks)
    }

    /// Appends blocks to a `vsep` sequence already tracked by `wrote`.
    pub(crate) fn write_blocks_after<'b>(
        &mut self,
        wrote: &mut bool,
        blocks: impl IntoIterator<Item = &'b Block>,
    ) -> Result<()> {
        let mut blocks = blocks.into_iter().peekable();
        while let Some(block) = blocks.next() {
            match block {
                Block::Header(b)
                    if self.language_sections
                        && (b.1.get("lang").is_some() || b.1.get("dir").is_some()) =>
                {
                    let (level, attr, _) = &**b;
                    let mut section = Vec::new();
                    while let Some(next) = blocks.next_if(|next| !is_heading_up_to(next, *level)) {
                        section.push(next);
                    }
                    self.write_vsep_item(wrote, |w| {
                        w.write_section(
                            attr.get("lang"),
                            attr.get("dir"),
                            |w| w.write_block_with_notes(block),
                            section,
                        )
                    })?;
                }
                _ => self.write_vsep_item(wrote, |w| w.write_block_with_notes(block))?,
            }
        }
        Ok(())
    }

    fn write_section<'b>(
        &mut self,
        lang: Option<&str>,
        dir: Option<&str>,
        heading: impl FnOnce(&mut Self) -> Result<()>,
        blocks: impl IntoIterator<Item = &'b Block>,
    ) -> Result<()> {
        self.enter()?;
        let result = self.write_environments(lang, dir, |w| {
            let mut wrote = false;
            w.write_vsep_item(&mut wrote, heading)?;
            w.write_blocks_after(&mut wrote, blocks)
        });
        self.leave();
        result
    }

    pub(crate) fn write_block_with_notes(&mut self, block: &Block) -> Result<()> {
        self.empty_line = true;
        let mark = self.out.mark();
        self.write_block_on_line(block)?;
        if !self.in_note && !self.in_minipage && !self.pending_notes.is_empty() {
            if self.out.wrote_since(mark) {
                self.out.cr();
            }
            self.write_pending_notes();
        }
        Ok(())
    }

    pub(crate) fn write_block_on_line(&mut self, block: &Block) -> Result<()> {
        let after_hfill =
            self.in_definition && matches!(block, Block::BulletList(_) | Block::OrderedList(..));
        if after_hfill {
            self.out.text("\\hfill");
            let deferred = self.out.defer_cr();
            let result = self.write_block(block);
            self.out.end_deferred_cr(deferred);
            result?;
        } else {
            self.write_block(block)?;
        }
        Ok(())
    }

    pub(crate) fn write_block(&mut self, block: &Block) -> Result<()> {
        self.enter()?;
        let sections = self.language_sections;
        self.language_sections &= matches!(block, Block::Div(_));
        let result = self.write_block_inner(block);
        self.language_sections = sections;
        self.leave();
        result
    }

    fn write_block_inner(&mut self, block: &Block) -> Result<()> {
        match block {
            Block::Plain(inlines) => self.write_inlines(inlines),
            Block::Para(inlines)
                if inlines.is_empty()
                    && self.options.extensions.contains(Extension::EmptyParagraphs) =>
            {
                self.out.text("\\hfill\\par");
                Ok(())
            }
            Block::Para(inlines) => {
                if self.beamer && is_pause(inlines) {
                    self.out.text("\\pause");
                    Ok(())
                } else {
                    self.write_inlines(inlines)
                }
            }
            Block::LineBlock(lines)
                if self.box_lines
                    && lines
                        .iter()
                        .flatten()
                        .any(|inline| matches!(inline, Inline::LineBreak)) =>
            {
                let mut started = false;
                for (index, line) in lines.iter().enumerate() {
                    if index > 0 && started {
                        self.write_inline(&LINE_BREAK)?;
                    } else if index > 0 {
                        self.out.text("\\hfill\\break\n");
                        self.empty_line = false;
                    }
                    self.write_inline_seq_boxed(line.iter())?;
                    started |= line
                        .iter()
                        .any(|inline| !matches!(inline, Inline::LineBreak));
                }
                Ok(())
            }
            Block::LineBlock(lines) => {
                let mut inlines: Vec<&Inline> = Vec::new();
                for (index, line) in lines.iter().enumerate() {
                    if index > 0 {
                        inlines.push(&LINE_BREAK);
                    }
                    inlines.extend(line);
                }
                self.write_inline_seq_unboxed(inlines.into_iter())
            }
            Block::CodeBlock(b) => {
                let (attr, code) = &**b;
                self.write_code_block(attr, code);
                Ok(())
            }
            Block::RawBlock(b) => {
                let (format, text) = &**b;
                if self.is_raw_tex(format) {
                    self.out.text(text);
                } else {
                    self.warnings
                        .push(LogMessage::BlockNotRendered(weavon_native::show_block(
                            block,
                            self.max_depth,
                        )));
                }
                Ok(())
            }
            // In Beamer, a block quote that holds only a list switches the
            // incremental display of the list.
            Block::BlockQuote(blocks)
                if self.beamer
                    && matches!(
                        blocks.as_slice(),
                        [
                            Block::BulletList(_)
                                | Block::OrderedList(..)
                                | Block::DefinitionList(_)
                        ]
                    ) =>
            {
                self.incremental = !self.incremental;
                let result = self.write_blocks(blocks);
                self.incremental = !self.incremental;
                result
            }
            Block::BlockQuote(blocks) => {
                self.out.ascii("\\begin{quote}");
                self.out.cr();
                let was_in_quote = self.in_quote;
                self.in_quote = true;
                let result = self.write_blocks(blocks);
                self.in_quote = was_in_quote;
                result?;
                self.out.cr();
                self.out.ascii("\\end{quote}");
                Ok(())
            }
            Block::BulletList(items) => self.write_bullet_list(items),
            Block::OrderedList(b) => {
                let (attributes, items) = &**b;
                self.write_ordered_list(attributes, items)
            }
            Block::DefinitionList(items) => self.write_definition_list(items),
            Block::Header(b) => {
                let (level, attr, inlines) = &**b;
                self.write_header_command(*level, attr, inlines)
            }
            Block::HorizontalRule => {
                self.out
                    .ascii("\\begin{center}\\rule{0.5\\linewidth}{0.5pt}\\end{center}");
                Ok(())
            }
            Block::Table(table) => self.write_table(table),
            Block::Figure(b) => {
                let (attr, caption, blocks) = &**b;
                self.write_figure(attr, caption, blocks)
            }
            Block::Div(b) => {
                let (attr, blocks) = &**b;
                self.write_div(attr, blocks)
            }
        }
    }

    fn listings_block_option(&self, key: &str, value: &str) -> String {
        if value.chars().all(char::is_alphanumeric) {
            weavon_ast::join_text!(key, "=", value)
        } else {
            format!("{key}={{{}}}", self.escape(StringContext::Text, value))
        }
    }

    fn write_code_block(&mut self, attr: &Attr, code: &str) {
        self.saw_code = true;
        // A note needs the environment of `fancyvrb`. Code that holds the
        // end of the environment gets the highlighting environment.
        let verbatim = if self.in_note { "Verbatim" } else { "verbatim" };
        let literate = self.options.extensions.contains(Extension::LiterateHaskell)
            && attr.has_class("literate")
            && attr.has_class("haskell");
        if !self.options.listings {
            self.usage.verbatim_in_note |= self.in_note;
        }
        // Pandoc ends each code block except a `verbatim` environment with
        // a line end inside the flushed block. A template keeps it, because
        // it removes only a final line end outside the block.
        let mut inner_line_end = true;
        self.out.open_flush();
        if !attr.id.is_empty() && !self.options.listings {
            self.write_anchor(&attr.id);
            self.out.ascii("%");
            self.out.cr();
        }
        if literate {
            self.usage.lhs = true;
            self.out.text("\\begin{code}");
            self.out.cr();
            self.out.text(code);
            self.out.cr();
            self.out.text("\\end{code}");
        } else if self.options.listings {
            let mut options: Vec<String> = Vec::new();
            if let Some(language) = listings_language(attr) {
                options.push(weavon_ast::join_text!("language=", language));
            }
            if attr.has_class("numberLines") {
                options.push("numbers=left".into());
            }
            options.extend(listings_attributes(attr).map(|(key, value)| {
                let key = if key == "startFrom" {
                    "firstnumber"
                } else {
                    key
                };
                self.listings_block_option(key, value)
            }));
            if !attr.id.is_empty() {
                options.push(weavon_ast::join_text!("label=", to_label(&attr.id)));
            }
            if options.is_empty() {
                self.out.text("\\begin{lstlisting}");
            } else {
                let joined = options.join(", ");
                self.out.text_parts(&["\\begin{lstlisting}[", &joined, "]"]);
            }
            self.out.cr();
            self.out.text(code);
            self.out.cr();
            self.out.text("\\end{lstlisting}");
        } else if let Some(outcome) = self.highlight_into(attr, code, false) {
            match outcome {
                crate::highlight::HighlightOutcome::Written => {
                    self.usage.highlighting = true;
                    self.emit_highlighted_block();
                }
                crate::highlight::HighlightOutcome::Failed => {
                    inner_line_end = false;
                    self.out.text_parts(&["\\begin{", verbatim, "}"]);
                    self.out.cr();
                    self.write_raw_code_body(code);
                    self.out.cr();
                    self.out.text_parts(&["\\end{", verbatim, "}"]);
                }
            }
        } else if code.contains(if self.in_note {
            "\\end{Verbatim}"
        } else {
            "\\end{verbatim}"
        }) || (!attr.classes.is_empty() && self.options.highlight_style.is_some())
        {
            self.usage.highlighting = true;
            let mut options = String::new();
            if has_number_lines(attr) {
                options.push_str("numbers=left,,");
                if let Some(start) = attr.get("startFrom") {
                    options.push_str("firstnumber=");
                    options.push_str(start);
                    options.push(',');
                }
            }
            self.out.text("\\begin{Shaded}");
            self.out.newline();
            self.out
                .text_parts(&["\\begin{Highlighting}[", &options, "]"]);
            self.out.newline();
            for (index, line) in code_lines(code).enumerate() {
                if index > 0 {
                    self.out.newline();
                }
                if !line.is_empty() {
                    let escaped = highlight_escape(line);
                    self.out.text_parts(&["\\NormalTok{", &escaped, "}"]);
                }
            }
            self.out.newline();
            self.out.text("\\end{Highlighting}");
            self.out.cr();
            self.out.text("\\end{Shaded}");
        } else {
            inner_line_end = false;
            self.out.ascii_parts(&["\\begin{", verbatim, "}"]);
            self.out.cr();
            self.write_raw_code_body(code);
            self.out.cr();
            self.out.ascii_parts(&["\\end{", verbatim, "}"]);
        }
        if inner_line_end {
            self.out.cr();
        }
        self.out.close();
        if !self.options.listings {
            self.out.cr();
        }
    }

    fn write_raw_code_body(&mut self, code: &str) {
        let bytes = code.as_bytes();
        if !bytes.is_empty() && bytes[0] != b'\n' && bytes[bytes.len() - 1] != b'\n' {
            let mut last_nl = None;
            let mut all_printable = true;
            for (i, &b) in bytes.iter().enumerate() {
                if b == b'\n' {
                    last_nl = Some(i);
                } else if !(0x20..=0x7e).contains(&b) {
                    all_printable = false;
                    break;
                }
            }
            if all_printable && let Some(nl) = last_nl {
                self.out.text_ascii_multiline(code, bytes.len() - nl - 1);
                return;
            }
        }
        self.out.text(code);
    }

    fn adjusted_header_level(&self, level: i64) -> i64 {
        let mut level = level
            .saturating_sub(1)
            .saturating_add(self.top_level_offset());
        // Beamer has no chapters: the levels below a part move up by one.
        if self.beamer
            && level >= 0
            && matches!(
                self.options.top_level_division,
                TopLevelDivision::TopLevelPart | TopLevelDivision::TopLevelChapter
            )
        {
            level = level.saturating_add(1);
        }
        level
    }

    /// Renders a heading with no language or direction environment.
    pub(crate) fn write_header_command(
        &mut self,
        level: i64,
        attr: &Attr,
        inlines: &[Inline],
    ) -> Result<()> {
        self.in_heading = true;
        let result = self.write_header_inner(level, attr, inlines);
        // Each heading ends the heading state, also a heading in a note of
        // an outer heading.
        self.in_heading = false;
        result
    }

    fn write_header_inner(&mut self, level: i64, attr: &Attr, inlines: &[Inline]) -> Result<()> {
        let level = self.adjusted_header_level(level);
        let section = match level {
            ..-1 => "",
            -1 => "part",
            0 => "chapter",
            1 => "section",
            2 => "subsection",
            3 => "subsubsection",
            4 => "paragraph",
            5 => "subparagraph",
            _ => {
                return self.write_inlines(inlines);
            }
        };
        let unnumbered = attr.has_class("unnumbered");
        let unlisted = attr.has_class("unlisted");
        let star = if unnumbered { "*" } else { "" };
        if !self.options.prefer_ascii
            && self.options.wrap_text != weavon_core::WrapOption::WrapPreserve
            && self.depth < self.max_depth
            && is_plain_heading_inlines(inlines)
        {
            if self.in_quote {
                self.out.ascii("\\mbox{}%");
                self.out.cr();
            }
            let wraps = self.options.wrap_text == weavon_core::WrapOption::WrapAuto;
            let label = (!attr.id.is_empty()).then(|| crate::escape::to_label_cow(&attr.id));
            let label_ascii = label
                .as_deref()
                .filter(|lbl| lbl.bytes().all(|b| (0x20..=0x7e).contains(&b)));
            weavon_latex_core::write_plain_heading_fast(
                self.out.flush_and_sink_mut(),
                section,
                star,
                inlines,
                label_ascii,
                wraps,
            );
            if !inlines.is_empty() {
                self.empty_line = false;
            }
            if let Some(lbl) = label.as_deref()
                && label_ascii.is_none()
            {
                self.out.text_parts(&["\\label{", lbl, "}"]);
            }
            if unnumbered && !unlisted {
                self.out.cr();
                self.out
                    .ascii_parts(&["\\addcontentsline{toc}{", section, "}{"]);
                self.write_inlines(inlines)?;
                self.out.ascii("}");
            }
            return Ok(());
        }
        let text = self.record(|w| w.write_inlines(inlines))?;
        // The short form holds the other inlines, also when they render as nothing.
        let invalid = inlines
            .iter()
            .filter(|inline| self.holds_invalid_in_bookmark(inline))
            .count();
        let optional = if !unnumbered && invalid > 0 && invalid < inlines.len() {
            Some(self.without_invalid(|w| w.record(|w| w.write_inlines(inlines)))?)
        } else {
            None
        };
        let plain = if self.box_lines {
            // A cell with no width drops the line breaks, also from the bookmark.
            let mut text = Text::default();
            unbroken_text(inlines, self.max_depth, &mut text);
            text
        } else {
            stringify(inlines)
        };
        let plain = self.escape(StringContext::Text, &plain);
        let is_plain = text.render(None) == plain;
        if self.in_quote {
            self.out.text("\\mbox{}%");
            self.out.cr();
        }
        self.out.text_parts(&["\\", section, star]);
        if let Some(opt) = optional {
            self.out.text("[");
            self.emit(opt);
            self.out.text("]");
        }
        if is_plain {
            self.out.text("{");
            self.emit(text);
            self.out.text("}");
        } else {
            self.out.text("{\\texorpdfstring{");
            self.emit(text);
            self.out.text("}{");
            self.out.text(&plain);
            self.out.text("}}");
        }
        if !attr.id.is_empty() {
            let label = crate::escape::to_label_cow(&attr.id);
            self.out.text_parts(&["\\label{", &label, "}"]);
        }
        if unnumbered && !unlisted {
            self.out.cr();
            self.out
                .text_parts(&["\\addcontentsline{toc}{", section, "}{"]);
            let was_spans = std::mem::replace(&mut self.links_as_spans, true);
            let result = self.without_invalid(|w| w.write_inlines(inlines));
            self.links_as_spans = was_spans;
            result?;
            self.out.text("}");
        }
        Ok(())
    }

    fn write_div(&mut self, attr: &Attr, blocks: &[Block]) -> Result<()> {
        let was_incremental = self.incremental;
        if self.beamer {
            self.apply_incremental_class(attr);
        }
        let references = attr.id == "refs";
        let was_in_references = self.in_references;
        self.in_references = references;
        if was_in_references && attr.has_class("csl-entry") {
            self.out
                .text_parts(&["\\bibitem[\\citeproctext]{", &attr.id, "}"]);
            let deferred = self.out.defer_cr();
            let result = self.write_blocks(blocks);
            self.out.end_deferred_cr(deferred);
            self.in_references = was_in_references;
            self.incremental = was_incremental;
            return result;
        }
        let moved_id = matches!(
            (attr.id.is_empty(), blocks.split_first()),
            (false, Some((Block::Header(b), _))) if b.1.id.is_empty()
        );
        let section = self.language_sections
            && matches!(blocks.split_first(), Some((Block::Header(b), rest))
                if crate::beamer::is_section_div(attr, b.0, rest));
        let write_anchor =
            !moved_id && !(self.beamer && attr.has_class("notes")) && !attr.id.is_empty();
        let anchor_deferred = if write_anchor {
            // The contents come before the anchor, so a heading in them ends
            // the heading state first.
            let was_in_heading = self.in_heading;
            let heading = |block: &Block| matches!(block, Block::Header(_));
            self.in_heading =
                was_in_heading && !blocks_any(blocks, self.max_depth, &|_| false, &heading);
            self.write_anchor(&attr.id);
            self.in_heading = was_in_heading;
            Some(self.out.defer_cr())
        } else {
            None
        };
        let wrap_csl = references && !blocks.is_empty();
        if wrap_csl {
            self.usage.csl_refs = true;
        }
        let render_body = |w: &mut Self| -> Result<()> {
            let render_blocks = |w: &mut Self| -> Result<()> {
                let Some((Block::Header(b), rest)) =
                    blocks.split_first().filter(|_| moved_id || section)
                else {
                    return w.write_blocks(blocks);
                };
                let (level, heading, title) = &**b;
                // A heading with no identifier takes the identifier of its div.
                let mut heading = heading.clone();
                if moved_id {
                    heading.id.clone_from(&attr.id);
                }
                let key = |key| {
                    heading
                        .get(key)
                        .or_else(|| attr.get(key).filter(|_| section))
                };
                let (lang, dir, end) = if w.language_sections {
                    let end = rest.iter().position(|next| is_heading_up_to(next, *level));
                    (key("lang"), key("dir"), end.unwrap_or(rest.len()))
                } else {
                    (None, None, 0)
                };
                let mut wrote = false;
                w.write_vsep_item(&mut wrote, |w| {
                    w.write_section(
                        lang,
                        dir,
                        |w| {
                            w.enter()?;
                            let first = w.write_header_command(*level, &heading, title);
                            w.leave();
                            first
                        },
                        rest.at(..end),
                    )
                })?;
                w.write_blocks_after(&mut wrote, rest.at(end..))
            };
            if wrap_csl {
                let hanging = if attr.has_class("hanging-indent") {
                    "1"
                } else {
                    "0"
                };
                let spacing = attr.get("entry-spacing").unwrap_or("1");
                w.out
                    .text_parts(&["\\begin{CSLReferences}{", hanging, "}{", spacing, "}"]);
                w.out.cr();
                let res = render_blocks(w);
                w.out.blankline();
                w.out.text("\\end{CSLReferences}");
                res
            } else {
                render_blocks(w)
            }
        };
        let result = if self.beamer {
            self.write_beamer_div(attr, |w| w.write_language_and_direction(attr, render_body))
        } else if section {
            render_body(self)
        } else {
            self.write_language_and_direction(attr, render_body)
        };
        self.in_references = was_in_references;
        self.incremental = was_incremental;
        if let Some(deferred) = anchor_deferred {
            self.out.end_deferred_cr(deferred);
        }
        result
    }
}

fn is_heading_up_to(block: &Block, level: i64) -> bool {
    matches!(block, Block::Header(b) if b.0 <= level)
}

fn is_pause(inlines: &[Inline]) -> bool {
    let dot = |inline: &Inline| matches!(inline, Inline::Str(text) if text == ".");
    matches!(inlines, [a, Inline::Space, b, Inline::Space, c] if dot(a) && dot(b) && dot(c))
}

/// A list is tight when each item starts with a `Plain` block or holds only
/// a tight list.
fn is_plain_heading_inlines(inlines: &[Inline]) -> bool {
    let mut prev_space = true;
    for inline in inlines {
        match inline {
            Inline::Str(text) => {
                if !prev_space
                    || text.is_empty()
                    || !is_plain_text(text)
                    || text.starts_with(' ')
                    || text.ends_with(' ')
                    || text.contains("  ")
                {
                    return false;
                }
                prev_space = false;
            }
            Inline::Space | Inline::SoftBreak => {
                if prev_space {
                    return false;
                }
                prev_space = true;
            }
            _ => return false,
        }
    }
    inlines.is_empty() || !prev_space
}

fn unbroken_text(inlines: &[Inline], depth: usize, out: &mut Text) {
    let breaks = |inline: &Inline| matches!(inline, Inline::LineBreak);
    for inline in inlines {
        let parts = match inline {
            Inline::LineBreak => continue,
            Inline::Quoted(QuoteType::SingleQuote, children) => {
                Some((children, ["\u{2018}", "\u{2019}"]))
            }
            Inline::Quoted(QuoteType::DoubleQuote, children) => {
                Some((children, ["\u{201C}", "\u{201D}"]))
            }
            Inline::Emph(children)
            | Inline::Underline(children)
            | Inline::Strong(children)
            | Inline::Strikeout(children)
            | Inline::Superscript(children)
            | Inline::Subscript(children)
            | Inline::SmallCaps(children) => Some((children, ["", ""])),
            Inline::Span(b) => Some((&b.1, ["", ""])),
            Inline::Link(b) | Inline::Image(b) => Some((&b.1, ["", ""])),
            Inline::Cite(b) => Some((&b.1, ["", ""])),
            _ => None,
        };
        match (parts, depth.checked_sub(1)) {
            (Some((children, [open, close])), Some(next))
                if inlines_any(children, next, &breaks, &|_| false) =>
            {
                out.push_str(open);
                unbroken_text(children, next, out);
                out.push_str(close);
            }
            _ => out.push_str(&stringify(std::slice::from_ref(inline))),
        }
    }
}

fn is_plain_term(inlines: &[Inline]) -> bool {
    inlines.iter().all(|inline| match inline {
        Inline::Str(text) => is_plain_text(text) && !text.contains('='),
        Inline::Space | Inline::SoftBreak => true,
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_escape_matches_the_oracle() {
        // Oracle: a code block with an unknown language class.
        assert_eq!(
            highlight_escape("a & b {x} \\y $ - '"),
            "a \\& b \\{x\\} \\textbackslash{}y $ {-} \\textquotesingle{}"
        );
        assert_eq!(
            highlight_escape("% # _ ^ ~ < > | \" ` -- … é"),
            "\\% \\# \\_ \\^{} \\textasciitilde{} \\textless{} \\textgreater{} | \" \\textasciigrave{} {-}{-} … é"
        );
    }

    fn latex(blocks: Vec<Block>, options: &weavon_core::WriterOptions) -> String {
        let doc = weavon_ast::Pandoc {
            meta: Default::default(),
            blocks,
        };
        (crate::write_latex(&doc, options, &mut weavon_core::Context::pure()).unwrap())
            .into_string()
    }

    fn code(classes: &[&str], attributes: &[(&str, &str)], code: &str) -> Block {
        let classes = classes.iter().map(|c| weavon_ast::Text::new(c)).collect();
        let attributes = attributes
            .iter()
            .map(|(k, v)| (weavon_ast::Text::new(k), weavon_ast::Text::new(v)))
            .collect();
        Block::code_block(Attr::new("", classes, attributes), code.into())
    }

    #[test]
    fn highlighted_code_has_the_tokens_of_the_language() {
        // The bytes of `pandoc -t latex` for these blocks.
        let options = weavon_core::WriterOptions::default();
        let block = code(&["rust", "numberLines"], &[("startFrom", "3")], "fn x(){}");
        assert_eq!(
            latex(vec![block], &options),
            "\\begin{Shaded}\n\\begin{Highlighting}[numbers=left,,firstnumber=3,]\n\
             \\KeywordTok{fn}\\NormalTok{ x()}\\OperatorTok{\\{\\}}\n\
             \\end{Highlighting}\n\\end{Shaded}\n"
        );
        let inline = Block::Para(vec![Inline::code(
            Attr::new("", vec!["rust".into()], Vec::new()),
            "fn".into(),
        )]);
        assert_eq!(latex(vec![inline], &options), "\\VERB|\\KeywordTok{fn}|");
        // An unknown class gives one `\NormalTok` per line.
        assert_eq!(
            latex(vec![code(&["foo"], &[], "x")], &options),
            "\\begin{Shaded}\n\\begin{Highlighting}[]\n\\NormalTok{x}\n\\end{Highlighting}\n\\end{Shaded}\n"
        );
    }

    #[test]
    fn listings_and_no_highlighting_give_no_tokens() {
        let mut options = weavon_core::WriterOptions::default();
        options.highlight_style = None;
        // `listings` has no Rust language.
        let block = || code(&["rust"], &[], "fn x");
        assert_eq!(
            latex(vec![block()], &options),
            "\\begin{verbatim}\nfn x\n\\end{verbatim}\n"
        );
        options.listings = true;
        assert_eq!(
            latex(vec![block()], &options),
            "\\begin{lstlisting}\nfn x\n\\end{lstlisting}\n"
        );
    }

    /// `pandoc -t latex --syntax-definition=nosuch.xml` for a definition
    /// whose rules include an undefined context: a warning for each code
    /// element, and plain `verbatim` and `\texttt` code, also for a code
    /// block with `\end{verbatim}` in it.
    #[test]
    fn a_highlighter_error_gives_plain_verbatim_code() {
        const NOSUCH: &str = r###"<language name="Tiny" extensions="*.tiny"><highlighting>
<contexts><context name="Normal" attribute="Normal Text"><IncludeRules context="##NoSuch"/></context></contexts>
<itemDatas><itemData name="Normal Text" defStyleNum="dsNormal"/></itemDatas>
</highlighting></language>"###;
        let mut options = weavon_core::WriterOptions::default();
        options.syntax_definitions = vec![weavon_core::LoadedFile {
            path: "nosuch.xml".into(),
            bytes: NOSUCH.as_bytes().into(),
        }];
        let inline = Block::Para(vec![Inline::code(
            Attr::new("", vec!["tiny".into()], Vec::new()),
            "y".into(),
        )]);
        let blocks = vec![
            code(&["tiny"], &[], "x"),
            inline,
            code(&["tiny", "numberLines"], &[], "z \\end{verbatim}"),
        ];
        let doc = weavon_ast::Pandoc {
            blocks,
            ..Default::default()
        };
        for write in [crate::write_latex, crate::write_beamer] {
            let mut context = weavon_core::Context::pure();
            let text = write(&doc, &options, &mut context).unwrap_or_default();
            assert!(
                text.contains(
                    "\\begin{verbatim}\nx\n\\end{verbatim}\n\n\\texttt{y}\n\n\
                     \\begin{verbatim}\nz \\end{verbatim}\n\\end{verbatim}"
                ),
                "{text}"
            );
            assert_eq!(context.log().len(), 3);
        }
    }
}
