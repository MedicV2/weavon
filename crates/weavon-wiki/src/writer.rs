use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::EditExt as _;

mod doku_lists;
mod inlines;
mod lists;
mod tables;

use std::cell::RefCell;
use weavon_ast::slicing::SliceExt as _;

use crate::CrateResult as Result;
use weavon_ast::{Attr, Block, Inline, Pandoc, Text};
use weavon_core::shared::is_html5_attribute;
use weavon_core::shared::meta_context::meta_to_context;
use weavon_core::shared::stringify;
use weavon_core::{Context, Extension, FormatId, LogMessage, WriterOptions};
use weavon_layout::literal;
use weavon_templates::Val;

use crate::inline::url_start;
use crate::{Wiki, depth_error};
use inlines::{escape_doku, jira_args};
use lists::{WikiList, ends_with_display_math};
use weavon_core::shared::{Quotes, escape_html};

pub(crate) fn write(
    wiki: Wiki,
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
) -> Result<Text> {
    let mut writer = Writer {
        wiki,
        options,
        depth_limit: context.limits.max_nesting_depth,
        output_limit: context.limits.max_input_size.min(64 << 20),
        cells_left: context.limits.max_table_cells,
        notes: Vec::new(),
        media_notes: false,
        in_link: false,
        in_list: false,
        in_doku_cell: false,
        doku_quote_depth: 0,
        doku_list_depth: 0,
        in_figure: false,
        media_trim_start: true,
        media_trim_end: true,
        messages: Vec::new(),
    };
    let mut fields = if options.template.is_some() {
        let limit = writer.depth_limit;
        let writer = RefCell::new(&mut writer);
        Some(meta_to_context(
            &doc.meta,
            &options.variables,
            limit,
            &mut |blocks| (writer.write_ref().blocks(blocks, 0).map(literal)).map_err(Into::into),
            &mut |inlines| {
                (writer.write_ref().inlines(inlines, 0).map(literal)).map_err(Into::into)
            },
        )?)
    } else {
        None
    };
    let (mut body, ending) = writer.block_run(&doc.blocks, 0, JiraAnchor::None, 2)?;
    for message in writer.messages.drain(..) {
        context.report(message);
    }
    if writer.media_notes {
        body = weavon_data::concat2(body.trim_end_matches('\n'), "\n\n<references />");
    }
    if !writer.notes.is_empty() {
        for (index, note) in writer.notes.iter().enumerate() {
            body.push('\n');
            {
                weavon_data::push_wrap_u64(&mut body, "\\[", (index + 1) as u64, "] ");
                body.push_str(note.trim_end_matches('\n'));
                body.push_str("\n\n");
            }
        }
    }
    if let (Some(template), Some(fields)) = (&options.template, fields.as_mut()) {
        fields.insert("body", Val::text(body.trim_end_matches('\n')));
        if options.table_of_contents {
            fields.insert("toc", Val::Bool(true));
        }
        return (context
            .render_template_owned(template, std::mem::take(fields), None)
            .map(Into::into))
        .map_err(Into::into);
    }
    if writer.media_notes || !writer.notes.is_empty() {
        return Ok(body.into());
    }
    let last = doc.blocks.last();
    if ending == BlockEnd::Raw || wiki == Wiki::Doku && matches!(last, Some(Block::Div(..))) {
        body.pop();
    } else if matches!(wiki, Wiki::Doku | Wiki::Jira) && ending == BlockEnd::Line {
        let doku_fig_caption =
            wiki == Wiki::Doku && matches!(last, Some(Block::Figure(b)) if !b.1.long.is_empty());
        let doku_code_list = wiki == Wiki::Doku
            && matches!(
                last,
                Some(Block::BulletList(_) | Block::OrderedList(..) | Block::DefinitionList(_))
            )
            && body.trim_end_matches('\n').ends_with("</code>");
        if doku_fig_caption {
            if body.ends_with("\n\n\n") {
                body.pop();
            }
        } else if doku_code_list {
            body.truncate_at(body.trim_end_matches('\n').len());
            body.push_str("\n\n");
        } else if body.ends_with("\n\n") {
            body.pop();
        }
    } else {
        body.truncate_at(body.trim_end_matches('\n').len());
        if !body.is_empty() && ending != BlockEnd::NoLine {
            body.push('\n');
            if ending == BlockEnd::TwoLines
                || wiki == Wiki::Doku
                    && (matches!(last, Some(Block::Figure(b)) if !b.1.long.is_empty())
                        || matches!(last, Some(Block::BulletList(_) | Block::OrderedList(..) | Block::DefinitionList(_)) if body.ends_with("</code>\n")))
            {
                body.push('\n');
            }
        }
    }
    Ok(body.into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JiraAnchor {
    None,
    Pending,
}

impl JiraAnchor {
    fn take_separator(&mut self, block: &Block) -> &'static str {
        let pending = std::mem::replace(self, Self::None) == Self::Pending;
        if pending
            && !matches!(
                block,
                Block::Plain(_)
                    | Block::Para(_)
                    | Block::LineBlock(_)
                    | Block::RawBlock(..)
                    | Block::Div(..)
            )
        {
            "\n\n"
        } else {
            ""
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockEnd {
    Line,
    NoLine,
    Raw,
    TwoLines,
}

struct Writer<'a> {
    wiki: Wiki,
    options: &'a WriterOptions,
    depth_limit: usize,
    output_limit: u64,
    cells_left: usize,
    notes: Vec<String>,
    media_notes: bool,
    in_link: bool,
    in_list: bool,
    in_doku_cell: bool,
    doku_quote_depth: usize,
    doku_list_depth: usize,
    in_figure: bool,
    media_trim_start: bool,
    media_trim_end: bool,
    messages: Vec<LogMessage>,
}

impl Writer<'_> {
    fn depth(&self, depth: usize) -> Result<()> {
        if depth > self.depth_limit {
            Err(crate::BoxError::from(depth_error()))
        } else {
            Ok(())
        }
    }

    fn output_size(&self, bytes: usize) -> Result<()> {
        if bytes as u64 > self.output_limit {
            return Err(crate::BoxError::from(crate::parse_err(
                "Wiki output size limit exceeded",
            )));
        }
        Ok(())
    }

    pub(super) fn strip_block_suffix<'a>(&self, block: &Block, text: &'a str) -> &'a str {
        match block {
            Block::Plain(_) if self.wiki != Wiki::Jira || self.in_list => {
                text.strip_suffix('\n').unwrap_or(text)
            }
            Block::Para(_) if self.wiki == Wiki::Jira && self.in_list => {
                text.strip_suffix('\n').unwrap_or(text)
            }
            Block::RawBlock(_) if self.wiki == Wiki::Jira => {
                text.strip_suffix("\n\n").unwrap_or(text)
            }
            Block::Plain(_) | Block::Para(_) | Block::LineBlock(_) => text
                .strip_suffix("\n\n")
                .or_else(|| text.strip_suffix('\n'))
                .unwrap_or(text),
            _ => text.trim_end_matches('\n'),
        }
    }

    fn blocks(&mut self, blocks: &[Block], depth: usize) -> Result<String> {
        self.block_run(blocks, depth, JiraAnchor::None, 2)
            .map(|(text, _)| text)
    }

    /// Renders `blocks` one after the other. `start` is the number of
    /// newlines that MediaWiki output counts before the first block: 2 at
    /// the start of a document, 1 in a `<div>`.
    fn block_run(
        &mut self,
        blocks: &[Block],
        depth: usize,
        mut anchor: JiraAnchor,
        start: usize,
    ) -> Result<(String, BlockEnd)> {
        self.depth(depth)?;
        let mut out = String::new();
        let mut ending = BlockEnd::Line;
        let mut skipped_raw = false;
        let mut previous = None;
        for block in blocks {
            let (mut text, block_end) = if self.wiki == Wiki::Jira
                && let Block::Div(b) = block
            {
                let (attr, children) = &**b;
                self.jira_div(attr, children, depth + 1, anchor)?
            } else {
                (self.block(block, depth)?, self.block_end(block))
            };
            if self.wiki == Wiki::Media {
                media_join(&mut out, &mut previous, block, &mut text, start);
            }
            if !text.is_empty() {
                out.push_str(anchor.take_separator(block));
                ending = block_end;
            }
            if self.wiki == Wiki::Doku && text.is_empty() && matches!(block, Block::RawBlock(..)) {
                if !skipped_raw {
                    out.push('\n');
                    skipped_raw = true;
                }
                continue;
            }
            skipped_raw = false;
            out.push_str(&text);
        }
        Ok((out, ending))
    }

    fn block_end(&self, block: &Block) -> BlockEnd {
        match (self.wiki, block) {
            (Wiki::Jira, Block::RawBlock(..)) => BlockEnd::Raw,
            (Wiki::Jira, Block::BlockQuote(blocks)) if jira_raw_quote(blocks).is_some() => {
                BlockEnd::Line
            }
            (Wiki::Jira, Block::Header(..) | Block::HorizontalRule)
            | (Wiki::Media, Block::Plain(_))
            | (Wiki::Jira | Wiki::Media, Block::CodeBlock(..) | Block::BlockQuote(_)) => {
                BlockEnd::NoLine
            }
            (Wiki::Media, Block::RawBlock(..)) => BlockEnd::Raw,
            (Wiki::Jira, _) if ends_with_display_math(block) => BlockEnd::TwoLines,
            _ => BlockEnd::Line,
        }
    }

    fn block(&mut self, block: &Block, depth: usize) -> Result<String> {
        let text = self.render_block(block, depth)?;
        // Pandoc writes quote marks before these blocks only.
        if self.doku_quote_depth > 0
            && matches!(
                block,
                Block::Para(_) | Block::LineBlock(_) | Block::CodeBlock(_)
            )
        {
            return Ok(weavon_data::concat2(&self.doku_quote_mark(), &text));
        }
        Ok(text)
    }

    fn render_block(&mut self, block: &Block, depth: usize) -> Result<String> {
        Ok(match block {
            Block::Plain(items) | Block::Para(items) => {
                let nowiki = self.wiki == Wiki::Media
                    && matches!(block, Block::Para(_))
                    && media_starts_with_markup(items);
                let trim_start = if nowiki { false } else { self.media_trim_start };
                let mut body =
                    self.inlines_with_edges(items, depth, trim_start, self.media_trim_end)?;
                if nowiki {
                    body.insert_str(0, "<nowiki></nowiki>");
                }
                if !body.is_empty() || self.wiki == Wiki::Doku && matches!(block, Block::Para(_)) {
                    let end = if matches!(block, Block::Plain(_)) && self.wiki != Wiki::Jira
                        || self.in_list && self.wiki == Wiki::Jira
                    {
                        "\n"
                    } else {
                        "\n\n"
                    };
                    // A MediaWiki `<br />` ends its line already.
                    let end = if self.wiki == Wiki::Media && body.ends_with('\n') {
                        end.at(1..)
                    } else {
                        end
                    };
                    body.push_str(end);
                }
                body
            }
            Block::Header(b) => {
                let (level, attr, items) = &**b;
                let body = self.inlines_with_edges(items, depth, true, true)?;
                let count = match self.wiki {
                    Wiki::Doku => 7i64.saturating_sub(*level),
                    _ => *level,
                };
                let count = usize::try_from(count.max(0)).unwrap_or(usize::MAX);
                if matches!(self.wiki, Wiki::Media | Wiki::Doku) {
                    self.output_size(count.saturating_mul(2))?;
                }
                match self.wiki {
                    Wiki::Media => {
                        let marks = "=".repeat(count);
                        let implicit = stringify(items).replace(' ', "_");
                        let id = if attr.id == implicit || attr.id.is_empty() {
                            String::new()
                        } else {
                            weavon_data::concat3(
                                "<span id=\"",
                                &(escape_html(&attr.id, Quotes::Double)),
                                "\"></span>\n",
                            )
                        };
                        if count == 0 {
                            return Ok(weavon_data::concat3(&id, &body, "\n\n"));
                        }
                        let close_space = if body.is_empty() || body.ends_with('\n') {
                            ""
                        } else {
                            " "
                        };
                        weavon_data::concat_slices(&[
                            &id,
                            &marks,
                            " ",
                            &body,
                            close_space,
                            &marks,
                            "\n\n",
                        ])
                    }
                    Wiki::Doku => {
                        let marks = "=".repeat(count);
                        weavon_data::concat_slices(&[
                            &marks,
                            " ",
                            &escape_doku(&stringify(items)),
                            " ",
                            &marks,
                            "\n\n",
                        ])
                    }
                    Wiki::Jira => weavon_data::concat_slices(&[
                        "h",
                        &weavon_data::i64_str(*level),
                        ". {anchor:",
                        &attr.id,
                        "}",
                        &body,
                        "\n",
                    ]),
                    Wiki::Creole => String::new(),
                }
            }
            Block::HorizontalRule => match self.wiki {
                Wiki::Media => "-----\n\n".into(),
                Wiki::Jira => "----\n".into(),
                Wiki::Doku => "\n----\n\n".into(),
                Wiki::Creole => "----\n\n".into(),
            },
            Block::CodeBlock(b) => {
                let (attr, code) = &**b;
                self.code(attr, code)
            }
            Block::RawBlock(b) if self.wiki == Wiki::Jira && b.0 == FormatId::Jira => {
                let (_, text) = &**b;
                weavon_data::concat2(text, "\n\n")
            }
            Block::RawBlock(b)
                if self.wiki == Wiki::Media
                    && matches!(
                        FormatId::from_name(b.0.as_str()),
                        Some(FormatId::Mediawiki | FormatId::Html)
                    ) =>
            {
                let (_, text) = &**b;
                if text.is_empty() {
                    String::new()
                } else {
                    weavon_data::concat2(text.strip_suffix('\n').unwrap_or(text), "\n")
                }
            }
            Block::RawBlock(b) if b.0.0 == self.wiki.name() => {
                let (_, text) = &**b;
                weavon_data::concat2(text, "\n")
            }
            Block::RawBlock(b)
                if self.wiki == Wiki::Doku
                    && b.0.0 == FormatId::Html
                    && self.options.extensions.contains(Extension::RawHtml) =>
            {
                let (_, text) = &**b;
                weavon_data::concat3("<HTML>", text, "</HTML>\n\n")
            }
            Block::RawBlock(_) => String::new(),
            Block::BulletList(items) => self.list_block(
                WikiList {
                    ordered: None,
                    items,
                },
                depth + 1,
            )?,
            Block::OrderedList(b) => {
                let (attr, items) = &**b;
                self.list_block(
                    WikiList {
                        ordered: Some(attr),
                        items,
                    },
                    depth + 1,
                )?
            }
            Block::DefinitionList(terms) => self.definitions(terms, depth + 1)?,
            Block::Table(table) => self.table(table, depth + 1)?,
            Block::BlockQuote(blocks) => self.quote(blocks, depth + 1)?,
            Block::Figure(b) => {
                let (attr, caption, blocks) = &**b;
                let previous = std::mem::replace(&mut self.in_figure, true);
                let result = self.figure(attr, &caption.long, blocks, depth + 1);
                self.in_figure = previous;
                result?
            }
            Block::Div(b) if self.wiki == Wiki::Jira => {
                let (attr, blocks) = &**b;
                self.jira_div(attr, blocks, depth + 1, JiraAnchor::None)?.0
            }
            Block::Div(b) => {
                let (attr, blocks) = &**b;
                let (content, _) = self.block_run(blocks, depth + 1, JiraAnchor::None, 1)?;
                match self.wiki {
                    Wiki::Media => weavon_data::concat5(
                        "<div",
                        &html_attr(attr),
                        ">\n",
                        &(if content.is_empty() {
                            content
                        } else {
                            ensure_newline(content)
                        }),
                        "</div>\n\n",
                    ),
                    Wiki::Doku if content.is_empty() => "\n\n".into(),
                    Wiki::Doku => content + "\n",
                    _ => content,
                }
            }
            Block::LineBlock(lines) => {
                let mut rendered = Vec::with_capacity(lines.len());
                for (index, line) in lines.iter().enumerate() {
                    let trim_end = index + 1 == lines.len();
                    rendered.push(self.inlines_with_edges(line, depth + 1, true, trim_end)?);
                }
                weavon_data::concat2(&(rendered.join(self.line_break())), "\n\n")
            }
        })
    }

    fn jira_div(
        &mut self,
        attr: &Attr,
        blocks: &[Block],
        depth: usize,
        anchor: JiraAnchor,
    ) -> Result<(String, BlockEnd)> {
        let panel = attr.has_class("panel") || !attr.attributes.is_empty();
        let has_anchor = !attr.id.is_empty();
        let inner_anchor = if has_anchor || anchor == JiraAnchor::Pending && !panel {
            JiraAnchor::Pending
        } else {
            JiraAnchor::None
        };
        let (content, ending) = self.block_run(blocks, depth, inner_anchor, 2)?;
        let content = if has_anchor {
            let content = if content.is_empty() { "\n\n" } else { &content };
            weavon_data::concat4("{anchor:", &attr.id, "}", content)
        } else {
            content
        };
        if panel {
            let separator = if anchor == JiraAnchor::Pending {
                "\n\n"
            } else {
                ""
            };
            let content = content.strip_suffix('\n').unwrap_or(&content);
            Ok((
                weavon_data::concat_slices(&[
                    separator,
                    "{panel",
                    &jira_args(attr),
                    "}\n",
                    content,
                    "{panel}\n",
                ]),
                BlockEnd::NoLine,
            ))
        } else {
            Ok((content, ending))
        }
    }

    fn code(&self, attr: &Attr, code: &str) -> String {
        let lang = attr
            .classes
            .iter()
            .find(|name| *name != "numberLines" && *name != "numberSource");
        match self.wiki {
            Wiki::Media => {
                if let Some(lang) = lang.filter(|lang| is_highlight_language(lang)) {
                    let line = if attr.has_class("numberLines") || attr.has_class("numberSource") {
                        " line"
                    } else {
                        ""
                    };
                    let start = attr.get("startFrom").map_or_else(String::new, |start| {
                        weavon_data::concat3(
                            " start=\"",
                            &(escape_html(start, Quotes::Double)),
                            "\"",
                        )
                    });
                    weavon_data::concat_slices(&[
                        "<syntaxhighlight lang=\"",
                        &escape_html(lang, Quotes::Double),
                        "\"",
                        line,
                        &start,
                        ">",
                        code,
                        "</syntaxhighlight>\n",
                    ])
                } else {
                    let class = if attr.classes.is_empty() {
                        String::new()
                    } else {
                        weavon_data::concat3(
                            " class=\"",
                            &(escape_html(&attr.classes.join(" "), Quotes::Double)),
                            "\"",
                        )
                    };
                    weavon_data::concat5(
                        "<pre",
                        &class,
                        ">",
                        &(escape_html(code, Quotes::Double)),
                        "</pre>\n",
                    )
                }
            }
            Wiki::Doku => {
                let lang = lang.map_or_else(String::new, |lang| weavon_data::concat2(" ", lang));
                weavon_data::concat5(
                    "<code",
                    &lang,
                    ">\n",
                    &(ensure_newline(code.into())),
                    "</code>\n\n",
                )
            }
            Wiki::Jira => {
                let anchor = if attr.id.is_empty() {
                    String::new()
                } else {
                    weavon_data::concat3("{anchor:", &attr.id, "}\n\n")
                };
                if let Some(lang) = lang {
                    weavon_data::concat_slices(&[
                        &anchor,
                        "{code:",
                        lang,
                        "}\n",
                        code,
                        "\n{code}\n",
                    ])
                } else {
                    weavon_data::concat4(&anchor, "{noformat}\n", code, "{noformat}\n")
                }
            }
            Wiki::Creole => String::new(),
        }
    }

    /// Pandoc writes a table cell and a note without the quote marks and the
    /// list indent around them.
    fn take_doku_state(&mut self) -> (usize, usize) {
        (
            std::mem::take(&mut self.doku_quote_depth),
            std::mem::take(&mut self.doku_list_depth),
        )
    }

    fn doku_quote_mark(&self) -> String {
        if self.doku_quote_depth == 0 {
            String::new()
        } else {
            weavon_data::concat2(&">".repeat(self.doku_quote_depth), " ")
        }
    }

    fn quote(&mut self, blocks: &[Block], depth: usize) -> Result<String> {
        self.depth(depth)?;
        if self.wiki == Wiki::Jira
            && let Some(text) = jira_raw_quote(blocks)
        {
            return Ok(weavon_data::concat3("bq. ", text, "\n"));
        }
        if self.wiki == Wiki::Doku {
            self.doku_quote_depth += 1;
            let content = self.blocks(blocks, depth);
            self.doku_quote_depth -= 1;
            return content;
        }
        let content = if self.wiki == Wiki::Media {
            let mut out = String::new();
            let mut previous = None;
            for (index, block) in blocks.iter().enumerate() {
                let prev = self.media_trim_start;
                if index == 0 {
                    self.media_trim_start = false;
                }
                let part = self.block(block, depth);
                self.media_trim_start = prev;
                let mut part = part?;
                media_join(&mut out, &mut previous, block, &mut part, 0);
                out.push_str(&part);
            }
            out
        } else {
            self.blocks(blocks, depth)?
        };
        let body = if self.wiki == Wiki::Jira {
            if let Some(last) = blocks.last() {
                self.strip_block_suffix(last, &content)
            } else {
                content.trim_end_matches('\n')
            }
        } else {
            content.trim_end_matches('\n')
        };
        Ok(match self.wiki {
            Wiki::Media => weavon_data::concat3("<blockquote>", body, "\n</blockquote>\n"),
            Wiki::Jira
                if matches!(blocks, [Block::Para(_) | Block::Plain(_)]) && !body.contains('\n') =>
            {
                weavon_data::concat3("bq. ", body, "\n")
            }
            Wiki::Jira
                if matches!(
                    blocks.last(),
                    Some(Block::CodeBlock(..) | Block::BlockQuote(_))
                ) =>
            {
                weavon_data::concat3("{quote}\n", body, "{quote}\n")
            }
            Wiki::Jira => weavon_data::concat3("{quote}\n", body, "\n{quote}\n"),
            Wiki::Doku | Wiki::Creole => content,
        })
    }

    fn figure(
        &mut self,
        attr: &Attr,
        caption: &[Block],
        blocks: &[Block],
        depth: usize,
    ) -> Result<String> {
        self.depth(depth)?;
        match self.wiki {
            Wiki::Media => {
                if let [Block::Plain(items) | Block::Para(items)] = blocks
                    && let [Inline::Image(b)] = items.as_slice()
                {
                    let (image_attr, alt, target) = &**b;
                    let mut figure_attr = attr.clone();
                    figure_attr
                        .classes
                        .insert(0, weavon_core::shared::text_from("figure"));
                    if url_start(&target.url)
                        && caption.is_empty()
                        && alt.is_empty()
                        && attr.is_empty()
                    {
                        return Ok(weavon_data::concat2(
                            &(self.image(image_attr, alt, target, false, depth)?),
                            "\n\n",
                        ));
                    }
                    let thumb = matches!(blocks, [Block::Para(_)]);
                    let image = self.image(image_attr, alt, target, thumb, depth)?;
                    Ok(weavon_data::concat5(
                        "<div",
                        &html_attr(&figure_attr),
                        ">\n",
                        &image,
                        "\n</div>\n\n",
                    ))
                } else {
                    let mut attr = attr.clone();
                    attr.classes
                        .insert(0, weavon_core::shared::text_from("figure"));
                    Ok(weavon_data::concat5(
                        "<div",
                        &html_attr(&attr),
                        ">\n",
                        &(self.blocks(blocks, depth)?),
                        "</div>\n\n",
                    ))
                }
            }
            Wiki::Doku => {
                let mut body = self.blocks(blocks, depth)?;
                if caption.is_empty() {
                    body.push('\n');
                } else {
                    body.push_str(&self.blocks(caption, depth)?);
                    body.push_str("\n\n");
                }
                Ok(body)
            }
            Wiki::Jira if attr.get("title").is_some() => {
                let body = self.blocks(blocks, depth)?;
                let title = attr.get("title").unwrap_or_default();
                Ok(weavon_data::concat_slices(&[
                    "{panel:title=",
                    title,
                    "}\n{anchor:",
                    &attr.id,
                    "}\n",
                    &body,
                    "{panel}\n",
                ]))
            }
            _ => self.blocks(blocks, depth),
        }
    }
}

