//! Template lookup, compilation, and rendering for Lua.

use std::cell::Cell;
use std::rc::Rc;
use weavon_core::shared::IntoText;

use mlua::{Lua, Table, UserData, UserDataFields, Value};
use weavon_ast::{Inline, MetaValue};
use weavon_core::{Context, Error, FormatId};
use weavon_templates::{Context as TemplateContext, Template, Val};

use crate::construct::Call;
use crate::layout::userdata as doc_userdata;
use crate::peek::{Cx, LuaText, Peek, PeekError, depth_message, mismatch};
use crate::push;

/// Maximum total nodes visited when converting a Lua table to a
/// [`TemplateContext`] (prevents exponential DAG-to-tree blowup such as
/// `x = {x, x}`).
const MAX_CONTEXT_NODES: usize = 200_000;

/// Maximum cumulative string bytes allocated when converting a Lua table to a
/// [`TemplateContext`] (16 MiB).
const MAX_CONTEXT_BYTES: usize = 16 * 1024 * 1024;

const MAX_SOURCE_BYTES: usize = 1 << 20;
const MAX_LIVE_BYTES: usize = 64 << 20;
const MAX_RENDER_WORK_BYTES: usize = 64 << 20;
const MAX_OUTPUT_BYTES: usize = 16 << 20;

#[derive(Clone)]
struct LiveBytes {
    used: Rc<Cell<usize>>,
    limit: usize,
}

impl Default for LiveBytes {
    fn default() -> Self {
        Self {
            used: Rc::default(),
            limit: MAX_LIVE_BYTES,
        }
    }
}

/// A compiled template and its share of the Lua state's template budget.
pub(crate) struct LuaTemplate {
    template: Template,
    live: LiveBytes,
    bytes: usize,
    _alloc: Option<crate::tree::AstAlloc>,
}

impl Drop for LuaTemplate {
    fn drop(&mut self) {
        self.live
            .used
            .set(self.live.used.get().saturating_sub(self.bytes));
    }
}

pub(crate) fn userdata(lua: &Lua, template: Template) -> mlua::Result<Value> {
    let live = match lua.app_data_ref::<LiveBytes>() {
        Some(live) => LiveBytes::clone(&live),
        None => {
            let live = LiveBytes::default();
            lua.set_app_data(live.clone());
            live
        }
    };
    let bytes = template.estimated_size();
    let total = live.used.get().saturating_add(bytes);
    if total > live.limit {
        return Err(mlua::Error::RuntimeError(
            "compiled templates exceeded live size limit".into(),
        ));
    }
    let alloc = crate::tree::alloc_lua(lua, bytes)?;
    live.used.set(total);
    Ok(Value::UserData(lua.create_userdata(LuaTemplate {
        template,
        live,
        bytes,
        _alloc: alloc,
    })?))
}

impl UserData for LuaTemplate {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        crate::object::typed_fields(fields, "Template", &[]);
    }
}

struct ContextBudget {
    nodes: usize,
    bytes: usize,
}

impl ContextBudget {
    fn new() -> Self {
        Self { nodes: 0, bytes: 0 }
    }

    fn charge(&mut self, nodes: usize, bytes: usize) -> Peek<()> {
        self.nodes = self.nodes.saturating_add(nodes);
        self.bytes = self.bytes.saturating_add(bytes);
        if self.nodes > MAX_CONTEXT_NODES || self.bytes > MAX_CONTEXT_BYTES {
            return Err(PeekError::string_error(
                "template context exceeded size limit".to_owned(),
            ));
        }
        Ok(())
    }

    fn remaining_nodes(&self) -> usize {
        MAX_CONTEXT_NODES.saturating_sub(self.nodes)
    }
}

