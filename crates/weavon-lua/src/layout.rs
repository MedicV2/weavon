//! Layout documents and the Lua layout operations.

use std::{cell::Cell, rc::Rc};

use mlua::{Lua, Table, UserData, UserDataFields, Value};
use weavon_layout::{self as layout, Color, Doc};

use crate::construct::Call;
use crate::object::typed_fields;
use crate::peek::{Cx, Peek, PeekError, mismatch};
use crate::push;

const LIMIT: usize = 256 << 20;

#[derive(Clone)]
struct LiveBytes {
    used: Rc<Cell<usize>>,
    limit: usize,
}

impl Default for LiveBytes {
    fn default() -> Self {
        Self {
            used: Rc::default(),
            limit: LIMIT,
        }
    }
}

pub(crate) struct LuaDoc {
    doc: Doc,
    live: LiveBytes,
    bytes: usize,
    _alloc: Option<crate::tree::AstAlloc>,
}

impl Drop for LuaDoc {
    fn drop(&mut self) {
        self.live
            .used
            .set(self.live.used.get().saturating_sub(self.bytes));
    }
}

impl UserData for LuaDoc {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        typed_fields(
            fields,
            "Doc",
            &["__concat", "__add", "__div", "__idiv", "__eq"],
        );
    }
}

fn size_error() -> PeekError {
    PeekError::throw("layout document exceeded size limit".into())
}

fn validate_doc_arg(value: &Value) -> Peek<()> {
    if let Value::UserData(ud) = value
        && ud.is::<LuaDoc>()
    {
        Ok(())
    } else if matches!(
        value,
        Value::String(_) | Value::Integer(_) | Value::Number(_)
    ) {
        Ok(())
    } else {
        Err(mismatch("Doc", value))
    }
}

fn doc_heap_bytes(doc: &Doc) -> usize {
    let est = doc.estimated_size();
    est.saturating_add(est / 2)
}

fn peek_doc_bytes(value: &Value) -> usize {
    if let Value::UserData(ud) = value
        && let Ok(doc) = ud.borrow::<LuaDoc>()
    {
        return doc.bytes;
    }
    if let Value::String(s) = value {
        return s.as_bytes().len().saturating_mul(2).saturating_add(64);
    }
    64
}

fn live_bytes(lua: &Lua) -> LiveBytes {
    match lua.app_data_ref::<LiveBytes>() {
        Some(live) => live.clone(),
        None => {
            let live = LiveBytes::default();
            lua.set_app_data(live.clone());
            live
        }
    }
}

fn check_doc_budget(lua: &Lua, extra: usize) -> Peek<()> {
    crate::runtime::charge_host_work(lua, (extra / 4).max(1) as u64)?;
    let live = live_bytes(lua);
    if extra > live.limit {
        return Err(size_error());
    }
    let total = || live.used.get().saturating_add(extra);
    if total() > live.limit {
        lua.gc_collect()?;
        lua.gc_collect()?;
    }
    if total() > live.limit {
        return Err(size_error());
    }
    crate::tree::check_can_alloc_lua(lua, extra).map_err(|err| match err {
        mlua::Error::MemoryError(msg) => PeekError::string_error(msg),
        other => other.into(),
    })
}

fn render_limit(lua: &Lua) -> usize {
    let live_limit = live_bytes(lua).limit;
    let Some(mut rem) = crate::tree::remaining_memory(lua) else {
        return live_limit;
    };
    if rem < (1 << 20) {
        let _ = lua.gc_collect();
        let _ = lua.gc_collect();
        rem = crate::tree::remaining_memory(lua).unwrap_or(live_limit);
    }
    live_limit.min(rem)
}

pub(crate) fn userdata(lua: &Lua, doc: Doc) -> Peek<Value> {
    let live = live_bytes(lua);
    let bytes = doc_heap_bytes(&doc);
    if bytes > live.limit {
        return Err(size_error());
    }
    let total = || live.used.get().saturating_add(bytes);
    if total() > live.limit {
        // Lua tracks the userdata allocation. It cannot see the Rust document tree.
        lua.gc_collect()?;
        lua.gc_collect()?;
    }
    let total = total();
    if total > live.limit {
        return Err(size_error());
    }
    let alloc = crate::tree::alloc_lua(lua, bytes).map_err(|err| match err {
        mlua::Error::MemoryError(msg) => PeekError::string_error(msg),
        other => other.into(),
    })?;
    live.used.set(total);
    Ok(Value::UserData(lua.create_userdata(LuaDoc {
        doc,
        live,
        bytes,
        _alloc: alloc,
    })?))
}

