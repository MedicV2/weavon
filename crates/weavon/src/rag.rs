//! Document preparation for language models and retrieval (ADR 34 item 6).
//!
//! - [`clean_ast_for_llm`] removes the markup that a language model does not
//!   need: raw HTML, wrapper divs and spans, and attributes.
//! - [`chunk_document`] splits a document into chunks for retrieval. Each
//!   chunk has its heading breadcrumbs and a token estimate.
//! - [`chunks_to_jsonl`] writes the chunks as JSON Lines.
//! - [`render_llms_txt`] writes `llms.txt` and `llms-full.txt` for a site.

use std::collections::BTreeMap;

use weavon_ast::callout::Callout;
use weavon_ast::{Attr, Block, Inline, Meta, Pandoc, Table, Target};
use weavon_core::{
    CompatMode, Context, Error, ProgressEvent, Result, Stage, Writer, WriterOptions,
};

use crate::formats;
use crate::util::{child_block_lists_mut, has_scheme, meta_text, normalize_path, stringify};

/// The span classes of tracked changes, which the cleaner keeps.
const TRACKED_CHANGE_CLASSES: &[&str] = &[
    "insertion",
    "deletion",
    "paragraph-insertion",
    "paragraph-deletion",
    "comment-start",
    "comment-end",
];

/// Removes markup that a language model does not need.
///
/// The function removes raw blocks and raw inlines, unwraps each div that is
/// not a canonical callout and each span that is not a tracked change,
/// clears the attributes of headings, code, links, images, figures and
/// tables (a code block keeps its language class), replaces a link around an
/// image to the same URL with the image, and resolves relative link and
/// image targets against `base_url`.
pub fn clean_ast_for_llm(doc: &mut Pandoc, base_url: Option<&str>) {
    let mut blocks = std::mem::take(&mut doc.blocks);
    clean_blocks(&mut blocks, base_url);
    doc.blocks = blocks;
}

/// Resolves the relative link and image targets of a document against
/// `base_url`, and changes nothing else.
pub fn resolve_relative_urls(doc: &mut Pandoc, base_url: &str) {
    weavon_ast::walk::walk_inlines_mut(doc, |inline| {
        if let Inline::Link(b) | Inline::Image(b) = inline {
            b.2.url = resolve_url(base_url, &b.2.url).into();
        }
    });
}

fn clean_blocks(blocks: &mut Vec<Block>, base_url: Option<&str>) {
    let mut out = Vec::with_capacity(blocks.len());
    for mut block in std::mem::take(blocks) {
        for list in child_block_lists_mut(&mut block) {
            clean_blocks(list, base_url);
        }
        match block {
            Block::RawBlock(_) => {}
            Block::Div(b) => {
                let (attr, children) = *b;
                match Callout::try_from_block(Block::div(attr, children)) {
                    Ok(mut callout) => {
                        callout.id.clear();
                        callout.extra_classes.clear();
                        callout.extra_attrs.clear();
                        out.push(callout.into_block());
                    }
                    Err(Block::Div(b)) => {
                        let (_, children) = *b;
                        out.extend(children);
                    }
                    Err(other) => out.push(other),
                }
            }
            mut other => {
                clean_block(&mut other, base_url);
                if !is_empty_block(&other) {
                    out.push(other);
                }
            }
        }
    }
    *blocks = out;
}

fn is_empty_block(block: &Block) -> bool {
    match block {
        Block::Plain(inlines) | Block::Para(inlines) => inlines
            .iter()
            .all(|inline| matches!(inline, Inline::Space | Inline::SoftBreak)),
        _ => false,
    }
}

