//! The preorder of a document tree, with the key of each node.
//!
//! [`nodes`] lists each block, each definition term and each meta value of a
//! document in preorder, with an explicit stack, so a deep tree does not use
//! the call stack. The scene builds its key mirror from the reader document
//! with this function, and `weavon-align` lists the filtered document with
//! the same function, so the two lists have the same shape.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::mem::discriminant;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::align::{KeyHasher, NoteBodies, StructuralHash};
use weavon_ast::{Block, Inline, MetaValue, Pandoc, Row, Table, Text};

use crate::ids::BlockKey;
use crate::style::Role;

/// A path from the top of a document to a block, a term or a cell.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TreePath(Vec<TreeStep>);

impl TreePath {
    /// The block at `index` of `doc.blocks`.
    pub fn top(index: u32) -> Self {
        Self(vec![TreeStep {
            slot: Slot::Top,
            index,
        }])
    }

    /// The child at `index` of `slot` of the node at this path.
    pub fn child(mut self, slot: Slot, index: u32) -> Self {
        self.0.push(TreeStep { slot, index });
        self
    }

    /// The steps from the top of the document to the node.
    pub fn steps(&self) -> &[TreeStep] {
        &self.0
    }
}

/// One step of a [`TreePath`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TreeStep {
    /// The slot of the parent.
    pub slot: Slot,
    /// The index in the slot.
    pub index: u32,
}

impl TreeStep {
    /// A step.
    pub fn new(slot: Slot, index: u32) -> Self {
        Self { slot, index }
    }
}

/// A place in a node that holds child nodes.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    /// `doc.blocks`.
    Top,
    /// The blocks of a `BlockQuote`, a `Div`, the body of a `Figure`, or a
    /// `MetaBlocks` value.
    Blocks,
    /// An item of a list, or an item of a `MetaList` value.
    Item {
        /// The index of the item in the list.
        item: u32,
    },
    /// A cell of a table. `row` counts the rows of the head, of each body
    /// (its head rows, then its body rows) and of the foot in order. `col`
    /// is the index in `Row.cells`, not a grid column.
    Cell {
        /// The index of the row in the table.
        row: u32,
        /// The cell of the row.
        col: u32,
    },
    /// The long caption of a table or a figure.
    Caption,
    /// The term of a definition list item. It holds one term node.
    Term {
        /// The index of the item in the definition list.
        item: u32,
    },
    /// A definition of a definition list item.
    Definition {
        /// The index of the item in the definition list.
        item: u32,
        /// The definition.
        def: u32,
    },
    /// The body of the `note`-th `Note` of a leaf, in inline order.
    Note {
        /// The index of the `Note` in the leaf, from 0.
        note: u32,
    },
    /// A meta value: a root of `doc.meta`, or an entry of a `MetaMap`, at
    /// its index in key order.
    Meta {
        /// The index of the key.
        key: u32,
    },
}

/// A cell of a Pandoc table, in the coordinates of [`Slot::Cell`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PandocCell {
    /// The index of the row, as [`Slot::Cell`] counts it.
    pub row: u32,
    /// The index in `Row.cells`.
    pub col: u32,
}

impl PandocCell {
    /// A cell.
    pub fn new(row: u32, col: u32) -> Self {
        Self { row, col }
    }
}

/// A path to a meta value.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MetaPath {
    /// The key in `doc.meta`.
    pub key: Text,
    /// The steps in the value.
    pub steps: Vec<MetaStep>,
}

impl MetaPath {
    /// The value of a key of `doc.meta`.
    pub fn key(key: impl Into<Text>) -> Self {
        Self {
            key: key.into(),
            steps: Vec::new(),
        }
    }

    /// The path with one more step.
    pub fn step(mut self, step: MetaStep) -> Self {
        self.steps.push(step);
        self
    }
}

