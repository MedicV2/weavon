//! The `pandoc` module: the Rust functions that the Lua prelude calls.

use std::cell::Cell;

use mlua::{Lua, MultiValue, Table, Value, Variadic};
use weavon_ast::{MetaValue, Pandoc, Row, Text};
use weavon_core::shared::{stringify, stringify_blocks, stringify_meta};

use crate::construct::{Call, construct, version};
use crate::object::{
    METAMETHODS, Node, attribute_list_pairs, cache_of, ensure_cache, new_object, node_type_name,
    set_attribute_list, with_node,
};
use crate::peek::{Cx, LuaText, Peek, PeekError, is_none_or_nil, mismatch, none, retrieving};
use crate::properties::get_property;
use crate::push::{self, METATABLE_PREFIX};
use crate::show::{show_blocks, show_inlines, show_node, show_version};
use crate::tree::{
    SAttributeList, SBlock, SInline, SPandoc, SPandocData, SVersion, blocks_to_ast, inlines_to_ast,
};
use crate::utils;
use crate::walk::{Filter, Subject, apply_fully, check_node, walk_blocks_and_inlines};
use crate::{formats, json, path, text};

mod attributes;

use attributes::attributes;

/// The chunk name of the prelude. A traceback leaves out the frames of
/// this chunk.
const PRELUDE_NAME: &str = "[weavon]";

/// The registry name of the table of Rust functions of the prelude.
pub(crate) const NATIVE: &str = "weavon.native";

/// The largest number of calls of `walk` that are active at one time. Each
/// active call uses the stack of the program, and Lua stops only at 200
/// nested calls of C functions.
const MAX_ACTIVE_WALKS: usize = 20;

/// The settings of one Lua state.
struct Settings {
    max_depth: usize,
    active_walks: Cell<usize>,
}

fn cx(lua: &Lua) -> Cx<'_> {
    let max_depth = lua
        .app_data_ref::<Settings>()
        .map_or(128, |settings| settings.max_depth);
    Cx { lua, max_depth }
}

