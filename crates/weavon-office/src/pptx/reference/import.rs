use weavon_archive::media::is_safe_media_path;

use crate::package::internal_target;

use super::*;

impl Reference {
    pub(super) fn import(
        package: &mut Package<'_>,
        context: &mut Context,
        from_shadow: bool,
    ) -> Result<Self> {
        let native = context.compat_mode().is_native();
        let mut roots = package.relationships("")?;
        let main_path = roots
            .iter()
            .find(|rel| rel_kind(rel, "officeDocument"))
            .and_then(|rel| internal_target("", rel))
            .filter(|path| is_safe_media_path(path))
            .ok_or_else(|| package.error("Missing presentation relationship"))?;
        let main = package.xml(&main_path)?;
        let mut main_rels = package.relationships(&main_path)?;
        let source_slides = if from_shadow {
            let rels = crate::package::rel_index(main_rels.clone());
            main.root
                .child(P, "sldIdLst")
                .into_iter()
                .flat_map(|list| list.children_ns(P, "sldId"))
                .filter_map(|slide| {
                    crate::package::rel_attr(slide, "id")
                        .and_then(|id| rels.get(id))
                        .and_then(|rel| internal_target(&main_path, rel))
                })
                .collect()
        } else {
            Vec::new()
        };
        main_rels.retain(|rel| !rel_kind(rel, "slide"));
        roots.retain(|rel| !rel_kind(rel, "thumbnail"));
        let mut width = 9_144_000;
        let mut height = 6_858_000;
        if let Some(size) = main.root.child(P, "sldSz") {
            width = positive_size(size, "cx", width);
            height = positive_size(size, "cy", height);
        }
        let (defaults, mut overrides) = content_types(package)?;
        let mut seen = HashSet::from([main_path.clone()]);
        let PartWalk {
            mut parts,
            mut layouts,
            table_style,
        } = collect_parts(
            package,
            from_shadow,
            &overrides,
            &roots,
            &main_rels,
            &main_path,
            &mut seen,
        )?;
        let notes_master = main_rels
            .iter()
            .find(|rel| rel_kind(rel, "notesMaster"))
            .and_then(|rel| internal_target(&main_path, rel))
            .unwrap_or_default();
        // Pandoc keeps the other entries of a reference only when their names
        // match its patterns, such as a theme that no part uses. A source deck
        // keeps all of them, apart from its slides and their notes.
        let names: Vec<String> = package
            .entry_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let entry_order = names
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, name)| (name, index))
            .collect();
        let entry_defaults = unreached_entries(
            package,
            names,
            from_shadow,
            &mut seen,
            &mut parts,
            &mut overrides,
        )?;
        overrides.retain(|path, _| seen.contains(path));
        let mut reference = Self {
            parts,
            overrides,
            defaults,
            main,
            main_path,
            main_rels,
            root_rels: roots,
            notes_master,
            imported: true,
            notes_master_used: false,
            table_style,
            entry_order,
            image_defaults: Vec::new(),
            entry_defaults,
            next_part_number: Vec::new(),
            layouts: Vec::new(),
            selected_layout: None,
            native,
            source_slides,
            from_shadow,
            reserved_notes: HashSet::new(),
            width,
            height,
        };
        reference.add_missing_layouts(&mut layouts, &package.xml_budget, context)?;
        for layout in Layout::ALL {
            if let Some(idx) = layouts.iter().position(|(k, _)| k == layout.name()) {
                reference.layouts.push(layouts.remove_at(idx).1);
            }
        }
        if native {
            let mut custom = Vec::with_capacity(layouts.len());
            for (_, v) in layouts {
                custom.push(v);
            }
            custom.sort_cold_by(|a, b| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
            reference.layouts.extend(custom);
        }
        Ok(reference)
    }

    fn add_missing_layouts(
        &mut self,
        layouts: &mut Vec<(String, LayoutPart)>,
        budget: &XmlBudget,
        context: &mut Context,
    ) -> Result<()> {
        let mut missing = Vec::new();
        for layout in Layout::ALL {
            if !layouts.iter().any(|(k, _)| k == layout.name()) {
                missing.push(layout);
            }
        }
        if !missing.is_empty() {
            let master = self.unused_path("ppt/slideMasters/weavonMaster", "xml");
            let theme = self.unused_path("ppt/theme/weavonTheme", "xml");
            let fallback = self.add_master(&master, &theme, &missing, "weavonLayout");
            self.register_master(&master, budget)?;
            Layout::report_missing(&missing, context);
            for (layout, part) in missing.into_iter().zip(fallback) {
                let key = layout.name();
                if let Some((_, existing)) = layouts.iter_mut().find(|(k, _)| k == key) {
                    *existing = part;
                } else {
                    layouts.push((key.into(), part));
                }
            }
        }
        Ok(())
    }

    pub(super) fn register_master(&mut self, master: &str, budget: &XmlBudget) -> Result<()> {
        let root = &mut self.main.root;
        let mut ids: HashSet<u32> = HashSet::new();
        if let Some(list) = root.child(P, "sldMasterIdLst") {
            for node in list.children_ns(P, "sldMasterId") {
                if let Some(id) = node.attr_unqualified("id").and_then(weavon_data::parse_u32) {
                    ids.insert(id);
                }
            }
        }
        let mut id = u32::MAX;
        while ids.contains(&id) {
            if id <= 2_147_483_648 {
                return Err(crate::BoxError::from(crate::app_err(
                    "No slide master ID is available",
                )));
            }
            id -= 1;
        }
        let used: HashSet<&str> = self.main_rels.iter().map(|rel| rel.id.as_str()).collect();
        let mut number = 1usize;
        while used.contains(weavon_data::prefix_u64("rId", number as u64).as_str()) {
            number = number.checked_add(1).ok_or_else(|| {
                crate::BoxError::from(crate::app_err(
                    "No slide master relationship ID is available",
                ))
            })?;
        }
        let target = relative_target(&self.main_path, master);
        let rel = relationship(number, "slideMaster", target, false);
        let rel_id = &rel.id;
        let entry = weavon_data::concat_slices(&[
            "<p:sldMasterId xmlns:p=\"",
            P,
            "\" xmlns:r=\"",
            R,
            "\" id=\"",
            &weavon_data::u64_str(u64::from(id)),
            "\" r:id=\"",
            rel_id,
            "\" />",
        ]);
        let parse = |text| {
            budget
                .parse(text, weavon_archive::xml::XmlOptions::default())
                .map(|doc| XmlNode::Element(doc.root))
                .map_err(|error| Error::App(error.format_pandoc()))
        };
        if let Some(XmlNode::Element(list)) = root.children.iter_mut().find(|node| {
            matches!(node, XmlNode::Element(el) if el.name.local == "sldMasterIdLst" && el.name.ns.as_deref() == Some(P))
        }) {
            list.children.push(parse(&entry)?);
        } else {
            let list = weavon_data::concat5("<p:sldMasterIdLst xmlns:p=\"", P, "\">", &entry, "</p:sldMasterIdLst>");
            root.children.insert_at(0, parse(&list)?);
        }
        self.main_rels.push(rel);
        Ok(())
    }

    pub(super) fn add_master(
        &mut self,
        master: &str,
        theme: &str,
        kinds: &[Layout],
        prefix: &str,
    ) -> Vec<LayoutPart> {
        let mut master_rels = vec![relationship(
            1,
            "theme",
            relative_target(master, theme),
            false,
        )];
        let mut layouts = Vec::new();
        let mut layout_ids = String::new();
        for (index, &layout) in kinds.iter().enumerate() {
            let number = index + 1;
            let path = self.unused_path(&weavon_data::concat2("ppt/slideLayouts/", prefix), "xml");
            let target = relative_target(master, &path);
            master_rels.push(relationship(number + 1, "slideLayout", target, false));
            {
                weavon_data::push_wrap_u64(
                    &mut layout_ids,
                    "<p:sldLayoutId id=\"",
                    (2_147_483_649usize + index) as u64,
                    "\" r:id=\"rId",
                );
                weavon_data::push_usize(&mut layout_ids, number + 1);
                layout_ids.push_str("\" />");
            }
            let name = layout.name();
            let kind = layout.kind();
            let mut shapes = String::new();
            for (index, (kind, slot)) in layout.placeholders().iter().copied().enumerate() {
                let position = default_bounds(layout, slot, self.width, self.height, self.native)
                    .transform("a");
                {
                    weavon_data::push_wrap_u64(
                        &mut shapes,
                        "<p:sp><p:nvSpPr><p:cNvPr id=\"",
                        (index + 2) as u64,
                        "\" name=\"",
                    );
                    shapes.push_str(kind);
                    shapes.push_str("\" /><p:cNvSpPr /><p:nvPr><p:ph type=\"");
                    shapes.push_str(kind);
                    weavon_data::push_wrap_u64(
                        &mut shapes,
                        "\" idx=\"",
                        (slot) as u64,
                        "\" /></p:nvPr></p:nvSpPr><p:spPr>",
                    );
                    shapes.push_str(&position);
                    shapes.push_str(
                        "</p:spPr><p:txBody><a:bodyPr /><a:lstStyle /><a:p /></p:txBody></p:sp>",
                    );
                }
            }
            self.add_xml(
                path.clone(),
                "presentationml.slideLayout",
                weavon_data::concat_slices(&[
                    "<p:sldLayout ",
                    NAMESPACES,
                    " type=\"",
                    kind,
                    "\" preserve=\"1\"><p:cSld name=\"",
                    name,
                    "\"><p:spTree>",
                    TREE,
                    &shapes,
                    "</p:spTree></p:cSld>",
                    COLOR_OVERRIDE,
                    "</p:sldLayout>",
                ]),
            );
            self.add_rels(
                &path,
                &[relationship(
                    1,
                    "slideMaster",
                    relative_target(&path, master),
                    false,
                )],
            );
            layouts.push(LayoutPart {
                path,
                name: name.to_owned(),
                body_slots: layout
                    .placeholders()
                    .iter()
                    .filter(|(kind, slot)| {
                        *slot != 0
                            && weavon_ast::is_name!(*kind, "" | "obj" | "body" | "pic" | "tbl")
                    })
                    .map(|(_, slot)| *slot)
                    .collect(),
                slots: Vec::new(),
                placeholders: Vec::new(),
                shape_ids: Vec::new(),
                group: String::new(),
                namespaces: Vec::new(),
            });
        }
        let styles = master_styles();
        self.add_xml(
            master.into(),
            "presentationml.slideMaster",
            weavon_data::concat_slices(&[
                "<p:sldMaster ",
                NAMESPACES,
                "><p:cSld><p:spTree>",
                TREE,
                "</p:spTree></p:cSld>",
                COLORS,
                "<p:sldLayoutIdLst>",
                &layout_ids,
                "</p:sldLayoutIdLst>",
                styles,
                "</p:sldMaster>",
            ]),
        );
        self.add_rels(master, &master_rels);
        self.add_xml(theme.into(), "theme", theme_xml(self.native));
        layouts
    }
}

