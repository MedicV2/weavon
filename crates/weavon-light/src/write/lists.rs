use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Block, Inline};
use weavon_layout as layout;
use weavon_layout::{Doc, literal};

use super::State;
use super::blocks::{ends_plain, muse_blank_before, textile_native_code};
use crate::Format;

impl<'a, 'd> State<'a, 'd> {
    pub(super) fn list(
        &mut self,
        items: &'d [Vec<Block>],
        ordered: Option<weavon_ast::ListAttributes>,
    ) -> Result<Doc> {
        use Format::*;
        let mut out = Doc::default();
        let kind = if ordered.is_some() { "#" } else { "*" };
        self.list.push(kind);
        let loose = match self.format {
            Haddock => !items.iter().all(|item| starts_plain(item)),
            Vimdoc => items
                .iter()
                .any(|item| matches!(item.first(), Some(Block::Para(_)))),
            _ => false,
        };
        for (index, blocks) in items.iter().enumerate() {
            let prefix = match self.format {
                Textile => match ordered {
                    Some(attr) if index == 0 && attr.start > 1 => {
                        weavon_data::wrap_i64(&self.list.concat(), attr.start, " ")
                    }
                    _ => weavon_data::concat2(&(self.list.concat()), " "),
                },
                Muse | Haddock | Vimdoc => {
                    let pad = if self.format == Muse && self.list.len() == 1 {
                        " "
                    } else {
                        ""
                    };
                    if let Some(attr) = ordered {
                        let n = attr.start.saturating_add(index as i64);
                        let marker = list_marker(attr, n, self.format);
                        if self.format == Haddock {
                            format!("{marker:4}")
                        } else {
                            weavon_data::concat3(pad, &marker, " ")
                        }
                    } else if self.format == Haddock {
                        "-   ".into()
                    } else {
                        weavon_data::concat2(pad, "- ")
                    }
                }
                T2t => {
                    let indent = 2 * (self.list.len() - 1);
                    self.charge_generated(indent + 2)?;
                    let marker = if ordered.is_some() { "+ " } else { "- " };
                    format!("{:indent$}{marker}", "")
                }
                Opml => "- ".into(),
            };
            if self.format == Haddock {
                let body = self.blocks(blocks)?;
                self.charge_generated(prefix.len())?;
                let mut item = layout::hang(prefix.len(), literal(prefix.as_str()), body);
                if !haddock_ends_plain(blocks) {
                    item += layout::blankline();
                }
                out = if loose {
                    out.above_blank(item)
                } else {
                    out.above(item)
                };
                continue;
            }
            let mut item = Doc::default();
            let mut started = false;
            let mut blank_before = false;
            for (i, block) in blocks.iter().enumerate() {
                let body = self.block(block)?;
                if self.format == Vimdoc
                    && body.is_empty()
                    && !writes_blank_line_when_empty(block)
                    && (started
                        || blocks[i + 1..]
                            .first()
                            .is_some_and(|next| !matches!(next, Block::Table(_))))
                {
                    continue;
                }
                let first = if self.format == Vimdoc {
                    !started
                } else {
                    i == 0
                };
                started = true;
                let nested = matches!(block, Block::BulletList(_) | Block::OrderedList(..));
                if first {
                    item = if nested && self.format == T2t {
                        literal(prefix.as_str()) + body
                    } else if nested && matches!(self.format, Muse | Vimdoc) {
                        // A Muse or Vimdoc list that opens an item starts on the
                        // marker line.
                        self.charge_generated(prefix.len())?;
                        layout::hang(prefix.len(), literal(prefix.as_str()), body)
                    } else if nested {
                        literal(prefix.trim_end()).above(body)
                    } else if self.format == Textile {
                        literal(prefix.as_str()) + body
                    } else if self.format == T2t && matches!(block, Block::HorizontalRule) {
                        // A txt2tags rule needs a line of its own.
                        literal(prefix.as_str()).above(body)
                    } else if self.format == T2t {
                        let rendered = self.render_unwrapped(&body)?;
                        let trimmed = rendered.trim_end_matches([' ', '\n']);
                        literal(prefix.as_str()) + literal(trimmed)
                    } else {
                        self.charge_generated(prefix.len())?;
                        let body = if self.format == Muse && muse_blank_before(block) {
                            layout::blankline() + body
                        } else {
                            body
                        };
                        layout::hang(prefix.len(), literal(prefix.as_str()), body)
                    };
                } else {
                    let indent = if matches!(self.format, Textile | T2t) {
                        0
                    } else {
                        prefix.len()
                    };
                    self.charge_generated(indent)?;
                    let body = layout::nest(indent, body);
                    // As between top level blocks, a Muse block follows a
                    // plain block without an empty line. So does a Vimdoc
                    // block other than a table, since a Vimdoc header brings
                    // its own.
                    let after_plain = match self.format {
                        Muse => !muse_blank_before(block) && ends_plain(blocks.at(i - 1)),
                        Vimdoc => !matches!(block, Block::Table(_)) && !blank_before,
                        _ => false,
                    };
                    let t2t_rule = self.format == T2t && matches!(block, Block::HorizontalRule);
                    item = if self.format == Vimdoc
                        && blank_before
                        && body.is_empty()
                        && matches!(block, Block::Table(_))
                    {
                        // Pandoc writes the blank line before a table without
                        // rows.
                        item + layout::blankline() + layout::vfill("")
                    } else if self.format == T2t && !t2t_rule
                        || after_plain
                        || nested
                            && !(matches!(self.format, Muse | Vimdoc)
                                && matches!(blocks.first(), Some(Block::Para(_))))
                    {
                        item.above(body)
                    } else {
                        item.above_blank(body)
                    };
                }
                blank_before = vimdoc_blank_after(block, blank_before);
            }
            if blocks.is_empty() {
                // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> keeps the space after the marker of an empty
                // Textile or txt2tags item.
                item = if matches!(self.format, Textile | T2t) {
                    literal(prefix.as_str())
                } else {
                    literal(prefix.trim_end())
                };
            }
            out = if loose {
                out.above_blank(item)
            } else {
                out.above(item)
            };
        }
        self.list.pop();
        if self.format == T2t && !self.list.is_empty() {
            // A txt2tags list in an item ends without the space of an empty item.
            out = layout::strip_suffix(out, " ").0;
        }
        Ok(out)
    }

