//! Source positions of AST nodes, kept outside the tree.
//!
//! The AST types have no position fields, so their size, their `PartialEq`
//! and their Pandoc JSON form stay the same. A reader that records positions
//! puts them in a [`SourceMap`]: a side table from the [`NodePath`] of a node
//! to the [`SourceSpan`] of its source text.
//!
//! # Offsets
//!
//! A [`SourceSpan`] holds byte offsets into the text that the reader parsed.
//! For one input file, that text is the file text. For several input files,
//! it is the joined text of `Sources::concat` in `weavon-core`.
//!
//! # Node paths
//!
//! A [`NodePath`] is a list of child indices from the document root. The
//! children of each node are:
//!
//! | Node                                   | Children                          |
//! |----------------------------------------|-----------------------------------|
//! | the document                           | the top-level blocks              |
//! | `Plain`, `Para`, `Header`              | the inlines                       |
//! | `LineBlock`                            | one [`NodeRef::Line`] per line    |
//! | `BlockQuote`, `Div`                    | the blocks                        |
//! | `BulletList`, `OrderedList`            | one [`NodeRef::Item`] per item    |
//! | `DefinitionList`                       | one [`NodeRef::DefItem`] per item |
//! | [`NodeRef::DefItem`]                   | the [`NodeRef::Term`], then one [`NodeRef::Item`] per definition |
//! | `Table`                                | the [`NodeRef::Caption`], then one [`NodeRef::Cell`] per cell (head, bodies, foot) |
//! | `Figure`                               | the [`NodeRef::Caption`], then the blocks |
//! | inline containers, `Link`, `Image`     | the inlines                       |
//! | `Note`                                 | the blocks                        |
//! | `Item`, `Cell`, `Caption`              | the blocks                        |
//! | `Term`, `Line`                         | the inlines                       |
//!
//! For example, in `- one\n- *two*`, the path `[0, 1, 0, 0]` is the
//! emphasis: block 0 (the list), item 1, block 0 (the plain text), inline 0.
//!
//! # Recording
//!
//! A reader does not know the final path of a node while it parses, because
//! later steps can drop, merge or wrap nodes. A [`SpanRecorder`] collects
//! `(kind, span)` records in parse order. [`SpanRecorder::finish`] nests the
//! records by span containment and matches them to the finished tree by node
//! kind, so a reader only says "I made a node of this kind from this text".
//!
//! A step that changes the finished tree, for example a filter, calls
//! [`SourceMap::follow`] to move the entries to the changed tree.

use crate::slicing::SliceExt as _;

mod follow;
mod recorder;

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use crate::align::Budget;
use crate::{Block, Caption, Cell, Inline};

pub use recorder::{RecorderMark, SpanRecorder};

const CHECK_INTERVAL: u32 = 256;

struct Poll<'c> {
    budget: Budget<'c>,
    count: u32,
}

impl<'c> Poll<'c> {
    fn new(steps: usize, check: &'c mut dyn FnMut() -> bool) -> Self {
        Poll {
            budget: Budget::new(steps, check),
            count: 0,
        }
    }

    fn keep_going(&mut self) -> bool {
        self.count += 1;
        if self.count < CHECK_INTERVAL {
            return !self.budget.stopped();
        }
        self.count = 0;
        self.budget.poll()
    }
}

/// A range of bytes in the reader input. `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct SourceSpan {
    /// The offset of the first byte.
    pub start: u32,
    /// The offset after the last byte.
    pub end: u32,
}

impl SourceSpan {
    /// Makes a span. An `end` before `start` becomes `start`.
    pub fn new(start: u32, end: u32) -> Self {
        SourceSpan {
            start,
            end: end.max(start),
        }
    }

    /// Makes a span from `usize` offsets. `None` means an offset after
    /// `u32::MAX`.
    pub fn from_range(range: Range<usize>) -> Option<Self> {
        Some(SourceSpan::new(
            u32::try_from(range.start).ok()?,
            u32::try_from(range.end).ok()?,
        ))
    }

