use weavon_ast::slicing::CellExt as _;

mod div;
mod escape;
mod highlight;
mod table;

use std::cell::RefCell;

use crate::CrateResult as Result;
use escape::{Start, markup};
use weavon_ast::*;
use weavon_core::Term;
use weavon_core::shared::{meta_context::meta_to_context, stringify, stringify_meta};
use weavon_core::{
    CaptionPosition, Context, Error, Extension, FormatId, HighlightMethod, LogMessage, WrapOption,
    WriterOptions,
};
use weavon_layout::{
    Doc, Parts, Stream, blankline, cr, empty, hang, hcat, literal, nest, nowrap, space,
};
use weavon_templates::Val;

pub(super) fn write(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
) -> Result<String> {
    let depth = context.limits.max_nesting_depth;
    let native = options.native_features || context.compat_mode().is_native();
    let writer = RefCell::new(Renderer {
        options,
        context,
        depth,
        native,
        highlight: None,
        csl: Attr::default(),
    });
    let width = (options.wrap_text == WrapOption::WrapAuto)
        .then(|| usize::try_from(options.columns).ok())
        .flatten();
    let Some(template) = &options.template else {
        let mut stream = Stream::new(width);
        let last = writer
            .write_ref()
            .block_layout_into(&doc.blocks, depth, &mut stream)?;
        let mut text = stream.finish();
        if last.is_some_and(fragment_has_line) && !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        if native
            && let Some(dir) = options
                .variables
                .0
                .get("dir")
                .and_then(|val| match val {
                    Val::Simple(doc) => Some(doc.render(None)),
                    _ => None,
                })
                .or_else(|| {
                    doc.meta
                        .0
                        .get("dir")
                        .map(|v| stringify_meta(v).into_string())
                })
                .as_deref()
                .and_then(typst_direction)
        {
            let mut out = weavon_data::concat3("#set text(dir: ", dir, ")\n");
            if !text.is_empty() {
                out.push('\n');
                out.push_str(&text);
            }
            return Ok(out);
        }
        return Ok(text);
    };
    let (body, _) = writer.write_ref().block_layout(&doc.blocks, depth)?;
    let mut vars = meta_to_context(
        &doc.meta,
        &options.variables,
        depth,
        &mut |blocks| (writer.write_ref().blocks(blocks, depth)).map_err(Into::into),
        &mut |inlines| (writer.write_ref().inlines(inlines, depth)).map_err(Into::into),
    )?;
    let writer = writer.into_inner();
    let lang = match vars.get("lang") {
        Some(Val::Simple(lang)) => Some(lang.render(None)),
        _ => None,
    };
    if let Some(lang) = &lang {
        let mut parts = lang.split('-');
        if let Some(primary) = parts.next() {
            vars.insert("lang", primary);
        }
        if let Some(region) = parts.find(|part| {
            part.len() == 2 || part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit())
        }) {
            vars.0
                .entry("region".into())
                .or_insert_with(|| Val::text(region.to_ascii_uppercase()));
        }
    }
    if native
        && let Some(Val::Simple(dir)) = vars.get("dir")
        && let Some(dir) = typst_direction(&dir.render(None))
    {
        let rule = Val::text(weavon_data::concat3("#set text(dir: ", dir, ")"));
        match vars.0.get_mut("header-includes") {
            Some(Val::List(items)) => items.insert(0, rule),
            Some(existing) => {
                let prev = std::mem::replace(existing, Val::List(Vec::new()));
                *existing = Val::List(vec![rule, prev]);
            }
            None => {
                vars.insert("header-includes", Val::List(vec![rule]));
            }
        }
    }
    let mut default = |key: &str, value: Val| {
        vars.0.entry(key.into()).or_insert(value);
    };
    default(
        "smart",
        Val::Bool(options.extensions.contains(Extension::Smart)),
    );
    default(
        "citations",
        Val::Bool(options.extensions.contains(Extension::Citations)),
    );
    default("toc", Val::Bool(options.table_of_contents));
    default("toc-depth", Val::text(options.toc_depth.to_string()));
    default(
        "abstract-title",
        Val::text(writer.context.term(Term::Abstract)),
    );
    default("page-numbering", Val::text("1"));
    if options.number_sections {
        default("section-numbering", Val::text("1.1.1.1.1"));
    }
    for (key, position) in [
        ("figure-caption-position", options.figure_caption_position),
        ("table-caption-position", options.table_caption_position),
    ] {
        default(
            key,
            Val::text(match position {
                CaptionPosition::CaptionAbove => "top",
                CaptionPosition::CaptionBelow => "bottom",
            }),
        );
    }
    if !writer.csl.is_empty() {
        default("csl-settings", Val::Bool(true));
        if writer.csl.has_class("hanging-indent") {
            default("csl-hanging-indent", Val::text("1.5em"));
        }
        if let Some(spacing) = writer.csl.get("entry-spacing") {
            default(
                "csl-entry-spacing",
                Val::text(weavon_data::concat2(spacing, "em")),
            );
        }
    }
    if let Some((style, _)) = writer.highlight {
        default(
            "highlighting-definitions",
            Val::text(highlight::definitions(&style)),
        );
    }
    if let Some(MetaValue::MetaInlines(inlines)) = doc.meta.0.get("nocite") {
        let mut ids = Vec::new();
        for inline in inlines {
            if let Inline::Cite(b) = inline {
                let (citations, _) = &**b;
                for citation in citations {
                    if citation.id == "*" {
                        default("full-bibliography", Val::Bool(true));
                    } else {
                        ids.push(Val::text(citation.id.as_str()));
                    }
                }
            }
        }
        default("nocite-ids", Val::List(ids));
    }
    vars.insert("body", Val::Simple(body));
    (context.render_template_owned(template, vars, width)).map_err(Into::into)
}

