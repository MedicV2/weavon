use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;
mod blocks;
mod collab;
mod inlines;
mod language;
mod limits;
mod media;
pub(crate) mod metadata;
mod notes;
mod numbering;
mod package;
mod styles;
mod tables;
mod xml;

#[cold]
#[inline(never)]
pub(crate) fn parse_err(msg: &str) -> weavon_core::Error {
    weavon_core::Error::Parse(msg.into_text())
}

#[cold]
#[inline(never)]
pub(crate) fn parse_err_fmt(args: std::fmt::Arguments<'_>) -> weavon_core::Error {
    weavon_core::Error::Parse(args.to_string().into_text())
}

#[cfg(test)]
mod default_styles_tests;
#[cfg(test)]
mod list_item_tests;
#[cfg(test)]
mod media_type_tests;
#[cfg(test)]
mod table_structure_tests;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use crate::Result;
use weavon_archive::media::sha1_hex;
use weavon_archive::opc::Relationship;
use weavon_ast::{Block, Inline, Pandoc};
use weavon_core::shared::{archive_timestamp, stringify_meta};
use weavon_core::{
    BinaryWriter, BlockHash, Context, Extension, OfficeFamily, OfficeShadow, WriterOptions,
    hash_block,
};
use weavon_highlight::Registry;

use self::xml::{Budget, Xml};

pub(crate) const CORE_PROPERTY_SEPARATORS: &[(&str, &str)] = &[
    ("title", ""),
    ("author", "; "),
    ("description", ""),
    ("lang", ""),
    ("subject", ""),
    ("keywords", ", "),
];

pub(crate) struct DocxWriter;

impl BinaryWriter for DocxWriter {
    fn renders_template(&self) -> bool {
        true
    }

    fn write(
        &self,
        doc: &Pandoc,
        options: &WriterOptions,
        context: &mut Context,
    ) -> weavon_core::Result<Vec<u8>> {
        limits::validate_depth(doc, context.limits.max_nesting_depth)?;
        let native = context.compat_mode().is_native();
        let replay = if native {
            context
                .office_shadow
                .as_ref()
                .filter(|shadow| shadow.family == OfficeFamily::Docx)
                .map(|shadow| Replay {
                    shadow: shadow.clone(),
                    used: Vec::new(),
                })
        } else {
            None
        };
        if let Some(replay) = &replay
            && options.reference_doc.is_none()
            && options.template.is_none()
            && !options.number_sections
            && !options.table_of_contents
            && !metadata::meta_truthy(&doc.meta, "toc")
            && !options.list_of_figures
            && !metadata::meta_truthy(&doc.meta, "lof")
            && !options.list_of_tables
            && !metadata::meta_truthy(&doc.meta, "lot")
            && replay
                .shadow
                .blocks
                .contains_key(&crate::shadow::document_hash(doc))
        {
            let stamp = archive_timestamp(context);
            return package::write_source(&replay.shadow, context, stamp).map_err(Into::into);
        }
        let reference = match &replay {
            Some(replay) => package::Reference::from_shadow(&replay.shadow.package, context)?,
            None => package::Reference::load(options, context)?,
        };
        let clock = archive_timestamp(context);
        let budget = Budget::new(reference.remaining_bytes(context));
        let (relations, next_id) = reference.document_relationships();
        let part_links = reference.source_links();
        let native_features = native || options.native_features;
        let criticmarkup = options.extensions.contains(Extension::XCriticmarkup);
        let collab = collab::Collab::new(
            native_features,
            native_features || criticmarkup,
            native_features || criticmarkup,
            context.source_date_epoch().map(metadata::iso_time),
            native_features
                .then(|| doc.meta.0.get("default-table-style").map(stringify_meta))
                .flatten()
                .filter(|name| !name.is_empty())
                .map(weavon_ast::Text::into_string),
        );
        let live_citations =
            native
                && (options.variables.0.contains_key("docx-live-fields")
                    || doc.meta.0.get("docx-live-fields").is_some_and(|value| {
                        !matches!(value, weavon_ast::MetaValue::MetaBool(false))
                    }));
        let citation_items = if live_citations {
            crate::csl::sources(&doc.meta, context)
        } else {
            HashMap::new()
        };
        let lang = match options.variables.0.get("lang") {
            Some(weavon_templates::Val::Simple(value)) => Some(value.render(None)),
            Some(weavon_templates::Val::Bool(_)) => None,
            _ => doc
                .meta
                .0
                .get("lang")
                .map(|value| stringify_meta(value).into_string()),
        };
        let mut renderer = Renderer {
            options,
            context,
            styles: styles::Styles::new(
                reference.styles.as_ref(),
                options,
                &budget,
                native,
                lang.as_deref(),
            )?,
            numbering: numbering::Numbering::new(
                reference.numbering.as_ref().filter(|_| replay.is_some()),
            ),
            registry: styles::registry(options)?,
            notes: budget.xml(),
            comments: budget.xml(),
            budget,
            relations,
            next_id,
            links: HashMap::new(),
            part_links,
            link_part: LinkPart::Document,
            has_comment_links: false,
            updated_comment_ids: Vec::new(),
            comment_ids: Vec::new(),
            used_comment_ids: Vec::new(),
            media: Vec::new(),
            media_index: HashMap::new(),
            fetched: HashMap::new(),
            svg_copies: HashMap::new(),
            inherited_parts: reference.part_names(),
            source_bookmarks: reference.source_bookmarks(),
            source_comments: reference.source_comments(),
            first: true,
            table_cells: 0,
            headings: [0; 10],
            figure_count: 0,
            table_count: 0,
            width: reference.text_width(),
            page_points: reference.page_points(),
            figure_scales: Vec::new(),
            collab,
            ids: reference.word_ids(),
            native,
            replay,
            live_citations,
            citation_items,
            citation_count: 0,
            cross_refs: if live_citations {
                cross_refs(&doc.blocks, options)
            } else {
                Vec::new()
            },
            caption_bookmarks: HashMap::new(),
            used_bookmarks: HashSet::new(),
            ref_targets: HashSet::new(),
        };
        if native {
            renderer.plan_bookmarks(&doc.blocks);
        } else {
            renderer.prepare_media(doc);
        }
        let document = renderer.document(doc, &reference.section)?;
        renderer
            .finish(reference, document, &doc.meta, clock)
            .map_err(Into::into)
    }
}

