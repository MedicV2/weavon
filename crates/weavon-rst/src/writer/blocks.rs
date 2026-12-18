use crate::CrateResult as Result;
use weavon_ast::{
    Attr, Block, Caption, Format, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, Target,
};
use weavon_core::Extension;
use weavon_core::FormatId;
use weavon_core::shared::auto_identifier;
use weavon_layout::{
    Doc, Parts, blankline, hang, literal, nest, nestle, nowrap, prefixed, real_length, space, vcat,
};

use super::Writer;
use super::inlines::image_options;

const ADMONITIONS: &[&str] = &[
    "attention",
    "caution",
    "danger",
    "error",
    "hint",
    "important",
    "note",
    "tip",
    "warning",
    "admonition",
];

impl Writer<'_> {
    pub(super) fn blocks(&mut self, blocks: &[Block], depth: usize) -> Result<Doc> {
        self.render_blocks(blocks, depth, false)
    }

    pub(super) fn render_blocks(
        &mut self,
        blocks: &[Block],
        depth: usize,
        compact_headings: bool,
    ) -> Result<Doc> {
        let mut out = Doc::default();
        self.render_blocks_into(blocks, depth, compact_headings, &mut out)?;
        Ok(out)
    }

    pub(super) fn render_blocks_into(
        &mut self,
        blocks: &[Block],
        depth: usize,
        compact_headings: bool,
        out: &mut impl Parts,
    ) -> Result<()> {
        self.check_depth(depth)?;
        let mut prev = None;
        let mut blank_before = true;
        let mut after_comment = false;
        let mut section_levels = Vec::new();
        for block in blocks {
            let level = if compact_headings && let Block::Header(b) = block {
                let (level, _, _) = &**b;
                while section_levels.last().is_some_and(|last| last >= level) {
                    section_levels.pop();
                }
                section_levels.push(*level);
                Some(section_levels.len() as i64)
            } else {
                None
            };
            let mut doc = self.block(block, depth + 1, level)?;
            let comment = !after_comment
                && matches!(block, Block::BlockQuote(_))
                && prev.is_some_and(takes_indent);
            if comment {
                doc = literal("..").above_blank(doc);
            }
            after_comment = comment;
            if prev.is_none() && leads_with_blank(block) {
                out.push(blankline());
            }
            blank_before |= leads_with_blank(block);
            if doc.is_empty() {
                blank_before |= ends_with_blank(block);
            } else {
                if blank_before {
                    out.push_below_blank(doc);
                } else {
                    out.push_below(doc);
                }
                blank_before = ends_with_blank(block);
            }
            prev = Some(block);
        }
        Ok(())
    }

    fn block(&mut self, block: &Block, depth: usize, heading_level: Option<i64>) -> Result<Doc> {
        Ok(match block {
            Block::Para(ils) if ils.iter().any(|i| matches!(i, Inline::LineBreak)) => {
                let mut out = Vec::new();
                for (idx, line) in ils.split(|i| matches!(i, Inline::LineBreak)).enumerate() {
                    if idx > 0 && line.is_empty() {
                        continue;
                    }
                    out.push(hang(2, literal("| "), self.inlines(line, depth)?));
                }
                vcat(out)
            }
            Block::Plain(ils) | Block::Para(ils) => self.inlines(ils, depth)?,
            Block::LineBlock(lines) => {
                let mut out = Vec::with_capacity(lines.len());
                for line in lines {
                    out.push(hang(2, literal("| "), self.inlines(line, depth)?));
                }
                vcat(out)
            }
            Block::Header(b) => {
                let (level, attr, ils) = &**b;
                if ils.is_empty() {
                    return Ok(Doc::default());
                }
                let title = nowrap(self.inlines(ils, depth)?);
                if depth > 1 {
                    let directive = literal(".. rubric:: ") + title;
                    let name = if attr.id.is_empty() {
                        Doc::default()
                    } else {
                        literal(crate::concat_slices(&["   :name: ", &attr.id]))
                    };
                    return Ok(directive.above(name));
                }
                let mark = match heading_level.unwrap_or(*level) {
                    1 => '=',
                    2 => '-',
                    3 => '~',
                    4 => '^',
                    5 => '\'',
                    _ => ' ',
                };
                let under = literal(mark.to_string().repeat(real_length(&title.render(None))));
                let heading = title.above(under);
                if !attr.id.is_empty() && attr.id != auto_identifier(ils, self.options.extensions) {
                    literal(crate::concat_slices(&[".. _", &attr.id, ":"])).above_blank(heading)
                } else {
                    heading
                }
            }
            Block::HorizontalRule => literal("--------------"),
            Block::BlockQuote(blocks) => nest(3, self.blocks(blocks, depth)?),
            Block::CodeBlock(b) => {
                let (attr, body) = &**b;
                self.code(attr, body)
            }
            Block::RawBlock(b) => {
                let (format, body) = &**b;
                if is_rst(format) {
                    literal(body)
                } else {
                    let format = if format == "tex" {
                        "latex"
                    } else {
                        format.as_str()
                    };
                    literal(crate::concat_slices(&[".. raw:: ", format]))
                        .above_blank(nest(3, literal(body)))
                }
            }
            Block::BulletList(items) => self.list(items, depth, |_| "-".into())?,
            Block::OrderedList(b) => {
                let (a, items) = &**b;
                self.list(items, depth, |i| number_marker(a, i))?
            }
            Block::DefinitionList(items) => {
                let mut out = Doc::default();
                let mut blank = false;
                for (term, defs) in items {
                    let term = nowrap(self.inlines(term, depth)?);
                    let mut definitions = Doc::default();
                    let mut loose = false;
                    for blocks in defs {
                        let doc = nestle(self.indented_blocks(blocks, depth)?);
                        definitions = if loose {
                            definitions.above_blank(doc)
                        } else {
                            definitions.above(doc)
                        };
                        loose = !matches!(blocks.last(), Some(Block::Plain(_)));
                    }
                    let doc = term.above(nest(3, definitions));
                    out = if blank {
                        out.above_blank(doc)
                    } else {
                        out.above(doc)
                    };
                    blank = loose;
                }
                out
            }
            Block::Div(b) => {
                let (attr, blocks) = &**b;
                self.div(attr, blocks, depth)?
            }
            Block::Figure(b) => {
                let (attr, cap, blocks) = &**b;
                self.figure(attr, cap, blocks, depth)?
            }
            Block::Table(table) => self.table(table, depth)?,
        })
    }

    fn code(&self, attr: &Attr, body: &str) -> Doc {
        if self.options.extensions.contains(Extension::LiterateHaskell)
            && attr.has_class("haskell")
            && attr.has_class("literate")
        {
            return prefixed("> ", literal(body));
        }
        let header = if let Some(lang) = code_language(attr) {
            let header = literal(crate::concat_slices(&[".. code:: ", lang]));
            if attr.has_class("numberLines") {
                let option = attr.get("startFrom").map_or_else(
                    || "   :number-lines:".into(),
                    |n| crate::concat_slices(&["   :number-lines: ", n]),
                );
                header.above(literal(option))
            } else {
                header
            }
        } else {
            literal("::")
        };
        header.above_blank(nest(3, literal(body)))
    }

    pub(super) fn indented_blocks(&mut self, blocks: &[Block], depth: usize) -> Result<Doc> {
        let body = self.blocks(blocks, depth)?;
        Ok(if matches!(blocks.first(), Some(Block::BlockQuote(_))) {
            literal("..").above_blank(body)
        } else {
            body
        })
    }

    fn list(
        &mut self,
        items: &[Vec<Block>],
        depth: usize,
        marker: impl Fn(usize) -> String,
    ) -> Result<Doc> {
        self.list_dyn(items, depth, &marker)
    }

    #[inline(never)]
    fn list_dyn(
        &mut self,
        items: &[Vec<Block>],
        depth: usize,
        marker: &dyn Fn(usize) -> String,
    ) -> Result<Doc> {
        let markers: Vec<_> = (0..items.len()).map(marker).collect();
        let width = markers.iter().map(String::len).max().unwrap_or(0) + 1;
        let mut out = Doc::default();
        let mut blank = false;
        for (item, marker) in items.iter().zip(markers) {
            let body = self.indented_blocks(item, depth)?;
            let doc = hang(width, literal(format!("{marker:<width$}")), body);
            out = if blank {
                out.above_blank(doc)
            } else {
                out.above(doc)
            };
            blank = !matches!(item.last(), Some(Block::Plain(_)));
        }
        Ok(out)
    }

    fn div(&mut self, attr: &Attr, blocks: &[Block], depth: usize) -> Result<Doc> {
        let mut content = blocks;
        let mut header = if let Some(kind) = attr
            .classes
            .iter()
            .find(|c| ADMONITIONS.contains(&c.as_str()))
        {
            if let Some((Block::Div(b), body)) = blocks.split_first()
                && b.0.has_class("title")
            {
                content = body;
            }
            literal(crate::concat_slices(&[".. ", kind, "::"]))
        } else {
            let classes = attr
                .classes
                .iter()
                .filter(|c| *c != "container")
                .map(weavon_ast::Text::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            literal(".. container::") + space() + literal(classes)
        };
        if !attr.id.is_empty() {
            header = header.above(literal(crate::concat_slices(&["   :name: ", &attr.id])));
        }
        Ok(header.above_blank(nest(3, self.indented_blocks(content, depth)?)))
    }

    fn figure(
        &mut self,
        attr: &Attr,
        caption: &Caption,
        blocks: &[Block],
        depth: usize,
    ) -> Result<Doc> {
        if let Some((a, alt, target)) = figure_image(blocks) {
            let alt = self.inlines(alt, depth)?;
            let title = if !alt.is_empty() {
                Some(alt)
            } else if !target.title.is_empty() {
                Some(literal(&target.title))
            } else {
                None
            };
            let (opts, _) = image_options(a, Some(attr), title, None);
            let head =
                literal(crate::concat_slices(&[".. figure:: ", &target.url])).above(vcat(opts));
            return Ok(head.above_blank(nest(3, self.blocks(&caption.long, depth)?)));
        }
        let body = self.blocks(blocks, depth)?;
        let caption = self.blocks(&caption.long, depth)?;
        Ok(literal(".. container:: float").above_blank(nest(3, body.above_blank(caption))))
    }
}

