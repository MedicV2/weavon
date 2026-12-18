//! Gives the identifiers of the pages of a Notion export unique values and rewrites the links between the pages.

use std::collections::HashMap;

use weavon_ast::walk::walk_inlines_mut;
use weavon_ast::{Attr, Block, Inline, Pandoc, Row};
use weavon_core::Context;
use weavon_core::shared::stringify;

use crate::importers::{
    SlugPool, is_external_or_special_url, percent_decode_str, resolve_virtual_path, slugify,
    warn_escaping_archive_image,
};

use super::{PageTarget, clean_notion_path, has_notion_uuid_in_path};

pub(super) fn register_id_aliases(
    id_map: &mut HashMap<String, String>,
    original: &str,
    final_id: &str,
) {
    if original.is_empty() {
        return;
    }
    id_map
        .entry(original.to_owned())
        .or_insert_with(|| final_id.to_owned());
    let lower = original.to_ascii_lowercase();
    id_map.entry(lower).or_insert_with(|| final_id.to_owned());
    let slug = slugify(original);
    id_map.entry(slug).or_insert_with(|| final_id.to_owned());
}

fn resolve_fragment<'a>(id_map: &'a HashMap<String, String>, raw_frag: &str) -> Option<&'a str> {
    if let Some(mapped) = id_map.get(raw_frag) {
        return Some(mapped.as_str());
    }
    let decoded = percent_decode_str(raw_frag);
    if let Some(mapped) = id_map.get(&decoded) {
        return Some(mapped.as_str());
    }
    let lower = decoded.to_ascii_lowercase();
    if let Some(mapped) = id_map.get(&lower) {
        return Some(mapped.as_str());
    }
    let slug = slugify(&decoded);
    id_map.get(&slug).map(String::as_str)
}

fn dedup_attr_id(
    attr: &mut Attr,
    used_ids: &mut SlugPool,
    id_map: &mut HashMap<String, String>,
) -> Option<String> {
    if attr.id.is_empty() {
        return None;
    }
    let orig = attr.id.to_string();
    let final_id = used_ids.allocate(&orig);
    attr.id = weavon_core::shared::text_from(final_id.as_str());
    register_id_aliases(id_map, &orig, &final_id);
    Some(final_id)
}

pub(super) fn dedup_page_ids(
    doc: &mut Pandoc,
    skip_first_header_id: bool,
    used_ids: &mut SlugPool,
    id_map: &mut HashMap<String, String>,
) {
    for (idx, block) in doc.blocks.iter_mut().enumerate() {
        if idx == 0
            && skip_first_header_id
            && let Block::Header(h) = block
        {
            dedup_inlines_ids(&mut h.2, used_ids, id_map);
            continue;
        }
        dedup_block_ids(block, used_ids, id_map);
    }
}

fn dedup_blocks_ids(
    blocks: &mut [Block],
    used_ids: &mut SlugPool,
    id_map: &mut HashMap<String, String>,
) {
    for block in blocks {
        dedup_block_ids(block, used_ids, id_map);
    }
}