/// Runs the function `name` of `pandoc.template` with the arguments of
/// `call`: `compile` returns a compiled [`LuaTemplate`] userdata, `apply`
/// renders a compiled [`LuaTemplate`] userdata (or raw template text) with
/// a bounded context table and returns the rendered document.
pub(crate) fn call(call: &Call, name: &str) -> Peek<Value> {
    let cx = call.cx;
    weavon_ast::match_name! { name,
        "get" => Ok(Value::Nil),
        "set" => Err(PeekError::string_error(
            "Cannot set unknown property.".into(),
        )),
        "tostring" => {
            let value = call.argument(0);
            let Value::UserData(data) = value else {
                return Err(mismatch("Template", &value));
            };
            if !data.is::<LuaTemplate>() {
                return Err(mismatch("Template", &Value::UserData(data)));
            }
            Ok(push::text(
                cx.lua,
                &format!("Template: {:p}", data.to_pointer()),
            )?)
        },
        "apply" => {
            let template = call.required(0, "template", |v| extract_template(cx, v))?;
            let context = call.required(1, "context", |v| context(cx, v))?;
            let mut out_cap = MAX_OUTPUT_BYTES;
            let mut work_cap = MAX_RENDER_WORK_BYTES;
            if let Some(mut rem) = crate::tree::remaining_memory(cx.lua) {
                if rem < (1 << 20) {
                    let _ = cx.lua.gc_collect();
                    let _ = cx.lua.gc_collect();
                    rem = crate::tree::remaining_memory(cx.lua).unwrap_or(out_cap);
                }
                out_cap = out_cap.min(rem);
                work_cap = work_cap.min(rem.saturating_mul(2));
            }
            let text = template
                .render_limited(&context, work_cap, out_cap)
                .ok_or_else(|| {
                    PeekError::string_error("template render exceeded size limit".into())
                })?;
            crate::runtime::charge_host_work(
                cx.lua,
                1_000u64.saturating_add((text.len() as u64).saturating_mul(8)),
            )?;
            doc_userdata(cx.lua, weavon_layout::literal(text))
        },
        "meta_to_context" => {
            let meta = call.required(0, "meta", |value| cx.meta(value))?;
            let render_blocks = call.argument(1);
            let render_inlines = call.argument(2);
            let table = context_table(cx.lua)?;
            for (key, value) in meta.0 {
                crate::push::raw_set_value(
                    &table,
                    key.as_str(),
                    meta_value(cx, value, &render_blocks, &render_inlines)?,
                )?;
            }
            Ok(Value::Table(table))
        },
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "internal error: unknown function pandoc.template.",
            other
        ))),
    }
}

pub(crate) fn extract_template(cx: &Cx, value: &Value) -> Peek<Template> {
    if let Value::UserData(ud) = value
        && let Ok(tpl) = ud.borrow::<LuaTemplate>()
    {
        return Ok(tpl.template.clone());
    }
    if !matches!(value, Value::String(_)) {
        return Err(mismatch("Template", value));
    }
    let source = cx.text(value)?;
    compile(cx, &source, Some("templates/default.custom"), None)
        .map_err(|error| PeekError::failure(error.text()))
}

pub(crate) fn file(call: &Call, host: &mut Context) -> Peek<Value> {
    let cx = call.cx;
    let name = call.required(
        0,
        if call.name == "default" {
            "format"
        } else {
            "filename"
        },
        |v| cx.text(v),
    )?;
    let limit = usize::try_from(host.limits.max_resource_size).unwrap_or(usize::MAX);
    let data_name = if call.name == "default" {
        if matches!(
            FormatId::from_name(name.as_str()),
            Some(
                FormatId::Csljson
                    | FormatId::Fb2
                    | FormatId::Ipynb
                    | FormatId::Json
                    | FormatId::Native
                    | FormatId::Pptx
                    | FormatId::Xml
            )
        ) {
            return Ok(push::text(cx.lua, "")?);
        }
        weavon_ast::join_text!("default.", template_format(&name))
    } else {
        if let Some(text) = read_text(host, &name, limit)? {
            return Ok(push::text(cx.lua, &text)?);
        }
        name.rsplit('/').next().unwrap_or(&name).to_owned()
    };
    Ok(push::text(
        cx.lua,
        &data_template(host, &data_name, limit)?,
    )?)
}

fn template_format(format: &str) -> &str {
    match FormatId::from_name(format) {
        Some(FormatId::AsciidocLegacy | FormatId::Asciidoctor) => "asciidoc",
        Some(
            FormatId::BbcodeFluxbb
            | FormatId::BbcodeHubzilla
            | FormatId::BbcodePhpbb
            | FormatId::BbcodeSteam
            | FormatId::BbcodeXenforo,
        ) => "bbcode",
        Some(FormatId::CommonmarkX | FormatId::Gfm) => "commonmark",
        Some(FormatId::Docbook) => "docbook5",
        Some(FormatId::Docx) => "openxml",
        Some(FormatId::Epub) => "epub3",
        Some(FormatId::Fodt | FormatId::Odt) => "opendocument",
        Some(FormatId::Html) => "html5",
        Some(FormatId::Jats) => "jats_archiving",
        Some(
            FormatId::MarkdownGithub
            | FormatId::MarkdownMmd
            | FormatId::MarkdownPhpextra
            | FormatId::MarkdownStrict,
        ) => "markdown",
        _ => format,
    }
}

