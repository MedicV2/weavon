//! Conversion of Lua values to values of the document model.
//!
//! The functions are a port of the peekers of `hslua-marshalling` 2.3.2 and
//! `pandoc-lua-marshal` 0.3.2.1 (both MIT). Each function gives the error
//! text of its Haskell original, because a script can see that text.

mod budget;
mod document_values;

pub(crate) use crate::object::ActiveObjects;
pub(crate) use budget::Budget;
pub use budget::{AST_BYTE_LIMIT_MESSAGE, AST_NODE_LIMIT_MESSAGE};

use std::collections::BTreeMap;

use mlua::{Lua, Table, Value};
use weavon_ast::{Block, Inline, Text};

use crate::object::{Node, node_type_name};
use crate::runtime;
use crate::tree::{SBlock, SBlockKind, SInline, SInlineKind, blocks_to_ast, inlines_to_ast};

/// One item of a definition list: the term and its definitions (shared CoW form).
pub(crate) type SDefinitionItem = (Vec<SInline>, Vec<Vec<SBlock>>);

#[derive(Debug, Clone, PartialEq)]
enum PeekErrorKind {
    /// The value has the wrong form. A caller can try a different form, and
    /// each caller adds its context to the message.
    Failure {
        /// The message.
        message: String,
        /// The contexts, innermost first.
        context: Vec<String>,
    },
    /// A Lua `PandocError` userdata error. No caller tries a different form or adds a context.
    Thrown(String),
    /// A plain Lua string error that is final (no caller tries a different form or adds a context),
    /// such as unknown or read-only property errors in `__newindex`.
    StringError(String),
    /// A fatal OS/process error that stops the program with exit code 1 even inside `pcall`.
    Fatal(String),
}

/// Why a Lua value did not convert (boxed so `Peek<T>` stays compact on stack).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PeekError(Box<PeekErrorKind>);

/// The result of a conversion.
pub(crate) type Peek<T> = Result<T, PeekError>;

impl PeekError {
    /// Makes a final Lua `PandocError` error.
    #[cold]
    #[inline(never)]
    pub(crate) fn throw(message: String) -> Self {
        PeekError(Box::new(PeekErrorKind::Thrown(message)))
    }

    /// Makes a final plain Lua string error.
    #[cold]
    #[inline(never)]
    pub(crate) fn string_error(message: String) -> Self {
        PeekError(Box::new(PeekErrorKind::StringError(message)))
    }

    /// Makes a fatal error that stops the script with exit code 1.
    #[cold]
    #[inline(never)]
    pub(crate) fn fatal(message: String) -> Self {
        PeekError(Box::new(PeekErrorKind::Fatal(message)))
    }

    /// Returns `true` when this error is a fatal process/OS failure (exit code 1).
    pub(crate) fn is_fatal(&self) -> bool {
        matches!(self.0.as_ref(), PeekErrorKind::Fatal(_))
    }

    /// Returns `true` when this error is raised as a `PandocError` userdata in Lua.
    pub(crate) fn is_pandoc_error(&self) -> bool {
        matches!(
            self.0.as_ref(),
            PeekErrorKind::Thrown(_) | PeekErrorKind::Fatal(_)
        )
    }

    /// Converts this error into the Lua error value (`PandocError` userdata or string).
    #[cold]
    #[inline(never)]
    pub(crate) fn to_lua_value(&self, lua: &Lua) -> mlua::Result<Value> {
        let text = lua.create_string(self.text())?;
        if self.is_pandoc_error() {
            Ok(Value::UserData(
                lua.create_userdata(crate::log::LuaError(text))?,
            ))
        } else {
            Ok(Value::String(text))
        }
    }

    /// Makes a failure with no context.
    pub(crate) fn failure(message: impl Into<String>) -> Self {
        Self::failure_string(message.into())
    }

    #[cold]
    #[inline(never)]
    fn failure_string(message: String) -> Self {
        PeekError(Box::new(PeekErrorKind::Failure {
            message,
            context: Vec::new(),
        }))
    }

    /// Makes a failure with explicit context frames.
    #[cold]
    #[inline(never)]
    pub(crate) fn failure_with_context(message: String, context: Vec<String>) -> Self {
        PeekError(Box::new(PeekErrorKind::Failure { message, context }))
    }

