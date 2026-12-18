use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::ops::Range;
use std::sync::Arc;
use weavon_ast::SortCold as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;

use crate::Result;
use weavon_archive::media::is_safe_media_path;
use weavon_archive::opc::{Relationship, parse_relationships, rels_part_for, resolve_target};
use weavon_archive::xml::{QName, XmlDoc, XmlElement, XmlNode, decode_utf8, escape_xml_attr};
use weavon_archive::zip::ArchiveWriter;
use weavon_ast::Meta;
use weavon_core::{Context, Error, OfficeShadow, SourcePackage};

use super::{
    DECL, DOC, NUMBERING, Reference, Renderer, STYLES, TYPES, W, content_type, is_kind,
    override_mime, parse_part, relationships, size_error, to_usize, wrapped, zip_error,
};
use crate::ns::DocxNs;
use crate::writer::metadata;
use crate::writer::xml::{Budget, Xml};
use crate::writer::{LinkPart, PartLinks};
use crate::xml::CompactDoc;

const CORE_PATH: &str = "docProps/core.xml";
const CORE_REL_KIND: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const CP_NS: &str = "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";
const DCTERMS_NS: &str = "http://purl.org/dc/terms/";

const CORE_PROPERTIES: &[(&str, &str, &str, &str, &str)] = &[
    ("title", DC_NS, "dc", "title", ""),
    ("author", DC_NS, "dc", "creator", "; "),
    ("description", DC_NS, "dc", "description", ""),
    ("lang", DC_NS, "dc", "language", ""),
    ("subject", DC_NS, "dc", "subject", ""),
    ("keywords", CP_NS, "cp", "keywords", ", "),
];

pub(super) struct Binding {
    main: String,
    core: String,
    types: Option<XmlDoc>,
    document: XmlDoc,
    pub(super) part_names: HashSet<String>,
    pub(super) first_id: u64,
    pub(super) colliding_ids: Vec<(IdKind, u64)>,
    pub(super) bookmarks: HashSet<String>,
    pub(super) comments: Vec<(u64, String)>,
    pub(super) next_link_ids: [u64; 2],
}

