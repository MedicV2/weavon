//! Diagram code blocks, the native extension `x_diagrams` (ADR 34 item 11).
//!
//! [`expand_diagrams`] replaces each code block with the class `mermaid`,
//! `dot`, `graphviz` or `d2` with an SVG drawing. The renderers are pure
//! Rust: no browser, no Node.js and no Graphviz program. The supported
//! languages are:
//!
//! | Class               | Diagram                                                              |
//! |---------------------|----------------------------------------------------------------------|
//! | `mermaid`           | `flowchart`, `graph`, `sequenceDiagram`, `erDiagram`, `classDiagram`, `stateDiagram`, `stateDiagram-v2`, `gantt` |
//! | `dot`, `graphviz`   | `graph` and `digraph`                                                |
//! | `d2`                | nodes, connections, labels and containers                            |
//!
//! Another diagram type (for example a Mermaid `mindmap` chart, or the class
//! `pikchr`) and text that the parser cannot read give the warning
//! `W_DIAGRAM_UNSUPPORTED`. The code block then stays as it is.
//!
//! The same input gives the same bytes on each run: no random value goes
//! into the output. A cache keys each drawing by the SHA-256 of the
//! renderer version, the diagram class, the size limits and the source
//! text. The marker identifiers of a drawing start with the first eight
//! digits of that key, so two drawings on one HTML page do not share one.

use weavon_core::shared::IntoText;
pub(crate) use weavon_core::shared::words_to_inlines as words;

mod budget;
mod class;
mod config;
mod d2;
mod dot;
mod er;
mod error;
mod gantt;
mod graph;
mod mermaid;
mod sequence;
mod source;
mod state;
mod style;
pub(crate) mod svg;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_group;
mod theme;

use std::collections::HashMap;

use budget::{Budget, Stop};
use weavon_ast::source::{NodeRef, for_each_node};
use weavon_ast::walk::{query_blocks, walk_blocks_mut};
use weavon_ast::{Attr, Block, Format, Inline, Pandoc, Target};
use weavon_core::shared::sha256_hex;
use weavon_core::{ByteSpan, Context, Diagnostic, FileId, FormatId, MediaItem, Result};

/// The version of the renderers. A change of the output changes this value,
/// so old cache files do not match.
pub const RENDERER_VERSION: &str = "weavon-diagrams-27";

/// The code block classes that name a diagram language.
const CLASSES: &str = "mermaid dot graphviz d2 pikchr";

/// The largest size, in bytes, of one cache file that the cache reads.
const MAX_CACHE_FILE: usize = 16 << 20;

/// The largest size, in bytes, of the source of one diagram.
const MAX_SOURCE: usize = 256 << 10;

/// The start of each drawing.
const SVG_START: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"";

/// The form of a rendered diagram in the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiagramOutput {
    /// A raw `html` block with the `<svg>` element, for HTML, Markdown,
    /// static site and slide outputs.
    #[default]
    InlineSvg,
    /// A paragraph with an image that has a `data:image/svg+xml;base64,`
    /// URL, for the outputs that cannot use a media file.
    DataUriImage,
    /// A paragraph with an image that refers to a media bag entry,
    /// `media/diagram-<12 hex digits>.svg` with the type `image/svg+xml`,
    /// for the binary and archive outputs that embed the media bag: DOCX,
    /// ODT, PPTX, EPUB and PDF.
    MediaBagSvg,
}

