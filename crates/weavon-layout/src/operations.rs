use std::borrow::Cow;

use weavon_layout_core::Stop;

use super::{
    BlockLine, Color, Doc, Line, Node, NodeText, Shell, Stream, StyleReq, item_count, rebuild,
    render, steps, str_length,
};

pub(super) fn to_isize(n: usize) -> isize {
    isize::try_from(n).unwrap_or(isize::MAX)
}

fn to_usize(n: isize) -> usize {
    usize::try_from(n).unwrap_or(0)
}

impl Stream {
    /// Starts a layout at a line width. A width of `None` disables line
    /// wrapping.
    pub fn new(width: Option<usize>) -> Stream {
        Stream {
            layout: render::Stream::new(width.map(to_isize), None, None),
            empty: true,
        }
    }

    /// Starts a layout that stops after `max_bytes` bytes of output.
    pub fn limited(width: Option<usize>, max_bytes: usize) -> Stream {
        Stream {
            layout: render::Stream::new(width.map(to_isize), Some(max_bytes), None),
            empty: true,
        }
    }

    /// Makes [`Stream::finish`] remove the trailing spaces, line breaks and
    /// blank lines of the text, as [`chomp`] does for a document.
    #[must_use]
    pub fn chomped(mut self) -> Stream {
        self.layout.chomp_end();
        self
    }

    /// Makes the layout stop at `deadline`, as the byte limit stops it.
    #[must_use]
    pub fn until(self, deadline: Option<std::time::Instant>) -> Stream {
        self.with_stop(deadline.map(Stop::at))
    }

    /// Sets the stop of the layout, in place of an earlier stop or deadline.
    /// When `stop` ends the layout, the result is as when the layout passes
    /// the byte limit.
    #[must_use]
    pub fn with_stop(mut self, stop: Option<Stop>) -> Stream {
        self.layout.set_stop(stop);
        self
    }

    /// Lays out the parts that wait and returns the text. The text is empty
    /// when the layout passed the byte limit or a stop ended it.
    pub fn finish(self) -> String {
        self.finish_limited().unwrap_or_default()
    }

    /// Lays out the parts that wait and returns the text, or `None` when
    /// the text is longer than the limit of [`Stream::limited`] or a stop
    /// ended the layout.
    pub fn finish_limited(self) -> Option<String> {
        Some(
            self.layout
                .finish()?
                .into_iter()
                .map(|attr| attr.text)
                .collect(),
        )
    }
}

impl Doc {
    /// Returns `true` when the document is the empty document.
    ///
    /// A document that renders as empty text can still be non-empty, for
    /// example `cr()`.
    pub fn is_empty(&self) -> bool {
        matches!(self.0, Node::Empty)
    }

    /// Renders the document as plain text. A width of `None` disables line
    /// wrapping.
    pub fn render(&self, width: Option<usize>) -> String {
        render::render_plain(self, width.map(to_isize))
    }

    /// Renders plain text without line wrapping, up to `max_bytes` bytes.
    pub fn render_limited(&self, max_bytes: usize) -> Option<String> {
        self.render_limited_width(None, max_bytes)
    }

    /// Renders plain text, up to `max_bytes` bytes, with optional line wrapping.
    pub fn render_limited_width(&self, width: Option<usize>, max_bytes: usize) -> Option<String> {
        self.render_limited_until(width, max_bytes, None)
    }

    /// Renders plain text within a byte limit and an optional deadline.
    pub fn render_limited_until(
        &self,
        width: Option<usize>,
        max_bytes: usize,
        deadline: Option<std::time::Instant>,
    ) -> Option<String> {
        self.render_limited_with_stop(width, max_bytes, deadline.map(Stop::at))
    }

    /// Renders plain text within a byte limit, and stops when `stop` ends
    /// the layout.
    pub fn render_limited_with_stop(
        &self,
        width: Option<usize>,
        max_bytes: usize,
        stop: Option<Stop>,
    ) -> Option<String> {
        render::render_plain_limited(self, width.map(to_isize), max_bytes, stop)
    }