pub(super) fn load(package: &SourcePackage, context: &Context) -> Result<Reference> {
    let part = |path: &str| -> Result<Option<XmlDoc>> {
        package
            .get(path)
            .map(|bytes| parse_part(bytes, path, context))
            .transpose()
    };
    let root_rels = part("_rels/.rels")?.map(|root| parse_relationships(&root));
    let main = root_rels
        .as_deref()
        .and_then(|rels| {
            rels.iter()
                .find(|rel| is_kind(rel, "officeDocument") && !rel.external)
        })
        .and_then(|rel| resolve_target("", &rel.target))
        .unwrap_or_else(|| DOC.into());
    let core = root_rels
        .as_deref()
        .and_then(|rels| {
            rels.iter()
                .find(|rel| !rel.external && rel.kind.as_str() == CORE_REL_KIND)
        })
        .and_then(|rel| resolve_target("", &rel.target))
        .filter(|path| is_safe_media_path(path))
        .unwrap_or_else(|| CORE_PATH.into());
    let rels = part(&rels_part_for(&main))?.map_or_else(Vec::new, |doc| parse_relationships(&doc));
    let path = |kind, fallback: &str| {
        rels.iter()
            .find(|rel| is_kind(rel, kind) && !rel.external)
            .and_then(|rel| resolve_target(&main, &rel.target))
            .unwrap_or_else(|| fallback.to_owned())
    };
    let document = part(&main)?
        .ok_or_else(|| crate::writer::parse_err("The DOCX document part is missing."))?;
    let styles = part(&path("styles", STYLES))?;
    let numbering = part(&path("numbering", NUMBERING))?;
    let mut comments: Vec<(u64, String)> = Vec::new();
    if let Some(doc) = part(&path("comments", "word/comments.xml"))? {
        for comment in doc.root.children_ns(W, "comment") {
            if let Some(id) = comment.attr(W, "id").and_then(|s| s.parse().ok()) {
                let text = comment.all_text().into_string();
                if let Some((_, existing)) = comments.iter_mut().find(|(k, _)| *k == id) {
                    *existing = text;
                } else {
                    comments.push((id, text));
                }
            }
        }
    }
    let next_link_id = |kind, fallback| -> Result<u64> {
        let rels_path = rels_part_for(&path(kind, fallback));
        Ok(part(&rels_path)?
            .map(|doc| {
                parse_relationships(&doc)
                    .iter()
                    .filter_map(|rel| rel.id.strip_prefix("rId")?.parse::<u64>().ok())
                    .max()
                    .map_or(1, |id| id.saturating_add(1))
            })
            .unwrap_or(1))
    };
    let next_link_ids = [
        next_link_id("footnotes", "word/footnotes.xml")?,
        next_link_id("comments", "word/comments.xml")?,
    ];
    let mut bookmarks = HashSet::new();
    let mut elements = vec![&document.root];
    let word = document.root.name.ns.as_deref().unwrap_or(W);
    while let Some(element) = elements.pop() {
        if element.name.local == "bookmarkStart"
            && element.name.ns.as_deref() == Some(word)
            && let Some(name) = element.attr(word, "name")
        {
            bookmarks.insert(name.to_owned());
        }
        elements.extend(element.elements());
    }
    let limits = weavon_archive::xml::XmlBudget::new(
        weavon_archive::xml::XmlLimits::from_conversion_limits(&context.conversion_limits()),
    );
    let compact = package
        .get(&main)
        .and_then(|bytes| CompactDoc::parse_bytes(bytes.to_vec(), &limits).ok());
    let section = compact.as_ref().and_then(|doc| {
        let ns = DocxNs::from_arena(doc.arena());
        let body = ns.w_child(doc.root(), "body")?;
        body.elements()
            .filter(|&child| ns.is_w(child, "sectPr"))
            .last()?
            .raw_xml()
    });
    let mut sorted_kinds: Vec<(u64, u8)> = Vec::new();
    let mut colliding_ids = Vec::new();
    if let Some(xml) = package
        .get(&main)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
    {
        for_each_word_id(xml, &mut |kind, id, _| {
            if let Some(kind) = kind {
                let bit = match kind {
                    IdKind::Comment => 1u8,
                    IdKind::Bookmark => 2u8,
                    IdKind::Revision => 4u8,
                };
                if let Some((_, mask)) = sorted_kinds.iter_mut().find(|(k, _)| *k == id) {
                    *mask |= bit;
                } else {
                    sorted_kinds.push((id, bit));
                }
            }
        });
    }
    sorted_kinds.sort_cold_by_key(|&(id, _)| id);
    for (id, mask) in sorted_kinds {
        let keep = [
            (IdKind::Comment, 1u8),
            (IdKind::Bookmark, 2u8),
            (IdKind::Revision, 4u8),
        ]
        .into_iter()
        .filter(|&(_, bit)| mask & bit != 0)
        .map(|(kind, _)| kind);
        colliding_ids.extend(keep.skip(1).map(|kind| (kind, id)));
    }
    let mut max_id = 0u64;
    for (path, bytes) in &package.entries {
        if path.ends_with(".xml")
            && let Ok(xml) = std::str::from_utf8(bytes)
        {
            for_each_word_id(xml, &mut |_, id, _| {
                if id > max_id {
                    max_id = id;
                }
            });
        }
    }
    let first_id = max_id + 1;
    let mut reference = Reference {
        section: String::new(),
        width: 7920,
        page_points: None,
        styles,
        numbering,
        relations: rels,
        settings: None,
        parts: Vec::new(),
        order: Vec::new(),
        types: HashMap::new(),
        used: 0,
        source: None,
    };
    // The renderer uses the page width for figures and generated table columns.
    reference.read_section(&document, context)?;
    if let Some(section) = section {
        reference.section = section.to_owned();
    }
    reference.source = Some(Binding {
        main,
        core,
        types: part(TYPES)?,
        document,
        part_names: package.entries.keys().cloned().collect(),
        first_id,
        colliding_ids,
        bookmarks,
        comments,
        next_link_ids,
    });
    Ok(reference)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::writer) enum IdKind {
    Comment,
    Bookmark,
    Revision,
}

