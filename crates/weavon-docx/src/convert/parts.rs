use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::HashMap;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

use crate::Result;
use weavon_archive::media::{OCTET_STREAM, image_size_and_mime};
use weavon_archive::mime;
use weavon_archive::opc::{Relationship, media_name, rels_part_for, resolve_target};
use weavon_archive::xml::{XmlBudget, XmlParseError};
use weavon_archive::zip::ArchiveError;
use weavon_ast::{Attr, Block, Inline, Target, Text};
use weavon_core::{Error, MediaItem, TrackChanges};

use super::blocks::is_caption_style;
use super::document::trim_all_block_edges;
use super::formatting::tokenize_plain_inlines;
use super::runs::RunAtom;
use super::{
    BodyItem, Converter, ParaExtra, ParsedPara, PartSource, map_read_error, optional_part,
};
use crate::ns::DocxNs;
use crate::xml::{
    CompactDoc, ElemId, ElemRef, FULL_PARSE_COST_PER_BYTE, KnownTag, MAX_INDEX, SVG_NS_ID,
    decode_owned_utf8, first_invalid_xml_char, prolog_has_doctype, swar_eq_mask,
};

mod rels;

pub(super) use self::rels::{RelRef, RelsIndex};

#[derive(Clone, Copy)]
pub(super) enum PartRels<'a> {
    Loaded(&'a RelsIndex),
    Lazy(&'a OnceCell<RelsIndex>),
}

#[derive(Clone, Copy)]
pub(super) struct PartScope<'p> {
    pub(super) ns: &'p DocxNs,
    pub(super) path: &'p str,
    pub(super) rels: PartRels<'p>,
}

struct ImageMeta<'a> {
    width: Option<Text>,
    height: Option<Text>,
    descr: &'a str,
    title: &'a str,
}

impl<'a> PartRels<'a> {
    pub(super) fn get(
        self,
        rid: &str,
        part_path: &str,
        archive: &mut PartSource<'_>,
        context: &weavon_core::Context,
    ) -> Result<Option<RelRef<'a>>> {
        let rels = match self {
            Self::Loaded(rels) => rels,
            Self::Lazy(cell) => match cell.get() {
                Some(rels) => rels,
                None => {
                    let limits = XmlBudget::for_document(context);
                    let rels = load_part_rels(archive, part_path, &limits)?;
                    cell.get_or_init(|| rels)
                }
            },
        };
        Ok(rels.get(rid))
    }
}

fn parse_relationship_el(el: ElemRef<'_>) -> Option<Relationship> {
    if el.local() != "Relationship" {
        return None;
    }
    let mut id = None;
    let mut kind = None;
    let mut target = None;
    let mut external = false;
    for (name, val) in el.attrs_local() {
        match name {
            "Id" if id.is_none() => id = Some(val),
            "Type" if kind.is_none() => kind = Some(val),
            "Target" if target.is_none() => target = Some(val),
            "TargetMode" => external = val.eq_ignore_ascii_case("External"),
            _ => {}
        }
    }
    Some(Relationship {
        id: text_from(id?),
        kind: text_from(kind?),
        target: text_from(target?),
        external,
    })
}

pub(super) fn parse_relationships(doc: &CompactDoc) -> Vec<Relationship> {
    let mut out = Vec::new();
    for el in doc.root().elements() {
        if let Some(rel) = parse_relationship_el(el) {
            out.push(rel);
        }
    }
    out
}

pub(super) fn load_part_rels(
    archive: &mut PartSource<'_>,
    part: &str,
    limits: &XmlBudget,
) -> Result<RelsIndex> {
    let rels_path = rels_part_for(part);
    let Ok(Some(bytes)) = archive.read(&rels_path) else {
        return Ok(RelsIndex::default());
    };
    Ok(optional_part(RelsIndex::parse_bytes(bytes, limits))?.unwrap_or_default())
}

/// Returns the path of the part of type `kind` (for example `/styles`) of
/// the main part. Native mode follows the relationship. Compat mode takes the
/// fixed path in `word/` that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> reads, whatever the
/// relationships say.
pub(super) fn main_child_part(
    main_part: &str,
    rels: &RelsIndex,
    kind: &str,
    native: bool,
) -> Option<String> {
    if native {
        rels.find_internal_target(main_part, kind)
    } else {
        Some(weavon_ast::join_text!("word", kind, ".xml"))
    }
}

