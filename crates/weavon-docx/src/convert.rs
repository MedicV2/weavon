//! Main DOCX-to-Pandoc AST conversion pipeline.

use weavon_ast::slicing::{EditExt as _, SliceExt as _};
use weavon_core::shared::{IntoText, text_from};
mod blocks;
mod body_stream;
mod document;
mod fast;
mod fields;
mod formatting;
mod package;
mod parts;
mod runs;
mod scene;
mod tables;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use crate::Result;
use weavon_archive::opc::resolve_target;
use weavon_archive::xml::{XmlBudget, XmlError, XmlParseError};
use weavon_archive::zip::{Archive, ArchiveError, ArchiveLimits, ArchiveOpenError};
use weavon_ast::{Attr, Block, Inline, MathType, MetaValue, Pandoc, Table, Target, Text};
use weavon_core::{
    Context, Error, Extension, OfficeFamily, OfficeShadow, ReaderOptions, SourcePackage,
    TrackChanges,
};
use weavon_scene::tree::PandocCell;

use self::blocks::{is_caption_style, is_source_code_style};
use self::body_stream::BodyStream;
use self::document::{
    apply_identifiers_and_bookmarks, drop_unmatched_comment_ends, extract_metadata,
    join_change_spans, nest_comment_ends,
};
use self::fields::is_caption_label;
use self::formatting::{flatten_code_inlines, push_text_tokens, trim_para_edges_in_place};
use self::package::{
    DocParts, PartSource, has_revisions, main_part_path, map_open_error, map_read_error,
    map_xml_error, optional_part, record_shadow, snapshot_package,
};
use self::parts::{
    CommentsPart, NoteKind, NotesPart, PartRels, PartScope, choose_alternate_content, is_vml_rule,
    load_comments_part, load_notes_part, load_optional_part, load_optional_part_bytes,
    load_part_rels, main_child_part, parse_relationships,
};
use self::runs::{RawInline, RunAtom, RunMode, make_change_span, parse_change_info};
use self::scene::SceneFill;
use crate::ns::DocxNs;
use crate::numbering::Numbering;
use crate::omml::{omml_fast_runs_to_tex, omml_to_tex};
use crate::styles::{FastRunStyle, ParaProps, StyleNames, StyleSheet, heading_info};
use crate::xml::{
    Arena, BodySink, CompactDoc, ElemRef, FastLink, FastParaView, FastRun, FastTableCell,
    FastTableRow, FastTableView, FastText, FastTextKind, KnownTag, StreamError, SymId,
    stream_docx_body,
};

const DOC_ERROR: &str = "couldn't parse docx file: DocxError";
const DEFAULT_PAGE_WIDTH: f64 = 9360.0;

fn relationship_base(main_part: &str, native: bool) -> String {
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> takes the relationships of the main part from `word/_rels/`
    // and resolves their targets against `word/`, wherever the main part is.
    if native {
        main_part.to_owned()
    } else {
        weavon_ast::join_text!("word/", main_part.rsplit('/').next().unwrap_or(main_part))
    }
}

