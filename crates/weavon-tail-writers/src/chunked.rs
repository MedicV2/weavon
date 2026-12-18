use crate::CrateResult as Result;
use weavon_archive::{
    media::{hashed_media_path, is_safe_media_path},
    zip::ArchiveWriter,
};
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::walk::{query_inlines, walk_inlines_mut};
use weavon_ast::{Block, Inline, Pandoc};
use weavon_core::shared::chunks::{Chunk, split_into_chunks};
use weavon_core::shared::{auto_identifier, stringify, stringify_meta};
use weavon_core::{BinaryWriter, Context, Error, WriterOptions};
use weavon_html::shared::{escape_attribute, escape_text};
use weavon_templates::{Context as TemplateContext, Val};

pub(super) struct ChunkedHtml;

struct Section {
    id: String,
    title: String,
    level: i64,
    number: Option<String>,
    path: String,
    children: Vec<usize>,
    unlisted: bool,
}

struct Page {
    path: String,
    title: String,
    up: usize,
    blocks: Vec<Block>,
}

impl BinaryWriter for ChunkedHtml {
    fn renders_template(&self) -> bool {
        true
    }

    fn write(
        &self,
        doc: &Pandoc,
        options: &WriterOptions,
        context: &mut Context,
    ) -> weavon_core::Result<Vec<u8>> {
        write_inner(doc, options, context).map_err(Into::into)
    }
}

fn write_inner(doc: &Pandoc, options: &WriterOptions, context: &mut Context) -> Result<Vec<u8>> {
    super::validate(doc, context)?;
    let depth = context.limits.max_nesting_depth;
    let template = match &options.template {
        Some(template) => template.clone(),
        None => super::default_template("chunkedhtml", depth)?,
    };
    let writer = weavon_html::writer("html5")
        .ok_or_else(|| Error::UnknownWriter(weavon_core::shared::text_from("html5")))?;
    let title = doc
        .meta
        .get("title")
        .map_or_else(String::new, |v| stringify_meta(v).into_string());
    let title_slug = auto_identifier(
        &[Inline::Str(weavon_core::shared::text_from(title.as_str()))],
        options.extensions,
    );
    // Limit the depth of recursive section and HTML processing.
    let mut chunks = split_into_chunks(
        doc,
        options.split_level,
        &options.chunk_template,
        true,
        depth.min(128),
    )?;
    let path_changes = rename_chunk_paths(&mut chunks, options, &title_slug, &title);
    let (mut pages, sections, media_order) = index_chunks(chunks, title, &path_changes, options);

    let limits = context.limits;
    if pages
        .len()
        .saturating_add(1)
        .saturating_add(media_order.len())
        > limits.max_archive_entries
    {
        return Err(crate::BoxError::from(crate::app_err(
            "The ZIP archive has too many entries.",
        )));
    }
    let sitemap = sitemap(&sections);
    let mut remaining = limits.max_input_size;
    super::charge_output(&mut remaining, sitemap.len())?;
    let timestamp = context
        .host()
        .environment_variable("SOURCE_DATE_EPOCH")
        .and_then(|time| time.parse().ok())
        .unwrap_or_else(|| context.host().current_time().unix_seconds);
    let mut archive = ArchiveWriter::with_input_limit(limits.max_archive_size);
    let mut used: Vec<String> = Vec::new();
    add(
        &mut archive,
        &mut used,
        "sitemap.json",
        sitemap.as_bytes(),
        timestamp,
        limits.max_archive_entries,
    )?;
    let toc = options.table_of_contents.then(|| toc(&sections, options));
    let mut page_options = options.clone();
    page_options.template = Some(template);
    page_options.table_of_contents = false;
    page_options.number_sections = false;
    page_options.section_divs = false;
    if page_options.variables.get("lang").is_none() && doc.meta.get("lang").is_none() {
        page_options.variables.insert("lang", Val::text(""));
    }
    let media = collect_media(media_order, context, limits.max_archive_size)?;
    let mut bodies = Vec::new();
    for page in &mut pages {
        bodies.push(std::mem::take(&mut page.blocks));
    }
    for (index, blocks) in bodies.into_iter().enumerate() {
        let page = pages.at(index);
        if used.contains(&page.path) {
            continue;
        }
        let mut current = page_options.clone();
        let title = if page.title.is_empty() {
            "-"
        } else {
            &page.title
        };
        current
            .variables
            .insert("pagetitle", Val::text(escape_attribute(title, false)));
        if index > 0 {
            current.variables.insert("up", nav(pages.at(page.up)));
            current.variables.insert("top", nav(pages.at(0)));
            current
                .variables
                .insert("previous", nav(pages.at(index - 1)));
        } else if let Some(toc) = &toc {
            current.variables.insert("toc", Val::Bool(true));
            current
                .variables
                .insert("table-of-contents", Val::text(toc));
        }
        if let Some(next) = pages.get(index + 1) {
            current.variables.insert("next", nav(next));
        }
        if remaining == 0 {
            return Err(crate::BoxError::from(super::output_limit_error()));
        }
        let page_doc = Pandoc {
            meta: doc.meta.clone(),
            blocks,
        };
        context.limits.max_nesting_depth = depth.saturating_add(1);
        context.limits.max_input_size = remaining;
        let rendered = writer.write(&page_doc, &current, context);
        context.limits = limits;
        let mut html = rendered?.into_bytes();
        if options.template.is_none() && !html.ends_with(b"\n") {
            html.push(b'\n');
        }
        super::charge_output(&mut remaining, html.len())?;
        add(
            &mut archive,
            &mut used,
            &page.path,
            &html,
            timestamp,
            limits.max_archive_entries,
        )?;
    }
    for (path, bytes) in media {
        add(
            &mut archive,
            &mut used,
            &path,
            &bytes,
            timestamp,
            limits.max_archive_entries,
        )?;
    }
    let result = archive
        .finish()
        .map_err(|error| Error::App(error.to_string().into()))?;
    if result.len() as u64 > limits.max_archive_size {
        return Err(crate::BoxError::from(crate::app_err(
            "The ZIP archive exceeds the size limit.",
        )));
    }
    Ok(result)
}

