use std::collections::BTreeMap;
use std::sync::OnceLock;
use weavon_ast::slicing::EditExt as _;

use crate::CrateResult as Result;
use weavon_archive::xml::{XmlBudget, XmlElement, XmlNode, XmlOptions};
use weavon_ast::SortCold as _;
use weavon_ast::*;
use weavon_core::{Context, Error, ReaderOptions, Sources};

#[derive(Clone, Copy)]
enum Kind {
    Root,
    Block,
    Inline,
    Literal,
    Meta,
    Entry,
    Structure(&'static [&'static str]),
    Caption,
    Figure,
    Item,
    Cite,
}

enum Value {
    Block(Block),
    Inline(Inline),
    Text(Text),
    Meta(MetaValue),
    Entry(Box<(Text, MetaValue)>),
    Part(Box<(String, Vec<Value>)>),
    Caption(Box<Caption>),
    Citation(Box<Citation>),
    Column(ColSpec),
    Row(Box<Row>),
    Cell(Box<Cell>),
    TableBody(Box<TableBody>),
}

enum Task<'a> {
    Visit(&'a XmlNode, Kind, usize),
    Finish(&'a XmlElement, usize),
}

pub(crate) fn read(sources: &Sources, _: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
    let maximum = context.limits.max_input_size;
    let size = sources.0.iter().try_fold(0u64, |total, source| {
        let length = source.text.len() as u64;
        total.checked_add(length).filter(|&sum| sum <= maximum)
    });
    if size.is_none() {
        return Err(crate::BoxError::from(error(
            "The input exceeds the size limit.",
        )));
    }
    let depth = context.limits.max_nesting_depth;
    let mut xml_budget = XmlBudget::for_document(context);
    // XML containers such as list items and table rows add markup levels.
    xml_budget.limits.max_depth = depth.saturating_mul(6).saturating_add(3);
    let mut doc = Pandoc::default();
    let mut count_budget = xml_budget.nodes_left();
    for source in &sources.0 {
        let fragment = xml_budget
            .parse_fragment(&source.text, XmlOptions::default())
            .map_err(|cause| {
                cause
                    .native_refusal("Pandoc XML")
                    .unwrap_or_else(|| error(cause.format_pandoc()))
            })?;
        let result = decode(&fragment.nodes, depth, &mut count_budget);
        drop_nodes(fragment.nodes);
        for value in result? {
            match value {
                Value::Block(block) => doc.blocks.push(block),
                Value::Part(p) if p.0 == "Pandoc" => {
                    for value in p.1 {
                        match value {
                            Value::Part(p) if p.0 == "meta" => doc.meta.0.extend(entries_map(p.1)?),
                            Value::Part(p) if p.0 == "blocks" => doc.blocks.extend(blocks(p.1)?),
                            _ => {
                                return Err(crate::BoxError::from(error(
                                    "unexpected content in Pandoc",
                                )));
                            }
                        }
                    }
                }
                _ => {
                    return Err(crate::BoxError::from(error(
                        "unexpected content in blocks context",
                    )));
                }
            }
        }
    }
    Ok(doc)
}

fn drop_nodes(mut nodes: Vec<XmlNode>) {
    while let Some(node) = nodes.pop() {
        if let XmlNode::Element(mut element) = node {
            nodes.append(&mut element.children);
        }
    }
}

#[cold]
#[inline(never)]
fn error_str(message: &str) -> Error {
    Error::Xml {
        file: Text::default(),
        message: weavon_core::shared::text_from(message),
    }
}

fn error(message: impl AsRef<str>) -> Error {
    error_str(message.as_ref())
}

fn decode(nodes: &[XmlNode], max_depth: usize, budget: &mut usize) -> Result<Vec<Value>> {
    let mut tasks: Vec<_> = nodes
        .iter()
        .rev()
        .map(|node| Task::Visit(node, Kind::Root, 0))
        .collect();
    let mut values = Vec::new();
    while let Some(task) = tasks.pop() {
        match task {
            Task::Visit(XmlNode::Text(text), kind, depth) => match kind {
                Kind::Literal => values.push(Value::Text(text.clone())),
                Kind::Inline | Kind::Cite => {
                    if !text.is_empty() && depth >= max_depth {
                        return Err(crate::BoxError::from(error(
                            "the document is nested too deeply",
                        )));
                    }
                    tokenize(text, &mut values, budget)?;
                }
                _ if text.trim().is_empty() => {}
                _ => {
                    return Err(crate::BoxError::from(error(
                        "non-space characters out of inline context",
                    )));
                }
            },
            Task::Visit(XmlNode::Element(element), kind, depth) => {
                let name = element.name.local.as_str();
                let entry = lookup_element(name);
                let cat = entry.and_then(|(c, _)| category_from_byte(c));
                let increment = matches!(cat, Some(Kind::Block | Kind::Inline | Kind::Meta));
                let depth = depth + usize::from(increment);
                if depth > max_depth {
                    return Err(crate::BoxError::from(error(
                        "the document is nested too deeply",
                    )));
                }
                let children = child_kind(kind, name, cat, entry.map_or(b'0', |(_, c)| c))?;
                if matches!(name, "Str" | "MetaBool") {
                    values.extend(build(element, Vec::new(), budget)?);
                    continue;
                }
                tasks.push(Task::Finish(element, values.len()));
                tasks.extend(
                    element
                        .children
                        .iter()
                        .rev()
                        .map(|node| Task::Visit(node, children, depth)),
                );
            }
            Task::Finish(element, index) => {
                let children = values.split_from(index);
                values.extend(build(element, children, budget)?);
            }
        }
    }
    Ok(values)
}

fn category_table() -> &'static [(&'static str, u8, u8)] {
    static TABLE: OnceLock<Vec<(&'static str, u8, u8)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut entries = Vec::new();
        for line in weavon_data::cold::get(weavon_data::cold::XML_READ_CATEGORY).lines() {
            if let Some((key, val)) = line.split_once('\t') {
                let bytes = val.as_bytes();
                let cat = bytes.first().copied().unwrap_or(0);
                let child = bytes.get(1).copied().unwrap_or(b'0');
                entries.push((key, cat, child));
            }
        }
        entries.sort_cold_by(|a, b| a.0.cmp(b.0));
        entries.dedup_by(|a, b| a.0 == b.0);
        entries
    })
}

