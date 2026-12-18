use weavon_ast::slicing::EditExt as _;

mod attributes;
mod captions;
mod tables;

use std::borrow::Cow;

use weavon_ast::{
    Attr, Block, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, MathType, Pandoc,
    QuoteType, Target,
};
use weavon_core::{
    Context, FormatId, Result, WrapOption, WriterOptions,
    shared::{meta_context::meta_to_context, stringify},
};
use weavon_layout::{self as layout, Doc, Parts, Stream};
use weavon_templates::Val;

use crate::{depth_error, identifier, size_error};
use attributes::{attributes, block_attr, link_attributes};

pub(crate) fn write(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
) -> Result<String> {
    let limit = context.limits.max_nesting_depth;
    if captions::any_to_flatten(&doc.blocks, limit) {
        let mut doc = doc.clone();
        captions::flatten(&mut doc.blocks, limit);
        return write_doc(&doc, options, context);
    }
    write_doc(doc, options, context)
}

fn write_doc(doc: &Pandoc, options: &WriterOptions, context: &mut Context) -> Result<String> {
    let width = if options.wrap_text == WrapOption::WrapAuto {
        usize::try_from(options.columns)
            .ok()
            .filter(|&width| width > 0)
    } else {
        None
    };
    let mut render = Render::new(options, context);
    let mut body = Stream::limited(width, render.budget);
    render.blocks_into(&doc.blocks, 0, &mut body)?;
    let mut notes = Vec::new();
    let mut index = 0;
    while let Some(&(blocks, depth)) = render.notes.get(index) {
        index += 1;
        let label = weavon_data::wrap_u64("[^", (index) as u64, "]: ");
        let saved = render.allow_section_div;
        render.allow_section_div = false;
        let note_doc = render.blocks(blocks, depth)?;
        render.allow_section_div = saved;
        notes.push(layout::hang(4, layout::literal(label), note_doc));
    }
    let references = layout::vcat(std::mem::take(&mut render.references));
    if !references.is_empty() {
        body.push_below(references + layout::blankline());
    }
    body.push_below(layout::vsep(notes));
    let text = body.finish_limited().ok_or_else(size_error)?;
    if let Some(template) = &options.template {
        let mut fields = meta_to_context(
            &doc.meta,
            &options.variables,
            context.limits.max_nesting_depth,
            &mut |blocks| {
                Ok(layout::chomp(
                    Render::new(options, context).blocks(blocks, 0)?,
                ))
            },
            &mut |inlines| Render::new(options, context).inlines(inlines, 0),
        )?;
        if fields.get("body").is_none() {
            fields.insert("body", Val::Simple(layout::literal(text)));
        }
        let budget = render.budget;
        return context
            .render_template_limited(template, &fields, None, budget, budget)?
            .ok_or_else(size_error);
    }
    let mut text = text;
    // A trailing hard line break already ends its line.
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if text.len() > render.budget {
        return Err(size_error());
    }
    Ok(text)
}

struct Render<'a> {
    options: &'a WriterOptions,
    limit: usize,
    table_cells: usize,
    budget: usize,
    notes: Vec<(&'a [Block], usize)>,
    references: Vec<Doc>,
    fence: usize,
    /// The marker for the next bullet list: `-` after any block but a
    /// bullet list, which switches it between `-` and `+`.
    bullet: char,
    /// Whether a div starting with a heading can unwrap as a Djot section
    /// (true at document top level and inside divs, false inside quotes, lists,
    /// figures, and notes).
    allow_section_div: bool,
    /// Whether the current block is at the trailing edge of an enclosing tight
    /// list item, where trailing blank lines and an empty marker space are
    /// chomped.
    in_tight_tail: bool,
    /// How many of each brace-able delimiter are open around the current
    /// inline, indexed by [`delimiter_slot`].
    open: [usize; 6],
    /// Whether the current inlines are in a heading, which is not wrapped,
    /// so a lone space at the end of a line is dropped there.
    in_heading: bool,
}

const fn other_bullet(bullet: char) -> char {
    if bullet == '-' { '+' } else { '-' }
}

/// The hard break that ends each line of a line block but the last.
static HARD_BREAK: Inline = Inline::LineBreak;

