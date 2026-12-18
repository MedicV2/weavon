use std::{collections::HashSet, path::Path};
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;

use weavon_archive::media::{base64_encode, decode_data_uri, mime_from_extension};
use weavon_ast::sort::SortCold;
use weavon_ast::{
    Attr, Block, Inline, Meta, MetaValue, Pandoc, Text,
    json::{parse_value, write_escaped_str},
    walk::walk_inlines_mut,
};
use weavon_core::{
    Context, Error, FormatId, Result, WriterOptions,
    shared::{is_haskell_space, stringify_meta},
};

use crate::schema::{NumberFormat, budget_error, charge, encode};

type Map = Vec<(String, Json)>;

fn finish_map(mut fields: Map) -> Map {
    fields.reverse();
    fields.sort_cold_by(|a, b| a.0.cmp(&b.0));
    fields.dedup_by(|a, b| a.0 == b.0);
    fields
}

enum Json {
    Object(Map),
    Array(Vec<Json>),
    String(String),
    Bool(bool),
    Raw(String),
}

struct Notebook {
    cells: Vec<Cell>,
    nbformat: u8,
    nbformat_minor: u8,
    metadata: Map,
}

enum Cell {
    Markdown {
        metadata: Map,
        source: Vec<String>,
        attachments: Vec<(String, Map)>,
        id: String,
    },
    Code {
        execution_count: Option<i64>,
        metadata: Map,
        outputs: Vec<CellOutput>,
        source: Vec<String>,
        id: String,
    },
    Raw {
        metadata: Map,
        source: Vec<String>,
        id: String,
    },
}

enum CellOutput {
    Stream {
        name: String,
        text: Vec<String>,
    },
    Error {
        ename: String,
        evalue: String,
        traceback: Vec<String>,
    },
    ExecuteResult {
        execution_count: Option<i64>,
        metadata: Map,
        data: Map,
    },
    DisplayData {
        metadata: Map,
        data: Map,
    },
}

pub(crate) fn write(doc: &Pandoc, options: &WriterOptions, context: &mut Context) -> Result<Text> {
    let work_limit = usize::try_from(
        context
            .limits
            .max_input_size
            .min(context.limits.max_archive_size),
    )
    .unwrap_or(usize::MAX);
    let output_limit = usize::try_from(context.limits.max_output_size).unwrap_or(usize::MAX);
    check_depth(doc, context.limits.max_nesting_depth)?;
    let mut writer = NotebookWriter {
        context,
        options,
        budget: work_limit,
        reserved_ids: doc
            .blocks
            .iter()
            .filter_map(|block| {
                if let Block::Div(b) = block
                    && cell_kind(block).is_some()
                    && valid_id(&b.0.id)
                {
                    return Some(b.0.id.to_string());
                }
                None
            })
            .collect(),
        written_ids: HashSet::new(),
        next_id: 0,
    };
    let mut cells = Vec::new();
    let mut blocks = doc.blocks.as_slice();
    while !blocks.is_empty() {
        let run = blocks
            .iter()
            .position(|block| cell_kind(block).is_some())
            .unwrap_or(blocks.len());
        if run > 0 {
            cells.push(writer.markdown(&Attr::default(), &blocks[..run])?);
            blocks = &blocks[run..];
        }
        if let Some((first, rest)) = blocks.split_first() {
            if let Some(cell) = writer.cell(first)? {
                cells.push(cell);
            }
            blocks = rest;
        }
    }
    let mut metadata = Map::new();
    if let Some(MetaValue::MetaMap(map)) = doc.meta.get("jupyter") {
        for (key, value) in map {
            if !matches!(key.as_str(), "nbformat" | "nbformat_minor") {
                metadata.push((
                    key.to_string(),
                    meta_json(value, 0, writer.context.limits.max_nesting_depth)?,
                ));
            }
        }
    }
    let notebook = Notebook {
        cells,
        nbformat: 4,
        nbformat_minor: 5,
        metadata,
    };
    let mut output = BoundedWriter {
        limit: output_limit,
        out: String::new(),
        depth: 0,
    };
    output.write_notebook(&notebook)?;
    output.push('\n')?;
    Ok(output.out.into_text())
}

