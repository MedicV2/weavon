//! The application of a Lua filter to a document or to a part of it.
//!
//! Sources: the traversal rules of `doc/lua-filters.md` of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, the
//! files `Marshal/Filter.hs` and `Marshal/Shared.hs` of `pandoc-lua-marshal`
//! 0.3.2.1 (MIT), and the oracle matrix `tests/replay/walk.txt`, which
//! also gives the order of the nodes. No file of `pandoc-types` is a source
//! of this module or of its submodules.
//!
//! A typewise walk makes four passes over the tree, each from the leaves to
//! the root: the inline element functions, `Inlines`, the block element
//! functions, `Blocks`. Then `Meta` and `Pandoc` run. A topdown walk makes
//! one pass from the root: the function of a list or an element runs before
//! the walk enters it, and `false` as the second result stops the descent.
//!
//! Walks operate directly on the copy-on-write shared tree (`crate::tree`):
//! unchanged callbacks and unchanged subtrees do zero cloning and zero parent
//! rebuilding, so traversing a deep tree stays linear in node count.

use mlua::{Function, MultiValue, ObjectLike, Value};
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Block, Caption, Inline, Meta, MetaValue, Pandoc, Row};

use crate::object::{Node, cache_of, with_node};
use crate::peek::{Cx, Peek, PeekError, depth_message, lua_type_name};
use crate::push;
use crate::tree::{
    SBlock, SBlockKind, SCaption, SCaptionData, SCell, SCellData, SCitation, SCitationData,
    SInline, SInlineKind, SMeta, SMetaValue, SPandoc, SPandocData, SRow, SRowData, STable,
    STableBody, STableBodyData, STableFoot, STableHead, STableSectionData, Stats, blocks_stats,
    inlines_stats,
};

mod children;
mod traversal;

use children::{
    WalkBlocksFn, WalkInlinesFn, walk_block_children, walk_cell, walk_inline_children, walk_row,
};
use traversal::{bottom_up_blocks, bottom_up_inlines, top_down_blocks, top_down_inlines};

/// How a filter walks the tree: the field `traverse` of the filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    Typewise,
    Topdown,
}

/// The four passes of a typewise walk, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pass {
    InlineElements,
    InlineLists,
    BlockElements,
    BlockLists,
}

const PASSES: [Pass; 4] = [
    Pass::InlineElements,
    Pass::InlineLists,
    Pass::BlockElements,
    Pass::BlockLists,
];

/// One filter: its traversal order and each field whose value is a Lua
/// function and whose name is a filter function name.
pub(crate) struct Filter {
    order: Order,
    functions: Vec<(&'static str, Function)>,
    has_blocks: bool,
    has_inlines: bool,
}

impl Filter {
    /// Reads a filter. Lua indexes the value, as `lua_getfield` does: a
    /// table or a userdata value with `__index` can be a filter, a string
    /// is an empty filter, and each other value gives the error of Lua.
    pub(crate) fn peek(value: &Value) -> Peek<Filter> {
        let get = |key: &str| -> Peek<Value> {
            match value {
                Value::Table(table) => Ok(crate::push::get_value(table, key)?),
                Value::UserData(userdata) => Ok(userdata.get::<Value>(key)?),
                Value::String(_) => Ok(Value::Nil),
                other => Err(PeekError::throw(weavon_ast::join_text!(
                    "attempt to index a ",
                    lua_type_name(other),
                    " value"
                ))),
            }
        };
        let order = match get("traverse")? {
            Value::String(text) if text.as_bytes() == b"topdown" => Order::Topdown,
            _ => Order::Typewise,
        };
        let mut functions = Vec::new();
        let mut has_blocks = false;
        let mut has_inlines = false;
        for (idx, name) in crate::chunks::lookup_order().split(' ').enumerate() {
            if let Value::Function(function) = get(name)? {
                if idx < 14 || name == "Block" {
                    has_blocks = true;
                } else if idx < 34 || name == "Inline" {
                    has_inlines = true;
                }
                functions.push((name, function));
            }
        }
        Ok(Filter {
            order,
            functions,
            has_blocks,
            has_inlines,
        })
    }