/// Tells whether `node` writes nothing but space at the end of a line.
fn is_blank(node: &Inline) -> bool {
    match node {
        Inline::Space => true,
        Inline::Str(text) => text.is_empty(),
        _ => false,
    }
}

impl<'a> Render<'a> {
    fn new(options: &'a WriterOptions, context: &Context) -> Self {
        Self {
            options,
            limit: context.limits.max_nesting_depth,
            table_cells: context.limits.max_table_cells,
            budget: usize::try_from(
                context
                    .limits
                    .max_input_size
                    .min(context.limits.max_archive_size),
            )
            .unwrap_or(usize::MAX),
            notes: Vec::new(),
            references: Vec::new(),
            fence: 2,
            bullet: '-',
            allow_section_div: true,
            in_tight_tail: false,
            open: [0; 6],
            in_heading: false,
        }
    }

    fn depth(&self, depth: usize) -> Result<()> {
        if depth > self.limit {
            Err(depth_error())
        } else {
            Ok(())
        }
    }

    fn blocks(&mut self, blocks: &'a [Block], depth: usize) -> Result<Doc> {
        let mut out = Doc::default();
        self.blocks_into(blocks, depth, &mut out)?;
        Ok(out)
    }

    fn blocks_into(
        &mut self,
        blocks: &'a [Block],
        depth: usize,
        out: &mut impl Parts,
    ) -> Result<()> {
        self.depth(depth)?;
        let saved_tail = self.in_tight_tail;
        let last = blocks.len().saturating_sub(1);
        for (index, block) in blocks.iter().enumerate() {
            self.in_tight_tail = saved_tail && index == last;
            out.push_below(self.block(block, depth)?);
        }
        self.in_tight_tail = saved_tail;
        Ok(())
    }

    fn block(&mut self, block: &'a Block, depth: usize) -> Result<Doc> {
        let doc = self.block_doc(block, depth)?;
        match block {
            Block::BulletList(_) => self.bullet = other_bullet(self.bullet),
            // `table` sets the marker that follows it, and a wrapper div
            // keeps the marker that its only child leaves.
            Block::Table(_) => {}
            Block::Div(b) if b.0.get("wrapper") == Some("1") && b.1.len() == 1 => {}
            _ => self.bullet = '-',
        }
        Ok(doc)
    }