pub(super) fn load_optional_part_bytes(
    archive: &mut PartSource<'_>,
    path: Option<String>,
) -> Option<Vec<u8>> {
    archive.read(&path?).ok()?
}

pub(super) fn load_optional_part(
    archive: &mut PartSource<'_>,
    path: Option<String>,
    limits: &XmlBudget,
) -> Result<Option<CompactDoc>> {
    let Some(bytes) = load_optional_part_bytes(archive, path) else {
        return Ok(None);
    };
    optional_part(CompactDoc::parse_bytes(bytes, limits))
}

const NOTE_EMPTY: ElemId = u32::MAX;
const MAX_DENSE_NOTE_IDS: usize = 16_384;

#[inline]
fn parse_dense_note_id(id: &str) -> Option<usize> {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 5 || (bytes.len() > 1 && bytes[0] == b'0') {
        return None;
    }
    let mut val = 0usize;
    for &b in bytes {
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        val = val * 10 + usize::from(d);
    }
    (val < MAX_DENSE_NOTE_IDS).then_some(val)
}

#[derive(Default)]
pub(super) struct NotesPart {
    part_path: String,
    rels: OnceCell<RelsIndex>,
    ns: DocxNs,
    doc: Option<CompactDoc>,
    dense_notes: Vec<ElemId>,
    notes: HashMap<Text, ElemId>,
}

impl NotesPart {
    pub(super) fn has_tables(&self) -> bool {
        self.doc.as_ref().is_some_and(|doc| doc.has_local("tbl"))
    }

    #[inline]
    fn get_note(&self, id: &str) -> Option<ElemId> {
        if !self.dense_notes.is_empty()
            && let Some(idx) = parse_dense_note_id(id)
            && let Some(&elem_id) = self.dense_notes.get(idx)
            && elem_id != NOTE_EMPTY
        {
            return Some(elem_id);
        }
        self.notes.get(id).copied()
    }
}

pub(super) fn load_notes_part(
    archive: &mut PartSource<'_>,
    path: Option<String>,
    elem_local: &str,
    limits: &XmlBudget,
) -> Result<NotesPart> {
    let Some(part_path) = path else {
        return Ok(NotesPart::default());
    };
    let Ok(Some(bytes)) = archive.read(&part_path) else {
        return Ok(NotesPart::default());
    };
    let Some(doc) = optional_part(CompactDoc::parse_bytes(bytes, limits))? else {
        return Ok(NotesPart::default());
    };
    let ns = DocxNs::from_doc(&doc);
    let mut dense_notes: Vec<ElemId> = Vec::new();
    let mut notes = HashMap::new();
    let mut count = 0usize;
    for el in ns.w_children(doc.root(), elem_local) {
        if let Some(ty) = ns.w_attr(el, "type")
            && weavon_ast::is_name!(
                ty,
                "separator" | "continuationSeparator" | "continuationNotice"
            )
        {
            continue;
        }
        if let Some(id) = ns.w_attr(el, "id") {
            count += 1;
            if let Some(idx) = parse_dense_note_id(id) {
                if idx >= dense_notes.len() {
                    dense_notes.resize(idx + 1, NOTE_EMPTY);
                }
                *dense_notes.at_mut(idx) = el.id();
            } else {
                notes.insert(text_from(id), el.id());
            }
        }
    }
    if count == 0 {
        return Ok(NotesPart::default());
    }
    Ok(NotesPart {
        part_path,
        rels: OnceCell::new(),
        ns,
        doc: Some(doc),
        dense_notes,
        notes,
    })
}

pub(super) struct CommentDef {
    pub(super) author: Text,
    pub(super) date: Text,
    element: ElemId,
}

#[derive(Default)]
pub(super) struct CommentsPart {
    part_path: String,
    rels: OnceCell<RelsIndex>,
    ns: DocxNs,
    doc: Option<CompactDoc>,
    pub(super) comments: HashMap<Text, CommentDef>,
}

impl CommentsPart {
    pub(super) fn has_tables(&self) -> bool {
        self.doc.as_ref().is_some_and(|doc| doc.has_local("tbl"))
    }
}