fn lookup_element(name: &str) -> Option<(u8, u8)> {
    let table = category_table();
    let idx = table.binary_search_by_key(&name, |&(k, _, _)| k).ok()?;
    table.get(idx).map(|&(_, cat, child)| (cat, child))
}

fn category_from_byte(cat: u8) -> Option<Kind> {
    Some(match cat {
        b'B' => Kind::Block,
        b'I' => Kind::Inline,
        b'M' => Kind::Meta,
        b'E' => Kind::Entry,
        b'R' => Kind::Root,
        b'C' => Kind::Caption,
        b'T' => Kind::Cite,
        b'S' => Kind::Structure(&[]),
        _ => return None,
    })
}

fn child_kind(parent: Kind, name: &str, cat: Option<Kind>, code: u8) -> Result<Kind> {
    let allowed = match parent {
        Kind::Structure(names) => names.contains(&name),
        Kind::Block => matches!(cat, Some(Kind::Block)),
        Kind::Inline => matches!(cat, Some(Kind::Inline)),
        Kind::Meta => matches!(cat, Some(Kind::Meta)),
        Kind::Entry => name == "entry",
        Kind::Root => matches!(cat, Some(Kind::Block | Kind::Root)),
        Kind::Caption => name == "ShortCaption" || matches!(cat, Some(Kind::Block)),
        Kind::Figure => name == "Caption" || matches!(cat, Some(Kind::Block)),
        Kind::Item => matches!(name, "term" | "def") || matches!(cat, Some(Kind::Block)),
        Kind::Cite => name == "citations" || matches!(cat, Some(Kind::Inline)),
        Kind::Literal => false,
    };
    if !allowed {
        let label = match parent {
            Kind::Inline | Kind::Cite => "inline context",
            Kind::Meta | Kind::Entry => "metadata",
            Kind::Literal => "literal text",
            _ => "blocks context",
        };
        let mut msg = weavon_data::wrap_debug_str("unexpected element ", name, " in ");
        msg.push_str(label);
        return Err(crate::BoxError::from(error(msg)));
    }
    Ok(match code {
        b'I' => Kind::Inline,
        b'L' => Kind::Literal,
        b'B' => Kind::Block,
        b'M' => Kind::Meta,
        b'E' => Kind::Entry,
        b'C' => Kind::Caption,
        b'F' => Kind::Figure,
        b'T' => Kind::Cite,
        b'1' => Kind::Structure(&["meta", "blocks"]),
        b'2' => Kind::Structure(&["line"]),
        b'3' => Kind::Structure(&["item"]),
        b'4' => Kind::Item,
        b'5' => Kind::Structure(&["Caption", "colspecs", "TableHead", "TableBody", "TableFoot"]),
        b'6' => Kind::Structure(&["ColSpec"]),
        b'7' => Kind::Structure(&["Row"]),
        b'8' => Kind::Structure(&["header", "body"]),
        b'9' => Kind::Structure(&["Citation"]),
        b'a' => Kind::Structure(&["Cell"]),
        b'b' => Kind::Structure(&["prefix", "suffix"]),
        _ => Kind::Structure(&[]),
    })
}