fn clean_block(block: &mut Block, base_url: Option<&str>) {
    match block {
        Block::Plain(inlines) | Block::Para(inlines) => clean_inlines(inlines, base_url),
        Block::Header(b) => {
            let (_, attr, inlines) = &mut **b;
            *attr = Attr::default();
            clean_inlines(inlines, base_url);
        }
        Block::LineBlock(lines) => {
            for line in lines {
                clean_inlines(line, base_url);
            }
        }
        Block::CodeBlock(b) => {
            let (attr, _) = &mut **b;
            let language = attr
                .classes
                .iter()
                .find(|class| class.as_str() != "sourceCode" && !class.is_empty())
                .cloned();
            *attr = Attr::new("", language.into_iter().collect(), vec![]);
        }
        Block::DefinitionList(items) => {
            for (term, _) in items {
                clean_inlines(term, base_url);
            }
        }
        Block::Figure(b) => {
            let (attr, caption, _) = &mut **b;
            *attr = Attr::default();
            if let Some(short) = &mut caption.short {
                clean_inlines(short, base_url);
            }
        }
        Block::Table(table) => clean_table(table, base_url),
        Block::BlockQuote(_)
        | Block::OrderedList(_)
        | Block::BulletList(_)
        | Block::RawBlock(_)
        | Block::HorizontalRule
        | Block::Div(_) => {}
    }
}

fn clean_table(table: &mut Table, base_url: Option<&str>) {
    table.attr = Attr::default();
    table.head.attr = Attr::default();
    table.foot.attr = Attr::default();
    if let Some(short) = &mut table.caption.short {
        clean_inlines(short, base_url);
    }
    let rows = table
        .head
        .rows
        .iter_mut()
        .chain(table.bodies.iter_mut().flat_map(|body| {
            body.attr = Attr::default();
            body.head.iter_mut().chain(body.body.iter_mut())
        }))
        .chain(table.foot.rows.iter_mut());
    for row in rows {
        row.attr = Attr::default();
        for cell in &mut row.cells {
            cell.attr = Attr::default();
        }
    }
}

fn clean_inlines(inlines: &mut Vec<Inline>, base_url: Option<&str>) {
    let mut out = Vec::with_capacity(inlines.len());
    for mut inline in std::mem::take(inlines) {
        match &mut inline {
            Inline::Emph(children)
            | Inline::Underline(children)
            | Inline::Strong(children)
            | Inline::Strikeout(children)
            | Inline::Superscript(children)
            | Inline::Subscript(children)
            | Inline::SmallCaps(children)
            | Inline::Quoted(_, children) => clean_inlines(children, base_url),
            Inline::Cite(b) => {
                let (_, children) = &mut **b;
                clean_inlines(children, base_url)
            }
            Inline::Span(b) => {
                let (_, children) = &mut **b;
                clean_inlines(children, base_url);
            }
            Inline::Link(b) | Inline::Image(b) => {
                let (_, children, _) = &mut **b;
                clean_inlines(children, base_url);
            }
            Inline::Note(blocks) => clean_blocks(blocks, base_url),
            _ => {}
        }
        match inline {
            Inline::RawInline(_) => {}
            Inline::Span(b) => {
                let (attr, children) = *b;
                if attr
                    .classes
                    .iter()
                    .any(|class| TRACKED_CHANGE_CLASSES.contains(&class.as_str()))
                {
                    out.push(Inline::span(attr, children));
                } else {
                    out.extend(children);
                }
            }
            Inline::Code(b) => {
                let (_, text) = *b;
                out.push(Inline::code(Attr::default(), text));
            }
            Inline::Image(b) => {
                let (_, alt, target) = *b;
                out.push(Inline::image(
                    Attr::default(),
                    alt,
                    resolve_target(target, base_url),
                ));
            }
            Inline::Link(b) => {
                let (_, children, target) = *b;
                let target = resolve_target(target, base_url);
                match children.as_slice() {
                    [Inline::Image(img)] if img.2.url == target.url => {
                        out.extend(children);
                    }
                    _ => out.push(Inline::link(Attr::default(), children, target)),
                }
            }
            other => out.push(other),
        }
    }
    *inlines = out;
}

