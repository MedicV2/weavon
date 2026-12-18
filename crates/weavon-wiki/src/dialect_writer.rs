use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::EditExt as _;

mod inlines;
mod tables;

use std::cell::RefCell;

use crate::CrateResult as Result;
use weavon_ast::{Attr, Block, Inline, Pandoc, Row, Table, Text};
use weavon_core::shared::meta_context::meta_to_context;
use weavon_core::shared::stringify;
use weavon_core::{Context, Error, WriterOptions};
use weavon_layout::literal;
use weavon_templates::Val;

use crate::depth_error;
use tables::table_rows;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dialect {
    XWiki,
    Zim,
}

pub(super) fn write(
    dialect: Dialect,
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
) -> Result<Text> {
    let limit = context.limits.max_nesting_depth;
    let mut writer = Renderer {
        dialect,
        options,
        limit,
        cells: context.limits.max_table_cells,
        table_depth: 0,
        output_limit: (context.limits.max_input_size.min(64 << 20)) as usize,
    };
    let mut fields = if options.template.is_some() {
        let writer = RefCell::new(&mut writer);
        Some(meta_to_context(
            &doc.meta,
            &options.variables,
            limit,
            &mut |blocks| {
                (writer
                    .write_ref()
                    .render(Task::Blocks(blocks, 0))
                    .map(|p| literal(p.text)))
                .map_err(Into::into)
            },
            &mut |inlines| {
                (writer
                    .write_ref()
                    .render(Task::Inlines(inlines, 0))
                    .map(|p| literal(p.text)))
                .map_err(Into::into)
            },
        )?)
    } else {
        None
    };
    let body = writer.render(Task::Blocks(&doc.blocks, 0))?;
    if let (Some(template), Some(fields)) = (&options.template, fields.as_mut()) {
        fields.insert("body", Val::text(body.text));
        if options.table_of_contents {
            fields.insert("toc", Val::Bool(true));
        }
        let limit = writer
            .output_limit
            .min(usize::try_from(context.limits.max_output_size).unwrap_or(usize::MAX));
        let work_limit = limit.saturating_mul(4);
        let output = context.render_template_limited(template, fields, None, work_limit, limit)?;
        (output.map(Into::into).ok_or_else(output_error)).map_err(Into::into)
    } else {
        let mut text = body.text;
        let final_break = if dialect == Dialect::XWiki {
            body.final_break
                .unwrap_or(1)
                .max(usize::from(text.is_empty()))
        } else {
            body.final_break.unwrap_or(usize::from(!text.is_empty()))
        };
        writer.output_size(text.len().saturating_add(final_break))?;
        text.push_str(&"\n".repeat(final_break));
        Ok(text.into())
    }
}

struct Renderer<'a> {
    dialect: Dialect,
    options: &'a WriterOptions,
    limit: usize,
    cells: usize,
    table_depth: usize,
    output_limit: usize,
}

#[derive(Default)]
struct Piece {
    text: String,
    before: usize,
    after: usize,
    final_break: Option<usize>,
}

impl Piece {
    #[inline(never)]
    fn from_string(text: String, before: usize, after: usize) -> Self {
        Self {
            text,
            before,
            after,
            final_break: None,
        }
    }

    fn text(text: impl Into<String>) -> Self {
        Self::from_string(text.into(), 0, 0)
    }

    fn block(text: impl Into<String>, after: usize) -> Self {
        Self::from_string(text.into(), 0, after)
    }

    fn section(text: impl Into<String>, after: usize) -> Self {
        Self::from_string(text.into(), 1, after)
    }
}