pub(crate) fn install_constants(lua: &Lua, table: &Table) -> mlua::Result<()> {
    for (name, doc) in [
        ("empty", layout::empty()),
        ("space", layout::space()),
        ("cr", layout::cr()),
        ("blankline", layout::blankline()),
    ] {
        let value = userdata(lua, doc).map_err(|error| mlua::Error::RuntimeError(error.text()))?;
        crate::push::raw_set_value(table, name, value)?;
    }
    Ok(())
}

pub(crate) fn read(cx: &Cx, value: &Value) -> Peek<Doc> {
    if let Value::UserData(value) = value
        && let Ok(doc) = value.borrow::<LuaDoc>()
    {
        Ok(doc.doc.clone())
    } else if matches!(
        value,
        Value::String(_) | Value::Integer(_) | Value::Number(_)
    ) {
        Ok(layout::literal(cx.text(value)?))
    } else {
        Err(mismatch("Doc", value))
    }
}

fn bounded_number(number: i64) -> usize {
    usize::try_from(number).unwrap_or(if number < 0 { 0 } else { usize::MAX })
}

fn magnitude(call: &Call, index: usize, name: &str) -> Peek<usize> {
    let value = bounded_number(call.integral(index, name)?);
    if value > LIMIT {
        return Err(size_error());
    }
    Ok(value)
}

fn color(cx: &Cx, value: &Value) -> Peek<Color> {
    let name = cx.text(value)?;
    Ok(weavon_ast::match_name! { name.as_str(),
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" => Color::Magenta,
        "cyan" => Color::Cyan,
        "white" => Color::White,
        _ => return Err(PeekError::failure(format!("Unknown color: {name}"))),
    })
}

fn render(call: &Call, value: &Value) -> Peek<Value> {
    let borrow = if let Value::UserData(value) = value {
        value.borrow::<LuaDoc>().ok()
    } else {
        None
    };
    let owned;
    let doc = if let Some(doc) = &borrow {
        &doc.doc
    } else {
        owned = call.required(0, "doc", |value| read(call.cx, value))?;
        &owned
    };
    let width = call
        .optional(1, "colwidth", |v| call.cx.integral(v))?
        .map(bounded_number);
    let ansi = call
        .optional(2, "style", |v| {
            let style = call.cx.text(v)?;
            match style.as_str() {
                "plain" => Ok(false),
                "ansi" => Ok(true),
                _ => Err(PeekError::failure(weavon_ast::join_text!(
                    "Unknown rendering style: ",
                    style
                ))),
            }
        })?
        .unwrap_or(false);
    let limit = render_limit(call.cx.lua);
    let text = if ansi {
        doc.render_ansi_limited(width, limit)
    } else {
        doc.render_limited_width(width, limit)
    }
    .ok_or_else(size_error)?;
    crate::runtime::charge_host_work(call.cx.lua, (text.len() as u64).saturating_mul(4).max(1))?;
    Ok(push::text(call.cx.lua, &text)?)
}

fn equal(a: &Value, b: &Value) -> bool {
    if let (Value::UserData(a), Value::UserData(b)) = (a, b)
        && let (Ok(a), Ok(b)) = (a.borrow::<LuaDoc>(), b.borrow::<LuaDoc>())
    {
        a.doc == b.doc
    } else {
        false
    }
}