#[inline(never)]
pub(in crate::writer) fn for_each_word_id(
    xml: &str,
    visit: &mut dyn FnMut(Option<IdKind>, u64, Range<usize>),
) {
    let mut remaining = xml;
    while let Some(start) = remaining.find('<') {
        let tag = remaining.at(start + 1..);
        if let Some((_, close)) = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>")]
            .into_iter()
            .find(|(prefix, _)| tag.starts_with(prefix))
        {
            let Some(end) = tag.find(close) else { return };
            remaining = tag.at(end + close.len()..);
            continue;
        }
        let Some(end) = opening_end(tag) else { return };
        let offset = xml.len() - tag.len();
        let attributes = tag.at(..end);
        remaining = tag.at(end + 1..);
        let Some(name_end) = attributes.find(char::is_whitespace) else {
            continue;
        };
        let name = attributes.at(..name_end);
        let kind = weavon_ast::match_name! { name,
            "w:comment" | "w:commentRangeStart" | "w:commentRangeEnd" | "w:commentReference" => {
                Some(IdKind::Comment)
            },
            "w:bookmarkStart" | "w:bookmarkEnd" => Some(IdKind::Bookmark),
            "w:ins" | "w:del" | "w:moveFrom" | "w:moveTo" => Some(IdKind::Revision),
            _ => None,
        };
        let mut attrs = attributes.at(name_end..);
        while !attrs.trim().is_empty() {
            attrs = attrs.trim_start();
            let Some((key, value)) = attrs.split_once('=') else {
                break;
            };
            let value = value.trim_start();
            let Some(quote @ ('"' | '\'')) = value.chars().next() else {
                break;
            };
            let value = value.at(1..);
            let Some(value_end) = value.find(quote) else {
                break;
            };
            attrs = value.at(value_end + 1..);
            if key.trim_end() == "w:id"
                && let Ok(id) = value.at(..value_end).parse::<u32>()
            {
                let start = offset + attributes.len() - value.len();
                visit(kind, u64::from(id), start..start + value_end);
                break;
            }
        }
    }
}

fn opening_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (index, ch) in tag.char_indices() {
        if quote == Some(ch) {
            quote = None;
        } else if quote.is_none() {
            match ch {
                '\'' | '"' => quote = Some(ch),
                '>' => return Some(index),
                _ => {}
            }
        }
    }
    None
}

fn qualified_name(element: &XmlElement) -> String {
    element.name.prefix.as_ref().map_or_else(
        || element.name.local.to_string(),
        |prefix| weavon_data::concat3(prefix, ":", &(element.name.local)),
    )
}

fn append_children(original: &[u8], root: &XmlElement, children: &str) -> Result<Vec<u8>> {
    if children.is_empty() {
        return Ok(original.to_vec());
    }
    let xml = decode_utf8(original).map_err(|error| Error::Parse(error.format_pandoc()))?;
    let name = qualified_name(root);
    if let Some(end) = xml.rfind(&weavon_data::concat2("</", &name)) {
        return Ok(weavon_data::concat3(xml.at(..end), children, xml.at(end..)).into_bytes());
    }
    let start = xml
        .find(&weavon_data::concat2("<", &name))
        .ok_or_else(size_error)?;
    let end = start + opening_end(xml.at(start..)).ok_or_else(size_error)?;
    let empty = xml.at(..end).strip_suffix('/').ok_or_else(size_error)?;
    Ok(format!("{empty}>{children}</{name}>{}", &xml[end + 1..]).into_bytes())
}

