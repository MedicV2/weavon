use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt::Write;
use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::SliceExt as _;

use crate::CrateResult as Result;
use weavon_ast::{
    Alignment, Block, ColWidth, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, MathType,
    Pandoc, QuoteType, Table,
};
use weavon_core::shared::is_haskell_space;
use weavon_core::shared::meta_context::meta_to_context;
use weavon_core::{Context, FormatId, LogMessage, WrapOption, WriterOptions};
use weavon_layout::{
    Color, Doc, bg, blankline, bold, cblock, chomp, cr, fg, hang, hcat, hsep, italic, lblock, link,
    literal, nest, nowrap, prefixed, rblock, space, strikeout, text, underlined, vcat, vfill, vsep,
};
use weavon_templates::Val;

pub(super) fn write(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
) -> Result<String> {
    let depth = context.limits.max_nesting_depth;
    let limit = usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX);
    let width = usize::try_from(options.columns).unwrap_or_default();
    let raw_ansi = context.compat_mode().is_native();
    let renderer = RefCell::new(Renderer {
        context,
        options,
        width: width.min(limit),
        notes: Vec::new(),
        registry: None,
        padding: 0,
        table_limit_exceeded: false,
        raw_ansi,
    });
    let mut scope = if options.template.is_some() {
        meta_to_context(
            &doc.meta,
            &options.variables,
            depth,
            &mut |blocks| Ok(chomp(renderer.write_ref().blocks(blocks))),
            &mut |items| Ok(renderer.write_ref().inlines(items)),
        )?
    } else {
        Default::default()
    };
    let mut render = renderer.write_ref();
    let sections;
    let blocks = if options.number_sections {
        sections =
            weavon_core::shared::sections::make_sections(doc.blocks.clone(), true, None, depth)?;
        &sections
    } else {
        &doc.blocks
    };
    let mut body = chomp(render.blocks(blocks));
    let has_notes = !render.notes.is_empty();
    // With notes, the output ends in a line break when the last note does.
    let notes_break = render.notes.last().is_some_and(|note| note.2);
    if has_notes {
        body += blankline() + render.separator() + blankline();
        let items = std::mem::take(&mut render.notes)
            .into_iter()
            .enumerate()
            .map(|(index, (note, bare, _))| {
                let end = if bare { "." } else { ". " };
                hang(
                    5,
                    text(weavon_data::wrap_u64("  ", (index + 1) as u64, end)),
                    note,
                )
            });
        body += vsep(items);
    }
    let output = if let Some(template) = &options.template {
        let field = |name| {
            scope
                .get(name)
                .and_then(as_doc)
                .cloned()
                .unwrap_or_default()
        };
        let title = vcat([bold(field("title")), field("subtitle")]);
        let authors = match scope.get("author") {
            Some(Val::List(items)) => vcat(items.iter().filter_map(as_doc).cloned()),
            _ => field("author"),
        };
        let titleblock = vsep([title, authors, italic(field("date"))]);
        if !titleblock.is_empty() {
            let titleblock = vsep([titleblock, separator()]);
            let titleblock = if options.wrap_text == WrapOption::WrapAuto {
                cblock(render.width, titleblock)
            } else {
                titleblock
            };
            scope.insert("titleblock", Val::Simple(titleblock));
        }
        scope.insert("body", Val::Simple(body));
        let output_limit =
            usize::try_from(render.context.limits.max_output_size).unwrap_or(usize::MAX);
        let output = template.render_doc_until(&scope, limit.min(output_limit), || {
            render.context.check_deadline().is_err()
        });
        render.context.check_deadline()?;
        output.ok_or_else(super::output_limit_error)?
    } else {
        body
    };
    if render.table_limit_exceeded {
        return Err(crate::BoxError::from(crate::app_err(
            "The table needs too many padding cells.",
        )));
    }
    if output.estimated_size() > limit {
        return Err(crate::BoxError::from(crate::app_err(
            "The ANSI output exceeds the size limit.",
        )));
    }
    let breaks = if has_notes {
        notes_break
    } else {
        render.ends_with_line_break(&doc.blocks)
    };
    let output = if options.template.is_none() && breaks {
        output + literal("\n")
    } else {
        output
    };
    let output_limit = usize::try_from(render.context.limits.max_output_size).unwrap_or(usize::MAX);
    let output = output.render_ansi_limited_with_stop(
        super::columns(options),
        output_limit,
        render.context.layout_stop(),
    );
    render.context.check_deadline()?;
    output
        .ok_or_else(super::output_limit_error)
        .map_err(Into::into)
}