fn resolve_target(mut target: Target, base_url: Option<&str>) -> Target {
    if let Some(base) = base_url {
        target.url = resolve_url(base, &target.url).into();
    }
    target
}

/// Resolves a URL reference against a base URL.
///
/// An empty reference, a fragment (`#x`) and a reference with a scheme
/// (`https:`, `mailto:`, `data:`) stay unchanged. `//host/x` takes the
/// scheme of the base, `/x` takes its origin, and `x` or `../x` take its
/// folder.
pub fn resolve_url(base: &str, reference: &str) -> String {
    if reference.is_empty() || reference.starts_with('#') || has_scheme(reference) {
        return reference.to_owned();
    }
    let base = base.split(['#', '?']).next().unwrap_or(base);
    // A drive prefix is a path here, even though RFC 3986 accepts a one-letter scheme.
    let drive_path =
        matches!(reference.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    if !drive_path
        && reference.trim() == reference
        && let Some(url) = weavon_core::resolve_redirect(base, reference)
    {
        return url;
    }
    let (scheme, rest) = match base.find("://") {
        Some(at) => (&base[..at + 3], &base[at + 3..]),
        None => ("", base),
    };
    let (authority, path) = if scheme.is_empty() {
        ("", rest)
    } else {
        match rest.find('/') {
            Some(at) => (&rest[..at], &rest[at..]),
            None => (rest, ""),
        }
    };
    if let Some(net) = reference.strip_prefix("//") {
        let scheme_name = scheme.trim_end_matches("//");
        return format!("{scheme_name}//{net}");
    }
    let (ref_path, suffix) = match reference.find(['?', '#']) {
        Some(at) => (&reference[..at], &reference[at..]),
        None => (reference, ""),
    };
    let joined = if ref_path.is_empty() {
        path.to_owned()
    } else if ref_path.starts_with('/') {
        ref_path.to_owned()
    } else {
        let dir = match path.rfind('/') {
            Some(at) => &path[..=at],
            None if scheme.is_empty() && !path.is_empty() => "",
            None => "/",
        };
        format!("{dir}{ref_path}")
    };
    let mut normalized = if joined.is_empty() {
        String::new()
    } else {
        let mut normalized = normalize_path(&joined);
        if (ref_path.ends_with('/') || ref_path.ends_with("/.") || ref_path.ends_with("/.."))
            && !normalized.ends_with('/')
        {
            normalized.push('/');
        }
        normalized
    };
    if !scheme.is_empty() && !normalized.starts_with('/') {
        normalized.insert(0, '/');
    }
    format!("{scheme}{authority}{normalized}{suffix}")
}

/// The settings of [`chunk_document`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkOptions {
    /// The largest token estimate of a chunk. The default is 512.
    pub max_tokens: usize,
    /// The tokens of text that a chunk repeats from the end of the previous
    /// chunk in the same section. The default is 64. Zero means no overlap.
    pub overlap_tokens: usize,
    /// Keeps each table in one chunk when it fits. The default is `true`.
    pub preserve_tables: bool,
    /// Keeps each code block in one chunk when it fits. The default is `true`.
    pub preserve_code_blocks: bool,
}

impl Default for ChunkOptions {
    fn default() -> Self {
        ChunkOptions {
            max_tokens: 512,
            overlap_tokens: 64,
            preserve_tables: true,
            preserve_code_blocks: true,
        }
    }
}

/// One chunk of a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocChunk {
    /// The position of the chunk, from 0.
    pub index: usize,
    /// The heading texts from the top level down to the section of the chunk.
    pub heading_path: Vec<String>,
    /// The text of the chunk as clean Markdown.
    pub markdown: String,
    /// The token estimate of `markdown` ([`estimate_tokens`]).
    pub token_estimate: usize,
    /// The number of characters of `markdown`.
    pub char_count: usize,
    /// The index of the first top-level block of the chunk.
    pub block_start: usize,
    /// The index after the last top-level block of the chunk.
    pub block_end: usize,
    /// The plain-text document metadata, for example `title` and `author`.
    pub metadata: BTreeMap<String, String>,
}