/// Makes the `pandoc` module and its globals in a Lua state.
///
/// `max_depth` is the largest nesting depth of a document value.
pub(crate) fn install(lua: &Lua, max_depth: usize) -> mlua::Result<()> {
    lua.set_app_data(Settings {
        max_depth,
        active_walks: Cell::new(0),
    });
    lua.set_app_data(crate::peek::ActiveObjects::default());
    let native = lua.create_table()?;
    push::set_value(&native, "metatables", Value::Table(lua.create_table()?))?;
    push::set_value(&native, "typed", Value::Table(lua.create_table()?))?;
    push::set_value(
        &native,
        "constructors",
        Value::Table(push::str_list_words(lua, crate::chunks::constructors())?),
    )?;
    push::set_value(
        &native,
        "constants",
        Value::Table(push::str_list_words(lua, crate::chunks::constants())?),
    )?;
    push::set_value(&native, "types", Value::Table(type_tables(lua)?))?;
    push::set_value(&native, "json_null", json::null())?;
    push::set_value(&native, "os", push::text(lua, system_os())?)?;
    push::set_value(&native, "arch", push::text(lua, system_arch())?)?;
    let full_mode = lua
        .app_data_ref::<crate::Mode>()
        .is_some_and(|mode| *mode == crate::Mode::Full);
    push::set_value(&native, "full_mode", Value::Boolean(full_mode))?;
    let platform = weavon_core::search_path::Platform::current();
    push::set_value(
        &native,
        "path_separator",
        push::text(lua, &platform.path_separator().to_string())?,
    )?;
    push::set_value(
        &native,
        "search_path_separator",
        push::text(lua, &platform.separator().to_string())?,
    )?;
    push::set_value(
        &native,
        "docs",
        Value::Table(
            lua.load(crate::chunks::docs())
                .set_name(weavon_ast::join_text!("=", PRELUDE_NAME))
                .eval::<Table>()?,
        ),
    )?;
    lua.set_named_registry_value(NATIVE, native.clone())?;
    crate::bridge::install(lua, &native)?;
    push::set_value(
        &native,
        "pandoc_error",
        Value::Function(lua.create_function(|lua, value: Value| {
            if let Value::UserData(ref ud) = value
                && ud.is::<crate::log::LuaError>()
            {
                return Ok(value);
            }
            let text = match value {
                Value::String(s) => s,
                other => lua.create_string(other.to_string()?)?,
            };
            Ok(Value::UserData(
                lua.create_userdata(crate::log::LuaError(text))?,
            ))
        })?),
    )?;
    push::set_value(
        &native,
        "call",
        Value::Function(lua.create_function(|lua, arguments: Variadic<Value>| {
            let cx = cx(lua);
            let mut results = Vec::new();
            match dispatch(&cx, &arguments) {
                Ok(values) => {
                    results.push(Value::Boolean(true));
                    results.extend(values);
                }
                Err(error) => {
                    results.push(Value::Boolean(false));
                    results.push(error.to_lua_value(lua)?);
                }
            }
            Ok(MultiValue::from_vec(results))
        })?),
    )?;
    lua.load(crate::chunks::prelude())
        .set_name(weavon_ast::join_text!("=", PRELUDE_NAME))
        .call::<()>(native.clone())?;
    crate::sandbox::install_cputime(lua)?;
    let metatables = push::get_table(&native, "metatables")?;
    for pair in metatables.pairs::<Value, Value>() {
        if let (Value::String(name), Value::Table(metatable)) = pair? {
            lua.set_named_registry_value(
                &weavon_ast::join_text!(METATABLE_PREFIX, name.text()),
                metatable,
            )?;
        }
    }
    let typed = push::get_table(&native, "typed")?;
    for pair in typed.pairs::<Value, Value>() {
        if let (Value::String(name), Value::Table(metatable)) = pair? {
            lua.set_named_registry_value(
                &weavon_ast::join_text!("weavon.typed.", name.text()),
                metatable,
            )?;
        }
    }
    let pandoc = push::raw_get_table(&lua.globals(), "pandoc")?;
    crate::layout::install_constants(lua, &push::raw_get_table(&pandoc, "layout")?)?;
    let cli: Table = lua
        .load(crate::chunks::cli())
        .set_name(weavon_ast::join_text!("=", PRELUDE_NAME))
        .call(native.clone())?;
    push::raw_set_value(&pandoc, "cli", Value::Table(cli.clone()))?;
    if let Value::Table(package) = push::raw_get_value(&lua.globals(), "package")?
        && let Value::Table(loaded) = push::raw_get_value(&package, "loaded")?
    {
        push::raw_set_value(&loaded, "pandoc.cli", Value::Table(cli))?;
    }
    lua.set_named_registry_value(METAMETHODS, push::get_table(&native, "metamethods")?)?;
    lua.set_named_registry_value(
        crate::script::WRITE_CLASSIC,
        push::get_function(&native, "write_classic_pcall")?,
    )?;
    lua.set_named_registry_value(
        crate::source::SOURCES_MT,
        push::get_table(&native, "sources_mt")?,
    )?;
    let globals = lua.globals();
    push::set_value(
        &globals,
        "PANDOC_VERSION",
        new_object(lua, Node::Version(SVersion::new_lua(lua, vec![3, 14])?))?,
    )?;
    push::set_value(
        &globals,
        "PANDOC_API_VERSION",
        new_object(
            lua,
            Node::Version(SVersion::new_lua(lua, weavon_ast::API_VERSION.to_vec())?),
        )?,
    )?;
    Ok(())
}

