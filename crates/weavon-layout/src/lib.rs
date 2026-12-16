// Ported from `doclayout` 0.6 (BSD-3-Clause), Copyright John MacFarlane.
// See third_party/licences/doclayout.txt.
//! Text layout with line wrapping for Weavon writers.
//!
//! This crate is a port of the Haskell library `doclayout` 0.6, which
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> uses to lay out plain-text output. A [`Doc`] holds text with
//! breakable spaces, line breaks, blank lines, indentation, prefixes and
//! fixed-width blocks. [`Doc::render`] lays the document out at a line width
//! and gives the same bytes as Pandoc.
//!
//! The functions have the names of the `doclayout` functions in snake case.
//! The operators of `doclayout` map to Rust as follows:
//!
//! | `doclayout` | Rust |
//! | --- | --- |
//! | `a <> b` | `a + b` |
//! | `a <+> b` | `a.spaced(b)` |
//! | `a $$ b` | `a.above(b)` |
//! | `a $+$ b` | `a.above_blank(b)` |
//!
//! A concatenation is a list of items, and an item can be a concatenation,
//! so `+` costs amortized constant work. The layout engine, the queries, `clone`, `==`,
//! `Debug` and drop use explicit stacks, so the stack cost does not grow
//! with the nesting depth of a document. The engine uses wrapping
//! integer arithmetic, as Haskell `Int` does. Each level of a non-empty
//! indent or prefix adds to the prefix of each line below it, so deep
//! nesting of such levels takes quadratic time, as in `doclayout`.
//!
//! ```
//! use weavon_layout::{hsep, literal, nest};
//!
//! let doc = nest(2, hsep(["one", "two", "three"].map(literal)));
//! assert_eq!(doc.render(Some(8)), "  one\n  two\n  three");
//! ```

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

mod operations;
#[cfg(test)]
mod oracle_tests;
mod render;
pub mod sink;
mod style;
#[cfg(test)]
mod tests;
mod text;

use std::borrow::Cow;
use std::ops::{Add, AddAssign};
use std::sync::atomic::{AtomicUsize, Ordering};

use operations::is_non_blank;
use weavon_layout_core::width;

pub use operations::Trailing;
pub use operations::{
    after_break, before_non_blank, bg, blankline, blanklines, bold, braces, brackets, cblock,
    cblock_limited, char, chomp, chomp_trailing, cr, double_quotes, empty, fg, flush,
    freeze_space_before, hang, has_break, hcat, hsep, inside, italic, lblock, lblock_limited, link,
    literal, literal_static, nest, nestle, nowrap, parens, prefixed, quotes, rblock,
    rblock_limited, remove_final_newline, replace_top_blanklines, space, split_edges, strikeout,
    strip_prefix, strip_suffix, text, underlined, vcat, vfill, vsep,
};
pub use sink::{FastLine, FastLineCheckpoint, Mark, Sink, Tape, doc_to_tape, tape_to_doc};
pub use style::Color;
pub use weavon_layout_core::Stop;
pub use width::{
    char_width, is_emoji_variation, is_skin_tone_modifier, is_zwj, real_length,
    real_length_narrow_context, real_length_narrow_context_no_shortcut,
};

use render::Line;
use style::StyleReq;
use text::NodeText;
use width::str_length;

/// A document that can be rendered at a given line width.
///
/// Each operation on a document, including `clone`, `==`, `Debug` and
/// drop, works without recursion that grows with the nesting depth of the
/// document. `+` costs amortized constant work. `==` and `Debug` see the sequence of concatenated
/// items, so `(a + b) + c == a + (b + c)`.
#[derive(Default)]
pub struct Doc(Node);

// The writers recurse on the document tree with documents in each frame, and
// the depth limit tests run them on a small stack.
const _: () = assert!(std::mem::size_of::<Doc>() <= 40);

/// Lays out a document that a writer makes one part at a time. The result
/// has the bytes that [`Doc::render`] gives for the parts joined with `+`.
/// The parts wait until they have a few thousand items and a line break
/// follows them, so only those parts stay in memory.
///
/// ```
/// use weavon_layout::{Parts, Stream, blankline, literal};
///
/// let mut stream = Stream::new(None);
/// for word in ["one", "two"] {
///     stream.push(literal(word) + blankline());
/// }
/// assert_eq!(stream.finish(), "one\n\ntwo\n");
/// ```
pub struct Stream {
    layout: render::Stream,
    empty: bool,
}

