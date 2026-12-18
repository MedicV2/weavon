//! The losses of the document tree for one target format.

use std::collections::HashMap;

use weavon_ast::source::{NodeKind, NodePath, NodeRef, for_each_node};
use weavon_ast::{Attr, Block, Inline, Pandoc, Table};
use weavon_core::{ByteSpan, Context, FileId, PathKind, SourceMap, SpanTable};

use super::{
    AuditOptions, LossCategory, LossEvent, LossLocation, LossOrigin, LossSeverity,
    ancestor_location, loss_location,
};
use crate::shared::{auto_identifier, commonmark_auto_identifier};
use crate::util::{has_scheme, join_path, percent_decode};

mod profile;

use profile::{MetadataSupport, Profile, keeps_raw, target_profile};

/// Returns the events of the document tree for the target of `options`.
///
/// An event of a node has the exact source range of the node when the
/// reader recorded the span of the node and the kind of the node did not
/// change after the read. A raw node with no span gets the range of the
/// first match of its first line in the source text, marked as not exact.
/// A node of a binary input, for example DOCX, has no range.
pub fn analyze_document(
    doc: &Pandoc,
    options: &AuditOptions,
    context: &mut Context,
) -> Vec<LossEvent> {
    let (target, profile) = target_profile(&options.target);
    let html = embedded_html(doc, &target, context);
    let mut walker = Walker {
        target: &target,
        profile,
        citations_processed: options.citations_processed,
        spans: context.span_table(),
        sources: context.source_map(),
        events: Vec::new(),
        images: Vec::new(),
        html,
    };
    if !profile.lossless {
        walker.metadata(&doc.meta.0);
        for_each_node(&doc.blocks, &mut |path, node| walker.visit(path, node));
    }
    let Walker {
        mut events, images, ..
    } = walker;
    if !options.media_dirs.is_empty() {
        let mut media = missing_media(
            &images,
            &options.media_dirs,
            &target,
            profile.embeds_local_media,
            context,
        );
        media.append(&mut events);
        events = media;
    }
    events
}

/// What the embedded PDF engine shows of one raw HTML node.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(feature = "reader-pdf"),
    allow(dead_code, reason = "only the embedded PDF engine reports coverage")
)]
enum HtmlShown {
    Complete,
    Partial,
    /// A link keeps its text, but its destination gets no action.
    LostDestination,
    Unsupported,
}

/// The coverage and the URLs of each raw HTML node, by path.
type HtmlEffects = HashMap<NodePath, Vec<(HtmlShown, Vec<String>)>>;

/// Returns what the embedded PDF engine shows of each raw HTML node in
/// native mode. A failed pass returns nothing, so each raw node keeps its
/// loss.
#[cfg(feature = "reader-pdf")]
fn embedded_html(doc: &Pandoc, target: &str, context: &Context) -> HtmlEffects {
    use weavon_pdf::HtmlCoverage;
    let mut effects = HtmlEffects::new();
    if target != "embedded" {
        return effects;
    }
    let visited = weavon_pdf::visit_embedded_html(doc, context, &mut |path, coverage, urls| {
        let shown = match coverage {
            HtmlCoverage::Complete => HtmlShown::Complete,
            HtmlCoverage::Partial => HtmlShown::Partial,
            HtmlCoverage::LostDestination => HtmlShown::LostDestination,
            _ => HtmlShown::Unsupported,
        };
        let urls = urls.to_vec();
        effects.entry(path.clone()).or_default().push((shown, urls));
    });
    if visited.is_err() {
        effects.clear();
    }
    effects
}

#[cfg(not(feature = "reader-pdf"))]
fn embedded_html(_doc: &Pandoc, _target: &str, _context: &Context) -> HtmlEffects {
    HtmlEffects::new()
}

/// The facts of one image for the media check.
struct ImageRef {
    url: String,
    path: NodePath,
    location: Option<LossLocation>,
}

