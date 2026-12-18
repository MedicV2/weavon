//! `pandoc.read`, `pandoc.write`, `pandoc.readers` and `pandoc.writers`.
//!
//! The crate does not know the readers and writers of the program: the
//! program gives two lookup functions in [`crate::FilterEnvironment`]
//! (decision b of the coordinator), so `weavon-lua` does not depend on the
//! crate `weavon`.

use std::collections::BTreeMap;
use weavon_core::shared::IntoText;

use mlua::{Lua, Table, Value};
use weavon_ast::SortCold as _;
use weavon_ast::Text;
use weavon_core::{
    Context, Error, Extension, Extensions, FormatId, FormatSpec, PathKind, PureHost, Reader,
    Source, Sources, Writer,
};

use crate::runtime::Mode;

use crate::construct::Call;
use crate::options::{reader_options, writer_options};
use crate::peek::{Cx, LuaText, Peek, PeekError, described_type, mismatch, retrieving, within};
use crate::push;

/// Returns the reader for a format name without extension changes, as
/// `crates/weavon/src/formats.rs` has it.
pub type ReaderLookup = fn(&str) -> Option<Reader>;

/// Returns the writer for a format name without extension changes.
pub type WriterLookup = fn(&str) -> Option<Writer>;

/// The lookup of an environment that knows no reader.
pub(crate) fn no_reader(_: &str) -> Option<Reader> {
    None
}

/// The lookup of an environment that knows no writer.
pub(crate) fn no_writer(_: &str) -> Option<Writer> {
    None
}

/// Runs `convert` with a context that has no system access, for
/// restricted mode (ADR 11): a reader or writer that reads a file, fetches
/// a URL or starts a process gets an error, and the host of the
/// conversion is never called. The messages and the media go to the
/// context of the conversion. Full and sandboxed mode run `convert` with
/// the context of the conversion.
pub(crate) fn without_system_access<T>(
    mode: Mode,
    context: &mut Context,
    convert: impl FnOnce(&mut Context) -> T,
) -> T {
    // Sandboxed mode uses the host of the conversion, which is its
    // security boundary (ADR 30).
    if mode != Mode::Restricted {
        return convert(context);
    }
    context.load_pending_translations();
    let mut inner = Context::new(Box::new(PureHost {
        time: context.host().current_time(),
        ..PureHost::default()
    }));
    inner.state = context.state.clone();
    inner.set_conversion_limits(context.conversion_limits());
    inner.media = std::mem::take(&mut context.media);
    let result = convert(&mut inner);
    context.media = std::mem::take(&mut inner.media);
    for message in inner.log() {
        context.report(message.clone());
    }
    result
}

/// The default format of both functions in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> (probed; the
/// manual says `html` for `pandoc.write`).
const DEFAULT_FORMAT: &str = "markdown";

/// A format name and the extensions that the reader or writer gets.
struct Flavored {
    name: Text,
    extensions: Extensions,
}

/// Returns `pandoc.readers`: each name of Pandoc that `lookup` knows, with
/// the value `text` or `bytestring`.
pub(crate) fn readers_table(lua: &Lua, lookup: ReaderLookup) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for name in crate::chunks::reader_names().split('|') {
        match lookup(name) {
            Some(Reader::Text(_)) => push::set_text(lua, &table, name, "text")?,
            Some(Reader::Binary(_)) => push::set_text(lua, &table, name, "bytestring")?,
            None => {}
        }
    }
    Ok(table)
}

/// Returns `pandoc.writers`, as [`readers_table`] does for the readers.
pub(crate) fn writers_table(lua: &Lua, lookup: WriterLookup) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for name in crate::chunks::writer_names().split('|') {
        match lookup(name) {
            Some(Writer::Text(_)) => push::set_text(lua, &table, name, "text")?,
            Some(Writer::Binary(_)) => push::set_text(lua, &table, name, "bytestring")?,
            None => {}
        }
    }
    Ok(table)
}