fn inlines_write_nothing(items: &[Inline], raw_ansi: bool) -> bool {
    items.iter().all(|item| match item {
        Inline::Str(value) => value.is_empty(),
        Inline::Emph(xs)
        | Inline::Underline(xs)
        | Inline::Strong(xs)
        | Inline::Strikeout(xs)
        | Inline::SmallCaps(xs) => inlines_write_nothing(xs, raw_ansi),
        Inline::Cite(b) => inlines_write_nothing(&b.1, raw_ansi),
        Inline::Span(b) => inlines_write_nothing(&b.1, raw_ansi),
        Inline::Math(_, tex) => tex.is_empty(),
        Inline::RawInline(b) => !raw_ansi || b.0 != FormatId::Ansi || b.1.is_empty(),
        _ => false,
    })
}

enum InlinesEnd {
    Nothing,
    WhiteSpace,
    Text { line_break_after: bool },
}

fn inlines_end(items: &[Inline], raw_ansi: bool) -> InlinesEnd {
    let mut white = false;
    let mut broken = false;
    let mut levels = vec![items.iter()];
    while let Some(level) = levels.last_mut() {
        let Some(item) = level.next_back() else {
            levels.pop();
            continue;
        };
        match item {
            Inline::Space | Inline::SoftBreak => white = true,
            Inline::LineBreak if !white && !broken => {
                return InlinesEnd::Text {
                    line_break_after: true,
                };
            }
            Inline::LineBreak => broken = true,
            Inline::Span(b) => levels.push(b.1.iter()),
            Inline::Cite(b) => levels.push(b.1.iter()),
            _ if inlines_write_nothing(std::slice::from_ref(item), raw_ansi) => {}
            _ => {
                return InlinesEnd::Text {
                    line_break_after: broken
                        || !white && inlines_end_with_line_break(std::slice::from_ref(item)),
                };
            }
        }
    }
    if white || broken {
        InlinesEnd::WhiteSpace
    } else {
        InlinesEnd::Nothing
    }
}

fn inlines_end_with_line_break(items: &[Inline]) -> bool {
    match items.last() {
        Some(Inline::LineBreak) => true,
        Some(
            Inline::Emph(xs)
            | Inline::Underline(xs)
            | Inline::Strong(xs)
            | Inline::Strikeout(xs)
            | Inline::Superscript(xs)
            | Inline::Subscript(xs)
            | Inline::SmallCaps(xs)
            | Inline::Quoted(_, xs),
        ) => inlines_end_with_line_break(xs),
        Some(Inline::Cite(b)) => inlines_end_with_line_break(&b.1),
        Some(Inline::Span(b)) => inlines_end_with_line_break(&b.1),
        _ => false,
    }
}

fn format_number(style: ListNumberStyle, start: i64, index: usize) -> String {
    let mut number = start.saturating_add(i64::try_from(index).unwrap_or(i64::MAX));
    match style {
        ListNumberStyle::LowerAlpha | ListNumberStyle::UpperAlpha => {
            let base = if style == ListNumberStyle::LowerAlpha {
                b'a'
            } else {
                b'A'
            };
            let first = ((start.max(1) - 1) % 26) as usize;
            char::from(base + ((first + index % 26) % 26) as u8).to_string()
        }
        ListNumberStyle::LowerRoman | ListNumberStyle::UpperRoman => {
            if !(0..=3999).contains(&number) {
                return "?".into();
            }
            let mut roman = String::new();
            for (value, digits) in [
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
                    roman.push_str(digits);
                    number -= value;
                }
            }
            if style == ListNumberStyle::LowerRoman {
                roman.to_ascii_lowercase()
            } else {
                roman
            }
        }
        _ => number.to_string(),
    }
}

fn as_doc(value: &Val) -> Option<&Doc> {
    if let Val::Simple(doc) = value {
        Some(doc)
    } else {
        None
    }
}

fn center(width: usize, doc: Doc) -> Doc {
    text(" ".repeat(width.saturating_sub(doc.offset()) / 2)) + doc
}