struct Walker<'a> {
    target: &'a str,
    profile: Profile,
    citations_processed: bool,
    spans: &'a SpanTable,
    sources: &'a SourceMap,
    events: Vec<LossEvent>,
    images: Vec<ImageRef>,
    html: HtmlEffects,
}

impl Walker<'_> {
    /// Returns the location of a node: its recorded span, else the first
    /// match of `needle` in the source text, else the span of the nearest
    /// recorded ancestor. Only the recorded span of the node is exact.
    fn locate(
        &self,
        path: &NodePath,
        kind: NodeKind,
        needle: Option<&str>,
    ) -> Option<LossLocation> {
        let exact = self
            .spans
            .entry(path)
            .filter(|entry| entry.kind.matches(kind))
            .and_then(|entry| self.sources.map_reader_span(entry.span));
        if let Some(span) = exact {
            return loss_location(self.sources, span, true);
        }
        if let Some(found) = needle.and_then(|needle| self.search(needle)) {
            return Some(found);
        }
        // A later step of the reader can wrap a node, for example an
        // implicit figure. The nearest recorded ancestor holds the node.
        ancestor_location(path, self.spans, self.sources)
    }

    /// Returns the range of the first match of the first line of `needle`
    /// in the source text.
    fn search(&self, needle: &str) -> Option<LossLocation> {
        let needle = needle.trim();
        let needle = needle.lines().next()?.trim();
        if needle.is_empty() {
            return None;
        }
        let text = self.sources.file_content(FileId(0))?;
        let start = text.find(needle)?;
        let span = ByteSpan::new(
            FileId(0),
            u32::try_from(start).ok()?,
            u32::try_from(start + needle.len()).ok()?,
        );
        loss_location(self.sources, span, false)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "each field of the loss event is a separate argument"
    )]
    fn emit(
        &mut self,
        path: &NodePath,
        kind: NodeKind,
        code: &str,
        severity: LossSeverity,
        category: LossCategory,
        message: String,
        subject: Option<String>,
        needle: Option<&str>,
    ) {
        let location = self.locate(path, kind, needle);
        let mut event = LossEvent::new(code, severity, category, LossOrigin::Target, message)
            .with_location(location);
        event.subject = subject;
        event.node_path = Some(path.clone());
        event.node_kind = Some(kind);
        self.events.push(event);
    }

    /// Reports a raw node that the target does not keep. The embedded PDF
    /// engine shows common raw HTML, so for it the coverage of the node
    /// decides the event, and the images of the node go to the media check.
    fn raw(&mut self, path: &NodePath, kind: NodeKind, format: &str, text: &str, block: bool) {
        let target = self.target;
        if keeps_raw(target, self.profile.raw, format) {
            return;
        }
        let mut shown = HtmlShown::Unsupported;
        for (coverage, urls) in self.html.remove(path).unwrap_or_default() {
            if coverage != HtmlShown::LostDestination {
                shown = coverage;
                let location = self.locate(path, kind, Some(text));
                for url in urls {
                    let path = path.clone();
                    let location = location.clone();
                    self.images.push(ImageRef {
                        url,
                        path,
                        location,
                    });
                }
                continue;
            }
            for url in urls {
                self.emit(
                    path,
                    kind,
                    "link-destination-dropped",
                    LossSeverity::Dropped,
                    LossCategory::Element,
                    weavon_ast::join_text!(
                        "the ",
                        target,
                        " writer drops the link destination ",
                        url,
                        " and keeps only its text"
                    ),
                    Some(url.clone()),
                    Some(&url),
                );
            }
        }
        let preview = preview(text);
        let (code, severity, message) = match (shown, block) {
            (HtmlShown::Complete, _) => return,
            (HtmlShown::Partial, true) => (
                "raw-block-degraded",
                LossSeverity::Degraded,
                format!("the {target} writer shows only a part of a raw {format} block: {preview}"),
            ),
            (HtmlShown::Partial, false) => (
                "raw-inline-degraded",
                LossSeverity::Degraded,
                format!("the {target} writer shows only a part of raw {format} text: {preview}"),
            ),
            (_, true) => (
                "raw-block-dropped",
                LossSeverity::Dropped,
                format!("the {target} writer drops a raw {format} block: {preview}"),
            ),
            (_, false) => (
                "raw-inline-dropped",
                LossSeverity::Dropped,
                format!("the {target} writer drops raw {format} text: {preview}"),
            ),
        };
        let category = LossCategory::RawContent;
        let subject = Some(format.to_owned());
        self.emit(
            path,
            kind,
            code,
            severity,
            category,
            message,
            subject,
            Some(text),
        );
    }

    fn metadata(
        &mut self,
        meta: &std::collections::BTreeMap<weavon_ast::Text, weavon_ast::MetaValue>,
    ) {
        if self.profile.metadata == MetadataSupport::All || meta.is_empty() {
            return;
        }
        let target = self.target;
        for key in meta.keys() {
            if self.profile.metadata == MetadataSupport::StandardOnly
                && (is_standard_metadata_key(key)
                    || target == "embedded" && is_embedded_pdf_metadata_key(key))
            {
                continue;
            }
            let location = self.search(&weavon_ast::join_text!(key, ":"));
            let event = LossEvent::new(
                "metadata-dropped",
                LossSeverity::Dropped,
                LossCategory::Element,
                LossOrigin::Target,
                weavon_ast::join_text!(
                    "the ",
                    target,
                    " writer drops the metadata field '",
                    key,
                    "'"
                ),
            )
            .with_subject(key.to_string())
            .with_location(location);
            self.events.push(event);
        }
    }

    fn visit(&mut self, path: &NodePath, node: NodeRef<'_>) -> bool {
        let target = self.target;
        let kind = node.kind();
        match node {
            NodeRef::Block(block) => match block {
                Block::RawBlock(raw) => self.raw(path, kind, raw.0.as_str(), &raw.1, true),
                Block::Header(header) => {
                    let attr = &header.1;
                    let auto_id = !attr.id.is_empty()
                        && (attr.id == auto_identifier(&header.2, Default::default())
                            || attr.id
                                == commonmark_auto_identifier(&header.2, Default::default()));
                    if auto_id {
                        if !attr.classes.is_empty() || !attr.attributes.is_empty() {
                            let explicit =
                                Attr::new("", attr.classes.clone(), attr.attributes.clone());
                            self.attributes(path, kind, &explicit, "Header");
                        }
                    } else {
                        self.attributes(path, kind, attr, "Header");
                    }
                }
                Block::CodeBlock(code) => {
                    self.attributes(path, kind, &code.0, "CodeBlock");
                    if self.profile.flattens_code_blocks {
                        self.emit(
                            path,
                            kind,
                            "formatting-flattened",
                            LossSeverity::Flattened,
                            LossCategory::Formatting,
                            weavon_ast::join_text!(
                                "the ",
                                target,
                                " writer flattens a code block to plain text"
                            ),
                            Some("code block".to_owned()),
                            None,
                        );
                    }
                }
                Block::DefinitionList(_) if self.profile.flattens_definition_lists => {
                    self.emit(
                        path,
                        kind,
                        "definition-list-degraded",
                        LossSeverity::Degraded,
                        LossCategory::Element,
                        weavon_ast::join_text!("the ", target, " writer has no definition lists: terms and definitions degrade to plain blocks"),
                        None,
                        None,
                    );
                }
                Block::Div(div) => self.attributes(path, kind, &div.0, "Div"),
                Block::Table(table) => {
                    self.attributes(path, kind, &table.attr, "Table");
                    self.table(path, kind, table);
                }
                Block::Figure(figure) if self.profile.flattens_figures => {
                    let attr = &figure.0;
                    if !figure.1.long.is_empty() || !attr_is_empty(attr) {
                        self.emit(
                            path,
                            kind,
                            "figure-flattened",
                            LossSeverity::Flattened,
                            LossCategory::Figure,
                            weavon_ast::join_text!("the ", target, " writer has no figures: the caption becomes plain text and the figure attributes go"),
                            None,
                            None,
                        );
                    }
                }
                _ => {}
            },
            NodeRef::Inline(inline) => self.inline(path, kind, inline, target),
            _ => {}
        }
        true
    }

    fn inline(&mut self, path: &NodePath, kind: NodeKind, inline: &Inline, target: &str) {
        match inline {
            Inline::RawInline(raw) => self.raw(path, kind, raw.0.as_str(), &raw.1, false),
            Inline::Span(span) => self.attributes(path, kind, &span.0, "Span"),
            Inline::Link(link) => {
                self.attributes(path, kind, &link.0, "Link");
                if self.profile.drops_links && !link.2.url.is_empty() {
                    self.emit(
                        path,
                        kind,
                        "link-destination-dropped",
                        LossSeverity::Dropped,
                        LossCategory::Element,
                        format!(
                            "the {target} writer drops the link destination {} and keeps only its text",
                            link.2.url
                        ),
                        Some(link.2.url.to_string()),
                        Some(&link.2.url),
                    );
                }
            }
            Inline::Code(code) => {
                self.attributes(path, kind, &code.0, "Code");
                if self.profile.plain_styles.contains(&kind) {
                    self.emit(
                        path,
                        kind,
                        "formatting-flattened",
                        LossSeverity::Flattened,
                        LossCategory::Formatting,
                        format!(
                            "the {target} writer has no {} style: the text stays plain",
                            style_name(kind)
                        ),
                        Some(style_name(kind).to_owned()),
                        None,
                    );
                }
            }
            Inline::Math(_, tex) if self.profile.math_as_text => {
                self.emit(
                    path,
                    kind,
                    "math-degraded",
                    LossSeverity::Degraded,
                    LossCategory::Math,
                    format!(
                        "the {target} writer writes the TeX math {} as text",
                        preview(tex)
                    ),
                    Some(tex.to_string()),
                    None,
                );
            }
            Inline::Note(_) if self.profile.flattens_notes => self.emit(
                path,
                kind,
                "note-flattened",
                LossSeverity::Flattened,
                LossCategory::Note,
                weavon_ast::join_text!(
                    "the ",
                    target,
                    " writer has no footnotes: the note becomes text"
                ),
                None,
                None,
            ),
            Inline::Cite(cite) if !self.citations_processed && !self.profile.keeps_citations => {
                let keys: Vec<String> = cite
                    .0
                    .iter()
                    .map(|c| weavon_ast::join_text!("@", c.id))
                    .collect();
                self.emit(
                    path,
                    kind,
                    "citation-flattened",
                    LossSeverity::Flattened,
                    LossCategory::Citation,
                    format!(
                        "the citation {} stays as its source text in {target} (use --citeproc to format it)",
                        keys.join("; ")
                    ),
                    Some(keys.join(";")),
                    None,
                );
            }
            Inline::Image(image) => {
                let url = image.2.url.to_string();
                if self.profile.drops_images {
                    self.emit(
                        path,
                        kind,
                        "image-dropped",
                        LossSeverity::Dropped,
                        LossCategory::Image,
                        weavon_ast::join_text!(
                            "the ",
                            target,
                            " writer drops the image ",
                            url,
                            " and keeps only its alternative text"
                        ),
                        Some(url.clone()),
                        None,
                    );
                } else {
                    self.attributes(path, kind, &image.0, "Image");
                }
                let location = self.locate(path, kind, None);
                self.images.push(ImageRef {
                    url,
                    path: path.clone(),
                    location,
                });
            }
            Inline::Emph(_)
            | Inline::Strong(_)
            | Inline::Strikeout(_)
            | Inline::Underline(_)
            | Inline::Superscript(_)
            | Inline::Subscript(_)
            | Inline::SmallCaps(_)
                if self.profile.plain_styles.contains(&kind) =>
            {
                self.emit(
                    path,
                    kind,
                    "formatting-flattened",
                    LossSeverity::Flattened,
                    LossCategory::Formatting,
                    format!(
                        "the {target} writer has no {} style: the text stays plain",
                        style_name(kind)
                    ),
                    Some(style_name(kind).to_owned()),
                    None,
                );
            }
            _ => {}
        }
    }

    fn attributes(&mut self, path: &NodePath, kind: NodeKind, attr: &Attr, name: &str) {
        if !self.profile.drops_attributes || attr_is_empty(attr) {
            return;
        }
        let kept = |key: &str| self.profile.keeps_custom_style && key == "custom-style";
        let lost_keys: Vec<&str> = attr
            .attributes
            .iter()
            .map(|(key, _)| key.as_str())
            .filter(|key| !kept(key))
            .collect();
        if attr.id.is_empty() && attr.classes.is_empty() && lost_keys.is_empty() {
            return;
        }
        let mut parts = Vec::new();
        if !attr.id.is_empty() {
            parts.push(weavon_ast::join_text!("#", attr.id));
        }
        parts.extend(
            attr.classes
                .iter()
                .map(|class| weavon_ast::join_text!(".", class)),
        );
        parts.extend(lost_keys.iter().map(|key| weavon_ast::join_text!(key, "=")));
        let target = self.target;
        self.emit(
            path,
            kind,
            "attributes-flattened",
            LossSeverity::Flattened,
            LossCategory::Attributes,
            format!(
                "the {target} writer drops the attributes {{{}}} of a {name}; its content stays",
                parts.join(" ")
            ),
            Some(parts.join(" ")),
            None,
        );
    }

    fn table(&mut self, path: &NodePath, kind: NodeKind, table: &Table) {
        if !self.profile.simple_tables {
            return;
        }
        let rows = table
            .head
            .rows
            .iter()
            .chain(
                table
                    .bodies
                    .iter()
                    .flat_map(|body| body.head.iter().chain(&body.body)),
            )
            .chain(&table.foot.rows);
        let mut merged = 0usize;
        let mut block_cells = 0usize;
        for cell in rows.flat_map(|row| &row.cells) {
            if cell.row_span > 1 || cell.col_span > 1 {
                merged += 1;
            }
            let simple = match cell.content.as_slice() {
                [] => true,
                [one] => matches!(one, Block::Plain(_) | Block::Para(_)),
                _ => false,
            };
            if !simple {
                block_cells += 1;
            }
        }
        let target = self.target;
        let mut problems = Vec::new();
        if merged > 0 {
            problems.push(weavon_ast::join_text!(merged, " merged cell(s)"));
        }
        if table.head.rows.len() > 1 {
            problems.push(weavon_ast::join_text!(table.head.rows.len(), " head rows"));
        }
        if !table.caption.long.is_empty() && !self.profile.keeps_table_captions {
            problems.push("a table caption".to_owned());
        }
        if block_cells > 0 {
            problems.push(weavon_ast::join_text!(
                block_cells,
                " cell(s) with block content"
            ));
        }
        if problems.is_empty() {
            return;
        }
        self.emit(
            path,
            kind,
            "table-degraded",
            LossSeverity::Degraded,
            LossCategory::Table,
            format!(
                "the {target} writer has only simple tables, so the table structure degrades: {}",
                problems.join(", ")
            ),
            None,
            None,
        );
    }
}