    /// Renders text with ANSI styles and links, up to `max_bytes` bytes.
    pub fn render_ansi_limited(&self, width: Option<usize>, max_bytes: usize) -> Option<String> {
        self.render_ansi_limited_until(width, max_bytes, None)
    }

    /// Renders ANSI text within a byte limit and an optional deadline.
    pub fn render_ansi_limited_until(
        &self,
        width: Option<usize>,
        max_bytes: usize,
        deadline: Option<std::time::Instant>,
    ) -> Option<String> {
        self.render_ansi_limited_with_stop(width, max_bytes, deadline.map(Stop::at))
    }

    /// Renders ANSI text within a byte limit, and stops when `stop` ends the
    /// layout.
    pub fn render_ansi_limited_with_stop(
        &self,
        width: Option<usize>,
        max_bytes: usize,
        stop: Option<Stop>,
    ) -> Option<String> {
        render::render_ansi_limited(self, width.map(to_isize), max_bytes, stop)
    }

    /// Estimates the bytes needed to keep this document in memory.
    pub fn estimated_size(&self) -> usize {
        let mut total = 0usize;
        let mut pending = vec![self];
        while let Some(doc) = pending.pop() {
            total = total.saturating_add(std::mem::size_of::<Self>());
            let bytes = match &doc.0 {
                Node::Text(_, text) => text.heap_bytes(),
                Node::VFill(_, text) | Node::AfterBreak(text) => text.capacity(),
                Node::Prefixed(text, child) | Node::Linked(text, child) => {
                    pending.push(child);
                    text.capacity()
                }
                Node::BeforeNonBlank(_, child) | Node::Flush(_, child) | Node::Styled(_, child) => {
                    pending.push(child);
                    0
                }
                Node::Concat(children, _) => {
                    pending.extend(children);
                    0
                }
                Node::Block(_, lines) => lines
                    .iter()
                    .flat_map(|line| &line.line)
                    .fold(0usize, |bytes, attr| {
                        bytes
                            .saturating_add(std::mem::size_of::<render::Attr>())
                            .saturating_add(attr.text.capacity())
                            .saturating_add(attr.link.as_ref().map_or(0, String::capacity))
                    })
                    .saturating_add(lines.len().saturating_mul(std::mem::size_of::<BlockLine>())),
                _ => 0,
            };
            total = total.saturating_add(bytes);
        }
        total
    }

    /// Renders the document with ANSI escape sequences for styles and OSC 8
    /// sequences for links. A width of `None` disables line wrapping.
    pub fn render_ansi(&self, width: Option<usize>) -> String {
        render::render_ansi(self, width.map(to_isize))
    }

    /// Returns the width of the widest line of the document when it is not
    /// wrapped.
    pub fn offset(&self) -> usize {
        let (longest, current) = get_offset(&|_| false, (0, 0), self);
        to_usize(longest.max(current))
    }

    /// Returns the minimal width of the document when it is wrapped at each
    /// breakable space.
    pub fn min_offset(&self) -> usize {
        let (longest, current) = get_offset(&|c| c > 0, (0, 0), self);
        to_usize(longest.max(current))
    }

    /// Returns the column after the last character of the document when
    /// the document starts at column `column` and is not wrapped. It is the
    /// column of [`Doc::update_column_signed`], or 0 when that is negative.
    pub fn update_column(&self, column: usize) -> usize {
        to_usize(self.update_column_signed(to_isize(column)))
    }

    /// Like [`Doc::update_column`] with signed columns. The column wraps
    /// as a Haskell `Int` does, so it can be negative, as in Pandoc.
    ///
    /// ```
    /// use weavon_layout::literal;
    ///
    /// assert_eq!(literal("abc").update_column_signed(-10), -7);
    /// assert_eq!(literal("a").update_column_signed(isize::MAX), isize::MIN);
    /// ```
    pub fn update_column_signed(&self, column: isize) -> isize {
        get_offset(&|_| false, (0, column), self).1
    }

