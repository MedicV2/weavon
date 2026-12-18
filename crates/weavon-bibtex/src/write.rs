use crate::CrateResult as Result;
use weavon_ast::{Attr, Block, Inline, Meta, MetaValue, Pandoc, Text};
use weavon_citeproc::case_transform::add_text_case;
use weavon_citeproc::reference::{Date, DateParts, raw_date_edtf};
use weavon_citeproc::types::TextCase;
use weavon_core::shared::meta_context::meta_to_context;
use weavon_core::shared::stringify_meta;
use weavon_core::{Context, Extension, WrapOption, WriterOptions};
use weavon_layout::{Doc, braces, hang, literal, space};
use weavon_templates::Val;

use crate::{Fields, bib::MONTHS, depth_error, words};

pub(crate) fn write(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
    latex: bool,
) -> Result<Text> {
    let body = entries(doc, options, context, latex)?;
    let Some(template) = &options.template else {
        return Ok(weavon_core::shared::text_owned(body));
    };
    // Pandoc gives the template only the variables, never the metadata.
    let mut fields = meta_to_context(
        &Meta::default(),
        &options.variables,
        context.limits.max_nesting_depth,
        &mut |_| Ok(Doc::default()),
        &mut |_| Ok(Doc::default()),
    )?;
    fields.insert("body", Val::text(body.strip_suffix('\n').unwrap_or(&body)));
    (context
        .render_template_owned(template, fields, None)
        .map(Into::into))
    .map_err(Into::into)
}

fn entries(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
    latex: bool,
) -> Result<String> {
    let Some(MetaValue::MetaList(entries)) = doc.meta.get("references") else {
        return Ok(String::new());
    };
    let mut options = options.clone();
    options.extensions.disable(Extension::Smart);
    if options.wrap_text == WrapOption::WrapPreserve {
        options.wrap_text = WrapOption::WrapNone;
    }
    let width = if options.wrap_text == WrapOption::WrapAuto {
        usize::try_from(options.columns).ok()
    } else {
        None
    };
    let mut output = String::new();
    // Each field renders the whole template, so its text has a total budget.
    let mut template_budget = context.limits.max_input_size;
    for entry in entries {
        let MetaValue::MetaMap(map) = entry else {
            continue;
        };
        let Some(id) = map
            .get("id")
            .filter(|value| !matches!(value, MetaValue::MetaBool(_) | MetaValue::MetaMap(_)))
        else {
            continue;
        };
        check_metadata(entry, context.limits.max_nesting_depth)?;
        let mut writer = EntryWriter {
            map,
            options: &options,
            context,
            latex,
            fields: Vec::new(),
            template_budget: &mut template_budget,
        };
        let kind = writer.fields()?;
        output.push_str(&weavon_data::concat5(
            "@",
            kind,
            "{",
            &stringify_meta(id),
            ",\n",
        ));
        let count = writer.fields.len();
        for (index, field) in writer.fields.into_iter().enumerate() {
            let field = if index + 1 < count {
                field + literal(",")
            } else {
                field
            };
            output.push_str(&field.render(width));
            output.push('\n');
        }
        output.push_str("}\n");
    }
    Ok(output)
}