fn charge(budget: &mut usize, count: usize) -> Result<()> {
    *budget = budget
        .checked_sub(count)
        .ok_or_else(|| error("The XML node limit was exceeded."))?;
    Ok(())
}

fn inline_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn tokenize(text: &str, values: &mut Vec<Value>, budget: &mut usize) -> Result<()> {
    let mut start = 0;
    let mut whitespace = text.chars().next().is_some_and(inline_whitespace);
    let mut newline = false;
    for (i, c) in text.char_indices() {
        if inline_whitespace(c) != whitespace {
            charge(budget, 1)?;
            values.push(Value::Inline(token(
                weavon_core::shared::str_range(text, start, i),
                whitespace,
                newline,
            )));
            start = i;
            whitespace = !whitespace;
            newline = false;
        }
        newline |= matches!(c, '\r' | '\n');
    }
    if start < text.len() {
        charge(budget, 1)?;
        values.push(Value::Inline(token(
            weavon_core::shared::str_from(text, start),
            whitespace,
            newline,
        )));
    }
    Ok(())
}

fn token(text: &str, whitespace: bool, newline: bool) -> Inline {
    match (whitespace, newline) {
        (true, true) => Inline::SoftBreak,
        (true, false) => Inline::Space,
        _ => Inline::Str(weavon_core::shared::text_from(text)),
    }
}

fn attrs(element: &XmlElement, fields: &[&str]) -> Attr {
    Attr::new(
        get(element, "id"),
        get(element, "class")
            .split_whitespace()
            .map(Text::new)
            .collect(),
        element
            .attrs
            .iter()
            .filter(|(name, _)| {
                !matches!(name.local.as_str(), "id" | "class")
                    && !fields.contains(&name.local.as_str())
            })
            .map(|(name, value)| {
                (
                    name.prefix.as_ref().map_or_else(
                        || name.local.clone(),
                        |p| {
                            weavon_core::shared::text_owned(weavon_data::concat3(
                                p,
                                ":",
                                &(name.local),
                            ))
                        },
                    ),
                    value.clone(),
                )
            })
            .collect(),
    )
}

fn get<'a>(element: &'a XmlElement, key: &str) -> &'a str {
    element.attr_unqualified(key).unwrap_or_default()
}

fn number(element: &XmlElement, key: &str, default: i64) -> i64 {
    get(element, key).parse().unwrap_or(default)
}