// Writes one-space-indented notebook JSON within a strict byte limit.
// Nested `Json` trees and raw JSON fragments are written iteratively so
// deeply nested notebooks cannot overflow the stack.
struct BoundedWriter {
    limit: usize,
    out: String,
    depth: usize,
}

impl BoundedWriter {
    fn push_str(&mut self, text: &str) -> Result<()> {
        if text.len() > self.limit.saturating_sub(self.out.len()) {
            return Err(budget_error());
        }
        self.out.push_str(text);
        Ok(())
    }

    fn push(&mut self, ch: char) -> Result<()> {
        if ch.len_utf8() > self.limit.saturating_sub(self.out.len()) {
            return Err(budget_error());
        }
        self.out.push(ch);
        Ok(())
    }

    fn push_spaces(&mut self, count: usize) -> Result<()> {
        if count > self.limit.saturating_sub(self.out.len()) {
            return Err(budget_error());
        }
        const SPACES: &str = "                                                                ";
        for _ in 0..count / SPACES.len() {
            self.out.push_str(SPACES);
        }
        self.out.push_str(&SPACES[..count % SPACES.len()]);
        Ok(())
    }

    fn newline_indent(&mut self, depth: usize) -> Result<()> {
        self.push('\n')?;
        self.push_spaces(depth)
    }

    fn write_string(&mut self, text: &str) -> Result<()> {
        if text.len().saturating_add(2) > self.limit.saturating_sub(self.out.len()) {
            return Err(budget_error());
        }
        write_escaped_str(&mut self.out, text);
        if self.out.len() > self.limit {
            return Err(budget_error());
        }
        Ok(())
    }

    fn write_i64(&mut self, value: i64) -> Result<()> {
        self.push_str(&value.to_string())
    }

    fn begin_field(&mut self, first: &mut bool, key: &str) -> Result<()> {
        if !*first {
            self.push(',')?;
        }
        *first = false;
        self.newline_indent(self.depth)?;
        self.write_string(key)?;
        self.push_str(": ")
    }

    #[inline(never)]
    fn begin_elem(&mut self, first: &mut bool) -> Result<()> {
        if !*first {
            self.push(',')?;
        }
        *first = false;
        self.newline_indent(self.depth)
    }

    #[inline(never)]
    fn open_container(&mut self, open: char) -> Result<bool> {
        self.push(open)?;
        self.depth += 1;
        Ok(true)
    }

    #[inline(never)]
    fn close_container(&mut self, close: char, first: bool) -> Result<()> {
        self.depth -= 1;
        if !first {
            self.newline_indent(self.depth)?;
        }
        self.push(close)
    }

    fn write_string_array(&mut self, items: &[String]) -> Result<()> {
        let mut first = self.open_container('[')?;
        for item in items {
            self.begin_elem(&mut first)?;
            self.write_string(item)?;
        }
        self.close_container(']', first)
    }

    fn write_notebook(&mut self, notebook: &Notebook) -> Result<()> {
        let mut first = self.open_container('{')?;
        self.begin_field(&mut first, "cells")?;
        let mut cell_first = self.open_container('[')?;
        for cell in &notebook.cells {
            self.begin_elem(&mut cell_first)?;
            self.write_cell(cell)?;
        }
        self.close_container(']', cell_first)?;
        self.begin_field(&mut first, "nbformat")?;
        self.write_i64(i64::from(notebook.nbformat))?;
        self.begin_field(&mut first, "nbformat_minor")?;
        self.write_i64(i64::from(notebook.nbformat_minor))?;
        self.begin_field(&mut first, "metadata")?;
        self.write_map(&notebook.metadata)?;
        self.close_container('}', first)
    }