    /// Returns the number of bytes.
    pub fn len(self) -> u32 {
        self.end - self.start
    }

    /// Returns `true` for a span with no bytes.
    pub fn is_empty(self) -> bool {
        self.end == self.start
    }

    /// Returns the span as a `usize` range.
    pub fn range(self) -> Range<usize> {
        self.start as usize..self.end as usize
    }

    /// Returns `true` when `offset` is in the span. The end offset counts,
    /// so that a cursor after the last character is in the span.
    pub fn contains(self, offset: u32) -> bool {
        self.start <= offset && offset <= self.end
    }

    /// Returns `true` when `other` is in this span.
    pub fn contains_span(self, other: SourceSpan) -> bool {
        self.start <= other.start && other.end <= self.end
    }

    /// Returns the smallest span that holds both spans.
    pub fn cover(self, other: SourceSpan) -> SourceSpan {
        SourceSpan::new(self.start.min(other.start), self.end.max(other.end))
    }

    /// Returns the text of the span. `None` means a span outside the text
    /// or an offset inside a character.
    pub fn slice(self, text: &str) -> Option<&str> {
        text.get(self.range())
    }

    /// Returns `true` when both offsets are inside the text and on the
    /// boundary of a UTF-8 character.
    pub fn is_valid_in(self, text: &str) -> bool {
        self.slice(text).is_some()
    }

    /// Adds `delta` to both offsets.
    pub fn shift(self, delta: u32) -> SourceSpan {
        SourceSpan::new(
            self.start.saturating_add(delta),
            self.end.saturating_add(delta),
        )
    }
}

impl fmt::Display for SourceSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}..{}", self.start, self.end)
    }
}

/// A position in a text. Both numbers start at 1. The column counts Unicode
/// scalar values (characters), not bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LineCol {
    /// The line number.
    pub line: u32,
    /// The column number.
    pub col: u32,
}

/// A position for the Language Server Protocol: both numbers start at 0,
/// and the column counts UTF-16 code units or UTF-8 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LspPosition {
    /// The line number, from 0.
    pub line: u32,
    /// The column, from 0.
    pub character: u32,
}

/// The unit of an [`LspPosition`] column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnUnit {
    /// UTF-8 bytes.
    Utf8,
    /// UTF-16 code units (the LSP default).
    Utf16,
}

/// The start offset of each line of a text, for fast position lookups.
///
/// A line ends after `\n`. A `\r` before the `\n` stays in the line, and
/// [`LineIndex::line_range`] does not include it. A lookup finds the line
/// with a binary search in `O(log lines)` time, then counts fewer than 1,024
/// bytes of that line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineIndex {
    /// The byte offset of the start of each line. The first entry is 0.
    starts: Vec<u32>,
    marks: Vec<ColumnMark>,
    /// The length of the text in bytes.
    len: u32,
}

const MARK_BYTES: usize = 1 << 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ColumnMark {
    offset: u32,
    chars: u32,
    utf16: u32,
}

/// Each byte that is not a UTF-8 continuation byte starts a character.
fn chars_in(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&byte| byte & 0xC0 != 0x80).count()
}

/// A UTF-8 lead byte of 0xF0 or more starts a character above U+FFFF, which
/// UTF-16 encodes as a surrogate pair.
fn utf16_in(bytes: &[u8]) -> usize {
    chars_in(bytes) + bytes.iter().filter(|&&byte| byte >= 0xF0).count()
}

