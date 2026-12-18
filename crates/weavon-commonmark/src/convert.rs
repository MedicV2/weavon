//! Turns the block tree into Pandoc blocks and parses the inline content.

use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{
    Alignment, Attr, Block, Caption, Cell, ColSpec, ColWidth, Format, Inline, ListAttributes,
    ListNumberDelim, ListNumberStyle, Row, Table, TableBody, TableFoot, TableHead, Text,
};
use weavon_core::shared::{IntoText, text_from};

use crate::attrs;
use crate::blocks::{
    Align, CodeBlockData, Content, Kind, ListKind, Node, NumStyle, TableData, Tree,
};
use crate::inlines::{Env, LinkDef, parse_inlines};
use crate::sourcepos::{CellPos, InlineSource};
use crate::spans::{InlineSink, Spans};
use std::collections::HashMap;

use crate::{Config, FastHashMap};
use weavon_commonmark_cold::cold_helpers::{
    add_block_attrs, format_raw_text, make_figure, raw_format,
};
use weavon_core::shared::{CommonmarkIdentifierSet, commonmark_auto_identifier};

struct Converter<'a> {
    config: &'a Config,
    source: &'a str,
    nodes: &'a mut [Node],
    refs: &'a HashMap<Text, LinkDef>,
    tables: &'a mut [TableData],
    code_blocks: &'a [CodeBlockData],
    implicit_refs: HashMap<Text, LinkDef>,
    notes: HashMap<String, Vec<Block>>,
    /// The label of the footnote body that is converted.
    current_note: Option<String>,
    heading_ids: FastHashMap<usize, String>,
    /// First-pass parsed heading inlines reused during conversion when proven identical.
    heading_inlines: FastHashMap<usize, Vec<Inline>>,
    buffers: crate::inlines::Buffers,
    /// The source spans, for `Context::track_source_spans`.
    spans: Option<&'a Spans>,
    /// The end of the last item of the list that `block` made: the block
    /// parser can count the first line after a list as a line of the list.
    list_end: Option<u32>,
}

/// Converts the block tree of a document, draining node content as blocks are built.
pub(crate) fn convert(tree: &mut Tree<'_>, config: &Config, spans: Option<&Spans>) -> Vec<Block> {
    let root: Vec<usize> = tree
        .nodes
        .first_mut()
        .map(|n| std::mem::take(&mut n.children))
        .unwrap_or_default();
    let note_indices = std::mem::take(&mut tree.notes);
    let mut converter = Converter {
        config,
        source: &tree.source,
        nodes: &mut tree.nodes,
        refs: &tree.refs,
        tables: &mut tree.tables,
        code_blocks: &tree.code_blocks,
        implicit_refs: HashMap::new(),
        notes: HashMap::new(),
        current_note: None,
        heading_ids: FastHashMap::default(),
        heading_inlines: FastHashMap::default(),
        buffers: crate::inlines::Buffers::default(),
        spans,
        list_end: None,
    };
    // A note body moves to its reference, so its spans do not describe the
    // place of the note in the tree.
    let before_notes = spans.map(|s| s.recorder.read_ref().mark());
    if config.footnotes {
        let mut labels: Vec<(String, usize)> = Vec::new();
        for index in note_indices {
            if let Some(node) = converter.nodes.get(index)
                && let Kind::FootnoteDef(label) = &node.kind
                && !converter.notes.contains_key(label)
            {
                converter.notes.insert(label.clone(), Vec::new());
                labels.push((label.clone(), index));
            }
        }
        let mut notes = HashMap::new();
        for (label, index) in &labels {
            let (children, depth) = converter
                .nodes
                .get_mut(*index)
                .map_or((Vec::new(), 1), |n| {
                    (std::mem::take(&mut n.children), n.depth)
                });
            converter.current_note = Some(label.clone());
            notes.insert(label.clone(), converter.blocks(&children, depth));
        }
        converter.notes = notes;
        converter.current_note = None;
    }
    if let (Some(spans), Some(mark)) = (spans, before_notes) {
        spans.recorder.write_ref().truncate(mark);
    }
    if config.auto_identifiers || config.implicit_refs {
        converter.assign_heading_ids(&root);
    }
    let mut blocks = converter.blocks(&root, 1);
    if config.implicit_figures {
        weavon_ast::walk::walk_blocks_mut(&mut blocks, make_figure);
    }
    blocks
}

