//! Converts XML elements to Pandoc blocks. A [`Dialect`] gives the [`Role`]
//! of each element, and one [`Walker`] converts each dialect.

use std::cell::Cell;

use weavon_archive::xml::{XmlElement, XmlNode};
use weavon_ast::{Attr, Block, Inline, ListAttributes, Target};
use weavon_plugin_sdk::Failure;

use crate::doc::{DocumentWriter, Sink, push_words, table, trim_end};
use crate::xml::attr;

/// The largest number of inlines and blocks of one top-level block.
pub const MAX_NODES: usize = 1 << 17;

const MAX_LEVEL: i64 = 6;

/// What an element is in the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// No output for the element and its content.
    Skip,
    /// The content of the element, in the place of the element.
    Transparent,
    /// A header from the `Title` children of the element, and its other
    /// content one header level deeper.
    Section,
    /// A part of the header of the enclosing `Section`. Two parts have a
    /// space between them.
    Title,
    /// A block that holds text or other blocks. Its text becomes a
    /// paragraph.
    Para,
    /// A header of a fixed level.
    Heading(i64),
    /// A block quotation.
    Quote,
    /// A code block with the text of the element as it is.
    Code,
    /// A horizontal rule.
    Rule,
    /// A list of the `Item` children.
    List {
        /// Numbers or bullets.
        ordered: bool,
    },
    /// One item of a list.
    Item,
    /// One step of a procedure. Steps next to each other make a numbered
    /// list.
    Step,
    /// A definition list of `Term` and `Definition` children.
    Definitions,
    /// The term of a definition list entry.
    Term,
    /// The definition of a definition list entry.
    Definition,
    /// A table of the `Row` descendants.
    Table,
    /// A group of header rows.
    TableHead,
    /// A table row of `Cell` and `HeaderCell` children.
    Row,
    /// A table cell.
    Cell,
    /// A header cell. A first row of header cells is the header row.
    HeaderCell,
    /// Emphasis.
    Emph,
    /// Strong emphasis.
    Strong,
    /// Underlined text.
    Underline,
    /// Struck text.
    Strike,
    /// Superscript.
    Superscript,
    /// Subscript.
    Subscript,
    /// Inline code with the text of the element as it is.
    CodeSpan,
    /// A line break.
    Break,
    /// A link to the value of the attribute with this local name.
    Link(&'static str),
    /// An image from the value of the attribute with this local name.
    Image(&'static str),
    /// A footnote.
    Note,
    /// A span with this class, and the `id` and the other attributes of the
    /// element.
    Span(&'static str),
    /// The inlines of [`Dialect::custom`].
    Custom,
}

/// The roles of the elements of one XML vocabulary.
pub trait Dialect {
    /// The role of `element`.
    fn role(&self, element: &XmlElement) -> Role;

    /// The inlines of an element with the role [`Role::Custom`].
    fn custom(&self, _element: &XmlElement) -> Vec<Inline> {
        Vec::new()
    }

    /// The identifier of the header of a `Section` element.
    fn id<'e>(&self, element: &'e XmlElement) -> Option<&'e str> {
        attr(element, "id")
    }
}

/// The role of an XHTML element with the local name `local`.
pub fn html_role(local: &str) -> Role {
    match local {
        "p" | "div" | "section" | "article" | "main" | "header" | "footer" | "aside" | "nav"
        | "figure" | "address" | "center" => Role::Para,
        "head" | "script" | "style" | "title" | "meta" | "link" | "noscript" | "template"
        | "object" | "iframe" | "caption" | "colgroup" | "col" => Role::Skip,
        "h1" => Role::Heading(1),
        "h2" => Role::Heading(2),
        "h3" => Role::Heading(3),
        "h4" => Role::Heading(4),
        "h5" => Role::Heading(5),
        "h6" => Role::Heading(6),
        "ul" => Role::List { ordered: false },
        "ol" => Role::List { ordered: true },
        "li" => Role::Item,
        "dl" => Role::Definitions,
        "dt" => Role::Term,
        "dd" => Role::Definition,
        "table" => Role::Table,
        "thead" => Role::TableHead,
        "tr" => Role::Row,
        "td" => Role::Cell,
        "th" => Role::HeaderCell,
        "blockquote" => Role::Quote,
        "pre" => Role::Code,
        "hr" => Role::Rule,
        "br" => Role::Break,
        "b" | "strong" => Role::Strong,
        "i" | "em" | "cite" | "dfn" | "var" => Role::Emph,
        "u" | "ins" => Role::Underline,
        "s" | "strike" | "del" => Role::Strike,
        "sup" => Role::Superscript,
        "sub" => Role::Subscript,
        "code" | "tt" | "kbd" | "samp" => Role::CodeSpan,
        "a" => Role::Link("href"),
        "img" => Role::Image("src"),
        _ => Role::Transparent,
    }
}

