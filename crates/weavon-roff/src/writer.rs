use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::IntoText as _;

mod highlight;
mod inline;
mod table;
mod uri;

use crate::CrateResult as Result;
use weavon_ast::{
    Attr, Block, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, Meta, MetaValue, Pandoc,
};
use weavon_core::shared::{stringify, stringify_meta};
use weavon_core::{Context, Error, WrapOption, WriterOptions};
use weavon_layout::{Doc, literal};
use weavon_templates::{Context as Vars, Val};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Format {
    Man,
    Ms,
}

impl Format {
    fn name(self) -> &'static str {
        match self {
            Self::Man => "man",
            Self::Ms => "ms",
        }
    }
}

pub(crate) fn write(
    format: Format,
    doc: &Pandoc,
    options: &WriterOptions,
    ctx: &mut Context,
) -> Result<String> {
    let pdf = format == Format::Ms && options.variables.get("pdf-engine").is_some();
    let mut renderer = Renderer {
        format,
        options,
        pdf,
        notes: Vec::new(),
        table: false,
        highlighting: false,
        small_caps: false,
        csl_entry: false,
        syntax: None,
        inline_math: false,
        first_para: true,
        cells: ctx.limits.max_table_cells,
        limit: ctx.limits.max_nesting_depth,
        wrap: true,
        ctx,
    };
    let mut out = String::new();
    renderer.blocks(&doc.blocks, &mut out, Lead::First, 0)?;
    if !renderer.notes.is_empty() {
        line(&mut out, ".SH NOTES");
        let mut index = 0;
        while let Some(note) = renderer.notes.get(index).copied() {
            index += 1;
            line(
                &mut out,
                &weavon_data::wrap_u64(".SS [", (index) as u64, "]"),
            );
            renderer.blocks(note, &mut out, Lead::First, 1)?;
        }
    }
    if let Some(template) = &options.template {
        let mut meta = doc.meta.clone();
        for (key, value) in &mut meta.0 {
            if key != "title" || !matches!(value, MetaValue::MetaString(_)) {
                words_in_strings(value);
            }
        }
        let vars = renderer.variables(doc, &meta, out.trim_end_matches('\n'))?;
        let max = usize::try_from(renderer.ctx.limits.max_input_size).unwrap_or(usize::MAX);
        let output = renderer.ctx.render_template_limited(
            template,
            &vars,
            None,
            max.saturating_mul(4),
            max,
        )?;
        (output.ok_or_else(|| crate::app_err("The roff template exceeds the output limit.")))
            .map_err(Into::into)
    } else {
        if format == Format::Man {
            out.truncate_at(out.trim_end_matches('\n').len());
        }
        Ok(out)
    }
}

struct Renderer<'a, 'doc> {
    format: Format,
    options: &'a WriterOptions,
    ctx: &'a mut Context,
    pdf: bool,
    notes: Vec<&'doc [Block]>,
    table: bool,
    highlighting: bool,
    small_caps: bool,
    csl_entry: bool,
    syntax: Option<weavon_highlight::Registry>,
    inline_math: bool,
    first_para: bool,
    cells: usize,
    limit: usize,
    /// `false` while a pass renders text without line wrapping.
    wrap: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Lead {
    First,
    After,
    Bare,
    CslEntry,
    Normal,
}

impl<'a, 'doc> Renderer<'a, 'doc> {
    fn check_depth(&self, level: usize) -> Result<()> {
        if level > self.limit {
            return Err(crate::BoxError::from(Error::App(
                weavon_core::shared::text_from("The roff nesting depth exceeds the writer limit."),
            )));
        }
        Ok(())
    }

    fn blocks(
        &mut self,
        blocks: &'doc [Block],
        out: &mut String,
        lead: Lead,
        level: usize,
    ) -> Result<Lead> {
        self.check_depth(level)?;
        let mut lead = lead;
        for block in blocks {
            let next = self.block(block, out, lead, level)?;
            if lead != Lead::CslEntry {
                lead = next;
            }
        }
        Ok(lead)
    }