pub(super) fn load_comments_part(
    archive: &mut PartSource<'_>,
    path: Option<String>,
    limits: &XmlBudget,
) -> Result<CommentsPart> {
    let Some(part_path) = path else {
        return Ok(CommentsPart::default());
    };
    let Ok(Some(bytes)) = archive.read(&part_path) else {
        return Ok(CommentsPart::default());
    };
    let Some(doc) = optional_part(CompactDoc::parse_bytes(bytes, limits))? else {
        return Ok(CommentsPart::default());
    };
    let ns = DocxNs::from_doc(&doc);
    let mut comments = HashMap::new();
    for el in ns.w_children(doc.root(), "comment") {
        let Some(id) = ns.w_attr(el, "id") else {
            continue;
        };
        let author = text_from(ns.w_attr(el, "author").unwrap_or(""));
        let date = text_from(ns.w_attr(el, "date").unwrap_or(""));
        comments.insert(
            text_from(id),
            CommentDef {
                author,
                date,
                element: el.id(),
            },
        );
    }
    if comments.is_empty() {
        return Ok(CommentsPart::default());
    }
    Ok(CommentsPart {
        part_path,
        rels: OnceCell::new(),
        ns,
        doc: Some(doc),
        comments,
    })
}

#[derive(Clone, Copy)]
pub(super) enum NoteKind {
    Footnote,
    Endnote,
}

impl<'a, 'b> Converter<'a, 'b> {
    #[inline]
    pub(super) fn in_expanded_note_or_comment(&self) -> bool {
        !self.active_notes[0].is_empty()
            || !self.active_notes[1].is_empty()
            || !self.active_comments.is_empty()
    }

    pub(super) fn charge_expanded_node(&mut self) -> Result<()> {
        self.expanded_nodes_used = self.expanded_nodes_used.saturating_add(1);
        if self.expanded_nodes_used > self.max_expanded_nodes {
            return Err(Error::Parse(
                weavon_ast::join_text!(
                    "DOCX note/comment expansion exceeded limit of ",
                    self.max_expanded_nodes,
                    " nodes"
                )
                .into_text(),
            )
            .into());
        }
        Ok(())
    }

