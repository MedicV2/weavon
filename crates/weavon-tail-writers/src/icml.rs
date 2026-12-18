use std::cell::RefCell;
use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::SliceExt as _;

use crate::CrateResult as Result;
use weavon_ast::{
    Alignment, Attr, Block, Inline, ListAttributes, ListNumberStyle, Pandoc, QuoteType,
    SortCold as _, Table,
};
use weavon_core::shared::{meta_context::meta_to_context, sections::make_sections};
use weavon_core::{Context, FormatId, LogMessage, WriterOptions};
use weavon_layout::literal;
use weavon_templates::Val;

use super::{append_output, charge_output, check_output, join_two, push_joined};

mod images;
mod styles;

use styles::{character_style, paragraph_style};

const NORMAL: &str = "$ID/NormalCharacterStyle";
const BASE: &str = "$ID/NormalParagraphStyle";
const PARAGRAPH_BREAK: &str = "\n<Br />\n";
const STYLE_NAMES: [&str; 9] = [
    "Bold",
    "Code",
    "Italic",
    "Link",
    "SmallCaps",
    "Strikeout",
    "Subscript",
    "Superscript",
    "Underline",
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Style(u16);

impl Style {
    fn with(self, index: usize) -> Self {
        Self(self.0 | (1 << index))
    }

    fn name(self) -> String {
        STYLE_NAMES
            .into_iter()
            .enumerate()
            .filter_map(|(i, name)| (self.with(i) == self).then_some(name))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub(super) fn write(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
) -> Result<String> {
    let limits = context.limits;
    let depth = limits.max_nesting_depth;
    let sections = make_sections(doc.blocks.clone(), false, None, depth)?;
    let mut state = Renderer {
        context,
        options,
        paragraphs: Vec::new(),
        characters: Vec::new(),
        links: Vec::new(),
        link_budget: limits.max_input_size,
        objects: Vec::new(),
    };
    let body = state.blocks(&sections, "")?;
    let Some(template) = options.template.as_ref() else {
        return Ok(body);
    };
    let limit = limits.max_input_size;
    let mut par_list: Vec<&str> = state.paragraphs.iter().map(String::as_str).collect();
    par_list.sort_cold();
    par_list.dedup();
    let mut paragraph_styles = String::new();
    let mut first = true;
    for style in par_list {
        push_joined(
            &mut paragraph_styles,
            &mut first,
            &paragraph_style(style),
            "\n",
            limit,
            false,
        )?;
    }
    let mut char_list: Vec<&str> = state.characters.iter().map(String::as_str).collect();
    char_list.sort_cold();
    char_list.dedup();
    let mut character_styles = String::new();
    let mut first = true;
    for style in char_list {
        push_joined(
            &mut character_styles,
            &mut first,
            &character_style(style),
            "\n",
            limit,
            false,
        )?;
    }
    let hyperlinks = state.hyperlinks()?;
    let mut obj_list: Vec<&str> = state.objects.iter().map(String::as_str).collect();
    obj_list.sort_cold();
    obj_list.dedup();
    let mut objects = String::new();
    let mut first = true;
    for style in obj_list {
        let name = xml(style);
        let entry = weavon_data::concat5(
            "<ObjectStyle Self=\"ObjectStyle/",
            &name,
            "\" Name=\"",
            &name,
            "\">\n  <Properties>\n    <BasedOn type=\"string\">$ID/None</BasedOn>\n  </Properties>\n</ObjectStyle>",
        );
        push_joined(&mut objects, &mut first, &entry, "\n", limit, false)?;
    }
    let state = RefCell::new(state);
    let mut scope = meta_to_context(
        &doc.meta,
        &options.variables,
        depth,
        &mut |blocks| (state.write_ref().blocks(blocks, "").map(literal)).map_err(Into::into),
        &mut |inlines| {
            (state.write_ref().inline_fragment(inlines).map(literal)).map_err(Into::into)
        },
    )?;
    super::set_template_defaults(
        &mut scope,
        [
            ("parStyles", Val::text(paragraph_styles)),
            ("charStyles", Val::text(character_styles)),
            ("hyperlinks", Val::text(hyperlinks)),
            ("objectStyles", Val::text(objects)),
        ],
    );
    scope.insert("body", Val::Simple(literal(body)));
    let state = state.into_inner();
    (state
        .context
        .render_template_owned(template, scope, super::columns(options)))
    .map_err(Into::into)
}

fn heading_style(level: i64, attr: &Attr) -> String {
    let suffix = if attr.has_class("unnumbered") {
        " (unnumbered)"
    } else {
        ""
    };
    weavon_data::wrap_i64("Header", level, suffix)
}

fn xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {}
            _ => out.push(ch),
        }
    }
    out
}