    fn block_doc(&mut self, block: &'a Block, depth: usize) -> Result<Doc> {
        self.depth(depth)?;
        let next = depth + 1;
        Ok(match block {
            Block::Plain(nodes) | Block::Para(nodes) => {
                self.inlines(nodes, next)? + layout::blankline()
            }
            Block::LineBlock(lines) => {
                let mut out = Vec::with_capacity(lines.len());
                for (index, line) in lines.iter().enumerate() {
                    out.push(if index + 1 < lines.len() {
                        let end = line
                            .iter()
                            .rposition(|node| !is_blank(node))
                            .map_or(0, |last| last + 1);
                        let line = line.get(..end).unwrap_or_default();
                        self.inlines_then(line, next, Some(&HARD_BREAK))? + layout::literal("\\")
                    } else {
                        self.inlines(line, next)?
                    });
                }
                layout::vcat(out) + layout::blankline()
            }
            Block::CodeBlock(b) => {
                let (attr, content) = &**b;
                block_attr(attr).above(code_block(content, "")) + layout::blankline()
            }
            Block::RawBlock(b) => {
                let (format, content) = &**b;
                let raw = if is_raw_djot(format) {
                    layout::literal(content.as_str())
                } else {
                    code_block(content, &weavon_data::concat2("=", &format.0))
                };
                raw + layout::blankline()
            }
            Block::Header(b) => {
                let (level, attr, nodes) = &**b;
                self.heading(*level, attr, nodes, next)? + layout::blankline()
            }
            Block::HorizontalRule => layout::literal("* * * *") + layout::blankline(),
            Block::BlockQuote(blocks) if blocks.is_empty() => {
                layout::literal(">") + layout::blankline()
            }
            Block::BlockQuote(blocks) => {
                let saved = self.fence;
                let saved_sec = self.allow_section_div;
                let saved_tail = self.in_tight_tail;
                self.fence = 2;
                self.allow_section_div = false;
                self.in_tight_tail = false;
                let inner = self.blocks(blocks, next)?;
                self.fence = saved;
                self.allow_section_div = saved_sec;
                self.in_tight_tail = saved_tail;
                layout::prefixed("> ", inner) + layout::blankline()
            }
            Block::BulletList(items) => self.list(items, None, next)?,
            Block::OrderedList(b) => {
                let (attr, items) = &**b;
                self.list(items, Some(*attr), next)?
            }
            Block::DefinitionList(items) => {
                let saved = self.fence;
                let saved_sec = self.allow_section_div;
                let saved_tail = self.in_tight_tail;
                self.fence = 2;
                self.allow_section_div = false;
                self.in_tight_tail = false;
                let remaining_depth = self.limit.saturating_sub(next);
                let tight = items
                    .iter()
                    .flat_map(|(_, defs)| defs)
                    .all(|def| is_tight_item(def, remaining_depth));
                let mut out = Vec::new();
                for (term, defs) in items {
                    let term = layout::hang(2, layout::literal(": "), self.inlines(term, next)?);
                    let mut defs_out = Vec::with_capacity(defs.len());
                    for def in defs {
                        let d = self.blocks(def, next)?;
                        let chomped = layout::chomp(d.clone());
                        if chomped.is_empty() {
                            continue;
                        }
                        defs_out.push(if tight { chomped } else { d });
                    }
                    let body = layout::nest(2, layout::vsep(defs_out));
                    let item = term.above_blank(body);
                    out.push(if tight {
                        item
                    } else {
                        item + layout::blankline()
                    });
                }
                self.fence = saved;
                self.allow_section_div = saved_sec;
                self.in_tight_tail = saved_tail;
                layout::vcat(out) + layout::blankline()
            }
            Block::Table(table) => self.table(table, next)? + layout::blankline(),
            Block::Div(b) => {
                let (attr, children) = &**b;
                if attr.get("wrapper") == Some("1") && children.len() == 1 {
                    let mut attr = attr.clone();
                    attr.attributes.retain(|(k, _)| k != "wrapper");
                    block_attr(&attr).above(self.blocks(children, next)?)
                } else if self.allow_section_div
                    && !attr
                        .classes
                        .iter()
                        .any(|c| weavon_ast::is_name!(c.as_str(), "cell" | "column" | "columns"))
                    && let Some((Block::Header(b), rest)) = children.split_first()
                    && !rest.iter().any(|block| has_heading_at_most(block, b.0))
                {
                    let (level, head_attr, nodes) = &**b;
                    let mut div_attr = attr.clone();
                    div_attr.classes.retain(|class| class != "section");
                    let mut merged = head_attr.clone();
                    crate::attrs::merge(&mut merged, div_attr);
                    let header = self.heading(*level, &merged, nodes, next)? + layout::blankline();
                    self.bullet = '-';
                    header.above(self.blocks(rest, next)?)
                } else {
                    let saved = self.fence;
                    let saved_tail = self.in_tight_tail;
                    self.fence = 2;
                    self.in_tight_tail = false;
                    let contents = if children.is_empty() {
                        None
                    } else {
                        Some(self.blocks(children, next)?)
                    };
                    self.in_tight_tail = saved_tail;
                    self.div(attr, contents, saved)
                }
            }
            Block::Figure(b) => {
                let (attr, caption, children) = &**b;
                let saved = self.fence;
                let saved_tail = self.in_tight_tail;
                self.fence = 2;
                self.in_tight_tail = false;
                let body = self.blocks(children, next)?;
                let inner = self.fence;
                self.fence = 2;
                let caption = if caption.long.is_empty() {
                    None
                } else {
                    Some(self.blocks(&caption.long, next)?)
                };
                let caption = self.div(
                    &Attr::new("", vec![weavon_core::shared::text_from("caption")], vec![]),
                    caption,
                    inner,
                );
                self.in_tight_tail = saved_tail;
                self.div(attr, Some(body.above(caption)), saved)
            }
        })
    }

