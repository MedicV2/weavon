//! Captions as lines of inlines: Pandoc writes the blocks of a table or
//! figure caption as one list of inlines, with a line break between the
//! lines that the blocks give.

use crate::Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Block, Inline, Row};
use weavon_core::LogMessage;
use weavon_core::shared::stringify;
use weavon_layout::{Doc, empty, literal};

use crate::W;

/// One line of a caption.
pub(crate) struct Line {
    pub doc: Doc,
    /// The plain text of the line, as `stringify` gives it.
    pub text: String,
    /// `true` when the line has no inlines.
    pub empty: bool,
    /// `true` when the rendered inline list ended with a `Space` or `SoftBreak`.
    pub ends_space: bool,
}

impl Line {
    fn new(doc: Doc, text: String, empty: bool, ends_space: bool) -> Self {
        Line {
            doc,
            text,
            empty,
            ends_space,
        }
    }
}

/// How to walk the blocks of a caption.
#[derive(Clone, Copy)]
struct Mode {
    /// `true` when the first line and the other lines are at the start of
    /// a line of the output.
    starts: (bool, bool),
    /// `false` to find only the text of the lines.
    render: bool,
}

/// The lines of a caption joined with line breaks.
pub(crate) struct Lines {
    pub doc: Doc,
    pub text: String,
    /// `true` when the caption has no inlines, so that it is not written.
    pub empty: bool,
}

