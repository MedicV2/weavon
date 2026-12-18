//! The module `pandoc.json`.
//!
//! The rules come from the oracle matrix `tests/replay/modules.txt`: Pandoc
//! converts a Lua value to an `aeson` value, so each number goes through a
//! `Double`, the keys of an object are in order, and the document types use
//! the JSON form of `pandoc-types`.

use mlua::{Table, Value};
use weavon_ast::SortCold as _;
use weavon_ast::json::{value_from_json_with_limit, value_to_json};
use weavon_ast::{Block, Inline, Pandoc};

use crate::construct::Call;
use crate::object::{Node, node_type_name};
use crate::peek::{
    Cx, LuaText, Peek, PeekError, depth_message, described_type, is_none_or_nil, none,
};
use crate::push;
use crate::runtime;
pub(crate) use weavon_core::shared::meta_context::write_string;

mod decode;

use decode::{LuaParseErr, LuaParser};

/// A JSON value with the keys of each object in order.
enum Json {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
    /// The text that a `__tojson` metamethod gave.
    Raw(String),
}

/// Runs the function `name` of `pandoc.json`.
pub(crate) fn call(call: &Call, name: &str) -> Peek<Vec<Value>> {
    let cx = call.cx;
    let lua = cx.lua;
    match name {
        "encode" => {
            // `pandoc.json.null` is a null light userdata, the value that
            // stands for a missing argument elsewhere.
            let Some(value) = call.arguments.first() else {
                return Err(no_tojson(call));
            };
            let mut tracker = EncodeTracker::default();
            let json = to_json(cx, value, 0, &mut tracker).map_err(|error| match error {
                Fail::NoToJson => no_tojson(call),
                Fail::Key(found) => argument_error(
                    call,
                    &weavon_ast::join_text!("string expected, got ", found),
                    &["retrieving key", "retrieving key-value pair"],
                ),
                Fail::Error(error) => error,
            })?;
            let mut out = String::new();
            write(cx, &json, &mut out)?;
            Ok(vec![push::text(lua, &out)?])
        }
        "decode" => {
            let arg0 = call.argument(0);
            let owned_text;
            let utf8_borrow;
            let text: &str = if let Value::String(ref lua_str) = arg0 {
                utf8_borrow = lua_str.as_bytes();
                if let Ok(valid) = std::str::from_utf8(&utf8_borrow) {
                    valid
                } else {
                    owned_text = call.text(0, "str")?;
                    owned_text.as_str()
                }
            } else {
                owned_text = call.text(0, "str")?;
                owned_text.as_str()
            };
            let typed = call.argument(1);
            let typed = is_none_or_nil(&typed) || !matches!(typed, Value::Boolean(false));
            if typed && may_be_typed_json(text) {
                crate::runtime::charge_host_work(lua, (text.len() as u64).min(100_000_000))?;
                crate::tree::check_can_alloc_peek(cx, text.len().saturating_mul(4))?;
                if let Some(value) = decode_typed(cx, text)? {
                    return Ok(vec![value]);
                }
            }
            match LuaParser::new(lua, text, cx.max_depth).document() {
                Ok(value) => Ok(vec![value]),
                Err(LuaParseErr::Syntax) => Ok(vec![Value::Nil]),
                Err(LuaParseErr::Error(err)) => Err(err),
            }
        }
        "list_tojson" => {
            // The metamethod gives the JSON text of `pandoc-types` as it
            // is, without the key order of `encode`.
            let kind = call.text(0, "kind")?;
            let list = call.argument(1);
            let text = if kind == "Inlines" {
                value_to_json(&cx.inlines_fuzzy(&list).map_err(PeekError::thrown)?)
            } else {
                value_to_json(&cx.blocks_fuzzy(&list).map_err(PeekError::thrown)?)
            };
            Ok(vec![push::text(lua, &text)?])
        }
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "internal error: unknown function ",
            other
        ))),
    }
}

/// The value of `pandoc.json.null`.
pub(crate) fn null() -> Value {
    none()
}