    /// Returns `true` when this error is a recoverable `Failure`.
    pub(crate) fn is_failure(&self) -> bool {
        matches!(self.0.as_ref(), PeekErrorKind::Failure { .. })
    }

    /// Pops the outermost context frame if this error is a `Failure`.
    #[cold]
    #[inline(never)]
    pub(crate) fn pop_context(mut self) -> Self {
        if let PeekErrorKind::Failure { context, .. } = self.0.as_mut() {
            context.pop();
        }
        self
    }

    /// Returns the text that Lua code sees.
    #[cold]
    #[inline(never)]
    pub(crate) fn text(&self) -> String {
        match self.0.as_ref() {
            PeekErrorKind::Thrown(message)
            | PeekErrorKind::StringError(message)
            | PeekErrorKind::Fatal(message) => message.clone(),
            PeekErrorKind::Failure { message, context } => {
                let mut text = message.clone();
                for item in context {
                    text.push_str("\n\twhile ");
                    text.push_str(item);
                }
                text
            }
        }
    }

    /// Makes the error final: no caller adds a context after this.
    #[cold]
    #[inline(never)]
    pub(crate) fn thrown(self) -> Self {
        Self::throw(self.text())
    }

    /// Appends one context line to a failure.
    #[cold]
    #[inline(never)]
    pub(crate) fn with_context(mut self, line: String) -> Self {
        if let PeekErrorKind::Failure { context, .. } = self.0.as_mut() {
            context.push(line);
        }
        self
    }

    /// Appends `retrieving WHAT` to a failure.
    #[cold]
    #[inline(never)]
    pub(crate) fn with_retrieving(self, what: &str) -> Self {
        self.with_context(weavon_ast::join_text!("retrieving ", what))
    }

    /// Appends function argument and function contexts to a failure.
    #[cold]
    #[inline(never)]
    pub(crate) fn with_argument(mut self, parameter: &str, function: &str) -> Self {
        if let PeekErrorKind::Failure { context, .. } = self.0.as_mut() {
            context.push(weavon_ast::join_text!(
                "retrieving function argument ",
                parameter
            ));
            context.push(weavon_ast::join_text!(
                "retrieving arguments for function ",
                function
            ));
        }
        self
    }

    #[cold]
    #[inline(never)]
    fn with_index(self, index: usize) -> Self {
        self.with_context(weavon_ast::join_text!("retrieving index ", index))
    }

    #[cold]
    #[inline(never)]
    fn with_raw_field(self, name: &str) -> Self {
        self.with_context(weavon_ast::join_text!("retrieving raw field '", name, "'"))
    }

    #[cold]
    #[inline(never)]
    fn with_raw_index(self, index: usize) -> Self {
        self.with_context(weavon_ast::join_text!("retrieving raw index '", index, "'"))
    }
}

impl From<mlua::Error> for PeekError {
    #[cold]
    #[inline(never)]
    fn from(error: mlua::Error) -> Self {
        match error {
            mlua::Error::MemoryError(msg) => Self::string_error(msg),
            other => Self::throw(runtime::message(&other)),
        }
    }
}

/// Adds a context to a failure.
pub(crate) fn within<T>(context: impl FnOnce() -> String, result: Peek<T>) -> Peek<T> {
    match result {
        Ok(value) => Ok(value),
        Err(error) if error.is_failure() => Err(error.with_context(context())),
        Err(thrown) => Err(thrown),
    }
}

/// Adds the context `retrieving WHAT` to a failure.
pub(crate) fn retrieving<T>(what: &str, result: Peek<T>) -> Peek<T> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => Err(error.with_retrieving(what)),
    }
}

/// Returns `first` when it converts, and the result of `second` when it
/// fails. A Lua error ends the search.
fn or_else<T>(first: Peek<T>, second: impl FnOnce() -> Peek<T>) -> Peek<T> {
    match first {
        Err(error) if error.is_failure() => second(),
        other => other,
    }
}

#[cold]
#[inline(never)]
fn all_choices_error(error: PeekError) -> PeekError {
    if error.is_failure() {
        PeekError::failure("all choices failed")
    } else {
        error
    }
}

/// Replaces the failure of the last form of a `choice` list with the
/// failure that `choice` of `hslua-marshalling` gives.
pub(crate) fn all_choices<T>(result: Peek<T>) -> Peek<T> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => Err(all_choices_error(error)),
    }
}

