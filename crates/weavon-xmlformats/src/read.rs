mod blocks;
pub(crate) mod docbook;
mod fb2;
mod inlines;
mod metadata;

use blocks::code_block;
use inlines::{is_inline_element, jats_nested_block};

use weavon_ast::SortCold as _;

use crate::CrateResult as Result;
use weavon_archive::{
    mathml::mathml_to_tex,
    xml::{XmlBudget, XmlElement as Element, XmlError, XmlNode as Node, XmlOptions},
};
use weavon_ast::*;
use weavon_core::{Context, ReaderOptions, Sources, TextReader};

use crate::{Dialect, entities::docbook_entity, limit_error, xml_error};

pub(crate) struct XmlReader(pub(crate) Dialect);

impl TextReader for XmlReader {
    fn read(
        &self,
        sources: &Sources,
        options: &ReaderOptions,
        context: &mut Context,
    ) -> weavon_core::Result<Pandoc> {
        read_xml_inner(self.0, sources, options, context).map_err(Into::into)
    }
}

fn read_xml_inner(
    dialect: Dialect,
    sources: &Sources,
    _: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let max_input = usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX);
    let size = sources
        .0
        .iter()
        .enumerate()
        .try_fold(0usize, |size, (index, source)| {
            size.checked_add(source.text.len())?
                .checked_add(usize::from(index > 0))
        });
    if size.is_none_or(|size| size > max_input) {
        return Err(crate::BoxError::from(limit_error(
            "XML input size",
            max_input,
        )));
    }
    let mut input = String::with_capacity(size.unwrap_or_default());
    for (index, source) in sources.0.iter().enumerate() {
        if index > 0 {
            input.push('\n');
        }
        input.push_str(&source.text);
    }
    let input = input.strip_prefix('\u{feff}').unwrap_or(&input);
    let budget = XmlBudget::for_document(context);
    let mut raw_table_widths: Vec<(usize, f64)> = Vec::new();
    let parsed = if dialect == Dialect::Fb2 {
        budget
            .parse(input, XmlOptions::default())
            .map(|doc| vec![Node::Element(doc.root)])
    } else {
        let options = XmlOptions {
            html_entities: dialect.docbook(),
            extra_entities: dialect.docbook().then_some(docbook_entity),
        };
        if dialect.docbook() {
            budget
                .parse_fragment_with_pi(input, options, |parent, target, content| {
                    if let Some(parent) = parent
                        && target == "dbfo"
                        && !raw_table_widths.iter().any(|&(k, _)| k == parent)
                        && let Some(width) = docbook::parse_table_width(content)
                    {
                        raw_table_widths.push((parent, width));
                    }
                })
                .map(|fragment| fragment.nodes)
        } else {
            budget
                .parse_fragment(input, options)
                .map(|fragment| fragment.nodes)
        }
    };
    let nodes = parsed.map_err(|error| match error.native_refusal(dialect.name()) {
        Some(refusal) => refusal,
        None if dialect == Dialect::Fb2 => fb2_xml_error(error.into(), input),
        None => xml_error(error.into()),
    })?;
    let mut state = Read {
        dialect,
        ids: Vec::new(),
        active: Vec::new(),
        quote_depth: 0,
        section_base: 0,
        call_depth: 0,
        work_left: MAX_WORK,
        work_limit: MAX_WORK,
        literal_layout: false,
        expansions_left: MAX_EXPANSION_BYTES,
        note_costs: Vec::new(),
        table_cells_left: context.limits.max_table_cells,
        table_widths: Vec::new(),
        reference_labels: Vec::new(),
        reference_lists: 0,
        depth: budget.limits.max_depth,
        context,
        meta: Meta::default(),
    };
    state.index(&nodes, &raw_table_widths);
    let blocks = state.blocks(&nodes, 1, 0)?;
    if dialect == Dialect::Fb2 {
        state.media(&nodes)?;
    }
    Ok(Pandoc {
        blocks,
        meta: state.meta,
    })
}

