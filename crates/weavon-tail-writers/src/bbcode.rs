use std::cell::RefCell;
use weavon_ast::slicing::CellExt as _;

use crate::CrateResult as Result;
use weavon_ast::{
    Attr, Block, Inline, ListNumberStyle, MathType, Pandoc, QuoteType, Table, Target,
};
use weavon_core::shared::stringify;
use weavon_core::{Context, FormatId, WriterOptions};
use weavon_layout::{Doc, Parts, blankline, chomp, cr, empty, hcat, literal, space, vcat};

use super::{append_output, charge_output, check_layout, check_output};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dialect {
    Base,
    Fluxbb,
    Hubzilla,
    Phpbb,
    Steam,
    Xenforo,
}

impl Dialect {
    pub(super) fn from_name(name: &str) -> Option<Self> {
        Some(match FormatId::from_name(name) {
            Some(FormatId::Bbcode) => Self::Base,
            Some(FormatId::BbcodeFluxbb) => Self::Fluxbb,
            Some(FormatId::BbcodeHubzilla) => Self::Hubzilla,
            Some(FormatId::BbcodePhpbb) => Self::Phpbb,
            Some(FormatId::BbcodeSteam) => Self::Steam,
            Some(FormatId::BbcodeXenforo) => Self::Xenforo,
            _ => return None,
        })
    }

    fn rule(self) -> &'static str {
        match self {
            Self::Hubzilla | Self::Steam | Self::Xenforo => "[hr]",
            _ => "* * *",
        }
    }

    fn heading(self, level: i64, content: Doc) -> Doc {
        match self {
            Self::Hubzilla => tag(&weavon_data::prefix_i64("h", level), content),
            Self::Steam => tag(&weavon_data::prefix_i64("h", level.clamp(1, 3)), content),
            Self::Xenforo => pair(
                &weavon_data::prefix_i64("heading=", level),
                "heading",
                content,
            ),
            _ => match level {
                1 => tag("u", tag("b", content)),
                2 => tag("b", content),
                3 => tag("u", content),
                _ => content,
            },
        }
    }

    fn inline_code(self, text: &str) -> Doc {
        let content = literal(text);
        match self {
            Self::Hubzilla => tag("code", content),
            Self::Steam => tag("noparse", content),
            Self::Xenforo => tag("icode", content),
            _ => content,
        }
    }

    fn list(self, ordered: Option<ListNumberStyle>) -> (&'static str, &'static str) {
        match (self, ordered) {
            (Self::Hubzilla, None) => ("ul", "ul"),
            (Self::Steam, Some(_)) => ("olist", "olist"),
            (Self::Fluxbb | Self::Xenforo, Some(_)) => ("list=1", "list"),
            (_, Some(ListNumberStyle::LowerRoman)) => ("list=i", "list"),
            (_, Some(ListNumberStyle::UpperRoman)) => ("list=I", "list"),
            (_, Some(ListNumberStyle::LowerAlpha)) => ("list=a", "list"),
            (_, Some(ListNumberStyle::UpperAlpha)) => ("list=A", "list"),
            (_, Some(_)) => ("list=1", "list"),
            _ => ("list", "list"),
        }
    }
}

pub(super) fn write(
    dialect: Dialect,
    doc: &Pandoc,
    options: &WriterOptions,
    context: &Context,
) -> Result<String> {
    let renderer = RefCell::new(Renderer {
        dialect,
        notes: Vec::new(),
        limit: context.limits.max_input_size,
        note_budget: context.limits.max_input_size,
    });
    let limit = context.limits.max_input_size;
    if options.template.is_none() {
        let mut body = super::fragment_stream(context, None);
        renderer.write_ref().blocks_into(&doc.blocks, &mut body)?;
        append_notes(dialect, &mut renderer.write_ref().notes, &mut body);
        let output = super::finish_fragment(body)?;
        check_output(output.len(), limit)?;
        return Ok(output);
    }
    let mut body = renderer.write_ref().blocks(&doc.blocks)?;
    if !renderer.read_ref().notes.is_empty() {
        append_notes(dialect, &mut renderer.write_ref().notes, &mut body);
        check_layout(&body, limit)?;
    }
    let output = super::render_template_unwrapped(
        doc,
        options,
        context,
        body,
        &mut |blocks| renderer.write_ref().blocks(blocks).map_err(Into::into),
        &mut |inlines| renderer.write_ref().inlines(inlines).map_err(Into::into),
        [],
    )?;
    check_output(output.len(), context.limits.max_input_size)?;
    Ok(output)
}

