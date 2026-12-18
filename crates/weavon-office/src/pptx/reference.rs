use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use weavon_ast::SortCold as _;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

use crate::CrateResult as Result;
use weavon_archive::opc::{self, Relationship};
use weavon_archive::xml::{XmlBudget, XmlElement, XmlNode, escape_xml_attr};
use weavon_ast::Text;
use weavon_core::{Context, Error, LogMessage, WriterOptions};

use crate::package::{A, P, Package, PartXml, R, RELS, rel_kind, resource_path};

mod defaults;
mod import;
mod layout;

use defaults::{
    data_dir_reference, default_bounds, has_main_part, open_reference, read_reference, theme_xml,
};
use import::APP_PART;
use layout::{LayoutPart, Placeholder, collect_namespace_prefixes};

pub(super) const NAMESPACES: &str = concat!(
    r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" "#,
    r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" "#,
    r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" "#,
    r#"xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math" "#,
    r#"xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main" "#,
    r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" "#,
    r#"xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" "#,
    r#"xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram""#
);
pub(super) const TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const MIME: &str = "application/vnd.openxmlformats-officedocument.";
pub(super) const DEFAULT_TABLE_STYLE: &str = "{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}";
pub(super) const TREE: &str = concat!(
    r#"<p:nvGrpSpPr><p:cNvPr id="1" name="" /><p:cNvGrpSpPr /><p:nvPr /></p:nvGrpSpPr>"#,
    r#"<p:grpSpPr><a:xfrm><a:off x="0" y="0" /><a:ext cx="0" cy="0" />"#,
    r#"<a:chOff x="0" y="0" /><a:chExt cx="0" cy="0" /></a:xfrm></p:grpSpPr>"#
);
const COLORS: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink" />"#;
pub(super) const COLOR_OVERRIDE: &str = "<p:clrMapOvr><a:masterClrMapping /></p:clrMapOvr>";

#[derive(Clone, Copy)]
pub(super) enum Layout {
    Title,
    Content,
    Section,
    Columns,
    Comparison,
    Caption,
    Blank,
}

impl Layout {
    const ALL: [Self; 7] = [
        Self::Title,
        Self::Content,
        Self::Section,
        Self::Columns,
        Self::Comparison,
        Self::Caption,
        Self::Blank,
    ];

    /// The order in which Pandoc looks up the layouts, and so the order of
    /// the warnings for the layouts that a reference lacks.
    const LOOKUP: [Self; 7] = [
        Self::Title,
        Self::Section,
        Self::Content,
        Self::Columns,
        Self::Comparison,
        Self::Caption,
        Self::Blank,
    ];

    fn index(self) -> usize {
        self as usize
    }

    /// Reports each layout of `missing` in the order of [`Layout::LOOKUP`].
    fn report_missing(missing: &[Self], context: &mut Context) {
        for layout in Self::LOOKUP {
            if missing.iter().any(|other| other.index() == layout.index()) {
                context.report(LogMessage::PowerpointTemplateWarning(
                    weavon_core::shared::text_owned(weavon_data::wrap_debug_str(
                        "Couldn't find layout named ",
                        layout.name(),
                        " in provided reference doc. Falling back to the default included with pandoc.",
                    )),
                ));
            }
        }
    }