/// Returns the events of the local images that are in none of the media
/// folders. A host without file access gives no event.
fn missing_media(
    images: &[ImageRef],
    dirs: &[String],
    target: &str,
    embeds_local_media: bool,
    context: &mut Context,
) -> Vec<LossEvent> {
    let mut events = Vec::new();
    let mut checked = std::collections::HashSet::new();
    for image in images {
        let url = image.url.as_str();
        if url.is_empty() || url.starts_with(['#', '/']) || has_scheme(url) {
            continue;
        }
        let path = url.split(['?', '#']).next().unwrap_or(url);
        if path.is_empty() || !checked.insert(path.to_owned()) {
            continue;
        }
        let decoded = percent_decode(path);
        // The reader put an embedded image, for example of a DOCX or an
        // EPUB file, in the media bag. It is not a file on the disk.
        if [url, path, decoded.as_str()]
            .iter()
            .any(|key| context.media.get(key).is_some())
        {
            continue;
        }
        let mut missing = true;
        for dir in dirs {
            match context.host().path_kind(&join_path(dir, &decoded), true) {
                Ok(PathKind::Missing) => {}
                // A host without file access cannot tell, so the image is not
                // reported.
                Ok(_) | Err(_) => {
                    missing = false;
                    break;
                }
            }
        }
        if missing {
            let (severity, message) = if embeds_local_media {
                (
                    LossSeverity::Dropped,
                    weavon_ast::join_text!(
                        "the image file ",
                        path,
                        " is missing, so the output cannot show the image"
                    ),
                )
            } else {
                (
                    LossSeverity::Degraded,
                    weavon_ast::join_text!(
                        "the local image file ",
                        path,
                        " was not found, though the ",
                        target,
                        " output keeps the image reference"
                    ),
                )
            };
            let mut event = LossEvent::new(
                "media-missing",
                severity,
                LossCategory::Media,
                LossOrigin::Reader,
                message,
            )
            .with_subject(url.to_owned())
            .with_location(image.location.clone());
            event.node_path = Some(image.path.clone());
            event.node_kind = Some(NodeKind::Image);
            events.push(event);
        }
    }
    events
}