/// One step of a [`MetaPath`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MetaStep {
    /// An item of a `MetaList`.
    Index {
        /// The index of the item in the `MetaList`.
        index: u32,
    },
    /// An entry of a `MetaMap`.
    Key {
        /// The key of the entry in the `MetaMap`.
        key: Text,
    },
    /// A block of a `MetaBlocks` value, or a child of such a block.
    Block {
        /// The step from the `MetaBlocks` value or from its block.
        step: TreeStep,
    },
}

/// What a node of the preorder is.
#[derive(Debug, Clone, Copy)]
pub enum NodeRef<'a> {
    /// A block of the document.
    Block(&'a Block),
    /// The term of a definition list item.
    Term(&'a [Inline]),
    /// A meta value.
    Meta(&'a MetaValue),
}

/// The kind of a node, with no reference to the tree.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// A block of the document.
    Block,
    /// The term of a definition list item.
    Term,
    /// A meta value.
    Meta,
}

/// A node of the preorder.
#[derive(Debug, Clone)]
pub struct TreeNode<'a> {
    /// The block, the term or the meta value.
    pub node: NodeRef<'a>,
    /// The index of the parent node.
    pub parent: Option<u32>,
    /// The slot of the parent that holds the node.
    pub slot: Slot,
    /// The index in the slot.
    pub index: u32,
    /// The index after the last node of the subtree.
    pub end: u32,
    /// The key of the subtree.
    pub key: BlockKey,
    /// The kind of source format that fits the node.
    pub role: Role,
    /// The `custom-style` attribute of a `Div`.
    pub custom_style: Option<&'a str>,
}

impl TreeNode<'_> {
    /// The kind of the node.
    pub fn kind(&self) -> NodeKind {
        match self.node {
            NodeRef::Block(_) => NodeKind::Block,
            NodeRef::Term(_) => NodeKind::Term,
            NodeRef::Meta(_) => NodeKind::Meta,
        }
    }

    /// `true` for a `Div` with no `custom-style`. Its children take its
    /// place in a sequence.
    pub fn is_transparent(&self) -> bool {
        matches!(self.node, NodeRef::Block(Block::Div(_))) && self.custom_style.is_none()
    }

    /// The inlines of a leaf with inline content.
    pub fn inlines(&self) -> Option<&[Inline]> {
        match self.node {
            NodeRef::Block(Block::Para(inlines) | Block::Plain(inlines)) => Some(inlines),
            NodeRef::Block(Block::Header(b)) => Some(&b.2),
            NodeRef::Term(inlines) => Some(inlines),
            NodeRef::Meta(MetaValue::MetaInlines(inlines)) => Some(inlines),
            _ => None,
        }
    }

    /// `true` for a node whose content is text and inlines, not child
    /// blocks other than note bodies.
    pub fn is_leaf(&self) -> bool {
        match self.node {
            NodeRef::Block(block) => matches!(
                block,
                Block::Para(_)
                    | Block::Plain(_)
                    | Block::Header(_)
                    | Block::CodeBlock(_)
                    | Block::RawBlock(_)
                    | Block::LineBlock(_)
                    | Block::HorizontalRule
            ),
            NodeRef::Term(_) => true,
            NodeRef::Meta(value) => matches!(
                value,
                MetaValue::MetaInlines(_) | MetaValue::MetaString(_) | MetaValue::MetaBool(_)
            ),
        }
    }
}

/// The children of `index` in order.
pub fn children<'n>(nodes: &'n [TreeNode<'_>], index: u32) -> impl Iterator<Item = u32> + 'n {
    let end = nodes.at(index as usize).end;
    let mut next = index + 1;
    std::iter::from_fn(move || {
        if next >= end {
            return None;
        }
        let child = next;
        next = nodes.at(child as usize).end;
        Some(child)
    })
}

/// The `custom-style` attribute of an attribute list.
pub fn custom_style(attributes: &[(Text, Text)]) -> Option<&str> {
    attributes
        .iter()
        .find(|(key, _)| key == "custom-style")
        .map(|(_, value)| value.as_str())
}

type Pending<'a> = (NodeRef<'a>, Option<u32>, Slot, u32, Role);