#[derive(Clone, Copy)]
enum LinkPart {
    Footnotes,
    Comments,
    Document,
}

struct PartLinks {
    next_id: u64,
    ids: HashMap<String, u64>,
    relations: Vec<Relationship>,
}

impl PartLinks {
    fn new(next_id: u64) -> Self {
        Self {
            next_id,
            ids: HashMap::new(),
            relations: Vec::new(),
        }
    }
}

struct Renderer<'a> {
    options: &'a WriterOptions,
    context: &'a mut Context,
    budget: Budget,
    styles: styles::Styles,
    numbering: numbering::Numbering,
    registry: Cow<'static, Registry>,
    notes: Xml,
    comments: Xml,
    relations: Vec<Relationship>,
    next_id: u64,
    links: HashMap<String, u64>,
    part_links: Option<[PartLinks; 2]>,
    link_part: LinkPart,
    has_comment_links: bool,
    updated_comment_ids: Vec<u64>,
    comment_ids: Vec<(String, u64)>,
    used_comment_ids: Vec<u64>,
    media: Vec<(String, media::Image)>,
    /// The index in `media` of the first item with each key.
    media_index: HashMap<String, usize>,
    /// The images that compat mode fetched before it rendered.
    fetched: HashMap<String, media::Fetched>,
    /// The PNG copy of each SVG image that compat mode converted.
    svg_copies: HashMap<String, Option<Vec<u8>>>,
    inherited_parts: HashSet<String>,
    source_bookmarks: HashSet<String>,
    source_comments: Vec<(u64, String)>,
    first: bool,
    table_cells: usize,
    headings: [i64; 10],
    figure_count: usize,
    table_count: usize,
    width: i64,
    /// Compat mode: the text width in points for images.
    page_points: i64,
    /// Compat mode: the factor `1 / blocks` of each enclosing figure with
    /// more than one block, from the outermost one.
    figure_scales: Vec<f64>,
    collab: collab::Collab,
    ids: IdAllocator,
    native: bool,
    replay: Option<Replay>,
    /// Native mode with `docx-live-fields`: live citation, `REF` and `SEQ`
    /// fields.
    live_citations: bool,
    /// The CSL JSON and the Zotero URIs of each reference in the metadata,
    /// by `id`, for live citation fields.
    citation_items: HashMap<String, crate::csl::Source>,
    /// The number of live citation fields so far.
    citation_count: usize,
    /// With live fields: the identifiers that an internal link can refer to
    /// with a `REF` field.
    cross_refs: Vec<(String, CrossRef)>,
    /// Native mode: the name of the bookmark around the caption label of
    /// each figure or table, by identifier. A `REF` field to the figure or
    /// table uses this bookmark.
    caption_bookmarks: HashMap<String, String>,
    /// Native mode: the bookmark names of the identifiers of the document
    /// and of the caption labels, so that a new name is not one of them.
    used_bookmarks: HashSet<String>,
    /// Native mode: the bookmarks of the `REF` and `PAGEREF` fields of the
    /// document. A caption that starts with such a bookmark gets its label
    /// again, because the field shows the label.
    ref_targets: HashSet<String>,
}