fn separator() -> Doc {
    text("────────────────────")
}

struct Renderer<'a> {
    context: &'a mut Context,
    options: &'a WriterOptions,
    width: usize,
    /// Each note's body, whether it has no text at all, and whether it ends
    /// with a line break.
    notes: Vec<(Doc, bool, bool)>,
    registry: Option<Cow<'static, weavon_highlight::Registry>>,
    padding: usize,
    table_limit_exceeded: bool,
    /// Pandoc leaves out raw `ansi` content.
    raw_ansi: bool,
}

impl Renderer<'_> {
    fn separator(&self) -> Doc {
        center(self.width, separator())
    }

    fn blocks(&mut self, blocks: &[Block]) -> Doc {
        hcat(blocks.iter().map(|block| self.block(block)))
    }

    /// Writes `blocks` without their trailing blank lines. A last quote or
    /// div is written without them directly, so the time stays linear in
    /// the depth of nested quotes, where `chomp` would walk each level again.
    fn chomped(&mut self, blocks: &[Block]) -> Doc {
        let Some((last, rest)) = blocks.split_last() else {
            return Doc::default();
        };
        self.blocks(rest)
            + match last {
                Block::BlockQuote(inner) => cr() + prefixed("│ ", self.chomped(inner)),
                Block::Div(b) => self.chomped(&b.1),
                other => chomp(self.block(other)),
            }
    }

    fn block(&mut self, block: &Block) -> Doc {
        match block {
            Block::Plain(items) => self.inlines(items) + blankline(),
            Block::Para(items) => self.inlines(items) + blankline(),
            Block::LineBlock(lines) => {
                chomp(hcat(lines.iter().map(|line| {
                    if line.is_empty() {
                        blankline()
                    } else {
                        self.inlines(line) + cr()
                    }
                }))) + blankline()
            }
            Block::Header(b) => {
                let (level, attr, items) = &**b;
                let title = self.inlines(items);
                let style = if matches!(*level, 1 | 2) {
                    bold
                } else {
                    italic
                };
                let title = if *level == 1 {
                    title.map_text(&str::to_uppercase)
                } else {
                    title
                };
                let number = if self.options.number_sections && !attr.has_class("unnumbered") {
                    attr.get("number")
                        .map_or_else(Doc::default, |number| style(text(number)) + space())
                } else {
                    Doc::default()
                };
                number + style(title) + blankline()
            }
            Block::CodeBlock(b) => {
                let (attr, code) = &**b;
                self.code_block(attr, code)
            }
            Block::BlockQuote(blocks) => cr() + prefixed("│ ", self.chomped(blocks)) + blankline(),
            Block::HorizontalRule => blankline() + text("────────────────────") + blankline(),
            Block::BulletList(items) => self.list(None, items),
            Block::OrderedList(b) => {
                let (attrs, items) = &**b;
                self.list(Some(attrs), items)
            }
            Block::DefinitionList(items) => {
                let terms: Vec<_> = items
                    .iter()
                    .map(|(term, _)| bold(self.inlines(term)))
                    .collect();
                let width = terms.iter().map(Doc::offset).max().unwrap_or(0);
                hcat(terms.into_iter().zip(items).map(|(term, (_, defs))| {
                    let defs = vsep(defs.iter().map(|def| chomp(self.blocks(def))));
                    hang(width + 1, rblock(width, term) + space(), defs) + blankline()
                }))
            }
            Block::Div(b) => {
                let (_, blocks) = &**b;
                self.blocks(blocks)
            }
            Block::Figure(b) => {
                let (_, caption, content) = &**b;
                let body = if matches!(content.as_slice(), [Block::Para(items) | Block::Plain(items)]
                    if matches!(items.as_slice(), [Inline::Image(..)]))
                {
                    text("[image]")
                } else {
                    self.blocks(content)
                };
                body + blankline() + nest(2, chomp(self.blocks(&caption.long))) + blankline()
            }
            Block::Table(table) => self.table(table),
            Block::RawBlock(b) if self.raw_ansi && b.0 == FormatId::Ansi => {
                literal(&b.1) + blankline()
            }
            Block::RawBlock(..) => Doc::default(),
        }
    }

    fn ends_with_line_break(&self, blocks: &[Block]) -> bool {
        self.last_text_ends_with_line_break(blocks).unwrap_or(false)
    }

    /// Pandoc ends the output with a line break when a last line of white
    /// space follows text.
    fn last_text_ends_with_line_break(&self, blocks: &[Block]) -> Option<bool> {
        let mut white = false;
        let mut levels = vec![blocks.iter()];
        while let Some(level) = levels.last_mut() {
            let Some(block) = level.next_back() else {
                levels.pop();
                continue;
            };
            let breaks = match block {
                Block::Div(b) => {
                    levels.push(b.1.iter());
                    continue;
                }
                Block::Header(..)
                | Block::OrderedList(..)
                | Block::DefinitionList(_)
                | Block::BlockQuote(_)
                | Block::HorizontalRule => Some(true),
                Block::CodeBlock(b) if self.highlights(&b.0) => Some(false),
                Block::CodeBlock(b) if b.1.is_empty() => None,
                Block::CodeBlock(b) if b.1.ends_with('\n') => return Some(false),
                Block::CodeBlock(_) => Some(false),
                Block::Plain(items) | Block::Para(items) => match inlines_end(items, self.raw_ansi)
                {
                    InlinesEnd::Nothing => None,
                    InlinesEnd::WhiteSpace => {
                        white = true;
                        None
                    }
                    InlinesEnd::Text { line_break_after } => Some(line_break_after),
                },
                Block::LineBlock(lines) => match lines.split_last() {
                    None => None,
                    Some((last, _)) if last.is_empty() => Some(true),
                    Some((last, rest)) => match inlines_end(last, self.raw_ansi) {
                        InlinesEnd::WhiteSpace
                            if !rest.iter().any(|line| {
                                matches!(inlines_end(line, self.raw_ansi), InlinesEnd::Text { .. })
                            }) =>
                        {
                            white = true;
                            None
                        }
                        InlinesEnd::WhiteSpace => Some(true),
                        InlinesEnd::Nothing => Some(false),
                        InlinesEnd::Text { line_break_after } => Some(line_break_after),
                    },
                },
                Block::BulletList(items) => {
                    items.last().map(|item| self.ends_with_line_break(item))
                }
                Block::Figure(b) => self
                    .last_text_ends_with_line_break(&b.1.long)
                    .or_else(|| self.last_text_ends_with_line_break(&b.2)),
                Block::Table(table) if table.col_specs.is_empty() => None,
                Block::Table(table) => Some(self.ends_with_line_break(&table.caption.long)),
                Block::RawBlock(..) => None,
            };
            if let Some(breaks) = breaks {
                return Some(breaks || white);
            }
        }
        None
    }

    fn highlights(&self, attr: &weavon_ast::Attr) -> bool {
        self.options.highlight_method != weavon_core::HighlightMethod::None
            && !attr.classes.is_empty()
            && (attr.has_class("html")
                || self
                    .registry
                    .as_deref()
                    .is_some_and(|registry| registry.lookup_classes(&attr.classes).is_some()))
    }

    fn code_block(&mut self, attr: &weavon_ast::Attr, code: &str) -> Doc {
        if !attr.classes.is_empty()
            && self.options.highlight_method != weavon_core::HighlightMethod::None
        {
            let registry = self.registry.get_or_insert_with(|| {
                super::highlight::registry(self.options).unwrap_or_else(|error| {
                    self.context
                        .report(LogMessage::CouldNotHighlight(error.to_string().into()));
                    Cow::Borrowed(weavon_highlight::Registry::embedded())
                })
            });
            match super::highlight::code(
                registry,
                attr,
                code,
                self.options,
                self.context.limits.max_nesting_depth,
            ) {
                Some(Ok(result)) => {
                    return nest(4, literal(highlighted(&result.lines, attr))) + blankline();
                }
                Some(Err(error)) => self
                    .context
                    .report(LogMessage::CouldNotHighlight(error.into())),
                None if attr.has_class("html") => {
                    return nest(4, literal(highlighted(&super::highlight::html(code), attr)))
                        + blankline();
                }
                None => {}
            }
        }
        let mut lines = Doc::default();
        for (index, line) in code.split('\n').enumerate() {
            if index > 0 {
                lines += fg(Color::Red, literal("\n"));
            }
            if !line.is_empty() {
                lines += fg(Color::Red, literal(line));
            }
        }
        nest(4, lines) + blankline()
    }

    fn list(&mut self, attrs: Option<&ListAttributes>, items: &[Vec<Block>]) -> Doc {
        let markers: Vec<_> = (0..items.len())
            .map(|index| {
                let Some(attrs) = attrs else {
                    return "•".to_owned();
                };
                let number = format_number(attrs.style, attrs.start, index);
                match attrs.delim {
                    ListNumberDelim::OneParen => weavon_data::concat2(&number, ")"),
                    ListNumberDelim::TwoParens => weavon_data::concat3("(", &number, ")"),
                    _ => weavon_data::concat2(&number, "."),
                }
            })
            .collect();
        let width = markers
            .iter()
            .map(|m| weavon_layout::real_length(m))
            .max()
            .unwrap_or(0);
        let indent = width + 1;
        hcat(items.iter().zip(markers).map(|(item, marker)| {
            let marker = rblock(width, text(marker));
            // Empty paragraphs at the start of an item leave no trace.
            let start = item
                .iter()
                .position(
                    |block| !matches!(block, Block::Plain(xs) | Block::Para(xs) if xs.is_empty()),
                )
                .unwrap_or(item.len());
            let item = &item[start..];
            let body = chomp(self.blocks(item));
            // An empty item keeps the space after a bullet but not after a number.
            let gap = if body.is_empty() {
                if attrs.is_some() {
                    Doc::default()
                } else {
                    literal(" ")
                }
            } else if matches!(item.first(), Some(Block::Plain(_) | Block::Para(_))) {
                space()
            } else {
                literal(" ")
            };
            hang(indent, marker + gap, body) + blankline()
        }))
    }

    fn table(&mut self, table: &Table) -> Doc {
        let columns = table.col_specs.len();
        if columns == 0 {
            return Doc::default();
        }
        let width = self.width.saturating_sub(columns.saturating_sub(1));
        let widths: Vec<_> = table
            .col_specs
            .iter()
            .map(|spec| match spec.width {
                ColWidth::ColWidthDefault => width.saturating_div(columns).max(1),
                ColWidth::ColWidth(fraction) => ((width as f64 * fraction) as usize).min(width),
            })
            .collect();
        let width_limit = usize::try_from(self.context.limits.max_input_size).unwrap_or(usize::MAX);
        if widths
            .iter()
            .try_fold(0usize, |sum, w| sum.checked_add(*w))
            .is_none_or(|sum| sum > width_limit)
        {
            return Doc::default();
        }
        let rule = hsep(widths.iter().map(|&width| text("─".repeat(width))));
        let mut out = Vec::new();
        let head = &table.head.rows;
        if !head.is_empty() {
            out.push(self.table_rows(head, &widths));
        }
        out.extend([rule.clone(), cr()]);
        for section in &table.bodies {
            out.push(self.table_rows(&section.head, &widths));
            out.push(self.table_rows(&section.body, &widths));
        }
        out.extend([rule, cr()]);
        if !table.foot.rows.is_empty() {
            out.push(self.table_rows(&table.foot.rows, &widths));
        }
        out.push(blankline());
        let caption = chomp(self.blocks(&table.caption.long));
        if !caption.is_empty() {
            out.extend([nest(2, caption), blankline()]);
        }
        hcat(out)
    }

    fn table_rows(&mut self, rows: &[weavon_ast::Row], widths: &[usize]) -> Doc {
        if self.table_limit_exceeded {
            return Doc::default();
        }
        let mut active = vec![0; widths.len()];
        let mut out = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let mut cells = row.cells.iter();
            let mut column = 0;
            let mut rendered = Vec::new();
            let mut last_text = 0;
            while let Some(&width) = widths.get(column) {
                if active.copy_at(column) > 0 {
                    active[column] -= 1;
                    rendered.push(lblock(width, Doc::default()));
                    column += 1;
                    self.padding = self.padding.saturating_add(1);
                } else if let Some(cell) = cells.next() {
                    let cols = usize::try_from(cell.col_span.max(1))
                        .unwrap_or(usize::MAX)
                        .min(widths.len() - column);
                    let height = usize::try_from(cell.row_span.max(1))
                        .unwrap_or(usize::MAX)
                        .min(rows.len() - i);
                    let end = active
                        .get(column..column + cols)
                        .unwrap_or_default()
                        .iter()
                        .position(|&slots| slots > 0)
                        .map_or(column + cols, |index| column + index);
                    let cols = end - column;
                    active
                        .get_mut(column..end)
                        .unwrap_or_default()
                        .fill(height - 1);
                    self.padding = self.padding.saturating_add(cols - 1);
                    let cell_width = widths
                        .get(column..end)
                        .unwrap_or_default()
                        .iter()
                        .fold(cols - 1, |sum, &width| sum.saturating_add(width));
                    let body = chomp(self.blocks(&cell.content));
                    if !body.is_empty() {
                        last_text = rendered.len() + 1;
                    }
                    rendered.push(match cell.align {
                        Alignment::AlignRight => rblock(cell_width, body),
                        Alignment::AlignCenter => cblock(cell_width, body),
                        _ => lblock(cell_width, body),
                    });
                    column = end;
                } else {
                    rendered.push(lblock(width, Doc::default()));
                    column += 1;
                    self.padding = self.padding.saturating_add(1);
                }
                if self.padding > self.context.limits.max_table_cells {
                    self.table_limit_exceeded = true;
                    return Doc::default();
                }
            }
            if last_text == 0 {
                continue;
            }
            rendered.truncate(last_text);
            let mut row = Vec::new();
            for (index, cell) in rendered.into_iter().enumerate() {
                if index > 0 {
                    row.push(vfill(" "));
                }
                row.push(cell);
            }
            out.extend([hcat(row), cr()]);
        }
        hcat(out)
    }

    fn inlines(&mut self, items: &[Inline]) -> Doc {
        hcat(items.iter().map(|item| self.inline(item)))
    }

    fn inline(&mut self, item: &Inline) -> Doc {
        match item {
            Inline::Str(value) => text(value),
            Inline::Space => space(),
            Inline::SoftBreak if self.options.wrap_text == WrapOption::WrapPreserve => cr(),
            Inline::SoftBreak => space(),
            Inline::LineBreak => cr(),
            Inline::Strong(items) => bold(self.inlines(items)),
            Inline::Emph(items) => italic(self.inlines(items)),
            Inline::Underline(items) => underlined(self.inlines(items)),
            Inline::Strikeout(items) => strikeout(self.inlines(items)),
            Inline::Subscript(items) | Inline::Superscript(items) => {
                let superscript = matches!(item, Inline::Superscript(_));
                let translated: Option<String> = items
                    .iter()
                    .map(|item| match item {
                        Inline::Str(value) => script(value, superscript),
                        _ => None,
                    })
                    .collect();
                translated.map_or_else(|| text("(") + self.inlines(items) + text(")"), text)
            }
            Inline::SmallCaps(items) => self.inlines(items),
            Inline::Span(b) => {
                let (_, items) = &**b;
                self.inlines(items)
            }
            Inline::Cite(b) => {
                let (_, items) = &**b;
                self.inlines(items)
            }
            Inline::Quoted(kind, items) => {
                let (left, right) = if *kind == QuoteType::SingleQuote {
                    ("‘", "’")
                } else {
                    ("“", "”")
                };
                text(left) + self.inlines(items) + text(right)
            }
            Inline::Code(b) => {
                let (_, code) = &**b;
                let words: Vec<&str> = code
                    .split(is_haskell_space)
                    .filter(|word| !word.is_empty())
                    .collect();
                let padded = weavon_data::concat3(" ", &words.join(" "), " ");
                bg(Color::White, fg(Color::Red, nowrap(text(padded))))
            }
            Inline::Link(b) => {
                let (_, items, target) = &**b;
                let label = self.inlines(items);
                link(&target.url, fg(Color::Cyan, underlined(label)))
            }
            Inline::Image(b) => {
                let (_, items, _) = &**b;
                text("[image: ") + self.inlines(items) + text("]")
            }
            Inline::Math(kind, tex) => {
                match weavon_math::to_inlines(*kind, tex, self.context.limits.max_nesting_depth) {
                    Ok(items) => self.inlines(&items),
                    Err(error) => {
                        self.context.report(LogMessage::CouldNotConvertTexMath(
                            tex.clone(),
                            error.detail(tex).into(),
                        ));
                        let delimiter = if *kind == MathType::DisplayMath {
                            "$$"
                        } else {
                            "$"
                        };
                        text(weavon_data::concat3(delimiter, tex, delimiter))
                    }
                }
            }
            Inline::Note(blocks) => {
                let index = self.notes.len();
                self.notes.push((Doc::default(), false, false));
                let note = chomp(self.blocks(blocks));
                // A note without any text ends at its number. White space
                // still counts as text.
                let bare =
                    note.is_empty() && weavon_core::shared::stringify_blocks(blocks).is_empty();
                let breaks = self.ends_with_line_break(blocks);
                if let Some(slot) = self.notes.get_mut(index) {
                    *slot = (note, bare, breaks);
                }
                let label = (index + 1).to_string();
                text(script(&label, true).unwrap_or(label))
            }
            Inline::RawInline(b) if self.raw_ansi && b.0 == FormatId::Ansi => literal(&b.1),
            Inline::RawInline(..) => Doc::default(),
        }
    }
}