/// Each block, term and meta value of `doc` in preorder: the blocks first,
/// then the meta values in key order.
pub fn nodes(doc: &Pandoc) -> Vec<TreeNode<'_>> {
    let mut out: Vec<TreeNode<'_>> = Vec::new();
    let mut stack: Vec<Pending<'_>> = Vec::new();
    for (key, (name, value)) in doc.meta.0.iter().enumerate().rev() {
        let slot = Slot::Meta { key: key as u32 };
        stack.push((NodeRef::Meta(value), None, slot, 0, meta_role(name)));
    }
    for (index, block) in doc.blocks.iter().enumerate().rev() {
        stack.push((
            NodeRef::Block(block),
            None,
            Slot::Top,
            index as u32,
            Role::of(block),
        ));
    }
    let mut children: Vec<Pending<'_>> = Vec::new();
    while let Some((node, parent, slot, index, role)) = stack.pop() {
        let me = out.len() as u32;
        let custom = match node {
            NodeRef::Block(Block::Div(b)) => custom_style(&b.0.attributes),
            _ => None,
        };
        out.push(TreeNode {
            node,
            parent,
            slot,
            index,
            end: me + 1,
            key: BlockKey(0),
            role,
            custom_style: custom,
        });
        children.clear();
        push_children(node, me, role, &mut children);
        stack.extend(children.drain(..).rev());
    }
    for i in (0..out.len()).rev() {
        if let Some(parent) = out.at(i).parent {
            let end = out.at(i).end;
            let parent = out.at_mut(parent as usize);
            parent.end = parent.end.max(end);
        }
    }
    for i in (0..out.len()).rev() {
        let mut hasher = KeyHasher::new(NoteBodies::Mark);
        own_hash(out.at(i), &mut hasher);
        for child in self::children(&out, i as u32) {
            let child = out.at(child as usize);
            if matches!(child.slot, Slot::Note { .. }) {
                continue;
            }
            child.slot.hash(&mut hasher);
            child.key.0.hash(&mut hasher);
        }
        out[i].key = BlockKey(hasher.finish());
    }
    out
}

fn meta_role(name: &str) -> Role {
    weavon_ast::match_name! { name,
        "title" => Role::Title,
        "subtitle" => Role::Subtitle,
        "author" => Role::Author,
        "date" => Role::Date,
        "abstract" => Role::Abstract,
        _ => Role::Body,
    }
}

