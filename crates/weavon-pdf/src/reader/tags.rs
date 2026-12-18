//! Tagged PDF: the structure tree (`/StructTreeRoot`) and its conversion
//! to blocks.
//!
//! The reader walks the structure elements with a depth limit and a set
//! of visited objects, so a cycle stops the walk. `/RoleMap` maps custom
//! structure types to standard types. Each marked-content reference
//! takes the text runs with that page and `/MCID`. Artifact runs never
//! have a reference, so headers, footers and page numbers stay out.
//!
//! Each alternate text and each link target takes its size from the text
//! budget of the document. Many elements can refer to one large string,
//! and each reference counts.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::{BoxError, PdfResult as Result};
use weavon_ast::{
    Attr, Block, Caption, Cell, ColSpec, Inline, ListAttributes, ListNumberDelim, ListNumberStyle,
    Row, Table, TableBody, TableFoot, TableHead, Target,
};

use super::budget::Budget;
use super::content::{PageContent, TextRun};
use super::document::Document;
use super::parser::{Dict, Object};
use super::text::{self, Ignore, Separator, assemble, clean, separator, words};

mod anchors;
mod builder;
mod node_text;

use anchors::{collect_heading_anchors, collect_internal_targets, collect_note_anchors};
pub(crate) use builder::build;
use builder::{Piece, Wrap, heading_level, image};
use node_text::{code_text, collect_runs, is_definition_term, render, strip_marker};
pub(crate) use node_text::{ordered_attributes, tighten};

/// The largest number of structure nodes.
const MAX_NODES: usize = 500_000;

/// One structure element.
#[derive(Debug)]
pub(crate) struct Elem {
    /// The standard structure type, after `/RoleMap`. A type that does not
    /// map to a standard type is `Span`.
    tag: &'static str,
    alt: Option<String>,
    col_span: i64,
    row_span: i64,
    /// Explicit PDF/UA `/O /Layout /WritingMode` direction (`Some(true)` for
    /// `/RlTb`, `Some(false)` for `/LrTb`).
    writing_mode_rtl: Option<bool>,
    kids: Vec<Node>,
}

/// A link annotation target extracted from `/A` or `/Dest`.
#[derive(Debug, Clone)]
pub(crate) enum AnnotTarget {
    /// External URI (`/A << /S /URI /URI (...) >>`).
    Uri(String),
    /// Named internal destination (`/Dest (name)` or `/A << /S /GoTo /D (name) >>`).
    Named(String),
    /// Explicit page/coordinate destination (`[page_ref /XYZ x y null]`, etc.).
    Explicit { page: usize, y: Option<f64> },
}

/// One node of the structure tree.
#[derive(Debug)]
pub(crate) enum Node {
    Elem(Elem),
    /// A marked-content sequence: the page index and the identifier.
    Content {
        page: usize,
        mcid: i64,
    },
    /// An annotation, with the URI or internal destination of a link annotation.
    Annot(Option<AnnotTarget>),
}

struct WalkError(Box<WalkErrorKind>);

enum WalkErrorKind {
    Hard(BoxError),
    Invalid(String),
}

impl WalkError {
    #[cold]
    #[inline(never)]
    fn invalid(message: String) -> Self {
        Self(Box::new(WalkErrorKind::Invalid(message)))
    }
}

impl From<BoxError> for WalkError {
    #[cold]
    #[inline(never)]
    fn from(error: BoxError) -> Self {
        Self(Box::new(WalkErrorKind::Hard(error)))
    }
}

type Walk<T> = std::result::Result<T, WalkError>;

struct Walker<'d, 'a> {
    document: &'d mut Document<'a>,
    page_ids: &'d HashMap<u32, usize>,
    budget: &'d mut Budget,
    role_map: Rc<Dict>,
    visited: HashSet<u32>,
    nodes: usize,
    max_depth: usize,
    dropped_text: usize,
}

/// A structure tree.
pub(crate) struct Tree {
    pub(crate) nodes: Vec<Node>,
    /// Named destinations from Catalog `/Names /Dests` and `/Dests`:
    /// `(name, page_index, optional_top_y)`.
    pub(crate) named_dests: Vec<(String, usize, Option<f64>)>,
    /// The number of alternate texts and link targets that the reader
    /// dropped because the text budget was used up.
    pub(crate) dropped_text: usize,
}