fn align(element: &XmlElement) -> Alignment {
    weavon_ast::match_name! { get(element, "alignment"),
        "AlignLeft" => Alignment::AlignLeft,
        "AlignRight" => Alignment::AlignRight,
        "AlignCenter" => Alignment::AlignCenter,
        _ => Alignment::AlignDefault,
    }
}

fn list_attrs(element: &XmlElement) -> ListAttributes {
    ListAttributes {
        start: number(element, "start", 1),
        style: weavon_ast::match_name! { get(element, "number-style"),
            "Example" => ListNumberStyle::Example,
            "Decimal" => ListNumberStyle::Decimal,
            "LowerRoman" => ListNumberStyle::LowerRoman,
            "UpperRoman" => ListNumberStyle::UpperRoman,
            "LowerAlpha" => ListNumberStyle::LowerAlpha,
            "UpperAlpha" => ListNumberStyle::UpperAlpha,
            _ => ListNumberStyle::DefaultStyle,
        },
        delim: weavon_ast::match_name! { get(element, "number-delim"),
            "Period" => ListNumberDelim::Period,
            "OneParen" => ListNumberDelim::OneParen,
            "TwoParens" => ListNumberDelim::TwoParens,
            _ => ListNumberDelim::DefaultDelim,
        },
    }
}

#[cold]
#[inline(never)]
fn expected_err(kind: &str) -> Error {
    error_str(&weavon_data::concat2("expected ", kind))
}

fn collect<T>(
    values: Vec<Value>,
    kind: &str,
    extract: impl Fn(Value) -> Option<T>,
) -> Result<Vec<T>> {
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        match extract(value) {
            Some(item) => out.push(item),
            None => return Err(crate::BoxError::from(expected_err(kind))),
        }
    }
    Ok(out)
}

fn blocks(values: Vec<Value>) -> Result<Vec<Block>> {
    collect(values, "blocks", |value| {
        if let Value::Block(block) = value {
            Some(block)
        } else {
            None
        }
    })
}

fn inlines(values: Vec<Value>) -> Result<Vec<Inline>> {
    collect(values, "inlines", |value| {
        if let Value::Inline(inline) = value {
            Some(inline)
        } else {
            None
        }
    })
}

fn text(values: Vec<Value>) -> Result<Text> {
    let mut out = Text::default();
    for value in values {
        if let Value::Text(text) = value {
            out.push_str(&text);
        } else {
            return Err(crate::BoxError::from(error("expected text")));
        }
    }
    Ok(out)
}

fn entries_map(values: Vec<Value>) -> Result<BTreeMap<Text, MetaValue>> {
    let pairs = collect(values, "metadata entries", |value| {
        if let Value::Entry(pair) = value {
            Some(*pair)
        } else {
            None
        }
    })?;
    let mut map = BTreeMap::new();
    for (key, meta) in pairs {
        map.insert(key, meta);
    }
    Ok(map)
}

fn part(value: Value, name: &str) -> Result<Vec<Value>> {
    match value {
        Value::Part(p) if p.0 == name => Ok(p.1),
        _ => Err(crate::BoxError::from(error(weavon_data::concat2(
            "expected ",
            name,
        )))),
    }
}

fn rows(values: Vec<Value>) -> Result<Vec<Row>> {
    collect(values, "rows", |value| {
        if let Value::Row(row) = value {
            Some(*row)
        } else {
            None
        }
    })
}

