//! The text of `tostring` for an object: the form of the Haskell function
//! `show`, which Pandoc gives.
//!
//! The crate `weavon-native` shows an inline and a block. Each other type
//! is shown inside an element that holds it, and the text of the element
//! around it is removed.

use weavon_ast::{
    Attr, Block, Caption, Cell, Citation, Inline, Meta, MetaValue, Pandoc, Row, Table, TableBody,
    TableFoot, TableHead,
};
use weavon_core::shared::IntoText;
use weavon_native::{show_block, show_inline};

use crate::object::Node;

/// Returns the part of `text` between a prefix and a suffix.
fn between(text: &str, prefix: &str, suffix: &str) -> String {
    text.strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(suffix))
        .unwrap_or(text)
        .to_string()
}

pub(crate) fn show_text(text: &str, max_depth: usize) -> String {
    between(
        &show_inline(&Inline::Str(text.to_string().into_text()), max_depth),
        "Str ",
        "",
    )
}

fn show_attr(attr: &Attr, max_depth: usize) -> String {
    let code = Inline::code(attr.clone(), weavon_ast::Text::default());
    between(&show_inline(&code, max_depth), "Code ", " \"\"")
}

/// Shows a list of inlines.
pub(crate) fn show_inlines(inlines: &[Inline], max_depth: usize) -> String {
    let items: Vec<String> = inlines
        .iter()
        .map(|x| show_inline(x, max_depth).into_string())
        .collect();
    weavon_ast::join_text!("[", items.join(","), "]")
}

/// Shows a list of blocks.
pub(crate) fn show_blocks(blocks: &[Block], max_depth: usize) -> String {
    let items: Vec<String> = blocks
        .iter()
        .map(|x| show_block(x, max_depth).into_string())
        .collect();
    weavon_ast::join_text!("[", items.join(","), "]")
}

fn show_table(table: Table, max_depth: usize) -> String {
    (show_block(&Block::Table(Box::new(table)), max_depth)).into_string()
}

const TABLE_START: &str = "Table (\"\",[],[]) (Caption Nothing []) [] (";
const EMPTY_HEAD: &str = "TableHead (\"\",[],[]) []";
const EMPTY_FOOT: &str = "TableFoot (\"\",[],[]) []";

fn show_head(head: &TableHead, max_depth: usize) -> String {
    let table = Table {
        head: head.clone(),
        ..Table::default()
    };
    between(
        &show_table(table, max_depth),
        TABLE_START,
        &weavon_ast::join_text!(") [] (", EMPTY_FOOT, ")"),
    )
}

fn show_foot(foot: &TableFoot, max_depth: usize) -> String {
    let table = Table {
        foot: foot.clone(),
        ..Table::default()
    };
    between(
        &show_table(table, max_depth),
        &weavon_ast::join_text!(TABLE_START, "", EMPTY_HEAD, ") [] ("),
        ")",
    )
}

fn show_body(body: &TableBody, max_depth: usize) -> String {
    let table = Table {
        bodies: vec![body.clone()],
        ..Table::default()
    };
    between(
        &show_table(table, max_depth),
        &weavon_ast::join_text!(TABLE_START, "", EMPTY_HEAD, ") ["),
        &weavon_ast::join_text!("] (", EMPTY_FOOT, ")"),
    )
}

fn show_row(row: &Row, max_depth: usize) -> String {
    let head = TableHead {
        attr: Attr::default(),
        rows: vec![row.clone()],
    };
    between(
        &show_head(&head, max_depth),
        "TableHead (\"\",[],[]) [",
        "]",
    )
}

fn show_cell(cell: &Cell, max_depth: usize) -> String {
    let row = Row {
        attr: Attr::default(),
        cells: vec![cell.clone()],
    };
    between(&show_row(&row, max_depth), "Row (\"\",[],[]) [", "]")
}

fn show_citation(citation: &Citation, max_depth: usize) -> String {
    let cite = Inline::cite(vec![citation.clone()], Vec::new());
    between(&show_inline(&cite, max_depth), "Cite [", "] []")
}

fn show_caption(caption: &Caption, max_depth: usize) -> String {
    let figure = Block::figure(Attr::default(), caption.clone(), Vec::new());
    between(
        &show_block(&figure, max_depth),
        "Figure (\"\",[],[]) (",
        ") []",
    )
}