/// Resets per-document runtime bookkeeping stored in `lua`'s app data and
/// refreshes immutable version globals before reusing a pooled Lua state.
pub(crate) fn reset_runtime_state(lua: &Lua) -> mlua::Result<()> {
    if let Some(settings) = lua.app_data_ref::<Settings>() {
        settings.active_walks.set(0);
    }
    if let Some(active) = lua.app_data_ref::<crate::peek::ActiveObjects>() {
        active.clear();
    }
    let globals = lua.globals();
    push::set_value(
        &globals,
        "PANDOC_VERSION",
        new_object(lua, Node::Version(SVersion::new_lua(lua, vec![3, 14])?))?,
    )?;
    push::set_value(
        &globals,
        "PANDOC_API_VERSION",
        new_object(
            lua,
            Node::Version(SVersion::new_lua(lua, weavon_ast::API_VERSION.to_vec())?),
        )?,
    )?;
    Ok(())
}

/// Makes the table that tells the prelude the members of each object type.
#[inline(never)]
fn type_tables(lua: &Lua) -> mlua::Result<Table> {
    let types = lua.create_table()?;
    for line in crate::chunks::type_specs().lines() {
        let mut parts = line.split('|');
        let name = parts.next().unwrap_or("");
        let properties = parts.next().unwrap_or("");
        let readonly_list = parts.next().unwrap_or("");
        let alias_list = parts.next().unwrap_or("");
        let methods = parts.next().unwrap_or("");

        let table = lua.create_table()?;
        let getters = lua.create_table()?;
        let setters = lua.create_table()?;
        let readonly = lua.create_table()?;
        for prop in properties.split(' ').filter(|s| !s.is_empty()) {
            push::set_value(&getters, prop, Value::Boolean(true))?;
            push::set_value(&setters, prop, Value::Boolean(true))?;
        }
        for prop in readonly_list.split(' ').filter(|s| !s.is_empty()) {
            push::set_value(&getters, prop, Value::Boolean(true))?;
            push::set_value(&readonly, prop, Value::Boolean(true))?;
        }
        let aliases = lua.create_table()?;
        for entry in alias_list.split(' ').filter(|s| !s.is_empty()) {
            if entry == "@A" {
                for (k, path) in [
                    ("identifier", "attr identifier"),
                    ("classes", "attr classes"),
                    ("attributes", "attr attributes"),
                ] {
                    push::set_value(&aliases, k, Value::Table(push::str_list_words(lua, path)?))?;
                }
            } else if let Some((k, path)) = entry.split_once('=') {
                let mut segs = Vec::new();
                for seg in path.split('.') {
                    segs.push(push::text(lua, seg)?);
                }
                push::set_value(&aliases, k, Value::Table(push::seq(lua, segs)?))?;
            }
        }
        push::set_value(&table, "getters", Value::Table(getters))?;
        push::set_value(&table, "setters", Value::Table(setters))?;
        push::set_value(&table, "readonly", Value::Table(readonly))?;
        push::set_value(&table, "aliases", Value::Table(aliases))?;
        push::set_value(
            &table,
            "method_names",
            Value::Table(push::str_list_words(lua, methods)?),
        )?;
        push::set_value(&types, name, Value::Table(table))?;
    }
    Ok(types)
}

fn argument(arguments: &[Value], index: usize) -> Value {
    arguments.get(index).cloned().unwrap_or_else(none)
}

pub(crate) fn name_argument(arguments: &[Value], index: usize) -> Peek<String> {
    match arguments.get(index) {
        Some(Value::String(name)) => Ok((name.text()).into_string()),
        _ => Err(PeekError::throw("internal error: no name".to_string())),
    }
}

fn one(value: Value) -> Peek<Vec<Value>> {
    Ok(vec![value])
}

