mod elements;
mod table;

use std::rc::Rc;
use weavon_ast::slicing::SliceExt as _;

use weavon_core::Term;

use super::eval::{Element, Evaluator, Scope, Value};
use super::*;

#[derive(Clone, Default)]
pub(super) struct Flow {
    items: Vec<Item>,
    shape: Shape,
}

#[derive(Clone)]
pub(super) enum Item {
    Inline(Inline),
    Block(Block),
    Paragraph,
}

impl Flow {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn depth(&self) -> usize {
        self.shape.depth
    }

    pub(super) fn weight(&self) -> usize {
        self.shape.weight
    }

    pub(super) fn as_slice(&self) -> &[Item] {
        &self.items
    }

    pub(super) fn push(&mut self, item: Item) {
        let shape = match &item {
            Item::Inline(inline) => inline_shape(inline),
            Item::Block(block) => block_shape(block),
            Item::Paragraph => Shape::default(),
        };
        self.shape.add(shape.enclose(0, 32));
        self.items.push(item);
    }

    pub(super) fn append(&mut self, mut flow: Self) {
        self.shape.add(flow.shape);
        self.items.append(&mut flow.items);
    }

    pub(super) fn last(&self) -> Option<&Item> {
        self.items.last()
    }

    pub(super) fn pop(&mut self) -> Option<Item> {
        // The recorded weight and depth remain upper bounds.
        self.items.pop()
    }

    pub(super) fn attach_label(&mut self, id: &str) -> bool {
        let attr = match self.items.last_mut() {
            Some(Item::Block(Block::Header(b))) => &mut b.1,
            Some(Item::Block(Block::Figure(b))) => &mut b.0,
            Some(Item::Block(Block::Div(b))) => &mut b.0,
            _ => return false,
        };
        attr.id = weavon_core::shared::text_from(id);
        self.shape.weight = self.shape.weight.saturating_add(id.len());
        true
    }

    pub(super) fn definition(&mut self, term: Vec<Inline>, definition: Vec<Block>) {
        if let Some(Item::Block(Block::DefinitionList(items))) = self.items.last_mut() {
            let mut shape = shapes(term.iter().map(inline_shape));
            shape.add(shapes(definition.iter().map(block_shape)));
            self.shape.add(shape.enclose(1, 32));
            items.push((term, vec![definition]));
        } else {
            self.push(Item::Block(Block::DefinitionList(vec![(
                term,
                vec![definition],
            )])));
        }
    }
}

impl<const N: usize> From<[Item; N]> for Flow {
    fn from(items: [Item; N]) -> Self {
        items.into_iter().collect()
    }
}

impl FromIterator<Item> for Flow {
    fn from_iter<T: IntoIterator<Item = Item>>(items: T) -> Self {
        let mut flow = Self::new();
        for item in items {
            flow.push(item);
        }
        flow
    }
}

#[derive(Clone, Copy, Default)]
struct Shape {
    depth: usize,
    weight: usize,
}

impl Shape {
    fn add(&mut self, other: Self) {
        self.depth = self.depth.max(other.depth);
        self.weight = self.weight.saturating_add(other.weight);
    }

    fn enclose(self, depth: usize, weight: usize) -> Self {
        Self {
            depth: self.depth.saturating_add(depth),
            weight: self.weight.saturating_add(weight),
        }
    }
}

fn shapes(mut items: impl Iterator<Item = Shape>) -> Shape {
    shapes_dyn(&mut items)
}

#[inline(never)]
fn shapes_dyn(items: &mut dyn Iterator<Item = Shape>) -> Shape {
    let mut shape = Shape::default();
    for item in items {
        shape.add(item);
    }
    shape
}

fn attr_weight(attr: &Attr) -> usize {
    attr.classes
        .iter()
        .map(|c| c.len())
        .chain(
            attr.attributes
                .iter()
                .flat_map(|(key, value)| [key.len(), value.len()]),
        )
        .fold(attr.id.len(), usize::saturating_add)
}