    pub(super) fn definitions(
        &mut self,
        items: &'d [(Vec<Inline>, Vec<Vec<Block>>)],
    ) -> Result<Doc> {
        let mut out = Doc::default();
        let mut definitions = items.iter().flat_map(|(_, definitions)| definitions);
        let loose = match self.format {
            Format::Haddock => !definitions.all(|blocks| starts_plain(blocks)),
            Format::Vimdoc => {
                definitions.any(|blocks| matches!(blocks.first(), Some(Block::Para(_))))
            }
            _ => false,
        };
        let t2t_indent = 2 * self.list.len();
        let t2t_lead = t2t_indent + 2;
        for (term, definitions) in items {
            let term = match (self.format, term.as_slice()) {
                (Format::Vimdoc, [Inline::Code(b)]) if !b.0.id.is_empty() => {
                    let (attr, code) = &**b;
                    self.charge_generated(self.columns)?;
                    literal(self.vim_tag(code, &attr.id, true))
                }
                (Format::Vimdoc, [Inline::Span(b)]) if !b.0.id.is_empty() => {
                    let (attr, xs) = &**b;
                    let doc = self.inlines(xs)?;
                    let label = self.render_unwrapped(&doc)?;
                    self.charge_generated(self.columns)?;
                    literal(self.vim_tag(&label, &attr.id, true))
                }
                _ => {
                    let prev =
                        std::mem::replace(&mut self.muse_single_line, self.format == Format::Muse);
                    let doc = self.inlines(term)?;
                    self.muse_single_line = prev;
                    if matches!(self.format, Format::Muse | Format::Vimdoc) {
                        layout::nowrap(doc)
                    } else {
                        doc
                    }
                }
            };
            let mut row = match self.format {
                Format::Textile => literal("<dt>") + term + literal("</dt>"),
                Format::T2t => {
                    self.charge_generated(t2t_indent)?;
                    literal(" ".repeat(t2t_indent) + ": **") + term + literal("**")
                }
                Format::Haddock => literal("[") + term + literal("]"),
                Format::Muse => literal(" ") + term + literal(" :: "),
                _ => term,
            };
            let muse_indent = row.offset();
            for (index, blocks) in definitions.iter().enumerate() {
                if self.format == Format::Muse {
                    self.list.push("");
                }
                let prior_definition = self.textile_definition;
                self.textile_definition |= self.format == Format::Textile;
                let body = if self.format == Format::T2t {
                    let mut body = Doc::default();
                    for (i, block) in blocks.iter().enumerate() {
                        let rendered = self.block(block)?;
                        body = if i == 0 {
                            if matches!(block, Block::OrderedList(..) | Block::BulletList(_)) {
                                self.charge_generated(t2t_lead)?;
                                let lead = literal(" ".repeat(t2t_lead));
                                body.above(layout::nest(2, lead + rendered))
                            } else {
                                let text = self.render_unwrapped(&rendered)?;
                                let trimmed = text.trim_end_matches([' ', '\n']);
                                self.charge_generated(t2t_lead)?;
                                let lead = literal(" ".repeat(t2t_lead));
                                body.above(lead + literal(trimmed))
                            }
                        } else if matches!(block, Block::BlockQuote(_)) {
                            body.above_blank(rendered)
                        } else if matches!(block, Block::OrderedList(..) | Block::BulletList(_)) {
                            body.above(layout::nest(2, rendered))
                        } else {
                            body.above(rendered)
                        };
                    }
                    body
                } else {
                    self.blocks(blocks)?
                };
                self.textile_definition = prior_definition;
                if self.format == Format::Muse {
                    self.list.pop();
                }
                let indent = match self.format {
                    Format::Muse => muse_indent,
                    Format::Haddock | Format::Vimdoc => 4,
                    _ => 0,
                };
                self.charge_generated(indent)?;
                row = match self.format {
                    Format::Textile => {
                        let body = if matches!(
                            blocks.last(),
                            Some(Block::BlockQuote(_) | Block::CodeBlock(..))
                        ) {
                            body + layout::blankline()
                        } else if matches!(
                            blocks.last(),
                            Some(Block::OrderedList(..) | Block::BulletList(_))
                        ) {
                            body + layout::cr()
                        } else {
                            body
                        };
                        row.above(literal("<dd>") + body + literal("</dd>"))
                    }
                    Format::Muse if index == 0 => row + layout::nest(muse_indent, body),
                    Format::Muse => row.above(layout::hang(
                        muse_indent,
                        literal(weavon_data::concat2(
                            &(" ".repeat(muse_indent.saturating_sub(3))),
                            ":: ",
                        )),
                        body,
                    )),
                    Format::T2t => row.above(body),
                    _ if loose && index > 0 => row.above_blank(layout::nest(4, body)),
                    _ => row.above(layout::nest(4, body)),
                };
            }
            out = if loose {
                out.above_blank(row)
            } else {
                out.above(row)
            };
        }
        Ok(if self.format == Format::Textile {
            literal("<dl>").above(out).above(literal("</dl>"))
        } else {
            out
        })
    }

