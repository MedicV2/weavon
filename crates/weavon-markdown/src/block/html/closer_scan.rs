use super::*;
use weavon_ast::slicing::CellExt as _;

mod steps;

/// An opening tag of an HTML element: the `Ln::src_id` of its line, the
/// position of the tag in that text, and the tag name.
pub(in super::super) type HtmlOpener = (usize, usize, Text);

/// The closing tag of an HTML element: the line distance from the opening
/// tag, the `Ln::src_id` of its line, and its position in that text.
pub(in super::super) type HtmlCloser = (usize, usize, usize);

/// The closing tag search of an HTML element whose content is Markdown.
/// Pandoc finds the closer with the parser of the content, so a tag in a
/// token that holds literal text does not count: a fenced code block, a
/// code span, a math span, an escape, a comment, a CDATA section, a quoted
/// attribute, or an indented code block. An HTML block element in the
/// content holds its lines up to its own closing tag, so a tag of the
/// element in it does not count either: a raw element holds text, and an
/// element with Markdown content holds blocks (oracle: `<div>`,
/// `<section>`, `</div>`, `</section>`, `</div>` gives one div with a raw
/// `<section>` block). A list item or a block quote holds its own lines in
/// the same way (see `Container`).
#[derive(Clone, Copy)]
pub(in super::super) struct CloserScan<'a> {
    pub(in super::super) name: &'a str,
    pub(in super::super) rules: TokenRules,
    /// The index of the first content line when the tag line has no
    /// content after the tag: an indented line there starts a code block.
    pub(in super::super) first_line: Option<usize>,
    /// The spaces that each content line loses before its blocks start.
    content_indent: usize,
    /// With `markdown_attribute`, an element without the attribute in the
    /// content has Markdown content.
    markdown_inside: bool,
    exts: Extensions,
    /// The number of nested elements that the parse can still read: the
    /// open elements of the scan stop there.
    depth_left: usize,
}

/// How a multi-line literal span ends when `CloserScan` resumes on its final
/// line.
#[derive(Clone, Copy)]
enum LiteralEnd {
    /// An inline span (code span, math, inline tag, CDATA) that does not end a
    /// block.
    Inline,
    /// A block tag or raw element; `raw` tells whether a blank rest of line
    /// enables an indented code block on the next line, and `eats_space` tells
    /// whether trailing spaces still allow a following raw comment block
    /// (true for non-verbatim raw tags/elements such as `<hr>` or `<section/>`).
    Tag { raw: bool, eats_space: bool },
    /// A raw HTML comment block: trailing spaces keep comment-run block start.
    Comment,
}

/// An element that is open at a point of a `CloserScan`.
struct Frame {
    /// The line index and the byte position of its opening tag.
    open: Pos,
    name: Text,
    /// The spaces that each content line loses before its blocks start.
    indent: usize,
    /// With `markdown_attribute`, an element without the attribute in the
    /// content has Markdown content.
    markdown_inside: bool,
    /// The end of the list item or the block quote that the element opens
    /// in: the element ends there. `usize::MAX` outside of one.
    until: usize,
    /// The element opens in a block quote, whose lines the scan reads with
    /// their markers: the parse reads other text there.
    quoted: bool,
}

/// What an opening tag of a block element starts in Markdown content.
#[derive(Clone, Copy)]
enum Nested {
    /// An element with Markdown content: a closing tag of the element at
    /// the level of its content ends it.
    Element {
        native_div: bool,
        markdown_inside: bool,
    },
    /// A raw element: its block holds the text up to its closing tag.
    Raw,
    /// A block of the tag alone. `raw` tells that the raw block reader of
    /// Pandoc reads it: an indented line after it starts a code block
    /// (oracle: with `markdown_attribute`, `<hr>` and an indented line give
    /// a code block; without it, they do not).
    Tag { raw: bool },
}