fn inline_weight(inline: &Inline) -> usize {
    let payload = match inline {
        Inline::Str(text) | Inline::Math(_, text) => text.len(),
        Inline::Code(b) => {
            let (attr, text) = &**b;
            attr_weight(attr).saturating_add(text.len())
        }
        Inline::RawInline(b) => {
            let (format, text) = &**b;
            format.0.len().saturating_add(text.len())
        }
        Inline::Link(b) | Inline::Image(b) => {
            let (attr, _, target) = &**b;
            attr_weight(attr)
                .saturating_add(target.url.len())
                .saturating_add(target.title.len())
        }
        Inline::Span(b) => {
            let (attr, _) = &**b;
            attr_weight(attr)
        }
        Inline::Cite(b) => {
            let (citations, _) = &**b;
            citations
                .iter()
                .map(|c| c.id.len().saturating_add(32))
                .fold(0usize, usize::saturating_add)
        }
        _ => 0,
    };
    payload.saturating_add(32)
}

fn inline_shape(inline: &Inline) -> Shape {
    let children = match inline {
        Inline::Emph(xs)
        | Inline::Strong(xs)
        | Inline::Underline(xs)
        | Inline::Strikeout(xs)
        | Inline::Superscript(xs)
        | Inline::Subscript(xs)
        | Inline::SmallCaps(xs)
        | Inline::Quoted(_, xs) => shapes(xs.iter().map(inline_shape)),
        Inline::Cite(b) => {
            let (_, xs) = &**b;
            shapes(xs.iter().map(inline_shape))
        }
        Inline::Link(b) | Inline::Image(b) => {
            let (_, xs, _) = &**b;
            shapes(xs.iter().map(inline_shape))
        }
        Inline::Span(b) => {
            let (_, xs) = &**b;
            shapes(xs.iter().map(inline_shape))
        }
        Inline::Note(blocks) => shapes(blocks.iter().map(block_shape)),
        _ => Shape::default(),
    };
    children.enclose(1, inline_weight(inline))
}

fn block_shape(block: &Block) -> Shape {
    let blocks = |blocks: &[Block]| shapes(blocks.iter().map(block_shape));
    let inlines = |xs: &[Inline]| shapes(xs.iter().map(inline_shape));
    let (children, payload) = match block {
        Block::Plain(xs) | Block::Para(xs) => (inlines(xs), 0),
        Block::Header(b) => {
            let (_, attr, xs) = &**b;
            (inlines(xs), attr_weight(attr))
        }
        Block::LineBlock(lines) => (shapes(lines.iter().map(|line| inlines(line))), 0),
        Block::Div(b) => {
            let (attr, xs) = &**b;
            (blocks(xs), attr_weight(attr))
        }
        Block::BlockQuote(xs) => (blocks(xs), 0),
        Block::Figure(b) => {
            let (attr, caption, xs) = &**b;
            let mut shape = blocks(&caption.long);
            shape.add(blocks(xs));
            (shape, attr_weight(attr))
        }
        Block::BulletList(items) => (
            shapes(items.iter().map(|item| blocks(item).enclose(0, 32))),
            0,
        ),
        Block::OrderedList(b) => {
            let (_, items) = &**b;
            (
                shapes(items.iter().map(|item| blocks(item).enclose(0, 32))),
                0,
            )
        }
        Block::DefinitionList(items) => (
            shapes(items.iter().map(|(term, definitions)| {
                let mut shape = inlines(term);
                shape.add(shapes(definitions.iter().map(|item| blocks(item))));
                shape.enclose(0, 32)
            })),
            0,
        ),
        Block::Table(table) => {
            let mut shape = blocks(&table.caption.long);
            let mut push_rows = |rows: &[Row]| {
                for row in rows {
                    shape.add(
                        Shape::default().enclose(0, attr_weight(&row.attr).saturating_add(32)),
                    );
                    for cell in &row.cells {
                        shape.add(
                            blocks(&cell.content)
                                .enclose(0, attr_weight(&cell.attr).saturating_add(32)),
                        );
                    }
                }
            };
            push_rows(&table.head.rows);
            for body in &table.bodies {
                push_rows(&body.head);
                push_rows(&body.body);
            }
            push_rows(&table.foot.rows);
            (
                shape,
                attr_weight(&table.attr).saturating_add(table.col_specs.len().saturating_mul(32)),
            )
        }
        Block::CodeBlock(b) => {
            let (attr, text) = &**b;
            (
                Shape::default(),
                attr_weight(attr).saturating_add(text.len()),
            )
        }
        Block::RawBlock(b) => {
            let (format, text) = &**b;
            (Shape::default(), format.0.len().saturating_add(text.len()))
        }
        _ => (Shape::default(), 0),
    };
    children.enclose(1, payload.saturating_add(32))
}