fn append_notes(dialect: Dialect, notes: &mut Vec<Doc>, body: &mut impl Parts) {
    if notes.is_empty() {
        return;
    }
    body.push(blankline() + literal(dialect.rule()));
    for (index, note) in std::mem::take(notes).into_iter().enumerate() {
        body.push(
            blankline() + literal(weavon_data::wrap_u64("(", (index + 1) as u64, ") ")) + note,
        );
    }
}

fn tag(name: &str, content: Doc) -> Doc {
    pair(name, name, content)
}

fn pair(open: &str, close: &str, content: Doc) -> Doc {
    literal(weavon_data::concat3("[", open, "]"))
        + content
        + literal(weavon_data::concat3("[/", close, "]"))
}

fn has_line_break(items: &[Inline]) -> bool {
    items.iter().any(|item| match item {
        Inline::LineBreak => true,
        Inline::Emph(xs)
        | Inline::Underline(xs)
        | Inline::Strong(xs)
        | Inline::Strikeout(xs)
        | Inline::Superscript(xs)
        | Inline::Subscript(xs)
        | Inline::SmallCaps(xs)
        | Inline::Quoted(_, xs) => has_line_break(xs),
        Inline::Cite(b) => has_line_break(&b.1),
        Inline::Link(b) | Inline::Image(b) => has_line_break(&b.1),
        Inline::Span(b) => has_line_break(&b.1),
        _ => false,
    })
}

fn is_simple_cell(blocks: &[Block]) -> bool {
    match blocks {
        [] => true,
        [Block::Plain(items) | Block::Para(items)] => !has_line_break(items),
        _ => false,
    }
}

struct Renderer {
    dialect: Dialect,
    notes: Vec<Doc>,
    limit: u64,
    note_budget: u64,
}

impl Renderer {
    fn blocks(&mut self, blocks: &[Block]) -> Result<Doc> {
        let mut doc = Doc::default();
        self.blocks_into(blocks, &mut doc)?;
        check_layout(&doc, self.limit)?;
        Ok(doc)
    }

    fn blocks_into(&mut self, blocks: &[Block], out: &mut impl Parts) -> Result<()> {
        for block in blocks {
            out.push_below_blank(self.block(block)?);
        }
        Ok(())
    }

    fn block(&mut self, block: &Block) -> Result<Doc> {
        let output = match block {
            Block::Plain(items) | Block::Para(items) => return self.inlines(items),
            Block::LineBlock(lines) => {
                let mut parts = Vec::with_capacity(lines.len());
                for line in lines {
                    parts.push(self.inlines(line)?);
                }
                let doc = vcat(parts);
                check_layout(&doc, self.limit)?;
                return Ok(doc);
            }
            Block::Header(b) => {
                let (level, _, items) = &**b;
                self.dialect.heading(*level, self.inlines(items)?)
            }
            Block::CodeBlock(b) => {
                let (attr, code) = &**b;
                let language = attr
                    .classes
                    .first()
                    .filter(|_| self.dialect != Dialect::Fluxbb);
                check_output(
                    code.len()
                        .saturating_add(language.map_or(0, weavon_ast::Text::len)),
                    self.limit,
                )?;
                let open = language
                    .map_or_else(|| "code".into(), |lang| weavon_data::concat2("code=", lang));
                let code = code.strip_suffix('\n').unwrap_or(code);
                pair(&open, "code", literal(weavon_data::concat2(code, "\n")))
            }
            Block::BlockQuote(blocks) => {
                literal("[quote]") + cr() + self.blocks(blocks)? + cr() + literal("[/quote]")
            }
            Block::BulletList(items) => return self.list(None, items),
            Block::OrderedList(b) => {
                let (attr, items) = &**b;
                return self.list(Some(attr.style), items);
            }
            Block::DefinitionList(items) => return self.definitions(items),
            Block::HorizontalRule => literal(self.dialect.rule()),
            Block::Div(b) => {
                let (_, blocks) = &**b;
                return self.blocks(blocks);
            }
            Block::Figure(b) => {
                let (_, caption, blocks) = &**b;
                let a = self.blocks(blocks)?;
                let b = self.blocks(&caption.long)?;
                let doc = vcat([a, b]);
                check_layout(&doc, self.limit)?;
                return Ok(doc);
            }
            Block::Table(table) => return self.table(table),
            Block::RawBlock(b) if b.0 == FormatId::Bbcode => {
                let (_, text) = &**b;
                check_output(text.len(), self.limit)?;
                literal(text.as_str())
            }
            Block::RawBlock(..) => empty(),
        };
        check_layout(&output, self.limit)?;
        Ok(output)
    }