impl DiagramOutput {
    /// Returns the form for an output format, or `None` when the format
    /// must keep the code blocks. `llm-markdown` keeps the diagram source,
    /// because a language model reads the source better than an SVG.
    ///
    /// HTML, slide, Markdown and static site outputs get
    /// [`DiagramOutput::InlineSvg`]. Binary and archive outputs that embed
    /// the media bag (DOCX, ODT, PPTX, EPUB and PDF) get
    /// [`DiagramOutput::MediaBagSvg`]. The other outputs get
    /// [`DiagramOutput::DataUriImage`].
    pub fn for_writer(writer: &str) -> Option<DiagramOutput> {
        const HTML_LIKE: &str = "html html4 html5 chunkedhtml revealjs s5 slidy slideous dzslides markdown markdown_strict markdown_phpextra markdown_mmd markdown_github gfm commonmark commonmark_x docusaurus-mdx mkdocs-md hugo-md starlight-md myst-md json native";
        // Binary and archive writers embed the media bag directly. A text
        // writer keeps a data URI, because without `--extract-media` no code
        // writes the media files next to its output.
        const MEDIA_FILES: &str = "docx odt pptx epub epub2 epub3 pdf";
        if writer == FormatId::LlmMarkdown {
            None
        } else if HTML_LIKE.split(' ').any(|w| w == writer) {
            Some(DiagramOutput::InlineSvg)
        } else if MEDIA_FILES.split(' ').any(|w| w == writer) {
            Some(DiagramOutput::MediaBagSvg)
        } else {
            Some(DiagramOutput::DataUriImage)
        }
    }
}

/// The settings of [`expand_diagrams`] and [`render_diagram_svg`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramOptions {
    /// The form of each rendered diagram.
    pub output: DiagramOutput,
    /// The folder of the cache files (`<cache_dir>/<hash>.svg`). `None`
    /// keeps the cache in memory only. Sandbox mode does not use the
    /// folder.
    pub cache_dir: Option<String>,
    /// The largest number of nodes (or participants) of one diagram.
    pub max_nodes: usize,
    /// The largest number of edges (or messages) of one diagram.
    pub max_edges: usize,
}

impl Default for DiagramOptions {
    fn default() -> Self {
        DiagramOptions {
            output: DiagramOutput::InlineSvg,
            cache_dir: None,
            max_nodes: 256,
            max_edges: 1024,
        }
    }
}

/// The counts of [`expand_diagrams`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiagramStats {
    /// The diagrams that a renderer drew.
    pub rendered: usize,
    /// The diagrams that came from the cache, in memory or on disk.
    pub cache_hits: usize,
    /// The diagram code blocks that stay as they are.
    pub unsupported: usize,
}

/// Renders the source of one diagram to SVG text.
///
/// `kind` is the code block class: `mermaid`, `dot`, `graphviz` or `d2`.
/// The function is pure: the same arguments give the same bytes.
///
/// # Errors
///
/// An unknown class, an unsupported diagram type, a syntax error and a
/// diagram over the size limits give a message. A source of more than
/// 256 KiB is over the size limits.
pub fn render_diagram_svg(
    kind: &str,
    source: &str,
    options: &DiagramOptions,
) -> std::result::Result<String, String> {
    render_diagram_svg_until(kind, source, options, &Budget::none()).map_err(|error| match error {
        RenderError::Unsupported(message) => message,
        RenderError::Stopped(stop) => weavon_core::Error::from(stop).to_string(),
    })
}

#[derive(Debug)]
enum RenderError {
    Stopped(Stop),
    Unsupported(String),
}

fn render_diagram_svg_until(
    kind: &str,
    source: &str,
    options: &DiagramOptions,
    budget: &Budget,
) -> std::result::Result<String, RenderError> {
    budget.status().map_err(RenderError::Stopped)?;
    if source.len() > MAX_SOURCE {
        return Err(RenderError::Unsupported(weavon_ast::join_text!(
            "the diagram source has more than ",
            MAX_SOURCE,
            " bytes (the source limit)"
        )));
    }
    let limits = graph::Limits::new(options.max_nodes, options.max_edges);
    let key = cache_key(kind, source, options);
    let ids = key.get(..8).unwrap_or(&key);
    let theme = match kind {
        "mermaid" => theme::Theme::mermaid_default(),
        _ => theme::Theme::weavon_default(),
    };
    let drawn = match kind {
        "mermaid" => render_mermaid(source, limits, ids, &theme, budget),
        "dot" | "graphviz" => dot::parse_dot(source, limits, budget)
            .and_then(|graph| graph::render(&graph, "Graphviz diagram", ids, &theme, budget)),
        "d2" => d2::parse_d2(source, limits, budget)
            .and_then(|graph| graph::render(&graph, "D2 diagram", ids, &theme, budget)),
        other => Err(
            weavon_ast::join_text!("the diagram language '", other, "' is not supported").into(),
        ),
    };
    match drawn {
        Ok(svg) => {
            budget.status().map_err(RenderError::Stopped)?;
            Ok(svg)
        }
        Err(error) => Err(match budget.status() {
            Err(stop) => RenderError::Stopped(stop),
            Ok(()) => RenderError::Unsupported(error.to_string()),
        }),
    }
}