    fn write_cell(&mut self, cell: &Cell) -> Result<()> {
        let mut first = self.open_container('{')?;
        match cell {
            Cell::Markdown {
                metadata,
                source,
                attachments,
                id,
            } => {
                self.begin_field(&mut first, "cell_type")?;
                self.write_string("markdown")?;
                self.begin_field(&mut first, "metadata")?;
                self.write_map(metadata)?;
                self.begin_field(&mut first, "source")?;
                self.write_string_array(source)?;
                if !attachments.is_empty() {
                    self.begin_field(&mut first, "attachments")?;
                    let mut att_first = self.open_container('{')?;
                    for (name, bundle) in attachments {
                        self.begin_field(&mut att_first, name)?;
                        self.write_map(bundle)?;
                    }
                    self.close_container('}', att_first)?;
                }
                self.begin_field(&mut first, "id")?;
                self.write_string(id)?;
            }
            Cell::Code {
                execution_count,
                metadata,
                outputs,
                source,
                id,
            } => {
                self.begin_field(&mut first, "cell_type")?;
                self.write_string("code")?;
                self.begin_field(&mut first, "execution_count")?;
                match execution_count {
                    Some(n) => self.write_i64(*n)?,
                    None => self.push_str("null")?,
                }
                self.begin_field(&mut first, "metadata")?;
                self.write_map(metadata)?;
                self.begin_field(&mut first, "outputs")?;
                let mut out_first = self.open_container('[')?;
                for output in outputs {
                    self.begin_elem(&mut out_first)?;
                    self.write_output(output)?;
                }
                self.close_container(']', out_first)?;
                self.begin_field(&mut first, "source")?;
                self.write_string_array(source)?;
                self.begin_field(&mut first, "id")?;
                self.write_string(id)?;
            }
            Cell::Raw {
                metadata,
                source,
                id,
            } => {
                self.begin_field(&mut first, "cell_type")?;
                self.write_string("raw")?;
                self.begin_field(&mut first, "metadata")?;
                self.write_map(metadata)?;
                self.begin_field(&mut first, "source")?;
                self.write_string_array(source)?;
                self.begin_field(&mut first, "id")?;
                self.write_string(id)?;
            }
        }
        self.close_container('}', first)
    }

    fn write_output(&mut self, output: &CellOutput) -> Result<()> {
        let mut first = self.open_container('{')?;
        match output {
            CellOutput::Stream { name, text } => {
                self.begin_field(&mut first, "output_type")?;
                self.write_string("stream")?;
                self.begin_field(&mut first, "name")?;
                self.write_string(name)?;
                self.begin_field(&mut first, "text")?;
                self.write_string_array(text)?;
            }
            CellOutput::Error {
                ename,
                evalue,
                traceback,
            } => {
                self.begin_field(&mut first, "output_type")?;
                self.write_string("error")?;
                self.begin_field(&mut first, "ename")?;
                self.write_string(ename)?;
                self.begin_field(&mut first, "evalue")?;
                self.write_string(evalue)?;
                self.begin_field(&mut first, "traceback")?;
                self.write_string_array(traceback)?;
            }
            CellOutput::ExecuteResult {
                execution_count,
                metadata,
                data,
            } => {
                self.begin_field(&mut first, "output_type")?;
                self.write_string("execute_result")?;
                self.begin_field(&mut first, "execution_count")?;
                match execution_count {
                    Some(value) => self.write_i64(*value)?,
                    None => self.push_str("null")?,
                }
                self.begin_field(&mut first, "metadata")?;
                self.write_map(metadata)?;
                self.begin_field(&mut first, "data")?;
                self.write_map(data)?;
            }
            CellOutput::DisplayData { metadata, data } => {
                self.begin_field(&mut first, "output_type")?;
                self.write_string("display_data")?;
                self.begin_field(&mut first, "metadata")?;
                self.write_map(metadata)?;
                self.begin_field(&mut first, "data")?;
                self.write_map(data)?;
            }
        }
        self.close_container('}', first)
    }

