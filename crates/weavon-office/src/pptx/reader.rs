use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::CrateResult as Result;
use weavon_archive::media::{image_size_and_mime, sanitize_media_path};
use weavon_archive::xml::XmlElement;
use weavon_ast::{Alignment, Attr, Block, Cell, ColWidth, Inline, Pandoc, Row, Target};
use weavon_core::{
    BinaryReader, Context, MediaItem, OfficeFamily, OfficeShadow, ReaderOptions, SlideShadow,
    SourcePackage,
};

use crate::package::{
    A, P, Package, RelIndex, internal_target, rel_attr, rel_index, rel_kind, table,
};

mod rich;

use rich::RichText;

const DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";

pub(crate) struct PptxReader;

impl BinaryReader for PptxReader {
    fn read(
        &self,
        bytes: &[u8],
        options: &ReaderOptions,
        context: &mut Context,
    ) -> weavon_core::Result<Pandoc> {
        read_pptx_inner(bytes, options, context).map_err(Into::into)
    }
}

fn read_pptx_inner(
    bytes: &[u8],
    _options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let native = context.compat_mode().is_native();
    let mut package = Package::open(bytes, context, "PPTX")?;
    let preserve_shadow = context.preserve_office_shadow();
    let shadow = if preserve_shadow {
        context.office_shadow = None;
        let names: Vec<_> = package
            .entry_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut entries = BTreeMap::new();
        for name in names {
            context.check_deadline()?;
            let bytes = package.read(&name)?;
            entries.insert(name, bytes);
        }
        Some(OfficeShadow::new(
            OfficeFamily::Pptx,
            Arc::new(SourcePackage { entries }),
        ))
    } else {
        None
    };
    if let Some(shadow) = &shadow {
        package = Package::from_shadow(&shadow.package, context);
    }
    let root = package.relationships("")?;
    let part = root
        .iter()
        .find(|rel| rel_kind(rel, "officeDocument"))
        .and_then(|rel| internal_target("", rel))
        .unwrap_or_else(|| "ppt/presentation.xml".into());
    let presentation = package.xml(&part)?;
    let rels = rel_index(package.relationships(&part)?);
    let mut paths = Vec::new();
    if let Some(list) = presentation.root.child(P, "sldIdLst") {
        for slide in list.children_ns(P, "sldId") {
            let target = rel_attr(slide, "id")
                .and_then(|id| rels.get(id))
                .and_then(|rel| internal_target(&part, rel))
                .ok_or_else(|| package.error("Invalid slide relationship"))?;
            paths.push(target);
        }
    }
    let slide_numbers: Vec<(String, usize)> = paths
        .iter()
        .enumerate()
        .map(|(index, path)| (path.clone(), index + 1))
        .collect();
    let mut reader = SlideReader {
        package,
        context,
        media: Vec::new(),
        used_cells: 0,
        groups: true,
        native,
        preserve_shadow,
        slide_numbers: Rc::new(slide_numbers),
    };
    let mut blocks = Vec::new();
    let mut slide_shadows = Vec::new();
    for (number, path) in paths.iter().enumerate() {
        let slide = reader.slide(path, number + 1, &mut blocks)?;
        if let Some(slide) = slide {
            slide_shadows.push(slide);
        }
    }
    if let Some(mut shadow) = shadow {
        shadow.slides = slide_shadows;
        shadow.archive = Some(Arc::from(bytes));
        context.office_shadow = Some(shadow);
    }
    Ok(Pandoc {
        blocks,
        ..Pandoc::default()
    })
}

struct SlideReader<'a, 'b> {
    package: Package<'a>,
    context: &'b mut Context,
    media: Vec<(String, String)>,
    used_cells: usize,
    /// Native mode reads the shapes of a group (`p:grpSp`).
    groups: bool,
    native: bool,
    preserve_shadow: bool,
    /// The slide number for each slide part, for slide-jump links.
    slide_numbers: Rc<Vec<(String, usize)>>,
}

