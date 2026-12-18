use weavon_archive::xml::escape_xml_text;

use super::*;

pub(super) struct LayoutPart {
    pub(super) path: String,
    pub(super) name: String,
    pub(super) body_slots: Vec<usize>,
    pub(super) slots: Vec<(usize, Bounds)>,
    pub(super) placeholders: Vec<(usize, Placeholder)>,
    pub(super) shape_ids: Vec<usize>,
    pub(super) group: String,
    pub(super) namespaces: Vec<(Arc<str>, Arc<str>)>,
}

impl LayoutPart {
    pub(super) fn read(path: String, root: &XmlElement, slide: &XmlElement) -> Self {
        let mut part = Self {
            path,
            name: slide
                .attr_unqualified("name")
                .unwrap_or_default()
                .to_owned(),
            body_slots: Vec::new(),
            slots: Vec::new(),
            placeholders: Vec::new(),
            shape_ids: Vec::new(),
            group: String::new(),
            namespaces: Vec::new(),
        };
        let Some(tree) = slide.child(P, "spTree") else {
            return part;
        };
        if let (Some(non_visual), Some(properties)) =
            (tree.child(P, "nvGrpSpPr"), tree.child(P, "grpSpPr"))
            && can_copy(non_visual, false)
            && can_copy(properties, false)
        {
            // Keep the whitespace from the layout.
            for node in &tree.children {
                if matches!(node, XmlNode::Text(_))
                    || matches!(node, XmlNode::Element(el) if is_presentation(el, "nvGrpSpPr") || is_presentation(el, "grpSpPr"))
                {
                    write_node(node, &mut part.group);
                }
            }
        }
        let mut seen_slots: Vec<usize> = Vec::new();
        let mut has_title = false;
        for shape in tree.children_ns(P, "sp") {
            let Some(props) = shape.child(P, "nvSpPr") else {
                continue;
            };
            let Some(ph) = props
                .child(P, "nvPr")
                .and_then(|props| props.child(P, "ph"))
            else {
                continue;
            };
            let slot = ph
                .attr_unqualified("idx")
                .and_then(|number| number.parse().ok())
                .unwrap_or_else(|| {
                    if ph.attr_unqualified("type") == Some("dt") {
                        10
                    } else {
                        0
                    }
                });
            let is_title =
                slot == 0 && matches!(ph.attr_unqualified("type"), Some("title" | "ctrTitle"));
            if seen_slots.contains(&slot) {
                if !is_title || has_title {
                    continue;
                }
                part.slots.retain(|&(k, _)| k != slot);
                part.placeholders.retain(|&(k, _)| k != slot);
            } else {
                seen_slots.push(slot);
            }
            has_title |= is_title;
            if slot != 0
                && matches!(
                    ph.attr_unqualified("type"),
                    None | Some("obj" | "body" | "pic" | "tbl")
                )
            {
                part.body_slots.push(slot);
            }
            if let Some(bounds) = Bounds::read(shape) {
                part.slots.push((slot, bounds));
            }
            if let Some(id) = props
                .child(P, "cNvPr")
                .and_then(|el| el.attr_unqualified("id"))
                .and_then(weavon_data::parse_u32)
                && can_copy(shape, true)
            {
                part.placeholders
                    .push((slot, Placeholder::read(shape, id as usize)));
            }
        }
        for (_, placeholder) in &part.placeholders {
            if !part.shape_ids.contains(&placeholder.id) {
                part.shape_ids.push(placeholder.id);
            }
        }
        let mut declared = HashSet::new();
        for (prefix, uri) in tree
            .ns_decls
            .iter()
            .chain(&slide.ns_decls)
            .chain(&root.ns_decls)
        {
            if let Some(prefix) = prefix
                && !weavon_ast::is_name!(prefix.as_ref(), "a" | "r" | "p")
                && declared.insert(prefix.as_ref())
            {
                part.namespaces.push((prefix.clone(), uri.clone()));
            }
        }
        part
    }
}

pub(in crate::pptx) struct Placeholder {
    pub id: usize,
    before_properties: String,
    properties: String,
    before_body: String,
    after_body: String,
}