/// Reads a DOCX binary archive into a [`Pandoc`] document.
pub(crate) fn read_docx(
    bytes: &[u8],
    options: &ReaderOptions,
    context: &mut Context,
) -> weavon_core::Result<Pandoc> {
    if bytes.len() as u64 > context.limits.max_input_size {
        return Err(Error::Parse(
            weavon_ast::join_text!(
                "DOCX input size ",
                bytes.len(),
                " exceeds limit of ",
                context.limits.max_input_size,
                " bytes"
            )
            .into_text(),
        ));
    }

    let mode = context.compat_mode();
    let mut zip = Archive::open_in_mode(bytes, ArchiveLimits::from_limits(&context.limits), mode)
        .map_err(|err| {
        err.native_refusal("DOCX", mode)
            .unwrap_or_else(|| map_open_error(err))
    })?;
    let source = snapshot_package(&mut zip, context)?;
    let mut archive = match &source {
        Some(source) => PartSource::Snapshot(source),
        None => PartSource::Zip(Box::new(zip)),
    };
    let xml_budget = XmlBudget::for_document(context);

    let main_part = main_part_path(&mut archive, &xml_budget)?;

    let native = mode.is_native();
    let rels_part = relationship_base(&main_part, native);
    let doc_rels = load_part_rels(&mut archive, &rels_part, &xml_budget)?;
    let parts = DocParts::load(&mut archive, &rels_part, &doc_rels, native, &xml_budget)?;

    let main_bytes = archive
        .read(&main_part)
        .map_err(map_read_error)?
        .ok_or_else(|| Error::Some(DOC_ERROR.into_text()))?;

    let native_features = native || options.native_features;
    // Accept and reject modes must regenerate revision-bearing documents.
    // Replaying the package could also restore revisions outside the body.
    let shadow = source
        .as_ref()
        .filter(|source| {
            options.track_changes == TrackChanges::AllChanges || !has_revisions(source, &main_part)
        })
        .map(|source| OfficeShadow::new(OfficeFamily::Docx, Arc::clone(source)));
    let replay = shadow.is_some();
    let scene = context.capture_scene().then(|| {
        SceneFill::new(
            &mut archive,
            &rels_part,
            &doc_rels,
            &xml_budget,
            options.track_changes,
            context.conversion_limits().max_xml_memory,
        )
    });
    let collect = replay || scene.is_some();
    let mut conv = Converter::new(
        &mut archive,
        shadow,
        context,
        options,
        &parts,
        native_features,
    );

    let notes_or_comments_have_tables = parts.notes_or_comments_have_tables();
    let capacity = (main_bytes.len() / 512).min(16_384);
    let mut stream = BodyStream {
        conv: &mut conv,
        ns: DocxNs::default(),
        page_width: DEFAULT_PAGE_WIDTH,
        raw_items: Vec::with_capacity(if collect { capacity } else { 64 }),
        streamed_blocks: if collect {
            Vec::new()
        } else {
            Vec::with_capacity(capacity)
        },
        list_counters: ListCounters::default(),
        raw_xml: replay.then(Vec::new),
        scene,
        doc_rels: &doc_rels,
        rels_part: &rels_part,
    };
    let found_body = stream_docx_body(
        main_bytes,
        &xml_budget,
        notes_or_comments_have_tables,
        &mut stream,
    )
    .map_err(|err| match err {
        StreamError::Xml(xml_err) => map_xml_error(xml_err),
        StreamError::App(app_err) => app_err.into(),
    })?;
    let BodyStream {
        mut raw_items,
        mut streamed_blocks,
        mut list_counters,
        raw_xml,
        mut scene,
        ..
    } = stream;
    if !found_body {
        return Err(Error::Some(DOC_ERROR.into_text()));
    }
    drop(doc_rels);
    let mut provenance = collect.then(Vec::new);
    let mut blocks = if collect {
        conv.build_blocks_with_origins(raw_items, true, true, provenance.as_mut())?
    } else {
        if !raw_items.is_empty() {
            conv.build_blocks_into(
                &mut raw_items,
                true,
                true,
                None,
                &mut list_counters,
                &mut streamed_blocks,
            )?;
        }
        streamed_blocks
    };
    let mut loose_added = false;
    if let Some(loose) = conv.loose_comments.take().filter(|loose| !loose.is_empty()) {
        blocks.push(Block::Para(loose));
        loose_added = true;
    }
    if let Some(scene) = scene.as_mut() {
        scene.fill_parts(conv.archive, &xml_budget);
    }
    let facts = conv.take_facts();
    let needs_post_trim =
        facts.needs_post_trim || facts.has_meta_divs || facts.has_tracked_changes || loose_added;
    let references: Vec<MetaValue> = conv.references.into_values().collect();
    let shadow = conv.shadow.take();

    let pre_metadata_len = blocks.len();
    let mut meta = if facts.has_meta_divs {
        extract_metadata(&mut blocks, !native)
    } else {
        if needs_post_trim {
            document::trim_all_block_edges(&mut blocks, !native);
        }
        weavon_ast::Meta::default()
    };
    let meta_blocks = pre_metadata_len - blocks.len();
    if !references.is_empty() {
        meta.insert("references", MetaValue::MetaList(references));
    }
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> joins the parts of a change before it removes the
    // bookmarks that no link uses.
    if facts.has_tracked_changes {
        join_change_spans(&mut blocks);
    }
    if facts.has_headings
        || facts.has_notes
        || facts.has_anchors
        || facts.anchor_count > 0
        || !facts.heading_bookmarks.is_empty()
    {
        apply_identifiers_and_bookmarks(&mut blocks, options, &facts, meta_blocks, native);
    }
    let mut doc = Pandoc { meta, blocks };
    if options.track_changes == TrackChanges::AllChanges && facts.has_comments {
        if native_features {
            drop_unmatched_comment_ends(&mut doc);
        }
        nest_comment_ends(&mut doc, context.limits.max_nesting_depth);
    }

    if let (Some(scene), Some(origins)) = (scene, provenance.as_deref()) {
        let top = origins.get(meta_blocks..).unwrap_or_default();
        context.scene = scene.finish(&doc, top).map(Arc::new);
    }
    if let (Some(shadow), Some(raw), Some(origins)) = (shadow, raw_xml, provenance) {
        context.office_shadow = Some(record_shadow(
            shadow,
            &raw,
            origins,
            &doc,
            meta_blocks,
            bytes,
        ));
    }
    Ok(doc)
}