    fn name(self) -> &'static str {
        [
            "Title Slide",
            "Title and Content",
            "Section Header",
            "Two Content",
            "Comparison",
            "Content with Caption",
            "Blank",
        ][self.index()]
    }

    fn kind(self) -> &'static str {
        [
            "title",
            "obj",
            "secHead",
            "twoObj",
            "twoTxTwoObj",
            "objTx",
            "blank",
        ][self.index()]
    }

    fn placeholders(self) -> &'static [(&'static str, usize)] {
        match self {
            Self::Title => &[("ctrTitle", 0), ("subTitle", 1), ("dt", 10)],
            Self::Content => &[("title", 0), ("obj", 1)],
            Self::Section => &[("title", 0), ("body", 1)],
            Self::Columns | Self::Comparison => &[("title", 0), ("obj", 1), ("obj", 2)],
            Self::Caption => &[("title", 0), ("obj", 1), ("body", 2)],
            Self::Blank => &[],
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
}

impl Bounds {
    pub(super) fn transform(self, prefix: &str) -> String {
        let Self { x, y, w, h } = self;
        weavon_data::concat_slices(&[
            "<",
            prefix,
            ":xfrm><a:off x=\"",
            &weavon_data::i64_str(x),
            "\" y=\"",
            &weavon_data::i64_str(y),
            "\" /><a:ext cx=\"",
            &weavon_data::i64_str(w),
            "\" cy=\"",
            &weavon_data::i64_str(h),
            "\" /></",
            prefix,
            ":xfrm>",
        ])
    }

    fn read(shape: &XmlElement) -> Option<Self> {
        let transform = shape.child(P, "spPr")?.child(A, "xfrm")?;
        let pos = transform.child(A, "off")?;
        let size = transform.child(A, "ext")?;
        Some(Self {
            x: i64::from(weavon_data::parse_i32(pos.attr_unqualified("x")?)?),
            y: i64::from(weavon_data::parse_i32(pos.attr_unqualified("y")?)?),
            w: i64::from(weavon_data::parse_i32(size.attr_unqualified("cx")?)?).max(1),
            h: i64::from(weavon_data::parse_i32(size.attr_unqualified("cy")?)?).max(1),
        })
    }
}

pub(super) struct Reference {
    pub parts: BTreeMap<String, Vec<u8>>,
    pub overrides: HashMap<String, String>,
    pub defaults: HashMap<String, String>,
    pub main: PartXml,
    pub main_path: String,
    pub main_rels: Vec<Relationship>,
    pub root_rels: Vec<Relationship>,
    pub notes_master: String,
    pub imported: bool,
    pub notes_master_used: bool,
    pub table_style: String,
    entry_order: HashMap<String, usize>,
    pub(super) image_defaults: Vec<(String, String)>,
    entry_defaults: Vec<(String, String)>,
    next_part_number: Vec<((String, String), usize)>,
    layouts: Vec<LayoutPart>,
    selected_layout: Option<usize>,
    pub(super) native: bool,
    pub(super) source_slides: Vec<String>,
    pub(super) from_shadow: bool,
    reserved_notes: HashSet<String>,
    width: i64,
    height: i64,
}

impl Reference {
    pub(super) fn load(options: &WriterOptions, context: &mut Context) -> Result<Self> {
        if let Some(shadow) = super::writer::source_shadow(options, context) {
            let source = Arc::clone(&shadow.package);
            let mut package = Package::from_shadow(&source, context);
            let mut reference = Self::import(&mut package, context, true)?;
            reference.reserved_notes = source
                .entries
                .keys()
                .filter(|path| path.starts_with("ppt/notesSlides/"))
                .cloned()
                .collect();
            return Ok(reference);
        }
        let path = if let Some(name) = options.reference_doc.as_deref() {
            Some(
                resource_path(context, name)
                    .ok_or_else(|| Error::ResourceNotFound(weavon_core::shared::text_from(name)))?,
            )
        } else {
            data_dir_reference(context)
        };
        let Some(path) = path else {
            return Self::default_package(context);
        };
        let data = read_reference(&path, context)?;
        let name = options.reference_doc.as_deref().unwrap_or(&path);
        let mut package = open_reference(&data, name, context)?;
        if has_main_part(&mut package)? {
            let mut reference = Self::import(&mut package, context, false)?;
            // Pandoc takes the application properties of its default deck when
            // the reference has none.
            if !reference.parts.contains_key(APP_PART)
                && let Some(path) = data_dir_reference(context)
            {
                let data = read_reference(&path, context)?;
                let mut default = open_reference(&data, &path, context)?;
                if default.contains(APP_PART) {
                    reference
                        .parts
                        .insert(APP_PART.into(), default.read(APP_PART)?);
                }
            }
            Ok(reference)
        } else {
            Self::join_with_default(&mut package, context)
        }
    }

    /// Pandoc joins a reference that has no presentation part with its
    /// default deck: a part of the reference replaces the default part with
    /// the same path. The reference has no layouts, so each layout comes
    /// from the default deck with a warning.
    fn join_with_default(reference: &mut Package<'_>, context: &mut Context) -> Result<Self> {
        let parts = reference.entries()?;
        let joined = match data_dir_reference(context) {
            Some(path) => {
                let data = read_reference(&path, context)?;
                let mut entries = open_reference(&data, &path, context)?.entries()?;
                entries.extend(parts);
                let source = weavon_core::SourcePackage { entries };
                Self::import(
                    &mut Package::from_entries(&source, context, "PPTX reference"),
                    context,
                    false,
                )?
            }
            None => {
                let mut deck = Self::default_package(context)?;
                for (path, bytes) in parts {
                    if let Some(part) = deck.parts.get_mut(&path) {
                        *part = bytes;
                    }
                }
                deck
            }
        };
        Layout::report_missing(&Layout::ALL, context);
        Ok(joined)
    }

    fn layout(&self, layout: Layout) -> &LayoutPart {
        self.layouts
            .at(self.selected_layout.unwrap_or_else(|| layout.index()))
    }

    pub(super) fn select_layout(&mut self, name: Option<&str>) {
        self.selected_layout = name.filter(|_| self.native).and_then(|name| {
            self.layouts
                .iter()
                .position(|layout| layout.name == name)
                .or_else(|| {
                    self.layouts
                        .iter()
                        .position(|layout| layout.name.eq_ignore_ascii_case(name))
                })
        });
    }

    pub(super) fn body_slots(&self, layout: Layout) -> &[usize] {
        &self.layout(layout).body_slots
    }

    pub(super) fn layout_path(&self, layout: Layout) -> &str {
        &self.layout(layout).path
    }

    pub(super) fn placeholder(&self, layout: Layout, slot: usize) -> Option<&Placeholder> {
        self.layout(layout)
            .placeholders
            .iter()
            .find(|&&(k, _)| k == slot)
            .map(|(_, v)| v)
    }

    pub(super) fn layout_has_shape_id(&self, layout: Layout, id: usize) -> bool {
        self.layout(layout).shape_ids.contains(&id)
    }

    pub(super) fn slide_group(&self, layout: Layout) -> &str {
        let group = &self.layout(layout).group;
        if group.is_empty() { TREE } else { group }
    }

    pub(super) fn slide_namespaces(&self, layout: Layout, shapes: &str) -> String {
        let mut result = weavon_data::concat_slices(&[
            "xmlns:a=\"",
            A,
            "\" xmlns:r=\"",
            R,
            "\" xmlns:p=\"",
            P,
            "\"",
        ]);
        let mut used = HashSet::new();
        collect_namespace_prefixes(shapes, &mut used);
        collect_namespace_prefixes(self.slide_group(layout), &mut used);
        let mut declared = HashSet::new();
        for (prefix, uri) in &self.layout(layout).namespaces {
            if used.contains(prefix.as_ref()) {
                declared.insert(prefix.as_ref());
                weavon_data::push3(&mut result, " xmlns:", prefix, "=\"");
                escape_xml_attr(uri, &mut result);
                result.push('"');
            }
        }
        for declaration in NAMESPACES.split(' ').skip(3) {
            if let Some((prefix, _)) = declaration
                .strip_prefix("xmlns:")
                .and_then(|decl| decl.split_once('='))
                && !declared.contains(prefix)
                && used.contains(prefix)
            {
                result.push(' ');
                result.push_str(declaration);
            }
        }
        result
    }

    /// The extension types in the order that Pandoc writes them: the XML
    /// and relationship types, then each other extension once, first for
    /// the document images and then for the media and fonts that the
    /// reference keeps.
    pub(super) fn pandoc_defaults(&self) -> Vec<(&str, &str)> {
        let mut defaults = vec![
            ("xml", "application/xml"),
            (
                "rels",
                "application/vnd.openxmlformats-package.relationships+xml",
            ),
        ];
        let mut seen = HashSet::new();
        for (extension, mime) in self.image_defaults.iter().chain(&self.entry_defaults) {
            if seen.insert(extension.as_str()) {
                defaults.push((extension.as_str(), mime.as_str()));
            }
        }
        defaults
    }

    pub(super) fn manifest_order(&self, path: &str, mime: &str) -> (u8, usize) {
        let kind = mime
            .strip_prefix(MIME)
            .and_then(|name| name.strip_suffix("+xml"));
        let rank = match kind {
            Some("extended-properties") => 0,
            Some("presentationml.slideLayout") => 1,
            Some("presentationml.slideMaster") => 2,
            Some("theme") => 3,
            Some("presentationml.presProps") => 4,
            Some("presentationml.tableStyles") => 5,
            Some("presentationml.notesMaster") => 6,
            _ if path == "docProps/core.xml" => 7,
            Some("custom-properties") => 8,
            Some("presentationml.presentation.main") => 9,
            Some("presentationml.viewProps") => 10,
            Some("presentationml.slide") => 11,
            Some("presentationml.notesSlide") => 12,
            _ => 13,
        };
        let order = match rank {
            11 | 12 => path
                .rsplit('/')
                .next()
                .and_then(|name| name.strip_suffix(".xml"))
                .and_then(|name| {
                    name.trim_start_matches(|c: char| !c.is_ascii_digit())
                        .parse()
                        .ok()
                })
                .unwrap_or(usize::MAX),
            _ => self.entry_order.get(path).copied().unwrap_or(usize::MAX),
        };
        (rank, order)
    }

    pub(super) fn bounds(&self, layout: Layout, slot: usize) -> Bounds {
        self.layout(layout)
            .slots
            .iter()
            .find(|&&(k, _)| k == slot)
            .map(|&(_, b)| b)
            .unwrap_or_else(|| default_bounds(layout, slot, self.width, self.height, self.native))
    }

    pub(super) fn content_frame(&self) -> Bounds {
        default_bounds(Layout::Content, 1, self.width, self.height, self.native)
    }

    pub(super) fn add_xml(&mut self, path: String, kind: &str, xml: String) {
        self.overrides
            .insert(path.clone(), weavon_data::concat3(MIME, kind, "+xml"));
        self.parts.insert(path, with_declaration(xml).into_bytes());
    }

    pub(super) fn add_rels(&mut self, owner: &str, relationships: &[Relationship]) {
        self.parts.insert(
            opc::rels_part_for(owner),
            relationship_xml(relationships).into_bytes(),
        );
    }

    pub(super) fn add_notes_master(&mut self) {
        self.notes_master_used = true;
        if !self.notes_master.is_empty() {
            return;
        }
        let path = self.unused_path("ppt/notesMasters/notesMaster", "xml");
        let theme = self.unused_path("ppt/theme/theme", "xml");
        self.add_xml(theme.clone(), "theme", theme_xml(self.native));
        self.add_xml(
            path.clone(),
            "presentationml.notesMaster",
            weavon_data::concat_slices(&[
                "<p:notesMaster ",
                NAMESPACES,
                "><p:cSld><p:spTree>",
                TREE,
                "</p:spTree></p:cSld>",
                COLORS,
                "</p:notesMaster>",
            ]),
        );
        self.add_rels(
            &path,
            &[relationship(
                1,
                "theme",
                relative_target(&path, &theme),
                false,
            )],
        );
        self.notes_master = path;
    }

    pub(super) fn prepare_notes_master(&mut self) {
        if !self.imported || self.from_shadow {
            return;
        }
        self.main_rels.retain(|rel| !rel_kind(rel, "notesMaster"));
        if !self.notes_master_used && !self.notes_master.is_empty() {
            self.overrides.remove(&self.notes_master);
            self.parts.remove(&self.notes_master);
            let rels = opc::rels_part_for(&self.notes_master);
            self.overrides.remove(&rels);
            self.parts.remove(&rels);
            self.notes_master.clear();
        }
    }

    pub(super) fn replay_part(
        &mut self,
        package: &weavon_core::SourcePackage,
        path: &str,
        kind: &str,
    ) {
        if let Some(bytes) = package.get(path) {
            self.overrides.insert(
                path.into(),
                weavon_data::concat3(
                    "application/vnd.openxmlformats-officedocument.",
                    kind,
                    "+xml",
                ),
            );
            self.parts.insert(path.into(), bytes.to_vec());
        }
        let rels = opc::rels_part_for(path);
        if let Some(bytes) = package.get(&rels) {
            self.parts.insert(rels, bytes.to_vec());
        }
    }

    pub(super) fn unused_notes_path(&mut self) -> String {
        loop {
            let path = self.unused_path("ppt/notesSlides/notesSlide", "xml");
            if !self.reserved_notes.contains(&path) {
                return path;
            }
        }
    }

    pub(super) fn unused_path(&mut self, prefix: &str, ext: &str) -> String {
        let idx = if let Some(idx) = self
            .next_part_number
            .iter()
            .position(|((p, e), _)| p == prefix && e == ext)
        {
            idx
        } else {
            self.next_part_number
                .push(((prefix.to_owned(), ext.to_owned()), 1));
            self.next_part_number.len() - 1
        };
        loop {
            let number = self.next_part_number.at(idx).1;
            self.next_part_number[idx].1 += 1;
            let path = weavon_data::concat4(prefix, &weavon_data::usize_str(number), ".", ext);
            if !self.parts.contains_key(&path) {
                return path;
            }
        }
    }
}

pub(crate) fn relative_target(owner: &str, target: &str) -> String {
    let mut from = owner
        .rsplit_once('/')
        .map_or("", |(dir, _)| dir)
        .split('/')
        .filter(|s| !s.is_empty())
        .peekable();
    let mut to = target.split('/').peekable();
    while from.peek().is_some() && from.peek() == to.peek() {
        from.next();
        to.next();
    }
    let mut path = "../".repeat(from.count());
    path.push_str(&to.collect::<Vec<_>>().join("/"));
    path
}

pub(super) fn relationship(
    id: usize,
    kind: &str,
    target: impl Into<Text>,
    external: bool,
) -> Relationship {
    relationship_inner(id, kind, target.into(), external)
}

#[inline(never)]
fn relationship_inner(id: usize, kind: &str, target: Text, external: bool) -> Relationship {
    Relationship {
        id: weavon_core::shared::text_owned(weavon_data::prefix_u64("rId", (id) as u64)),
        kind: weavon_core::shared::text_owned(weavon_data::concat3(R, "/", kind)),
        target,
        external,
    }
}

/// Starts a part that Weavon writes with the XML declaration, as Pandoc does.
pub(super) fn with_declaration(xml: String) -> String {
    if xml.starts_with("<?xml") {
        xml
    } else {
        weavon_data::concat2(DECLARATION, &xml)
    }
}

pub(super) const DECLARATION: &str = r#"<?xml version="1.0" encoding="UTF-8"?>"#;

pub(super) fn relationship_xml(relationships: &[Relationship]) -> String {
    let mut xml = weavon_data::concat4(DECLARATION, "<Relationships xmlns=\"", RELS, "\"");
    if relationships.is_empty() {
        xml.push_str(" />");
        return xml;
    }
    xml.push('>');
    for rel in relationships {
        xml.push_str("<Relationship Id=\"");
        escape_xml_attr(&rel.id, &mut xml);
        xml.push_str("\" Type=\"");
        escape_xml_attr(&rel.kind, &mut xml);
        xml.push_str("\" Target=\"");
        escape_xml_attr(&rel.target, &mut xml);
        if rel.external {
            xml.push_str("\" TargetMode=\"External");
        }
        xml.push_str("\" />");
    }
    xml.push_str("</Relationships>");
    xml
}

fn canonical_xml(document: &PartXml) -> Vec<u8> {
    let mut xml = DECLARATION.to_owned();
    document.root.write_to(&mut xml);
    xml.into_bytes()
}

pub(super) fn prune_section_slides(root: &mut XmlElement, retained_ids: &[u32]) {
    const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";
    fn elem_match<'a>(node: &'a mut XmlNode, ns: &str, local: &str) -> Option<&'a mut XmlElement> {
        match node {
            XmlNode::Element(el) if el.name.ns.as_deref() == Some(ns) && el.name.local == local => {
                Some(el)
            }
            _ => None,
        }
    }
    for n1 in &mut root.children {
        let Some(ext_lst) = elem_match(n1, P, "extLst") else {
            continue;
        };
        for n2 in &mut ext_lst.children {
            let Some(ext) = elem_match(n2, P, "ext") else {
                continue;
            };
            for n3 in &mut ext.children {
                let Some(sec_lst) = elem_match(n3, P14, "sectionLst") else {
                    continue;
                };
                for n4 in &mut sec_lst.children {
                    let Some(sec) = elem_match(n4, P14, "section") else {
                        continue;
                    };
                    for n5 in &mut sec.children {
                        let Some(list) = elem_match(n5, P14, "sldIdLst") else {
                            continue;
                        };
                        list.children.retain(|node| {
                            !matches!(node, XmlNode::Element(el)
                                if el.name.ns.as_deref() == Some(P14) && el.name.local == "sldId"
                                    && el.attr_unqualified("id").and_then(|id| id.parse().ok())
                                        .is_none_or(|id| !retained_ids.contains(&id)))
                        });
                    }
                }
            }
        }
    }
}