    /// Returns the number of lines of the document rendered without
    /// wrapping.
    pub fn height(&self) -> usize {
        self.render(None).matches('\n').count() + 1
    }

    /// Applies `f` to the text of each text, fill and block line, as the
    /// `Functor` instance of `doclayout` does. Each stored width stays the
    /// same, so the layout uses the widths of the old text. Prefixes,
    /// after-break text and link targets do not change. `f` must map the
    /// empty string to the empty string. Pandoc changes the case of each
    /// character on its own, so a caller who wants the Pandoc result must
    /// map each character on its own and not use `str::to_lowercase`.
    ///
    /// ```
    /// use weavon_layout::{literal, space};
    ///
    /// let doc = literal("ab") + space() + literal("cd");
    /// assert_eq!(doc.map_text(&|s| s.to_uppercase()).render(None), "AB CD");
    /// ```
    #[must_use]
    pub fn map_text(&self, f: &dyn Fn(&str) -> String) -> Doc {
        rebuild(self, &|node| match node {
            Node::Text(width, text) => Node::Text(*width, NodeText::Owned(f(text.as_str()))),
            Node::VFill(width, text) => Node::VFill(*width, f(text)),
            Node::Block(width, lines) => Node::Block(
                *width,
                lines
                    .iter()
                    .map(|line| BlockLine {
                        spaces: line.spaces,
                        line: line
                            .line
                            .iter()
                            .map(|attr| render::Attr {
                                text: f(&attr.text),
                                ..attr.clone()
                            })
                            .collect(),
                    })
                    .collect(),
            ),
            other => other.clone(),
        })
    }
}

/// Computes `(longest line, current column)`. Each stack entry has the
/// width of its prefix, to which the column returns after a line break, and
/// the number of its concatenation chain.
fn get_offset(
    break_when: &dyn Fn(isize) -> bool,
    start: (isize, isize),
    doc: &Doc,
) -> (isize, isize) {
    let (mut longest, mut column) = start;
    let mut chains = 0;
    let mut stack = vec![(doc, 0, chains)];
    while let Some((d, prefix, chain)) = stack.pop() {
        steps::count(1);
        match &d.0 {
            Node::Text(n, _) | Node::Block(n, _) | Node::VFill(n, _) => {
                column = column.wrapping_add(*n);
            }
            Node::Empty => {}
            Node::Styled(_, inner) | Node::Linked(_, inner) => {
                chains += 1;
                stack.push((inner, prefix, chains));
            }
            Node::CarriageReturn | Node::NewLine | Node::BlankLines(_) => {
                longest = longest.max(column);
                column = prefix;
            }
            Node::Prefixed(text, inner) => {
                let inner_prefix = prefix.wrapping_add(str_length(text));
                if column <= prefix {
                    column = inner_prefix;
                }
                chains += 1;
                stack.push((inner, inner_prefix, chains));
            }
            Node::BeforeNonBlank(_, inner) => {
                let followed = stack
                    .last()
                    .is_some_and(|&(next, _, c)| c == chain && is_non_blank(next));
                if followed {
                    stack.push((inner, prefix, chain));
                }
            }
            Node::Flush(_, inner) => {
                chains += 1;
                stack.push((inner, 0, chains));
            }
            Node::BreakingSpace => {
                if break_when(column) {
                    longest = longest.max(column);
                    column = prefix;
                } else {
                    column = column.wrapping_add(1);
                }
            }
            Node::AfterBreak(text) => {
                if column == prefix {
                    column = column.wrapping_add(str_length(text));
                }
            }
            Node::Concat(items, _) => stack.extend(items.iter().rev().map(|i| (i, prefix, chain))),
        }
    }
    (longest, column)
}

/// Tells whether the first item of `doc` is text, through `flush` and
/// `before_non_blank` wrappers. The nodes keep the answer, so this is
/// constant work.
pub(super) fn is_non_blank(doc: &Doc) -> bool {
    match &doc.0 {
        Node::Text(..) => true,
        Node::BeforeNonBlank(non_blank, _) | Node::Flush(non_blank, _) => *non_blank,
        Node::Concat(_, summary) => summary.non_blank,
        _ => false,
    }
}

