//! The links and the image paths between the chapters of a book.

use super::output_plan::{AssetCopyGuard, AssetReservation};
use super::*;
use weavon::shared::IntoText;

fn is_non_local_href(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.starts_with("//")
        || trimmed.starts_with('/')
        || is_url_like(trimmed)
        || trimmed.starts_with("mailto:")
        || trimmed.starts_with("data:")
        || trimmed.starts_with("tel:")
        || trimmed.starts_with("javascript:")
}

fn is_markdown_extension(path: &str) -> Option<usize> {
    let lower = path.to_ascii_lowercase();
    for ext in [".markdown", ".mdown", ".mdwn", ".mkdn", ".mkd", ".md"] {
        if lower.ends_with(ext) && path.len() > ext.len() {
            return Some(path.len() - ext.len());
        }
    }
    None
}

fn split_url_suffix(url: &str) -> (&str, &str) {
    match url.find(['?', '#']) {
        Some(idx) => (url.at(..idx), url.at(idx..)),
        None => (url, ""),
    }
}

pub(super) fn rewrite_folder_markdown_links(doc: &mut Pandoc) {
    weavon::ast::walk::walk_inlines_mut(doc, |inline| {
        let Inline::Link(b) = inline else {
            return;
        };
        let (_, _, target) = &mut **b;
        let url = target.url.as_str();
        if is_non_local_href(url) {
            return;
        }
        let (path_part, suffix) = split_url_suffix(url);
        if let Some(stem_len) = is_markdown_extension(path_part) {
            let rewritten = format!("{}.html{suffix}", &path_part[..stem_len]);
            target.url = rewritten.into_text();
        }
    });
}

fn normalize_rel_key(path: &str, base_dir: &str) -> String {
    let normalized = path.replace('\\', "/");
    let stripped = normalized.strip_prefix("./").unwrap_or(&normalized);
    let base_norm = base_dir.replace('\\', "/");
    let base_trim = base_norm.trim_end_matches('/');
    let rel = if !base_trim.is_empty() && base_trim != "." {
        stripped
            .strip_prefix(&weavon_data::concat2(base_trim, "/"))
            .unwrap_or(stripped)
    } else {
        stripped
    };
    name_key(rel)
}

/// Computes the globally unique heading ID for one heading block, matching
/// the deduplication performed by [`render_html_book`]. Returns `(base_id, unique_id)`.
pub(super) fn next_unique_heading_id(
    attr_id: &str,
    text: &str,
    used_ids: &mut HashSet<String>,
) -> (String, String) {
    let base = if attr_id.is_empty() {
        slugify(text)
    } else {
        attr_id.to_owned()
    };
    let mut id = base.clone();
    let mut suffix = 1usize;
    while !used_ids.insert(id.clone()) {
        id = weavon::ast::join_text!(base, "-", suffix);
        suffix += 1;
    }
    (base, id)
}

pub(super) fn collect_chapter_anchor(
    chapter_path: &str,
    project_dir: &str,
    chapter_idx: usize,
    blocks: &[Block],
    used_ids: &mut HashSet<String>,
) -> ChapterAnchor {
    let mut first_heading: Option<String> = None;
    let mut heading_ids: Vec<(String, String)> = Vec::new();
    for block in blocks {
        if let Block::Header(h) = block {
            let (_, attr, inlines) = &**h;
            let text = stringify(inlines).into_string();
            let (base, unique_id) = next_unique_heading_id(&attr.id, &text, used_ids);
            if first_heading.is_none() {
                first_heading = Some(unique_id.clone());
            }
            if !heading_ids.iter().any(|(k, _)| *k == base) {
                heading_ids.push((base, unique_id));
            }
        }
    }
    ChapterAnchor {
        key: normalize_rel_key(chapter_path, project_dir),
        anchor: first_heading
            .unwrap_or_else(|| weavon::ast::join_text!("chapter-", chapter_idx + 1)),
        heading_ids,
    }
}

pub(super) fn rewrite_book_markdown_links(doc: &mut Pandoc, chapter_anchors: &[ChapterAnchor]) {
    weavon::ast::walk::walk_inlines_mut(doc, |inline| {
        let Inline::Link(b) = inline else {
            return;
        };
        let (_, _, target) = &mut **b;
        let url = target.url.as_str();
        if is_non_local_href(url) {
            return;
        }
        let (path_part, suffix) = split_url_suffix(url);
        if let Some(stem_len) = is_markdown_extension(path_part) {
            let key = name_key(path_part.replace('\\', "/").trim_start_matches("./"));
            let base_name = key.rsplit('/').next().unwrap_or(&key);
            let matched = chapter_anchors.iter().find(|ch| ch.key == key).or_else(|| {
                chapter_anchors
                    .iter()
                    .find(|ch| ch.key.rsplit('/').next() == Some(base_name))
            });
            if let Some(ch) = matched {
                if let Some(hash_pos) = suffix.find('#')
                    && hash_pos + 1 < suffix.len()
                {
                    let frag = suffix.at(hash_pos + 1..);
                    if let Some((_, resolved_id)) =
                        ch.heading_ids.iter().find(|(orig, _)| *orig == frag)
                    {
                        target.url = weavon::ast::join_text!("#", resolved_id).into_text();
                    } else {
                        target.url = suffix.at(hash_pos..).into_text();
                    }
                } else {
                    target.url = weavon::ast::join_text!("#", ch.anchor).into_text();
                }
            } else {
                let rewritten = format!("{}.html{suffix}", &path_part[..stem_len]);
                target.url = rewritten.into_text();
            }
        }
    });
}