/// Converts a failure to `None`. A Lua error stays an error.
fn optional<T>(result: Peek<T>) -> Peek<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is_failure() => Ok(None),
        Err(thrown) => Err(thrown),
    }
}

/// Returns the value that stands for a function argument that the caller
/// did not give. Lua has no value of this kind; a light userdata value with
/// a null pointer never comes from a script.
pub(crate) fn none() -> Value {
    Value::LightUserData(mlua::LightUserData(std::ptr::null_mut()))
}

/// Returns `true` for the value of [`none`].
pub(crate) fn is_none(value: &Value) -> bool {
    matches!(value, Value::LightUserData(data) if data.0.is_null())
}

/// Returns `true` for `nil` and for an argument that was not given.
pub(crate) fn is_none_or_nil(value: &Value) -> bool {
    value.is_nil() || is_none(value)
}

/// Returns the name of the Lua type of a value as `lua_typename` gives it.
pub(crate) fn lua_type_name(value: &Value) -> &'static str {
    match value {
        _ if is_none(value) => "no value",
        Value::Nil => "nil",
        Value::Boolean(_) => "boolean",
        Value::Integer(_) | Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Table(_) => "table",
        Value::Function(_) => "function",
        Value::Thread(_) => "thread",
        _ => "userdata",
    }
}

/// Returns the name of the Lua type as the Haskell type `Type` shows it.
fn haskell_type_name(value: &Value) -> &'static str {
    match value {
        _ if is_none(value) => "TypeNone",
        Value::Nil => "TypeNil",
        Value::Boolean(_) => "TypeBoolean",
        Value::LightUserData(_) => "TypeLightUserdata",
        Value::Integer(_) | Value::Number(_) => "TypeNumber",
        Value::String(_) => "TypeString",
        Value::Table(_) => "TypeTable",
        Value::Function(_) => "TypeFunction",
        Value::Thread(_) => "TypeThread",
        _ => "TypeUserdata",
    }
}

/// Returns the field `__name` of the metatable of a table, when it is a
/// string.
pub(crate) fn metatable_name(table: &Table) -> Option<String> {
    let metatable = table.metatable()?;
    match crate::push::raw_get_value(&metatable, "__name") {
        Ok(Value::String(name)) => Some((name.text()).into_string()),
        _ => None,
    }
}

/// Returns the type of a value for a message: the `__name` of its
/// metatable, or the name of its Lua type.
#[cold]
#[inline(never)]
pub(crate) fn described_type(value: &Value) -> String {
    match value {
        Value::Table(table) => metatable_name(table).unwrap_or_else(|| "table".to_string()),
        Value::UserData(userdata) => {
            if let Some(name) = node_type_name(value) {
                return name.to_string();
            }
            match userdata.type_name() {
                Ok(name) => (name.text()).into_string(),
                Err(_) => "userdata".to_string(),
            }
        }
        other => lua_type_name(other).to_string(),
    }
}

/// Makes the failure `EXPECTED expected, got TYPE`.
#[cold]
#[inline(never)]
pub(crate) fn mismatch(expected: &str, value: &Value) -> PeekError {
    PeekError::failure(weavon_ast::join_text!(
        expected,
        " expected, got ",
        described_type(value)
    ))
}

/// The state that each conversion needs.
#[derive(Clone, Copy)]
pub(crate) struct Cx<'a> {
    /// The Lua state.
    pub(crate) lua: &'a Lua,
    /// The largest nesting depth of a document value.
    pub(crate) max_depth: usize,
}

/// The text of bytes as Pandoc decodes a Lua string: a valid UTF-8 sequence
/// gives its character, and each other byte gives one U+FFFD. (The
/// conversion of the Rust library gives one U+FFFD for each maximal
/// invalid part: `"\xE2\xA0"` gives one, Pandoc two.)
pub(crate) fn text_from_bytes(bytes: &[u8]) -> Text {
    let mut text = String::with_capacity(bytes.len());
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                text.push_str(valid);
                return weavon_core::shared::text_owned(text);
            }
            Err(error) => {
                let valid = rest.get(..error.valid_up_to()).unwrap_or_default();
                let invalid = rest.get(error.valid_up_to()..).unwrap_or_default();
                text.push_str(std::str::from_utf8(valid).unwrap_or_default());
                let count = error.error_len().unwrap_or(invalid.len());
                text.extend(std::iter::repeat_n('\u{FFFD}', count));
                rest = invalid.get(count..).unwrap_or_default();
            }
        }
    }
}