/// The empty document.
pub fn empty() -> Doc {
    Doc::default()
}

/// Makes a document from static text. See [`Doc::literal_static`].
pub fn literal_static(text: &'static str) -> Doc {
    Doc::literal_static(text)
}

/// Makes a document from literal text. See [`Doc::literal`].
pub fn literal<'a>(text: impl Into<Cow<'a, str>>) -> Doc {
    Doc::literal(text)
}

/// Makes a document from literal text. This is the same as [`literal`].
pub fn text<'a>(text: impl Into<Cow<'a, str>>) -> Doc {
    Doc::literal(text)
}

/// Makes a document from one character.
pub fn char(c: char) -> Doc {
    Doc::literal(c.to_string())
}

/// A breakable space. It renders as a space or as a line break, as the
/// line width requires. Spaces at the start or the end of a line go away.
pub fn space() -> Doc {
    Doc(Node::BreakingSpace)
}

/// A line break that has no effect at the start of a line.
pub fn cr() -> Doc {
    Doc(Node::CarriageReturn)
}

/// A blank line, unless there is a blank line already.
pub fn blankline() -> Doc {
    Doc(Node::BlankLines(1))
}

/// `n` blank lines, unless there are `n` blank lines already.
/// `blanklines(m) + blanklines(n)` has the effect of `blanklines(max(m, n))`.
pub fn blanklines(n: usize) -> Doc {
    Doc(Node::BlankLines(n))
}

/// Concatenates documents horizontally.
pub fn hcat(docs: impl IntoIterator<Item = Doc>) -> Doc {
    let mut out = Doc::default();
    for doc in docs {
        out += doc;
    }
    out
}

fn join_with(docs: impl IntoIterator<Item = Doc>, separator: fn() -> Doc) -> Doc {
    let mut out = Doc::default();
    for doc in docs.into_iter().filter(|d| !d.is_empty()) {
        if !out.is_empty() {
            out += separator();
        }
        out += doc;
    }
    out
}

/// Concatenates documents with a breakable space between each pair.
/// Empty documents are skipped.
pub fn hsep(docs: impl IntoIterator<Item = Doc>) -> Doc {
    join_with(docs, space)
}

/// Puts documents above each other. Empty documents are skipped.
pub fn vcat(docs: impl IntoIterator<Item = Doc>) -> Doc {
    join_with(docs, cr)
}

/// Puts documents above each other with a blank line between each pair.
/// Empty documents are skipped.
pub fn vsep(docs: impl IntoIterator<Item = Doc>) -> Doc {
    join_with(docs, blankline)
}

/// Uses `prefix` as a prefix for each line of `doc`. The first line gets
/// the prefix only when `doc` starts at the start of a line. A prefix at
/// the start of an empty line loses its trailing spaces.
pub fn prefixed(prefix: &str, doc: Doc) -> Doc {
    if doc.is_empty() {
        doc
    } else {
        Doc(Node::Prefixed(prefix.to_owned(), Box::new(doc)))
    }
}

/// Lays `doc` out against the left margin, without the current prefix.
pub fn flush(doc: Doc) -> Doc {
    if doc.is_empty() {
        doc
    } else {
        Shell::Flush.wrap(doc)
    }
}

/// Indents `doc` by `indent` spaces.
pub fn nest(indent: usize, doc: Doc) -> Doc {
    if doc.is_empty() {
        return doc;
    }
    Doc(Node::Prefixed(" ".repeat(indent), Box::new(doc)))
}

/// A hanging indent: `start`, then `doc` with an indent of `indent` spaces
/// on each line but the first.
pub fn hang(indent: usize, start: Doc, doc: Doc) -> Doc {
    start + nest(indent, doc)
}

/// Includes `doc` only when the content that follows it is not blank.
pub fn before_non_blank(doc: Doc) -> Doc {
    Shell::BeforeNonBlank.wrap(doc)
}

