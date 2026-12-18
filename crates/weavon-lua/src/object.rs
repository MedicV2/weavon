//! The userdata values of the `pandoc` module.
//!
//! This is a port of the object model of `hslua-objectorientation` 2.5.0 and
//! of the types of `pandoc-lua-marshal` 0.3.2.1 (both MIT). A userdata value
//! holds a Rust value of the document model, the "base". The first read of a
//! property converts that one field to Lua and stores the result in the
//! caching table of the userdata value. A write of a property only stores
//! the Lua value in the caching table. When Rust reads the object back, it
//! copies the base and applies each cached property with the setter of that
//! property; a bad value gives its error at that time.

use std::cell::RefCell;
use std::marker::PhantomData;
use weavon_ast::slicing::CellExt as _;

use crate::peek::{Cx, LuaText, Peek, PeekError, depth_message, mismatch};
use crate::properties::set_property;
use crate::tree::{
    SAttr, SAttributeList, SBlock, SCaption, SCell, SCitation, SInline, SPandoc, SRow, STableBody,
    STableFoot, STableHead, SVersion, Stats,
};
use crate::walk::check_node;

use mlua::{AnyUserData, Lua, Table, UserData, UserDataFields, Value};
use weavon_ast::{Block, ListAttributes, Text};

/// The Rust value behind one userdata value (reference-counted CoW).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Node {
    Inline(SInline),
    Block(SBlock),
    Pandoc(SPandoc),
    Attr(SAttr),
    AttributeList(SAttributeList),
    Citation(SCitation),
    ListAttributes(ListAttributes),
    Cell(SCell),
    Row(SRow),
    TableHead(STableHead),
    TableFoot(STableFoot),
    TableBody(STableBody),
    Caption(SCaption),
    Version(SVersion),
}

impl Node {
    /// Returns the cached structural stats of this node in `O(1)`.
    pub(crate) fn stats(&self) -> Stats {
        match self {
            Node::Inline(inline) => inline.stats(),
            Node::Block(block) => block.stats(),
            Node::Pandoc(doc) => doc.stats(),
            Node::Attr(attr) => attr.stats(),
            Node::AttributeList(pairs) => pairs.stats(),
            Node::Citation(citation) => citation.stats(),
            Node::ListAttributes(_) => Stats {
                child_height: 0,
                expanded_nodes: 1,
                expanded_bytes: 0,
            },
            Node::Cell(cell) => cell.stats(),
            Node::Row(row) => row.stats(),
            Node::TableHead(head) => head.stats(),
            Node::TableFoot(foot) => foot.stats(),
            Node::TableBody(body) => body.stats(),
            Node::Caption(caption) => caption.stats(),
            Node::Version(parts) => parts.stats(),
        }
    }

    /// Returns the type name that `pandoc.utils.type` and the error
    /// messages show.
    pub(crate) fn type_name(&self) -> &'static str {
        match self {
            Node::Inline(_) => "Inline",
            Node::Block(_) => "Block",
            Node::Pandoc(_) => "Pandoc",
            Node::Attr(_) => "Attr",
            Node::AttributeList(_) => "AttributeList",
            Node::Citation(_) => "Citation",
            Node::ListAttributes(_) => "ListAttributes",
            Node::Cell(_) => "Cell",
            Node::Row(_) => "Row",
            Node::TableHead(_) => "TableHead",
            Node::TableFoot(_) => "TableFoot",
            Node::TableBody(_) => "TableBody",
            Node::Caption(_) => "Caption",
            Node::Version(_) => "Version",
        }
    }
}

/// The userdata type of the objects of one type of the `pandoc` module.
/// Each type has its own Rust type, so that it has its own metatable with
/// the type name in `__name`, as in Pandoc: Lua shows that name in its
/// messages, for example `attempt to call a Inline value`.
pub(crate) struct Object<K> {
    pub(crate) node: Node,
    kind: PhantomData<K>,
}

