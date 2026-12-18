//! Conversion of values of the document model to Lua values.
//!
//! An element becomes a userdata value that holds a copy of the element. A
//! list becomes a Lua table with the metatable `List`, `Inlines` or
//! `Blocks`. Metadata becomes plain Lua values, as in `pandoc-lua-marshal`.

use mlua::{Function, IntoLua, Lua, MultiValue, Table, Value};
use weavon_ast::{
    Alignment, Attr, Block, CitationMode, ColSpec, ColWidth, Inline, ListAttributes,
    ListNumberDelim, ListNumberStyle, MathType, Meta, Pandoc, QuoteType,
};

use crate::object::{Node, new_object};
use crate::tree::{
    SAttr, SBlock, SCaption, SCell, SCitation, SInline, SMeta, SMetaValue, SPandoc, SRow,
    STableBody, STableFoot, STableHead,
};

/// The prefix of the registry names of the list metatables.
pub(crate) const METATABLE_PREFIX: &str = "weavon.metatable.";

/// Returns the metatable with the given `__name` that the prelude made.
/// A script can add a `__gc` field to that table, so restricted and
/// sandboxed mode refuse it then (see `runtime::check_finalizer`).
pub(crate) fn metatable(lua: &Lua, name: &str) -> mlua::Result<Table> {
    let metatable: Table =
        lua.named_registry_value(&weavon_ast::join_text!(METATABLE_PREFIX, name))?;
    crate::runtime::check_finalizer(lua, &metatable)?;
    Ok(metatable)
}

/// Makes a plain Lua sequence table from Lua values using one monomorphization.
#[inline(never)]
pub(crate) fn seq(lua: &Lua, items: Vec<Value>) -> mlua::Result<Table> {
    lua.create_sequence_from(items)
}

/// Makes a list table with the metatable `name` from Lua values.
#[inline(never)]
pub(crate) fn list_of(lua: &Lua, name: &str, items: Vec<Value>) -> mlua::Result<Value> {
    let table = seq(lua, items)?;
    table.set_metatable(Some(metatable(lua, name)?))?;
    Ok(Value::Table(table))
}

/// Makes a plain Lua sequence table from space-separated words.
#[inline(never)]
pub(crate) fn str_list_words(lua: &Lua, words: &str) -> mlua::Result<Table> {
    let mut values = Vec::new();
    for word in words.split(' ').filter(|w| !w.is_empty()) {
        values.push(text(lua, word)?);
    }
    seq(lua, values)
}

/// Sets a string key on `table` using a single `Table::set<&str, Value>` monomorphization.
#[inline(never)]
pub(crate) fn set_value(table: &Table, key: &str, value: Value) -> mlua::Result<()> {
    table.set(key, value)
}

/// Sets a string key on `table` to a Lua string using shared monomorphizations.
#[inline(never)]
pub(crate) fn set_text(lua: &Lua, table: &Table, key: &str, value: &str) -> mlua::Result<()> {
    table.set(key, text(lua, value)?)
}

/// Raw-sets a string key on `table` using a single `Table::raw_set<&str, Value>` monomorphization.
#[inline(never)]
pub(crate) fn raw_set_value(table: &Table, key: &str, value: Value) -> mlua::Result<()> {
    table.raw_set(key, value)
}

/// Raw-sets a string key on `table` to a Lua string using shared monomorphizations.
#[inline(never)]
pub(crate) fn raw_set_text(lua: &Lua, table: &Table, key: &str, value: &str) -> mlua::Result<()> {
    table.raw_set(key, text(lua, value)?)
}

/// Raw-sets an integer index on `table` using a single `Table::raw_set<usize, Value>` monomorphization.
#[inline(never)]
pub(crate) fn raw_set_index(table: &Table, index: usize, value: Value) -> mlua::Result<()> {
    table.raw_set(index, value)
}

/// Gets a string key from `table` as a `Value` using one `Table::get<&str, Value>` monomorphization.
#[inline(never)]
pub(crate) fn get_value(table: &Table, key: &str) -> mlua::Result<Value> {
    table.get(key)
}

/// Gets a string key from `table` as a `Table`, reusing `get_value`.
#[inline(never)]
pub(crate) fn get_table(table: &Table, key: &str) -> mlua::Result<Table> {
    match get_value(table, key)? {
        Value::Table(t) => Ok(t),
        other => Err(mlua::Error::FromLuaConversionError {
            from: other.type_name(),
            to: "Table".to_string(),
            message: None,
        }),
    }
}

