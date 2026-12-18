use crate::CrateResult as Result;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::{Block, Inline, ListAttributes, MathType};

use super::doku_lists::DokuList;
use super::{Writer, ensure_newline, html_attr, media_blank_gap};
use crate::Wiki;

impl Writer<'_> {
    pub(super) fn definitions(
        &mut self,
        terms: &[(Vec<Inline>, Vec<Vec<Block>>)],
        depth: usize,
    ) -> Result<String> {
        self.depth(depth)?;
        if self.wiki == Wiki::Media
            && terms.iter().any(|(_, definitions)| {
                WikiList {
                    ordered: None,
                    items: definitions,
                }
                .needs_html()
            })
        {
            let mut out = self.html_definitions(terms, depth)?;
            out.push('\n');
            return Ok(out);
        }
        if self.wiki == Wiki::Doku {
            let mut out = self.doku_list(DokuList::Definitions(terms), depth)?;
            out.push('\n');
            return Ok(out);
        }
        let mut out = String::new();
        for (term, definitions) in terms {
            let term = self.inlines(term, depth)?;
            let mut rendered = Vec::new();
            for body in definitions {
                let text = self.definition_body(body, depth)?;
                let trimmed = if self.wiki == Wiki::Jira {
                    text.strip_suffix('\n').unwrap_or(&text)
                } else {
                    text.trim_end_matches('\n')
                };
                rendered.push(trimmed.to_owned());
            }
            match self.wiki {
                Wiki::Jira => {
                    weavon_data::push_slices(
                        &mut out,
                        &["* *", &term, "*\n", &rendered.join("\n"), "\n"],
                    );
                }
                _ => {
                    let term_end = if term.ends_with('\n') { "" } else { "\n" };
                    weavon_data::push3(
                        &mut out,
                        "; ",
                        &(term.replace(':', "<nowiki>:</nowiki>")),
                        term_end,
                    );
                    for definition in rendered {
                        weavon_data::push3(&mut out, ": ", &definition, "\n");
                    }
                }
            }
        }
        out.push('\n');
        Ok(out)
    }

    /// Renders a MediaWiki definition list as an HTML `<dl>`.
    fn html_definitions(
        &mut self,
        terms: &[(Vec<Inline>, Vec<Vec<Block>>)],
        depth: usize,
    ) -> Result<String> {
        let mut out = "<dl>\n".to_owned();
        for (term, definitions) in terms {
            let term = self.inlines(term, depth)?;
            weavon_data::push3(&mut out, "<dt>", &term, "</dt>\n");
            for body in definitions {
                let content = self.html_blocks(body, depth)?;
                weavon_data::push3(&mut out, "<dd>", content.trim_end_matches('\n'), "</dd>\n");
            }
        }
        out.truncate_at(out.trim_end_matches('\n').len());
        out.push_str("</dl>\n");
        Ok(out)
    }

    /// Renders a definition list in a MediaWiki list with `prefix` before
    /// each line.
    fn media_nested_definitions(
        &mut self,
        terms: &[(Vec<Inline>, Vec<Vec<Block>>)],
        prefix: &str,
        depth: usize,
    ) -> Result<String> {
        let text = self.definitions(terms, depth + 1)?;
        let mut out = String::new();
        for line in text.trim_end_matches('\n').split('\n') {
            weavon_data::push3(&mut out, prefix, line, "\n");
        }
        Ok(out)
    }

    fn definition_body(&mut self, blocks: &[Block], depth: usize) -> Result<String> {
        self.depth(depth)?;
        if self.wiki == Wiki::Media {
            let mut text = String::new();
            for (index, block) in blocks.iter().enumerate() {
                if let Some(list) = WikiList::from_block(block) {
                    text.push_str(&self.list(list, ";", depth + 1)?);
                } else if let Block::DefinitionList(terms) = block {
                    text.push_str(&self.media_nested_definitions(terms, ";", depth)?);
                } else {
                    let prev = self.media_trim_start;
                    if index == 0 {
                        self.media_trim_start = false;
                    }
                    let rendered = self.block(block, depth);
                    self.media_trim_start = prev;
                    text.push_str(&ensure_newline(rendered?.trim_end_matches('\n').into()));
                }
            }
            return Ok(text);
        }
        let mut text = String::new();
        for block in blocks {
            if let Some(list) = WikiList::from_block(block) {
                text.push_str(&self.list(list, "*", depth + 1)?);
            } else {
                let rendered = self.block(block, depth)?;
                text.push_str(self.strip_block_suffix(block, &rendered));
                text.push('\n');
            }
        }
        Ok(text)
    }

    pub(super) fn list_block(&mut self, list: WikiList<'_>, depth: usize) -> Result<String> {
        let mut output = if self.wiki == Wiki::Doku {
            let ordered = list.ordered.is_some();
            let items = list.items;
            self.doku_list(DokuList::Items { ordered, items }, depth)?
        } else {
            let previous = std::mem::replace(&mut self.in_list, true);
            let result = if self.wiki == Wiki::Media && list.needs_html() {
                self.html_list(list, depth)
            } else {
                self.list(list, "", depth)
            };
            self.in_list = previous;
            result?
        };
        if !output.is_empty()
            && (matches!(self.wiki, Wiki::Doku | Wiki::Jira) || !output.ends_with("\n\n"))
        {
            output.push('\n');
        }
        Ok(output)
    }

    fn list(&mut self, list: WikiList<'_>, prefix: &str, depth: usize) -> Result<String> {
        self.depth(depth)?;
        let ordered = list.ordered.is_some();
        let items = list.items;
        let marker = if ordered { "#" } else { "*" };
        let line_prefix = weavon_data::concat3(prefix, marker, " ");
        let nested_prefix = weavon_data::concat2(prefix, marker);
        let mut out = String::new();
        for item in items {
            let start = out.len();
            out.push_str(&line_prefix);
            let mut first = true;
            // A nested list and a raw code block end the item line themselves.
            let mut item_line_ended = false;
            for (index, child) in item.iter().enumerate() {
                // Pandoc writes a MediaWiki list that starts an item on the
                // line of the item marker.
                let line_start = out.ends_with('\n')
                    || self.wiki == Wiki::Media && out.len() == start + line_prefix.len();
                if let Some(list) = WikiList::from_block(child) {
                    if !line_start {
                        out.push('\n');
                    }
                    out.push_str(&self.list(list, &nested_prefix, depth + 1)?);
                    item_line_ended = true;
                } else if self.wiki == Wiki::Media
                    && let Block::DefinitionList(terms) = child
                {
                    if !line_start {
                        out.push('\n');
                    }
                    out.push_str(&self.media_nested_definitions(terms, &nested_prefix, depth)?);
                    item_line_ended = true;
                } else {
                    item_line_ended = false;
                    let another_block_follows = index + 1 < item.len();
                    let text = self.block(child, depth)?;
                    if !first && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    if self.wiki == Wiki::Media && !first {
                        weavon_data::push3(
                            &mut out,
                            &nested_prefix,
                            ": ",
                            text.trim_end_matches('\n'),
                        );
                    } else if self.wiki == Wiki::Jira
                        && ends_with_display_math(child)
                        && another_block_follows
                    {
                        out.push_str(&text);
                    } else if self.wiki == Wiki::Jira {
                        out.push_str(self.strip_block_suffix(child, &text));
                    } else {
                        out.push_str(text.trim_end_matches('\n'));
                    }
                }
                first = false;
            }
            if self.wiki == Wiki::Media && out.len() == start + line_prefix.len() {
                out.pop();
            }
            if (!item_line_ended && self.wiki == Wiki::Jira) || !out.ends_with('\n') {
                out.push('\n');
            }
        }
        Ok(out)
    }

    fn html_list(&mut self, list: WikiList<'_>, depth: usize) -> Result<String> {
        self.depth(depth)?;
        let items = list.items;
        let tag = if list.ordered.is_some() { "ol" } else { "ul" };
        let mut out = weavon_data::concat2("<", tag);
        if let Some(attr) = list.ordered {
            if attr.start != 1 {
                weavon_data::push_wrap_i64(&mut out, " start=\"", attr.start, "\"");
            }
            let style = match attr.style {
                weavon_ast::ListNumberStyle::Decimal => Some("decimal"),
                weavon_ast::ListNumberStyle::Example => Some("example"),
                weavon_ast::ListNumberStyle::LowerRoman => Some("lower-roman"),
                weavon_ast::ListNumberStyle::UpperRoman => Some("upper-roman"),
                weavon_ast::ListNumberStyle::LowerAlpha => Some("lower-alpha"),
                weavon_ast::ListNumberStyle::UpperAlpha => Some("upper-alpha"),
                _ => None,
            };
            if let Some(style) = style {
                weavon_data::push3(&mut out, " style=\"list-style-type: ", style, ";\"");
            }
        }
        out.push_str(">\n");
        for item in items {
            out.push_str("<li>");
            let content = self.html_blocks(item, depth)?;
            out.push_str(content.trim_end_matches('\n'));
            out.push_str("</li>\n");
        }
        out.truncate_at(out.trim_end_matches('\n').len());
        weavon_data::push3(&mut out, "</", tag, ">\n");
        Ok(out)
    }

    fn html_blocks(&mut self, blocks: &[Block], depth: usize) -> Result<String> {
        self.depth(depth)?;
        let mut out = String::new();
        // Pandoc puts a blank line after a list or a table in HTML when a
        // block follows.
        let mut blank_before = false;
        for block in blocks {
            if std::mem::take(&mut blank_before) {
                out.push('\n');
            }
            match block {
                Block::Para(items) => {
                    weavon_data::push3(
                        &mut out,
                        "<p>",
                        &(self.inlines_with_edges(items, depth, false, false)?),
                        "</p>\n",
                    );
                }
                Block::LineBlock(lines) => {
                    let mut rendered = Vec::with_capacity(lines.len());
                    for (index, line) in lines.iter().enumerate() {
                        let trim_end = index + 1 == lines.len();
                        rendered.push(self.inlines_with_edges(line, depth + 1, true, trim_end)?);
                    }
                    weavon_data::push3(
                        &mut out,
                        "<p>",
                        &rendered.join(self.line_break()),
                        "</p>\n",
                    );
                }
                Block::BlockQuote(children) => {
                    weavon_data::push3(
                        &mut out,
                        "<blockquote>",
                        &(self.html_blocks(children, depth + 1)?),
                        "</blockquote>\n",
                    );
                }
                Block::HorizontalRule => {
                    out.extend(std::iter::repeat_n('\n', media_blank_gap(&out, 0)));
                    out.push_str("-----\n\n");
                }
                Block::BulletList(items) => {
                    out.push_str(&self.html_list(
                        WikiList {
                            ordered: None,
                            items,
                        },
                        depth + 1,
                    )?);
                }
                Block::OrderedList(b) => {
                    let (attr, items) = &**b;
                    out.push_str(&self.html_list(
                        WikiList {
                            ordered: Some(attr),
                            items,
                        },
                        depth + 1,
                    )?);
                }
                Block::DefinitionList(terms) => {
                    out.push_str(&self.html_definitions(terms, depth + 1)?);
                }
                Block::Div(b) if self.wiki == Wiki::Media => {
                    let (attr, children) = &**b;
                    let content = self.html_blocks(children, depth + 1)?;
                    weavon_data::push3(&mut out, "<div", &html_attr(attr), ">");
                    if !content.starts_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(&content);
                    // Inside a div the blank line stays after the last block.
                    if children.last().is_some_and(html_blank_after) {
                        out.push('\n');
                    }
                    out.push_str("</div>\n");
                }
                _ => out.push_str(&ensure_newline(
                    self.block(block, depth)?.trim_end_matches('\n').into(),
                )),
            }
            blank_before = html_blank_after(block);
        }
        Ok(out)
    }
}