/// Returns a deterministic token estimate for a text.
///
/// The estimate is the mean of a count by characters (`(chars + 3) / 4`)
/// and a count by words (four tokens for each three words). An empty text
/// gives 0.
pub fn estimate_tokens(text: &str) -> usize {
    let chars = text.chars().count();
    if chars == 0 {
        return 0;
    }
    let words = text.split_whitespace().count();
    let by_chars = chars.div_ceil(4);
    let by_words = (words * 4).div_ceil(3);
    (by_chars + by_words).div_ceil(2).max(1)
}

/// One block for the chunker: its top-level index and its Markdown.
struct Piece {
    top: usize,
    markdown: String,
    tokens: usize,
    /// A paragraph-like block, which the overlap can cut.
    textual: bool,
}

/// Splits a document into chunks.
///
/// A heading starts a new chunk and sets the heading path. The chunker adds
/// blocks to a chunk up to `max_tokens`. It does not split a table or a
/// code block (with the `preserve_*` settings) unless the block alone is
/// larger than `max_tokens`. Then the table splits between rows and the code
/// block between lines. Other large blocks split between words. A non-callout
/// div is read as its content.
///
/// # Errors
///
/// The function fails when a writer fails, when the cancel token or the
/// deadline of `context` stops it, or when the chunks together pass
/// `context.limits.max_output_size` bytes. Each chunk holds a copy of the
/// metadata and the heading path, so the count includes them.
pub fn chunk_document(
    doc: &Pandoc,
    options: &ChunkOptions,
    context: &mut Context,
) -> Result<Vec<DocChunk>> {
    context.report_progress(&ProgressEvent::new(Stage::Chunk));
    let max_tokens = options.max_tokens.max(1);
    let metadata = plain_metadata(&doc.meta);
    let metadata_bytes = metadata
        .iter()
        .map(|(key, value)| key.len() + value.len())
        .sum();
    let mut flat = Vec::new();
    for (top, block) in doc.blocks.iter().enumerate() {
        flatten(top, block, &mut flat);
    }
    let mut builder = Builder {
        options: *options,
        max_tokens,
        metadata,
        chunks: Vec::new(),
        current: Vec::new(),
        current_tokens: 0,
        path: Vec::new(),
        chunk_path: Vec::new(),
        bytes: 0,
        limit: usize::try_from(context.limits.max_output_size).unwrap_or(usize::MAX),
        metadata_bytes,
    };
    for (top, block) in flat {
        context.check_deadline()?;
        if let Block::Header(b) = block {
            let (level, _, inlines) = &**b;
            builder.flush(false, context)?;
            let depth = usize::try_from((*level).clamp(1, 6)).unwrap_or(1);
            builder.path.truncate(depth - 1);
            builder.path.push(stringify(inlines).trim().to_owned());
        }
        for piece in pieces(top, block, options, max_tokens, context)? {
            builder.push(piece, context)?;
        }
    }
    builder.flush(false, context)?;
    Ok(builder.chunks)
}

/// Lists the blocks in reading order. A div that is not a callout gives its
/// content.
fn flatten<'a>(top: usize, block: &'a Block, out: &mut Vec<(usize, &'a Block)>) {
    match block {
        Block::Div(b) if Callout::from_block(block).is_none() => {
            let (_, children) = &**b;
            for child in children {
                flatten(top, child, out);
            }
        }
        _ => out.push((top, block)),
    }
}