/// The target of the parts of a document. A [`Doc`] joins them, and a
/// [`Stream`] lays them out at once.
pub trait Parts {
    /// Adds `doc` after the parts before it, as `+` adds it.
    fn push(&mut self, doc: Doc);
    /// Returns `true` when each part so far is the empty document.
    fn is_empty(&self) -> bool;

    /// Adds `doc` below the parts before it, as [`Doc::above`] adds it.
    fn push_below(&mut self, doc: Doc) {
        if doc.is_empty() {
            return;
        }
        if self.is_empty() {
            self.push(doc);
        } else {
            self.push(cr() + doc);
        }
    }

    /// Adds `doc` below the parts before it with a blank line between
    /// them, as [`Doc::above_blank`] adds it.
    fn push_below_blank(&mut self, doc: Doc) {
        if doc.is_empty() {
            return;
        }
        if self.is_empty() {
            self.push(doc);
        } else {
            self.push(blankline() + doc);
        }
    }

    /// Adds `doc` in parts of a few thousand items, as [`Parts::push`] adds
    /// it. A [`Stream`] lays out each part when it arrives, so a large
    /// document needs no layout of all of it at once.
    fn push_items(&mut self, doc: Doc)
    where
        Self: Sized,
    {
        let mut part = Vec::new();
        let mut part_items = 0;
        let mut docs = vec![doc];
        while let Some(doc) = docs.pop() {
            match doc.into_node() {
                Node::Concat(items, summary) if summary.items > PART_ITEMS => {
                    docs.extend(items.into_iter().rev());
                }
                node => {
                    let doc = Doc(node);
                    part_items += item_count(&doc);
                    part.push(doc);
                    if part_items >= PART_ITEMS {
                        self.push(operations::hcat(std::mem::take(&mut part)));
                        part_items = 0;
                    }
                }
            }
        }
        self.push(operations::hcat(part));
    }
}

const PART_ITEMS: usize = 4096;

impl Parts for Doc {
    fn push(&mut self, doc: Doc) {
        *self += doc;
    }

    fn is_empty(&self) -> bool {
        Doc::is_empty(self)
    }
}

impl Parts for Stream {
    fn push(&mut self, doc: Doc) {
        self.empty &= doc.is_empty();
        self.layout.push(doc);
    }

    fn is_empty(&self) -> bool {
        self.empty
    }
}

/// The node of a document. Only `Doc` clones, compares and formats nodes
/// with children, so the derived impls here run on one level.
#[derive(Debug, Clone, PartialEq, Default)]
enum Node {
    #[default]
    Empty,
    /// Text without newlines, with its width.
    Text(isize, NodeText),
    /// A block with a width and its lines.
    Block(isize, Vec<Line>),
    /// A border that expands to the height of the adjacent blocks.
    VFill(isize, String),
    /// Content with each line prefixed by the text.
    Prefixed(String, Box<Doc>),
    /// Content that is rendered only before non-blank content. The flag is
    /// `is_non_blank` of the content.
    BeforeNonBlank(bool, Box<Doc>),
    /// Content laid out without the current prefix. The flag is
    /// `is_non_blank` of the content.
    Flush(bool, Box<Doc>),
    BreakingSpace,
    /// Text that is rendered only at the start of a line.
    AfterBreak(String),
    CarriageReturn,
    NewLine,
    BlankLines(usize),
    /// Two or more documents, none of them empty. An item can be a
    /// concatenation, so `+` never copies the items of its right operand.
    Concat(Vec<Doc>, Summary),
    Styled(StyleReq, Box<Doc>),
    Linked(String, Box<Doc>),
}

/// What the queries need to know about a concatenation without a walk of
/// its items. An append updates it in constant time.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Summary {
    /// The number of items: the nodes below the concatenation that are not
    /// concatenations.
    items: usize,
    /// `is_non_blank` of the first item.
    non_blank: bool,
}