/// The target of a live `REF` field.
enum CrossRef {
    /// A figure or a table with a numbered caption. The field shows the
    /// caption label, for example `Figure 1`, from the bookmark of
    /// [`Renderer::caption_bookmarks`].
    Caption,
    /// A heading. The field shows the heading text, or when section
    /// numbering is enabled, a numbered section reference such as `sec. 1`.
    Heading {
        text: weavon_ast::Text,
        number: Option<String>,
        raw_number: Option<String>,
    },
    /// A bookmarked target such as an equation (`eq:*`), div, or image.
    Bookmark,
}

/// Returns the figures, tables, equations, and headings that a live `REF`
/// field can target, by identifier.
fn cross_refs(blocks: &[Block], options: &WriterOptions) -> Vec<(String, CrossRef)> {
    struct Finder<'a> {
        options: &'a WriterOptions,
        headings: [i64; 10],
        refs: Vec<(String, CrossRef)>,
    }
    impl Finder<'_> {
        fn push(&mut self, id: &str, target: CrossRef) {
            if !id.is_empty() && !self.refs.iter().any(|(k, _)| k == id) {
                self.refs.push((id.to_owned(), target));
            }
        }
    }
    impl weavon_ast::walk::Visitor for Finder<'_> {
        fn block(&mut self, block: &Block) {
            match block {
                Block::Figure(b) if !b.1.long.is_empty() => {
                    self.push(&b.0.id, CrossRef::Caption);
                }
                Block::Figure(b) if b.0.id.starts_with("fig:") => {
                    self.push(&b.0.id, CrossRef::Bookmark);
                }
                Block::Table(table) if !table.caption.long.is_empty() => {
                    self.push(&table.attr.id, CrossRef::Caption);
                }
                Block::Table(table) if table.attr.id.starts_with("tbl:") => {
                    self.push(&table.attr.id, CrossRef::Bookmark);
                }
                Block::Div(b) if b.0.id.starts_with("eq:") || b.0.id.starts_with("tbl:") => {
                    self.push(&b.0.id, CrossRef::Bookmark);
                }
                Block::Header(b) => {
                    let level = b.0.clamp(1, 10) as usize;
                    let (number, raw_number) = if self.options.number_sections
                        && !b.1.has_class("unnumbered")
                        && !b.1.has_class("-")
                    {
                        self.headings[level - 1] = self.headings[level - 1].saturating_add(1);
                        self.headings[level..].fill(0);
                        let mut number = String::new();
                        let mut raw = String::new();
                        for (index, value) in self.headings[..level].iter().enumerate() {
                            if index > 0 {
                                number.push('.');
                                raw.push('.');
                            }
                            let offset = self
                                .options
                                .number_offset
                                .get(index)
                                .copied()
                                .unwrap_or_default();
                            let _ = write!(number, "{}", value.saturating_add(offset));
                            let _ = write!(raw, "{value}");
                        }
                        let raw_number = (raw != number).then_some(raw);
                        (Some(number), raw_number)
                    } else {
                        (None, None)
                    };
                    self.push(
                        &b.1.id,
                        CrossRef::Heading {
                            text: weavon_core::shared::stringify(&b.2),
                            number,
                            raw_number,
                        },
                    );
                }
                _ => {}
            }
        }

        fn inline(&mut self, inline: &Inline) {
            match inline {
                Inline::Span(b) if b.0.id.starts_with("eq:") => {
                    self.push(&b.0.id, CrossRef::Bookmark);
                }
                Inline::Image(b) if b.0.id.starts_with("fig:") => {
                    self.push(&b.0.id, CrossRef::Bookmark);
                }
                _ => {}
            }
        }
    }
    let mut finder = Finder {
        options,
        headings: [0; 10],
        refs: Vec::new(),
    };
    for block in blocks {
        weavon_ast::walk::Walkable::query(block, &mut finder);
    }
    finder.refs
}