fn merge_namespaces(target: &mut String, tag: &str, source: &XmlElement) {
    let Some(start) = target.find(tag) else {
        return;
    };
    let Some(end) = opening_end(target.at(start..)).map(|end| start + end) else {
        return;
    };
    let mut extra = String::new();
    for (prefix, uri) in &source.ns_decls {
        let name = prefix.as_ref().map_or_else(
            || "xmlns".into(),
            |prefix| weavon_data::concat2("xmlns:", prefix),
        );
        if !target
            .at(start..end)
            .contains(&weavon_data::concat2(&name, "="))
        {
            let _ = write!(extra, " {name}=\"");
            escape_xml_attr(uri, &mut extra);
            extra.push('"');
        }
    }
    for (name, value) in &source.attrs {
        let name = name.prefix.as_ref().map_or_else(
            || name.local.to_string(),
            |prefix| weavon_data::concat3(prefix, ":", &(name.local)),
        );
        if !target
            .at(start..end)
            .contains(&weavon_data::concat2(&name, "="))
        {
            let _ = write!(extra, " {name}=\"");
            escape_xml_attr(value, &mut extra);
            extra.push('"');
        }
    }
    target.insert_str(end, &extra);
}

pub(super) fn finish(
    mut renderer: Renderer<'_>,
    mut reference: Reference,
    binding: Binding,
    mut document: String,
    meta: &Meta,
    stamp: i64,
) -> Result<Vec<u8>> {
    let package = renderer
        .replay
        .as_ref()
        .map(|replay| Arc::clone(&replay.shadow.package))
        .ok_or_else(size_error)?;
    merge_namespaces(&mut document, "<w:document", &binding.document.root);
    if let Some(body) = binding.document.root.child(W, "body") {
        merge_namespaces(&mut document, "<w:body", body);
    }
    let mut types = renderer.budget.xml();
    let new_parts = NewParts::reserve(
        &mut renderer,
        reference.styles.is_none(),
        &binding.main,
        &mut types,
    )?;
    let mut update = PackageUpdate {
        package: &package,
        budget: &renderer.budget,
        context: renderer.context,
        parts: vec![(binding.main.clone(), document.into_bytes())],
    };

    // Keep these parts byte for byte unless rendering added content to them.
    let styles = reference.part_path(&binding.main, STYLES, "styles");
    if reference.styles.is_some() {
        let additions = renderer.styles.additions(&renderer.budget)?;
        if let (Some(original), Some(root)) = (package.get(&styles), reference.styles.take())
            && !additions.is_empty()
        {
            update.set(styles, append_children(original, &root.root, &additions)?);
        }
    } else if let Some(path) = new_parts.styles {
        update.set(
            path,
            renderer.styles.finish(None, &renderer.budget)?.into_bytes(),
        );
    }
    if let Some(path) = new_parts.numbering {
        update.set(
            path,
            renderer
                .numbering
                .finish(reference.numbering.take(), &renderer.budget)?
                .into_bytes(),
        );
    }

    let notes = [
        NotePart {
            kind: "comments",
            part: LinkPart::Comments,
            path: new_parts.comments,
            prefix: "",
            content: renderer.comments,
        },
        NotePart {
            kind: "footnotes",
            part: LinkPart::Footnotes,
            path: new_parts.footnotes,
            prefix: crate::writer::notes::SEPARATORS,
            content: renderer.notes,
        },
    ];
    for note in notes {
        update.note_part(
            note,
            renderer.part_links.as_ref(),
            &renderer.updated_comment_ids,
        )?;
    }
    for (_, image) in renderer.media {
        let path = weavon_data::concat2("word/", &(image.target));
        if !package.entries.contains_key(&path) {
            content_type(&mut types, &path, &image.mime);
        }
        update.set(path, image.bytes);
    }
    update.main_relationships(
        &binding.main,
        renderer.relations.at_mut(reference.relations.len()..),
    )?;

    let shadow = renderer
        .replay
        .as_ref()
        .map(|replay| &replay.shadow)
        .ok_or_else(size_error)?;
    update.core_part(&binding.core, meta, shadow, stamp, &mut types)?;
    update.content_types(types.into_string()?, binding.types)?;
    write_package(&package, &update.parts, update.context, stamp)
}

struct NewParts {
    styles: Option<String>,
    numbering: Option<String>,
    comments: Option<String>,
    footnotes: Option<String>,
}