/// Where an inline is in its list.
#[derive(Clone, Copy)]
struct Position {
    start: Option<Start>,
    /// True when the inline before it is not a space or a line break.
    attached: bool,
}

struct Renderer<'a> {
    options: &'a WriterOptions,
    context: &'a mut Context,
    depth: usize,
    native: bool,
    highlight: Option<(weavon_highlight::Style, Option<weavon_highlight::Registry>)>,
    csl: Attr,
}

impl Renderer<'_> {
    fn blocks(&mut self, blocks: &[Block], depth: usize) -> Result<Doc> {
        self.block_layout(blocks, depth).map(|(body, _)| body)
    }

    /// Like [`Self::blocks`], but keeps the break that follows the last
    /// block, as Pandoc does inside a table cell: a line break after a
    /// heading without a label, and a blank line after a block that is not
    /// inline text, raw Typst, a div or a heading.
    fn cell_blocks(&mut self, blocks: &[Block], depth: usize) -> Result<Doc> {
        let (body, mut last) = self.block_layout(blocks, depth)?;
        // A section ends like its last block, unless that block is the
        // heading that takes the label of the div.
        while let Some(Block::Div(b)) = last
            && div::is_section(&b.1)
            && (b.0.id.is_empty() || b.1.len() > 1)
        {
            last = b.1.last();
        }
        Ok(match last {
            None | Some(Block::Plain(_) | Block::RawBlock(..) | Block::Div(..)) => body,
            Some(Block::Header(b)) if block_label(&b.1).is_empty() => hcat([body, cr()]),
            Some(Block::Header(..)) => body,
            Some(_) => hcat([body, blankline()]),
        })
    }

    fn block_layout<'a>(
        &mut self,
        blocks: &'a [Block],
        depth: usize,
    ) -> Result<(Doc, Option<&'a Block>)> {
        let mut body = empty();
        let last = self.block_layout_into(blocks, depth, &mut body)?;
        Ok((body, last))
    }

    fn block_layout_into<'a>(
        &mut self,
        blocks: &'a [Block],
        depth: usize,
        out: &mut impl Parts,
    ) -> Result<Option<&'a Block>> {
        check_depth(depth)?;
        let mut previous: Option<&Block> = None;
        // Like Pandoc, an empty paragraph keeps its blank line before the next block.
        let mut gap = false;
        for block in blocks {
            let rendered = self.block(block, depth - 1)?;
            if rendered.is_empty() {
                if matches!(block, Block::Para(_)) {
                    gap = true;
                    previous = Some(block);
                }
                continue;
            }
            if std::mem::take(&mut gap) {
                out.push(blankline());
            }
            if let Some(prior) = previous {
                out.push(
                    if matches!(prior, Block::Plain(_) | Block::Header(..) | Block::Div(..))
                        || matches!(prior, Block::RawBlock(..))
                        || matches!(prior, Block::CodeBlock(..))
                            && matches!(block, Block::CodeBlock(..))
                            && matches!(self.options.highlight_method, HighlightMethod::Style(_))
                    {
                        cr()
                    } else {
                        blankline()
                    },
                );
            }
            out.push(rendered);
            previous = Some(block);
        }
        Ok(previous)
    }

    fn block(&mut self, block: &Block, depth: usize) -> Result<Doc> {
        Ok(match block {
            Block::Plain(inlines) | Block::Para(inlines) => self.inlines(inlines, depth)?,
            Block::LineBlock(lines) => {
                let mut docs = Vec::new();
                for (index, line) in lines.iter().enumerate() {
                    let start = if index == 0 {
                        Start::Markup
                    } else {
                        docs.extend([space(), literal("\\"), space()]);
                        Start::LineBlockBreak
                    };
                    docs.push(self.inline_run(line, depth, start)?);
                }
                hcat(docs)
            }
            Block::HorizontalRule => blankline() + literal("#divider()"),
            Block::RawBlock(b) if b.0.0 == FormatId::Typst => literal(&b.1),
            Block::RawBlock(..) => empty(),
            Block::Header(b) => {
                let (level, attr, inlines) = &**b;
                let level = (*level).max(1);
                let title = self.inlines(inlines, depth)?;
                let heading =
                    if attr.has_class("unnumbered") || attr.has_class("unlisted") || level > 128 {
                        let outlined = if attr.has_class("unlisted") {
                            ", outlined: false"
                        } else {
                            ""
                        };
                        let numbered = if attr.has_class("unnumbered") {
                            ", numbering: none"
                        } else {
                            ""
                        };
                        surround(
                            weavon_data::concat5(
                                "#heading(level: ",
                                &weavon_data::i64_str(level),
                                outlined,
                                numbered,
                                ")[",
                            ),
                            title,
                            "]",
                        )
                    } else {
                        hcat([
                            literal(weavon_data::concat2(&("=".repeat(level as usize)), " ")),
                            nowrap(title),
                        ])
                    };
                heading.above(literal(block_label(attr)))
            }
            Block::BlockQuote(blocks) => {
                let body = self.blocks(blocks, depth)?;
                let end = if body.is_empty() { "]" } else { "\n]" };
                surround("#quote(block: true)[\n", body, end)
            }
            Block::CodeBlock(b) => {
                let (attr, text) = &**b;
                self.code(attr, text, true)?
            }
            Block::BulletList(items) => self.list("- ", items, depth)?,
            Block::OrderedList(b) => {
                let (attr, items) = &**b;
                let body = self.list("+ ", items, depth)?;
                if attr.start == 1
                    && matches!(
                        attr.style,
                        ListNumberStyle::DefaultStyle | ListNumberStyle::Decimal
                    )
                    && matches!(
                        attr.delim,
                        ListNumberDelim::DefaultDelim | ListNumberDelim::Period
                    )
                {
                    body
                } else {
                    let number = match attr.style {
                        ListNumberStyle::LowerAlpha => "a",
                        ListNumberStyle::UpperAlpha => "A",
                        ListNumberStyle::LowerRoman => "i",
                        ListNumberStyle::UpperRoman => "I",
                        _ => "1",
                    };
                    let pattern = match attr.delim {
                        ListNumberDelim::TwoParens => weavon_data::concat3("(", number, ")"),
                        ListNumberDelim::OneParen => weavon_data::concat2(number, ")"),
                        _ => weavon_data::concat2(number, "."),
                    };
                    surround(
                        weavon_data::concat5(
                            "#block[\n#set enum(numbering: \"",
                            &pattern,
                            "\", start: ",
                            &weavon_data::i64_str(attr.start),
                            ")\n",
                        ),
                        body,
                        "\n]",
                    )
                }
            }
            Block::DefinitionList(items) => {
                let loose = !tight(items.iter().flat_map(|(_, d)| d));
                let mut docs = Vec::new();
                for (term, definitions) in items {
                    if !docs.is_empty() {
                        docs.push(if loose { blankline() } else { cr() });
                    }
                    let term = self.inlines(term, depth)?;
                    let mut bodies = Vec::with_capacity(definitions.len());
                    for b in definitions {
                        bodies.push(self.blocks(b, depth)?);
                    }
                    let body = weavon_layout::vsep(bodies);
                    let end = if body.is_empty() { "]" } else { "\n]" };
                    let wrapped = if let [definition] = definitions.as_slice() {
                        !matches!(definition.as_slice(), [Block::Plain(_)])
                    } else {
                        true
                    };
                    docs.push(hcat([
                        literal("/ "),
                        term,
                        literal(": "),
                        if wrapped {
                            surround("#block[\n", body, end)
                        } else {
                            body
                        },
                    ]));
                }
                hcat(docs)
            }
            Block::Div(b) => self.div(&b.0, &b.1, depth)?,
            Block::Figure(b) => {
                let (attr, caption, blocks) = &**b;
                let content = match blocks.as_slice() {
                    [Block::Plain(inlines) | Block::Para(inlines)]
                        if matches!(inlines.as_slice(), [Inline::Image(..)]) =>
                    {
                        if let [Inline::Image(b)] = inlines.as_slice() {
                            let (image, alt, target) = &**b;
                            literal(self.image(image, alt, target))
                        } else {
                            empty()
                        }
                    }
                    // Pandoc indents the body and `]`, and ends it like a cell.
                    _ => literal("[") + nest(2, self.cell_blocks(blocks, depth)? + literal("]")),
                };
                let caption = self.blocks(&caption.long, depth)?;
                hcat([
                    literal("#figure("),
                    content,
                    literal(",\n  caption: ["),
                    cr(),
                    nest(4, caption),
                    cr(),
                    literal("  ]\n)"),
                ])
                .above(literal(label(&attr.id, true)))
            }
            Block::Table(table) => self.table(table, depth)?,
        })
    }

    fn list(&mut self, marker: &str, items: &[Vec<Block>], depth: usize) -> Result<Doc> {
        let loose = !tight(items);
        let mut docs = Vec::new();
        for item in items {
            if !docs.is_empty() {
                docs.push(if loose { blankline() } else { cr() });
            }
            let item = self.blocks(item, depth)?;
            if item.is_empty() {
                docs.push(literal(marker.trim_end()));
            } else {
                docs.push(hang(marker.len(), literal(marker), item));
            }
        }
        Ok(hcat(docs))
    }

    fn inlines(&mut self, inlines: &[Inline], depth: usize) -> Result<Doc> {
        self.inline_run(inlines, depth, Start::Markup)
    }

    fn inline_run(&mut self, inlines: &[Inline], depth: usize, start: Start) -> Result<Doc> {
        check_depth(depth)?;
        let mut docs = Vec::with_capacity(inlines.len());
        for (index, inline) in inlines.iter().enumerate() {
            let east_asian = self.options.extensions.contains(Extension::EastAsianLineBreaks) &&
                index.checked_sub(1).and_then(|i| inlines.get(i)).is_some_and(|i| matches!(i, Inline::Str(s) if s.chars().next_back().is_some_and(east_asian))) &&
                inlines.get(index + 1).is_some_and(|i| matches!(i, Inline::Str(s) if s.chars().next().is_some_and(east_asian)));
            docs.push(
                if matches!(inline, Inline::SoftBreak)
                    && east_asian
                    && self.options.wrap_text != WrapOption::WrapPreserve
                {
                    empty()
                } else {
                    let attached = index.checked_sub(1).is_some_and(|previous| {
                        !matches!(
                            inlines[previous],
                            Inline::Space | Inline::SoftBreak | Inline::LineBreak
                        )
                    });
                    let position = Position {
                        start: (index == 0).then_some(start),
                        attached,
                    };
                    self.inline(inline, position, depth - 1)?
                },
            );
        }
        Ok(hcat(docs))
    }

    fn inline(&mut self, inline: &Inline, position: Position, depth: usize) -> Result<Doc> {
        let Position { start, attached } = position;
        let smart = self.options.extensions.contains(Extension::Smart);
        let mut mark = |name, body: &[Inline]| -> Result<Doc> {
            Ok(surround(
                weavon_data::concat3("#", name, "["),
                self.inline_run(body, depth, Start::Mark)?,
                "]",
            ))
        };
        Ok(match inline {
            Inline::Emph(xs) => mark("emph", xs)?,
            Inline::Strong(xs) => mark("strong", xs)?,
            Inline::Underline(xs) => mark("underline", xs)?,
            Inline::Strikeout(xs) => mark("strike", xs)?,
            Inline::Superscript(xs) => mark("super", xs)?,
            Inline::Subscript(xs) => mark("sub", xs)?,
            Inline::SmallCaps(xs) => mark("smallcaps", xs)?,
            Inline::Str(text) => {
                let doc = markup(text, smart, start);
                if attached && text.starts_with('(') {
                    literal("\\") + doc
                } else {
                    doc
                }
            }
            Inline::Space => space(),
            Inline::SoftBreak if self.options.wrap_text == WrapOption::WrapPreserve => cr(),
            Inline::SoftBreak => space(),
            Inline::LineBreak => hcat([space(), literal("\\"), space()]),
            Inline::Code(b) => {
                let (attr, text) = &**b;
                self.code(attr, text, false)?
            }
            Inline::RawInline(b) if b.0.0 == FormatId::Typst => literal(&b.1),
            Inline::RawInline(..) => empty(),
            Inline::Quoted(kind, inlines) => {
                let (open, close) = match (smart, kind) {
                    (true, QuoteType::SingleQuote) => ("'", "'"),
                    (true, QuoteType::DoubleQuote) => ("\"", "\""),
                    (false, QuoteType::SingleQuote) => ("‘", "’"),
                    (false, QuoteType::DoubleQuote) => ("“", "”"),
                };
                surround(open, self.inlines(inlines, depth)?, close)
            }
            Inline::Math(kind, tex) => match weavon_math::to_typst(*kind, tex, self.depth) {
                Ok(text) if *kind == MathType::DisplayMath => {
                    let anchor = equation_label(tex).map_or_else(String::new, |id| label(id, true));
                    literal(weavon_data::concat4("$ ", &text, " $", &anchor))
                }
                Ok(text) => literal(weavon_data::concat3("$", &text, "$")),
                Err(error) => {
                    self.context.report(LogMessage::CouldNotConvertTexMath(
                        tex.clone(),
                        weavon_core::shared::text_owned(error.detail(tex)),
                    ));
                    let marker = if *kind == MathType::DisplayMath {
                        "$$"
                    } else {
                        "$"
                    };
                    markup(&weavon_data::concat3(marker, tex, marker), smart, start)
                }
            },
            Inline::Link(b) => {
                let (_, inlines, target) = &**b;
                self.link(inlines, target, depth)?
            }
            Inline::Image(b) => {
                let (attr, alt, target) = &**b;
                literal(weavon_data::concat3(
                    "#box(",
                    &(self.image(attr, alt, target)),
                    ")",
                ))
            }
            Inline::Note(blocks) => surround("#footnote[", self.blocks(blocks, depth)?, "]"),
            Inline::Span(b) => {
                let (attr, inlines) = &**b;
                self.span(attr, inlines, start, depth)?
            }
            Inline::Cite(b) if self.options.extensions.contains(Extension::Citations) => {
                let (citations, _) = &**b;
                self.citations(citations, depth)?
            }
            Inline::Cite(b) => {
                let (_, inlines) = &**b;
                self.inline_run(inlines, depth, Start::through(start))?
            }
        })
    }

    fn link(&mut self, inlines: &[Inline], target: &Target, depth: usize) -> Result<Doc> {
        let url = &target.url;
        let destination = if let Some(id) = url.strip_prefix('#') {
            let id = decode_percent(id, false).unwrap_or_default();
            label(&String::from_utf8_lossy(&id), false)
        } else {
            quoted(url)
        };
        // Typst needs a body for a link to a label, so native mode keeps the body.
        Ok(
            if matches!(inlines, [Inline::Str(text)] if text == url)
                && (!self.native || !url.starts_with('#'))
            {
                literal(weavon_data::concat3("#link(", &destination, ")"))
            } else {
                surround(
                    weavon_data::concat3("#link(", &destination, ")["),
                    weavon_layout::nowrap(self.inlines(inlines, depth)?),
                    "]",
                )
            },
        )
    }

    fn span(
        &mut self,
        attr: &Attr,
        inlines: &[Inline],
        start: Option<Start>,
        depth: usize,
    ) -> Result<Doc> {
        let (params, rules) = properties(attr, attr.get("lang"), self.native);
        let text_params = rules
            .strip_prefix("#set text(")
            .and_then(|s| s.strip_suffix(");"))
            .unwrap_or("");
        let args = params
            .iter()
            .map(String::as_str)
            .chain([text_params])
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let mark = attr.has_class("mark");
        let inner = if attr.id.is_empty() && !mark && args.is_empty() {
            Start::through(start)
        } else {
            Start::Markup
        };
        let mut body = self.inline_run(inlines, depth, inner)?;
        if mark {
            body = surround("#highlight[", body, "]");
        }
        if !args.is_empty() {
            body = surround(weavon_data::concat3("#text(", &args, ")["), body, "]");
        }
        Ok(if attr.id.is_empty() {
            body
        } else if start.is_some() || self.options.native_features {
            // A zero-width space keeps the label on the span and not on the
            // element before it. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes it only for the first
            // inline of a list.
            surround("\u{200b}", body, label(&attr.id, true))
        } else {
            surround("", body, label(&attr.id, true))
        })
    }

    fn citations(&mut self, citations: &[Citation], depth: usize) -> Result<Doc> {
        let mut docs = Vec::new();
        for cite in citations {
            let id = &cite.id;
            let suffix = match cite.suffix.as_slice() {
                [Inline::Str(comma), Inline::Space, tail @ ..] if comma == "," => tail,
                [Inline::Str(comma), tail @ ..] if comma == "," => tail,
                rest => rest,
            };
            let body = self.inlines(suffix, depth)?;
            let mode = match cite.mode {
                CitationMode::NormalCitation => "",
                CitationMode::AuthorInText => ", form: \"prose\"",
                CitationMode::SuppressAuthor => ", form: \"year\"",
            };
            let doc = if mode.is_empty() && valid_label(id) {
                if body.is_empty() {
                    literal(weavon_data::concat2("@", id))
                } else {
                    surround(weavon_data::concat3("@", id, "["), body, "]")
                }
            } else {
                let head = weavon_data::concat3("#cite(", &(label(id, false)), mode);
                let doc = if body.is_empty() {
                    literal(weavon_data::concat2(&head, ")"))
                } else {
                    surround(weavon_data::concat2(&head, ", supplement: ["), body, "])")
                };
                if cite.mode == CitationMode::SuppressAuthor {
                    surround("(", doc, ")")
                } else {
                    doc
                }
            };
            docs.push(doc);
        }
        Ok(hcat(docs))
    }

    fn image(&self, attr: &Attr, alt: &[Inline], target: &Target) -> String {
        let mut args = vec![image_source(&target.url)];
        for name in ["height", "width"] {
            if let Some(value) = attr.get(name).and_then(|s| dimension(s, self.options.dpi)) {
                args.push(weavon_data::concat3(name, ": ", &value));
            }
        }
        let alt = attr
            .get("alt")
            .map(str::to_owned)
            .unwrap_or_else(|| (stringify(alt)).into_string());
        if !alt.is_empty() {
            args.push(weavon_data::concat2("alt: ", &(quoted(&alt))));
        }
        weavon_data::concat3("image(", &(args.join(", ")), ")")
    }
}