/// Makes each breakable space in `doc` a normal space.
pub fn nowrap(doc: Doc) -> Doc {
    rebuild(&doc, &|node| match node {
        Node::BreakingSpace => Node::Text(1, NodeText::Static(" ")),
        other => other.clone(),
    })
}

/// Text that is rendered only at the start of a line, for example to
/// escape a `.` at the start of a line in roff.
pub fn after_break(text: &str) -> Doc {
    Doc(Node::AfterBreak(text.to_owned()))
}

/// Takes the right edge of `doc` apart: returns its last item and pushes
/// the documents before it on `before`, the nearest one last. The cost is
/// the depth of that edge.
fn split_last(mut doc: Doc, before: &mut Vec<Doc>) -> Doc {
    loop {
        steps::count(1);
        match doc.into_node() {
            Node::Concat(mut items, mut summary) => {
                let last = items.pop().unwrap_or_default();
                summary.items -= item_count(&last);
                before.push(match <[Doc; 1]>::try_from(items) {
                    Ok([single]) => single,
                    Err(items) => Doc(Node::Concat(items, summary)),
                });
                doc = last;
            }
            node => return Doc(node),
        }
    }
}

/// The mirror of [`split_last`] for the left edge. It pushes the items
/// after the first one by one, as `nestle` of `main` did, so the cost is
/// the number of items on that edge.
fn split_first(mut doc: Doc, after: &mut Vec<Doc>) -> Doc {
    loop {
        steps::count(1);
        match doc.into_node() {
            Node::Concat(mut items, _) => {
                steps::count(items.len());
                let rest = items.split_off(1.min(items.len()));
                after.extend(rest.into_iter().rev());
                doc = items.pop().unwrap_or_default();
            }
            node => return Doc(node),
        }
    }
}

/// Joins the documents that [`split_last`] took off in front of `last`.
fn join_before(mut before: Vec<Doc>, mut last: Doc) -> Doc {
    while let Some(doc) = before.pop() {
        last = doc + last;
    }
    last
}

/// The widest whitespace that [`chomp_trailing`] removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trailing {
    /// Nothing was removed.
    Nothing,
    /// Only breaking spaces were removed.
    Space,
    /// A line break or blank lines were removed.
    Break,
}

/// Removes trailing spaces, line breaks and blank lines from `doc`.
pub fn chomp(doc: Doc) -> Doc {
    chomp_trailing(doc).0
}

/// Removes trailing spaces, line breaks and blank lines from `doc`, and
/// reports the widest of them.
pub fn chomp_trailing(doc: Doc) -> (Doc, Trailing) {
    enum Context {
        Prefixed(String),
        Before(Vec<Doc>),
    }
    let mut contexts = Vec::new();
    let mut before = Vec::new();
    let mut current = doc;
    let mut trailing = Trailing::Nothing;
    let mut result = loop {
        match split_last(current, &mut before).into_node() {
            node @ (Node::BlankLines(_)
            | Node::NewLine
            | Node::CarriageReturn
            | Node::BreakingSpace) => {
                let removed = if matches!(node, Node::BreakingSpace) {
                    Trailing::Space
                } else {
                    Trailing::Break
                };
                trailing = trailing.max(removed);
                match before.pop() {
                    Some(previous) => current = previous,
                    None => break empty(),
                }
            }
            Node::Prefixed(prefix, mut inner) => {
                contexts.push(Context::Before(std::mem::take(&mut before)));
                contexts.push(Context::Prefixed(prefix));
                current = Doc(inner.take_node());
            }
            other => break join_before(std::mem::take(&mut before), Doc(other)),
        }
    };
    while let Some(context) = contexts.pop() {
        result = match context {
            Context::Prefixed(prefix) => Doc(Node::Prefixed(prefix, Box::new(result))),
            Context::Before(before) => join_before(before, result),
        };
    }
    (result, trailing)
}

