use std::{
    collections::{BTreeMap, HashMap, btree_map, hash_map},
    path::Path,
};

use weavon_archive::media::{
    base64_encode, decode_data_uri, decode_percent_bytes, mime_from_extension,
};
use weavon_ast::{
    Attr, Block, Inline, Meta, MetaValue, Pandoc, Text,
    json::{parse_value, write_escaped_str},
    walk::walk_inlines_mut,
};
use weavon_core::{
    Context, Error, Result, WriterOptions,
    shared::{is_haskell_space, stringify_meta},
};

use crate::schema::{NumberFormat, budget_error, charge, encode};

type Map = BTreeMap<String, Json>;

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
        attachments: BTreeMap<String, Map>,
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
        execution_count: i64,
        metadata: Map,
        data: Map,
    },
    DisplayData {
        metadata: Map,
        data: Map,
    },
}

pub(crate) fn write(doc: &Pandoc, options: &WriterOptions, context: &mut Context) -> Result<Text> {
    let limit = usize::try_from(
        context
            .limits
            .max_input_size
            .min(context.limits.max_archive_size),
    )
    .unwrap_or(usize::MAX);
    check_depth(doc, context.limits.max_nesting_depth)?;
    let mut writer = NotebookWriter {
        context,
        options,
        budget: limit,
        emitted_ids: doc
            .blocks
            .iter()
            .filter_map(|block| {
                if let Block::Div(b) = block
                    && cell_kind(block).is_some()
                    && valid_id(&b.0.id)
                {
                    return Some((b.0.id.to_string(), false));
                }
                None
            })
            .collect(),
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
    let metadata = match doc.meta.get("jupyter") {
        Some(MetaValue::MetaMap(map)) => map
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "nbformat" | "nbformat_minor"))
            .map(|(key, value)| {
                Ok((
                    key.to_string(),
                    meta_json(value, 0, writer.context.limits.max_nesting_depth)?,
                ))
            })
            .collect::<Result<_>>()?,
        _ => Map::new(),
    };
    let notebook = Notebook {
        cells,
        nbformat: 4,
        nbformat_minor: 5,
        metadata,
    };
    let mut output = BoundedWriter {
        limit: limit.saturating_sub(1),
        out: String::new(),
        depth: 0,
    };
    output.write_notebook(&notebook)?;
    output.out.push('\n');
    Ok(output.out.into())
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

    fn write_object(
        &mut self,
        body: impl FnOnce(&mut Self, &mut bool) -> Result<()>,
    ) -> Result<()> {
        self.push('{')?;
        self.depth += 1;
        let mut first = true;
        body(self, &mut first)?;
        self.depth -= 1;
        if !first {
            self.newline_indent(self.depth)?;
        }
        self.push('}')
    }

    fn write_array(&mut self, body: impl FnOnce(&mut Self, &mut bool) -> Result<()>) -> Result<()> {
        self.push('[')?;
        self.depth += 1;
        let mut first = true;
        body(self, &mut first)?;
        self.depth -= 1;
        if !first {
            self.newline_indent(self.depth)?;
        }
        self.push(']')
    }

    fn write_string_array(&mut self, items: &[String]) -> Result<()> {
        self.write_array(|w, first| {
            for item in items {
                if !*first {
                    w.push(',')?;
                }
                *first = false;
                w.newline_indent(w.depth)?;
                w.write_string(item)?;
            }
            Ok(())
        })
    }

    fn write_notebook(&mut self, notebook: &Notebook) -> Result<()> {
        self.write_object(|w, first| {
            w.begin_field(first, "cells")?;
            w.write_array(|w, first| {
                for cell in &notebook.cells {
                    if !*first {
                        w.push(',')?;
                    }
                    *first = false;
                    w.newline_indent(w.depth)?;
                    w.write_cell(cell)?;
                }
                Ok(())
            })?;
            w.begin_field(first, "nbformat")?;
            w.write_i64(i64::from(notebook.nbformat))?;
            w.begin_field(first, "nbformat_minor")?;
            w.write_i64(i64::from(notebook.nbformat_minor))?;
            w.begin_field(first, "metadata")?;
            w.write_map(&notebook.metadata)
        })
    }

    fn write_cell(&mut self, cell: &Cell) -> Result<()> {
        self.write_object(|w, first| match cell {
            Cell::Markdown {
                metadata,
                source,
                attachments,
                id,
            } => {
                w.begin_field(first, "cell_type")?;
                w.write_string("markdown")?;
                w.begin_field(first, "metadata")?;
                w.write_map(metadata)?;
                w.begin_field(first, "source")?;
                w.write_string_array(source)?;
                if !attachments.is_empty() {
                    w.begin_field(first, "attachments")?;
                    w.write_object(|w, first| {
                        for (name, bundle) in attachments {
                            w.begin_field(first, name)?;
                            w.write_map(bundle)?;
                        }
                        Ok(())
                    })?;
                }
                w.begin_field(first, "id")?;
                w.write_string(id)
            }
            Cell::Code {
                execution_count,
                metadata,
                outputs,
                source,
                id,
            } => {
                w.begin_field(first, "cell_type")?;
                w.write_string("code")?;
                w.begin_field(first, "execution_count")?;
                match execution_count {
                    Some(n) => w.write_i64(*n)?,
                    None => w.push_str("null")?,
                }
                w.begin_field(first, "metadata")?;
                w.write_map(metadata)?;
                w.begin_field(first, "outputs")?;
                w.write_array(|w, first| {
                    for output in outputs {
                        if !*first {
                            w.push(',')?;
                        }
                        *first = false;
                        w.newline_indent(w.depth)?;
                        w.write_output(output)?;
                    }
                    Ok(())
                })?;
                w.begin_field(first, "source")?;
                w.write_string_array(source)?;
                w.begin_field(first, "id")?;
                w.write_string(id)
            }
            Cell::Raw {
                metadata,
                source,
                id,
            } => {
                w.begin_field(first, "cell_type")?;
                w.write_string("raw")?;
                w.begin_field(first, "metadata")?;
                w.write_map(metadata)?;
                w.begin_field(first, "source")?;
                w.write_string_array(source)?;
                w.begin_field(first, "id")?;
                w.write_string(id)
            }
        })
    }

    fn write_output(&mut self, output: &CellOutput) -> Result<()> {
        self.write_object(|w, first| match output {
            CellOutput::Stream { name, text } => {
                w.begin_field(first, "output_type")?;
                w.write_string("stream")?;
                w.begin_field(first, "name")?;
                w.write_string(name)?;
                w.begin_field(first, "text")?;
                w.write_string_array(text)
            }
            CellOutput::Error {
                ename,
                evalue,
                traceback,
            } => {
                w.begin_field(first, "output_type")?;
                w.write_string("error")?;
                w.begin_field(first, "ename")?;
                w.write_string(ename)?;
                w.begin_field(first, "evalue")?;
                w.write_string(evalue)?;
                w.begin_field(first, "traceback")?;
                w.write_string_array(traceback)
            }
            CellOutput::ExecuteResult {
                execution_count,
                metadata,
                data,
            } => {
                w.begin_field(first, "output_type")?;
                w.write_string("execute_result")?;
                w.begin_field(first, "execution_count")?;
                w.write_i64(*execution_count)?;
                w.begin_field(first, "metadata")?;
                w.write_map(metadata)?;
                w.begin_field(first, "data")?;
                w.write_map(data)
            }
            CellOutput::DisplayData { metadata, data } => {
                w.begin_field(first, "output_type")?;
                w.write_string("display_data")?;
                w.begin_field(first, "metadata")?;
                w.write_map(metadata)?;
                w.begin_field(first, "data")?;
                w.write_map(data)
            }
        })
    }

    fn write_map(&mut self, map: &Map) -> Result<()> {
        enum Frame<'a> {
            Object {
                iter: btree_map::Iter<'a, String, Json>,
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
            self.push_str(&json[start..end])?;
            if newline {
                self.newline_indent(depth)?;
            } else {
                self.push(' ')?;
            }
            start = end;
        }
        self.push_str(&json[start..])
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
    // Reserve explicit IDs before generating any. Each value tracks whether the ID was written.
    emitted_ids: HashMap<String, bool>,
    next_id: u64,
}