fn dedup_block_ids(
    block: &mut Block,
    used_ids: &mut SlugPool,
    id_map: &mut HashMap<String, String>,
) {
    match block {
        Block::Plain(inlines) | Block::Para(inlines) => {
            dedup_inlines_ids(inlines, used_ids, id_map);
        }
        Block::LineBlock(lines) => {
            for line in lines {
                dedup_inlines_ids(line, used_ids, id_map);
            }
        }
        Block::CodeBlock(b) => {
            dedup_attr_id(&mut b.0, used_ids, id_map);
        }
        Block::RawBlock(_) | Block::HorizontalRule => {}
        Block::BlockQuote(blocks) => dedup_blocks_ids(blocks, used_ids, id_map),
        Block::OrderedList(b) => {
            for item in &mut b.1 {
                dedup_blocks_ids(item, used_ids, id_map);
            }
        }
        Block::BulletList(items) => {
            for item in items {
                dedup_blocks_ids(item, used_ids, id_map);
            }
        }
        Block::DefinitionList(entries) => {
            for (term, defs) in entries {
                dedup_inlines_ids(term, used_ids, id_map);
                for def in defs {
                    dedup_blocks_ids(def, used_ids, id_map);
                }
            }
        }
        Block::Header(b) => {
            let text_slug = slugify(&stringify(&b.2));
            let final_id = if b.1.id.is_empty() {
                let allocated = used_ids.allocate(&text_slug);
                b.1.id = weavon_core::shared::text_from(allocated.as_str());
                allocated
            } else {
                dedup_attr_id(&mut b.1, used_ids, id_map).unwrap_or_default()
            };
            if !final_id.is_empty() {
                id_map.entry(text_slug).or_insert(final_id);
            }
            dedup_inlines_ids(&mut b.2, used_ids, id_map);
        }
        Block::Table(table) => {
            dedup_attr_id(&mut table.attr, used_ids, id_map);
            if let Some(short) = &mut table.caption.short {
                dedup_inlines_ids(short, used_ids, id_map);
            }
            dedup_blocks_ids(&mut table.caption.long, used_ids, id_map);
            dedup_attr_id(&mut table.head.attr, used_ids, id_map);
            dedup_rows_ids(&mut table.head.rows, used_ids, id_map);
            for body in &mut table.bodies {
                dedup_attr_id(&mut body.attr, used_ids, id_map);
                dedup_rows_ids(&mut body.head, used_ids, id_map);
                dedup_rows_ids(&mut body.body, used_ids, id_map);
            }
            dedup_attr_id(&mut table.foot.attr, used_ids, id_map);
            dedup_rows_ids(&mut table.foot.rows, used_ids, id_map);
        }
        Block::Figure(b) => {
            dedup_attr_id(&mut b.0, used_ids, id_map);
            if let Some(short) = &mut b.1.short {
                dedup_inlines_ids(short, used_ids, id_map);
            }
            dedup_blocks_ids(&mut b.1.long, used_ids, id_map);
            dedup_blocks_ids(&mut b.2, used_ids, id_map);
        }
        Block::Div(b) => {
            dedup_attr_id(&mut b.0, used_ids, id_map);
            dedup_blocks_ids(&mut b.1, used_ids, id_map);
        }
    }
}

fn dedup_rows_ids(rows: &mut [Row], used_ids: &mut SlugPool, id_map: &mut HashMap<String, String>) {
    for row in rows {
        dedup_attr_id(&mut row.attr, used_ids, id_map);
        for cell in &mut row.cells {
            dedup_attr_id(&mut cell.attr, used_ids, id_map);
            dedup_blocks_ids(&mut cell.content, used_ids, id_map);
        }
    }
}

fn dedup_inlines_ids(
    inlines: &mut [Inline],
    used_ids: &mut SlugPool,
    id_map: &mut HashMap<String, String>,
) {
    for inline in inlines {
        match inline {
            Inline::Emph(inner)
            | Inline::Underline(inner)
            | Inline::Strong(inner)
            | Inline::Strikeout(inner)
            | Inline::Superscript(inner)
            | Inline::Subscript(inner)
            | Inline::SmallCaps(inner) => dedup_inlines_ids(inner, used_ids, id_map),
            Inline::Quoted(_, inner) => dedup_inlines_ids(inner, used_ids, id_map),
            Inline::Cite(b) => {
                for cite in &mut b.0 {
                    dedup_inlines_ids(&mut cite.prefix, used_ids, id_map);
                    dedup_inlines_ids(&mut cite.suffix, used_ids, id_map);
                }
                dedup_inlines_ids(&mut b.1, used_ids, id_map);
            }
            Inline::Code(b) => {
                dedup_attr_id(&mut b.0, used_ids, id_map);
            }
            Inline::Link(b) | Inline::Image(b) => {
                dedup_attr_id(&mut b.0, used_ids, id_map);
                dedup_inlines_ids(&mut b.1, used_ids, id_map);
            }
            Inline::Span(b) => {
                dedup_attr_id(&mut b.0, used_ids, id_map);
                dedup_inlines_ids(&mut b.1, used_ids, id_map);
            }
            Inline::Note(blocks) => dedup_blocks_ids(blocks, used_ids, id_map),
            Inline::Str(_)
            | Inline::Space
            | Inline::SoftBreak
            | Inline::LineBreak
            | Inline::Math(..)
            | Inline::RawInline(..) => {}
        }
    }
}
#[allow(
    clippy::too_many_arguments,
    reason = "the link rewrite passes the page data and the lookup tables as separate arguments"
)]
pub(super) fn rewrite_notion_links(
    doc: &mut Pandoc,
    base_dir: &str,
    current_page_idx: Option<usize>,
    page_targets: &[PageTarget],
    page_lookup: &HashMap<String, usize>,
    media_lookup: &HashMap<String, String>,
    in_zip: bool,
    context: &mut Context,
) {
    walk_inlines_mut(doc, |inline| match inline {
        Inline::Image(b) => {
            let (_, _, target) = &mut **b;
            target.url = weavon_core::shared::text_owned(rewrite_target(
                &target.url,
                base_dir,
                current_page_idx,
                page_targets,
                page_lookup,
                media_lookup,
                true,
                in_zip,
                context,
            ));
        }
        Inline::Link(b) => {
            let (_, _, target) = &mut **b;
            target.url = weavon_core::shared::text_owned(rewrite_target(
                &target.url,
                base_dir,
                current_page_idx,
                page_targets,
                page_lookup,
                media_lookup,
                false,
                in_zip,
                context,
            ));
        }
        _ => {}
    });
}