    fn block(
        &mut self,
        block: &'doc Block,
        out: &mut String,
        lead: Lead,
        level: usize,
    ) -> Result<Lead> {
        match block {
            Block::Para(text) | Block::Plain(text) => {
                return self.para(block, text, out, lead, level);
            }
            Block::Header(b) => return self.header(b, out, level),
            Block::CodeBlock(b) => {
                let (attr, code) = &**b;
                self.code_block(attr, code, out);
                self.first_para = true;
            }
            Block::RawBlock(b) => {
                let (format, text) = &**b;
                if format == self.format.name() {
                    line(out, text);
                } else {
                    return Ok(lead);
                }
            }
            Block::BlockQuote(blocks) => {
                let (start, end) = if self.format == Format::Man {
                    (".RS", ".RE")
                } else {
                    (".QS", ".QE")
                };
                line(out, start);
                self.first_para = true;
                self.blocks(blocks, out, Lead::First, level + 1)?;
                line(out, end);
                self.first_para = true;
            }
            Block::BulletList(items) => {
                let indent = if self.format == Format::Man { 2 } else { 3 };
                for item in items {
                    self.list_item(item, "\\(bu", indent, out, level + 1)?;
                }
                self.first_para = true;
            }
            Block::OrderedList(b) => {
                let (attributes, items) = &**b;
                let markers = (0..items.len())
                    .map(|index| marker(*attributes, index))
                    .collect::<Vec<_>>();
                let width = markers.iter().map(String::len).max().unwrap_or(0);
                for (marker, item) in markers.iter().zip(items) {
                    let extra = if self.format == Format::Man { 1 } else { 2 };
                    let mut tag = format!("{marker:>width$}");
                    if self.format == Format::Ms {
                        tag.insert(0, ' ');
                    }
                    self.list_item(
                        item,
                        &weavon_data::concat3("\"", &tag, "\""),
                        width + extra,
                        out,
                        level + 1,
                    )?;
                }
                self.first_para = true;
            }
            Block::DefinitionList(items) => self.definition_list(items, out, level)?,
            Block::HorizontalRule => {
                if self.format == Format::Man {
                    line(out, ".PP\n   *   *   *   *   *");
                } else {
                    line(out, ".HLINE");
                }
            }
            Block::LineBlock(lines) => {
                if lead != Lead::Bare {
                    match (self.format, lead) {
                        (Format::Man, Lead::After) => {}
                        (Format::Ms, _) => line(out, ".LP"),
                        _ => line(out, ".PP"),
                    }
                    self.first_para = false;
                }
                for (i, inlines) in lines.iter().enumerate() {
                    if i > 0 {
                        line(out, self.hard_break());
                    }
                    line(
                        out,
                        &self.render_inlines_mode(
                            inlines,
                            inline::Font::ROMAN,
                            level + 1,
                            false,
                            true,
                            false,
                            inline::LineBreakMode::Normal,
                        )?,
                    );
                }
            }
            Block::Div(b) => {
                let (attr, blocks) = &**b;
                if self.format == Format::Ms {
                    if attr.has_class("csl-bib-body") {
                        csl_macros(attr, out);
                        return self.blocks(blocks, out, lead, level + 1);
                    }
                    if attr.has_class("csl-entry") {
                        line(out, ".CSLENTRY");
                        let was_entry = std::mem::replace(&mut self.csl_entry, true);
                        let result = self.blocks(blocks, out, Lead::CslEntry, level + 1);
                        self.csl_entry = was_entry;
                        result?;
                        return Ok(lead);
                    }
                    self.first_para = true;
                    self.blocks(blocks, out, Lead::First, level + 1)?;
                    self.first_para = true;
                    return Ok(Lead::Normal);
                }
                return self.blocks(blocks, out, lead, level + 1);
            }
            Block::Figure(b) => {
                let (_, caption, blocks) = &**b;
                if let [Block::Plain(inlines) | Block::Para(inlines)] = blocks.as_slice()
                    && let [Inline::Image(b)] = inlines.as_slice()
                {
                    let (_, label, target) = &**b;
                    if self.format == Format::Ms {
                        line(
                            out,
                            &weavon_data::concat3(
                                "\\\" .IMAGE \"",
                                &(self.escape(&target.url)),
                                "\"",
                            ),
                        );
                        let cap_lines = self.unwrapped_line_count(&caption.long, level + 1)?;
                        let mut cap_out = String::new();
                        self.blocks(&caption.long, &mut cap_out, Lead::Bare, level + 1)?;
                        line(out, &weavon_data::prefix_u64(".ce ", cap_lines as u64));
                        line(out, &cap_out);
                        line(out, ".sp 1");
                        self.first_para = true;
                    } else {
                        let alt =
                            self.render_inlines(label, inline::Font::ROMAN, level + 1, false)?;
                        line(out, &weavon_data::concat3("[IMAGE: ", &alt, "]"));
                        self.blocks(&caption.long, out, Lead::Bare, level + 1)?;
                    }
                } else {
                    self.blocks(blocks, out, Lead::Bare, level + 1)?;
                    self.blocks(&caption.long, out, Lead::Bare, level + 1)?;
                }
            }
            Block::Table(table) => {
                self.write_table(table, out, level + 1)?;
                self.first_para = true;
            }
        }
        Ok(Lead::Normal)
    }