impl SlideReader<'_, '_> {
    /// Returns the native-mode text reader for the slide part `path`.
    fn rich<'r>(
        &self,
        path: &'r str,
        rels: &'r RelIndex,
        slides: &'r [(String, usize)],
    ) -> RichText<'r> {
        RichText {
            path,
            rels,
            slides,
            max_depth: self.context.limits.max_nesting_depth,
            native: self.native,
        }
    }

    fn slide(
        &mut self,
        path: &str,
        number: usize,
        output: &mut Vec<Block>,
    ) -> Result<Option<SlideShadow>> {
        let xml = self.package.xml(path)?;
        let tree = xml
            .root
            .child(P, "cSld")
            .and_then(|slide| slide.child(P, "spTree"));
        if tree.is_none() && !self.native {
            return Ok(None);
        }
        let rels = rel_index(self.package.relationships(path)?);
        let related = |kind| {
            rels.values()
                .find(|rel| rel_kind(rel, kind))
                .and_then(|rel| internal_target(path, rel))
        };
        let layout_path = self.native.then(|| related("slideLayout")).flatten();
        let layout = layout_path
            .as_ref()
            .map(|path| self.package.xml(path))
            .transpose()?;
        let layout_name = layout
            .as_ref()
            .and_then(|layout| layout.root.child(P, "cSld"))
            .and_then(|slide| slide.attr_unqualified("name"));
        let slides = Rc::clone(&self.slide_numbers);
        let title_body = tree
            .and_then(|tree| tree.children_ns(P, "sp").find(|shape| is_title(shape)))
            .and_then(|shape| shape.child(P, "txBody"));
        let title = title_body
            .map(|body| self.rich(path, &rels, &slides).line(body))
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| {
                if self.native {
                    vec![Inline::Str(weavon_core::shared::text_owned(
                        weavon_data::prefix_u64("Slide ", (number) as u64),
                    ))]
                } else {
                    vec![
                        Inline::Str(weavon_core::shared::text_from("Slide")),
                        Inline::Space,
                        Inline::Str(weavon_core::shared::text_owned(number.to_string())),
                    ]
                }
            });
        let hidden = xml.root.attr_unqualified("show") == Some("0");
        let classes = if hidden {
            vec![weavon_core::shared::text_from("hidden")]
        } else {
            Vec::new()
        };
        let start = output.len();
        output.push(Block::header(
            2,
            Attr::new(
                weavon_data::prefix_u64("slide-", (number) as u64),
                classes,
                layout_name
                    .into_iter()
                    .map(|name| {
                        (
                            weavon_core::shared::text_from("layout"),
                            weavon_core::shared::text_from(name),
                        )
                    })
                    .collect(),
            ),
            title,
        ));
        if let Some(tree) = tree {
            self.shapes(path, &rels, tree, output)?;
        }
        let notes_path = related("notesSlide");
        if let Some(path) = &notes_path {
            let parsed = self.package.xml(path)?;
            let mut content = Vec::new();
            if let Some(tree) = parsed
                .root
                .child(P, "cSld")
                .and_then(|slide| slide.child(P, "spTree"))
            {
                for shape in tree.children_ns(P, "sp").filter(|shape| {
                    placeholder(shape).and_then(|ph| ph.attr_unqualified("type")) == Some("body")
                }) {
                    if let Some(body) = shape.child(P, "txBody") {
                        self.rich(path, &rels, &slides)
                            .body(body, false, &mut content);
                    }
                }
            }
            let has_nonempty_notes = content
                .iter()
                .any(|block| !matches!(block, Block::Para(inlines) if inlines.is_empty()));
            if has_nonempty_notes || self.native {
                output.push(Block::div(
                    Attr::new("", vec![weavon_core::shared::text_from("notes")], vec![]),
                    content,
                ));
            }
        }
        if !self.native {
            return Ok(None);
        }
        Ok(self.preserve_shadow.then(|| SlideShadow {
            layout_name: layout_name.map(Into::into),
            layout_path: layout_path.map(Into::into),
            notes_path: notes_path.map(Into::into),
            content_hash: Some(OfficeShadow::hash_blocks(
                output.get(start..).unwrap_or_default(),
            )),
        }))
    }

    /// Reads the shapes of `tree` in document order.
    ///
    /// Native mode also reads the shapes in each group shape `p:grpSp`, at
    /// each level of nesting. Compat mode ignores group shapes, as Pandoc
    /// does. A stack of open groups replaces recursion, so that deep nesting
    /// cannot overflow a small thread stack. The XML limits bound the depth.
    fn shapes(
        &mut self,
        path: &str,
        rels: &RelIndex,
        tree: &XmlElement,
        output: &mut Vec<Block>,
    ) -> Result<()> {
        let groups = self.groups;
        let native = self.native;
        let slides = Rc::clone(&self.slide_numbers);
        let mut multi_column = false;
        if native {
            let mut first_slot: Option<&str> = None;
            'slots: for shape in tree.elements() {
                if let Some(chosen) = rich::chosen_shapes(shape) {
                    for el in chosen.elements() {
                        if let Some(s) = body_slot(el) {
                            if let Some(prev) = first_slot {
                                if prev != s {
                                    multi_column = true;
                                    break 'slots;
                                }
                            } else {
                                first_slot = Some(s);
                            }
                        }
                    }
                } else if let Some(s) = body_slot(shape) {
                    if let Some(prev) = first_slot {
                        if prev != s {
                            multi_column = true;
                            break 'slots;
                        }
                    } else {
                        first_slot = Some(s);
                    }
                }
            }
        }
        let mut columns: Vec<Vec<Block>> = Vec::new();
        let mut column_indices: Vec<(&str, usize)> = Vec::new();
        let mut column_position = None;
        let mut open = vec![tree.elements()];
        while let Some(children) = open.last_mut() {
            let Some(shape) = children.next() else {
                open.pop();
                continue;
            };
            if let Some(chosen) = rich::chosen_shapes(shape) {
                open.push(chosen.elements());
                continue;
            }
            if shape.name.ns.as_deref() != Some(P) {
                continue;
            }
            let target = if let Some(slot) = multi_column.then(|| body_slot(shape)).flatten() {
                column_position.get_or_insert(output.len());
                let index =
                    if let Some(&(_, idx)) = column_indices.iter().find(|&&(s, _)| s == slot) {
                        idx
                    } else {
                        let idx = columns.len();
                        columns.push(Vec::new());
                        column_indices.push((slot, idx));
                        idx
                    };
                &mut columns[index]
            } else {
                &mut *output
            };
            match shape.name.local.as_str() {
                "grpSp" if groups => open.push(shape.elements()),
                "sp" if !is_title(shape) && !is_auxiliary_placeholder(shape) => {
                    if let Some(body) = shape.child(P, "txBody") {
                        let list_default = is_body_placeholder(shape);
                        self.rich(path, rels, &slides)
                            .body(body, list_default, target);
                    }
                }
                "pic" => {
                    if let Some(image) = self.image(path, rels, shape)? {
                        target.push(Block::Para(vec![image]));
                    }
                }
                "graphicFrame" => {
                    let Some(data) = shape
                        .child(A, "graphic")
                        .and_then(|g| g.child(A, "graphicData"))
                    else {
                        continue;
                    };
                    if let Some(table) = data.child(A, "tbl") {
                        let rich = self.rich(path, rels, &slides);
                        let block = self.read_table(table, &rich)?;
                        target.push(block);
                    } else if let Some(ids) = data.child(DGM, "relIds")
                        && let Some(block) = self.diagram(path, rels, ids)?
                    {
                        target.push(block);
                    }
                }
                _ => {}
            }
        }
        if let Some(position) = column_position {
            output.insert(
                position,
                Block::div(
                    Attr::new("", vec![weavon_core::shared::text_from("columns")], vec![]),
                    columns
                        .into_iter()
                        .map(|blocks| {
                            Block::div(
                                Attr::new(
                                    "",
                                    vec![weavon_core::shared::text_from("column")],
                                    vec![],
                                ),
                                blocks,
                            )
                        })
                        .collect(),
                ),
            );
        }
        Ok(())
    }

    fn image(&mut self, path: &str, rels: &RelIndex, shape: &XmlElement) -> Result<Option<Inline>> {
        let Some(rel) = shape
            .child(P, "blipFill")
            .and_then(|fill| fill.child(A, "blip"))
            .and_then(|blip| rel_attr(blip, "embed"))
            .and_then(|id| rels.get(id))
        else {
            return Ok(None);
        };
        let Some(part) = internal_target(path, rel) else {
            return Ok(None);
        };
        let url = if let Some((_, name)) = self.media.iter().find(|(k, _)| k == &part) {
            name.clone()
        } else {
            let contents = self.package.read(&part)?;
            if contents.len() as u64 > self.context.limits.max_resource_size {
                return Err(crate::BoxError::from(
                    self.package.error("Image exceeds the resource limit"),
                ));
            }
            let (_, mime) = image_size_and_mime(&contents, Some(&part));
            let name = sanitize_media_path(&part, &contents);
            self.context.media.insert(
                name.clone(),
                MediaItem {
                    mime_type: weavon_core::shared::text_from(
                        mime.unwrap_or("application/octet-stream"),
                    ),
                    contents,
                },
            );
            self.media.push((part, name.to_string()));
            name.into_string()
        };
        let properties = shape
            .child(P, "nvPicPr")
            .and_then(|props| props.child(P, "cNvPr"));
        let title = properties
            .and_then(|props| props.attr_unqualified("name"))
            .unwrap_or_default();
        let alt = properties
            .and_then(|props| props.attr_unqualified("descr"))
            .filter(|text| !text.is_empty())
            .map_or_else(Vec::new, |text| vec![Inline::Str(text.into())]);
        Ok(Some(Inline::image(
            Attr::default(),
            alt,
            Target::new(url, title),
        )))
    }

    fn read_table(&mut self, element: &XmlElement, rich: &RichText<'_>) -> Result<Block> {
        let grid_width = element
            .child(A, "tblGrid")
            .map_or(0, |grid| grid.children_ns(A, "gridCol").count());
        let mut width = grid_width;
        let mut height = 0usize;
        let mut real_cells = 0usize;
        for row in element.children_ns(A, "tr") {
            height += 1;
            let count = row.children_ns(A, "tc").count();
            real_cells += count;
            width = width.max(count);
        }
        self.used_cells = height
            .max(1)
            .checked_mul(width)
            .and_then(|area| area.checked_sub(real_cells))
            .and_then(|padding| self.used_cells.checked_add(padding))
            .filter(|total| *total <= self.context.limits.max_table_cells)
            .ok_or_else(|| self.package.error("Table exceeds the cell limit"))?;
        let mut rows = Vec::new();
        for row in element.children_ns(A, "tr") {
            let mut cells = Vec::new();
            for cell in row.children_ns(A, "tc") {
                if matches!(cell.attr_unqualified("hMerge"), Some("1" | "true"))
                    || matches!(cell.attr_unqualified("vMerge"), Some("1" | "true"))
                {
                    continue;
                }
                let body = cell.child(A, "txBody");
                cells.push(Cell {
                    col_span: cell_span(cell, "gridSpan", width),
                    row_span: cell_span(cell, "rowSpan", height),
                    align: body
                        .filter(|_| self.native)
                        .map_or(Alignment::AlignDefault, cell_alignment),
                    content: body.map_or_else(Vec::new, |body| rich.cell(body)),
                    ..Cell::default()
                });
            }
            rows.push(Row {
                cells,
                ..Row::default()
            });
        }
        let mut block = table(width, rows);
        if self.native
            && let Some(properties) = element.child(A, "tblPr")
            && !matches!(properties.attr_unqualified("firstRow"), Some("1" | "true"))
            && let Block::Table(table) = &mut block
            && let Some(body) = table.bodies.first_mut()
            && let Some(row) = table.head.rows.pop()
        {
            body.body.insert(0, row);
        }
        if self.native
            && let Block::Table(value) = &mut block
            && let Some(grid) = element.child(A, "tblGrid")
        {
            let sizes: Vec<_> = grid
                .children_ns(A, "gridCol")
                .map(|col| {
                    col.attr_unqualified("w")
                        .and_then(weavon_data::parse_u32)
                        .unwrap_or_default()
                })
                .collect();
            let total: f64 = sizes.iter().map(|w| f64::from(*w)).sum();
            for (spec, size) in value
                .col_specs
                .iter_mut()
                .zip(sizes)
                .filter(|(_, size)| *size > 0)
            {
                spec.width = ColWidth::ColWidth(f64::from(size) / total);
            }
        }
        Ok(block)
    }

    fn diagram(&mut self, path: &str, rels: &RelIndex, ids: &XmlElement) -> Result<Option<Block>> {
        let part = |name| {
            rel_attr(ids, name)
                .and_then(|id| rels.get(id))
                .and_then(|rel| internal_target(path, rel))
        };
        let Some(data) = part("dm") else {
            return Ok(None);
        };
        let doc = self.package.xml(&data)?;
        let layout = match part("lo") {
            Some(path) => self
                .package
                .xml(&path)?
                .root
                .attr_unqualified("uniqueId")
                .and_then(|id| id.rsplit('/').next())
                .unwrap_or_default()
                .to_owned(),
            None => String::new(),
        };
        let mut text: Vec<(&str, String)> = Vec::new();
        let mut root = None;
        if let Some(list) = doc.root.child(DGM, "ptLst") {
            for pt in list.children_ns(DGM, "pt") {
                let Some(id) = pt.attr_unqualified("modelId") else {
                    continue;
                };
                match pt.attr_unqualified("type").unwrap_or("node") {
                    "doc" => root = Some(id),
                    "node" => {
                        if let Some(body) = pt.child(DGM, "t") {
                            let val = body_text(body);
                            if let Some((_, slot)) = text.iter_mut().find(|(k, _)| *k == id) {
                                *slot = val;
                            } else {
                                text.push((id, val));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let Some(root) = root else { return Ok(None) };
        let mut children: Vec<(&str, Vec<&str>)> = Vec::new();
        if let Some(list) = doc.root.child(DGM, "cxnLst") {
            for edge in list.children_ns(DGM, "cxn") {
                let is_parent_edge = if self.native {
                    edge.attr_unqualified("type").unwrap_or("parOf") == "parOf"
                } else {
                    edge.attr_unqualified("type").is_none()
                };
                if is_parent_edge
                    && let (Some(from), Some(to)) = (
                        edge.attr_unqualified("srcId"),
                        edge.attr_unqualified("destId"),
                    )
                {
                    if let Some((_, list)) = children.iter_mut().find(|(k, _)| *k == from) {
                        list.push(to);
                    } else {
                        children.push((from, vec![to]));
                    }
                }
            }
        }
        let mut blocks = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        if let Some((_, root_children)) = children.iter().find(|&&(k, _)| k == root) {
            for &id in root_children {
                if seen.contains(&id) {
                    continue;
                }
                seen.push(id);
                let mut items = Vec::new();
                if let Some((_, sub_children)) = children.iter().find(|&&(k, _)| k == id) {
                    for &child_id in sub_children {
                        if seen.contains(&child_id) {
                            continue;
                        }
                        seen.push(child_id);
                        if let Some((_, val)) = text.iter().find(|&&(k, _)| k == child_id) {
                            items.push(vec![Block::Plain(vec![Inline::Str(
                                weavon_core::shared::text_owned(val.clone()),
                            )])]);
                        }
                    }
                }
                if !self.native && items.is_empty() {
                    continue;
                }
                if let Some((_, title)) = text.iter().find(|&&(k, _)| k == id) {
                    blocks.push(Block::Para(vec![Inline::Strong(vec![Inline::Str(
                        weavon_core::shared::text_owned(title.clone()),
                    )])]));
                }
                if !items.is_empty() {
                    blocks.push(Block::BulletList(items));
                }
            }
        }
        Ok(Some(Block::div(
            Attr::new(
                "",
                vec![
                    weavon_core::shared::text_from("smartart"),
                    weavon_core::shared::text_owned(layout.clone()),
                ],
                vec![(
                    weavon_core::shared::text_from("layout"),
                    weavon_core::shared::text_owned(layout),
                )],
            ),
            blocks,
        )))
    }
}

fn paragraph_text(para: &XmlElement) -> String {
    para.children_ns(A, "r")
        .filter_map(|run| run.child(A, "t"))
        .map(XmlElement::text)
        .collect::<Vec<_>>()
        .join(" ")
}

fn body_text(body: &XmlElement) -> String {
    body.children_ns(A, "p")
        .map(paragraph_text)
        .collect::<Vec<_>>()
        .join(" ")
}

fn cell_alignment(body: &XmlElement) -> Alignment {
    let alignment = |paragraph: &XmlElement| match paragraph
        .child(A, "pPr")
        .and_then(|props| props.attr_unqualified("algn"))
    {
        Some("l") => Alignment::AlignLeft,
        Some("ctr") => Alignment::AlignCenter,
        Some("r") => Alignment::AlignRight,
        _ => Alignment::AlignDefault,
    };
    let mut paragraphs = body.children_ns(A, "p");
    let first = paragraphs.next().map_or(Alignment::AlignDefault, alignment);
    // The document tree can only hold one alignment per cell.
    if first != Alignment::AlignDefault && paragraphs.all(|para| alignment(para) == first) {
        first
    } else {
        Alignment::AlignDefault
    }
}

fn cell_span(cell: &XmlElement, name: &str, limit: usize) -> i64 {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX).max(1);
    cell.attr_unqualified(name)
        .and_then(weavon_data::parse_i64)
        .unwrap_or(1)
        .clamp(1, limit)
}

fn placeholder(shape: &XmlElement) -> Option<&XmlElement> {
    let properties = match shape.name.local.as_str() {
        "sp" => "nvSpPr",
        "pic" => "nvPicPr",
        "graphicFrame" => "nvGraphicFramePr",
        _ => return None,
    };
    shape.child(P, properties)?.child(P, "nvPr")?.child(P, "ph")
}

fn body_slot(shape: &XmlElement) -> Option<&str> {
    let ph = placeholder(shape)?;
    match ph.attr_unqualified("type") {
        Some("body" | "obj" | "pic" | "tbl") => Some(ph.attr_unqualified("idx").unwrap_or("0")),
        None => ph.attr_unqualified("idx"),
        _ => None,
    }
}

/// Returns `true` for a body placeholder: its paragraphs inherit the bullets
/// of the layout.
fn is_body_placeholder(shape: &XmlElement) -> bool {
    placeholder(shape)
        .is_some_and(|ph| matches!(ph.attr_unqualified("type"), None | Some("body" | "obj")))
}

fn is_auxiliary_placeholder(shape: &XmlElement) -> bool {
    matches!(
        placeholder(shape).and_then(|ph| ph.attr_unqualified("type")),
        Some("ftr" | "hdr" | "sldNum" | "dt")
    )
}

fn is_title(shape: &XmlElement) -> bool {
    matches!(
        shape
            .child(P, "nvSpPr")
            .and_then(|props| props.child(P, "nvPr"))
            .and_then(|props| props.child(P, "ph"))
            .and_then(|ph| ph.attr_unqualified("type")),
        Some("title" | "ctrTitle")
    )
}
