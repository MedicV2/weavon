use weavon_ast::Attr;
use weavon_ast::slicing::EditExt as _;
use weavon_layout::{self as layout, Doc};

pub(super) fn block_attr(attr: &Attr) -> Doc {
    layout::literal(attributes(attr))
}

pub(super) fn link_attributes(attr: &Attr, title: &str) -> Doc {
    let mut parts = attribute_parts(attr);
    if !title.is_empty() {
        parts.insert_at(
            0,
            weavon_data::concat3("title=\"", &escape_attribute(title), "\""),
        );
    }
    if parts.is_empty() {
        layout::empty()
    } else {
        layout::literal("{")
            + layout::hsep(parts.into_iter().map(layout::literal))
            + layout::literal("}")
    }
}

pub(super) fn attributes(attr: &Attr) -> String {
    if attr.is_empty() {
        String::new()
    } else {
        weavon_data::concat3("{", &(attribute_parts(attr).join(" ")), "}")
    }
}

fn attribute_parts(attr: &Attr) -> Vec<String> {
    let mut parts = Vec::new();
    if !attr.id.is_empty() {
        parts.push(weavon_data::concat2("#", &attr.id));
    }
    parts.extend(
        attr.classes
            .iter()
            .map(|class| weavon_data::concat2(".", class)),
    );
    parts.extend(
        attr.attributes
            .iter()
            .map(|(k, v)| weavon_data::concat4(k, "=\"", &escape_attribute(v), "\"")),
    );
    parts
}

fn escape_attribute(text: &str) -> String {
    let mut result = String::new();
    for c in text.chars() {
        if matches!(c, '\\' | '"' | ':') {
            result.push('\\');
        }
        result.push(c);
    }
    result
}