/// Renders a Mermaid diagram: flowchart, sequence, ER, class, state, or Gantt.
fn render_mermaid(
    source: &str,
    limits: graph::Limits,
    ids: &str,
    default_theme: &theme::Theme,
    budget: &Budget,
) -> crate::StrResult<String> {
    let source = source::MermaidSource::parse(source)?;
    // The `theme` setting of the source wins over the theme of the language.
    let theme = source
        .config
        .text("theme")
        .and_then(theme::Theme::mermaid)
        .unwrap_or(*default_theme);
    let keyword = source
        .header
        .split(|c: char| c.is_whitespace() || c == ';')
        .next()
        .unwrap_or_default();
    weavon_ast::match_name! { keyword,
        "flowchart" | "graph" | "flowchart-elk" => {
            let graph = mermaid::parse_flowchart(
                source.header_line,
                source.header,
                &source.body,
                limits,
                budget,
            )?;
            graph::render(&graph, "Flowchart", ids, &theme, budget)
        },
        "sequenceDiagram" => {
            sequence::render_sequence(&source.body, &source.config, limits, ids, &theme, budget)
        },
        "erDiagram" => er::render_er(&source.body, limits, ids, &theme, budget),
        "classDiagram" | "classDiagram-v2" => {
            class::render_class(&source.body, limits, ids, &theme, budget)
        },
        "stateDiagram" | "stateDiagram-v2" => {
            state::render_state(&source.body, limits, ids, &theme, budget)
        },
        "gantt" => gantt::render_gantt(&source.body, limits, ids, &theme, budget),
        _ => {
            Err(
                weavon_ast::join_text!("the Mermaid diagram type '", keyword, "' is not supported")
                    .into(),
            )
        }
    }
}

fn prefix(text: &str, count: usize) -> &str {
    text.char_indices()
        .nth(count)
        .map_or(text, |(end, _)| &text[..end])
}

/// Returns the SHA-256 of the parts, as 64 hexadecimal digits.
pub(crate) fn content_hash(parts: &[&[u8]]) -> String {
    let mut message = Vec::new();
    for part in parts {
        // The length keeps `("ab", "c")` and `("a", "bc")` apart.
        message.extend_from_slice(&(part.len() as u64).to_le_bytes());
        message.extend_from_slice(part);
    }
    sha256_hex(&message)
}

/// Returns the cache key of a diagram.
fn cache_key(kind: &str, source: &str, options: &DiagramOptions) -> String {
    content_hash(&[
        RENDERER_VERSION.as_bytes(),
        kind.as_bytes(),
        options.max_nodes.to_string().as_bytes(),
        options.max_edges.to_string().as_bytes(),
        source.as_bytes(),
    ])
}

/// Returns the 8-hex-digit SVG marker identifier prefix for a diagram.
#[must_use]
pub fn diagram_ids(kind: &str, source: &str, options: &DiagramOptions) -> String {
    let key = cache_key(kind, source, options);
    key.get(..8).unwrap_or(&key).to_owned()
}

/// Returns the content-addressed persistent cache key for a rendered diagram,
/// incorporating renderer version, diagram kind, target output mode, size
/// limits, and source bytes.
#[must_use]
pub fn persistent_diagram_key(kind: &str, source: &str, options: &DiagramOptions) -> String {
    let target_mode = match options.output {
        DiagramOutput::InlineSvg => "inline-svg",
        DiagramOutput::DataUriImage => "data-uri",
        DiagramOutput::MediaBagSvg => "media-bag",
    };
    crate::cache::CacheKeyBuilder::new("diagrams")
        .field_str("renderer_version", RENDERER_VERSION)
        .field_str("kind", kind)
        .field_str("target_mode", target_mode)
        .field_u64("max_nodes", options.max_nodes as u64)
        .field_u64("max_edges", options.max_edges as u64)
        .field("source", source.as_bytes())
        .finish()
}

