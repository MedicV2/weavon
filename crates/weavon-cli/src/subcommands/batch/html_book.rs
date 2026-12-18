//! The HTML output of a book, with its template, its styles, its chapters and its search index.

use super::links::next_unique_heading_id;
use super::*;
use crate::CliResult;
use weavon::shared::IntoText;

pub(super) fn load_cached_template(
    custom_path: Option<&str>,
    format: &str,
    cache: &Arc<BatchCache>,
    max_depth: usize,
) -> CliResult<weavon_templates::Template> {
    let mut no_partials = |name: &str| -> Result<String> {
        let data_key = weavon_data::concat2("templates/", name.rsplit('/').next().unwrap_or(name));
        weavon_data::data_file(&data_key)
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .ok_or_else(|| crate::data_file_err(&data_key))
    };
    if let Some(path) = custom_path {
        let arc = cache.get_or_compile_template(path, max_depth, &mut no_partials)?;
        return Ok((*arc).clone());
    }
    let name = crate::info::template_name(format);
    let source = crate::template::bundled_template(&name, format, true).unwrap_or_default();
    let digest = weavon::shared::sha256_hex(source.as_bytes());
    let arc = cache.get_or_compile_template_by_digest(
        &name,
        &digest,
        &source,
        max_depth,
        &mut no_partials,
    )?;
    Ok((*arc).clone())
}

pub(super) fn apply_writer_css(
    opts: &mut WriterOptions,
    target: &TargetConfig,
    config: &ResolvedConfig,
) {
    let css = if !target.css.is_empty() {
        &target.css
    } else {
        &config.css
    };
    if !css.is_empty() {
        let vals = css
            .iter()
            .map(|c| weavon_templates::Val::text(c.as_str()))
            .collect();
        opts.variables
            .insert("css", weavon_templates::Val::List(vals));
    }
}

const BOOK_COLUMNS_CSS: &str = "\
.columns{display:flex;gap:1.5rem;align-items:flex-start}\n\
.column{flex:1 1 0;min-width:0}\n\
@media(max-width:800px){.columns{flex-direction:column}.column{width:100%!important}}\n";

pub(super) fn load_book_syntax_definitions(
    target: &TargetConfig,
    config: &ResolvedConfig,
    ctx: &mut Context,
) -> CliResult<Vec<weavon::LoadedFile>> {
    let mut paths: Vec<&str> = Vec::new();
    for path in config
        .syntax_definitions
        .iter()
        .chain(target.syntax_definitions.iter())
    {
        if !paths.contains(&path.as_str()) {
            paths.push(path.as_str());
        }
    }
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    crate::convert::read_syntax_definition_paths(paths.into_iter(), ctx).map_err(Into::into)
}

/// Returns the section number of each numbered heading by its identifier,
/// as the HTML writer numbers the headings of the book.
fn section_numbers(
    blocks: &[Block],
    max_depth: usize,
) -> CliResult<HashMap<weavon::ast::Text, weavon::ast::Text>> {
    let sections = weavon::shared::sections::make_sections(blocks.to_vec(), true, None, max_depth)?;
    let mut entries = weavon::shared::toc::toc_entries(&sections, &|id| id.into_text(), max_depth)?;
    let mut numbers = HashMap::new();
    while let Some(entry) = entries.pop() {
        if let Some(number) = entry.number.filter(|number| !number.is_empty()) {
            numbers.insert(entry.id, number);
        }
        entries.extend(entry.children);
    }
    Ok(numbers)
}

