mod lists;

use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{
    Alignment, Attr, Block, Cell, ColSpec, Inline, MathType, Meta, MetaValue, Pandoc, Row, Table,
    TableBody,
};
use weavon_core::shared::{IdentifierSet, auto_identifier, stringify};
use weavon_core::{Context, Extension, Extensions, ReaderOptions, Sources};

use crate::dialect_inline::{class, parse, pipe_fields};
use crate::scan::{attrs, tag_at};
use crate::{cell_error, depth_error};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dialect {
    Tiki,
    TWiki,
    Vim,
}

pub(super) fn read(
    dialect: Dialect,
    sources: &Sources,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let limits = &context.limits;
    let size = sources.0.iter().try_fold(0u64, |total, source| {
        total.checked_add(source.text.len() as u64)
    });
    if size.is_none_or(|size| size > limits.max_input_size) {
        return Err(crate::BoxError::from(crate::parse_err(
            "Wiki input size limit exceeded",
        )));
    }
    let mut parser = Parser {
        dialect,
        extensions: options.extensions,
        depth: limits.max_nesting_depth,
        cells: limits.max_table_cells,
        copied: limits.max_input_size.min(64 << 20),
        ids: IdentifierSet::new(),
        meta: Meta::default(),
        auto: true,
    };
    let mut blocks = Vec::new();
    for source in &sources.0 {
        let mut lines = Lines::new(&source.text, dialect);
        blocks.extend(parser.blocks(&mut lines)?);
    }
    Ok(Pandoc {
        meta: parser.meta,
        blocks,
    })
}

struct Lines<'a> {
    text: &'a str,
    lines: Vec<&'a str>,
    offsets: Vec<usize>,
    codes: Vec<usize>,
    pre_closes: Vec<usize>,
    tables: Vec<usize>,
    math: Vec<usize>,
    macros: Vec<usize>,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str, dialect: Dialect) -> Self {
        let lines: Vec<_> = text.lines().collect();
        let offsets: Vec<_> = lines
            .iter()
            .map(|line| line.as_ptr() as usize - text.as_ptr() as usize)
            .collect();
        let code_end = match dialect {
            Dialect::Tiki => "{CODE}",
            Dialect::TWiki => "</verbatim>",
            Dialect::Vim => "}}}",
        };
        let codes = if dialect == Dialect::Vim {
            lines
                .iter()
                .zip(&offsets)
                .filter_map(|(line, &offset)| (line.trim() == code_end).then_some(offset))
                .collect()
        } else {
            text.match_indices(code_end).map(|(at, _)| at).collect()
        };
        let tables = if dialect == Dialect::Tiki {
            text.match_indices("||").map(|(at, _)| at).collect()
        } else {
            Vec::new()
        };
        let math = if dialect == Dialect::Vim {
            lines
                .iter()
                .enumerate()
                .filter_map(|(index, line)| (line.trim() == "}}$").then_some(index))
                .collect()
        } else {
            Vec::new()
        };
        let macros = if dialect == Dialect::TWiki {
            lines
                .iter()
                .enumerate()
                .filter_map(|(index, line)| line.contains("}%").then_some(index))
                .collect()
        } else {
            Vec::new()
        };
        Self {
            text,
            lines,
            offsets,
            codes,
            pre_closes: if dialect == Dialect::TWiki {
                text.match_indices("</pre>").map(|(at, _)| at).collect()
            } else {
                Vec::new()
            },
            tables,
            math,
            macros,
        }
    }

    fn line(&self, at: usize) -> &'a str {
        self.lines.get(at).copied().unwrap_or("")
    }

    fn end_after(&self, at: usize) -> usize {
        self.offsets.partition_point(|offset| *offset <= at)
    }
}

struct Parser {
    dialect: Dialect,
    extensions: Extensions,
    depth: usize,
    cells: usize,
    copied: u64,
    ids: IdentifierSet,
    meta: Meta,
    auto: bool,
}

impl Parser {
    fn inlines(&mut self, text: &str, depth: usize, edges: bool) -> Result<Vec<Inline>> {
        self.inlines_with_tag_end(text, depth, edges, true)
    }

