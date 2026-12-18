//! Common raw HTML as native document nodes.
//!
//! In native mode the embedded engine changes the raw HTML of the document
//! to native nodes before font discovery, table measurement and pagination.
//! The step reads each list of sibling blocks or inlines as one sequence of
//! HTML tokens and native nodes, so an element can hold the Markdown that
//! the reader parsed between its tags. The elements are `<div>`, `<p>`,
//! `<figure>` with `<figcaption>`, `<table>` with its row groups, rows and
//! cells, `<a href>`, `<img>` and `<br>`. The inline style tags of
//! [`super::inline_html`] stay raw inlines, which the layout styles as
//! before. Another tag stays raw and gives `W_PDF_RAW_HTML_IGNORED`. A
//! document without converted HTML stays borrowed.
//!
//! The step keeps the paths of the caller's tree: [`HtmlTables`] maps each
//! path of the prepared tree back to the original node, and each
//! [`HtmlEffect`] names the original raw node.

use weavon_core::shared::IntoText;
mod blocks;
mod inlines;
mod origins;
mod parse;
mod table;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use weavon_ast::source::{NodeRef, resolve};
use weavon_ast::walk::{Visitor, query};
use weavon_ast::{Attr, Block, Cell, Inline, Pandoc, Text};
use weavon_core::{Context, NodePath};
use weavon_tagsoup::{Token, TokenKind, tokenize};

use super::inline_html;
use crate::{PdfResult, pdf_err};

use origins::Origins;
use parse::Part;
use parse::Tok;

/// How the engine shows one raw HTML node in native mode.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HtmlCoverage {
    /// The PDF shows each element and each text of the node.
    Complete,
    /// The PDF shows a part of the node. The writer warns about the rest.
    Partial,
    /// A link of the node keeps its text, but the PDF has no action for
    /// its destination, for example `javascript:`.
    LostDestination,
    /// The PDF does not show the node.
    Unsupported,
}

/// The result for one raw HTML node of the caller's tree.
pub(super) struct HtmlEffect {
    pub(super) path: NodePath,
    pub(super) coverage: HtmlCoverage,
    /// The image sources of the node, or for
    /// [`HtmlCoverage::LostDestination`] the lost destination.
    pub(super) urls: Vec<String>,
}

/// The table cell role of an HTML `<th>` or `<td>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CellRole {
    Data,
    ColumnHeader,
    RowHeader,
}

/// The side tables of a prepared document for the layout.
#[derive(Default)]
pub(super) struct HtmlTables {
    origins: Origins,
    roles: HashMap<usize, CellRole>,
    decorative: HashSet<usize>,
}

impl HtmlTables {
    /// Returns the path in the caller's tree of a node of the prepared tree.
    pub(super) fn original_path(&self, path: &NodePath) -> NodePath {
        self.origins.original(path)
    }

    /// Returns the role of a cell that an HTML `<th>` or `<td>` made.
    pub(super) fn cell_role(&self, cell: &Cell) -> Option<CellRole> {
        self.roles.get(&std::ptr::from_ref(cell).addr()).copied()
    }

    /// Returns `true` for an HTML image with an empty `alt`, which is
    /// decoration. `attr` is the attribute set of the image node.
    pub(super) fn is_decorative(&self, attr: &Attr) -> bool {
        self.decorative.contains(&std::ptr::from_ref(attr).addr())
    }
}

/// A document after the HTML step.
pub(super) struct Prepared<'d> {
    pub(super) doc: Cow<'d, Pandoc>,
    pub(super) tables: HtmlTables,
    pub(super) effects: Vec<HtmlEffect>,
}

impl<'d> Prepared<'d> {
    /// Returns the document as it is, for compat mode.
    pub(super) fn unchanged(doc: &'d Pandoc) -> Self {
        Prepared {
            doc: Cow::Borrowed(doc),
            tables: HtmlTables::default(),
            effects: Vec::new(),
        }
    }
}