fn script(value: &str, superscript: bool) -> Option<String> {
    const SOURCE: &str = "0123456789+-=()−";
    let translated = if superscript {
        "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾⁻"
    } else {
        "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎₋"
    };
    value
        .chars()
        .map(|c| {
            SOURCE
                .chars()
                .position(|s| s == c)
                .and_then(|index| translated.chars().nth(index))
        })
        .collect()
}

fn highlighted(lines: &[weavon_highlight::SourceLine], attr: &weavon_ast::Attr) -> String {
    const RESET: &str = "\x1b[0m";
    const BASE: &str = "\x1b[22;23;24m";
    let numbered = attr.has_class("numberLines") || attr.has_class("number-lines");
    let mut number: i64 = attr
        .get("startFrom")
        .and_then(|n| n.parse().ok())
        .unwrap_or(1);
    let mut out = weavon_data::concat3(RESET, RESET, BASE);
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if numbered {
            let _ = write!(out, "\x1b[37;22;23;24m{number}{RESET}{BASE}\t");
            number = number.saturating_add(1);
        }
        for (token, source) in line {
            let (color, bold, italic) = token_ansi(*token);
            if color == 0 {
                out.push_str(RESET);
            } else {
                let _ = write!(
                    out,
                    "\x1b[{color};{};{};24m",
                    if bold { 1 } else { 22 },
                    if italic { 3 } else { 23 }
                );
            }
            if color == 0 {
                out.push_str(BASE);
            }
            out.push_str(source);
            out.push_str(RESET);
            out.push_str(BASE);
        }
    }
    out.push_str(RESET);
    out
}

