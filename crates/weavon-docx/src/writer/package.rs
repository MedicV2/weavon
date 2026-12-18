use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;
mod source;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write;
use weavon_ast::SortCold as _;

use crate::Result;
use weavon_archive::media::{is_safe_media_path, mime_from_extension};
use weavon_archive::opc::{Relationship, parse_relationships, rels_part_for, resolve_target};
use weavon_archive::xml::{self, XmlBudget, XmlDoc, XmlElement, XmlLimits, XmlNode, XmlOptions};
use weavon_archive::zip::{Archive, ArchiveError, ArchiveLimits, ArchiveWriter};
use weavon_ast::Meta;
use weavon_core::{CompatMode, Context, Error, SourcePackage, WriterOptions};

pub(super) use source::{IdKind, for_each_word_id, write_source};

use super::Renderer;
use super::media::{fetch_url, is_file, is_web_url, resource_path};
use super::xml::{
    A, Budget, DECL, R, W, WORD_NAMESPACES, Xml, size_error, write_elements, write_pretty,
};

const DOC: &str = "word/document.xml";
const TYPES: &str = "[Content_Types].xml";
const DOC_RELS: &str = "word/_rels/document.xml.rels";
const NOTE_RELS: &str = "word/_rels/footnotes.xml.rels";
const COMMENT_RELS: &str = "word/_rels/comments.xml.rels";
const STYLES: &str = "word/styles.xml";
const NUMBERING: &str = "word/numbering.xml";
const RELS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

const STANDARD_RELS_COUNT: usize = 8;
const STANDARD_RELS: &str = concat!(
    "comments\0comments.xml\0footnotes\0footnotes.xml\0theme\0theme/theme1.xml\0",
    "fontTable\0fontTable.xml\0webSettings\0webSettings.xml\0settings\0settings.xml\0",
    "styles\0styles.xml\0numbering\0numbering.xml",
);

const OOXML_DOC_PREFIX: &str = "application/vnd.openxmlformats-officedocument.";

fn pairs(table: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let mut it = table.split('\0');
    std::iter::from_fn(move || Some((it.next()?, it.next()?)))
}

pub(super) fn override_mime(part: &str) -> Option<String> {
    pairs(weavon_data::cold::get(
        weavon_data::cold::DOCX_TYPE_OVERRIDES,
    ))
    .find(|(name, _)| *name == part)
    .map(|(_, mime)| expand_mime(mime))
}

fn expand_mime(mime: &str) -> String {
    match mime.strip_prefix('!') {
        Some(full) => full.to_owned(),
        None => weavon_data::concat2(OOXML_DOC_PREFIX, mime),
    }
}

const SETTINGS: &str = "word/settings.xml";

// The children of `w:settings` that Pandoc takes from the reference, in its
// order: the order of the schema without `footnotePr`, `endnotePr`, `mathPr`
// and `schemaLibrary`. Pandoc takes each missing child from its own
// reference document, a GPL data file (I-DATA-01); Weavon leaves it out,
// except `rsids`, which that file has as an element with only white space.

type PartReader<'a> = dyn FnMut(&str, &mut Context) -> Result<Option<Vec<u8>>> + 'a;

const SETTINGS_NAMESPACES: &str = concat!(
    r#"xmlns:o="urn:schemas-microsoft-com:office:office" "#,
    r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" "#,
    r#"xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math" "#,
    r#"xmlns:v="urn:schemas-microsoft-com:vml" "#,
    r#"xmlns:w10="urn:schemas-microsoft-com:office:word" "#,
    r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" "#,
    r#"xmlns:sl="http://schemas.openxmlformats.org/schemaLibrary/2006/main""#,
);

const COPIED: [&str; 5] = [
    SETTINGS,
    "docProps/app.xml",
    "word/theme/theme1.xml",
    "word/fontTable.xml",
    "word/webSettings.xml",
];

/// The section properties of the default reference document. The text
/// nodes inside `w:footnotePr` stay in the output.
const FALLBACK_SECTION: &str = "<w:sectPr><w:footnotePr>\n        <w:numRestart w:val=\"eachSect\" />\n      </w:footnotePr></w:sectPr>";