/// Changes the common raw HTML of `doc` to native nodes.
///
/// The step reads no file and opens no URL. It stops with an error when
/// the raw HTML is larger than `max_input_size` in total, nests deeper than
/// `max_nesting_depth`, makes more than `max_table_cells` cells, or when the
/// deadline passes.
pub(super) fn prepare<'d>(doc: &'d Pandoc, context: &Context) -> PdfResult<Prepared<'d>> {
    if !has_raw_html(doc) {
        return Ok(Prepared::unchanged(doc));
    }
    let mut owned = doc.clone();
    let mut converter = Converter::new(context);
    converter.block_list(&mut owned.blocks, &Place::root(), 0, 0)?;
    let Converter {
        changed,
        origins,
        roles,
        decorative,
        effects,
        ..
    } = converter;
    if !changed {
        return Ok(Prepared {
            effects,
            ..Prepared::unchanged(doc)
        });
    }
    let tables = HtmlTables {
        origins,
        roles: table::cell_addresses(&owned.blocks, roles),
        decorative: decorative
            .iter()
            .filter_map(|path| match resolve(&owned.blocks, path) {
                Some(NodeRef::Inline(Inline::Image(image))) => {
                    Some(std::ptr::from_ref(&image.0).addr())
                }
                _ => None,
            })
            .collect(),
    };
    Ok(Prepared {
        doc: Cow::Owned(owned),
        tables,
        effects,
    })
}

/// Calls `visit` with the path, the coverage and the URLs of each raw HTML
/// node of `doc` in the embedded engine. The URLs are the image sources of
/// the node, or for [`HtmlCoverage::LostDestination`] the destinations
/// without an action. Compat mode converts no raw HTML, so it calls `visit`
/// for no node.
///
/// # Errors
///
/// Returns the error of the engine when the raw HTML is over a limit of
/// `context` or the deadline passes.
pub fn visit_embedded_html(
    doc: &Pandoc,
    context: &Context,
    visit: &mut dyn FnMut(&NodePath, HtmlCoverage, &[String]),
) -> weavon_core::Result<()> {
    if !context.compat_mode().is_native() {
        return Ok(());
    }
    let prepared = prepare(doc, context).map_err(|error| *error.0)?;
    for effect in &prepared.effects {
        visit(&effect.path, effect.coverage, &effect.urls);
    }
    Ok(())
}

fn has_raw_html(doc: &Pandoc) -> bool {
    struct Finder(bool);
    impl Visitor for Finder {
        fn inline(&mut self, inline: &Inline) {
            self.0 |= matches!(inline, Inline::RawInline(raw) if inline_html::is_html(&raw.0.0));
        }
        fn block(&mut self, block: &Block) {
            self.0 |= matches!(block, Block::RawBlock(raw) if inline_html::is_html(&raw.0.0));
        }
    }
    let mut finder = Finder(false);
    query(doc, &mut finder);
    finder.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TagClass {
    Element(Element),
    /// A style tag that the layout reads from a raw inline.
    Style,
    /// An element whose content the PDF never shows, such as `<script>`.
    Inert,
    /// `<style>`: the style sheet of the document reads it.
    Sheet,
    Other,
}

/// An element that the step makes native nodes of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Element {
    Div,
    P,
    Figure,
    FigCaption,
    Table,
    Caption,
    ColGroup,
    Col,
    THead,
    TBody,
    TFoot,
    Tr,
    Th,
    Td,
    A,
    Img,
    Br,
}

impl Element {
    fn is_void(self) -> bool {
        matches!(self, Element::Img | Element::Br | Element::Col)
    }

    /// Returns `true` for an element that a later peer or the end of its
    /// parent closes when its close tag is missing.
    fn closes_implicitly(self) -> bool {
        matches!(
            self,
            Element::P
                | Element::FigCaption
                | Element::Caption
                | Element::ColGroup
                | Element::THead
                | Element::TBody
                | Element::TFoot
                | Element::Tr
                | Element::Th
                | Element::Td
        )
    }

    /// Returns `true` for an element that makes inline nodes.
    fn is_inline(self) -> bool {
        matches!(self, Element::A | Element::Img | Element::Br)
    }
}

fn classify(name: &str) -> TagClass {
    let element = match name {
        "div" => Element::Div,
        "p" => Element::P,
        "figure" => Element::Figure,
        "figcaption" => Element::FigCaption,
        "table" => Element::Table,
        "caption" => Element::Caption,
        "colgroup" => Element::ColGroup,
        "col" => Element::Col,
        "thead" => Element::THead,
        "tbody" => Element::TBody,
        "tfoot" => Element::TFoot,
        "tr" => Element::Tr,
        "th" => Element::Th,
        "td" => Element::Td,
        "a" => Element::A,
        "img" => Element::Img,
        "br" => Element::Br,
        "style" => return TagClass::Sheet,
        _ if inline_html::is_inert(name) => return TagClass::Inert,
        _ if inline_html::is_style_tag(name) => return TagClass::Style,
        _ => return TagClass::Other,
    };
    TagClass::Element(element)
}