fn rename_chunk_paths(
    chunks: &mut [Chunk],
    options: &WriterOptions,
    title_slug: &str,
    title: &str,
) -> Vec<(weavon_ast::Text, String)> {
    let mut path_changes: Vec<(weavon_ast::Text, String)> = Vec::new();
    for chunk in chunks {
        let path = if chunk.level == 0 {
            preamble_path(&options.chunk_template, title_slug, title)
        } else {
            safe_path(&chunk.path)
        };
        if !path_changes.iter().any(|(k, _)| *k == chunk.path) {
            path_changes.push((chunk.path.clone(), path.clone()));
        }
        chunk.path = path.into();
    }
    path_changes
}

fn index_chunks(
    chunks: Vec<Chunk>,
    title: String,
    path_changes: &[(weavon_ast::Text, String)],
    options: &WriterOptions,
) -> (Vec<Page>, Vec<Section>, Vec<weavon_ast::Text>) {
    let mut pages = vec![Page {
        path: "index.html".into(),
        title: title.clone(),
        up: 0,
        blocks: vec![],
    }];
    let mut sections = vec![Section {
        id: String::new(),
        title,
        level: 0,
        number: None,
        path: "index.html".into(),
        children: vec![],
        unlisted: false,
    }];
    let mut ancestors = vec![0];
    let mut chunk_ancestors: Vec<(i64, usize)> = Vec::new();
    let mut preamble = 0;
    let mut media_seen: Vec<weavon_ast::Text> = Vec::new();
    let mut media_order = Vec::new();

    for mut chunk in chunks {
        let page = pages.len();
        query_inlines(&chunk.blocks, |inline| {
            if let Inline::Image(b) = inline
                && !b.2.url.contains(':')
                && is_safe_media_path(&b.2.url)
                && !media_seen.contains(&b.2.url)
            {
                let (_, _, target) = &**b;
                media_seen.push(target.url.clone());
                media_order.push(target.url.clone());
            }
        });
        walk_inlines_mut(&mut chunk.blocks, |inline| {
            if let Inline::Link(b) = inline
                && let Some((path, id)) = b.2.url.rsplit_once('#')
                && let Some((_, replacement)) = path_changes.iter().find(|(k, _)| k == path)
            {
                let new_url = weavon_core::shared::text_owned(weavon_data::concat4(
                    replacement,
                    "#",
                    &(options.identifier_prefix),
                    id,
                ));
                b.2.url = new_url;
            }
        });
        if chunk.level == 0 {
            preamble = page;
        }
        let mut parent = preamble;
        while let Some(&(level, _)) = chunk_ancestors.last() {
            if level < chunk.level {
                break;
            }
            chunk_ancestors.pop();
        }
        if let Some(&(_, up)) = chunk_ancestors.last() {
            parent = up;
        }
        if preamble != page {
            chunk_ancestors.push((chunk.level, page));
        } else {
            parent = 0;
        }
        let mut blocks = Vec::new();
        flatten_sections(
            chunk.blocks,
            &chunk.path,
            options,
            &mut sections,
            &mut ancestors,
            &mut blocks,
        );
        let page_title = if chunk.level == 0 {
            pages.at(0).title.clone()
        } else {
            stringify(&chunk.title).into_string()
        };
        pages.push(Page {
            path: chunk.path.into_string(),
            title: page_title,
            up: parent,
            blocks,
        });
    }
    (pages, sections, media_order)
}