enum Task<'a> {
    Blocks(&'a [Block], usize),
    Block(&'a Block, usize),
    Inlines(&'a [Inline], usize),
    Inline(&'a Inline, usize),
    Emit(Box<Piece>),
    Join(usize, Join),
    Container(bool),
    Anchor(&'a Attr),
    Decorate(Box<(String, String, usize)>),
    Quote,
    Link(&'a str),
    ZimLink(&'a [Inline], &'a str),
    Image(&'a Attr, &'a str, &'a str),
    Figure(&'a Attr),
    Table(Box<(&'a Table, Vec<(&'a Row, usize)>)>),
    EnterCell,
    ExitCell,
    List(Box<(&'a [Vec<Block>], usize, bool, String)>),
    Item(Box<(String, bool, bool, bool)>),
    Definition(usize, bool),
    Definitions(usize, bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Join {
    Inline,
    Block,
    Tight,
    XWikiLines,
}

#[inline(never)]
fn push_emit(tasks: &mut Vec<Task<'_>>, piece: Piece) {
    tasks.push(Task::Emit(Box::new(piece)));
}

#[inline(never)]
fn push_decorate(tasks: &mut Vec<Task<'_>>, prefix: String, suffix: String, after: usize) {
    tasks.push(Task::Decorate(Box::new((prefix, suffix, after))));
}

#[inline(never)]
fn push_list<'a>(
    tasks: &mut Vec<Task<'a>>,
    items: &'a [Vec<Block>],
    depth: usize,
    ordered: bool,
    prefix: String,
) {
    tasks.push(Task::List(Box::new((items, depth, ordered, prefix))));
}

impl Renderer<'_> {
    fn output_size(&self, bytes: usize) -> Result<()> {
        if bytes > self.output_limit {
            return Err(crate::BoxError::from(output_error()));
        }
        Ok(())
    }

    fn push(&self, values: &mut Vec<Piece>, piece: Piece) -> Result<()> {
        self.output_size(piece.text.len())?;
        values.push(piece);
        Ok(())
    }

    fn depth(&self, depth: usize) -> Result<()> {
        if depth > self.limit {
            Err(crate::BoxError::from(depth_error()))
        } else {
            Ok(())
        }
    }

    fn render<'a>(&mut self, task: Task<'a>) -> Result<Piece> {
        let mut tasks = vec![task];
        let mut values = Vec::new();
        while let Some(task) = tasks.pop() {
            match task {
                Task::Blocks(blocks, depth) => {
                    self.depth(depth)?;
                    tasks.push(Task::Join(blocks.len(), Join::Block));
                    tasks.extend(blocks.iter().rev().map(|block| Task::Block(block, depth)));
                }
                Task::Inlines(inlines, depth) => {
                    self.depth(depth)?;
                    tasks.push(Task::Join(inlines.len(), Join::Inline));
                    tasks.extend(
                        inlines
                            .iter()
                            .rev()
                            .map(|inline| Task::Inline(inline, depth)),
                    );
                }
                Task::Emit(piece) => self.push(&mut values, *piece)?,
                Task::Block(block, depth) => self.block(block, depth, &mut tasks)?,
                Task::Inline(inline, depth) => self.inline(inline, depth, &mut tasks)?,
                Task::Join(count, blocks) => {
                    let start = values.len().saturating_sub(count);
                    let result = self.join(values.drain(start..), blocks)?;
                    values.push(result);
                }
                Task::Anchor(attr) => {
                    let mut piece: Piece = values.pop().unwrap_or_default();
                    let prefix = anchor(attr);
                    self.output_size(piece.text.len().saturating_add(prefix.len()))?;
                    piece.text.insert_str(0, &prefix);
                    values.push(piece);
                }
                Task::Container(add_break) => {
                    let mut piece: Piece = values.pop().unwrap_or_default();
                    if add_break {
                        let final_break = piece.after.max(1);
                        piece.final_break = Some(final_break);
                        piece.after = final_break + 1;
                    }
                    values.push(piece);
                }
                Task::Decorate(b) => {
                    let (prefix, suffix, after) = *b;
                    let mut piece: Piece = values.pop().unwrap_or_default();
                    self.output_size(
                        piece
                            .text
                            .len()
                            .saturating_add(prefix.len())
                            .saturating_add(suffix.len()),
                    )?;
                    piece.text.insert_str(0, &prefix);
                    piece.text.push_str(&suffix);
                    piece.after = after;
                    if self.dialect == Dialect::Zim && after == 1 {
                        piece.final_break = Some(0);
                    }
                    values.push(piece);
                }
                Task::Quote => {
                    let body: Piece = values.pop().unwrap_or_default();
                    let result = self.quote(body)?;
                    values.push(result);
                }
                Task::Link(target) => {
                    let label: Piece = values.pop().unwrap_or_default();
                    self.push(
                        &mut values,
                        Piece::text(weavon_data::concat5(
                            "[[",
                            &(label.text),
                            ">>",
                            target,
                            "]]",
                        )),
                    )?;
                }
                Task::ZimLink(items, target) => {
                    values.pop();
                    let label = stringify(items);
                    let target = target.strip_prefix('/').unwrap_or(target);
                    let link = if self.table_depth > 0 {
                        weavon_data::concat3("[[", target, "]]")
                    } else {
                        weavon_data::concat5("[[", target, "|", &label, "]]")
                    };
                    self.push(&mut values, Piece::text(link))?;
                }
                Task::Image(attr, target, title) => {
                    let label: Piece = values.pop().unwrap_or_default();
                    let result = self.image(attr, label.text, target, title);
                    self.push(&mut values, Piece::text(result))?;
                }
                Task::Figure(attr) => {
                    let caption: Piece = values.pop().unwrap_or_default();
                    let body: Piece = values.pop().unwrap_or_default();
                    let result = self.figure(attr, caption, body);
                    self.push(&mut values, result)?;
                }
                Task::EnterCell => self.table_depth += 1,
                Task::ExitCell => self.table_depth -= 1,
                Task::Table(b) => {
                    let (table, rows) = *b;
                    let count = rows.iter().map(|(row, _)| row.cells.len()).sum::<usize>();
                    let mut rendered = values.split_off(values.len().saturating_sub(count + 1));
                    let caption = rendered.pop().unwrap_or_default().text;
                    let result = self.table(table, rows, rendered, caption)?;
                    values.push(result);
                }
                Task::List(b) => {
                    let (items, depth, ordered, prefix) = *b;
                    self.list(items, depth, ordered, &prefix, &mut tasks)?;
                }
                Task::Item(b) => {
                    let (marker, first_para, nested_first, complex_end) = *b;
                    let mut body: Piece = values.pop().unwrap_or_default();
                    if self.dialect == Dialect::XWiki {
                        let trimmed = body.text.trim();
                        if trimmed.len() != body.text.len() {
                            body.text = trimmed.to_owned();
                        }
                    }
                    self.output_size(
                        body.text
                            .len()
                            .saturating_add(marker.len() + usize::from(nested_first)),
                    )?;
                    if nested_first {
                        body.text.insert(0, '\n');
                    }
                    body.text.insert_str(0, &marker);
                    body.before = 0;
                    body.final_break = Some(if complex_end { 2 } else { 1 });
                    body.after = if complex_end {
                        2
                    } else {
                        usize::from(first_para && self.dialect == Dialect::XWiki)
                    };
                    values.push(body);
                }
                Task::Definition(count, loose) => {
                    let start = values.len().saturating_sub(count + 1);
                    let mut pieces = values.drain(start..);
                    let term = pieces.next().unwrap_or_default().text;
                    let result = self.definition(term, pieces, loose)?;
                    values.push(result);
                }
                Task::Definitions(count, loose) => {
                    let start = values.len().saturating_sub(count);
                    let mut result = self.join(values.drain(start..), Join::Block)?;
                    if self.dialect == Dialect::XWiki {
                        result.after += 1;
                    } else {
                        result.after = result.after.max(if loose { 2 } else { 1 });
                        result.final_break = Some(usize::from(loose));
                    }
                    values.push(result);
                }
            }
        }
        Ok(values.pop().unwrap_or_default())
    }

    fn join(&self, mut pieces: impl Iterator<Item = Piece>, mode: Join) -> Result<Piece> {
        self.join_dyn(&mut pieces, mode)
    }

    #[inline(never)]
    fn join_dyn(&self, pieces: &mut dyn Iterator<Item = Piece>, mode: Join) -> Result<Piece> {
        let mut result = Piece::default();
        let mut seen = false;
        for mut piece in pieces {
            if mode == Join::XWikiLines && seen {
                self.output_size(result.text.len().saturating_add(2))?;
                result.text.push_str("\\\\");
            }
            if mode != Join::Inline && mode != Join::XWikiLines {
                let gap = if !seen {
                    piece.before
                } else if mode == Join::Tight {
                    1
                } else {
                    result.after.max(1) + piece.before
                };
                self.output_size(result.text.len().saturating_add(gap))?;
                result.text.push_str(&"\n".repeat(gap));
                result.after = piece.after;
                result.final_break = piece.final_break;
            }
            seen = true;
            if result.text.is_empty() {
                result.text = std::mem::take(&mut piece.text);
            } else {
                self.output_size(result.text.len().saturating_add(piece.text.len()))?;
                result.text.push_str(&piece.text);
            }
        }
        Ok(result)
    }

    fn block<'a>(
        &mut self,
        block: &'a Block,
        depth: usize,
        tasks: &mut Vec<Task<'a>>,
    ) -> Result<()> {
        let x = self.dialect == Dialect::XWiki;
        let next = depth + 1;
        let piece = match block {
            Block::Plain(items) | Block::Para(items) => {
                push_decorate(
                    tasks,
                    String::new(),
                    String::new(),
                    if matches!(block, Block::Para(_)) {
                        2
                    } else {
                        1
                    },
                );
                tasks.push(Task::Inlines(items, depth));
                return Ok(());
            }
            Block::LineBlock(lines) => {
                push_decorate(tasks, String::new(), String::new(), 2);
                tasks.push(Task::Join(
                    lines.len(),
                    if x { Join::XWikiLines } else { Join::Block },
                ));
                tasks.extend(lines.iter().rev().map(|items| Task::Inlines(items, depth)));
                return Ok(());
            }
            Block::Header(b) => {
                let (level, attr, items) = &**b;
                let count = if x {
                    *level
                } else {
                    7i64.saturating_sub(*level)
                };
                let count = usize::try_from(count.max(0)).map_err(|_| output_error())?;
                self.output_size(count.saturating_mul(2))?;
                let marker = "=".repeat(count);
                let id = if x { anchor(attr) } else { String::new() };
                let suffix = if id.is_empty() {
                    weavon_data::concat2(" ", &marker)
                } else {
                    weavon_data::concat3(" ", &id, &marker)
                };
                push_decorate(tasks, weavon_data::concat2(&marker, " "), suffix, 2);
                tasks.push(Task::Inlines(items, depth));
                return Ok(());
            }
            Block::HorizontalRule => Piece::section("----", 2),
            Block::CodeBlock(b) => {
                let (attr, code) = &**b;
                let lang = attr
                    .classes
                    .iter()
                    .find(|class| !matches!(class.as_str(), "numberLines" | "number-lines"));
                self.output_size(code.len())?;
                if x {
                    let language = lang.map_or_else(String::new, |lang| {
                        weavon_data::concat3(" language=\"", lang, "\"")
                    });
                    Piece::section(
                        weavon_data::concat5("{{code", &language, "}}\n", code, "\n{{/code}}"),
                        2,
                    )
                } else if let Some(lang) = lang {
                    let lang = if lang == "bash" { "sh" } else { lang };
                    Piece::block(
                        weavon_data::concat5(
                            "{{{code: lang=\"",
                            lang,
                            "\" linenumbers=\"True\"\n",
                            code,
                            "\n}}}",
                        ),
                        2,
                    )
                } else {
                    Piece::block(weavon_data::concat3("'''\n", code, "\n'''"), 2)
                }
            }
            Block::BlockQuote(blocks) => {
                tasks.push(Task::Quote);
                tasks.push(Task::Blocks(blocks, next));
                return Ok(());
            }
            Block::Div(b) => {
                let (attr, blocks) = &**b;
                tasks.push(Task::Container(!x));
                if x && !attr.id.is_empty() {
                    tasks.push(Task::Anchor(attr));
                }
                tasks.push(Task::Blocks(blocks, next));
                return Ok(());
            }
            Block::Figure(b) => {
                let (attr, caption, blocks) = &**b;
                tasks.push(Task::Figure(attr));
                tasks.push(Task::Blocks(&caption.long, next));
                tasks.push(Task::Blocks(blocks, next));
                return Ok(());
            }
            Block::BulletList(items) => {
                push_list(tasks, items, depth, false, String::new());
                return Ok(());
            }
            Block::OrderedList(b) => {
                push_list(tasks, &b.1, depth, true, String::new());
                return Ok(());
            }
            Block::DefinitionList(items) => {
                let loose = items.iter().any(|(_, defs)| {
                    defs.iter()
                        .flatten()
                        .any(|block| matches!(block, Block::Para(_)))
                });
                tasks.push(Task::Definitions(items.len(), loose));
                for (term, defs) in items.iter().rev() {
                    tasks.push(Task::Definition(defs.len(), loose));
                    for blocks in defs.iter().rev() {
                        tasks.push(Task::Join(blocks.len(), Join::Block));
                        for block in blocks.iter().rev() {
                            match block {
                                Block::BulletList(items) if x => {
                                    push_decorate(tasks, String::new(), String::new(), 1);
                                    push_list(tasks, items, next, false, ";".into());
                                }
                                Block::OrderedList(b) if x => {
                                    push_decorate(tasks, String::new(), String::new(), 1);
                                    push_list(tasks, &b.1, next, true, ";".into());
                                }
                                _ => tasks.push(Task::Block(block, next)),
                            }
                        }
                    }
                    tasks.push(Task::Inlines(term, next));
                }
                return Ok(());
            }
            Block::Table(table) => {
                let rows = table_rows(table);
                let start = tasks.len();
                tasks.push(Task::Blocks(&table.caption.long, next));
                for (row, _) in rows.iter().rev() {
                    for cell in row.cells.iter().rev() {
                        if !x {
                            tasks.push(Task::ExitCell);
                        }
                        tasks.push(Task::Blocks(&cell.content, next));
                        if !x {
                            tasks.push(Task::EnterCell);
                        }
                    }
                }
                tasks.insert_at(start, Task::Table(Box::new((table, rows))));
                return Ok(());
            }
            Block::RawBlock(b) => {
                let (format, text) = &**b;
                if format.as_str() == if x { "xwiki" } else { "zimwiki" } {
                    Piece {
                        final_break: Some(usize::from(
                            x && !text.is_empty() && !text.ends_with('\n'),
                        )),
                        ..Piece::block(text.as_str(), 1)
                    }
                } else {
                    Piece {
                        final_break: (!x).then_some(0),
                        ..Piece::block("", 1)
                    }
                }
            }
        };
        push_emit(tasks, piece);
        Ok(())
    }

    fn list<'a>(
        &mut self,
        items: &'a [Vec<Block>],
        depth: usize,
        ordered: bool,
        prefix: &str,
        tasks: &mut Vec<Task<'a>>,
    ) -> Result<()> {
        self.depth(depth)?;
        let x = self.dialect == Dialect::XWiki;
        let level_marker = if ordered { '1' } else { '*' };
        let next_prefix = if x {
            weavon_data::concat2(prefix, (level_marker).encode_utf8(&mut [0; 4]))
        } else {
            weavon_data::concat2(prefix, "\t")
        };
        push_decorate(tasks, String::new(), String::new(), 2);
        tasks.push(Task::Join(items.len(), Join::Block));
        for (index, blocks) in items.iter().enumerate().rev() {
            let marker = if x {
                weavon_data::concat2(&next_prefix, ". ")
            } else if ordered {
                weavon_data::wrap_u64(prefix, (index + 1) as u64, ". ")
            } else {
                weavon_data::concat2(prefix, "* ")
            };
            let para = matches!(blocks.last(), Some(Block::Para(_)));
            let nested_first = matches!(
                blocks.first(),
                Some(Block::BulletList(_) | Block::OrderedList(..))
            );
            let complex_end =
                !x && matches!(blocks.last(), Some(Block::CodeBlock(..) | Block::Table(_)));
            tasks.push(Task::Item(Box::new((
                marker,
                para && blocks.len() == 1,
                nested_first,
                complex_end,
            ))));
            tasks.push(Task::Join(
                blocks.len(),
                if x { Join::Block } else { Join::Tight },
            ));
            for block in blocks.iter().rev() {
                match block {
                    Block::BulletList(children) => {
                        push_list(tasks, children, depth + 1, false, next_prefix.clone());
                    }
                    Block::OrderedList(b) => {
                        push_list(tasks, &b.1, depth + 1, true, next_prefix.clone());
                    }
                    _ => tasks.push(Task::Block(block, depth + 1)),
                }
            }
        }
        Ok(())
    }

    fn figure(&self, attr: &Attr, caption: Piece, body: Piece) -> Piece {
        if self.dialect == Dialect::XWiki {
            let text = if body.after > 1 {
                weavon_data::concat2(&(body.text), "\n\n")
            } else {
                weavon_data::concat2(&(body.text), "\n")
            };
            Piece::block(
                weavon_data::concat4("(((\n", &(anchor(attr)), &text, ")))"),
                1,
            )
        } else if caption.text.is_empty() {
            Piece {
                final_break: Some(body.after),
                ..Piece::block(body.text, body.after + 1)
            }
        } else {
            let gap = "\n".repeat(body.after.max(1));
            let text = weavon_data::concat3(&(body.text), &gap, &(caption.text));
            Piece {
                final_break: Some(caption.after + 1),
                ..Piece::block(text, caption.after + 2)
            }
        }
    }

    fn definition(
        &mut self,
        term: String,
        mut defs: impl Iterator<Item = Piece>,
        loose: bool,
    ) -> Result<Piece> {
        self.definition_dyn(term, &mut defs, loose)
    }

    #[inline(never)]
    fn definition_dyn(
        &mut self,
        term: String,
        defs: &mut dyn Iterator<Item = Piece>,
        loose: bool,
    ) -> Result<Piece> {
        let x = self.dialect == Dialect::XWiki;
        let mut out = if x {
            weavon_data::concat2("; ", &term)
        } else {
            weavon_data::concat3("* **", &term, "** ")
        };
        let mut after = 1;
        for (i, body) in defs.enumerate() {
            let separator = if x {
                if i > 0 && after > 1 { "\n\n: " } else { "\n: " }
            } else if i > 0 && loose {
                "\n"
            } else {
                ""
            };
            self.output_size(
                out.len()
                    .saturating_add(separator.len())
                    .saturating_add(body.text.len()),
            )?;
            out.push_str(separator);
            out.push_str(&body.text);
            after = body.after;
        }
        self.output_size(out.len())?;
        Ok(Piece::block(
            out,
            if x {
                after
            } else {
                after.max(if loose { 2 } else { 1 })
            },
        ))
    }
}

fn anchor(attr: &Attr) -> String {
    if attr.id.is_empty() {
        String::new()
    } else {
        weavon_data::concat3("{{id name=\"", &attr.id, "\" /}}")
    }
}

fn output_error() -> Error {
    crate::parse_err("Wiki output size limit exceeded")
}
