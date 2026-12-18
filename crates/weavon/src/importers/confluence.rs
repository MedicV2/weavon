//! Native `-f confluence` reader for Confluence Storage Format XML and HTML exports.
//!
//! Handles:
//! - Confluence Storage Format XML (`<ac:structured-macro>`, `<ac:task-list>`,
//!   `<ac:link>`, `<ac:image>`, `<ri:page>`, `<ri:attachment>`, `<ri:url>`),
//! - Confluence HTML space and page exports (`.confluence-information-macro`,
//!   `.code.panel`, `.expand-container`, `.confluenceTable`,
//!   `.confluence-embedded-file-wrapper`, `.inline-task-list`, chrome stripping
//!   of `#breadcrumb-section`, `#footer`, `.page-metadata` -> `Meta`),
//! - Confluence HTML/XML ZIP exports with strict ZIP-bomb & path-traversal checks
//!   and content-deduplicated attachments in `context.media`.

mod html_export;
mod storage;

use std::collections::HashMap;

use weavon_ast::SortCold as _;
use weavon_ast::walk::walk_inlines_mut;
use weavon_ast::{Block, Inline, Pandoc, Text};
use weavon_core::shared::{stringify, stringify_meta};
use weavon_core::{Context, ReaderOptions, Result};

use super::{
    SlugPool, ZipBudget, decode_text, ensure_page_anchor, init_media_dedup,
    is_external_or_special_url, is_zip_bytes, merge_page_into, percent_decode_str,
    resolve_virtual_path, slugify, store_dedup_media, unpack_zip_entries,
    warn_escaping_archive_image,
};
use html_export::parse_confluence_html;
use storage::parse_storage_xml;

/// Maximum recursion depth when walking Confluence XML DOM trees.
const MAX_XML_WALK_DEPTH: usize = 256;

/// Reads a Confluence export (Storage Format XML, HTML export, or ZIP export)
/// into a Pandoc AST.
///
/// # Errors
///
/// Returns [`weavon_core::Error::Parse`] if a ZIP archive is corrupt or violates archive
/// safety limits, or if HTML parsing exceeds configured limits.
pub fn read_confluence(
    bytes: &[u8],
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    if is_zip_bytes(bytes) {
        read_confluence_zip(bytes, options, context)
    } else {
        let text = decode_text(bytes);
        read_confluence_text(&text, options, context)
    }
}

/// Reads a Confluence Storage Format XML or HTML text document into a Pandoc AST.
pub fn read_confluence_text(
    text: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    if is_storage_format_xml(text) {
        parse_storage_xml(text, options, context)
    } else {
        parse_confluence_html(text, options, context)
    }
}

/// Returns `true` when `text` contains Confluence Storage Format XML tags.
pub fn is_storage_format_xml(text: &str) -> bool {
    text.contains("<ac:") || text.contains("<ri:")
}