/// Removes the separator after a caption label, as in `Figure 1: Text`,
/// in native mode. The reader drops the label, and the DOCX writer writes
/// the label and the separator again. Empty bookmark spans before the
/// separator stay.
fn strip_caption_separator(inlines: &mut Vec<Inline>) {
    let start = inlines
        .iter()
        .position(|inline| !matches!(inline, Inline::Span(b) if b.1.is_empty()))
        .unwrap_or(inlines.len());
    let Some(Inline::Str(text)) = inlines.get_mut(start) else {
        return;
    };
    let Some(rest) = text.strip_prefix(':') else {
        return;
    };
    if rest.is_empty() {
        inlines.remove_at(start);
        if matches!(inlines.get(start), Some(Inline::Space)) {
            inlines.remove_at(start);
        }
    } else {
        *text = rest.into_text();
    }
}

fn extract_page_width_from_sect(sect: ElemRef<'_>, ns: &DocxNs) -> f64 {
    let Some(pg_sz) = ns.w_child_tag(sect, KnownTag::PgSz) else {
        return DEFAULT_PAGE_WIDTH;
    };
    let Some(pg_mar) = ns.w_child_tag(sect, KnownTag::PgMar) else {
        return DEFAULT_PAGE_WIDTH;
    };
    let w = ns.w_attr(pg_sz, "w").and_then(|s| s.parse::<f64>().ok());
    let left = ns
        .w_attr(pg_mar, "left")
        .and_then(|s| s.parse::<f64>().ok());
    let right = ns
        .w_attr(pg_mar, "right")
        .and_then(|s| s.parse::<f64>().ok());
    let gutter = ns
        .w_attr(pg_mar, "gutter")
        .and_then(|s| s.parse::<f64>().ok());
    match (w, left, right, gutter) {
        (Some(w), Some(l), Some(r), Some(g)) if w > l + r + g => w - l - r - g,
        _ => DEFAULT_PAGE_WIDTH,
    }
}

#[derive(Debug, Clone)]
struct ChangeInfo {
    author: Text,
    date: Text,
}

#[derive(Debug, Clone)]
enum ParaMarkChange {
    None,
    Inserted(Box<ChangeInfo>),
    Deleted(Box<ChangeInfo>),
}

#[derive(Debug, Clone, Default)]
struct ParaExtra {
    extra_blocks: Vec<Block>,
    caption_blocks: Vec<Block>,
}

#[derive(Debug, Clone)]
struct ParsedPara {
    props: ParaProps,
    style_names: StyleNames,
    inlines: Vec<Inline>,
    mark_change: ParaMarkChange,
    extra: Option<Box<ParaExtra>>,
    has_seq_any: bool,
    is_bibl_start: bool,
    is_bibl_end: bool,
    /// A `HorizontalRule` follows the block of the paragraph: the paragraph
    /// has a direct bottom border, or it is a VML rule. An empty paragraph
    /// with a rule gives only the rule. Headings and metadata paragraphs
    /// do not get the rule.
    rule: bool,
    /// The paragraph gives only its rule and no paragraph: it has no
    /// content, or it is a VML rule. At the start of the body Pandoc keeps
    /// such a rule and drops the rule of an empty paragraph with content.
    only_rule: bool,
    /// `true` when lifting edge spaces modified the inline list and could have
    /// exposed newly adjacent mergeable inlines (e.g. after dropping an empty wrapper).
    needs_normalize: bool,
    /// The inlines start with text moved from a paragraph whose mark is
    /// removed. Pandoc trims the two texts before it joins them, and does
    /// not trim the result.
    holds_moved_text: bool,
}

impl ParsedPara {
    fn rule_only() -> Self {
        Self {
            props: ParaProps::default(),
            style_names: StyleNames::new(),
            inlines: Vec::new(),
            mark_change: ParaMarkChange::None,
            extra: None,
            has_seq_any: false,
            is_bibl_start: false,
            is_bibl_end: false,
            rule: true,
            only_rule: true,
            needs_normalize: false,
            holds_moved_text: false,
        }
    }