enum Node<'a> {
    Meta(&'a MetaValue),
    Inlines(&'a [Inline]),
    Blocks(&'a [Block]),
}

fn check_metadata(root: &MetaValue, limit: usize) -> Result<()> {
    let limit = limit.min(128);
    let mut stack = vec![(Node::Meta(root), 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth > limit {
            return Err(crate::BoxError::from(depth_error()));
        }
        let next = depth + 1;
        match node {
            Node::Meta(MetaValue::MetaMap(map)) => {
                stack.extend(map.values().map(|value| (Node::Meta(value), next)));
            }
            Node::Meta(MetaValue::MetaList(items)) => {
                stack.extend(items.iter().map(|value| (Node::Meta(value), next)));
            }
            Node::Meta(MetaValue::MetaInlines(parts)) => stack.push((Node::Inlines(parts), next)),
            Node::Meta(MetaValue::MetaBlocks(blocks)) => stack.push((Node::Blocks(blocks), next)),
            Node::Meta(_) => {}
            Node::Inlines(parts) => {
                for part in parts {
                    match part {
                        Inline::Emph(parts)
                        | Inline::Underline(parts)
                        | Inline::Strong(parts)
                        | Inline::Strikeout(parts)
                        | Inline::Superscript(parts)
                        | Inline::Subscript(parts)
                        | Inline::SmallCaps(parts)
                        | Inline::Quoted(_, parts) => stack.push((Node::Inlines(parts), next)),
                        Inline::Span(b) => {
                            let (_, parts) = &**b;
                            stack.push((Node::Inlines(parts), next))
                        }
                        Inline::Image(b) | Inline::Link(b) => {
                            let (_, parts, _) = &**b;
                            stack.push((Node::Inlines(parts), next))
                        }
                        Inline::Cite(b) => {
                            let (citations, parts) = &**b;
                            stack.push((Node::Inlines(parts), next));
                            for citation in citations {
                                stack.push((Node::Inlines(&citation.prefix), next));
                                stack.push((Node::Inlines(&citation.suffix), next));
                            }
                        }
                        Inline::Note(blocks) => stack.push((Node::Blocks(blocks), next)),
                        _ => {}
                    }
                }
            }
            Node::Blocks(blocks) => {
                for block in blocks {
                    let mut push = |node| stack.push((node, next));
                    match block {
                        Block::Plain(parts) | Block::Para(parts) => push(Node::Inlines(parts)),
                        Block::Header(b) => {
                            let (_, _, parts) = &**b;
                            push(Node::Inlines(parts))
                        }
                        Block::LineBlock(lines) => {
                            for line in lines {
                                push(Node::Inlines(line));
                            }
                        }
                        Block::BlockQuote(blocks) => push(Node::Blocks(blocks)),
                        Block::Div(b) => {
                            let (_, blocks) = &**b;
                            push(Node::Blocks(blocks))
                        }
                        Block::BulletList(items) => {
                            for blocks in items {
                                push(Node::Blocks(blocks));
                            }
                        }
                        Block::OrderedList(b) => {
                            let (_, items) = &**b;
                            for blocks in items {
                                push(Node::Blocks(blocks));
                            }
                        }
                        Block::DefinitionList(items) => {
                            for (term, definitions) in items {
                                push(Node::Inlines(term));
                                for blocks in definitions {
                                    push(Node::Blocks(blocks));
                                }
                            }
                        }
                        Block::Figure(b) => {
                            let (_, caption, body) = &**b;
                            if let Some(short) = &caption.short {
                                push(Node::Inlines(short));
                            }
                            push(Node::Blocks(&caption.long));
                            push(Node::Blocks(body));
                        }
                        Block::Table(table) => {
                            if let Some(short) = &table.caption.short {
                                push(Node::Inlines(short));
                            }
                            push(Node::Blocks(&table.caption.long));
                            let rows = table.head.rows.iter().chain(&table.foot.rows).chain(
                                table
                                    .bodies
                                    .iter()
                                    .flat_map(|body| body.head.iter().chain(&body.body)),
                            );
                            for cell in rows.flat_map(|row| &row.cells) {
                                push(Node::Blocks(&cell.content));
                            }
                        }
                        Block::CodeBlock(_) | Block::RawBlock(_) | Block::HorizontalRule => {}
                    }
                }
            }
        }
    }
    Ok(())
}

struct EntryWriter<'a> {
    map: &'a Fields,
    options: &'a WriterOptions,
    context: &'a mut Context,
    latex: bool,
    fields: Vec<Doc>,
    template_budget: &'a mut u64,
}

impl EntryWriter<'_> {
    fn fields(&mut self) -> Result<&'static str> {
        let kind = self.text("type");
        let genre = self.text("genre");
        let lang = self.text("language");
        let bib_kind = match kind.as_str() {
            "chapter"
                if self.map.contains_key("editor") && self.map.contains_key("container-title") =>
            {
                "incollection"
            }
            "chapter" | "entry-encyclopedia" if !self.latex || kind == "chapter" => "inbook",
            "entry-encyclopedia" => "inreference",
            "thesis" if genre == "mathesis" => "mastersthesis",
            "thesis" => "phdthesis",
            "report" if self.latex => "report",
            "report" => "techreport",
            other => match weavon_data::cold::lookup(weavon_data::cold::BIBTEX_WRITE_KIND, other) {
                Some(mapped)
                    if self.latex
                        || weavon_ast::is_name!(
                            mapped,
                            "article" | "book" | "booklet" | "inproceedings" | "unpublished"
                        ) =>
                {
                    mapped
                }
                _ => "misc",
            },
        };
        for (key, target) in [
            ("author", "author"),
            ("editor", "editor"),
            ("translator", "translator"),
            ("container-author", "bookauthor"),
        ] {
            if let Some(value) = self.map.get(key) {
                self.render(target, &render_names(value))?;
            }
        }
        self.normal("publisher", "publisher")?;
        if let Some(value) = self.map.get("title") {
            let mut content = inlines(value);
            if lang.is_empty() || lang == "en" || lang.starts_with("en-") {
                let mut first = true;
                protect_title(&mut content, &mut first);
                content = add_text_case(
                    None,
                    TextCase::TitleCase,
                    content,
                    self.context.limits.max_nesting_depth,
                )
                .map_err(|_| depth_error())?;
            } else if !self.latex {
                content = vec![Inline::span(Attr::default(), content)];
            }
            self.render("title", &content)?;
        }
        weavon_ast::match_name! { bib_kind,
            "article" | "review" => self.normal("container-title", "journal")?,
            "inbook" | "incollection" | "inreference" | "inproceedings" => {
                self.normal("container-title", "booktitle")?;
            },
            _ => {}
        }
        for (key, target) in [
            ("collection-title", "series"),
            ("edition", "edition"),
            ("volume", "volume"),
            ("number-of-volumes", "volumes"),
        ] {
            self.normal(key, target)?;
        }
        for key in ["issue", "collection-number", "number"] {
            if self.map.contains_key(key) {
                self.normal(key, "number")?;
                break;
            }
        }
        self.normal("page", "pages")?;
        if self.latex {
            self.normal("version", "version")?;
        }
        let thesis_type = match genre.as_str() {
            "mathesis" => "mastersthesis",
            "phdthesis" => "phdthesis",
            _ => "",
        };
        self.field("type", literal(thesis_type));
        self.dates()?;
        self.normal("publisher-place", "address")?;
        if !self.latex {
            self.normal("note", "note")?;
        }
        for (key, target) in [
            ("URL", "url"),
            ("DOI", "doi"),
            ("ISBN", "isbn"),
            ("ISSN", "issn"),
        ] {
            if !self.latex && matches!(target, "isbn" | "issn") {
                continue;
            }
            let text = self
                .map
                .get(key)
                .or_else(|| self.map.get(target))
                .map(stringify_meta);
            if let Some(text) = text.filter(|text| !text.is_empty()) {
                self.field(target, literal(text));
            }
        }
        if self.latex {
            self.normal("note", "note")?;
            self.normal("language", "langid")?;
        }
        self.normal("abstract", "abstract")?;
        self.normal("annote", "annote")?;
        if self.latex {
            let subtype = match kind.as_str() {
                "article-magazine" => "magazine",
                "article-newspaper" => "newspaper",
                _ => "",
            };
            self.field("entrysubtype", literal(subtype));
        }
        Ok(bib_kind)
    }

    fn text(&self, key: &str) -> Text {
        self.map.get(key).map(stringify_meta).unwrap_or_default()
    }

    fn normal(&mut self, key: &str, target: &str) -> Result<()> {
        if let Some(value) = self.map.get(key) {
            self.render(target, &inlines(value))?;
        }
        Ok(())
    }

    fn field(&mut self, key: &str, contents: Doc) {
        if !contents.is_empty() {
            self.push_field(key, contents);
        }
    }

    fn push_field(&mut self, key: &str, contents: Doc) {
        self.fields.push(hang(
            4,
            literal(weavon_data::concat3("  ", key, " = ")),
            braces(contents),
        ));
    }

    fn render(&mut self, key: &str, inlines: &[Inline]) -> Result<()> {
        if inlines.is_empty() {
            return Ok(());
        }
        let contents = if self.options.template.is_some() {
            // Pandoc renders each field as a standalone LaTeX document with
            // the template, and then joins the words of that text.
            let field = Pandoc {
                meta: Meta::default(),
                blocks: vec![Block::Plain(inlines.to_vec())],
            };
            let text = weavon_latex::write_latex(&field, self.options, self.context)?;
            *self.template_budget = self
                .template_budget
                .checked_sub(text.len() as u64)
                .ok_or_else(|| {
                    crate::app_err("the standalone fields exceed the input size limit")
                })?;
            let mut words = text.split_whitespace().map(literal);
            let first = words.next().unwrap_or_default();
            words.fold(first, |doc, word| doc + space() + word)
        } else {
            weavon_latex::inlines_to_doc(inlines, self.options, self.context)?
        };
        self.field(key, contents);
        Ok(())
    }

    fn dates(&mut self) -> Result<()> {
        if self.latex {
            for (key, target) in [
                ("issued", "date"),
                ("event-date", "eventdate"),
                ("accessed", "urldate"),
            ] {
                if let Some(value) = self.map.get(key) {
                    let date = date(value).unwrap_or_default();
                    let mut value = date
                        .parts
                        .iter()
                        .map(|parts| match parts.0.as_slice() {
                            [year, rest @ ..] => {
                                let mut text = if *year == 0 {
                                    "00".into()
                                } else {
                                    weavon_data::i64_str(*year)
                                };
                                for part in rest.iter().take(2) {
                                    text.push('-');
                                    weavon_data::push_i64_padded(&mut text, *part, 2);
                                }
                                text
                            }
                            [] => String::new(),
                        })
                        .collect::<Vec<_>>()
                        .join("/");
                    if date.circa && !value.is_empty() {
                        value.push('~');
                    }
                    if value.is_empty() {
                        self.push_field(target, literal(value));
                    } else {
                        self.render(target, &words(&value))?;
                    }
                }
            }
        } else if let Some(date) = self.map.get("issued").and_then(date)
            && date.parts.len() <= 2
        {
            let years = date
                .parts
                .iter()
                .map(|p| {
                    p.0.first()
                        .map(|year| weavon_data::prefix_i64_padded("", *year, 4))
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>();
            self.field("year", literal(years.join("--")));
            let mut months = Some(Vec::with_capacity(date.parts.len()));
            for p in &date.parts {
                let Some(&month) = p.0.get(1) else {
                    months = None;
                    break;
                };
                let name = usize::try_from(month)
                    .ok()
                    .and_then(|month| month.checked_sub(1))
                    .and_then(|index| MONTHS.get(index));
                if let Some(vec) = &mut months {
                    vec.push(name.map_or_else(|| month.to_string(), |name| (*name).to_owned()));
                }
            }
            if let Some(months) = months {
                self.field("month", literal(months.join("--")));
            }
        }
        Ok(())
    }
}

fn inlines(value: &MetaValue) -> Vec<Inline> {
    match value {
        MetaValue::MetaInlines(parts) => parts.clone(),
        MetaValue::MetaBlocks(blocks) => {
            let mut out = Vec::new();
            for block in blocks {
                if let Block::Plain(parts) | Block::Para(parts) = block {
                    if !out.is_empty() {
                        out.push(Inline::Space);
                    }
                    out.extend_from_slice(parts);
                }
            }
            out
        }
        MetaValue::MetaString(text) => words(text),
        MetaValue::MetaBool(_) | MetaValue::MetaMap(_) | MetaValue::MetaList(_) => Vec::new(),
    }
}

fn protect_title(parts: &mut [Inline], first: &mut bool) {
    for item in parts {
        match item {
            Inline::Str(text) if !text.is_empty() => {
                if !*first && text.chars().any(char::is_uppercase) {
                    let inner = Inline::Str(std::mem::take(text));
                    *item = Inline::span(protected_attr(), vec![inner]);
                }
                *first = false;
            }
            Inline::Span(b) if b.0.is_empty() || b.0.has_class("nocase") => {
                let (_, items) = &mut **b;
                protect_title(items, &mut false);
                *first = false;
            }
            Inline::Span(_) | Inline::SmallCaps(_) | Inline::Math(_, _) => *first = false,
            Inline::Emph(items)
            | Inline::Strong(items)
            | Inline::Quoted(_, items)
            | Inline::Underline(items)
            | Inline::Strikeout(items) => protect_title(items, first),
            Inline::Link(b) => {
                let (_, items, _) = &mut **b;
                protect_title(items, first)
            }
            _ => {}
        }
    }
}

fn protected_attr() -> Attr {
    Attr::new(
        "",
        vec![
            weavon_core::shared::text_from("nocase"),
            weavon_core::shared::text_from("bibtex-protected"),
        ],
        Vec::new(),
    )
}

fn render_names(value: &MetaValue) -> Vec<Inline> {
    let items = match value {
        MetaValue::MetaList(items) => items.as_slice(),
        item => std::slice::from_ref(item),
    };
    let mut out = Vec::new();
    for item in items {
        let parts = if let MetaValue::MetaMap(map) = item {
            let get = |key| map.get(key).map(stringify_meta).filter(|v| !v.is_empty());
            if let Some(literal) = get("literal") {
                literal_name(&literal)
            } else {
                let last = ["non-dropping-particle", "family", "suffix"]
                    .into_iter()
                    .filter_map(get)
                    .collect::<Vec<_>>()
                    .join(" ");
                let first = ["given", "dropping-particle"]
                    .into_iter()
                    .filter_map(get)
                    .collect::<Vec<_>>()
                    .join(" ");
                words(&if first.is_empty() {
                    last
                } else {
                    weavon_data::concat3(&last, ", ", &first)
                })
            }
        } else {
            literal_name(&stringify_meta(item))
        };
        if !parts.is_empty() {
            if !out.is_empty() {
                out.extend([
                    Inline::Space,
                    Inline::Str(weavon_core::shared::text_from("and")),
                    Inline::Space,
                ]);
            }
            out.extend(parts);
        }
    }
    out
}

fn literal_name(text: &str) -> Vec<Inline> {
    if text.is_empty() {
        Vec::new()
    } else {
        vec![Inline::span(Attr::default(), words(text))]
    }
}

fn date(value: &MetaValue) -> Option<Date> {
    match value {
        MetaValue::MetaMap(map) => {
            if let Some(raw) = map.get("raw") {
                return raw_date_edtf(&stringify_meta(raw));
            }
            let parts = if let Some(MetaValue::MetaList(dates)) = map.get("date-parts") {
                dates
                    .iter()
                    .filter_map(|date| {
                        let MetaValue::MetaList(parts) = date else {
                            return None;
                        };
                        Some(DateParts(
                            parts
                                .iter()
                                .take(3)
                                .map(|p| stringify_meta(p).parse().unwrap_or(0))
                                .collect(),
                        ))
                    })
                    .collect()
            } else {
                date_parts(map).into_iter().collect()
            };
            let circa = map
                .get("circa")
                .is_some_and(|b| stringify_meta(b) == "true");
            Some(Date {
                parts,
                circa,
                ..Date::default()
            })
        }
        MetaValue::MetaList(dates) => {
            let parts = dates
                .iter()
                .filter_map(|value| {
                    let MetaValue::MetaMap(map) = value else {
                        return None;
                    };
                    date_parts(map)
                })
                .collect();
            Some(Date {
                parts,
                ..Date::default()
            })
        }
        _ => raw_date_edtf(&stringify_meta(value)),
    }
}

fn date_parts(map: &Fields) -> Option<DateParts> {
    let get = |key| {
        map.get(key)
            .and_then(|value| stringify_meta(value).parse::<i64>().ok())
    };
    let year = get("year")?;
    let mut parts = vec![year];
    if let Some(month) = get("month").or_else(|| get("season")?.checked_add(20)) {
        parts.push(month);
        if let Some(day) = get("day") {
            parts.push(day);
        }
    }
    Some(DateParts(parts))
}