impl NewParts {
    fn reserve(
        renderer: &mut Renderer<'_>,
        needs_styles: bool,
        main: &str,
        types: &mut Xml,
    ) -> Result<Self> {
        let styles = needs_styles
            .then(|| reserve_part(renderer, main, types, "styles", STYLES))
            .transpose()?;
        let numbering = renderer
            .numbering
            .has_lists()
            .then(|| reserve_part(renderer, main, types, "numbering", NUMBERING))
            .transpose()?;
        let comments = (!renderer.comments.is_empty())
            .then(|| reserve_part(renderer, main, types, "comments", "word/comments.xml"))
            .transpose()?;
        let footnotes = (!renderer.notes.is_empty())
            .then(|| reserve_part(renderer, main, types, "footnotes", "word/footnotes.xml"))
            .transpose()?;
        Ok(Self {
            styles,
            numbering,
            comments,
            footnotes,
        })
    }
}

struct NotePart {
    kind: &'static str,
    part: LinkPart,
    path: Option<String>,
    prefix: &'static str,
    content: Xml,
}

struct PackageUpdate<'r> {
    package: &'r SourcePackage,
    budget: &'r Budget,
    context: &'r Context,
    parts: Vec<(String, Vec<u8>)>,
}

impl PackageUpdate<'_> {
    fn set(&mut self, key: String, val: Vec<u8>) {
        if let Some((_, existing)) = self.parts.iter_mut().find(|(k, _)| *k == key) {
            *existing = val;
        } else {
            self.parts.push((key, val));
        }
    }

    fn note_part(
        &mut self,
        note: NotePart,
        part_links: Option<&[PartLinks; 2]>,
        updated_comment_ids: &[u64],
    ) -> Result<()> {
        let NotePart {
            kind,
            part,
            path,
            prefix,
            content,
        } = note;
        let Some(path) = path else { return Ok(()) };
        let bytes = if let Some(original) = self.package.get(&path) {
            let mut root = parse_part(original, &path, self.context)?;
            let mut updated = String::new();
            let original = if matches!(part, LinkPart::Comments) && !updated_comment_ids.is_empty()
            {
                root.root.children.retain(|node| {
                    !matches!(node, XmlNode::Element(comment)
                    if comment.name.ns.as_deref() == Some(W) && comment.name.local == "comment"
                        && comment.attr(W, "id").and_then(|id| id.parse().ok())
                            .is_some_and(|id| updated_comment_ids.contains(&id)))
                });
                root.root.write_to(&mut updated);
                updated.as_bytes()
            } else {
                original
            };
            append_children(original, &root.root, &content.into_string()?)?
        } else {
            wrapped(self.budget, kind, prefix, content)?.into_bytes()
        };
        if let Some(parts) = part_links
            && let Some(links) = parts.get(part as usize)
            && !links.relations.is_empty()
        {
            let rels_path = rels_part_for(&path);
            let xml = relationships(self.budget, links.relations.iter(), |_| true)?;
            let bytes = if let Some(original) = self.package.get(&rels_path) {
                let root = parse_part(original, &rels_path, self.context)?;
                append_children(
                    original,
                    &root.root,
                    relationship_children(&xml).unwrap_or_default(),
                )?
            } else {
                xml.into_bytes()
            };
            self.set(rels_path, bytes);
        }
        self.set(path, bytes);
        Ok(())
    }

    fn main_relationships(&mut self, main: &str, additions: &mut [Relationship]) -> Result<()> {
        let rels_path = rels_part_for(main);
        if main != DOC {
            for rel in additions
                .iter_mut()
                .filter(|rel| is_kind(rel, "image") && !rel.external)
            {
                rel.target = weavon_data::concat2("/word/", &(rel.target)).into_text();
            }
        }
        if additions.is_empty() {
            return Ok(());
        }
        let xml = relationships(self.budget, additions.iter(), |_| true)?;
        let bytes = if let (Some(original), Some(children)) =
            (self.package.get(&rels_path), relationship_children(&xml))
        {
            let root = parse_part(original, &rels_path, self.context)?;
            append_children(original, &root.root, children)?
        } else {
            xml.into_bytes()
        };
        self.set(rels_path, bytes);
        Ok(())
    }

    fn core_part(
        &mut self,
        core: &str,
        meta: &Meta,
        shadow: &OfficeShadow,
        stamp: i64,
        types: &mut Xml,
    ) -> Result<()> {
        let Some(core_bytes) = update_core_properties(
            self.package,
            core,
            meta,
            shadow,
            stamp,
            self.budget,
            self.context,
        )?
        else {
            return Ok(());
        };
        if !self.package.entries.contains_key(core) {
            if let Some(mime) = override_mime(CORE_PATH) {
                content_type(types, core, &mime);
            }
            if let Some(original_root_rels) = self.package.get("_rels/.rels") {
                let root = parse_part(original_root_rels, "_rels/.rels", self.context)?;
                let existing = parse_relationships(&root);
                if !existing
                    .iter()
                    .any(|rel| !rel.external && rel.kind.as_str() == CORE_REL_KIND)
                {
                    let next_id = existing
                        .iter()
                        .filter_map(|rel| rel.id.strip_prefix("rId")?.parse::<u64>().ok())
                        .max()
                        .map_or(1, |id| id.saturating_add(1));
                    let rel = Relationship {
                        id: weavon_ast::join_text!("rId", next_id).into_text(),
                        kind: CORE_REL_KIND.into_text(),
                        target: core.to_owned().into_text(),
                        external: false,
                    };
                    let xml = relationships(self.budget, [&rel], |_| false)?;
                    if let Some(children) = relationship_children(&xml) {
                        self.set(
                            "_rels/.rels".into(),
                            append_children(original_root_rels, &root.root, children)?,
                        );
                    }
                }
            }
        }
        self.set(core.to_owned(), core_bytes);
        Ok(())
    }

    fn content_types(&mut self, types: String, source_types: Option<XmlDoc>) -> Result<()> {
        if types.is_empty() {
            return Ok(());
        }
        let (original, root) = match (self.package.get(TYPES), source_types) {
            (Some(original), Some(types)) => (original, types),
            _ => {
                return Err(
                    Error::Parse("The DOCX content types part is missing.".into_text()).into(),
                );
            }
        };
        self.set(TYPES.into(), append_children(original, &root.root, &types)?);
        Ok(())
    }
}