/// The tag name of a token in ASCII lowercase, or `None` for text and comments.
fn tag_name(token: &Token) -> Option<String> {
    match &token.kind {
        TokenKind::Open(name, _) | TokenKind::Close(name) => {
            Some(name.to_ascii_lowercase().to_string())
        }
        _ => None,
    }
}

/// The value of an attribute of an open tag. Names compare in ASCII
/// lowercase; the tokenizer decoded the entities of the value.
fn attribute<'t>(token: &'t Token, name: &str) -> Option<&'t str> {
    match &token.kind {
        TokenKind::Open(_, attrs) => attrs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str()),
        _ => None,
    }
}

/// Returns the identifier, the classes and the attributes `keys` of an open tag.
fn attr_of(token: &Token, keys: &[&str]) -> Attr {
    let mut attr = Attr::default();
    if let Some(id) = attribute(token, "id") {
        attr.id = id.trim().into_text();
    }
    if let Some(class) = attribute(token, "class") {
        attr.classes = class.split_ascii_whitespace().map(Text::from).collect();
    }
    for key in keys {
        if let Some(value) = attribute(token, key) {
            attr.attributes
                .push(((*key).into_text(), value.into_text()));
        }
    }
    attr
}

#[derive(Clone)]
struct Place {
    original: NodePath,
    prepared: NodePath,
}

impl Place {
    fn root() -> Self {
        Place {
            original: NodePath::root(),
            prepared: NodePath::root(),
        }
    }

    fn child(&self, index: u32) -> Place {
        Place {
            original: self.original.child(index),
            prepared: self.prepared.child(index),
        }
    }
}

/// What the step did with the tokens of one raw node.
#[derive(Default)]
struct Outcome {
    shown: bool,
    lost: bool,
    images: Vec<String>,
    destinations: Vec<String>,
}

/// One raw HTML node of a sequence that the step converts.
struct Raw {
    format: Text,
    text: Text,
    tokens: Vec<Token>,
    /// The tokens of the node that the parse put in an element or a text run.
    used: usize,
    outcome: Outcome,
}

enum Source {
    Block(Block),
    Inline(Inline),
}

/// A list of siblings with raw HTML, as the input of the parse.
struct Sequence {
    sources: Vec<Option<Source>>,
    raws: Vec<Option<Raw>>,
    /// The original path of the parent and the index of the first node.
    parent: NodePath,
    offset: u32,
}

impl Sequence {
    fn original(&self, index: u32) -> NodePath {
        self.parent.child(self.offset.saturating_add(index))
    }

    fn token(&self, tok: Tok) -> Option<&Token> {
        self.raws
            .get(tok.item as usize)?
            .as_ref()?
            .tokens
            .get(tok.index as usize)
    }

    /// Returns `true` when the parse used a token of the raw node `item`.
    fn is_used(&self, item: u32) -> bool {
        self.raws
            .get(item as usize)
            .and_then(Option::as_ref)
            .is_some_and(|raw| raw.used > 0)
    }

    fn outcome(&mut self, item: u32) -> Option<&mut Outcome> {
        Some(&mut self.raws.get_mut(item as usize)?.as_mut()?.outcome)
    }

    /// Records that the PDF shows (`true`) or skips (`false`) a token.
    fn mark(&mut self, tok: Tok, shown: bool) {
        if let Some(outcome) = self.outcome(tok.item) {
            outcome.shown |= shown;
            outcome.lost |= !shown;
        }
    }

    /// Returns a raw inline of the source text of a markup token.
    fn raw_inline(&self, tok: Tok) -> Option<Inline> {
        let raw = self.raws.get(tok.item as usize)?.as_ref()?;
        let token = raw.tokens.get(tok.index as usize)?;
        let text = raw.text.get(token.bytes.clone())?;
        Some(Inline::raw_inline(
            weavon_ast::Format(raw.format.clone()),
            text.into_text(),
        ))
    }
}

struct Scan {
    tokens: Vec<Token>,
    /// The node holds an element that the step converts.
    convert: bool,
    /// The result when the step leaves the node as it is.
    kept: HtmlCoverage,
}