/// One object type: its name and the metamethods that it has besides the
/// common ones.
pub(crate) trait Kind: 'static {
    /// The type name.
    const NAME: &'static str;
    /// The metamethods of this type only.
    const EXTRA: &'static [&'static str];
}

macro_rules! kinds {
    ($($kind:ident: $name:literal [$($extra:literal),*]),* $(,)?) => {
        $(
            pub(crate) struct $kind;
            impl Kind for $kind {
                const NAME: &'static str = $name;
                const EXTRA: &'static [&'static str] = &[$($extra),*];
            }
        )*

        /// Returns the Pandoc type name of an object userdata without borrowing it.
        #[inline(never)]
        fn type_name_any(userdata: &AnyUserData) -> Option<&'static str> {
            let type_id = userdata.type_id()?;
            $(
                if type_id == std::any::TypeId::of::<Object<$kind>>() {
                    return Some($name);
                }
            )*
            None
        }

        /// Calls `f` with the base of the object in `userdata`.
        #[inline(never)]
        fn with_any_dyn(userdata: &AnyUserData, f: &mut dyn FnMut(&Node)) -> bool {
            let Some(type_id) = userdata.type_id() else {
                return false;
            };
            $(
                if type_id == std::any::TypeId::of::<Object<$kind>>() {
                    if let Ok(object) = userdata.borrow::<Object<$kind>>() {
                        f(&object.node);
                        return true;
                    }
                    return false;
                }
            )*
            false
        }

        /// Makes a userdata value for `node`, with the type of its name.
        #[inline(never)]
        pub(crate) fn new_object(lua: &Lua, node: Node) -> mlua::Result<Value> {
            match node.type_name() {
                $($name => create_object::<$kind>(lua, node),)*
                other => Err(mlua::Error::runtime(format!("no object type {}", other))),
            }
        }

        /// Returns one lightweight sample userdata per AST object kind so a
        /// pooled state can snapshot their `mlua` metatables directly.
        pub(crate) fn sample_objects(lua: &Lua) -> mlua::Result<Vec<Value>> {
            use crate::tree::{
                SAttr, SAttributeList, SBlock, SCaption, SCell, SCitation, SInline, SInlineKind,
                SPandoc, SRow, STableBody, STableFoot, STableHead, SVersion,
            };
            use weavon_ast::{
                Attr, Block, Caption, Cell, Citation, CitationMode, ListAttributes, Pandoc, Row,
                TableBody, TableFoot, TableHead,
            };

            let dummy_inline = SInline::new_lua(lua, SInlineKind::Space)?;
            let dummy_block = SBlock::from_ast(lua, &Block::HorizontalRule)?;
            let dummy_pandoc = SPandoc::from_ast(lua, &Pandoc::default())?;
            let dummy_attr = SAttr::new_lua(lua, Attr::default())?;
            let dummy_attr_list = SAttributeList::new_lua(lua, Vec::new())?;
            let dummy_citation = SCitation::from_ast(
                lua,
                &Citation {
                    id: Text::default(),
                    prefix: Vec::new(),
                    suffix: Vec::new(),
                    mode: CitationMode::NormalCitation,
                    note_num: 0,
                    hash: 0,
                },
            )?;
            let dummy_cell = SCell::from_ast(lua, &Cell::default())?;
            let dummy_row = SRow::from_ast(lua, &Row::default())?;
            let dummy_head = STableHead::from_ast(lua, &TableHead::default())?;
            let dummy_foot = STableFoot::from_ast(lua, &TableFoot::default())?;
            let dummy_body = STableBody::from_ast(lua, &TableBody::default())?;
            let dummy_caption = SCaption::from_ast(lua, &Caption::default())?;
            let dummy_version = SVersion::new_lua(lua, vec![1])?;

            let nodes = [
                Node::Inline(dummy_inline),
                Node::Block(dummy_block),
                Node::Pandoc(dummy_pandoc),
                Node::Attr(dummy_attr),
                Node::AttributeList(dummy_attr_list),
                Node::Citation(dummy_citation),
                Node::ListAttributes(ListAttributes::default()),
                Node::Cell(dummy_cell),
                Node::Row(dummy_row),
                Node::TableHead(dummy_head),
                Node::TableFoot(dummy_foot),
                Node::TableBody(dummy_body),
                Node::Caption(dummy_caption),
                Node::Version(dummy_version),
            ];
            let mut out = Vec::with_capacity(nodes.len());
            for node in nodes {
                out.push(new_object(lua, node)?);
            }
            Ok(out)
        }
    };
}