/// Encodes a Lua value as a JSON string, returning a decoding error if the
/// value cannot be converted to JSON.
pub(crate) fn encode_to_string(cx: &Cx, value: &Value) -> Peek<String> {
    let mut tracker = EncodeTracker::default();
    let json = to_json(cx, value, 0, &mut tracker).map_err(|fail| match fail {
        Fail::NoToJson => PeekError::throw("failed to decode: invalid JSON value".into()),
        Fail::Key(found) => PeekError::throw(weavon_ast::join_text!(
            "failed to decode: string expected, got ",
            found
        )),
        Fail::Error(error) => error,
    })?;
    let mut out = String::new();
    write(cx, &json, &mut out)?;
    Ok(out)
}

enum Fail {
    NoToJson,
    /// A key of a table that is not a string or a number.
    Key(String),
    Error(PeekError),
}

impl From<mlua::Error> for Fail {
    fn from(error: mlua::Error) -> Self {
        Fail::Error(error.into())
    }
}

fn no_tojson(call: &Call) -> PeekError {
    argument_error(call, "Object does not have a `__tojson` metamethod.", &[])
}

fn argument_error(call: &Call, message: &str, inner: &[&str]) -> PeekError {
    let mut context: Vec<String> = inner.iter().map(|item| item.to_string()).collect();
    context.push("retrieving function argument object".into());
    context.push(weavon_ast::join_text!(
        "retrieving arguments for function ",
        call.name
    ));
    PeekError::failure_with_context(message.into(), context).thrown()
}

#[derive(Default)]
struct EncodeTracker {
    steps: usize,
    bytes: usize,
}

impl EncodeTracker {
    fn account(&mut self, cx: &Cx, add_bytes: usize) -> Result<(), Fail> {
        self.steps = self.steps.saturating_add(1);
        self.bytes = self.bytes.saturating_add(add_bytes);
        if self.steps.is_multiple_of(1024) || add_bytes >= 4096 {
            crate::runtime::charge_host_work(cx.lua, 1024).map_err(Fail::Error)?;
            crate::tree::check_can_alloc_peek(cx, self.bytes).map_err(Fail::Error)?;
        }
        Ok(())
    }
}

/// In the JSON form of a document, a table body puts a block nine levels
/// below its table.
fn json_depth(max_depth: usize) -> usize {
    max_depth.saturating_mul(9).saturating_add(2)
}

fn element_json<T: Sync>(
    element: &T,
    levels: usize,
    max_depth: usize,
    to_text: fn(&T) -> String,
) -> Result<(usize, Json), Fail> {
    let (bytes, json) = crate::bridge::on_enough_stack(levels, || {
        let text = to_text(element);
        let json = Parser::new(&text, json_depth(max_depth)).document();
        (text.len(), json)
    })?;
    let json =
        json.map_err(|()| Fail::Error(PeekError::throw("internal error: bad JSON".into())))?;
    Ok((bytes, json))
}