/// Converts the elements of one dialect.
pub struct Walker<'d, D: Dialect + ?Sized> {
    dialect: &'d D,
    nodes: Cell<usize>,
}

struct Top<'a, 'w> {
    doc: &'a mut DocumentWriter<'w>,
    nodes: &'a Cell<usize>,
}

impl Sink for Top<'_, '_> {
    fn push(&mut self, block: Block) -> Result<(), Failure> {
        self.doc.block(&block)?;
        self.nodes.set(0);
        Ok(())
    }
}

fn tight(mut blocks: Vec<Block>) -> Vec<Block> {
    if let [Block::Para(inlines)] = blocks.as_mut_slice() {
        let inlines = std::mem::take(inlines);
        blocks = vec![Block::Plain(inlines)];
    }
    blocks
}

fn span_attr(element: &XmlElement, class: &str) -> Attr {
    let id = attr(element, "id").unwrap_or_default();
    let attributes = element
        .attrs
        .iter()
        .filter(|(name, _)| name.local != "id")
        .map(|(name, value)| (name.local.as_str().into(), value.as_str().into()))
        .collect();
    Attr::new(id, vec![class.into()], attributes)
}

impl<'d, D: Dialect + ?Sized> Walker<'d, D> {
    /// A walker for `dialect`.
    pub fn new(dialect: &'d D) -> Self {
        Walker {
            dialect,
            nodes: Cell::new(0),
        }
    }

    /// Writes the blocks of `nodes` to `doc`, each top-level block when it
    /// ends. The first header has the level `level`.
    ///
    /// # Errors
    ///
    /// [`Failure::Limit`] when one top-level block has more than
    /// [`MAX_NODES`] inlines and blocks, and [`Failure::Output`] when the
    /// host refuses a write.
    pub fn write(
        &self,
        nodes: &[XmlNode],
        level: i64,
        doc: &mut DocumentWriter<'_>,
    ) -> Result<(), Failure> {
        let mut top = Top {
            doc,
            nodes: &self.nodes,
        };
        self.body(nodes, level, &mut top)
    }

    /// Gives the blocks of `nodes`.
    ///
    /// # Errors
    ///
    /// [`Failure::Limit`] when the blocks have more than [`MAX_NODES`]
    /// inlines and blocks.
    pub fn blocks(&self, nodes: &[XmlNode], level: i64) -> Result<Vec<Block>, Failure> {
        let mut blocks = Vec::new();
        self.body(nodes, level, &mut blocks)?;
        Ok(blocks)
    }

    /// Gives the inlines of `nodes`.
    ///
    /// # Errors
    ///
    /// [`Failure::Limit`] when the inlines have more than [`MAX_NODES`]
    /// inlines and blocks.
    pub fn inlines(&self, nodes: &[XmlNode]) -> Result<Vec<Inline>, Failure> {
        let mut inlines = Vec::new();
        self.push_inlines(nodes, &mut inlines)?;
        trim_end(&mut inlines);
        Ok(inlines)
    }

    fn push_inlines(&self, nodes: &[XmlNode], out: &mut Vec<Inline>) -> Result<(), Failure> {
        for node in nodes {
            match node {
                XmlNode::Text(text) => self.words(out, text)?,
                XmlNode::Element(element) => self.inline_element(element, out)?,
            }
        }
        Ok(())
    }