/// Raw-gets a string key from `table` as a `Value` using one `Table::raw_get<&str, Value>` monomorphization.
#[inline(never)]
pub(crate) fn raw_get_value(table: &Table, key: &str) -> mlua::Result<Value> {
    table.raw_get(key)
}

/// Raw-gets a string key from `table` as a `Table`, reusing `raw_get_value`.
#[inline(never)]
pub(crate) fn raw_get_table(table: &Table, key: &str) -> mlua::Result<Table> {
    match raw_get_value(table, key)? {
        Value::Table(t) => Ok(t),
        other => Err(mlua::Error::FromLuaConversionError {
            from: other.type_name(),
            to: "Table".to_string(),
            message: None,
        }),
    }
}

/// Raw-gets an integer index from `table` as a `Value` using one `Table::raw_get<usize, Value>` monomorphization.
#[inline(never)]
pub(crate) fn raw_get_index(table: &Table, index: usize) -> mlua::Result<Value> {
    table.raw_get(index)
}

/// Gets a `Value` key from `table` as a `Value` using one `Table::get<Value, Value>` monomorphization.
#[inline(never)]
pub(crate) fn get_value_key(table: &Table, key: Value) -> mlua::Result<Value> {
    table.get(key)
}

/// Raw-gets a `Value` key from `table` as a `Value` using one `Table::raw_get<Value, Value>` monomorphization.
#[inline(never)]
pub(crate) fn raw_get_value_key(table: &Table, key: Value) -> mlua::Result<Value> {
    table.raw_get(key)
}

/// Raw-sets a `Value` key on `table` using one `Table::raw_set<Value, Value>` monomorphization.
#[inline(never)]
pub(crate) fn raw_set_value_key(table: &Table, key: Value, value: Value) -> mlua::Result<()> {
    table.raw_set(key, value)
}

/// Gets a string key from `table` as a `Function`, reusing `get_value`.
#[inline(never)]
pub(crate) fn get_function(table: &Table, key: &str) -> mlua::Result<Function> {
    match get_value(table, key)? {
        Value::Function(f) => Ok(f),
        other => Err(mlua::Error::FromLuaConversionError {
            from: other.type_name(),
            to: "Function".to_string(),
            message: None,
        }),
    }
}

/// Calls a void Lua function stored at `table[key]` with `args` using one `Function::call` monomorphization.
#[inline(never)]
pub(crate) fn call_void(table: &Table, key: &str, args: Vec<Value>) -> mlua::Result<()> {
    get_function(table, key)?.call::<()>(MultiValue::from_vec(args))
}

/// Returns a Lua closure `function() return value end` without a Rust `create_function` monomorphization.
#[inline(never)]
pub(crate) fn const_fn(lua: &Lua, value: Value) -> mlua::Result<Function> {
    lua.load("local v=... return function() return v end")
        .call::<Function>(value)
}

/// Makes a `List` from the items of a slice.
pub(crate) fn list<T>(
    lua: &Lua,
    items: &[T],
    push: impl Fn(&Lua, &T) -> mlua::Result<Value>,
) -> mlua::Result<Value> {
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        values.push(push(lua, item)?);
    }
    list_of(lua, "List", values)
}

/// Makes a Lua string.
#[inline(never)]
pub(crate) fn text(lua: &Lua, text: &str) -> mlua::Result<Value> {
    lua.create_string(text).map(Value::String)
}

/// Makes a plain table of two items.
#[inline(never)]
fn pair(lua: &Lua, first: Value, second: Value) -> mlua::Result<Value> {
    seq(lua, vec![first, second]).map(Value::Table)
}

/// Makes an `Inline` object from a shared CoW inline (`O(1)` `Rc::clone`).
pub(crate) fn sinline(lua: &Lua, inline: &SInline) -> mlua::Result<Value> {
    new_object(lua, Node::Inline(inline.clone()))
}

/// Makes a `Block` object from a shared CoW block (`O(1)` `Rc::clone`).
pub(crate) fn sblock(lua: &Lua, block: &SBlock) -> mlua::Result<Value> {
    new_object(lua, Node::Block(block.clone()))
}

/// Makes an `Inlines` list from shared CoW inlines (`O(len)` shallow `Rc::clone`).
#[inline(never)]
pub(crate) fn sinlines(lua: &Lua, items: &[SInline]) -> mlua::Result<Value> {
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        values.push(sinline(lua, item)?);
    }
    list_of(lua, "Inlines", values)
}