fn to_json(
    cx: &Cx,
    value: &Value,
    depth: usize,
    tracker: &mut EncodeTracker,
) -> Result<Json, Fail> {
    if depth > cx.max_depth {
        return Err(Fail::Error(PeekError::throw(depth_message(cx.max_depth))));
    }
    crate::bridge::ensure_stack(0)?;
    tracker.account(cx, std::mem::size_of::<Json>())?;
    Ok(match value {
        Value::Nil => Json::Null,
        Value::LightUserData(data) if data.0.is_null() => Json::Null,
        Value::Boolean(flag) => Json::Bool(*flag),
        Value::Integer(number) => Json::Number(*number as f64),
        Value::Number(number) => Json::Number(*number),
        Value::String(text) => {
            let s = text.text().into_string();
            tracker.account(cx, s.len())?;
            Json::String(s)
        }
        Value::UserData(data) => {
            if let Ok(Value::Function(tojson)) = data.metatable().and_then(|mt| mt.get("__tojson"))
            {
                return custom_json(value, &tojson);
            }
            let thrown = |error: PeekError| Fail::Error(error.thrown());
            let type_name = node_type_name(value).unwrap_or("");
            let node = cx.object(type_name, value).map_err(thrown)?;
            let levels = node.stats().child_height as usize;
            let max_depth = cx.max_depth;
            let (bytes, json) = match node {
                Node::Inline(inline) => {
                    element_json(&inline.to_ast(), levels, max_depth, value_to_json)?
                }
                Node::Block(block) => {
                    element_json(&block.to_ast(), levels, max_depth, value_to_json)?
                }
                Node::Pandoc(doc) => {
                    element_json(&doc.to_ast(), levels, max_depth, weavon_ast::json::to_json)?
                }
                Node::Attr(attr) => element_json(attr.get(), levels, max_depth, value_to_json)?,
                Node::Citation(citation) => {
                    element_json(&citation.to_ast(), levels, max_depth, value_to_json)?
                }
                Node::Caption(caption) => {
                    element_json(&caption.to_ast(), levels, max_depth, value_to_json)?
                }
                Node::Cell(cell) => element_json(&cell.to_ast(), levels, max_depth, value_to_json)?,
                Node::Row(row) => element_json(&row.to_ast(), levels, max_depth, value_to_json)?,
                Node::TableHead(head) => {
                    element_json(&head.to_ast(), levels, max_depth, value_to_json)?
                }
                Node::TableFoot(foot) => {
                    element_json(&foot.to_ast(), levels, max_depth, value_to_json)?
                }
                Node::TableBody(body) => {
                    element_json(&body.to_ast(), levels, max_depth, value_to_json)?
                }
                Node::ListAttributes(attributes) => {
                    element_json(&attributes, levels, max_depth, value_to_json)?
                }
                Node::AttributeList(_) | Node::Version(_) => return Err(Fail::NoToJson),
            };
            tracker.account(cx, bytes)?;
            json
        }
        Value::Table(table) => table_json(cx, table, depth, tracker)?,
        _ => return Err(Fail::NoToJson),
    })
}

fn custom_json(value: &Value, tojson: &mlua::Function) -> Result<Json, Fail> {
    let result: Value = tojson.call(value).map_err(|error| {
        // Pandoc gives the message of the error without a traceback.
        let message = runtime::message(&error);
        let message = match message.split_once("\nstack traceback:") {
            Some((head, _)) => head.to_string(),
            None => message,
        };
        Fail::Error(PeekError::throw(message))
    })?;
    Ok(Json::Raw(match result {
        Value::String(text) => (text.text()).into_string(),
        other => other.to_string()?,
    }))
}

fn table_json(
    cx: &Cx,
    table: &Table,
    depth: usize,
    tracker: &mut EncodeTracker,
) -> Result<Json, Fail> {
    if let Some(metatable) = table.metatable() {
        let name = push::raw_get_value(&metatable, "__name")?;
        let list_name = match &name {
            Value::String(name) => Some(name.text()),
            _ => None,
        };
        let value = Value::Table(table.clone());
        match list_name.as_deref() {
            Some("Inlines") => {
                let items: Vec<Inline> = cx
                    .inlines_fuzzy(&value)
                    .map_err(|e| Fail::Error(e.thrown()))?;
                return element_json(&items, cx.max_depth, cx.max_depth, value_to_json)
                    .map(|(_, json)| json);
            }
            Some("Blocks") => {
                let items: Vec<Block> = cx
                    .blocks_fuzzy(&value)
                    .map_err(|e| Fail::Error(e.thrown()))?;
                return element_json(&items, cx.max_depth, cx.max_depth, value_to_json)
                    .map(|(_, json)| json);
            }
            _ => {}
        }
        if let Value::Function(tojson) = push::raw_get_value(&metatable, "__tojson")? {
            return custom_json(&value, &tojson);
        }
    }
    let length = table.raw_len();
    // A `List` is an array also when it is empty.
    let is_list = table.metatable().is_some_and(|metatable| {
        push::metatable(cx.lua, "List").is_ok_and(|list| list == metatable)
    });
    if length > 0 || is_list {
        let mut items = Vec::with_capacity(length.min(1024));
        for index in 1..=length {
            items.push(to_json(
                cx,
                &push::raw_get_index(table, index)?,
                depth + 1,
                tracker,
            )?);
        }
        return Ok(Json::Array(items));
    }
    let mut entries: Vec<(String, Json)> = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, item) = pair?;
        let key = match &key {
            Value::String(text) => text.text().into_string(),
            Value::Integer(_) | Value::Number(_) => key.to_string()?,
            other => return Err(Fail::Key(described_type(other))),
        };
        tracker.account(cx, key.len())?;
        entries.push((key, to_json(cx, &item, depth + 1, tracker)?));
    }
    entries.sort_cold_by(|a, b| a.0.cmp(&b.0));
    entries.dedup_by(|later, earlier| {
        if later.0 == earlier.0 {
            earlier.1 = std::mem::replace(&mut later.1, Json::Null);
            true
        } else {
            false
        }
    });
    Ok(Json::Object(entries))
}