fn marks(bytes: &[u8], starts: &[u32]) -> Vec<ColumnMark> {
    let ends = starts.iter().skip(1).map(|&next| next as usize);
    let mut marks = Vec::new();
    for (start, end) in starts
        .iter()
        .map(|&start| start as usize)
        .zip(ends.chain([bytes.len()]))
    {
        let (mut chars, mut utf16) = (0, 0);
        let line = bytes.get(start..end).unwrap_or_default();
        for (index, part) in line.as_chunks::<MARK_BYTES>().0.iter().enumerate() {
            chars += chars_in(part);
            utf16 += utf16_in(part);
            marks.push(ColumnMark {
                offset: (start + (index + 1) * MARK_BYTES) as u32,
                chars: chars as u32,
                utf16: utf16 as u32,
            });
        }
    }
    marks
}

impl Default for LineIndex {
    fn default() -> Self {
        Self::new("")
    }
}

impl LineIndex {
    /// Indexes a text. A text longer than `u32::MAX` bytes is indexed up to
    /// that offset.
    pub fn new(text: &str) -> Self {
        let max_len = text.len().min(u32::MAX as usize);
        let len = max_len as u32;
        let bytes = &text.as_bytes()[..max_len];
        let mut starts = vec![0u32];

        const MASK7F: u64 = 0x7F7F_7F7F_7F7F_7F7F;
        const HI: u64 = 0x8080_8080_8080_8080;
        const NL: u64 = 0x0A0A_0A0A_0A0A_0A0A;

        #[inline(always)]
        fn nl_mask(bytes: &[u8], i: usize) -> u64 {
            let word = u64::from_ne_bytes([
                bytes[i],
                bytes[i + 1],
                bytes[i + 2],
                bytes[i + 3],
                bytes[i + 4],
                bytes[i + 5],
                bytes[i + 6],
                bytes[i + 7],
            ]);
            let x = word ^ NL;
            !(((x & MASK7F) + MASK7F) | x) & HI
        }

        #[inline]
        fn push_mask(starts: &mut Vec<u32>, mut mask: u64, base: usize, max_len: usize) {
            if starts.len() == 1 && max_len >= 512 {
                starts.reserve((max_len - base) / 40);
            }
            while mask != 0 {
                #[cfg(target_endian = "little")]
                let lane = (mask.trailing_zeros() as usize) >> 3;
                #[cfg(target_endian = "big")]
                let lane = (mask.leading_zeros() as usize) >> 3;
                if let Ok(next) = u32::try_from(base + lane + 1) {
                    starts.push(next);
                }
                #[cfg(target_endian = "little")]
                {
                    mask &= mask - 1;
                }
                #[cfg(target_endian = "big")]
                {
                    mask ^= 1u64 << (63 - (mask.leading_zeros() as usize));
                }
            }
        }

        let mut i = 0usize;
        while i + 16 <= max_len {
            let m0 = nl_mask(bytes, i);
            let m1 = nl_mask(bytes, i + 8);
            if (m0 | m1) != 0 {
                if m0 != 0 {
                    push_mask(&mut starts, m0, i, max_len);
                }
                if m1 != 0 {
                    push_mask(&mut starts, m1, i + 8, max_len);
                }
            }
            i += 16;
        }
        while i + 8 <= max_len {
            let m = nl_mask(bytes, i);
            if m != 0 {
                push_mask(&mut starts, m, i, max_len);
            }
            i += 8;
        }
        while i < max_len {
            if bytes[i] == b'\n'
                && let Ok(next) = u32::try_from(i + 1)
            {
                starts.push(next);
            }
            i += 1;
        }
        let marks = marks(bytes, &starts);
        LineIndex { starts, marks, len }
    }

    /// Returns the number of lines. An empty text has one line.
    pub fn line_count(&self) -> usize {
        self.starts.len()
    }

    /// Returns the length of the indexed text in bytes.
    pub fn text_len(&self) -> u32 {
        self.len
    }

    /// Returns the line, from 0, that holds a byte offset.
    fn line_of(&self, offset: u32) -> usize {
        self.starts
            .partition_point(|start| *start <= offset)
            .saturating_sub(1)
    }