impl Tree {
    /// Collects explicit `/O /Layout /WritingMode` directions inherited by each
    /// marked-content `(page, mcid)` leaf in the structure tree.
    pub(crate) fn mcid_directions(&self) -> HashMap<(usize, i64), bool> {
        let mut out = HashMap::new();
        let mut stack: Vec<(&[Node], Option<bool>)> = vec![(&self.nodes, None)];
        while let Some((nodes, inherited)) = stack.pop() {
            for node in nodes {
                match node {
                    Node::Elem(elem) => {
                        let dir = elem.writing_mode_rtl.or(inherited);
                        if !elem.kids.is_empty() {
                            stack.push((&elem.kids, dir));
                        }
                    }
                    Node::Content { page, mcid } => {
                        if let Some(rtl) = inherited {
                            out.entry((*page, *mcid)).or_insert(rtl);
                        }
                    }
                    Node::Annot(_) => {}
                }
            }
        }
        out
    }
}

/// Reads the structure tree. Returns `None` when the file has no tree,
/// and an inner error when the tree has a cycle or is too large.
pub(crate) fn read_tree(
    document: &mut Document<'_>,
    catalog: &Dict,
    page_ids: &HashMap<u32, usize>,
    budget: &mut Budget,
) -> Result<Option<std::result::Result<Tree, String>>> {
    let root = document.lookup_dict(catalog, "StructTreeRoot")?;
    if root.is_empty() {
        return Ok(None);
    }
    let role_map = document.lookup_dict(&root, "RoleMap")?;
    let max_depth = document.max_depth();
    let mut walker = Walker {
        document,
        page_ids,
        budget,
        role_map,
        visited: HashSet::new(),
        nodes: 0,
        max_depth,
        dropped_text: 0,
    };
    let named_dests = walker.read_named_dests(catalog)?;
    let result = match root.get("K") {
        Some(kids) => walker.kids(kids, None, 0),
        None => Ok(Vec::new()),
    };
    let dropped_text = walker.dropped_text;
    match result {
        Ok(nodes) => Ok(Some(Ok(Tree {
            nodes,
            named_dests,
            dropped_text,
        }))),
        Err(WalkError(err)) => match *err {
            WalkErrorKind::Invalid(message) => Ok(Some(Err(message))),
            WalkErrorKind::Hard(error) => Err(error),
        },
    }
}

impl Walker<'_, '_> {
    /// Returns the text of a string object. The string takes its size from
    /// the text budget before the reader decodes it.
    fn text(&mut self, object: &Object) -> Option<String> {
        let bytes = object.as_bytes()?;
        let source = self.document.source_bytes();
        if !self.budget.take_text(bytes.len(), source) {
            self.dropped_text += 1;
            return None;
        }
        let text = text::text_string(bytes);
        // The UTF-8 text can be longer than the bytes.
        let extra = text.len().saturating_sub(bytes.len());
        if !self.budget.take_text(extra, source) {
            self.dropped_text += 1;
            return None;
        }
        Some(text)
    }

    fn visit(&mut self, object: &Object) -> Walk<Object> {
        if let Some(id) = object.ref_id()
            && !self.visited.insert(id)
        {
            return Err(WalkError::invalid("the structure tree has a cycle".into()));
        }
        Ok(self.document.resolve(object)?)
    }

    fn kids(&mut self, kids: &Object, page: Option<usize>, depth: usize) -> Walk<Vec<Node>> {
        let kids = self.visit(kids)?;
        let mut out = Vec::new();
        match &kids {
            Object::Array(items) => {
                for item in items.iter() {
                    if let Some(node) = self.node(item, page, depth)? {
                        out.push(node);
                    }
                }
            }
            other => {
                if let Some(node) = self.node(other, page, depth)? {
                    out.push(node);
                }
            }
        }
        Ok(out)
    }

    fn page_of(&self, dict: &Dict) -> Option<usize> {
        dict.get("Pg")
            .and_then(Object::ref_id)
            .and_then(|id| self.page_ids.get(&id))
            .copied()
    }