    #[inline]
    pub(super) fn run_text<'d>(&mut self, element: ElemRef<'d>) -> Result<Cow<'d, str>> {
        if self.in_expanded_note_or_comment() {
            self.charge_expanded_text(element)?;
        }
        Ok(element.text_cow())
    }

    #[cold]
    #[inline(never)]
    fn charge_expanded_text(&mut self, element: ElemRef<'_>) -> Result<()> {
        for text in element.text_chunks() {
            self.expanded_text_bytes_used = self
                .expanded_text_bytes_used
                .saturating_add(text.len() as u64);
            if self.expanded_text_bytes_used > self.max_expanded_text_bytes {
                return Err(Error::Parse(
                    weavon_ast::join_text!(
                        "DOCX note/comment expansion exceeded limit of ",
                        self.max_expanded_text_bytes,
                        " text bytes"
                    )
                    .into_text(),
                )
                .into());
            }
        }
        Ok(())
    }

    pub(super) fn expand_note(&mut self, kind: NoteKind, id: &str) -> Result<Inline> {
        self.charge_expanded_node()?;
        let part = match kind {
            NoteKind::Footnote => self.footnotes,
            NoteKind::Endnote => self.endnotes,
        };
        let active = &mut self.active_notes[kind as usize];
        if active.iter().any(|existing| existing.as_str() == id) {
            return Ok(Inline::Note(Vec::new()));
        }
        let Some(note_id) = part.get_note(id) else {
            return Ok(Inline::Note(Vec::new()));
        };
        let Some(doc) = part.doc.as_ref() else {
            return Ok(Inline::Note(Vec::new()));
        };

        let note_el = doc.elem(note_id);
        if let Some(fast_note) = self.try_expand_simple_note(note_el, &part.ns)? {
            return Ok(fast_note);
        }

        self.active_notes[kind as usize].push(text_from(id));
        let outer_moved_text = std::mem::take(&mut self.moved_mark_text);
        let parsed = self.parse_body_children(
            note_el,
            &part.ns,
            &part.part_path,
            PartRels::Lazy(&part.rels),
        );
        let note_moved_text = std::mem::replace(&mut self.moved_mark_text, outer_moved_text);
        self.active_notes[kind as usize].pop();
        let mut items = parsed?;
        if !note_moved_text.is_empty() {
            items.push(BodyItem::Para(ParsedPara::moved_text(note_moved_text)));
        }
        let blocks = self.build_blocks(items, false, false)?;
        if !blocks.is_empty() {
            self.has_notes = true;
        }
        Ok(Inline::Note(blocks))
    }

    /// Fast path for the ubiquitous single-paragraph plain-text footnote/endnote
    /// (with optional leading `<w:footnoteRef/>`/`<w:endnoteRef/>`), avoiding
    /// `BodyItem`, `RawInline`, `ListCounters`, and `build_blocks` allocations.
    fn try_expand_simple_note(
        &mut self,
        note_el: ElemRef<'_>,
        ns: &DocxNs,
    ) -> Result<Option<Inline>> {
        if self.keep_styles()
            || self.empty_paragraphs()
            || self.shadow.is_some()
            || self.depth + 2 > self.context.limits.max_nesting_depth
            || self.loose_comments.as_ref().is_some_and(|l| !l.is_empty())
        {
            return Ok(None);
        }
        let mut children = note_el.elements();
        let Some(p_el) = children.next() else {
            return Ok(Some(Inline::Note(Vec::new())));
        };
        if children.next().is_some() || !ns.is_w_tag(p_el, KnownTag::P) {
            return Ok(None);
        }

        let saved_nodes = self.expanded_nodes_used;
        let saved_bytes = self.expanded_text_bytes_used;
        // Charge `parse_body_children` (note) + `parse_body_element` (`<w:p>`).
        self.charge_expanded_node()?;
        self.charge_expanded_node()?;

        let mut p_children = p_el.elements().peekable();
        let mut style_id: Option<&str> = None;
        if let Some(&first) = p_children.peek()
            && ns.is_w_tag(first, KnownTag::PPr)
        {
            p_children.next();
            for pc in first.elements() {
                if !ns.in_w(pc) {
                    continue;
                }
                if pc.known_tag() == KnownTag::PStyle {
                    style_id = ns.w_attr_val(pc);
                } else {
                    self.expanded_nodes_used = saved_nodes;
                    self.expanded_text_bytes_used = saved_bytes;
                    return Ok(None);
                }
            }
        }

        let is_plain_para = self
            .styles
            .with_para_style(style_id, |cached| match cached {
                Some((p, names, _)) => {
                    !p.drop_cap
                        && !super::blocks::is_caption_style(names)
                        && !super::blocks::is_source_code_style(names)
                        && p.indent_left.is_none()
                        && !names.is_blockquote()
                        && !names.is_def_term()
                        && !names.is_def_body()
                        && !names.is_compact()
                        && !names.is_heading()
                }
                None => style_id.is_none(),
            });
        if !is_plain_para {
            self.expanded_nodes_used = saved_nodes;
            self.expanded_text_bytes_used = saved_bytes;
            return Ok(None);
        }

        let mut inlines = Vec::with_capacity(8);
        for child in p_children {
            if !ns.is_w_tag(child, KnownTag::R) {
                self.expanded_nodes_used = saved_nodes;
                self.expanded_text_bytes_used = saved_bytes;
                return Ok(None);
            }
            self.charge_expanded_node()?; // `<w:r>`
            let mut r_children = child.elements();
            let Some(first) = r_children.next() else {
                continue;
            };
            if ns.is_w_tag(first, KnownTag::T) && r_children.next().is_none() {
                self.charge_expanded_node()?;
                self.charge_expanded_text(first)?;
                let text = first.text_cow();
                if !text.is_empty() {
                    if !text.is_ascii()
                        && text
                            .chars()
                            .any(|c| (0xF000..=0xF0FF).contains(&u32::from(c)))
                    {
                        self.expanded_nodes_used = saved_nodes;
                        self.expanded_text_bytes_used = saved_bytes;
                        return Ok(None);
                    }
                    super::formatting::push_text_tokens(&text, &mut inlines, 0);
                }
                continue;
            }
            // Skip `<w:r>[<w:rPr>...</w:rPr>]<w:footnoteRef/></w:r>` or `<w:endnoteRef/>`.
            let ref_el = if ns.is_w_tag(first, KnownTag::RPr) {
                match r_children.next() {
                    Some(second) if r_children.next().is_none() => second,
                    _ => {
                        self.expanded_nodes_used = saved_nodes;
                        self.expanded_text_bytes_used = saved_bytes;
                        return Ok(None);
                    }
                }
            } else if r_children.next().is_none() {
                first
            } else {
                self.expanded_nodes_used = saved_nodes;
                self.expanded_text_bytes_used = saved_bytes;
                return Ok(None);
            };
            if ns.in_w(ref_el) && matches!(ref_el.local(), "footnoteRef" | "endnoteRef") {
                self.charge_expanded_node()?;
                continue;
            }
            self.expanded_nodes_used = saved_nodes;
            self.expanded_text_bytes_used = saved_bytes;
            return Ok(None);
        }

        super::formatting::trim_para_edges_in_place(&mut inlines);
        if inlines.is_empty() {
            Ok(Some(Inline::Note(Vec::new())))
        } else {
            self.has_notes = true;
            Ok(Some(Inline::Note(vec![Block::Para(inlines)])))
        }
    }

    /// Returns the `comment-start` span of a `w:commentRangeStart`, with the
    /// comment text. Only `--track-changes=all` keeps comments, and only a
    /// comment that `word/comments.xml` has gives a span.
    pub(super) fn comment_start(&mut self, el: ElemRef<'_>, ns: &DocxNs) -> Result<Option<Inline>> {
        let Some(id) = ns.w_attr(el, "id") else {
            return Ok(None);
        };
        let Some(comment) = self.comments.comments.get(id) else {
            return Ok(None);
        };
        if self.options.track_changes != TrackChanges::AllChanges {
            return Ok(None);
        }
        let author = comment.author.clone();
        let date = comment.date.clone();
        let content = self.expand_comment(id)?;
        let mut pairs = vec![("comment-id".into_text(), text_from(id))];
        if !author.is_empty() {
            pairs.push(("author".into_text(), author));
        }
        if !date.is_empty() {
            pairs.push(("date".into_text(), date));
        }
        Ok(Some(Inline::span(
            Attr::new("", vec!["comment-start".into_text()], pairs),
            content,
        )))
    }

    /// Returns the empty `comment-end` span of a `w:commentRangeEnd`, with
    /// the rules of [`Converter::comment_start`].
    pub(super) fn comment_end(&self, el: ElemRef<'_>, ns: &DocxNs) -> Option<Inline> {
        let id = ns.w_attr(el, "id")?;
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> keeps the end of a comment that has no definition.
        (self.options.track_changes == TrackChanges::AllChanges
            && (!self.context.compat_mode().is_native() || self.comments.comments.contains_key(id)))
        .then(|| {
            Inline::span(
                Attr::new(
                    "",
                    vec!["comment-end".into_text()],
                    vec![("comment-id".into_text(), text_from(id))],
                ),
                Vec::new(),
            )
        })
    }

    pub(super) fn expand_comment(&mut self, id: &str) -> Result<Vec<Inline>> {
        self.charge_expanded_node()?;
        if self.active_comments.contains(id) {
            return Ok(Vec::new());
        }
        let comments = self.comments;
        let Some(comment) = comments.comments.get(id) else {
            return Ok(Vec::new());
        };
        let Some(doc) = comments.doc.as_ref() else {
            return Ok(Vec::new());
        };

        self.active_comments.insert(text_from(id));
        let res = self.parse_body_children(
            doc.elem(comment.element),
            &comments.ns,
            &comments.part_path,
            PartRels::Lazy(&comments.rels),
        );
        self.active_comments.remove(id);
        let items = res?;

        let mut blocks = self.build_blocks(items, false, true)?;
        trim_all_block_edges(&mut blocks, self.keep_heading_edges());
        let mut out = Vec::new();
        for (idx, block) in blocks.into_iter().enumerate() {
            if idx > 0 && !out.is_empty() {
                out.push(Inline::LineBreak);
            }
            match block {
                Block::Para(inlines) | Block::Plain(inlines) => out.extend(inlines),
                _ => {}
            }
        }
        Ok(out)
    }

    pub(super) fn parse_drawing(
        &mut self,
        drawing: ElemRef<'_>,
        scope: PartScope<'_>,
        atoms: &mut Vec<RunAtom>,
        extra: &mut ParaExtra,
    ) -> Result<()> {
        let ns = scope.ns;
        for container in drawing.elements() {
            if !ns.is_wp(container, "inline") && !ns.is_wp(container, "anchor") {
                continue;
            }
            let (width, height) = container
                .elements()
                .find(|&c| ns.is_wp(c, "extent"))
                .map(|ext| {
                    let cx = ext
                        .attr_local("cx")
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|&v| v > 0.0)
                        .map(emu_to_inches);
                    let cy = ext
                        .attr_local("cy")
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|&v| v > 0.0)
                        .map(emu_to_inches);
                    (cx, cy)
                })
                .unwrap_or((None, None));

            let doc_pr = container.elements().find(|&c| ns.is_wp(c, "docPr"));
            let descr = doc_pr.and_then(|d| d.attr_local("descr")).unwrap_or("");
            let title = doc_pr.and_then(|d| d.attr_local("title")).unwrap_or("");
            let link_rid = doc_pr
                .and_then(|d| d.elements().find(|&c| ns.is_a(c, "hlinkClick")))
                .and_then(|h| ns.r_attr(h, "id"));

            let [svg, fallback] = find_blip_rids(container, ns);
            let rids = if self.context.compat_mode().is_native() {
                [svg, fallback]
            } else {
                [svg.or(fallback), None]
            };
            let mut image = None;
            for rid in rids.into_iter().flatten() {
                image = self.load_image(
                    rid,
                    scope,
                    ImageMeta {
                        width: width.clone(),
                        height: height.clone(),
                        descr,
                        title,
                    },
                )?;
                if image.is_some() {
                    break;
                }
            }
            if let Some(img) = image {
                let wrapped = if let Some(lrid) = link_rid
                    && let Some(rel) =
                        scope
                            .rels
                            .get(lrid, scope.path, self.archive, self.context)?
                {
                    if rel.target.starts_with('#') {
                        self.has_hash_links = true;
                    }
                    Inline::link(
                        Attr::default(),
                        vec![img],
                        Target::new(text_from(rel.target), ""),
                    )
                } else {
                    img
                };
                atoms.push(RunAtom::Inline(Box::new(wrapped)));
                continue;
            }

            if let Some(txbx) = find_txbx_content(container, ns) {
                self.push_text_box(txbx, scope, extra)?;
            }
        }
        Ok(())
    }

    pub(super) fn parse_vml_pict(
        &mut self,
        pict: ElemRef<'_>,
        scope: PartScope<'_>,
        atoms: &mut Vec<RunAtom>,
        extra: &mut ParaExtra,
    ) -> Result<()> {
        let ns = scope.ns;
        let mut stack = vec![pict];
        while let Some(el) = stack.pop() {
            if ns.is_v(el, "imagedata") {
                if let Some(rid) = ns.r_attr(el, "id") {
                    let title = el.attr_local("title").unwrap_or("");
                    let meta = ImageMeta {
                        width: None,
                        height: None,
                        descr: "",
                        title,
                    };
                    if let Some(img) = self.load_image(rid, scope, meta)? {
                        atoms.push(RunAtom::Inline(Box::new(img)));
                    }
                }
                continue;
            }
            if ns.is_w(el, "txbxContent") {
                self.push_text_box(el, scope, extra)?;
                continue;
            }
            let start = stack.len();
            stack.extend(el.elements());
            stack.at_mut(start..).reverse();
        }
        Ok(())
    }

    fn push_text_box(
        &mut self,
        content: ElemRef<'_>,
        scope: PartScope<'_>,
        extra: &mut ParaExtra,
    ) -> Result<()> {
        let items = self.parse_body_children(content, scope.ns, scope.path, scope.rels)?;
        let is_cap = items.iter().any(|it| {
            matches!(it, BodyItem::Para(p) if is_caption_style(&p.style_names) || p.has_seq_any)
        });
        let blocks = self.build_blocks(items, false, true)?;
        if is_cap {
            extra.caption_blocks.extend(blocks);
        } else {
            extra.extra_blocks.extend(blocks);
        }
        Ok(())
    }

    fn load_image(
        &mut self,
        rid: &str,
        scope: PartScope<'_>,
        meta: ImageMeta<'_>,
    ) -> Result<Option<Inline>> {
        let ImageMeta {
            width,
            height,
            descr,
            title,
        } = meta;
        let part_path = scope.path;
        let Some(rel) = scope.rels.get(rid, part_path, self.archive, self.context)? else {
            return Ok(None);
        };
        let mut kvs = Vec::new();
        if let Some(w) = width {
            kvs.push(("width".into_text(), w));
        }
        if let Some(h) = height {
            kvs.push(("height".into_text(), h));
        }
        let alt = tokenize_plain_inlines(descr);

        if rel.external {
            return Ok(Some(Inline::image(
                Attr::new("", vec![], kvs),
                alt,
                Target::new(text_from(rel.target), title),
            )));
        }

        let Some(resolved) = resolve_target(part_path, rel.target) else {
            return Ok(None);
        };
        if let Some(cached) = self.media_cache.get(&resolved) {
            return Ok(cached.as_ref().map(|key| {
                Inline::image(
                    Attr::new("", vec![], kvs),
                    alt,
                    Target::new(key.clone(), title),
                )
            }));
        }
        let bytes = match self.archive.read(&resolved) {
            Ok(Some(bytes)) => bytes,
            Ok(None) | Err(ArchiveError::Corrupt { .. }) => {
                self.media_cache.insert(resolved, None);
                return Ok(None);
            }
            Err(err) => {
                self.media_cache.insert(resolved, None);
                return Err(map_read_error(err).into());
            }
        };
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> names the type from the extension of the part.
        let mime = if self.context.compat_mode().is_native() {
            image_size_and_mime(&bytes, Some(&resolved)).1
        } else {
            mime::by_path(&resolved)
        };
        let key = media_name(&resolved, "word/", &bytes);
        let mime_type = text_from(mime.unwrap_or(OCTET_STREAM));
        self.context.media.insert(
            key.clone(),
            MediaItem {
                mime_type,
                contents: bytes,
            },
        );
        self.media_cache.insert(resolved, Some(key.clone()));
        Ok(Some(Inline::image(
            Attr::new("", vec![], kvs),
            alt,
            Target::new(key, title),
        )))
    }
}