/// Encodes bytes as standard base64 with padding.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = (u32::from(chunk.first().copied().unwrap_or(0)) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for (index, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
            if index <= chunk.len() {
                out.push(char::from(TABLE[((value >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The cache of one run: memory first, then the cache folder.
struct Cache<'a> {
    memory: HashMap<String, String>,
    dir: Option<&'a str>,
}

impl Cache<'_> {
    fn path(&self, key: &str) -> Option<String> {
        let dir = self.dir?;
        Some(format!("{}/{key}.svg", dir.trim_end_matches(['/', '\\'])))
    }

    /// Returns the drawing of a key. A cache file must be a regular file
    /// (not a link or a FIFO) with a drawing that [`is_safe_svg`] accepts.
    /// A file that is not counts as missing, and the renderer runs again.
    fn get(&mut self, key: &str, context: &mut Context) -> Option<String> {
        if let Some(svg) = self.memory.get(key) {
            return Some(svg.clone());
        }
        let path = self.path(key)?;
        if !context.host().is_regular_file(&path).unwrap_or(false) {
            return None;
        }
        let limit = MAX_CACHE_FILE
            .min(usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX));
        let bytes = context.host().read_file_limited(&path, limit).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        if !is_safe_svg(&text, key.get(..8).unwrap_or(key)) {
            return None;
        }
        self.memory.insert(key.to_owned(), text.clone());
        Some(text)
    }

    /// Stores a drawing. The file goes into the folder through a new file
    /// and a rename, and a symbolic link at the folder or at the file
    /// stops the write.
    fn put(&mut self, key: &str, svg: &str, context: &mut Context) {
        self.memory.insert(key.to_owned(), svg.to_owned());
        let Some(path) = self.path(key) else {
            return;
        };
        if let Err(error) = crate::util::replace_file(context.host(), &path, svg.as_bytes(), true) {
            context.emit_diagnostic(Diagnostic::warning(
                "W_DIAGRAM_CACHE",
                weavon_ast::join_text!("cannot write the diagram cache file ", path, ": ", error),
            ));
            self.dir = None;
        }
    }
}

/// Returns `true` when the cache folder name is safe to use. A root folder
/// such as `/` is not.
fn safe_cache_dir(dir: &str) -> bool {
    let trimmed = dir.trim_end_matches(['/', '\\']);
    !trimmed.is_empty() && !trimmed.ends_with(':') && !dir.chars().any(char::is_control)
}

/// The elements of a drawing.
const SVG_ELEMENTS: &str = "svg defs marker path rect circle ellipse polygon line text tspan";

/// The attributes of a drawing.
const SVG_ATTRIBUTES: &str = "xmlns viewBox width height role aria-label font-family font-size font-weight font-style id refX refY markerWidth markerHeight orient d fill fill-opacity stroke stroke-opacity stroke-width stroke-dasharray opacity x y rx ry cx cy r points x1 y1 x2 y2 dy text-anchor dominant-baseline marker-start marker-end";

/// Returns `true` when `text` has the form of a drawing of the renderers:
/// only their elements and attributes, no comment, no blank line (which
/// ends a Markdown HTML block) and marker identifiers that start with
/// `rd-{ids}-`. A cache file can come from another user, so a script, an
/// event attribute or a link does not pass.
pub(crate) fn is_safe_svg(text: &str, ids: &str) -> bool {
    if !text.starts_with(SVG_START) || !text.ends_with("</svg>") || text.contains("\n\n") {
        return false;
    }
    let id_prefix = weavon_ast::join_text!("rd-", ids, "-");
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('<') {
        if before.contains('>') {
            return false;
        }
        let Some((tag, tail)) = after.split_once('>') else {
            return false;
        };
        if !is_safe_tag(tag, &id_prefix) {
            return false;
        }
        rest = tail;
    }
    rest.is_empty()
}

/// Returns `true` for the text between `<` and `>` of one safe tag.
fn is_safe_tag(tag: &str, id_prefix: &str) -> bool {
    if let Some(name) = tag.strip_prefix('/') {
        return SVG_ELEMENTS.split(' ').any(|e| e == name);
    }
    let tag = tag.strip_suffix('/').unwrap_or(tag);
    let (name, mut attributes) = tag.split_once(' ').unwrap_or((tag, ""));
    if !SVG_ELEMENTS.split(' ').any(|e| e == name) {
        return false;
    }
    loop {
        attributes = attributes.trim_start_matches(' ');
        if attributes.is_empty() {
            return true;
        }
        let Some((attribute, value)) = attributes.split_once("=\"") else {
            return false;
        };
        let Some((value, after)) = value.split_once('"') else {
            return false;
        };
        let id_ok = attribute != "id" || value.starts_with(id_prefix);
        if !SVG_ATTRIBUTES.split(' ').any(|a| a == attribute) || !id_ok || value.contains('<') {
            return false;
        }
        attributes = after;
    }
}

/// Replaces each diagram code block of the document with its drawing.
///
/// A code block with an identifier keeps it: an inline SVG goes into a
/// `Div` with that identifier, and an image gets the identifier. The
/// attribute `alt` gives the alternative text of an image.
///
/// # Errors
///
/// Only the cancel token and the conversion deadline stop the step. A
/// diagram that cannot be drawn gives the warning `W_DIAGRAM_UNSUPPORTED`
/// and stays a code block.
pub fn expand_diagrams(
    doc: &mut Pandoc,
    options: &DiagramOptions,
    context: &mut Context,
) -> Result<DiagramStats> {
    expand_diagrams_with_cache(doc, options, None, context)
}

/// Replaces each diagram code block of the document with its drawing, using an
/// optional content-addressed [`crate::cache::PersistentCache`] for SVG reuse
/// across runs. Sandbox mode never reads or writes the persistent cache.
///
/// # Errors
///
/// Only the cancel token and the conversion deadline stop the step.
pub fn expand_diagrams_with_cache(
    doc: &mut Pandoc,
    options: &DiagramOptions,
    persistent: Option<&crate::cache::PersistentCache>,
    context: &mut Context,
) -> Result<DiagramStats> {
    let sandboxed = context.host().is_sandboxed();
    let mut cache = Cache {
        memory: HashMap::new(),
        dir: options
            .cache_dir
            .as_deref()
            .filter(|dir| !sandboxed && safe_cache_dir(dir)),
    };
    let source = context
        .source_map()
        .file_content(FileId(0))
        .map(str::to_owned);
    let mut code_spans = code_block_spans(doc, context).into_iter();
    let mut search_from = 0usize;
    let mut stats = DiagramStats::default();
    let mut failure = None;
    #[inline(never)]
    #[allow(
        clippy::too_many_arguments,
        reason = "the walk passes each cache, statistic and span handle as a separate argument"
    )]
    fn visit(
        block: &mut Block,
        options: &DiagramOptions,
        persistent: Option<&crate::cache::PersistentCache>,
        cache: &mut Cache<'_>,
        source: Option<&str>,
        search_from: &mut usize,
        code_spans: &mut std::vec::IntoIter<Option<ByteSpan>>,
        stats: &mut DiagramStats,
        failure: &mut Option<weavon_core::Error>,
        context: &mut Context,
    ) {
        if failure.is_some() {
            return;
        }
        let Block::CodeBlock(b) = block else {
            return;
        };
        let own_span = code_spans.next().flatten();
        let (attr, text) = &**b;
        let Some(kind) = attr
            .classes
            .iter()
            .find(|class| CLASSES.split(' ').any(|c| c == class.as_str()))
            .cloned()
        else {
            return;
        };
        if let Err(error) = context.check_deadline() {
            *failure = Some(error);
            return;
        }
        let budget = Budget::from_context(context);
        let key = cache_key(&kind, text, options);
        let ids = key.get(..8).unwrap_or(&key);
        let pkey = persistent.map(|_| persistent_diagram_key(&kind, text, options));
        let cached_svg = cache.get(&key, context).or_else(|| {
            let (pc, pk) = (persistent?, pkey.as_deref()?);
            let svg = pc.get_diagram(pk, ids)?;
            cache.memory.insert(key.clone(), svg.clone());
            Some(svg)
        });
        let svg = match cached_svg {
            Some(svg) => {
                if let Err(error) = context.check_deadline() {
                    *failure = Some(error);
                    return;
                }
                stats.cache_hits += 1;
                svg
            }
            None => match render_diagram_svg_until(&kind, text, options, &budget) {
                Ok(svg) => {
                    stats.rendered += 1;
                    cache.put(&key, &svg, context);
                    if let (Some(pc), Some(pk)) = (persistent, pkey.as_deref()) {
                        let _ = pc.put_diagram(pk, ids, &svg);
                    }
                    svg
                }
                Err(RenderError::Stopped(stop)) => {
                    *failure = Some(stop.into());
                    return;
                }
                Err(RenderError::Unsupported(message)) => {
                    stats.unsupported += 1;
                    let mut diagnostic = Diagnostic::warning(
                        "W_DIAGRAM_UNSUPPORTED",
                        weavon_ast::join_text!("the ", kind, " diagram is not drawn: ", message),
                    )
                    .with_help("the code block stays as it is");
                    let span = own_span.or_else(|| {
                        let source = source?;
                        find_span_from(source, text, *search_from)
                            .map(|(span, after)| {
                                *search_from = after;
                                span
                            })
                            .or_else(|| find_span(source, text))
                    });
                    if let Some(span) = span {
                        diagnostic = diagnostic.with_span(span);
                    }
                    context.emit_diagnostic(diagnostic);
                    return;
                }
            },
        };
        *block = diagram_block(attr, &kind, &key, svg, options.output, context);
    }
    walk_blocks_mut(&mut doc.blocks, |block| {
        visit(
            block,
            options,
            persistent,
            &mut cache,
            source.as_deref(),
            &mut search_from,
            &mut code_spans,
            &mut stats,
            &mut failure,
            context,
        );
    });
    match failure {
        Some(error) => Err(error),
        None => Ok(stats),
    }
}

/// Returns the exact source span of each code block, in the order of
/// [`walk_blocks_mut`].
fn code_block_spans(doc: &Pandoc, context: &Context) -> Vec<Option<ByteSpan>> {
    let table = context.span_table();
    if table.is_empty() {
        return Vec::new();
    }
    let push_pathless_code_blocks = |inlines: &Vec<Inline>, spans: &mut Vec<Option<ByteSpan>>| {
        query_blocks(inlines, |block| {
            if matches!(block, Block::CodeBlock(_)) {
                spans.push(None);
            }
        });
    };
    let mut spans = Vec::new();
    for_each_node(&doc.blocks, &mut |path, node| {
        match node {
            NodeRef::Block(Block::CodeBlock(_)) => spans.push(
                table
                    .get_or_ancestor(path)
                    .and_then(|span| context.source_map().map_reader_span(span)),
            ),
            NodeRef::Caption(caption) => {
                if let Some(short) = &caption.short {
                    push_pathless_code_blocks(short, &mut spans);
                }
            }
            NodeRef::Inline(Inline::Cite(cite)) => {
                for citation in &cite.0 {
                    push_pathless_code_blocks(&citation.prefix, &mut spans);
                    push_pathless_code_blocks(&citation.suffix, &mut spans);
                }
            }
            _ => {}
        }
        true
    });
    spans
}

/// Returns the span of the first non-blank line of `text` in the source.
pub(crate) fn find_span(source: &str, text: &str) -> Option<ByteSpan> {
    find_span_from(source, text, 0).map(|(span, _)| span)
}

/// Returns the span of the first non-blank line of `text` at or after
/// `from`, and the offset after that span.
fn find_span_from(source: &str, text: &str, from: usize) -> Option<(ByteSpan, usize)> {
    let needle = text.lines().find(|line| !line.trim().is_empty())?;
    let start = from + source.get(from..)?.find(needle)?;
    Some((
        ByteSpan::new(
            FileId(0),
            u32::try_from(start).ok()?,
            u32::try_from(start + needle.len()).ok()?,
        ),
        start + needle.len(),
    ))
}

/// Returns the media bag path of a drawing with a cache key.
pub fn media_path(key: &str) -> String {
    let prefix = prefix(key, 12);
    weavon_ast::join_text!("media/diagram-", prefix, ".svg")
}

/// Makes the block that holds a drawing. [`DiagramOutput::MediaBagSvg`]
/// puts the drawing into the media bag of the context.
fn diagram_block(
    attr: &Attr,
    kind: &str,
    key: &str,
    svg: String,
    output: DiagramOutput,
    context: &mut Context,
) -> Block {
    let tf = weavon_core::shared::text_from;
    let url = match output {
        DiagramOutput::InlineSvg => {
            let raw = Block::raw_block(Format(tf("html")), weavon_core::shared::text_owned(svg));
            if attr.id.is_empty() {
                return raw;
            }
            return Block::div(
                Attr {
                    id: attr.id.clone(),
                    classes: vec![tf("diagram")],
                    attributes: Vec::new(),
                },
                vec![raw],
            );
        }
        DiagramOutput::DataUriImage => {
            weavon_ast::join_text!("data:image/svg+xml;base64,", base64(svg.as_bytes()))
        }
        DiagramOutput::MediaBagSvg => {
            let path = media_path(key);
            context.media.insert(
                path.clone(),
                MediaItem {
                    mime_type: tf("image/svg+xml"),
                    contents: svg.into_bytes(),
                },
            );
            path
        }
    };
    let alt = attr
        .attributes
        .iter()
        .find(|(key, _)| key == "alt")
        .map_or_else(
            || weavon_ast::join_text!(kind, " diagram"),
            |(_, value)| value.to_string(),
        );
    Block::Para(vec![Inline::image(
        Attr {
            id: attr.id.clone(),
            classes: Vec::new(),
            attributes: Vec::new(),
        },
        words(&alt),
        Target {
            url: url.into_text(),
            title: Default::default(),
        },
    )])
}

#[cfg(test)]
mod pdf_media_tests {
    use super::*;

    #[test]
    fn pdf_writer_uses_media_bag_svg_and_populates_context_media() {
        assert_eq!(
            DiagramOutput::for_writer("pdf"),
            Some(DiagramOutput::MediaBagSvg)
        );
        assert_eq!(
            DiagramOutput::for_writer("html5"),
            Some(DiagramOutput::InlineSvg)
        );

        let source = "flowchart LR\n  A[Start] --> B[End]";
        let mut doc = Pandoc {
            meta: Default::default(),
            blocks: vec![Block::code_block(
                Attr {
                    id: "fig-pdf".into(),
                    classes: vec!["mermaid".into()],
                    attributes: vec![("alt".into(), "Flow diagram".into())],
                },
                source.into(),
            )],
        };
        let options = DiagramOptions {
            output: DiagramOutput::for_writer("pdf").unwrap(),
            ..DiagramOptions::default()
        };
        let mut context = Context::pure();
        let stats = expand_diagrams(&mut doc, &options, &mut context).unwrap();
        assert_eq!(stats.rendered, 1);

        let expected_path = media_path(&cache_key("mermaid", source, &options));
        let item = context.media.get(&expected_path).unwrap();
        assert_eq!(item.mime_type, "image/svg+xml");
        assert!(item.contents.starts_with(b"<svg "));

        let Block::Para(inlines) = &doc.blocks[0] else {
            panic!("expected paragraph block, got {:?}", doc.blocks[0]);
        };
        let Inline::Image(img) = &inlines[0] else {
            panic!("expected image inline, got {:?}", inlines[0]);
        };
        assert_eq!(img.0.id, "fig-pdf");
        assert_eq!(img.2.url.as_str(), expected_path);
    }
}