fn content_types(
    package: &mut Package<'_>,
) -> Result<(HashMap<String, String>, HashMap<String, String>)> {
    let types = package.xml("[Content_Types].xml")?;
    let mut defaults = HashMap::new();
    let mut overrides = HashMap::<String, String>::new();
    for child in types
        .root
        .elements()
        .filter(|el| el.name.ns.as_deref() == Some(TYPES))
    {
        let Some(mime) = child.attr_unqualified("ContentType") else {
            continue;
        };
        if let Some(ext) = child.attr_unqualified("Extension") {
            defaults.insert(ext.into(), mime.into());
        } else if let Some(path) = child
            .attr_unqualified("PartName")
            .and_then(|name| name.strip_prefix('/'))
        {
            overrides.insert(path.into(), mime.into());
        }
    }
    Ok((defaults, overrides))
}

struct PartWalk {
    parts: BTreeMap<String, Vec<u8>>,
    layouts: Vec<(String, LayoutPart)>,
    table_style: String,
}

fn collect_parts(
    package: &mut Package<'_>,
    from_shadow: bool,
    overrides: &HashMap<String, String>,
    roots: &[Relationship],
    main_rels: &[Relationship],
    main_path: &str,
    seen: &mut HashSet<String>,
) -> Result<PartWalk> {
    let mut parts = BTreeMap::new();
    let mut queue: Vec<_> = roots
        .iter()
        .filter_map(|rel| internal_target("", rel))
        .collect();
    queue.extend(
        main_rels
            .iter()
            .filter_map(|rel| internal_target(main_path, rel)),
    );
    let mut layouts: Vec<(String, LayoutPart)> = Vec::new();
    let mut table_style = DEFAULT_TABLE_STYLE.to_owned();
    let table_styles_path = main_rels
        .iter()
        .find(|rel| rel_kind(rel, "tableStyles"))
        .and_then(|rel| internal_target(main_path, rel));
    while let Some(path) = queue.pop() {
        // Pandoc skips a part that a relationship names and the package
        // does not hold.
        if !is_safe_media_path(&path) || !package.contains(&path) || !seen.insert(path.clone()) {
            continue;
        }
        let relations = package.relationships(&path)?;
        queue.extend(
            relations
                .iter()
                .filter_map(|rel| internal_target(&path, rel)),
        );
        if !relations.is_empty() {
            let rels_path = opc::rels_part_for(&path);
            let bytes = if !from_shadow
                && overrides
                    .get(&path)
                    .is_some_and(|mime| mime.ends_with(".slideMaster+xml"))
            {
                canonical_xml(&package.xml(&rels_path)?)
            } else {
                package.read(&rels_path)?
            };
            parts.insert(rels_path, bytes);
        }
        let bytes = package.read(&path)?;
        if overrides
            .get(&path)
            .is_some_and(|mime| mime.ends_with(".slideLayout+xml"))
        {
            let document = PartXml::from_bytes(&bytes, &package.xml_budget)
                .map_err(|error| package.error(error.format_pandoc()))?;
            if let Some(slide) = document.root.child(P, "cSld") {
                let name = slide.attr_unqualified("name").unwrap_or_default();
                if !layouts.iter().any(|(k, _)| k == name) {
                    layouts.push((
                        name.to_owned(),
                        LayoutPart::read(path.clone(), &document.root, slide),
                    ));
                }
            }
        }
        if table_styles_path.as_deref() == Some(&path)
            && let Ok(document) = PartXml::from_bytes(&bytes, &package.xml_budget)
            && let Some(style) = document.root.attr_unqualified("def")
        {
            table_style = style.to_owned();
        }
        let bytes = if !from_shadow
            && overrides.get(&path).is_some_and(|mime| {
                mime.ends_with(".slideMaster+xml") || mime.ends_with(".viewProps+xml")
            }) {
            let mut document = PartXml::from_bytes(&bytes, &package.xml_budget)
                .map_err(|error| package.error(error.format_pandoc()))?;
            if document.root.name.local == "viewPr" {
                document
                    .root
                    .attrs
                    .retain(|(name, _)| name.ns.is_some() || name.local != "lastView");
            }
            canonical_xml(&document)
        } else {
            bytes
        };
        parts.insert(path, bytes);
    }
    Ok(PartWalk {
        parts,
        layouts,
        table_style,
    })
}