#[derive(PartialEq)]
enum Shell<'a> {
    Prefixed(&'a String),
    BeforeNonBlank,
    Flush,
    Styled(&'a StyleReq),
    Linked(&'a String),
}

impl<'a> Shell<'a> {
    fn of(node: &'a Node) -> Option<(Self, &'a Doc)> {
        Some(match node {
            Node::Prefixed(prefix, inner) => (Shell::Prefixed(prefix), inner),
            Node::BeforeNonBlank(_, inner) => (Shell::BeforeNonBlank, inner),
            Node::Flush(_, inner) => (Shell::Flush, inner),
            Node::Styled(style, inner) => (Shell::Styled(style), inner),
            Node::Linked(target, inner) => (Shell::Linked(target), inner),
            _ => return None,
        })
    }

    fn wrap(self, doc: Doc) -> Doc {
        let non_blank = is_non_blank(&doc);
        let inner = Box::new(doc);
        Doc(match self {
            Shell::Prefixed(prefix) => Node::Prefixed(prefix.clone(), inner),
            Shell::BeforeNonBlank => Node::BeforeNonBlank(non_blank, inner),
            Shell::Flush => Node::Flush(non_blank, inner),
            Shell::Styled(style) => Node::Styled(*style, inner),
            Shell::Linked(target) => Node::Linked(target.clone(), inner),
        })
    }

    fn debug_parts(self) -> (&'static str, Option<&'a dyn std::fmt::Debug>) {
        match self {
            Shell::Prefixed(prefix) => ("Prefixed(", Some(prefix)),
            Shell::BeforeNonBlank => ("BeforeNonBlank(", None),
            Shell::Flush => ("Flush(", None),
            Shell::Styled(style) => ("Styled(", Some(style)),
            Shell::Linked(target) => ("Linked(", Some(target)),
        }
    }
}

/// Joins two non-empty documents. A concatenation on the left gets
/// `second` as a new item, so the cost is amortized constant.
fn join(first: Doc, second: Doc) -> Doc {
    let added = item_count(&second);
    match first.into_node() {
        Node::Concat(mut items, mut summary) => {
            items.push(second);
            summary.items += added;
            Doc(Node::Concat(items, summary))
        }
        node => {
            let first = Doc(node);
            let summary = Summary {
                items: item_count(&first) + added,
                non_blank: is_non_blank(&first),
            };
            // A concatenation usually gets more items, so it starts with room for them.
            let mut items = Vec::with_capacity(4);
            items.push(first);
            items.push(second);
            Doc(Node::Concat(items, summary))
        }
    }
}

/// Makes a concatenation of two or more non-empty documents.
fn concat(items: Vec<Doc>) -> Doc {
    let summary = Summary {
        items: items.iter().map(item_count).sum(),
        non_blank: items.first().is_some_and(is_non_blank),
    };
    Doc(Node::Concat(items, summary))
}

fn item_count(doc: &Doc) -> usize {
    match &doc.0 {
        Node::Concat(_, summary) => summary.items,
        _ => 1,
    }
}

/// Copies `doc` with the same structure. `leaf` makes each node that has no
/// children.
fn rebuild(doc: &Doc, leaf: &dyn Fn(&Node) -> Node) -> Doc {
    enum Step<'a> {
        Visit(&'a Doc),
        Wrap(Shell<'a>),
        Join(usize),
    }
    let mut steps = vec![Step::Visit(doc)];
    let mut done: Vec<Doc> = Vec::new();
    while let Some(step) = steps.pop() {
        steps::count(1);
        match step {
            Step::Visit(d) => {
                if let Node::Concat(items, _) = &d.0 {
                    steps.push(Step::Join(items.len()));
                    steps.extend(items.iter().rev().map(Step::Visit));
                } else if let Some((shell, inner)) = Shell::of(&d.0) {
                    steps.push(Step::Wrap(shell));
                    steps.push(Step::Visit(inner));
                } else {
                    done.push(Doc(leaf(&d.0)));
                }
            }
            Step::Wrap(shell) => {
                let inner = done.pop().unwrap_or_default();
                done.push(shell.wrap(inner));
            }
            Step::Join(count) => {
                let items = done.split_off(done.len().saturating_sub(count));
                done.push(concat(items));
            }
        }
    }
    done.pop().unwrap_or_default()
}

fn children(node: &Node) -> &[Doc] {
    match node {
        Node::Concat(items, _) => items,
        _ => Shell::of(node).map_or(&[], |(_, inner)| std::slice::from_ref(inner)),
    }
}

/// Returns the items of `doc` in order: `doc` itself, or the nodes below a
/// concatenation that are not concatenations.
fn items(doc: &Doc) -> Vec<&Doc> {
    let mut out = Vec::with_capacity(item_count(doc));
    let mut pending = vec![doc];
    while let Some(d) = pending.pop() {
        steps::count(1);
        match &d.0 {
            Node::Concat(items, _) => pending.extend(items.iter().rev()),
            _ => out.push(d),
        }
    }
    out
}

impl Clone for Doc {
    fn clone(&self) -> Doc {
        if children(&self.0).is_empty() {
            return Doc(self.0.clone());
        }
        rebuild(self, &Node::clone)
    }
}

/// Compares the sequences of items, so `(a + b) + c == a + (b + c)`. Two
/// concatenations with different item counts differ at once.
impl PartialEq for Doc {
    fn eq(&self, other: &Doc) -> bool {
        let mut pairs = vec![(self, other)];
        while let Some((a, b)) = pairs.pop() {
            steps::count(1);
            if let (Node::Concat(_, x), Node::Concat(_, y)) = (&a.0, &b.0) {
                if x.items != y.items {
                    return false;
                }
                pairs.extend(items(a).into_iter().zip(items(b)));
                continue;
            }
            match (Shell::of(&a.0), Shell::of(&b.0)) {
                (Some((x, inner_a)), Some((y, inner_b))) if x == y => {
                    pairs.push((inner_a, inner_b));
                }
                (None, None) if a.0 == b.0 => {}
                _ => return false,
            }
        }
        true
    }
}

/// Gives the text that `#[derive(Debug)]` gives for the flat list of items
/// of a concatenation, `Doc(Concat([Doc(..), ..]))`, in both the plain and
/// the alternate form, without recursion.
impl std::fmt::Debug for Doc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        enum Out<'a> {
            Doc(&'a Doc),
            Value(&'a dyn std::fmt::Debug),
            Open(&'static str),
            Close(&'static str),
            Start,
            End { last: bool },
        }
        let alternate = f.alternate();
        let mut depth = 0usize;
        let mut work = vec![Out::Doc(self)];
        while let Some(out) = work.pop() {
            steps::count(1);
            match out {
                Out::Doc(doc) => {
                    let mut plan = vec![Out::Open("Doc("), Out::Start];
                    match &doc.0 {
                        Node::Concat(..) => {
                            plan.extend([Out::Open("Concat("), Out::Start, Out::Open("[")]);
                            let all = items(doc);
                            let count = all.len();
                            for (index, item) in all.into_iter().enumerate() {
                                let last = index + 1 == count;
                                plan.extend([Out::Start, Out::Doc(item), Out::End { last }]);
                            }
                            plan.extend([Out::Close("]"), Out::End { last: true }]);
                            plan.push(Out::Close(")"));
                        }
                        node => {
                            if let Some((shell, inner)) = Shell::of(node) {
                                let (name, value) = shell.debug_parts();
                                plan.extend([Out::Open(name), Out::Start]);
                                if let Some(value) = value {
                                    plan.extend([
                                        Out::Value(value),
                                        Out::End { last: false },
                                        Out::Start,
                                    ]);
                                }
                                plan.extend([
                                    Out::Doc(inner),
                                    Out::End { last: true },
                                    Out::Close(")"),
                                ]);
                            } else {
                                plan.push(Out::Value(node));
                            }
                        }
                    }
                    plan.extend([Out::End { last: true }, Out::Close(")")]);
                    work.extend(plan.into_iter().rev());
                }
                Out::Value(value) => {
                    if alternate {
                        let text = format!("{value:#?}");
                        let indent = format!("\n{}", "    ".repeat(depth));
                        f.write_str(&text.replace('\n', &indent))?;
                    } else {
                        write!(f, "{value:?}")?;
                    }
                }
                Out::Open(name) => {
                    f.write_str(name)?;
                    depth += 1;
                    if alternate {
                        f.write_str("\n")?;
                    }
                }
                Out::Close(bracket) => {
                    depth -= 1;
                    if alternate {
                        f.write_str(&"    ".repeat(depth))?;
                    }
                    f.write_str(bracket)?;
                }
                Out::Start => {
                    if alternate {
                        f.write_str(&"    ".repeat(depth))?;
                    }
                }
                Out::End { last } => {
                    if alternate {
                        f.write_str(",\n")?;
                    } else if !last {
                        f.write_str(", ")?;
                    }
                }
            }
        }
        Ok(())
    }
}

static KEEP_BYTES: AtomicUsize = AtomicUsize::new(0);

static PENDING_LAYOUT_BYTES: AtomicUsize = AtomicUsize::new(0);

/// Lets dropped documents keep their memory until the layouts have made
/// `bytes` bytes of output.
///
/// A program that ends right after its output is written can set a budget.
/// The system then frees that memory at exit, which is faster than a walk
/// that frees each node. The memory of a document grows with its output, so
/// the documents of a long output are freed and its memory stays bounded.
/// The output of a layout counts only when the next layout ends, so the
/// document of the last layout is never freed. The default is 0. A library,
/// a server or a batch run must keep 0.
pub fn keep_dropped_documents(bytes: usize) {
    KEEP_BYTES.store(bytes, Ordering::Relaxed);
}

/// Sets whether dropped documents keep their memory until the process ends.
///
/// ```
/// #![allow(deprecated)]
/// weavon_layout::set_skip_drop_on_exit(false);
/// ```
#[deprecated(
    since = "0.3.1",
    note = "use `keep_dropped_documents`, which frees the documents of a long output"
)]
pub fn set_skip_drop_on_exit(skip: bool) {
    keep_dropped_documents(if skip { usize::MAX } else { 0 });
}

fn spend_kept(this_layout: usize) {
    let bytes = PENDING_LAYOUT_BYTES.swap(this_layout, Ordering::Relaxed);
    let mut left = KEEP_BYTES.load(Ordering::Relaxed);
    while left > 0 {
        let rest = left.saturating_sub(bytes);
        match KEEP_BYTES.compare_exchange_weak(left, rest, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return,
            Err(now) => left = now,
        }
    }
}

#[inline(always)]
fn has_children(node: &Node) -> bool {
    matches!(
        node,
        Node::Concat(..)
            | Node::Prefixed(..)
            | Node::BeforeNonBlank(..)
            | Node::Flush(..)
            | Node::Styled(..)
            | Node::Linked(..)
    )
}

impl Drop for Doc {
    fn drop(&mut self) {
        if !has_children(&self.0) {
            return;
        }
        if KEEP_BYTES.load(Ordering::Relaxed) > 0 {
            std::mem::forget(self.take_node());
            return;
        }
        let mut nodes = vec![std::mem::take(&mut self.0)];
        while let Some(mut node) = nodes.pop() {
            steps::count(1);
            match &mut node {
                // A leaf drops in place with the item list; only nodes with
                // children go on the stack.
                Node::Concat(items, _) => nodes.extend(
                    items
                        .iter_mut()
                        .filter(|item| has_children(&item.0))
                        .map(Doc::take_node),
                ),
                Node::Prefixed(_, inner)
                | Node::BeforeNonBlank(_, inner)
                | Node::Flush(_, inner)
                | Node::Styled(_, inner)
                | Node::Linked(_, inner) => nodes.push(inner.take_node()),
                _ => {}
            }
        }
    }
}

/// Counts the documents that a concatenation moves or copies, so that a
/// test can check that the cost is linear without a clock.
mod steps {
    #[cfg(test)]
    thread_local! {
        static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[cfg(test)]
    pub(crate) fn count(n: usize) {
        STEPS.with(|s| s.set(s.get() + n));
    }

    #[cfg(not(test))]
    pub(crate) fn count(_: usize) {}

    /// Returns the count of `f`.
    #[cfg(test)]
    pub(crate) fn of(f: impl FnOnce()) -> usize {
        let before = STEPS.with(std::cell::Cell::get);
        f();
        STEPS.with(std::cell::Cell::get) - before
    }
}

impl Doc {
    fn take_node(&mut self) -> Node {
        std::mem::take(&mut self.0)
    }

    fn into_node(mut self) -> Node {
        self.take_node()
    }

    /// Makes a document that lays out as `text`, a text without newlines.
    /// Only [`Doc::split_at_placeholder`] and [`Doc::holds_placeholder`]
    /// find it. A document made from the same text in another way is not a
    /// placeholder, so text from the input cannot take its place.
    pub fn placeholder(text: &'static str) -> Self {
        Doc(Node::Text(str_length(text), NodeText::Placeholder(text)))
    }

    /// Whether the document holds a [`Doc::placeholder`] at any depth.
    pub fn holds_placeholder(&self) -> bool {
        let mut docs = vec![self];
        while let Some(doc) = docs.pop() {
            match &doc.0 {
                Node::Text(_, NodeText::Placeholder(_)) => return true,
                node => docs.extend(children(node)),
            }
        }
        false
    }

    /// Splits the document at its first [`Doc::placeholder`]. Returns the
    /// parts before and after it, or `None` when there is no placeholder or
    /// a node other than a concatenation holds it. The parts joined around a
    /// document `d` lay out as the document with `d` in place of the
    /// placeholder.
    pub fn split_at_placeholder(self) -> Option<(Doc, Doc)> {
        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut doc = self;
        loop {
            match doc.into_node() {
                Node::Text(_, NodeText::Placeholder(_)) => break,
                Node::Concat(mut items, _) => {
                    let index = items.iter().position(Doc::holds_placeholder)?;
                    after.push(items.split_off(index + 1));
                    doc = items.pop()?;
                    before.extend(items);
                }
                _ => return None,
            }
        }
        Some((
            operations::hcat(before),
            operations::hcat(after.into_iter().rev().flatten()),
        ))
    }

    /// Makes a document from static text, as [`Doc::literal`] does, without
    /// an allocation for text without newlines.
    pub fn literal_static(text: &'static str) -> Self {
        if text.is_empty() {
            Doc(Node::Empty)
        } else if text.contains('\n') {
            Doc::literal(text)
        } else {
            Doc(Node::Text(str_length(text), NodeText::Static(text)))
        }
    }

    /// Makes a document from literal text. Each newline in the text is a
    /// forced line break. Spaces in the text are not breakable.
    pub fn literal<'a>(text: impl Into<Cow<'a, str>>) -> Self {
        let text = text.into();
        if !text.contains('\n') {
            return if text.is_empty() {
                Doc(Node::Empty)
            } else {
                let width = str_length(&text);
                Doc(Node::Text(
                    width,
                    match text {
                        Cow::Borrowed(text) => NodeText::copy(text),
                        Cow::Owned(text) => NodeText::Owned(text),
                    },
                ))
            };
        }
        let mut doc = Doc::default();
        for (index, piece) in text.split('\n').enumerate() {
            if index > 0 {
                doc += Doc(Node::NewLine);
            }
            if !piece.is_empty() {
                doc += Doc(Node::Text(str_length(piece), NodeText::copy(piece)));
            }
        }
        doc
    }

    /// Makes the same document as [`Doc::literal`] of the joined parts. Short
    /// text without newlines needs no allocation.
    pub fn literal_parts(parts: &[&str]) -> Self {
        match NodeText::join(parts) {
            Some(text) if !text.as_str().contains('\n') => {
                if text.as_str().is_empty() {
                    Doc(Node::Empty)
                } else {
                    Doc(Node::Text(str_length(text.as_str()), text))
                }
            }
            _ => Doc::literal(parts.concat()),
        }
    }

    /// Concatenates two documents with a breakable space between them
    /// (`<+>`). An empty operand gives the other operand.
    #[must_use]
    pub fn spaced(self, other: Doc) -> Doc {
        if self.is_empty() {
            other
        } else if other.is_empty() {
            self
        } else {
            self + space() + other
        }
    }

    /// Puts this document above the other document (`$$`). An empty operand
    /// gives the other operand.
    #[must_use]
    pub fn above(self, other: Doc) -> Doc {
        if self.is_empty() {
            other
        } else if other.is_empty() {
            self
        } else {
            self + cr() + other
        }
    }

    /// Puts this document above the other document with a blank line
    /// between them (`$+$`). An empty operand gives the other operand.
    #[must_use]
    pub fn above_blank(self, other: Doc) -> Doc {
        if self.is_empty() {
            other
        } else if other.is_empty() {
            self
        } else {
            self + blankline() + other
        }
    }
}

impl From<&str> for Doc {
    fn from(text: &str) -> Doc {
        Doc::literal(text)
    }
}

impl From<String> for Doc {
    fn from(text: String) -> Doc {
        Doc::literal(text)
    }
}

/// Concatenates two documents horizontally (`<>`).
impl Add for Doc {
    type Output = Doc;

    fn add(self, other: Doc) -> Doc {
        if self.is_empty() {
            other
        } else if other.is_empty() {
            self
        } else {
            steps::count(1);
            join(self, other)
        }
    }
}

/// Appends a document horizontally (`<>`).
impl AddAssign for Doc {
    fn add_assign(&mut self, other: Doc) {
        let this = std::mem::take(self);
        *self = this + other;
    }
}

impl std::iter::Sum for Doc {
    fn sum<I: Iterator<Item = Doc>>(iter: I) -> Doc {
        hcat(iter)
    }
}