/// Renders one block as clean Markdown.
fn render(blocks: Vec<Block>, context: &mut Context) -> Result<String> {
    let doc = Pandoc {
        meta: Meta::default(),
        blocks,
    };
    let Some(Writer::Text(writer)) = formats::writer_with_mode("llm-markdown", CompatMode::Native)
    else {
        return Err(Error::UnknownWriter("llm-markdown".into()));
    };
    let text = writer.write(&doc, &WriterOptions::default(), context)?;
    Ok(text.trim_end().to_owned())
}

/// Renders a block, and splits it when it is larger than `max_tokens`.
fn pieces(
    top: usize,
    block: &Block,
    options: &ChunkOptions,
    max_tokens: usize,
    context: &mut Context,
) -> Result<Vec<Piece>> {
    let markdown = render(vec![block.clone()], context)?;
    let tokens = estimate_tokens(&markdown);
    let textual = matches!(
        block,
        Block::Para(_) | Block::Plain(_) | Block::LineBlock(_) | Block::BlockQuote(_)
    );
    // A table or a code block that the settings do not keep whole splits
    // into small parts, which fill the room at the end of a chunk.
    let limit = match block {
        Block::Table(_) if !options.preserve_tables => (max_tokens / 4).max(1),
        Block::CodeBlock(_) if !options.preserve_code_blocks => (max_tokens / 4).max(1),
        _ => max_tokens,
    };
    if tokens <= limit {
        return Ok(vec![Piece {
            top,
            markdown,
            tokens,
            textual,
        }]);
    }
    let parts = match block {
        Block::CodeBlock(b) => {
            let (attr, code) = &**b;
            split_code(attr, code, limit, context)?
        }
        Block::Table(table) if !table.bodies.is_empty() => split_table(table, limit, context)?,
        _ => split_words(&markdown, limit),
    };
    Ok(parts
        .into_iter()
        .map(|markdown| Piece {
            top,
            tokens: estimate_tokens(&markdown),
            markdown,
            textual,
        })
        .collect())
}

fn split_code(
    attr: &Attr,
    code: &str,
    max_tokens: usize,
    context: &mut Context,
) -> Result<Vec<String>> {
    let mut parts = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    // The fence lines use some tokens of each part.
    let budget = max_tokens.saturating_sub(4).max(1);
    for line in code.lines() {
        let mut candidate = lines.join("\n");
        candidate.push('\n');
        candidate.push_str(line);
        if !lines.is_empty() && estimate_tokens(&candidate) > budget {
            parts.push(render(
                vec![Block::code_block(attr.clone(), lines.join("\n").into())],
                context,
            )?);
            lines.clear();
        }
        lines.push(line);
    }
    if !lines.is_empty() {
        parts.push(render(
            vec![Block::code_block(attr.clone(), lines.join("\n").into())],
            context,
        )?);
    }
    Ok(parts)
}

fn split_table(table: &Table, max_tokens: usize, context: &mut Context) -> Result<Vec<String>> {
    let rows: Vec<_> = table
        .bodies
        .iter()
        .flat_map(|body| body.body.iter())
        .collect();
    let mut parts = Vec::new();
    let mut group: Vec<weavon_ast::Row> = Vec::new();
    let render_group = |group: Vec<weavon_ast::Row>, context: &mut Context| {
        let mut part = table.clone();
        part.caption = weavon_ast::Caption::default();
        part.foot = weavon_ast::TableFoot::default();
        let mut body = table.bodies.first().cloned().unwrap_or_default();
        body.head.clear();
        body.body = group;
        part.bodies = vec![body];
        render(vec![Block::Table(Box::new(part))], context)
    };
    for row in rows {
        group.push(row.clone());
        if group.len() > 1 {
            let text = render_group(group.clone(), context)?;
            if estimate_tokens(&text) > max_tokens {
                let last = group.pop();
                parts.push(render_group(std::mem::take(&mut group), context)?);
                group.extend(last);
            }
        }
    }
    if !group.is_empty() {
        parts.push(render_group(group, context)?);
    }
    Ok(parts)
}