fn push_children<'a>(node: NodeRef<'a>, me: u32, role: Role, out: &mut Vec<Pending<'a>>) {
    let parent = Some(me);
    let blocks = |out: &mut Vec<Pending<'a>>, blocks: &'a [Block], slot: Slot| {
        for (index, block) in blocks.iter().enumerate() {
            out.push((
                NodeRef::Block(block),
                parent,
                slot,
                index as u32,
                Role::of(block),
            ));
        }
    };
    match node {
        NodeRef::Block(block) => match block {
            Block::BlockQuote(children) => blocks(out, children, Slot::Blocks),
            Block::Div(b) => blocks(out, &b.1, Slot::Blocks),
            Block::BulletList(items) => {
                for (item, children) in items.iter().enumerate() {
                    blocks(out, children, Slot::Item { item: item as u32 });
                }
            }
            Block::OrderedList(b) => {
                for (item, children) in b.1.iter().enumerate() {
                    blocks(out, children, Slot::Item { item: item as u32 });
                }
            }
            Block::DefinitionList(items) => {
                for (item, (term, defs)) in items.iter().enumerate() {
                    let item = item as u32;
                    out.push((
                        NodeRef::Term(term),
                        parent,
                        Slot::Term { item },
                        0,
                        Role::Body,
                    ));
                    for (def, children) in defs.iter().enumerate() {
                        let def = def as u32;
                        blocks(out, children, Slot::Definition { item, def });
                    }
                }
            }
            Block::Table(table) => {
                blocks(out, &table.caption.long, Slot::Caption);
                for (row, cells) in table_rows(table).enumerate() {
                    for (col, cell) in cells.cells.iter().enumerate() {
                        let slot = Slot::Cell {
                            row: row as u32,
                            col: col as u32,
                        };
                        blocks(out, &cell.content, slot);
                    }
                }
            }
            Block::Figure(b) => {
                blocks(out, &b.1.long, Slot::Caption);
                blocks(out, &b.2, Slot::Blocks);
            }
            Block::Para(inlines) | Block::Plain(inlines) => note_bodies(inlines, me, out),
            Block::Header(b) => note_bodies(&b.2, me, out),
            Block::LineBlock(lines) => {
                let mut note = 0;
                for line in lines {
                    note = note_bodies_from(line, me, note, out);
                }
            }
            Block::CodeBlock(_) | Block::RawBlock(_) | Block::HorizontalRule => {}
        },
        NodeRef::Term(inlines) => note_bodies(inlines, me, out),
        NodeRef::Meta(value) => match value {
            MetaValue::MetaInlines(inlines) => note_bodies(inlines, me, out),
            MetaValue::MetaBlocks(children) => blocks(out, children, Slot::Blocks),
            MetaValue::MetaList(items) => {
                for (item, value) in items.iter().enumerate() {
                    let slot = Slot::Item { item: item as u32 };
                    out.push((NodeRef::Meta(value), parent, slot, 0, role));
                }
            }
            MetaValue::MetaMap(map) => {
                for (key, (_, value)) in map.iter().enumerate() {
                    let slot = Slot::Meta { key: key as u32 };
                    out.push((NodeRef::Meta(value), parent, slot, 0, Role::Body));
                }
            }
            MetaValue::MetaBool(_) | MetaValue::MetaString(_) => {}
        },
    }
}

/// The rows of a table in the order of [`Slot::Cell`].
pub fn table_rows(table: &Table) -> impl Iterator<Item = &Row> {
    table
        .head
        .rows
        .iter()
        .chain(
            table
                .bodies
                .iter()
                .flat_map(|body| body.head.iter().chain(body.body.iter())),
        )
        .chain(table.foot.rows.iter())
}

/// The number of cells of each row of a table, in the order of
/// [`Slot::Cell`].
pub fn table_shape(table: &Table) -> Vec<u32> {
    table_rows(table)
        .map(|row| u32::try_from(row.cells.len()).unwrap_or(u32::MAX))
        .collect()
}

fn note_bodies<'a>(inlines: &'a [Inline], me: u32, out: &mut Vec<Pending<'a>>) {
    note_bodies_from(inlines, me, 0, out);
}

fn note_bodies_from<'a>(
    inlines: &'a [Inline],
    me: u32,
    mut note: u32,
    out: &mut Vec<Pending<'a>>,
) -> u32 {
    let mut stack: Vec<std::slice::Iter<'a, Inline>> = vec![inlines.iter()];
    while let Some(top) = stack.last_mut() {
        let Some(inline) = top.next() else {
            stack.pop();
            continue;
        };
        match inline {
            Inline::Note(blocks) => {
                let slot = Slot::Note { note };
                for (index, block) in blocks.iter().enumerate() {
                    out.push((
                        NodeRef::Block(block),
                        Some(me),
                        slot,
                        index as u32,
                        Role::of(block),
                    ));
                }
                note += 1;
            }
            other => {
                if let Some(children) = inline_children(other) {
                    stack.push(children.iter());
                }
            }
        }
    }
    note
}

/// The child inlines of an inline, with no `Note` body.
pub fn inline_children(inline: &Inline) -> Option<&[Inline]> {
    match inline {
        Inline::Emph(c)
        | Inline::Underline(c)
        | Inline::Strong(c)
        | Inline::Strikeout(c)
        | Inline::Superscript(c)
        | Inline::Subscript(c)
        | Inline::SmallCaps(c)
        | Inline::Quoted(_, c) => Some(c),
        Inline::Cite(b) => Some(&b.1),
        Inline::Link(b) | Inline::Image(b) => Some(&b.1),
        Inline::Span(b) => Some(&b.1),
        _ => None,
    }
}