    fn moved_text(inlines: Vec<Inline>) -> Self {
        Self {
            inlines,
            rule: false,
            only_rule: false,
            holds_moved_text: true,
            ..Self::rule_only()
        }
    }

    #[inline]
    fn has_extra_blocks(&self) -> bool {
        self.extra
            .as_ref()
            .is_some_and(|e| !e.extra_blocks.is_empty())
    }

    #[inline]
    fn take_extra_blocks(&mut self) -> Vec<Block> {
        self.extra
            .as_mut()
            .map_or_else(Vec::new, |e| std::mem::take(&mut e.extra_blocks))
    }

    #[inline]
    fn caption_blocks(&self) -> &[Block] {
        self.extra
            .as_ref()
            .map_or(&[], |e| e.caption_blocks.as_slice())
    }

    fn extend_extra(&mut self, other: Option<Box<ParaExtra>>) {
        let Some(other) = other else {
            return;
        };
        if other.extra_blocks.is_empty() && other.caption_blocks.is_empty() {
            return;
        }
        match &mut self.extra {
            Some(dst) => {
                dst.extra_blocks.extend(other.extra_blocks);
                dst.caption_blocks.extend(other.caption_blocks);
            }
            None => self.extra = Some(other),
        }
    }
}

#[derive(Debug, Clone)]
enum BodyItem {
    Para(ParsedPara),
    /// A table, its list level, and the `w:tc` of each cell.
    Table(Box<Table>, Option<i64>, CellSources),
}

/// Each cell of a table that comes from a `w:tc`, with the index of the
/// `w:tc` in the table.
type CellSources = Vec<(PandocCell, u32)>;

/// Only active levels need storage. A nested list can finish before its parent.
#[derive(Default)]
struct ListCounters {
    levels: Vec<(i64, HashMap<Text, i64>)>,
}

impl ListCounters {
    fn reset_deeper(&mut self, level: i64) {
        while self.levels.last().is_some_and(|(n, _)| *n > level) {
            self.levels.pop();
        }
    }

    fn previous(&self, level: i64, id: &str) -> Option<i64> {
        let index = self.levels.binary_search_by_key(&level, |&(n, _)| n).ok()?;
        self.levels.at(index).1.get(id).copied()
    }

    fn record(&mut self, level: i64, id: Text, value: i64) {
        let index = match self.levels.binary_search_by_key(&level, |&(n, _)| n) {
            Ok(index) => index,
            Err(index) => {
                self.levels.insert_at(index, (level, HashMap::new()));
                index
            }
        };
        self.levels.at_mut(index).1.insert(id, value);
    }
}

/// Returns true when `last` is an empty paragraph equal to `before`. The
/// blocks skip each empty paragraph, so the second one changes no output.
fn repeats_empty_paragraph(before: &BodyItem, last: &BodyItem) -> bool {
    let (BodyItem::Para(a), BodyItem::Para(b)) = (before, last) else {
        return false;
    };
    let plain = |p: &ParsedPara| {
        p.inlines.is_empty()
            && !p.rule
            && p.extra.is_none()
            && matches!(p.mark_change, ParaMarkChange::None)
            && !p.has_seq_any
            && !p.is_bibl_start
            && !p.is_bibl_end
    };
    plain(a) && plain(b) && a.props == b.props && a.style_names == b.style_names
}

struct BodyFacts {
    anchor_count: usize,
    has_anchors: bool,
    has_hash_links: bool,
    heading_bookmarks: Vec<(usize, Text)>,
    has_notes: bool,
    has_tracked_changes: bool,
    has_comments: bool,
    has_meta_divs: bool,
    has_headings: bool,
    has_nested_headings: bool,
    needs_post_trim: bool,
}