pub(super) fn inline_text(text: &str) -> Flow {
    let mut out = Flow::new();
    let mut start = 0;
    let mut space = false;
    for (end, c) in text.char_indices() {
        if c.is_whitespace()
            && c != '\u{a0}'
            && c != '\u{200a}'
            && c != '\u{2000}'
            && c != '\u{2001}'
        {
            if start < end {
                out.push(Item::Inline(Inline::Str(weavon_core::shared::text_from(
                    weavon_core::shared::str_range(text, start, end),
                ))));
            }
            if !space {
                out.push(Item::Inline(Inline::Space));
            }
            space = true;
            start = end + c.len_utf8();
        } else {
            space = false;
        }
    }
    if start < text.len() {
        out.push(Item::Inline(Inline::Str(weavon_core::shared::text_from(
            weavon_core::shared::str_from(text, start),
        ))));
    }
    out
}

pub(super) fn finish(flow: Flow) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut content = Vec::new();
    for item in flow.items {
        match item {
            Item::Inline(inline) => content.push(inline),
            Item::Paragraph => flush(&mut blocks, &mut content),
            Item::Block(block) => {
                flush(&mut blocks, &mut content);
                blocks.push(block);
            }
        }
    }
    flush(&mut blocks, &mut content);
    blocks
}

fn flush(blocks: &mut Vec<Block>, inlines: &mut Vec<Inline>) {
    let text = normalize(std::mem::take(inlines), true);
    if !text.is_empty() {
        blocks.push(Block::Para(text));
    }
}

pub(super) fn inlines(flow: Flow, trim: bool) -> Vec<Inline> {
    normalize(
        flow.items
            .into_iter()
            .flat_map(|item| match item {
                Item::Inline(inline) => vec![inline],
                Item::Paragraph => vec![Inline::Space],
                Item::Block(Block::Plain(inlines) | Block::Para(inlines)) => inlines,
                Item::Block(Block::Header(b)) => b.2,
                Item::Block(_) => Vec::new(),
            })
            .collect(),
        trim,
    )
}

fn normalize(inlines: Vec<Inline>, trim: bool) -> Vec<Inline> {
    let mut out = Vec::new();
    for i in inlines {
        match (out.last_mut(), i) {
            (Some(Inline::Str(last)), Inline::Str(text)) => last.push_str(&text),
            (Some(Inline::Space), Inline::Space) => {}
            (None, Inline::Space | Inline::SoftBreak) if trim => {}
            (Some(Inline::Emph(last)), Inline::Emph(more))
            | (Some(Inline::Underline(last)), Inline::Underline(more))
            | (Some(Inline::Strong(last)), Inline::Strong(more))
            | (Some(Inline::Subscript(last)), Inline::Subscript(more))
            | (Some(Inline::Superscript(last)), Inline::Superscript(more))
            | (Some(Inline::Strikeout(last)), Inline::Strikeout(more)) => last.extend(more),
            (_, i) => out.push(i),
        }
    }
    if trim {
        while matches!(out.last(), Some(Inline::Space | Inline::SoftBreak)) {
            out.pop();
        }
    }
    out
}

pub(super) fn wrap(flow: Flow, mut wrapper: impl FnMut(Vec<Inline>) -> Inline) -> Flow {
    wrap_dyn(flow, &mut wrapper)
}

#[inline(never)]
fn wrap_dyn(flow: Flow, wrapper: &mut dyn FnMut(Vec<Inline>) -> Inline) -> Flow {
    let mut out = Flow {
        items: Vec::new(),
        shape: flow.shape,
    };
    let mut wrapped = false;
    let mut wrap_run = |run: Vec<Inline>, shape: &mut Shape| {
        wrapped = true;
        let inline = wrapper(run);
        shape.weight = shape
            .weight
            .saturating_add(inline_weight(&inline))
            .saturating_add(32);
        inline
    };
    let mut items = flow.items;
    if let [Item::Block(Block::Header(..))] = items.as_slice()
        && let Some(Item::Block(Block::Header(b))) = items.pop()
    {
        let (level, attr, text) = *b;
        let inline = wrap_run(text, &mut out.shape);
        out.items
            .push(Item::Block(Block::header(level, attr, vec![inline])));
    } else {
        let has_boundary = items.iter().any(|item| !matches!(item, Item::Inline(_)));
        let mut run = Vec::new();
        let mut flush = |out: &mut Flow, run: &mut Vec<Inline>| {
            let keep = run
                .iter()
                .any(|inline| !matches!(inline, Inline::SoftBreak | Inline::Space))
                || (!has_boundary && run.iter().any(|inline| matches!(inline, Inline::Space)));
            if keep {
                let inline = wrap_run(normalize(std::mem::take(run), false), &mut out.shape);
                out.items.push(Item::Inline(inline));
            } else {
                run.clear();
            }
        };
        for item in items {
            match item {
                Item::Inline(inline) => run.push(inline),
                boundary => {
                    flush(&mut out, &mut run);
                    out.items.push(boundary);
                }
            }
        }
        flush(&mut out, &mut run);
    }
    if wrapped {
        out.shape.depth = out.shape.depth.saturating_add(1);
    }
    out
}