fn collect_media(
    media_order: Vec<weavon_ast::Text>,
    context: &mut Context,
    max_size: u64,
) -> Result<Vec<(weavon_ast::Text, Vec<u8>)>> {
    let mut media = Vec::new();
    let mut media_bytes = 0u64;
    for source in media_order {
        let bytes = super::resource::fetch(&source, context)?;
        media_bytes = media_bytes
            .checked_add(bytes.len() as u64)
            .filter(|&total| total <= max_size)
            .ok_or_else(|| crate::app_err("The ZIP resources exceed the size limit."))?;
        media.push((source, bytes));
    }
    Ok(media)
}

fn add(
    archive: &mut ArchiveWriter,
    paths: &mut Vec<String>,
    path: &str,
    bytes: &[u8],
    time: i64,
    max: usize,
) -> Result<()> {
    if paths.iter().any(|p| p == path) {
        return Ok(());
    }
    if paths.len() >= max {
        return Err(crate::BoxError::from(crate::app_err(
            "The ZIP archive has too many entries.",
        )));
    }
    archive
        .write_deflated_with_time(path, bytes, Some(time))
        .map_err(|error| Error::App(error.to_string().into()))?;
    paths.push(path.into());
    Ok(())
}

fn nav(page: &Page) -> Val {
    let mut map = TemplateContext::new();
    map.insert("url", Val::text(escape_attribute(&page.path, false)));
    map.insert("title", Val::text(escape_text(&page.title, false)));
    Val::Map(map)
}

fn preamble_path(template: &str, id: &str, title: &str) -> String {
    let mut rest = template;
    let mut path = String::new();
    while let Some((before, after)) = rest.split_once('%') {
        path.push_str(before);
        match after.as_bytes().first() {
            Some(b'i') => {
                path.push_str(id);
                path.push_str("-1");
            }
            Some(b'n') => path.push_str("001"),
            Some(b's') => path.push('0'),
            Some(b'h') => path.push_str(title),
            _ => {
                path.push('%');
                rest = after;
                continue;
            }
        }
        rest = weavon_core::shared::str_from(after, 1);
    }
    path.push_str(rest);
    safe_path(&path)
}

fn safe_path(path: &str) -> String {
    let clean = path.replace(['/', '\\'], "");
    if is_safe_media_path(&clean) {
        clean
    } else {
        hashed_media_path(path, path.as_bytes()).into_string()
    }
}

fn flatten_sections(
    blocks: Vec<Block>,
    path: &str,
    options: &WriterOptions,
    sections: &mut Vec<Section>,
    ancestors: &mut Vec<usize>,
    output: &mut Vec<Block>,
) {
    let mut work: Vec<_> = blocks.into_iter().rev().collect();
    while let Some(block) = work.pop() {
        let Block::Div(b) = block else {
            output.push(block);
            continue;
        };
        let (mut section, blocks) = *b;
        let mut iter = blocks.into_iter();
        let Some(mut first) = iter.next() else {
            output.push(Block::div(section, vec![]));
            continue;
        };
        if let Block::Header(b) = &mut first
            && section
                .classes
                .first()
                .is_some_and(|class| class == "section")
        {
            let (level, attr, inlines) = &mut **b;
            let level = *level;
            while ancestors.len() > 1
                && ancestors
                    .last()
                    .is_some_and(|index| sections.at(*index).level >= level)
            {
                ancestors.pop();
            }
            let number = section.get("number").map(str::to_owned);
            let id = std::mem::take(&mut section.id);
            let title = stringify(inlines);
            let index = sections.len();
            if let Some(&parent) = ancestors.last() {
                sections[parent].children.push(index);
            }
            sections.push(Section {
                id: id.to_string(),
                title: title.into_string(),
                level,
                number: number.clone(),
                path: weavon_data::concat4(path, "#", &options.identifier_prefix, &id),
                children: vec![],
                unlisted: attr.has_class("unlisted") || section.has_class("unlisted"),
            });
            ancestors.push(index);
            attr.id = id;
            for class in section.classes.into_iter().skip(1) {
                if !attr.classes.contains(&class) {
                    attr.classes.push(class);
                }
            }
            if let Some(number) = number {
                attr.attributes.retain(|(key, _)| key != "number");
                attr.attributes.insert_at(
                    0,
                    (
                        weavon_core::shared::text_from("number"),
                        weavon_core::shared::text_from(number.as_str()),
                    ),
                );
                if options.number_sections {
                    let number = Inline::raw_inline(
                        weavon_ast::Format::new("html"),
                        weavon_core::shared::text_owned(weavon_data::concat3(
                            "<span class=\"header-section-number\">",
                            &(escape_text(&number, false)),
                            "</span>",
                        )),
                    );
                    inlines.splice(..0, [number, Inline::Space]);
                }
            }
            output.push(first);
            work.extend(iter.rev());
        } else {
            output.push(Block::div(
                section,
                std::iter::once(first).chain(iter).collect(),
            ));
        }
    }
}