fn update_core_properties(
    package: &SourcePackage,
    core_path: &str,
    meta: &Meta,
    shadow: &OfficeShadow,
    stamp: i64,
    budget: &Budget,
    context: &Context,
) -> Result<Option<Vec<u8>>> {
    let any_modified = CORE_PROPERTIES.iter().any(|&(key, _, _, _, separator)| {
        meta.0.get(key).is_some_and(|value| {
            let desired = metadata::core_value(value, separator);
            !shadow
                .blocks
                .contains_key(&crate::shadow::meta_property_hash(key, &desired))
        })
    });
    if !any_modified {
        return Ok(None);
    }
    let Some(original) = package.get(core_path) else {
        return Ok(Some(metadata::core(budget, meta, stamp)?.into_bytes()));
    };
    let mut doc = parse_part(original, core_path, context)?;
    let mut changed = false;
    for &(key, ns_uri, default_prefix, local, separator) in CORE_PROPERTIES {
        let Some(value) = meta.0.get(key) else {
            continue;
        };
        let desired = metadata::core_value(value, separator);
        if shadow
            .blocks
            .contains_key(&crate::shadow::meta_property_hash(key, &desired))
        {
            continue;
        }
        let text_nodes = || {
            if desired.is_empty() {
                Vec::new()
            } else {
                vec![XmlNode::Text(desired.clone().into_text())]
            }
        };
        if let Some(existing) = core_child_mut(&mut doc.root, ns_uri, local) {
            if existing.all_text().as_str() != desired.as_str() {
                existing.children = text_nodes();
                changed = true;
            }
        } else {
            let (prefix, child_ns_decls) = if let Some(existing_prefix) = doc
                .root
                .ns_decls
                .iter()
                .find_map(|(prefix, uri)| (uri.as_ref() == ns_uri).then(|| prefix.clone()))
            {
                (existing_prefix, Vec::new())
            } else if !doc
                .root
                .ns_decls
                .iter()
                .any(|(prefix, _)| prefix.as_deref() == Some(default_prefix))
            {
                let prefix = Some(Arc::from(default_prefix));
                doc.root.ns_decls.push((prefix.clone(), Arc::from(ns_uri)));
                (prefix, Vec::new())
            } else {
                let prefix = Some(Arc::from(default_prefix));
                (prefix.clone(), vec![(prefix, Arc::from(ns_uri))])
            };
            doc.root.children.push(XmlNode::Element(XmlElement {
                name: QName {
                    ns: Some(Arc::from(ns_uri)),
                    prefix,
                    local: local.into_text(),
                },
                attrs: Vec::new(),
                ns_decls: child_ns_decls,
                children: text_nodes(),
            }));
            changed = true;
        }
    }
    if !changed {
        return Ok(None);
    }
    if let Some(modified) = core_child_mut(&mut doc.root, DCTERMS_NS, "modified") {
        modified.children = vec![XmlNode::Text(metadata::iso_time(stamp).into_text())];
    }
    let mut out = String::from(DECL);
    doc.root.write_to(&mut out);
    Ok(Some(out.into_bytes()))
}