pub(super) struct Reference {
    pub(super) section: String,
    pub(super) styles: Option<XmlDoc>,
    pub(super) numbering: Option<XmlDoc>,
    settings: Option<XmlDoc>,
    parts: Vec<(String, Vec<u8>)>,
    /// The names of `parts` in the order of discovery: Pandoc writes the
    /// parts of the reference in this order.
    order: Vec<String>,
    relations: Vec<Relationship>,
    types: HashMap<String, String>,
    width: i64,
    /// The text width in points that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> uses for images, from the
    /// first `w:sectPr` of the document.
    page_points: Option<i64>,
    used: usize,
    source: Option<source::Binding>,
}

impl Reference {
    pub(super) fn load(options: &WriterOptions, context: &mut Context) -> Result<Self> {
        let data_dirs: Vec<String> = context
            .state
            .all_data_dirs()
            .map(ToOwned::to_owned)
            .collect();
        let explicit = options.reference_doc.as_deref();
        let path = if let Some(path) = explicit {
            Some(if is_web_url(path) {
                path.to_owned()
            } else {
                resource_path(path, context)
                    .ok_or_else(|| Error::ResourceNotFound(path.into_text()))?
            })
        } else {
            data_dirs
                .iter()
                .map(|dir| weavon_ast::join_text!(dir, "/reference.docx"))
                .find(|path| is_file(context, path))
        };
        let mut reference = Self {
            section: String::new(),
            styles: None,
            numbering: None,
            settings: None,
            parts: Vec::new(),
            order: Vec::new(),
            relations: Vec::new(),
            types: HashMap::new(),
            width: 7920,
            page_points: None,
            used: 0,
            source: None,
        };
        // Pandoc reads the section of its default reference document as it
        // reads the section of a given one.
        let fallback = weavon_data::concat5(
            "<w:document xmlns:w=\"",
            W,
            "\"><w:body>",
            FALLBACK_SECTION,
            "</w:body></w:document>",
        );
        reference.read_section(&parse_part(fallback.as_bytes(), DOC, context)?, context)?;
        if let Some(path) = path {
            let mut limits = ArchiveLimits::from_limits(&context.limits);
            limits.max_input = limits.max_input.min(context.limits.max_resource_size);
            let bytes = if is_web_url(&path) {
                fetch_url(context, &path, limits.max_input)?.0
            } else {
                context.read_file_limited(&path, to_usize(limits.max_input))?
            };
            let mode = context.compat_mode();
            let mut archive =
                Archive::open_in_mode(&bytes, limits, CompatMode::Native).map_err(|error| {
                    error.reference_doc_error("DOCX", explicit.unwrap_or(&path), mode)
                })?;
            let names = archive
                .entry_names()
                .into_iter()
                .filter(|name| name.starts_with("word/media/") && is_safe_media_path(name))
                .map(str::to_owned)
                .collect::<Vec<_>>();
            reference.read_parts(
                context,
                &mut |name, _| archive.read(name).map_err(|err| zip_error(err).into()),
                names,
            )?;
        } else if !data_dirs.is_empty() {
            reference.read_parts(
                context,
                &mut |name, context| {
                    for dir in &data_dirs {
                        let path = weavon_ast::join_text!(dir, "/docx/", name);
                        if is_file(context, &path) {
                            let limit = context
                                .limits
                                .max_resource_size
                                .min(context.limits.max_archive_size);
                            return context
                                .read_file_limited(&path, to_usize(limit))
                                .map(Some)
                                .map_err(Into::into);
                        }
                    }
                    Ok(None)
                },
                Vec::new(),
            )?;
        }
        Ok(reference)
    }