fn fragment_has_line(block: &Block) -> bool {
    match block {
        Block::Plain(_) | Block::RawBlock(..) => false,
        Block::Div(b) => {
            let (attr, _) = &**b;
            attr.get("typst-label").unwrap_or(&attr.id).is_empty()
        }
        Block::Header(b) => {
            let (_, attr, _) = &**b;
            attr.get("typst-label").unwrap_or(&attr.id).is_empty()
        }
        Block::Figure(b) => {
            let (attr, ..) = &**b;
            attr.id.is_empty()
        }
        Block::Table(table) => table.attr.id.is_empty(),
        _ => true,
    }
}

/// Pandoc writes a list without blank lines when each item is empty or
/// starts with text or with such a list.
fn tight<'a>(items: impl IntoIterator<Item = &'a Vec<Block>>) -> bool {
    let mut pending: Vec<&Vec<Block>> = items.into_iter().collect();
    while let Some(item) = pending.pop() {
        match item.first() {
            None | Some(Block::Plain(_)) => {}
            Some(Block::BulletList(items)) => pending.extend(items),
            Some(Block::OrderedList(b)) => pending.extend(&b.1),
            Some(_) => return false,
        }
    }
    true
}

fn check_depth(depth: usize) -> Result<()> {
    if depth == 0 {
        Err(crate::BoxError::from(Error::App(
            weavon_core::shared::text_from("The Typst document is nested too deeply."),
        )))
    } else {
        Ok(())
    }
}