    /// Writes a fenced div. `contents` is `None` for a div without blocks,
    /// whose fences Pandoc writes on adjacent lines.
    fn div(&mut self, attr: &Attr, contents: Option<Doc>, old: usize) -> Doc {
        let width = self.fence + 1;
        self.fence = old.saturating_add(width.saturating_sub(2));
        let fence = layout::literal(":".repeat(width));
        let Some(contents) = contents else {
            return block_attr(attr).above(fence.clone()).above(fence) + layout::blankline();
        };
        block_attr(attr)
            .above(fence.clone())
            .above(contents)
            .above(fence)
            + layout::blankline()
    }

    fn heading(
        &mut self,
        level: i64,
        attr: &Attr,
        nodes: &'a [Inline],
        depth: usize,
    ) -> Result<Doc> {
        let mut attr = attr.clone();
        if attr.id == identifier(&stringify(nodes)) {
            attr.id.clear();
        }
        let level = usize::try_from(level.max(1)).map_err(|_| size_error())?;
        if level > self.budget {
            return Err(size_error());
        }
        let saved_heading = std::mem::replace(&mut self.in_heading, true);
        let body = self.inlines(nodes, depth);
        self.in_heading = saved_heading;
        let body = body?;
        let hashes = layout::literal("#".repeat(level));
        let heading = if body.is_empty() {
            hashes
        } else if matches!(nodes.first(), Some(Inline::SoftBreak)) {
            hashes + layout::nowrap(layout::chomp(body))
        } else {
            hashes + layout::literal(" ") + layout::nowrap(layout::chomp(body))
        };
        Ok(block_attr(&attr).above(heading))
    }

    fn list(
        &mut self,
        items: &'a [Vec<Block>],
        attrs: Option<ListAttributes>,
        depth: usize,
    ) -> Result<Doc> {
        let saved_fence = self.fence;
        let saved_sec = self.allow_section_div;
        let saved_tail = self.in_tight_tail;
        self.fence = 2;
        self.allow_section_div = false;
        let bullet = self.bullet;
        let mut rendered = Vec::new();
        let remaining_depth = self.limit.saturating_sub(depth);
        let tight = is_tight_list(items, remaining_depth);
        let last_index = items.len().saturating_sub(1);
        for (i, item) in items.iter().enumerate() {
            let mark = attrs.map_or_else(
                || bullet.to_string(),
                |attr| number_marker(attr, attr.start.saturating_add(i as i64)),
            );
            let width = mark.len() + 1;
            let chomp_tail = saved_tail && i == last_index;
            self.in_tight_tail = tight || chomp_tail;
            let contents = self.blocks(item, depth)?;
            let contents = if tight || chomp_tail {
                layout::chomp(contents)
            } else {
                contents
            };
            let bare = contents.is_empty()
                || (chomp_tail
                    && !item
                        .get(1..)
                        .unwrap_or_default()
                        .iter()
                        .any(|b| matches!(b, Block::BlockQuote(_)))
                    && contents.render(None).is_empty());
            let item_doc = if bare {
                layout::literal(mark)
            } else {
                let start = weavon_data::concat2(&mark, " ");
                layout::hang(width, layout::literal(start), contents)
            };
            rendered.push(if tight {
                item_doc
            } else {
                item_doc + layout::blankline()
            });
        }
        self.fence = saved_fence;
        self.allow_section_div = saved_sec;
        self.in_tight_tail = saved_tail;
        Ok(layout::vcat(rendered) + layout::blankline())
    }

    fn inlines(&mut self, nodes: &'a [Inline], depth: usize) -> Result<Doc> {
        self.inlines_then(nodes, depth, None)
    }

