use std::cell::Cell;
use std::fmt::{self, Write};
use std::rc::Rc;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

use crate::Result;
use weavon_archive::xml::{QName, XmlElement, XmlNode, escape_xml_text_apos};

pub(super) const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub(super) const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(super) const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
pub(super) const DECL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>"#;
pub(super) const WORD_NAMESPACES: &str = concat!(
    r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" "#,
    r#"xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math" "#,
    r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" "#,
    r#"xmlns:o="urn:schemas-microsoft-com:office:office" "#,
    r#"xmlns:v="urn:schemas-microsoft-com:vml" "#,
    r#"xmlns:w10="urn:schemas-microsoft-com:office:word" "#,
    r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" "#,
    r#"xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" "#,
    r#"xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing""#,
);

pub(super) fn size_error() -> weavon_core::error::BoxError {
    crate::writer::parse_err("DOCX output exceeds the byte limit.").into()
}

#[derive(Clone)]
pub(super) struct Budget(Rc<Cell<Option<usize>>>);

impl Budget {
    pub(super) fn new(limit: usize) -> Self {
        Self(Rc::new(Cell::new(Some(limit))))
    }

    pub(super) fn remaining(&self) -> usize {
        self.0.get().unwrap_or_default()
    }

    pub(super) fn charge(&self, bytes: usize) -> Result<()> {
        self.0
            .set(self.0.get().and_then(|left| left.checked_sub(bytes)));
        self.check()
    }

    pub(super) fn check(&self) -> Result<()> {
        self.0.get().map(|_| ()).ok_or_else(size_error)
    }

    pub(super) fn xml(&self) -> Xml {
        Xml {
            content: String::new(),
            budget: self.clone(),
            lines: false,
        }
    }

    /// Returns a buffer for a sequence of body elements: Pandoc writes each
    /// top-level element of the body on its own line.
    pub(super) fn lines(&self) -> Xml {
        Xml {
            lines: true,
            ..self.xml()
        }
    }
}

pub(super) struct Xml {
    content: String,
    budget: Budget,
    lines: bool,
}

impl Xml {
    pub(super) fn raw(&mut self, value: &str) {
        let _ = self.write_str(value);
    }

    pub(super) fn escaped(&mut self, value: &str) {
        let start = self.content.len();
        escape_xml_text_apos(value, &mut self.content);
        if self.budget.charge(self.content.len() - start).is_err() {
            self.content.truncate_at(start);
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.content.is_empty()
    }

    /// Returns the number of bytes in the buffer.
    pub(super) fn len(&self) -> usize {
        self.content.len()
    }

    /// Closes an element. If the element has no content, closes its start tag.
    pub(super) fn close_element(&mut self, name: &str, content_start: usize) -> Result<()> {
        self.budget.check()?;
        if self.len() == content_start && self.content.ends_with('>') {
            self.budget.charge(2)?;
            self.content.insert_str(content_start - 1, " /");
        } else {
            write!(self, "</{name}>").map_err(|_| size_error())?;
        }
        Ok(())
    }

    /// Removes `suffix` from the end of the buffer, if the buffer ends
    /// with it.
    pub(super) fn truncate_suffix(&mut self, suffix: &str) {
        if self.content.ends_with(suffix) {
            self.content.truncate_at(self.content.len() - suffix.len());
        }
    }

    /// Returns `true` when the buffer ends with `suffix`.
    pub(super) fn ends_with(&self, suffix: &str) -> bool {
        self.content.ends_with(suffix)
    }

    /// Word requires a paragraph at the end of a table cell.
    pub(super) fn needs_paragraph_at_cell_end(&self) -> bool {
        let mut rest = self.content.trim_end();
        while let Some(start) = rest.rfind("<w:bookmark")
            && rest.at(start..).ends_with(" />")
            && rest.at(start..).matches('>').count() == 1
        {
            rest = rest.at(..start).trim_end();
        }
        rest.is_empty() || rest.ends_with("</w:tbl>")
    }

    /// Replaces each `(from, to)` pair in the bytes from `start` to the end,
    /// in order. The budget pays for the extra bytes.
    pub(super) fn replace_from(&mut self, start: usize, pairs: &[(&str, &str)]) -> Result<()> {
        let Some(tail) = self.content.get(start..) else {
            return Ok(());
        };
        let mut tail = tail.to_owned();
        for (from, to) in pairs {
            if tail.contains(from) {
                tail = tail.replace(from, to);
            }
        }
        let extra = (start + tail.len()).saturating_sub(self.content.len());
        self.budget.charge(extra)?;
        self.content.truncate_at(start);
        self.content.push_str(&tail);
        Ok(())
    }

    pub(super) fn into_string(self) -> Result<String> {
        self.budget.check()?;
        Ok(self.content)
    }

    pub(super) fn append(&mut self, other: Xml) {
        if !other.content.is_empty() {
            self.element();
        }
        self.content.push_str(&other.content);
    }

    /// Returns an empty buffer with the line mode of this buffer, for
    /// elements that the caller appends later.
    pub(super) fn fragment(&self) -> Xml {
        Xml {
            lines: self.lines,
            ..self.budget.xml()
        }
    }

    /// Starts a top-level element: in line mode, each element after the
    /// first starts on a new line.
    pub(super) fn element(&mut self) {
        if self.lines && !self.content.is_empty() {
            self.raw("\n");
        }
    }
}

impl Write for Xml {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        self.budget.charge(value.len()).map_err(|_| fmt::Error)?;
        self.content.push_str(value);
        Ok(())
    }
}