/// Removes `suffix` from the end of the last item of `doc` when that item is
/// text, and reports whether it did.
pub fn strip_suffix(doc: Doc, suffix: &str) -> (Doc, bool) {
    let mut before = Vec::new();
    match split_last(doc, &mut before).into_node() {
        Node::Text(_, text) if text.as_str().ends_with(suffix) => {
            let rest = &text.as_str()[..text.as_str().len() - suffix.len()];
            (join_before(before, literal(rest.to_owned())), true)
        }
        other => (join_before(before, Doc(other)), false),
    }
}

/// Removes `prefix` from the start of the first item of `doc` when that item
/// is text, and reports whether it did.
pub fn strip_prefix(doc: Doc, prefix: &str) -> (Doc, bool) {
    let mut after = Vec::new();
    let rejoin = |first: Doc, after: Vec<Doc>| {
        after.into_iter().rev().fold(first, |mut doc, next| {
            doc += next;
            doc
        })
    };
    match split_first(doc, &mut after).into_node() {
        Node::Text(_, text) if text.as_str().starts_with(prefix) => {
            let rest = &text.as_str()[prefix.len()..];
            (rejoin(literal(rest.to_owned()), after), true)
        }
        other => (rejoin(Doc(other), after), false),
    }
}

/// Removes leading line breaks and blank lines from `doc`. A carriage
/// return stays when it is the last item, as in `doclayout`.
pub fn nestle(doc: Doc) -> Doc {
    let mut after = Vec::new();
    let mut current = doc;
    loop {
        let first = split_first(current, &mut after);
        if !matches!(
            first.0,
            Node::BlankLines(_) | Node::NewLine | Node::CarriageReturn
        ) {
            return after.into_iter().rev().fold(first, |mut doc, next| {
                doc += next;
                doc
            });
        }
        match after.pop() {
            Some(next) => current = next,
            None if matches!(first.0, Node::CarriageReturn) => return first,
            None => return empty(),
        }
    }
}

/// Splits leading and trailing breakable spaces, line breaks and blank lines
/// off `doc`, returning `(leading, middle, trailing)`.
#[must_use]
pub fn split_edges(doc: Doc) -> (Doc, Doc, Doc) {
    let is_ws = |node: &Node| {
        matches!(
            node,
            Node::BreakingSpace | Node::CarriageReturn | Node::NewLine | Node::BlankLines(_)
        )
    };
    let mut leading = empty();
    let mut after = Vec::new();
    let mut current = doc;
    let mid = loop {
        let first = split_first(current, &mut after);
        if is_ws(&first.0) {
            leading += first;
            match after.pop() {
                Some(next) => current = next,
                None => return (leading, empty(), empty()),
            }
        } else if after.is_empty() {
            break first;
        } else {
            let mut items = Vec::with_capacity(after.len() + 1);
            items.push(first);
            items.extend(after.into_iter().rev());
            break super::concat(items);
        }
    };
    let mut trailing_rev = Vec::new();
    let mut before = Vec::new();
    let mut current = mid;
    let mid = loop {
        let last = split_last(current, &mut before);
        if is_ws(&last.0) {
            trailing_rev.push(last);
            match before.pop() {
                Some(prev) => current = prev,
                None => break empty(),
            }
        } else {
            break join_before(before, last);
        }
    };
    let trailing = trailing_rev.into_iter().rev().fold(empty(), |a, b| a + b);
    (leading, mid, trailing)
}

/// Returns `true` when `doc` contains a carriage return, explicit newline,
/// blank-line node, or multi-line block.
#[must_use]
pub fn has_break(doc: &Doc) -> bool {
    let mut stack = vec![doc];
    while let Some(d) = stack.pop() {
        steps::count(1);
        match &d.0 {
            Node::CarriageReturn | Node::NewLine | Node::BlankLines(_) => return true,
            Node::Block(_, lines) if lines.len() > 1 => return true,
            Node::Prefixed(_, inner)
            | Node::BeforeNonBlank(_, inner)
            | Node::Flush(_, inner)
            | Node::Styled(_, inner)
            | Node::Linked(_, inner) => stack.push(inner),
            Node::Concat(items, _) => stack.extend(items),
            _ => {}
        }
    }
    false
}

