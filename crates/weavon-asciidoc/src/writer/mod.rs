use weavon_ast::slicing::CellExt as _;

mod blocks;
mod inlines;
mod marks;
mod ordered;
mod tables;

use crate::CrateResult as Result;
use weavon_ast::{Block, Inline, MetaValue, Pandoc, Text};
use weavon_core::{Context, LogMessage, WrapOption, WriterOptions};
use weavon_layout::{Stream, literal};
use weavon_templates::{Context as TemplateContext, Val};

use crate::limit;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dialect {
    Modern,
    Asciidoctor,
    Legacy,
}

pub(super) fn write(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
    dialect: Dialect,
) -> Result<Text> {
    let math = inspect(doc, context.limits.max_nesting_depth)?;
    let mut renderer = Renderer {
        options,
        dialect,
        messages: Vec::new(),
        ids: Default::default(),
    };
    let mut stream = Stream::new(renderer.width());
    renderer.blocks_into(&doc.blocks, blocks::ListDepth::default(), 0, &mut stream);
    let body = stream.finish();
    let output = if let Some(template) = &options.template {
        let meta_renderer = std::cell::RefCell::new(Renderer {
            options,
            dialect,
            messages: Vec::new(),
            ids: Default::default(),
        });
        let mut variables = TemplateContext::from_meta(
            &doc.meta,
            &mut |blocks| {
                meta_renderer
                    .write_ref()
                    .blocks(blocks, blocks::ListDepth::default(), 0)
            },
            &mut |inlines| meta_renderer.read_ref().inlines(inlines, false, false),
        );
        renderer
            .messages
            .extend(meta_renderer.into_inner().messages);
        variables.0.extend(options.variables.0.clone());
        if ["title", "author", "date"]
            .iter()
            .any(|key| variables.get(key).is_some())
        {
            variables.insert("titleblock", Val::Bool(true));
        }
        if options.table_of_contents {
            variables.insert("toc", Val::Bool(true));
        }
        if math && dialect != Dialect::Legacy {
            variables.insert("math", Val::Bool(true));
        }
        variables.insert("body", literal(body));
        let max = usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX);
        context
            .render_template_limited(template, &variables, None, max, max)?
            .map(Into::into)
            .ok_or_else(|| limit("output size"))
    } else {
        let mut body = body;
        if !body.is_empty() && !body.ends_with('\n') {
            body.push('\n');
        }
        Ok(body.into())
    };
    for message in renderer.messages {
        context.report(message);
    }
    (output).map_err(Into::into)
}

struct Renderer<'a> {
    options: &'a WriterOptions,
    dialect: Dialect,
    messages: Vec<LogMessage>,
    ids: weavon_core::shared::IdentifierSet,
}

impl Renderer<'_> {
    fn width(&self) -> Option<usize> {
        (self.options.wrap_text == WrapOption::WrapAuto && self.options.columns > 0)
            .then_some(self.options.columns as usize)
    }
}

enum Node<'a> {
    Blocks(&'a [Block]),
    Inlines(&'a [Inline]),
    Meta(&'a MetaValue),
}

fn inspect(doc: &Pandoc, limit_depth: usize) -> Result<bool> {
    let mut stack = vec![(0, Node::Blocks(&doc.blocks))];
    stack.extend(doc.meta.0.values().map(|value| (0, Node::Meta(value))));
    let mut math = false;
    while let Some((depth, node)) = stack.pop() {
        if depth > limit_depth {
            return Err(crate::BoxError::from(limit("nesting depth")));
        }
        let next = depth + 1;
        match node {
            Node::Meta(meta) => match meta {
                MetaValue::MetaBlocks(blocks) => stack.push((next, Node::Blocks(blocks))),
                MetaValue::MetaInlines(inlines) => stack.push((next, Node::Inlines(inlines))),
                MetaValue::MetaMap(map) => {
                    stack.extend(map.values().map(|value| (next, Node::Meta(value))))
                }
                MetaValue::MetaList(list) => {
                    stack.extend(list.iter().map(|value| (next, Node::Meta(value))))
                }
                _ => {}
            },
            Node::Blocks(blocks) => {
                for block in blocks {
                    match block {
                        Block::Plain(inlines) | Block::Para(inlines) => {
                            stack.push((next, Node::Inlines(inlines)))
                        }
                        Block::Header(b) => {
                            let (_, _, inlines) = &**b;
                            stack.push((next, Node::Inlines(inlines)))
                        }
                        Block::LineBlock(lines) => {
                            stack.extend(lines.iter().map(|line| (next, Node::Inlines(line))))
                        }
                        Block::BlockQuote(blocks) => stack.push((next, Node::Blocks(blocks))),
                        Block::Div(b) => {
                            let (_, blocks) = &**b;
                            stack.push((next, Node::Blocks(blocks)))
                        }
                        Block::Figure(b) => {
                            let (_, caption, blocks) = &**b;
                            stack.push((next, Node::Blocks(&caption.long)));
                            stack.push((next, Node::Blocks(blocks)));
                        }
                        Block::BulletList(items) => {
                            stack.extend(items.iter().map(|item| (next, Node::Blocks(item))))
                        }
                        Block::OrderedList(b) => {
                            let (_, items) = &**b;
                            stack.extend(items.iter().map(|item| (next, Node::Blocks(item))))
                        }
                        Block::DefinitionList(items) => {
                            for (term, definitions) in items {
                                stack.push((next, Node::Inlines(term)));
                                stack.extend(
                                    definitions.iter().map(|item| (next, Node::Blocks(item))),
                                );
                            }
                        }
                        Block::Table(table) => {
                            stack.push((next, Node::Blocks(&table.caption.long)));
                            for row in &table.head.rows {
                                for cell in &row.cells {
                                    stack.push((next, Node::Blocks(&cell.content)));
                                }
                            }
                            for body in &table.bodies {
                                for row in &body.head {
                                    for cell in &row.cells {
                                        stack.push((next, Node::Blocks(&cell.content)));
                                    }
                                }
                                for row in &body.body {
                                    for cell in &row.cells {
                                        stack.push((next, Node::Blocks(&cell.content)));
                                    }
                                }
                            }
                            for row in &table.foot.rows {
                                for cell in &row.cells {
                                    stack.push((next, Node::Blocks(&cell.content)));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Node::Inlines(inlines) => {
                for inline in inlines {
                    match inline {
                        Inline::Emph(xs)
                        | Inline::Underline(xs)
                        | Inline::Strong(xs)
                        | Inline::Strikeout(xs)
                        | Inline::Superscript(xs)
                        | Inline::Subscript(xs)
                        | Inline::SmallCaps(xs)
                        | Inline::Quoted(_, xs) => stack.push((next, Node::Inlines(xs))),
                        Inline::Cite(b) => {
                            let (_, xs) = &**b;
                            stack.push((next, Node::Inlines(xs)))
                        }
                        Inline::Link(b) | Inline::Image(b) => {
                            let (_, xs, _) = &**b;
                            stack.push((next, Node::Inlines(xs)))
                        }
                        Inline::Span(b) => {
                            let (_, xs) = &**b;
                            stack.push((next, Node::Inlines(xs)))
                        }
                        Inline::Note(blocks) => stack.push((next, Node::Blocks(blocks))),
                        Inline::Math(..) => math = true,
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(math)
}