impl W<'_> {
    /// Renders caption blocks as lines joined with line breaks. `starts`
    /// tells if the first line and the other lines are at the start of a
    /// line of the output.
    pub(crate) fn caption_lines(
        &mut self,
        blocks: &[Block],
        starts: (bool, bool),
    ) -> Result<Lines> {
        let mut lines = Vec::new();
        self.caption_blocks(
            blocks,
            Mode {
                starts,
                render: true,
            },
            false,
            false,
            &mut lines,
        )?;
        Ok(self.join_lines(lines))
    }

    /// The plain text of caption blocks, as [`Self::caption_lines`] gives
    /// it, without writing anything (no notes or references are stored).
    pub(crate) fn caption_text(&mut self, blocks: &[Block]) -> Result<String> {
        let mut lines = Vec::new();
        let mode = Mode {
            starts: (false, false),
            render: false,
        };
        self.caption_blocks(blocks, mode, false, false, &mut lines)?;
        Ok(self.join_lines(lines).text)
    }

    fn join_lines(&self, lines: Vec<Line>) -> Lines {
        let empty_all = match lines.as_slice() {
            [] => true,
            [only] => only.empty,
            _ => false,
        };
        let mut doc = empty();
        let mut texts = Vec::new();
        for (index, line) in lines.into_iter().enumerate() {
            if index > 0 {
                doc += self.line_break();
            }
            doc += line.doc;
            texts.push(line.text);
        }
        Lines {
            doc,
            text: texts.join(" "),
            empty: empty_all,
        }
    }

    fn caption_blocks(
        &mut self,
        blocks: &[Block],
        mode: Mode,
        trim_first_leading: bool,
        has_more: bool,
        out: &mut Vec<Line>,
    ) -> Result<()> {
        self.enter()?;
        let result = self.caption_blocks_in(blocks, mode, trim_first_leading, has_more, out);
        self.leave();
        result
    }

    fn caption_blocks_in(
        &mut self,
        blocks: &[Block],
        mode: Mode,
        trim_first_leading: bool,
        has_more: bool,
        out: &mut Vec<Line>,
    ) -> Result<()> {
        let starts = mode.starts;
        for (block_index, block) in blocks.iter().enumerate() {
            let next_exists = has_more || block_index + 1 < blocks.len();
            let line_start = if out.is_empty() { starts.0 } else { starts.1 };
            let trim_leading = !out.is_empty() || trim_first_leading;
            let line = match block {
                Block::Plain(inlines) | Block::Para(inlines) => self.caption_inlines(
                    inlines,
                    line_start,
                    trim_leading,
                    next_exists,
                    mode.render,
                )?,
                Block::Header(b) => {
                    let (_, _, inlines) = &**b;
                    self.caption_inlines(
                        inlines,
                        line_start,
                        trim_leading,
                        next_exists,
                        mode.render,
                    )?
                }
                Block::LineBlock(lines) => {
                    let mut parts = Vec::new();
                    let mut ends_space = false;
                    for (index, inlines) in lines.iter().enumerate() {
                        let start = if index == 0 { line_start } else { starts.1 };
                        let lead = index == 0 && trim_leading;
                        let trim = next_exists && index + 1 == lines.len();
                        let part = self.caption_inlines(inlines, start, lead, trim, mode.render)?;
                        ends_space = part.ends_space;
                        parts.push(part);
                    }
                    let joined = self.join_lines(parts);
                    Line::new(joined.doc, joined.text, joined.empty, ends_space)
                }
                Block::CodeBlock(b) => {
                    let (attr, text) = &**b;
                    let doc = if mode.render {
                        self.code(attr, text)
                    } else {
                        empty()
                    };
                    Line::new(doc, text.to_string(), false, false)
                }
                Block::RawBlock(b) => {
                    let (format, text) = &**b;
                    let doc = if mode.render {
                        self.raw_inline(&format.as_str().to_lowercase(), text)
                            .unwrap_or_else(|| {
                                self.messages.push(LogMessage::BlockNotRendered(
                                    weavon_native::show_block(block, self.max_depth),
                                ));
                                empty()
                            })
                    } else {
                        empty()
                    };
                    Line::new(doc, String::new(), false, false)
                }
                Block::HorizontalRule => Line::new(empty(), String::new(), true, false),
                Block::BlockQuote(inner) => {
                    self.caption_blocks(inner, mode, trim_leading, next_exists, out)?;
                    continue;
                }
                Block::Div(b) => {
                    let (_, inner) = &**b;
                    self.caption_blocks(inner, mode, trim_leading, next_exists, out)?;
                    continue;
                }
                Block::Figure(b) => {
                    let (_, _, inner) = &**b;
                    self.caption_blocks(inner, mode, trim_leading, next_exists, out)?;
                    continue;
                }
                Block::BulletList(items) => {
                    let items: Vec<&[Block]> = items.iter().map(Vec::as_slice).collect();
                    self.caption_items(&items, line_start, trim_leading, mode)?
                }
                Block::OrderedList(b) => {
                    let (_, items) = &**b;
                    let items: Vec<&[Block]> = items.iter().map(Vec::as_slice).collect();
                    self.caption_items(&items, line_start, trim_leading, mode)?
                }
                Block::DefinitionList(items) => {
                    let mut doc = empty();
                    let mut text = String::new();
                    let mut prev_ends_space = false;
                    for (index, (term, definitions)) in items.iter().enumerate() {
                        let start = index == 0 && line_start;
                        let term_lead = if index == 0 {
                            trim_leading
                        } else {
                            prev_ends_space
                        };
                        let term_line =
                            self.caption_inlines(term, start, term_lead, false, mode.render)?;
                        let definitions: Vec<&[Block]> =
                            definitions.iter().map(Vec::as_slice).collect();
                        let rest = self.caption_items(&definitions, false, true, mode)?;
                        prev_ends_space = rest.ends_space;
                        doc += term_line.doc + literal(": ") + rest.doc;
                        text.push_str(&term_line.text);
                        text.push_str(": ");
                        text.push_str(&rest.text);
                    }
                    Line::new(doc, text, items.is_empty(), prev_ends_space)
                }
                Block::Table(table) => {
                    let bodies = table
                        .bodies
                        .iter()
                        .flat_map(|b| b.head.iter().chain(&b.body));
                    let rows: Vec<&Row> = table
                        .head
                        .rows
                        .iter()
                        .chain(bodies)
                        .chain(&table.foot.rows)
                        .collect();
                    for row in rows {
                        let start = if out.is_empty() { starts.0 } else { starts.1 };
                        let row_lead = !out.is_empty() || trim_first_leading;
                        let cells: Vec<&[Block]> =
                            row.cells.iter().map(|c| c.content.as_slice()).collect();
                        let line = self.caption_items(&cells, start, row_lead, mode)?;
                        out.push(line);
                    }
                    continue;
                }
            };
            out.push(line);
        }
        Ok(())
    }

    fn caption_inlines(
        &mut self,
        inlines: &[Inline],
        line_start: bool,
        trim_leading: bool,
        trim_trailing: bool,
        render: bool,
    ) -> Result<Line> {
        let mut trimmed = inlines;
        if trim_leading && matches!(trimmed.first(), Some(Inline::Space | Inline::SoftBreak)) {
            trimmed = trimmed.at(1..);
        }
        if trim_trailing && matches!(trimmed.last(), Some(Inline::Space | Inline::SoftBreak)) {
            trimmed = &trimmed[..trimmed.len() - 1];
        }
        let ends_space = matches!(trimmed.last(), Some(Inline::Space | Inline::SoftBreak));
        let doc = if render {
            self.inline_list(trimmed, line_start)?
        } else {
            empty()
        };
        Ok(Line::new(
            doc,
            stringify(inlines).into_string(),
            inlines.is_empty(),
            ends_space,
        ))
    }

    /// The items of a list as one line: the lines of each item joined with
    /// line breaks, and the items one after the other.
    fn caption_items(
        &mut self,
        items: &[&[Block]],
        line_start: bool,
        trim_first_leading: bool,
        mode: Mode,
    ) -> Result<Line> {
        let mut doc = empty();
        let mut text = String::new();
        let mut empty_all = true;
        let mut prev_ends_space = false;
        for (index, item) in items.iter().enumerate() {
            let mut lines = Vec::new();
            let start = index == 0 && line_start;
            let lead = if index == 0 {
                trim_first_leading
            } else {
                prev_ends_space
            };
            let item_mode = Mode {
                starts: (start, mode.starts.1),
                ..mode
            };
            self.caption_blocks(item, item_mode, lead, false, &mut lines)?;
            if let Some(last) = lines.last() {
                prev_ends_space = last.ends_space;
            }
            let joined = self.join_lines(lines);
            doc += joined.doc;
            text.push_str(&joined.text);
            empty_all &= joined.empty;
        }
        Ok(Line::new(doc, text, empty_all, prev_ends_space))
    }
}