fn show_meta_value(value: &MetaValue, max_depth: usize, depth: usize) -> String {
    if depth > max_depth {
        return "...".to_string();
    }
    match value {
        MetaValue::MetaMap(map) => {
            let items: Vec<String> = map
                .iter()
                .map(|(key, item)| {
                    weavon_ast::join_text!(
                        "(",
                        show_text(key, max_depth),
                        ",",
                        show_meta_value(item, max_depth, depth + 1),
                        ")"
                    )
                })
                .collect();
            weavon_ast::join_text!("MetaMap (fromList [", items.join(","), "])")
        }
        MetaValue::MetaList(list) => {
            let items: Vec<String> = list
                .iter()
                .map(|item| show_meta_value(item, max_depth, depth + 1))
                .collect();
            weavon_ast::join_text!("MetaList [", items.join(","), "]")
        }
        MetaValue::MetaBool(true) => "MetaBool True".to_string(),
        MetaValue::MetaBool(false) => "MetaBool False".to_string(),
        MetaValue::MetaString(text) => {
            weavon_ast::join_text!("MetaString ", show_text(text, max_depth))
        }
        MetaValue::MetaInlines(inlines) => {
            weavon_ast::join_text!("MetaInlines ", show_inlines(inlines, max_depth))
        }
        MetaValue::MetaBlocks(blocks) => {
            weavon_ast::join_text!("MetaBlocks ", show_blocks(blocks, max_depth))
        }
    }
}

fn show_meta(meta: &Meta, max_depth: usize) -> String {
    let items: Vec<String> = meta
        .0
        .iter()
        .map(|(key, item)| {
            weavon_ast::join_text!(
                "(",
                show_text(key, max_depth),
                ",",
                show_meta_value(item, max_depth, 1),
                ")"
            )
        })
        .collect();
    format!("Meta {{unMeta = fromList [{}]}}", items.join(","))
}

fn show_pandoc(doc: &Pandoc, max_depth: usize) -> String {
    weavon_ast::join_text!(
        "Pandoc (",
        show_meta(&doc.meta, max_depth),
        ") ",
        show_blocks(&doc.blocks, max_depth)
    )
}

/// Shows a `Version` value as `a.b.c`.
pub(crate) fn show_version(parts: &[i64]) -> String {
    let parts: Vec<String> = parts.iter().map(i64::to_string).collect();
    parts.join(".")
}

fn shown<T: Sync>(
    value: &T,
    levels: u32,
    max_depth: usize,
    show: fn(&T, usize) -> String,
) -> mlua::Result<String> {
    crate::bridge::on_enough_stack(levels as usize, || show(value, max_depth))
}

/// Shows the value of an object. `ListAttributes` has no such text in
/// Pandoc, so its result is `None`.
pub(crate) fn show_node(node: &Node, max_depth: usize) -> mlua::Result<Option<String>> {
    let levels = node.stats().child_height;
    let text = match node {
        Node::Inline(inline) => shown(&inline.to_ast(), levels, max_depth, |inline, depth| {
            show_inline(inline, depth).into_string()
        })?,
        Node::Block(block) => shown(&block.to_ast(), levels, max_depth, |block, depth| {
            show_block(block, depth).into_string()
        })?,
        Node::Pandoc(doc) => shown(&doc.to_ast(), levels, max_depth, show_pandoc)?,
        Node::Attr(attr) => show_attr(attr.get(), max_depth),
        Node::AttributeList(pairs) => {
            let attr = Attr::new("", Vec::new(), pairs.get().to_vec());
            between(&show_attr(&attr, max_depth), "(\"\",[],", ")")
        }
        Node::Citation(citation) => shown(&citation.to_ast(), levels, max_depth, show_citation)?,
        Node::ListAttributes(_) => return Ok(None),
        Node::Cell(cell) => shown(&cell.to_ast(), levels, max_depth, show_cell)?,
        Node::Row(row) => shown(&row.to_ast(), levels, max_depth, show_row)?,
        Node::TableHead(head) => shown(&head.to_ast(), levels, max_depth, show_head)?,
        Node::TableFoot(foot) => shown(&foot.to_ast(), levels, max_depth, show_foot)?,
        Node::TableBody(body) => shown(&body.to_ast(), levels, max_depth, show_body)?,
        Node::Caption(caption) => shown(&caption.to_ast(), levels, max_depth, show_caption)?,
        Node::Version(parts) => show_version(parts.get()),
    };
    Ok(Some(text))
}