pub(super) fn style(name: &str, xs: Vec<Inline>) -> Inline {
    weavon_ast::match_name! { name,
        "emph" => Inline::Emph(xs),
        "strong" => Inline::Strong(xs),
        "underline" => Inline::Underline(xs),
        "strike" => Inline::Strikeout(xs),
        "sub" => Inline::Subscript(xs),
        "super" => Inline::Superscript(xs),
        "smallcaps" => Inline::SmallCaps(xs),
        "highlight" => Inline::span(
            Attr::new("", vec![weavon_core::shared::text_from("mark")], vec![]),
            xs,
        ),
        "linebreak" => Inline::LineBreak,
        _ => Inline::span(Attr::default(), xs),
    }
}

pub(super) fn raw(lang: &str, text: &str, block: bool) -> Item {
    let classes = if lang.is_empty() {
        vec![]
    } else {
        vec![weavon_core::shared::text_from(lang)]
    };
    let attr = Attr::new("", classes, vec![]);
    if block {
        let margin = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                line.bytes()
                    .take_while(|b| matches!(*b, b' ' | b'\t'))
                    .count()
            })
            .min()
            .unwrap_or(0);
        let text = text
            .split('\n')
            .map(|line| line.get(margin..).unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        Item::Block(Block::code_block(
            attr,
            weavon_core::shared::text_owned(text),
        ))
    } else {
        Item::Inline(Inline::code(attr, weavon_core::shared::text_from(text)))
    }
}

pub(super) fn citation(id: &str, mode: CitationMode, _supplement: Vec<Inline>) -> Inline {
    Inline::cite(
        vec![Citation {
            id: weavon_core::shared::text_from(id),
            prefix: vec![],
            suffix: vec![],
            mode,
            note_num: 0,
            hash: 0,
        }],
        vec![Inline::Str(weavon_core::shared::text_owned(
            weavon_data::concat3("[", id, "]"),
        ))],
    )
}

pub(super) fn reference(id: &str, supplement: Vec<Inline>) -> Inline {
    Inline::link(
        Attr::new(
            "",
            vec![weavon_core::shared::text_from("typst-ref")],
            vec![],
        ),
        supplement,
        Target::new(weavon_data::concat2("#", id), ""),
    )
}

pub(super) fn remove_east_asian_breaks(flow: &mut Flow) {
    let mut omit = vec![false; flow.items.len()];
    for (index, part) in flow.items.windows(3).enumerate() {
        if let [
            Item::Inline(Inline::Str(left)),
            Item::Inline(Inline::SoftBreak),
            Item::Inline(Inline::Str(right)),
        ] = part
        {
            *omit.at_mut(index + 1) = left
                .chars()
                .next_back()
                .is_some_and(crate::writer::east_asian)
                && right.chars().next().is_some_and(crate::writer::east_asian);
        }
    }
    let mut index = 0;
    flow.items.retain(|_| {
        let keep = !omit.copy_at(index);
        index += 1;
        keep
    });
}

fn first<'a>(element: &Element<'a>) -> Value<'a> {
    element.pos.first().cloned().unwrap_or(Value::None)
}

fn body<'a>(element: &Element<'a>) -> Value<'a> {
    element.pos.last().cloned().unwrap_or(Value::None)
}

fn setting<'a>(
    element: &Element<'a>,
    defaults: Option<&Scope<'a>>,
    key: &str,
) -> Option<Value<'a>> {
    element
        .named
        .get(key)
        .or_else(|| defaults?.get(key))
        .cloned()
}