pub(super) fn normalize_chapter_image_urls(
    doc: &mut Pandoc,
    chapter_path: &str,
    canonical_project_root: &Path,
) {
    let chapter_dir = Path::new(chapter_path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty());
    let Some(chapter_dir) = chapter_dir else {
        return;
    };
    weavon::ast::walk::walk_inlines_mut(doc, |inline| {
        let Inline::Image(b) = inline else {
            return;
        };
        let (_, _, target) = &mut **b;
        let url = target.url.as_str();
        if is_non_local_href(url) {
            return;
        }
        let (path_part, suffix) = split_url_suffix(url);
        let candidate = chapter_dir.join(path_part);
        if let Ok(resolved) = resolve_real_path(&candidate)
            && resolved.starts_with(canonical_project_root)
            && resolved.is_file()
            && let Ok(rel) = resolved.strip_prefix(canonical_project_root)
        {
            let slash = slash_path(rel);
            target.url = weavon::ast::join_text!(slash, suffix).into_text();
        }
    });
}

pub(super) fn copy_referenced_local_assets(
    doc: &mut Pandoc,
    source_dir: &Path,
    out_dir: &Path,
    approved_output_root: &Path,
    allowed_input_roots: &[PathBuf],
    reservations: &Mutex<OutputPlanner>,
) -> Result<()> {
    const MAX_COPY_BYTES: u64 = 64 << 20;
    let mut first_error: Option<Error> = None;

    weavon::ast::walk::walk_inlines_mut(doc, |inline| {
        if first_error.is_some() {
            return;
        }
        let Inline::Image(b) = inline else {
            return;
        };
        let (_, _, target) = &mut **b;
        let raw_url = target.url.as_str();
        if is_non_local_href(raw_url) {
            return;
        }
        let (path_part, suffix) = split_url_suffix(raw_url);
        if path_part.is_empty() || path_part.contains('\0') {
            return;
        }
        let candidate = source_dir.join(path_part);
        let Ok(real_src) = std::fs::canonicalize(&candidate) else {
            return;
        };
        if !real_src.is_file() {
            return;
        }
        if !allowed_input_roots
            .iter()
            .any(|root| real_src.starts_with(root))
        {
            return;
        }
        let Ok(meta) = std::fs::metadata(&real_src) else {
            return;
        };
        if meta.len() > MAX_COPY_BYTES {
            return;
        }
        let clean_rel = path_part.trim_start_matches("./");
        let direct_dest = out_dir.join(clean_rel);
        let (dest, rewritten) = match resolve_real_path(&direct_dest) {
            Ok(real_dest)
                if real_dest.starts_with(approved_output_root)
                    && real_dest != approved_output_root =>
            {
                (real_dest, None)
            }
            _ => {
                let Some(file_name) = real_src.file_name().and_then(|n| n.to_str()) else {
                    return;
                };
                let fallback = approved_output_root.join("assets").join(file_name);
                let Ok(real_fallback) = resolve_real_path(&fallback) else {
                    return;
                };
                if !real_fallback.starts_with(approved_output_root) {
                    return;
                }
                let rel_url = relative_url_between(out_dir, &real_fallback);
                (
                    real_fallback,
                    Some(weavon::ast::join_text!(rel_url, suffix)),
                )
            }
        };
        if dest == real_src {
            if let Some(new_url) = rewritten {
                target.url = new_url.into_text();
            }
            return;
        }
        let reservation = {
            let mut guard = reservations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.reserve_asset(&dest, &real_src, approved_output_root)
        };
        match reservation {
            Ok(AssetReservation::Write(tracker)) => {
                let guard = AssetCopyGuard::new(tracker);
                match std::fs::read(&real_src) {
                    Ok(bytes) => {
                        if let Err(err) = write_bytes_atomic(&dest, &bytes) {
                            let msg = err.to_string();
                            guard.finish(Err(msg));
                            first_error = Some(err);
                            return;
                        }
                        guard.finish(Ok(()));
                    }
                    Err(err) => {
                        let io_err =
                            weavon::error::io_error(&real_src.to_string_lossy(), "readAsset", &err);
                        let msg = io_err.to_string();
                        guard.finish(Err(msg));
                        first_error = Some(io_err);
                        return;
                    }
                }
            }
            Ok(AssetReservation::Wait(tracker)) => {
                if let Err(msg) = tracker.wait() {
                    first_error = Some(crate::app_err_fmt(format_args!(
                        "weavon build: failed to copy shared asset '{}': {msg}",
                        dest.display()
                    )));
                    return;
                }
            }
            Err(err) => {
                first_error = Some(err.into());
                return;
            }
        }
        if let Some(new_url) = rewritten {
            target.url = new_url.into_text();
        }
    });

    match first_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn relative_url_between(from_dir: &Path, to_file: &Path) -> String {
    let from_parts: Vec<_> = from_dir.components().collect();
    let to_parts: Vec<_> = to_file.components().collect();
    let common = from_parts
        .iter()
        .zip(&to_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut rel = Vec::new();
    for _ in common..from_parts.len() {
        rel.push("..".to_owned());
    }
    for comp in to_parts.at(common..) {
        rel.push(comp.as_os_str().to_string_lossy().into_owned());
    }
    rel.join("/")
}