    /// Renders `nodes`, which `then` follows in the output.
    fn inlines_then(
        &mut self,
        nodes: &'a [Inline],
        depth: usize,
        then: Option<&'a Inline>,
    ) -> Result<Doc> {
        self.depth(depth)?;
        let mut docs = Vec::with_capacity(nodes.len());
        let mut after_markup = false;
        let mut after_linebreak = false;
        let mut after_newline = false;
        // Pandoc writes a space right after a space node or a string that
        // ends with a space as a literal space.
        let mut after_space = false;
        let mut prev: Option<&Inline> = None;
        let mut groups = nodes
            .chunk_by(|a, b| matches!((a, b), (Inline::Str(_), Inline::Str(_))))
            .peekable();
        while let Some(group) = groups.next() {
            let Some(node) = group.first() else { continue };
            let next_node = groups.peek().and_then(|group| group.first()).or(then);
            if matches!(node, Inline::Space) && matches!(next_node, Some(Inline::LineBreak)) {
                continue;
            }
            // A heading has no breakable spaces, so a soft break there drops
            // the space before it and the soft break after it.
            if self.in_heading
                && matches!(
                    (prev, node, next_node),
                    (_, Inline::Space, Some(Inline::SoftBreak))
                        | (Some(Inline::SoftBreak), Inline::SoftBreak, _)
                )
            {
                continue;
            }
            if after_linebreak && matches!(node, Inline::SoftBreak) {
                continue;
            }
            if (after_linebreak || after_newline) && matches!(node, Inline::Space) {
                docs.push(layout::literal("{}"));
                after_linebreak = false;
            } else if matches!(prev, None | Some(Inline::SoftBreak)) && starts_with_space(group) {
                docs.push(layout::after_break("{}"));
            }
            let trailing_dollar = !matches!(next_node, Some(Inline::Space));
            let mut ends_with_space = matches!(node, Inline::Space);
            let doc = if matches!(node, Inline::Str(_)) {
                let mut text = match group {
                    [Inline::Str(text)] => Cow::Borrowed(text.as_str()),
                    _ => Cow::Owned(
                        group
                            .iter()
                            .filter_map(|node| match node {
                                Inline::Str(text) => Some(text.as_str()),
                                _ => None,
                            })
                            .collect::<String>(),
                    ),
                };
                if matches!(next_node, Some(Inline::LineBreak)) {
                    // Pandoc drops the spaces and tabs that end the last
                    // string before a hard break.
                    if let Some(Inline::Str(last)) = group.last() {
                        let kept = last.trim_end_matches([' ', '\t']).len();
                        let end = text.len() - (last.len() - kept);
                        text.to_mut().truncate_at(end);
                    }
                }
                let line_start = after_linebreak || after_newline;
                if !text.is_empty() {
                    after_newline = text.ends_with('\n');
                }
                ends_with_space = text.ends_with(' ');
                let spaces = LoneSpaces {
                    after_space,
                    drop_line_end_spaces: self.in_heading,
                    at_line_end: matches!(next_node, None | Some(Inline::SoftBreak)),
                };
                escape(&text, after_markup, trailing_dollar, line_start, spaces)
            } else if matches!(node, Inline::Space) && after_space {
                after_newline = false;
                layout::literal(" ")
            } else {
                after_newline = false;
                self.inline(node, depth, after_markup, trailing_dollar)?
            };
            let empty_str = group
                .iter()
                .all(|node| matches!(node, Inline::Str(s) if s.is_empty()));
            docs.push(doc);
            after_markup = matches!(
                node,
                Inline::Code(..) | Inline::Link(..) | Inline::Image(..)
            );
            if !empty_str {
                after_linebreak = matches!(node, Inline::LineBreak);
                after_space = ends_with_space;
                prev = group.last();
            }
        }
        Ok(layout::hcat(docs))
    }

