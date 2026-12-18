use std::fmt::Write as _;

use super::{DELETION_CLASS, INSERTION_CLASS};
use crate::{Alignment, Attr, Block, Inline, Pandoc, QuoteType, Row, Table};

/// Writes a diff document as plain text with CriticMarkup marks.
///
/// An insertion is `{++text++}`, a deletion is `{--text--}`, and a deletion
/// directly before an insertion is `{~~old~>new~~}`. The text form of the
/// blocks is simple: `#` before a heading, `- ` or `1. ` before a list item,
/// `> ` before a quoted line, code in a fence and a pipe table (`| a | b |`
/// rows, with the separator row after the header).
/// Use the result to inspect or test a diff. It is not the output of a
/// Markdown writer.
pub fn render_criticmarkup_diff(diff: &Pandoc) -> String {
    blocks_text(&diff.blocks)
}

fn change_class(attr: &Attr) -> Option<bool> {
    if attr.has_class(INSERTION_CLASS) {
        Some(true)
    } else if attr.has_class(DELETION_CLASS) {
        Some(false)
    } else {
        None
    }
}

fn blocks_text(blocks: &[Block]) -> String {
    let parts: Vec<String> = blocks.iter().map(block_text).collect();
    parts.join("\n\n")
}

fn prefix_lines(text: &str, first: &str, rest: &str) -> String {
    let mut out = String::new();
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let prefix = if index == 0 { first } else { rest };
        if line.is_empty() {
            out.push_str(prefix.trim_end());
        } else {
            out.push_str(prefix);
            out.push_str(line);
        }
    }
    out
}

fn block_text(block: &Block) -> String {
    match block {
        Block::Plain(inlines) | Block::Para(inlines) => inlines_text(inlines),
        Block::Header(b) => {
            let (level, _, inlines) = &**b;
            let marks = "#".repeat(usize::try_from(*level).unwrap_or(1).max(1));
            format!("{marks} {}", inlines_text(inlines))
        }
        Block::LineBlock(lines) => {
            let lines: Vec<String> = lines.iter().map(|line| inlines_text(line)).collect();
            lines.join("\n")
        }
        Block::CodeBlock(b) => crate::join_text!("```\n", b.1, "\n```"),
        Block::RawBlock(b) => b.1.to_string(),
        Block::BlockQuote(blocks) => prefix_lines(&blocks_text(blocks), "> ", "> "),
        Block::BulletList(items) => {
            let items: Vec<String> = items
                .iter()
                .map(|item| prefix_lines(&blocks_text(item), "- ", "  "))
                .collect();
            items.join("\n")
        }
        Block::OrderedList(b) => {
            let (attrs, items) = &**b;
            let items: Vec<String> = items
                .iter()
                .zip(attrs.start..)
                .map(|(item, number)| {
                    let first = crate::join_text!(number, ". ");
                    let rest = " ".repeat(first.len());
                    prefix_lines(&blocks_text(item), &first, &rest)
                })
                .collect();
            items.join("\n")
        }
        Block::DefinitionList(items) => {
            let items: Vec<String> = items
                .iter()
                .map(|(term, definitions)| {
                    let mut text = inlines_text(term);
                    for definition in definitions {
                        text.push('\n');
                        text.push_str(&prefix_lines(&blocks_text(definition), ": ", "  "));
                    }
                    text
                })
                .collect();
            items.join("\n\n")
        }
        Block::HorizontalRule => "---".into(),
        Block::Table(table) => table_text(table),
        Block::Figure(b) => blocks_text(&b.2),
        Block::Div(b) => {
            let (attr, blocks) = &**b;
            match change_class(attr) {
                Some(added) => {
                    let parts: Vec<String> = blocks
                        .iter()
                        .map(|block| wrap(&block_text(block), added))
                        .collect();
                    parts.join("\n\n")
                }
                None => blocks_text(blocks),
            }
        }
    }
}

fn wrap(text: &str, added: bool) -> String {
    if added {
        format!("{{++{text}++}}")
    } else {
        format!("{{--{text}--}}")
    }
}