/// A list item or a block quote that starts in the content. Pandoc reads
/// its lines apart, so an element that opens in it ends at its end, and a
/// closing tag of an element around it does not count in it. A closing tag
/// of that element at the start of a line ends the container (oracle:
/// `<div>`, `- <section>`, `</div>` closes the div at line 3; `<div>`,
/// `- a </div>`, `b` leaves it open).
#[derive(Clone, Copy)]
enum Container {
    Quote,
    /// A list item, with the column of its content.
    Item(usize),
}

impl Container {
    /// Returns the container that starts on the line `t`, whose blocks start
    /// after `base` spaces.
    fn at(parser: &Parser, t: &str, base: usize) -> Option<Self> {
        let s = dedent(t, base);
        if indent(s) > 3 || blank(s) {
            return None;
        }
        if s.trim_start_matches(SPACE).starts_with('>') {
            return Some(Container::Quote);
        }
        if is_hrule(s) {
            return None;
        }
        parser.marker(s, None).map(|m| Container::Item(m.content))
    }

    /// Returns the index of the first line after the container that starts
    /// at `lines[from]` inside the element `enclosing`.
    fn end(self, parser: &Parser, lines: &[Ln], from: usize, enclosing: &str) -> usize {
        let mut end = from + 1;
        let mut after_blank = false;
        while let Some(line) = lines.get(end) {
            crate::step(1);
            let t = line.t();
            if matches!(tag_of(enclosing, t), Some(Tag::Close)) {
                break;
            }
            match self {
                Container::Quote if line.is_blank() => break,
                Container::Quote => {}
                Container::Item(_) if line.is_blank() => after_blank = true,
                Container::Item(content) if line.indent() >= content => after_blank = false,
                Container::Item(_)
                    if after_blank
                        || (line.indent() <= 3
                            && !is_hrule(t)
                            && parser.marker(t, None).is_some()) =>
                {
                    break;
                }
                Container::Item(_) => {}
            }
            end += 1;
        }
        end
    }
}

/// A token that continues on a later line: its end, whether a block ends
/// there, and whether that block is a raw block.
type Literal = (Pos, LiteralEnd);

impl Frame {
    fn answer_is_memoizable(&self, last_indented: usize) -> bool {
        !self.quoted && (self.open.0 == 0 || last_indented <= self.open.0)
    }
}

#[derive(Default)]
struct RunState {
    stack: Vec<Frame>,
    fence: Option<(char, usize)>,
    literal_until: Option<Literal>,
    code_may_start: bool,
    last_indented: usize,
    block_start: bool,
    container: Option<usize>,
    /// The container is a block quote. The parse reads its lines without
    /// the markers, so the answers of the scan there do not go into the
    /// memos of the parse (oracle: with `markdown_attribute`, `<div>`,
    /// `> <section>`, `> <p`, `> title="</section>">` holds the closer in
    /// the value).
    quoted: bool,
    quote_ends: RawEnds,
    cdata: Option<CdataSearch>,
    no_close_gt: Option<GtMiss>,
    byte_index: usize,
    only_tags_before: bool,
    block_can_start: bool,
    comment_run: bool,
    tag_ended: bool,
    code_after: bool,
    bare_open: bool,
    container_lead: Option<usize>,
}

struct CdataSearch {
    from: Pos,
    enclosing: Text,
    answer: std::result::Result<Pos, usize>,
}

#[derive(Clone, Copy)]
struct ScanLine<'l> {
    lines: &'l [Ln],
    index_offset: usize,
    j: usize,
    t: &'l str,
    starts_block: bool,
    indent: usize,
    container_end: usize,
}

#[derive(Clone, Copy)]
struct ByteAt {
    b: u8,
    only_tags_before: bool,
    block_can_start: bool,
    after_comment: bool,
    prev_after_tag: bool,
}

enum Step {
    Next,
    Break,
    Found(Pos),
}

impl<'a> CloserScan<'a> {
    /// `markdown_inside` applies to the content of the element.
    pub(crate) fn new(
        parser: &Parser,
        name: &'a str,
        first_line: Option<usize>,
        content_indent: usize,
        markdown_inside: bool,
    ) -> Self {
        CloserScan {
            name,
            rules: parser.token_rules(true),
            first_line,
            content_indent,
            markdown_inside,
            exts: parser.exts,
            depth_left: parser.max_depth.saturating_sub(parser.depth).max(1),
        }
    }