#[allow(
    clippy::too_many_arguments,
    reason = "the link rewrite passes the page data and the lookup tables as separate arguments"
)]
fn rewrite_target(
    raw_url: &str,
    base_dir: &str,
    current_page_idx: Option<usize>,
    page_targets: &[PageTarget],
    page_lookup: &HashMap<String, usize>,
    media_lookup: &HashMap<String, String>,
    is_image: bool,
    in_zip: bool,
    context: &mut Context,
) -> String {
    // Intra-page `#fragment` links inside a multi-page Notion ZIP must be rewritten
    // to this page's deduplicated target ID when the original ID was renamed.
    if !is_image
        && in_zip
        && let Some(frag) = raw_url.trim().strip_prefix('#')
    {
        if !frag.is_empty()
            && let Some(target) = current_page_idx.and_then(|idx| page_targets.get(idx))
            && let Some(mapped) = resolve_fragment(&target.id_map, frag)
        {
            return weavon_ast::join_text!("#", mapped);
        }
        return raw_url.to_owned();
    }

    if is_external_or_special_url(raw_url) {
        return raw_url.to_owned();
    }
    let (path_part, frag) = match raw_url.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (raw_url, None),
    };

    // Standalone (non-ZIP) `.md`/`.html`: keep all local relative links intact so
    // links to sibling files on disk (including Notion UUID filenames) keep working.
    if !in_zip {
        return raw_url.to_owned();
    }

    let decoded = percent_decode_str(path_part);
    let resolved = resolve_virtual_path(base_dir, &decoded);

    // Neutralize escaping relative image paths inside ZIP archives so downstream
    // binary writers cannot resolve `../` paths against the host filesystem.
    if is_image && resolved.is_none() {
        warn_escaping_archive_image(context, raw_url);
        return String::new();
    }

    if let Some(res) = &resolved {
        let lookup_media = |candidate: &str| -> Option<String> {
            media_lookup
                .get(candidate)
                .or_else(|| media_lookup.get(&candidate.to_ascii_lowercase()))
                .or_else(|| media_lookup.get(&clean_notion_path(candidate)))
                .cloned()
        };
        // Check bundled media first.
        if let Some(found) = lookup_media(res).or_else(|| lookup_media(&decoded)) {
            return found;
        }

        let lookup_page = |candidate: &str| -> Option<usize> {
            page_lookup
                .get(candidate)
                .or_else(|| page_lookup.get(&candidate.to_ascii_lowercase()))
                .or_else(|| page_lookup.get(&clean_notion_path(candidate)))
                .copied()
        };
        // Check bundled pages (for links), resolving `#fragment` against the target
        // page's deduplicated ID map and falling back to the target page's top anchor.
        if !is_image
            && let Some(target_idx) = lookup_page(res).or_else(|| lookup_page(&decoded))
            && let Some(target) = page_targets.get(target_idx)
        {
            return match frag {
                Some(f) if !f.is_empty() => {
                    if let Some(mapped) = resolve_fragment(&target.id_map, f) {
                        weavon_ast::join_text!("#", mapped)
                    } else {
                        weavon_ast::join_text!("#", target.slug)
                    }
                }
                _ => weavon_ast::join_text!("#", target.slug),
            };
        }

        if has_notion_uuid_in_path(raw_url) {
            return clean_notion_path(raw_url);
        }
    }

    match frag {
        Some(f) if !f.is_empty() => weavon_ast::join_text!(path_part, "#", f),
        _ => raw_url.to_owned(),
    }
}