    /// Returns the byte range of a line (from 0) without its line break.
    pub fn line_range(&self, text: &str, line: usize) -> Option<Range<usize>> {
        let start = *self.starts.get(line)? as usize;
        let end = match self.starts.get(line + 1) {
            Some(next) => *next as usize - 1,
            None => text.len(),
        };
        let end = if end > start && text.as_bytes().get(end - 1) == Some(&b'\r') {
            end - 1
        } else {
            end
        };
        (start <= end && end <= text.len()).then_some(start..end)
    }

    fn column_base(&self, start: usize, end: usize) -> ColumnMark {
        let after = self
            .marks
            .partition_point(|mark| mark.offset as usize <= end);
        match after.checked_sub(1).and_then(|index| self.marks.get(index)) {
            Some(&mark) if mark.offset as usize > start => mark,
            _ => ColumnMark {
                offset: start as u32,
                chars: 0,
                utf16: 0,
            },
        }
    }

    /// Returns the start offset of the character at or before `offset`.
    fn floor(text: &str, offset: usize) -> usize {
        let mut offset = offset.min(text.len());
        while !text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    /// Returns the line and the column of a byte offset, both from 1. The
    /// offset after the last byte is valid. An offset inside a character
    /// counts as the start of that character. `None` means an offset after
    /// the end of the text.
    pub fn line_col(&self, text: &str, offset: u32) -> Option<LineCol> {
        if offset > self.len || offset as usize > text.len() {
            return None;
        }
        let line = self.line_of(offset);
        let start = *self.starts.get(line)? as usize;
        let end = Self::floor(text, offset as usize).max(start);
        let mark = self.column_base(start, end);
        let chars = mark.chars as usize + chars_in(text.as_bytes().get(mark.offset as usize..end)?);
        Some(LineCol {
            line: u32::try_from(line + 1).ok()?,
            col: u32::try_from(chars + 1).ok()?,
        })
    }

    /// Returns the LSP position of a byte offset. An offset after the end
    /// becomes the end of the text.
    pub fn lsp_position(&self, text: &str, offset: usize, unit: ColumnUnit) -> LspPosition {
        let offset = Self::floor(text, offset);
        let line = self.line_of(u32::try_from(offset).unwrap_or(u32::MAX));
        let start = self
            .starts
            .get(line)
            .map_or(0, |start| *start as usize)
            .min(offset);
        let character = match unit {
            ColumnUnit::Utf8 => offset - start,
            ColumnUnit::Utf16 => {
                let mark = self.column_base(start, offset);
                let rest = text.as_bytes().get(mark.offset as usize..offset);
                mark.utf16 as usize + utf16_in(rest.unwrap_or_default())
            }
        };
        LspPosition {
            line: u32::try_from(line).unwrap_or(u32::MAX),
            character: u32::try_from(character).unwrap_or(u32::MAX),
        }
    }

    /// Returns the byte offset of an LSP position. A column after the end
    /// of the line becomes the end of the line, and a line after the last
    /// line becomes the end of the text. A column inside a character
    /// becomes the start of the next character.
    pub fn lsp_offset(&self, text: &str, position: LspPosition, unit: ColumnUnit) -> usize {
        let Some(range) = self.line_range(text, position.line as usize) else {
            return text.len();
        };
        let row = text.at(range.clone());
        let wanted = position.character as usize;
        let mut units = 0;
        for (index, c) in row.char_indices() {
            if units >= wanted {
                return range.start + index;
            }
            units += match unit {
                ColumnUnit::Utf8 => c.len_utf8(),
                ColumnUnit::Utf16 => c.len_utf16(),
            };
        }
        range.end
    }
}

/// The path of a node from the document root: one child index for each
/// level. The module documentation lists the children of each node.
///
/// The order of paths is document order: a node comes before its children,
/// and the children come in order.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct NodePath(Vec<u32>);

impl NodePath {
    /// Returns the path of the document root, with no index.
    pub fn root() -> Self {
        NodePath(Vec::new())
    }