/// Writes JSON text as `aeson` does while keeping output size within memory limits.
fn write(cx: &Cx, json: &Json, out: &mut String) -> Peek<()> {
    let mut checks = 0usize;
    write_inner(cx, json, out, &mut checks)
}

fn write_inner(cx: &Cx, json: &Json, out: &mut String, checks: &mut usize) -> Peek<()> {
    *checks = checks.saturating_add(1);
    if (*checks).is_multiple_of(1024) {
        crate::runtime::charge_host_work(cx.lua, 1024)?;
        crate::tree::check_can_alloc_peek(cx, out.capacity())?;
    }
    match json {
        Json::Null => out.push_str("null"),
        Json::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Json::Number(number) => out.push_str(&number_text(*number)),
        Json::String(text) => {
            crate::tree::check_can_alloc_peek(cx, out.len().saturating_add(text.len()))?;
            write_string(out, text);
        }
        Json::Raw(text) => {
            crate::tree::check_can_alloc_peek(cx, out.len().saturating_add(text.len()))?;
            out.push_str(text);
        }
        Json::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_inner(cx, item, out, checks)?;
            }
            out.push(']');
        }
        Json::Object(entries) => {
            out.push('{');
            for (index, (key, item)) in entries.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(out, key);
                out.push(':');
                write_inner(cx, item, out, checks)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// The decimal digits of a finite positive number and its exponent `e`,
/// with the value `0.d1d2... * 10^e`, as `floatToDigits` of GHC gives them.
/// They are read back from the `show` form of `weavon-ast`, which has the
/// port of `floatToDigits`.
fn digits(number: f64) -> (Vec<u8>, i64) {
    let shown = weavon_ast::json::show_double(number);
    let (mantissa, exponent) = match shown.split_once('e') {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i64>().unwrap_or(0) + 1),
        None => {
            let whole = shown.split('.').next().unwrap_or_default();
            let exponent = if whole == "0" { 0 } else { whole.len() as i64 };
            (shown.as_str(), exponent)
        }
    };
    let digits: Vec<u8> = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|byte| byte - b'0')
        .skip_while(|digit| exponent <= 0 && *digit == 0)
        .collect();
    let digits = match digits.iter().rposition(|d| *d != 0) {
        Some(last) => digits.get(..=last).unwrap_or_default().to_vec(),
        None => vec![0],
    };
    (digits, exponent)
}