    fn space(&self, out: &mut Vec<Inline>) -> Result<(), Failure> {
        if matches!(out.last(), None | Some(Inline::Space)) {
            return Ok(());
        }
        self.charge(1)?;
        out.push(Inline::Space);
        Ok(())
    }

    fn wrap(
        &self,
        nodes: &[XmlNode],
        out: &mut Vec<Inline>,
        make: impl FnOnce(Vec<Inline>) -> Inline,
    ) -> Result<(), Failure> {
        let lead = matches!(
            nodes.first(),
            Some(XmlNode::Text(text)) if text.starts_with(|c: char| c.is_ascii_whitespace())
        );
        let mut inner = Vec::new();
        self.push_inlines(nodes, &mut inner)?;
        let trail = matches!(inner.last(), Some(Inline::Space));
        trim_end(&mut inner);
        if lead {
            self.space(out)?;
        }
        self.charge(1)?;
        out.push(make(inner));
        if trail {
            self.space(out)?;
        }
        Ok(())
    }

    fn charge(&self, count: usize) -> Result<(), Failure> {
        let total = self.nodes.get().saturating_add(count);
        if total > MAX_NODES {
            return Err(Failure::Limit);
        }
        self.nodes.set(total);
        Ok(())
    }

    fn words(&self, inlines: &mut Vec<Inline>, text: &str) -> Result<(), Failure> {
        let before = inlines.len();
        push_words(inlines, text);
        self.charge(inlines.len().saturating_sub(before))
    }

    fn emit(&self, out: &mut dyn Sink, block: Block) -> Result<(), Failure> {
        self.charge(1)?;
        out.push(block)
    }

    fn flush(&self, out: &mut dyn Sink, pending: &mut Vec<Inline>) -> Result<(), Failure> {
        trim_end(pending);
        if pending.is_empty() {
            return Ok(());
        }
        self.emit(out, Block::Para(std::mem::take(pending)))
    }

    fn body(&self, nodes: &[XmlNode], level: i64, out: &mut dyn Sink) -> Result<(), Failure> {
        let mut pending = Vec::new();
        self.flow(nodes, level, out, &mut pending)?;
        self.flush(out, &mut pending)
    }

    fn body_blocks(&self, nodes: &[XmlNode], level: i64) -> Result<Vec<Block>, Failure> {
        let mut blocks = Vec::new();
        self.body(nodes, level, &mut blocks)?;
        Ok(blocks)
    }

    fn flow(
        &self,
        nodes: &[XmlNode],
        level: i64,
        out: &mut dyn Sink,
        pending: &mut Vec<Inline>,
    ) -> Result<(), Failure> {
        let mut steps = Vec::new();
        for node in nodes {
            match node {
                XmlNode::Element(element) if self.dialect.role(element) == Role::Step => {
                    self.flush(out, pending)?;
                    steps.push(tight(self.body_blocks(&element.children, level)?));
                }
                XmlNode::Text(text) if !steps.is_empty() && text.trim().is_empty() => {}
                XmlNode::Text(text) => {
                    self.end_list(out, true, &mut steps)?;
                    self.words(pending, text)?;
                }
                XmlNode::Element(element) => {
                    self.end_list(out, true, &mut steps)?;
                    self.element(element, level, out, pending)?;
                }
            }
        }
        self.end_list(out, true, &mut steps)
    }

    fn element(
        &self,
        element: &XmlElement,
        level: i64,
        out: &mut dyn Sink,
        pending: &mut Vec<Inline>,
    ) -> Result<(), Failure> {
        let role = self.dialect.role(element);
        match role {
            Role::Skip | Role::Title => return Ok(()),
            Role::Transparent => return self.flow(&element.children, level, out, pending),
            _ if is_inline(role) => return self.inline_element(element, pending),
            _ => {}
        }
        self.flush(out, pending)?;
        let children = &element.children;
        let block = match role {
            Role::Section => return self.section(element, level, out),
            Role::Para
            | Role::Item
            | Role::Step
            | Role::Term
            | Role::Definition
            | Role::Row
            | Role::Cell
            | Role::HeaderCell
            | Role::TableHead => return self.body(children, level, out),
            Role::Heading(fixed) => Block::header(fixed, Attr::default(), self.inlines(children)?),
            Role::Quote => Block::BlockQuote(self.body_blocks(children, level)?),
            Role::Code => Block::CodeBlock(Box::new((Attr::default(), element.all_text()))),
            Role::Rule => Block::HorizontalRule,
            Role::List { ordered } => return self.list(element, ordered, level, out),
            Role::Definitions => self.definitions(element, level)?,
            Role::Table => self.table(element, level)?,
            _ => return Ok(()),
        };
        self.emit(out, block)
    }