/// `pandoc.read (markup[, format[, reader_options[, read_env]]])`.
pub(crate) fn read(call: &Call, lookup: ReaderLookup, context: &mut Context) -> Peek<Value> {
    let cx = call.cx;
    let markup = markup(call, context.limits.max_input_size)?;
    let input_bytes: u64 = markup.iter().map(|chunk| chunk.len() as u64).sum();
    crate::runtime::charge_host_work(
        cx.lua,
        100_000u64.saturating_add(input_bytes.saturating_mul(16)),
    )?;
    let format = call
        .optional(1, "formatspec", |value| flavored(cx, value))?
        .map_or_else(|| from_spec(DEFAULT_FORMAT), Ok)?;
    let mut options = call
        .optional(2, "reader_options", |value| {
            retrieving("ReaderOptions", reader_options(cx, value))
        })?
        .unwrap_or_default();
    options.extensions = format.extensions;
    options.ipynb_output = weavon_core::IpynbOutput::Best;
    options.output_format = None;
    let env_files = call.optional(3, "read_env", |value| read_env(cx, value, context))?;
    let Some(reader) = lookup(&format.name) else {
        return Err(thrown(&Error::UnknownReader(format.name)));
    };
    let run_reader = |context: &mut Context| -> Peek<weavon_ast::Pandoc> {
        let outer_shadow = context.office_shadow.take();
        let native = context.compat_mode().is_native();
        let preserve_shadow = context.preserve_office_shadow();
        if native {
            context.set_preserve_office_shadow(false);
        }
        let doc = (|| match reader {
            Reader::Text(reader) => {
                let sources = build_text_sources(call, &format.name, &markup)?;
                crate::bridge::on_enough_stack(cx.max_depth, || {
                    reader.read(&sources, &options, context)
                })?
                .map_err(|error| thrown(&error))
            }
            Reader::Binary(reader) => {
                let bytes = markup.concat();
                crate::bridge::on_enough_stack(cx.max_depth, || {
                    reader.read(&bytes, &options, context)
                })?
                .map_err(|error| thrown(&error))
            }
        })();
        context.office_shadow = outer_shadow;
        if native {
            context.set_preserve_office_shadow(preserve_shadow);
        }
        doc
    };
    let doc = match env_files {
        None => run_reader(context)?,
        Some(files) => with_read_env(context, files, run_reader)?,
    };
    let pushed = push::pandoc(cx.lua, &doc)?;
    if let Some(stats) = crate::object::with_node(&pushed, crate::object::Node::stats) {
        crate::runtime::charge_host_work(
            cx.lua,
            (stats.expanded_nodes as u64)
                .saturating_mul(1_024)
                .saturating_add((stats.expanded_bytes as u64).saturating_mul(16)),
        )?;
    }
    Ok(pushed)
}

/// Runs `convert` with a pure virtual file tree built from `read_env`,
/// forwarding media and log messages back to `context`.
fn with_read_env<T>(
    context: &mut Context,
    files: BTreeMap<Text, Vec<u8>>,
    convert: impl FnOnce(&mut Context) -> T,
) -> T {
    context.load_pending_translations();
    let mut inner = Context::new(Box::new(PureHost {
        files,
        time: context.host().current_time(),
        ..PureHost::default()
    }));
    inner.state = context.state.clone();
    inner.set_conversion_limits(context.conversion_limits());
    inner.media = std::mem::take(&mut context.media);
    let result = convert(&mut inner);
    context.media = std::mem::take(&mut inner.media);
    for message in inner.log() {
        context.report(message.clone());
    }
    result
}

/// Builds `Sources` for a text reader from `markup`.
///
/// CommonMark-family readers (`commonmark`, `commonmark_x`, `gfm`) treat
/// each item of a source list as terminating its own line (so `{'# a', 'b'}`
/// becomes a heading followed by a paragraph), whereas other readers
/// concatenate items directly.
fn build_text_sources(call: &Call, format_name: &str, markup: &[Vec<u8>]) -> Peek<Sources> {
    let is_commonmark = matches!(
        FormatId::from_name(format_name),
        Some(FormatId::Commonmark | FormatId::CommonmarkX | FormatId::Gfm)
    );
    if let Value::Table(table) = call.argument(0)
        && crate::peek::metatable_name(&table).as_deref() == Some("Sources")
    {
        let items = call.cx.list(&Value::Table(table), |value| {
            crate::source::read(value)?.ok_or_else(|| mismatch("Source", value))
        })?;
        if items.len() <= 1 {
            return Ok(Sources(items));
        }
        let mut combined = String::new();
        for (idx, item) in items.iter().enumerate() {
            if is_commonmark && idx > 0 && !combined.ends_with('\n') {
                combined.push('\n');
            }
            combined.push_str(&item.text);
        }
        return Ok(Sources(vec![Source {
            name: items.first().map(|s| s.name.clone()).unwrap_or_default(),
            text: combined.into_text(),
        }]));
    }
    let bytes = if is_commonmark && markup.len() > 1 {
        let total: usize = markup.iter().map(Vec::len).sum::<usize>() + markup.len();
        let mut joined = Vec::with_capacity(total);
        for (idx, part) in markup.iter().enumerate() {
            if idx > 0 && !joined.ends_with(b"\n") {
                joined.push(b'\n');
            }
            joined.extend_from_slice(part);
        }
        joined
    } else {
        markup.concat()
    };
    Ok(Sources(vec![Source {
        name: Text::default(),
        text: utf8(bytes)?,
    }]))
}