impl NotebookWriter<'_> {
    fn id(&mut self, id: &str) -> String {
        if let Some(emitted) = self.emitted_ids.get_mut(id)
            && (!*emitted || !self.options.native_features)
        {
            *emitted = true;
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
            if let hash_map::Entry::Vacant(entry) = self.emitted_ids.entry(id.clone()) {
                entry.insert(true);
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
                    metadata: self.attrs(attr, true)?,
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
                if format.0 != "ipynb" {
                    metadata.insert(
                        "raw_mimetype".into(),
                        Json::String(mime_for_format(&format.0).unwrap_or(&format.0).into()),
                    );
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
        attr.attributes
            .iter()
            .filter(|(key, _)| !skip_count || key != "execution_count")
            .map(|(key, value)| {
                charge(&mut self.budget, key.len())?;
                Ok((key.to_string(), self.attr_value(value)?))
            })
            .collect()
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
        let mut attachments = BTreeMap::new();
        let mut status = Ok(());
        walk_inlines_mut(&mut doc, |inline| {
            if let Inline::Image(b) = inline
                && status.is_ok()
                && !b.2.url.starts_with("data:")
            {
                let (_, _, target) = &mut **b;
                if !attachments.contains_key(target.url.as_str()) {
                    status = self.image(&target.url).map(|(mime, data)| {
                        attachments.insert(target.url.to_string(), [(mime, data)].into());
                    });
                }
                target.url.insert_str(0, "attachment:");
            }
        });
        status?;
        let writer = weavon_markdown_writer::writer("markdown").ok_or_else(budget_error)?;
        let mut options = self.options.clone();
        options.template = None;
        let output = writer.write(&doc, &options, self.context)?;
        let bytes = output.into_bytes();
        charge(&mut self.budget, bytes.len())?;
        let source = String::from_utf8(bytes).map_err(|_| budget_error())?;
        Ok(Cell::Markdown {
            metadata: self.attrs(attr, false)?,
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
                        data.insert("application/json".into(), json);
                    }
                }
                Block::CodeBlock(b) => {
                    let (_, source) = &**b;
                    charge(&mut self.budget, source.len())?;
                    data.insert("text/plain".into(), json_lines(source));
                }
                Block::RawBlock(b) => {
                    let (format, source) = &**b;
                    if let Some(mime) = mime_for_format(&format.0) {
                        charge(&mut self.budget, source.len())?;
                        data.insert(mime.into(), json_lines(source));
                    }
                }
                Block::Para(inlines) | Block::Plain(inlines) => {
                    if let [Inline::Image(b)] = inlines.as_slice() {
                        let (attr, _, target) = &**b;
                        let (mime, value) = self.image(&target.url)?;
                        data.insert(mime, value);
                        metadata.extend(self.attrs(attr, false)?);
                    }
                }
                _ => {}
            }
        }
        Ok(Some(if execute {
            CellOutput::ExecuteResult {
                execution_count: count(attr).unwrap_or_default(),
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
            let path = decode_percent_bytes(url, url.len()).and_then(|b| String::from_utf8(b).ok());
            let path = path.as_deref().unwrap_or(url);
            let mut contents = None;
            for folder in self.context.state.resource_path.clone() {
                let candidate = Path::new(folder.as_str()).join(path);
                if let Ok(bytes) = self.context.read_file_limited(
                    &candidate.to_string_lossy(),
                    usize::try_from(limit).unwrap_or(usize::MAX),
                ) {
                    contents = Some(bytes);
                    break;
                }
            }
            let contents = contents.ok_or_else(|| Error::ResourceNotFound(url.into()))?;
            (guess_mime(path).into(), contents)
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
    match format {
        "html" => Some("text/html"),
        "markdown" => Some("text/markdown"),
        "latex" => Some("text/latex"),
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
        MetaValue::MetaMap(map) => Json::Object(
            map.iter()
                .map(|(key, value)| Ok((key.to_string(), meta_json(value, depth + 1, max_depth)?)))
                .collect::<Result<_>>()?,
        ),
        MetaValue::MetaList(values) => Json::Array(
            values
                .iter()
                .map(|value| meta_json(value, depth + 1, max_depth))
                .collect::<Result<_>>()?,
        ),
        MetaValue::MetaBool(value) => Json::Bool(*value),
        _ => Json::String(stringify_meta(value).into_string()),
    })
}

fn depth_error() -> Error {
    Error::App("Notebook exceeds the nesting limit".into())
}

fn check_depth(doc: &Pandoc, limit: usize) -> Result<()> {
    enum Nodes<'a> {
        Blocks(&'a [Block]),
        Inlines(&'a [Inline]),
        Meta(&'a MetaValue),
    }
    use Nodes::{Blocks, Inlines, Meta};
    let mut pending = vec![(0, Blocks(&doc.blocks))];
    if let Some(meta) = doc.meta.get("jupyter") {
        pending.push((0, Meta(meta)));
    }
    while let Some((depth, nodes)) = pending.pop() {
        if depth > limit {
            return Err(depth_error());
        }
        let mut push = |node| pending.push((depth + 1, node));
        match nodes {
            Blocks(blocks) => {
                for block in blocks {
                    match block {
                        Block::Plain(nodes) | Block::Para(nodes) => push(Inlines(nodes)),
                        Block::Header(b) => {
                            let (_, _, nodes) = &**b;
                            push(Inlines(nodes))
                        }
                        Block::BlockQuote(blocks) => push(Blocks(blocks)),
                        Block::Div(b) => {
                            let (_, blocks) = &**b;
                            push(Blocks(blocks))
                        }
                        Block::LineBlock(lines) => {
                            lines.iter().for_each(|line| push(Inlines(line)))
                        }
                        Block::BulletList(items) => {
                            items.iter().for_each(|item| push(Blocks(item)))
                        }
                        Block::OrderedList(b) => {
                            let (_, items) = &**b;
                            items.iter().for_each(|item| push(Blocks(item)))
                        }
                        Block::DefinitionList(items) => {
                            for (term, defs) in items {
                                push(Inlines(term));
                                defs.iter().for_each(|def| push(Blocks(def)));
                            }
                        }
                        Block::Table(table) => {
                            push(Blocks(&table.caption.long));
                            if let Some(short) = &table.caption.short {
                                push(Inlines(short));
                            }
                            let rows = table.head.rows.iter().chain(&table.foot.rows).chain(
                                table
                                    .bodies
                                    .iter()
                                    .flat_map(|body| body.head.iter().chain(&body.body)),
                            );
                            for cell in rows.flat_map(|row| &row.cells) {
                                push(Blocks(&cell.content));
                            }
                        }
                        Block::Figure(b) => {
                            let (_, caption, body) = &**b;
                            push(Blocks(body));
                            push(Blocks(&caption.long));
                            if let Some(short) = &caption.short {
                                push(Inlines(short));
                            }
                        }
                        _ => {}
                    }
                }
            }
            Inlines(inlines) => {
                for inline in inlines {
                    match inline {
                        Inline::Emph(nodes)
                        | Inline::Underline(nodes)
                        | Inline::Strong(nodes)
                        | Inline::Strikeout(nodes)
                        | Inline::Superscript(nodes)
                        | Inline::Subscript(nodes)
                        | Inline::SmallCaps(nodes)
                        | Inline::Quoted(_, nodes) => push(Inlines(nodes)),
                        Inline::Link(b) | Inline::Image(b) => {
                            let (_, nodes, _) = &**b;
                            push(Inlines(nodes))
                        }
                        Inline::Span(b) => {
                            let (_, nodes) = &**b;
                            push(Inlines(nodes))
                        }
                        Inline::Cite(b) => {
                            let (citations, nodes) = &**b;
                            push(Inlines(nodes));
                            for citation in citations {
                                push(Inlines(&citation.prefix));
                                push(Inlines(&citation.suffix));
                            }
                        }
                        Inline::Note(blocks) => push(Blocks(blocks)),
                        _ => {}
                    }
                }
            }
            Meta(value) => match value {
                MetaValue::MetaBlocks(blocks) => push(Blocks(blocks)),
                MetaValue::MetaInlines(inlines) => push(Inlines(inlines)),
                MetaValue::MetaMap(values) => values.values().for_each(|value| push(Meta(value))),
                MetaValue::MetaList(values) => values.iter().for_each(|value| push(Meta(value))),
                _ => {}
            },
        }
    }
    Ok(())
}