    #[inline(never)]
    fn read_parts(
        &mut self,
        context: &mut Context,
        read: &mut PartReader<'_>,
        media: Vec<String>,
    ) -> Result<()> {
        let input_budget = Budget::new(to_usize(context.limits.max_archive_size));
        let mut read = |name: &str, context: &mut Context| {
            let bytes = read(name, context)?;
            if let Some(bytes) = &bytes {
                input_budget.charge(bytes.len())?;
            }
            Ok::<_, Error>(bytes)
        };
        let budget = XmlBudget::for_document(context);
        let mut part = |name: &str, context: &mut Context| {
            read(name, context)?
                .map(|bytes| parse_part_with(&bytes, name, &budget))
                .transpose()
        };
        let root_rel = part("_rels/.rels", context)?;
        let doc_path = root_rel
            .as_ref()
            .and_then(|rels| {
                parse_relationships(rels)
                    .into_iter()
                    .find(|rel| is_kind(rel, "officeDocument"))
            })
            .filter(|rel| !rel.external)
            .and_then(|rel| resolve_target("", &rel.target))
            .filter(|path| is_safe_media_path(path))
            .unwrap_or_else(|| DOC.into());
        if let Some(doc) = part(&doc_path, context)? {
            self.read_section(&doc, context)?;
        }
        if let Some(rels) = part(&rels_part_for(&doc_path), context)? {
            self.relations = parse_relationships(&rels);
        }
        for (name, kind) in [(STYLES, "styles"), (NUMBERING, "numbering")] {
            let path = self.part_path(&doc_path, name, kind);
            let xml = part(&path, context)?;
            if name == STYLES {
                self.styles = xml;
            } else {
                self.numbering = xml;
            }
        }
        let mut defaults = HashMap::new();
        if let Some(types) = part(TYPES, context)? {
            for element in types.root.elements() {
                if let Some(mime) = element.attr_unqualified("ContentType") {
                    if let Some(name) = element
                        .attr_unqualified("PartName")
                        .and_then(|name| name.strip_prefix('/'))
                    {
                        self.types.insert(name.to_owned(), mime.to_owned());
                    } else if let Some(extension) = element.attr_unqualified("Extension") {
                        defaults.insert(extension.to_ascii_lowercase(), mime.to_owned());
                    }
                }
            }
        }
        for name in COPIED {
            let kind = pairs(STANDARD_RELS)
                .find(|(_, target)| name.strip_prefix("word/") == Some(*target))
                .map_or("", |(kind, _)| kind);
            let path = self.part_path(&doc_path, name, kind);
            if let Some(bytes) = read(&path, context)? {
                if name.ends_with(".xml") {
                    let xml = parse_part_with(&bytes, &path, &budget)?;
                    if name == SETTINGS {
                        self.settings = Some(xml);
                    }
                }
                self.copy(name.to_owned(), bytes, context)?;
            }
        }
        self.relations
            .retain(|rel| is_kind(rel, "header") || is_kind(rel, "footer"));
        for rel in &mut self.relations {
            if !rel.external {
                let target = checked_target(&doc_path, &rel.target)?;
                rel.target = target.strip_prefix("word/").map_or_else(
                    || {
                        let mut out = weavon_ast::Text::default();
                        out.push('/');
                        out.push_str(&target);
                        out
                    },
                    weavon_ast::Text::new,
                );
            }
        }
        let mut queue = VecDeque::new();
        for rel in &self.relations {
            if !rel.external {
                queue.push_back(checked_target(DOC, &rel.target)?);
            }
        }
        queue.extend(media);
        let mut seen = HashSet::new();
        while let Some(path) = queue.pop_front() {
            if self.parts.iter().any(|(k, _)| k == &path)
                || is_generated(&path)
                || !seen.insert(path.clone())
            {
                continue;
            }
            let Some(bytes) = read(&path, context)? else {
                continue;
            };
            let rels_path = rels_part_for(&path);
            if let Some(rels) = read(&rels_path, context)? {
                let doc = parse_part_with(&rels, &rels_path, &budget)?;
                for rel in parse_relationships(&doc) {
                    if !rel.external {
                        queue.push_back(checked_target(&path, &rel.target)?);
                    }
                }
                if !is_generated(&rels_path) && !self.parts.iter().any(|(k, _)| k == &rels_path) {
                    self.copy(rels_path, rels, context)?;
                }
            }
            if let Some(extension) = path.rsplit('.').next()
                && let Some(mime) = defaults.get(&extension.to_ascii_lowercase())
            {
                self.types
                    .entry(path.clone())
                    .or_insert_with(|| mime.clone());
            }
            self.copy(path, bytes, context)?;
        }
        Ok(())
    }