/// Returns `true` for the paragraph that Pandoc writes for a horizontal rule:
/// no paragraph properties, and one run that holds one `w:pict` with one
/// `v:rect`.
pub(super) fn is_vml_rule(el: ElemRef<'_>, ns: &DocxNs) -> bool {
    only_element(el)
        .filter(|&run| ns.is_w(run, "r"))
        .and_then(only_element)
        .filter(|&pict| ns.is_w(pict, "pict"))
        .and_then(only_element)
        .is_some_and(|rect| ns.is_v(rect, "rect"))
}

fn only_element(el: ElemRef<'_>) -> Option<ElemRef<'_>> {
    let mut elements = el.elements();
    elements.next().filter(|_| elements.next().is_none())
}

pub(super) fn choose_alternate_content<'a>(el: ElemRef<'a>, ns: &DocxNs) -> Option<ElemRef<'a>> {
    el.elements()
        .find(|&c| ns.is_mc(c, "Choice"))
        .or_else(|| el.elements().find(|&c| ns.is_mc(c, "Fallback")))
}

fn find_blip_rids<'a>(el: ElemRef<'a>, ns: &DocxNs) -> [Option<&'a str>; 2] {
    let mut stack = vec![el];
    while let Some(cur) = stack.pop() {
        if ns.is_a(cur, "blip") {
            let svg = cur
                .elements()
                .filter(|&c| ns.is_a(c, "extLst"))
                .flat_map(ElemRef::elements)
                .filter(|&c| ns.is_a(c, "ext"))
                .flat_map(ElemRef::elements)
                .find_map(|c| {
                    (c.ns_id() == SVG_NS_ID && c.local_is("svgBlip"))
                        .then(|| ns.r_attr(c, "embed"))
                        .flatten()
                });
            let fallback = ns.r_attr(cur, "embed").or_else(|| ns.r_attr(cur, "link"));
            if svg.is_some() || fallback.is_some() {
                return [svg, fallback];
            }
        }
        let start = stack.len();
        stack.extend(cur.elements().filter(|&c| !ns.is_wps(c, "txbx")));
        stack.at_mut(start..).reverse();
    }
    [None, None]
}

