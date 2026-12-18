//! Native `-f notion` reader for Notion ZIP, Markdown, and HTML exports.
//!
//! Handles:
//! - Notion Markdown+CSV and HTML ZIP exports (including nested inner `Export-*.zip`
//!   archives up to `MAX_ZIP_DEPTH`) with strict ZIP-bomb and path-traversal
//!   rejection,
//! - Single Notion-exported `.md` and `.html` files,
//! - Stripping 32-hex Notion UUID suffixes from filenames, directories, internal
//!   links, and media paths (including `%20`-encoded URLs),
//! - Converting `<aside>` / `<figure class="callout">` callouts (with icon-to-kind
//!   mapping), `<details><summary>` toggles, Notion header property blocks/tables,
//!   task list checkboxes, and deduplicated embedded media stored in `context.media`.

mod csv;
mod html;
mod links;
mod markdown;

use std::collections::HashMap;

use weavon_ast::SortCold as _;
use weavon_ast::{Block, Pandoc};
use weavon_core::shared::stringify;
use weavon_core::{Context, ReaderOptions, Result};

use super::{
    SlugPool, ZipBudget, decode_text, ensure_page_anchor, init_media_dedup, is_zip_bytes,
    merge_page_into, meta_inlines, percent_decode_str, slugify, store_dedup_media,
    unpack_zip_entries,
};
use csv::parse_notion_csv;
use html::parse_notion_html;
use links::{dedup_page_ids, register_id_aliases, rewrite_notion_links};
use markdown::parse_notion_markdown;

/// Maximum recursion depth for nested `<aside>` / `<details>` blocks in Notion Markdown.
const MAX_BLOCK_NESTING: usize = 16;

/// Reads a Notion export (ZIP archive, Markdown file, or HTML file) into a Pandoc AST.
///
/// # Errors
///
/// Returns [`weavon_core::Error::Parse`] if a ZIP archive is corrupt, violates configured
/// archive limits, or contains path-traversal entries.
pub fn read_notion(bytes: &[u8], options: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
    if is_zip_bytes(bytes) {
        read_notion_zip(bytes, options, context)
    } else {
        let text = decode_text(bytes);
        read_notion_single(&text, options, context)
    }
}

/// Strips a trailing 32-hex-character Notion UUID suffix from a title or path stem.
///
/// For example, `"Project Spec 4a1b2c3d4e5f60718293a4b5c6d7e8f9"` becomes
/// `"Project Spec"`.
pub fn strip_notion_uuid(stem: &str) -> &str {
    let trimmed = stem.trim();
    if trimmed.len() <= 32 {
        return trimmed;
    }
    let split_at = trimmed.len() - 32;
    if !trimmed.is_char_boundary(split_at) {
        return trimmed;
    }
    let (prefix, suffix) = trimmed.split_at(split_at);
    if !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return trimmed;
    }
    // Notion separates the UUID with a space (or occasionally `-` / `_`).
    if let Some(stripped) = prefix.strip_suffix([' ', '-', '_']) {
        let stripped = stripped.trim_end();
        if !stripped.is_empty() {
            return stripped;
        }
    }
    trimmed
}

/// Cleans a relative Notion path (URL-encoded or raw) by percent-decoding,
/// stripping 32-hex Notion UUID suffixes from every path segment, and slugifying
/// filenames while preserving extensions.
pub fn clean_notion_path(raw: &str) -> String {
    let (path_part, frag) = match raw.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (raw, None),
    };
    let decoded = percent_decode_str(path_part);
    let mut segments = Vec::new();
    let raw_segments: Vec<&str> = decoded.split('/').collect();
    let last_idx = raw_segments.len().saturating_sub(1);
    for (idx, seg) in raw_segments.iter().enumerate() {
        if seg.is_empty() || *seg == "." || *seg == ".." {
            if *seg == ".." {
                segments.push("..".to_owned());
            }
            continue;
        }
        if idx == last_idx
            && let Some((stem, ext)) = seg.rsplit_once('.')
            && !stem.is_empty()
            && !ext.is_empty()
            && ext.len() <= 16
            && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            let clean_stem = strip_notion_uuid(stem);
            segments.push(weavon_ast::join_text!(
                slugify(clean_stem),
                ".",
                ext.to_ascii_lowercase()
            ));
        } else {
            let clean_seg = strip_notion_uuid(seg);
            segments.push(slugify(clean_seg));
        }
    }
    let base = segments.join("/");
    match frag {
        Some(f) if !f.is_empty() => format!("{base}#{}", slugify(&percent_decode_str(f))),
        _ => base,
    }
}