/// `pandoc.write (doc[, format[, writer_options]])`.
pub(crate) fn write(call: &Call, lookup: WriterLookup, context: &mut Context) -> Peek<Value> {
    let cx = call.cx;
    let sdoc = call.spandoc(0, "doc")?;
    let stats = sdoc.stats();
    crate::runtime::charge_host_work(
        cx.lua,
        100_000u64
            .saturating_add((stats.expanded_nodes as u64).saturating_mul(1_024))
            .saturating_add((stats.expanded_bytes as u64).saturating_mul(16)),
    )?;
    let format = call
        .optional(1, "formatspec", |value| flavored(cx, value))?
        .map_or_else(|| from_spec(DEFAULT_FORMAT), Ok)?;
    let mut options = call
        .optional(2, "writer_options", |value| {
            retrieving("WriterOptions", writer_options(cx, value))
        })?
        .unwrap_or_default();
    options.extensions = format.extensions;
    let Some(writer) = lookup(&format.name) else {
        return Err(thrown(&Error::UnknownWriter(format.name)));
    };
    let levels = sdoc.stats().child_height as usize;
    let doc = sdoc.to_ast();
    let bytes = crate::bridge::on_enough_stack(levels, || match writer {
        Writer::Text(writer) => writer
            .write(&doc, &options, context)
            .map(|text| text.into_string().into_bytes()),
        Writer::Binary(writer) => writer.write(&doc, &options, context),
    })?
    .map_err(|error| thrown(&error))?;
    crate::runtime::charge_host_work(cx.lua, (bytes.len() as u64).saturating_mul(16))?;
    Ok(Value::String(cx.lua.create_string(bytes)?))
}

fn thrown(error: &Error) -> PeekError {
    PeekError::throw(error.to_string())
}

/// The markup: a string, a number, or a list of them. Pandoc reads the
/// items of a list as one text (probed: `{'*a', 'b*'}` gives emphasis).
fn markup(call: &Call, max_bytes: u64) -> Peek<Vec<Vec<u8>>> {
    let cx = call.cx;
    let item = |value: &Value| {
        if let Some(source) = crate::source::read(value)? {
            return Ok(source.text.into_string().into_bytes());
        }
        match value {
            Value::String(text) => Ok(text.as_bytes().to_vec()),
            Value::Integer(_) | Value::Number(_) => Ok(cx.text(value)?.into_string().into_bytes()),
            Value::Table(_) => Err(PeekError::failure("all choices failed")),
            other => Err(PeekError::throw(weavon_ast::join_text!(
                "table expected, got ",
                described_type(other)
            ))),
        }
    };
    let remaining = std::cell::Cell::new(max_bytes);
    let bounded_item = |value: &Value| {
        let bytes = item(value)?;
        let left = remaining
            .get()
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| PeekError::throw("input exceeds the size limit".into()))?;
        remaining.set(left);
        Ok(bytes)
    };
    match call.argument(0) {
        Value::Table(_) => call.required(0, "content", |value| cx.list(value, bounded_item)),
        value @ (Value::String(_) | Value::Integer(_) | Value::Number(_)) => {
            Ok(vec![bounded_item(&value)?])
        }
        value => Err(PeekError::throw(weavon_ast::join_text!(
            "table expected, got ",
            described_type(&value)
        ))),
    }
}