fn token_ansi(token: weavon_highlight::TokenType) -> (u8, bool, bool) {
    use weavon_highlight::TokenType::*;
    match token {
        Keyword | ControlFlow | Import => (32, true, false),
        BuiltIn | Other => (32, false, false),
        DecVal | BaseN | Float | String | Char | SpecialChar | VerbatimString => (36, false, false),
        Comment | Documentation => (90, false, true),
        Annotation | CommentVar | Information | Warning => (90, true, true),
        Function | Variable => (34, false, false),
        Constant | DataType => (31, false, false),
        Error | Alert => (31, true, false),
        Attribute | Preprocessor => (33, false, false),
        Operator => (90, false, false),
        SpecialString => (35, false, false),
        Extension | RegionMarker | Normal => (0, false, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alphabetic_markers_cycle_and_roman_markers_have_a_limit() {
        for (style, start, index, expected) in [
            (ListNumberStyle::LowerAlpha, 0, 0, "a"),
            (ListNumberStyle::LowerAlpha, 0, 1, "b"),
            (ListNumberStyle::LowerAlpha, 26, 0, "z"),
            (ListNumberStyle::LowerAlpha, 26, 1, "a"),
            (ListNumberStyle::LowerAlpha, 27, 0, "a"),
            (ListNumberStyle::UpperAlpha, 28, 0, "B"),
            (ListNumberStyle::UpperRoman, 3999, 0, "MMMCMXCIX"),
            (ListNumberStyle::UpperRoman, 4000, 0, "?"),
            (ListNumberStyle::LowerRoman, 0, 0, ""),
        ] {
            assert_eq!(format_number(style, start, index), expected);
        }
    }
}