fn create_object<K: Kind>(lua: &Lua, node: Node) -> mlua::Result<Value> {
    lua.create_userdata(Object::<K> {
        node,
        kind: PhantomData,
    })
    .map(Value::UserData)
}

kinds! {
    InlineKind: "Inline" [],
    BlockKind: "Block" [],
    PandocKind: "Pandoc" ["__concat"],
    AttrKind: "Attr" [],
    AttributeListKind: "AttributeList" ["__len"],
    CitationKind: "Citation" [],
    ListAttributesKind: "ListAttributes" [],
    CellKind: "Cell" [],
    RowKind: "Row" [],
    TableHeadKind: "TableHead" [],
    TableFootKind: "TableFoot" [],
    TableBodyKind: "TableBody" [],
    CaptionKind: "Caption" [],
    VersionKind: "Version" ["__len", "__lt", "__le"],
}

/// The name of the registry value that holds the metamethods of [`Object`].
/// The prelude sets it before the first object exists.
pub(crate) const METAMETHODS: &str = "weavon.metamethods";

/// The metamethods that the prelude defines for each object type.
///
/// They are Lua functions, not Rust functions: `mlua` raises an error of a
/// Rust function as a userdata value, and a script must get a string.
const COMMON_METAMETHODS: [&str; 5] = ["__index", "__newindex", "__eq", "__tostring", "__pairs"];
const TYPED_METAMETHODS: [&str; 4] = ["__index", "__newindex", "__tostring", "__pairs"];

#[inline(never)]
fn meta_field_value(
    lua: &Lua,
    table_key: Option<&str>,
    type_name: &str,
    method: Option<&str>,
) -> mlua::Result<Value> {
    match method {
        Some(name) => {
            let metamethods: Table = match table_key {
                Some(key) => lua.named_registry_value(key)?,
                None => {
                    lua.named_registry_value(&weavon_ast::join_text!("weavon.typed.", type_name))?
                }
            };
            crate::push::get_value(&metamethods, name)
        }
        None => lua.create_string(type_name).map(Value::String),
    }
}

fn make_meta_getter(
    table_key: Option<&'static str>,
    type_name: &'static str,
    method: Option<&'static str>,
) -> impl Fn(&Lua) -> mlua::Result<Value> + 'static {
    move |lua| meta_field_value(lua, table_key, type_name, method)
}

fn register_meta_fields<T: UserData, F: UserDataFields<T>>(
    fields: &mut F,
    table_key: Option<&'static str>,
    type_name: &'static str,
    common: &'static [&'static str],
    extra: &'static [&'static str],
) {
    for &name in common.iter().chain(extra.iter()) {
        fields.add_meta_field_with(name, make_meta_getter(table_key, type_name, Some(name)));
    }
    fields.add_meta_field_with("__name", make_meta_getter(table_key, type_name, None));
}

impl<K: Kind> UserData for Object<K> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        register_meta_fields(
            fields,
            Some(METAMETHODS),
            K::NAME,
            &COMMON_METAMETHODS,
            K::EXTRA,
        );
    }
}

/// Adds the Lua metamethods registered for a typed userdata.
pub(crate) fn typed_fields<T: UserData, F: UserDataFields<T>>(
    fields: &mut F,
    type_name: &'static str,
    extra: &'static [&'static str],
) {
    register_meta_fields(fields, None, type_name, &TYPED_METAMETHODS, extra);
}