/// The text of a source, or the error of Pandoc for invalid UTF-8.
fn utf8(bytes: Vec<u8>) -> Peek<Text> {
    String::from_utf8(bytes).map(Text::from).map_err(|error| {
        let start = error.utf8_error().valid_up_to();
        let byte = error.as_bytes().get(start).copied().unwrap_or_default();
        PeekError::throw(format!(
            "Cannot decode byte '\\x{byte:x}': Data.Text.Encoding: Invalid UTF-8 stream"
        ))
    })
}

/// `read_env`: a table mapping file paths to virtual contents and/or a
/// sequence of file or directory paths loaded from the host into a pure
/// virtual file tree.
fn read_env(cx: &Cx, value: &Value, context: &mut Context) -> Peek<BTreeMap<Text, Vec<u8>>> {
    let Value::Table(table) = value else {
        return Err(mismatch("table", value).with_retrieving("list"));
    };
    let max_bytes = usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX);
    let max_depth = context.limits.max_nesting_depth;
    let mut remaining = max_bytes;
    let mut list_paths: Vec<(i64, String)> = Vec::new();
    let mut map_entries: Vec<(Text, Vec<u8>)> = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, val) = pair?;
        match key {
            Value::Integer(idx) if idx >= 1 => {
                let path = cx
                    .text(&val)
                    .map_err(|e| e.with_retrieving("list"))?
                    .into_string();
                list_paths.push((idx, path));
            }
            _ => {
                let path = cx.text(&key).map_err(|e| {
                    e.with_context("retrieving key".into())
                        .with_context("retrieving key-value pair".into())
                })?;
                let bytes = match val {
                    Value::String(text) => text.as_bytes().to_vec(),
                    Value::Integer(_) | Value::Number(_) => {
                        cx.text(&val)?.into_string().into_bytes()
                    }
                    other => {
                        return Err(mismatch("string", &other)
                            .with_context("retrieving value".into())
                            .with_context("retrieving key-value pair".into()));
                    }
                };
                remaining = remaining
                    .checked_sub(bytes.len())
                    .ok_or_else(|| PeekError::throw("input exceeds the size limit".into()))?;
                map_entries.push((normalize_env_path(&path), bytes));
            }
        }
    }
    list_paths.sort_cold_by_key(|(idx, _)| *idx);
    let mut files: BTreeMap<Text, Vec<u8>> = BTreeMap::new();
    for (_, path) in list_paths {
        populate_env_path(cx, context, &path, &mut files, &mut remaining, max_depth)?;
    }
    for (path, bytes) in map_entries {
        files.insert(path, bytes);
    }
    Ok(files)
}

fn normalize_env_path(path: &str) -> Text {
    let stripped = path.strip_prefix("./").unwrap_or(path);
    weavon_core::shared::text_from(stripped)
}

fn populate_env_path(
    cx: &Cx,
    context: &mut Context,
    path: &str,
    files: &mut BTreeMap<Text, Vec<u8>>,
    remaining: &mut usize,
    depth_left: usize,
) -> Peek<()> {
    if depth_left == 0 {
        return Ok(());
    }
    match context.host().path_kind(path, true) {
        Ok(PathKind::Directory) => {
            let entries = context
                .host()
                .list_directory(path)
                .map_err(|error| PeekError::throw(weavon_ast::join_text!(path, ": ", error)))?;
            for entry in entries {
                let child = if path == "." || path.is_empty() {
                    entry.into_string()
                } else {
                    weavon_ast::join_text!(path.trim_end_matches('/'), "/", entry)
                };
                populate_env_path(cx, context, &child, files, remaining, depth_left - 1)?;
            }
            Ok(())
        }
        Ok(PathKind::File) => {
            let bytes = context
                .host()
                .read_file_limited(path, *remaining)
                .map_err(|error| PeekError::throw(weavon_ast::join_text!(path, ": ", error)))?;
            *remaining = remaining.saturating_sub(bytes.len());
            files.insert(normalize_env_path(path), bytes);
            Ok(())
        }
        Ok(PathKind::Missing) => Err(crate::runtime::trigger_fatal(
            cx.lua,
            weavon_ast::join_text!(
                path,
                ": withBinaryFile: does not exist (No such file or directory)"
            ),
        )),
        Ok(_) => Ok(()),
        Err(error) => {
            if error.kind() == std::io::ErrorKind::NotFound {
                return Err(crate::runtime::trigger_fatal(
                    cx.lua,
                    weavon_ast::join_text!(
                        path,
                        ": withBinaryFile: does not exist (No such file or directory)"
                    ),
                ));
            }
            Err(PeekError::throw(weavon_ast::join_text!(path, ": ", error)))
        }
    }
}