/// Returns the list of the sidebar: one link for each `(level, id, text)`
/// entry, with the section number of the heading when it has one.
fn sidebar_list(
    entries: &[(i64, String, String)],
    numbers: &HashMap<weavon::ast::Text, weavon::ast::Text>,
) -> String {
    let mut html = String::from("<ul>\n");
    for (level, id, text) in entries {
        let _ = write!(
            html,
            "  <li class=\"lvl-{level}\"><a href=\"#{}\">",
            escape_html(id, Quotes::Double)
        );
        if let Some(number) = numbers.get(id.as_str()) {
            let _ = write!(
                html,
                "<span class=\"toc-section-number\">{}</span> ",
                escape_html(number, Quotes::Double)
            );
        }
        let _ = writeln!(html, "{}</a></li>", escape_html(text, Quotes::Double));
    }
    html.push_str("</ul>");
    html
}

pub(super) fn render_html_book(
    doc: &mut Pandoc,
    config: &ResolvedConfig,
    plan: &TargetPlan,
    cache: &Arc<BatchCache>,
    syntax_definitions: Vec<weavon::LoadedFile>,
    ctx: &mut Context,
) -> CliResult<BookHashes> {
    let target = &plan.target;
    // Ensure every heading has a unique non-empty anchor id.
    let mut used_ids: HashSet<String> = HashSet::new();
    let mut toc_entries: Vec<(i64, String, String)> = Vec::new();
    for block in &mut doc.blocks {
        if let Block::Header(h) = block {
            let (level, attr, inlines) = &mut **h;
            let text = stringify(inlines).into_string();
            let (_, id) = next_unique_heading_id(&attr.id, &text, &mut used_ids);
            attr.id = id.as_str().into_text();
            if *level <= 3 {
                toc_entries.push((*level, id, text));
            }
        }
    }

    let search_json = plan.search_path.as_ref().map(|_| build_search_index(doc));
    let enable_search = search_json.is_some();

    let html_format = if target.format == FormatId::Html4 {
        "html4"
    } else {
        "html5"
    };
    let writer = formats::writer_with_mode(html_format, CompatMode::Native)
        .ok_or_else(|| crate::unknown_writer_err(html_format))?;
    let mut opts = WriterOptions::default();
    opts.native_features = true;
    opts.extensions = default_extensions(html_format);
    opts.extensions.enable(Extension::RawHtml);
    opts.syntax_definitions = syntax_definitions;
    opts.number_sections = target
        .number_sections
        .or(config.number_sections)
        .unwrap_or(false);

    // Wrap each chapter slice in `<section class="chapter" id="chapter-N">`
    // raw HTML boundaries and render the entire assembled book in ONE writer
    // pass so footnote IDs (`fn1`, `fn2`, `fnref1`, `fnref2`, ...) and
    // section numbering stay globally continuous across chapters.
    let chapter_slices = split_chapters(&doc.blocks);
    let mut book_blocks = Vec::with_capacity(doc.blocks.len() + chapter_slices.len() * 2);
    for (idx, slice) in chapter_slices.iter().enumerate() {
        book_blocks.push(Block::RawBlock(Box::new((
            weavon::ast::Format("html".into_text()),
            weavon::ast::join_text!("<section class=\"chapter\" id=\"chapter-", idx + 1, "\">")
                .into_text(),
        ))));
        book_blocks.extend(slice.iter().cloned());
        book_blocks.push(Block::RawBlock(Box::new((
            weavon::ast::Format("html".into_text()),
            "</section>".into_text(),
        ))));
    }
    let assembled_book = Pandoc {
        meta: doc.meta.clone(),
        blocks: book_blocks,
    };
    let body_html = match writer.write(&assembled_book, &opts, ctx)? {
        Output::Text(t) => t.into_string(),
        Output::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
    };
    if body_html.len() as u64 > ctx.limits.max_output_size {
        return Err(crate::app_err("The HTML book body exceeds the output limit.").into());
    }

    let include_toc = target.toc.or(config.toc).unwrap_or(true);
    let toc_html = if include_toc {
        let numbers = if opts.number_sections {
            section_numbers(&doc.blocks, ctx.limits.max_nesting_depth)?
        } else {
            HashMap::new()
        };
        Some(sidebar_list(&toc_entries, &numbers))
    } else {
        None
    };

    let custom_css = escape_css_for_style_tag(&load_inline_css(target, config, ctx));
    let highlighting_css = if body_html.contains("class=\"sourceCode")
        && let Some(style_name) = opts.highlight_style.as_deref()
    {
        weavon_highlight::Style::builtin(style_name)
            .map(|style| escape_css_for_style_tag(&weavon_highlight::style_css(&style)))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let title = doc
        .meta
        .get("title")
        .map(|v| stringify_meta(v).into_string())
        .or_else(|| config.title.clone())
        .unwrap_or_else(|| "Book".to_owned());
    let author = doc
        .meta
        .get("author")
        .map(|v| match v {
            MetaValue::MetaList(items) => items
                .iter()
                .map(|item| stringify_meta(item).into_string())
                .collect::<Vec<_>>()
                .join(", "),
            other => stringify_meta(other).into_string(),
        })
        .unwrap_or_default();
    let lang = doc
        .meta
        .get("lang")
        .map(|v| stringify_meta(v).into_string())
        .unwrap_or_else(|| "en".to_owned());
    let dir = resolve_book_dir(&doc.meta, &lang);

    let tpl = if let Some(custom_path) = target.template.as_deref().or(config.template.as_deref()) {
        load_cached_template(
            Some(custom_path),
            html_format,
            cache,
            ctx.limits.max_nesting_depth,
        )?
    } else {
        let mut no_partials = |name: &str| -> Result<String> { Err(crate::data_file_err(name)) };
        let arc = cache.get_or_compile_template_source(
            "weavon-book.html",
            crate::cold_text::get(crate::cold_text::BATCH_BOOK_HTML),
            ctx.limits.max_nesting_depth,
            &mut no_partials,
        )?;
        (*arc).clone()
    };

    let escaped = |value: &str| weavon_templates::Val::text(escape_html(value, Quotes::Double));
    let mut vars = weavon_templates::Context::new();
    vars.insert("title", escaped(&title));
    if !author.is_empty() {
        vars.insert("author", escaped(&author));
    }
    vars.insert("lang", escaped(&lang));
    if let Some(dir) = dir {
        vars.insert("dir", escaped(&dir));
    }
    if let Some(toc) = toc_html {
        vars.insert("toc", weavon_templates::Val::text(toc));
    }
    vars.insert("body", weavon_templates::Val::text(body_html));
    vars.insert("search", weavon_templates::Val::Bool(enable_search));
    if let Some(fetch_name) = &plan.search_fetch_name {
        vars.insert(
            "search-index",
            weavon_templates::Val::text(escape_js_single_quoted(fetch_name)),
        );
    }
    let is_custom_template = target.template.is_some() || config.template.is_some();
    if !highlighting_css.is_empty() {
        vars.insert(
            "highlighting-css",
            weavon_templates::Val::text(highlighting_css.clone()),
        );
    }
    let effective_custom_css = if is_custom_template {
        custom_css
    } else {
        let mut combined = String::with_capacity(
            BOOK_COLUMNS_CSS.len() + highlighting_css.len() + custom_css.len() + 2,
        );
        combined.push_str(BOOK_COLUMNS_CSS);
        if !highlighting_css.is_empty() {
            combined.push_str(&highlighting_css);
            if !combined.ends_with('\n') {
                combined.push('\n');
            }
        }
        combined.push_str(&custom_css);
        combined
    };
    vars.insert(
        "custom-css",
        weavon_templates::Val::text(effective_custom_css),
    );

    let rendered = ctx.render_template_owned(&tpl, vars, None)?;
    let search = match (&plan.search_path, &search_json) {
        (Some(path), Some(json)) => Some(write_and_hash(path, json.as_bytes())?),
        _ => None,
    };
    Ok(BookHashes {
        output: write_and_hash(&plan.output_path, rendered.as_bytes())?,
        search,
    })
}

/// Escapes every case-insensitive `</style` sequence so inline CSS injected
/// inside `<style>...</style>` can never break out into HTML/script context.
pub(super) fn escape_css_for_style_tag(css: &str) -> String {
    let bytes = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut i = 0usize;
    let mut copied = 0usize;
    while i + 7 <= bytes.len() {
        if bytes.at(i..i + 2) == b"</" && bytes.at(i + 2..i + 7).eq_ignore_ascii_case(b"style") {
            out.push_str(css.at(copied..i));
            out.push_str("<\\/");
            i += 2;
            copied = i;
        } else {
            i += 1;
        }
    }
    out.push_str(css.at(copied..));
    out
}

/// Escapes a filename placed inside a single-quoted JS string inside `<script>`.
pub(super) fn escape_js_single_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            _ => out.push(ch),
        }
    }
    out
}