/// Returns the Pandoc type name of an object without borrowing its contents.
pub(crate) fn node_type_name(value: &Value) -> Option<&'static str> {
    match value {
        Value::UserData(userdata) => type_name_any(userdata),
        _ => None,
    }
}

/// Calls `f` with the base of an object. Returns `None` when `value` is not
/// an object of this crate.
pub(crate) fn with_node<R>(value: &Value, f: impl FnOnce(&Node) -> R) -> Option<R> {
    let Value::UserData(userdata) = value else {
        return None;
    };
    let mut f = Some(f);
    let mut out = None;
    with_any_dyn(userdata, &mut |node| {
        if let Some(f) = f.take() {
            out = Some(f(node));
        }
    });
    out
}

/// Reads the key-value pairs of an `AttributeList` object.
#[inline(never)]
pub(crate) fn attribute_list_pairs(value: &Value) -> Option<Vec<(Text, Text)>> {
    let Value::UserData(userdata) = value else {
        return None;
    };
    let object = userdata.borrow::<Object<AttributeListKind>>().ok()?;
    match &object.node {
        Node::AttributeList(pairs) => Some(pairs.get().to_vec()),
        _ => None,
    }
}

/// Replaces the key-value pairs of an `AttributeList` object.
#[inline(never)]
pub(crate) fn set_attribute_list(value: &Value, pairs: SAttributeList) -> bool {
    let Value::UserData(userdata) = value else {
        return false;
    };
    let Ok(mut object) = userdata.borrow_mut::<Object<AttributeListKind>>() else {
        return false;
    };
    object.node = Node::AttributeList(pairs);
    true
}

/// Returns the caching table of an object when it exists.
pub(crate) fn cache_of(userdata: &AnyUserData) -> Option<Table> {
    match userdata.user_value::<Value>() {
        Ok(Value::Table(table)) => Some(table),
        _ => None,
    }
}

/// Returns the caching table of an object. Makes the table when the object
/// has none.
pub(crate) fn ensure_cache(lua: &Lua, userdata: &AnyUserData) -> mlua::Result<Table> {
    if let Some(table) = cache_of(userdata) {
        return Ok(table);
    }
    let table = lua.create_table()?;
    userdata.set_user_value(table.clone())?;
    Ok(table)
}

/// Returns the constructor name of a block, which is its `tag`.
pub(crate) fn block_tag(block: &Block) -> &'static str {
    match block {
        Block::Plain(_) => "Plain",
        Block::Para(_) => "Para",
        Block::LineBlock(_) => "LineBlock",
        Block::CodeBlock(..) => "CodeBlock",
        Block::RawBlock(..) => "RawBlock",
        Block::BlockQuote(_) => "BlockQuote",
        Block::OrderedList(..) => "OrderedList",
        Block::BulletList(_) => "BulletList",
        Block::DefinitionList(_) => "DefinitionList",
        Block::Header(..) => "Header",
        Block::HorizontalRule => "HorizontalRule",
        Block::Table(_) => "Table",
        Block::Figure(..) => "Figure",
        Block::Div(..) => "Div",
    }
}