pub(super) fn bookmark_end(out: &mut Xml, id: Option<u64>) {
    if let Some(id) = id {
        let _ = write!(out, "<w:bookmarkEnd w:id=\"{id}\" />");
    }
}

/// Ends a bookmark that surrounds whole blocks: a top-level element.
pub(super) fn block_bookmark_end(out: &mut Xml, id: Option<u64>) {
    if id.is_some() {
        out.element();
    }
    bookmark_end(out, id);
}

/// Writes the start tag of `element`: its name, its namespace declarations
/// and its attributes, as Pandoc writes an element of a reference document.
pub(super) fn start_tag(out: &mut Xml, element: &XmlElement) {
    out.raw("<");
    name(out, &element.name);
    for (prefix, uri) in &element.ns_decls {
        out.raw(" xmlns");
        if let Some(prefix) = prefix {
            out.raw(":");
            out.raw(prefix);
        }
        out.raw("=\"");
        out.escaped(uri);
        out.raw("\"");
    }
    for (attribute, value) in &element.attrs {
        out.raw(" ");
        name(out, attribute);
        out.raw("=\"");
        out.escaped(value);
        out.raw("\"");
    }
}

pub(super) fn end_tag(out: &mut Xml, element: &XmlElement) {
    out.raw("</");
    name(out, &element.name);
    out.raw(">");
}

enum Step<'a> {
    Element(&'a XmlElement),
    Text(&'a str),
    Close(&'a XmlElement),
}

impl<'a> From<&'a XmlNode> for Step<'a> {
    fn from(node: &'a XmlNode) -> Self {
        match node {
            XmlNode::Element(element) => Step::Element(element),
            XmlNode::Text(text) => Step::Text(text),
        }
    }
}

/// Writes nodes of a reference document on one line, text included.
pub(super) fn write_nodes<'a>(out: &mut Xml, nodes: impl IntoIterator<Item = &'a XmlNode>) {
    write_steps(out, nodes.into_iter().map(Step::from).collect());
}

/// Writes elements of a reference document on one line.
pub(super) fn write_elements<'a>(
    out: &mut Xml,
    elements: impl IntoIterator<Item = &'a XmlElement>,
) {
    write_steps(out, elements.into_iter().map(Step::Element).collect());
}

fn write_steps(out: &mut Xml, mut stack: Vec<Step<'_>>) {
    stack.reverse();
    while let Some(step) = stack.pop() {
        match step {
            Step::Text(text) => out.escaped(text),
            Step::Element(element) => {
                start_tag(out, element);
                if element.children.is_empty() {
                    out.raw(" />");
                } else {
                    out.raw(">");
                    stack.push(Step::Close(element));
                    stack.extend(element.children.iter().rev().map(Step::from));
                }
            }
            Step::Close(element) => end_tag(out, element),
        }
    }
}

/// Writes `element` with one line for each child element and two spaces of
/// indentation for each level, as Pandoc writes the section properties.
pub(super) fn write_pretty(out: &mut Xml, element: &XmlElement) {
    enum Step<'a> {
        Element(&'a XmlElement, usize),
        Text(&'a str, usize),
        Close(&'a XmlElement, usize),
    }
    let indent = |out: &mut Xml, level: usize| {
        for _ in 0..level {
            out.raw("  ");
        }
    };
    let mut stack = vec![Step::Element(element, 0)];
    while let Some(step) = stack.pop() {
        match step {
            Step::Text(text, level) => {
                for (index, line) in text.split('\n').enumerate() {
                    if index > 0 {
                        out.raw("\n");
                    }
                    indent(out, level);
                    out.escaped(line);
                }
                out.raw("\n");
            }
            Step::Element(element, level) => {
                indent(out, level);
                start_tag(out, element);
                match element.children.as_slice() {
                    [] => out.raw(" />\n"),
                    [XmlNode::Text(text)] => {
                        out.raw(">");
                        out.escaped(text);
                        end_tag(out, element);
                        out.raw("\n");
                    }
                    children => {
                        out.raw(">\n");
                        stack.push(Step::Close(element, level));
                        stack.extend(children.iter().rev().map(|child| match child {
                            XmlNode::Element(child) => Step::Element(child, level + 1),
                            XmlNode::Text(text) => Step::Text(text, level + 1),
                        }));
                    }
                }
            }
            Step::Close(element, level) => {
                indent(out, level);
                end_tag(out, element);
                out.raw("\n");
            }
        }
    }
}

fn name(out: &mut Xml, name: &QName) {
    if let Some(prefix) = &name.prefix {
        out.raw(prefix);
        out.raw(":");
    }
    out.raw(&name.local);
}
