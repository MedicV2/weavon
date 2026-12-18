//! Block elements.

use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};
mod code;
mod lists;
#[cfg(test)]
mod tests;

use code::CodeForm;
use lists::list_kind;

use crate::Result;
use weavon_ast::callout::{CALLOUT_CLASS, Callout};
use weavon_ast::{
    Attr, Block, Caption, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, Text,
};
use weavon_core::{Extension, FormatId, LogMessage};
use weavon_layout::{
    Doc, Parts, blankline, blanklines, chomp, cr, empty, hang, literal, nest, nowrap, prefixed,
    space, vcat,
};

use crate::inlines::{alt_inlines, is_haskell_space, longest_run};
use crate::{Variant, W};
use weavon_core::shared::stringify;

/// Returns `true` for two ordered lists with different number styles or
/// delimiters in the output. The reader starts a new list at such a change,
/// so the two lists need no separator.
fn other_number_style(previous: &Block, block: &Block) -> bool {
    let shown = |attributes: &ListAttributes| {
        let style = match attributes.style {
            ListNumberStyle::DefaultStyle => ListNumberStyle::Decimal,
            style => style,
        };
        let delim = match attributes.delim {
            ListNumberDelim::DefaultDelim => ListNumberDelim::Period,
            delim => delim,
        };
        (style, delim)
    };
    match (previous, block) {
        (Block::OrderedList(previous), Block::OrderedList(next)) => {
            let (previous, next) = (shown(&previous.0), shown(&next.0));
            previous != next && ![previous.0, next.0].contains(&ListNumberStyle::Example)
        }
        _ => false,
    }
}

enum BlockSpacing {
    Default,
    ListSeparator,
    BlankAfterPlain,
    TightRaw,
}

/// The text of a raw block, by the way that the writer joins it to the next block.
enum RawBody {
    /// The text with its own newlines.
    Verbatim(Doc),
    /// The text without its final newlines.
    Trimmed(Doc),
    /// A fenced block with the `raw_attribute` form.
    Fence(Doc),
}

/// Reads the callout parts of a div other than its content, or `None` for
/// a div that is not a callout. The box keeps the recursive frame of `div` small.
#[inline(never)]
fn callout_view(attr: &Attr) -> Option<Box<Callout>> {
    if !attr.has_class(CALLOUT_CLASS) {
        return None;
    }
    Callout::from_block(&Block::div(attr.clone(), Vec::new())).map(Box::new)
}

/// Returns `true` when `inlines` contains a `LineBreak` at any inline depth
/// (outside `Note` bodies).
fn has_line_break(inlines: &[Inline]) -> bool {
    let mut stack: Vec<&[Inline]> = vec![inlines];
    while let Some(list) = stack.pop() {
        for inline in list {
            match inline {
                Inline::LineBreak => return true,
                Inline::Emph(c)
                | Inline::Underline(c)
                | Inline::Strong(c)
                | Inline::Strikeout(c)
                | Inline::Superscript(c)
                | Inline::Subscript(c)
                | Inline::SmallCaps(c)
                | Inline::Quoted(_, c) => stack.push(c),
                Inline::Link(b) | Inline::Image(b) => stack.push(&b.1),
                Inline::Span(b) => stack.push(&b.1),
                Inline::Cite(b) => stack.push(&b.1),
                _ => {}
            }
        }
    }
    false
}

/// The marker of a GitHub alert for the first class of a div.
fn alert_kind(class: &str) -> Option<&'static str> {
    Some(weavon_ast::match_name! { class,
        "note" => "NOTE",
        "tip" => "TIP",
        "important" => "IMPORTANT",
        "warning" => "WARNING",
        "caution" => "CAUTION",
        _ => return None,
    })
}

/// Ends each blank line of HTML text with `&#10;` in place of its line
/// break, because a blank line would end the HTML block in CommonMark.
pub(crate) fn mark_blank_lines(text: &str) -> Text {
    let mut out = Text::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('\n') {
        let (before, after) = rest.split_at(start + 1);
        out.push_str(before);
        let trimmed = after.trim_start_matches(|c| c != '\n' && is_haskell_space(c));
        let (blank, line) = after.split_at(after.len() - trimmed.len());
        out.push_str(blank);
        rest = match line.strip_prefix('\n') {
            Some(next) => {
                out.push_str("&#10;");
                next
            }
            None => line,
        };
    }
    out.push_str(rest);
    out
}