    fn para(
        &mut self,
        block: &'doc Block,
        text: &'doc [Inline],
        out: &mut String,
        lead: Lead,
        level: usize,
    ) -> Result<Lead> {
        if lead == Lead::CslEntry && matches!(block, Block::Para(_)) {
            let text = if let [Inline::Span(label_b), Inline::Span(body_b), ..] = text
                && label_b.0.has_class("csl-left-margin")
                && body_b.0.has_class("csl-right-inline")
            {
                let label = &label_b.1;
                let trailing_space =
                    matches!(label.last(), Some(Inline::Space | Inline::SoftBreak));
                let label = self.render_inlines(label, inline::Font::ROMAN, level, false)?;
                let separator = if trailing_space { " " } else { "" };
                line(
                    out,
                    &weavon_data::concat4(".IP \"", &label, separator, "\" 5"),
                );
                self.paragraph(&text[1..], level)?
            } else {
                line(out, ".CSLP");
                self.paragraph(text, level)?
            };
            line(out, &text);
            return Ok(Lead::CslEntry);
        }
        if matches!(block, Block::Para(_)) && lead != Lead::Bare {
            match (self.format, lead) {
                (Format::Man, Lead::After) => {}
                (Format::Ms, _) if self.first_para => line(out, ".LP"),
                _ => line(out, ".PP"),
            }
            self.first_para = false;
        }
        let text = self.paragraph(text, level)?;
        line(out, &text);
        Ok(Lead::Normal)
    }

    fn header(
        &mut self,
        heading: &'doc (i64, Attr, Vec<Inline>),
        out: &mut String,
        level: usize,
    ) -> Result<Lead> {
        let (n, attr, text) = heading;
        let font = if self.format == Format::Ms {
            inline::Font::BOLD
        } else {
            inline::Font::ROMAN
        };
        if self.format == Format::Man {
            let text_layout = self.render_inlines_mode(
                text,
                font,
                level,
                false,
                false,
                true,
                inline::LineBreakMode::Normal,
            )?;
            let request = if *n == 1 { ".SH" } else { ".SS" };
            line(out, &weavon_data::concat3(request, " ", &text_layout));
        } else {
            let text_layout = self.render_inlines_mode(
                text,
                font,
                level,
                false,
                false,
                false,
                inline::LineBreakMode::Drop,
            )?;
            let request = if self.options.number_sections
                && !attr.classes.iter().any(|c| c == "unnumbered")
            {
                ".NH"
            } else {
                ".SH"
            };
            line(
                out,
                &weavon_data::concat3(request, " ", &weavon_data::i64_str(*n)),
            );
            line(out, &text_layout);
            if self.pdf {
                line(
                    out,
                    &weavon_data::concat5(
                        ".pdfhref O ",
                        &weavon_data::i64_str(*n),
                        " \"",
                        &self.escape(&stringify(text)),
                        "\"",
                    ),
                );
                line(
                    out,
                    &weavon_data::concat4(
                        ".pdfhref M \"",
                        &self.options.identifier_prefix,
                        &self.escape(&attr.id),
                        "\"",
                    ),
                );
            }
        }
        self.first_para = true;
        Ok(Lead::After)
    }