struct Converter<'a, 'b> {
    archive: &'a mut PartSource<'b>,
    shadow: Option<OfficeShadow>,
    context: &'a mut Context,
    options: &'a ReaderOptions,
    styles: &'a StyleSheet,
    numbering: &'a Numbering,
    footnotes: &'a NotesPart,
    endnotes: &'a NotesPart,
    comments: &'a CommentsPart,
    active_notes: [Vec<Text>; 2],
    active_comments: HashSet<Text>,
    expanded_nodes_used: usize,
    max_expanded_nodes: usize,
    expanded_text_bytes_used: u64,
    max_expanded_text_bytes: u64,
    media_cache: HashMap<String, Option<Text>>,
    raw_scratch: Vec<RawInline>,
    // Runs hold indices into these buffers. A nested paragraph uses only their tails.
    run_atoms: Vec<RunAtom>,
    run_text_buf: String,
    inline_scratch: Vec<Inline>,
    table_cells_used: usize,
    depth: usize,
    page_width: f64,
    references: BTreeMap<Text, MetaValue>,
    /// Native mode only: the comment marks that are direct children of the
    /// body, a table cell or a content control, as Google Docs writes them.
    /// The next paragraph gets them at its start. Compat mode drops these
    /// marks, as Pandoc does, so the value is `None`.
    loose_comments: Option<Vec<Inline>>,
    /// `true` if any non-`_GoBack` bookmark anchor span was emitted.
    has_anchors: bool,
    /// Number of non-`_GoBack` anchor spans materialized into the AST.
    anchor_count: usize,
    /// `true` if any link with a `#...` fragment target was emitted.
    has_hash_links: bool,
    /// `(block_idx, bookmark_name)` pairs deferred from fast direct headings in compat mode.
    heading_bookmarks: Vec<(usize, Text)>,
    /// `true` if any non-empty footnote or endnote was expanded.
    has_notes: bool,
    /// `true` if any tracked-change span (`insertion`/`deletion`/`paragraph-*`) was emitted.
    has_tracked_changes: bool,
    /// `true` if any `comment-start` or `comment-end` span was emitted.
    has_comments: bool,
    /// `true` if any paragraph has a drop-cap or mergeable paragraph-mark change.
    has_mergeable_para: bool,
    moved_mark_text: Vec<Inline>,
    /// `true` if any paragraph set `needs_normalize`.
    has_needs_normalize: bool,
    /// `true` if any `__docx_meta` wrapper div was emitted.
    has_meta_divs: bool,
    /// `true` if any `Block::Header` was emitted.
    has_headings: bool,
    /// `true` if any `Block::Header` was emitted inside a nested container.
    has_nested_headings: bool,
    /// `true` if any paragraph started a bibliography field.
    has_bibl: bool,
    /// `true` if a table, figure, or definition list requires a post-pass edge trim.
    needs_post_trim: bool,
    /// `true` while parsing inline runs of a `SourceCode` paragraph whose
    /// output is flattened to plain text (so run styles can be skipped for ASCII runs).
    in_code_para: bool,
}

impl<'a, 'b> Converter<'a, 'b> {
    fn new(
        archive: &'a mut PartSource<'b>,
        shadow: Option<OfficeShadow>,
        context: &'a mut Context,
        options: &'a ReaderOptions,
        parts: &'a DocParts,
        native_features: bool,
    ) -> Self {
        let max_expanded_nodes = context.limits.max_table_cells.saturating_mul(2).max(50_000);
        let max_expanded_text_bytes = context.limits.max_archive_size;
        Converter {
            archive,
            shadow,
            context,
            options,
            styles: &parts.styles,
            numbering: &parts.numbering,
            footnotes: &parts.footnotes,
            endnotes: &parts.endnotes,
            comments: &parts.comments,
            active_notes: Default::default(),
            active_comments: HashSet::new(),
            expanded_nodes_used: 0,
            max_expanded_nodes,
            expanded_text_bytes_used: 0,
            max_expanded_text_bytes,
            media_cache: HashMap::new(),
            raw_scratch: Vec::new(),
            run_atoms: Vec::new(),
            run_text_buf: String::with_capacity(512),
            inline_scratch: Vec::with_capacity(64),
            table_cells_used: 0,
            depth: 0,
            page_width: DEFAULT_PAGE_WIDTH,
            references: BTreeMap::new(),
            loose_comments: native_features.then(Vec::new),
            has_anchors: false,
            anchor_count: 0,
            has_hash_links: false,
            heading_bookmarks: Vec::new(),
            has_notes: false,
            has_tracked_changes: false,
            has_comments: false,
            has_mergeable_para: false,
            moved_mark_text: Vec::new(),
            has_needs_normalize: false,
            has_meta_divs: false,
            has_headings: false,
            has_nested_headings: false,
            has_bibl: false,
            needs_post_trim: false,
            in_code_para: false,
        }
    }