/// Checks the language names that the Wiki writers support.
pub(crate) fn is_highlight_language(name: &str) -> bool {
    weavon_data::cold::get(weavon_data::cold::WIKI_HIGHLIGHT_LANGUAGES)
        .lines()
        .any(|line| line == name)
}

fn media_starts_with_markup(items: &[Inline]) -> bool {
    let first = items
        .iter()
        .find(|item| !matches!(item, Inline::Space | Inline::SoftBreak));
    matches!(first, Some(Inline::Str(text)) if text.starts_with(['*', '#', ':', ';']))
}

/// Joins the MediaWiki `text` of `block` to `out` as Pandoc's layout joins
/// it. An empty paragraph, an empty list or a rule asks for a blank line,
/// which takes in one final newline of a raw block before it. A raw block
/// after a blank line drops its leading newlines. `start` is the number of
/// newlines that count before the first block.
fn media_join<'a>(
    out: &mut String,
    previous: &mut Option<&'a Block>,
    block: &'a Block,
    text: &mut String,
    start: usize,
) {
    let blank = matches!(block, Block::HorizontalRule)
        || text.is_empty()
            && matches!(
                block,
                Block::Para(_) | Block::BulletList(_) | Block::OrderedList(_)
            );
    if blank {
        if matches!(previous, Some(Block::RawBlock(..))) && out.ends_with('\n') {
            out.pop();
        }
        let gap = media_blank_gap(out, start);
        out.extend(std::iter::repeat_n('\n', gap));
    } else if matches!(block, Block::RawBlock(..))
        && previous.is_some_and(|block| !matches!(block, Block::RawBlock(..) | Block::Plain(_)))
        && media_blank_gap(out, start) == 0
    {
        *text = text.trim_start_matches('\n').into();
    }
    if blank || !text.is_empty() {
        *previous = Some(block);
    }
}