struct Converter<'c> {
    context: &'c Context,
    max_depth: usize,
    raw_budget: u64,
    cells: usize,
    changed: bool,
    origins: Origins,
    /// The prepared path of each HTML table and the role of each of its
    /// cells, in the order of the cell paths.
    roles: Vec<(NodePath, Vec<CellRole>)>,
    decorative: Vec<NodePath>,
    effects: Vec<HtmlEffect>,
}

impl<'c> Converter<'c> {
    fn new(context: &'c Context) -> Self {
        Converter {
            context,
            max_depth: context.limits.max_nesting_depth,
            raw_budget: context.limits.max_input_size,
            cells: 0,
            changed: false,
            origins: Origins::default(),
            roles: Vec::new(),
            decorative: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn add_cells(&mut self, count: usize) -> PdfResult<()> {
        self.cells = self.cells.saturating_add(count);
        if self.cells > self.context.limits.max_table_cells {
            return Err(pdf_err(weavon_ast::join_text!(
                "The raw HTML tables have more than ",
                self.context.limits.max_table_cells,
                " cells."
            )));
        }
        Ok(())
    }

    /// Tokenizes a raw HTML node and decides whether the step converts it.
    fn scan(&mut self, text: &str, block: bool) -> PdfResult<Scan> {
        let size = u64::try_from(text.len()).unwrap_or(u64::MAX);
        self.raw_budget = self.raw_budget.checked_sub(size).ok_or_else(|| {
            pdf_err(weavon_ast::join_text!(
                "The raw HTML of the document is larger than ",
                self.context.limits.max_input_size,
                " bytes."
            ))
        })?;
        let tokens = tokenize(text);
        let mut has_text = false;
        let mut elements = false;
        let mut styles = false;
        let mut others = false;
        let mut inert: Option<String> = None;
        for token in &tokens {
            let name = tag_name(token);
            if let Some(skipped) = &inert {
                if matches!(token.kind, TokenKind::Close(_)) && name.as_ref() == Some(skipped) {
                    inert = None;
                }
                continue;
            }
            match &token.kind {
                TokenKind::Text(_) => has_text |= !is_blank_token(token),
                TokenKind::Comment(_) => {}
                TokenKind::Open(..) | TokenKind::Close(_) => {
                    let name = name.unwrap_or_default();
                    let class = classify(&name);
                    if matches!(token.kind, TokenKind::Open(..))
                        && matches!(class, TagClass::Inert | TagClass::Sheet)
                    {
                        inert = Some(name);
                    }
                    match class {
                        TagClass::Element(Element::Br) => styles = true,
                        TagClass::Element(element) => {
                            elements |= block || matches!(element, Element::A | Element::Img);
                            others |= !element.is_inline();
                        }
                        TagClass::Style => styles = true,
                        TagClass::Inert | TagClass::Sheet | TagClass::Other => others = true,
                    }
                }
            }
        }
        let convert = elements || (block && styles && has_text);
        let shown = !block && (styles || has_text);
        let kept = match (shown, others) {
            (true, false) => HtmlCoverage::Complete,
            (true, true) => HtmlCoverage::Partial,
            (false, _) => HtmlCoverage::Unsupported,
        };
        Ok(Scan {
            tokens,
            convert,
            kept,
        })
    }

    /// Converts the raw HTML of a list of blocks in place. `offset` is the
    /// path index of the first block, 1 for the blocks of a figure.
    fn block_list(
        &mut self,
        list: &mut Vec<Block>,
        at: &Place,
        offset: u32,
        depth: usize,
    ) -> PdfResult<()> {
        if depth > self.max_depth {
            return Ok(());
        }
        self.context.check_deadline()?;
        let mut scans = Vec::with_capacity(list.len());
        for (index, block) in (0u32..).zip(list.iter()) {
            scans.push(match block {
                Block::RawBlock(raw) if inline_html::is_html(&raw.0.0) => {
                    let scan = self.scan(&raw.1, true)?;
                    self.keep_effect(&scan, at, offset + index);
                    Some(scan)
                }
                _ => None,
            });
        }
        if !scans.iter().flatten().any(|scan| scan.convert) {
            for (index, block) in (0u32..).zip(list.iter_mut()) {
                self.walk_block(block, &at.child(offset + index), depth + 1)?;
            }
            return Ok(());
        }
        let sources = std::mem::take(list)
            .into_iter()
            .map(|block| Some(Source::Block(block)))
            .collect();
        let mut sequence = self.sequence(sources, scans, at, offset);
        let room = self.max_depth.saturating_sub(depth);
        let parts = parse::parse(&mut sequence, room)?;
        let mut out = blocks::BlockOut::new(at.prepared.clone(), offset);
        self.block_parts(&mut sequence, parts, &mut out, depth)?;
        self.flush_run(&mut sequence, &mut out, depth)?;
        self.finish(sequence);
        *list = out.blocks;
        Ok(())
    }

    /// Converts the raw HTML of a list of inlines in place.
    fn inline_list(&mut self, list: &mut Vec<Inline>, at: &Place, depth: usize) -> PdfResult<()> {
        if depth > self.max_depth {
            return Ok(());
        }
        let mut scans = Vec::with_capacity(list.len());
        for (index, inline) in (0u32..).zip(list.iter()) {
            scans.push(match inline {
                Inline::RawInline(raw) if inline_html::is_html(&raw.0.0) => {
                    let scan = self.scan(&raw.1, false)?;
                    self.keep_effect(&scan, at, index);
                    Some(scan)
                }
                _ => None,
            });
        }
        if !scans.iter().flatten().any(|scan| scan.convert) {
            for (index, inline) in (0u32..).zip(list.iter_mut()) {
                self.walk_inline(inline, &at.child(index), depth + 1)?;
            }
            return Ok(());
        }
        self.context.check_deadline()?;
        let sources = std::mem::take(list)
            .into_iter()
            .map(|inline| Some(Source::Inline(inline)))
            .collect();
        let mut sequence = self.sequence(sources, scans, at, 0);
        let room = self.max_depth.saturating_sub(depth);
        let parts = parse::parse(&mut sequence, room)?;
        let mut out = inlines::InlineOut::new(at.prepared.clone(), false);
        self.inline_parts(&mut sequence, parts, &mut out, depth)?;
        self.finish(sequence);
        *list = out.inlines;
        Ok(())
    }

    /// Records the result of a raw node that the step leaves as it is.
    fn keep_effect(&mut self, scan: &Scan, at: &Place, index: u32) {
        if !scan.convert {
            self.effects.push(HtmlEffect {
                path: at.original.child(index),
                coverage: scan.kept,
                urls: Vec::new(),
            });
        }
    }

    fn sequence(
        &mut self,
        sources: Vec<Option<Source>>,
        scans: Vec<Option<Scan>>,
        at: &Place,
        offset: u32,
    ) -> Sequence {
        self.changed = true;
        let raws = sources
            .iter()
            .zip(scans)
            .map(|(source, scan)| {
                let scan = scan.filter(|scan| scan.convert)?;
                let (format, text) = match source {
                    Some(Source::Block(Block::RawBlock(raw))) => (&raw.0.0, &raw.1),
                    Some(Source::Inline(Inline::RawInline(raw))) => (&raw.0.0, &raw.1),
                    _ => return None,
                };
                Some(Raw {
                    format: format.clone(),
                    text: text.clone(),
                    tokens: scan.tokens,
                    used: 0,
                    outcome: Outcome::default(),
                })
            })
            .collect();
        Sequence {
            sources,
            raws,
            parent: at.original.clone(),
            offset,
        }
    }

    /// Records the results of the converted raw nodes of a sequence.
    fn finish(&mut self, sequence: Sequence) {
        for (index, raw) in (0u32..).zip(sequence.raws) {
            let Some(raw) = raw else { continue };
            let path = sequence.parent.child(sequence.offset.saturating_add(index));
            let Outcome {
                shown,
                lost,
                images,
                destinations,
            } = raw.outcome;
            let coverage = match (shown, lost) {
                (true, false) => HtmlCoverage::Complete,
                (true, true) => HtmlCoverage::Partial,
                (false, _) => HtmlCoverage::Unsupported,
            };
            if !destinations.is_empty() {
                self.effects.push(HtmlEffect {
                    path: path.clone(),
                    coverage: HtmlCoverage::LostDestination,
                    urls: destinations,
                });
            }
            self.effects.push(HtmlEffect {
                path,
                coverage,
                urls: images,
            });
        }
    }

    /// Converts the lists inside a block that the step keeps.
    fn walk_block(&mut self, block: &mut Block, at: &Place, depth: usize) -> PdfResult<()> {
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => self.inline_list(inlines, at, depth),
            Block::Header(header) => self.inline_list(&mut header.2, at, depth),
            Block::LineBlock(lines) => (0u32..)
                .zip(lines.iter_mut())
                .try_for_each(|(i, line)| self.inline_list(line, &at.child(i), depth + 1)),
            Block::BlockQuote(blocks) => self.block_list(blocks, at, 0, depth),
            Block::Div(div) => self.block_list(&mut div.1, at, 0, depth),
            Block::BulletList(items) => self.items(items, at, depth),
            Block::OrderedList(list) => self.items(&mut list.1, at, depth),
            Block::DefinitionList(items) => {
                for (i, (term, definitions)) in (0u32..).zip(items.iter_mut()) {
                    let item = at.child(i);
                    self.inline_list(term, &item.child(0), depth + 2)?;
                    for (d, definition) in (1u32..).zip(definitions.iter_mut()) {
                        self.block_list(definition, &item.child(d), 0, depth + 2)?;
                    }
                }
                Ok(())
            }
            Block::Table(table) => {
                self.block_list(&mut table.caption.long, &at.child(0), 0, depth + 1)?;
                let rows = table
                    .head
                    .rows
                    .iter_mut()
                    .chain(
                        table
                            .bodies
                            .iter_mut()
                            .flat_map(|body| body.head.iter_mut().chain(body.body.iter_mut())),
                    )
                    .chain(table.foot.rows.iter_mut());
                let cells = rows.flat_map(|row| row.cells.iter_mut());
                for (i, cell) in (1u32..).zip(cells) {
                    self.block_list(&mut cell.content, &at.child(i), 0, depth + 1)?;
                }
                Ok(())
            }
            Block::Figure(figure) => {
                self.block_list(&mut figure.1.long, &at.child(0), 0, depth + 1)?;
                self.block_list(&mut figure.2, at, 1, depth)
            }
            Block::CodeBlock(_) | Block::RawBlock(_) | Block::HorizontalRule => Ok(()),
        }
    }

    fn items(&mut self, items: &mut [Vec<Block>], at: &Place, depth: usize) -> PdfResult<()> {
        for (i, item) in (0u32..).zip(items.iter_mut()) {
            self.block_list(item, &at.child(i), 0, depth + 1)?;
        }
        Ok(())
    }

    /// Converts the lists inside an inline that the step keeps.
    fn walk_inline(&mut self, inline: &mut Inline, at: &Place, depth: usize) -> PdfResult<()> {
        match inline {
            Inline::Emph(inlines)
            | Inline::Underline(inlines)
            | Inline::Strong(inlines)
            | Inline::Strikeout(inlines)
            | Inline::Superscript(inlines)
            | Inline::Subscript(inlines)
            | Inline::SmallCaps(inlines)
            | Inline::Quoted(_, inlines) => self.inline_list(inlines, at, depth),
            Inline::Cite(cite) => self.inline_list(&mut cite.1, at, depth),
            Inline::Link(link) | Inline::Image(link) => self.inline_list(&mut link.1, at, depth),
            Inline::Span(span) => self.inline_list(&mut span.1, at, depth),
            Inline::Note(blocks) => self.block_list(blocks, at, 0, depth),
            _ => Ok(()),
        }
    }

    /// Takes a node of a sequence out once, and records its prepared path.
    fn take_source(
        &mut self,
        sequence: &mut Sequence,
        item: u32,
        prepared: NodePath,
    ) -> Option<Source> {
        let source = sequence.sources.get_mut(item as usize)?.take()?;
        self.origins.moved(prepared, sequence.original(item));
        Some(source)
    }
}

/// Returns the words and spaces of a text, as Markdown would read them.
fn words(text: &str, out: &mut Vec<Inline>) {
    let mut space = false;
    for (index, word) in text.split(|c: char| c.is_ascii_whitespace()).enumerate() {
        space |= index > 0;
        if word.is_empty() {
            continue;
        }
        if space {
            out.push(Inline::Space);
            space = false;
        }
        out.push(Inline::Str(word.into_text()));
    }
    if space {
        out.push(Inline::Space);
    }
}

/// Returns `true` for a text part of white space only.
fn is_blank(sequence: &Sequence, part: &Part) -> bool {
    match part {
        Part::Text(tok) => sequence.token(*tok).is_some_and(is_blank_token),
        _ => false,
    }
}

fn is_blank_token(token: &Token) -> bool {
    matches!(&token.kind, TokenKind::Text(text) if text.trim_ascii().is_empty())
}

#[cfg(test)]
mod tests;
