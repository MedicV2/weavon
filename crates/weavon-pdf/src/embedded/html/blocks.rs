//! Blocks from the parts of a sequence: `<div>`, `<p>`, `<figure>` and
//! runs of inline parts, which become paragraphs.

use weavon_ast::slicing::EditExt as _;
use weavon_ast::{Block, Caption};
use weavon_core::NodePath;

use super::parse::{Elem, Part, Tok};
use super::{Converter, Element, Place, Sequence, Source, attr_of, is_blank};
use crate::PdfResult;

/// The keys of the HTML attributes that a `<div>` or a `<figure>` keeps.
const BOX_KEYS: [&str; 3] = ["style", "dir", "lang"];

pub(super) struct BlockOut {
    parent: NodePath,
    offset: u32,
    pub(super) blocks: Vec<Block>,
    /// Inline parts that wait for the next block.
    run: Vec<Part>,
    /// A run becomes a paragraph (`<p>`) and not plain text.
    para: bool,
}

impl BlockOut {
    pub(super) fn new(parent: NodePath, offset: u32) -> Self {
        BlockOut {
            parent,
            offset,
            blocks: Vec::new(),
            run: Vec::new(),
            para: false,
        }
    }

    pub(super) fn next(&self) -> NodePath {
        let index = u32::try_from(self.blocks.len()).unwrap_or(u32::MAX);
        self.parent.child(self.offset.saturating_add(index))
    }
}