    pub(super) fn html_list(&mut self, block: &Block) -> Result<Doc> {
        let mut block = block.clone();
        weavon_ast::walk::walk_inlines_mut(&mut block, |inline| {
            if let Inline::Str(text) = inline {
                *text = weavon_core::shared::text_owned(text.replace('’', "'"));
            }
        });
        weavon_ast::walk::walk_blocks_mut(&mut block, |block| {
            if let Block::CodeBlock(b) = block
                && textile_native_code(&b.1)
            {
                let (attr, code) = &**b;
                let raw = self.code_block(attr, code).render(None);
                *block = Block::raw_block(
                    weavon_ast::Format::new("html"),
                    weavon_core::shared::text_owned(weavon_data::concat2(&raw, "\n\n")),
                );
            }
        });
        let doc = self.html(&block)?;
        let source = self.render_unwrapped(&doc)?;
        let out = source
            .lines()
            .map(|line| {
                let line = line.trim_start();
                if !line.starts_with("<ol ") {
                    return line.to_owned();
                }
                line.replace("type=\"1\"", "style=\"list-style-type: decimal;\"")
                    .replace("type=\"i\"", "style=\"list-style-type: lower-roman;\"")
                    .replace("type=\"I\"", "style=\"list-style-type: upper-roman;\"")
                    .replace("type=\"a\"", "style=\"list-style-type: lower-alpha;\"")
                    .replace("type=\"A\"", "style=\"list-style-type: upper-alpha;\"")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let out = out
            .replace("</ol></li>", "</ol>\n</li>")
            .replace("</ul></li>", "</ul>\n</li>");
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes a blank line after a nested list when another
        // block of the same item follows it.
        let lines: Vec<&str> = out.split('\n').collect();
        let mut spaced = String::with_capacity(out.len());
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                spaced.push('\n');
            }
            spaced.push_str(line);
            if matches!(*line, "</ul>" | "</ol>")
                && lines
                    .get(index + 1)
                    .is_some_and(|next| !next.is_empty() && *next != "</li>")
            {
                spaced.push('\n');
            }
        }
        Ok(literal(spaced))
    }
}