/// Runs one operation of the prelude. The first argument is its name.
fn dispatch(cx: &Cx, arguments: &[Value]) -> Peek<Vec<Value>> {
    let operation = name_argument(arguments, 0)?;
    let rest = arguments.get(1..).unwrap_or_default();
    let lua = cx.lua;
    weavon_ast::match_name! { operation.as_str(),
        "typename" => {
            let value = argument(rest, 0);
            match node_type_name(&value) {
                Some(name) => one(push::text(lua, name)?),
                None => one(Value::Nil),
            }
        },
        "userdata_name" => {
            let name = match argument(rest, 0) {
                Value::UserData(userdata) => userdata.type_name().ok(),
                _ => None,
            };
            match name {
                Some(name) => one(Value::String(name)),
                None => one(Value::Nil),
            }
        },
        "cache" => match argument(rest, 0) {
            Value::UserData(object) => one(Value::Table(ensure_cache(lua, &object)?)),
            other => Err(mismatch("userdata", &other)),
        },
        "repl_terminal" => one(Value::Boolean(crate::repl::is_terminal())),
        "repl_banner" => {
            crate::repl::banner_stdout(lua);
            Ok(Vec::new())
        },
        "error" => error_operation(rest),
        "construct" => {
            let name = name_argument(rest, 0)?;
            let call = Call {
                cx,
                name: &name,
                arguments: rest.get(1..).unwrap_or_default(),
            };
            let value = construct(&call)?;
            if let Some(result) = with_node(&value, |node| check_node(cx, node)) {
                result?;
            }
            one(value)
        },
        "get" => get_operation(cx, rest),
        "method" => {
            let type_name = name_argument(rest, 0)?;
            let name = name_argument(rest, 1)?;
            method(cx, &type_name, &name, rest.get(2..).unwrap_or_default()).and_then(one)
        },
        "walk" => {
            let type_name = name_argument(rest, 0)?;
            method(cx, &type_name, "walk", rest.get(1..).unwrap_or_default()).and_then(one)
        },
        "eq" => eq_operation(cx, rest),
        "tostring" => tostring_operation(cx, rest),
        "concat" => concat_operation(cx, rest),
        "attributes" => attributes(cx, rest),
        "version" => versions(cx, rest),
        "list_walk" | "list_clone" | "list_show" => list_operation(cx, &operation, rest),
        "stringify" => one(push::text(lua, &stringify_value(cx, &argument(rest, 0))?)?),
        "utils" => {
            let name = name_argument(rest, 0)?;
            let call = Call {
                cx,
                name: name.strip_prefix("structure_").unwrap_or(&name),
                arguments: rest.get(1..).unwrap_or_default(),
            };
            if name.starts_with("structure_") {
                crate::structure::call(&call).and_then(one)
            } else {
                utils::call(&call, &name).and_then(one)
            }
        },
        "structure" | "layout" | "image" | "simple_table" | "options" | "source" => {
            let name = name_argument(rest, 0)?;
            let call = Call {
                cx,
                name: &name,
                arguments: rest.get(1..).unwrap_or_default(),
            };
            weavon_ast::match_name! { operation.as_str(),
                "structure" => crate::structure::call(&call),
                "layout" => crate::layout::call(&call),
                "options" => crate::options::call(&call),
                "source" => crate::source::call(&call),
                "image" => crate::image::call(&call),
                _ => crate::simple_table::call(&call),
            }
            .and_then(one)
        },
        "template" => {
            let name = name_argument(rest, 0)?;
            let call = Call {
                cx,
                name: &name,
                arguments: rest.get(1..).unwrap_or_default(),
            };
            crate::template::call(&call, &name).and_then(one)
        },
        "path" | "text" | "json" | "format" => {
            let name = name_argument(rest, 0)?;
            let call = Call {
                cx,
                name: &name,
                arguments: rest.get(1..).unwrap_or_default(),
            };
            weavon_ast::match_name! { operation.as_str(),
                "path" => path::call(&call, &name),
                "text" => text::call(&call, &name),
                "format" => formats::call(&call, &name),
                _ => json::call(&call, &name),
            }
        },
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "internal error: unknown operation ",
            other
        ))),
    }
}

fn error_operation(rest: &[Value]) -> Peek<Vec<Value>> {
    let op = name_argument(rest, 0)?;
    match op.as_str() {
        "get" => one(Value::Nil),
        "set" => Err(PeekError::string_error(
            "Cannot set unknown property.".into(),
        )),
        "tostring" => match argument(rest, 1) {
            Value::UserData(ud) => {
                let err = ud
                    .borrow::<crate::log::LuaError>()
                    .map_err(|_| mismatch("PandocError", &Value::UserData(ud.clone())))?;
                one(Value::String(err.0.clone()))
            }
            other => Err(mismatch("PandocError", &other)),
        },
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "internal error: unknown error operation ",
            other
        ))),
    }
}