    fn inline(
        &mut self,
        node: &'a Inline,
        depth: usize,
        after_markup: bool,
        trailing_dollar: bool,
    ) -> Result<Doc> {
        let next = depth + 1;
        let wrapped = |start: &str, end: &str, text: Doc| {
            layout::literal(start) + text + layout::literal(end)
        };
        Ok(match node {
            Inline::Str(text) => escape(
                text,
                after_markup,
                trailing_dollar,
                false,
                LoneSpaces::default(),
            ),
            Inline::Space => layout::space(),
            Inline::SoftBreak if self.options.wrap_text == WrapOption::WrapPreserve => layout::cr(),
            Inline::SoftBreak => layout::space(),
            Inline::LineBreak => layout::literal("\\") + layout::cr(),
            Inline::Emph(nodes) => self.delimited("_", nodes, next)?,
            Inline::Strong(nodes) => self.delimited("*", nodes, next)?,
            Inline::Strikeout(nodes) => wrapped("{-", "-}", self.inlines(nodes, next)?),
            Inline::Superscript(nodes) => self.delimited("^", nodes, next)?,
            Inline::Subscript(nodes) => self.delimited("~", nodes, next)?,
            Inline::SmallCaps(nodes) => wrapped("[", "]{.smallcaps}", self.inlines(nodes, next)?),
            Inline::Underline(nodes) => wrapped("[", "]{.underline}", self.inlines(nodes, next)?),
            Inline::Quoted(kind, nodes) => {
                let q = if *kind == QuoteType::SingleQuote {
                    "'"
                } else {
                    "\""
                };
                self.delimited(q, nodes, next)?
            }
            Inline::Cite(b) => {
                let (_, nodes) = &**b;
                self.inlines(nodes, next)?
            }
            Inline::Code(b) => {
                let (attr, text) = &**b;
                code_inline(text) + layout::literal(attributes(attr))
            }
            Inline::Math(kind, text) => {
                layout::literal(if *kind == MathType::InlineMath {
                    "$"
                } else {
                    "$$"
                }) + code_inline(text)
            }
            Inline::RawInline(b) => {
                let (format, text) = &**b;
                if is_raw_djot(format) {
                    layout::literal(text.as_str())
                } else {
                    code_inline(text) + layout::literal(weavon_data::concat3("{=", &format.0, "}"))
                }
            }
            Inline::Span(b) => {
                let (attr, nodes) = &**b;
                let contents = self.inlines(nodes, next)?;
                if attr.get("wrapper") == Some("1") {
                    let mut attr = attr.clone();
                    attr.attributes.retain(|(key, _)| key != "wrapper");
                    contents + layout::literal(attributes(&attr))
                } else if attr.id.is_empty()
                    && attr.attributes.is_empty()
                    && attr.classes.as_slice() == ["mark"]
                {
                    wrapped("{=", "=}", contents)
                } else if attr.is_empty() {
                    // Pandoc keeps a span without attributes as `[x]{}`.
                    wrapped("[", "]{}", contents)
                } else {
                    wrapped("[", &weavon_data::concat2("]", &attributes(attr)), contents)
                }
            }
            Inline::Link(b) => {
                let (attr, nodes, target) = &**b;
                self.link(false, attr, nodes, target, next)?
            }
            Inline::Image(b) => {
                let (attr, nodes, target) = &**b;
                self.link(true, attr, nodes, target, next)?
            }
            Inline::Note(blocks) => {
                self.depth(next)?;
                self.notes.push((blocks, next));
                layout::literal(weavon_data::wrap_u64("[^", (self.notes.len()) as u64, "]"))
            }
        })
    }

    /// Writes inlines between a delimiter that Djot only recognizes in some
    /// positions, adding braces (`{_ x_}`) where Pandoc does: when the content
    /// is empty or has whitespace at its edges, or when the same delimiter is
    /// already open.
    fn delimited(&mut self, delim: &'static str, nodes: &'a [Inline], depth: usize) -> Result<Doc> {
        let slot = delimiter_slot(delim);
        let braces = self.open[slot] > 0 || needs_braces(nodes);
        self.open[slot] += 1;
        let contents = self.inlines(nodes, depth);
        self.open[slot] -= 1;
        let contents = contents?;
        Ok(if braces {
            layout::literal(weavon_data::concat2("{", delim))
                + contents
                + layout::literal(weavon_data::concat2(delim, "}"))
        } else {
            layout::literal(delim) + contents + layout::literal(delim)
        })
    }

    fn link(
        &mut self,
        image: bool,
        attr: &Attr,
        nodes: &'a [Inline],
        target: &Target,
        depth: usize,
    ) -> Result<Doc> {
        let mut attr = attr.clone();
        let url = target.url.replace('\\', "\\\\");
        if !image && attr.has_class("uri") && stringify(nodes) == target.url {
            attr.classes.retain(|class| class != "uri");
            return Ok(layout::literal(weavon_data::concat3("<", &target.url, ">"))
                + link_attributes(&attr, &target.title));
        }
        if !image
            && attr.has_class("email")
            && target
                .url
                .strip_prefix("mailto:")
                .is_some_and(|mail| stringify(nodes) == mail)
        {
            attr.classes.retain(|class| class != "email");
            return Ok(layout::literal(weavon_data::concat3(
                "<",
                weavon_core::shared::str_from(&target.url, 7),
                ">",
            )) + link_attributes(&attr, &target.title));
        }
        let attr = link_attributes(&attr, &target.title);
        let start = if image { "![" } else { "[" };
        let label = self.inlines(nodes, depth)?;
        let tail = if self.options.reference_links {
            let index = self.references.len() + 1;
            self.references.push(layout::literal(weavon_data::concat4(
                "[",
                &weavon_data::usize_str(index),
                "]: ",
                &url,
            )));
            weavon_data::wrap_u64("][", (index) as u64, "]")
        } else {
            weavon_data::concat3("](", &url, ")")
        };
        Ok(layout::literal(start) + label + layout::literal(tail) + attr)
    }
}