/// Returns the language of an RST code directive.
pub(super) fn code_language(attr: &Attr) -> Option<&str> {
    attr.classes
        .iter()
        .map(weavon_ast::Text::as_str)
        .find(|class| {
            !weavon_ast::is_name!(
                *class,
                "numberLines" | "number-lines" | "number" | "literate"
            )
        })
}

/// Whether a raw block in `format` goes into the output as it is.
fn is_rst(format: &Format) -> bool {
    format == FormatId::Rst
}

pub(super) fn leads_with_blank(block: &Block) -> bool {
    match block {
        Block::BulletList(_)
        | Block::OrderedList(..)
        | Block::DefinitionList(_)
        | Block::Table(_)
        | Block::HorizontalRule
        | Block::Div(..) => true,
        Block::CodeBlock(b) => code_language(&b.0).is_some(),
        Block::RawBlock(b) => !is_rst(&b.0),
        Block::Figure(b) => figure_image(&b.2).is_none(),
        Block::BlockQuote(_) => false,
        _ => false,
    }
}

/// Returns `true` when <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> ends the text of `blocks` with no line end:
/// the last block is raw reStructuredText with no line end of its own.
pub(super) fn ends_open(blocks: &[Block]) -> bool {
    matches!(blocks.last(), Some(Block::RawBlock(b))
        if is_rst(&b.0) && !b.1.is_empty() && !b.1.ends_with('\n'))
}