fn own_hash(node: &TreeNode<'_>, state: &mut KeyHasher) {
    node.kind().hash(state);
    match node.node {
        NodeRef::Block(block) => {
            discriminant(block).hash(state);
            match block {
                Block::Plain(inlines) | Block::Para(inlines) => inlines.structural_hash(state),
                Block::LineBlock(lines) => lines.structural_hash(state),
                Block::CodeBlock(b) => {
                    b.0.hash(state);
                    b.1.hash(state);
                }
                Block::RawBlock(b) => {
                    b.0.structural_hash(state);
                    b.1.hash(state);
                }
                Block::Header(b) => {
                    b.0.hash(state);
                    b.1.hash(state);
                    b.2.structural_hash(state);
                }
                Block::OrderedList(b) => {
                    b.0.hash(state);
                    b.1.len().hash(state);
                }
                Block::BulletList(items) => items.len().hash(state),
                Block::DefinitionList(items) => {
                    items.len().hash(state);
                    for (_, defs) in items {
                        defs.len().hash(state);
                    }
                }
                Block::Table(table) => {
                    table.attr.hash(state);
                    table.caption.short.structural_hash(state);
                    table.col_specs.structural_hash(state);
                    table.head.attr.hash(state);
                    for body in &table.bodies {
                        body.attr.hash(state);
                        body.row_head_columns.hash(state);
                        body.head.len().hash(state);
                    }
                    table.foot.attr.hash(state);
                    for row in table_rows(table) {
                        row.attr.hash(state);
                        row.cells.len().hash(state);
                        for cell in &row.cells {
                            cell.attr.hash(state);
                            cell.align.hash(state);
                            cell.row_span.hash(state);
                            cell.col_span.hash(state);
                        }
                    }
                }
                Block::Figure(b) => {
                    b.0.hash(state);
                    b.1.short.structural_hash(state);
                }
                Block::Div(b) => b.0.hash(state),
                Block::BlockQuote(_) | Block::HorizontalRule => {}
            }
        }
        NodeRef::Term(inlines) => inlines.structural_hash(state),
        NodeRef::Meta(value) => {
            discriminant(value).hash(state);
            match value {
                MetaValue::MetaInlines(inlines) => inlines.structural_hash(state),
                MetaValue::MetaString(text) => text.hash(state),
                MetaValue::MetaBool(flag) => flag.hash(state),
                MetaValue::MetaList(items) => items.len().hash(state),
                MetaValue::MetaMap(map) => {
                    for key in map.keys() {
                        key.hash(state);
                    }
                }
                MetaValue::MetaBlocks(blocks) => blocks.len().hash(state),
            }
        }
    }
}

pub(crate) struct PathIndex(HashMap<(u32, Slot, u32), u32>);