    fn read_section(&mut self, doc: &XmlDoc, context: &Context) -> Result<()> {
        self.page_points = pandoc_page_points(&doc.root);
        if let Some(body) = doc.root.child(W, "body")
            && let Some(section) = body.children_ns(W, "sectPr").last()
        {
            let num = |tag, attr| {
                section
                    .child(W, tag)
                    .and_then(|el| el.attr(W, attr))
                    .and_then(|n| n.parse::<i64>().ok())
            };
            let page = num("pgSz", "w").unwrap_or(12_240);
            let left = num("pgMar", "left").unwrap_or(2160);
            let right = num("pgMar", "right").unwrap_or(2160);
            self.width = page
                .saturating_sub(left)
                .saturating_sub(right)
                .clamp(1, 31_680);
            // Pandoc keeps only the child elements of the section properties.
            let section = XmlElement {
                children: section
                    .children
                    .iter()
                    .filter(|node| matches!(node, XmlNode::Element(_)))
                    .cloned()
                    .collect(),
                ..section.clone()
            };
            let budget = Budget::new(to_usize(context.limits.max_archive_size));
            let mut out = budget.xml();
            write_pretty(&mut out, &section);
            let mut text = out.into_string()?;
            text.truncate_at(text.trim_end_matches('\n').len());
            self.section = text;
        }
        Ok(())
    }

    fn part_path(&self, doc: &str, fallback: &str, kind: &str) -> String {
        self.relations
            .iter()
            .find(|rel| !rel.external && is_kind(rel, kind))
            .and_then(|rel| resolve_target(doc, &rel.target))
            .filter(|name| is_safe_media_path(name))
            .unwrap_or_else(|| fallback.to_owned())
    }

    fn copy(&mut self, name: String, bytes: Vec<u8>, context: &Context) -> Result<()> {
        if self.parts.len() >= context.limits.max_archive_entries {
            return Err(crate::writer::parse_err("DOCX archive entry limit exceeded.").into());
        }
        self.used = self
            .used
            .checked_add(bytes.len())
            .filter(|size| *size as u64 <= context.limits.max_archive_size)
            .ok_or_else(size_error)?;
        if let Some((_, existing)) = self.parts.iter_mut().find(|(k, _)| *k == name) {
            *existing = bytes;
        } else {
            self.order.push(name.clone());
            self.parts.push((name, bytes));
        }
        Ok(())
    }

    pub(super) fn remaining_bytes(&self, context: &Context) -> usize {
        to_usize(context.limits.max_archive_size).saturating_sub(self.used)
    }

    pub(super) fn text_width(&self) -> i64 {
        self.width
    }

    /// Returns the text width in points that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> uses for images.
    pub(super) fn page_points(&self) -> i64 {
        self.page_points.unwrap_or(super::media::PANDOC_PAGE_POINTS)
    }

    pub(super) fn from_shadow(package: &SourcePackage, context: &Context) -> Result<Self> {
        source::load(package, context)
    }

    pub(super) fn word_ids(&self) -> super::IdAllocator {
        match &self.source {
            Some(source) => super::IdAllocator::new(source.first_id, &source.colliding_ids),
            None => super::IdAllocator::new(1, &[]),
        }
    }

    pub(super) fn source_bookmarks(&self) -> HashSet<String> {
        self.source
            .as_ref()
            .map(|source| source.bookmarks.clone())
            .unwrap_or_default()
    }

    pub(super) fn source_comments(&self) -> Vec<(u64, String)> {
        self.source
            .as_ref()
            .map(|source| source.comments.clone())
            .unwrap_or_default()
    }

    pub(super) fn source_links(&self) -> Option<[super::PartLinks; 2]> {
        self.source
            .as_ref()
            .map(|source| source.next_link_ids.map(super::PartLinks::new))
    }

    pub(super) fn document_relationships(&self) -> (Vec<Relationship>, u64) {
        let mut id = self
            .relations
            .iter()
            .filter_map(|rel| {
                rel.id
                    .strip_prefix("rId")?
                    .parse::<u32>()
                    .ok()
                    .map(u64::from)
            })
            .max()
            .unwrap_or_default()
            + 1;
        if self.source.is_some() {
            return (self.relations.clone(), id);
        }
        let mut result = Vec::new();
        for (kind, target) in pairs(STANDARD_RELS) {
            result.push(relationship(id, kind, target, false));
            id += 1;
        }
        result.reverse();
        result.extend(self.relations.iter().cloned());
        (result, id)
    }

    pub(super) fn part_names(&self) -> HashSet<String> {
        self.source.as_ref().map_or_else(
            || self.parts.iter().map(|(k, _)| k.clone()).collect(),
            |source| source.part_names.clone(),
        )
    }
}

