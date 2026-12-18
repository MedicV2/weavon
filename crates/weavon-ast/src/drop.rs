//! Teardown of a deep tree without recursion.
//!
//! The tree types use the derived `Drop`, which recurses one time for each
//! nested level. A tree with thousands of nested levels can overflow the
//! stack when it goes out of scope. [`drop_deep`] frees the same tree with an
//! explicit work list on the heap, so the stack depth stays constant.
//!
//! The tree types do not implement `Drop` themselves. A `Drop` impl on a type
//! forbids a move of a field out of a value of that type (error E0509), so it
//! would break code that destructures a `Block`, an `Inline`, a `MetaValue`,
//! a `Table` or a `Pandoc` by value.
//!
//! ```
//! use weavon_ast::{Block, drop_deep};
//!
//! let mut block = Block::HorizontalRule;
//! for _ in 0..10_000 {
//!     block = Block::BlockQuote(vec![block]);
//! }
//! drop_deep(block);
//! ```

use std::mem::take;

use crate::{Block, Caption, Citation, Inline, Meta, MetaValue, Pandoc, Row, Table};

/// A part of the tree that [`drop_deep`] can free without recursion.
///
/// The trait is sealed. `Pandoc`, `Meta`, `Block`, `Inline`, `MetaValue`,
/// `Table`, `Vec<Block>`, `Vec<Inline>` and `Vec<MetaValue>` implement it.
pub trait DropDeep: sealed::Detach {}

impl<T: sealed::Detach> DropDeep for T {}

mod sealed {
    /// Moves the nested containers of a node to a work list.
    pub trait Detach {
        /// After the call, the derived `Drop` of `self` does not recurse.
        fn detach(&mut self, work: &mut Work);
    }

    /// The work list of `drop_deep`.
    #[derive(Default)]
    pub struct Work {
        pub(super) lists: Vec<super::List>,
        pub(super) metas: Vec<crate::MetaValue>,
    }
}

use sealed::{Detach, Work};

enum List {
    Blocks(std::vec::IntoIter<Block>),
    Inlines(std::vec::IntoIter<Inline>),
}

enum Node {
    Block(Block),
    Inline(Inline),
}

/// Frees `value` with a work list on the heap instead of the call stack.
///
/// The stack depth of this function does not depend on the depth of the
/// tree. A leaf, or a container that holds only leaves, does not allocate.
pub fn drop_deep<T: DropDeep>(mut value: T) {
    let mut work = Work::default();
    value.detach(&mut work);
    drop(value);
    work.drain();
}

impl Work {
    fn drain(&mut self) {
        loop {
            let node = match self.lists.last_mut() {
                Some(List::Blocks(blocks)) => blocks.next().map(Node::Block),
                Some(List::Inlines(inlines)) => inlines.next().map(Node::Inline),
                None => match self.metas.pop() {
                    Some(mut meta) => {
                        meta.detach(self);
                        continue;
                    }
                    None => return,
                },
            };
            match node {
                Some(Node::Block(mut block)) => block.detach(self),
                Some(Node::Inline(mut inline)) => inline.detach(self),
                None => {
                    self.lists.pop();
                }
            }
        }
    }

    fn blocks(&mut self, blocks: &mut Vec<Block>) {
        if blocks.iter().any(block_has_containers) {
            self.lists.push(List::Blocks(take(blocks).into_iter()));
        }
    }

    fn inlines(&mut self, inlines: &mut Vec<Inline>) {
        if inlines.iter().any(inline_has_containers) {
            self.lists.push(List::Inlines(take(inlines).into_iter()));
        }
    }

    fn metas(&mut self, values: impl IntoIterator<Item = MetaValue>) {
        for value in values {
            if !matches!(value, MetaValue::MetaBool(_) | MetaValue::MetaString(_)) {
                self.metas.push(value);
            }
        }
    }

    fn caption(&mut self, caption: &mut Caption) {
        if let Some(short) = &mut caption.short {
            self.inlines(short);
        }
        self.blocks(&mut caption.long);
    }

    fn rows(&mut self, rows: &mut [Row]) {
        for row in rows {
            for cell in &mut row.cells {
                self.blocks(&mut cell.content);
            }
        }
    }

    fn citations(&mut self, citations: &mut [Citation]) {
        for citation in citations {
            self.inlines(&mut citation.prefix);
            self.inlines(&mut citation.suffix);
        }
    }
}

/// Returns `false` when the derived `Drop` of `block` cannot recurse into a
/// nested container.
fn block_has_containers(block: &Block) -> bool {
    match block {
        Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => false,
        Block::Plain(inlines) | Block::Para(inlines) => inlines.iter().any(inline_has_containers),
        Block::Header(b) => b.2.iter().any(inline_has_containers),
        _ => true,
    }
}

/// Returns `false` when the derived `Drop` of `inline` cannot recurse into a
/// nested container.
fn inline_has_containers(inline: &Inline) -> bool {
    !matches!(
        inline,
        Inline::Str(_)
            | Inline::Code(..)
            | Inline::Space
            | Inline::SoftBreak
            | Inline::LineBreak
            | Inline::Math(..)
            | Inline::RawInline(..)
    )
}