fn build(element: &XmlElement, mut children: Vec<Value>, budget: &mut usize) -> Result<Vec<Value>> {
    let name = element.name.local.as_str();
    let raw = || Format::new(get(element, "format"));
    charge(budget, 1)?;
    let value = weavon_ast::match_name! { name,
        "Plain" => Value::Block(Block::Plain(inlines(children)?)),
        "Para" => Value::Block(Block::Para(inlines(children)?)),
        "Header" => Value::Block(Block::header(
            number(element, "level", 1),
            attrs(element, &["level"]),
            inlines(children)?,
        )),
        "CodeBlock" => Value::Block(Block::code_block(attrs(element, &[]), text(children)?)),
        "RawBlock" => Value::Block(Block::raw_block(raw(), text(children)?)),
        "Div" => Value::Block(Block::div(attrs(element, &[]), blocks(children)?)),
        "BlockQuote" => Value::Block(Block::BlockQuote(blocks(children)?)),
        "HorizontalRule" => Value::Block(Block::HorizontalRule),
        "LineBlock" => {
            let mut lines = Vec::with_capacity(children.len());
            for value in children {
                lines.push(inlines(part(value, "line")?)?);
            }
            Value::Block(Block::LineBlock(lines))
        },
        "BulletList" | "OrderedList" => {
            let mut items = Vec::with_capacity(children.len());
            for value in children {
                items.push(blocks(part(value, "item")?)?);
            }
            Value::Block(if name == "BulletList" {
                Block::BulletList(items)
            } else {
                Block::ordered_list(list_attrs(element), items)
            })
        },
        "DefinitionList" => definition_list(children)?,
        "Figure" => figure(element, children)?,
        "Table" => Value::Block(Block::Table(Box::new(table(element, children)?))),
        "Caption" => caption(children)?,
        "ColSpec" => Value::Column(ColSpec {
            align: align(element),
            width: match weavon_data::parse_f64(get(element, "col-width")) {
                Some(width) if width != 0.0 && width.is_finite() => ColWidth::ColWidth(width),
                _ => ColWidth::ColWidthDefault,
            },
        }),
        "Row" => Value::Row(Box::new(Row {
            attr: attrs(element, &[]),
            cells: collect(children, "cells", |value| {
                if let Value::Cell(cell) = value {
                    Some(*cell)
                } else {
                    None
                }
            })?,
        })),
        "Cell" => Value::Cell(Box::new(Cell {
            attr: attrs(element, &["alignment", "row-span", "col-span"]),
            align: align(element),
            row_span: number(element, "row-span", 1),
            col_span: number(element, "col-span", 1),
            content: blocks(children)?,
        })),
        "TableBody" => table_body(element, children)?,
        "TableHead" | "TableFoot" => {
            let attr = attrs(element, &[]);
            Value::Part(Box::new((
                name.into(),
                vec![Value::TableBody(Box::new(TableBody {
                    attr,
                    body: rows(children)?,
                    ..TableBody::default()
                }))],
            )))
        },
        "MetaMap" => Value::Meta(MetaValue::MetaMap(entries_map(children)?)),
        "MetaList" => Value::Meta(MetaValue::MetaList(collect(
            children,
            "metadata",
            |value| {
                if let Value::Meta(meta) = value {
                    Some(meta)
                } else {
                    None
                }
            },
        )?)),
        "MetaString" => Value::Meta(MetaValue::MetaString(text(children)?)),
        "MetaBool" => Value::Meta(MetaValue::MetaBool(get(element, "value") == "true")),
        "MetaBlocks" => Value::Meta(MetaValue::MetaBlocks(blocks(children)?)),
        "MetaInlines" => Value::Meta(MetaValue::MetaInlines(inlines(children)?)),
        "entry" => match children.pop() {
            Some(Value::Meta(meta)) if children.is_empty() => Value::Entry(Box::new((
                weavon_core::shared::text_from(get(element, "key")),
                meta,
            ))),
            _ => return Err(crate::BoxError::from(error("expected one metadata value"))),
        },
        "Citation" => Value::Citation(Box::new(citation(element, children)?)),
        "Space" | "SoftBreak" | "LineBreak" => {
            let inline = match name {
                "Space" => Inline::Space,
                "SoftBreak" => Inline::SoftBreak,
                _ => Inline::LineBreak,
            };
            let count = if name == "Space" {
                usize::try_from(number(element, "count", 1)).unwrap_or_default()
            } else {
                1
            };
            charge(budget, count)?;
            return Ok((0..count).map(|_| Value::Inline(inline.clone())).collect());
        },
        "Str" => Value::Inline(Inline::Str(weavon_core::shared::text_from(get(
            element, "content",
        )))),
        "Emph" => Value::Inline(Inline::Emph(inlines(children)?)),
        "Strong" => Value::Inline(Inline::Strong(inlines(children)?)),
        "Underline" => Value::Inline(Inline::Underline(inlines(children)?)),
        "Strikeout" => Value::Inline(Inline::Strikeout(inlines(children)?)),
        "Superscript" => Value::Inline(Inline::Superscript(inlines(children)?)),
        "Subscript" => Value::Inline(Inline::Subscript(inlines(children)?)),
        "SmallCaps" => Value::Inline(Inline::SmallCaps(inlines(children)?)),
        "Quoted" => Value::Inline(Inline::Quoted(
            if get(element, "quote-type") == "SingleQuote" {
                QuoteType::SingleQuote
            } else {
                QuoteType::DoubleQuote
            },
            inlines(children)?,
        )),
        "Code" => Value::Inline(Inline::code(attrs(element, &[]), text(children)?)),
        "Math" => Value::Inline(Inline::Math(
            if get(element, "math-type") == "DisplayMath" {
                MathType::DisplayMath
            } else {
                MathType::InlineMath
            },
            text(children)?,
        )),
        "RawInline" => Value::Inline(Inline::raw_inline(raw(), text(children)?)),
        "Link" | "Image" => {
            let key = if name == "Link" { "href" } else { "src" };
            let attr = attrs(element, &[key, "title"]);
            let target = Target::new(get(element, key), get(element, "title"));
            let label = inlines(children)?;
            Value::Inline(if name == "Link" {
                Inline::link(attr, label, target)
            } else {
                Inline::image(attr, label, target)
            })
        },
        "Note" => Value::Inline(Inline::Note(blocks(children)?)),
        "Span" => Value::Inline(Inline::span(attrs(element, &[]), inlines(children)?)),
        "Cite" => cite(children)?,
        _ => Value::Part(Box::new((name.into(), children))),
    };
    Ok(vec![value])
}

