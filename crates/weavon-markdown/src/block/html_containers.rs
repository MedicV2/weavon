use super::*;
use weavon_core::shared::text_from;

/// Makes a line from `rest`, the end of `lines[at]`, that shares its text
/// when it can: a cache keyed by the shared text then knows the line.
fn rest_line(lines: &[Ln], at: usize, rest: &str, n: u32) -> Ln {
    lines
        .get(at)
        .map_or_else(|| Ln::new(rest, n), |line| line.tail(rest, n))
}

struct ElementTag<'t> {
    first: &'t Ln,
    name: &'t str,
    tag: &'t str,
    tag_len: usize,
    tag_lines: usize,
    open_byte: usize,
    joined_lines: usize,
    after_tag: &'t str,
    native_div: bool,
}

impl ElementTag<'_> {
    fn line_len(&self, after: &str) -> usize {
        if self.joined_lines <= 1 {
            after.len()
        } else {
            after.find('\n').unwrap_or(after.len())
        }
    }
}

/// Joins the lines of the tag, past the quoted values and blank lines,
/// as the closer scan reads them (oracle: `<section title="a>`, `b">`
/// is one tag; so is `<section`, ``, `class=a>`).
#[inline(always)]
fn joined_tag_text<'l>(
    lines: &'l [Ln],
    first: &'l Ln,
    open_byte: usize,
) -> (usize, std::borrow::Cow<'l, str>) {
    let joined_lines = match tag_end_in(lines, (0, open_byte)) {
        Ok((line, _)) => line + 1,
        // With no end, the tag can still end at a `>` in a value without
        // quotes, as in `a=b"c>`, but not past the `<` that stopped the
        // search: the join stays short for many incomplete tags.
        Err((open_quote, (stop, _))) => {
            let last = if open_quote { lines.len() } else { stop + 1 };
            lines
                .iter()
                .take(last)
                .position(|l| {
                    crate::step(l.t().len().max(1));
                    l.t().contains('>')
                })
                .map_or(1, |k| k + 1)
        }
    };
    // One line is not copied: a line with many elements reads each one
    // from the shared text.
    let joined: std::borrow::Cow<'_, str> = if joined_lines <= 1 {
        std::borrow::Cow::Borrowed(first.t())
    } else {
        let parts: Vec<&str> = lines
            .get(..joined_lines)
            .unwrap_or(&[])
            .iter()
            .map(|l| l.t())
            .collect();
        let joined = parts.join("\n");
        crate::step(joined.len());
        std::borrow::Cow::Owned(joined)
    };
    (joined_lines, joined)
}

#[inline(always)]
fn element_content(
    lines: &[Ln],
    t: &ElementTag<'_>,
    first_rest: &str,
    close_line: usize,
    close_pos: usize,
) -> (Vec<Ln>, bool) {
    let (tag_lines, native_div) = (t.tag_lines, t.native_div);
    let mut inner: Vec<Ln> = Vec::new();
    let mut closer_own_line = true;
    let first_n = first_n_of(lines, tag_lines);
    let first_line = lines.get(tag_lines).map_or("", |l| l.t());
    let first_rest_start = first_line.len().saturating_sub(first_rest.len());
    if close_line == tag_lines {
        let before = first_line.get(first_rest_start..close_pos).unwrap_or("");
        if !blank(before) {
            inner.push(Ln::new(content_start(before, native_div), first_n));
            closer_own_line = false;
        }
    } else {
        if !blank(first_rest) {
            inner.push(Ln::new(content_start(first_rest, native_div), first_n));
        }
        // Spaces before the closing tag of a native div end its content
        // like text does: the last paragraph is a Plain.
        let spaced_div_closer = |before: &str| native_div && !before.is_empty();
        let before_blank = lines.get(close_line).is_none_or(|l| {
            let before = l.t().get(..close_pos).unwrap_or("");
            blank(before) && !spaced_div_closer(before)
        });
        if !blank(first_rest) || !before_blank {
            inner.extend(
                lines
                    .get(tag_lines + 1..close_line)
                    .unwrap_or(&[])
                    .iter()
                    .cloned(),
            );
        }
        if let Some(line) = lines.get(close_line) {
            let before = line.t().get(..close_pos).unwrap_or("");
            if !blank(before) {
                inner.push(Ln::new(before, line.n));
                closer_own_line = false;
            } else if spaced_div_closer(before) {
                closer_own_line = false;
            }
        }
    }
    (inner, closer_own_line)
}