fn get_operation(cx: &Cx, rest: &[Value]) -> Peek<Vec<Value>> {
    let lua = cx.lua;
    let object = argument(rest, 0);
    let key = name_argument(rest, 1)?;
    let cached = match &object {
        Value::UserData(userdata) => cache_of(userdata).is_some_and(|t| !t.is_empty()),
        _ => false,
    };
    // The getter of Pandoc reads the object with its cached
    // properties first, so a bad cached value gives its error here.
    let value = if cached {
        let type_name = node_type_name(&object).unwrap_or("");
        let node = cx.object(type_name, &object).map_err(PeekError::thrown)?;
        get_property(lua, &node, &key)?
    } else {
        with_node(&object, |node| get_property(lua, node, &key))
            .transpose()?
            .unwrap_or(Value::Nil)
    };
    one(value)
}

fn eq_operation(cx: &Cx, rest: &[Value]) -> Peek<Vec<Value>> {
    let (first, second) = (argument(rest, 0), argument(rest, 1));
    let type_name = node_type_name(&first)
        .or_else(|| node_type_name(&second))
        .unwrap_or("");
    let read = |value: &Value| match cx.object(type_name, value) {
        Ok(node) => Ok(Some(node)),
        Err(err) if err.is_failure() => Ok(None),
        Err(thrown) => Err(thrown),
    };
    let (first, second) = (read(&first)?, read(&second)?);
    one(Value::Boolean(first.is_some() && first == second))
}

fn tostring_operation(cx: &Cx, rest: &[Value]) -> Peek<Vec<Value>> {
    let lua = cx.lua;
    let value = argument(rest, 0);
    let type_name = node_type_name(&value).unwrap_or("");
    if type_name == "ListAttributes"
        && let Value::UserData(ref data) = value
    {
        return one(push::text(
            lua,
            &format!("ListAttributes: {:p}", data.to_pointer()),
        )?);
    }
    if type_name == "Version" {
        let call = Call {
            cx,
            name: "",
            arguments: rest,
        };
        let parts = call.required(0, "version", |v| version(cx, v))?;
        let text = show_version(&parts);
        return one(push::text(lua, &text)?);
    }
    let node = cx.object(type_name, &value).map_err(PeekError::thrown)?;
    let text = show_node(&node, cx.max_depth)?.unwrap_or_default();
    one(push::text(lua, &text)?)
}