pub(super) fn append_main_children(
    reference: &mut Reference,
    slides: &str,
    notes: &str,
    budget: &XmlBudget,
) -> Result<()> {
    let declarations = reference.main.root.ns_decls.clone();
    let imported = reference.imported;
    let parse_child = |xml| {
        budget
            .parse(xml, weavon_archive::xml::XmlOptions::default())
            .map(|mut doc| {
                if imported {
                    doc.root
                        .ns_decls
                        .retain(|decl| !declarations.contains(decl));
                }
                XmlNode::Element(doc.root)
            })
            .map_err(|error| Error::App(error.format_pandoc()))
    };
    let children = &mut reference.main.root.children;
    children.retain(|node| {
        !matches!(node, XmlNode::Element(el)
        if el.name.ns.as_deref() == Some(P)
            && matches!(el.name.local.as_str(), "sldIdLst" | "notesMasterIdLst" | "custShowLst"))
    });
    if !notes.is_empty() {
        let note_index = children
            .iter()
            .position(|node| {
                matches!(node, XmlNode::Element(el)
            if el.name.ns.as_deref() == Some(P) && el.name.local != "sldMasterIdLst")
            })
            .unwrap_or(children.len());
        children.insert_at(note_index, parse_child(notes)?);
    }
    let slide_index = children.iter().position(|node| matches!(node, XmlNode::Element(el)
        if el.name.ns.as_deref() == Some(P)
            && !matches!(el.name.local.as_str(), "sldMasterIdLst" | "notesMasterIdLst" | "handoutMasterIdLst")))
        .unwrap_or(children.len());
    children.insert_at(slide_index, parse_child(slides)?);
    let bytes = if reference.imported {
        canonical_xml(&reference.main)
    } else {
        let mut xml = String::new();
        reference.main.root.write_to(&mut xml);
        xml.into_bytes()
    };
    reference.parts.insert(reference.main_path.clone(), bytes);
    Ok(())
}