fn find_txbx_content<'a>(el: ElemRef<'a>, ns: &DocxNs) -> Option<ElemRef<'a>> {
    let mut stack = vec![el];
    while let Some(cur) = stack.pop() {
        if ns.is_w(cur, "txbxContent") {
            return Some(cur);
        }
        if ns.is_pic(cur, "pic") {
            continue;
        }
        let start = stack.len();
        stack.extend(cur.elements());
        stack.at_mut(start..).reverse();
    }
    None
}

fn emu_to_inches(emu: f64) -> Text {
    use std::fmt::Write;
    let inches = emu / 914_400.0;
    let mut out = Text::default();
    let _ = write!(out, "{inches}");
    if !out.contains('.') && !out.contains('e') && !out.contains('E') {
        out.push_str(".0");
    }
    out.push_str("in");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_prefers_the_svg_relationship() {
        let limits = XmlBudget::default();
        for (fallback, raster) in [("", None), (r#"r:embed="fallback""#, Some("fallback"))] {
            let input = format!(
                r#"<a:blip {fallback}
                    xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                    xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                    <a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}">
                        <vector:svgBlip xmlns:vector="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="svg"/>
                    </a:ext></a:extLst>
                </a:blip>"#,
            );
            let doc = CompactDoc::parse_bytes(input.into_bytes(), &limits).expect("drawing XML");
            assert_eq!(
                find_blip_rids(doc.root(), &DocxNs::from_doc(&doc)),
                [Some("svg"), raster]
            );
        }
    }

    #[test]
    fn replaced_relationship_overwrites_internal_target_in_fast_and_fallback_paths() {
        let rels_replaced_by_external = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com" TargetMode="External"/>
</Relationships>"#;
        let limits = XmlBudget::default();
        let fast = RelsIndex::parse_bytes(rels_replaced_by_external.as_bytes().to_vec(), &limits)
            .expect("valid rels");
        assert!(
            fast.find_internal_target("word/document.xml", "/styles")
                .is_none()
        );
        let r1 = fast.get("rId1").expect("rId1 present");
        assert!(r1.external);
        assert_eq!(r1.target, "https://example.com");

        let doc = CompactDoc::parse_bytes(rels_replaced_by_external.as_bytes().to_vec(), &limits)
            .expect("doc");
        let fallback = RelsIndex::from_doc(&doc);
        assert!(
            fallback
                .find_internal_target("word/document.xml", "/styles")
                .is_none()
        );
        let r1_fb = fallback.get("rId1").expect("rId1 present");
        assert!(r1_fb.external);
        assert_eq!(r1_fb.target, "https://example.com");

        // Replacing an internal relationship with a newer internal target also wins.
        let rels_replaced_by_internal = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="old_styles.xml"/>
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="new_styles.xml"/>
</Relationships>"#;
        let fast2 = RelsIndex::parse_bytes(rels_replaced_by_internal.as_bytes().to_vec(), &limits)
            .expect("valid rels");
        assert_eq!(
            fast2.find_internal_target("word/document.xml", "/styles"),
            Some("word/new_styles.xml".to_string())
        );
        let doc2 = CompactDoc::parse_bytes(rels_replaced_by_internal.as_bytes().to_vec(), &limits)
            .expect("doc2");
        let fb2 = RelsIndex::from_doc(&doc2);
        assert_eq!(
            fb2.find_internal_target("word/document.xml", "/styles"),
            Some("word/new_styles.xml".to_string())
        );
    }

    #[test]
    fn rels_root_rejects_duplicate_and_oversized_attributes() {
        let dup_xml = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships" a="1" a="2"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/" TargetMode="External"/></Relationships>"#;
        assert!(
            RelsIndex::parse_bytes(dup_xml.as_bytes().to_vec(), &XmlBudget::default()).is_err()
        );

        let mut tight = XmlBudget::default();
        tight.limits.max_attr_bytes = 16;
        let oversized_xml = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/" TargetMode="External"/></Relationships>"#;
        assert!(RelsIndex::parse_bytes(oversized_xml.as_bytes().to_vec(), &tight).is_err());
    }
}