/// Replaces top-level `BlankLines` nodes (outside prefixes and blocks) with
/// `replacement`.
#[must_use]
pub fn replace_top_blanklines(doc: Doc, replacement: &Doc) -> Doc {
    let mut stack = vec![doc];
    let mut out = Vec::new();
    while let Some(current) = stack.pop() {
        steps::count(1);
        match current.into_node() {
            Node::Empty => {}
            Node::BlankLines(_) => {
                if !replacement.is_empty() {
                    out.push(replacement.clone());
                }
            }
            Node::Concat(items, _) => stack.extend(items.into_iter().rev()),
            other => out.push(Doc(other)),
        }
    }
    match out.len() {
        0 => empty(),
        1 => out.pop().unwrap_or_default(),
        _ => super::concat(out),
    }
}

/// Replaces each breakable space that immediately precedes a single text node
/// satisfying `predicate` and followed by another breakable space with a
/// non-breaking space literal.
#[must_use]
pub fn freeze_space_before(doc: Doc, mut predicate: impl FnMut(&str) -> bool) -> Doc {
    let mut stack = vec![doc];
    let mut items = Vec::new();
    while let Some(current) = stack.pop() {
        steps::count(1);
        match current.into_node() {
            Node::Empty => {}
            Node::Concat(children, _) => stack.extend(children.into_iter().rev()),
            other => items.push(Doc(other)),
        }
    }
    let mut i = 0;
    while i + 2 < items.len() {
        if matches!(items[i].0, Node::BreakingSpace)
            && matches!(items[i + 2].0, Node::BreakingSpace)
            && let Node::Text(_, text) = &items[i + 1].0
            && predicate(text.as_str())
        {
            items[i] = Doc(Node::Text(1, NodeText::Static(" ")));
            i += 2;
        } else {
            i += 1;
        }
    }
    match items.len() {
        0 => empty(),
        1 => items.pop().unwrap_or_default(),
        _ => super::concat(items),
    }
}

/// Encloses `contents` between `start` and `end`.
pub fn inside(start: Doc, end: Doc, contents: Doc) -> Doc {
    start + contents + end
}

/// Puts `doc` in curly braces.
pub fn braces(doc: Doc) -> Doc {
    inside(char('{'), char('}'), doc)
}

/// Puts `doc` in square brackets.
pub fn brackets(doc: Doc) -> Doc {
    inside(char('['), char(']'), doc)
}

/// Puts `doc` in parentheses.
pub fn parens(doc: Doc) -> Doc {
    inside(char('('), char(')'), doc)
}

/// Puts `doc` in single quotes.
pub fn quotes(doc: Doc) -> Doc {
    inside(char('\''), char('\''), doc)
}

/// Puts `doc` in double quotes.
pub fn double_quotes(doc: Doc) -> Doc {
    inside(char('"'), char('"'), doc)
}

/// Wraps `doc` at `width`, or at width 1 when `width` is 0. `align` gives
/// the number of spaces before a line from the requested width, as in
/// `doclayout`.
fn block(
    width: usize,
    doc: &Doc,
    align: fn(isize, &Line) -> isize,
    max_bytes: Option<usize>,
) -> Option<Doc> {
    let requested = to_isize(width);
    let wrap = if width < 1 && !doc.is_empty() {
        1
    } else {
        requested
    };
    let (output, max_lines) = match max_bytes {
        Some(limit) => {
            let output = render::prerender_limited(doc, Some(wrap), limit)?;
            let line_cost = std::mem::size_of::<BlockLine>() + std::mem::size_of::<render::Attr>();
            (output, limit / line_cost)
        }
        None => (render::prerender(doc, Some(wrap)), usize::MAX),
    };
    let lines = render::chop(wrap, output, max_lines)?
        .into_iter()
        .map(|line| BlockLine {
            spaces: align(requested, &line).max(0),
            line,
        })
        .collect();
    Some(Doc(Node::Block(wrap, lines)))
}