pub(super) fn add_default(list: &mut Vec<(String, String)>, extension: &str, mime: &str) {
    if !list.iter().any(|(known, _)| known == extension) {
        list.push((extension.to_owned(), mime.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_only_prefixes_in_xml_names() {
        let mut prefixes = HashSet::new();
        collect_namespace_prefixes(
            r#"<shape:sp xmlns:unused="urn:unused" label='value: > "more"' attr:id="1">
                 text:content
                 <!-- <comment:tag /> -->
                 <![CDATA[<cdata:tag />]]>
                 <?target <instruction:tag ?>
                 <nested:sp />
               </shape:sp>"#,
            &mut prefixes,
        );
        assert_eq!(prefixes, HashSet::from(["shape", "attr", "nested"]));
    }

    #[test]
    fn collects_prefixes_in_markup_compatibility_values() {
        let mut prefixes = HashSet::new();
        collect_namespace_prefixes(
            r#"<mc:AlternateContent mc:Ignorable="custom other">
                 <mc:Choice Requires="p14 a14" title="text:only" />
               </mc:AlternateContent>"#,
            &mut prefixes,
        );
        assert_eq!(
            prefixes,
            HashSet::from(["mc", "custom", "other", "p14", "a14"])
        );
    }

    #[test]
    fn reads_the_title_slot_and_supplies_missing_shape_properties() {
        let source = weavon_data::concat_slices(&[
            "<p:sldLayout xmlns=\"",
            P,
            "\" xmlns:p=\"",
            P,
            "\" xmlns:a=\"",
            A,
            "\" xmlns:r=\"",
            R,
            "\">\n             <p:cSld><p:spTree>\n               <p:sp><p:nvSpPr><p:cNvPr id=\"3\"/><p:nvPr><p:ph type=\"body\"/></p:nvPr></p:nvSpPr></p:sp>\n               <p:sp><p:nvSpPr><p:cNvPr id=\"2\"/><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr></p:sp>\n               <p:sp><p:nvSpPr><p:cNvPr id=\"4\"><a:hlinkClick r:id=\"rId9\"/></p:cNvPr><p:nvPr><p:ph idx=\"1\"/></p:nvPr></p:nvSpPr></p:sp>\n               <sp><nvSpPr><cNvPr id=\"5\"/><nvPr><ph idx=\"2\"/></nvPr></nvSpPr></sp>\n               <sp xmlns=\"",
            P,
            "\"><nvSpPr><cNvPr id=\"6\"/><nvPr><ph idx=\"3\"/></nvPr></nvSpPr></sp>\n             </p:spTree></p:cSld>\n           </p:sldLayout>",
        ]);
        let parsed = PartXml::from_bytes(source.as_bytes(), &XmlBudget::default()).unwrap();
        let slide = parsed.root.child(P, "cSld").unwrap();
        let layout = LayoutPart::read("layout.xml".into(), &parsed.root, slide);
        let title = &layout
            .placeholders
            .iter()
            .find(|&&(k, _)| k == 0)
            .unwrap()
            .1;
        assert_eq!(title.id, 2);
        assert!(title.draw("", None, false).contains("<p:spPr />"));
        assert!(layout.group.is_empty());
        let mut ids = layout.shape_ids;
        ids.sort_cold();
        assert_eq!(ids, vec![2, 6]);
    }

    #[test]
    fn register_master_uses_set_membership_for_many_occupied_ids() {
        let context = Context::pure();
        let mut reference = Reference::default_package(&context).unwrap();
        let count = 5_000u32;
        let mut master_entries = String::new();
        for offset in 0..count {
            let id = u32::MAX - offset;
            master_entries.push_str(&format!(
                r#"<p:sldMasterId id="{id}" r:id="rId{}" />"#,
                offset + 1
            ));
        }
        let xml = format!(
            r#"<p:presentation {NAMESPACES}><p:sldMasterIdLst>{master_entries}</p:sldMasterIdLst></p:presentation>"#
        );
        let budget = XmlBudget::default();
        *reference.main = budget
            .parse(&xml, weavon_archive::xml::XmlOptions::default())
            .unwrap();
        reference.main_rels = (1..=usize::try_from(count).unwrap())
            .map(|n| {
                relationship(
                    n,
                    "slideMaster",
                    format!("slideMasters/slideMaster{n}.xml"),
                    false,
                )
            })
            .collect();

        reference
            .register_master("ppt/slideMasters/weavonMaster1.xml", &budget)
            .unwrap();

        let added_rel = reference.main_rels.last().unwrap();
        assert_eq!(added_rel.id.as_str(), format!("rId{}", count + 1));
        let list = reference.main.root.child(P, "sldMasterIdLst").unwrap();
        let added_el = list.children_ns(P, "sldMasterId").last().unwrap();
        assert_eq!(
            added_el.attr_unqualified("id"),
            Some((u32::MAX - count).to_string().as_str())
        );
        assert_eq!(added_el.attr(R, "id"), Some(added_rel.id.as_str()));
    }
}