impl Placeholder {
    fn read(shape: &XmlElement, id: usize) -> Self {
        let prefix = shape
            .name
            .prefix
            .as_deref()
            .map_or(String::new(), |p| weavon_data::concat2(p, ":"));
        let tag = weavon_data::concat2(&prefix, &(shape.name.local));
        let mut before_properties = String::new();
        let mut properties = String::new();
        let mut before_body = String::new();
        let mut after_body = String::new();
        XmlElement {
            name: shape.name.clone(),
            attrs: shape.attrs.clone(),
            ns_decls: shape.ns_decls.clone(),
            children: Vec::new(),
        }
        .write_to(&mut before_properties);
        before_properties.truncate_at(before_properties.len() - " />".len());
        before_properties.push('>');

        let mut target = &mut before_properties;
        for node in &shape.children {
            match node {
                XmlNode::Element(el) if is_presentation(el, "spPr") => {
                    el.write_to(&mut properties);
                    target = &mut before_body;
                }
                XmlNode::Element(el) if is_presentation(el, "txBody") => {
                    target = &mut after_body;
                }
                _ => write_node(node, target),
            }
        }
        weavon_data::push3(&mut after_body, "</", &tag, ">");
        Self {
            id,
            before_properties,
            properties,
            before_body,
            after_body,
        }
    }

    pub(crate) fn draw(&self, text: &str, bounds: Option<Bounds>, inherit_bounds: bool) -> String {
        let properties = match bounds {
            Some(bounds) => weavon_data::concat3("<p:spPr>", &(bounds.transform("a")), "</p:spPr>"),
            None if inherit_bounds || self.properties.is_empty() => "<p:spPr />".to_owned(),
            None => self.properties.clone(),
        };
        weavon_data::concat_slices(&[
            &self.before_properties,
            &properties,
            &self.before_body,
            "<p:txBody><a:bodyPr /><a:lstStyle />",
            text,
            "</p:txBody>",
            &self.after_body,
        ])
    }
}

fn is_presentation(element: &XmlElement, local: &str) -> bool {
    element.name.ns.as_deref() == Some(P) && element.name.local == local
}

fn can_copy(element: &XmlElement, replace_body: bool) -> bool {
    // The slide does not inherit the layout's default namespace or relationships.
    let mut pending = vec![(element, None, replace_body)];
    while let Some((element, default_ns, replace_body)) = pending.pop() {
        let default_ns = element
            .ns_decls
            .iter()
            .find(|(prefix, _)| prefix.is_none())
            .map_or(default_ns, |(_, uri)| {
                (!uri.is_empty()).then_some(uri.as_ref())
            });
        if (element.name.prefix.is_none() && element.name.ns.as_deref() != default_ns)
            || element
                .attrs
                .iter()
                .any(|(name, _)| name.ns.as_deref() == Some(R))
        {
            return false;
        }
        pending.extend(
            element
                .elements()
                .filter(|child| !replace_body || !is_presentation(child, "txBody"))
                .map(|child| (child, default_ns, false)),
        );
    }
    true
}

fn write_node(node: &XmlNode, out: &mut String) {
    match node {
        XmlNode::Element(el) => el.write_to(out),
        XmlNode::Text(text) => escape_xml_text(text, out),
    }
}

pub(super) fn collect_namespace_prefixes<'a>(mut xml: &'a str, prefixes: &mut HashSet<&'a str>) {
    while let Some((_, mut tag)) = xml.split_once('<') {
        let end = if tag.starts_with("!--") {
            Some("-->")
        } else if tag.starts_with("![CDATA[") {
            Some("]]>")
        } else if tag.starts_with('?') {
            Some("?>")
        } else if tag.starts_with('/') {
            Some(">")
        } else {
            None
        };
        if let Some(end) = end {
            let Some((_, rest)) = tag.split_once(end) else {
                return;
            };
            xml = rest;
            continue;
        }

        let choice = tag
            .split(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'))
            .next()
            .is_some_and(|name| name.ends_with(":Choice"));
        // Read names and the values that list markup compatibility prefixes.
        loop {
            let Some(offset) = tag.find(['>', '"', '\'']) else {
                return;
            };
            let (names, rest) = tag.split_at(offset);
            for name in names.split_ascii_whitespace() {
                if let Some((prefix, _)) = name.split_once(':')
                    && prefix != "xmlns"
                {
                    prefixes.insert(prefix);
                }
            }
            if let Some(rest) = rest.strip_prefix('>') {
                xml = rest;
                break;
            }
            let Some(quote) = rest.chars().next() else {
                return;
            };
            let Some((value, rest)) =
                weavon_core::shared::str_from(rest, quote.len_utf8()).split_once(quote)
            else {
                return;
            };
            if let Some(name) = names
                .trim_end()
                .strip_suffix('=')
                .and_then(|names| names.split_ascii_whitespace().next_back())
                && (name.ends_with(":Ignorable") || (choice && name == "Requires"))
            {
                prefixes.extend(value.split_ascii_whitespace());
            }
            tag = rest;
        }
    }
}