/// Returns the text width in points as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> reads it: from the first
/// `w:sectPr` in document order, also one in a paragraph, the page width
/// less the left and right margins, in twips divided by 20 and rounded down.
/// The result is `None` when an attribute is missing or is not an integer.
fn pandoc_page_points(root: &XmlElement) -> Option<i64> {
    let mut stack = vec![root];
    let section = loop {
        let element = stack.pop()?;
        if element.name.local == "sectPr" && element.name.ns.as_deref() == Some(W) {
            break element;
        }
        let start = stack.len();
        stack.extend(element.elements());
        stack.at_mut(start..).reverse();
    };
    let value = |tag, attr| {
        section
            .child(W, tag)
            .and_then(|element| element.attr(W, attr))
            .and_then(haskell_integer)
    };
    let width = value("pgSz", "w")?;
    let left = value("pgMar", "left")?;
    let right = value("pgMar", "right")?;
    let text_twips = i128::from(width) - i128::from(left) - i128::from(right);
    let points = text_twips.div_euclid(20);
    Some(i64::try_from(points).unwrap_or(if points < 0 { i64::MIN } else { i64::MAX }))
}

/// Reads an integer as the Haskell `read` function does: spaces around the
/// number are allowed, and a sign is allowed only as `-`.
fn haskell_integer(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn to_usize(limit: u64) -> usize {
    usize::try_from(limit).unwrap_or(usize::MAX)
}

fn checked_target(owner: &str, target: &str) -> Result<String> {
    resolve_target(owner, target)
        .filter(|path| is_safe_media_path(path))
        .ok_or_else(|| {
            crate::writer::parse_err_fmt(format_args!("Invalid DOCX relationship target: {target}"))
                .into()
        })
}

fn is_generated(path: &str) -> bool {
    matches!(
        path,
        TYPES
            | DOC
            | DOC_RELS
            | NOTE_RELS
            | STYLES
            | NUMBERING
            | "_rels/.rels"
            | "word/comments.xml"
            | "word/footnotes.xml"
            | "docProps/core.xml"
            | "docProps/custom.xml"
    )
}

fn parse_part(bytes: &[u8], name: &str, context: &Context) -> Result<XmlDoc> {
    parse_part_with(
        bytes,
        name,
        &XmlBudget::new(XmlLimits::from_conversion_limits(
            &context.conversion_limits(),
        )),
    )
}

/// Parses an XML part within `budget`. The parts of a reference document use
/// [`XmlBudget::for_document`], so native mode refuses an external entity.
fn parse_part_with(bytes: &[u8], name: &str, budget: &XmlBudget) -> Result<XmlDoc> {
    let error = |message| Error::Xml {
        file: weavon_data::concat3("'", &*name, "'").into_text(),
        message,
    };
    let source = xml::decode_utf8(bytes).map_err(|err| error(err.format_pandoc()))?;
    budget.parse(source, XmlOptions::default()).map_err(|err| {
        err.native_refusal("DOCX reference")
            .unwrap_or_else(|| error(err.format_pandoc()))
            .into()
    })
}

fn zip_error(error: ArchiveError) -> Error {
    crate::writer::parse_err_fmt(format_args!("Could not process DOCX archive: {error}"))
}

fn is_kind(relation: &Relationship, kind: &str) -> bool {
    relation
        .kind
        .strip_prefix(R)
        .and_then(|suffix| suffix.strip_prefix('/'))
        == Some(kind)
}

pub(super) fn relationship(id: u64, kind: &str, target: &str, external: bool) -> Relationship {
    Relationship {
        id: weavon_ast::join_text!("rId", id).into_text(),
        kind: weavon_data::concat3(R, "/", kind).into_text(),
        target: target.into_text(),
        external,
    }
}

/// Writes a relationships part. The package relationships and those of the
/// reference document give `Id` first; the relationships that Pandoc makes
/// for the document and the notes give `Type` first.
fn relationships<'a>(
    budget: &Budget,
    relations: impl IntoIterator<Item = &'a Relationship>,
    type_first: impl Fn(&Relationship) -> bool,
) -> Result<String> {
    let mut it = relations.into_iter();
    relationships_dyn(budget, &mut it, &type_first)
}