impl Cx<'_> {
    pub(crate) fn object(&self, type_name: &str, value: &Value) -> Peek<Node> {
        let node = self.object_value(type_name, value)?;
        crate::bridge::ensure_stack(node.stats().child_height as usize)?;
        Ok(node)
    }

    fn object_value(&self, type_name: &str, value: &Value) -> Peek<Node> {
        let base = || {
            with_node(value, |node| self.clone_node(node))
                .unwrap_or_else(|| Err(mismatch(type_name, value)))
        };
        if node_type_name(value) != Some(type_name) {
            return Err(mismatch(type_name, value));
        }
        let Value::UserData(userdata) = value else {
            return base();
        };
        if type_name == "Version" {
            if let Some(cache) = cache_of(userdata) {
                let mut parts = Vec::new();
                for index in 1.. {
                    let item = crate::push::raw_get_index(&cache, index)?;
                    if item.is_nil() {
                        break;
                    }
                    parts.push(self.integral(&item)?);
                }
                return Ok(Node::Version(SVersion::new_lua(self.lua, parts)?));
            }
            return base();
        }
        let Some(cache) = cache_of(userdata).filter(|cache| !cache.is_empty()) else {
            return base();
        };
        let address = userdata.to_pointer() as usize;
        let Some(active) = active_objects(self.lua) else {
            return Err(PeekError::throw(
                "internal error: no list of active objects".into(),
            ));
        };
        let (done, outermost) = {
            let converted = active.converted.read_ref();
            let done = converted
                .as_ref()
                .and_then(|list| {
                    list.binary_search_by_key(&address, |&(a, _)| a)
                        .ok()
                        .and_then(|i| list.get(i).map(|(_, result)| result))
                })
                .map(|result| match result {
                    Ok(node) => self.clone_node(node),
                    Err(error) => Err(error.clone()),
                });
            (done, converted.is_none())
        };
        drop(active);
        if let Some(done) = done {
            return done;
        }
        let node = base()?;
        if outermost {
            let Some(order) = self.inner_objects(&cache)? else {
                // A converter of Lua code can give a new value at each
                // call, so each occurrence converts again, in order.
                return self.apply_cache(node, address, &cache);
            };
            let _conversion = ConversionCache::install(self.lua);
            for value in &order {
                if let Some(type_name) = node_type_name(value) {
                    // Errors are cached per inner object in `converted` so an outer
                    // chain deeper than MAX_ACTIVE_OBJECTS still surfaces the exact
                    // inner error without triggering the recursion bound (I-LUA-21).
                    let _ = self.object(type_name, value);
                    self.check_budget()?;
                }
            }
            return self.apply_cache(node, address, &cache);
        }
        let result = self.apply_cache(node, address, &cache);
        store_converted(self.lua, address, result.clone());
        result
    }

    fn apply_cache(&self, mut node: Node, address: usize, cache: &Table) -> Peek<Node> {
        let _active = ActiveObject::enter(self, address)?;
        for pair in cache.pairs::<Value, Value>() {
            let (key, cached) = pair?;
            let Value::String(key) = key else { continue };
            node = set_property(self, node, &key.text(), &cached)?;
        }
        check_node(self, &node)?;
        Ok(node)
    }

    /// The objects with changed properties inside the cached values of an
    /// object, the innermost first. The outer conversion converts them first
    /// and keeps each result, so that the conversion of each outer object
    /// finds its inner objects done and does not recurse for each level. A
    /// search on the heap finds them. The shortcut is correct only when the
    /// conversion runs no Lua code: `None` when a table has a converter
    /// (`__toinline` or `__toblock`).
    fn inner_objects(&self, cache: &Table) -> Peek<Option<Vec<Value>>> {
        let mut seen: Vec<usize> = Vec::new();
        let mut order = Vec::new();
        // A value, its depth in changed objects, and whether its inner
        // values are done (the second visit of an object).
        let mut work: Vec<(Value, usize, bool)> = vec![(Value::Table(cache.clone()), 0, false)];
        while let Some((value, depth, done)) = work.pop() {
            match &value {
                Value::UserData(userdata) if done => order.push(Value::UserData(userdata.clone())),
                Value::UserData(userdata) => {
                    let Some(inner) = cache_of(userdata).filter(|cache| !cache.is_empty()) else {
                        continue;
                    };
                    let ptr = userdata.to_pointer() as usize;
                    if seen.contains(&ptr) {
                        continue;
                    }
                    seen.push(ptr);
                    if depth >= self.max_depth {
                        return Err(PeekError::throw(depth_message(self.max_depth)));
                    }
                    work.push((value.clone(), depth, true));
                    work.push((Value::Table(inner), depth + 1, false));
                }
                Value::Table(table) => {
                    let ptr = table.to_pointer() as usize;
                    if seen.contains(&ptr) {
                        continue;
                    }
                    seen.push(ptr);
                    if let Some(metatable) = table.metatable()
                        && CONVERTERS.iter().any(|name| {
                            !matches!(crate::push::raw_get_value(&metatable, name), Ok(Value::Nil))
                        })
                    {
                        return Ok(None);
                    }
                    for pair in table.pairs::<Value, Value>() {
                        let (_, item) = pair?;
                        if matches!(item, Value::Table(_) | Value::UserData(_)) {
                            work.push((item, depth, false));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(Some(order))
    }
}

/// The largest number of objects with changed properties that one
/// conversion reads inside each other. The conversion of each such object
/// uses much stack in a debug build: this bound keeps the conversion in a
/// thread stack of 2 MB. The conversion reads the inner objects first
/// (`Cx::inner_objects`), so a tree that a script builds level by
/// level stays far below the bound.
pub(crate) const MAX_ACTIVE_OBJECTS: usize = 24;

/// The metamethods that convert a table to an object with Lua code.
const CONVERTERS: [&str; 2] = ["__toinline", "__toblock"];

/// The addresses of the objects with changed properties that the
/// conversions read now, outermost first. It finds an object that contains
/// itself. `converted` holds the result of each inner object while the
/// outermost conversion runs.
type ConvertedEntries = Vec<(usize, Peek<Node>)>;

#[derive(Default)]
pub(crate) struct ActiveObjects {
    addresses: RefCell<Vec<usize>>,
    converted: RefCell<Option<ConvertedEntries>>,
}

impl ActiveObjects {
    pub(crate) fn clear(&self) {
        self.addresses.write_ref().clear();
        *self.converted.write_ref() = None;
    }
}

#[inline(never)]
fn active_objects(lua: &Lua) -> Option<mlua::AppDataRef<'_, ActiveObjects>> {
    lua.app_data_ref::<ActiveObjects>()
}

#[inline(never)]
fn store_converted(lua: &Lua, address: usize, result: Peek<Node>) {
    if let Some(active) = active_objects(lua)
        && let Some(list) = active.converted.write_ref().as_mut()
    {
        match list.binary_search_by_key(&address, |&(a, _)| a) {
            Ok(i) => {
                if let Some(slot) = list.get_mut(i) {
                    slot.1 = result;
                }
            }
            Err(i) => list.insert(i, (address, result)),
        }
    }
}

#[inline(never)]
fn set_converted(lua: &Lua, value: Option<ConvertedEntries>) {
    if let Some(active) = active_objects(lua) {
        *active.converted.write_ref() = value;
    }
}

struct ActiveObject<'a> {
    lua: &'a Lua,
}

impl<'a> ActiveObject<'a> {
    fn enter(cx: &Cx<'a>, address: usize) -> Peek<Self> {
        let Some(active) = active_objects(cx.lua) else {
            return Err(PeekError::throw(
                "internal error: no list of active objects".into(),
            ));
        };
        let mut addresses = active.addresses.write_ref();
        if addresses.contains(&address) {
            // The text of Pandoc, whose conversion of such a value ends
            // when its stack is full.
            return Err(PeekError::throw(
                "stack overflow (retrieving a list)".into(),
            ));
        }
        if addresses.len() >= MAX_ACTIVE_OBJECTS {
            return Err(PeekError::throw(weavon_ast::join_text!(
                "more than ",
                MAX_ACTIVE_OBJECTS,
                " objects with changed properties are nested in each other"
            )));
        }
        addresses.push(address);
        Ok(ActiveObject { lua: cx.lua })
    }
}

impl Drop for ActiveObject<'_> {
    fn drop(&mut self) {
        if let Some(active) = active_objects(self.lua) {
            active.addresses.write_ref().pop();
        }
    }
}

struct ConversionCache<'a>(&'a Lua);

impl<'a> ConversionCache<'a> {
    fn install(lua: &'a Lua) -> Self {
        set_converted(lua, Some(Vec::new()));
        Self(lua)
    }
}

impl Drop for ConversionCache<'_> {
    fn drop(&mut self) {
        set_converted(self.0, None);
    }
}