    fn ext(self, extension: Extension) -> bool {
        self.exts.contains(extension)
    }

    fn interrupting(self) -> bool {
        self.ext(Extension::MarkdownInHtmlBlocks) || self.ext(Extension::MarkdownAttribute)
    }

    /// Without `markdown_in_html_blocks`, a tag of a native div counts only
    /// at the start of a line: a closing tag there ends a paragraph, and an
    /// opening tag starts a nested div only where a block can start.
    fn line_start_tags(self, name: &str) -> bool {
        name == "div"
            && self.ext(Extension::NativeDivs)
            && !self.ext(Extension::MarkdownInHtmlBlocks)
    }

    /// Without `raw_html`, a tag of a native div counts only at the first
    /// column of a line: elsewhere it is text.
    fn column_one_tags(self, name: &str) -> bool {
        name == "div" && self.ext(Extension::NativeDivs) && !self.ext(Extension::RawHtml)
    }

    /// Tells what the opening tag `tag` of the element `name` starts in the
    /// content of an element, as `Parser::html_element_block` reads it.
    fn nested(self, name: &str, tag: &str, markdown_inside: bool) -> Option<Nested> {
        if !weavon_ast::is_name!(name, in BLOCK_TAGS) {
            return None;
        }
        if name == "div" && self.ext(Extension::NativeDivs) {
            return Some(Nested::Element {
                native_div: true,
                markdown_inside,
            });
        }
        if !self.ext(Extension::RawHtml) {
            return None;
        }
        let verbatim = is_verbatim(name);
        let by_attribute = self.ext(Extension::MarkdownAttribute);
        let in_markdown = if by_attribute {
            markdown_attribute(tag).unwrap_or(markdown_inside)
        } else {
            self.ext(Extension::MarkdownInHtmlBlocks)
        };
        Some(if verbatim || !in_markdown {
            // A self-closing tag holds nothing (oracle: `<section/>`, `x`,
            // `</section>` gives three blocks), but a raw `<hr>` reads up to
            // a `</hr>`.
            if tag.ends_with("/>")
                || !verbatim
                    && (NON_INTERRUPTING_TAGS.contains(&name)
                        || MID_LINE_INLINE_TAGS.contains(&name))
            {
                Nested::Tag { raw: true }
            } else {
                Nested::Raw
            }
        } else if holds_nothing(name, tag) {
            Nested::Tag { raw: false }
        } else {
            Nested::Element {
                native_div: false,
                markdown_inside: by_attribute || markdown_inside,
            }
        })
    }