/// Returns the number of newlines that MediaWiki output needs to end with a
/// blank line, when `start` newlines count before `out`.
fn media_blank_gap(out: &str, start: usize) -> usize {
    let newlines = out.len() - out.trim_end_matches('\n').len();
    let newlines = if newlines == out.len() {
        newlines + start
    } else {
        newlines
    };
    2usize.saturating_sub(newlines)
}

/// Returns the text of a Jira quote that holds only a raw `jira` block. Pandoc
/// writes such a quote as `bq. ` and the text.
fn jira_raw_quote(blocks: &[Block]) -> Option<&str> {
    match blocks {
        [Block::RawBlock(b)] if b.0.0 == Wiki::Jira.name() => Some(b.1.as_str()),
        _ => None,
    }
}

fn ensure_newline(mut text: String) -> String {
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

fn html_attr(attr: &Attr) -> String {
    let mut out = String::new();
    if !attr.id.is_empty() {
        weavon_data::push3(
            &mut out,
            " id=\"",
            &escape_html(&attr.id, Quotes::Double),
            "\"",
        );
    }
    if !attr.classes.is_empty() {
        weavon_data::push3(
            &mut out,
            " class=\"",
            &(escape_html(&attr.classes.join(" "), Quotes::Double)),
            "\"",
        );
    }
    for (key, value) in &attr.attributes {
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> applies the HTML5 writer rule: other names get a `data-` prefix.
        let prefix = if is_html5_attribute(key) { "" } else { "data-" };
        weavon_data::push_slices(
            &mut out,
            &[
                " ",
                prefix,
                &escape_html(key, Quotes::Double),
                "=\"",
                &escape_html(value, Quotes::Double),
                "\"",
            ],
        );
    }
    out
}
