use weavon_ast::slicing::CellExt as _;

mod fb2;
mod inlines;
mod jats;
mod languages;
mod tables;

use jats::{Fields, reference_index};

use std::cell::RefCell;

use weavon_archive::{
    media::mime_from_extension,
    xml::{XmlLimits, XmlNode, XmlOptions, escape_xml_text_quot, parse_fragment},
};
use weavon_ast::*;
use weavon_core::{
    Context, Extension, FormatId, HtmlMathMethod, LogMessage, Result, TextWriter, TopLevelDivision,
    WrapOption, WriterOptions,
    shared::{
        Quotes, escape_html,
        meta_context::{meta_to_context, normalize_date},
        sections::make_sections,
        stringify, stringify_meta,
    },
};
use weavon_layout::{Doc, flush, hcat, literal, nest, space, vcat};
use weavon_math::{MathMlFlavor, to_inlines, to_mathml_flavor};
use weavon_templates::Val;

use crate::{Dialect, limit_error, validate::validate, xml_error};

impl Dialect {
    fn id_attribute(self) -> &'static str {
        match self {
            Self::DocBook5 | Self::Tei => "xml:id",
            _ => "id",
        }
    }

    fn inline_code(self) -> (&'static str, &'static str) {
        match self {
            Self::DocBook4 | Self::DocBook5 => ("literal", ""),
            Self::Archiving | Self::Publishing | Self::ArticleAuthoring => ("monospace", ""),
            Self::Fb2 => ("code", ""),
            Self::Tei => ("seg", " type=\"code\""),
        }
    }
}

pub(crate) struct XmlWriter(pub(crate) Dialect);

impl TextWriter for XmlWriter {
    fn renders_template(&self) -> bool {
        self.0 != Dialect::Fb2
    }

    fn write(
        &self,
        doc: &Pandoc,
        opts: &WriterOptions,
        context: &mut Context,
    ) -> Result<weavon_ast::Text> {
        let depth = context.limits.max_nesting_depth;
        let input = usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX);
        validate(doc, depth, input, context.limits.max_table_cells)?;
        let number_sections = self.0.jats() && opts.number_sections;
        let blocks = make_sections(doc.blocks.clone(), number_sections, Some(1), depth)?;
        let remaining_media =
            usize::try_from(context.limits.max_resource_size).unwrap_or(usize::MAX);
        let mut writer = Write {
            dialect: self.0,
            opts,
            context,
            depth,
            notes: Vec::new(),
            refs: Vec::new(),
            bibliography: if self.0.jats() && opts.extensions.contains(Extension::ElementCitations)
            {
                reference_index(doc)
            } else {
                Default::default()
            },
            binaries: Vec::new(),
            remaining_media,
            remaining_encoded_media: input,
            raw_table: false,
            fb2_upper: false,
            fb2_indent: 0,
            fb2_layout_left: input,
        };
        if self.0 == Dialect::Fb2 {
            return writer.fb2(doc, &blocks).map(weavon_ast::Text::from);
        }
        let body = writer.blocks(&blocks, 0)?;
        let Some(template) = &opts.template else {
            return Ok(writer.render(body).into());
        };
        let state = RefCell::new(&mut writer);
        let mut vars = meta_to_context(
            &doc.meta,
            &opts.variables,
            depth,
            &mut |blocks| state.write_ref().blocks(blocks, 0),
            &mut |inlines| state.write_ref().inlines_with_breaks(inlines, true),
        )?;
        if self.0.docbook() {
            vars.insert(
                "mathml",
                matches!(opts.html_math_method, HtmlMathMethod::MathMl),
            );
            let mut authors = Vec::new();
            if let Some(author_meta) = doc.meta.get("author") {
                for value in meta_items(author_meta) {
                    let text = stringify_meta(value);
                    let (first, last) = text.rsplit_once(' ').unwrap_or(("", &text));
                    authors.push(Val::Simple(vcat([
                        literal("<personname>"),
                        nest(
                            2,
                            vcat([
                                literal(weavon_data::concat3(
                                    "<firstname>",
                                    &(escape(first, false)),
                                    "</firstname>",
                                )),
                                literal(weavon_data::concat3(
                                    "<surname>",
                                    &(escape(last, false)),
                                    "</surname>",
                                )),
                            ]),
                        ),
                        literal("</personname>"),
                    ])));
                }
            }
            if !authors.is_empty() {
                vars.insert("author", Val::List(authors));
            }
        }
        if self.0.jats() {
            jats::credit_roles(&mut vars);
            if let Some(date) = doc.meta.get("date")
                && !matches!(date, MetaValue::MetaMap(_))
                && let Some(iso) = normalize_date(&stringify_meta(date))
            {
                let mut date = weavon_templates::Context::new();
                date.insert("iso-8601", Val::text(&iso));
                for (key, part) in ["year", "month", "day"].into_iter().zip(iso.split('-')) {
                    date.insert(key, Val::text(part.trim_start_matches('0')));
                }
                vars.insert("date", Val::Map(date));
            }
            let mut back = Vec::new();
            for (tag, items) in [
                ("fn-group", &mut writer.notes),
                ("ref-list", &mut writer.refs),
            ] {
                if !items.is_empty() {
                    back.push(container(tag, "", vcat(std::mem::take(items))));
                }
            }
            if !back.is_empty() {
                vars.insert("back", Val::Simple(vcat(back)));
            }
        }
        vars.insert("body", Val::Simple(body));
        let text = writer
            .context
            .render_template_owned(template, vars, writer.width())?;
        let text = writer.escape_output(text);
        if text.len() as u64 > writer.context.limits.max_output_size {
            return Err(weavon_core::Error::App(weavon_core::shared::text_from(
                "The output exceeds the output limit.",
            )));
        }
        Ok(text.into())
    }
}