    fn section(&self, element: &XmlElement, level: i64, out: &mut dyn Sink) -> Result<(), Failure> {
        let mut title = Vec::new();
        for child in element.elements() {
            if self.dialect.role(child) == Role::Title {
                let part = self.inlines(&child.children)?;
                if !title.is_empty() && !part.is_empty() {
                    title.push(Inline::Space);
                }
                title.extend(part);
            }
        }
        let inner = if title.is_empty() {
            level
        } else {
            let id = self.dialect.id(element).unwrap_or_default();
            let header = Block::header(level.min(MAX_LEVEL), Attr::new(id, vec![], vec![]), title);
            self.emit(out, header)?;
            level + 1
        };
        self.body(&element.children, inner, out)
    }

    fn list(
        &self,
        element: &XmlElement,
        ordered: bool,
        level: i64,
        out: &mut dyn Sink,
    ) -> Result<(), Failure> {
        let mut items: Vec<Vec<Block>> = Vec::new();
        for child in element.elements() {
            match self.dialect.role(child) {
                Role::Item | Role::Step => {
                    items.push(tight(self.body_blocks(&child.children, level)?));
                }
                Role::Skip => {}
                _ => {
                    self.end_list(out, ordered, &mut items)?;
                    let mut pending = Vec::new();
                    self.element(child, level, out, &mut pending)?;
                    self.flush(out, &mut pending)?;
                }
            }
        }
        self.end_list(out, ordered, &mut items)
    }

    fn end_list(
        &self,
        out: &mut dyn Sink,
        ordered: bool,
        items: &mut Vec<Vec<Block>>,
    ) -> Result<(), Failure> {
        if items.is_empty() {
            return Ok(());
        }
        let items = std::mem::take(items);
        let block = if ordered {
            Block::ordered_list(ListAttributes::default(), items)
        } else {
            Block::BulletList(items)
        };
        self.emit(out, block)
    }

    fn definitions(&self, element: &XmlElement, level: i64) -> Result<Block, Failure> {
        let mut entries: Vec<(Vec<Inline>, Vec<Vec<Block>>)> = Vec::new();
        self.entries(element, level, &mut entries)?;
        Ok(Block::DefinitionList(entries))
    }

    fn entries(
        &self,
        element: &XmlElement,
        level: i64,
        entries: &mut Vec<(Vec<Inline>, Vec<Vec<Block>>)>,
    ) -> Result<(), Failure> {
        for child in element.elements() {
            match self.dialect.role(child) {
                Role::Term => entries.push((self.inlines(&child.children)?, Vec::new())),
                Role::Definition => {
                    let blocks = tight(self.body_blocks(&child.children, level)?);
                    match entries.last_mut() {
                        Some((_, definitions)) => definitions.push(blocks),
                        None => entries.push((Vec::new(), vec![blocks])),
                    }
                }
                Role::Skip => {}
                _ => self.entries(child, level, entries)?,
            }
        }
        Ok(())
    }

    fn table(&self, element: &XmlElement, level: i64) -> Result<Block, Failure> {
        let mut head = Vec::new();
        let mut rows = Vec::new();
        self.rows(element, false, level, &mut head, &mut rows)?;
        if head.is_empty() && rows.len() > 1 && rows.first().is_some_and(|row| row.0) {
            head = rows.remove(0).1;
        }
        Ok(table(
            head,
            rows.into_iter().map(|(_, cells)| cells).collect(),
        ))
    }