impl Renderer<'_> {
    fn depth(&self, depth: usize) -> Result<()> {
        if depth >= self.context.limits.max_nesting_depth {
            return Err(parse_err("DOCX content is nested too deeply.").into());
        }
        self.budget.check()
    }

    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn word_id(&mut self) -> u64 {
        if self.native {
            self.ids.next()
        } else {
            self.id()
        }
    }

    fn relation(&mut self, id: u64, kind: &str, target: &str, external: bool) -> Result<()> {
        if self.relations.len() >= self.context.limits.max_archive_entries {
            return Err(parse_err("DOCX relationship limit exceeded.").into());
        }
        self.budget.charge(target.len().saturating_add(128))?;
        self.relations
            .push(package::relationship(id, kind, target, external));
        Ok(())
    }

    fn hyperlink_id(&mut self, target: &str) -> Result<u64> {
        if let Some(links) = self
            .part_links
            .as_mut()
            .and_then(|parts| parts.get_mut(self.link_part as usize))
        {
            if let Some(&id) = links.ids.get(target) {
                return Ok(id);
            }
            if links.relations.len() >= self.context.limits.max_archive_entries {
                return Err(parse_err("DOCX relationship limit exceeded.").into());
            }
            self.budget.charge(target.len().saturating_add(128))?;
            let id = links.next_id;
            links.next_id = id
                .checked_add(1)
                .ok_or_else(|| parse_err("DOCX relationship ID limit exceeded."))?;
            links
                .relations
                .push(package::relationship(id, "hyperlink", target, true));
            links.ids.insert(target.to_owned(), id);
            return Ok(id);
        }

        if matches!(self.link_part, LinkPart::Comments) {
            self.has_comment_links = true;
        }
        if let Some(&id) = self.links.get(target) {
            return Ok(id);
        }
        let id = self.id();
        self.relation(id, "hyperlink", target, true)?;
        self.links.insert(target.to_owned(), id);
        Ok(id)
    }

    fn bookmark_target(&self, name: &str) -> String {
        if self.source_bookmarks.contains(name) {
            name.to_owned()
        } else {
            bookmark_name(name)
        }
    }

    /// Native mode: records the bookmark name of each identifier, and
    /// plans the name of the bookmark around each caption label. A caption
    /// that starts with anchors uses the first anchor. Another caption gets
    /// `ref_` and its identifier, with a number when a heading or another
    /// element has that bookmark name already: `ref_sales_2`.
    fn plan_bookmarks(&mut self, blocks: &[Block]) {
        struct Plan {
            ids: Vec<String>,
            captions: Vec<(String, Option<String>)>,
            ref_targets: HashSet<String>,
        }
        impl weavon_ast::walk::Visitor for Plan {
            fn block(&mut self, block: &Block) {
                let caption = match block {
                    Block::Figure(b) => Some((&b.0.id, &b.1)),
                    Block::Table(table) => Some((&table.attr.id, &table.caption)),
                    _ => None,
                };
                if let Some((id, caption)) = caption
                    && !id.is_empty()
                    && !caption.long.is_empty()
                {
                    let anchor = tables::caption_anchors(caption)
                        .first()
                        .map(|a| (*a).to_owned());
                    self.captions.push((id.to_string(), anchor));
                }
                if let Some(id) = block_id(block)
                    && !id.is_empty()
                {
                    self.ids.push(id.to_owned());
                }
            }
            fn inline(&mut self, inline: &Inline) {
                if let Inline::Span(b) = inline
                    && b.0.has_class("word-field")
                    && let Some((_, name, _)) = b.0.get("instruction").and_then(inlines::ref_target)
                {
                    self.ref_targets.insert(name.to_owned());
                }
                let id = match inline {
                    Inline::Span(b) => &b.0.id,
                    Inline::Link(b) | Inline::Image(b) => &b.0.id,
                    Inline::Code(b) => &b.0.id,
                    _ => return,
                };
                if !id.is_empty() {
                    self.ids.push(id.to_string());
                }
            }
        }
        let mut plan = Plan {
            ids: Vec::new(),
            captions: Vec::new(),
            ref_targets: HashSet::new(),
        };
        for block in blocks {
            weavon_ast::walk::Walkable::query(block, &mut plan);
        }
        for id in &plan.ids {
            let name = self.bookmark_target(id);
            self.used_bookmarks.insert(name);
        }
        for (id, anchor) in plan.captions {
            let name = match anchor {
                Some(anchor) => anchor,
                None => self.unique_bookmark(&weavon_ast::join_text!("ref_", id)),
            };
            self.caption_bookmarks.entry(id).or_insert(name);
        }
        self.ref_targets = plan.ref_targets;
    }

    /// Returns `base`, or `base` with a number, so that its bookmark name
    /// is new in the document, and records the bookmark name.
    fn unique_bookmark(&mut self, base: &str) -> String {
        let mut name = base.to_owned();
        let mut number = 1usize;
        while !self.used_bookmarks.insert(self.bookmark_target(&name)) {
            number += 1;
            name = weavon_ast::join_text!(base, "_", number);
        }
        name
    }

    fn bookmark(&mut self, out: &mut Xml, name: &str) -> Option<u64> {
        if name.is_empty() {
            return None;
        }
        let id = self.word_id();
        let _ = write!(out, "<w:bookmarkStart w:id=\"{id}\" w:name=\"");
        out.escaped(&self.bookmark_target(name));
        out.raw("\" />");
        Some(id)
    }
}