struct Write<'a> {
    dialect: Dialect,
    opts: &'a WriterOptions,
    context: &'a mut Context,
    depth: usize,
    notes: Vec<Doc>,
    refs: Vec<Doc>,
    bibliography: Vec<(weavon_ast::Text, &'a Fields)>,
    binaries: Vec<Doc>,
    remaining_media: usize,
    remaining_encoded_media: usize,
    raw_table: bool,
    fb2_indent: usize,
    fb2_layout_left: usize,
    /// True inside small capitals of FB2: each `Str` shows in capitals.
    fb2_upper: bool,
}

/// The `isLetter` function of GHC.
fn is_letter(ch: char) -> bool {
    weavon_core::shared::is_haskell_alphanum(ch) && !ch.is_numeric()
}

fn escape(value: &str, fb2: bool) -> String {
    if fb2 {
        return escape_html(value, Quotes::Both);
    }
    let mut result = String::new();
    escape_xml_text_quot(value, &mut result);
    result
}

fn attribute(name: &str, value: &str, fb2: bool) -> String {
    weavon_data::concat5(" ", name, "=\"", &(escape(value, fb2)), "\"")
}

fn tagged(tag: &str, attrs: &str, contents: Doc) -> Doc {
    literal(weavon_data::concat4("<", tag, attrs, ">"))
        + contents
        + literal(weavon_data::concat3("</", tag, ">"))
}

fn container(tag: &str, attrs: &str, contents: Doc) -> Doc {
    vcat([
        literal(weavon_data::concat4("<", tag, attrs, ">")),
        nest(2, contents),
        literal(weavon_data::concat3("</", tag, ">")),
    ])
}

fn empty_tag(tag: &str, attrs: &str) -> Doc {
    literal(weavon_data::concat4("<", tag, attrs, " />"))
}

fn compact_tag(tag: &str, attrs: &str, contents: Doc) -> Doc {
    if contents.is_empty() {
        empty_tag(tag, attrs)
    } else {
        tagged(tag, attrs, contents)
    }
}