/// A number as `aeson` writes a `Scientific` made from a `Double`: an
/// integer value in full, each other value in the `Generic` form. An
/// infinite or not-a-number value becomes a number near the largest
/// `Double`, as in Pandoc.
fn number_text(number: f64) -> String {
    if number == 0.0 {
        return "0".into();
    }
    let sign = if number < 0.0 { "-" } else { "" };
    // GHC gives these digits for an infinite value and for not-a-number.
    let (ds, e) = if number.is_finite() {
        digits(number.abs())
    } else {
        (vec![1, 7, 9, 7, 6, 9, 3, 1, 3, 4, 8, 6, 2, 3, 1, 6], 309)
    };
    let count = ds.len() as i64;
    let text: String = ds.iter().map(|d| char::from(b'0' + d)).collect();
    if e >= count {
        let zeros = "0".repeat(usize::try_from(e - count).unwrap_or(0));
        return format!("{}{}{}", sign, text, zeros);
    }
    let body = if !(0..=7).contains(&e) {
        let (first, rest) = text.split_at(1);
        let rest = if rest.is_empty() { "0" } else { rest };
        format!("{}.{}e{}", first, rest, e - 1)
    } else if e <= 0 {
        weavon_ast::join_text!("0.", "0".repeat(usize::try_from(-e).unwrap_or(0)), "", text)
    } else {
        let (whole, fraction) = text.split_at(usize::try_from(e).unwrap_or(0));
        let fraction = if fraction.is_empty() { "0" } else { fraction };
        weavon_ast::join_text!(whole, ".", fraction)
    };
    weavon_ast::join_text!(sign, body)
}