fn concat(call: &Call) -> Peek<Doc> {
    let cx = call.cx;
    // Estimate total bytes BEFORE cloning any Doc so doubling loops cannot spike
    // past the combined Lua + host memory limit.
    let est_bytes = Cell::new(0usize);
    let est_count = Cell::new(0usize);
    let sep_arg = call.argument(1);
    let sep_est = if crate::peek::is_none_or_nil(&sep_arg) {
        0
    } else {
        peek_doc_bytes(&sep_arg)
    };
    call.required(0, "docs", |v| {
        cx.list(v, |item| {
            let next = est_bytes.get().saturating_add(peek_doc_bytes(item));
            est_bytes.set(next);
            est_count.set(est_count.get().saturating_add(1));
            Ok(())
        })
    })?;
    let sep_total = est_count.get().saturating_sub(1).saturating_mul(sep_est);
    let planned = est_bytes.get().saturating_add(sep_total);
    check_doc_budget(cx.lua, planned)?;

    let bytes = Cell::new(0usize);
    let docs = call.required(0, "docs", |v| {
        cx.list(v, |v| {
            let doc = read(cx, v)?;
            let total = bytes.get().saturating_add(doc_heap_bytes(&doc));
            if total > LIMIT {
                return Err(size_error());
            }
            bytes.set(total);
            Ok(doc)
        })
    })?;
    let sep = call
        .optional(1, "sep", |v| read(cx, v))?
        .unwrap_or_else(layout::empty);
    let separators = docs
        .len()
        .saturating_sub(1)
        .saturating_mul(doc_heap_bytes(&sep));
    let final_bytes = bytes.get().saturating_add(separators);
    if final_bytes > LIMIT {
        return Err(size_error());
    }
    check_doc_budget(cx.lua, final_bytes)?;
    Ok(layout::hcat(docs.into_iter().enumerate().flat_map(
        |(index, doc)| {
            [(index > 0).then(|| sep.clone()), Some(doc)]
                .into_iter()
                .flatten()
        },
    )))
}