/// Turns the paragraphs of a tight list item into plain blocks, also inside the
/// div that attributes of a block line make (`wrapper="1"`). A plain block with
/// no content makes no block, as `plain` of `pandoc-types` gives nothing for it,
/// and attributes on no block make no div.
fn make_tight(blocks: &mut Vec<Block>) {
    fn plain_blocks(blocks: &mut Vec<Block>) {
        for block in blocks.iter_mut() {
            if let Block::Para(inlines) = block {
                *block = Block::Plain(std::mem::take(inlines));
            }
        }
        blocks.retain(|block| !matches!(block, Block::Plain(inlines) if inlines.is_empty()));
    }
    blocks.retain_mut(|block| match block {
        Block::Div(b) if b.0.get("wrapper") == Some("1") => {
            let inner = &mut b.1;
            let had_blocks = !inner.is_empty();
            plain_blocks(inner);
            !(had_blocks && inner.is_empty())
        }
        _ => true,
    });
    plain_blocks(blocks);
}

/// The heading node indexes of the tree in document order.
fn heading_order(nodes: &[Node], root: &[usize]) -> Vec<usize> {
    let mut headings = Vec::new();
    let mut stack: Vec<usize> = root.iter().copied().rev().collect();
    while let Some(index) = stack.pop() {
        if let Some(node) = nodes.get(index) {
            if matches!(node.kind, Kind::Heading { .. }) {
                headings.push(index);
            } else if !node.children.is_empty() {
                stack.extend(node.children.iter().rev());
            }
        }
    }
    headings
}