impl Write<'_> {
    fn render(&self, doc: Doc) -> String {
        self.escape_output(doc.render(self.width()))
    }

    fn escape_output(&self, text: String) -> String {
        if !(self.opts.prefer_ascii && (self.dialect.docbook() || self.dialect.jats()))
            || text.is_ascii()
        {
            return text;
        }
        let mut escaped = String::with_capacity(text.len());
        for ch in text.chars() {
            if ch.is_ascii() {
                escaped.push(ch);
            } else {
                escaped.push_str("&#x");
                weavon_data::push_hex(&mut escaped, u64::from(u32::from(ch)), 1, true);
                escaped.push(';');
            }
        }
        escaped
    }

    fn width(&self) -> Option<usize> {
        (self.opts.wrap_text == WrapOption::WrapAuto && self.dialect != Dialect::Fb2)
            .then(|| usize::try_from(self.opts.columns.max(1)).unwrap_or(usize::MAX))
    }

    fn fb(&self) -> bool {
        self.dialect == Dialect::Fb2
    }

    fn esc(&self, value: &str) -> Doc {
        literal(escape(value, self.fb()))
    }

    fn attr(&self, key: &str, value: &str) -> String {
        attribute(key, value, self.fb())
    }

    fn id(&self, id: &str) -> String {
        if id.is_empty() {
            return String::new();
        }
        self.attr(self.dialect.id_attribute(), &self.prefixed_id(id))
    }

    fn prefixed_id(&self, id: &str) -> String {
        let prefix = &self.opts.identifier_prefix;
        if self.fb() {
            id.to_owned()
        } else if self.dialect.jats() {
            weavon_data::concat2(prefix, &jats::xml_id(id))
        } else if id.chars().next().is_none_or(is_letter) {
            weavon_data::concat2(prefix, id)
        } else {
            weavon_data::concat3(prefix, "id_", id)
        }
    }

    fn language(&self, attr: &Attr) -> String {
        attr.get("lang")
            .map_or_else(String::new, |lang| self.attr("xml:lang", lang))
    }

    fn lines(&self, blocks: Vec<Doc>) -> Doc {
        if self.fb() {
            hcat(blocks)
        } else {
            vcat(blocks)
        }
    }

    fn blocks(&mut self, blocks: &[Block], level: usize) -> Result<Doc> {
        let mut result = Vec::new();
        let previous = self.raw_table;
        for block in blocks {
            if self.dialect.docbook()
                && let Block::RawBlock(b) = block
                && b.0 == FormatId::Html
            {
                let raw = &b.1;
                if raw.trim_start().starts_with("<table>") {
                    self.raw_table = true;
                }
                if raw.trim_start().starts_with("</table>") {
                    self.raw_table = false;
                }
            }
            if matches!(block, Block::HorizontalRule) && !self.fb() && self.dialect != Dialect::Tei
            {
                continue;
            }
            result.push(self.block(block, level)?);
        }
        self.raw_table = previous;
        Ok(self.lines(result))
    }

    fn block(&mut self, block: &Block, level: usize) -> Result<Doc> {
        let docbook = self.dialect.docbook();
        let jats = self.dialect.jats();
        let output = match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                if let [Inline::Image(b)] = inlines.as_slice()
                    && (self.fb() || jats)
                {
                    let (a, alt, target) = &**b;
                    return self.image(a, alt, target, true);
                }
                if let [Inline::Math(MathType::DisplayMath, value)] = inlines.as_slice()
                    && self.fb()
                {
                    return self.math(MathType::DisplayMath, value);
                }
                if matches!(block, Block::Plain(_)) && (self.fb() || self.dialect.docbook()) {
                    self.inlines(inlines)?
                } else {
                    self.paragraph(inlines)?
                }
            }
            Block::Header(b) => {
                let heading = &**b;
                self.section(&heading.1, heading, &[], heading.0.unsigned_abs() as usize)?
            }
            Block::Div(b) => {
                let (a, children) = &**b;
                if a.has_class("section")
                    && let Some((Block::Header(b), rest)) = children.split_first()
                {
                    return self.section(a, b, rest, level);
                }
                if docbook
                    && let Some(kind) = a.classes.iter().find(|class| {
                        weavon_ast::is_name!(
                            class.as_str(),
                            "note" | "tip" | "caution" | "warning" | "important"
                        )
                    })
                {
                    let (title, rest) = if let Some((Block::Div(b), rest)) = children.split_first()
                        && b.0.has_class("title")
                    {
                        (tagged("title", "", self.caption(&b.1)?), rest)
                    } else {
                        (Doc::default(), children.as_slice())
                    };
                    return Ok(container(
                        kind,
                        &self.id(&a.id),
                        vcat([title, self.docbook_child_blocks(rest, level + 1)?]),
                    ));
                }
                if (docbook || self.dialect == Dialect::Tei)
                    && !a.id.is_empty()
                    && let [Block::Para(inlines)] = children.as_slice()
                {
                    return self.paragraph_with_id(inlines, &a.id);
                }
                if docbook {
                    let anchor = if a.id.is_empty() {
                        Doc::default()
                    } else {
                        empty_tag("anchor", &self.id(&a.id))
                    };
                    vcat([anchor, self.docbook_child_blocks(children, level)?])
                } else if jats && a.id == "refs" {
                    self.jats_references(children, level)?
                } else if jats && (!a.id.is_empty() || a.get("lang").is_some()) {
                    self.jats_div(a, children, level)?
                } else {
                    self.blocks(children, level)?
                }
            }
            Block::BlockQuote(blocks) => {
                let tag = if docbook {
                    "blockquote"
                } else if jats {
                    "disp-quote"
                } else if self.fb() {
                    "cite"
                } else {
                    "quote"
                };
                let contents = if self.dialect == Dialect::ArticleAuthoring {
                    self.wrapper_paragraphs(blocks, level)?
                } else if docbook {
                    self.docbook_child_blocks(blocks, level)?
                } else {
                    self.blocks(blocks, level)?
                };
                if self.fb() {
                    tagged(tag, "", contents)
                } else {
                    container(tag, "", contents)
                }
            }
            Block::CodeBlock(b) => {
                let (a, code) = &**b;
                self.code(a, code)?
            }
            Block::BulletList(items) => self.list(None, items, level)?,
            Block::OrderedList(b) => {
                let (a, items) = &**b;
                self.list(Some(*a), items, level)?
            }
            Block::DefinitionList(items) => self.definitions(items, level)?,
            Block::HorizontalRule if self.fb() => empty_tag("empty-line", ""),
            Block::HorizontalRule => empty_tag(
                "milestone",
                " unit=\"undefined\" type=\"separator\" rend=\"line\"",
            ),
            Block::LineBlock(lines) if self.fb() => {
                let mut verses = Vec::with_capacity(lines.len());
                for line in lines {
                    verses.push(compact_tag("v", "", self.inlines(line)?));
                }
                compact_tag("poem", "", compact_tag("stanza", "", hcat(verses)))
            }
            Block::LineBlock(lines) => {
                let mut joined = Vec::new();
                for (index, line) in lines.iter().enumerate() {
                    if index > 0
                        && (self.dialect == Dialect::Tei
                            || !matches!(joined.last(), Some(Inline::LineBreak))
                                && !(self.dialect.jats()
                                    && matches!(line.first(), Some(Inline::LineBreak))))
                    {
                        joined.push(Inline::LineBreak);
                    }
                    joined.extend_from_slice(line);
                }
                self.paragraph(&joined)?
            }
            Block::Table(table) => self.table(table, level)?,
            Block::Figure(b) => {
                let (a, caption, body) = &**b;
                self.figure(a, caption, body, level)?
            }
            Block::RawBlock(b) if self.fb() && b.0 == FormatId::Fb2 => {
                let raw = &b.1;
                let mut limits =
                    XmlLimits::from_conversion_limits(&self.context.conversion_limits());
                limits.max_depth = self.depth;
                let body =
                    parse_fragment(raw, &limits, XmlOptions::default()).map_err(xml_error)?;
                let mut out = String::new();
                for item in body.nodes {
                    match item {
                        XmlNode::Element(el) => el.write_to(&mut out),
                        XmlNode::Text(text) => out.push_str(&escape(&text, true)),
                    }
                }
                literal(out)
            }
            Block::RawBlock(b) if self.raw(&b.0, false) => literal(b.1.clone()),
            Block::RawBlock(..) => Doc::default(),
        };
        Ok(output)
    }

    fn section(
        &mut self,
        a: &Attr,
        (level, heading, title): &(i64, Attr, Vec<Inline>),
        children: &[Block],
        nesting: usize,
    ) -> Result<Doc> {
        let level = *level;
        let unnumbered = heading.has_class("unnumbered");
        if self.dialect.jats() {
            return (self.jats_section(a, unnumbered, title, children, nesting))
                .map_err(Into::into);
        }
        let docbook = self.dialect.docbook();
        let division = self.opts.top_level_division;
        let (offset, top) = match division {
            TopLevelDivision::TopLevelPart => (2, Some("part")),
            TopLevelDivision::TopLevelChapter => (1, Some("chapter")),
            _ => (0, None),
        };
        let section = level.saturating_sub(offset);
        let mut attrs = self.id(&a.id);
        if docbook && unnumbered {
            attrs.push_str(" role=\"unnumbered\"");
        }
        let tag = match self.dialect {
            Dialect::Fb2 => {
                let mut parts: Vec<&[Inline]> = title
                    .split(|item| matches!(item, Inline::LineBreak))
                    .collect();
                if parts.len() > 1 && parts.last().is_some_and(|part| part.is_empty()) {
                    parts.pop();
                }
                let mut paras = Vec::with_capacity(parts.len());
                for part in parts {
                    paras.push(compact_tag("p", "", self.inlines(part)?));
                }
                let title = hcat(paras);
                let body = self.blocks(children, nesting + 1)?;
                return Ok(tagged("section", &attrs, tagged("title", "", title) + body));
            }
            Dialect::Tei => {
                let kind = if section <= 0 {
                    if section == -1 { "part" } else { "chapter" }.into()
                } else if section > 5 {
                    "section".into()
                } else {
                    weavon_data::prefix_i64("level", section)
                };
                attrs = self.attr("type", &kind) + &attrs;
                "div".to_owned()
            }
            _ if level == 1 && top.is_some() => top.unwrap_or_default().into(),
            _ if section <= 0 => "chapter".into(),
            _ if section > 5 => "simplesect".into(),
            Dialect::DocBook4 => weavon_data::prefix_i64("sect", section),
            _ => "section".into(),
        };
        if self.dialect == Dialect::DocBook5 && self.opts.template.is_none() && nesting == 0 {
            attrs = " xmlns=\"http://docbook.org/ns/docbook\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"".to_owned() + &attrs;
        }
        let title = tagged(
            if self.dialect == Dialect::Tei {
                "head"
            } else {
                "title"
            },
            "",
            self.inlines_with_breaks(title, true)?,
        );
        let body = if children.is_empty() && docbook {
            vcat([literal("<para>"), literal("</para>")])
        } else if children.is_empty() && self.dialect == Dialect::Tei {
            literal("<p></p>")
        } else {
            self.blocks(children, nesting + 1)?
        };
        Ok(container(&tag, &attrs, vcat([title, body])))
    }

    fn paragraph(&mut self, inlines: &[Inline]) -> Result<Doc> {
        self.paragraph_with_id(inlines, "")
    }

    fn paragraph_with_id(&mut self, inlines: &[Inline], id: &str) -> Result<Doc> {
        let contents = self.inlines(inlines)?;
        let attrs = self.id(id);
        Ok(
            if self.dialect.docbook() && inlines.contains(&Inline::LineBreak) {
                flush(tagged("literallayout", &attrs, contents))
            } else if self.dialect.docbook() {
                container("para", &attrs, contents)
            } else if self.fb() {
                compact_tag("p", "", self.fb2_prefix(self.fb2_indent)? + contents)
            } else {
                tagged("p", &attrs, contents)
            },
        )
    }

    fn caption(&mut self, blocks: &[Block]) -> Result<Doc> {
        let mut result = Vec::new();
        for block in blocks {
            result.push(match block {
                Block::Plain(content) | Block::Para(content) => self.inlines(content)?,
                other => self.block(other, 0)?,
            });
        }
        Ok(weavon_layout::hsep(result))
    }

    fn figure(
        &mut self,
        a: &Attr,
        caption: &Caption,
        blocks: &[Block],
        level: usize,
    ) -> Result<Doc> {
        if self.dialect == Dialect::Tei {
            return Ok(vcat([
                self.blocks(blocks, level)?,
                self.blocks(&caption.long, level)?,
            ]));
        }
        let mut children = Vec::new();
        let mut fb_caption = true;
        if !caption.long.is_empty() && !self.fb() {
            children.push(if self.dialect.docbook() {
                tagged("title", "", self.caption(&caption.long)?)
            } else if self.dialect.jats() {
                tagged("caption", "", self.blocks(&caption.long, level)?)
            } else {
                tagged("head", "", self.caption(&caption.long)?)
            });
        }
        for block in blocks {
            if let Block::Para(content) | Block::Plain(content) = block
                && let [Inline::Image(b)] = content.as_slice()
            {
                let (a, alt, target) = &**b;
                let images = self.binaries.len();
                children.push(self.image(
                    a,
                    if self.dialect.jats() && matches!(&caption.long[..], [Block::Para(text) | Block::Plain(text)] if text == alt) {
                        &[]
                    } else {
                        alt
                    },
                    target,
                    true,
                )?);
                if self.fb() && (!target.title.is_empty() || self.binaries.len() == images) {
                    fb_caption = false;
                }
            } else {
                children.push(self.block(block, level)?);
            }
        }
        if self.fb() {
            if fb_caption {
                children.push(self.blocks(&caption.long, level)?);
            }
            return Ok(hcat(children));
        }
        let tag = if self.dialect.jats() {
            if blocks
                .iter()
                .any(|block| matches!(block, Block::Figure(..)))
            {
                "fig-group"
            } else {
                "fig"
            }
        } else {
            "figure"
        };
        Ok(container(tag, &self.id(&a.id), vcat(children)))
    }

    fn list(
        &mut self,
        attrs: Option<ListAttributes>,
        items: &[Vec<Block>],
        level: usize,
    ) -> Result<Doc> {
        if self.fb() {
            return self.fb2_list(attrs, items, level, &mut String::new());
        }
        let mut attributes = String::new();
        let db = self.dialect.docbook();
        let jats = self.dialect.jats();
        let default = ListAttributes::default();
        let a = attrs.as_ref().unwrap_or(&default);
        let style = roman_style(a.style);
        let tag = if db {
            if attrs.is_some() && a.style != ListNumberStyle::DefaultStyle {
                attributes.push_str(&self.attr("numeration", style.0));
            }
            if items
                .iter()
                .all(|blocks| !blocks.iter().any(|b| matches!(b, Block::Para(_))))
            {
                attributes.push_str(" spacing=\"compact\"");
            }
            if attrs.is_some() {
                if a.start != 1 {
                    attributes.push_str(&self.attr("startingnumber", &a.start.to_string()));
                }
                "orderedlist"
            } else {
                "itemizedlist"
            }
        } else if jats {
            attributes.push_str(&self.attr(
                "list-type",
                if attrs.is_none() {
                    "bullet"
                } else if self.dialect == Dialect::ArticleAuthoring {
                    "order"
                } else {
                    style.1
                },
            ));
            "list"
        } else {
            let typ = if attrs.is_some() {
                weavon_data::concat2("ordered:", style.0)
            } else {
                "unordered".into()
            };
            if attrs.is_none() || a.style != ListNumberStyle::DefaultStyle {
                attributes.push_str(&self.attr("type", &typ));
            }
            "list"
        };
        let item_tag = if db {
            "listitem"
        } else if jats {
            "list-item"
        } else {
            "item"
        };
        let mut result = Vec::new();
        for (i, blocks) in items.iter().enumerate() {
            let number = a.start.saturating_add(i as i64);
            let prefix = if attrs.is_some() {
                marker(number, *a)
            } else {
                "•".into()
            };
            let mut content = if db {
                self.docbook_child_blocks(blocks, level)?
            } else {
                self.blocks(blocks, level)?
            };
            if jats
                && (a.start != 1
                    || !matches!(
                        a.delim,
                        ListNumberDelim::DefaultDelim | ListNumberDelim::Period
                    ))
            {
                content = vcat([tagged("label", "", literal(prefix)), content]);
            }
            let item_attr = if self.dialect == Dialect::Tei && i == 0 && a.start != 1 {
                self.attr("n", &a.start.to_string())
            } else {
                String::new()
            };
            result.push(container(item_tag, &item_attr, content));
        }
        Ok(container(tag, &attributes, vcat(result)))
    }

    /// Renders the direct children of a DocBook list item, definition or
    /// `Div`. Pandoc writes a `Plain` child there as a `<para>`.
    fn docbook_child_blocks(&mut self, blocks: &[Block], level: usize) -> Result<Doc> {
        let mut item_docs = Vec::with_capacity(blocks.len());
        for block in blocks {
            item_docs.push(match block {
                Block::Plain(lines) => self.paragraph(lines)?,
                other => self.block(other, level)?,
            });
        }
        Ok(vcat(item_docs))
    }

    fn definitions(
        &mut self,
        items: &[(Vec<Inline>, Vec<Vec<Block>>)],
        level: usize,
    ) -> Result<Doc> {
        let mut output = Vec::new();
        for (term, definitions) in items {
            let term = self.inlines(term)?;
            let mut content = Vec::new();
            let loose = definitions
                .iter()
                .flatten()
                .any(|block| matches!(block, Block::Para(_)));
            for blocks in definitions {
                let rendered = if self.fb() {
                    let previous = self.fb2_indent;
                    self.fb2_indent += 4;
                    let mut items = Vec::new();
                    for block in blocks {
                        items.push(match block {
                            Block::Plain(lines) => self.paragraph(lines)?,
                            _ => self.block(block, level)?,
                        });
                        if loose && matches!(block, Block::Plain(_) | Block::Para(_)) {
                            items.push(empty_tag("empty-line", ""));
                        }
                    }
                    self.fb2_indent = previous;
                    Ok(hcat(items))
                } else if self.dialect.jats() {
                    self.wrapper_paragraphs(blocks, level)
                } else if self.dialect.docbook() {
                    (self.docbook_child_blocks(blocks, level)).map_err(Into::into)
                } else {
                    (self.blocks(blocks, level)).map_err(Into::into)
                };
                content.push(rendered?);
            }
            if self.dialect.docbook() {
                output.push(container(
                    "varlistentry",
                    "",
                    vcat([
                        container("term", "", term),
                        container("listitem", "", vcat(content)),
                    ]),
                ));
            } else if self.dialect.jats() {
                output.push(container(
                    "def-item",
                    "",
                    vcat([
                        tagged("term", "", term),
                        container("def", "", vcat(content)),
                    ]),
                ));
            } else if self.fb() {
                output.push(tagged("p", "", tagged("strong", "", term)));
                output.extend(content);
            } else {
                output.push(container("label", "", term));
                output.push(container("item", "", vcat(content)));
            }
        }
        Ok(if self.dialect.docbook() {
            let tight = items
                .iter()
                .flat_map(|(_, defs)| defs)
                .flatten()
                .all(|block| !matches!(block, Block::Para(_)));
            container(
                "variablelist",
                if tight { " spacing=\"compact\"" } else { "" },
                vcat(output),
            )
        } else if self.dialect.jats() {
            container("def-list", "", vcat(output))
        } else if self.fb() {
            hcat(output)
        } else {
            container("list", " type=\"definition\"", vcat(output))
        })
    }
}