pub(super) fn load_inline_css(
    target: &TargetConfig,
    config: &ResolvedConfig,
    ctx: &mut Context,
) -> String {
    let sources = if !target.css.is_empty() {
        &target.css
    } else {
        &config.css
    };
    let mut out = String::new();
    for src in sources {
        if src.contains('{') {
            out.push_str(src);
            out.push('\n');
        } else if let Ok(bytes) = ctx.host().read_file_limited(src, 1 << 20) {
            out.push_str(&String::from_utf8_lossy(&bytes));
            out.push('\n');
        }
    }
    out
}

fn split_chapters(blocks: &[Block]) -> Vec<&[Block]> {
    let starts: Vec<usize> = blocks
        .iter()
        .enumerate()
        .filter_map(|(idx, block)| matches!(block, Block::Header(h) if h.0 == 1).then_some(idx))
        .collect();
    if starts.len() <= 1 {
        return vec![blocks];
    }
    let mut slices = Vec::with_capacity(starts.len());
    let mut prev = 0usize;
    for &start in &starts[1..] {
        slices.push(blocks.at(prev..start));
        prev = start;
    }
    slices.push(&blocks[prev..]);
    slices
}

/// Generates a compact JSON search index (`search.json`) via [`JsonWriter`].
pub(super) fn build_search_index(doc: &Pandoc) -> String {
    const MAX_SEARCH_BODY_CHARS: usize = 400;

    struct Entry {
        id: String,
        title: String,
        chapter: String,
        body: String,
        body_chars: usize,
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut current_chapter = doc
        .meta
        .get("title")
        .map(|v| stringify_meta(v).into_string())
        .unwrap_or_else(|| "Document".to_owned());
    let mut current: Option<Entry> = None;

    for block in &doc.blocks {
        if let Block::Header(h) = block {
            let (level, attr, inlines) = &**h;
            if let Some(prev) = current.take() {
                entries.push(prev);
            }
            let title = stringify(inlines).into_string();
            if *level == 1 {
                current_chapter = title.clone();
            }
            current = Some(Entry {
                id: attr.id.to_string(),
                title,
                chapter: current_chapter.clone(),
                body: String::new(),
                body_chars: 0,
            });
            continue;
        }
        let text = block_search_text(block);
        if text.is_empty() {
            continue;
        }
        let entry = current.get_or_insert_with(|| Entry {
            id: "chapter-1".to_owned(),
            title: current_chapter.clone(),
            chapter: current_chapter.clone(),
            body: String::new(),
            body_chars: 0,
        });
        if entry.body_chars < MAX_SEARCH_BODY_CHARS {
            if !entry.body.is_empty() {
                entry.body.push(' ');
                entry.body_chars += 1;
            }
            if entry.body_chars < MAX_SEARCH_BODY_CHARS {
                const MAX_TRAILING_MARKS: usize = 8;
                let remaining = MAX_SEARCH_BODY_CHARS - entry.body_chars;
                let mut added = 0usize;
                let mut chars = text.chars().peekable();
                while let Some(ch) = chars.next() {
                    if added >= remaining {
                        break;
                    }
                    entry.body.push(ch);
                    added += 1;
                    let mut overflow_marks = 0usize;
                    while let Some(&next) = chars.peek() {
                        if !next.is_ascii()
                            && weavon::ast::ucd::general_category_15_1(next).is_mark()
                        {
                            if added >= remaining {
                                if overflow_marks >= MAX_TRAILING_MARKS {
                                    break;
                                }
                                overflow_marks += 1;
                            }
                            entry.body.push(next);
                            chars.next();
                            added += 1;
                        } else {
                            break;
                        }
                    }
                }
                entry.body_chars += added;
            }
        }
    }
    if let Some(last) = current {
        entries.push(last);
    }

    let mut writer = JsonWriter::new();
    writer.array(|w| {
        for entry in &entries {
            w.item(|w| {
                w.object(|w| {
                    w.field_str("id", &entry.id)
                        .field_str("title", &entry.title)
                        .field_str("chapter", &entry.chapter)
                        .field_str("body", &entry.body);
                });
            });
        }
    });
    writer.into_string()
}

fn block_search_text(block: &Block) -> String {
    match block {
        Block::Table(table) => {
            let mut parts = Vec::new();
            let cap = stringify_blocks(&table.caption.long);
            if !cap.is_empty() {
                parts.push(cap.into_string());
            }
            for row in table
                .head
                .rows
                .iter()
                .chain(table.bodies.iter().flat_map(|b| b.body.iter()))
            {
                for cell in &row.cells {
                    let t = stringify_blocks(&cell.content);
                    if !t.is_empty() {
                        parts.push(t.into_string());
                    }
                }
            }
            parts.join(" ")
        }
        other => stringify_blocks(std::slice::from_ref(other)).into_string(),
    }
}

pub(super) fn text_words(text: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(Inline::Space);
        }
        out.push(Inline::Str(word.into_text()));
    }
    out
}

