//! The inlines of a list of blocks, as Pandoc builds them where a format
//! has room only for inline text, such as the caption of a pipe table.

use crate::shared::IntoText;
use weavon_ast::{Block, Inline};

/// Converts `blocks` to inlines.
///
/// Blocks are joined with [`Inline::LineBreak`]. The items of a list, the
/// definitions of a term and the cells of a table row are joined with
/// nothing, and the rows of a table with a line break. A definition list
/// gives each term followed by `: `. A code block or a raw block becomes the
/// matching inline, a horizontal rule gives nothing, and a figure gives its
/// body without its caption. At each join, two adjacent inlines merge as
/// the `Inlines` monoid of `pandoc-types` merges them: spaces and breaks
/// collapse, adjacent strings join, and adjacent emphasis of the same kind
/// combines.
///
/// Returns `None` when the blocks nest deeper than `max_depth`.
pub fn blocks_to_inlines(blocks: &[Block], max_depth: usize) -> Option<Vec<Inline>> {
    let mut out = Vec::new();
    join_blocks(&mut out, blocks, max_depth)?;
    Some(out)
}

fn join_blocks(out: &mut Vec<Inline>, blocks: &[Block], depth: usize) -> Option<()> {
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            append(out, vec![Inline::LineBreak]);
        }
        block_inlines(out, block, depth)?;
    }
    Some(())
}

fn block_inlines(out: &mut Vec<Inline>, block: &Block, depth: usize) -> Option<()> {
    let depth = depth.checked_sub(1)?;
    match block {
        Block::Plain(inlines) | Block::Para(inlines) => append(out, inlines.clone()),
        Block::Header(b) => append(out, b.2.clone()),
        Block::LineBlock(lines) => {
            let mut joined = Vec::new();
            for (index, line) in lines.iter().enumerate() {
                if index > 0 {
                    joined.push(Inline::LineBreak);
                }
                joined.extend(line.iter().cloned());
            }
            append(out, joined);
        }
        Block::CodeBlock(b) => {
            let (attr, text) = &**b;
            append(out, vec![Inline::code(attr.clone(), text.clone())]);
        }
        Block::RawBlock(b) => {
            let (format, text) = &**b;
            append(out, vec![Inline::raw_inline(format.clone(), text.clone())]);
        }
        Block::BlockQuote(blocks) => join_blocks(out, blocks, depth)?,
        Block::Div(b) => join_blocks(out, &b.1, depth)?,
        Block::Figure(b) => join_blocks(out, &b.2, depth)?,
        Block::BulletList(items) => {
            for item in items {
                append_part(out, item, depth)?;
            }
        }
        Block::OrderedList(b) => {
            for item in &b.1 {
                append_part(out, item, depth)?;
            }
        }
        Block::DefinitionList(items) => {
            for (term, definitions) in items {
                append(out, term.clone());
                append(out, vec![Inline::Str(":".into_text()), Inline::Space]);
                for definition in definitions {
                    append_part(out, definition, depth)?;
                }
            }
        }
        Block::HorizontalRule => {}
        Block::Table(table) => {
            let rows = table
                .head
                .rows
                .iter()
                .chain(
                    table
                        .bodies
                        .iter()
                        .flat_map(|body| body.head.iter().chain(&body.body)),
                )
                .chain(&table.foot.rows);
            for (index, row) in rows.enumerate() {
                if index > 0 {
                    append(out, vec![Inline::LineBreak]);
                }
                for cell in &row.cells {
                    append_part(out, &cell.content, depth)?;
                }
            }
        }
    }
    Some(())
}

/// Appends a group of blocks as one unit, so that merges happen only at its
/// edges.
fn append_part(out: &mut Vec<Inline>, blocks: &[Block], depth: usize) -> Option<()> {
    let mut part = Vec::new();
    join_blocks(&mut part, blocks, depth)?;
    append(out, part);
    Some(())
}

fn append(out: &mut Vec<Inline>, items: Vec<Inline>) {
    let mut items = items.into_iter();
    let Some(first) = items.next() else {
        return;
    };
    match out.pop() {
        Some(last) => merge(out, last, first),
        None => out.push(first),
    }
    out.extend(items);
}

fn merge(out: &mut Vec<Inline>, left: Inline, right: Inline) {
    use Inline::*;
    let merged = match (left, right) {
        (Space, Space) => Space,
        (Space | SoftBreak, SoftBreak) | (SoftBreak, Space) => SoftBreak,
        (Space | SoftBreak, LineBreak) | (LineBreak, Space | SoftBreak) => LineBreak,
        (Str(a), Str(b)) => Str(a + &b),
        (Emph(a), Emph(b)) => Emph(concat(a, b)),
        (Underline(a), Underline(b)) => Underline(concat(a, b)),
        (Strong(a), Strong(b)) => Strong(concat(a, b)),
        (Strikeout(a), Strikeout(b)) => Strikeout(concat(a, b)),
        (Superscript(a), Superscript(b)) => Superscript(concat(a, b)),
        (Subscript(a), Subscript(b)) => Subscript(concat(a, b)),
        (left, right) => {
            out.push(left);
            right
        }
    };
    out.push(merged);
}

fn concat(mut first: Vec<Inline>, second: Vec<Inline>) -> Vec<Inline> {
    first.extend(second);
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> Inline {
        Inline::Str(text.into())
    }

    #[test]
    fn joins_blocks_with_breaks_and_items_with_nothing() {
        let blocks = [
            Block::Plain(vec![s("a"), Inline::Space]),
            Block::BulletList(vec![
                vec![Block::Plain(vec![s("b")])],
                vec![],
                vec![Block::Plain(vec![s("c")])],
            ]),
            Block::HorizontalRule,
        ];
        assert_eq!(
            blocks_to_inlines(&blocks, 10).unwrap(),
            vec![s("a"), Inline::LineBreak, s("bc"), Inline::LineBreak]
        );
        assert_eq!(
            blocks_to_inlines(&[Block::BulletList(vec![vec![]])], 10).unwrap(),
            vec![]
        );
    }

    #[test]
    fn stops_at_the_depth_limit() {
        let mut block = Block::Plain(vec![s("a")]);
        for _ in 0..5 {
            block = Block::BlockQuote(vec![block]);
        }
        assert!(blocks_to_inlines(std::slice::from_ref(&block), 5).is_none());
        assert!(blocks_to_inlines(std::slice::from_ref(&block), 6).is_some());
    }

    #[test]
    fn line_block_joins_lines_without_merging_boundaries() {
        let blocks = [Block::LineBlock(vec![
            vec![s("a"), Inline::SoftBreak],
            vec![Inline::Space, s("b")],
        ])];
        assert_eq!(
            blocks_to_inlines(&blocks, 10).unwrap(),
            vec![
                s("a"),
                Inline::SoftBreak,
                Inline::LineBreak,
                Inline::Space,
                s("b"),
            ]
        );
    }
}