#[inline(never)]
fn relationships_dyn<'a>(
    budget: &Budget,
    relations: &mut dyn Iterator<Item = &'a Relationship>,
    type_first: &dyn Fn(&Relationship) -> bool,
) -> Result<String> {
    let mut out = budget.xml();
    out.raw(DECL);
    let _ = write!(out, "<Relationships xmlns=\"{RELS_NS}\"");
    let Some(first_rel) = relations.next() else {
        out.raw(" />");
        return out.into_string();
    };
    out.raw(">");
    for rel in std::iter::once(first_rel).chain(relations) {
        let (first, second) = if type_first(rel) {
            (("Type", &rel.kind), ("Id", &rel.id))
        } else {
            (("Id", &rel.id), ("Type", &rel.kind))
        };
        for (index, (name, value)) in [first, second].into_iter().enumerate() {
            out.raw(if index == 0 { "<Relationship " } else { "\" " });
            out.raw(name);
            out.raw("=\"");
            out.escaped(value);
        }
        out.raw("\" Target=\"");
        out.escaped(&rel.target);
        if rel.external {
            out.raw("\" TargetMode=\"External");
        }
        out.raw("\" />");
    }
    out.raw("</Relationships>");
    out.into_string()
}

fn wrapped(budget: &Budget, tag: &str, prefix: &str, inner: Xml) -> Result<String> {
    let mut out = budget.xml();
    out.raw(DECL);
    let _ = write!(out, "<w:{tag} {WORD_NAMESPACES}");
    if prefix.is_empty() && inner.is_empty() {
        out.raw(" />");
    } else {
        out.raw(">");
        out.raw(prefix);
        out.append(inner);
        let _ = write!(out, "</w:{tag}>");
    }
    out.into_string()
}