impl Converter<'_> {
    /// Gives each heading without an identifier a unique identifier using
    /// first-pass inlines (without implicit heading references, matching
    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> / I-SHARED-05), and then registers implicit heading
    /// references for the final inline conversion pass.
    fn assign_heading_ids(&mut self, root: &[usize]) {
        let headings = heading_order(self.nodes, root);
        if headings.is_empty() {
            return;
        }
        let explicit: Vec<&str> = headings
            .iter()
            .filter_map(|&index| self.nodes.get(index))
            .filter(|node| !node.id().is_empty())
            .map(Node::id)
            .collect();
        let mut set = CommonmarkIdentifierSet::with_explicit(explicit);
        let extensions = if self.config.ascii_identifiers {
            weavon_core::Extensions::from_list(&[weavon_core::Extension::AsciiIdentifiers])
        } else {
            weavon_core::Extensions::empty()
        };
        let can_reuse_base =
            !self.config.sourcepos && self.spans.is_none() && self.config.sources.is_empty();
        let mut pending_implicit: Vec<(Text, String)> = Vec::new();
        for &index in &headings {
            let Some(node) = self.nodes.get(index) else {
                continue;
            };
            let content = node.content.as_str(self.source);
            let id = if node.id().is_empty() && self.config.auto_identifiers {
                let inlines = self.inlines(content, node.depth);
                let base = commonmark_auto_identifier(&inlines, extensions);
                let id = set.unique(&base);
                let id_str = id.to_string();
                self.heading_ids.insert(index, id_str.clone());
                if can_reuse_base && (!self.config.implicit_refs || !content.contains('[')) {
                    self.heading_inlines.insert(index, inlines);
                }
                id_str
            } else {
                node.id().to_owned()
            };
            if self.config.implicit_refs {
                let label = text_from(crate::scan::normalize_label_cow(content.trim()).as_ref());
                if !label.is_empty() {
                    pending_implicit.push((label, id));
                }
            }
        }
        for (label, id) in pending_implicit {
            let mut url = Text::with_capacity(1 + id.len());
            url.push('#');
            url.push_str(&id);
            self.implicit_refs.entry(label).or_insert(LinkDef {
                url,
                title: Text::default(),
                attr: Attr::default(),
            });
        }
    }

    fn inlines(&self, text: &str, depth: usize) -> Vec<Inline> {
        self.inlines_in(text, depth, None)
    }

    fn inlines_in(&self, text: &str, depth: usize, dir: Option<&str>) -> Vec<Inline> {
        self.parse_inlines(text, depth, dir, None)
    }

    fn take_node_inlines(&mut self, index: usize, depth: usize) -> Vec<Inline> {
        let Some(node) = self.nodes.get_mut(index) else {
            return Vec::new();
        };
        let content = std::mem::take(&mut node.content);
        if matches!(content, Content::Empty) && !self.config.sourcepos && self.spans.is_none() {
            return Vec::new();
        }
        let start_line = node.start_line;
        let content_origin = node.content_origin;
        let text = content.as_str(self.source);
        let source = self.config.sourcepos.then(|| InlineSource {
            anchors: self.nodes[index]
                .source
                .as_deref()
                .map_or(&[], |s| s.anchors.as_slice()),
            origin: content_origin,
            escapes: &[],
        });
        let sink = self.spans.map(|_| InlineSink::default());
        let inlines = self.parse_inlines_into(
            text,
            depth,
            self.config.source_dir(start_line),
            source,
            sink.as_ref(),
        );
        if let (Some(spans), Some(sink)) = (self.spans, sink) {
            self.record_inline_spans(spans, index, text, content_origin, sink);
        }
        inlines
    }

    /// Maps the inline spans of a block to input offsets and records them.
    fn record_inline_spans(
        &self,
        spans: &Spans,
        index: usize,
        content: &str,
        content_origin: usize,
        sink: InlineSink,
    ) {
        let Some(pos) = self.nodes.get(index).and_then(|n| n.source.as_deref()) else {
            return;
        };
        // The inline parser trims the text first (see `parse_inlines`).
        let leading = content.len() - content.trim_start_matches([' ', '\t', '\n', '\r']).len();
        // The anchors count from the start of the content before the link
        // definitions went; the content here starts after them.
        let anchors: Vec<crate::sourcepos::Anchor> = pos
            .anchors
            .iter()
            .filter(|a| a.offset >= content_origin)
            .map(|a| crate::sourcepos::Anchor {
                offset: a.offset - content_origin,
                point: a.point,
            })
            .collect();
        for (kind, span) in spans
            .map
            .inline_spans(content, &anchors, leading, sink.into_inner())
        {
            spans.record(kind, span);
        }
    }

    fn parse_inlines(
        &self,
        text: &str,
        depth: usize,
        dir: Option<&str>,
        source: Option<InlineSource<'_>>,
    ) -> Vec<Inline> {
        self.parse_inlines_into(text, depth, dir, source, None)
    }

    fn parse_inlines_into(
        &self,
        text: &str,
        depth: usize,
        dir: Option<&str>,
        source: Option<InlineSource<'_>>,
        spans: Option<&InlineSink>,
    ) -> Vec<Inline> {
        let env = Env {
            spans,
            config: self.config,
            refs: self.refs,
            implicit_refs: &self.implicit_refs,
            notes: &self.notes,
            current_note: self.current_note.as_deref(),
            depth_budget: self.config.max_depth.saturating_sub(depth),
            dir,
            buffers: &self.buffers,
        };
        parse_inlines(text, &env, source)
    }

    fn blocks(&mut self, children: &[usize], depth: usize) -> Vec<Block> {
        let mut out = Vec::with_capacity(children.len());
        for &index in children {
            let before = out.len();
            self.block(index, depth, &mut out);
            let Some(node) = self.nodes.get_mut(index) else {
                continue;
            };
            if let Some(spans) = self.spans
                && out.len() == before + 1
                && let Some(mut span) = node.source.as_deref().and_then(|s| spans.map.block_span(s))
                && let Some(block) = out.last()
            {
                if let Some(end) = self.list_end.take()
                    && matches!(block, Block::BulletList(_) | Block::OrderedList(_))
                {
                    span.end = span.end.min(end).max(span.start);
                }
                spans.record(weavon_core::NodeKind::of_block(block), span);
            }
            let node = self.nodes.at_mut(index);
            let source = self.config.sourcepos.then(|| node.source.take()).flatten();
            let block_attrs = node.block_attrs.take();
            for block in out.iter_mut().skip(before) {
                if let Some(source) = &source {
                    let rendered = source.render();
                    if let Block::Header(b) = block {
                        b.1.attributes
                            .push(("data-pos".into(), text_from(&rendered)));
                    } else {
                        add_block_attrs(&vec![("data-pos".to_owned(), rendered)], block);
                    }
                } else if self.config.sourcepos {
                    if let Block::Header(b) = block {
                        b.1.attributes
                            .push(("data-pos".into(), weavon_ast::Text::default()));
                    } else {
                        add_block_attrs(&vec![("data-pos".to_owned(), String::new())], block);
                    }
                }
                if let Some(pairs) = block_attrs.as_deref() {
                    add_block_attrs(pairs, block);
                }
            }
        }
        out
    }

    /// The blocks of a list item or a definition. The attributes of the item go to
    /// each of its blocks, as `renderChildren` of `Commonmark/Blocks.hs` adds them.
    fn item_blocks(&mut self, item: usize, depth: usize) -> Vec<Block> {
        let Some(node) = self.nodes.get_mut(item) else {
            return Vec::new();
        };
        let children = std::mem::take(&mut node.children);
        let block_attrs = node.block_attrs.take();
        let mut blocks = self.blocks(&children, depth);
        if let Some(pairs) = block_attrs.as_deref() {
            for block in &mut blocks {
                add_block_attrs(pairs, block);
            }
        }
        blocks
    }

    fn block(&mut self, index: usize, depth: usize, out: &mut Vec<Block>) {
        if index >= self.nodes.len() {
            return;
        }
        enum Dispatch {
            Skip,
            DefList,
            Paragraph,
            Heading(i64),
            ThematicBreak,
            CodeBlock,
            HtmlBlock,
            BlockQuote,
            Div,
            List(crate::blocks::ListData),
            Table(usize),
        }
        let dispatch = match &self.nodes[index].kind {
            Kind::Document
            | Kind::Item(_)
            | Kind::FootnoteDef(_)
            | Kind::DefItem { .. }
            | Kind::Definition { .. } => Dispatch::Skip,
            Kind::DefList => Dispatch::DefList,
            Kind::Paragraph => Dispatch::Paragraph,
            Kind::Heading { level, .. } => Dispatch::Heading(*level),
            Kind::ThematicBreak => Dispatch::ThematicBreak,
            Kind::CodeBlock(_) => Dispatch::CodeBlock,
            Kind::HtmlBlock(_) => Dispatch::HtmlBlock,
            Kind::BlockQuote => Dispatch::BlockQuote,
            Kind::Div { .. } => Dispatch::Div,
            Kind::List(data) => Dispatch::List(*data),
            Kind::Table(table) => Dispatch::Table(*table),
        };
        match dispatch {
            Dispatch::Skip => {}
            Dispatch::DefList => out.push(self.def_list_block(index, depth)),
            Dispatch::Paragraph => {
                let inlines = self.take_node_inlines(index, depth);
                out.push(Block::Para(inlines));
            }
            Dispatch::Heading(level) => out.push(self.heading_block(index, depth, level)),
            Dispatch::ThematicBreak => out.push(Block::HorizontalRule),
            Dispatch::CodeBlock => out.extend(self.code_block(index)),
            Dispatch::HtmlBlock => {
                let content = std::mem::take(&mut self.nodes[index].content);
                out.push(Block::raw_block(
                    Format::new("html"),
                    self.config.raw_text("html", content.as_str(self.source)),
                ));
            }
            Dispatch::BlockQuote => out.push(self.block_quote_block(index, depth)),
            Dispatch::Div => {
                let attr = self.nodes[index]
                    .attr
                    .take()
                    .map_or_else(Attr::default, |b| *b);
                let children = std::mem::take(&mut self.nodes[index].children);
                out.push(Block::div(attr, self.blocks(&children, depth + 1)));
            }
            Dispatch::List(data) => out.push(self.list_block(index, depth, data)),
            Dispatch::Table(table) => out.extend(self.table_block(index, depth, table)),
        }
    }

    #[inline]
    fn def_list_block(&mut self, index: usize, depth: usize) -> Block {
        let list_children = std::mem::take(&mut self.nodes[index].children);
        let mut items = Vec::new();
        for item in list_children {
            if item >= self.nodes.len() {
                continue;
            }
            let tight = matches!(self.nodes[item].kind, Kind::DefItem { tight: true });
            let term = self.take_node_inlines(item, depth + 1);
            let def_children = std::mem::take(&mut self.nodes[item].children);
            let mut definitions = Vec::new();
            for definition in def_children {
                let mut blocks = self.item_blocks(definition, depth + 2);
                if tight {
                    make_tight(&mut blocks);
                }
                definitions.push(blocks);
            }
            items.push((term, definitions));
        }
        Block::DefinitionList(items)
    }

    #[inline]
    fn heading_block(&mut self, index: usize, depth: usize, level: i64) -> Block {
        let inlines = if let Some(cached) = self.heading_inlines.remove(&index) {
            self.nodes[index].content.clear();
            cached
        } else {
            self.take_node_inlines(index, depth)
        };
        let mut attr = self.nodes[index]
            .attr
            .take()
            .map_or_else(Attr::default, |b| *b);
        if let Some(id) = self.heading_ids.get(&index) {
            attr.id = text_from(id);
        }
        Block::header(level, attr, inlines)
    }

    #[inline]
    fn code_block(&mut self, index: usize) -> Option<Block> {
        let content = std::mem::take(&mut self.nodes[index].content);
        let raw = content.as_str(self.source);
        let text = raw.strip_suffix('\n').unwrap_or(raw);
        let Kind::CodeBlock(ci) = self.nodes[index].kind else {
            return None;
        };
        let code = self.code_blocks.at(ci);
        Some(if code.fenced {
            self.fenced_code(&code.info, text)
        } else {
            Block::code_block(Attr::default(), text_from(text))
        })
    }

    #[inline]
    fn block_quote_block(&mut self, index: usize, depth: usize) -> Block {
        let marker = std::mem::take(&mut self.nodes[index].content);
        let children = std::mem::take(&mut self.nodes[index].children);
        if self.config.alerts
            && let Some(block) = self.alert(marker.as_str(self.source), &children, depth)
        {
            return block;
        }
        Block::BlockQuote(self.blocks(&children, depth + 1))
    }

    #[inline]
    fn list_block(&mut self, index: usize, depth: usize, data: crate::blocks::ListData) -> Block {
        self.list_end = None;
        let children = std::mem::take(&mut self.nodes[index].children);
        let mut items = Vec::with_capacity(children.len());
        for item in children {
            if item >= self.nodes.len() {
                continue;
            }
            let task = match &self.nodes[item].kind {
                Kind::Item(item_data) => item_data.task,
                _ => None,
            };
            let mut blocks = self.item_blocks(item, depth + 1);
            if let Some(spans) = self.spans
                && let Some(span) = self.nodes[item]
                    .source
                    .as_deref()
                    .and_then(|s| spans.map.block_span(s))
            {
                spans.record(weavon_core::NodeKind::Item, span);
                self.list_end = Some(span.end);
            }
            if data.tight {
                make_tight(&mut blocks);
            }
            if let Some(checked) = task {
                let mark = Inline::Str(if checked { "\u{2612}" } else { "\u{2610}" }.into());
                let first = match blocks.first_mut() {
                    Some(Block::Div(b))
                        if self.config.sourcepos && b.0.get("wrapper") == Some("1") =>
                    {
                        b.1.first_mut()
                    }
                    block => block,
                };
                match first {
                    Some(Block::Plain(inlines) | Block::Para(inlines)) => {
                        inlines.insert(0, Inline::Space);
                        inlines.insert(0, mark);
                    }
                    _ => blocks.insert_at(0, Block::Plain(vec![mark])),
                }
            }
            items.push(blocks);
        }
        match data.kind {
            ListKind::Bullet(_) => Block::BulletList(items),
            ListKind::Ordered(style, delim) => Block::ordered_list(
                ListAttributes {
                    start: data.start,
                    style: match style {
                        NumStyle::Decimal => ListNumberStyle::Decimal,
                        NumStyle::LowerAlpha => ListNumberStyle::LowerAlpha,
                        NumStyle::UpperAlpha => ListNumberStyle::UpperAlpha,
                        NumStyle::LowerRoman => ListNumberStyle::LowerRoman,
                        NumStyle::UpperRoman => ListNumberStyle::UpperRoman,
                    },
                    delim: match delim {
                        b')' => ListNumberDelim::OneParen,
                        b'(' => ListNumberDelim::TwoParens,
                        _ => ListNumberDelim::Period,
                    },
                },
                items,
            ),
        }
    }

    #[inline]
    fn table_block(&mut self, index: usize, depth: usize, table: usize) -> Option<Block> {
        let data = self.tables.get_mut(table).map(std::mem::take)?;
        let start_line = self.nodes[index].start_line;
        let TableData {
            aligns,
            header,
            rows,
            positions,
            ..
        } = data;
        let cell = |text: &weavon_ast::Text, position: Option<&CellPos>| {
            let inlines = self.parse_inlines(
                text,
                depth + 1,
                self.config.source_dir(start_line),
                position.map(|cell| InlineSource {
                    anchors: std::slice::from_ref(&cell.anchor),
                    origin: 0,
                    escapes: &cell.escapes,
                }),
            );
            Cell {
                content: if inlines.is_empty() {
                    Vec::new()
                } else {
                    vec![Block::Plain(inlines)]
                },
                ..Cell::default()
            }
        };
        let row = |index: usize, cells: &[weavon_ast::Text]| Row {
            attr: Attr::default(),
            cells: cells
                .iter()
                .enumerate()
                .map(|(col, text)| cell(text, positions.get(index).and_then(|row| row.get(col))))
                .collect(),
        };
        let col_specs = aligns
            .iter()
            .map(|a| ColSpec {
                align: match a {
                    Align::Left => Alignment::AlignLeft,
                    Align::Right => Alignment::AlignRight,
                    Align::Center => Alignment::AlignCenter,
                    Align::Default => Alignment::AlignDefault,
                },
                width: ColWidth::ColWidthDefault,
            })
            .collect();
        Some(Block::Table(Box::new(Table {
            attr: Attr::default(),
            caption: Caption::default(),
            col_specs,
            head: TableHead {
                attr: Attr::default(),
                rows: vec![row(0, &header)],
            },
            bodies: vec![TableBody {
                attr: Attr::default(),
                row_head_columns: 0,
                head: Vec::new(),
                body: rows
                    .iter()
                    .enumerate()
                    .map(|(index, cells)| row(index + 1, cells))
                    .collect(),
            }],
            foot: TableFoot::default(),
        })))
    }

    fn fenced_code(&self, info: &str, text: &str) -> Block {
        if self.config.raw_attribute
            && let Some(format) = raw_format(info)
        {
            let formatted = format_raw_text(text);
            return Block::raw_block(
                Format::new(format),
                self.config.raw_text(format, &formatted),
            );
        }
        if self.config.attributes {
            let lang_end = info.find(['{']).unwrap_or(info.len());
            if let Some(open) = info.find('{')
                && let Some((end, pairs)) = attrs::parse_attributes(info, open)
                && info.get(end..).is_some_and(|r| r.trim().is_empty())
            {
                let lang =
                    crate::scan::unescape(info.get(..lang_end).unwrap_or("").trim().as_bytes());
                let mut attr = Attr::default();
                if !lang.is_empty() {
                    attr.classes.push(text_from(&lang));
                }
                return Block::code_block(attrs::merge(pairs, attr), text_from(text));
            }
        }
        let info = crate::scan::unescape_str(info);
        let lang_end = info.find(char::is_whitespace).unwrap_or(info.len());
        let lang = info.at(..lang_end);
        let classes = if lang.is_empty() {
            Vec::new()
        } else {
            vec![text_from(lang)]
        };
        if self.config.math_gfm && classes.first().is_some_and(|c| c == "math") {
            return Block::Para(vec![Inline::Math(
                weavon_ast::MathType::DisplayMath,
                text_from(text),
            )]);
        }
        Block::code_block(Attr::new("", classes, Vec::new()), text_from(text))
    }

    fn alert(&mut self, marker: &str, children: &[usize], depth: usize) -> Option<Block> {
        let title = crate::blocks::alert_title(marker)?;
        let mut blocks = vec![Block::div(
            Attr::new("", vec!["title".into()], Vec::new()),
            vec![Block::Para(vec![Inline::Str(title.into_text())])],
        )];
        blocks.extend(self.blocks(children, depth + 1));
        Some(Block::div(
            Attr::new(
                "",
                vec![weavon_ast::Text::new(title.to_ascii_lowercase())],
                Vec::new(),
            ),
            blocks,
        ))
    }
}
