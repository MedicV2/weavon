use crate::CrateResult as Result;
use weavon_ast::{Block, Inline};

use super::{Writer, ensure_newline};

#[derive(Clone, Copy)]
pub(super) enum DokuList<'a> {
    Items {
        ordered: bool,
        items: &'a [Vec<Block>],
    },
    Definitions(&'a [(Vec<Inline>, Vec<Vec<Block>>)]),
}

impl<'a> DokuList<'a> {
    fn from_block(block: &'a Block) -> Option<Self> {
        match block {
            Block::BulletList(items) => Some(Self::Items {
                ordered: false,
                items,
            }),
            Block::OrderedList(b) => Some(Self::Items {
                ordered: true,
                items: &b.1,
            }),
            Block::DefinitionList(terms) => Some(Self::Definitions(terms)),
            _ => None,
        }
    }
}

impl Writer<'_> {
    pub(super) fn doku_list(&mut self, list: DokuList<'_>, depth: usize) -> Result<String> {
        self.depth(depth)?;
        let start = weavon_data::concat2(&self.doku_quote_mark(), &self.doku_list_indent());
        let previous = std::mem::replace(&mut self.in_list, true);
        // Pandoc keeps the quote marks in the items of a bullet list only.
        let quote = self.doku_quote_depth;
        if !matches!(list, DokuList::Items { ordered: false, .. }) {
            self.doku_quote_depth = 0;
        }
        self.doku_list_depth += 1;
        let mut out = String::new();
        match list {
            DokuList::Items { ordered, items } => {
                for item in items {
                    out.push_str(&start);
                    out.push_str(if ordered { "- " } else { "* " });
                    out.push_str(&self.doku_item(item, ordered, depth)?);
                }
            }
            DokuList::Definitions(terms) => {
                for (term, definitions) in terms {
                    let term = self.inlines(term, depth)?;
                    weavon_data::push_slices(&mut out, &[&start, "* **", &term, "** "]);
                    if definitions.iter().any(|body| doku_wraps(unwrap_div(body))) {
                        out.push_str("<WRAP>\n");
                        for body in definitions {
                            out.push_str(&self.doku_wrapped(body, depth)?);
                        }
                        out.push_str("</WRAP>\n");
                        continue;
                    }
                    let mut rendered = Vec::with_capacity(definitions.len());
                    for body in definitions {
                        let text = self.doku_definition(unwrap_div(body), depth)?;
                        rendered.push(text.strip_suffix('\n').unwrap_or(&text).to_owned());
                    }
                    weavon_data::push2(&mut out, &rendered.join("; "), "\n");
                }
            }
        }
        self.doku_list_depth -= 1;
        self.doku_quote_depth = quote;
        self.in_list = previous;
        Ok(out)
    }

    /// Pandoc removes one level of indent from lists in a table cell that is
    /// not in a list.
    fn doku_list_indent(&self) -> String {
        let level = self.doku_list_depth + usize::from(!self.in_doku_cell);
        "  ".repeat(level)
    }

    fn doku_item(&mut self, item: &[Block], ordered: bool, depth: usize) -> Result<String> {
        // Pandoc writes a bullet item of one block and a code block with no
        // line break before the code block.
        let glued = !ordered && matches!(item, [_, Block::CodeBlock(..)]);
        let blocks = unwrap_div(item);
        if doku_wraps(blocks) {
            let (head, tail) = if glued {
                blocks.split_at(1)
            } else {
                (blocks, &[][..])
            };
            let mut out = weavon_data::concat2("<WRAP>\n", &self.doku_wrapped(head, depth)?);
            if glued && out.ends_with('\n') {
                out.pop();
            }
            weavon_data::push2(&mut out, &self.doku_wrapped(tail, depth)?, "</WRAP>\n");
            return Ok(out);
        }
        let mut out = String::new();
        let mut line_ended = false;
        for (index, child) in blocks.iter().enumerate() {
            if let Some(list) = DokuList::from_block(child) {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&self.doku_list(list, depth + 1)?);
                line_ended = true;
                continue;
            }
            let text = self.block(child, depth)?;
            line_ended = index > 0 && matches!(child, Block::CodeBlock(..));
            if line_ended {
                if !glued && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&text);
            } else {
                out.push_str(self.strip_block_suffix(child, &text));
            }
        }
        if !line_ended || !out.ends_with('\n') {
            out.push('\n');
        }
        Ok(out)
    }

    /// Pandoc writes the blocks of a div or a quote in a `<WRAP>` item with no
    /// blank lines, as it writes the other blocks of the item.
    fn doku_wrapped(&mut self, blocks: &[Block], depth: usize) -> Result<String> {
        self.depth(depth)?;
        let mut out = String::new();
        for child in blocks {
            if let Some(list) = DokuList::from_block(child) {
                out.push_str(&self.doku_list(list, depth + 1)?);
                continue;
            }
            let (children, quote) = match child {
                Block::Div(b) => (&b.1, 0),
                Block::BlockQuote(children) => (children, 1),
                _ => {
                    let text = self.block(child, depth)?;
                    out.push_str(&doku_item_block(child, text));
                    continue;
                }
            };
            if children.is_empty() {
                out.push('\n');
                continue;
            }
            self.doku_quote_depth += quote;
            let text = self.doku_wrapped(children, depth + 1)?;
            self.doku_quote_depth -= quote;
            out.push_str(&text);
        }
        Ok(out)
    }

    fn doku_definition(&mut self, blocks: &[Block], depth: usize) -> Result<String> {
        let mut text = String::new();
        for block in blocks {
            if let Some(list) = DokuList::from_block(block) {
                text.push_str(&self.doku_list(list, depth + 1)?);
            } else {
                let rendered = self.block(block, depth)?;
                text.push_str(&doku_item_block(block, rendered));
            }
        }
        Ok(text)
    }
}