/// Escapes text for Djot. A space that starts a line gets an empty `{}`
/// before it, as Pandoc writes, so that the line keeps its leading space.
/// `line_start` tells whether the text itself starts a line.
///
/// Each lone space becomes a breakable space, so that a line can wrap
/// there, as Pandoc does.
fn escape(
    text: &str,
    after_markup: bool,
    trailing_dollar: bool,
    line_start: bool,
    spaces: LoneSpaces,
) -> Doc {
    let mut doc = Doc::default();
    let mut result = String::with_capacity(text.len());
    let mut after_bracket = after_markup;
    let mut at_line_start = line_start;
    let mut after_space = spaces.after_space;
    for (offset, c) in text.char_indices() {
        let rest = weavon_core::shared::str_from(text, offset + c.len_utf8());
        let line_space = at_line_start && c == ' ';
        if line_space {
            result.push_str("{}");
        }
        at_line_start = c == '\n';
        let line_end = rest.starts_with('\n') || (rest.is_empty() && spaces.at_line_end);
        let lone = c == ' ' && !after_space;
        after_space = c == ' ';
        let bracket_before = std::mem::replace(&mut after_bracket, c == ']');
        if lone && line_end && spaces.drop_line_end_spaces {
            continue;
        }
        if lone {
            doc += layout::literal(std::mem::take(&mut result)) + layout::space();
            continue;
        }
        match c {
            '…' => result.push_str("..."),
            '–' => result.push_str("--"),
            '—' => result.push_str("---"),
            '’' => result.push('\''),
            '“' => result.push('"'),
            '\\' | '`' | '*' | '_' | '^' | '~' | '[' | ']' | '{' | '}' | '<' | '>' | '|' | '\''
            | '"' => {
                result.push('\\');
                result.push(c);
            }
            '!' if rest.starts_with('[') || text == "!" => result.push_str("\\!"),
            '$' if (trailing_dollar && rest.is_empty()) || rest.starts_with('`') => {
                result.push_str("\\$")
            }
            '-' if rest.starts_with('-') => result.push_str("\\-"),
            '.' if rest.starts_with("..") => result.push_str("\\."),
            ':' if bracket_before || rest.chars().next().is_some_and(|c| !c.is_whitespace()) => {
                result.push_str("\\:");
            }
            _ => result.push(c),
        }
    }
    doc + layout::literal(result)
}

fn starts_with_space(group: &[Inline]) -> bool {
    let first = group.iter().find_map(|node| match node {
        Inline::Str(text) => text.chars().next(),
        _ => None,
    });
    matches!(group.first(), Some(Inline::Space)) || first == Some(' ')
}

/// Where the text of [`escape`] sits, to find its lone spaces.
#[derive(Clone, Copy, Default)]
struct LoneSpaces {
    after_space: bool,
    drop_line_end_spaces: bool,
    /// The line ends after the text: nothing or a soft break follows it.
    at_line_end: bool,
}

fn max_ticks(text: &str) -> usize {
    let mut longest = 0;
    let mut ticks = 0;
    for b in text.bytes() {
        if b == b'`' {
            ticks += 1;
            longest = longest.max(ticks);
        } else {
            ticks = 0;
        }
    }
    longest
}

fn code_inline(text: &str) -> Doc {
    let fence = "`".repeat(max_ticks(text) + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') {
        " "
    } else {
        ""
    };
    layout::literal(weavon_data::concat5(&fence, pad, text, pad, &fence))
}