pub(super) fn ends_with_blank(block: &Block) -> bool {
    match block {
        Block::Plain(_) => false,
        Block::RawBlock(b) => !is_rst(&b.0),
        _ => true,
    }
}

fn figure_image(blocks: &[Block]) -> Option<&(Attr, Vec<Inline>, Target)> {
    if let [Block::Plain(ils) | Block::Para(ils)] = blocks
        && let [Inline::Image(b)] = ils.as_slice()
    {
        Some(b)
    } else {
        None
    }
}

fn takes_indent(block: &Block) -> bool {
    matches!(
        block,
        Block::BulletList(_)
            | Block::OrderedList(..)
            | Block::DefinitionList(_)
            | Block::CodeBlock(..)
            | Block::BlockQuote(_)
            | Block::Div(..)
            | Block::Table(_)
            | Block::RawBlock(..)
            | Block::Figure(..)
    )
}

fn number_marker(attrs: &ListAttributes, index: usize) -> String {
    if attrs.style == ListNumberStyle::DefaultStyle && attrs.delim == ListNumberDelim::DefaultDelim
    {
        return "#.".into();
    }
    let n = attrs
        .start
        .saturating_add(i64::try_from(index).unwrap_or(i64::MAX));
    let number = match attrs.style {
        ListNumberStyle::LowerAlpha | ListNumberStyle::UpperAlpha if (1..=26).contains(&n) => {
            let first = if attrs.style == ListNumberStyle::LowerAlpha {
                b'a'
            } else {
                b'A'
            };
            char::from(first + n as u8 - 1).to_string()
        }
        ListNumberStyle::LowerRoman | ListNumberStyle::UpperRoman if (1..=3999).contains(&n) => {
            let mut n = n;
            let mut out = String::new();
            for (v, numeral) in [
                (1000, "M"),
                (900, "CM"),
                (500, "D"),
                (400, "CD"),
                (100, "C"),
                (90, "XC"),
                (50, "L"),
                (40, "XL"),
                (10, "X"),
                (9, "IX"),
                (5, "V"),
                (4, "IV"),
                (1, "I"),
            ] {
                while n >= v {
                    out.push_str(numeral);
                    n -= v;
                }
            }
            if attrs.style == ListNumberStyle::LowerRoman {
                out.make_ascii_lowercase();
            }
            out
        }
        _ => n.to_string(),
    };
    match attrs.delim {
        ListNumberDelim::OneParen => crate::concat_slices(&[&number, ")"]),
        ListNumberDelim::TwoParens => crate::concat_slices(&["(", &number, ")"]),
        _ => crate::concat_slices(&[&number, "."]),
    }
}