    /// Makes a path from its indices.
    pub fn from_indices(indices: impl IntoIterator<Item = u32>) -> Self {
        NodePath(indices.into_iter().collect())
    }

    /// Returns the indices.
    pub fn indices(&self) -> &[u32] {
        &self.0
    }

    /// Returns the number of indices: 1 for a top-level block.
    pub fn depth(&self) -> usize {
        self.0.len()
    }

    /// Returns the path of a child.
    pub fn child(&self, index: u32) -> NodePath {
        let mut indices = Vec::with_capacity(self.0.len() + 1);
        indices.extend_from_slice(&self.0);
        indices.push(index);
        NodePath(indices)
    }

    /// Returns the path of the parent. The root has no parent.
    pub fn parent(&self) -> Option<NodePath> {
        let (_, rest) = self.0.split_last()?;
        Some(NodePath(rest.to_vec()))
    }

    /// Returns `true` when this path is `other` or an ancestor of `other`.
    pub fn is_prefix_of(&self, other: &NodePath) -> bool {
        other.0.starts_with(&self.0)
    }
}

impl fmt::Display for NodePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("/")?;
        for (index, step) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str("/")?;
            }
            write!(f, "{step}")?;
        }
        Ok(())
    }
}

/// The kind of a node: the variant of a block or an inline, or a part of a
/// block that is not a block itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[allow(
    missing_docs,
    reason = "each variant has the name of the matching Pandoc block or inline"
)]
pub enum NodeKind {
    Plain,
    Para,
    LineBlock,
    CodeBlock,
    RawBlock,
    BlockQuote,
    OrderedList,
    BulletList,
    DefinitionList,
    Header,
    HorizontalRule,
    Table,
    Figure,
    Div,
    Str,
    Emph,
    Underline,
    Strong,
    Strikeout,
    Superscript,
    Subscript,
    SmallCaps,
    Quoted,
    Cite,
    Code,
    Space,
    SoftBreak,
    LineBreak,
    Math,
    RawInline,
    Link,
    Image,
    Note,
    Span,
    /// One item of a bullet or ordered list, or one definition.
    Item,
    /// One item of a definition list: the term and the definitions.
    DefItem,
    /// The term of a definition list item.
    Term,
    /// A table cell.
    Cell,
    /// The caption of a table or a figure.
    Caption,
    /// One line of a line block.
    Line,
}

impl NodeKind {
    /// Returns the kind of a block.
    pub fn of_block(block: &Block) -> NodeKind {
        match block {
            Block::Plain(_) => NodeKind::Plain,
            Block::Para(_) => NodeKind::Para,
            Block::LineBlock(_) => NodeKind::LineBlock,
            Block::CodeBlock(_) => NodeKind::CodeBlock,
            Block::RawBlock(_) => NodeKind::RawBlock,
            Block::BlockQuote(_) => NodeKind::BlockQuote,
            Block::OrderedList(_) => NodeKind::OrderedList,
            Block::BulletList(_) => NodeKind::BulletList,
            Block::DefinitionList(_) => NodeKind::DefinitionList,
            Block::Header(_) => NodeKind::Header,
            Block::HorizontalRule => NodeKind::HorizontalRule,
            Block::Table(_) => NodeKind::Table,
            Block::Figure(_) => NodeKind::Figure,
            Block::Div(_) => NodeKind::Div,
        }
    }