/// Tells whether Pandoc leaves a blank line after this block in HTML.
fn html_blank_after(block: &Block) -> bool {
    matches!(
        block,
        Block::BulletList(_)
            | Block::OrderedList(_)
            | Block::DefinitionList(_)
            | Block::Table(_)
            | Block::Header(..)
            | Block::Div(..)
    )
}

#[derive(Clone, Copy)]
pub(super) struct WikiList<'a> {
    pub(super) ordered: Option<&'a ListAttributes>,
    pub(super) items: &'a [Vec<Block>],
}

impl<'a> WikiList<'a> {
    fn from_block(block: &'a Block) -> Option<Self> {
        match block {
            Block::BulletList(items) => Some(Self {
                ordered: None,
                items,
            }),
            Block::OrderedList(b) => {
                let (attr, items) = &**b;
                Some(Self {
                    ordered: Some(attr),
                    items,
                })
            }
            _ => None,
        }
    }

    /// Tells whether MediaWiki list markup cannot hold this list, so it is
    /// written as an HTML list. Wiki markup holds an item that is empty, a
    /// single paragraph, or a nested list or definition list after at most
    /// one paragraph, when each nested list can use wiki markup too.
    fn needs_html(self) -> bool {
        let mut pending = vec![self];
        while let Some(list) = pending.pop() {
            if list.ordered.is_some_and(|attr| {
                attr.start != 1
                    || attr.style != weavon_ast::ListNumberStyle::DefaultStyle
                        && attr.style != weavon_ast::ListNumberStyle::Decimal
            }) {
                return true;
            }
            for item in list.items {
                let nested = match item.as_slice() {
                    [] | [Block::Plain(_) | Block::Para(_)] => continue,
                    [Block::Plain(_) | Block::Para(_), last] | [last] => last,
                    _ => return true,
                };
                if let Block::DefinitionList(terms) = nested {
                    pending.extend(terms.iter().map(|(_, definitions)| WikiList {
                        ordered: None,
                        items: definitions,
                    }));
                } else if let Some(list) = Self::from_block(nested) {
                    pending.push(list);
                } else {
                    return true;
                }
            }
        }
        false
    }
}
pub(super) fn ends_with_display_math(mut block: &Block) -> bool {
    while let Some(WikiList { items, .. }) = WikiList::from_block(block) {
        let Some(last) = items.last().and_then(|item| item.last()) else {
            return false;
        };
        block = last;
    }
    matches!(block, Block::Plain(items) | Block::Para(items)
        if matches!(items.last(), Some(Inline::Math(MathType::DisplayMath, _))))
}