fn read_confluence_zip(
    bytes: &[u8],
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let mut budget = ZipBudget::from_limits(&context.limits);
    let mut entries = Vec::new();
    unpack_zip_entries(bytes, "", 0, &context.limits, &mut budget, &mut entries)?;

    let mut pages: Vec<(String, Vec<u8>)> = Vec::new();
    let mut media_entries: Vec<(String, Vec<u8>)> = Vec::new();

    for (path, data) in entries {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".html")
            || lower.ends_with(".htm")
            || lower.ends_with(".xml")
            || lower.ends_with(".xhtml")
        {
            pages.push((path, data));
        } else if !lower.ends_with(".css") && !lower.ends_with(".js") {
            media_entries.push((path, data));
        }
    }

    // Place `index.html` first, then shallower paths, then lexicographical.
    pages.sort_cold_by(|a, b| {
        let a_idx = a.0.eq_ignore_ascii_case("index.html");
        let b_idx = b.0.eq_ignore_ascii_case("index.html");
        b_idx
            .cmp(&a_idx)
            .then_with(|| {
                a.0.bytes()
                    .filter(|&c| c == b'/')
                    .count()
                    .cmp(&b.0.bytes().filter(|&c| c == b'/').count())
            })
            .then_with(|| a.0.cmp(&b.0))
    });

    media_entries.sort_cold_by(|a, b| a.0.cmp(&b.0));
    let (mut hash_to_key, mut used_keys) = init_media_dedup(context);
    let mut media_lookup: HashMap<String, String> = HashMap::new();
    for (raw_path, data) in media_entries {
        let filename = raw_path.rsplit('/').next().unwrap_or(&raw_path);
        let (stem, ext) = match filename.rsplit_once('.') {
            Some((s, e)) => (s, Some(e)),
            None => (filename, None),
        };
        let key = store_dedup_media(context, stem, ext, data, &mut hash_to_key, &mut used_keys)
            .into_string();
        media_lookup.insert(raw_path.clone(), key.clone());
        media_lookup.insert(raw_path.to_ascii_lowercase(), key.clone());
        media_lookup
            .entry(filename.to_owned())
            .or_insert_with(|| key.clone());
        media_lookup
            .entry(weavon_ast::join_text!("attachments/", filename))
            .or_insert(key);
    }

    struct ParsedPage {
        path: String,
        title: String,
        slug: String,
        doc: Pandoc,
    }

    let mut parsed_pages = Vec::with_capacity(pages.len());
    let mut used_slugs = SlugPool::default();
    let mut page_lookup: HashMap<String, String> = HashMap::new();

    for (path, data) in &pages {
        let text = decode_text(data);
        let doc = read_confluence_text(&text, options, context)?;
        let title = confluence_page_title(path, &doc);
        let slug = used_slugs.allocate(&slugify(&title));
        let anchor = weavon_ast::join_text!("#", slug);
        page_lookup.insert(path.clone(), anchor.clone());
        page_lookup.insert(path.to_ascii_lowercase(), anchor.clone());
        if let Some(base_name) = path.rsplit('/').next() {
            page_lookup
                .entry(base_name.to_owned())
                .or_insert_with(|| anchor.clone());
            page_lookup
                .entry(base_name.to_ascii_lowercase())
                .or_insert(anchor);
        }
        parsed_pages.push(ParsedPage {
            path: path.clone(),
            title,
            slug,
            doc,
        });
    }

    let mut combined = Pandoc::default();
    for (idx, mut page) in parsed_pages.into_iter().enumerate() {
        let base_dir = match page.path.rsplit_once('/') {
            Some((d, _)) => d,
            None => "",
        };
        rewrite_confluence_links(
            &mut page.doc,
            base_dir,
            &page_lookup,
            &media_lookup,
            context,
        );
        ensure_page_anchor(&mut page.doc, &page.title, &page.slug);
        merge_page_into(&mut combined, page.doc, idx == 0);
    }

    Ok(combined)
}

fn confluence_page_title(path: &str, doc: &Pandoc) -> String {
    if let Some(Block::Header(h)) = doc.blocks.first() {
        let text = stringify(&h.2).into_string();
        if !text.trim().is_empty() {
            return text.trim().to_owned();
        }
    }
    if let Some(meta_title) = doc.meta.get("title") {
        let text = stringify_meta(meta_title).into_string();
        if !text.trim().is_empty() {
            return text.trim().to_owned();
        }
    }
    let filename = path.rsplit('/').next().unwrap_or(path);
    filename
        .rsplit_once('.')
        .map_or(filename, |(s, _)| s)
        .to_owned()
}