    fn take_facts(&mut self) -> BodyFacts {
        BodyFacts {
            anchor_count: self.anchor_count,
            has_anchors: self.has_anchors,
            has_hash_links: self.has_hash_links,
            heading_bookmarks: std::mem::take(&mut self.heading_bookmarks),
            has_notes: self.has_notes,
            has_tracked_changes: self.has_tracked_changes,
            has_comments: self.has_comments,
            has_meta_divs: self.has_meta_divs,
            has_headings: self.has_headings,
            has_nested_headings: self.has_nested_headings,
            needs_post_trim: self.needs_post_trim,
        }
    }

    fn keep_styles(&self) -> bool {
        self.shadow.is_some() || self.options.extensions.contains(Extension::Styles)
    }

    fn empty_paragraphs(&self) -> bool {
        self.shadow.is_some() || self.options.extensions.contains(Extension::EmptyParagraphs)
    }

    /// Returns true when an empty body paragraph with no buffered body item
    /// before it changes no output, so the reader can drop it at once.
    fn drops_empty_paragraph(&self) -> bool {
        !self.empty_paragraphs()
            && !self.keep_styles()
            && !self.has_mergeable_para
            && !self.has_bibl
            && self.loose_comments.as_ref().is_none_or(Vec::is_empty)
    }

    /// Returns true when the reader keeps the spaces and line breaks at the
    /// start and end of a heading and of a leading metadata paragraph
    /// (`Title`, `Author` and so on), and keeps such a paragraph when it has
    /// nothing else. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does this; it trims only body paragraphs.
    /// Native mode trims all of them.
    fn keep_heading_edges(&self) -> bool {
        !self.context.compat_mode().is_native()
    }

    fn citations_enabled(&self) -> bool {
        self.options.extensions.contains(Extension::Citations)
    }

    fn parse_body_children(
        &mut self,
        parent: ElemRef<'_>,
        ns: &DocxNs,
        part_path: &str,
        rels: PartRels<'_>,
    ) -> Result<Vec<BodyItem>> {
        if self.depth > self.context.limits.max_nesting_depth {
            return Err(Error::Parse(
                weavon_ast::join_text!(
                    "DOCX nesting exceeded limit of ",
                    self.context.limits.max_nesting_depth,
                    " levels"
                )
                .into_text(),
            )
            .into());
        }
        if self.in_expanded_note_or_comment() {
            self.charge_expanded_node()?;
        }
        self.depth += 1;
        // Most child elements give one item.
        let mut items = Vec::with_capacity(parent.elements().count());
        for child in parent.elements() {
            self.parse_body_element(child, ns, part_path, rels, &mut items)?;
        }
        self.depth -= 1;
        Ok(items)
    }

    fn parse_body_element(
        &mut self,
        el: ElemRef<'_>,
        ns: &DocxNs,
        part_path: &str,
        rels: PartRels<'_>,
        out: &mut Vec<BodyItem>,
    ) -> Result<()> {
        if self.in_expanded_note_or_comment() {
            self.charge_expanded_node()?;
        }
        if ns.in_w(el) {
            match el.known_tag() {
                KnownTag::P => {
                    let mut p = self.parse_paragraph(el, ns, part_path, rels)?;
                    if let Some(loose) = self
                        .loose_comments
                        .as_mut()
                        .filter(|loose| !loose.is_empty())
                    {
                        p.inlines.splice(0..0, loose.drain(..));
                    }
                    out.push(BodyItem::Para(p));
                }
                KnownTag::CommentRangeStart if self.loose_comments.is_some() => {
                    if let Some(span) = self.comment_start(el, ns)?
                        && let Some(loose) = self.loose_comments.as_mut()
                    {
                        self.has_comments = true;
                        loose.push(span);
                    }
                }
                KnownTag::CommentRangeEnd if self.loose_comments.is_some() => {
                    if let Some(span) = self.comment_end(el, ns) {
                        self.has_comments = true;
                        match out.last_mut() {
                            Some(BodyItem::Para(p)) => p.inlines.push(span),
                            _ => self.loose_comments.get_or_insert_default().push(span),
                        }
                    }
                }
                KnownTag::Tbl => {
                    let (table, list_level, sources) = self.parse_table(el, ns, part_path, rels)?;
                    out.push(BodyItem::Table(table, list_level, sources));
                }
                KnownTag::Sdt => {
                    if let Some(content) = ns.w_child_tag(el, KnownTag::SdtContent) {
                        let inner = self.parse_body_children(content, ns, part_path, rels)?;
                        out.extend(inner);
                    }
                }
                KnownTag::SmartTag | KnownTag::CustomXml => {
                    let inner = self.parse_body_children(el, ns, part_path, rels)?;
                    out.extend(inner);
                }
                KnownTag::Ins | KnownTag::MoveTo
                    if self.options.track_changes != TrackChanges::RejectChanges =>
                {
                    let inner = self.parse_body_children(el, ns, part_path, rels)?;
                    out.extend(inner);
                }
                KnownTag::Del | KnownTag::MoveFrom
                    if self.options.track_changes != TrackChanges::AcceptChanges =>
                {
                    let inner = self.parse_body_children(el, ns, part_path, rels)?;
                    out.extend(inner);
                }
                _ => {}
            }
        } else if ns.is_mc(el, "AlternateContent")
            && let Some(chosen) = choose_alternate_content(el, ns)
        {
            let inner = self.parse_body_children(chosen, ns, part_path, rels)?;
            out.extend(inner);
        }
        Ok(())
    }