fn read_text(host: &mut Context, path: &str, limit: usize) -> Peek<Option<String>> {
    match host.host().read_file_limited(path, limit) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(|text| Some(text.trim_start_matches('\u{feff}').replace('\r', "")))
            .map_err(|error| PeekError::throw(error.to_string())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(PeekError::throw(weavon_ast::join_text!(
            "Could not read template ",
            path,
            ": ",
            error
        ))),
    }
}

fn data_template(host: &mut Context, name: &str, limit: usize) -> Peek<String> {
    let path = weavon_ast::join_text!("templates/", name);
    let dirs: Vec<String> = host.state.all_data_dirs().map(ToOwned::to_owned).collect();
    for directory in dirs {
        let file = weavon_ast::join_text!(directory, "/", path);
        if let Some(text) = read_text(host, &file, limit)? {
            return Ok(text);
        }
    }
    let text = builtin_template(name).ok_or_else(|| {
        PeekError::throw(Error::CouldNotFindDataFile(path.into_text()).to_string())
    })?;
    if text.len() > limit {
        return Err(PeekError::throw(
            "template source exceeded size limit".into(),
        ));
    }
    Ok(text.to_owned())
}

/// Returns the embedded template `name` of `weavon-data`, for example
/// `default.latex` or the partial `common.latex`.
fn builtin_template(name: &str) -> Option<&'static str> {
    // The folder holds the licence of the templates, which is not a template.
    if name == "LICENSE" {
        return None;
    }
    let bytes = weavon_data::data_file(&weavon_ast::join_text!("templates/", name))?;
    std::str::from_utf8(bytes).ok()
}

pub(crate) fn compile_userdata(call: &Call, host: &mut Context) -> Peek<Value> {
    let source = call.required(0, "template", |v| call.cx.text(v))?;
    let path = call.optional(1, "path", |v| call.cx.text(v))?;
    let template = compile(call.cx, &source, path.as_deref(), Some(host))?;
    userdata(call.cx.lua, template).map_err(|error| match error {
        mlua::Error::RuntimeError(text) => PeekError::throw(text),
        other => other.into(),
    })
}

fn compile(
    cx: &Cx,
    source: &str,
    path: Option<&str>,
    mut context: Option<&mut Context>,
) -> Peek<Template> {
    let limit = context.as_ref().map_or(MAX_SOURCE_BYTES, |context| {
        usize::try_from(context.limits.max_resource_size)
            .unwrap_or(usize::MAX)
            .min(MAX_SOURCE_BYTES)
    });
    let limit_error = "template source exceeded size limit";
    let mut remaining = limit
        .checked_sub(source.len())
        .ok_or_else(|| PeekError::throw(limit_error.into()))?;
    Template::compile(
        path.unwrap_or("templates/default"),
        source,
        cx.max_depth,
        &mut |partial| {
            let Some(context) = context.as_deref_mut() else {
                return Err(weavon_ast::join_text!(
                    "Could not find template partial ",
                    partial
                ));
            };
            let name = partial.rsplit('/').next().unwrap_or(partial);
            let local = if path.is_some() {
                read_text(context, partial, remaining).map_err(|error| error.text())?
            } else {
                None
            };
            let text = match local {
                Some(text) => text,
                None => data_template(context, name, remaining).map_err(|error| error.text())?,
            };
            remaining = remaining.checked_sub(text.len()).ok_or(limit_error)?;
            Ok(text)
        },
    )
    .map_err(|error| PeekError::throw(error.to_string()))
}

/// The template context of a table: each string key with its value.
pub(crate) fn context(cx: &Cx, value: &Value) -> Peek<TemplateContext> {
    let Value::Table(table) = value else {
        return Err(mismatch("table", value).with_retrieving("Map"));
    };
    let mut budget = ContextBudget::new();
    let mut context = TemplateContext::new();
    for pair in table.clone().pairs::<Value, Value>() {
        let (key, value) = pair?;
        if let Value::String(key) = key {
            let key_text = key.text();
            budget.charge(1, key_text.len())?;
            context.insert(key_text, template_value(cx, &value, 1, &mut budget)?);
        }
    }
    Ok(context)
}