fn bcp47_script(lang: &str) -> Option<&str> {
    let mut parts = lang.split(['-', '_']);
    let primary = parts.next()?;
    if primary.len() == 1 {
        return None;
    }
    for subtag in parts {
        if subtag.len() == 1 {
            break;
        }
        if subtag.len() == 4 && subtag.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Some(subtag);
        }
    }
    None
}

fn is_rtl_script(script: &str) -> bool {
    weavon::ast::is_name!(
        script.to_ascii_lowercase().as_str(),
        "arab"
            | "aran"
            | "hebr"
            | "syrc"
            | "thaa"
            | "nkoo"
            | "adlm"
            | "mand"
            | "samr"
            | "mend"
            | "rohg"
            | "yezi"
            | "gara"
            | "armi"
            | "avst"
            | "chrs"
            | "cprt"
            | "elym"
            | "hatr"
            | "khar"
            | "lydi"
            | "mani"
            | "merc"
            | "mero"
            | "narb"
            | "nbat"
            | "orkh"
            | "palm"
            | "phli"
            | "phlp"
            | "phnx"
            | "prti"
            | "sarb"
            | "sogd"
            | "sogo"
    )
}

pub(super) fn is_rtl_language(lang: &str) -> bool {
    if let Some(script) = bcp47_script(lang) {
        return is_rtl_script(script);
    }
    let primary = lang.split(['-', '_']).next().unwrap_or("");
    weavon::ast::is_name!(
        primary.to_ascii_lowercase().as_str(),
        "ar" | "he" | "iw" | "fa" | "ur" | "ps" | "yi" | "dv" | "ug" | "syr"
    )
}

pub(super) fn slugify(text: &str) -> String {
    let normalized = weavon::shared::nfc(text);
    let mut out = String::new();
    let mut dash = false;
    for ch in normalized.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            dash = false;
        } else if !ch.is_ascii()
            && weavon::ast::ucd::general_category_15_1(ch).is_mark()
            && !out.is_empty()
            && !dash
        {
            out.push(ch);
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "section".to_owned()
    } else {
        trimmed.to_owned()
    }
}