/// The text of a Lua string, with the decoder of Pandoc.
pub(crate) trait LuaText {
    /// See [`text_from_bytes`].
    fn text(&self) -> Text;
}

impl LuaText for mlua::LuaString {
    fn text(&self) -> Text {
        text_from_bytes(&self.as_bytes())
    }
}

impl Cx<'_> {
    /// Reads a string. Lua converts a number to a string, as `lua_tolstring`
    /// does.
    pub(crate) fn text(&self, value: &Value) -> Peek<Text> {
        match value {
            Value::String(text) => self.lua_text(text),
            Value::Integer(_) | Value::Number(_) => match self.lua.coerce_string(value.clone())? {
                Some(text) => self.lua_text(&text),
                None => Err(mismatch("string", value)),
            },
            _ => Err(mismatch("string", value)),
        }
    }

    fn lua_text(&self, text: &mlua::LuaString) -> Peek<Text> {
        let bytes = text.as_bytes();
        self.charge(1, bytes.len())?;
        if let Ok(valid) = std::str::from_utf8(&bytes) {
            return Ok(weavon_core::shared::text_from(valid));
        }
        self.charge(0, bytes.len().saturating_mul(2))?;
        Ok(text_from_bytes(&bytes))
    }

    /// Reads an integer: a Lua number with an integer value, or a string in
    /// the form that the Haskell function `read` accepts.
    pub(crate) fn integral(&self, value: &Value) -> Peek<i64> {
        let found = match value {
            Value::Integer(number) => Some(*number),
            Value::Number(number) => float_to_integer(*number),
            Value::String(text) => read_integer(&self.lua_text(text)?),
            _ => None,
        };
        found.ok_or_else(|| mismatch("Integral", value))
    }

    /// Reads a floating-point number.
    pub(crate) fn real_float(&self, value: &Value) -> Peek<f64> {
        let found = match value {
            Value::Integer(number) => Some(*number as f64),
            Value::Number(number) => Some(*number),
            Value::String(text) => read_double(&self.lua_text(text)?),
            _ => None,
        };
        found.ok_or_else(|| mismatch("RealFloat", value))
    }

    /// Reads a constructor name of a type with no fields.
    fn read<T>(&self, value: &Value, parse: fn(&str) -> Option<T>) -> Peek<T> {
        let text = self.text(value)?;
        parse(text.trim()).ok_or_else(|| could_not_read(&text))
    }

    #[inline(never)]
    fn for_each_list_item(
        &self,
        value: &Value,
        visit: &mut dyn FnMut(&Value) -> Peek<()>,
    ) -> Peek<()> {
        let mut read = || {
            let Value::Table(table) = value else {
                return Err(mismatch("table", value));
            };
            let length = table.raw_len();
            self.charge(length, 0)?;
            for index in 1..=length {
                let element = crate::push::raw_get_index(table, index)?;
                visit(&element).map_err(|error| error.with_index(index))?;
            }
            Ok(())
        };
        retrieving("list", read())
    }

    /// Reads a list: a table whose items are at the indices 1 to its raw
    /// length.
    pub(crate) fn list<T>(
        &self,
        value: &Value,
        mut item: impl FnMut(&Value) -> Peek<T>,
    ) -> Peek<Vec<T>> {
        let mut items = Vec::new();
        self.for_each_list_item(value, &mut |element| {
            items.push(item(element)?);
            Ok(())
        })?;
        Ok(items)
    }

    /// Returns the table of a value, or the Lua error of a raw access to a
    /// value that is not a table.
    #[inline(never)]
    fn raw_table<'v>(&self, value: &'v Value) -> Peek<&'v Table> {
        match value {
            Value::Table(table) => Ok(table),
            other => Err(mismatch("table", other).thrown()),
        }
    }

    #[inline(never)]
    fn raw_pair(&self, value: &Value) -> Peek<(Value, Value)> {
        let table = self.raw_table(value)?;
        Ok((
            crate::push::raw_get_index(table, 1)?,
            crate::push::raw_get_index(table, 2)?,
        ))
    }

    fn pair<A, B>(
        &self,
        value: &Value,
        first: impl Fn(&Value) -> Peek<A>,
        second: impl Fn(&Value) -> Peek<B>,
    ) -> Peek<(A, B)> {
        let (a, b) = self.raw_pair(value)?;
        Ok((first(&a)?, second(&b)?))
    }

    #[inline(never)]
    fn raw_field(&self, value: &Value, name: &str) -> Peek<Value> {
        let table = self.raw_table(value)?;
        Ok(crate::push::raw_get_value(table, name)?)
    }

    fn field<T>(&self, value: &Value, name: &str, read: impl Fn(&Value) -> Peek<T>) -> Peek<T> {
        let item = self.raw_field(value, name)?;
        read(&item).map_err(|error| error.with_raw_field(name))
    }

    fn index<T>(&self, table: &Table, index: usize, read: impl Fn(&Value) -> Peek<T>) -> Peek<T> {
        let item = crate::push::raw_get_index(table, index)?;
        read(&item).map_err(|error| error.with_raw_index(index))
    }

    #[inline(never)]
    fn for_each_pair(
        &self,
        value: &Value,
        visit: &mut dyn FnMut(&Value, &Value) -> Peek<()>,
    ) -> Peek<()> {
        let Value::Table(table) = value else {
            return Err(mismatch("table", value));
        };
        for pair in table.pairs::<Value, Value>() {
            self.charge(1, 0)?;
            let (k, v) = pair?;
            retrieving("key-value pair", visit(&k, &v))?;
        }
        Ok(())
    }

    fn key_value_pairs<K, V>(
        &self,
        value: &Value,
        mut key: impl FnMut(&Value) -> Peek<K>,
        mut item: impl FnMut(&Value) -> Peek<V>,
    ) -> Peek<Vec<(K, V)>> {
        let mut pairs = Vec::new();
        self.for_each_pair(value, &mut |k, v| {
            let k = retrieving("key", key(k))?;
            let v = retrieving("value", item(v))?;
            pairs.push((k, v));
            Ok(())
        })?;
        Ok(pairs)
    }

    fn map<V>(
        &self,
        value: &Value,
        item: impl FnMut(&Value) -> Peek<V>,
    ) -> Peek<BTreeMap<Text, V>> {
        let pairs = self.key_value_pairs(value, |key| self.text(key), item);
        retrieving("Map", pairs).map(|pairs| {
            let mut out = BTreeMap::new();
            for (k, v) in pairs {
                out.insert(k, v);
            }
            out
        })
    }

    /// Reads a shared `Inline` object (`O(1)` when unmodified).
    pub(crate) fn sinline(&self, value: &Value) -> Peek<SInline> {
        let _scope = self.begin_conversion();
        match self.object("Inline", value)? {
            Node::Inline(inline) => Ok(inline),
            _ => Err(mismatch("Inline", value)),
        }
    }

    /// Reads an `Inline` object as `weavon_ast::Inline`.
    pub(crate) fn inline(&self, value: &Value) -> Peek<Inline> {
        self.sinline(value).map(|inline| inline.to_ast())
    }

    /// Reads a shared `Block` object (`O(1)` when unmodified).
    pub(crate) fn sblock(&self, value: &Value) -> Peek<SBlock> {
        let _scope = self.begin_conversion();
        match self.object("Block", value)? {
            Node::Block(block) => Ok(block),
            _ => Err(mismatch("Block", value)),
        }
    }

    /// Reads a `Block` object as `weavon_ast::Block`.
    pub(crate) fn block(&self, value: &Value) -> Peek<Block> {
        self.sblock(value).map(|block| block.to_ast())
    }

    /// Calls the metamethod `name` of a value, which converts the value to
    /// an object.
    fn metamethod(&self, name: &str, value: &Value) -> Peek<Value> {
        let field = match value {
            Value::Table(table) => match table.metatable() {
                Some(metatable) => crate::push::raw_get_value(&metatable, name)?,
                None => Value::Nil,
            },
            _ => Value::Nil,
        };
        match field {
            Value::Nil => Err(PeekError::failure(weavon_ast::join_text!(
                "object has no ",
                name,
                " metamethod"
            ))),
            Value::Function(function) => {
                let result = function.call::<Value>(value.clone());
                crate::runtime::check_stopped(self.lua)?;
                self.check_budget()?;
                result.map_err(|error| {
                    PeekError::failure(weavon_ast::join_text!(
                        "failure in ",
                        name,
                        ": ",
                        runtime::message(&error)
                    ))
                })
            }
            _ => Err(PeekError::failure(weavon_ast::join_text!(
                name,
                " metafield does not contain a function"
            ))),
        }
    }

    fn sinline_metamethod(&self, value: &Value) -> Peek<SInline> {
        let result = self.metamethod("__toinline", value)?;
        self.sinline(&result)
    }

    fn sblock_metamethod(&self, value: &Value) -> Peek<SBlock> {
        let result = self.metamethod("__toblock", value)?;
        self.sblock(&result)
    }

    /// Reads a value that can stand for one shared inline.
    pub(crate) fn sinline_fuzzy(&self, value: &Value) -> Peek<SInline> {
        let read = || match value {
            Value::String(text) => {
                self.charge(1, 0)?;
                SInline::new(self, SInlineKind::Str(self.lua_text(text)?))
            }
            Value::Table(_) => or_else(self.sinline_metamethod(value), || self.sinline(value)),
            Value::UserData(_) => or_else(self.sinline(value), || self.sinline_metamethod(value)),
            _ => Err(mismatch("Inline-ish", value)),
        };
        retrieving("Inline", read())
    }

    /// Reads a value that can stand for a list of shared inlines.
    pub(crate) fn sinlines_fuzzy(&self, value: &Value) -> Peek<Vec<SInline>> {
        let _scope = self.begin_conversion();
        let items = match value {
            Value::String(text) => self.text_to_sinlines(&self.lua_text(text)?)?,
            Value::Table(_) => or_else(self.sinline_metamethod(value).map(|x| vec![x]), || {
                self.list(value, |item| self.sinline_fuzzy(item))
            })?,
            Value::UserData(_) => self.sinline_fuzzy(value).map(|x| vec![x])?,
            _ => return Err(mismatch("Inline, list of Inlines, or string", value)),
        };
        self.check_list_stats(crate::tree::inlines_stats(&items))?;
        Ok(items)
    }

    /// Reads a value that can stand for a list of `weavon_ast::Inline`.
    pub(crate) fn inlines_fuzzy(&self, value: &Value) -> Peek<Vec<Inline>> {
        self.sinlines_fuzzy(value)
            .map(|items| inlines_to_ast(&items))
    }

    /// Reads a value that can stand for one shared block.
    pub(crate) fn sblock_fuzzy(&self, value: &Value) -> Peek<SBlock> {
        let _scope = self.begin_conversion();
        let result = or_else(self.sblock(value), || self.sblock_metamethod(value));
        let result = or_else(result, || {
            self.charge(1, 0)?;
            let inlines = self.sinlines_fuzzy(value)?;
            SBlock::new(self, SBlockKind::Plain(inlines))
        });
        or_else(result, || Err(mismatch("Block or list of Inlines", value)))
    }

    /// Reads a value that can stand for a list of shared blocks.
    pub(crate) fn sblocks_fuzzy(&self, value: &Value) -> Peek<Vec<SBlock>> {
        let _scope = self.begin_conversion();
        let result = self.sblock_metamethod(value).map(|x| vec![x]);
        let result = or_else(result, || self.list(value, |item| self.sblock_fuzzy(item)));
        let result = or_else(result, || self.sblock_fuzzy(value).map(|x| vec![x]));
        let items = or_else(result, || {
            Err(mismatch(
                "Block, list of Blocks, or compatible element",
                value,
            ))
        })?;
        self.check_list_stats(crate::tree::blocks_stats(&items))?;
        Ok(items)
    }

    /// Reads a value that can stand for a list of `weavon_ast::Block`.
    pub(crate) fn blocks_fuzzy(&self, value: &Value) -> Peek<Vec<Block>> {
        self.sblocks_fuzzy(value).map(|items| blocks_to_ast(&items))
    }

    /// Reads the list items of a bullet list or an ordered list (shared form).
    pub(crate) fn sitems_fuzzy(&self, value: &Value) -> Peek<Vec<Vec<SBlock>>> {
        let _scope = self.begin_conversion();
        or_else(self.list(value, |item| self.sblocks_fuzzy(item)), || {
            self.sblocks_fuzzy(value).map(|x| vec![x])
        })
    }

    /// Reads one item of a definition list (shared form).
    pub(crate) fn sdefinition_item(&self, value: &Value) -> Peek<SDefinitionItem> {
        self.pair(
            value,
            |term| self.sinlines_fuzzy(term),
            |definitions| all_choices(self.sitems_fuzzy(definitions)),
        )
    }
}