fn indent(text: &str, level: usize, limit: u64) -> Result<String> {
    let lines = text.bytes().filter(|&b| b == b'\n').count() + 1;
    check_output(
        text.len().saturating_add(lines.saturating_mul(level * 2)),
        limit,
    )?;
    let prefix = "  ".repeat(level);
    let mut output = String::new();
    for (index, line) in text.split('\n').enumerate() {
        if index != 0 {
            output.push('\n');
        }
        output.push_str(&prefix);
        output.push_str(line);
    }
    Ok(output)
}

fn combine(prefix: &str, style: &str) -> String {
    if prefix.is_empty() {
        style.into()
    } else if style.is_empty() {
        prefix.into()
    } else {
        weavon_data::concat3(prefix, " > ", style)
    }
}

struct Renderer<'a> {
    context: &'a mut Context,
    options: &'a WriterOptions,
    paragraphs: Vec<String>,
    characters: Vec<String>,
    links: Vec<String>,
    link_budget: u64,
    objects: Vec<String>,
}

impl Renderer<'_> {
    fn limit(&self) -> u64 {
        self.context.limits.max_input_size
    }

    fn blocks(&mut self, blocks: &[Block], prefix: &str) -> Result<String> {
        let limit = self.limit();
        let mut out = String::new();
        for block in blocks {
            let part = self.block(block, prefix)?;
            append_paragraph(&mut out, &part, limit)?;
        }
        Ok(out)
    }

    fn block(&mut self, block: &Block, prefix: &str) -> Result<String> {
        match block {
            Block::Plain(items) => self.paragraph(prefix, "", items, "", None),
            Block::Para(items) => {
                self.paragraph(&combine(prefix, "Paragraph"), "", items, "", None)
            }
            Block::Header(b) => {
                let (level, attr, items) = &**b;
                self.paragraph(
                    &combine(prefix, &heading_style(*level, attr)),
                    &attr.id,
                    items,
                    "",
                    None,
                )
            }
            Block::CodeBlock(b) => {
                let (_, code) = &**b;
                let payload = if code.ends_with('\n') {
                    weavon_data::concat2(code, "    ")
                } else {
                    code.to_string()
                };
                self.paragraph(&combine(prefix, "CodeBlock"), "", &[], &payload, None)
            }
            Block::LineBlock(lines) => {
                let mut items = Vec::new();
                for line in lines {
                    if !items.is_empty() {
                        items.push(Inline::LineBreak);
                    }
                    items.extend_from_slice(line);
                }
                self.paragraph(&combine(prefix, "Paragraph"), "", &items, "", None)
            }
            Block::BlockQuote(blocks) => self.blocks(blocks, &combine(prefix, "Blockquote")),
            Block::Div(b) if b.0.classes.first().is_some_and(|class| class == "section") => {
                let (attr, blocks) = &**b;
                if let Some((Block::Header(b), rest)) = blocks.split_first() {
                    let (level, _, items) = &**b;
                    let heading = self.paragraph(
                        &combine(prefix, &heading_style(*level, attr)),
                        &attr.id,
                        items,
                        "",
                        None,
                    )?;
                    let rest = self.blocks(rest, prefix)?;
                    return (join_two(&heading, &rest, PARAGRAPH_BREAK, self.limit(), true))
                        .map_err(Into::into);
                }
                self.blocks(blocks, prefix)
            }
            Block::Div(b) => {
                let (_, blocks) = &**b;
                self.blocks(blocks, prefix)
            }
            Block::BulletList(items) => self.list(prefix, None, items),
            Block::OrderedList(b) => {
                let (attr, items) = &**b;
                self.list(prefix, Some(attr), items)
            }
            Block::DefinitionList(items) => {
                let limit = self.limit();
                let mut out = String::new();
                for (term, defs) in items {
                    let title =
                        self.paragraph(&combine(prefix, "DefListTerm"), "", term, "", None)?;
                    let mut defs_out = String::new();
                    for def in defs {
                        let part = self.blocks(def, &combine(prefix, "DefListDef"))?;
                        append_paragraph(&mut defs_out, &part, limit)?;
                    }
                    let entry = join_two(&title, &defs_out, PARAGRAPH_BREAK, limit, true)?;
                    append_paragraph(&mut out, &entry, limit)?;
                }
                Ok(out)
            }
            Block::Figure(b) => {
                let (_, caption, blocks) = &**b;
                let body = self.blocks_as(blocks, &combine(prefix, "Figure"))?;
                let caption = self.blocks_as(&caption.long, &combine(prefix, "Caption"))?;
                (join_two(&body, &caption, PARAGRAPH_BREAK, self.limit(), true)).map_err(Into::into)
            }
            Block::Table(table) => self.table(table, prefix),
            Block::RawBlock(b) if b.0 == FormatId::Icml => {
                let (_, raw) = &**b;
                check_output(raw.len(), self.limit())?;
                Ok(raw.to_string())
            }
            Block::RawBlock(..) | Block::HorizontalRule => Ok(String::new()),
        }
    }

    fn blocks_as(&mut self, blocks: &[Block], style: &str) -> Result<String> {
        let limit = self.limit();
        let mut out = String::new();
        for block in blocks {
            let part = match block {
                Block::Plain(items) | Block::Para(items) => {
                    self.paragraph(style, "", items, "", None)?
                }
                _ => self.block(block, style)?,
            };
            append_paragraph(&mut out, &part, limit)?;
        }
        Ok(out)
    }

    fn list(
        &mut self,
        prefix: &str,
        attrs: Option<&ListAttributes>,
        items: &[Vec<Block>],
    ) -> Result<String> {
        let base = combine(
            prefix,
            if attrs.is_some() {
                "NumList"
            } else {
                "BulList"
            },
        );
        let start = attrs.map_or(1, |attr| attr.start);
        let number_style = match attrs.map(|attr| attr.style) {
            Some(ListNumberStyle::LowerRoman) => "lowerRoman",
            Some(ListNumberStyle::UpperRoman) => "upperRoman",
            Some(ListNumberStyle::LowerAlpha) => "lowerAlpha",
            Some(ListNumberStyle::UpperAlpha) => "upperAlpha",
            _ => "",
        };
        let limit = self.limit();
        let mut out = String::new();
        for (index, blocks) in items.iter().enumerate() {
            let mut label = if index == 0 {
                combine(&base, "first")
            } else {
                base.clone()
            };
            if start != 1 {
                label = combine(&label, &weavon_data::prefix_i64("beginsWith-", start));
            }
            label = combine(&label, number_style);
            let mut rendered = String::new();
            let mut first = true;
            for block in blocks {
                let text = match block {
                    Block::Plain(items) | Block::Para(items) if first => {
                        let style = if matches!(block, Block::Para(_)) {
                            combine(&label, "Paragraph")
                        } else {
                            label.clone()
                        };
                        let text =
                            self.paragraph(&style, "", items, "", (index == 0).then_some(start))?;
                        first = false;
                        text
                    }
                    Block::Plain(_) | Block::Para(_) => {
                        self.block(block, &combine(&base, "subParagraph"))?
                    }
                    _ => self.block(block, &base)?,
                };
                append_paragraph(&mut rendered, &text, limit)?;
            }
            append_paragraph(&mut out, &rendered, limit)?;
        }
        Ok(out)
    }

    fn paragraph(
        &mut self,
        style: &str,
        id: &str,
        items: &[Inline],
        literal_text: &str,
        start: Option<i64>,
    ) -> Result<String> {
        let limit = self.limit();
        check_output(style.len().saturating_add(id.len()), limit)?;
        if !self.paragraphs.iter().any(|p| p == style) {
            self.paragraphs.push(style.into());
        }
        let mut runs = Runs::new(limit);
        if (style.contains("subParagraph")
            || style.contains("Footnote") && style.ends_with("Paragraph"))
            && !items.is_empty()
        {
            runs.push(Run::Text(Style::default(), "\t".into()))?;
        }
        if !literal_text.is_empty() {
            check_output(literal_text.len(), limit)?;
            runs.push(Run::Text(Style::default(), xml(literal_text)))?;
        }
        self.collect(items, Style::default(), &mut runs, id)?;
        let style = xml(style);
        let mut attrs = if style.is_empty() {
            String::from("AppliedParagraphStyle=\"\"")
        } else {
            weavon_data::concat3("AppliedParagraphStyle=\"ParagraphStyle/", &style, "\"")
        };
        if let Some(start) = start {
            attrs.push_str(" NumberingContinue=\"false\"");
            if start != 1 {
                attrs = weavon_data::concat4(
                    "NumberingStartAt=\"",
                    &weavon_data::i64_str(start),
                    "\" ",
                    &attrs,
                );
            }
        }
        let body = self.runs(runs, id)?;
        let output = if body.is_empty() {
            weavon_data::concat3("<ParagraphStyleRange ", &attrs, ">\n</ParagraphStyleRange>")
        } else {
            weavon_data::concat5(
                "<ParagraphStyleRange ",
                &attrs,
                ">\n",
                &body,
                "\n</ParagraphStyleRange>",
            )
        };
        check_output(output.len(), limit)?;
        Ok(output)
    }

    fn collect(
        &mut self,
        items: &[Inline],
        style: Style,
        runs: &mut Runs,
        anchor: &str,
    ) -> Result<()> {
        for item in items {
            match item {
                Inline::Str(text) => {
                    check_output(text.len(), runs.remaining)?;
                    runs.text(style, &xml(text))?;
                }
                Inline::Space | Inline::SoftBreak => runs.text(style, " ")?,
                Inline::LineBreak => runs.push(Run::Text(style, "&#x2028;".into()))?,
                Inline::Strong(items) => self.collect(items, style.with(0), runs, anchor)?,
                Inline::Emph(items) => self.collect(items, style.with(2), runs, anchor)?,
                Inline::SmallCaps(items) => self.collect(items, style.with(4), runs, anchor)?,
                Inline::Strikeout(items) => self.collect(items, style.with(5), runs, anchor)?,
                Inline::Subscript(items) => self.collect(items, style.with(6), runs, anchor)?,
                Inline::Superscript(items) => self.collect(items, style.with(7), runs, anchor)?,
                Inline::Underline(items) => self.collect(items, style.with(8), runs, anchor)?,
                Inline::Code(b) => {
                    let (_, text) = &**b;
                    check_output(text.len(), runs.remaining)?;
                    runs.text(style.with(1), &xml(text))?;
                }
                Inline::Cite(b) => {
                    let (_, items) = &**b;
                    self.collect(items, style, runs, anchor)?
                }
                Inline::Span(b) => {
                    let (attr, items) = &**b;
                    if !attr.id.is_empty() {
                        check_output(attr.id.len(), runs.remaining)?;
                        runs.push(Run::Destination(attr.id.to_string()))?;
                        if let Some(image) = span_image(items)
                            && items.iter().all(|item| {
                                matches!(
                                    item,
                                    Inline::Image(..) | Inline::Space | Inline::SoftBreak
                                )
                            })
                        {
                            runs.push(Run::Text(style, " ".into()))?;
                            self.collect(std::slice::from_ref(image), style, runs, anchor)?;
                            runs.push(Run::Destination(attr.id.to_string()))?;
                            runs.push(Run::Text(style, " ".into()))?;
                        } else {
                            self.collect(items, style, runs, anchor)?;
                        }
                        runs.push(Run::Boundary)?;
                    } else {
                        self.collect(items, style, runs, anchor)?;
                    }
                }
                Inline::Quoted(kind, items) => {
                    let (left, right) = if *kind == QuoteType::SingleQuote {
                        ("‘", "’")
                    } else {
                        ("“", "”")
                    };
                    runs.push(Run::Boundary)?;
                    runs.text(style, left)?;
                    self.collect(items, style, runs, anchor)?;
                    runs.text(style, right)?;
                    runs.push(Run::Boundary)?;
                }
                Inline::Math(kind, tex) => self.collect_math(*kind, tex, style, runs, anchor)?,
                Inline::Link(b) => {
                    let (_, label, target) = &**b;
                    self.collect_link(label, target, style, runs, anchor)?
                }
                Inline::Note(blocks) => self.collect_note(blocks, runs)?,
                Inline::Image(b) => {
                    let (attr, _, target) = &**b;
                    check_output(target.url.len(), runs.remaining)?;
                    check_output(attr.get("object-style").map_or(0, str::len), runs.remaining)?;
                    runs.push(Run::Markup(self.image(attr, &target.url)))?;
                }
                Inline::RawInline(b) if b.0 == FormatId::Icml => {
                    let (_, raw) = &**b;
                    check_output(raw.len(), runs.remaining)?;
                    runs.push(Run::Markup(raw.to_string()))?;
                }
                Inline::RawInline(..) => {}
            }
        }
        Ok(())
    }

    fn collect_math(
        &mut self,
        kind: weavon_ast::MathType,
        tex: &str,
        style: Style,
        runs: &mut Runs,
        anchor: &str,
    ) -> Result<()> {
        check_output(tex.len(), self.limit())?;
        match weavon_math::to_inlines(kind, tex, self.context.limits.max_nesting_depth) {
            Ok(items) => {
                let mut math = Runs::new(runs.remaining);
                for item in &items {
                    if let Inline::Str(text) = item {
                        math.push(Run::Text(style, xml(text)))?;
                    } else {
                        self.collect(std::slice::from_ref(item), style, &mut math, anchor)?;
                    }
                    math.push(Run::Boundary)?;
                }
                let combined = self
                    .runs(math, anchor)?
                    .replace("\n  <CharacterStyleRange", "<CharacterStyleRange");
                runs.push(Run::Markup(combined))?;
            }
            Err(error) => {
                self.context.report(LogMessage::CouldNotConvertTexMath(
                    weavon_core::shared::text_from(tex),
                    error.detail(tex).into(),
                ));
                let delimiter = if kind == weavon_ast::MathType::DisplayMath {
                    "$$"
                } else {
                    "$"
                };
                runs.push(Run::Text(
                    style,
                    xml(&weavon_data::concat3(delimiter, tex, delimiter)),
                ))?;
                runs.push(Run::Boundary)?;
            }
        }
        Ok(())
    }

    fn collect_link(
        &mut self,
        label: &[Inline],
        target: &weavon_ast::Target,
        style: Style,
        runs: &mut Runs,
        anchor: &str,
    ) -> Result<()> {
        check_output(
            target.url.len().saturating_add(target.title.len()),
            self.limit(),
        )?;
        if self.options.template.is_some() {
            charge_output(&mut self.link_budget, target.url.len().saturating_add(1))?;
        }
        self.links.push(if self.options.template.is_some() {
            target.url.to_string()
        } else {
            String::new()
        });
        let index = self.links.len();
        let mut linked = Runs::new(runs.remaining);
        self.collect(label, style.with(3), &mut linked, anchor)?;
        let linked = self.runs(linked, anchor)?;
        let title = xml(&target.title);
        runs.push(Run::Markup(weavon_data::concat_slices(&[
            "  <HyperlinkTextSource Self=\"htss-",
            &weavon_data::usize_str(index),
            "\" Name=\"",
            &title,
            "\" Hidden=\"false\">\n",
            &(indent(&linked, 1, runs.remaining)?),
            "\n  </HyperlinkTextSource>",
        ])))?;
        Ok(())
    }

    fn collect_note(&mut self, blocks: &[Block], runs: &mut Runs) -> Result<()> {
        let note = self.blocks(blocks, "Footnote")?;
        runs.push(Run::Markup(weavon_data::concat5("  <CharacterStyleRange AppliedCharacterStyle=\"", NORMAL, "\" Position=\"Superscript\">\n    <Footnote>\n      <ParagraphStyleRange>\n        <CharacterStyleRange>\n          <Content><?ACE 4?></Content>\n        </CharacterStyleRange>\n      </ParagraphStyleRange>\n", &(indent(&note, 3, runs.remaining)?), "\n    </Footnote>\n  </CharacterStyleRange>")))?;
        Ok(())
    }

    fn inline_fragment(&mut self, items: &[Inline]) -> Result<String> {
        let mut runs = Runs::new(self.limit());
        self.collect(items, Style::default(), &mut runs, "")?;
        let fragment = self.runs(runs, "")?;
        Ok(fragment
            .lines()
            .map(|line| line.strip_prefix("  ").unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n"))
    }

    fn runs(&mut self, runs: Runs, anchor: &str) -> Result<String> {
        let anchor = if anchor.is_empty() {
            String::new()
        } else {
            destination(anchor)
        };
        let mut output = String::new();
        let mut first = true;
        let mut destination = String::new();
        for run in runs.items {
            let text = match run {
                Run::Text(style, text) => {
                    let name = if style == Style::default() {
                        NORMAL.into()
                    } else {
                        let name = style.name();
                        if !self.characters.contains(&name) {
                            self.characters.push(name.clone());
                        }
                        weavon_data::concat2("CharacterStyle/", &name)
                    };
                    let rendered = weavon_data::concat_slices(&[
                        "  <CharacterStyleRange AppliedCharacterStyle=\"",
                        &name,
                        "\">\n",
                        &anchor,
                        &destination,
                        "    <Content>",
                        &text,
                        "</Content>\n  </CharacterStyleRange>",
                    ]);
                    destination.clear();
                    rendered
                }
                Run::Markup(text) => text,
                Run::Boundary => continue,
                Run::Destination(id) => {
                    append_output(&mut destination, &self::destination(&id), self.limit())?;
                    continue;
                }
            };
            if !first {
                append_output(&mut output, "\n", self.limit())?;
            }
            append_output(&mut output, &text, self.limit())?;
            first = false;
        }
        if !destination.is_empty() {
            if !first {
                append_output(&mut output, "\n", self.limit())?;
            }
            append_output(
                &mut output,
                &weavon_data::concat5(
                    "  <CharacterStyleRange AppliedCharacterStyle=\"",
                    NORMAL,
                    "\">\n",
                    &destination,
                    "  </CharacterStyleRange>",
                ),
                self.limit(),
            )?;
        }
        Ok(output)
    }

    fn hyperlinks(&self) -> Result<String> {
        let mut out = String::new();
        let mut first = true;
        let limit = self.limit();
        for (index, url) in self.links.iter().enumerate().rev() {
            let i = index + 1;
            let name = xml(url);
            let (declaration, target) = if url.starts_with('#') {
                (
                    String::new(),
                    weavon_data::concat2("HyperlinkTextDestination/", &name),
                )
            } else {
                let target =
                    weavon_data::concat2("HyperlinkURLDestination/", &(name.replace(':', "%3a")));
                (
                    weavon_data::concat5(
                        "<HyperlinkURLDestination Self=\"",
                        &target,
                        "\" Name=\"link\" DestinationURL=\"",
                        &name,
                        "\" DestinationUniqueKey=\"1\" />\n",
                    ),
                    target,
                )
            };
            let entry = weavon_data::concat_slices(&[
                &declaration,
                "<Hyperlink Self=\"uf-",
                &weavon_data::usize_str(i),
                "\" Name=\"",
                &name,
                "\" Source=\"htss-",
                &weavon_data::usize_str(i),
                "\" Visible=\"false\" DestinationUniqueKey=\"1\">\n  <Properties>\n    <BorderColor type=\"enumeration\">Black</BorderColor>\n    <Destination type=\"object\">",
                &target,
                "</Destination>\n  </Properties>\n</Hyperlink>",
            ]);
            push_joined(&mut out, &mut first, &entry, "\n", limit, false)?;
        }
        Ok(out)
    }

    fn table(&mut self, table: &Table, prefix: &str) -> Result<String> {
        let head = table.head.rows.len();
        let rows = super::rows(table);
        let columns = table.col_specs.len();
        let table_style = xml(table.attr.get("custom-style").unwrap_or("Table"));
        let mut output = weavon_data::concat_slices(&[
            "<Table AppliedTableStyle=\"TableStyle/",
            &table_style,
            "\" HeaderRowCount=\"",
            &weavon_data::usize_str(head),
            "\" BodyRowCount=\"",
            &weavon_data::usize_str(rows.len().saturating_sub(head)),
            "\" ColumnCount=\"",
            &weavon_data::usize_str(columns),
            "\">",
        ]);
        let limit = self.limit();
        check_output(output.len(), limit)?;
        for i in 0..columns {
            let column_width = match table.col_specs.at(i).width {
                weavon_ast::ColWidth::ColWidth(fraction) => weavon_data::concat3(
                    " SingleColumnWidth=\"",
                    &(weavon_ast::json::show_double(fraction * 500.0)),
                    "\"",
                ),
                weavon_ast::ColWidth::ColWidthDefault => String::new(),
            };
            append_output(
                &mut output,
                &weavon_data::concat5(
                    "\n  <Column Name=\"",
                    &weavon_data::usize_str(i),
                    "\"",
                    &column_width,
                    " />",
                ),
                limit,
            )?;
        }
        for (index, (head, row)) in rows.into_iter().enumerate() {
            let mut column = 0i64;
            for cell in &row.cells {
                let mut style = combine(prefix, "TablePar");
                if head {
                    style = combine(&style, "TableHeader");
                }
                let align = if cell.align == Alignment::AlignDefault {
                    usize::try_from(column)
                        .ok()
                        .and_then(|col| table.col_specs.get(col))
                        .map_or(Alignment::AlignDefault, |s| s.align)
                } else {
                    cell.align
                };
                style = combine(
                    &style,
                    match align {
                        Alignment::AlignRight => "RightAlign",
                        Alignment::AlignLeft => "LeftAlign",
                        Alignment::AlignCenter => "CenterAlign",
                        _ => "",
                    },
                );
                let text = self.blocks(&cell.content, &style)?;
                let text = indent(&text, 2, limit.saturating_sub(output.len() as u64))?;
                append_output(
                    &mut output,
                    &weavon_data::concat_slices(&[
                        "\n  <Cell Name=\"",
                        &weavon_data::i64_str(column),
                        ":",
                        &weavon_data::usize_str(index),
                        "\" AppliedCellStyle=\"CellStyle/Cell\">\n",
                        &text,
                        "\n  </Cell>",
                    ]),
                    limit,
                )?;
                column = column.saturating_add(cell.col_span.max(1));
            }
        }
        append_output(&mut output, "\n</Table>", limit)?;
        let caption = self.blocks_as(&table.caption.long, &combine(prefix, "TableCaption"))?;
        let caption = if caption.is_empty() {
            self.paragraph(&combine(prefix, "TableCaption"), "", &[], "", None)?
        } else {
            caption
        };
        append_output(&mut output, "\n", limit)?;
        append_output(&mut output, &caption, limit)?;
        Ok(output)
    }
}

enum Run {
    Text(Style, String),
    Destination(String),
    Markup(String),
    Boundary,
}

fn destination(id: &str) -> String {
    let id = xml(id);
    weavon_data::concat3(
        "    <HyperlinkTextDestination Self=\"HyperlinkTextDestination/#",
        &id,
        "\" Name=\"Destination\" DestinationUniqueKey=\"1\" />\n",
    )
}

fn span_image(items: &[Inline]) -> Option<&Inline> {
    let mut content = items
        .iter()
        .filter(|item| !matches!(item, Inline::Space | Inline::SoftBreak));
    match (content.next(), content.next()) {
        (Some(image @ Inline::Image(..)), None) => Some(image),
        _ => None,
    }
}

struct Runs {
    items: Vec<Run>,
    remaining: u64,
}

impl Runs {
    fn new(limit: u64) -> Self {
        Self {
            items: Vec::new(),
            remaining: limit,
        }
    }

    fn push(&mut self, run: Run) -> Result<()> {
        let bytes = match &run {
            Run::Text(_, text) => {
                let tags = "  <CharacterStyleRange AppliedCharacterStyle=\"\">\n    <Content></Content>\n  </CharacterStyleRange>";
                tags.len().saturating_add(text.len())
            }
            Run::Destination(id) | Run::Markup(id) => id.len(),
            Run::Boundary if matches!(self.items.last(), None | Some(Run::Boundary)) => {
                return Ok(());
            }
            Run::Boundary => 0,
        };
        charge_output(&mut self.remaining, bytes)?;
        self.items.push(run);
        Ok(())
    }

    fn text(&mut self, style: Style, text: &str) -> Result<()> {
        if let Some(Run::Text(previous, value)) = self.items.last_mut()
            && *previous == style
            && value != "&#x2028;"
        {
            charge_output(&mut self.remaining, text.len())?;
            value.push_str(text);
        } else if !text.is_empty() {
            self.push(Run::Text(style, text.into()))?;
        }
        Ok(())
    }
}

#[inline(never)]
fn append_paragraph(output: &mut String, text: &str, limit: u64) -> Result<()> {
    if !text.is_empty() {
        if !output.is_empty() {
            append_output(output, PARAGRAPH_BREAK, limit)?;
        }
        append_output(output, text, limit)?;
    }
    Ok(())
}