/// Pandoc writes an item that is one div as the blocks of the div.
fn unwrap_div(mut blocks: &[Block]) -> &[Block] {
    while let [Block::Div(b)] = blocks {
        blocks = &b.1;
    }
    blocks
}

/// Tells whether Pandoc writes the item in `<WRAP>` tags. Text followed by
/// lists needs no tags when no nested item needs them and each nested
/// ordered list starts at 1.
fn doku_wraps(item: &[Block]) -> bool {
    let mut pending = vec![item];
    while let Some(blocks) = pending.pop() {
        let lists = match blocks {
            [] | [Block::Plain(_) | Block::Para(_), Block::CodeBlock(..)] => continue,
            [Block::Plain(_) | Block::Para(_), lists @ ..] => lists,
            _ => return true,
        };
        for list in lists {
            match list {
                Block::BulletList(items) => pending.extend(items.iter().map(|i| unwrap_div(i))),
                Block::OrderedList(b) if b.0.start == 1 => {
                    pending.extend(b.1.iter().map(|i| unwrap_div(i)));
                }
                Block::DefinitionList(terms) => pending.extend(
                    terms
                        .iter()
                        .flat_map(|(_, bodies)| bodies)
                        .map(|body| unwrap_div(body)),
                ),
                _ => return true,
            }
        }
    }
    false
}

fn doku_item_block(block: &Block, text: String) -> String {
    match block {
        Block::RawBlock(_) if !text.is_empty() => text,
        Block::CodeBlock(..) | Block::Table(_) | Block::HorizontalRule | Block::Header(..) => {
            ensure_newline(text)
        }
        Block::Plain(_) => weavon_data::concat2(text.strip_suffix('\n').unwrap_or(&text), "\n"),
        Block::Para(_) | Block::LineBlock(_) => {
            let stripped = text
                .strip_suffix("\n\n")
                .or_else(|| text.strip_suffix('\n'))
                .unwrap_or(&text);
            weavon_data::concat2(stripped, "\n")
        }
        _ => ensure_newline(text.trim_end_matches('\n').into()),
    }
}