    fn function(&self, name: &str) -> Option<&Function> {
        self.functions
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, f)| f)
    }

    fn for_inline(&self, inline: &SInline) -> Option<&Function> {
        self.function(inline.tag())
            .or_else(|| self.function("Inline"))
    }

    fn for_block(&self, block: &SBlock) -> Option<&Function> {
        self.function(block.tag())
            .or_else(|| self.function("Block"))
    }

    fn runs(&self, pass: Pass) -> bool {
        match pass {
            Pass::InlineElements => self.has_inlines,
            Pass::InlineLists => self.function("Inlines").is_some(),
            Pass::BlockElements => self.has_blocks,
            Pass::BlockLists => self.function("Blocks").is_some(),
        }
    }
}

/// The part of a tree that a `walk` method or a filter changes.
pub(crate) enum Subject<'a> {
    Inline(&'a mut SInline),
    Block(&'a mut SBlock),
    Inlines(&'a mut Vec<SInline>),
    Blocks(&'a mut Vec<SBlock>),
    Cell(&'a mut SCell),
    Row(&'a mut SRow),
}

/// A list of a raw `weavon_ast` tree, for validating untrusted input before
/// converting to `crate::tree`.
enum ListRef<'a> {
    Inlines(&'a [Inline]),
    Blocks(&'a [Block]),
}

fn inline_lists(inline: &Inline) -> Vec<ListRef<'_>> {
    match inline {
        Inline::Emph(content)
        | Inline::Underline(content)
        | Inline::Strong(content)
        | Inline::Strikeout(content)
        | Inline::Superscript(content)
        | Inline::Subscript(content)
        | Inline::SmallCaps(content)
        | Inline::Quoted(_, content) => vec![ListRef::Inlines(content)],
        Inline::Link(b) | Inline::Image(b) => {
            let (_, content, _) = &**b;
            vec![ListRef::Inlines(content)]
        }
        Inline::Span(b) => {
            let (_, content) = &**b;
            vec![ListRef::Inlines(content)]
        }
        Inline::Cite(b) => {
            let (citations, content) = &**b;
            let mut lists = Vec::new();
            for citation in citations {
                lists.push(ListRef::Inlines(&citation.prefix));
                lists.push(ListRef::Inlines(&citation.suffix));
            }
            lists.push(ListRef::Inlines(content));
            lists
        }
        Inline::Note(content) => vec![ListRef::Blocks(content)],
        Inline::Str(_)
        | Inline::Code(..)
        | Inline::Space
        | Inline::SoftBreak
        | Inline::LineBreak
        | Inline::Math(..)
        | Inline::RawInline(..) => Vec::new(),
    }
}

fn caption_lists<'a>(caption: &'a Caption, lists: &mut Vec<ListRef<'a>>) {
    if let Some(short) = &caption.short {
        lists.push(ListRef::Inlines(short));
    }
    lists.push(ListRef::Blocks(&caption.long));
}

fn row_lists<'a>(row: &'a Row, lists: &mut Vec<ListRef<'a>>) {
    for cell in &row.cells {
        lists.push(ListRef::Blocks(&cell.content));
    }
}

fn block_lists(block: &Block) -> Vec<ListRef<'_>> {
    match block {
        Block::Plain(content) | Block::Para(content) => vec![ListRef::Inlines(content)],
        Block::Header(b) => {
            let (_, _, content) = &**b;
            vec![ListRef::Inlines(content)]
        }
        Block::LineBlock(lines) => lines.iter().map(|line| ListRef::Inlines(line)).collect(),
        Block::BlockQuote(content) => vec![ListRef::Blocks(content)],
        Block::Div(b) => {
            let (_, content) = &**b;
            vec![ListRef::Blocks(content)]
        }
        Block::BulletList(items) => items.iter().map(|item| ListRef::Blocks(item)).collect(),
        Block::OrderedList(b) => {
            let (_, items) = &**b;
            items.iter().map(|item| ListRef::Blocks(item)).collect()
        }
        Block::DefinitionList(items) => {
            let mut lists = Vec::new();
            for (term, definitions) in items {
                lists.push(ListRef::Inlines(term));
                lists.extend(definitions.iter().map(|item| ListRef::Blocks(item)));
            }
            lists
        }
        Block::Table(table) => {
            let mut lists = Vec::new();
            let table = &**table;
            caption_lists(&table.caption, &mut lists);
            for row in &table.head.rows {
                row_lists(row, &mut lists);
            }
            for body in &table.bodies {
                for row in &body.head {
                    row_lists(row, &mut lists);
                }
                for row in &body.body {
                    row_lists(row, &mut lists);
                }
            }
            for row in &table.foot.rows {
                row_lists(row, &mut lists);
            }
            lists
        }
        Block::Figure(b) => {
            let (_, caption, content) = &**b;
            let mut lists = Vec::new();
            caption_lists(caption, &mut lists);
            lists.push(ListRef::Blocks(content));
            lists
        }
        Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => Vec::new(),
    }
}

fn depth_error(cx: &Cx) -> PeekError {
    PeekError::throw(depth_message(cx.max_depth))
}

fn enter_level(cx: &Cx, level: usize) -> Peek<()> {
    if level > cx.max_depth {
        return Err(depth_error(cx));
    }
    crate::bridge::ensure_stack(0)?;
    Ok(())
}

/// Checks that each element of `list` is at most at the depth limit when
/// the list is at `level`. The recursion stops at the limit.
fn check_list(cx: &Cx, list: ListRef, level: usize) -> Peek<()> {
    let empty = match &list {
        ListRef::Inlines(items) => items.is_empty(),
        ListRef::Blocks(items) => items.is_empty(),
    };
    if empty {
        return Ok(());
    }
    enter_level(cx, level)?;
    let children: Vec<ListRef> = match list {
        ListRef::Inlines(items) => items.iter().flat_map(inline_lists).collect(),
        ListRef::Blocks(items) => items.iter().flat_map(block_lists).collect(),
    };
    children
        .into_iter()
        .try_for_each(|child| check_list(cx, child, level + 1))
}

fn check_meta_value(cx: &Cx, value: &MetaValue, level: usize) -> Peek<()> {
    enter_level(cx, level)?;
    match value {
        MetaValue::MetaMap(map) => map
            .values()
            .try_for_each(|item| check_meta_value(cx, item, level + 1)),
        MetaValue::MetaList(items) => items
            .iter()
            .try_for_each(|item| check_meta_value(cx, item, level + 1)),
        MetaValue::MetaInlines(items) => check_list(cx, ListRef::Inlines(items), level),
        MetaValue::MetaBlocks(items) => check_list(cx, ListRef::Blocks(items), level),
        MetaValue::MetaBool(_) | MetaValue::MetaString(_) => Ok(()),
    }
}

fn check_meta(cx: &Cx, meta: &Meta) -> Peek<()> {
    meta.0
        .values()
        .try_for_each(|value| check_meta_value(cx, value, 1))
}

/// Checks that a list of raw `weavon_ast` blocks is not nested deeper than the limit.
pub(crate) fn check_blocks(cx: &Cx, blocks: &[Block]) -> Peek<()> {
    check_list(cx, ListRef::Blocks(blocks), 1)
}

/// Checks that a raw `weavon_ast` document is not nested deeper than the limit.
pub(crate) fn check_document(cx: &Cx, doc: &Pandoc) -> Peek<()> {
    check_meta(cx, &doc.meta)?;
    check_list(cx, ListRef::Blocks(&doc.blocks), 1)
}

/// Checks that a shared document is not nested deeper than the limit in `O(1)`.
pub(crate) fn check_spandoc(cx: &Cx, doc: &SPandoc) -> Peek<()> {
    if doc.stats().child_height as usize > cx.max_depth {
        return Err(depth_error(cx));
    }
    Ok(())
}

/// Checks that a value of the `pandoc` module is not nested deeper than the
/// limit, using cached node height in `O(1)`.
pub(crate) fn check_node(cx: &Cx, node: &Node) -> Peek<()> {
    let height = match node {
        Node::Inline(inline) => 1usize.saturating_add(inline.stats().child_height as usize),
        Node::Block(block) => 1usize.saturating_add(block.stats().child_height as usize),
        _ => node.stats().child_height as usize,
    };
    if height > cx.max_depth {
        return Err(depth_error(cx));
    }
    Ok(())
}

fn check_smeta(cx: &Cx, meta: &SMeta) -> Peek<()> {
    let (depth, nodes, bytes, _) = meta.stats();
    if depth as usize > cx.max_depth {
        return Err(depth_error(cx));
    }
    cx.check_stats(Stats {
        child_height: depth,
        expanded_nodes: nodes,
        expanded_bytes: bytes,
    })
}

fn check_inlines_at(cx: &Cx, items: &[SInline], level: usize) -> Peek<()> {
    let stats = inlines_stats(items);
    if stats.list_height > 0
        && level
            .saturating_sub(1)
            .saturating_add(stats.list_height as usize)
            > cx.max_depth
    {
        return Err(depth_error(cx));
    }
    cx.check_list_stats(stats)
}

fn check_blocks_at(cx: &Cx, items: &[SBlock], level: usize) -> Peek<()> {
    let stats = blocks_stats(items);
    if stats.list_height > 0
        && level
            .saturating_sub(1)
            .saturating_add(stats.list_height as usize)
            > cx.max_depth
    {
        return Err(depth_error(cx));
    }
    cx.check_list_stats(stats)
}

fn check_inline_at(cx: &Cx, inline: &SInline, level: usize) -> Peek<()> {
    let stats = inline.stats();
    if level.saturating_add(stats.child_height as usize) > cx.max_depth {
        return Err(depth_error(cx));
    }
    cx.check_stats(stats)
}

fn check_block_at(cx: &Cx, block: &SBlock, level: usize) -> Peek<()> {
    let stats = block.stats();
    if level.saturating_add(stats.child_height as usize) > cx.max_depth {
        return Err(depth_error(cx));
    }
    cx.check_stats(stats)
}

/// Calls one filter function with one argument. Returns the first result
/// and whether the walk enters the result: a second result `false` stops
/// it.
fn call(cx: &Cx, function: &Function, argument: Value) -> Peek<(Value, bool)> {
    let mut results = crate::bridge::pcall_traced(
        cx.lua,
        Value::Function(function.clone()),
        MultiValue::from_iter([argument]),
    )?
    .map_err(PeekError::throw)?
    .into_iter();
    let first = results.next().unwrap_or(Value::Nil);
    let descend = !matches!(results.next(), Some(Value::Boolean(false)));
    Ok((first, descend))
}

enum SpliceResult<T> {
    Unchanged,
    Replaced(Vec<T>),
}

fn is_unchanged_userdata(value: &Value, predicate: impl FnOnce(&Node) -> bool) -> bool {
    let Value::UserData(ud) = value else {
        return false;
    };
    if cache_of(ud).is_some_and(|cache| !cache.is_empty()) {
        return false;
    }
    with_node(value, predicate).unwrap_or(false)
}

/// The new elements for one inline: `Unchanged` when the callback returns
/// `nil` or the unmodified inline userdata.
fn splice_inline(
    cx: &Cx,
    function: &Function,
    inline: &SInline,
) -> Peek<(SpliceResult<SInline>, bool)> {
    let (result, descend) = call(cx, function, push::sinline(cx.lua, inline)?)?;
    if result.is_nil()
        || is_unchanged_userdata(
            &result,
            |node| matches!(node, Node::Inline(inner) if inner.ptr_eq(inline)),
        )
    {
        return Ok((SpliceResult::Unchanged, descend));
    }
    Ok((SpliceResult::Replaced(cx.sinlines_fuzzy(&result)?), descend))
}

/// The new elements for one block: `Unchanged` when the callback returns
/// `nil` or the unmodified block userdata.
fn splice_block(
    cx: &Cx,
    function: &Function,
    block: &SBlock,
) -> Peek<(SpliceResult<SBlock>, bool)> {
    let (result, descend) = call(cx, function, push::sblock(cx.lua, block)?)?;
    if result.is_nil()
        || is_unchanged_userdata(
            &result,
            |node| matches!(node, Node::Block(inner) if inner.ptr_eq(block)),
        )
    {
        return Ok((SpliceResult::Unchanged, descend));
    }
    Ok((SpliceResult::Replaced(cx.sblocks_fuzzy(&result)?), descend))
}

/// Applies the `Inlines` callback to a list. Returns `(Some(new), descend)`
/// only when the list actually changed.
fn apply_to_inlines(
    cx: &Cx,
    function: &Function,
    items: &[SInline],
    level: usize,
) -> Peek<(Option<Vec<SInline>>, bool)> {
    let (result, descend) = call(cx, function, push::sinlines(cx.lua, items)?)?;
    if result.is_nil() {
        return Ok((None, descend));
    }
    let new = cx.sinlines_fuzzy(&result)?;
    let unchanged =
        new.len() == items.len() && new.iter().zip(items.iter()).all(|(a, b)| a.ptr_eq(b));
    if unchanged {
        return Ok((None, descend));
    }
    check_inlines_at(cx, &new, level)?;
    Ok((Some(new), descend))
}

/// Applies the `Blocks` callback to a list. Returns `(Some(new), descend)`
/// only when the list actually changed.
fn apply_to_blocks(
    cx: &Cx,
    function: &Function,
    items: &[SBlock],
    level: usize,
) -> Peek<(Option<Vec<SBlock>>, bool)> {
    let (result, descend) = call(cx, function, push::sblocks(cx.lua, items)?)?;
    if result.is_nil() {
        return Ok((None, descend));
    }
    let new = cx.sblocks_fuzzy(&result)?;
    let unchanged =
        new.len() == items.len() && new.iter().zip(items.iter()).all(|(a, b)| a.ptr_eq(b));
    if unchanged {
        return Ok((None, descend));
    }
    check_blocks_at(cx, &new, level)?;
    Ok((Some(new), descend))
}

/// Copy-on-write map over a slice: returns `Ok(None)` without allocation when
/// `f` returns `Ok(None)` for every item.
fn walk_vec<T: Clone>(
    items: &[T],
    mut f: impl FnMut(&T) -> Peek<Option<T>>,
) -> Peek<Option<Vec<T>>> {
    let mut out: Option<Vec<T>> = None;
    for (idx, item) in items.iter().enumerate() {
        if let Some(changed) = f(item)? {
            let vec = out.get_or_insert_with(|| {
                let mut v = Vec::with_capacity(items.len());
                v.extend_from_slice(items.at(..idx));
                v
            });
            vec.push(changed);
        } else if let Some(vec) = out.as_mut() {
            vec.push(item.clone());
        }
    }
    Ok(out)
}

/// Walks the lists of a shared metadata value, returning `Some` only when changed.
fn walk_meta_value(
    cx: &Cx,
    value: &SMetaValue,
    level: usize,
    walk_inlines: WalkInlinesFn<'_>,
    walk_blocks: WalkBlocksFn<'_>,
) -> Peek<Option<SMetaValue>> {
    enter_level(cx, level)?;
    match value {
        SMetaValue::MetaMap(map) => {
            let mut out: Option<std::collections::BTreeMap<weavon_ast::Text, SMetaValue>> = None;
            for (k, v) in map {
                if let Some(changed) = walk_meta_value(cx, v, level + 1, walk_inlines, walk_blocks)?
                {
                    let new_map = out.get_or_insert_with(|| map.clone());
                    new_map.insert(k.clone(), changed);
                }
            }
            Ok(out.map(SMetaValue::MetaMap))
        }
        SMetaValue::MetaList(items) => Ok(walk_vec(items, |item| {
            walk_meta_value(cx, item, level + 1, walk_inlines, walk_blocks)
        })?
        .map(SMetaValue::MetaList)),
        SMetaValue::MetaInlines(items) => {
            Ok(walk_inlines(items, level)?.map(SMetaValue::MetaInlines))
        }
        SMetaValue::MetaBlocks(items) => Ok(walk_blocks(items, level)?.map(SMetaValue::MetaBlocks)),
        SMetaValue::MetaBool(_) | SMetaValue::MetaString(_) => Ok(None),
    }
}

fn walk_smeta(
    cx: &Cx,
    meta: &SMeta,
    walk_inlines: WalkInlinesFn<'_>,
    walk_blocks: WalkBlocksFn<'_>,
) -> Peek<Option<SMeta>> {
    if meta.0.is_empty() {
        return Ok(None);
    }
    let mut out: Option<std::collections::BTreeMap<weavon_ast::Text, SMetaValue>> = None;
    for (k, v) in &meta.0 {
        if let Some(changed) = walk_meta_value(cx, v, 1, walk_inlines, walk_blocks)? {
            let new_map = out.get_or_insert_with(|| meta.0.clone());
            new_map.insert(k.clone(), changed);
        }
    }
    Ok(out.map(SMeta))
}

fn walk_subject_once(
    cx: &Cx,
    subject: &mut Subject,
    walk_inlines: WalkInlinesFn<'_>,
    walk_blocks: WalkBlocksFn<'_>,
) -> Peek<()> {
    match subject {
        Subject::Inline(inline) => {
            if let Some(changed) = walk_inline_children(cx, inline, 2, walk_inlines, walk_blocks)? {
                **inline = changed;
            }
        }
        Subject::Block(block) => {
            if let Some(changed) = walk_block_children(cx, block, 2, walk_inlines, walk_blocks)? {
                **block = changed;
            }
        }
        Subject::Inlines(items) => {
            if let Some(changed) = walk_inlines(items, 1)? {
                **items = changed;
            }
        }
        Subject::Blocks(items) => {
            if let Some(changed) = walk_blocks(items, 1)? {
                **items = changed;
            }
        }
        Subject::Cell(cell) => {
            if let Some(changed) = walk_cell(cx, cell, 1, walk_blocks)? {
                **cell = changed;
            }
        }
        Subject::Row(row) => {
            if let Some(changed) = walk_row(cx, row, 1, walk_blocks)? {
                **row = changed;
            }
        }
    }
    Ok(())
}

/// Applies a filter to the inlines and the blocks of a subject, but not to
/// the subject itself.
pub(crate) fn walk_blocks_and_inlines(cx: &Cx, filter: &Filter, mut subject: Subject) -> Peek<()> {
    match filter.order {
        Order::Topdown => walk_subject_once(
            cx,
            &mut subject,
            &mut |c, l| top_down_inlines(cx, filter, c, l),
            &mut |c, l| top_down_blocks(cx, filter, c, l),
        ),
        Order::Typewise => {
            for pass in PASSES.into_iter().filter(|pass| filter.runs(*pass)) {
                walk_subject_once(
                    cx,
                    &mut subject,
                    &mut |c, l| bottom_up_inlines(cx, filter, pass, c, l),
                    &mut |c, l| bottom_up_blocks(cx, filter, pass, c, l),
                )?;
            }
            Ok(())
        }
    }
}

/// Applies the function `Meta` of a filter.
fn apply_meta(cx: &Cx, filter: &Filter, doc: &mut SPandoc) -> Peek<()> {
    if let Some(function) = filter.function("Meta") {
        let (result, _) = call(cx, function, push::smeta(cx.lua, &doc.data().meta)?)?;
        if !result.is_nil() {
            let meta = cx.smeta(&result)?;
            check_smeta(cx, &meta)?;
            *doc = SPandoc::new(
                cx,
                SPandocData {
                    meta,
                    blocks: doc.data().blocks.clone(),
                },
            )?;
        }
    }
    Ok(())
}

/// Applies the function `Pandoc` of a filter.
fn apply_pandoc(cx: &Cx, filter: &Filter, doc: &mut SPandoc) -> Peek<()> {
    if let Some(function) = filter.function("Pandoc") {
        let (result, _) = call(cx, function, push::spandoc(cx.lua, doc)?)?;
        if !result.is_nil()
            && !is_unchanged_userdata(
                &result,
                |node| matches!(node, Node::Pandoc(inner) if inner.ptr_eq(doc)),
            )
        {
            let new = cx.spandoc(&result)?;
            check_spandoc(cx, &new)?;
            *doc = new;
        }
    }
    Ok(())
}

/// Applies a filter to a whole shared document: the walk of the metadata and
/// the blocks, and the functions `Meta` and `Pandoc`.
pub(crate) fn apply_fully(cx: &Cx, filter: &Filter, doc: &mut SPandoc) -> Peek<()> {
    match filter.order {
        Order::Topdown => {
            apply_pandoc(cx, filter, doc)?;
            apply_meta(cx, filter, doc)?;
            let new_meta = walk_smeta(
                cx,
                &doc.data().meta,
                &mut |c, l| top_down_inlines(cx, filter, c, l),
                &mut |c, l| top_down_blocks(cx, filter, c, l),
            )?;
            let new_blocks = top_down_blocks(cx, filter, &doc.data().blocks, 1)?;
            if new_meta.is_some() || new_blocks.is_some() {
                *doc = SPandoc::new(
                    cx,
                    SPandocData {
                        meta: new_meta.unwrap_or_else(|| doc.data().meta.clone()),
                        blocks: new_blocks.unwrap_or_else(|| doc.data().blocks.clone()),
                    },
                )?;
            }
        }
        Order::Typewise => {
            for pass in PASSES.into_iter().filter(|pass| filter.runs(*pass)) {
                let new_meta = walk_smeta(
                    cx,
                    &doc.data().meta,
                    &mut |c, l| bottom_up_inlines(cx, filter, pass, c, l),
                    &mut |c, l| bottom_up_blocks(cx, filter, pass, c, l),
                )?;
                let new_blocks = bottom_up_blocks(cx, filter, pass, &doc.data().blocks, 1)?;
                if new_meta.is_some() || new_blocks.is_some() {
                    *doc = SPandoc::new(
                        cx,
                        SPandocData {
                            meta: new_meta.unwrap_or_else(|| doc.data().meta.clone()),
                            blocks: new_blocks.unwrap_or_else(|| doc.data().blocks.clone()),
                        },
                    )?;
                }
            }
            apply_meta(cx, filter, doc)?;
            apply_pandoc(cx, filter, doc)?;
        }
    }
    Ok(())
}