fn list_marker(attr: weavon_ast::ListAttributes, value: i64, format: Format) -> String {
    use weavon_ast::{ListNumberDelim as Delim, ListNumberStyle as Style};
    let label = match (format, attr.style) {
        (Format::Muse | Format::Vimdoc, Style::LowerAlpha | Style::UpperAlpha)
            if (1..=26).contains(&value) =>
        {
            let first = if attr.style == Style::LowerAlpha {
                b'a'
            } else {
                b'A'
            };
            char::from(first + value as u8 - 1).to_string()
        }
        (Format::Muse | Format::Vimdoc, Style::LowerRoman | Style::UpperRoman)
            if (1..=3999).contains(&value) =>
        {
            let mut value = value;
            let mut roman = String::new();
            for (number, letters) in [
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
                while value >= number {
                    roman.push_str(letters);
                    value -= number;
                }
            }
            if attr.style == Style::LowerRoman {
                roman.to_ascii_lowercase()
            } else {
                roman
            }
        }
        _ => value.to_string(),
    };
    match (format, attr.delim) {
        (Format::Muse, _) => weavon_data::concat2(&label, "."),
        (_, Delim::TwoParens) => weavon_data::concat3("(", &label, ")"),
        (_, Delim::OneParen) => weavon_data::concat2(&label, ")"),
        _ => weavon_data::concat2(&label, "."),
    }
}

/// Returns true when <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes the list as HTML and not as Textile
/// list markup. Each item of a Textile list is empty, one paragraph, one
/// list, or one paragraph and one list, and each nested list at any depth
/// must be a Textile list too.
pub(super) fn complex_list(items: &[Vec<Block>]) -> bool {
    let mut lists = vec![items];
    while let Some(items) = lists.pop() {
        for item in items {
            let nested = match item.as_slice() {
                [] | [Block::Plain(_) | Block::Para(_)] => continue,
                [list] | [Block::Plain(_) | Block::Para(_), list] => list,
                _ => return true,
            };
            match nested {
                Block::BulletList(nested) => lists.push(nested),
                Block::OrderedList(b) if !textile_list_style(b.0) => return true,
                Block::OrderedList(b) => lists.push(&b.1),
                _ => return true,
            }
        }
    }
    false
}

/// Returns true when Textile list markup can show the numbers of the
/// ordered list: decimal numbers. A start number above 1 follows the
/// markers of the first item, for example `##2`.
pub(super) fn textile_list_style(attr: weavon_ast::ListAttributes) -> bool {
    use weavon_ast::ListNumberStyle as Style;
    matches!(attr.style, Style::DefaultStyle | Style::Decimal)
}

/// Pandoc writes a Haddock list without blank lines between its items when
/// each item is empty or starts with a `Plain` block or a list.
fn starts_plain(blocks: &[Block]) -> bool {
    matches!(
        blocks.first(),
        None | Some(Block::Plain(_) | Block::BulletList(_) | Block::OrderedList(_))
    )
}

/// Pandoc puts a blank line after a Haddock list item unless the item ends
/// with a `Plain` block, or with a list whose last item ends that way.
fn haddock_ends_plain(blocks: &[Block]) -> bool {
    match blocks.last() {
        Some(Block::Plain(_)) => true,
        Some(Block::BulletList(items)) => items.last().is_some_and(|item| haddock_ends_plain(item)),
        Some(Block::OrderedList(b)) => b.1.last().is_some_and(|item| haddock_ends_plain(item)),
        Some(Block::DefinitionList(items)) => items
            .last()
            .and_then(|(_, definitions)| definitions.last())
            .is_some_and(|blocks| haddock_ends_plain(blocks)),
        _ => false,
    }
}

fn vimdoc_blank_after(block: &Block, blank_before: bool) -> bool {
    let mut levels = vec![std::slice::from_ref(block).iter()];
    while let Some(level) = levels.last_mut() {
        let Some(block) = level.next_back() else {
            levels.pop();
            continue;
        };
        match block {
            Block::Div(b) => levels.push(b.1.iter()),
            Block::Plain(items) if items.is_empty() => {}
            Block::Plain(_) | Block::CodeBlock(..) | Block::LineBlock(_) => return false,
            Block::Figure(b) if matches!(b.1.long.last(), Some(Block::Plain(_))) => return false,
            _ => return true,
        }
    }
    blank_before
}

fn writes_blank_line_when_empty(block: &Block) -> bool {
    let mut pending = vec![block];
    while let Some(block) = pending.pop() {
        match block {
            Block::Para(_)
            | Block::BlockQuote(_)
            | Block::BulletList(_)
            | Block::OrderedList(..)
            | Block::DefinitionList(_)
            | Block::Table(_) => return true,
            Block::Div(b) => pending.extend(&b.1),
            Block::Figure(b) => pending.extend(&b.2),
            _ => {}
        }
    }
    false
}