fn is_standard_metadata_key(key: &str) -> bool {
    weavon_ast::is_name!(
        key,
        "title"
            | "subtitle"
            | "author"
            | "date"
            | "abstract"
            | "abstract-title"
            | "keywords"
            | "description"
            | "subject"
            | "lang"
            | "dir"
            | "pagetitle"
            | "title-prefix"
            | "toc-title"
            | "bibliography"
            | "csl"
            | "nocite"
            | "reference-section-title"
            | "link-citations"
            | "suppress-bibliography"
    )
}

/// Returns `true` for a metadata field that the embedded PDF engine reads
/// as a setting.
fn is_embedded_pdf_metadata_key(key: &str) -> bool {
    weavon_ast::is_name!(
        key,
        "pdf-align"
            | "pdf-bates"
            | "pdf-columns"
            | "pdf-css"
            | "pdf-fallback"
            | "pdf-font"
            | "pdf-microtype"
            | "pdf-notes"
            | "notes"
            | "endnotes"
            | "pdf-preset"
            | "pdf-standard"
            | "pdf-watermark"
            | "mainfont"
            | "monofont"
            | "CJKmainfont"
            | "papersize"
            | "geometry"
            | "margin"
            | "fontsize"
            | "pagestyle"
            | "header-includes"
            | "columns"
            | "microtype"
            | "protrusion"
            | "expansion"
            | "font-expansion"
            | "hyphenate"
            | "hyphens"
            | "text-align"
            | "line-break"
            | "word-break"
            | "text-autospace"
            | "text-spacing-trim"
            | "hanging-punctuation"
            | "toc"
            | "table-of-contents"
            | "toc-depth"
            | "number-sections"
            | "numbersections"
            | "weavon-suppress-title"
    )
}

fn attr_is_empty(attr: &Attr) -> bool {
    attr.id.is_empty() && attr.classes.is_empty() && attr.attributes.is_empty()
}

fn style_name(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Emph => "emphasis",
        NodeKind::Strong => "strong emphasis",
        NodeKind::Code => "inline code",
        NodeKind::Strikeout => "strikeout",
        NodeKind::Underline => "underline",
        NodeKind::Superscript => "superscript",
        NodeKind::Subscript => "subscript",
        NodeKind::SmallCaps => "small caps",
        _ => "text",
    }
}

/// Returns the first 40 characters of the first line of a text.
fn preview(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or_default();
    let mut out: String = line.chars().take(40).collect();
    if line.chars().count() > 40 || text.trim().lines().nth(1).is_some() {
        out.push_str("...");
    }
    out
}