/// A template value: a string or a number gives text, a boolean a flag, a
/// list a list, a table with string keys a map, and a `Doc` of `apply`
/// its text. `level` counts the tables around the value.
fn template_value(cx: &Cx, value: &Value, level: usize, budget: &mut ContextBudget) -> Peek<Val> {
    if level > cx.max_depth {
        return Err(PeekError::string_error(depth_message(cx.max_depth)));
    }
    budget.charge(1, 0)?;
    Ok(match value {
        Value::Nil => Val::Null,
        Value::Boolean(flag) => Val::Bool(*flag),
        Value::String(_) | Value::Integer(_) | Value::Number(_) => {
            let text = cx.text(value)?;
            budget.charge(0, text.len())?;
            Val::text(text)
        }
        Value::Table(table) => {
            let length = table.raw_len();
            if length > 0 {
                let mut items = Vec::with_capacity(length.min(budget.remaining_nodes()));
                for index in 1..=length {
                    let item = crate::push::raw_get_index(table, index)?;
                    items.push(template_value(cx, &item, level + 1, budget)?);
                }
                Val::List(items)
            } else {
                let mut map = TemplateContext::new();
                for pair in table.clone().pairs::<Value, Value>() {
                    let (key, item) = pair?;
                    if let Value::String(key) = key {
                        let key_text = key.text();
                        budget.charge(1, key_text.len())?;
                        map.insert(key_text, template_value(cx, &item, level + 1, budget)?);
                    }
                }
                Val::Map(map)
            }
        }
        other => {
            let doc = crate::layout::read(cx, other)?;
            budget.charge(0, doc.estimated_size())?;
            Val::Simple(doc)
        }
    })
}

pub(crate) fn context_table(lua: &Lua) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    push::raw_set_text(lua, &metatable, "__name", "pandoc Context")?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

fn meta_value(cx: &Cx, value: MetaValue, blocks: &Value, inlines: &Value) -> Peek<Value> {
    let render = |callback: &Value, value: Value| -> Peek<Value> {
        let Value::Function(callback) = callback else {
            return Err(PeekError::throw(weavon_ast::join_text!(
                "attempt to call a ",
                crate::peek::lua_type_name(callback),
                " value"
            )));
        };
        let rendered = callback.call::<Value>(value)?;
        doc_userdata(cx.lua, crate::layout::read(cx, &rendered)?)
    };
    match value {
        MetaValue::MetaBool(flag) => Ok(Value::Boolean(flag)),
        MetaValue::MetaString(text) => {
            render(inlines, push::inlines(cx.lua, &[Inline::Str(text)])?)
        }
        MetaValue::MetaInlines(items) => render(inlines, push::inlines(cx.lua, &items)?),
        MetaValue::MetaBlocks(items) => render(blocks, push::blocks(cx.lua, &items)?),
        MetaValue::MetaList(items) => {
            let table = cx.lua.create_table_with_capacity(items.len(), 0)?;
            for (index, item) in items.into_iter().enumerate() {
                push::raw_set_index(&table, index + 1, meta_value(cx, item, blocks, inlines)?)?;
            }
            Ok(Value::Table(table))
        }
        MetaValue::MetaMap(items) => {
            let table = context_table(cx.lua)?;
            for (key, item) in items {
                push::raw_set_value(&table, key.as_str(), meta_value(cx, item, blocks, inlines)?)?;
            }
            Ok(Value::Table(table))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_templates_share_a_live_budget_and_gc_releases_it() {
        let lua = Lua::new();
        crate::module::install(&lua, 128).unwrap();
        let tpl = Template::compile("test", "a test", 16, &mut |_| {
            Err::<String, _>("no partials")
        })
        .unwrap();
        let limit = tpl.estimated_size() * 2;
        let budget = LiveBytes {
            used: Rc::default(),
            limit,
        };
        lua.set_app_data(budget.clone());
        let first = userdata(&lua, tpl.clone()).unwrap();
        let second = userdata(&lua, tpl.clone()).unwrap();
        assert_eq!(budget.used.get(), limit);
        assert!(userdata(&lua, tpl.clone()).is_err());

        drop(first);
        lua.gc_collect().unwrap();
        assert_eq!(budget.used.get(), limit / 2);
        assert!(userdata(&lua, tpl).is_ok());
        drop(second);
        lua.gc_collect().unwrap();
        assert_eq!(budget.used.get(), 0);
    }
}