    fn definition_list(
        &mut self,
        items: &'doc [(Vec<Inline>, Vec<Vec<Block>>)],
        out: &mut String,
        level: usize,
    ) -> Result<()> {
        for (term, definitions) in items {
            let ms = self.format == Format::Ms;
            let font = if ms {
                inline::Font::BOLD
            } else {
                inline::Font::ROMAN
            };
            let term = if ms {
                self.render_inlines_mode(
                    term,
                    font,
                    level + 1,
                    false,
                    false,
                    true,
                    inline::LineBreakMode::Space,
                )?
            } else {
                self.render_inlines_mode(
                    term,
                    font,
                    level + 1,
                    false,
                    true,
                    true,
                    inline::LineBreakMode::Normal,
                )?
            };
            if ms {
                line(
                    out,
                    &weavon_data::concat3(".IP \"\\f[B]", &term, "\\f[R]\" 3"),
                );
                for definition in definitions {
                    if let Some((first, rest)) = definition.split_first() {
                        self.block(first, out, Lead::Bare, level + 1)?;
                        line(out, ".RS 3");
                        self.blocks(rest, out, Lead::Normal, level + 1)?;
                        line(out, ".RE");
                    }
                }
            } else {
                line(out, ".TP");
                line(out, &term);
                let mut blocks = definitions.iter().flatten();
                if let Some(first) = blocks.next() {
                    self.block(first, out, Lead::Bare, level + 1)?;
                }
                let mut rest = blocks.peekable();
                if rest.peek().is_some() {
                    line(out, ".RS");
                    let mut lead = Lead::Normal;
                    for block in rest {
                        lead = self.block(block, out, lead, level + 1)?;
                    }
                    line(out, ".RE");
                }
            }
        }
        self.first_para = true;
        Ok(())
    }

    fn list_item(
        &mut self,
        item: &'doc [Block],
        tag: &str,
        indent: usize,
        out: &mut String,
        level: usize,
    ) -> Result<()> {
        self.check_depth(level)?;
        line(
            out,
            &weavon_data::concat4(".IP ", tag, " ", &weavon_data::usize_str(indent)),
        );
        if let Some((first, rest)) = item.split_first() {
            self.block(first, out, Lead::Bare, level)?;
            if !rest.is_empty() {
                let continuation = if self.format == Format::Man && tag.starts_with('"') {
                    indent.max(4)
                } else {
                    indent
                };
                line(out, &weavon_data::prefix_u64(".RS ", (continuation) as u64));
                self.blocks(rest, out, Lead::Normal, level)?;
                line(out, ".RE");
            }
        }
        Ok(())
    }

    fn hard_break(&self) -> &'static str {
        if self.format == Format::Man {
            ".PD 0\n.P\n.PD"
        } else {
            ".br"
        }
    }

    /// Returns the count of lines that `blocks` fill without line wrapping.
    /// Pandoc gives this count to `.ce` for a figure caption. The pass keeps
    /// no notes, messages or other state.
    fn unwrapped_line_count(&mut self, blocks: &'doc [Block], level: usize) -> Result<usize> {
        let (notes, first_para, cells) = (self.notes.len(), self.first_para, self.cells);
        self.wrap = false;
        self.ctx.hold_messages();
        let mut text = String::new();
        let result = self.blocks(blocks, &mut text, Lead::Bare, level);
        self.ctx.release_messages();
        self.wrap = true;
        self.notes.truncate(notes);
        (self.first_para, self.cells) = (first_para, cells);
        result?;
        Ok(text
            .lines()
            .count()
            .saturating_add(usize::from(text.ends_with(".br\n")))
            .max(1))
    }