    /// Returns the kind of an inline.
    pub fn of_inline(inline: &Inline) -> NodeKind {
        match inline {
            Inline::Str(_) => NodeKind::Str,
            Inline::Emph(_) => NodeKind::Emph,
            Inline::Underline(_) => NodeKind::Underline,
            Inline::Strong(_) => NodeKind::Strong,
            Inline::Strikeout(_) => NodeKind::Strikeout,
            Inline::Superscript(_) => NodeKind::Superscript,
            Inline::Subscript(_) => NodeKind::Subscript,
            Inline::SmallCaps(_) => NodeKind::SmallCaps,
            Inline::Quoted(..) => NodeKind::Quoted,
            Inline::Cite(_) => NodeKind::Cite,
            Inline::Code(_) => NodeKind::Code,
            Inline::Space => NodeKind::Space,
            Inline::SoftBreak => NodeKind::SoftBreak,
            Inline::LineBreak => NodeKind::LineBreak,
            Inline::Math(..) => NodeKind::Math,
            Inline::RawInline(_) => NodeKind::RawInline,
            Inline::Link(_) => NodeKind::Link,
            Inline::Image(_) => NodeKind::Image,
            Inline::Note(_) => NodeKind::Note,
            Inline::Span(_) => NodeKind::Span,
        }
    }

    /// Returns `true` for a part of a block that is not a block or an
    /// inline: an item, a term, a cell, a caption or a line.
    pub fn is_part(self) -> bool {
        matches!(
            self,
            NodeKind::Item
                | NodeKind::DefItem
                | NodeKind::Term
                | NodeKind::Cell
                | NodeKind::Caption
                | NodeKind::Line
        )
    }

    /// Returns `true` for an inline kind.
    pub fn is_inline(self) -> bool {
        (NodeKind::Str..=NodeKind::Span).contains(&self)
    }

    /// Returns `true` when a record of kind `self` can describe a node of
    /// kind `node`. Later steps of a reader change some kinds: a tight list
    /// makes a `Para` a `Plain`, and an implicit figure makes a `Para` with
    /// one image a `Figure`.
    pub fn matches(self, node: NodeKind) -> bool {
        use NodeKind::{Figure, Para, Plain};
        self == node || matches!((self, node), (Para | Plain, Para | Plain | Figure))
    }
}