    fn parse_paragraph(
        &mut self,
        el: ElemRef<'_>,
        ns: &DocxNs,
        part_path: &str,
        rels: PartRels<'_>,
    ) -> Result<ParsedPara> {
        self.context.check_deadline()?;
        let p_pr_el = ns.w_child_tag(el, KnownTag::PPr);
        let (mut props, style_names, p_pr_extras) = self.styles.resolve_para_el(p_pr_el, ns);

        if props.num_pr.is_none()
            && let Some(sid) = p_pr_extras.style_id.or(props.style_id.as_deref())
            && let Some((nid, ilvl)) = self.numbering.by_style_id(sid)
        {
            props.num_pr = Some(crate::styles::NumPr {
                num_id: text_from(nid),
                ilvl,
            });
        }

        let mark_change = p_pr_extras
            .r_pr
            .map(|rpr| {
                if let Some(ins) = ns.w_child_tag(rpr, KnownTag::Ins) {
                    ParaMarkChange::Inserted(Box::new(parse_change_info(ins, ns)))
                } else if let Some(del) = ns.w_child_tag(rpr, KnownTag::Del) {
                    ParaMarkChange::Deleted(Box::new(parse_change_info(del, ns)))
                } else {
                    ParaMarkChange::None
                }
            })
            .unwrap_or(ParaMarkChange::None);

        let mark_removed = matches!(
            (&self.options.track_changes, &mark_change),
            (TrackChanges::RejectChanges, ParaMarkChange::Inserted(_))
                | (TrackChanges::AcceptChanges, ParaMarkChange::Deleted(_))
        );
        let native = self.context.compat_mode().is_native();
        if props.drop_cap || (mark_removed && native) {
            self.has_mergeable_para = true;
        }

        let is_code_para = is_source_code_style(&style_names);

        // In a caption, Pandoc drops the content up to the end of the first
        // simple label field (for example "Table 1"). The bookmarks stay.
        let label_end = if is_caption_style(&style_names) {
            el.elements().position(|child| {
                ns.is_w_tag(child, KnownTag::FldSimple)
                    && ns.w_attr(child, "instr").is_some_and(is_caption_label)
            })
        } else {
            None
        };

        let atom_start = self.run_atoms.len();
        let text_start = self.run_text_buf.len();
        let mut raw_inlines = std::mem::take(&mut self.raw_scratch);
        let mut extra = ParaExtra::default();
        let scope = PartScope {
            ns,
            path: part_path,
            rels,
        };

        let prev_in_code_para = self.in_code_para;
        self.in_code_para = is_code_para;
        let parse_res: Result<()> = (|| {
            for (index, child) in el.elements().enumerate() {
                if ns.is_w_tag(child, KnownTag::PPr)
                    || label_end.is_some_and(|end| {
                        index <= end && !ns.is_w_tag(child, KnownTag::BookmarkStart)
                    })
                {
                    continue;
                }
                if child.known_tag() == KnownTag::OMathPara && ns.in_m(child) {
                    for sub in child.elements() {
                        if sub.known_tag() == KnownTag::OMath && ns.in_m(sub) {
                            let tex = omml_to_tex(sub, ns, self.context.limits.max_nesting_depth);
                            raw_inlines
                                .push(RawInline::Inline(Inline::Math(MathType::DisplayMath, tex)));
                        }
                    }
                    continue;
                }
                self.parse_inline_element(
                    child,
                    scope,
                    RunMode::default(),
                    &mut raw_inlines,
                    &mut extra,
                )?;
            }
            Ok(())
        })();
        self.in_code_para = prev_in_code_para;
        parse_res?;

        let (mut resolved, seq_info) = self.resolve_fields(raw_inlines)?;
        if seq_info.is_bibl_start {
            self.has_bibl = true;
        }
        let (mut inlines, needs_normalize) = if is_code_para {
            (
                flatten_code_inlines(&resolved, &self.run_atoms, &self.run_text_buf),
                false,
            )
        } else {
            self.render_raw_inlines_tracked(&mut resolved)
        };
        if needs_normalize {
            self.has_needs_normalize = true;
        }
        resolved.clear();
        self.raw_scratch = resolved;
        self.run_atoms.truncate(atom_start);
        self.run_text_buf.truncate_at(text_start);
        if label_end.is_some() && native {
            strip_caption_separator(&mut inlines);
        }
        let holds_moved_text = !native
            && !style_names.is_heading()
            && self.move_removed_mark_text(mark_removed, &mut inlines);
        let mark_change = if mark_removed && !native {
            ParaMarkChange::None
        } else {
            mark_change
        };

        // Pandoc gives no paragraph mark span on a heading.
        if self.options.track_changes == TrackChanges::AllChanges
            && (native || !style_names.is_heading())
        {
            match &mark_change {
                ParaMarkChange::Inserted(info) => {
                    self.has_tracked_changes = true;
                    inlines.push(make_change_span("paragraph-insertion", info, Vec::new()));
                }
                ParaMarkChange::Deleted(info) => {
                    self.has_tracked_changes = true;
                    inlines.push(make_change_span("paragraph-deletion", info, Vec::new()));
                }
                ParaMarkChange::None => {}
            }
        }

        let extra = if extra.extra_blocks.is_empty() && extra.caption_blocks.is_empty() {
            None
        } else {
            Some(Box::new(extra))
        };
        let vml_rule = p_pr_el.is_none() && is_vml_rule(el, ns);
        Ok(ParsedPara {
            props,
            style_names,
            inlines,
            mark_change,
            extra,
            has_seq_any: seq_info.has_any,
            is_bibl_start: seq_info.is_bibl_start,
            is_bibl_end: seq_info.is_bibl_end,
            rule: p_pr_extras.bottom_border || vml_rule,
            only_rule: vml_rule || el.elements().all(|child| ns.is_w(child, "pPr")),
            needs_normalize,
            holds_moved_text,
        })
    }