fn has_notion_uuid_in_path(raw: &str) -> bool {
    let path_part = raw.split('#').next().unwrap_or(raw);
    let decoded = percent_decode_str(path_part);
    decoded.split('/').any(|seg| {
        let stem = seg.rsplit_once('.').map_or(seg, |(s, _)| s);
        strip_notion_uuid(stem) != stem.trim()
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NotionDocKind {
    Markdown,
    Html,
    Csv,
}

struct PageTarget {
    slug: String,
    id_map: HashMap<String, String>,
}

fn read_notion_zip(bytes: &[u8], options: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
    let mut budget = ZipBudget::from_limits(&context.limits);
    let mut entries = Vec::new();
    unpack_zip_entries(bytes, "", 0, &context.limits, &mut budget, &mut entries)?;

    struct DocEntry {
        path: String,
        kind: NotionDocKind,
        title: String,
        slug: String,
        bytes: Vec<u8>,
    }

    let mut docs: Vec<DocEntry> = Vec::new();
    let mut media_entries: Vec<(String, Vec<u8>)> = Vec::new();

    for (path, data) in entries {
        let lower = path.to_ascii_lowercase();
        let kind = if lower.ends_with(".md") || lower.ends_with(".markdown") {
            Some(NotionDocKind::Markdown)
        } else if lower.ends_with(".html") || lower.ends_with(".htm") {
            Some(NotionDocKind::Html)
        } else if lower.ends_with(".csv") {
            Some(NotionDocKind::Csv)
        } else {
            None
        };
        if let Some(kind) = kind {
            let title = page_title_from_path(&path);
            let slug = slugify(&title);
            docs.push(DocEntry {
                path,
                kind,
                title,
                slug,
                bytes: data,
            });
        } else {
            media_entries.push((path, data));
        }
    }

    // Sort documents deterministically: primary pages (Markdown/HTML) before CSV
    // databases, shallower paths first, then lexicographical.
    docs.sort_cold_by(|a, b| {
        let a_csv = a.kind == NotionDocKind::Csv;
        let b_csv = b.kind == NotionDocKind::Csv;
        let da = a.path.bytes().filter(|&c| c == b'/').count();
        let db = b.path.bytes().filter(|&c| c == b'/').count();
        a_csv
            .cmp(&b_csv)
            .then_with(|| da.cmp(&db))
            .then_with(|| a.path.cmp(&b.path))
    });

    // Deduplicate page slugs and index paths -> page index.
    let mut used_ids = SlugPool::default();
    let mut page_lookup: HashMap<String, usize> = HashMap::new();
    for (idx, doc) in docs.iter_mut().enumerate() {
        let candidate = used_ids.allocate(&doc.slug);
        doc.slug = candidate;
        page_lookup.insert(doc.path.clone(), idx);
        page_lookup.insert(doc.path.to_ascii_lowercase(), idx);
        page_lookup.insert(clean_notion_path(&doc.path), idx);
        if let Some(base_name) = doc.path.rsplit('/').next() {
            page_lookup.entry(base_name.to_owned()).or_insert(idx);
            page_lookup
                .entry(base_name.to_ascii_lowercase())
                .or_insert(idx);
            page_lookup
                .entry(clean_notion_path(base_name))
                .or_insert(idx);
        }
    }

    // Store all media files in context.media with content-hash deduplication.
    media_entries.sort_cold_by(|a, b| a.0.cmp(&b.0));
    let (mut hash_to_key, mut used_media_keys) = init_media_dedup(context);
    let mut media_lookup: HashMap<String, String> = HashMap::new();
    for (raw_path, data) in media_entries {
        let filename = raw_path.rsplit('/').next().unwrap_or(&raw_path);
        let (stem, ext) = match filename.rsplit_once('.') {
            Some((s, e)) => (strip_notion_uuid(s), Some(e)),
            None => (strip_notion_uuid(filename), None),
        };
        let key = store_dedup_media(
            context,
            stem,
            ext,
            data,
            &mut hash_to_key,
            &mut used_media_keys,
        )
        .into_string();
        media_lookup.insert(raw_path.clone(), key.clone());
        media_lookup.insert(raw_path.to_ascii_lowercase(), key.clone());
        media_lookup.insert(clean_notion_path(&raw_path), key.clone());
        media_lookup
            .entry(filename.to_owned())
            .or_insert_with(|| key.clone());
        media_lookup
            .entry(clean_notion_path(filename))
            .or_insert(key);
    }

    // Pass 1: parse every page, anchor it, and deduplicate all IDs across the
    // combined document while building each page's `(original_id -> final_id)` map.
    let mut parsed_parts: Vec<Pandoc> = Vec::with_capacity(docs.len());
    let mut page_targets: Vec<PageTarget> = Vec::with_capacity(docs.len());
    for entry in &docs {
        let text = decode_text(&entry.bytes);
        let mut part = match entry.kind {
            NotionDocKind::Html => parse_notion_html(&text, options, context)?,
            NotionDocKind::Markdown => parse_notion_markdown(&text, options, context)?,
            NotionDocKind::Csv => parse_notion_csv(&text, &entry.title, context)?,
        };
        let orig_first_header = match part.blocks.first() {
            Some(Block::Header(h)) => {
                let old_id = (!h.1.id.is_empty()).then(|| h.1.id.to_string());
                let text_slug = slugify(&stringify(&h.2));
                Some((old_id, text_slug))
            }
            _ => None,
        };
        ensure_page_anchor(&mut part, &entry.title, &entry.slug);
        let has_page_anchor_header = matches!(
            part.blocks.first(),
            Some(Block::Header(h)) if h.1.id.as_str() == entry.slug
        );
        let mut id_map = HashMap::new();
        if let Some((old_id, text_slug)) = orig_first_header {
            if let Some(old) = old_id {
                register_id_aliases(&mut id_map, &old, &entry.slug);
            }
            id_map
                .entry(text_slug)
                .or_insert_with(|| entry.slug.clone());
        }
        dedup_page_ids(
            &mut part,
            has_page_anchor_header,
            &mut used_ids,
            &mut id_map,
        );
        // Register filename-derived slug/title fallbacks only after real in-page
        // headings and IDs have claimed their targets, so e.g. `B.md#b` resolves
        // to `## B` (`#b-1`) rather than the page's `# Title` anchor (`#b`).
        register_id_aliases(&mut id_map, &entry.slug, &entry.slug);
        if !entry.title.is_empty() {
            id_map
                .entry(slugify(&entry.title))
                .or_insert_with(|| entry.slug.clone());
        }
        page_targets.push(PageTarget {
            slug: entry.slug.clone(),
            id_map,
        });
        parsed_parts.push(part);
    }

    // Pass 2: rewrite intra-page and cross-page links against the complete
    // deduplicated ID map, then merge pages in order.
    let mut combined = Pandoc::default();
    for (idx, (entry, mut part)) in docs.iter().zip(parsed_parts).enumerate() {
        let base_dir = match entry.path.rsplit_once('/') {
            Some((dir, _)) => dir,
            None => "",
        };
        rewrite_notion_links(
            &mut part,
            base_dir,
            Some(idx),
            &page_targets,
            &page_lookup,
            &media_lookup,
            true,
            context,
        );

        if idx == 0 && part.meta.get("title").is_none() && !entry.title.is_empty() {
            part.meta.insert("title", meta_inlines(&entry.title));
        }
        merge_page_into(&mut combined, part, idx == 0);
    }

    Ok(combined)
}

fn read_notion_single(
    text: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let mut doc = if looks_like_notion_html(text) {
        parse_notion_html(text, options, context)?
    } else {
        parse_notion_markdown(text, options, context)?
    };
    let empty_pages = HashMap::new();
    let empty_media = HashMap::new();
    rewrite_notion_links(
        &mut doc,
        "",
        None,
        &[],
        &empty_pages,
        &empty_media,
        false,
        context,
    );
    Ok(doc)
}

fn looks_like_notion_html(text: &str) -> bool {
    let trimmed = text.trim_start();
    let head: String = trimmed.chars().take(512).collect();
    let lower = head.to_ascii_lowercase();
    lower.starts_with("<!doctype html")
        || lower.starts_with("<html")
        || lower.starts_with("<article")
        || lower.contains("class=\"page-body\"")
        || lower.contains("class=\"page-title\"")
        || lower.contains("class=\"properties\"")
        || (lower.starts_with('<')
            && !lower.starts_with("<aside")
            && !lower.starts_with("<details")
            && (lower.contains("<body") || lower.contains("<head") || lower.contains("<div")))
}

fn page_title_from_path(path: &str) -> String {
    let filename = path.rsplit('/').next().unwrap_or(path);
    let stem = filename.rsplit_once('.').map_or(filename, |(s, _)| s);
    strip_notion_uuid(stem).to_owned()
}

#[cfg(test)]
mod tests {
    use super::html::cell_text;
    use super::*;
    use weavon_archive::zip::ArchiveWriter;
    use weavon_ast::walk::{query_blocks, walk_inlines_mut};
    use weavon_ast::{Inline, Text};
    use weavon_core::CompatMode;

    fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ArchiveWriter::new();
        for (name, data) in entries {
            let _ = writer.write_deflated(name, data);
        }
        writer.finish().unwrap_or_default()
    }

    fn collect_all_ids(doc: &Pandoc) -> Vec<String> {
        fn push(id: &Text, out: &mut Vec<String>) {
            if !id.is_empty() {
                out.push(id.to_string());
            }
        }
        fn visit_inlines(inlines: &[Inline], out: &mut Vec<String>) {
            for inline in inlines {
                match inline {
                    Inline::Emph(xs)
                    | Inline::Underline(xs)
                    | Inline::Strong(xs)
                    | Inline::Strikeout(xs)
                    | Inline::Superscript(xs)
                    | Inline::Subscript(xs)
                    | Inline::SmallCaps(xs) => visit_inlines(xs, out),
                    Inline::Quoted(_, xs) => visit_inlines(xs, out),
                    Inline::Cite(b) => visit_inlines(&b.1, out),
                    Inline::Code(b) => push(&b.0.id, out),
                    Inline::Link(b) | Inline::Image(b) => {
                        push(&b.0.id, out);
                        visit_inlines(&b.1, out);
                    }
                    Inline::Span(b) => {
                        push(&b.0.id, out);
                        visit_inlines(&b.1, out);
                    }
                    Inline::Note(bs) => visit_blocks(bs, out),
                    _ => {}
                }
            }
        }
        fn visit_blocks(blocks: &[Block], out: &mut Vec<String>) {
            for block in blocks {
                match block {
                    Block::Plain(xs) | Block::Para(xs) => visit_inlines(xs, out),
                    Block::LineBlock(lines) => {
                        for line in lines {
                            visit_inlines(line, out);
                        }
                    }
                    Block::CodeBlock(b) => push(&b.0.id, out),
                    Block::BlockQuote(bs) => visit_blocks(bs, out),
                    Block::OrderedList(b) => {
                        for item in &b.1 {
                            visit_blocks(item, out);
                        }
                    }
                    Block::BulletList(items) => {
                        for item in items {
                            visit_blocks(item, out);
                        }
                    }
                    Block::DefinitionList(defs) => {
                        for (t, ds) in defs {
                            visit_inlines(t, out);
                            for d in ds {
                                visit_blocks(d, out);
                            }
                        }
                    }
                    Block::Header(b) => {
                        push(&b.1.id, out);
                        visit_inlines(&b.2, out);
                    }
                    Block::Table(t) => {
                        push(&t.attr.id, out);
                        push(&t.head.attr.id, out);
                        for row in &t.head.rows {
                            push(&row.attr.id, out);
                            for cell in &row.cells {
                                push(&cell.attr.id, out);
                                visit_blocks(&cell.content, out);
                            }
                        }
                        for body in &t.bodies {
                            push(&body.attr.id, out);
                            for row in body.head.iter().chain(&body.body) {
                                push(&row.attr.id, out);
                                for cell in &row.cells {
                                    push(&cell.attr.id, out);
                                    visit_blocks(&cell.content, out);
                                }
                            }
                        }
                        push(&t.foot.attr.id, out);
                    }
                    Block::Figure(b) => {
                        push(&b.0.id, out);
                        visit_blocks(&b.2, out);
                    }
                    Block::Div(b) => {
                        push(&b.0.id, out);
                        visit_blocks(&b.1, out);
                    }
                    Block::RawBlock(_) | Block::HorizontalRule => {}
                }
            }
        }
        let mut ids = Vec::new();
        visit_blocks(&doc.blocks, &mut ids);
        ids
    }

    fn collect_labeled_links(doc: &Pandoc) -> Vec<(String, String)> {
        let mut links = Vec::new();
        let mut clone = doc.clone();
        walk_inlines_mut(&mut clone, |inline| {
            if let Inline::Link(b) = inline {
                links.push((stringify(&b.1).into_string(), b.2.url.to_string()));
            }
        });
        links
    }

    #[test]
    fn notion_zip_html_deduplicates_heading_and_inline_ids_and_rewrites_fragments() {
        let uuid_a = "11111111111111111111111111111111";
        let uuid_b = "22222222222222222222222222222222";
        let html_a = format!(
            r##"<html><body><article class="page"><header><h1 class="page-title">Page A</h1></header>
            <div class="page-body">
              <h2 id="setup">Setup</h2>
              <p><span id="note">Note A</span></p>
              <p><a href="b%20{uuid_b}.html#setup">Jump to B</a></p>
              <p><a href="b%20{uuid_b}.html#missing">Fallback to B</a></p>
              <p><a href="#setup">Local A setup</a></p>
            </div></article></body></html>"##
        );
        let html_b = format!(
            r##"<html><body><article class="page"><header><h1 class="page-title">Page B</h1></header>
            <div class="page-body">
              <h2 id="setup">Setup</h2>
              <p><span id="note">Note B</span></p>
              <p><a href="#setup">Local B setup</a></p>
              <p><a href="a%20{uuid_a}.html#setup">Back to A</a></p>
            </div></article></body></html>"##
        );
        let zip = make_zip(&[
            (&format!("a {uuid_a}.html"), html_a.as_bytes()),
            (&format!("b {uuid_b}.html"), html_b.as_bytes()),
        ]);

        let mut ctx = Context::pure().with_compat(CompatMode::Native);
        let doc = read_notion(&zip, &ReaderOptions::default(), &mut ctx)
            .ok()
            .unwrap_or_default();

        // Zero duplicate IDs across the entire combined AST.
        let ids = collect_all_ids(&doc);
        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(ids.len(), unique.len(), "duplicate IDs found: {ids:?}");

        // Collect all H2 setup headings in order.
        let mut setup_ids = Vec::new();
        query_blocks(&doc, |block| {
            if let Block::Header(h) = block
                && h.0 == 2
                && stringify(&h.2).as_str() == "Setup"
            {
                setup_ids.push(h.1.id.to_string());
            }
        });
        assert_eq!(
            setup_ids.len(),
            2,
            "expected two Setup headings: {setup_ids:?}"
        );
        assert_ne!(setup_ids[0], setup_ids[1]);

        let links = collect_labeled_links(&doc);
        let find_link = |label: &str| {
            links
                .iter()
                .find(|(l, _)| l == label)
                .map(|(_, u)| u.as_str())
        };
        assert_eq!(
            find_link("Jump to B"),
            Some(format!("#{}", setup_ids[1]).as_str())
        );
        assert_eq!(
            find_link("Local A setup"),
            Some(format!("#{}", setup_ids[0]).as_str())
        );
        assert_eq!(
            find_link("Local B setup"),
            Some(format!("#{}", setup_ids[1]).as_str())
        );
        assert_eq!(
            find_link("Back to A"),
            Some(format!("#{}", setup_ids[0]).as_str())
        );
        assert_eq!(find_link("Fallback to B"), Some("#b"));
    }

    #[test]
    fn notion_zip_csv_database_parses_into_titled_table_and_resolves_links() {
        let md = concat!(
            "# Roadmap\n\n",
            "Track work in [Tasks DB](Tasks%20abcdef0123456789abcdef0123456789.csv).\n",
        );
        let csv = "\u{feff}Name,Owner,Notes\r\n\"Ship, fast\",Alice,\"Line 1\nLine \"\"2\"\"\"\r\nPolish,Bob\r\n";
        let zip = make_zip(&[
            ("Roadmap 0123456789abcdef0123456789abcdef.md", md.as_bytes()),
            ("Tasks abcdef0123456789abcdef0123456789.csv", csv.as_bytes()),
        ]);

        let mut ctx = Context::pure().with_compat(CompatMode::Native);
        let doc = read_notion(&zip, &ReaderOptions::default(), &mut ctx)
            .ok()
            .unwrap_or_default();

        // Primary markdown page retains root title.
        assert_eq!(
            doc.meta
                .get("title")
                .map(|v| weavon_core::shared::stringify_meta(v).into_string())
                .as_deref(),
            Some("Roadmap")
        );

        // Link to CSV resolves to `#tasks`.
        let links = collect_labeled_links(&doc);
        assert!(
            links.iter().any(|(l, u)| l == "Tasks DB" && u == "#tasks"),
            "{links:?}"
        );

        // Titled heading + Table with parsed CSV cells exist.
        assert!(doc.blocks.iter().any(
            |b| matches!(b, Block::Header(h) if h.1.id.as_str() == "tasks" && stringify(&h.2).as_str() == "Tasks")
        ));
        let table = doc.blocks.iter().find_map(|b| match b {
            Block::Table(t) if t.attr.has_class("notion-database") => Some(t),
            _ => None,
        });
        assert!(table.is_some(), "expected notion-database table");
        if let Some(table) = table {
            assert_eq!(table.col_specs.len(), 3);
            assert_eq!(table.head.rows.len(), 1);
            assert_eq!(table.bodies[0].body.len(), 2);
            assert_eq!(cell_text(&table.head.rows[0].cells[0]), "Name");
            assert_eq!(cell_text(&table.bodies[0].body[0].cells[0]), "Ship, fast");
            assert!(
                cell_text(&table.bodies[0].body[0].cells[2]).contains("Line \"2\""),
                "{}",
                cell_text(&table.bodies[0].body[0].cells[2])
            );
            // Ragged row padded to 3 cells.
            assert_eq!(table.bodies[0].body[1].cells.len(), 3);
            assert_eq!(cell_text(&table.bodies[0].body[1].cells[2]), "");
        }
    }

    #[test]
    fn notion_zip_csv_enforces_table_cell_limit() {
        let csv = "A,B,C\n1,2,3\n4,5,6\n";
        let zip = make_zip(&[("Big 0123456789abcdef0123456789abcdef.csv", csv.as_bytes())]);
        let mut ctx = Context::pure().with_compat(CompatMode::Native);
        ctx.limits.max_table_cells = 4;
        let err = read_notion(&zip, &ReaderOptions::default(), &mut ctx);
        assert!(err.is_err(), "expected CSV cell limit error");
    }

    #[test]
    fn notion_zip_fragment_matching_page_slug_resolves_to_actual_heading() {
        let page_a = "# Index\n\n[Jump](B.md#b) and [Top](B.md).\n";
        let page_b = "# Title\n\n## B\n\nDetails.\n";
        let zip = make_zip(&[("A.md", page_a.as_bytes()), ("B.md", page_b.as_bytes())]);

        let mut ctx = Context::pure().with_compat(CompatMode::Native);
        let doc = read_notion(&zip, &ReaderOptions::default(), &mut ctx)
            .ok()
            .unwrap_or_default();

        let links = collect_labeled_links(&doc);
        let find_link = |label: &str| {
            links
                .iter()
                .find(|(l, _)| l == label)
                .map(|(_, u)| u.as_str())
        };
        // `# Title` claims page slug `#b`; `## B` is deduplicated to `#b-1`.
        assert_eq!(find_link("Top"), Some("#b"), "{links:?}");
        assert_eq!(find_link("Jump"), Some("#b-1"), "{links:?}");
        assert!(doc.blocks.iter().any(|b| matches!(
            b,
            Block::Header(h) if h.0 == 2 && h.1.id.as_str() == "b-1" && stringify(&h.2).as_str() == "B"
        )));
    }

    #[test]
    fn notion_slug_pool_deduplicates_thousands_of_duplicate_headings_linearly() {
        let mut pool = SlugPool::default();
        let mut seen = std::collections::HashSet::with_capacity(8_000);
        for _ in 0..8_000 {
            assert!(seen.insert(pool.allocate("same")));
        }
        assert!(seen.contains("same"));
        assert!(seen.contains("same-7999"));
    }
}