    /// Returns the closer of the element that opens in `lines[0]`, as the
    /// line index and the byte position in its text. `found` gets the
    /// position of each opening tag of the element, its closer or `None`,
    /// and the number of lines from the tag for which a `None` holds. It
    /// gets nothing for an element before an indented line. `tokens` is the
    /// token index of `lines`, and `raw_ends` the memo of raw elements.
    pub(in super::super) fn run(
        self,
        parser: &Parser,
        lines: &[Ln],
        tokens: &mut Tokens,
        raw_ends: &mut RawEnds,
        mut found: impl FnMut(Pos, Option<Pos>, usize),
    ) -> Option<Pos> {
        let fences_rc = Rc::clone(tokens.ensure_fences());
        let index_rc = Rc::clone(tokens.ensure_index());
        let mut no_fence_closer = fences_rc.write_ref();
        let mut index = index_rc.write_ref();
        let off = tokens.offset;
        let mut st = RunState {
            block_start: true,
            ..RunState::default()
        };
        for (j, line) in lines.iter().enumerate() {
            let t = line.t();
            // The loop over the bytes below counts its own steps.
            crate::step(1);
            st.byte_index = 0;
            let starts_block = std::mem::replace(&mut st.block_start, line.is_blank());
            // The elements of a container end with it.
            let container_ended = st.container.is_some_and(|end| end <= j);
            if container_ended {
                st.container = None;
                self.close_ended_frames(&mut st, j, &mut found);
            }
            if j > 0 && line.indent() >= 4 {
                st.last_indented = j;
            }
            let indent = st.stack.last().map_or(self.content_indent, |f| f.indent);
            let code_line = (st.code_may_start || self.first_line == Some(j))
                && !line.is_blank()
                && line.indent() >= 4 + indent;
            st.code_may_start = j > 0 && (line.is_blank() || code_line);
            st.bare_open = false;
            st.code_after = false;
            if code_line && st.fence.is_none() && st.literal_until.is_none() {
                continue;
            }
            st.block_can_start = starts_block || j == 0;
            st.comment_run = false;
            st.tag_ended = false;
            if let Some(((end_line, end_byte), end_kind)) = st.literal_until {
                if j < end_line {
                    continue;
                }
                st.literal_line(t, end_byte, end_kind);
            } else if let Some((c, n)) = st.fence {
                if closes_fence(t, c, n) {
                    st.fence = None;
                    st.block_start = true;
                }
                continue;
            } else if j > 0
                && let Some((c, n, _, _)) = fence_open(container_content(t))
                && fence_closer_below(lines, off, j, (c, n), &mut no_fence_closer)
            {
                st.fence = Some((c, n));
                continue;
            }
            st.container_lead = None;
            if st.container.is_none()
                && st.byte_index == 0
                && j > 0
                && (starts_block || container_ended)
                && let Some(kind) = Container::at(parser, t, indent)
            {
                let enclosing = st.stack.last().map_or(self.name, |f| f.name.as_str());
                st.container = Some(kind.end(parser, lines, j, enclosing));
                st.quoted = matches!(kind, Container::Quote);
                st.container_lead = Some(t.len() - container_content(t).len());
            }
            let scan_line = ScanLine {
                lines,
                index_offset: off,
                j,
                t,
                starts_block,
                indent,
                container_end: st.container.unwrap_or(usize::MAX),
            };
            let bytes = t.as_bytes();
            st.only_tags_before = st.byte_index == 0;
            while let Some(&b) = bytes.get(st.byte_index) {
                crate::step(1);
                if st.container_lead == Some(st.byte_index) {
                    st.block_can_start = true;
                }
                let only_tags_before =
                    std::mem::replace(&mut st.only_tags_before, st.stack.is_empty() && b == b' ');
                let block_can_start = st.block_can_start;
                let prev_after_tag = std::mem::take(&mut st.tag_ended);
                let mut after_comment = st.comment_run;
                if b != b' ' {
                    st.block_can_start = false;
                    after_comment = std::mem::take(&mut st.comment_run);
                }
                let at = ByteAt {
                    b,
                    only_tags_before,
                    block_can_start,
                    after_comment,
                    prev_after_tag,
                };
                match self.byte_at(&mut st, &scan_line, at, &mut index, raw_ends, &mut found) {
                    Step::Next => {}
                    Step::Break => break,
                    Step::Found(closer) => return Some(closer),
                }
            }
            if st.stack.is_empty() {
                return None;
            }
            st.code_may_start |= st.bare_open || st.code_after;
        }
        for frame in st.stack {
            if frame.name == self.name && frame.answer_is_memoizable(st.last_indented) {
                found(frame.open, None, lines.len() - frame.open.0);
            }
        }
        None
    }

    /// Tells whether `s` starts with an opening or a closing tag of the
    /// element.
    fn tag_at(self, s: &str) -> Option<Tag> {
        tag_of(self.name, s)
    }
}

/// Returns the line and byte position right after the `>` that ends the
/// closing tag of a name of `len` bytes starting at `from`, within
/// `lines[..limit]`. Returns `None` if no `>` follows.
impl ScanLine<'_> {
    fn view(&self) -> View<'_> {
        View {
            lines: self.lines,
            at: self.index_offset,
        }
    }

    fn local(&self, (line, byte): Pos) -> Pos {
        (line - self.index_offset, byte)
    }
}