    fn node(&mut self, object: &Object, page: Option<usize>, depth: usize) -> Walk<Option<Node>> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(WalkError::invalid(weavon_ast::join_text!(
                "the structure tree has more than ",
                MAX_NODES,
                " nodes"
            )));
        }
        if self.nodes.is_multiple_of(1024) {
            self.document.check_deadline()?;
        }
        if depth > self.max_depth {
            return Err(WalkError::invalid(weavon_ast::join_text!(
                "the structure tree is deeper than ",
                self.max_depth,
                " levels"
            )));
        }
        let object = self.visit(object)?;
        let dict = match &object {
            Object::Int(mcid) => return Ok(page.map(|page| Node::Content { page, mcid: *mcid })),
            Object::Dict(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => return Ok(None),
        };
        let page = self.page_of(dict).or(page);
        match dict.get("Type").and_then(Object::as_name) {
            Some("MCR") => {
                let mcid = dict.get("MCID").and_then(Object::as_i64);
                return Ok(match (page, mcid) {
                    (Some(page), Some(mcid)) => Some(Node::Content { page, mcid }),
                    _ => None,
                });
            }
            Some("OBJR") => {
                let annotation = self.document.lookup_dict(dict, "Obj")?;
                let target = self.annot_target(&annotation)?;
                return Ok(Some(Node::Annot(target)));
            }
            _ => {}
        }
        let tag = self.standard(dict.get("S").and_then(Object::as_name).unwrap_or("Span"));
        let alt = match self.document.lookup(dict, "Alt")? {
            alt @ Object::Str(_) => self.text(&alt),
            _ => {
                let actual = self.document.lookup(dict, "ActualText")?;
                self.text(&actual)
            }
        };
        let (col_span, row_span, writing_mode_rtl) = self.spans_and_dir(dict)?;
        let kids = match dict.get("K") {
            Some(kids) => self.kids(kids, page, depth + 1)?,
            None => Vec::new(),
        };
        Ok(Some(Node::Elem(Elem {
            tag,
            alt,
            col_span,
            row_span,
            writing_mode_rtl,
            kids,
        })))
    }

    fn spans_and_dir(&mut self, dict: &Dict) -> Walk<(i64, i64, Option<bool>)> {
        let attributes = self.document.lookup(dict, "A")?;
        let mut dicts = Vec::new();
        match attributes {
            Object::Dict(dict) => dicts.push(dict),
            Object::Array(items) => {
                for item in items.iter().take(16) {
                    if let Object::Dict(dict) = self.document.resolve(item)? {
                        dicts.push(dict);
                    }
                }
            }
            _ => {}
        }
        let get = |key: &str| {
            dicts
                .iter()
                .find_map(|dict| dict.get(key).and_then(Object::as_i64))
                .unwrap_or(1)
                .clamp(1, 1000)
        };
        let writing_mode_rtl =
            dicts.iter().find_map(
                |dict| match dict.get("WritingMode").and_then(Object::as_name) {
                    Some("RlTb") => Some(true),
                    Some("LrTb") => Some(false),
                    _ => None,
                },
            );
        Ok((get("ColSpan"), get("RowSpan"), writing_mode_rtl))
    }

    /// Follows `/RoleMap` to a standard structure type. The result is an
    /// entry of `STANDARD_TAGS`, so no element allocates its type name.
    fn standard(&self, tag: &str) -> &'static str {
        let mut current = tag;
        for _ in 0..16 {
            if let Some(standard) = crate::cold_tables::text(crate::cold_tables::STANDARD_TAGS)
                .split(' ')
                .find(|&name| name == current)
            {
                return standard;
            }
            match self.role_map.get(current).and_then(Object::as_name) {
                Some(next) if next != current => current = next,
                _ => break,
            }
        }
        "Span"
    }

    fn annot_target(&mut self, annotation: &Dict) -> Result<Option<AnnotTarget>> {
        let action = self.document.lookup_dict(annotation, "A")?;
        if !action.is_empty() {
            let subtype = action.get("S").and_then(Object::as_name);
            if subtype == Some("URI") || action.contains_key("URI") {
                let uri = self.document.lookup(&action, "URI")?;
                return Ok(self.text(&uri).map(AnnotTarget::Uri));
            }
            if subtype == Some("GoTo") {
                let dest = self.document.lookup(&action, "D")?;
                return self.parse_dest(&dest);
            }
        }
        if annotation.contains_key("Dest") {
            let dest = self.document.lookup(annotation, "Dest")?;
            return self.parse_dest(&dest);
        }
        Ok(None)
    }

    fn parse_dest(&mut self, obj: &Object) -> Result<Option<AnnotTarget>> {
        let resolved = self.document.resolve(obj)?;
        let resolved = match &resolved {
            Object::Dict(dict) => self.document.lookup(dict, "D")?,
            _ => resolved,
        };
        match &resolved {
            Object::Str(_) => Ok(self.text(&resolved).map(AnnotTarget::Named)),
            Object::Name(name) if !name.is_empty() => {
                Ok(Some(AnnotTarget::Named(name.to_string())))
            }
            Object::Array(items) => Ok(self
                .parse_explicit_dest_array(items)
                .map(|(page, y)| AnnotTarget::Explicit { page, y })),
            _ => Ok(None),
        }
    }

    fn parse_explicit_dest_array(&self, items: &[Object]) -> Option<(usize, Option<f64>)> {
        let page_ref = items.first()?.ref_id()?;
        let page = *self.page_ids.get(&page_ref)?;
        let fit_kind = items.get(1).and_then(Object::as_name);
        let y = match fit_kind {
            Some("XYZ") => items.get(3).and_then(Object::as_f64),
            Some("FitH" | "FitBH") => items.get(2).and_then(Object::as_f64),
            Some("FitR") => items.get(5).and_then(Object::as_f64),
            _ => None,
        };
        Some((page, y))
    }

    fn read_named_dests(&mut self, catalog: &Dict) -> Result<Vec<(String, usize, Option<f64>)>> {
        const MAX_DESTS: usize = 8192;
        let mut out = Vec::new();
        // 1. PDF 1.2+ `/Names` -> `/Dests` name tree.
        let names = self.document.lookup_dict(catalog, "Names")?;
        if !names.is_empty() {
            let dests_root = self.document.lookup_dict(&names, "Dests")?;
            if !dests_root.is_empty() {
                let mut visited = HashSet::new();
                self.walk_dest_name_tree(&dests_root, &mut visited, 0, MAX_DESTS, &mut out)?;
            }
        }
        // 2. PDF 1.1 legacy `/Dests` dictionary on Catalog.
        let legacy = self.document.lookup_dict(catalog, "Dests")?;
        for (name, value) in legacy.iter() {
            if out.len() >= MAX_DESTS {
                break;
            }
            if let Some(AnnotTarget::Explicit { page, y }) = self.parse_dest(value)? {
                out.push((name.clone(), page, y));
            }
        }
        Ok(out)
    }

    fn walk_dest_name_tree(
        &mut self,
        node: &Dict,
        visited: &mut HashSet<u32>,
        depth: usize,
        limit: usize,
        out: &mut Vec<(String, usize, Option<f64>)>,
    ) -> Result<()> {
        if depth > self.max_depth || out.len() >= limit {
            return Ok(());
        }
        if let Object::Array(pairs) = self.document.lookup(node, "Names")? {
            for pair in pairs.as_chunks::<2>().0 {
                if out.len() >= limit {
                    break;
                }
                let Some(key) = self.text(&pair[0]) else {
                    continue;
                };
                if key.is_empty() {
                    continue;
                }
                if let Some(AnnotTarget::Explicit { page, y }) = self.parse_dest(&pair[1])? {
                    out.push((key, page, y));
                }
            }
        }
        if let Object::Array(kids) = self.document.lookup(node, "Kids")? {
            for kid in kids.iter() {
                if out.len() >= limit {
                    break;
                }
                if let Some(id) = kid.ref_id()
                    && !visited.insert(id)
                {
                    continue;
                }
                if let Object::Dict(child) = self.document.resolve(kid)? {
                    self.walk_dest_name_tree(&child, visited, depth + 1, limit, out)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_labels_give_list_attributes() {
        let attributes = ordered_attributes(&["1.", "2.", "3."]).unwrap();
        assert_eq!(attributes.start, 1);
        assert_eq!(attributes.style, ListNumberStyle::Decimal);
        assert_eq!(attributes.delim, ListNumberDelim::Period);
        let alpha = ordered_attributes(&["b)", "c)"]).unwrap();
        assert_eq!(alpha.style, ListNumberStyle::LowerAlpha);
        assert_eq!(alpha.start, 2);
        assert_eq!(
            ordered_attributes(&["i.", "ii.", "iii."]).unwrap().style,
            ListNumberStyle::LowerRoman
        );
        assert!(ordered_attributes(&["\u{2022}", "\u{2022}"]).is_none());
    }
}