/// A block of width `width` with the content of `doc`, aligned to the left.
/// The content is wrapped at the width, and longer words are split. The
/// block keeps the number of spaces that pad each line, and the layout
/// writes them only when it renders the block.
pub fn lblock(width: usize, doc: Doc) -> Doc {
    block(width, &doc, align_left, None).unwrap_or_default()
}

/// A block like [`lblock`], with the content aligned to the right.
pub fn rblock(width: usize, doc: Doc) -> Doc {
    block(width, &doc, align_right, None).unwrap_or_default()
}

/// A block like [`lblock`], with the content centered.
pub fn cblock(width: usize, doc: Doc) -> Doc {
    block(width, &doc, align_center, None).unwrap_or_default()
}

fn align_left(_: isize, _: &Line) -> isize {
    0
}

fn align_right(width: isize, line: &Line) -> isize {
    width.wrapping_sub(render::line_length(line))
}

fn align_center(width: isize, line: &Line) -> isize {
    align_right(width, line).div_euclid(2)
}

/// Builds a left-aligned block under a layout byte limit.
pub fn lblock_limited(width: usize, doc: &Doc, max_bytes: usize) -> Option<Doc> {
    block(width, doc, align_left, Some(max_bytes))
}

/// Builds a right-aligned block under a layout byte limit.
pub fn rblock_limited(width: usize, doc: &Doc, max_bytes: usize) -> Option<Doc> {
    block(width, doc, align_right, Some(max_bytes))
}

/// Builds a centered block under a layout byte limit.
pub fn cblock_limited(width: usize, doc: &Doc, max_bytes: usize) -> Option<Doc> {
    block(width, doc, align_center, Some(max_bytes))
}

/// A border that expands to the height of the adjacent blocks. Each line of
/// the border contains `text`.
pub fn vfill(text: &str) -> Doc {
    Doc(Node::VFill(str_length(text), text.to_owned()))
}

fn styled(style: StyleReq, doc: Doc) -> Doc {
    if doc.is_empty() {
        doc
    } else {
        Doc(Node::Styled(style, Box::new(doc)))
    }
}

/// Renders `doc` in bold with [`Doc::render_ansi`].
pub fn bold(doc: Doc) -> Doc {
    styled(StyleReq::Bold, doc)
}

/// Renders `doc` in italics with [`Doc::render_ansi`].
pub fn italic(doc: Doc) -> Doc {
    styled(StyleReq::Italic, doc)
}

/// Underlines `doc` with [`Doc::render_ansi`].
pub fn underlined(doc: Doc) -> Doc {
    styled(StyleReq::Underline, doc)
}

/// Puts a line through `doc` with [`Doc::render_ansi`].
pub fn strikeout(doc: Doc) -> Doc {
    styled(StyleReq::Strikeout, doc)
}

/// Sets the foreground color of `doc` for [`Doc::render_ansi`].
pub fn fg(color: Color, doc: Doc) -> Doc {
    styled(StyleReq::Foreground(color), doc)
}

/// Sets the background color of `doc` for [`Doc::render_ansi`].
pub fn bg(color: Color, doc: Doc) -> Doc {
    styled(StyleReq::Background(color), doc)
}

/// Makes `doc` a hyperlink to `target` for [`Doc::render_ansi`]. A link
/// inside a link has no effect.
pub fn link(target: &str, doc: Doc) -> Doc {
    Doc(Node::Linked(target.to_owned(), Box::new(doc)))
}

/// Removes a final newline or carriage return from `doc`, as `removeFinalNl`
/// of `doctemplates` does. Only the last item of a concatenation is checked.
///
/// ```
/// use weavon_layout::{literal, remove_final_newline};
///
/// assert_eq!(remove_final_newline(literal("ab\n")).render(None), "ab");
/// ```
pub fn remove_final_newline(doc: Doc) -> Doc {
    let mut before = Vec::new();
    let last = split_last(doc, &mut before);
    if matches!(last.0, Node::NewLine | Node::CarriageReturn) {
        join_before(before, empty())
    } else {
        join_before(before, last)
    }
}