fn table_text(table: &Table) -> String {
    let body_rows = table
        .bodies
        .iter()
        .flat_map(|body| body.head.iter().chain(&body.body))
        .chain(&table.foot.rows);
    let row_text = |row: &Row| {
        let cells: Vec<String> = row
            .cells
            .iter()
            .map(|cell| {
                blocks_text(&cell.content)
                    .replace("\n\n", " ")
                    .replace('\n', " ")
            })
            .collect();
        crate::join_text!("| ", cells.join(" | "), " |")
    };
    let columns = table
        .col_specs
        .len()
        .max(
            table
                .head
                .rows
                .iter()
                .chain(body_rows.clone())
                .map(|row| row.cells.len())
                .max()
                .unwrap_or(0),
        )
        .max(1);
    let mut lines: Vec<String> = table.head.rows.iter().map(row_text).collect();
    // A pipe table needs a header row and a separator row. A table without
    // a header gets an empty header row.
    if lines.is_empty() {
        lines.push(crate::join_text!("|", "   |".repeat(columns)));
    }
    let separator: String = (0..columns)
        .map(
            |index| match table.col_specs.get(index).map(|spec| &spec.align) {
                Some(Alignment::AlignLeft) => ":---|",
                Some(Alignment::AlignRight) => "---:|",
                Some(Alignment::AlignCenter) => ":---:|",
                _ => "---|",
            },
        )
        .collect();
    lines.push(crate::join_text!("|", separator));
    lines.extend(body_rows.map(row_text));
    if !table.caption.long.is_empty() {
        lines.push(String::new());
        lines.push(crate::join_text!(
            ": ",
            blocks_text(&table.caption.long).replace('\n', " ")
        ));
    }
    lines.join("\n")
}

fn inlines_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    let mut index = 0;
    while index < inlines.len() {
        let inline = &inlines[index];
        index += 1;
        if let Inline::Span(b) = inline
            && change_class(&b.0) == Some(false)
            && let Some(Inline::Span(next_b)) = inlines.get(index)
            && change_class(&next_b.0) == Some(true)
        {
            index += 1;
            let _ = write!(
                out,
                "{{~~{}~>{}~~}}",
                inlines_text(&b.1),
                inlines_text(&next_b.1)
            );
            continue;
        }
        out.push_str(&inline_text(inline));
    }
    out
}

fn inline_text(inline: &Inline) -> String {
    match inline {
        Inline::Str(text) => text.to_string(),
        Inline::Space | Inline::SoftBreak => " ".into(),
        Inline::LineBreak => "\n".into(),
        Inline::Code(b) => crate::join_text!("`", b.1, "`"),
        Inline::Math(_, text) => crate::join_text!("$", text, "$"),
        Inline::RawInline(b) => b.1.to_string(),
        Inline::Emph(content) => crate::join_text!("_", inlines_text(content), "_"),
        Inline::Strong(content) => crate::join_text!("**", inlines_text(content), "**"),
        Inline::Strikeout(content) => crate::join_text!("~~", inlines_text(content), "~~"),
        Inline::Superscript(content) => crate::join_text!("^", inlines_text(content), "^"),
        Inline::Subscript(content) => crate::join_text!("~", inlines_text(content), "~"),
        Inline::Underline(content) | Inline::SmallCaps(content) => inlines_text(content),
        Inline::Cite(b) => inlines_text(&b.1),
        Inline::Quoted(QuoteType::DoubleQuote, content) => {
            crate::join_text!("\"", inlines_text(content), "\"")
        }
        Inline::Quoted(QuoteType::SingleQuote, content) => {
            crate::join_text!("'", inlines_text(content), "'")
        }
        Inline::Link(b) => crate::join_text!("[", inlines_text(&b.1), "](", b.2.url, ")"),
        Inline::Image(b) => crate::join_text!("![", inlines_text(&b.1), "](", b.2.url, ")"),
        Inline::Note(blocks) => crate::join_text!("^[", blocks_text(blocks), "]"),
        Inline::Span(b) => match change_class(&b.0) {
            Some(added) => wrap(&inlines_text(&b.1), added),
            None => inlines_text(&b.1),
        },
    }
}