pub(crate) struct Read<'a, 'c> {
    pub(crate) dialect: Dialect,
    ids: Vec<(&'a str, &'a Element)>,
    active: Vec<&'a str>,
    quote_depth: usize,
    section_base: i64,
    call_depth: usize,
    work_left: usize,
    work_limit: usize,
    literal_layout: bool,
    expansions_left: usize,
    note_costs: Vec<(&'a str, usize)>,
    pub(crate) table_cells_left: usize,
    pub(crate) table_widths: Vec<(*const Element, f64)>,
    reference_labels: Vec<((&'a str, bool), String)>,
    reference_lists: usize,
    depth: usize,
    pub(crate) context: &'c mut Context,
    meta: Meta,
}

fn fb2_xml_error(error: XmlError, input: &str) -> weavon_core::Error {
    let legacy = match &error {
        XmlError::Syntax { detail, .. } if detail == "missing root element" => {
            Some("XML document has no root element")
        }
        XmlError::Syntax { detail, .. } if detail == "multiple root elements" => {
            Some("unexpected content after the root XML element")
        }
        XmlError::Syntax { detail, start, .. }
            if detail == "character data outside root element" =>
        {
            let prefix: String = input.chars().take(start.offset).collect();
            if prefix.contains("</") || prefix.contains("/>") {
                Some("unexpected content after the root XML element")
            } else {
                Some("XML document has no root element")
            }
        }
        _ => None,
    };
    let mut error = xml_error(error);
    if let (Some(legacy), weavon_core::Error::Xml { message, .. }) = (legacy, &mut error) {
        *message = weavon_core::shared::text_from(legacy);
    }
    error
}

const MAX_WORK: usize = 1_000_000;
const MAX_EXPANSION_BYTES: usize = 64 << 20;

fn consume_expansion(remaining: &mut usize, cost: usize) -> Result<()> {
    *remaining = remaining
        .checked_sub(cost)
        .ok_or_else(|| limit_error("XML reference expansion", MAX_EXPANSION_BYTES))?;
    Ok(())
}

fn subtree_cost(nodes: &[Node]) -> usize {
    let mut cost = 0usize;
    let mut pending = vec![nodes.iter()];
    while let Some(children) = pending.last_mut() {
        match children.next() {
            Some(Node::Text(text)) => cost = cost.saturating_add(text.len()),
            Some(Node::Element(el)) => {
                cost = cost.saturating_add(1 + el.name.local.len());
                for (key, value) in &el.attrs {
                    cost = cost
                        .saturating_add(key.local.len())
                        .saturating_add(value.len());
                }
                pending.push(el.children.iter());
            }
            None => {
                pending.pop();
            }
        }
    }
    cost
}

pub(crate) fn name(el: &Element) -> &str {
    &el.name.local
}

pub(crate) fn attr<'a>(el: &'a Element, name: &str) -> &'a str {
    el.attr_local(name).unwrap_or_default()
}

pub(crate) fn id(el: &Element) -> Attr {
    Attr::new(attr(el, "id"), Vec::new(), Vec::new())
}

pub(crate) fn class(name: &str) -> Attr {
    Attr::new("", vec![weavon_core::shared::text_from(name)], Vec::new())
}

fn heading_attr(el: &Element, docbook: bool) -> Attr {
    let mut result = id(el);
    if docbook {
        if let Some(role) = el.attr_local("role") {
            result.attributes.push((
                weavon_core::shared::text_from("role"),
                weavon_core::shared::text_from(role),
            ));
        }
        if name(el) == "simplesect" {
            result
                .classes
                .push(weavon_core::shared::text_from("unnumbered"));
        }
        if let Some(abbrev) = el.child_local("titleabbrev") {
            result.attributes.push((
                weavon_core::shared::text_from("titleabbrev"),
                weavon_core::shared::text_from(abbrev.all_text().trim()),
            ));
        }
    }
    result
}

fn space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn trim(items: &mut Vec<Inline>) {
    let is_space = |i: &Inline| matches!(i, Inline::Space | Inline::SoftBreak);
    while items.last().is_some_and(is_space) {
        items.pop();
    }
    let first = items
        .iter()
        .position(|i| !is_space(i))
        .unwrap_or(items.len());
    items.drain(..first);
}

fn append(items: &mut Vec<Inline>, part: impl IntoIterator<Item = Inline>) {
    let mut iter = part.into_iter();
    append_dyn(items, &mut iter);
}

#[inline(never)]
fn append_dyn(items: &mut Vec<Inline>, part: &mut dyn Iterator<Item = Inline>) {
    for item in part {
        match (items.last_mut(), item) {
            (Some(Inline::Str(left)), Inline::Str(right)) => left.push_str(&right),
            (Some(previous @ Inline::Space), Inline::SoftBreak) => *previous = Inline::SoftBreak,
            (Some(Inline::Space | Inline::SoftBreak), Inline::Space | Inline::SoftBreak) => {}
            (_, item) => items.push(item),
        }
    }
}

fn text(items: &mut Vec<Inline>, mut value: &str, soft: bool) {
    while let Some(first) = value.chars().next() {
        let whitespace = space(first);
        let end = value
            .find(|c| space(c) != whitespace)
            .unwrap_or(value.len());
        let (run, rest) = value.split_at(end);
        let item = if !whitespace {
            Inline::Str(weavon_core::shared::text_from(run))
        } else if soft && run.contains(['\n', '\r']) {
            Inline::SoftBreak
        } else {
            Inline::Space
        };
        append(items, [item]);
        value = rest;
    }
}

fn words(value: &str) -> Vec<Inline> {
    let mut result = Vec::new();
    text(&mut result, value, false);
    trim(&mut result);
    result
}

fn style(value: &str) -> ListNumberStyle {
    use ListNumberStyle::*;
    weavon_ast::match_name! { value,
        "arabic" | "order" => Decimal,
        "lowerroman" | "roman-lower" => LowerRoman,
        "upperroman" | "roman-upper" => UpperRoman,
        "loweralpha" | "alpha-lower" => LowerAlpha,
        "upperalpha" | "alpha-upper" => UpperAlpha,
        _ => DefaultStyle,
    }
}

fn docbook_code(tag: &str) -> bool {
    weavon_data::cold::contains_line(weavon_data::cold::XMLF_DOCBOOK_CODE, tag)
}

impl<'a> Read<'a, '_> {
    fn index(&mut self, nodes: &'a [Node], raw_table_widths: &[(usize, f64)]) {
        let mut elem_index = 0usize;
        let mut raw_ids: Vec<(&'a str, usize, &'a Element)> = Vec::new();
        let mut pending = vec![nodes.iter()];
        while let Some(children) = pending.last_mut() {
            match children.next() {
                Some(Node::Element(el)) => {
                    if name(el) == "ref-list" {
                        self.reference_lists += 1;
                    }
                    if let Some(&(_, width)) =
                        raw_table_widths.iter().find(|&&(idx, _)| idx == elem_index)
                    {
                        self.table_widths.push((std::ptr::from_ref(el), width));
                    }
                    if let Some(key) = el.attr_local("id") {
                        raw_ids.push((key, elem_index, el));
                    }
                    elem_index += 1;
                    pending.push(el.children.iter());
                }
                Some(Node::Text(_)) => {}
                None => {
                    pending.pop();
                }
            }
        }
        raw_ids.sort_cold_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(&b.1)));
        raw_ids.dedup_by(|a, b| a.0 == b.0);
        self.ids = raw_ids.into_iter().map(|(k, _, el)| (k, el)).collect();
    }

    pub(crate) fn id_element(&self, key: &str) -> Option<&'a Element> {
        self.ids
            .binary_search_by_key(&key, |&(k, _)| k)
            .ok()
            .map(|i| self.ids[i].1)
    }

    fn check(&mut self, depth: usize) -> Result<()> {
        if depth > self.depth {
            return Err(crate::BoxError::from(limit_error(
                "XML conversion depth",
                self.depth,
            )));
        }
        self.work_left = self
            .work_left
            .checked_sub(1)
            .ok_or_else(|| limit_error("XML conversion work", self.work_limit))?;
        Ok(())
    }
}

fn flush_plain(inlines: &mut Vec<Inline>, blocks: &mut Vec<Block>) {
    trim(inlines);
    if !inlines.is_empty() {
        blocks.push(Block::Plain(std::mem::take(inlines)));
    }
}

fn descendant<'a>(el: &'a Element, tag: &str) -> Option<&'a Element> {
    let mut pending = vec![el.elements()];
    while let Some(children) = pending.last_mut() {
        if let Some(child) = children.next() {
            if name(child) == tag {
                return Some(child);
            }
            pending.push(child.elements());
        } else {
            pending.pop();
        }
    }
    None
}