    fn inlines_with_tag_end(
        &mut self,
        text: &str,
        depth: usize,
        edges: bool,
        tag_at_end: bool,
    ) -> Result<Vec<Inline>> {
        let limit = self.depth.checked_sub(depth).ok_or_else(depth_error)?;
        let tail = if edges { text } else { text.trim() };
        let mut items = parse(
            tail,
            self.dialect,
            limit,
            self.auto,
            self.dialect == Dialect::TWiki && self.extensions.contains(Extension::Smart),
            tag_at_end,
            &mut self.copied,
        )?;
        if !edges {
            items.truncate(
                items
                    .iter()
                    .rposition(|node| !matches!(node, Inline::Space | Inline::SoftBreak))
                    .map_or(0, |at| at + 1),
            );
        }
        Ok(items)
    }

    fn blocks(&mut self, source: &mut Lines<'_>) -> Result<Vec<Block>> {
        let mut quotes = vec![Vec::new()];
        let mut at = 0;
        while at < source.lines.len() {
            let line = source.line(at);
            let trimmed = line.trim();
            let padded_suffix = self.dialect == Dialect::TWiki
                && line.starts_with(char::is_whitespace)
                && line.as_ptr() as usize - source.text.as_ptr() as usize
                    != source.offsets.copy_at(at);
            if self.dialect == Dialect::TWiki {
                if quotes.len() > 1
                    && let Some(tail) = line.trim_start().strip_prefix("</blockquote>")
                {
                    close_quote(&mut quotes);
                    *source.lines.at_mut(at) = tail;
                    continue;
                }
                if !padded_suffix && let Some((_, tail)) = twiki_open(line, "blockquote") {
                    if quotes.len() > self.depth {
                        return Err(crate::BoxError::from(depth_error()));
                    }
                    quotes.push(Vec::new());
                    *source.lines.at_mut(at) = tail;
                    continue;
                }
                if !padded_suffix && matches!(trimmed, "<noautolink>" | "</noautolink>") {
                    self.auto = trimmed.starts_with("</");
                    at += 1;
                    continue;
                }
            }
            if trimmed.is_empty() || self.comment(line) || self.directive(line, quotes.len() - 1)? {
                at += 1;
                continue;
            }
            let depth = quotes.len() - 1;
            let block = if let Some((level, label)) = self.heading(line) {
                at += 1;
                self.header(level, label, line, depth)?
            } else if self.rule(line) {
                at += 1;
                Block::HorizontalRule
            } else if !padded_suffix && let Some(block) = self.special(source, &mut at, depth)? {
                block
            } else if self.marker(line).is_some() {
                self.list(source, &mut at, depth)?
            } else if self.definition(line).is_some() {
                self.definitions(source, &mut at, depth)?
            } else if self.dialect == Dialect::Vim && indent(line) >= 4 {
                let start = at;
                at += 1;
                while indent(source.line(at)) >= 4 && !source.line(at).trim().is_empty() {
                    at += 1;
                }
                let text = join_lines(source.lines.get(start..at).unwrap_or_default());
                Block::BlockQuote(vec![Block::Plain(self.inlines(&text, depth + 1, false)?)])
            } else {
                let items = self.paragraph(source, &mut at, depth)?;
                if items.is_empty() {
                    continue;
                }
                Block::Para(items)
            };
            if let Some(blocks) = quotes.last_mut() {
                blocks.push(block);
            }
        }
        while quotes.len() > 1 {
            close_quote(&mut quotes);
        }
        Ok(quotes.pop().unwrap_or_default())
    }