impl Renderer<'_> {
    /// Starts a bookmark that surrounds whole blocks: a top-level element.
    fn block_bookmark(&mut self, out: &mut Xml, name: &str) -> Option<u64> {
        if !name.is_empty() {
            out.element();
        }
        self.bookmark(out, name)
    }
}

struct IdAllocator {
    next: u64,
    remapped: Vec<((package::IdKind, u64), u64)>,
}

impl IdAllocator {
    fn new(first: u64, collisions: &[(package::IdKind, u64)]) -> Self {
        let mut remapped = Vec::with_capacity(collisions.len());
        for (index, &key) in collisions.iter().enumerate() {
            let new_id = first + index as u64;
            if let Some(slot) = remapped.iter_mut().find(|(k, _)| *k == key) {
                slot.1 = new_id;
            } else {
                remapped.push((key, new_id));
            }
        }
        Self {
            next: first + collisions.len() as u64,
            remapped,
        }
    }

    fn next(&mut self) -> u64 {
        let id = self.next;
        self.next += 1;
        id
    }

    fn replay<'a>(&self, xml: &'a str) -> Cow<'a, str> {
        if self.remapped.is_empty() {
            return Cow::Borrowed(xml);
        }
        let mut updated = String::new();
        let mut end = 0;
        package::for_each_word_id(xml, &mut |kind, id, value| {
            if let Some((_, new)) = kind.and_then(|kind| {
                self.remapped
                    .iter()
                    .find(|&&((k, old), _)| k == kind && old == id)
            }) {
                updated.push_str(xml.at(end..value.start));
                let _ = write!(updated, "{new}");
                end = value.end;
            }
        });
        if end == 0 {
            Cow::Borrowed(xml)
        } else {
            updated.push_str(xml.at(end..));
            Cow::Owned(updated)
        }
    }
}

struct Replay {
    shadow: OfficeShadow,
    used: Vec<(BlockHash, usize)>,
}

impl Replay {
    fn block(&mut self, block: &Block) -> Option<Arc<str>> {
        let hash = hash_block(block);
        let originals = self.shadow.blocks.get(&hash)?;
        let index = if let Some((_, count)) = self.used.iter_mut().find(|(h, _)| *h == hash) {
            let i = *count;
            *count += 1;
            i
        } else {
            self.used.push((hash, 1));
            0
        };
        let xml = Arc::clone(originals.get(index)?);
        Some(xml)
    }
}

/// Returns the identifier of a block with attributes.
fn block_id(block: &Block) -> Option<&str> {
    match block {
        Block::Header(b) => Some(&b.1.id),
        Block::Div(b) => Some(&b.0.id),
        Block::Figure(b) => Some(&b.0.id),
        Block::CodeBlock(b) => Some(&b.0.id),
        Block::Table(table) => Some(&table.attr.id),
        _ => None,
    }
}

fn bookmark_name(name: &str) -> String {
    if name.chars().count() < 40 && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
        weavon_ast::join_text!("_", name)
    } else {
        let hash = sha1_hex(name.as_bytes());
        weavon_ast::join_text!("_", &hash[1..])
    }
}
