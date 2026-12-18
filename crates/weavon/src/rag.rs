//! Document preparation for language models and retrieval (ADR 34 item 6).
//!
//! - [`clean_ast_for_llm`] removes the markup that a language model does not
//!   need: raw HTML, wrapper divs and spans, and attributes.
//! - [`chunk_document`] splits a document into chunks for retrieval. Each
//!   chunk has its heading breadcrumbs and a token estimate.
//! - [`chunks_to_jsonl`] writes the chunks as JSON Lines.
//! - [`render_llms_txt`] writes `llms.txt` and `llms-full.txt` for a site.

use weavon_core::shared::IntoText;
mod clean;
mod split;
mod tokens;

pub use clean::{clean_ast_for_llm, resolve_relative_urls, resolve_url};
pub(crate) use tokens::upper_token_estimate_with_check;
pub use tokens::{estimate_tokens, upper_token_estimate};

use std::collections::BTreeMap;

use weavon_ast::callout::Callout;
use weavon_ast::{Block, Meta, Pandoc};
use weavon_core::{
    CompatMode, Context, Error, ProgressEvent, Result, Stage, Writer, WriterOptions,
};

use crate::formats;
use crate::util::{meta_text, stringify};

use clean::dedup_figure_caption;
use split::{
    grapheme_suffix_within_tokens, is_atomic_markdown_link, markdown_units, overlap_limit,
    split_code, split_table, split_words,
};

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
fn render(mut blocks: Vec<Block>, context: &mut Context) -> Result<String> {
    for block in &mut blocks {
        dedup_figure_caption(block);
    }
    let doc = Pandoc {
        meta: Meta::default(),
        blocks,
    };
    let Some(Writer::Text(writer)) = formats::writer_with_mode("llm-markdown", CompatMode::Native)
    else {
        return Err(Error::UnknownWriter(weavon_core::shared::text_from(
            "llm-markdown",
        )));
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
        // Each part leaves room for the overlap that the next chunk takes
        // from the part before it, so the overlap also works inside one
        // long paragraph, while still keeping atomic units (such as links)
        // whole whenever they fit the full chunk budget `limit`.
        _ if textual => split_words(&markdown, limit - overlap_limit(options, max_tokens), limit),
        _ => split_words(&markdown, limit, limit),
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

/// Returns the text of the metadata fields that are not maps.
fn plain_metadata(meta: &Meta) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (key, value) in &meta.0 {
        if let Some(text) = meta_text(value)
            && !text.is_empty()
        {
            out.insert(key.to_string(), text);
        }
    }
    out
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
    fn would_exceed(&self, piece: &Piece) -> bool {
        if self.current.is_empty() {
            return false;
        }
        if self.current_tokens + piece.tokens > self.max_tokens {
            return true;
        }
        let mut joined = self
            .current
            .iter()
            .map(|p| p.markdown.as_str())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        if !piece.markdown.is_empty() {
            if !joined.is_empty() {
                joined.push_str("\n\n");
            }
            joined.push_str(&piece.markdown);
        }
        estimate_tokens(&joined) > self.max_tokens
    }

    fn push(&mut self, piece: Piece, context: &Context) -> Result<()> {
        if self.would_exceed(&piece) {
            self.flush(true, context)?;
            if self.would_exceed(&piece) {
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
                weavon_ast::join_text!(
                    "The chunks exceed the output limit of ",
                    self.limit,
                    " bytes."
                )
                .into_text(),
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
            let words: Vec<&str> = markdown_units(&last.markdown);
            let mut start = words.len();
            while start > 0
                && estimate_tokens(&words.get(start - 1..).unwrap_or_default().join(" ")) <= limit
            {
                start -= 1;
            }
            if start < words.len() {
                let markdown = words.get(start..).unwrap_or_default().join(" ");
                taken.push(Piece {
                    top: last.top,
                    tokens: estimate_tokens(&markdown),
                    markdown,
                    textual: true,
                });
            } else if let Some(&tail_unit) = words.last()
                && !is_atomic_markdown_link(tail_unit)
            {
                let suffix = grapheme_suffix_within_tokens(tail_unit, limit);
                if !suffix.is_empty() {
                    let markdown = suffix.to_owned();
                    taken.push(Piece {
                        top: last.top,
                        tokens: estimate_tokens(&markdown),
                        markdown,
                        textual: true,
                    });
                }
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
    let mut head = weavon_ast::join_text!("# ", one_line(site_title), "\n");
    if let Some(description) = site_description.filter(|d| !d.trim().is_empty()) {
        head.push_str(&weavon_ast::join_text!("\n> ", one_line(description), "\n"));
    }
    let mut index = head.clone();
    if !entries.is_empty() {
        index.push_str("\n## Pages\n\n");
        for entry in entries {
            index.push_str(&weavon_ast::join_text!(
                "- [",
                one_line(&entry.title),
                "](",
                entry.url,
                ")"
            ));
            if let Some(description) = entry
                .description
                .as_deref()
                .filter(|d| !d.trim().is_empty())
            {
                index.push_str(&weavon_ast::join_text!(": ", one_line(description)));
            }
            index.push('\n');
        }
    }
    let mut full = head;
    for entry in entries {
        full.push_str(&weavon_ast::join_text!(
            "\n---\n\n## ",
            one_line(&entry.title),
            "\n\nSource: ",
            entry.url,
            "\n\n"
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