fn core_child_mut<'a>(
    root: &'a mut XmlElement,
    ns_uri: &str,
    local: &str,
) -> Option<&'a mut XmlElement> {
    root.children.iter_mut().find_map(|node| match node {
        XmlNode::Element(el) if el.name.ns.as_deref() == Some(ns_uri) && el.name.local == local => {
            Some(el)
        }
        _ => None,
    })
}

fn reserve_part(
    renderer: &mut Renderer<'_>,
    main: &str,
    types: &mut Xml,
    kind: &str,
    fallback: &str,
) -> Result<String> {
    if let Some(path) = renderer
        .relations
        .iter()
        .find(|rel| is_kind(rel, kind) && !rel.external)
        .and_then(|rel| resolve_target(main, &rel.target))
    {
        return Ok(path);
    }
    let id = renderer.id();
    renderer.relation(id, kind, &weavon_data::concat2("/", fallback), false)?;
    if let Some(mime) = override_mime(fallback) {
        content_type(types, fallback, &mime);
    }
    Ok(fallback.to_owned())
}

fn relationship_children(xml: &str) -> Option<&str> {
    let body = xml.split_once("<Relationships")?.1.split_once('>')?.1;
    body.strip_suffix("</Relationships>")
}

pub(in crate::writer) fn write_source(
    shadow: &OfficeShadow,
    context: &Context,
    stamp: i64,
) -> Result<Vec<u8>> {
    if let Some(bytes) = &shadow.archive {
        context.check_deadline()?;
        if shadow.package.entries.len() > context.limits.max_archive_entries {
            return Err(crate::writer::parse_err("DOCX archive entry limit exceeded.").into());
        }
        let limit = to_usize(context.limits.max_archive_size);
        if bytes.len() > limit
            || shadow.package.entries.values().map(Vec::len).sum::<usize>() > limit
        {
            return Err(size_error());
        }
        return Ok(bytes.to_vec());
    }
    write_package(&shadow.package, &[], context, stamp)
}

fn write_package(
    package: &SourcePackage,
    changed: &[(String, Vec<u8>)],
    context: &Context,
    stamp: i64,
) -> Result<Vec<u8>> {
    let limit = context.limits.max_archive_size;
    let mut writer = ArchiveWriter::with_input_limit(limit);
    let mut changed_sorted: Vec<(&String, &Vec<u8>)> =
        changed.iter().map(|(k, v)| (k, v)).collect();
    changed_sorted.sort_cold_by(|a, b| a.0.cmp(b.0));
    for (index, (name, bytes)) in changed_sorted
        .into_iter()
        .chain(
            package
                .entries
                .iter()
                .filter(|(name, _)| !changed.iter().any(|(k, _)| k == *name)),
        )
        .enumerate()
    {
        if index >= context.limits.max_archive_entries {
            return Err(crate::writer::parse_err("DOCX archive entry limit exceeded.").into());
        }
        writer
            .write_deflated_checked(name, bytes, Some(stamp), || context.check_deadline())?
            .map_err(zip_error)?;
    }
    let bytes = writer.finish().map_err(zip_error)?;
    if bytes.len() > to_usize(limit) {
        return Err(size_error());
    }
    Ok(bytes)
}