fn meta_items(value: &MetaValue) -> std::slice::Iter<'_, MetaValue> {
    match value {
        MetaValue::MetaList(items) => items.iter(),
        other => std::slice::from_ref(other).iter(),
    }
}

fn roman_style(style: ListNumberStyle) -> (&'static str, &'static str) {
    match style {
        ListNumberStyle::LowerRoman => ("lowerroman", "roman-lower"),
        ListNumberStyle::UpperRoman => ("upperroman", "roman-upper"),
        ListNumberStyle::LowerAlpha => ("loweralpha", "alpha-lower"),
        ListNumberStyle::UpperAlpha => ("upperalpha", "alpha-upper"),
        _ => ("arabic", "order"),
    }
}

fn marker(number: i64, attr: ListAttributes) -> String {
    let label = match attr.style {
        ListNumberStyle::UpperAlpha | ListNumberStyle::LowerAlpha if (1..=26).contains(&number) => {
            let first = if attr.style == ListNumberStyle::UpperAlpha {
                b'A'
            } else {
                b'a'
            };
            char::from(first + (number as u8 - 1)).to_string()
        }
        ListNumberStyle::UpperRoman | ListNumberStyle::LowerRoman
            if (1..=3999).contains(&number) =>
        {
            let mut current = number;
            let mut text = String::new();
            for (n, ch) in [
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
                while current >= n {
                    current -= n;
                    text.push_str(ch);
                }
            }
            if attr.style == ListNumberStyle::LowerRoman {
                text.make_ascii_lowercase();
            }
            text
        }
        _ => number.to_string(),
    };
    match attr.delim {
        ListNumberDelim::OneParen => weavon_data::concat2(&label, ")"),
        ListNumberDelim::TwoParens => weavon_data::concat3("(", &label, ")"),
        _ => weavon_data::concat2(&label, "."),
    }
}