fn json_string(text: &str) -> String {
    weavon_ast::json::value_to_json(&weavon_core::shared::text_from(text))
}

fn sitemap(sections: &[Section]) -> String {
    enum Event {
        Section(usize),
        End,
        Comma,
    }
    let mut work = vec![Event::Section(0)];
    let mut output = String::new();
    while let Some(event) = work.pop() {
        match event {
            Event::Section(index) => {
                let section = sections.at(index);
                let number = section
                    .number
                    .as_deref()
                    .map_or_else(|| "null".into(), json_string);
                {
                    output.push_str("{\"section\":{\"id\":");
                    output.push_str(&json_string(&section.id));
                    weavon_data::push_wrap_i64(
                        &mut output,
                        ",\"level\":\"",
                        section.level,
                        "\",\"number\":",
                    );
                    output.push_str(&number);
                    output.push_str(",\"path\":");
                    output.push_str(&json_string(&section.path));
                    output.push_str(",\"title\":");
                    output.push_str(&json_string(&section.title));
                    output.push_str("},\"subsections\":[");
                }
                work.push(Event::End);
                for (index, &child) in section.children.iter().enumerate().rev() {
                    work.push(Event::Section(child));
                    if index != 0 {
                        work.push(Event::Comma);
                    }
                }
            }
            Event::Comma => output.push(','),
            Event::End => output.push_str("]}"),
        }
    }
    output
}

fn toc(sections: &[Section], options: &WriterOptions) -> String {
    enum Event {
        List(usize),
        Item(usize),
        EndList,
        EndItem,
    }
    let mut out = String::new();
    let mut work = vec![Event::List(0)];
    while let Some(event) = work.pop() {
        match event {
            Event::List(index) => {
                let start = work.len();
                work.extend(
                    sections[index]
                        .children
                        .iter()
                        .rev()
                        .copied()
                        .filter(|&i| {
                            let section = sections.at(i);
                            !section.unlisted && section.level <= options.toc_depth
                        })
                        .map(Event::Item),
                );
                if work.len() != start {
                    out.push_str("\n<ul>\n");
                    work.insert_at(start, Event::EndList);
                }
            }
            Event::Item(index) => {
                let section = sections.at(index);
                weavon_data::push_slices(
                    &mut out,
                    &[
                        "<li><a href=\"",
                        &(escape_attribute(&section.path, false)),
                        "\" id=\"",
                        &options.identifier_prefix,
                        "toc-",
                        &(escape_attribute(&section.id, false)),
                        "\">",
                    ],
                );
                if options.number_sections
                    && let Some(number) = &section.number
                {
                    weavon_data::push3(
                        &mut out,
                        "<span class=\"toc-section-number\">",
                        number,
                        "</span> ",
                    );
                }
                weavon_data::push2(&mut out, &(escape_text(&section.title, false)), "</a>");
                work.push(Event::EndItem);
                work.push(Event::List(index));
            }
            Event::EndItem => out.push_str("</li>\n"),
            Event::EndList => out.push_str("</ul>"),
        }
    }
    if out.is_empty() {
        return "<ul class=\"task-list\">\n</ul>".into();
    }
    out.trim_start_matches('\n').into()
}
