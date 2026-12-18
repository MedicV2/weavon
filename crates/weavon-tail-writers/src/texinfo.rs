use std::cell::RefCell;
use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::SliceExt as _;

use crate::CrateResult as Result;
use weavon_ast::{Block, Inline, ListNumberStyle, MathType, MetaValue, Pandoc, QuoteType, Table};
use weavon_core::shared::sections::make_sections;
use weavon_core::{Context, FormatId, WrapOption, WriterOptions};
use weavon_layout::{Doc, blankline, chomp, cr, hcat, inside, literal, space, text, vcat};
use weavon_templates::Val;

pub(super) fn write(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
) -> Result<String> {
    let depth = context.limits.max_nesting_depth;
    let sections = make_sections(doc.blocks.clone(), false, None, depth)?;
    let mut render = Renderer {
        options,
        names: Vec::new(),
        strikeout: false,
        link_label: false,
        output_left: Some(usize::try_from(context.limits.max_output_size).unwrap_or(usize::MAX)),
    };

    let mut nodes = Vec::new();
    let mut roots = Vec::new();
    let mut pending = vec![(&sections[..], None)];
    while let Some((blocks, parent)) = pending.pop() {
        for block in blocks {
            if let Some((level, id, title, content)) = section(block) {
                let title = render.deep_header_or_inlines(level, title);
                let base = if (1..=4).contains(&level) {
                    super::check_layout(&title, context.limits.max_input_size)?;
                    node_name(&title.render(None))
                } else {
                    String::new()
                };
                let index = nodes.len();
                nodes.push(Node {
                    id,
                    name: String::new(),
                    base,
                    level,
                    title,
                    content,
                    children: Vec::new(),
                });
                pending.push((content, Some(index)));
                if let Some(parent) = parent {
                    let parent_node: &mut Node<'_> = nodes.at_mut(parent);
                    parent_node.children.push(index);
                } else {
                    roots.push(index);
                }
            }
        }
    }

    let mut counters: Vec<(String, usize)> = Vec::new();
    let mut pending: Vec<_> = roots.iter().rev().copied().collect();
    let mut order = Vec::new();
    while let Some(index) = pending.pop() {
        let node = nodes.at_mut(index);
        pending.extend(node.children.iter().rev().copied());
        order.push(index);
        if !(1..=4).contains(&node.level) {
            continue;
        }
        let count = if let Some((_, c)) = counters.iter_mut().find(|(k, _)| *k == node.base) {
            *c += 1;
            *c
        } else {
            counters.push((node.base.clone(), 1));
            1
        };
        node.name = if count == 1 {
            node.base.clone()
        } else {
            weavon_data::concat3(&node.base, " ", &weavon_data::usize_str(count))
        };
        if let Some((_, existing)) = render.names.iter_mut().find(|(k, _)| k == node.id) {
            *existing = node.name.clone();
        } else {
            render.names.push((node.id.to_owned(), node.name.clone()));
        }
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes the title inlines with the Texinfo writer, for
    // example ``q'' for a quotation. A title without inlines gives `Top`.
    let title = match doc.meta.get("title") {
        Some(MetaValue::MetaInlines(items)) => items.clone(),
        Some(MetaValue::MetaString(text)) => vec![Inline::Str(text.clone())],
        Some(MetaValue::MetaBlocks(blocks)) => match blocks.as_slice() {
            [Block::Para(items) | Block::Plain(items)] => items.clone(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    let title = if title.is_empty() {
        literal("Top")
    } else {
        let title = render.inlines(&title);
        super::check_layout(&title, context.limits.max_input_size)?;
        title
    };
    let mut parts = vec![
        literal("@node Top") + cr() + literal("@top ") + title,
        blankline(),
    ];
    // Pandoc starts a header below level 4 on the line after the blocks
    // before it, unless they end with an `@end` line or a rule, or the
    // header opens a div in the input.
    let bare = bare_headers(&doc.blocks);
    let deep_at = |position: usize| {
        order
            .get(position)
            .is_some_and(|&index| !(1..=4).contains(&nodes[index].level))
            && bare.get(position).copied().unwrap_or(false)
    };
    let tight = |body: Doc, line: bool| if line { body } else { chomp(body) + cr() };
    let (preamble, mut final_line) = render.document_blocks(&sections);
    let top_menu = menu(&nodes, &roots, 1);
    if !preamble.is_empty() {
        if deep_at(0) && top_menu.is_empty() {
            parts.push(tight(preamble, final_line));
        } else {
            parts.push(preamble);
            parts.push(blankline());
        }
    }
    parts.push(top_menu);
    for (position, &index) in order.iter().enumerate() {
        let node = nodes.at(index);
        if !(1..=4).contains(&node.level) {
            parts.push(node.title.clone() + cr());
            let (body, line) = render.document_blocks(node.content);
            final_line = line;
            if deep_at(position + 1) && !body.is_empty() {
                parts.push(tight(body, line));
            } else {
                parts.push(body);
            }
            continue;
        }
        let command = ["chapter", "section", "subsection", "subsubsection"]
            [usize::try_from(node.level - 1).unwrap_or_default()];
        parts.push(blankline());
        parts.push(
            literal(weavon_data::concat5(
                "@node ",
                node.name.trim_end_matches('\n'),
                "\n@",
                command,
                " ",
            )) + node.title.clone(),
        );
        parts.push(cr());
        let (body, line) = render.document_blocks(node.content);
        final_line = line;
        let menu = menu(&nodes, &node.children, node.level + 1);
        if !body.is_empty() {
            if deep_at(position + 1) && menu.is_empty() {
                parts.push(tight(body, line));
            } else {
                parts.push(body);
                parts.push(blankline());
            }
        }
        parts.push(menu);
    }
    let mut body = chomp(hcat(parts));
    if options.template.is_none() && final_line {
        body += cr();
    }
    render.check_output()?;
    super::check_layout(&body, context.limits.max_input_size)?;
    let strikeout = render.strikeout;
    let render = RefCell::new(render);
    (super::render_template(
        doc,
        options,
        context,
        body,
        &mut |blocks| {
            let body = chomp(render.write_ref().blocks(blocks));
            render.read_ref().check_output()?;
            super::check_layout(&body, context.limits.max_input_size)?;
            Ok(body)
        },
        &mut |items| {
            let body = render.write_ref().inlines(items);
            render.read_ref().check_output()?;
            super::check_layout(&body, context.limits.max_input_size)?;
            Ok(body)
        },
        [
            ("toc", Val::Bool(options.table_of_contents)),
            ("strikeout", Val::Bool(strikeout)),
            ("titlepage", Val::Bool(doc.meta.get("title").is_some())),
        ],
    ))
    .map_err(Into::into)
}

struct Node<'a> {
    id: &'a str,
    name: String,
    base: String,
    level: i64,
    title: Doc,
    content: &'a [Block],
    children: Vec<usize>,
}

fn section(block: &Block) -> Option<(i64, &str, &[Inline], &[Block])> {
    if let Block::Div(div) = block
        && div
            .0
            .classes
            .first()
            .is_some_and(|class| class == "section")
        && let Some((Block::Header(header), rest)) = div.1.split_first()
    {
        let (level, _, title) = &**header;
        Some((*level, &div.0.id, title, rest))
    } else {
        None
    }
}

/// Tells, in document order, for each header that becomes a section
/// whether it stands on its own in the input rather than opening a div or
/// sitting inside such a div.
fn bare_headers(blocks: &[Block]) -> Vec<bool> {
    let mut bare = Vec::new();
    let mut pending = vec![(blocks.iter(), false)];
    while let Some((mut blocks, inside)) = pending.pop() {
        while let Some(block) = blocks.next() {
            match block {
                Block::Header(_) => bare.push(!inside),
                Block::Div(div) => {
                    let leading = |blocks: &[Block]| match blocks.first() {
                        Some(Block::Header(header)) => Some(header.0),
                        _ => None,
                    };
                    if let Some((Block::Header(header), rest)) = div.1.split_first()
                        && !rest.iter().any(|block| {
                            let level = match block {
                                Block::Header(other) => Some(other.0),
                                Block::Div(other) => leading(&other.1),
                                _ => None,
                            };
                            level.is_some_and(|level| level <= header.0)
                        })
                    {
                        bare.push(false);
                        pending.push((blocks, inside));
                        pending.push((rest.iter(), true));
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    bare
}

fn node_name(title: &str) -> String {
    let mut level = 0usize;
    let mut out = String::new();
    for c in title.chars() {
        match c {
            '{' => level += 1,
            '}' => level = level.saturating_sub(1),
            ',' | ':' | '.' | '(' | ')' if level == 0 => continue,
            _ => {}
        }
        out.push(c);
    }
    out
}

fn menu(nodes: &[Node<'_>], entries: &[usize], level: i64) -> Doc {
    let mut out = String::new();
    for &i in entries {
        let item = nodes.at(i);
        if level <= 4 && item.level == level {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str("* ");
            out.push_str(&item.base);
            if item.name == item.base {
                out.push_str("::");
            } else {
                out.push_str(": ");
                out.push_str(&item.name);
                out.push('.');
            }
        }
    }
    if out.is_empty() {
        Doc::default()
    } else {
        blankline() + literal(weavon_data::concat3("@menu\n", &out, "\n@end menu")) + blankline()
    }
}

fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c == '\u{a0}' {
            out.push_str("@ ");
            continue;
        }
        let c = match c {
            '’' => '\'',
            '—' => {
                out.push_str("---");
                continue;
            }
            '–' => {
                out.push_str("--");
                continue;
            }
            '…' => {
                out.push_str("@dots{}");
                continue;
            }
            _ => c,
        };
        if matches!(c, '@' | '{' | '}') {
            out.push('@');
        }
        out.push(c);
    }
    out
}

fn argument(text: &str) -> String {
    text.replace(',', "@comma{}")
}

struct Renderer<'a> {
    options: &'a WriterOptions,
    names: Vec<(String, String)>,
    strikeout: bool,
    link_label: bool,
    output_left: Option<usize>,
}

impl Renderer<'_> {
    fn check_output(&self) -> Result<()> {
        match self.output_left {
            Some(_) => Ok(()),
            None => Err(super::output_limit_error().into()),
        }
    }

    fn document_blocks(&mut self, blocks: &[Block]) -> (Doc, bool) {
        let mut final_line = false;
        let body = hcat(
            blocks
                .iter()
                .filter(|block| section(block).is_none())
                .map(|block| {
                    let (body, line) = self.block(block);
                    if !body.is_empty() {
                        final_line = line;
                    }
                    body
                }),
        );
        (body, final_line)
    }

    fn blocks(&mut self, blocks: &[Block]) -> Doc {
        self.document_blocks(blocks).0
    }

    /// Renders `blocks` without their trailing blank lines, except the blank
    /// line that ends a code block, a rule, a list or a table, as in Pandoc.
    fn inner_blocks(&mut self, blocks: &[Block]) -> (Doc, bool) {
        let (body, line) = self.document_blocks(blocks);
        let end = if line { blankline() } else { Doc::default() };
        (chomp(body) + end, line)
    }

    /// Writes the inlines of a header. Pandoc writes a header below level 4
    /// that is empty or holds only code and line breaks as an example, like
    /// such a paragraph.
    fn deep_header_or_inlines(&mut self, level: i64, items: &[Inline]) -> Doc {
        if !(1..=4).contains(&level) && is_example(items) {
            example(items.iter())
        } else {
            self.inlines(items)
        }
    }

    fn block(&mut self, block: &Block) -> (Doc, bool) {
        let body = match block {
            Block::Plain(items) => self.inlines(items) + cr(),
            Block::Para(items) if is_example(items) => example(items.iter()) + blankline(),
            Block::Para(items) => self.inlines(items) + blankline(),
            Block::LineBlock(lines) if lines.iter().all(|line| is_example(line)) => {
                example(lines.iter().flatten()) + cr()
            }
            Block::LineBlock(lines) => {
                vcat(lines.iter().enumerate().map(|(index, line)| {
                    let line = self.inlines(line);
                    if index + 1 == lines.len() {
                        line
                    } else {
                        line + text("@*")
                    }
                })) + cr()
            }
            Block::Header(b) => {
                let (level, _, items) = &**b;
                self.deep_header_or_inlines(*level, items) + cr()
            }
            Block::CodeBlock(b) => {
                let (_, code) = &**b;
                let code = code.strip_suffix('\n').unwrap_or(code);
                let end = if code.is_empty() || code.ends_with('\n') {
                    "@end verbatim"
                } else {
                    "\n@end verbatim"
                };
                return (
                    blankline()
                        + literal(weavon_data::concat3("@verbatim\n", code, end))
                        + blankline(),
                    true,
                );
            }
            Block::RawBlock(b) if b.0 == FormatId::Texinfo => literal(b.1.as_str()) + cr(),
            Block::RawBlock(b) if b.0 == "tex" || b.0 == FormatId::Latex => tex(&b.1) + cr(),
            Block::RawBlock(..) => Doc::default(),
            Block::BlockQuote(blocks) => {
                text("@quotation")
                    + cr()
                    + self.inner_blocks(blocks).0
                    + cr()
                    + text("@end quotation")
                    + cr()
            }
            Block::Div(b) => {
                let (_, blocks) = &**b;
                let (body, line) = self.inner_blocks(blocks);
                return (body + cr(), line);
            }
            Block::HorizontalRule => {
                return (
                    literal(
                        "@iftex\n@bigskip@hrule@bigskip\n@end iftex\n@ifnottex\n------------------------------------------------------------------------\n@end ifnottex",
                    ) + blankline(),
                    true,
                );
            }
            Block::BulletList(items) => {
                return (self.list("@itemize", "@end itemize", items), true);
            }
            Block::OrderedList(bx) => {
                let (attrs, items) = &**bx;
                let start = match attrs.style {
                    ListNumberStyle::LowerAlpha => alpha(attrs.start, b'a'),
                    ListNumberStyle::UpperAlpha => alpha(attrs.start, b'A'),
                    _ if attrs.start == 1 => String::new(),
                    _ => attrs.start.to_string(),
                };
                return (
                    self.list(
                        &weavon_data::concat2("@enumerate ", &start),
                        "@end enumerate",
                        items,
                    ),
                    true,
                );
            }
            Block::DefinitionList(items) => {
                let mut out = vec![text("@table @asis"), cr()];
                for (term, defs) in items {
                    out.extend([text("@item ") + self.inlines(term), blankline()]);
                    for def in defs {
                        out.push(self.blocks(def));
                    }
                }
                out.extend([text("@end table"), blankline()]);
                return (hcat(out), true);
            }
            Block::Table(table) => return self.table_with_caption(table, None),
            Block::Figure(b) => {
                let (_, caption, blocks) = &**b;
                let title = self.caption_blocks(&caption.long);
                if let [Block::Table(table)] = blocks.as_slice() {
                    return self.table_with_caption(table, Some(title));
                }
                let float = if !title.is_empty()
                    && matches!(blocks.as_slice(),
                    [Block::Para(items) | Block::Plain(items)] if matches!(items.as_slice(), [Inline::Image(b)] if b.2.title == "fig:"))
                {
                    "@float Figure"
                } else {
                    "@float"
                };
                let caption = if title.is_empty() {
                    Doc::default()
                } else {
                    command("caption", title) + cr()
                };
                text(float)
                    + cr()
                    + self.inner_blocks(blocks).0
                    + cr()
                    + caption
                    + text("@end float")
                    + cr()
            }
        };
        (body, false)
    }

    fn list(&mut self, open: &str, close: &str, items: &[Vec<Block>]) -> Doc {
        text(open)
            + cr()
            + hcat(
                items
                    .iter()
                    .map(|item| text("@item") + cr() + self.blocks(item)),
            )
            + text(close)
            + blankline()
    }

    fn caption_blocks(&mut self, blocks: &[Block]) -> Doc {
        match blocks {
            [Block::Plain(items)] => self.inlines(items),
            _ => chomp(self.blocks(blocks)),
        }
    }

    /// Returns a table, and `true` when the document can end with a line
    /// end after it. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> ends a document at the `@end float` of a
    /// captioned table.
    fn table_with_caption(&mut self, table: &Table, caption: Option<Doc>) -> (Doc, bool) {
        // Pandoc writes only the first head row as `@headitem`, and leaves
        // that row out when no cell has content.
        let heading = table
            .head
            .rows
            .first()
            .map(|row| row.cells.iter().any(|cell| !cell.content.is_empty()));
        let skip = usize::from(heading == Some(false));
        let mut rows = Vec::new();
        for (index, (_, row)) in super::rows(table).into_iter().enumerate().skip(skip) {
            let head = index == 0 && heading == Some(true);
            let mut cells = Vec::with_capacity(row.cells.len());
            for cell in &row.cells {
                let content = match cell.content.as_slice() {
                    [Block::Plain(items) | Block::Para(items)] => self.inlines(items),
                    _ => self.inner_blocks(&cell.content).0,
                };
                cells.push(content);
            }
            rows.push((head, cells));
        }
        let caption = caption.unwrap_or_else(|| self.caption_blocks(&table.caption.long));
        let mut out = Vec::new();
        if !caption.is_empty() {
            out.extend([text("@float Table"), cr()]);
        }
        out.push(text("@multitable "));
        if table
            .col_specs
            .iter()
            .any(|spec| matches!(spec.width, weavon_ast::ColWidth::ColWidth(_)))
        {
            out.push(text("@columnfractions "));
            for spec in &table.col_specs {
                let width = match spec.width {
                    weavon_ast::ColWidth::ColWidth(width) => width,
                    weavon_ast::ColWidth::ColWidthDefault => 0.0,
                };
                out.push(text(format!("{width:.2} ")));
            }
        } else {
            let Some(prototypes) = self.prototypes(&rows, table.col_specs.len()) else {
                return (Doc::default(), false);
            };
            for prototype in prototypes {
                out.push(text(weavon_data::concat3("{", &prototype, "} ")));
            }
        }
        out.push(cr());
        for (head, cells) in rows {
            out.extend([text(if head { "@headitem " } else { "@item " }), cr()]);
            let mut cells = cells.into_iter().filter(|cell| !cell.is_empty());
            if let Some(cell) = cells.next() {
                out.push(cell);
                out.push(cr());
            }
            out.push(vcat(cells.map(|cell| text(" @tab ") + cell)));
            out.push(cr());
        }
        out.extend([text("@end multitable"), cr()]);
        let final_line = caption.is_empty();
        if final_line {
            out.push(blankline());
        } else {
            out.extend([command("caption", caption), cr(), text("@end float"), cr()]);
        }
        (hcat(out), final_line)
    }

    /// The `@multitable` line holds the text of each nested table again, so
    /// the output doubles with each level.
    fn prototypes(&mut self, rows: &[(bool, Vec<Doc>)], columns: usize) -> Option<Vec<String>> {
        let mut prototypes = vec![String::new(); columns];
        for (_, cells) in rows {
            for (cell, longest) in cells.iter().zip(&mut prototypes) {
                let Some(cell) = self.output_left.and_then(|left| cell.render_limited(left)) else {
                    self.output_left = None;
                    return None;
                };
                if weavon_layout::real_length(&cell) >= weavon_layout::real_length(longest) {
                    *longest = cell;
                }
            }
        }
        let used = prototypes.iter().map(String::len).sum();
        self.output_left = self.output_left?.checked_sub(used);
        self.output_left.map(|_| prototypes)
    }

    fn inlines(&mut self, items: &[Inline]) -> Doc {
        hcat(items.iter().map(|item| self.inline(item)))
    }

    fn inline(&mut self, inline: &Inline) -> Doc {
        match inline {
            Inline::Str(value) => {
                let value = escape(value);
                text(if self.link_label {
                    argument(&value)
                } else {
                    value
                })
            }
            Inline::Space => space(),
            Inline::SoftBreak if self.options.wrap_text == WrapOption::WrapPreserve => cr(),
            Inline::SoftBreak => space(),
            Inline::LineBreak => text("@*") + cr(),
            Inline::Emph(items) | Inline::Underline(items) => command("emph", self.inlines(items)),
            Inline::Strong(items) => command("strong", self.inlines(items)),
            Inline::Strikeout(items) => {
                self.strikeout = true;
                command("textstrikeout", self.inlines(items))
            }
            Inline::Subscript(items) => command("sub", self.inlines(items)),
            Inline::Superscript(items) => command("sup", self.inlines(items)),
            Inline::SmallCaps(items) => command("sc", self.inlines(items)),
            Inline::Quoted(kind, items) => {
                let (open, close) = if *kind == QuoteType::SingleQuote {
                    ("`", "'")
                } else {
                    ("``", "''")
                };
                inside(text(open), text(close), self.inlines(items))
            }
            Inline::Span(b) => {
                let (_, items) = &**b;
                self.inlines(items)
            }
            Inline::Cite(b) => {
                let (_, items) = &**b;
                self.inlines(items)
            }
            Inline::Code(b) => {
                let (attr, code) = &**b;
                let code = escape(code);
                let body = text(if self.link_label {
                    argument(&code)
                } else {
                    code
                });
                command(
                    "code",
                    if attr.has_class("variable") {
                        command("var", body)
                    } else {
                        body
                    },
                )
            }
            Inline::Math(kind, math) => {
                let body = command("math", literal(math));
                if *kind == MathType::DisplayMath {
                    cr() + body
                } else {
                    body
                }
            }
            Inline::RawInline(b) if b.0 == FormatId::Texinfo => literal(b.1.as_str()),
            Inline::RawInline(b) if b.0 == "tex" || b.0 == FormatId::Latex => tex(&b.1),
            Inline::RawInline(..) => Doc::default(),
            Inline::Note(blocks) => command("footnote", self.inner_blocks(blocks).0),
            Inline::Link(b) => {
                let (_, items, target) = &**b;
                let previous = std::mem::replace(&mut self.link_label, true);
                let label = self.inlines(items);
                self.link_label = previous;
                let url = escape(&target.url);
                if let Some(id) = target.url.strip_prefix('#') {
                    let name = self
                        .names
                        .iter()
                        .rfind(|(k, _)| k == id)
                        .map_or(url.as_str(), |(_, v)| v.as_str());
                    command("ref", text(weavon_data::concat2(name, ",,")) + label)
                } else if label.render(None) == url {
                    command("url", text(url))
                } else {
                    command("uref", text(weavon_data::concat2(&url, ",")) + label)
                }
            }
            Inline::Image(b) => {
                let (attr, items, target) = &**b;
                let name = weavon_core::shared::image_file_name(&target.url);
                let (base, ext) = name
                    .rsplit_once('.')
                    .filter(|(_, suffix)| !suffix.contains('/'))
                    .unwrap_or((&name, ""));
                let dimension = |key| {
                    attr.get(key)
                        .filter(|value| !value.ends_with('%'))
                        .and_then(|value| super::context::dimension(value, self.options.dpi))
                        .unwrap_or_default()
                };
                let mut alt = items.to_vec();
                weavon_ast::walk::walk_inlines_mut(&mut alt, |item| {
                    if let Inline::Str(text) = item
                        && text.contains(',')
                    {
                        *item = Inline::raw_inline(
                            weavon_ast::Format(weavon_core::shared::text_from("texinfo")),
                            argument(&escape(text)).into(),
                        );
                    }
                });
                let alt = self.inlines(&alt);
                let width = dimension("width");
                let height = dimension("height");
                command(
                    "image",
                    text(weavon_data::concat_slices(&[
                        &escape(base),
                        ",",
                        &width,
                        ",",
                        &height,
                        ",",
                    ])) + alt
                        + text(weavon_data::concat2(",", &(escape(ext)))),
                )
            }
        }
    }
}

/// Pandoc writes a paragraph of only code and line breaks, even an empty one, as an example.
fn is_example(items: &[Inline]) -> bool {
    items
        .iter()
        .all(|item| matches!(item, Inline::Code(..) | Inline::LineBreak))
}

/// Writes each nonempty code span of `items` on its own line of an example.
fn example<'a>(items: impl Iterator<Item = &'a Inline>) -> Doc {
    let lines = items.filter_map(|inline| match inline {
        Inline::Code(b) if !b.1.is_empty() => Some(literal(escape(&b.1))),
        _ => None,
    });
    text("@example") + cr() + vcat(lines) + cr() + text("@end example")
}

fn tex(raw: &str) -> Doc {
    literal(weavon_data::concat3("@tex\n", raw, "\n@end tex"))
}

fn command(name: &str, body: Doc) -> Doc {
    inside(text(weavon_data::concat3("@", name, "{")), text("}"), body)
}

fn alpha(start: i64, base: u8) -> String {
    u8::try_from(start.saturating_sub(1))
        .ok()
        .filter(|n| *n < 26)
        .map_or_else(|| start.to_string(), |n| char::from(base + n).to_string())
}