    fn width(&self) -> Option<usize> {
        (self.wrap && self.options.wrap_text == WrapOption::WrapAuto)
            .then(|| usize::try_from(self.options.columns).unwrap_or(0))
    }

    fn variables(&mut self, doc: &'doc Pandoc, meta: &'doc Meta, body: &str) -> Result<Vars> {
        let mut vars = Vars::new();
        for (key, value) in &meta.0 {
            vars.insert(key.as_str(), self.meta(value, 0)?);
        }
        if self.format == Format::Man {
            let title = match doc.meta.get("title") {
                Some(MetaValue::MetaString(value)) => Some(self.meta_string(value)),
                Some(MetaValue::MetaInlines(value)) => Some(self.meta_inlines(value, 0)?),
                _ => None,
            };
            if let Some(title) = title {
                vars.insert("title", Val::text(title.render(None)));
            }
            self.man_title(doc, &mut vars);
            vars.insert("has-tables", Val::Bool(self.table));
        } else {
            let title = doc
                .meta
                .get("title")
                .map(stringify_meta)
                .unwrap_or_default();
            let author = doc
                .meta
                .get("author")
                .map_or_else(String::new, |val| match val {
                    MetaValue::MetaList(authors) => authors
                        .iter()
                        .map(stringify_meta)
                        .collect::<Vec<_>>()
                        .join("; "),
                    val => (stringify_meta(val)).into_string(),
                });
            vars.insert("title-meta", Val::text(self.escape(&title)));
            vars.insert("author-meta", Val::text(self.escape(&author)));
            vars.insert("has-inline-math", Val::Bool(self.inline_math));
            vars.0.entry("hyphenate".into()).or_insert(Val::Bool(true));
            vars.insert("toc", Val::Bool(self.options.table_of_contents));
            if self.highlighting
                && let Some(macros) = self.highlighting_macros()
            {
                vars.insert("highlighting-macros", Val::text(macros));
            }
        }
        vars.0.extend(self.options.variables.0.clone());
        vars.insert("body", Val::Simple(literal(body)));
        Ok(vars)
    }

    fn meta(&mut self, value: &'doc MetaValue, level: usize) -> Result<Val> {
        self.check_depth(level)?;
        Ok(match value {
            MetaValue::MetaBool(value) => Val::Bool(*value),
            MetaValue::MetaString(value) => Val::Simple(self.meta_string(value)),
            MetaValue::MetaInlines(value) => Val::Simple(self.meta_inlines(value, level)?),
            MetaValue::MetaBlocks(value) => {
                let mut text = String::new();
                self.blocks(value, &mut text, Lead::Bare, level + 1)?;
                Val::text(text.trim_end_matches('\n'))
            }
            MetaValue::MetaList(value) => {
                let mut out = Vec::with_capacity(value.len());
                for item in value {
                    out.push(self.meta(item, level + 1)?);
                }
                Val::List(out)
            }
            MetaValue::MetaMap(value) => {
                let mut out = Vars::new();
                for (key, item) in value {
                    out.0.insert(key.to_string(), self.meta(item, level + 1)?);
                }
                Val::Map(out)
            }
        })
    }

    fn man_title(&self, doc: &Pandoc, vars: &mut Vars) {
        let Some(title) = doc.meta.get("title").map(stringify_meta) else {
            return;
        };
        if let Some((before, after)) = title.split_once('(')
            && !before.trim().is_empty()
            && !before.trim().contains(' ')
            && let Some((section, tail)) = after.split_once(')')
            && section.starts_with(|ch: char| ch.is_ascii_digit())
        {
            vars.insert("title", Val::text(self.escape(before.trim())));
            vars.0
                .entry("section".into())
                .or_insert_with(|| Val::text(section));
            let (footer, header) = tail.split_once('|').unwrap_or((tail, ""));
            vars.0
                .entry("footer".into())
                .or_insert_with(|| Val::text(self.escape(footer.trim())));
            vars.0
                .entry("header".into())
                .or_insert_with(|| Val::text(self.escape(header.trim())));
        }
    }
}