/// A reference to a node of a document, with the parts of blocks that are
/// not blocks themselves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NodeRef<'a> {
    /// A block.
    Block(&'a Block),
    /// An inline.
    Inline(&'a Inline),
    /// One item of a bullet or ordered list, or one definition of a
    /// definition list item.
    Item(&'a [Block]),
    /// One item of a definition list.
    DefItem(&'a (Vec<Inline>, Vec<Vec<Block>>)),
    /// The term of a definition list item.
    Term(&'a [Inline]),
    /// A table cell.
    Cell(&'a Cell),
    /// The caption of a table or a figure.
    Caption(&'a Caption),
    /// One line of a line block.
    Line(&'a [Inline]),
}

impl<'a> NodeRef<'a> {
    /// Returns the kind of the node.
    pub fn kind(self) -> NodeKind {
        match self {
            NodeRef::Block(block) => NodeKind::of_block(block),
            NodeRef::Inline(inline) => NodeKind::of_inline(inline),
            NodeRef::Item(_) => NodeKind::Item,
            NodeRef::DefItem(_) => NodeKind::DefItem,
            NodeRef::Term(_) => NodeKind::Term,
            NodeRef::Cell(_) => NodeKind::Cell,
            NodeRef::Caption(_) => NodeKind::Caption,
            NodeRef::Line(_) => NodeKind::Line,
        }
    }

    /// Returns the children of the node in path order.
    pub fn children(self) -> Vec<NodeRef<'a>> {
        fn blocks(list: &[Block]) -> Vec<NodeRef<'_>> {
            list.iter().map(NodeRef::Block).collect()
        }
        fn inlines(list: &[Inline]) -> Vec<NodeRef<'_>> {
            list.iter().map(NodeRef::Inline).collect()
        }
        match self {
            NodeRef::Block(block) => match block {
                Block::Plain(xs) | Block::Para(xs) => inlines(xs),
                Block::Header(b) => inlines(&b.2),
                Block::LineBlock(lines) => lines.iter().map(|l| NodeRef::Line(l)).collect(),
                Block::CodeBlock(_) | Block::RawBlock(_) | Block::HorizontalRule => Vec::new(),
                Block::BlockQuote(xs) => blocks(xs),
                Block::Div(b) => blocks(&b.1),
                Block::BulletList(items) => items.iter().map(|i| NodeRef::Item(i)).collect(),
                Block::OrderedList(b) => b.1.iter().map(|i| NodeRef::Item(i)).collect(),
                Block::DefinitionList(items) => items.iter().map(NodeRef::DefItem).collect(),
                Block::Table(table) => {
                    let mut out = vec![NodeRef::Caption(&table.caption)];
                    let rows = table
                        .head
                        .rows
                        .iter()
                        .chain(
                            table
                                .bodies
                                .iter()
                                .flat_map(|body| body.head.iter().chain(body.body.iter())),
                        )
                        .chain(table.foot.rows.iter());
                    out.extend(rows.flat_map(|row| row.cells.iter().map(NodeRef::Cell)));
                    out
                }
                Block::Figure(b) => {
                    let mut out = vec![NodeRef::Caption(&b.1)];
                    out.extend(b.2.iter().map(NodeRef::Block));
                    out
                }
            },
            NodeRef::Inline(inline) => match inline {
                Inline::Emph(xs)
                | Inline::Underline(xs)
                | Inline::Strong(xs)
                | Inline::Strikeout(xs)
                | Inline::Superscript(xs)
                | Inline::Subscript(xs)
                | Inline::SmallCaps(xs)
                | Inline::Quoted(_, xs) => inlines(xs),
                Inline::Cite(b) => inlines(&b.1),
                Inline::Link(b) | Inline::Image(b) => inlines(&b.1),
                Inline::Span(b) => inlines(&b.1),
                Inline::Note(xs) => blocks(xs),
                Inline::Str(_)
                | Inline::Code(_)
                | Inline::Space
                | Inline::SoftBreak
                | Inline::LineBreak
                | Inline::Math(..)
                | Inline::RawInline(_) => Vec::new(),
            },
            NodeRef::Item(xs) => blocks(xs),
            NodeRef::DefItem((term, defs)) => {
                let mut out = vec![NodeRef::Term(term)];
                out.extend(defs.iter().map(|d| NodeRef::Item(d)));
                out
            }
            NodeRef::Term(xs) | NodeRef::Line(xs) => inlines(xs),
            NodeRef::Cell(cell) => blocks(&cell.content),
            NodeRef::Caption(caption) => blocks(&caption.long),
        }
    }

    /// Returns the block, or `None` for another node.
    pub fn as_block(self) -> Option<&'a Block> {
        match self {
            NodeRef::Block(block) => Some(block),
            _ => None,
        }
    }

    /// Returns the inline, or `None` for another node.
    pub fn as_inline(self) -> Option<&'a Inline> {
        match self {
            NodeRef::Inline(inline) => Some(inline),
            _ => None,
        }
    }
}

/// Returns the node at a path in a list of top-level blocks. The root path
/// has no node.
pub fn resolve<'a>(blocks: &'a [Block], path: &NodePath) -> Option<NodeRef<'a>> {
    let (first, rest) = path.indices().split_first()?;
    let mut node = NodeRef::Block(blocks.get(*first as usize)?);
    for index in rest {
        node = *node.children().get(*index as usize)?;
    }
    Some(node)
}

/// Calls `visit` for each node of the blocks in document order, with its
/// path. `visit` returns `false` to skip the children of a node.
pub fn for_each_node<'a>(
    blocks: &'a [Block],
    visit: &mut dyn FnMut(&NodePath, NodeRef<'a>) -> bool,
) {
    let mut path = NodePath::root();
    let roots: Vec<NodeRef<'a>> = blocks.iter().map(NodeRef::Block).collect();
    visit_all(&roots, &mut path, visit);
}