    /// Pandoc moves the text of a paragraph whose mark is removed to the next
    /// paragraph that is not a heading, with a space between the two texts.
    /// The paragraph stays, empty, so a list item stays as an empty item.
    /// Returns `true` when `inlines` now hold moved text.
    fn move_removed_mark_text(&mut self, mark_removed: bool, inlines: &mut Vec<Inline>) -> bool {
        let moved = &mut self.moved_mark_text;
        if !mark_removed && moved.is_empty() {
            return false;
        }
        trim_para_edges_in_place(inlines);
        if !moved.is_empty() && !moved.last().is_some_and(formatting::is_space) {
            moved.push(Inline::Space);
        }
        for inline in inlines.drain(..) {
            formatting::push_normalized_inline(moved, inline);
        }
        if mark_removed {
            return false;
        }
        *inlines = std::mem::take(moved);
        true
    }
}

#[inline(always)]
fn has_pua_char(text: &str) -> bool {
    text.chars()
        .any(|c| (0xF000..=0xF0FF).contains(&u32::from(c)))
}

#[inline(always)]
fn has_edge_ws(text: &str) -> bool {
    let bytes = text.as_bytes();
    matches!(bytes.first(), Some(b' ' | b'\t' | b'\n' | b'\r'))
        || matches!(bytes.last(), Some(b' ' | b'\t' | b'\n' | b'\r'))
}

#[cfg(test)]
mod tests {
    use super::ListCounters;

    #[test]
    fn a_parent_resets_only_deeper_list_counters() {
        let mut counters = ListCounters::default();
        counters.record(i64::MAX, "child".into(), 3);
        counters.record(0, "first".into(), 4);
        counters.record(0, "second".into(), 7);
        counters.record(0, "first".into(), 5);
        counters.reset_deeper(i64::MAX);
        assert_eq!(counters.previous(i64::MAX, "child"), Some(3));

        counters.reset_deeper(0);
        assert_eq!(counters.previous(i64::MAX, "child"), None);
        assert_eq!(counters.previous(0, "first"), Some(5));
        assert_eq!(counters.previous(0, "second"), Some(7));
    }
}