    fn paragraph(
        &mut self,
        source: &mut Lines<'_>,
        at: &mut usize,
        depth: usize,
    ) -> Result<Vec<Inline>> {
        let mut text = String::new();
        let mut macro_open = false;
        while *at < source.lines.len() {
            let line = source.line(*at);
            if !text.is_empty() {
                if !macro_open {
                    if line.is_empty() || self.block_start(line) {
                        break;
                    }
                    if self.dialect == Dialect::Vim && line.trim().is_empty()
                        || self.comment(line)
                        || self.directive(line, depth)?
                    {
                        *at += 1;
                        continue;
                    }
                    if line.trim().is_empty() {
                        break;
                    }
                }
                text.push('\n');
            }
            if self.dialect == Dialect::TWiki {
                macro_open = (macro_open
                    || line.contains('%')
                        && line.contains('{')
                        && next_at(&source.macros, *at + 1).is_some())
                    && !line.contains("}%");
            }
            if self.dialect == Dialect::TWiki
                && depth > 0
                && let Some((body, _)) = line.split_once("</blockquote>")
            {
                text.push_str(body.trim());
                *source.lines.at_mut(*at) = weavon_core::shared::str_from(line, body.len());
                break;
            }
            text.push_str(line.trim());
            *at += 1;
        }
        self.inlines(&text, depth, false)
    }

    fn block_start(&self, line: &str) -> bool {
        self.heading(line).is_some()
            || self.rule(line)
            || self.marker(line).is_some()
            || self.definition(line).is_some()
            || match self.dialect {
                Dialect::Tiki => line.starts_with("{CODE(") || tiki_table_start(line).is_some(),
                Dialect::TWiki => {
                    let line = line.trim();
                    weavon_ast::is_name!(
                        line,
                        "<noautolink>" | "</noautolink>" | "<blockquote>" | "</blockquote>"
                    ) || line.starts_with("<verbatim")
                        || twiki_open(line, "pre").is_some()
                        || twiki_open(line, "blockquote").is_some()
                        || line.starts_with("</blockquote>")
                        || pipe_line(line)
                }
                Dialect::Vim => {
                    let line = line.trim();
                    line.starts_with("{{{") || line.starts_with("{{$") || pipe_line(line)
                }
            }
    }

    fn comment(&self, line: &str) -> bool {
        let line = line.trim();
        self.dialect == Dialect::Vim && line.starts_with("%%")
            || self.dialect == Dialect::TWiki && line.starts_with("<!--") && line.ends_with("-->")
    }

    fn directive(&mut self, line: &str, depth: usize) -> Result<bool> {
        if self.dialect != Dialect::Vim {
            return Ok(false);
        }
        if let Some((key, value)) = line
            .strip_prefix('%')
            .and_then(|s| s.split_once(char::is_whitespace))
            && matches!(key, "title" | "date")
        {
            if self.meta.get(key).is_none() {
                let items = self.inlines(value, depth, false)?;
                self.meta.insert(key, MetaValue::MetaInlines(items));
            }
            return Ok(true);
        }
        Ok(line == "%nohtml" || line.starts_with("%template "))
    }