/// Makes a `Blocks` list from shared CoW blocks (`O(len)` shallow `Rc::clone`).
#[inline(never)]
pub(crate) fn sblocks(lua: &Lua, items: &[SBlock]) -> mlua::Result<Value> {
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        values.push(sblock(lua, item)?);
    }
    list_of(lua, "Blocks", values)
}

/// Makes an `Inline` object from `weavon_ast::Inline`.
pub(crate) fn inline(lua: &Lua, inline: &Inline) -> mlua::Result<Value> {
    sinline(lua, &SInline::from_ast(lua, inline)?)
}

/// Makes a `Block` object from `weavon_ast::Block`.
pub(crate) fn block(lua: &Lua, block: &Block) -> mlua::Result<Value> {
    sblock(lua, &SBlock::from_ast(lua, block)?)
}

/// Makes an `Inlines` list from `weavon_ast::Inline`.
#[inline(never)]
pub(crate) fn inlines(lua: &Lua, items: &[Inline]) -> mlua::Result<Value> {
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        values.push(inline(lua, item)?);
    }
    list_of(lua, "Inlines", values)
}

/// Makes a `Blocks` list from `weavon_ast::Block`.
#[inline(never)]
pub(crate) fn blocks(lua: &Lua, items: &[Block]) -> mlua::Result<Value> {
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        values.push(block(lua, item)?);
    }
    list_of(lua, "Blocks", values)
}

/// Makes an `Attr` object.
pub(crate) fn attr(lua: &Lua, attr: &Attr) -> mlua::Result<Value> {
    new_object(lua, Node::Attr(SAttr::new_lua(lua, attr.clone())?))
}

/// Makes a `Citation` object from a shared CoW citation (`O(1)`).
pub(crate) fn scitation(lua: &Lua, citation: &SCitation) -> mlua::Result<Value> {
    new_object(lua, Node::Citation(citation.clone()))
}

/// Makes a `ListAttributes` object.
pub(crate) fn list_attributes(lua: &Lua, attributes: &ListAttributes) -> mlua::Result<Value> {
    new_object(lua, Node::ListAttributes(*attributes))
}

/// Makes a `Caption` object from a shared CoW caption (`O(1)`).
pub(crate) fn scaption(lua: &Lua, caption: &SCaption) -> mlua::Result<Value> {
    new_object(lua, Node::Caption(caption.clone()))
}

/// Makes a `Cell` object from a shared CoW cell (`O(1)`).
pub(crate) fn scell(lua: &Lua, cell: &SCell) -> mlua::Result<Value> {
    new_object(lua, Node::Cell(cell.clone()))
}

/// Makes a `Row` object from a shared CoW row (`O(1)`).
pub(crate) fn srow(lua: &Lua, row: &SRow) -> mlua::Result<Value> {
    new_object(lua, Node::Row(row.clone()))
}

/// Makes a `TableHead` object from a shared CoW table head (`O(1)`).
pub(crate) fn stable_head(lua: &Lua, head: &STableHead) -> mlua::Result<Value> {
    new_object(lua, Node::TableHead(head.clone()))
}

/// Makes a `TableFoot` object from a shared CoW table foot (`O(1)`).
pub(crate) fn stable_foot(lua: &Lua, foot: &STableFoot) -> mlua::Result<Value> {
    new_object(lua, Node::TableFoot(foot.clone()))
}

/// Makes a `TableBody` object from a shared CoW table body (`O(1)`).
pub(crate) fn stable_body(lua: &Lua, body: &STableBody) -> mlua::Result<Value> {
    new_object(lua, Node::TableBody(body.clone()))
}

/// Makes a `Pandoc` object from a shared CoW document (`O(1)`).
pub(crate) fn spandoc(lua: &Lua, doc: &SPandoc) -> mlua::Result<Value> {
    new_object(lua, Node::Pandoc(doc.clone()))
}

/// Makes a `Pandoc` object from `weavon_ast::Pandoc`.
pub(crate) fn pandoc(lua: &Lua, doc: &Pandoc) -> mlua::Result<Value> {
    spandoc(lua, &SPandoc::from_ast(lua, doc)?)
}

/// Makes the pair of an alignment and a width. The default width is `nil`.
pub(crate) fn col_spec(lua: &Lua, spec: &ColSpec) -> mlua::Result<Value> {
    let width = match spec.width {
        ColWidth::ColWidth(width) => Value::Number(width),
        ColWidth::ColWidthDefault => Value::Nil,
    };
    pair(lua, text(lua, alignment_name(spec.align))?, width)
}