    fn write_map(&mut self, map: &Map) -> Result<()> {
        enum Frame<'a> {
            Object {
                iter: std::slice::Iter<'a, (String, Json)>,
                had_items: bool,
            },
            Array {
                iter: std::slice::Iter<'a, Json>,
                had_items: bool,
            },
        }

        self.push('{')?;
        self.depth += 1;
        let mut frames = vec![Frame::Object {
            iter: map.iter(),
            had_items: false,
        }];
        loop {
            let next = match frames.last_mut() {
                Some(Frame::Object { iter, had_items }) => iter.next().map(|(k, v)| {
                    let first = !*had_items;
                    *had_items = true;
                    (first, Some(k.as_str()), v)
                }),
                Some(Frame::Array { iter, had_items }) => iter.next().map(|v| {
                    let first = !*had_items;
                    *had_items = true;
                    (first, None, v)
                }),
                None => return Ok(()),
            };
            let Some((first, key, value)) = next else {
                let (close, had_items) = match frames.pop() {
                    Some(Frame::Object { had_items, .. }) => ('}', had_items),
                    Some(Frame::Array { had_items, .. }) => (']', had_items),
                    None => return Ok(()),
                };
                self.depth -= 1;
                if had_items {
                    self.newline_indent(self.depth)?;
                }
                self.push(close)?;
                continue;
            };
            if !first {
                self.push(',')?;
            }
            self.newline_indent(self.depth)?;
            if let Some(key) = key {
                self.write_string(key)?;
                self.push_str(": ")?;
            }
            match value {
                Json::Object(inner) => {
                    self.push('{')?;
                    self.depth += 1;
                    frames.push(Frame::Object {
                        iter: inner.iter(),
                        had_items: false,
                    });
                }
                Json::Array(items) => {
                    self.push('[')?;
                    self.depth += 1;
                    frames.push(Frame::Array {
                        iter: items.iter(),
                        had_items: false,
                    });
                }
                Json::String(text) => self.write_string(text)?,
                Json::Bool(flag) => self.push_str(if *flag { "true" } else { "false" })?,
                Json::Raw(raw) => self.write_raw_fragment(raw)?,
            }
        }
    }

    fn write_raw_fragment(&mut self, json: &str) -> Result<()> {
        let bytes = json.as_bytes();
        let mut depth = self.depth;
        let mut start = 0;
        let mut in_string = false;
        let mut escaped = false;
        for (i, &byte) in bytes.iter().enumerate() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if byte == b'\\' {
                    escaped = true;
                } else if byte == b'"' {
                    in_string = false;
                }
                continue;
            }
            let (end, newline) = match byte {
                b'"' => {
                    in_string = true;
                    continue;
                }
                b'{' | b'[' => {
                    depth += 1;
                    if matches!(bytes.get(i + 1), Some(b'}' | b']')) {
                        continue;
                    }
                    (i + 1, true)
                }
                b'}' | b']' => {
                    depth -= 1;
                    if i > 0 && matches!(bytes[i - 1], b'{' | b'[') {
                        continue;
                    }
                    (i, true)
                }
                b',' => (i + 1, true),
                b':' => (i + 1, false),
                _ => continue,
            };
            self.push_str(json.at(start..end))?;
            if newline {
                self.newline_indent(depth)?;
            } else {
                self.push(' ')?;
            }
            start = end;
        }
        self.push_str(json.at(start..))
    }
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn uuid_text(bytes: &[u8; 16]) -> String {
    use std::fmt::Write;
    let mut id = String::with_capacity(36);
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            id.push('-');
        }
        let _ = write!(id, "{byte:02x}");
    }
    id
}

fn cell_kind(block: &Block) -> Option<&'static str> {
    let Block::Div(b) = block else {
        return None;
    };
    let (attr, _) = &**b;
    if !attr.has_class("cell") {
        return None;
    }
    ["markdown", "code", "raw"]
        .into_iter()
        .find(|kind| attr.has_class(kind))
}