    fn rows(
        &self,
        element: &XmlElement,
        in_head: bool,
        level: i64,
        head: &mut Vec<Vec<Block>>,
        rows: &mut Vec<(bool, Vec<Vec<Block>>)>,
    ) -> Result<(), Failure> {
        for child in element.elements() {
            match self.dialect.role(child) {
                Role::Row => {
                    let (all_header, cells) = self.cells(child, level)?;
                    if in_head && head.is_empty() {
                        *head = cells;
                    } else {
                        rows.push((all_header, cells));
                    }
                }
                Role::TableHead if self.has_cells(child) => *head = self.cells(child, level)?.1,
                Role::TableHead => self.rows(child, true, level, head, rows)?,
                Role::Transparent | Role::Table => self.rows(child, in_head, level, head, rows)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn has_cells(&self, element: &XmlElement) -> bool {
        element
            .elements()
            .any(|child| matches!(self.dialect.role(child), Role::Cell | Role::HeaderCell))
    }

    fn cells(&self, row: &XmlElement, level: i64) -> Result<(bool, Vec<Vec<Block>>), Failure> {
        let mut all_header = true;
        let mut cells = Vec::new();
        for child in row.elements() {
            let role = self.dialect.role(child);
            if matches!(role, Role::Cell | Role::HeaderCell) {
                all_header &= role == Role::HeaderCell;
                self.charge(1)?;
                cells.push(tight(self.body_blocks(&child.children, level)?));
            }
        }
        Ok((all_header && !cells.is_empty(), cells))
    }

    fn inline_element(&self, element: &XmlElement, out: &mut Vec<Inline>) -> Result<(), Failure> {
        let role = self.dialect.role(element);
        let children = &element.children;
        let inline = match role {
            Role::Skip => return Ok(()),
            Role::Custom => {
                let custom = self.dialect.custom(element);
                self.charge(custom.len())?;
                out.extend(custom);
                return Ok(());
            }
            Role::Emph => return self.wrap(children, out, Inline::Emph),
            Role::Strong => return self.wrap(children, out, Inline::Strong),
            Role::Underline => return self.wrap(children, out, Inline::Underline),
            Role::Strike => return self.wrap(children, out, Inline::Strikeout),
            Role::Superscript => return self.wrap(children, out, Inline::Superscript),
            Role::Subscript => return self.wrap(children, out, Inline::Subscript),
            Role::Span(class) => {
                let attr = span_attr(element, class);
                return self.wrap(children, out, |inner| Inline::span(attr, inner));
            }
            Role::Link(name) => {
                let Some(url) = attr(element, name) else {
                    return self.push_inlines(children, out);
                };
                return self.wrap(children, out, |inner| {
                    let text = if inner.is_empty() {
                        vec![Inline::Str(url.into())]
                    } else {
                        inner
                    };
                    Inline::link(Attr::default(), text, Target::new(url, ""))
                });
            }
            Role::CodeSpan => Inline::code(Attr::default(), element.all_text()),
            Role::Break => Inline::LineBreak,
            Role::Image(name) => {
                let Some(source) = attr(element, name) else {
                    return Ok(());
                };
                let alt = self.inlines(children)?;
                Inline::image(Attr::default(), alt, Target::new(source, ""))
            }
            Role::Note => Inline::Note(self.body_blocks(children, 1)?),
            Role::Transparent => return self.push_inlines(children, out),
            _ => {
                self.space(out)?;
                self.push_inlines(children, out)?;
                return self.space(out);
            }
        };
        self.charge(1)?;
        out.push(inline);
        Ok(())
    }
}

fn is_inline(role: Role) -> bool {
    matches!(
        role,
        Role::Emph
            | Role::Strong
            | Role::Underline
            | Role::Strike
            | Role::Superscript
            | Role::Subscript
            | Role::CodeSpan
            | Role::Break
            | Role::Link(_)
            | Role::Image(_)
            | Role::Note
            | Role::Span(_)
            | Role::Custom
    )
}

#[cfg(test)]
mod tests;