fn definition_list(children: Vec<Value>) -> Result<Value> {
    let mut items = Vec::with_capacity(children.len());
    for value in children {
        let mut item = part(value, "item")?.into_iter();
        let term = item
            .next()
            .map_or_else(|| Ok(Vec::new()), |value| inlines(part(value, "term")?))?;
        let mut defs = Vec::new();
        for value in item {
            defs.push(blocks(part(value, "def")?)?);
        }
        items.push((term, defs));
    }
    Ok(Value::Block(Block::DefinitionList(items)))
}

fn figure(element: &XmlElement, mut children: Vec<Value>) -> Result<Value> {
    let caption = if matches!(children.first(), Some(Value::Caption(_))) {
        match children.remove_at(0) {
            Value::Caption(caption) => *caption,
            _ => return Err(crate::BoxError::from(error("expected a caption"))),
        }
    } else {
        Caption::default()
    };
    Ok(Value::Block(Block::figure(
        attrs(element, &[]),
        caption,
        blocks(children)?,
    )))
}

fn caption(mut children: Vec<Value>) -> Result<Value> {
    let short = if matches!(children.first(), Some(Value::Part(p)) if p.0 == "ShortCaption") {
        Some(inlines(part(children.remove_at(0), "ShortCaption")?)?)
    } else {
        None
    };
    Ok(Value::Caption(Box::new(Caption {
        short,
        long: blocks(children)?,
    })))
}

fn table_body(element: &XmlElement, children: Vec<Value>) -> Result<Value> {
    let mut head = Vec::new();
    let mut body = Vec::new();
    for value in children {
        match value {
            Value::Part(p) if p.0 == "header" => head = rows(p.1)?,
            Value::Part(p) if p.0 == "body" => body = rows(p.1)?,
            _ => return Err(crate::BoxError::from(error("expected table body rows"))),
        }
    }
    Ok(Value::TableBody(Box::new(TableBody {
        attr: attrs(element, &["row-head-columns"]),
        row_head_columns: number(element, "row-head-columns", 0),
        head,
        body,
    })))
}