impl Converter<'_> {
    pub(super) fn block_parts(
        &mut self,
        sequence: &mut Sequence,
        parts: Vec<Part>,
        out: &mut BlockOut,
        depth: usize,
    ) -> PdfResult<()> {
        for part in parts {
            if is_inline_part(sequence, &part) {
                out.run.push(part);
                continue;
            }
            self.flush_run(sequence, out, depth)?;
            match part {
                Part::Native(item) => self.native_block(sequence, item, out, depth)?,
                Part::Pass(tok) => self.native_block(sequence, tok.item, out, depth)?,
                Part::Elem(elem) => self.block_elem(sequence, *elem, out, depth)?,
                Part::Text(_) | Part::Style(_) => {}
            }
        }
        Ok(())
    }

    /// Ends the run of inline parts with a paragraph.
    pub(super) fn flush_run(
        &mut self,
        sequence: &mut Sequence,
        out: &mut BlockOut,
        depth: usize,
    ) -> PdfResult<()> {
        let run = std::mem::take(&mut out.run);
        let Some(first) = run.iter().find_map(first_tok) else {
            return Ok(());
        };
        if run.iter().all(|part| is_blank(sequence, part)) {
            return Ok(());
        }
        let path = out.next();
        let mut inlines = super::inlines::InlineOut::new(path.clone(), true);
        self.inline_parts(sequence, run, &mut inlines, depth + 1)?;
        let inlines = inlines.finish();
        if inlines.is_empty() {
            return Ok(());
        }
        self.origins.generated(path, sequence.original(first.item));
        out.blocks.push(if out.para {
            Block::Para(inlines)
        } else {
            Block::Plain(inlines)
        });
        Ok(())
    }

    /// Moves a native block, or a raw block that the step keeps, to the
    /// output. Each token of a kept raw block stays in it, so the block
    /// moves once.
    fn native_block(
        &mut self,
        sequence: &mut Sequence,
        item: u32,
        out: &mut BlockOut,
        depth: usize,
    ) -> PdfResult<()> {
        let prepared = out.next();
        let Some(Source::Block(mut block)) = self.take_source(sequence, item, prepared.clone())
        else {
            return Ok(());
        };
        if out.para
            && let Block::Plain(inlines) = block
        {
            block = Block::Para(inlines);
        }
        let place = Place {
            original: sequence.original(item),
            prepared,
        };
        self.walk_block(&mut block, &place, depth + 1)?;
        out.blocks.push(block);
        Ok(())
    }

    fn block_elem(
        &mut self,
        sequence: &mut Sequence,
        elem: Elem,
        out: &mut BlockOut,
        depth: usize,
    ) -> PdfResult<()> {
        match elem.element {
            Element::Div => {
                let path = out.next();
                let attr = self.open_attr(sequence, &elem, &BOX_KEYS);
                let blocks = self.blocks_of(sequence, elem.parts, path.clone(), 0, depth)?;
                self.origins
                    .generated(path, sequence.original(elem.open.item));
                out.blocks.push(Block::div(attr, blocks));
            }
            Element::P | Element::FigCaption => {
                self.mark_elem(sequence, &elem, true);
                let para = std::mem::replace(&mut out.para, true);
                self.block_parts(sequence, elem.parts, out, depth)?;
                self.flush_run(sequence, out, depth)?;
                out.para = para;
            }
            Element::Figure => self.figure(sequence, elem, out, depth)?,
            Element::Table => self.table(sequence, elem, out, depth)?,
            _ => {
                self.mark_elem(sequence, &elem, false);
                out.run.push(Part::Pass(elem.open));
                self.block_parts(sequence, elem.parts, out, depth)?;
            }
        }
        Ok(())
    }

    /// Makes a figure. The first direct `<figcaption>` is the caption; a
    /// later one is a paragraph of the figure.
    fn figure(
        &mut self,
        sequence: &mut Sequence,
        elem: Elem,
        out: &mut BlockOut,
        depth: usize,
    ) -> PdfResult<()> {
        let path = out.next();
        let attr = self.open_attr(sequence, &elem, &BOX_KEYS);
        let mut parts = elem.parts;
        let caption_at = parts
            .iter()
            .position(|part| matches!(part, Part::Elem(e) if e.element == Element::FigCaption));
        let long = match caption_at.map(|at| parts.remove_at(at)) {
            Some(Part::Elem(caption)) => {
                self.mark_elem(sequence, &caption, true);
                self.blocks_of(sequence, caption.parts, path.child(0), 0, depth)?
            }
            _ => Vec::new(),
        };
        let blocks = self.blocks_of(sequence, parts, path.clone(), 1, depth)?;
        self.origins
            .generated(path, sequence.original(elem.open.item));
        let caption = Caption { short: None, long };
        out.blocks.push(Block::figure(attr, caption, blocks));
        Ok(())
    }

    /// Returns the blocks of the parts of an element at a prepared path.
    pub(super) fn blocks_of(
        &mut self,
        sequence: &mut Sequence,
        parts: Vec<Part>,
        parent: NodePath,
        offset: u32,
        depth: usize,
    ) -> PdfResult<Vec<Block>> {
        let mut out = BlockOut::new(parent, offset);
        self.block_parts(sequence, parts, &mut out, depth + 1)?;
        self.flush_run(sequence, &mut out, depth + 1)?;
        Ok(out.blocks)
    }

    /// Records that the PDF shows (`true`) or skips the tags of an element.
    pub(super) fn mark_elem(&mut self, sequence: &mut Sequence, elem: &Elem, shown: bool) {
        sequence.mark(elem.open, shown);
        if let Some(close) = elem.close {
            sequence.mark(close, shown);
        }
    }

    /// Returns the attributes of the open tag of an element, which the PDF shows.
    pub(super) fn open_attr(
        &mut self,
        sequence: &mut Sequence,
        elem: &Elem,
        keys: &[&str],
    ) -> weavon_ast::Attr {
        self.mark_elem(sequence, elem, true);
        sequence
            .token(elem.open)
            .map(|token| attr_of(token, keys))
            .unwrap_or_default()
    }
}

/// Returns `true` for a part that goes in a run of inline content.
fn is_inline_part(sequence: &Sequence, part: &Part) -> bool {
    match part {
        Part::Text(_) | Part::Style(_) => true,
        Part::Pass(tok) => sequence.is_used(tok.item),
        Part::Elem(elem) => match elem.element {
            Element::A => !holds_blocks(sequence, &elem.parts),
            element => element == Element::Img || element == Element::Br,
        },
        Part::Native(_) => false,
    }
}

fn holds_blocks(sequence: &Sequence, parts: &[Part]) -> bool {
    parts.iter().any(|part| match part {
        Part::Elem(elem) => !elem.element.is_inline() || holds_blocks(sequence, &elem.parts),
        _ => !is_inline_part(sequence, part),
    })
}

/// Returns the first token of a part, for the origin of a paragraph.
fn first_tok(part: &Part) -> Option<Tok> {
    match part {
        Part::Text(tok) | Part::Style(tok) | Part::Pass(tok) => Some(*tok),
        Part::Elem(elem) => Some(elem.open),
        Part::Native(_) => None,
    }
}