    fn definitions(&mut self, items: &[(Vec<Inline>, Vec<Vec<Block>>)]) -> Result<Doc> {
        let doc = if self.dialect == Dialect::Hubzilla {
            let mut parts = vec![literal("[dl terms=\"b\"]"), cr()];
            for (term, definitions) in items {
                let term = self.inlines(term)?;
                parts.extend([literal("[*= "), term, literal("]"), cr()]);
                for definition in definitions {
                    let definition = self.blocks(definition)?;
                    parts.extend([definition, cr()]);
                }
            }
            parts.push(literal("[/dl]"));
            hcat(parts)
        } else {
            let mut entries = Vec::with_capacity(items.len());
            for (term, definitions) in items {
                let term = self.inlines(term)?;
                let definitions = self.list(None, definitions)?;
                entries.push(term + cr() + definitions);
            }
            vcat(entries)
        };
        check_layout(&doc, self.limit)?;
        Ok(doc)
    }

    fn list(&mut self, ordered: Option<ListNumberStyle>, items: &[Vec<Block>]) -> Result<Doc> {
        let (open, close) = self.dialect.list(ordered);
        let mut parts = vec![literal(weavon_data::concat3("[", open, "]")), cr()];
        for item in items {
            let text = self.blocks(item)?;
            parts.extend([literal("[*]"), text, cr()]);
        }
        parts.push(literal(weavon_data::concat3("[/", close, "]")));
        let doc = hcat(parts);
        check_layout(&doc, self.limit)?;
        Ok(doc)
    }

    fn table(&mut self, table: &Table) -> Result<Doc> {
        let caption = self.blocks(&table.caption.long)?;
        if matches!(self.dialect, Dialect::Fluxbb | Dialect::Phpbb) {
            let doc = vcat([caption, literal("(TABLE)")]);
            check_layout(&doc, self.limit)?;
            return Ok(doc);
        }
        let rows = super::rows(table);
        if !rows
            .iter()
            .all(|(_, row)| row.cells.iter().all(|cell| is_simple_cell(&cell.content)))
        {
            return Ok(caption);
        }
        let mut parts = vec![literal("[table]"), cr()];
        for (head, row) in rows {
            let cell_tag = if head { "th" } else { "td" };
            parts.push(literal("[tr]"));
            for cell in &row.cells {
                let text = chomp(self.blocks(&cell.content)?);
                parts.push(tag(cell_tag, text));
            }
            parts.extend([literal("[/tr]"), cr()]);
        }
        parts.push(literal("[/table]"));
        let doc = vcat([caption, hcat(parts)]);
        check_layout(&doc, self.limit)?;
        Ok(doc)
    }

    fn inlines(&mut self, items: &[Inline]) -> Result<Doc> {
        let mut parts = Vec::with_capacity(items.len());
        for item in items {
            parts.push(self.inline(item)?);
        }
        let doc = hcat(parts);
        check_layout(&doc, self.limit)?;
        Ok(doc)
    }

    fn inline(&mut self, item: &Inline) -> Result<Doc> {
        let styled = |renderer: &mut Self, name, items: &[Inline]| {
            renderer.inlines(items).map(|doc| tag(name, doc))
        };
        let output = match item {
            Inline::Str(text) => literal(unsmart(text, self.limit)?),
            Inline::Space | Inline::SoftBreak => space(),
            Inline::LineBreak => cr(),
            Inline::Strong(items) => styled(self, "b", items)?,
            Inline::Emph(items) => styled(self, "i", items)?,
            Inline::Underline(items) => styled(self, "u", items)?,
            Inline::Strikeout(items) => styled(
                self,
                if self.dialect == Dialect::Steam {
                    "strike"
                } else {
                    "s"
                },
                items,
            )?,
            Inline::Superscript(items) | Inline::Subscript(items) | Inline::SmallCaps(items) => {
                return self.inlines(items);
            }
            Inline::Span(b) => {
                let (_, items) = &**b;
                return self.inlines(items);
            }
            Inline::Cite(b) => {
                let (_, items) = &**b;
                return self.inlines(items);
            }
            Inline::Quoted(kind, items) => {
                let quote = if *kind == QuoteType::SingleQuote {
                    "'"
                } else {
                    "\""
                };
                literal(quote) + self.inlines(items)? + literal(quote)
            }
            Inline::Code(b) => {
                let (_, text) = &**b;
                check_output(text.len(), self.limit)?;
                self.dialect.inline_code(text)
            }
            Inline::Math(MathType::DisplayMath, text) => {
                check_output(text.len(), self.limit)?;
                let open = if self.dialect == Dialect::Fluxbb {
                    "code"
                } else {
                    "code=latex"
                };
                pair(
                    open,
                    "code",
                    literal(weavon_data::concat3("$$", text, "$$\n")),
                )
            }
            Inline::Math(MathType::InlineMath, text) => {
                check_output(text.len(), self.limit)?;
                self.dialect
                    .inline_code(&weavon_data::concat3("$", text, "$"))
            }
            Inline::Link(b) => {
                let (_, items, target) = &**b;
                return self.link(items, target);
            }
            Inline::Image(b) => {
                let (attr, items, target) = &**b;
                return self.image(attr, items, target);
            }
            Inline::Note(blocks) => {
                let index = self.notes.len();
                self.notes.push(empty());
                let note = self.blocks(blocks)?;
                charge_output(
                    &mut self.note_budget,
                    note.estimated_size().saturating_add(5),
                )?;
                if let Some(slot) = self.notes.get_mut(index) {
                    *slot = note;
                }
                literal(weavon_data::wrap_u64("(", (index + 1) as u64, ")"))
            }
            Inline::RawInline(b) if b.0 == FormatId::Bbcode => {
                let (_, text) = &**b;
                check_output(text.len(), self.limit)?;
                literal(text.as_str())
            }
            Inline::RawInline(..) => empty(),
        };
        check_layout(&output, self.limit)?;
        Ok(output)
    }