fn words_in_strings(value: &mut MetaValue) {
    match value {
        MetaValue::MetaString(text) => {
            let is_space = |ch: char| matches!(ch, ' ' | '\t' | '\n' | '\r');
            let mut words = Vec::new();
            let mut rest = text.as_str();
            while let Some(first) = rest.chars().next() {
                let space = is_space(first);
                let end = rest.find(|ch| is_space(ch) != space).unwrap_or(rest.len());
                let (run, tail) = rest.split_at(end);
                words.push(match (space, run.contains('\n')) {
                    (false, _) => Inline::Str(run.into_text()),
                    (true, true) => Inline::SoftBreak,
                    (true, false) => Inline::Space,
                });
                rest = tail;
            }
            *value = MetaValue::MetaInlines(words);
        }
        MetaValue::MetaList(items) => {
            for item in items {
                words_in_strings(item);
            }
        }
        MetaValue::MetaMap(items) => {
            for item in items.values_mut() {
                words_in_strings(item);
            }
        }
        _ => {}
    }
}

fn line(out: &mut String, text: &str) {
    if !text.is_empty() {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(text);
    }
}

fn marker(
    ListAttributes {
        start,
        style,
        delim,
    }: ListAttributes,
    index: usize,
) -> String {
    use ListNumberStyle::{LowerAlpha, LowerRoman, UpperAlpha, UpperRoman};
    let number = start.saturating_add(i64::try_from(index).unwrap_or(i64::MAX));
    let mut text = match style {
        LowerAlpha | UpperAlpha if number > 0 => {
            let mut n = number;
            let mut letters = Vec::new();
            while n > 0 {
                n -= 1;
                letters.push(char::from(b'a' + (n % 26) as u8));
                n /= 26;
            }
            letters.into_iter().rev().collect::<String>()
        }
        LowerRoman | UpperRoman if (1..=3999).contains(&number) => {
            let mut n = number;
            let mut roman = String::new();
            for (value, digit) in [
                (1000, "m"),
                (900, "cm"),
                (500, "d"),
                (400, "cd"),
                (100, "c"),
                (90, "xc"),
                (50, "l"),
                (40, "xl"),
                (10, "x"),
                (9, "ix"),
                (5, "v"),
                (4, "iv"),
                (1, "i"),
            ] {
                while n >= value {
                    roman.push_str(digit);
                    n -= value;
                }
            }
            roman
        }
        _ => number.to_string(),
    };
    if matches!(style, UpperAlpha | UpperRoman) {
        text.make_ascii_uppercase();
    }
    match delim {
        ListNumberDelim::TwoParens => weavon_data::concat3("(", &text, ")"),
        ListNumberDelim::OneParen => weavon_data::concat2(&text, ")"),
        _ => weavon_data::concat2(&text, "."),
    }
}

fn protect(text: &str) -> String {
    if text.starts_with('.') {
        weavon_data::concat2("\\&", text)
    } else {
        text.into()
    }
}

fn render_parts(parts: Vec<Doc>, width: Option<usize>) -> String {
    weavon_layout::hcat(parts).render(width)
}

fn csl_macros(attr: &Attr, out: &mut String) {
    line(
        out,
        ".nr PI 3n
.de CSLENTRY",
    );
    if attr
        .get("entry-spacing")
        .and_then(weavon_data::parse_i64)
        .is_some_and(|n| n > 0)
    {
        line(out, ".sp");
    }
    line(
        out,
        "..
.de CSLP",
    );
    line(
        out,
        if attr.has_class("hanging-indent") {
            ".XP"
        } else {
            ".LP"
        },
    );
    line(out, "..");
}