fn surround(start: impl Into<String>, doc: Doc, end: impl Into<String>) -> Doc {
    surround_inner(start.into(), doc, end.into())
}

#[inline(never)]
fn surround_inner(start: String, doc: Doc, end: String) -> Doc {
    hcat([literal(start), doc, literal(end)])
}

fn valid_label(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-:.".contains(&b))
}

fn label(id: &str, markup: bool) -> String {
    if id.is_empty() && markup {
        String::new()
    } else if valid_label(id) {
        weavon_data::concat3("<", id, ">")
    } else {
        weavon_data::concat4(if markup { "#" } else { "" }, "label(", &(quoted(id)), ")")
    }
}

fn block_label(attr: &Attr) -> String {
    label(attr.get("typst-label").unwrap_or(&attr.id), true)
}

fn equation_label(tex: &str) -> Option<&str> {
    // The math parser skips labels. Recover the first label for the anchor.
    let (_, group) = tex.split_once("\\label{")?;
    let (id, _) = group.split_once('}')?;
    Some(id)
}

fn quoted(text: &str) -> String {
    weavon_data::concat3(
        "\"",
        &(text.replace('\\', "\\\\").replace('"', "\\\"")),
        "\"",
    )
}

fn typst_direction(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "rtl" => Some("rtl"),
        "ltr" => Some("ltr"),
        _ => None,
    }
}