/// Fast check for whether `text` can possibly decode as a Pandoc AST JSON
/// value (`Inline`, `Block`, `Pandoc`, `Vec<Inline>`, or `Vec<Block>`).
fn may_be_typed_json(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while matches!(bytes.get(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        i += 1;
    }
    match bytes.get(i) {
        Some(b'{') => true,
        Some(b'[') => {
            i += 1;
            while matches!(bytes.get(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                i += 1;
            }
            matches!(bytes.get(i), Some(b'{' | b']'))
        }
        _ => false,
    }
}

enum Typed {
    Inline(Inline),
    Block(Block),
    Pandoc(Pandoc),
    Inlines(Vec<Inline>),
    Blocks(Vec<Block>),
}

/// Tries the document types in the order of Pandoc.
fn decode_typed(cx: &Cx, text: &str) -> Peek<Option<Value>> {
    let lua = cx.lua;
    let limit = json_depth(cx.max_depth);
    let first = text.trim_start().as_bytes().first().copied();
    let typed = crate::bridge::on_enough_stack(cx.max_depth, || {
        if first == Some(b'{') {
            value_from_json_with_limit(text, limit)
                .map(Typed::Inline)
                .or_else(|_| value_from_json_with_limit(text, limit).map(Typed::Block))
                .or_else(|_| value_from_json_with_limit(text, limit).map(Typed::Pandoc))
                .ok()
        } else if first == Some(b'[') {
            value_from_json_with_limit(text, limit)
                .map(Typed::Inlines)
                .or_else(|_| value_from_json_with_limit(text, limit).map(Typed::Blocks))
                .ok()
        } else {
            None
        }
    })?;
    Ok(match typed {
        Some(Typed::Inline(inline)) => Some(push::inline(lua, &inline)?),
        Some(Typed::Block(block)) => Some(push::block(lua, &block)?),
        Some(Typed::Pandoc(doc)) => Some(push::pandoc(lua, &doc)?),
        Some(Typed::Inlines(inlines)) => Some(push::inlines(lua, &inlines)?),
        Some(Typed::Blocks(blocks)) => Some(push::blocks(lua, &blocks)?),
        None => None,
    })
}

/// JSON parser used by `document_json` to normalize Pandoc AST JSON objects
/// into `aeson` key order during `pandoc.json.encode`.
struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    max_depth: usize,
}

type Parsed<T> = Result<T, ()>;

impl<'a> Parser<'a> {
    fn new(text: &'a str, max_depth: usize) -> Self {
        Parser {
            bytes: text.as_bytes(),
            at: 0,
            max_depth,
        }
    }

    fn document(&mut self) -> Parsed<Json> {
        let value = self.value(0)?;
        self.space();
        if self.at == self.bytes.len() {
            Ok(value)
        } else {
            Err(())
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Parsed<Json> {
        if self.bytes.get(self.at..self.at + word.len()) == Some(word.as_bytes()) {
            self.at += word.len();
            Ok(value)
        } else {
            Err(())
        }
    }

    fn value(&mut self, depth: usize) -> Parsed<Json> {
        if depth > self.max_depth {
            return Err(());
        }
        self.space();
        match self.peek().ok_or(())? {
            b'n' => self.literal("null", Json::Null),
            b't' => self.literal("true", Json::Bool(true)),
            b'f' => self.literal("false", Json::Bool(false)),
            b'"' => self.string().map(Json::String),
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                self.space();
                if self.peek() == Some(b']') {
                    self.at += 1;
                    return Ok(Json::Array(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.space();
                    match self.peek() {
                        Some(b',') => self.at += 1,
                        Some(b']') => {
                            self.at += 1;
                            return Ok(Json::Array(items));
                        }
                        _ => return Err(()),
                    }
                }
            }
            b'{' => {
                self.at += 1;
                let mut entries: Vec<(String, Json)> = Vec::new();
                self.space();
                if self.peek() == Some(b'}') {
                    self.at += 1;
                    return Ok(Json::Object(entries));
                }
                loop {
                    self.space();
                    if self.peek() != Some(b'"') {
                        return Err(());
                    }
                    let key = self.string()?;
                    self.space();
                    if self.peek() != Some(b':') {
                        return Err(());
                    }
                    self.at += 1;
                    let item = self.value(depth + 1)?;
                    entries.push((key, item));
                    self.space();
                    match self.peek() {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {
                            self.at += 1;
                            entries.sort_cold_by(|a, b| a.0.cmp(&b.0));
                            entries.dedup_by(|later, earlier| later.0 == earlier.0);
                            return Ok(Json::Object(entries));
                        }
                        _ => return Err(()),
                    }
                }
            }
            _ => self.number(),
        }
    }

    fn number(&mut self) -> Parsed<Json> {
        let start = self.at;
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        let digits = |parser: &mut Self| {
            let begin = parser.at;
            while matches!(parser.peek(), Some(b'0'..=b'9')) {
                parser.at += 1;
            }
            parser.at - begin
        };
        let whole_start = self.at;
        let whole = digits(self);
        if whole == 0 || (whole > 1 && self.bytes.get(whole_start) == Some(&b'0')) {
            return Err(());
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            if digits(self) == 0 {
                return Err(());
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if digits(self) == 0 {
                return Err(());
            }
        }
        let text =
            std::str::from_utf8(self.bytes.get(start..self.at).ok_or(())?).map_err(|_| ())?;
        text.parse::<f64>()
            .map(|number| Json::Number(number + 0.0))
            .map_err(|_| ())
    }

    fn hex4(&mut self) -> Parsed<u32> {
        let text = self.bytes.get(self.at..self.at + 4).ok_or(())?;
        let text = std::str::from_utf8(text).map_err(|_| ())?;
        let value = u32::from_str_radix(text, 16).map_err(|_| ())?;
        self.at += 4;
        Ok(value)
    }

    fn string(&mut self) -> Parsed<String> {
        self.at += 1;
        let mut out = Vec::new();
        loop {
            let byte = self.peek().ok_or(())?;
            self.at += 1;
            match byte {
                b'"' => return String::from_utf8(out).map_err(|_| ()),
                b'\\' => {
                    let escape = self.peek().ok_or(())?;
                    self.at += 1;
                    let c = match escape {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let first = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&first)
                                && self.bytes.get(self.at..self.at + 2) == Some(b"\\u")
                            {
                                let save = self.at;
                                self.at += 2;
                                let second = self.hex4()?;
                                if (0xDC00..0xE000).contains(&second) {
                                    0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
                                } else {
                                    self.at = save;
                                    return Err(());
                                }
                            } else {
                                first
                            };
                            char::from_u32(code).ok_or(())?
                        }
                        _ => return Err(()),
                    };
                    out.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                0..0x20 => return Err(()),
                other => out.push(other),
            }
        }
    }
}
