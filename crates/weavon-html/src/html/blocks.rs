use super::*;

mod divs;
mod lists;

pub(super) use divs::{csl_styles, is_csl_block_class, is_csl_style_class, never_a_section};
use weavon_core::FormatId;

impl Html<'_> {
    /// Writes blocks, one after the other on separate lines. Pandoc joins
    /// blocks with a forced line break and leaves out a block that gives no
    /// HTML, for example an empty paragraph.
    pub(crate) fn blocks(&mut self, blocks: &[Block], depth: usize) -> Result<()> {
        if self.slides.is_some() && blocks.iter().any(slides::is_pause) {
            self.block_content(blocks, depth, "\n", &[])
        } else {
            self.lines(blocks, depth, "\n", &[])
        }
    }

    /// As `blocks`, with `separator` between the blocks and `extra` after
    /// the own attributes of each block.
    pub(super) fn lines(
        &mut self,
        blocks: &[Block],
        depth: usize,
        separator: &str,
        extra: &[(String, String)],
    ) -> Result<()> {
        let mut first = true;
        for (index, block) in blocks.iter().enumerate() {
            if index.is_multiple_of(128) {
                self.check_deadline()?;
            }
            if !self.block_present(block) {
                self.report_skipped_block(block);
                continue;
            }
            if !first {
                if separator == "\n" {
                    self.out.newline();
                } else {
                    self.out.text(separator);
                }
            }
            first = false;
            self.block_with(block, depth, extra.to_vec())?;
            self.flush_after_block(is_section_div(block), &[])?;
        }
        Ok(())
    }

    /// Returns `false` for a block that gives no HTML at all.
    pub(super) fn block_present(&self, block: &Block) -> bool {
        match block {
            Block::Plain(inlines) => self.inlines_present(inlines),
            Block::Para(inlines) => {
                self.inlines_present(inlines)
                    || (inlines.is_empty()
                        && self.options.extensions.contains(Extension::EmptyParagraphs))
            }
            Block::RawBlock(b) => {
                let (format, text) = &**b;
                self.raw_accepted(format) || self.raw_math(format, text)
            }
            Block::Div(b) if self.hide_slide_notes(&b.0) => {
                let (attr, content) = &**b;
                !matches!(div_part(self, attr, content), DivPart::Block)
            }
            _ => true,
        }
    }

    #[inline(never)]
    fn code_block(&mut self, attr: &Attr, code: &str, extra: Attrs) -> Result<()> {
        let literate = self.options.extensions.contains(Extension::LiterateHaskell)
            && attr.has_class("haskell")
            && attr.has_class("literate");
        let code = if literate {
            let mut prefixed = String::new();
            for line in code.split_terminator('\n') {
                prefixed.push_str("> ");
                prefixed.push_str(line);
                prefixed.push('\n');
            }
            Cow::Owned(prefixed)
        } else {
            Cow::Borrowed(code)
        };
        if self.revealjs() && self.options.highlight_method == HighlightMethod::Idiomatic {
            self.revealjs_code_block(attr, &code, &extra);
            return Ok(());
        }
        if self.options.highlight_style.is_some() {
            let mut cb_buf = [0u8; 32];
            let id: &str = if attr.id.is_empty() {
                self.code_blocks += 1;
                let mut n = self.code_blocks;
                let mut digits = [0u8; 20];
                let mut at = digits.len();
                loop {
                    at -= 1;
                    digits[at] = b'0' + (n % 10) as u8;
                    n /= 10;
                    if n == 0 {
                        break;
                    }
                }
                let dlen = digits.len() - at;
                cb_buf[0] = b'c';
                cb_buf[1] = b'b';
                cb_buf[2..2 + dlen].copy_from_slice(&digits[at..]);
                std::str::from_utf8(&cb_buf[..2 + dlen]).unwrap_or_default()
            } else {
                attr.id.as_str()
            };
            let highlight_attr = if literate {
                let mut attr = attr.clone();
                for class in &mut attr.classes {
                    if class == "haskell" {
                        *class = "literatehaskell".into();
                    }
                }
                Cow::Owned(attr)
            } else {
                Cow::Borrowed(attr)
            };
            if self.highlighted_block(&highlight_attr, &code, id, &extra)? {
                return Ok(());
            }
        }
        if extra.is_empty()
            && attr.id.is_empty()
            && attr.attributes.is_empty()
            && attr.classes.len() <= 1
        {
            let class = attr
                .classes
                .first()
                .map(Text::as_str)
                .filter(|c| !c.is_empty());
            let wraps = self.wraps();
            let limit = if wraps {
                usize::try_from(self.options.columns).unwrap_or(72)
            } else {
                usize::MAX
            };
            let mut code_buf = std::mem::take(&mut self.code_buf);
            weavon_html_core::write_plain_code_block_fast(
                &mut self.out,
                &mut code_buf,
                class,
                &code,
                wraps,
                limit,
            );
            self.code_buf = code_buf;
            return Ok(());
        } else {
            let mut attrs = self.attrs(attr);
            attrs.extend(extra);
            self.open("pre", &attrs);
        }
        self.out.text_sized("<code>", 6);
        // Pandoc does not count the code text when it decides a line
        // break in the start tag: the text is a nested part of the layout.
        self.out.open_flush();
        self.out
            .text_parts(&[&escape_attribute_borrowed(&code), "</code></pre>"]);
        self.out.close();
        Ok(())
    }

    pub(super) fn hide_slide_notes(&self, attr: &Attr) -> bool {
        self.slides.is_some() && !self.html5() && attr.has_class("notes")
    }

    pub(super) fn report_skipped_block(&self, block: &Block) {
        match block {
            Block::RawBlock(..) => {
                self.warnings
                    .borrow_mut()
                    .push(LogMessage::BlockNotRendered(weavon_native::show_block(
                        block,
                        self.max_depth,
                    )));
            }
            Block::Plain(inlines) | Block::Para(inlines) => {
                for inline in inlines {
                    if matches!(inline, Inline::RawInline(..)) {
                        self.report_skipped_inline(inline);
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn report_skipped_inline(&self, inline: &Inline) {
        self.warnings
            .borrow_mut()
            .push(LogMessage::InlineNotRendered(weavon_native::show_inline(
                inline,
                self.max_depth,
            )));
    }

    /// Returns `true` when an inline of the list gives HTML.
    fn inlines_present(&self, inlines: &[Inline]) -> bool {
        inlines.iter().any(|inline| {
            !matches!(inline, Inline::RawInline(b)
                if !self.raw_accepted(&b.0) && !self.raw_math(&b.0, &b.1))
        })
    }

    fn block(&mut self, block: &Block, depth: usize) -> Result<()> {
        self.block_with(block, depth, Attrs::new())
    }

    /// Writes a block of a list of blocks. `extra` are attributes after the
    /// own attributes of its outer element; a block without an element drops
    /// them.
    pub(super) fn block_with(&mut self, block: &Block, depth: usize, extra: Attrs) -> Result<()> {
        let depth = self.enter(depth)?;
        self.with_level(!is_section_div(block), |w| {
            w.block_at_level(block, depth, extra)
        })
    }

    pub(super) fn with_level(
        &mut self,
        adds_level: bool,
        write: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let step = usize::from(adds_level);
        self.block_level += step;
        let written = write(self);
        self.block_level -= step;
        written
    }

    pub(super) fn block_at_level(
        &mut self,
        block: &Block,
        depth: usize,
        extra: Attrs,
    ) -> Result<()> {
        match block {
            Block::Plain(inlines) => self.inlines_with(inlines, depth, &extra)?,
            Block::Para(inlines) if self.plain_paragraphs => {
                self.inlines_with(inlines, depth, &extra)?
            }
            Block::Para(inlines) => {
                if extra.is_empty() {
                    self.out.text_sized("<p>", 3);
                    self.inlines(inlines, depth)?;
                    self.out.text_sized("</p>", 4);
                } else {
                    self.inline_element("p", &extra, |w| w.inlines(inlines, depth))?;
                }
            }
            Block::LineBlock(lines) => self.line_block(lines, depth, extra)?,
            Block::CodeBlock(b) => {
                let (attr, code) = &**b;
                self.code_block(attr, code, extra)?
            }
            Block::RawBlock(b) => {
                let (format, text) = &**b;
                if !self.raw(format, text, depth)? {
                    self.report_skipped_block(block);
                }
            }
            Block::BlockQuote(blocks) => {
                if self.slides.is_some()
                    && let [list @ (Block::OrderedList(..) | Block::BulletList(_))] =
                        blocks.as_slice()
                {
                    self.push_incremental(!self.incremental);
                    let result = self.block_at_level(list, depth, extra);
                    self.pop_incremental();
                    return result;
                }
                self.block_element("blockquote", &extra, |w| w.blocks(blocks, depth))?;
            }
            Block::OrderedList(b) => {
                let (list_attrs, items) = &**b;
                self.ordered_list(list_attrs, items, depth, extra)?;
            }
            Block::BulletList(items) => self.bullet_list(items, depth, extra)?,
            Block::DefinitionList(items) => self.definition_list(items, depth, extra)?,
            Block::Header(b) => {
                let (level, attr, inlines) = &**b;
                let number = self.loose_number(attr);
                self.header(*level, attr, extra, number.as_ref(), inlines, depth)?;
            }
            Block::HorizontalRule => self.void("hr", &extra),
            Block::Table(table) => self.table(table, depth, extra)?,
            Block::Figure(b) => {
                let (attr, caption, content) = &**b;
                self.figure(attr, caption, content, depth, extra)?;
            }
            Block::Div(b) => {
                let (attr, content) = &**b;
                self.div(attr, content, depth, false, extra)?
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn line_block(&mut self, lines: &[Vec<Inline>], depth: usize, extra: Attrs) -> Result<()> {
        let mut attrs = vec![("class".to_owned(), "line-block".to_owned())];
        attrs.extend(extra);
        self.inline_element("div", &attrs, |w| {
            for (index, line) in lines.iter().enumerate() {
                if index > 0 {
                    w.out.text("<br />");
                    w.out.cr();
                }
                w.inlines(line, depth)?;
            }
            Ok(())
        })
    }

    fn raw_accepted(&self, format: &Format) -> bool {
        format == FormatId::Html
            || format == FormatId::Html4
            || (self.html5() && format == FormatId::Html5)
            || (self.slides.is_some() && SlideFormat::from_name(format.as_str()).is_some())
            || match self.version {
                Version::Epub2 => format == FormatId::Epub || format == FormatId::Epub2,
                Version::Epub3 => format == FormatId::Epub || format == FormatId::Epub3,
                _ => false,
            }
    }

    /// Returns `true` for raw TeX that the writer shows as display math: a
    /// math environment with a math method that can show it.
    fn raw_math(&self, format: &Format, text: &str) -> bool {
        (format == "tex" || format == FormatId::Latex)
            && !matches!(
                self.options.html_math_method,
                HtmlMathMethod::PlainMath | HtmlMathMethod::GladTex
            )
            && starts_math_environment(text)
    }

    /// Writes raw content that the format accepts, or raw TeX math.
    /// Returns `false` when the writer writes nothing.
    pub(super) fn raw(&mut self, format: &Format, text: &str, depth: usize) -> Result<bool> {
        if self.raw_accepted(format) {
            self.out.text(text);
            Ok(true)
        } else if self.raw_math(format, text) {
            self.math(MathType::DisplayMath, text, depth)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Writes a caption: the inlines of a single plain block, or the blocks.
    pub(crate) fn caption_body(&mut self, caption: &Caption, depth: usize) -> Result<()> {
        match caption.long.as_slice() {
            [Block::Plain(inlines)] => self.inlines(inlines, depth),
            blocks => self.blocks(blocks, depth),
        }
    }

    #[inline(never)]
    fn figure(
        &mut self,
        attr: &Attr,
        caption: &Caption,
        content: &[Block],
        depth: usize,
        extra: Attrs,
    ) -> Result<()> {
        let mut attrs = if self.html5() {
            Attrs::new()
        } else {
            vec![("class".to_owned(), "float".to_owned())]
        };
        attrs.extend(self.attrs(attr));
        attrs.extend(extra);
        let name = if self.html5() { "figure" } else { "div" };
        self.block_element(name, &attrs, |w| {
            w.blocks(content, depth)?;
            if !caption.long.is_empty() {
                w.out.newline();
                if w.html5() {
                    let mut attrs = Attrs::new();
                    if w.caption_repeats_alt(caption, content) {
                        attrs.push(("aria-hidden".into(), "true".into()));
                    }
                    w.inline_element("figcaption", &attrs, |w| w.caption_body(caption, depth))?;
                } else {
                    let attrs = [("class".to_owned(), "figcaption".to_owned())];
                    w.inline_element("div", &attrs, |w| w.caption_body(caption, depth))?;
                }
            }
            Ok(())
        })
    }

    fn caption_repeats_alt(&self, caption: &Caption, content: &[Block]) -> bool {
        let [Block::Plain(inlines)] = content else {
            return false;
        };
        let [Inline::Image(b)] = inlines.as_slice() else {
            return false;
        };
        let (image_attr, alt, _) = &**b;
        let shown_alt = image_attr
            .get("alt")
            .map_or_else(|| stringify(alt), Text::new);
        shown_alt == stringify_blocks(&caption.long)
    }
}

fn is_section_div(block: &Block) -> bool {
    matches!(block, Block::Div(b) if b.0.has_class("section"))
}

/// Returns the smallest heading level in the document, if there is a heading.
/// The walk uses a stack, so it does not recurse.
pub(super) fn min_heading_level(blocks: &[Block]) -> Option<i64> {
    let mut min: Option<i64> = None;
    let mut stack: Vec<&Block> = blocks.iter().collect();
    let mut inline_stack: Vec<&Inline> = Vec::new();
    loop {
        if let Some(inline) = inline_stack.pop() {
            match inline {
                Inline::Note(blocks) => stack.extend(blocks.iter()),
                Inline::Emph(c)
                | Inline::Underline(c)
                | Inline::Strong(c)
                | Inline::Strikeout(c)
                | Inline::Superscript(c)
                | Inline::Subscript(c)
                | Inline::SmallCaps(c)
                | Inline::Quoted(_, c) => push_containers(&mut inline_stack, c.iter()),
                Inline::Cite(b) => {
                    let (_, c) = &**b;
                    push_containers(&mut inline_stack, c.iter())
                }
                Inline::Link(b) | Inline::Image(b) => {
                    let (_, c, _) = &**b;
                    push_containers(&mut inline_stack, c.iter())
                }
                Inline::Span(b) => {
                    let (_, c) = &**b;
                    push_containers(&mut inline_stack, c.iter())
                }
                _ => {}
            }
            continue;
        }
        let Some(block) = stack.pop() else { break };
        match block {
            Block::Header(b) => {
                let (level, _, inlines) = &**b;
                min = Some(min.map_or(*level, |m| m.min(*level)));
                push_containers(&mut inline_stack, inlines.iter());
            }
            Block::Plain(inlines) | Block::Para(inlines) => {
                push_containers(&mut inline_stack, inlines.iter())
            }
            Block::LineBlock(lines) => push_containers(&mut inline_stack, lines.iter().flatten()),
            Block::BlockQuote(blocks) => stack.extend(blocks.iter()),
            Block::Div(b) => {
                let (_, blocks) = &**b;
                stack.extend(blocks.iter())
            }
            Block::BulletList(items) => {
                stack.extend(items.iter().flatten());
            }
            Block::OrderedList(b) => {
                let (_, items) = &**b;
                stack.extend(items.iter().flatten());
            }
            Block::DefinitionList(items) => {
                for (term, definitions) in items {
                    push_containers(&mut inline_stack, term.iter());
                    stack.extend(definitions.iter().flatten());
                }
            }
            Block::Figure(b) => {
                let (_, caption, blocks) = &**b;
                stack.extend(caption.long.iter());
                stack.extend(blocks.iter());
            }
            Block::Table(table) => {
                stack.extend(table.caption.long.iter());
                let rows = table
                    .head
                    .rows
                    .iter()
                    .chain(
                        table
                            .bodies
                            .iter()
                            .flat_map(|b| b.head.iter().chain(b.body.iter())),
                    )
                    .chain(table.foot.rows.iter());
                for row in rows {
                    for cell in &row.cells {
                        stack.extend(cell.content.iter());
                    }
                }
            }
            Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => {}
        }
    }
    min
}

/// Adds the inlines that can hold a note to the stack.
fn push_containers<'a>(stack: &mut Vec<&'a Inline>, inlines: impl IntoIterator<Item = &'a Inline>) {
    stack.extend(inlines.into_iter().filter(|inline| {
        !matches!(
            inline,
            Inline::Str(_)
                | Inline::Space
                | Inline::SoftBreak
                | Inline::LineBreak
                | Inline::Code(..)
                | Inline::Math(..)
                | Inline::RawInline(..)
        )
    }));
}