#[cold]
#[inline(never)]
fn could_not_read(text: &str) -> PeekError {
    PeekError::failure(weavon_ast::join_text!("Could not read: ", text))
}

/// Returns the message of the error for a value that is nested too deep.
#[cold]
#[inline(never)]
pub(crate) fn depth_message(max_depth: usize) -> String {
    weavon_ast::join_text!(
        "the value is nested deeper than the limit of ",
        max_depth,
        " levels"
    )
}

/// Converts a float with an integer value to that integer, as
/// `lua_tointeger` does.
fn float_to_integer(number: f64) -> Option<i64> {
    let in_range = (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&number);
    (number.fract() == 0.0 && in_range).then_some(number as i64)
}

/// Reads an integer as the Haskell function `read` does for `Int`: white
/// space and parentheses around the number, a minus sign with optional
/// white space after it, and decimal, hexadecimal (`0x`)
/// or octal (`0o`) digits. A number that is too large wraps around.
fn read_integer(text: &str) -> Option<i64> {
    let mut text = text.trim_matches(|c: char| c.is_whitespace());
    // `read` accepts parentheses around the number.
    while let Some(inner) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        text = inner.trim_matches(|c: char| c.is_whitespace());
    }
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest.trim_start_matches(|c: char| c.is_whitespace())),
        None => (false, text),
    };
    let (radix, digits) = if let Some(rest) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        (16, rest)
    } else if let Some(rest) = digits
        .strip_prefix("0o")
        .or_else(|| digits.strip_prefix("0O"))
    {
        (8, rest)
    } else {
        (10, digits)
    };
    if digits.is_empty() {
        return None;
    }
    let mut number: i64 = 0;
    for c in digits.chars() {
        let digit = c.to_digit(radix)?;
        number = number
            .wrapping_mul(i64::from(radix))
            .wrapping_add(i64::from(digit));
    }
    Some(if negative {
        number.wrapping_neg()
    } else {
        number
    })
}