fn rewrite_confluence_links(
    doc: &mut Pandoc,
    base_dir: &str,
    page_lookup: &HashMap<String, String>,
    media_lookup: &HashMap<String, String>,
    context: &mut Context,
) {
    #[inline(never)]
    fn lookup_ci<'a>(
        map: &'a HashMap<String, String>,
        resolved: &str,
        decoded: &str,
    ) -> Option<&'a String> {
        map.get(resolved)
            .or_else(|| map.get(&resolved.to_ascii_lowercase()))
            .or_else(|| map.get(decoded))
            .or_else(|| map.get(&decoded.to_ascii_lowercase()))
    }
    #[inline(never)]
    fn visit(
        inline: &mut Inline,
        base_dir: &str,
        media_lookup: &HashMap<String, String>,
        page_lookup: &HashMap<String, String>,
        context: &mut Context,
    ) {
        match inline {
            Inline::Image(b) => {
                let (_, _, target) = &mut **b;
                let raw_url = target.url.to_string();
                if is_external_or_special_url(&raw_url) {
                    return;
                }
                let path_part = raw_url.split(['?', '#']).next().unwrap_or(&raw_url);
                let decoded = percent_decode_str(path_part);
                let Some(resolved) = resolve_virtual_path(base_dir, &decoded) else {
                    warn_escaping_archive_image(context, &raw_url);
                    target.url = Text::default();
                    return;
                };
                if let Some(key) = lookup_ci(media_lookup, &resolved, &decoded) {
                    target.url = weavon_core::shared::text_from(key.as_str());
                }
            }
            Inline::Link(b) => {
                let (_, _, target) = &mut **b;
                let raw_url = target.url.to_string();
                if is_external_or_special_url(&raw_url) {
                    return;
                }
                let (path_part, frag) = match raw_url.split_once('#') {
                    Some((p, f)) => (p, Some(f)),
                    None => (raw_url.as_str(), None),
                };
                let decoded = percent_decode_str(path_part);
                let Some(resolved) = resolve_virtual_path(base_dir, &decoded) else {
                    return;
                };
                if let Some(key) = lookup_ci(media_lookup, &resolved, &decoded) {
                    target.url = weavon_core::shared::text_from(key.as_str());
                    return;
                }
                if let Some(anchor) = lookup_ci(page_lookup, &resolved, &decoded) {
                    target.url = match frag {
                        Some(f) if !f.is_empty() => weavon_core::shared::text_owned(
                            weavon_ast::join_text!("#", slugify(&percent_decode_str(f))),
                        ),
                        _ => weavon_core::shared::text_from(anchor.as_str()),
                    };
                }
            }
            _ => {}
        }
    }
    walk_inlines_mut(doc, |inline| {
        visit(inline, base_dir, media_lookup, page_lookup, context);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_core::CompatMode;

    fn collect_links(doc: &Pandoc) -> Vec<String> {
        let mut urls = Vec::new();
        let mut clone = doc.clone();
        walk_inlines_mut(&mut clone, |inline| {
            if let Inline::Link(b) = inline {
                urls.push(b.2.url.to_string());
            }
        });
        urls
    }

    #[test]
    fn confluence_storage_xml_preserves_empty_time_lozenges_and_user_mentions() {
        let xml = concat!(
            r#"<p>Ship date: <time datetime="2026-03-15"/> and <time datetime="2026-04-01">April 1</time>.</p>"#,
            r#"<p>Owners: <ac:link><ri:user ri:username="alice"/></ac:link>, "#,
            r#"<ac:link><ri:user ri:account-id="557058:abc"/></ac:link>, "#,
            r#"<ac:link><ri:user ri:userkey="ff808181"/></ac:link>, "#,
            r#"<ac:link><ri:user ri:account-id="999"/><ac:plain-text-link-body><![CDATA[Carol Jones]]></ac:plain-text-link-body></ac:link>, "#,
            r#"<ac:link><ri:user ri:username="bob"/><ac:link-body><strong>Bob</strong></ac:link-body></ac:link>.</p>"#,
        );
        let mut ctx = Context::pure().with_compat(CompatMode::Native);
        let doc = read_confluence(xml.as_bytes(), &ReaderOptions::default(), &mut ctx)
            .ok()
            .unwrap_or_default();

        let text = weavon_core::shared::stringify_blocks(&doc.blocks);
        assert!(text.contains("2026-03-15"), "missing date lozenge: {text}");
        assert!(
            text.contains("April 1"),
            "missing explicit time text: {text}"
        );
        assert!(
            !text.contains("2026-04-01"),
            "non-empty <time> should not duplicate datetime: {text}"
        );
        assert!(text.contains("@alice"), "missing @alice mention: {text}");
        assert!(
            text.contains("@557058:abc"),
            "missing @account-id mention: {text}"
        );
        assert!(
            text.contains("@ff808181"),
            "missing @userkey mention: {text}"
        );
        assert!(
            text.contains("Carol Jones"),
            "missing plain-text-link-body mention: {text}"
        );
        assert!(
            text.contains("Bob"),
            "missing rich link-body mention: {text}"
        );

        // No broken empty `[](#)` links produced for user mentions.
        let links = collect_links(&doc);
        assert!(links.is_empty(), "unexpected links for mentions: {links:?}");
    }

    #[test]
    fn confluence_html_preserves_empty_time_lozenge() {
        let html = r#"<html><body><div id="main-content"><p>Target: <time datetime="2026-03-15"></time></p></div></body></html>"#;
        let mut ctx = Context::pure().with_compat(CompatMode::Native);
        let doc = read_confluence(html.as_bytes(), &ReaderOptions::default(), &mut ctx)
            .ok()
            .unwrap_or_default();
        let text = weavon_core::shared::stringify_blocks(&doc.blocks);
        assert!(text.contains("2026-03-15"), "{text}");
    }
}