fn visit_all<'a>(
    nodes: &[NodeRef<'a>],
    path: &mut NodePath,
    visit: &mut dyn FnMut(&NodePath, NodeRef<'a>) -> bool,
) {
    for (index, node) in nodes.iter().enumerate() {
        path.0.push(u32::try_from(index).unwrap_or(u32::MAX));
        if visit(path, *node) {
            visit_all(&node.children(), path, visit);
        }
        path.0.pop();
    }
}

/// One entry of a [`SourceMap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpanEntry {
    /// The kind of the node, to check the entry against a changed tree.
    pub kind: NodeKind,
    /// The source text of the node.
    pub span: SourceSpan,
}

/// The source span of each node that a reader recorded, by node path.
///
/// An empty map allocates nothing. The map is a side table: it does not
/// change the document or its JSON form.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceMap {
    entries: BTreeMap<NodePath, SpanEntry>,
}

impl SourceMap {
    /// Makes an empty map.
    pub fn new() -> Self {
        SourceMap::default()
    }

    /// Returns `true` when the map has no entry.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Records the span of a node and replaces an earlier span of the node.
    pub fn insert(&mut self, path: NodePath, kind: NodeKind, span: SourceSpan) {
        self.entries.insert(path, SpanEntry { kind, span });
    }

    /// Returns the span of a node.
    pub fn get(&self, path: &NodePath) -> Option<SourceSpan> {
        self.entries.get(path).map(|entry| entry.span)
    }

    /// Returns the entry of a node.
    pub fn entry(&self, path: &NodePath) -> Option<SpanEntry> {
        self.entries.get(path).copied()
    }

    /// Removes each entry.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Returns each path with its entry, in document order.
    pub fn iter(&self) -> impl Iterator<Item = (&NodePath, SpanEntry)> + '_ {
        self.entries.iter().map(|(path, entry)| (path, *entry))
    }

    /// Returns the span of a node, or else the span of its nearest ancestor
    /// with a span.
    pub fn get_or_ancestor(&self, path: &NodePath) -> Option<SourceSpan> {
        let mut current = Some(path.clone());
        while let Some(path) = current {
            if let Some(span) = self.get(&path) {
                return Some(span);
            }
            current = path.parent();
        }
        None
    }

    /// Returns the deepest node whose span holds `offset`. Among nodes of
    /// the same depth, the smallest span wins.
    pub fn node_at(&self, offset: u32) -> Option<(&NodePath, SpanEntry)> {
        self.iter()
            .filter(|(_, entry)| entry.span.contains(offset))
            .max_by(|(a, x), (b, y)| {
                a.depth()
                    .cmp(&b.depth())
                    .then_with(|| y.span.len().cmp(&x.span.len()))
            })
    }

    /// Removes the entries whose path has no node in `blocks`, or a node of
    /// another kind. Returns the number of removed entries. The function
    /// keeps an entry when a node of the same kind moved to its path. After a
    /// step that changes the tree, call [`SourceMap::follow`].
    pub fn retain_valid(&mut self, blocks: &[Block]) -> usize {
        let before = self.entries.len();
        self.entries.retain(|path, entry| {
            resolve(blocks, path).is_some_and(|node| entry.kind.matches(node.kind()))
        });
        before - self.entries.len()
    }

    /// Returns the entries whose span is outside `text` or splits a UTF-8
    /// character. A correct reader gives an empty list.
    pub fn invalid_spans(&self, text: &str) -> Vec<(NodePath, SourceSpan)> {
        self.iter()
            .filter(|(_, entry)| !entry.span.is_valid_in(text))
            .map(|(path, entry)| (path.clone(), entry.span))
            .collect()
    }
}

#[cfg(test)]
mod default_tests {
    use super::{LineCol, LineIndex};

    #[test]
    fn line_index_default_matches_empty_text() {
        let def = LineIndex::default();
        assert_eq!(def, LineIndex::new(""));
        assert_eq!(def.line_count(), 1);
        assert_eq!(def.line_col("", 0), Some(LineCol { line: 1, col: 1 }));
    }
}

#[cfg(test)]
mod tests;