/// Makes the pair of a term and its definitions (shared CoW form).
pub(crate) fn sdefinition_item(
    lua: &Lua,
    item: &(Vec<SInline>, Vec<Vec<SBlock>>),
) -> mlua::Result<Value> {
    let definitions = list(lua, &item.1, |lua, definition| sblocks(lua, definition))?;
    pair(lua, sinlines(lua, &item.0)?, definitions)
}

/// Makes the Lua value of a shared metadata value.
pub(crate) fn smeta_value(lua: &Lua, value: &SMetaValue) -> mlua::Result<Value> {
    match value {
        SMetaValue::MetaBlocks(items) => sblocks(lua, items),
        SMetaValue::MetaBool(flag) => Ok(Value::Boolean(*flag)),
        SMetaValue::MetaInlines(items) => sinlines(lua, items),
        SMetaValue::MetaList(items) => list(lua, items, smeta_value),
        SMetaValue::MetaMap(map) => {
            let table = lua.create_table_with_capacity(0, map.len())?;
            for (key, item) in map {
                table.raw_set(key.as_str(), smeta_value(lua, item)?)?;
            }
            Ok(Value::Table(table))
        }
        SMetaValue::MetaString(string) => text(lua, string),
    }
}

/// Makes the table of shared document metadata, with the metatable `Meta`.
pub(crate) fn smeta(lua: &Lua, meta: &SMeta) -> mlua::Result<Value> {
    let table = lua.create_table_with_capacity(0, meta.0.len())?;
    for (key, item) in &meta.0 {
        table.raw_set(key.as_str(), smeta_value(lua, item)?)?;
    }
    table.set_metatable(Some(metatable(lua, "Meta")?))?;
    Ok(Value::Table(table))
}

/// Makes the table of `weavon_ast::Meta`, with the metatable `Meta`.
pub(crate) fn meta(lua: &Lua, meta: &Meta) -> mlua::Result<Value> {
    smeta(lua, &SMeta::from_ast(lua, meta)?)
}

/// Makes a Lua integer.
pub(crate) fn integer(lua: &Lua, number: i64) -> mlua::Result<Value> {
    number.into_lua(lua)
}

/// Returns the constructor name of an alignment.
pub(crate) fn alignment_name(alignment: Alignment) -> &'static str {
    match alignment {
        Alignment::AlignLeft => "AlignLeft",
        Alignment::AlignRight => "AlignRight",
        Alignment::AlignCenter => "AlignCenter",
        Alignment::AlignDefault => "AlignDefault",
    }
}

/// Returns the constructor name of a citation mode.
pub(crate) fn citation_mode_name(mode: CitationMode) -> &'static str {
    match mode {
        CitationMode::AuthorInText => "AuthorInText",
        CitationMode::SuppressAuthor => "SuppressAuthor",
        CitationMode::NormalCitation => "NormalCitation",
    }
}

/// Returns the constructor name of a math type.
pub(crate) fn math_type_name(math_type: MathType) -> &'static str {
    match math_type {
        MathType::DisplayMath => "DisplayMath",
        MathType::InlineMath => "InlineMath",
    }
}

/// Returns the constructor name of a quote type.
pub(crate) fn quote_type_name(quote_type: QuoteType) -> &'static str {
    match quote_type {
        QuoteType::SingleQuote => "SingleQuote",
        QuoteType::DoubleQuote => "DoubleQuote",
    }
}

/// Returns the constructor name of a number style.
pub(crate) fn number_style_name(style: ListNumberStyle) -> &'static str {
    match style {
        ListNumberStyle::DefaultStyle => "DefaultStyle",
        ListNumberStyle::Example => "Example",
        ListNumberStyle::Decimal => "Decimal",
        ListNumberStyle::LowerRoman => "LowerRoman",
        ListNumberStyle::UpperRoman => "UpperRoman",
        ListNumberStyle::LowerAlpha => "LowerAlpha",
        ListNumberStyle::UpperAlpha => "UpperAlpha",
    }
}

/// Returns the constructor name of a number delimiter.
pub(crate) fn number_delim_name(delim: ListNumberDelim) -> &'static str {
    match delim {
        ListNumberDelim::DefaultDelim => "DefaultDelim",
        ListNumberDelim::Period => "Period",
        ListNumberDelim::OneParen => "OneParen",
        ListNumberDelim::TwoParens => "TwoParens",
    }
}