impl Renderer<'_> {
    pub(super) fn finish(
        mut self,
        mut reference: Reference,
        document: String,
        meta: &Meta,
        stamp: i64,
    ) -> Result<Vec<u8>> {
        if let Some(binding) = reference.source.take() {
            return source::finish(self, reference, binding, document, meta, stamp);
        }
        let remaining = reference.remaining_bytes(self.context);
        if document.len() > remaining {
            return Err(size_error());
        }
        let base_rel_count = STANDARD_RELS_COUNT + reference.relations.len();
        let sources: HashMap<&str, &str> = self
            .media
            .iter()
            .map(|(source, image)| (image.target.as_str(), source.as_str()))
            .collect();
        self.relations
            .at_mut(base_rel_count..)
            .sort_cold_by(|a, b| {
                let key = |rel: &Relationship| {
                    // Image relationships precede hyperlinks.
                    (
                        usize::from(rel.external),
                        sources.get(rel.target.as_str()).copied(),
                    )
                };
                key(a).cmp(&key(b)).then_with(|| a.target.cmp(&b.target))
            });
        let budget = &self.budget;
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes the media parts in the order of their sources.
        let mut images = self.media;
        images.sort_cold_by(|a, b| a.0.cmp(&b.0));
        let mut media: Vec<(String, Vec<u8>)> = Vec::with_capacity(images.len());
        for (_, image) in images {
            let path = weavon_data::concat2("word/", &(image.target));
            reference.types.insert(path.clone(), image.mime);
            media.push((path, image.bytes));
        }
        let root_rels = [
            relationship(1, "officeDocument", DOC, false),
            relationship(4, "extended-properties", "docProps/app.xml", false),
            Relationship {
                kind: "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties".into_text(),
                ..relationship(3, "core-properties", "docProps/core.xml", false)
            },
            relationship(5, "custom-properties", "docProps/custom.xml", false),
        ];
        let total = self.context.limits.max_archive_size;
        let max_entries = self.context.limits.max_archive_entries;
        if (16usize + usize::from(self.has_comment_links))
            .saturating_add(
                reference
                    .parts
                    .iter()
                    .filter(|(key, _)| !COPIED.contains(&key.as_str()))
                    .count(),
            )
            .saturating_add(media.len())
            > max_entries
        {
            return Err(crate::writer::parse_err("DOCX archive entry limit exceeded.").into());
        }
        let mut archive = ArchiveWriter::with_input_limit(total);
        let mut write = |name: &str, bytes: &[u8]| {
            archive
                .write_deflated_checked(name, bytes, Some(stamp), || self.context.check_deadline())?
                .map_err(zip_error)
        };
        let types = content_types(budget, &reference, &media)?;
        write(TYPES, types.as_bytes())?;
        write(
            "_rels/.rels",
            relationships(budget, &root_rels, |_| false)?.as_bytes(),
        )?;
        write(DOC, document.as_bytes())?;
        let inherited: Vec<&str> = reference
            .relations
            .iter()
            .map(|rel| rel.id.as_str())
            .collect();
        write(
            DOC_RELS,
            relationships(budget, &self.relations, |rel| {
                !inherited.contains(&rel.id.as_str())
            })?
            .as_bytes(),
        )?;
        write(
            NOTE_RELS,
            relationships(
                budget,
                self.relations
                    .iter()
                    .filter(|rel| is_kind(rel, "hyperlink")),
                |_| true,
            )?
            .as_bytes(),
        )?;
        if self.has_comment_links {
            if let Some(idx) = reference.parts.iter().position(|(k, _)| k == COMMENT_RELS) {
                reference.parts.swap_remove(idx);
            }
            write(
                COMMENT_RELS,
                relationships(
                    budget,
                    self.relations
                        .iter()
                        .filter(|rel| is_kind(rel, "hyperlink")),
                    |_| true,
                )?
                .as_bytes(),
            )?;
        }
        write(
            NUMBERING,
            self.numbering
                .finish(reference.numbering.take(), budget)?
                .as_bytes(),
        )?;
        write(
            STYLES,
            self.styles
                .finish(reference.styles.take(), budget)?
                .as_bytes(),
        )?;
        write(
            "word/footnotes.xml",
            wrapped(budget, "footnotes", super::notes::SEPARATORS, self.notes)?.as_bytes(),
        )?;
        write(
            "word/comments.xml",
            wrapped(budget, "comments", "", self.comments)?.as_bytes(),
        )?;
        write(
            "docProps/core.xml",
            super::metadata::core(budget, meta, stamp)?.as_bytes(),
        )?;
        write(
            "docProps/custom.xml",
            super::metadata::custom(budget, meta)?.as_bytes(),
        )?;

        let remove_part = |parts: &mut Vec<(String, Vec<u8>)>, key: &str| {
            parts
                .iter()
                .position(|(k, _)| k == key)
                .map(|idx| parts.swap_remove(idx).1)
        };
        // Pandoc writes the media after the settings part.
        let settings = match reference.settings.take() {
            Some(settings) => {
                remove_part(&mut reference.parts, SETTINGS);
                settings_part(budget, &settings)?.into_bytes()
            }
            None => remove_part(&mut reference.parts, SETTINGS).unwrap_or_else(|| {
                if self.native {
                    native_settings().into_bytes()
                } else {
                    fallback(SETTINGS).into_bytes()
                }
            }),
        };
        write(SETTINGS, &settings)?;
        for (name, bytes) in &media {
            write(name, bytes)?;
        }
        for name in COPIED.iter().filter(|name| **name != SETTINGS) {
            let bytes = remove_part(&mut reference.parts, name)
                .unwrap_or_else(|| fallback(name).into_bytes());
            write(name, &bytes)?;
        }
        for name in &reference.order {
            if let Some((_, bytes)) = reference.parts.iter().find(|(k, _)| k == name) {
                write(name, bytes)?;
            }
        }
        let bytes = archive.finish().map_err(zip_error)?;
        if bytes.len() as u64 > total {
            return Err(size_error());
        }
        Ok(bytes)
    }
}

fn settings_part(budget: &Budget, reference: &XmlDoc) -> Result<String> {
    let mut out = budget.xml();
    out.raw(DECL);
    out.raw("<w:settings ");
    out.raw(SETTINGS_NAMESPACES);
    out.raw(">");
    for name in weavon_data::cold::get(weavon_data::cold::DOCX_SETTINGS_CHILDREN).split(' ') {
        let children: Vec<_> = reference.root.children_ns(W, name).collect();
        if name == "rsids" && children.is_empty() {
            out.raw("<w:rsids>\n  </w:rsids>");
        }
        write_elements(&mut out, children);
    }
    out.raw("</w:settings>");
    out.into_string()
}