fn delimiter_slot(delim: &str) -> usize {
    weavon_ast::match_name! { delim,
        "_" => 0,
        "*" => 1,
        "^" => 2,
        "~" => 3,
        "\"" => 4,
        _ => 5,
    }
}

/// Walks inline nodes forwards or backwards, looking through citations,
/// whose text is written without markup of its own.
fn atoms(nodes: &[Inline], reverse: bool) -> impl Iterator<Item = &Inline> {
    let mut stack = vec![nodes.iter()];
    std::iter::from_fn(move || {
        loop {
            let iter = stack.last_mut()?;
            match if reverse {
                iter.next_back()
            } else {
                iter.next()
            } {
                None => {
                    stack.pop();
                }
                Some(Inline::Cite(b)) => stack.push(b.1.iter()),
                Some(node) => return Some(node),
            }
        }
    })
}

/// Whether delimited content needs braces to be read back: it is empty,
/// starts with a space or tab, or ends with a space, tab or break.
fn needs_braces(nodes: &[Inline]) -> bool {
    let edge = |reverse: bool| {
        for (i, node) in atoms(nodes, reverse).enumerate() {
            match node {
                Inline::Space => return true,
                Inline::SoftBreak | Inline::LineBreak => return reverse && i == 0,
                Inline::Str(text) => {
                    let c = if reverse {
                        text.chars().next_back()
                    } else {
                        text.chars().next()
                    };
                    if let Some(c) = c {
                        return matches!(c, ' ' | '\t');
                    }
                }
                _ => return false,
            }
        }
        false
    };
    atoms(nodes, false).next().is_none() || edge(false) || edge(true)
}

fn is_raw_djot(format: &weavon_ast::Format) -> bool {
    format.0 == FormatId::Djot
}

fn has_heading_at_most(block: &Block, level: i64) -> bool {
    match block {
        Block::Header(child) => child.0 <= level,
        Block::Div(b) => matches!(b.1.first(), Some(Block::Header(child)) if child.0 <= level),
        _ => false,
    }
}

/// Whether Pandoc treats `items` as a tight list: each item is empty, starts
/// with plain text, or is a lone nested tight list.
fn is_tight_list(items: &[Vec<Block>], remaining_depth: usize) -> bool {
    items
        .iter()
        .all(|item| is_tight_item(item, remaining_depth))
}

fn is_tight_item(item: &[Block], remaining_depth: usize) -> bool {
    match item {
        [] | [Block::Plain(_), ..] => true,
        [Block::BulletList(inner)] => {
            remaining_depth > 0 && is_tight_list(inner, remaining_depth - 1)
        }
        [Block::OrderedList(b)] => remaining_depth > 0 && is_tight_list(&b.1, remaining_depth - 1),
        _ => false,
    }
}

fn code_block(text: &str, info: &str) -> Doc {
    let fence = "`".repeat((max_ticks(text) + 1).max(3));
    let trailing = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    layout::literal(weavon_data::concat_slices(&[
        &fence, info, "\n", text, trailing, &fence,
    ]))
}

fn number_marker(attr: ListAttributes, number: i64) -> String {
    let value = match attr.style {
        ListNumberStyle::LowerAlpha | ListNumberStyle::UpperAlpha if (1..=26).contains(&number) => {
            let a = if attr.style == ListNumberStyle::LowerAlpha {
                b'a'
            } else {
                b'A'
            };
            char::from(a + number as u8 - 1).to_string()
        }
        ListNumberStyle::LowerRoman | ListNumberStyle::UpperRoman
            if (1..=3999).contains(&number) =>
        {
            let mut number = number;
            let mut roman = String::new();
            for (value, symbol) in [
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
                while number >= value {
                    roman.push_str(symbol);
                    number -= value;
                }
            }
            if attr.style == ListNumberStyle::LowerRoman {
                roman.make_ascii_lowercase();
            }
            roman
        }
        _ => number.to_string(),
    };
    match attr.delim {
        ListNumberDelim::OneParen => weavon_data::concat2(&value, ")"),
        ListNumberDelim::TwoParens => weavon_data::concat3("(", &value, ")"),
        _ => weavon_data::concat2(&value, "."),
    }
}