impl PathIndex {
    pub(crate) fn new(nodes: &[TreeNode<'_>]) -> Self {
        let map = nodes
            .iter()
            .enumerate()
            .map(|(i, node)| {
                let parent = node.parent.map_or(0, |p| p + 1);
                ((parent, node.slot, node.index), i as u32)
            })
            .collect();
        Self(map)
    }

    pub(crate) fn find(&self, parent: Option<u32>, step: TreeStep) -> Option<u32> {
        let parent = parent.map_or(0, |p| p + 1);
        self.0.get(&(parent, step.slot, step.index)).copied()
    }

    pub(crate) fn resolve(&self, path: &TreePath) -> Option<u32> {
        let mut at = None;
        for step in path.steps() {
            at = Some(self.find(at, *step)?);
        }
        at
    }

    pub(crate) fn resolve_meta(&self, doc: &Pandoc, path: &MetaPath) -> Option<u32> {
        let key = doc.meta.0.keys().position(|k| *k == path.key)?;
        let mut at = self.find(None, TreeStep::new(Slot::Meta { key: key as u32 }, 0))?;
        let mut value = doc.meta.0.get(&path.key);
        for step in &path.steps {
            let next = match (step, value) {
                (MetaStep::Index { index }, Some(MetaValue::MetaList(items))) => {
                    value = items.get(*index as usize);
                    TreeStep::new(Slot::Item { item: *index }, 0)
                }
                (MetaStep::Key { key }, Some(MetaValue::MetaMap(map))) => {
                    let index = map.keys().position(|k| k == key)?;
                    value = map.get(key);
                    TreeStep::new(Slot::Meta { key: index as u32 }, 0)
                }
                (MetaStep::Block { step }, _) => {
                    value = None;
                    *step
                }
                _ => return None,
            };
            at = self.find(Some(at), next)?;
        }
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_ast::Attr;

    fn para(text: &str) -> Block {
        Block::Para(vec![Inline::Str(text.into())])
    }

    #[test]
    fn nodes_are_in_preorder_with_the_end_of_each_subtree() {
        let doc = Pandoc {
            meta: Default::default(),
            blocks: vec![
                para("a"),
                Block::BlockQuote(vec![para("b"), Block::BulletList(vec![vec![para("c")]])]),
                para("d"),
            ],
        };
        let nodes = nodes(&doc);
        let ends: Vec<u32> = nodes.iter().map(|n| n.end).collect();
        assert_eq!(ends, [1, 5, 3, 5, 5, 6]);
        assert_eq!(nodes[4].slot, Slot::Item { item: 0 });
        assert_eq!(children(&nodes, 1).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn a_note_edit_keeps_the_key_of_its_host_and_changes_the_note_body() {
        let host = |note: &str| {
            Block::Para(vec![
                Inline::Str("Host".into()),
                Inline::Note(vec![para(note)]),
            ])
        };
        let one = Pandoc {
            meta: Default::default(),
            blocks: vec![host("x")],
        };
        let two = Pandoc {
            meta: Default::default(),
            blocks: vec![host("y")],
        };
        let (a, b) = (nodes(&one), nodes(&two));
        assert_eq!(a.len(), 2);
        assert_eq!(a[1].slot, Slot::Note { note: 0 });
        assert_ne!(a[1].key, b[1].key);
        assert_eq!(a[0].key, b[0].key);
    }

    #[test]
    fn a_div_with_no_custom_style_is_transparent() {
        let plain = Block::div(Attr::default(), vec![para("a")]);
        let styled = Block::div(
            Attr {
                attributes: vec![("custom-style".into(), "Callout".into())],
                ..Attr::default()
            },
            vec![para("a")],
        );
        let doc = Pandoc {
            meta: Default::default(),
            blocks: vec![plain, styled],
        };
        let nodes = nodes(&doc);
        assert!(nodes[0].is_transparent());
        assert!(!nodes[2].is_transparent());
        assert_eq!(nodes[2].custom_style, Some("Callout"));
    }

    #[test]
    fn a_path_and_a_meta_path_find_their_node() {
        let mut doc = Pandoc {
            meta: Default::default(),
            blocks: vec![Block::BlockQuote(vec![para("a"), para("b")])],
        };
        doc.meta.0.insert(
            "author".into(),
            MetaValue::MetaList(vec![
                MetaValue::MetaInlines(vec![Inline::Str("A".into())]),
                MetaValue::MetaInlines(vec![Inline::Str("B".into())]),
            ]),
        );
        let nodes = nodes(&doc);
        let index = PathIndex::new(&nodes);
        let path = TreePath::top(0).child(Slot::Blocks, 1);
        assert_eq!(index.resolve(&path), Some(2));
        assert_eq!(index.resolve(&TreePath::top(1)), None);
        let meta = MetaPath::key("author").step(MetaStep::Index { index: 1 });
        let found = index.resolve_meta(&doc, &meta);
        assert_eq!(found, Some(5));
        assert_eq!(nodes[5].role, Role::Author);
    }
}