fn cite(mut children: Vec<Value>) -> Result<Value> {
    let cites = if matches!(children.first(), Some(Value::Part(p)) if p.0 == "citations") {
        collect(
            part(children.remove_at(0), "citations")?,
            "citations",
            |value| {
                if let Value::Citation(cite) = value {
                    Some(*cite)
                } else {
                    None
                }
            },
        )?
    } else {
        Vec::new()
    };
    Ok(Value::Inline(Inline::cite(cites, inlines(children)?)))
}

fn citation(element: &XmlElement, children: Vec<Value>) -> Result<Citation> {
    let mut prefix = Vec::new();
    let mut suffix = Vec::new();
    for value in children {
        match value {
            Value::Part(p) if p.0 == "prefix" => prefix = inlines(p.1)?,
            Value::Part(p) if p.0 == "suffix" => suffix = inlines(p.1)?,
            _ => {
                return Err(crate::BoxError::from(error(
                    "expected a citation prefix or suffix",
                )));
            }
        }
    }
    Ok(Citation {
        id: weavon_core::shared::text_from(get(element, "id")),
        mode: match get(element, "mode") {
            "AuthorInText" => CitationMode::AuthorInText,
            "SuppressAuthor" => CitationMode::SuppressAuthor,
            _ => CitationMode::NormalCitation,
        },
        note_num: number(element, "note-num", 0),
        hash: number(element, "hash", 0),
        prefix,
        suffix,
    })
}

fn table(element: &XmlElement, children: Vec<Value>) -> Result<Table> {
    let mut table = Table {
        attr: attrs(element, &[]),
        ..Table::default()
    };
    for value in children {
        match value {
            Value::Caption(caption) => table.caption = *caption,
            Value::Part(p) if p.0 == "colspecs" => {
                table.col_specs = collect(p.1, "column specifications", |value| {
                    if let Value::Column(col) = value {
                        Some(col)
                    } else {
                        None
                    }
                })?;
            }
            Value::Part(mut p) if matches!(p.0.as_str(), "TableHead" | "TableFoot") => {
                let Some(Value::TableBody(section)) = p.1.pop() else {
                    return Err(crate::BoxError::from(error("expected table rows")));
                };
                if p.0 == "TableHead" {
                    table.head = TableHead {
                        attr: section.attr,
                        rows: section.body,
                    };
                } else {
                    table.foot = TableFoot {
                        attr: section.attr,
                        rows: section.body,
                    };
                }
            }
            Value::TableBody(body) => table.bodies.push(*body),
            _ => return Err(crate::BoxError::from(error("unexpected content in Table"))),
        }
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_category_table_matches_cold_lookup_and_parses_many_paragraphs() {
        let table = category_table();
        assert!(!table.is_empty());
        assert!(table.windows(2).all(|w| w[0].0 < w[1].0));

        for line in weavon_data::cold::get(weavon_data::cold::XML_READ_CATEGORY).lines() {
            if let Some((key, _)) = line.split_once('\t') {
                let raw = weavon_data::cold::lookup(weavon_data::cold::XML_READ_CATEGORY, key);
                let expected = raw.map(|v| {
                    let bytes = v.as_bytes();
                    (
                        bytes.first().copied().unwrap_or(0),
                        bytes.get(1).copied().unwrap_or(b'0'),
                    )
                });
                assert_eq!(lookup_element(key), expected, "mismatch for key {key}");
            }
        }
        for missing in ["", "Unknown", "Para2", "zzz"] {
            assert_eq!(lookup_element(missing), None);
        }

        let mut xml = String::from("<Pandoc><blocks>");
        for _ in 0..10_000 {
            xml.push_str("<Para><Str content=\"x\"/></Para>");
        }
        xml.push_str("</blocks></Pandoc>");
        let mut context = Context::pure();
        let sources = Sources::from_text(xml);
        let doc = read(&sources, &ReaderOptions::default(), &mut context).unwrap();
        assert_eq!(doc.blocks.len(), 10_000);
    }
}