fn split_words(text: &str, max_tokens: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_owned()
        } else {
            format!("{current} {word}")
        };
        if !current.is_empty() && estimate_tokens(&candidate) > max_tokens {
            parts.push(std::mem::take(&mut current));
            current = word.to_owned();
        } else {
            current = candidate;
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

/// Returns the text of the metadata fields that are not maps.
fn plain_metadata(meta: &Meta) -> BTreeMap<String, String> {
    meta.0
        .iter()
        .filter_map(|(key, value)| Some((key.to_string(), meta_text(value)?)))
        .filter(|(_, value)| !value.is_empty())
        .collect()
}

struct Builder {
    options: ChunkOptions,
    max_tokens: usize,
    metadata: BTreeMap<String, String>,
    chunks: Vec<DocChunk>,
    current: Vec<Piece>,
    current_tokens: usize,
    /// The heading path at the current block.
    path: Vec<String>,
    /// The heading path of the open chunk.
    chunk_path: Vec<String>,
    /// The bytes of the closed chunks, with their metadata and heading paths.
    bytes: usize,
    /// The output limit of the context.
    limit: usize,
    /// The bytes of the metadata keys and values in each chunk.
    metadata_bytes: usize,
}

/// The bytes that each chunk adds for its numbers and JSON field names.
const CHUNK_OVERHEAD: usize = 128;

impl Builder {
    fn push(&mut self, piece: Piece, context: &Context) -> Result<()> {
        if !self.current.is_empty() && self.current_tokens + piece.tokens > self.max_tokens {
            self.flush(true, context)?;
            if self.current_tokens + piece.tokens > self.max_tokens {
                self.current.clear();
                self.current_tokens = 0;
            }
        }
        if self.current.is_empty() {
            self.chunk_path = self.path.clone();
        }
        self.current_tokens += piece.tokens;
        self.current.push(piece);
        Ok(())
    }

    /// Closes the open chunk. With `overlap`, the next chunk starts with the
    /// end of the closed chunk. Fails when the chunks pass the output limit
    /// or when the context stops the conversion.
    fn flush(&mut self, overlap: bool, context: &Context) -> Result<()> {
        if self.current.is_empty() {
            return Ok(());
        }
        context.check_deadline()?;
        let pieces = std::mem::take(&mut self.current);
        self.current_tokens = 0;
        let markdown = pieces
            .iter()
            .map(|piece| piece.markdown.as_str())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let path_bytes: usize = self.chunk_path.iter().map(String::len).sum();
        self.bytes = self
            .bytes
            .saturating_add(markdown.len())
            .saturating_add(path_bytes)
            .saturating_add(self.metadata_bytes)
            .saturating_add(CHUNK_OVERHEAD);
        if self.bytes > self.limit {
            return Err(Error::App(
                format!(
                    "The chunks exceed the output limit of {} bytes.",
                    self.limit
                )
                .into(),
            ));
        }
        let block_start = pieces.first().map_or(0, |piece| piece.top);
        let block_end = pieces.last().map_or(0, |piece| piece.top + 1);
        self.chunks.push(DocChunk {
            index: self.chunks.len(),
            heading_path: self.chunk_path.clone(),
            token_estimate: estimate_tokens(&markdown),
            char_count: markdown.chars().count(),
            markdown,
            block_start,
            block_end,
            metadata: self.metadata.clone(),
        });
        if overlap && self.options.overlap_tokens > 0 {
            for piece in self.overlap(&pieces) {
                self.current_tokens += piece.tokens;
                self.current.push(piece);
            }
        }
        Ok(())
    }

    /// Returns the end of a closed chunk for the start of the next chunk:
    /// whole blocks up to `overlap_tokens`, or the last words of a
    /// paragraph-like block.
    fn overlap(&self, pieces: &[Piece]) -> Vec<Piece> {
        let limit = self.options.overlap_tokens.min(self.max_tokens / 2);
        let mut taken = Vec::new();
        let mut tokens = 0;
        for piece in pieces.iter().rev() {
            if tokens + piece.tokens > limit {
                break;
            }
            tokens += piece.tokens;
            taken.push(Piece {
                top: piece.top,
                markdown: piece.markdown.clone(),
                tokens: piece.tokens,
                textual: piece.textual,
            });
        }
        if taken.is_empty()
            && let Some(last) = pieces.last()
            && last.textual
            && limit > 0
        {
            let words: Vec<&str> = last.markdown.split_whitespace().collect();
            let mut start = words.len();
            while start > 0 && estimate_tokens(&words[start - 1..].join(" ")) <= limit {
                start -= 1;
            }
            if start < words.len() {
                let markdown = words[start..].join(" ");
                taken.push(Piece {
                    top: last.top,
                    tokens: estimate_tokens(&markdown),
                    markdown,
                    textual: true,
                });
            }
        }
        taken.reverse();
        taken
    }
}

/// Writes chunks as JSON Lines: one JSON object (RFC 8259) on each line.
///
/// The keys are `index`, `heading_path`, `markdown`, `token_estimate`,
/// `char_count`, `block_start`, `block_end` and `metadata`, in this order.
pub fn chunks_to_jsonl(chunks: &[DocChunk]) -> String {
    let mut out = String::new();
    for chunk in chunks {
        out.push_str(&format!("{{\"index\":{},\"heading_path\":[", chunk.index));
        for (index, heading) in chunk.heading_path.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            push_json_string(&mut out, heading);
        }
        out.push_str("],\"markdown\":");
        push_json_string(&mut out, &chunk.markdown);
        out.push_str(&format!(
            ",\"token_estimate\":{},\"char_count\":{},\"block_start\":{},\"block_end\":{},\"metadata\":{{",
            chunk.token_estimate, chunk.char_count, chunk.block_start, chunk.block_end
        ));
        for (index, (key, value)) in chunk.metadata.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            push_json_string(&mut out, key);
            out.push(':');
            push_json_string(&mut out, value);
        }
        out.push_str("}}\n");
    }
    out
}