/// A format specification: a string such as `markdown+smart-raw_html`, or
/// a table with the fields `format` and `extensions`.
fn flavored(cx: &Cx, value: &Value) -> Peek<Flavored> {
    let read = || match value {
        Value::String(text) => from_spec(&text.text()),
        Value::Table(table) => from_table(cx, table),
        _ => Err(mismatch("string or table", value)),
    };
    retrieving("flavored format", read())
}

/// Reads a format specification string with the syntax rule of the
/// command line (`format_spec` of `crates/weavon-cli/src/convert.rs`).
fn from_spec(spec: &str) -> Peek<Flavored> {
    let unexpected = match spec.chars().next() {
        None => Some("end of input".to_owned()),
        Some(c @ ('+' | '-')) => Some(weavon_ast::join_text!("'", c, "'")),
        Some(_) => None,
    };
    if let Some(unexpected) = unexpected {
        return Err(PeekError::throw(weavon_ast::join_text!(
            "Error parsing format '",
            spec,
            "': (line 1, column 1):\nunexpected ",
            unexpected
        )));
    }
    let spec = FormatSpec::parse(spec);
    let extensions = spec.extensions().map_err(|error| thrown(&error))?;
    Ok(Flavored {
        name: spec.name,
        extensions,
    })
}

/// Reads `{format = NAME, extensions = LIST or MAP}`. A non-empty list
/// specifies the exact enabled set by disabling default extensions absent
/// from the list and enabling listed extensions absent from the defaults
/// (matching Pandoc's `applyExtensions` validation order). A map enables an
/// extension for `true` or `"enable"` and disables it for each other value.
fn from_table(cx: &Cx, table: &Table) -> Peek<Flavored> {
    let format = crate::push::raw_get_value(table, "format")?;
    let name = within(|| "retrieving raw field 'format'".into(), cx.text(&format))?;
    let defaults = crate::formats::default_extensions_of(&name);
    let supported = crate::formats::all(&name);
    let mut extensions = defaults;
    let changes = match crate::push::raw_get_value(table, "extensions")? {
        Value::Nil => None,
        Value::Table(changes) => Some(changes),
        other => {
            return within(
                || "retrieving raw field 'extensions'".into(),
                Err(mismatch("table", &other)),
            );
        }
    };
    if let Some(changes) = changes {
        if changes.raw_len() > 0 {
            let mut requested: Vec<Text> = Vec::new();
            for item in changes.sequence_values::<Value>() {
                requested.push(cx.text(&item?)?);
            }
            for default_name in crate::formats::extension_names(defaults) {
                if !requested.iter().any(|r| r == default_name) {
                    let ext = checked_extension(&name, default_name, supported)?;
                    extensions.disable(ext);
                }
            }
            let mut to_enable: Vec<Text> = requested
                .into_iter()
                .filter(|r| Extension::from_name(r).is_none_or(|ext| !defaults.contains(ext)))
                .collect();
            to_enable.sort_cold();
            to_enable.dedup();
            for req in to_enable {
                let ext = checked_extension(&name, &req, supported)?;
                extensions.enable(ext);
            }
        } else {
            let mut pairs: Vec<(Text, bool)> = Vec::new();
            for pair in changes.pairs::<Value, Value>() {
                let (key, setting) = pair?;
                let key_text = cx.text(&key)?;
                let enable = match &setting {
                    Value::Boolean(on) => *on,
                    Value::String(text) => &*text.as_bytes() == b"enable",
                    _ => false,
                };
                pairs.push((key_text, enable));
            }
            pairs.sort_cold_by(|a, b| a.0.cmp(&b.0));
            for (key_text, enable) in pairs {
                let ext = checked_extension(&name, &key_text, supported)?;
                if enable {
                    extensions.enable(ext);
                } else {
                    extensions.disable(ext);
                }
            }
        }
    }
    Ok(Flavored { name, extensions })
}

fn checked_extension(format: &str, name: &str, supported: Extensions) -> Peek<Extension> {
    Extension::from_name(name)
        .filter(|extension| supported.contains(*extension))
        .ok_or_else(|| {
            thrown(&Error::UnsupportedExtension {
                extension: name.into_text(),
                format: format.into_text(),
            })
        })
}