    fn heading<'a>(&self, line: &'a str) -> Option<(i64, &'a str)> {
        let (text, marker) = match self.dialect {
            Dialect::Tiki => (line, '!'),
            Dialect::TWiki => (line.strip_prefix("---")?, '+'),
            Dialect::Vim => (line.trim(), '='),
        };
        let level = text.bytes().take_while(|&b| b == marker as u8).count();
        if !(1..=6).contains(&level) {
            return None;
        }
        let text = weavon_core::shared::str_from(text, level);
        if self.dialect == Dialect::Vim {
            let text = text.strip_prefix([' ', '\t'])?;
            let end = text.trim_end_matches('=');
            let label = end.strip_suffix([' ', '\t'])?;
            if text.len() - end.len() != level
                || label.trim().is_empty()
                || label.ends_with([' ', '\t'])
            {
                return None;
            }
            return Some((level as i64, label.trim_start()));
        }
        Some((level as i64, text.trim()))
    }

    fn header(&mut self, level: i64, label: &str, line: &str, depth: usize) -> Result<Block> {
        let items = self.inlines(label, depth, false)?;
        let mut attr = Attr::default();
        if self.dialect == Dialect::Vim {
            attr.id = stringify(&items);
            if line.starts_with([' ', '\t']) {
                attr.classes
                    .push(weavon_core::shared::text_from("justcenter"));
            }
        } else if self.extensions.contains(Extension::AutoIdentifiers) {
            let base = auto_identifier(&items, self.extensions);
            attr.id = self
                .ids
                .unique(if base.is_empty() { "section" } else { &base });
        }
        Ok(Block::header(level, attr, items))
    }

    fn rule(&self, line: &str) -> bool {
        let min = if self.dialect == Dialect::TWiki { 3 } else { 4 };
        line.len() >= min && line.bytes().all(|ch| ch == b'-')
    }

    fn special(
        &mut self,
        source: &mut Lines<'_>,
        at: &mut usize,
        depth: usize,
    ) -> Result<Option<Block>> {
        match self.dialect {
            Dialect::Tiki => self.tiki_special(source, at, depth),
            Dialect::TWiki | Dialect::Vim => self.twiki_vim_special(source, at, depth),
        }
    }

    fn tiki_special(
        &mut self,
        source: &mut Lines<'_>,
        at: &mut usize,
        depth: usize,
    ) -> Result<Option<Block>> {
        let line = source.line(*at);
        if let Some(rest) = line.strip_prefix("{CODE(")
            && let Some((options, body)) = rest.split_once(")}")
        {
            let start = body.as_ptr() as usize - source.text.as_ptr() as usize;
            if let Some(end) = next_at(&source.codes, start) {
                let stop = source.end_after(end);
                let closing = source.line(stop - 1);
                if end + "{CODE}".len() != source.offsets.copy_at(stop - 1) + closing.len() {
                    return Ok(None);
                }
                *at = stop;
                let mut attr = attrs(options);
                if let Some(lang) = attr.get("colors") {
                    attr.classes.push(weavon_core::shared::text_from(lang));
                }
                if !options.is_empty() && attr.get("ln") != Some("0") {
                    attr.classes
                        .push(weavon_core::shared::text_from("numberLines"));
                }
                return Ok(Some(Block::code_block(
                    attr,
                    weavon_core::shared::text_from(weavon_core::shared::str_range(
                        source.text,
                        start,
                        end,
                    )),
                )));
            }
        }
        if let Some(body) = tiki_table_start(line) {
            let start = body.as_ptr() as usize - source.text.as_ptr() as usize;
            if let Some(end) = next_at(&source.tables, start)
                && !weavon_core::shared::str_from(source.text, end).starts_with("|||")
            {
                *at = source.end_after(end);
                return self
                    .table(
                        weavon_core::shared::str_range(source.text, start, end).lines(),
                        false,
                        depth,
                    )
                    .map(Some);
            }
        }
        if line.starts_with("::") && line.ends_with("::") && line.len() > 4 {
            *at += 1;
            let mut items = vec![Inline::Str(weavon_core::shared::text_owned(
                weavon_data::concat3(" NOT SUPPORTED: :: (centered) BEGIN: ", line, " :END "),
            ))];
            let next_line = source.line(*at);
            let next = if next_line.trim().is_empty() || self.block_start(next_line) {
                Vec::new()
            } else {
                self.paragraph(source, at, depth)?
            };
            if !next.is_empty() {
                items.push(Inline::Space);
                items.extend(next);
            }
            return Ok(Some(Block::Para(items)));
        }
        Ok(None)
    }

    fn twiki_vim_special(
        &mut self,
        source: &mut Lines<'_>,
        at: &mut usize,
        depth: usize,
    ) -> Result<Option<Block>> {
        let line = source.line(*at);
        let trimmed = line.trim_start();
        if self.dialect == Dialect::TWiki
            && let Some((info, body)) = twiki_open(line, "pre")
        {
            let start = body.as_ptr() as usize - source.text.as_ptr() as usize;
            let end = next_at(&source.pre_closes, start);
            let finish = end.unwrap_or(source.text.len());
            *at = source.lines.len();
            if let Some(end) = end {
                let stop = source.end_after(end);
                *at = stop;
                let closing = source.line(stop - 1);
                let start = closing.as_ptr() as usize - source.text.as_ptr() as usize;
                let tail = weavon_core::shared::str_from(closing, end - start + "</pre>".len());
                if !tail.trim().is_empty() {
                    *source.lines.at_mut(stop - 1) = tail;
                    *at = stop - 1;
                }
            }
            let code = weavon_core::shared::str_range(source.text, start, finish)
                .trim_matches(['\r', '\n']);
            return Ok(Some(Block::code_block(
                attrs(info),
                weavon_core::shared::text_from(code),
            )));
        }
        let info = if self.dialect == Dialect::TWiki {
            trimmed
                .strip_prefix("<verbatim")
                .and_then(|s| s.split_once('>'))
                .map(|(attr, body)| (attr, body.as_ptr() as usize - source.text.as_ptr() as usize))
        } else {
            trimmed.strip_prefix("{{{").map(|info| {
                (
                    info,
                    source
                        .offsets
                        .get(*at + 1)
                        .copied()
                        .unwrap_or(source.text.len()),
                )
            })
        };
        if let Some((info, start)) = info
            && let Some(end) = next_at(&source.codes, start)
        {
            let stop = source.end_after(end);
            let mut attr = attrs(info.trim());
            if self.dialect == Dialect::Vim && !info.is_empty() && !info.contains('=') {
                attr = class(info.trim());
            }
            let body =
                weavon_core::shared::str_range(source.text, start, end).trim_matches(['\r', '\n']);
            *at = stop;
            if self.dialect == Dialect::TWiki {
                let closing = source.line(stop - 1);
                let closing_start = closing.as_ptr() as usize - source.text.as_ptr() as usize;
                let tail = weavon_core::shared::str_from(
                    closing,
                    end - closing_start + "</verbatim>".len(),
                );
                if !tail.trim().is_empty() {
                    *source.lines.at_mut(stop - 1) = tail;
                    *at = stop - 1;
                }
            }
            return Ok(Some(Block::code_block(
                attr,
                weavon_core::shared::text_from(body),
            )));
        }
        if self.dialect == Dialect::Vim
            && let Some(info) = trimmed.strip_prefix("{{$")
            && let Some(end) = next_at(&source.math, *at + 1)
        {
            let content = join_lines(source.lines.get(*at + 1..end).unwrap_or_default());
            *at = end + 1;
            let body = if let Some((tag, first)) =
                info.strip_prefix('%').and_then(|s| s.rsplit_once('%'))
            {
                let env = match tag {
                    "align" => "aligned",
                    "multline" => "gathered",
                    tag => tag,
                };
                let first = if first.is_empty() {
                    String::new()
                } else {
                    weavon_data::concat2(first, "\n")
                };
                weavon_data::concat_slices(&[
                    "\\begin{", env, "}\n", &first, &content, "\n\\end{", env, "}",
                ])
            } else {
                content
            };
            return Ok(Some(Block::Para(vec![Inline::Math(
                MathType::DisplayMath,
                body.into(),
            )])));
        }
        if pipe_line(line) {
            let start = *at;
            while pipe_line(source.line(*at)) {
                *at += 1;
            }
            return self
                .table(
                    source
                        .lines
                        .get(start..*at)
                        .unwrap_or_default()
                        .iter()
                        .map(|line| line.trim()),
                    self.dialect == Dialect::Vim && indent(line) > 0,
                    depth,
                )
                .map(Some);
        }
        Ok(None)
    }

    fn table<'a>(
        &mut self,
        mut lines: impl Iterator<Item = &'a str>,
        centered: bool,
        depth: usize,
    ) -> Result<Block> {
        self.table_dyn(&mut lines, centered, depth)
    }

    #[inline(never)]
    fn table_dyn(
        &mut self,
        lines: &mut dyn Iterator<Item = &str>,
        centered: bool,
        depth: usize,
    ) -> Result<Block> {
        let tiki = self.dialect == Dialect::Tiki;
        let mut table = Table::default();
        let mut body = TableBody::default();
        for (index, line) in lines.enumerate() {
            let line = if tiki {
                line
            } else {
                weavon_core::shared::str_range(line, 1, line.len() - 1)
            };
            let raw = pipe_fields(line, self.dialect);
            if index == 1
                && self.dialect == Dialect::Vim
                && raw.len() == table.col_specs.len()
                && raw
                    .iter()
                    .all(|field| !field.is_empty() && field.bytes().all(|b| b == b'-'))
            {
                table.head.rows.append(&mut body.body);
                continue;
            }
            let head = index == 0
                && self.dialect == Dialect::TWiki
                && raw.iter().all(|field| twiki_header_cell(field).is_some());
            if index == 0 {
                table.col_specs = vec![
                    ColSpec {
                        align: if head {
                            Alignment::AlignLeft
                        } else {
                            Alignment::AlignDefault
                        },
                        ..ColSpec::default()
                    };
                    raw.len()
                ];
            }
            let width = table.col_specs.len();
            let mut row = Row::default();
            for (column, field) in raw.into_iter().take(width).enumerate() {
                let field = if head {
                    let (text, align) =
                        twiki_header_cell(field).unwrap_or((field, Alignment::AlignLeft));
                    table.col_specs[column].align = align;
                    text
                } else {
                    field
                };
                let items = self.inlines_with_tag_end(
                    field,
                    depth,
                    tiki,
                    self.dialect != Dialect::Vim || field.ends_with(char::is_whitespace),
                )?;
                row.cells.push(Cell {
                    content: if items.is_empty() && !tiki {
                        Vec::new()
                    } else {
                        vec![Block::Plain(items)]
                    },
                    ..Cell::default()
                });
            }
            self.charge(width - row.cells.len())?;
            row.cells.resize_with(width, Cell::default);
            if head {
                table.head.rows.push(row);
            } else {
                body.body.push(row);
            }
        }
        if table.head.rows.is_empty() {
            let width = table.col_specs.len();
            self.charge(width)?;
            let cells = (0..width)
                .map(|_| Cell {
                    content: if tiki {
                        vec![Block::Plain(vec![Inline::Str(Default::default())])]
                    } else {
                        Vec::new()
                    },
                    ..Cell::default()
                })
                .collect();
            table.head.rows.push(Row {
                cells,
                ..Row::default()
            });
        }
        table.bodies.push(body);
        let block = Block::Table(Box::new(table));
        Ok(if centered {
            Block::div(class("center"), vec![block])
        } else {
            block
        })
    }

    fn charge(&mut self, cells: usize) -> Result<()> {
        self.cells = self.cells.checked_sub(cells).ok_or_else(cell_error)?;
        Ok(())
    }
}