fn inline(x: Inline) -> Flow {
    Flow::from([Item::Inline(x)])
}

fn block(x: Block) -> Flow {
    Flow::from([Item::Block(x)])
}

impl<'a> Evaluator<'a, '_> {
    pub(super) fn content(&mut self, value: Value<'a>, depth: usize, pos: usize) -> Result<Flow> {
        if depth == 0 {
            return Err(crate::BoxError::from(
                self.fail(pos, "The Typst content is nested too deeply."),
            ));
        }
        Ok(match value {
            Value::None | Value::Bool(_) | Value::Function(_) => Flow::new(),
            Value::Content(content) => match Rc::try_unwrap(content) {
                Ok(content) => content,
                Err(content) => {
                    self.spend(content.weight(), pos)?;
                    content.as_ref().clone()
                }
            },
            Value::Element(element) => self.element(&element, depth, pos)?,
            Value::Text(text) => {
                self.spend(text.len(), pos)?;
                inline_text(&text)
            }
            Value::Number(_, _) | Value::Float(_) => inline_text(&self.text(&value, pos)?),
            Value::Label(id) => Flow::from([Item::Inline(Inline::span(
                Attr::new(id.as_ref(), vec![], vec![]),
                vec![],
            ))]),
            Value::Builtin(name) if name.starts_with("sym.") || name.starts_with("emoji.") => {
                let symbol = symbols::lookup(&name).ok_or_else(|| {
                    self.fail(
                        pos,
                        &weavon_data::wrap_debug_str("Symbol ", &name, " not found"),
                    )
                })?;
                Flow::from([Item::Inline(Inline::Str(weavon_core::shared::text_from(
                    symbol,
                )))])
            }
            _ => Flow::new(),
        })
    }

    pub(super) fn document(&mut self, named: &Scope<'a>, depth: usize, pos: usize) -> Result<()> {
        for (key, val) in named {
            let value = weavon_ast::match_name! { key.as_ref(),
                "title" | "date" => {
                    MetaValue::MetaInlines(inlines(self.content(val.clone(), depth, pos)?, true))
                },
                "author" | "keywords" => {
                    let values = match val {
                        Value::Array(values) => values.as_slice(),
                        _ => std::slice::from_ref(val),
                    };
                    let mut list = Vec::new();
                    for val in values {
                        list.push(MetaValue::MetaInlines(inlines(
                            self.content(val.clone(), depth, pos)?,
                            true,
                        )));
                    }
                    MetaValue::MetaList(list)
                },
                _ => continue,
            };
            self.meta
                .0
                .insert(weavon_core::shared::text_owned(key.to_string()), value);
        }
        Ok(())
    }

    fn element(&mut self, element: &Element<'a>, depth: usize, pos: usize) -> Result<Flow> {
        if depth == 0 {
            return Err(crate::BoxError::from(
                self.fail(pos, "The Typst content is nested too deeply."),
            ));
        }
        let depth = depth - 1;
        let name = element.name.as_str();
        if weavon_ast::is_name!(
            name,
            "emph"
                | "strong"
                | "underline"
                | "strike"
                | "sub"
                | "super"
                | "smallcaps"
                | "highlight"
        ) {
            let body = element.pos.last().cloned().unwrap_or(Value::None);
            let mut flow = self.content(body, depth, pos)?;
            if matches!(flow.last(), Some(Item::Inline(Inline::SoftBreak))) {
                flow.pop();
            }
            return Ok(wrap(flow, |xs| style(name, xs)));
        }
        self.element_other(element, depth, pos)
    }

    fn element_other(&mut self, element: &Element<'a>, depth: usize, pos: usize) -> Result<Flow> {
        let name = element.name.as_str();
        let settings = self.settings.get(name).cloned();
        let defaults = settings.as_deref();
        Ok(weavon_ast::match_name! { name,
            "parbreak" => Flow::from([Item::Paragraph]),
            "linebreak" => inline(Inline::LineBreak),
            "divider" | "line" => block(Block::HorizontalRule),
            "pagebreak" => block(Block::div(
                Attr::new(
                    "",
                    vec![weavon_core::shared::text_from("page-break")],
                    vec![(
                        weavon_core::shared::text_from("wrapper"),
                        weavon_core::shared::text_from("1"),
                    )],
                ),
                vec![Block::HorizontalRule],
            )),
            "heading" => {
                let level = setting(element, defaults, "level")
                    .and_then(|v| v.number())
                    .unwrap_or(1.);
                let offset = setting(element, defaults, "offset")
                    .and_then(|v| v.number())
                    .unwrap_or(0.);
                block(Block::header(
                    (level + offset) as i64,
                    Attr::default(),
                    inlines(self.content(body(element), depth, pos)?, true),
                ))
            },
            "title" => {
                if !element.pos.is_empty() {
                    let title = inlines(self.content(body(element), depth, pos)?, true);
                    self.meta.0.insert(
                        weavon_core::shared::text_from("title"),
                        MetaValue::MetaInlines(title),
                    );
                }
                Flow::new()
            },
            "text" => self.text_element(element, defaults, depth, pos)?,
            "link" => self.link_element(element, depth, pos)?,
            "ref" => {
                let supp = setting(element, defaults, "supplement").unwrap_or(Value::None);
                inline(reference(
                    &self.text(&first(element), pos)?,
                    inlines(self.content(supp, depth, pos)?, true),
                ))
            },
            "cite" => self.cite_element(element, defaults, pos)?,
            "bibliography" => self.bibliography_element(element, defaults, depth, pos)?,
            "raw" => {
                let lang = setting(element, defaults, "lang")
                    .map(|v| self.text(&v, pos))
                    .transpose()?
                    .unwrap_or_default();
                let block = matches!(setting(element, defaults, "block"), Some(Value::Bool(true)));
                Flow::from([raw(&lang, &self.text(&first(element), pos)?, block)])
            },
            "quote" => self.quote_element(element, defaults, depth, pos)?,
            "footnote" => inline(Inline::Note(finish(self.content(
                body(element),
                depth,
                pos,
            )?))),
            "image" => self.image_element(element, defaults, depth, pos)?,
            "figure" => self.figure_element(element, defaults, depth, pos)?,
            "box" | "align" | "rotate" => self.box_element(element, defaults, depth, pos)?,
            "block" => {
                let mut result = Flow::from([Item::Paragraph]);
                result.append(self.content(body(element), depth, pos)?);
                result.push(Item::Paragraph);
                result
            },
            "columns" | "rect" | "circle" | "square" => {
                self.columns_element(element, depth, pos)?
            },
            "lower" | "upper" => self.case_element(element, depth, pos)?,
            "label" => inline(Inline::span(
                Attr::new(self.text(&first(element), pos)?, vec![], vec![]),
                vec![],
            )),
            "table" | "grid" => {
                let cols = setting(element, defaults, "columns");
                let align = setting(element, defaults, "align");
                block(Block::Table(Box::new(
                    self.table(element, cols, align, depth, pos)?,
                )))
            },
            "list" | "enum" => self.list_element(element, defaults, depth, pos)?,
            "terms" => self.terms_element(element, depth, pos)?,
            "pad" | "place" | "par" => self.content(body(element), depth, pos)?,
            _ => Flow::new(),
        })
    }

    pub(super) fn list_attr(
        &mut self,
        args: Option<&Scope<'a>>,
        defaults: Option<&Scope<'a>>,
        pos: usize,
    ) -> Result<ListAttributes> {
        let mut attr = ListAttributes::default();
        {
            let setting = |key| {
                args.and_then(|args| args.get(key))
                    .or_else(|| defaults.and_then(|args| args.get(key)))
            };
            if let Some(start) = setting("start").and_then(Value::number) {
                attr.start = start as i64;
            }
            if let Some(value) = setting("numbering") {
                let pattern = self.text(value, pos)?;
                attr.style = match pattern
                    .find(['a', 'A', 'i', 'I'])
                    .and_then(|n| pattern.as_bytes().get(n))
                {
                    Some(b'a') => ListNumberStyle::LowerAlpha,
                    Some(b'A') => ListNumberStyle::UpperAlpha,
                    Some(b'i') => ListNumberStyle::LowerRoman,
                    Some(b'I') => ListNumberStyle::UpperRoman,
                    _ => ListNumberStyle::Decimal,
                };
                attr.delim = if pattern.starts_with('(') {
                    ListNumberDelim::TwoParens
                } else if pattern.ends_with(')') {
                    ListNumberDelim::OneParen
                } else {
                    ListNumberDelim::Period
                };
            }
        }
        Ok(attr)
    }
}