#[inline(always)]
fn closing_tag_text(
    lines: &[Ln],
    close_line: usize,
    close_pos: usize,
    name_len: usize,
) -> (usize, Option<(Text, &str)>) {
    match html::closing_tag_end_in(lines, (close_line, close_pos), name_len, lines.len()) {
        Some((end_line, end_byte)) => {
            let closer_text = if end_line == close_line {
                text_from(
                    lines
                        .get(close_line)
                        .and_then(|l| l.t().get(close_pos..end_byte))
                        .unwrap_or(""),
                )
            } else {
                let mut text = Text::default();
                for (k, line) in lines.iter().enumerate().take(end_line + 1).skip(close_line) {
                    if k > close_line {
                        text.push('\n');
                    }
                    let t = line.t();
                    let from = if k == close_line { close_pos } else { 0 };
                    let to = if k == end_line { end_byte } else { t.len() };
                    text.push_str(t.get(from..to).unwrap_or(""));
                }
                crate::step(text.len());
                text
            };
            let rest = lines
                .get(end_line)
                .and_then(|l| l.t().get(end_byte..))
                .unwrap_or("");
            (end_line, Some((closer_text, rest)))
        }
        None => {
            let close_text = lines
                .get(close_line)
                .and_then(|l| l.t().get(close_pos..))
                .unwrap_or("");
            (close_line, Some((text_from(close_text), "")))
        }
    }
}