/// Reads a number as the Haskell function `read` does for `Double`.
fn read_double(text: &str) -> Option<f64> {
    let text = text.trim_matches(|c: char| c.is_whitespace());
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    match unsigned {
        "NaN" => return Some(f64::NAN),
        "Infinity" => {
            return Some(if text.starts_with('-') {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            });
        }
        _ => {}
    }
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (unsigned, None),
    };
    let all_digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let mantissa_ok = match mantissa.split_once('.') {
        Some((whole, fraction)) => all_digits(whole) && all_digits(fraction),
        None => all_digits(mantissa),
    };
    let exponent_ok = exponent.is_none_or(|part| {
        all_digits(
            part.strip_prefix('-')
                .or_else(|| part.strip_prefix('+'))
                .unwrap_or(part),
        )
    });
    if !(mantissa_ok && exponent_ok) {
        return None;
    }
    text.parse().ok()
}

impl Cx<'_> {
    /// Splits text into words. A run of spaces, tabs, carriage returns, and
    /// newlines becomes a `SoftBreak` if it contains a line end, or a `Space`.
    fn text_to_sinlines(&self, text: &str) -> Peek<Vec<SInline>> {
        let is_space = |c: char| matches!(c, ' ' | '\r' | '\n' | '\t');
        let mut inlines = Vec::new();
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            let in_space = is_space(first);
            let end = rest
                .find(|c: char| is_space(c) != in_space)
                .unwrap_or(rest.len());
            let (run, tail) = rest.split_at(end);
            self.charge(1, 0)?;
            let kind = if !in_space {
                self.charge(1, run.len())?;
                SInlineKind::Str(weavon_core::shared::text_from(run))
            } else if run.contains(['\r', '\n']) {
                SInlineKind::SoftBreak
            } else {
                SInlineKind::Space
            };
            inlines.push(SInline::new(self, kind)?);
            rest = tail;
        }
        Ok(inlines)
    }
}