impl ByteAt {
    fn block_place(self, st: &RunState, line: &ScanLine<'_>) -> bool {
        self.block_can_start
            && (st.byte_index <= line.indent
                || st.container_lead == Some(st.byte_index)
                || self.after_comment
                || self.prev_after_tag)
    }
}

impl RunState {
    fn in_quote(&self) -> bool {
        self.quoted && self.container.is_some()
    }

    fn raw_ends<'r>(&'r mut self, raw_ends: &'r mut RawEnds) -> &'r mut RawEnds {
        if self.in_quote() {
            &mut self.quote_ends
        } else {
            raw_ends
        }
    }

    #[inline(always)]
    fn literal_line(&mut self, t: &str, end_byte: usize, end_kind: LiteralEnd) {
        self.literal_until = None;
        self.byte_index = end_byte;
        match end_kind {
            LiteralEnd::Inline => {
                self.block_can_start = false;
            }
            LiteralEnd::Tag { raw, eats_space } => {
                let tail = t.get(end_byte..).unwrap_or("");
                if !eats_space && !blank(tail) && super::super::indent(tail) >= 4 {
                    self.code_after = true;
                    self.byte_index = t.len();
                } else {
                    self.block_can_start = true;
                    self.comment_run = eats_space;
                    self.tag_ended = !eats_space;
                    if blank(tail) {
                        self.block_start = true;
                        self.code_after = raw;
                    }
                }
            }
            LiteralEnd::Comment => {
                self.block_can_start = true;
                self.comment_run = true;
                if t.get(end_byte..).is_some_and(blank) {
                    self.block_start = true;
                    self.code_after = true;
                }
            }
        }
    }

    #[inline(always)]
    fn after_tag(&mut self, t: &str, end: Pos) {
        self.byte_index = end.1;
        self.block_start = t.get(end.1..).is_some_and(blank);
        self.block_can_start = true;
        self.tag_ended = true;
    }

    #[inline(always)]
    fn block_tag_end(
        &mut self,
        line: &ScanLine<'_>,
        end: Pos,
        raw: bool,
        eats_space: bool,
    ) -> Step {
        if end.0 > line.j {
            self.literal_until = Some((end, LiteralEnd::Tag { raw, eats_space }));
            return Step::Break;
        }
        let tail = line.t.get(end.1..).unwrap_or("");
        if !eats_space && !blank(tail) && super::super::indent(tail) >= 4 {
            self.code_after = true;
            return Step::Break;
        }
        self.code_after = raw && blank(tail);
        self.after_tag(line.t, end);
        if eats_space {
            self.comment_run = true;
        }
        Step::Next
    }

    #[inline(always)]
    fn nested_close_tag_at(&mut self, line: &ScanLine<'_>, rest: &str) -> Option<Step> {
        let top = self.stack.last()?;
        if !matches!(tag_of(top.name.as_str(), rest), Some(Tag::Close)) {
            return None;
        }
        let end = closing_tag_end_cached(
            line.lines,
            (line.j, self.byte_index),
            top.name.len(),
            line.container_end,
            &mut self.no_close_gt,
        )?;
        self.stack.pop();
        Some(self.block_tag_end(line, end, true, false))
    }
}

#[inline(always)]
fn fence_closer_below(
    lines: &[Ln],
    off: usize,
    j: usize,
    (c, n): (char, usize),
    no_fence_closer: &mut weavon_markdown_core::block::lines::FenceFailures,
) -> bool {
    let end = off + lines.len();
    let closer_below = |count: bool| {
        lines.get(j + 1..).is_some_and(|rest| {
            rest.iter().any(|l| {
                if count {
                    crate::step(1);
                }
                closes_fence(l.t(), c, n)
            })
        })
    };
    let known = no_fence_closer.covers(FenceSearch::Closer, c, off + j, n, end);
    #[cfg(test)]
    if known {
        crate::check_cache(&false, || closer_below(false));
    }
    if !known {
        if closer_below(true) {
            return true;
        }
        no_fence_closer.record(FenceSearch::Closer, c, off + j, n, end);
    }
    false
}