fn unreached_entries(
    package: &mut Package<'_>,
    names: Vec<String>,
    from_shadow: bool,
    seen: &mut HashSet<String>,
    parts: &mut BTreeMap<String, Vec<u8>>,
    overrides: &mut HashMap<String, String>,
) -> Result<Vec<(String, String)>> {
    let mut media_defaults = Vec::new();
    let mut font_defaults = Vec::new();
    for name in names {
        if seen.contains(&name)
            || parts.contains_key(&name)
            || !is_safe_media_path(&name)
            || name.starts_with("ppt/slides/")
            || name.starts_with("ppt/notesSlides/")
            || weavon_ast::is_name!(
                name.as_str(),
                "[Content_Types].xml" | "_rels/.rels" | "docProps/custom.xml"
            )
            || (!from_shadow && (name == "docProps/core.xml" || !kept_unreached(&name)))
        {
            continue;
        }
        seen.insert(name.clone());
        let bytes = package.read(&name)?;
        if !from_shadow {
            add_content_type(&name, overrides, &mut media_defaults, &mut font_defaults);
        }
        parts.insert(name, bytes);
    }
    let mut entry_defaults = media_defaults;
    entry_defaults.append(&mut font_defaults);
    Ok(entry_defaults)
}

/// The entry name patterns of a reference that Pandoc keeps when no
/// relationship reaches the entry. In each pattern, `*` matches a run of
/// characters with no `/`, and it does not match a leading `.` at the start
/// of a name.
const KEPT_UNREACHED: [(&str, &str); 6] = [
    ("ppt/theme/theme", ".xml"),
    ("ppt/theme/_rels/theme", ".xml.rels"),
    ("ppt/slideLayouts/slideLayout", ".xml"),
    ("ppt/slideLayouts/_rels/slideLayout", ".xml.rels"),
    ("ppt/media/image", ""),
    ("ppt/fonts/", ""),
];