fn concat_operation(cx: &Cx, rest: &[Value]) -> Peek<Vec<Value>> {
    let lua = cx.lua;
    let call = Call {
        cx,
        name: "",
        arguments: rest,
    };
    let first = call.spandoc(0, "a")?;
    let second = call.spandoc(1, "b")?;
    let mut meta = first.data().meta.clone();
    meta.0.extend(
        second
            .data()
            .meta
            .0
            .iter()
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    let mut blocks = Vec::with_capacity(first.data().blocks.len() + second.data().blocks.len());
    blocks.extend(first.data().blocks.iter().cloned());
    blocks.extend(second.data().blocks.iter().cloned());
    let merged = SPandoc::new(cx, SPandocData { meta, blocks })?;
    one(push::spandoc(lua, &merged)?)
}

fn list_operation(cx: &Cx, operation: &str, rest: &[Value]) -> Peek<Vec<Value>> {
    let lua = cx.lua;
    let kind = name_argument(rest, 0)?;
    let call = Call {
        cx,
        name: "",
        arguments: rest.get(1..).unwrap_or_default(),
    };
    let node = if kind == "Inlines" {
        ListNode::Inlines(call.sinlines(0, "self")?)
    } else {
        ListNode::Blocks(call.sblocks(0, "self")?)
    };
    match (operation, node) {
        ("list_show", ListNode::Inlines(items)) => one(push::text(
            lua,
            &show_inlines(&inlines_to_ast(&items), cx.max_depth),
        )?),
        ("list_show", ListNode::Blocks(items)) => one(push::text(
            lua,
            &show_blocks(&blocks_to_ast(&items), cx.max_depth),
        )?),
        ("list_clone", ListNode::Inlines(items)) => one(push::sinlines(lua, &items)?),
        ("list_clone", ListNode::Blocks(items)) => one(push::sblocks(lua, &items)?),
        (_, ListNode::Inlines(mut items)) => {
            let filter = Filter::peek(&call.argument(1))?;
            walking(cx, || {
                walk_blocks_and_inlines(cx, &filter, Subject::Inlines(&mut items))
            })?;
            one(push::sinlines(lua, &items)?)
        }
        (_, ListNode::Blocks(mut items)) => {
            let filter = Filter::peek(&call.argument(1))?;
            walking(cx, || {
                walk_blocks_and_inlines(cx, &filter, Subject::Blocks(&mut items))
            })?;
            one(push::sblocks(lua, &items)?)
        }
    }
}

enum ListNode {
    Inlines(Vec<SInline>),
    Blocks(Vec<SBlock>),
}

/// Runs `walk` and counts the calls of `walk` that are active.
fn walking(cx: &Cx, walk: impl FnOnce() -> Peek<()>) -> Peek<()> {
    let active = |change: fn(usize) -> usize| {
        cx.lua.app_data_ref::<Settings>().map(|settings| {
            let count = change(settings.active_walks.get());
            settings.active_walks.set(count);
            count
        })
    };
    if active(|count| count + 1).is_some_and(|count| count > MAX_ACTIVE_WALKS) {
        active(|count| count.saturating_sub(1));
        return Err(PeekError::throw(weavon_ast::join_text!(
            "more than ",
            MAX_ACTIVE_WALKS,
            " calls of walk are active"
        )));
    }
    let result = walk();
    active(|count| count.saturating_sub(1));
    result
}

/// Returns the name of the parameter `self` of a method, which is part of
/// the error text.
fn self_parameter(type_name: &str, method: &str) -> &'static str {
    match (type_name, method) {
        ("Block", "clone") => "block",
        ("Inline", "clone") => "Inline",
        ("Attr", "clone") => "Attr",
        ("Pandoc", "clone") => "doc",
        ("Citation", "clone") => "obj",
        ("ListAttributes", "clone") => "a",
        ("Caption", "clone") => "capt",
        _ => "self",
    }
}

/// Runs a method of an object type.
fn method(cx: &Cx, type_name: &str, name: &str, arguments: &[Value]) -> Peek<Value> {
    let lua = cx.lua;
    let call = Call {
        cx,
        name,
        arguments,
    };
    let parameter = self_parameter(type_name, name);
    let mut node = call.required(0, parameter, |value| {
        let node = cx.object(type_name, value);
        if type_name == "Pandoc" {
            retrieving("Pandoc", node)
        } else {
            node
        }
    })?;
    match name {
        "clone" => {}
        "show" => {
            let stats = node.stats();
            crate::runtime::charge_host_work(
                lua,
                1_000u64.saturating_add((stats.expanded_nodes as u64).saturating_mul(64)),
            )?;
            let text = show_node(&node, cx.max_depth)?.unwrap_or_default();
            return Ok(push::text(lua, &text)?);
        }
        "normalize" => {
            if let Node::Pandoc(doc) = &mut node {
                let stats = doc.stats();
                crate::runtime::charge_host_work(
                    lua,
                    1_000u64.saturating_add((stats.expanded_nodes as u64).saturating_mul(64)),
                )?;
                let mut ast = doc.to_ast();
                crate::normalize::normalize(&mut ast);
                *doc = SPandoc::from_ast(lua, &ast)?;
            }
        }
        "walk" => {
            let filter = Filter::peek(&call.argument(1))?;
            walking(cx, || match &mut node {
                Node::Pandoc(doc) => apply_fully(cx, &filter, doc),
                Node::Inline(inline) => {
                    walk_blocks_and_inlines(cx, &filter, Subject::Inline(inline))
                }
                Node::Block(block) => walk_blocks_and_inlines(cx, &filter, Subject::Block(block)),
                Node::Cell(cell) => walk_blocks_and_inlines(cx, &filter, Subject::Cell(cell)),
                Node::Row(row) => walk_blocks_and_inlines(cx, &filter, Subject::Row(row)),
                _ => Ok(()),
            })?;
        }
        other => {
            return Err(PeekError::throw(weavon_ast::join_text!(
                "internal error: unknown method ",
                other
            )));
        }
    }
    Ok(new_object(lua, node)?)
}