impl Detach for Block {
    fn detach(&mut self, work: &mut Work) {
        match self {
            Block::Plain(inlines) | Block::Para(inlines) => work.inlines(inlines),
            Block::Header(b) => work.inlines(&mut b.2),
            Block::LineBlock(lines) => lines.iter_mut().for_each(|line| work.inlines(line)),
            Block::BlockQuote(blocks) => work.blocks(blocks),
            Block::Div(b) => work.blocks(&mut b.1),
            Block::OrderedList(b) => b.1.iter_mut().for_each(|item| work.blocks(item)),
            Block::BulletList(items) => {
                items.iter_mut().for_each(|item| work.blocks(item));
            }
            Block::DefinitionList(items) => {
                for (term, definitions) in items {
                    work.inlines(term);
                    definitions.iter_mut().for_each(|d| work.blocks(d));
                }
            }
            Block::Table(table) => table.detach(work),
            Block::Figure(b) => {
                work.caption(&mut b.1);
                work.blocks(&mut b.2);
            }
            Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => {}
        }
    }
}

impl Detach for Inline {
    fn detach(&mut self, work: &mut Work) {
        match self {
            Inline::Emph(inlines)
            | Inline::Underline(inlines)
            | Inline::Strong(inlines)
            | Inline::Strikeout(inlines)
            | Inline::Superscript(inlines)
            | Inline::Subscript(inlines)
            | Inline::SmallCaps(inlines)
            | Inline::Quoted(_, inlines) => work.inlines(inlines),
            Inline::Link(b) | Inline::Image(b) => work.inlines(&mut b.1),
            Inline::Span(b) => work.inlines(&mut b.1),
            Inline::Cite(b) => {
                work.citations(&mut b.0);
                work.inlines(&mut b.1);
            }
            Inline::Note(blocks) => work.blocks(blocks),
            Inline::Str(_)
            | Inline::Code(..)
            | Inline::Space
            | Inline::SoftBreak
            | Inline::LineBreak
            | Inline::Math(..)
            | Inline::RawInline(..) => {}
        }
    }
}

impl Detach for MetaValue {
    fn detach(&mut self, work: &mut Work) {
        match self {
            MetaValue::MetaMap(map) => work.metas(take(map).into_values()),
            MetaValue::MetaList(list) => work.metas(take(list)),
            MetaValue::MetaInlines(inlines) => work.inlines(inlines),
            MetaValue::MetaBlocks(blocks) => work.blocks(blocks),
            MetaValue::MetaBool(_) | MetaValue::MetaString(_) => {}
        }
    }
}

impl Detach for Table {
    fn detach(&mut self, work: &mut Work) {
        work.caption(&mut self.caption);
        work.rows(&mut self.head.rows);
        for body in &mut self.bodies {
            work.rows(&mut body.head);
            work.rows(&mut body.body);
        }
        work.rows(&mut self.foot.rows);
    }
}

impl Detach for Meta {
    fn detach(&mut self, work: &mut Work) {
        work.metas(take(&mut self.0).into_values());
    }
}

impl Detach for Pandoc {
    fn detach(&mut self, work: &mut Work) {
        self.meta.detach(work);
        work.blocks(&mut self.blocks);
    }
}

impl Detach for Vec<Block> {
    fn detach(&mut self, work: &mut Work) {
        work.blocks(self);
    }
}

impl Detach for Vec<Inline> {
    fn detach(&mut self, work: &mut Work) {
        work.inlines(self);
    }
}

impl Detach for Vec<MetaValue> {
    fn detach(&mut self, work: &mut Work) {
        work.metas(take(self));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cell, TableBody};

    const STACK: usize = 2 * 1024 * 1024;

    fn on_small_stack(f: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(f)
            .unwrap()
            .join()
            .unwrap();
    }

    fn nested_tables(depth: usize) -> Block {
        let mut block = Block::Para(vec![Inline::Str("x".into())]);
        for _ in 0..depth {
            let cell = Cell {
                content: vec![block],
                ..Cell::default()
            };
            block = Block::Table(Box::new(Table {
                bodies: vec![TableBody {
                    body: vec![Row {
                        cells: vec![cell],
                        ..Row::default()
                    }],
                    ..TableBody::default()
                }],
                ..Table::default()
            }));
        }
        block
    }

    #[test]
    fn deep_trees_drop_on_a_2_mib_stack() {
        on_small_stack(|| {
            let mut quote = Block::HorizontalRule;
            for _ in 0..5_000 {
                quote = Block::BlockQuote(vec![quote]);
            }
            drop_deep(quote);

            let mut emph = Inline::Str("x".into());
            for _ in 0..5_000 {
                emph = Inline::Emph(vec![emph]);
            }
            drop_deep(emph);

            let mut list = MetaValue::MetaBool(true);
            for _ in 0..5_000 {
                list = MetaValue::MetaList(vec![list]);
            }
            drop_deep(list);

            drop_deep(nested_tables(1_000));
        });
    }

    #[test]
    fn a_deep_document_drops_on_a_2_mib_stack() {
        on_small_stack(|| {
            let mut note = Inline::Str("x".into());
            for _ in 0..2_000 {
                note = Inline::Note(vec![Block::Para(vec![note])]);
            }
            let mut map = MetaValue::MetaInlines(vec![note]);
            for _ in 0..2_000 {
                map = MetaValue::MetaMap([("k".into(), map)].into());
            }
            let mut doc = Pandoc::default();
            doc.meta.insert("deep", map);
            doc.blocks = vec![nested_tables(500)];
            drop_deep(doc);
        });
    }

    #[test]
    fn leaves_and_flat_containers_need_no_work_list() {
        let mut para = Block::Para(vec![Inline::Str("a".into()), Inline::Space]);
        let mut work = Work::default();
        para.detach(&mut work);
        assert_eq!(work.lists.capacity(), 0);
    }
}