pub(crate) fn call(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let text = |index, name| call.text(index, name);
    let doc = match call.name {
        "get" => return Ok(Value::Nil),
        "set" => {
            return Err(PeekError::string_error(
                "Cannot set unknown property.".into(),
            ));
        }
        "__eq" => return Ok(Value::Boolean(equal(&call.argument(0), &call.argument(1)))),
        "literal" => {
            let s = text(0, "text")?;
            check_doc_budget(cx.lua, s.len().saturating_mul(2).saturating_add(64))?;
            layout::literal(s)
        }
        "after_break" => {
            let s = text(0, "text")?;
            check_doc_budget(cx.lua, s.len().saturating_mul(2).saturating_add(64))?;
            layout::after_break(&s)
        }
        "blanklines" => layout::blanklines(magnitude(call, 0, "n")?),
        "concat" => concat(call)?,
        "render" => return render(call, &call.argument(0)),
        "real_length" => return Ok(Value::Integer(layout::real_length(&text(0, "str")?) as i64)),
        op @ ("__concat" | "__add" | "__div" | "__idiv") => {
            let operands = Call { name: "", ..*call };
            operands.required(0, "a", validate_doc_arg)?;
            operands.required(1, "b", validate_doc_arg)?;
            let extra =
                peek_doc_bytes(&call.argument(0)).saturating_add(peek_doc_bytes(&call.argument(1)));
            check_doc_budget(cx.lua, extra)?;
            let a = operands.required(0, "a", |v| read(cx, v))?;
            let b = operands.required(1, "b", |v| read(cx, v))?;
            weavon_ast::match_name! { op,
                "__add" => a.spaced(b),
                "__div" => a.above(b),
                "__idiv" => a.above_blank(b),
                _ => a + b,
            }
        }
        name => {
            let parameter = match name {
                "inside" => "contents",
                "vfill" => "border",
                _ => "doc",
            };
            if name == "vfill" {
                let s = text(0, parameter)?;
                check_doc_budget(cx.lua, s.len().saturating_mul(2).saturating_add(64))?;
                return userdata(cx.lua, layout::vfill(&s));
            }
            let arg0 = call.argument(0);
            // Borrow LuaDoc in place for read-only and block-rendering operations
            // so we never deep-clone just to inspect or render.
            if weavon_ast::is_name!(
                name,
                "cblock"
                    | "lblock"
                    | "rblock"
                    | "height"
                    | "is_empty"
                    | "min_offset"
                    | "offset"
                    | "tostring"
                    | "update_column"
            ) {
                let borrow = if let Value::UserData(ref value) = arg0 {
                    value.borrow::<LuaDoc>().ok()
                } else {
                    None
                };
                let owned;
                let doc = if let Some(ref doc) = borrow {
                    &doc.doc
                } else {
                    owned = call.required(0, parameter, |v| read(cx, v))?;
                    &owned
                };
                weavon_ast::match_name! { name,
                    "cblock" | "lblock" | "rblock" => {
                        let width = bounded_number(call.integral(1, "width")?);
                        let limit = render_limit(cx.lua);
                        let built = match name {
                            "cblock" => layout::cblock_limited(width, doc, limit),
                            "lblock" => layout::lblock_limited(width, doc, limit),
                            _ => layout::rblock_limited(width, doc, limit),
                        }
                        .ok_or_else(size_error)?;
                        crate::runtime::charge_host_work(
                            cx.lua,
                            (built.estimated_size() as u64).max(1),
                        )?;
                        return userdata(cx.lua, built);
                    },
                    "height" => {
                        let limit = render_limit(cx.lua);
                        let text = doc.render_limited(limit).ok_or_else(size_error)?;
                        crate::runtime::charge_host_work(
                            cx.lua,
                            (text.len() as u64).saturating_mul(4).max(1),
                        )?;
                        return Ok(Value::Integer(
                            text.bytes().filter(|&b| b == b'\n').count() as i64 + 1,
                        ));
                    },
                    "is_empty" => return Ok(Value::Boolean(doc.is_empty())),
                    "min_offset" => return Ok(Value::Integer(doc.min_offset() as i64)),
                    "offset" => return Ok(Value::Integer(doc.offset() as i64)),
                    "tostring" => {
                        let limit = render_limit(cx.lua);
                        let text = doc.render_limited(limit).ok_or_else(size_error)?;
                        crate::runtime::charge_host_work(
                            cx.lua,
                            (text.len() as u64).saturating_mul(4).max(1),
                        )?;
                        return Ok(push::text(cx.lua, &text)?);
                    },
                    "update_column" => {
                        let column = call.integral(1, "i")? as isize;
                        return Ok(Value::Integer(doc.update_column_signed(column) as i64));
                    },
                    _ => unreachable!(),
                }
            }
            call.required(0, parameter, validate_doc_arg)?;
            let mut extra = peek_doc_bytes(&arg0);
            weavon_ast::match_name! { name,
                "nest" => {
                    let ind = magnitude(call, 1, "ind")?;
                    extra = extra.saturating_add(ind);
                },
                "hang" => {
                    let ind = magnitude(call, 1, "ind")?;
                    extra = extra
                        .saturating_add(ind)
                        .saturating_add(peek_doc_bytes(&call.argument(2)));
                },
                "inside" => {
                    extra = extra
                        .saturating_add(peek_doc_bytes(&call.argument(1)))
                        .saturating_add(peek_doc_bytes(&call.argument(2)));
                },
                "prefixed" => {
                    extra = extra.saturating_add(peek_doc_bytes(&call.argument(1)));
                },
                _ => {}
            }
            check_doc_budget(cx.lua, extra)?;
            let doc = call.required(0, parameter, |v| read(cx, v))?;
            weavon_ast::match_name! { name,
                "before_non_blank" => layout::before_non_blank(doc),
                "bold" => layout::bold(doc),
                "italic" => layout::italic(doc),
                "underlined" => layout::underlined(doc),
                "strikeout" => layout::strikeout(doc),
                "fg" => layout::fg(call.required(1, "color", |v| color(cx, v))?, doc),
                "bg" => layout::bg(call.required(1, "color", |v| color(cx, v))?, doc),
                "braces" => layout::braces(doc),
                "brackets" => layout::brackets(doc),
                "parens" => layout::parens(doc),
                "quotes" => layout::quotes(doc),
                "double_quotes" => layout::double_quotes(doc),
                "chomp" => layout::chomp(doc),
                "flush" => layout::flush(doc),
                "hang" => layout::hang(
                    magnitude(call, 1, "ind")?,
                    call.required(2, "start", |v| read(cx, v))?,
                    doc,
                ),
                "inside" => layout::inside(
                    call.required(1, "start", |v| read(cx, v))?,
                    call.required(2, "end", |v| read(cx, v))?,
                    doc,
                ),
                "nest" => layout::nest(magnitude(call, 1, "ind")?, doc),
                "nestle" => layout::nestle(doc),
                "nowrap" => layout::nowrap(doc),
                "prefixed" => layout::prefixed(&text(1, "prefix")?, doc),
                _ => {
                    return Err(PeekError::throw(format!("unknown layout function: {name}")));
                }
            }
        }
    };
    userdata(cx.lua, doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concatenation_reclaims_unreachable_documents() -> mlua::Result<()> {
        let lua = Lua::new();
        lua.set_app_data(LiveBytes {
            used: Rc::default(),
            limit: 256 << 10,
        });
        crate::module::install(&lua, 128)?;
        lua.load(
            r#"
            local layout = pandoc.layout
            local acc = layout.empty
            local line = ('x'):rep(50)
            collectgarbage('stop')
            for _ = 1, 300 do
                acc = acc .. layout.literal(line)
            end
            assert(#layout.render(acc) == 15000)
            "#,
        )
        .exec()
    }

    /// I-LAYOUT-04 and I-LAYOUT-05. Expected values from `pandoc.layout` in
    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
    #[test]
    fn columns_wrap_and_wide_blocks_have_no_padding() -> mlua::Result<()> {
        let lua = Lua::new();
        lua.set_app_data(LiveBytes {
            used: Rc::default(),
            limit: 256 << 10,
        });
        crate::module::install(&lua, 128)?;
        lua.load(
            r#"
            local L, M, N = pandoc.layout, math.maxinteger, math.mininteger
            local wide = L.lblock(L.literal(''), M)
            local two = wide .. wide .. L.literal('c')
            local cases = {
              {L.offset(wide), M},
              {L.update_column(two, 0), -1},
              {L.offset(two), 0},
              {L.min_offset(two), 0},
              {L.height(two), 1},
              {L.update_column(L.literal('abc'), M), N + 2},
              {L.update_column(L.literal('abc'), -10), -7},
              {L.update_column(L.nest(L.literal('abc'), 2), -10), 5},
              {L.offset(L.rblock(L.literal('a'), M)), M},
              {L.update_column(L.rblock(L.literal('a'), M), 0), M},
              {L.update_column(L.cblock(L.literal('ab'), M), 5), N + 4},
              {#L.render(L.rblock(L.literal('a'), 100000)), 100000},
              {L.render(L.rblock(L.literal('a'), -3)), 'a'},
            }
            for index, case in ipairs(cases) do
              assert(case[1] == case[2], index .. ': ' .. tostring(case[1]))
            end
            "#,
        )
        .exec()
    }

    /// I-LAYOUT-01 and I-LAYOUT-02. The module of
    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> has no `link`
    /// function and no wide context, so an ambiguous character has width 1
    /// also after East Asian text. Expected values from that module.
    #[test]
    fn the_module_has_the_functions_and_widths_of_pandoc() -> mlua::Result<()> {
        let lua = Lua::new();
        crate::module::install(&lua, 128)?;
        lua.load(
            r#"
            local L = pandoc.layout
            local names = {}
            for name in pairs(L) do names[#names + 1] = name end
            table.sort(names)
            local expected = 'after_break before_non_blank bg blankline blanklines bold braces brackets '
              .. 'cblock chomp concat cr double_quotes empty fg flush hang height inside '
              .. 'is_empty italic lblock literal min_offset nest nestle nowrap offset parens '
              .. 'prefixed quotes rblock real_length render space strikeout underlined '
              .. 'update_column vfill'
            assert(table.concat(names, ' ') == expected, table.concat(names, ' '))
            local widths = {
              ['±'] = 1, ['中±'] = 3, ['±中'] = 3, ['あ±'] = 3, ['αβγ'] = 3,
              ['中αβγ'] = 5, ['中→'] = 3, ['中①'] = 3, ['中…'] = 3, ['ｱ±'] = 2,
            }
            for text, width in pairs(widths) do
              assert(L.real_length(text) == width, text)
              assert(L.offset(L.literal(text)) == width, text)
            end
            "#,
        )
        .exec()
    }

    #[test]
    fn collection_keeps_charging_live_documents() -> mlua::Result<()> {
        let lua = Lua::new();
        lua.set_app_data(LiveBytes {
            used: Rc::default(),
            limit: 256 << 10,
        });
        crate::module::install(&lua, 128)?;
        lua.load(
            r#"
            local layout = pandoc.layout
            local live = {}
            for i = 1, 10 do
                local ok, doc = pcall(layout.nest, layout.literal('x'), 2 ^ 16)
                if not ok then
                    assert(tostring(doc):find('layout document exceeded size limit', 1, true))
                    assert(i > 1)
                    return
                end
                live[i] = doc
            end
            error('The live document limit did not reject an allocation.')
            "#,
        )
        .exec()
    }
}