/// The operations of a `Version` object.
fn versions(cx: &Cx, arguments: &[Value]) -> Peek<Vec<Value>> {
    let lua = cx.lua;
    let operation = name_argument(arguments, 0)?;
    let first = argument(arguments, 1);
    weavon_ast::match_name! { operation.as_str(),
        "construct" => {
            let call = Call {
                cx,
                name: "Version",
                arguments: arguments.get(1..).unwrap_or_default(),
            };
            let parts = call.required(0, "version_specifier", |v| version(cx, v))?;
            Ok(vec![new_object(
                lua,
                Node::Version(SVersion::new_lua(lua, parts)?),
            )?])
        },
        "new" => {
            let parts = version(cx, &first).map_err(PeekError::thrown)?;
            Ok(vec![new_object(
                lua,
                Node::Version(SVersion::new_lua(lua, parts)?),
            )?])
        },
        "compare" => {
            let call = Call {
                cx,
                name: "",
                arguments: arguments.get(1..).unwrap_or_default(),
            };
            let left = call.required(0, "v1", |v| version(cx, v))?;
            let right = call.required(1, "v2", |v| version(cx, v))?;
            Ok(vec![Value::Integer(match left.cmp(&right) {
                std::cmp::Ordering::Less => -1,
                std::cmp::Ordering::Equal => 0,
                std::cmp::Ordering::Greater => 1,
            })])
        },
        "set" => {
            let Value::UserData(ref userdata) = first else {
                return Err(mismatch("Version", &first).thrown());
            };
            let cache = match cache_of(userdata) {
                Some(cache) => cache,
                None => {
                    let parts = with_node(&first, |node| match node {
                        Node::Version(parts) => Some(parts.get().to_vec()),
                        _ => None,
                    })
                    .flatten()
                    .ok_or_else(|| mismatch("Version", &first).thrown())?;
                    let cache = ensure_cache(lua, userdata)?;
                    for (index, part) in parts.into_iter().enumerate() {
                        push::raw_set_index(&cache, index + 1, Value::Integer(part))?;
                    }
                    cache
                }
            };
            let key = argument(arguments, 2);
            let value = argument(arguments, 3);
            push::raw_set_value_key(&cache, key, value)?;
            Ok(Vec::new())
        },
        "index" => {
            let key = argument(arguments, 2);
            if let Value::UserData(ref userdata) = first
                && let Some(cache) = cache_of(userdata)
            {
                return Ok(vec![push::raw_get_value_key(&cache, key)?]);
            }
            let parts = version(cx, &first).map_err(PeekError::thrown)?;
            let index = match key {
                Value::Integer(index) => usize::try_from(index.wrapping_sub(1)).ok(),
                Value::Number(_) => cx
                    .integral(&key)
                    .ok()
                    .and_then(|index| usize::try_from(index.wrapping_sub(1)).ok()),
                _ => None,
            };
            let part = index.and_then(|index| parts.get(index));
            Ok(vec![part.map_or(Value::Nil, |part| Value::Integer(*part))])
        },
        "len" | "list" => {
            let call = Call {
                cx,
                name: "",
                arguments: arguments.get(1..).unwrap_or_default(),
            };
            let parts = call.required(0, "version", |v| version(cx, v))?;
            if operation == "len" {
                Ok(vec![Value::Integer(parts.len() as i64)])
            } else {
                let values = parts.into_iter().map(Value::Integer).collect();
                Ok(vec![Value::Table(push::seq(lua, values)?)])
            }
        },
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "internal error: unknown operation ",
            other
        ))),
    }
}