fn content_types(
    budget: &Budget,
    reference: &Reference,
    media: &[(String, Vec<u8>)],
) -> Result<String> {
    let mut out = budget.xml();
    out.raw(DECL);
    out.raw(weavon_data::cold::get(
        weavon_data::cold::DOCX_CONTENT_TYPES_HDR,
    ));
    for (name, mime) in pairs(weavon_data::cold::get(
        weavon_data::cold::DOCX_TYPE_OVERRIDES,
    )) {
        content_type(&mut out, name, &expand_mime(mime));
    }
    let parts = reference
        .order
        .iter()
        .filter(|name| reference.parts.iter().any(|(k, _)| k == *name));
    for name in parts.chain(media.iter().map(|(name, _)| name)) {
        if COPIED.contains(&name.as_str()) || name.ends_with(".rels") {
            continue;
        }
        let mime = reference
            .types
            .get(name)
            .map(String::as_str)
            .or_else(|| mime_from_extension(name))
            .unwrap_or_else(|| {
                if name.starts_with("word/header") {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"
                } else if name.starts_with("word/footer") {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"
                } else if name.ends_with(".xml") {
                    "application/xml"
                } else {
                    "application/octet-stream"
                }
            });
        content_type(&mut out, name, mime);
    }
    out.raw("</Types>");
    out.into_string()
}

fn content_type(out: &mut Xml, name: &str, mime: &str) {
    out.raw("<Override PartName=\"/");
    out.escaped(name);
    out.raw("\" ContentType=\"");
    out.escaped(mime);
    out.raw("\" />");
}

/// Word opens a file with no `compatibilityMode` in compatibility mode and
/// lays it out with the rules of Word 2007.
fn native_settings() -> String {
    format!(
        r#"{DECL}<w:settings xmlns:w="{W}"><w:footnotePr><w:footnote w:id="-1" /><w:footnote w:id="0" /></w:footnotePr><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15" /></w:compat></w:settings>"#
    )
}

fn fallback(name: &str) -> String {
    weavon_ast::match_name! { name,
        "word/settings.xml" => format!(
            r#"{DECL}<w:settings xmlns:w="{W}"><w:footnotePr><w:footnote w:id="-1" /><w:footnote w:id="0" /></w:footnotePr></w:settings>"#
        ),
        "docProps/app.xml" => format!(
            r#"{DECL}<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties" />"#
        ),
        "word/theme/theme1.xml" => theme(),
        "word/fontTable.xml" => format!(
            r#"{DECL}<w:fonts xmlns:w="{W}"><w:font w:name="Courier New" /><w:font w:name="Symbol" /></w:fonts>"#
        ),
        _ => format!(r#"{DECL}<w:webSettings xmlns:w="{W}" />"#),
    }
}

fn theme() -> String {
    let mut out = format!(
        r#"{DECL}<a:theme xmlns:a="{A}" name="Default"><a:themeElements><a:clrScheme name="Default">"#
    );
    for (name, color) in [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "222222"),
        ("lt2", "EEEEEE"),
        ("accent1", "0066AA"),
        ("accent2", "AA4422"),
        ("accent3", "557733"),
        ("accent4", "664488"),
        ("accent5", "228888"),
        ("accent6", "AA7733"),
        ("hlink", "0563C1"),
        ("folHlink", "7030A0"),
    ] {
        let _ = write!(out, "<a:{name}><a:srgbClr val=\"{color}\" /></a:{name}>");
    }
    out.push_str("</a:clrScheme><a:fontScheme name=\"Default\">");
    for (tag, font) in [("majorFont", "Arial"), ("minorFont", "Arial")] {
        let _ = write!(
            out,
            "<a:{tag}><a:latin typeface=\"{font}\" /><a:ea typeface=\"\" /><a:cs typeface=\"\" /></a:{tag}>"
        );
    }
    out.push_str("</a:fontScheme><a:fmtScheme name=\"Default\">");
    for tag in [
        "fillStyleLst",
        "lnStyleLst",
        "effectStyleLst",
        "bgFillStyleLst",
    ] {
        let _ = write!(out, "<a:{tag}>");
        for _ in 0..3 {
            match tag {
                "lnStyleLst" => out.push_str(r#"<a:ln w="9525"><a:solidFill><a:schemeClr val="phClr" /></a:solidFill></a:ln>"#),
                "effectStyleLst" => out.push_str("<a:effectStyle><a:effectLst /></a:effectStyle>"),
                _ => out.push_str(r#"<a:solidFill><a:schemeClr val="phClr" /></a:solidFill>"#),
            }
        }
        let _ = write!(out, "</a:{tag}>");
    }
    out.push_str("</a:fmtScheme></a:themeElements></a:theme>");
    out
}