fn properties(attr: &Attr, lang: Option<&str>, native: bool) -> (Vec<String>, String) {
    let mut params = Vec::new();
    let mut text = Vec::new();
    let mut has_explicit_dir = false;
    if let Some(lang) = lang
        .and_then(|lang| lang.split('-').next())
        .filter(|lang| !lang.is_empty())
    {
        text.push(weavon_data::concat2("lang: ", &(quoted(lang))));
    }
    for (key, value) in &attr.attributes {
        if let Some(name) = key.strip_prefix("typst:text:") {
            if name == "dir" {
                has_explicit_dir = true;
            }
            text.push(weavon_data::concat3(name, ": ", value));
        } else if !key.starts_with("typst:figure:")
            && let Some(name) = key.strip_prefix("typst:")
        {
            params.push(weavon_data::concat3(name, ": ", value));
        }
    }
    if native
        && !has_explicit_dir
        && let Some(dir) = attr.get("dir").and_then(typst_direction)
    {
        text.push(weavon_data::concat2("dir: ", dir));
    }
    (
        params,
        if text.is_empty() {
            String::new()
        } else {
            weavon_data::concat3("#set text(", &(text.join(", ")), ");")
        },
    )
}

fn dimension(text: &str, dpi: i64) -> Option<String> {
    let text = text.trim();
    let end = text
        .find(|c: char| c.is_ascii_alphabetic() || c == '%')
        .unwrap_or(text.len());
    let value: f64 = weavon_core::shared::str_to(text, end).trim().parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    Some(match weavon_core::shared::str_from(text, end) {
        "pt" | "mm" | "cm" | "in" | "em" => {
            format!("{value}{}", weavon_core::shared::str_from(text, end))
        }
        "%" => format!("{value:?}%"),
        "px" | "" if dpi > 0 => weavon_data::concat2(
            format!("{:.5}", value / dpi as f64)
                .trim_end_matches('0')
                .trim_end_matches('.'),
            "in",
        ),
        _ => return None,
    })
}