impl Cold<'_> {
    /// Ends the paragraph of `lines` at the byte offset `k` of its text, where
    /// a block tag or raw TeX of a block starts, and reads it and the rest
    /// as blocks.
    pub(super) fn paragraph_before_tag(
        &mut self,
        lines: &[Ln],
        text: &str,
        k: usize,
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        let before = text.get(..k).unwrap_or("");
        let l = before.matches('\n').count();
        let col = k - before.rfind('\n').map_or(0, |p| p + 1);
        let (Some(line), Some(rest)) = (lines.get(l), lines.get(l..)) else {
            return Ok(None);
        };
        // The blocks after the tag read the rest of the line again. A
        // budget keeps the time linear for a long line with many tags.
        let again = line.t().len().saturating_sub(col);
        if again > self.split_budget {
            self.split_budget = 0;
            return Ok(None);
        }
        self.split_budget -= again;
        // The tag line starts at the tag for the HTML block, with no copy of
        // the lines after it.
        let saved = line.skip_to(col);
        let mut blocks = Vec::new();
        let parsed = if text.get(k..).is_some_and(|t| t.starts_with('\\')) {
            self.raw_tex_block(rest, &mut blocks)
        } else {
            self.html_block_at(rest, &mut blocks)
        };
        line.restore(saved);
        let Some(n) = parsed? else {
            return Ok(None);
        };
        out.push(Block::Plain(vec![
            self.placeholder(before.trim_matches(SPACE)),
        ]));
        out.extend(blocks);
        Ok(Some(l + n))
    }

    pub(super) fn html_block(
        &mut self,
        lines: &[Ln],
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        if lines.first().is_none_or(|l| l.indent() > 3) {
            return Ok(None);
        }
        self.html_block_at(lines, out)
    }

    /// Parses an HTML block at the first line, at any indentation.
    pub(super) fn html_block_at(
        &mut self,
        lines: &[Ln],
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        let defer = std::mem::replace(&mut self.rest, RestHandoff::Off) == RestHandoff::Html;
        if !self.ext(Extension::RawHtml) && !self.ext(Extension::NativeDivs) {
            return Ok(None);
        }
        let Some(first) = lines.first() else {
            return Ok(None);
        };
        let s = first.t().trim_start_matches(SPACE);
        if !s.starts_with('<') {
            return Ok(None);
        }
        // A comment or a processing instruction is a block only at the start
        // of the line.
        if first.t().starts_with('<') && starts_comment_or_pi(s) {
            return self.raw_token_block(lines, defer, out);
        }
        self.html_element_block(lines, defer, out)
    }

    /// Tells whether the start tag at the start of `s`, complete on its
    /// line, gives its element Markdown content with `markdown_attribute`.
    fn markdown_content(&self, s: &str) -> bool {
        let Some(tag) = html_tag_len(s).and_then(|n| s.get(..n)) else {
            return false;
        };
        markdown_attribute(tag).unwrap_or(self.markdown_inside)
    }

    /// Parses an HTML element at the first line. A separate function keeps
    /// its large stack frame off the path of a comment.
    #[inline(never)]
    fn html_element_block(
        &mut self,
        lines: &[Ln],
        defer: bool,
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        let Some(first) = lines.first() else {
            return Ok(None);
        };
        let s = first.t().trim_start_matches(SPACE);
        let open_byte = first.t().len() - s.len();
        let (joined_lines, joined) = joined_tag_text(lines, first, open_byte);
        let start = joined.len() - joined.trim_start_matches(' ').len();
        let text = joined.get(start..).unwrap_or("");
        let Some((name, closing)) = html_tag_name(s) else {
            return Ok(None);
        };
        if !weavon_ast::is_name!(name.as_str(), in BLOCK_TAGS) {
            return Ok(None);
        }
        if first.indent() > 0 && !is_mid_line_block_tag_name(s) {
            return Ok(None);
        }
        let Some(tag_len) = html_tag_len(text) else {
            return Ok(None);
        };
        let tag = text.get(..tag_len).unwrap_or("");
        let native_div = name == "div" && !closing && self.ext(Extension::NativeDivs);
        let t = ElementTag {
            first,
            name: name.as_str(),
            tag,
            tag_len,
            tag_lines: tag.matches('\n').count(),
            open_byte,
            joined_lines,
            after_tag: text.get(tag_len..).unwrap_or(""),
            native_div,
        };
        if !self.ext(Extension::RawHtml) && (!native_div || first.indent() > 0) {
            return Ok(None);
        }
        if closing {
            out.push(Block::raw_block(Format::new("html"), text_from(tag)));
            return Ok(Some(self.rest_after(
                lines,
                t.tag_lines,
                t.line_len(t.after_tag),
                true,
                defer,
                out,
            )?));
        }
        let verbatim = weavon_ast::is_name!(name.as_str(), "pre" | "script" | "style" | "textarea");
        // With `markdown_attribute`, the attribute `markdown` with a value
        // other than `0` makes the content Markdown. Without the attribute,
        // the content of an element inside such an element is Markdown.
        let by_attribute = self.ext(Extension::MarkdownAttribute) && !native_div;
        let in_markdown = native_div
            || if by_attribute {
                self.markdown_content(tag)
            } else {
                self.ext(Extension::MarkdownInHtmlBlocks)
            };
        let inside = by_attribute || self.markdown_inside;
        if verbatim || !in_markdown {
            return self.raw_element_block(lines, &t, verbatim, defer, out);
        }
        // Markdown inside the element: find the matching closing tag.
        let first_rest = t.after_tag.get(..t.line_len(t.after_tag)).unwrap_or("");
        // The line after the tag gives the indentation of the content of a
        // raw element. Each block of the content can start after that many
        // spaces, so indented content is not a code block.
        let content_indent = if native_div || !blank(first_rest) {
            0
        } else {
            lines
                .get(t.tag_lines + 1)
                .filter(|line| !line.is_blank())
                .map_or(0, Ln::indent)
        };
        let closer = if !native_div && holds_nothing(t.name, tag) {
            None
        } else {
            let first_line = blank(first_rest).then_some(t.tag_lines + 1);
            let scan = CloserScan::new(self, &name, first_line, content_indent, inside);
            self.html_closer(scan, lines)
        };
        let Some((close_line, close_pos)) = closer else {
            return self.unclosed_element(lines, &t, first_rest, content_indent, inside, out);
        };
        let (mut inner, closer_own_line) =
            element_content(lines, &t, first_rest, close_line, close_pos);
        let (end_line, close) = closing_tag_text(lines, close_line, close_pos, name.len());
        let j = end_line + 1;
        // When the content is a run of whole lines, it is a slice of the
        // lines, so a nested element does not copy the lines again.
        let whole_lines = close_line > t.tag_lines && blank(first_rest) && closer_own_line;
        let saved = std::mem::replace(&mut self.in_list, false);
        let saved_inside = std::mem::replace(&mut self.markdown_inside, inside);
        let saved_cut = std::mem::replace(&mut self.cut_line, lines.get(close_line).map(|l| l.n));
        self.gobble = content_indent;
        let blocks = if whole_lines {
            self.cover_tokens(lines, t.tag_lines);
            let content = lines.get(t.tag_lines + 1..close_line).unwrap_or(&[]);
            self.blocks_open(content, native_div)
        } else {
            if native_div && closer_own_line {
                inner.push(Ln::new("", 0));
            }
            self.blocks(&inner)
        };
        self.in_list = saved;
        self.markdown_inside = saved_inside;
        self.cut_line = saved_cut;
        let blocks = blocks?;
        if native_div {
            let attr = html_attr(tag);
            out.push(Block::div(attr, blocks));
        } else {
            let start = if tag.ends_with("/>") {
                text_from(tag)
            } else {
                render_start_tag(tag)
            };
            out.push(Block::raw_block(Format::new("html"), start));
            out.extend(blocks);
            if let Some((closer, _)) = &close {
                out.push(Block::raw_block(Format::new("html"), closer.clone()));
            }
        }
        if let Some((_, rest)) = close
            && !blank(rest)
        {
            return Ok(Some(self.rest_after(
                lines,
                end_line,
                rest.len(),
                false,
                defer,
                out,
            )?));
        }
        Ok(Some(j))
    }

    #[inline(always)]
    fn raw_element_block(
        &mut self,
        lines: &[Ln],
        t: &ElementTag<'_>,
        verbatim: bool,
        defer: bool,
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        let (tag, tag_lines, open_byte) = (t.tag, t.tag_lines, t.open_byte);
        // With no closing tag, for an element that can be inline, and
        // for a self-closing tag, the raw block is the tag alone
        // (oracle: `<pre/>`, `x`, `</pre>` gives three blocks).
        let inline_element = !verbatim
            && (NON_INTERRUPTING_TAGS.contains(&t.name) || MID_LINE_INLINE_TAGS.contains(&t.name));
        let end = if inline_element || tag.ends_with("/>") {
            None
        } else {
            let body_byte = match tag.rfind('\n') {
                Some(k) => tag.len() - k - 1,
                None => open_byte + t.tag_len,
            };
            let mut raw_ends = std::mem::take(&mut self.cold_state_mut().raw_ends);
            let end = raw_ends.end(lines, (0, open_byte), (tag_lines, body_byte), t.name);
            self.cold_state_mut().raw_ends = raw_ends;
            end
        };
        let Some((end_line, end_byte)) = end else {
            out.push(Block::raw_block(Format::new("html"), text_from(tag)));
            return Ok(Some(self.rest_after(
                lines,
                tag_lines,
                t.line_len(t.after_tag),
                !verbatim,
                defer,
                out,
            )?));
        };
        let mut raw = Text::default();
        for (k, line) in lines.iter().take(end_line + 1).enumerate() {
            let t = line.t();
            if k > 0 {
                raw.push('\n');
            }
            let from = if k == 0 { open_byte } else { 0 };
            let to = if k == end_line { end_byte } else { t.len() };
            raw.push_str(t.get(from..to).unwrap_or(""));
        }
        crate::step(raw.len());
        out.push(Block::raw_block(Format::new("html"), raw));
        let after = lines
            .get(end_line)
            .map_or(0, |l| l.t().len().saturating_sub(end_byte));
        Ok(Some(self.rest_after(
            lines, end_line, after, !verbatim, defer, out,
        )?))
    }

    #[inline(always)]
    fn unclosed_element(
        &mut self,
        lines: &[Ln],
        t: &ElementTag<'_>,
        first_rest: &str,
        content_indent: usize,
        inside: bool,
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        let (first, tag, tag_lines, native_div) = (t.first, t.tag, t.tag_lines, t.native_div);
        // Consecutive opening tags on the first line nest without copies.
        // The columns count the spaces that the content of an element
        // around lost (oracle: `<section>`, `    <div>` reports column 5).
        let shift = match self.gobbled {
            (src, start, _, n) if src == first.src_id() && start == first.text_start() => n,
            _ => 0,
        };
        let mut attrs = vec![(html_attr(tag), shift + first.indent() + 1)];
        // The content of a native div starts with the spaces after its
        // tag; the content of another element starts after them.
        let mut text = content_start(first_rest, native_div);
        while native_div
            && attrs.len() < self.max_depth.saturating_sub(self.depth).max(1)
            && let tag_text = text.trim_start_matches(SPACE)
            && html_tag_name(tag_text).is_some_and(|(n, c)| n == "div" && !c)
            && let Some(len) = html_tag_len(tag_text)
        {
            let column = if tag_lines == 0 {
                shift + first.t().len() - tag_text.len() + 1
            } else {
                1
            };
            attrs.push((html_attr(tag_text.get(..len).unwrap_or("")), column));
            text = tag_text.get(len..).unwrap_or("");
        }
        self.cover_tokens(lines, tag_lines);
        let following = lines.get(tag_lines + 1..).unwrap_or(&[]);
        let saved = std::mem::replace(&mut self.in_list, false);
        let saved_inside = std::mem::replace(&mut self.markdown_inside, inside);
        let extra = attrs.len().saturating_sub(1);
        self.depth += extra;
        // The content ends where the lines end, so a last paragraph is a
        // `Plain` before an outer closing tag (oracle: `<ol>`, `<li>one`,
        // `</ol>`).
        let end_blank = self.end_blank;
        let blocks = if blank(text) {
            if holds_nothing(t.name, tag) {
                // An element with no content: only the next line loses
                // the spaces.
                if let Some(next) = following.first() {
                    next.gobble(content_indent);
                }
            } else {
                self.gobble = content_indent;
            }
            self.blocks_open(following, end_blank)
        } else if let Some(line) = lines.get(tag_lines).filter(|l| l.t().ends_with(text)) {
            // The content starts after the tag on its line: the line
            // starts there while the content is read, so the content is
            // a part of these lines and shares their token index.
            self.cover_tokens(lines, tag_lines.saturating_sub(1));
            let saved = line.skip_to(line.t().len() - text.len());
            let blocks = self.blocks_open(lines.get(tag_lines..).unwrap_or(&[]), end_blank);
            line.restore(saved);
            blocks
        } else {
            let mut inner = vec![rest_line(
                lines,
                tag_lines,
                text,
                first_n_of(lines, tag_lines),
            )];
            inner.extend(following.iter().cloned());
            self.blocks_open(&inner, end_blank)
        };
        self.depth -= extra;
        self.in_list = saved;
        self.markdown_inside = saved_inside;
        let mut blocks = blocks?;
        if native_div {
            let close = self.pos(self.end_line);
            for (attr, column) in attrs.into_iter().rev() {
                let mut open = self.pos(first.n);
                open.column = u32::try_from(column).unwrap_or(1);
                self.warn(LogMessage::UnclosedDiv(open, close.clone()));
                blocks = vec![Block::div(attr, blocks)];
            }
            out.extend(blocks);
        } else {
            out.push(Block::raw_block(Format::new("html"), text_from(tag)));
            out.extend(blocks);
        }
        Ok(Some(lines.len()))
    }

    /// Reads the last `len` bytes of `lines[at]`, the text after an element,
    /// as blocks and returns the number of lines used. With `eat_space`,
    /// leading spaces before the trailing text are skipped (as after comments
    /// and non-verbatim raw tags); otherwise they remain significant for the
    /// next block. With `defer`, the loop of `rest_as_lines` that reads this
    /// element reads the text.
    pub(super) fn rest_after(
        &mut self,
        lines: &[Ln],
        at: usize,
        len: usize,
        eat_space: bool,
        defer: bool,
        out: &mut Vec<Block>,
    ) -> Result<usize> {
        let t = lines.get(at).map_or("", Ln::t);
        let rest = t.get(t.len().saturating_sub(len)..).unwrap_or("");
        if blank(rest) {
            return Ok(at + 1);
        }
        let len = if eat_space {
            rest.trim_start_matches(SPACE).len()
        } else {
            rest.len()
        };
        if defer {
            self.rest = RestHandoff::Deferred { line: at, len };
            return Ok(at + 1);
        }
        self.rest_as_lines(lines, at, len, out)
    }

    /// Reads the last `len` bytes of `lines[at]` and the lines after it as
    /// one block and returns the number of lines used. The line starts
    /// there in place, so the lines are not copied. An element in that
    /// block with more text after it on its line hands the text back to
    /// this loop, so many elements on one line use no recursion.
    fn rest_as_lines(
        &mut self,
        lines: &[Ln],
        mut at: usize,
        mut len: usize,
        out: &mut Vec<Block>,
    ) -> Result<usize> {
        loop {
            let Some(line) = lines.get(at) else {
                return Ok(at + 1);
            };
            let saved = line.skip_to(line.t().len().saturating_sub(len));
            self.rest = RestHandoff::Armed;
            let rest = lines.get(at..).unwrap_or(&[]);
            // The rest of a line inside a container is one more level of
            // recursion, so it counts against the depth limit.
            self.depth += 1;
            self.cover_tokens(lines, at.saturating_sub(1));
            let mut fences = self.fence_memo(rest);
            let used = self.block_at(rest, 0, false, &mut fences, out);
            self.depth -= 1;
            line.restore(saved);
            let handoff = std::mem::replace(&mut self.rest, RestHandoff::Off);
            let used = used?;
            match handoff {
                RestHandoff::Deferred {
                    line,
                    len: rest_len,
                } => {
                    at += line;
                    len = rest_len;
                }
                _ => return Ok(at + used.max(1)),
            }
        }
    }

    /// Reads a comment or a processing instruction at the start of
    /// `lines[0]` as a raw block.
    fn raw_token_block(
        &mut self,
        lines: &[Ln],
        defer: bool,
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        let Some(first) = lines.first().filter(|_| self.ext(Extension::RawHtml)) else {
            return Ok(None);
        };
        let comment = first.t().starts_with("<!--");
        let found = match html_comment_or_pi_len(first.t()) {
            Some(end) => Some((0, end)),
            None => self.raw_end_below(lines, comment),
        };
        let Some((end_line, end)) = found else {
            return Ok(None);
        };
        // A setext underline on the next line makes the line a heading.
        if end_line == 0 && lines.get(1).is_some_and(|l| is_setext_underline(l.t())) {
            return Ok(None);
        }
        let mut raw = Text::default();
        for (k, line) in lines.iter().take(end_line + 1).enumerate() {
            if k > 0 {
                raw.push('\n');
            }
            let t = line.t();
            raw.push_str(if k == end_line {
                t.get(..end).unwrap_or(t)
            } else {
                t
            });
        }
        crate::step(raw.len());
        out.push(Block::raw_block(Format::new("html"), raw));
        let last = lines.get(end_line).map_or(0, |l| l.t().len());
        Ok(Some(self.rest_after(
            lines,
            end_line,
            last.saturating_sub(end),
            true,
            defer,
            out,
        )?))
    }
}

/// Returns the content of an element in `rest`, the text after its tag on
/// its line. A native div keeps the spaces at the start, as the blocks of
/// its content read them (oracle: `<div> # h` holds a paragraph, and
/// `<div>    x` a code block); another element loses them (oracle:
/// `<section>    x` holds a paragraph).
fn content_start(rest: &str, native_div: bool) -> &str {
    if native_div {
        rest
    } else {
        rest.trim_start_matches(SPACE)
    }
}

fn first_n_of(lines: &[Ln], index: usize) -> u32 {
    lines.get(index).map_or(0, |l| l.n)
}