/// Returns the text of a value without its formatting, as
/// `pandoc.utils.stringify` does.
fn stringify_value(cx: &Cx, value: &Value) -> Peek<String> {
    let node = node_type_name(value)
        .map(|type_name| cx.object(type_name, value).map_err(PeekError::thrown))
        .transpose()?;
    match node {
        Some(Node::Inline(inline)) => Ok((stringify(&[inline.to_ast()])).into_string()),
        Some(Node::Block(block)) => Ok((stringify_blocks(&[block.to_ast()])).into_string()),
        Some(Node::Pandoc(doc)) => Ok(stringify_document(&doc.to_ast())),
        Some(Node::Cell(cell)) => {
            Ok((stringify_blocks(&blocks_to_ast(&cell.data().content))).into_string())
        }
        Some(Node::Citation(citation)) => {
            let mut text = (stringify(&inlines_to_ast(&citation.data().prefix))).into_string();
            text.push_str(&stringify(&inlines_to_ast(&citation.data().suffix)));
            Ok(text)
        }
        Some(Node::Caption(caption)) => {
            let mut text = caption
                .data()
                .short
                .as_deref()
                .map_or_else(String::new, |inlines| {
                    (stringify(&inlines_to_ast(inlines))).into_string()
                });
            text.push_str(&stringify_blocks(&blocks_to_ast(&caption.data().long)));
            Ok(text)
        }
        Some(Node::TableHead(head)) => Ok(stringify_rows(&head.to_ast().rows)),
        Some(Node::TableFoot(foot)) => Ok(stringify_rows(&foot.to_ast().rows)),
        Some(Node::Attr(_) | Node::ListAttributes(_)) => Ok(String::new()),
        Some(_) => Err(mismatch("table", value).thrown()),
        None if is_none_or_nil(value)
            || matches!(
                value,
                Value::Function(_) | Value::Thread(_) | Value::UserData(_)
            ) =>
        {
            Err(mismatch("table", value).thrown())
        }
        None => {
            let meta = cx.meta_value(value, 1).map_err(PeekError::thrown)?;
            Ok((stringify_meta(&meta)).into_string())
        }
    }
}

fn stringify_rows(rows: &[Row]) -> String {
    let mut text = String::new();
    for row in rows {
        for cell in &row.cells {
            text.push_str(&stringify_blocks(&cell.content));
        }
    }
    text
}

/// The text of a document as `stringify` of Pandoc gives it: the inlines and
/// blocks of the metadata values in key order, then the blocks. A string or a
/// boolean of the metadata gives no text, because Pandoc collects only the
/// inline elements of the document.
fn stringify_document(doc: &Pandoc) -> String {
    let mut text = String::new();
    let mut stack: Vec<&MetaValue> = doc.meta.0.values().rev().collect();
    while let Some(value) = stack.pop() {
        match value {
            MetaValue::MetaMap(map) => stack.extend(map.values().rev()),
            MetaValue::MetaList(values) => stack.extend(values.iter().rev()),
            MetaValue::MetaInlines(inlines) => text.push_str(&stringify(inlines)),
            MetaValue::MetaBlocks(blocks) => text.push_str(&stringify_blocks(blocks)),
            MetaValue::MetaString(_) | MetaValue::MetaBool(_) => {}
        }
    }
    text.push_str(&stringify_blocks(&doc.blocks));
    text
}

/// Makes the list `PANDOC_STATE.FIELD` from strings.
pub(crate) fn string_list(lua: &Lua, items: &[Text]) -> mlua::Result<Value> {
    push::list(lua, items, |lua, item| push::text(lua, item))
}

/// The operating system name of GHC (`System.Info.os`).
fn system_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "mingw32",
        other => other,
    }
}

/// The architecture name of GHC (`System.Info.arch`).
fn system_arch() -> &'static str {
    std::env::consts::ARCH
}