fn twiki_open<'a>(line: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    let line = line.trim_start();
    let body = line.strip_prefix('<')?;
    if !body.starts_with(name) {
        return None;
    }
    let tag = tag_at(line, 0)?;
    (tag.name == name && !tag.single)
        .then_some((tag.attrs, weavon_core::shared::str_from(line, tag.end)))
}

fn next_at(positions: &[usize], start: usize) -> Option<usize> {
    positions
        .get(positions.partition_point(|&at| at < start))
        .copied()
}

fn close_quote(quotes: &mut Vec<Vec<Block>>) {
    if let Some(blocks) = quotes.pop()
        && let Some(parent) = quotes.last_mut()
    {
        parent.push(Block::BlockQuote(blocks));
    }
}

fn indent(line: &str) -> usize {
    line.bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .fold(0, |at, ch| {
            if ch == b'\t' {
                at + 4 - (at % 4)
            } else {
                at + 1
            }
        })
}

fn join_lines(lines: &[&str]) -> String {
    lines
        .iter()
        .map(|line| line.trim())
        .collect::<Vec<_>>()
        .join("\n")
}

fn tiki_table_start(line: &str) -> Option<&str> {
    line.strip_prefix("||")
        .filter(|body| !body.starts_with('|'))
}

fn pipe_line(line: &str) -> bool {
    let line = line.trim();
    line.len() > 1 && line.starts_with('|') && line.ends_with('|')
}

fn twiki_header_cell(text: &str) -> Option<(&str, Alignment)> {
    let lead = text.len() - text.trim_start().len();
    let tail = text.len() - text.trim_end().len();
    let align = match (lead >= 2, tail >= 2) {
        (true, true) => Alignment::AlignCenter,
        (true, false) => Alignment::AlignRight,
        _ => Alignment::AlignLeft,
    };
    let value = text.trim().strip_prefix('*')?.strip_suffix('*')?;
    (!value.is_empty()).then_some((value, align))
}