impl W<'_> {
    /// Renders a list of blocks.
    pub(crate) fn block_list(&mut self, blocks: &[Block]) -> Result<Doc> {
        let mut out = empty();
        self.block_list_into(blocks, &mut out)?;
        Ok(out)
    }

    pub(crate) fn block_list_into(&mut self, blocks: &[Block], out: &mut impl Parts) -> Result<()> {
        self.enter()?;
        for (index, block) in blocks.iter().enumerate() {
            if index.is_multiple_of(128) {
                self.check_deadline()?;
            }
            let previous = index.checked_sub(1).and_then(|i| blocks.get(i));
            let next = blocks.get(index + 1);
            out.push(self.block_with_spacing(previous, block, next)?);
        }
        self.leave();
        Ok(())
    }

    pub(crate) fn block_with_spacing(
        &mut self,
        previous: Option<&Block>,
        block: &Block,
        next: Option<&Block>,
    ) -> Result<Doc> {
        Ok(match (block, self.block_spacing(previous, block, next)) {
            (_, BlockSpacing::ListSeparator) => {
                let sep = if self.has(Extension::XMdxSafe) {
                    "{/* */}"
                } else if self.has(Extension::RawHtml) {
                    "<!-- -->"
                } else {
                    "&nbsp;"
                };
                let gap = if self.variant == Variant::Commonmark {
                    blankline()
                } else {
                    literal("\n\n")
                };
                literal(sep) + gap + self.block(block)?
            }
            (Block::Plain(inlines), BlockSpacing::BlankAfterPlain) => {
                self.inlines(inlines)? + blankline()
            }
            (Block::RawBlock(b), BlockSpacing::TightRaw) => {
                let (format, text) = &**b;
                self.raw_block(block, &format.as_str().to_lowercase(), text, true)
            }
            (Block::RawBlock(b), _)
                if !b.1.is_empty()
                    && !b.1.ends_with('\n')
                    && next.is_some_and(|next| {
                        !matches!(next, Block::RawBlock(..) | Block::Plain(_))
                    }) =>
            {
                let (format, text) = &**b;
                // Pandoc adds a line end to a raw block before another
                // block, and the message about a dropped block shows it.
                let with_nl = weavon_ast::join_text!(text, "\n");
                let shown = Block::raw_block(format.clone(), with_nl.clone().into_text());
                self.raw_block(&shown, &format.as_str().to_lowercase(), &with_nl, false)
            }
            _ => self.block(block)?,
        })
    }

    fn block_spacing(
        &self,
        previous: Option<&Block>,
        block: &Block,
        next: Option<&Block>,
    ) -> BlockSpacing {
        match block {
            Block::Plain(_)
                if (self.list_level == 0 && !matches!(next, Some(Block::RawBlock(..))))
                    || next.is_some_and(|next| {
                        !matches!(next, Block::RawBlock(..))
                            && (self.round_trip && matches!(next, Block::Plain(_))
                                || matches!(next, Block::DefinitionList(_))
                                    && (self.has(Extension::DefinitionLists)
                                        || self.variant == Variant::Markua)
                                || matches!(next, Block::Div(..))
                                    && self.has(Extension::FencedDivs))
                    }) =>
            {
                BlockSpacing::BlankAfterPlain
            }
            Block::RawBlock(..)
                if self.variant != Variant::Commonmark
                    && matches!(next, Some(Block::RawBlock(..) | Block::Plain(_))) =>
            {
                BlockSpacing::TightRaw
            }
            _ => {
                if !matches!(self.variant, Variant::Plain | Variant::Markua)
                    && let Some(previous_block) = previous
                    && let Some(previous) = list_kind(previous_block)
                    && !(self.round_trip && other_number_style(previous_block, block))
                    && (list_kind(block) == Some(previous)
                        || matches!(block, Block::CodeBlock(b) if matches!(self.code_form(&b.0), CodeForm::Indented)))
                {
                    BlockSpacing::ListSeparator
                } else {
                    BlockSpacing::Default
                }
            }
        }
    }
    fn block(&mut self, block: &Block) -> Result<Doc> {
        if matches!(block, Block::Div(..)) {
            return self.block_node(block);
        }
        let outer = std::mem::take(&mut self.div_count);
        let out = self.block_node(block);
        self.div_count = outer;
        out
    }

    fn block_node(&mut self, block: &Block) -> Result<Doc> {
        Ok(match block {
            Block::Plain(inlines) => self.inlines(inlines)? + cr(),
            Block::Para(inlines) => self.inlines(inlines)? + blankline(),
            Block::LineBlock(lines) => self.line_block(lines)?,
            Block::CodeBlock(b) => {
                let (attr, text) = &**b;
                self.code_block(attr, text)
            }
            Block::RawBlock(b) => {
                let (format, text) = &**b;
                self.raw_block(block, &format.as_str().to_lowercase(), text, false)
            }
            Block::BlockQuote(blocks) => {
                let inner = self.block_list(blocks)?;
                self.wrap_block_quote(inner)
            }
            Block::OrderedList(b) => {
                let (attrs, items) = &**b;
                self.ordered_list(attrs, items)?
            }
            Block::BulletList(items) => self.bullet_list(items)?,
            Block::DefinitionList(items) => self.definition_list(items)?,
            Block::Header(b) => {
                let (level, attr, inlines) = &**b;
                self.header(*level, attr, inlines)?
            }
            Block::HorizontalRule => self.horizontal_rule(),
            Block::Table(table) => self.table(block, table)?,
            Block::Figure(b) => {
                let (attr, caption, blocks) = &**b;
                self.figure(block, attr, caption, blocks)?
            }
            Block::Div(b) => {
                let (attr, blocks) = &**b;
                self.div(attr, blocks, None)?
            }
        })
    }

    #[inline(never)]
    fn wrap_block_quote(&self, inner: Doc) -> Doc {
        if self.has(Extension::LiterateHaskell) {
            literal(" > ") + prefixed(" > ", inner) + blankline()
        } else if self.plain() {
            literal("  ") + nest(2, inner) + blankline()
        } else {
            literal("> ") + prefixed("> ", inner) + blankline()
        }
    }

    #[inline(never)]
    fn horizontal_rule(&self) -> Doc {
        if self.variant == Variant::Markua {
            blankline() + literal("* * *") + blankline()
        } else {
            let width = crate::run_length(self.opts.columns);
            blankline() + literal("-".repeat(width)) + blankline()
        }
    }

    fn line_block(&mut self, lines: &[Vec<Inline>]) -> Result<Doc> {
        if self.plain() {
            let mut out = empty();
            for (index, line) in lines.iter().enumerate() {
                if index > 0 {
                    out += cr();
                }
                let rendered = self.inlines(line)?;
                if rendered.is_empty() {
                    out += blankline();
                } else {
                    out += rendered;
                }
            }
            return Ok(out + blankline());
        }
        if self.has(Extension::LineBlocks) {
            let mut docs = Vec::new();
            for line in lines {
                let content = self.inline_list(line, false)?;
                docs.push(hang(2, literal("| "), content));
            }
            return Ok(vcat(docs) + blankline());
        }
        let parts: Vec<&[Inline]> = lines.iter().map(Vec::as_slice).collect();
        Ok(self.inline_lines(&parts)? + blankline())
    }

    fn raw_block(&mut self, block: &Block, format: &str, text: &str, tight: bool) -> Doc {
        match self.raw_body(format, text) {
            Some(RawBody::Fence(body)) => body + cr(),
            Some(RawBody::Verbatim(_) | RawBody::Trimmed(_))
                if text.is_empty() && self.variant != Variant::Commonmark =>
            {
                literal("\n")
            }
            Some(RawBody::Trimmed(body)) if tight => body + cr(),
            Some(RawBody::Verbatim(body)) if tight || text.ends_with('\n') => body + literal("\n"),
            Some(RawBody::Verbatim(body)) => body + cr(),
            Some(RawBody::Trimmed(body)) => body + blankline(),
            None => {
                self.messages
                    .push(LogMessage::BlockNotRendered(weavon_native::show_block(
                        block,
                        self.max_depth,
                    )));
                empty()
            }
        }
    }

    /// The text of a raw block without the separator after it, or `None`
    /// when the format drops the block.
    fn raw_body(&self, format: &str, text: &str) -> Option<RawBody> {
        let sanitized;
        let text = if self.has(Extension::XMdxSafe)
            && matches!(
                FormatId::from_name(format),
                Some(FormatId::Html | FormatId::Html4 | FormatId::Html5)
            ) {
            sanitized = crate::mdx::sanitize_html(text);
            sanitized.as_str()
        } else {
            text
        };
        let marked;
        let text = if self.has(Extension::MarkdownAttribute)
            && matches!(
                FormatId::from_name(format),
                Some(FormatId::Html | FormatId::Html4 | FormatId::Html5)
            )
            && let Some(changed) = crate::html::mark_last_open_tag(text)
        {
            marked = changed;
            marked.as_str()
        } else {
            text
        };
        if self.plain() && format == FormatId::Plain {
            return Some(RawBody::Verbatim(prefixed("", literal(text))));
        }
        let own = !self.plain()
            && (self.variant != Variant::Markua && format == FormatId::Markdown
                || self.variant == Variant::Markdown && format.starts_with("markdown")
                || self.variant == Variant::Commonmark
                    && matches!(
                        FormatId::from_name(format),
                        Some(FormatId::Commonmark | FormatId::Gfm | FormatId::CommonmarkX)
                    ));
        let html = matches!(
            FormatId::from_name(format),
            Some(FormatId::Html | FormatId::Html4 | FormatId::Html5)
        );
        let tex = format == FormatId::Latex || format == "tex";
        if self.variant == Variant::Commonmark {
            if html && self.dialect != crate::Dialect::Llm {
                let text = mark_blank_lines(text);
                return Some(RawBody::Trimmed(literal(text.trim_end_matches('\n'))));
            }
            if own {
                return Some(RawBody::Trimmed(literal(text.trim_end_matches('\n'))));
            }
        } else if own {
            return Some(RawBody::Verbatim(prefixed("", literal(text))));
        } else if html && (self.has(Extension::RawHtml) || self.has(Extension::MarkdownAttribute))
            || tex && self.has(Extension::RawTex)
        {
            return Some(RawBody::Verbatim(literal(text)));
        }
        if self.has(Extension::RawAttribute) {
            let ticks = "`".repeat((longest_run(text, '`') + 1).max(3));
            return Some(RawBody::Fence(
                literal(format!("{ticks}{{={format}}}"))
                    + cr()
                    + literal(text)
                    + cr()
                    + literal(ticks),
            ));
        }
        None
    }

    fn header(&mut self, level: i64, attr: &Attr, inlines: &[Inline]) -> Result<Doc> {
        let has_lb = !self.breaks_as_spaces
            && self.variant == Variant::Commonmark
            && has_line_break(inlines);
        let cm_setext = self.variant == Variant::Commonmark
            && self.opts.setext_headers
            && (1..=2).contains(&level);
        let gutenberg = self.plain() && self.has(Extension::Gutenberg);
        self.in_heading = true;
        self.heading_has_breaks = has_lb || cm_setext;
        let upper = self.upper;
        self.upper = upper || gutenberg && level == 1;
        let raw_contents = self.inline_list(inlines, true);
        self.upper = upper;
        self.heading_has_breaks = false;
        self.in_heading = false;
        let raw_contents = raw_contents?;
        let contents = nowrap(raw_contents.clone());
        if self.plain() {
            if self.has(Extension::LiterateHaskell)
                && !(self.opts.setext_headers && (1..=2).contains(&level))
            {
                self.messages.push(LogMessage::AtxHeadingInLhs(
                    level,
                    weavon_core::shared::text_owned(raw_contents.render(None)),
                ));
            }
            if gutenberg && level == 1 {
                return Ok(blanklines(3) + contents + blanklines(2));
            }
            if gutenberg && level == 2 {
                return Ok(blanklines(2) + contents + blankline());
            }
            return Ok(contents + blankline());
        }
        if self.variant == Variant::Markua {
            if (self.opts.setext_headers || has_lb) && (1..=2).contains(&level) {
                let suffix = self.markua_attrs(attr, "", "").unwrap_or_default();
                let mark = if level == 1 { "=" } else { "-" };
                let width = contents.offset();
                return Ok(contents
                    + literal(suffix)
                    + cr()
                    + literal(mark.repeat(width))
                    + blankline());
            }
            let attributes = self.markua_attrs(attr, "", "").map_or_else(empty, literal) + cr();
            let hashes = "#".repeat(crate::run_length(level));
            return Ok(attributes
                + literal(weavon_ast::join_text!(hashes, " "))
                + contents
                + blankline());
        }
        let gfm_ids = self.has(Extension::GfmAutoIdentifiers);
        let auto = (self.has(Extension::AutoIdentifiers) || gfm_ids).then(|| {
            let base = weavon_core::shared::auto_identifier(inlines, self.ext);
            self.heading_ids.unique(&base)
        });
        let bare = attr.classes.is_empty() && attr.attributes.is_empty();
        let show_id = !attr.id.is_empty() && (!bare || auto.as_deref() != Some(attr.id.as_str()));
        let mut shown = attr.clone();
        if show_id {
            shown.id = weavon_ast::join_text!(self.opts.identifier_prefix, attr.id).into_text();
        } else {
            shown.id.clear();
        }
        let attr_ext = self.has(Extension::HeaderAttributes) || self.has(Extension::Attributes);
        let suffix = if self.has(Extension::MmdHeaderIdentifiers) && !shown.is_empty() {
            weavon_ast::join_text!(" [", attr.id, "]")
        } else if attr_ext && !shown.is_empty() {
            weavon_ast::join_text!(" ", self.attr_text(&shown))
        } else {
            String::new()
        };
        if (self.opts.setext_headers || has_lb) && (1..=2).contains(&level) {
            let mark = if level == 1 { "=" } else { "-" };
            let width = contents.offset();
            return Ok(contents
                + literal(suffix)
                + cr()
                + literal(mark.repeat(width))
                + blankline());
        }
        if self.has(Extension::LiterateHaskell) {
            // Literate Haskell does not allow `#` in column 1.
            self.messages.push(LogMessage::AtxHeadingInLhs(
                level,
                weavon_core::shared::text_owned(raw_contents.render(None)),
            ));
            return Ok(contents + blankline());
        }
        let hashes = "#".repeat(crate::run_length(level));
        Ok(literal(weavon_ast::join_text!(hashes, " ")) + contents + literal(suffix) + blankline())
    }

    #[inline(never)]
    fn html_div_open(&self, attr: &Attr, markdown_attr: bool) -> Doc {
        let parts = if markdown_attr {
            let names = Attr::new(attr.id.clone(), attr.classes.clone(), Vec::new());
            let others = Attr::new(Text::default(), Vec::new(), attr.attributes.clone());
            let mut parts = self.html_attr_parts(&names);
            parts.push("markdown=\"1\"".to_owned());
            parts.extend(self.html_attr_parts(&others));
            parts
        } else {
            self.html_attr_parts(attr)
        };
        crate::html::html_open_tag("div", &parts)
    }

    #[inline(never)]
    fn markua_div_wrap(attr: &Attr, inner: Doc) -> Doc {
        if attr.has_class("blurb") {
            prefixed("B> ", inner) + blankline()
        } else if attr.has_class("aside") {
            prefixed("A> ", inner) + blankline()
        } else {
            inner + blankline()
        }
    }

    #[inline(never)]
    fn wrap_alert_div(kind: &str, rest_doc: Doc) -> Doc {
        let body = if rest_doc.is_empty() {
            literal(weavon_ast::join_text!("> [!", kind, "]"))
        } else {
            literal(weavon_ast::join_text!("> [!", kind, "]")) + cr() + prefixed("> ", rest_doc)
        };
        body + blankline()
    }

    #[inline(never)]
    fn wrap_fenced_div(&self, attr: &Attr, count: usize, inner: Doc) -> Doc {
        let fence = ":".repeat(3 + count);
        let info = if self.variant != Variant::Commonmark
            && attr.id.is_empty()
            && attr.attributes.is_empty()
            && attr.classes.len() == 1
        {
            attr.classes.at(0).clone()
        } else {
            self.attr_text(&self.prefixed(attr))
        };
        let open = if info.is_empty() {
            literal(fence.clone())
        } else {
            literal(weavon_ast::join_text!(fence, " ", info))
        };
        open + cr() + chomp(inner) + cr() + literal(fence) + blankline()
    }

    #[inline(never)]
    fn wrap_html_div(&self, attr: &Attr, markdown_attr: bool, inner: Doc) -> Doc {
        self.html_div_open(attr, markdown_attr)
            + blankline()
            + inner
            + blankline()
            + literal("</div>")
            + blankline()
    }

    fn div(&mut self, attr: &Attr, blocks: &[Block], caption: Option<&[Block]>) -> Result<Doc> {
        if self.variant == Variant::Markua {
            let inner = self.div_contents(blocks, caption)?;
            return Ok(Self::markua_div_wrap(attr, inner));
        }
        if self.dialect != crate::Dialect::Standard
            && let Some(callout) = callout_view(attr)
        {
            return self.callout(&callout, blocks);
        }
        // The HTML writer wraps a highlighted code block in this div.
        if attr.classes.first().is_some_and(|c| c == "sourceCode")
            && let [Block::CodeBlock(b)] = blocks
            && b.0.classes.first().is_some_and(|c| c == "sourceCode")
        {
            self.div_count += 1;
            let (code, text) = &**b;
            return Ok(self.code_block(code, text));
        }
        if self.variant != Variant::Markua
            && self.has(Extension::Alerts)
            && let Some(kind) = attr.classes.first().and_then(|c| alert_kind(c))
            && let [Block::Div(b), rest @ ..] = blocks
            && b.0.id.is_empty()
            && b.0.attributes.is_empty()
            && b.0.classes == ["title"]
        {
            let outer = std::mem::take(&mut self.div_count);
            let rest_doc = self.block_list(rest)?;
            self.div_count += outer + 2;
            return Ok(Self::wrap_alert_div(kind, rest_doc));
        }
        if self.has(Extension::FencedDivs) {
            let outer = std::mem::take(&mut self.div_count);
            let inner = self.div_contents(blocks, caption);
            let count = self.div_count;
            self.div_count = outer + count + 1;
            return Ok(self.wrap_fenced_div(attr, count, inner?));
        }
        if !self.has(Extension::NativeDivs)
            && !self.has(Extension::MarkdownInHtmlBlocks)
            && self.has(Extension::MarkdownAttribute)
            && self.has(Extension::RawHtml)
        {
            let inner = self.div_contents(blocks, caption)?;
            return Ok(self.wrap_html_div(attr, true, inner));
        }
        let html_divs =
            self.variant == Variant::Commonmark || self.has(Extension::MarkdownInHtmlBlocks);
        if self.has(Extension::NativeDivs) || html_divs && self.has(Extension::RawHtml) {
            let inner = self.div_contents(blocks, caption)?;
            return Ok(self.wrap_html_div(attr, false, inner));
        }
        Ok(self.div_contents(blocks, caption)? + blankline())
    }

    fn div_contents(&mut self, blocks: &[Block], caption: Option<&[Block]>) -> Result<Doc> {
        let Some(caption) = caption else {
            return self.block_list(blocks);
        };
        let cap_attr = Attr::new("", vec!["caption".into_text()], Vec::new());
        // Pass a placeholder Div as the trailing block so block_with_spacing
        // matches Pandoc's spacing between `blocks` and the caption Div
        // without cloning `blocks`.
        let cap_marker = Block::div(cap_attr.clone(), Vec::new());
        self.enter()?;
        let mut out = empty();
        for (index, block) in blocks.iter().enumerate() {
            let previous = index.checked_sub(1).and_then(|i| blocks.get(i));
            let next = blocks.get(index + 1).or(Some(&cap_marker));
            out += match self.block_with_spacing(previous, block, next) {
                Ok(doc) => doc,
                Err(err) => {
                    self.leave();
                    return Err(err);
                }
            };
        }
        let cap_doc = self.div(&cap_attr, caption, None);
        self.leave();
        Ok(out + cap_doc?)
    }

    fn figure(
        &mut self,
        figure: &Block,
        attr: &Attr,
        caption: &Caption,
        blocks: &[Block],
    ) -> Result<Doc> {
        if self.has(Extension::ImplicitFigures)
            && attr.classes.is_empty()
            && attr.attributes.is_empty()
            && let [Block::Plain(inlines)] = blocks
            && let [Inline::Image(b)] = inlines.as_slice()
            && b.0.id.is_empty()
            && let Some(doc) = self.try_implicit_figure(attr, caption, &b.0, &b.1, &b.2)?
        {
            return Ok(doc);
        }
        if self.has(Extension::RawHtml) {
            return Ok(self.html_blocks(std::slice::from_ref(figure))? + blankline());
        }
        if self.has(Extension::FencedDivs)
            || self.has(Extension::NativeDivs)
            || !self.has(Extension::ImplicitFigures)
        {
            return self.figure_div(attr, caption, blocks);
        }
        self.block_list(blocks)
    }

    #[inline(never)]
    fn figure_div(&mut self, attr: &Attr, caption: &Caption, blocks: &[Block]) -> Result<Doc> {
        let mut attr = attr.clone();
        attr.classes.retain(|c| c != "figure");
        attr.classes.insert(0, "figure".into_text());
        let caption = (!caption.long.is_empty()).then_some(caption.long.as_slice());
        self.div(&attr, blocks, caption)
    }

    #[inline(never)]
    fn try_implicit_figure(
        &mut self,
        attr: &Attr,
        caption: &Caption,
        image_attr: &Attr,
        alt: &[Inline],
        target: &weavon_ast::Target,
    ) -> Result<Option<Doc>> {
        let mut new_attr = image_attr.clone();
        new_attr
            .attributes
            .retain(|(k, v)| !(k == "alt" && v.is_empty()));
        // Without `link_attributes`, the figure identifier and image
        // attributes cannot use implicit-figure Markdown syntax in Pandoc.
        if !self.has(Extension::LinkAttributes) && (!attr.id.is_empty() || !new_attr.is_empty()) {
            return Ok(None);
        }
        let mut target = target.clone();
        if let Some(title) = target.title.strip_prefix("fig:") {
            target.title = text_from(title);
        }
        let target = &target;
        new_attr.id = attr.id.clone();
        let alt_text = if self.upper {
            Text::from(stringify(alt).to_uppercase())
        } else {
            stringify(alt)
        };
        let has_alt = new_attr.attributes.iter().any(|(k, _)| k == "alt");
        if !has_alt && !alt.is_empty() && alt_text != self.caption_text(&caption.long)? {
            new_attr
                .attributes
                .insert_at(0, (text_from("alt"), alt_text.clone()));
        }
        if !new_attr.is_empty() && !self.link_attributes() && self.has(Extension::RawHtml) {
            // The alternative text needs an attribute: Pandoc writes the
            // image alone in HTML. The HTML writer uses only the text of
            // the alternative text, and a copy of a deep tree would
            // overflow the stack.
            let mut html_attr = image_attr.clone();
            html_attr
                .attributes
                .retain(|(k, v)| !(k == "alt" && v.is_empty()));
            let image = Inline::image(html_attr, alt_inlines(alt_text, alt), target.clone());
            return Ok(Some(
                self.html_blocks(&[Block::Plain(vec![image])])? + blankline(),
            ));
        }
        let same_as_url = match caption.long.as_slice() {
            [Block::Plain(inlines) | Block::Para(inlines)] => match inlines.as_slice() {
                [Inline::Str(text)] => {
                    if self.upper {
                        text.to_uppercase() == target.url
                    } else {
                        *text == target.url
                    }
                }
                _ => false,
            },
            _ => false,
        };
        let images = self.images;
        let links = self.links;
        let caption_doc = if same_as_url {
            empty()
        } else {
            self.image_label(|w| Ok(w.caption_lines(&caption.long, (false, true))?.doc))?
        };
        let has_nested = self.images != images || self.links != links;
        if self.is_wikilink_image(&new_attr) {
            let text = if same_as_url {
                String::new()
            } else {
                self.caption_text(&caption.long)?
            };
            return Ok(Some(
                self.wikilink_image(&new_attr, &caption_doc, &text, target) + blankline(),
            ));
        }
        Ok(Some(
            self.image_doc(&new_attr, caption_doc, has_nested, target) + blankline(),
        ))
    }
}