pub(super) const APP_PART: &str = "docProps/app.xml";

fn kept_unreached(name: &str) -> bool {
    name == APP_PART
        || KEPT_UNREACHED.iter().any(|(prefix, suffix)| {
            name.strip_prefix(prefix)
                .and_then(|rest| rest.strip_suffix(suffix))
                .is_some_and(|star| {
                    !star.contains('/') && !(prefix.ends_with('/') && star.starts_with('.'))
                })
        })
}

/// Gives a kept entry the content type that Pandoc gives its name: a theme or
/// a layout gets its part type, a media file gets the type of its extension,
/// and a font gets a type only for the extension `fntdata`.
fn add_content_type(
    name: &str,
    overrides: &mut HashMap<String, String>,
    media: &mut Vec<(String, String)>,
    fonts: &mut Vec<(String, String)>,
) {
    let file = name.rsplit('/').next().unwrap_or(name);
    let kind = if !file.ends_with(".xml") {
        None
    } else if name.starts_with("ppt/theme/theme") {
        Some("theme+xml")
    } else if name.starts_with("ppt/slideLayouts/slideLayout") {
        Some("presentationml.slideLayout+xml")
    } else {
        None
    };
    if let Some(kind) = kind {
        overrides
            .entry(name.to_owned())
            .or_insert_with(|| weavon_data::concat2(MIME, kind));
        return;
    }
    let Some((_, extension)) = file.rsplit_once('.') else {
        return;
    };
    let (list, mime) = if name.starts_with("ppt/media/") {
        let mime =
            weavon_archive::mime::by_path(file).unwrap_or(weavon_archive::media::OCTET_STREAM);
        (media, mime)
    } else if extension == "fntdata" {
        (fonts, "application/x-fontdata")
    } else {
        return;
    };
    add_default(list, extension, mime);
}

fn master_styles() -> &'static str {
    weavon_data::cold::get(weavon_data::cold::PPTX_MASTER_STYLES)
}

fn positive_size(size: &XmlElement, name: &str, default: i64) -> i64 {
    size.attr_unqualified(name)
        .and_then(weavon_data::parse_i32)
        .filter(|value| *value > 0)
        .map_or(default, i64::from)
}