/// Appends a JSON string literal with the escapes of RFC 8259.
fn push_json_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// One page of a site for [`render_llms_txt`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmsEntry {
    /// The page title.
    pub title: String,
    /// The page URL.
    pub url: String,
    /// A short description of the page.
    pub description: Option<String>,
    /// The page content as clean Markdown.
    pub markdown: String,
}

/// Writes `llms.txt` and `llms-full.txt` for a site, and returns them in
/// this order.
///
/// `llms.txt` has the site title as a level 1 heading, the description as
/// a block quote, and a link list of the pages. `llms-full.txt` has the same
/// start and then the full Markdown of each page.
pub fn render_llms_txt(
    site_title: &str,
    site_description: Option<&str>,
    entries: &[LlmsEntry],
) -> (String, String) {
    let mut head = format!("# {}\n", one_line(site_title));
    if let Some(description) = site_description.filter(|d| !d.trim().is_empty()) {
        head.push_str(&format!("\n> {}\n", one_line(description)));
    }
    let mut index = head.clone();
    if !entries.is_empty() {
        index.push_str("\n## Pages\n\n");
        for entry in entries {
            index.push_str(&format!("- [{}]({})", one_line(&entry.title), entry.url));
            if let Some(description) = entry
                .description
                .as_deref()
                .filter(|d| !d.trim().is_empty())
            {
                index.push_str(&format!(": {}", one_line(description)));
            }
            index.push('\n');
        }
    }
    let mut full = head;
    for entry in entries {
        full.push_str(&format!(
            "\n---\n\n## {}\n\nSource: {}\n\n",
            one_line(&entry.title),
            entry.url
        ));
        let body = entry.markdown.trim();
        if !body.is_empty() {
            full.push_str(body);
            full.push('\n');
        }
    }
    (index, full)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;