struct NotebookWriter<'a> {
    context: &'a mut Context,
    options: &'a WriterOptions,
    budget: usize,
    // Reserve explicit IDs before generating any; `written_ids` tracks which were emitted.
    reserved_ids: HashSet<String>,
    written_ids: HashSet<String>,
    next_id: u64,
}

impl NotebookWriter<'_> {
    fn id(&mut self, id: &str) -> String {
        if self.reserved_ids.contains(id)
            && (!self.written_ids.contains(id) || !self.options.native_features)
        {
            self.written_ids.insert(id.into());
            return id.into();
        }
        let mut bytes = [0; 16];
        for (byte, random) in bytes.iter_mut().zip(self.context.host().random_bytes(16)) {
            *byte = random;
        }
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        loop {
            let id = uuid_text(&bytes);
            if !self.reserved_ids.contains(&id) && self.written_ids.insert(id.clone()) {
                return id;
            }
            // A deterministic host can return the same bytes on each call.
            self.next_id += 1;
            bytes[10..].copy_from_slice(&self.next_id.to_be_bytes()[2..]);
        }
    }

    fn cell(&mut self, block: &Block) -> Result<Option<Cell>> {
        let Block::Div(b) = block else {
            return Ok(None);
        };
        let (attr, blocks) = &**b;
        let cell = match cell_kind(block) {
            Some("markdown") => self.markdown(attr, blocks)?,
            Some("code") => {
                let (source, body) = match blocks.split_first() {
                    Some((Block::CodeBlock(b), remainder)) => {
                        let (_, source) = &**b;
                        (source.as_str(), remainder)
                    }
                    _ => ("", blocks.as_slice()),
                };
                charge(&mut self.budget, source.len())?;
                let mut outputs = Vec::new();
                for block in body {
                    if let Some(output) = self.output(block)? {
                        outputs.push(output);
                    }
                }
                Cell::Code {
                    execution_count: count(attr),
                    metadata: finish_map(self.attrs(attr, true)?),
                    outputs,
                    source: lines(source),
                    id: self.id(&attr.id),
                }
            }
            Some("raw") => {
                let [Block::RawBlock(b)] = blocks.as_slice() else {
                    return Ok(None);
                };
                let (format, source) = &**b;
                charge(&mut self.budget, source.len())?;
                let mut metadata = Map::new();
                if format.0 != FormatId::Ipynb {
                    metadata.push((
                        "raw_mimetype".into(),
                        Json::String(mime_for_format(&format.0).unwrap_or(&format.0).into()),
                    ));
                }
                Cell::Raw {
                    metadata,
                    source: lines(source),
                    id: self.id(&attr.id),
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(cell))
    }

    fn attrs(&mut self, attr: &Attr, skip_count: bool) -> Result<Map> {
        let mut out = Vec::with_capacity(attr.attributes.len());
        for (key, value) in &attr.attributes {
            if skip_count && key == "execution_count" {
                continue;
            }
            charge(&mut self.budget, key.len())?;
            out.push((key.to_string(), self.attr_value(value)?));
        }
        Ok(out)
    }

    fn parse_json(&mut self, source: &str) -> Result<Option<Json>> {
        let Ok(tape) = parse_value(source, self.context.limits.max_nesting_depth) else {
            return Ok(None);
        };
        let encoded = encode(tape.root(), NumberFormat::Pretty, &mut self.budget)?;
        Ok(Some(Json::Raw(encoded)))
    }

    fn attr_value(&mut self, value: &str) -> Result<Json> {
        if let Some(json) = self.parse_json(value)? {
            Ok(json)
        } else {
            charge(&mut self.budget, value.len())?;
            Ok(Json::String(value.into()))
        }
    }

    fn markdown(&mut self, attr: &Attr, blocks: &[Block]) -> Result<Cell> {
        let mut doc = Pandoc {
            meta: Meta::default(),
            blocks: blocks.to_vec(),
        };
        let mut attachments: Vec<(String, Map)> = Vec::new();
        let mut status = Ok(());
        let native = self.context.compat_mode().is_native();
        walk_inlines_mut(&mut doc, |inline| {
            if let Inline::Image(b) = inline
                && status.is_ok()
                && !b.2.url.split_once(':').is_some_and(|(scheme, _)| {
                    weavon_core::shared::is_uri_scheme(scheme)
                        && !(native
                            && (scheme.eq_ignore_ascii_case("http")
                                || scheme.eq_ignore_ascii_case("https")))
                })
            {
                let (_, _, target) = &mut **b;
                if !attachments.iter().any(|(k, _)| k == target.url.as_str()) {
                    status = self.image(&target.url).map(|(mime, data)| {
                        attachments.push((target.url.to_string(), vec![(mime, data)]));
                    });
                }
                target.url.insert_str(0, "attachment:");
            }
        });
        status?;
        attachments.sort_cold_by(|a, b| a.0.cmp(&b.0));
        let writer = weavon_markdown_writer::writer("markdown").ok_or_else(budget_error)?;
        let mut options = self.options.clone();
        options.template = None;
        let output = writer.write(&doc, &options, self.context)?;
        let bytes = output.into_bytes();
        charge(&mut self.budget, bytes.len())?;
        let source = String::from_utf8(bytes).map_err(|_| budget_error())?;
        Ok(Cell::Markdown {
            metadata: finish_map(self.attrs(attr, false)?),
            source: lines(source.trim_end_matches(is_haskell_space)),
            attachments,
            id: self.id(&attr.id),
        })
    }

    fn output(&mut self, block: &Block) -> Result<Option<CellOutput>> {
        let Block::Div(b) = block else {
            return Ok(None);
        };
        let (attr, blocks) = &**b;
        if !attr.has_class("output") {
            return Ok(None);
        }
        if attr.has_class("stream") || attr.has_class("error") {
            let Some(code) = blocks.iter().find_map(|block| match block {
                Block::CodeBlock(b) => {
                    let (_, code) = &**b;
                    Some(code)
                }
                _ => None,
            }) else {
                return Ok(None);
            };
            charge(&mut self.budget, code.len())?;
            if attr.has_class("stream") {
                let Some(name) = attr
                    .classes
                    .iter()
                    .find(|class| !matches!(class.as_str(), "output" | "stream"))
                else {
                    return Ok(None);
                };
                return Ok(Some(CellOutput::Stream {
                    name: name.to_string(),
                    text: lines(code),
                }));
            }
            return Ok(Some(CellOutput::Error {
                ename: attr.get("ename").unwrap_or_default().into(),
                evalue: attr.get("evalue").unwrap_or_default().into(),
                traceback: lines(code),
            }));
        }
        let execute = attr.has_class("execute_result");
        if !execute && !attr.has_class("display_data") {
            return Ok(None);
        }
        let mut metadata = self.attrs(attr, execute)?;
        let mut data = Map::new();
        for block in blocks {
            match block {
                Block::CodeBlock(b) if b.0.has_class("json") => {
                    let (_, source) = &**b;
                    if let Some(json) = self.parse_json(source)? {
                        data.push(("application/json".into(), json));
                    }
                }
                Block::CodeBlock(b) => {
                    let (_, source) = &**b;
                    charge(&mut self.budget, source.len())?;
                    data.push(("text/plain".into(), json_lines(source)));
                }
                Block::RawBlock(b) => {
                    let (format, source) = &**b;
                    if let Some(mime) = mime_for_format(&format.0) {
                        charge(&mut self.budget, source.len())?;
                        data.push((mime.into(), json_lines(source)));
                    }
                }
                Block::Para(inlines) | Block::Plain(inlines) => {
                    if let [Inline::Image(b)] = inlines.as_slice() {
                        let (attr, _, target) = &**b;
                        let (mime, value) = self.image(&target.url)?;
                        data.push((mime, value));
                        metadata.extend(self.attrs(attr, false)?);
                    }
                }
                _ => {}
            }
        }
        let metadata = finish_map(metadata);
        let data = finish_map(data);
        Ok(Some(if execute {
            CellOutput::ExecuteResult {
                execution_count: if self.context.compat_mode().is_native()
                    && attr.get("execution_count") == Some("null")
                {
                    None
                } else {
                    Some(count(attr).unwrap_or_default())
                },
                metadata,
                data,
            }
        } else {
            CellOutput::DisplayData { metadata, data }
        }))
    }

    fn image(&mut self, url: &str) -> Result<(String, Json)> {
        let limit = self
            .context
            .limits
            .max_resource_size
            .min(self.budget as u64);
        let (mime, contents) = if let Some(media) = self.context.media.get(url) {
            if media.contents.len() as u64 > limit {
                return Err(budget_error());
            }
            (media.mime_type.to_string(), media.contents.clone())
        } else if let Some(media) = decode_data_uri(url, limit) {
            media
        } else if url.starts_with("http://") || url.starts_with("https://") {
            let (bytes, mime) = self.context.host().fetch_url(url, &[])?;
            (
                mime.map(|m| m.into_string())
                    .unwrap_or_else(|| guess_mime(url).into()),
                bytes,
            )
        } else {
            let mode = self.context.compat_mode();
            let resource = weavon_core::local_resource(url, mode);
            let path = match &resource {
                weavon_core::LocalResource::Path(name)
                | weavon_core::LocalResource::FileUri { path: name, .. } => name.as_str(),
                weavon_core::LocalResource::InvalidFileUri => {
                    return Err(Error::ResourceNotFound(url.into_text()));
                }
                weavon_core::LocalResource::InvalidScheme => {
                    return Err(Error::Http {
                        url: url.into_text(),
                        message: weavon_core::invalid_scheme_message(url).into_text(),
                    });
                }
            };
            let max_bytes = usize::try_from(limit).unwrap_or(usize::MAX);
            let mut contents = None;
            if path.starts_with('/')
                || Path::new(path).is_absolute()
                || self.context.state.resource_path.is_empty()
            {
                if let Ok(bytes) = self.context.read_file_limited(path, max_bytes) {
                    contents = Some(bytes);
                }
            } else {
                for folder in self.context.state.resource_path.clone() {
                    let candidate = if folder == "." || folder.is_empty() {
                        path.to_owned()
                    } else {
                        Path::new(folder.as_str())
                            .join(path)
                            .to_string_lossy()
                            .into_owned()
                    };
                    if let Ok(bytes) = self.context.read_file_limited(&candidate, max_bytes) {
                        contents = Some(bytes);
                        break;
                    }
                }
            }
            let contents = contents.ok_or_else(|| Error::ResourceNotFound(path.into_text()))?;
            (guess_mime(resource.mime_source(url, mode)).into(), contents)
        };
        if contents.len() as u64 > limit {
            return Err(budget_error());
        }
        charge(
            &mut self.budget,
            contents.len().div_ceil(3).saturating_mul(4),
        )?;
        let encoded = base64_encode(&contents);
        let mut payload = String::new();
        for chunk in encoded.as_bytes().chunks(76) {
            payload.push_str(&String::from_utf8_lossy(chunk));
            payload.push('\n');
        }
        Ok((mime, Json::String(payload)))
    }
}

fn guess_mime(path: &str) -> &str {
    mime_from_extension(path).unwrap_or("application/octet-stream")
}

fn count(attr: &Attr) -> Option<i64> {
    attr.get("execution_count").and_then(|s| s.parse().ok())
}

fn mime_for_format(format: &str) -> Option<&'static str> {
    match FormatId::from_name(format) {
        Some(FormatId::Html) => Some("text/html"),
        Some(FormatId::Markdown) => Some("text/markdown"),
        Some(FormatId::Latex) => Some("text/latex"),
        _ => None,
    }
}