fn image_source(url: &str) -> String {
    let Some((header, data)) = url.strip_prefix("data:").and_then(|s| s.split_once(',')) else {
        return quoted(&weavon_core::shared::percent_decode(url));
    };
    let Some(mut bytes) = decode_percent(data, true) else {
        return quoted(url);
    };
    if header.ends_with(";base64") {
        let mut decoded = Vec::new();
        let mut bits = 0u32;
        let mut count = 0;
        for byte in bytes {
            let value = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => break,
                b if b.is_ascii_whitespace() => continue,
                _ => return quoted(url),
            };
            bits = (bits << 6) | u32::from(value);
            count += 6;
            if count >= 8 {
                count -= 8;
                decoded.push((bits >> count) as u8);
            }
        }
        bytes = decoded;
    }
    if header.starts_with("image/svg+xml")
        && let Ok(svg) = std::str::from_utf8(&bytes)
    {
        return weavon_data::concat3("bytes(", &(quoted(svg)), ")");
    }
    let numbers = bytes
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let comma = if bytes.len() == 1 { "," } else { "" };
    weavon_data::concat4("bytes((", &numbers, comma, "))")
}

fn decode_percent(input: &str, strict: bool) -> Option<Vec<u8>> {
    let hex = |b: u8| char::from(b).to_digit(16).map(|n| n as u8);
    let mut bytes = Vec::with_capacity(input.len());
    let mut remaining = input.as_bytes();
    while let [byte, rest @ ..] = remaining {
        if let b'%' = byte {
            if let [a, b, tail @ ..] = rest
                && let (Some(a), Some(b)) = (hex(*a), hex(*b))
            {
                bytes.push(a * 16 + b);
                remaining = tail;
                continue;
            }
            if strict {
                return None;
            }
        }
        bytes.push(*byte);
        remaining = rest;
    }
    Some(bytes)
}

pub(super) fn east_asian(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3ffff}')
}