    fn link(&mut self, items: &[Inline], target: &Target) -> Result<Doc> {
        let label_doc = self.inlines(items)?;
        let label = label_doc.render(None);
        let output = if let Some(address) = target.url.strip_prefix("mailto:")
            && !matches!(self.dialect, Dialect::Hubzilla | Dialect::Steam)
        {
            if label == address {
                tag("email", label_doc)
            } else {
                check_output(address.len(), self.limit)?;
                pair(&weavon_data::concat2("email=", address), "email", label_doc)
            }
        } else if label == target.url || target.url.is_empty() {
            tag("url", label_doc)
        } else {
            check_output(target.url.len(), self.limit)?;
            pair(
                &weavon_data::concat2("url=", &(target.url)),
                "url",
                label_doc,
            )
        };
        check_layout(&output, self.limit)?;
        Ok(output)
    }

    fn image(&mut self, attr: &Attr, items: &[Inline], target: &Target) -> Result<Doc> {
        if self.dialect == Dialect::Steam {
            return Ok(empty());
        }
        check_output(target.url.len(), self.limit)?;
        let alt = unsmart(&stringify(items), self.limit)?;
        let open = match self.dialect {
            Dialect::Phpbb => "img".into(),
            Dialect::Fluxbb if !alt.is_empty() => weavon_data::concat2(
                "img=",
                &(self.inlines(items)?.render(None).replace(['[', ']'], "")),
            ),
            _ => {
                let mut open = String::from("img");
                for (key, value) in [("alt", alt.as_str()), ("title", target.title.as_str())] {
                    if !value.is_empty() {
                        check_output(value.len(), self.limit)?;
                        append_output(
                            &mut open,
                            &weavon_data::concat5(" ", key, "=\"", value, "\""),
                            self.limit,
                        )?;
                    }
                }
                if self.dialect == Dialect::Xenforo
                    && let Some(width) = percent_width(attr)
                {
                    append_output(
                        &mut open,
                        &weavon_data::concat2(" width=", width),
                        self.limit,
                    )?;
                }
                open
            }
        };
        check_output(
            open.len()
                .saturating_add(target.url.len())
                .saturating_add(8),
            self.limit,
        )?;
        Ok(pair(&open, "img", literal(target.url.as_str())))
    }
}

/// Returns the last `width` of `attr` when it is a whole percent.
fn percent_width(attr: &Attr) -> Option<&str> {
    let (_, width) = attr
        .attributes
        .iter()
        .rev()
        .find(|(key, _)| key == "width")?;
    let digits = width.strip_suffix('%')?;
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(width.as_str())
}

fn unsmart(text: &str, limit: u64) -> Result<String> {
    let size = text
        .chars()
        .map(|c| match c {
            '‘' | '’' | '“' | '”' => 1,
            '–' => 2,
            _ => c.len_utf8(),
        })
        .sum();
    check_output(size, limit)?;
    Ok(text
        .replace(['‘', '’'], "'")
        .replace(['“', '”'], "\"")
        .replace('…', "...")
        .replace('–', "--")
        .replace('—', "---"))
}