fn lines(source: &str) -> Vec<String> {
    source.split_inclusive('\n').map(str::to_owned).collect()
}

fn json_lines(source: &str) -> Json {
    Json::Array(
        source
            .split_inclusive('\n')
            .map(|line| Json::String(line.into()))
            .collect(),
    )
}

fn meta_json(value: &MetaValue, depth: usize, max_depth: usize) -> Result<Json> {
    if depth > max_depth {
        return Err(depth_error());
    }
    Ok(match value {
        MetaValue::MetaMap(map) => {
            let mut fields = Vec::with_capacity(map.len());
            for (key, value) in map {
                fields.push((key.to_string(), meta_json(value, depth + 1, max_depth)?));
            }
            Json::Object(fields)
        }
        MetaValue::MetaList(values) => {
            let mut out = Vec::with_capacity(values.len());
            for value in values {
                out.push(meta_json(value, depth + 1, max_depth)?);
            }
            Json::Array(out)
        }
        MetaValue::MetaBool(value) => Json::Bool(*value),
        _ => Json::String(stringify_meta(value).into_string()),
    })
}

fn depth_error() -> Error {
    Error::App("Notebook exceeds the nesting limit".into_text())
}

fn check_depth(doc: &Pandoc, limit: usize) -> Result<()> {
    weavon_core::shared::chunks::inspect_tree(
        &doc.blocks,
        doc.meta.get("jupyter").into_iter(),
        limit.saturating_add(1),
        |_| {},
    )
    .map_err(|_| depth_error())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notebook_writer_sorts_keys_and_keeps_the_last_value() {
        let fields = finish_map(vec![
            ("z".into(), Json::Bool(false)),
            ("a".into(), Json::Bool(true)),
            ("z".into(), Json::Bool(true)),
        ]);
        assert!(matches!(
            fields.as_slice(),
            [(a, Json::Bool(true)), (z, Json::Bool(true))] if a == "a" && z == "z"
        ));
    }

    #[test]
    fn native_mode_attaches_http_images_while_compat_keeps_http_urls() {
        use weavon_ast::Target;
        use weavon_core::{CompatMode, Host, WriterOptions};

        struct FakeHttpHost {
            fetches: usize,
        }

        impl Host for FakeHttpHost {
            fn fetch_url(
                &mut self,
                url: &str,
                _headers: &[(Text, Text)],
            ) -> weavon_core::Result<(Vec<u8>, Option<Text>)> {
                self.fetches += 1;
                assert_eq!(url, "http://example.test/image.png");
                Ok((b"\x89PNG\r\n\x1a\n".to_vec(), Some("image/png".into())))
            }

            fn read_file(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    path.to_owned(),
                ))
            }
        }

        let url = "http://example.test/image.png";
        let doc = Pandoc {
            meta: Meta::default(),
            blocks: vec![Block::Para(vec![Inline::image(
                Attr::default(),
                vec![Inline::Str("ALT".into())],
                Target::new(url, ""),
            )])],
        };
        let options = WriterOptions::default();

        let mut compat_ctx = Context::new(Box::new(FakeHttpHost { fetches: 0 }));
        compat_ctx.set_compat_mode(CompatMode::Pandoc3_14);
        let compat_out = write(&doc, &options, &mut compat_ctx).expect("compat ipynb");
        assert!(compat_out.contains(url), "{compat_out}");
        assert!(!compat_out.contains("attachment:"), "{compat_out}");
        assert!(!compat_out.contains("\"attachments\""), "{compat_out}");

        let mut native_ctx = Context::new(Box::new(FakeHttpHost { fetches: 0 }));
        native_ctx.set_compat_mode(CompatMode::Native);
        let native_out = write(&doc, &options, &mut native_ctx).expect("native ipynb");
        assert!(
            native_out.contains("attachment:http://example.test/image.png"),
            "{native_out}"
        );
        assert!(native_out.contains("\"attachments\""), "{native_out}");
        assert!(native_out.contains("\"image/png\""), "{native_out}");
    }
}
