use super::*;

impl Renderer<'_> {
    /// Writes a div as a Typst block. Like Pandoc, a div that starts with a
    /// heading without an identifier is a section: its blocks are written
    /// without a block, and the heading takes the identifier of the div.
    pub(super) fn div(&mut self, attr: &Attr, blocks: &[Block], depth: usize) -> Result<Doc> {
        if attr.id == "refs"
            && (attr.has_class("hanging-indent") || attr.get("entry-spacing").is_some())
        {
            self.csl = attr.clone();
        }
        if is_section(blocks) {
            let mut blocks = blocks.to_vec();
            if let Some(Block::Header(header)) = blocks.first_mut() {
                header.1.id = attr.id.clone();
            }
            let body = self.blocks(&blocks, depth)?;
            return Ok(match blocks.last() {
                Some(
                    Block::Plain(_) | Block::Header(..) | Block::RawBlock(..) | Block::Div(..),
                ) => body,
                _ => body + blankline(),
            });
        }
        let (params, settings) = properties(attr, attr.get("lang"), self.native);
        let head = if params.is_empty() {
            "#block[\n".into()
        } else {
            weavon_data::concat3("#block(", &(params.join(", ")), ")[\n")
        };
        let tail = block_label(attr);
        let body = self.blocks(blocks, depth)?;
        let separator = if blocks.is_empty() {
            ""
        } else if !body.is_empty()
            && !matches!(
                blocks.last(),
                Some(Block::Plain(_) | Block::Header(..) | Block::RawBlock(..) | Block::Div(..))
            )
        {
            "\n\n"
        } else {
            "\n"
        };
        Ok(surround(
            if settings.is_empty() {
                head
            } else {
                weavon_data::concat3(&head, &settings, "\n")
            },
            body,
            if tail.is_empty() {
                weavon_data::concat2(separator, "]")
            } else {
                weavon_data::concat3(separator, "] ", &tail)
            },
        ))
    }
}

/// True for the blocks of a div that Pandoc writes as a section.
pub(super) fn is_section(blocks: &[Block]) -> bool {
    matches!(blocks, [Block::Header(header), ..] if header.1.id.is_empty())
}
