//! Native-only SaaS wiki importers (`-f notion` and `-f confluence`).
//!
//! Both formats are registered exclusively in [`weavon_core::CompatMode::Native`]
//! and are completely absent in `--compat=pandoc`.

use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::IntoText;
pub(crate) use weavon_core::shared::is_non_local_url as is_external_or_special_url;
pub(crate) use weavon_core::shared::words_to_inlines;

#[cfg(feature = "format-html")]
pub mod confluence;
#[cfg(all(feature = "format-markdown", feature = "format-html"))]
pub mod notion;
#[cfg(all(test, feature = "format-markdown", feature = "format-html"))]
mod tests;

use std::collections::{HashMap, HashSet};

use weavon_archive::media::{
    decode_percent_bytes, image_size_and_mime, is_safe_media_path, mime_from_extension,
};
use weavon_archive::zip::{Archive, ArchiveLimits};
#[cfg(feature = "format-html")]
use weavon_ast::Attr;
#[cfg(feature = "format-markdown")]
use weavon_ast::callout::{Callout, CalloutCollapse, CalloutKind};
use weavon_ast::{Block, MetaValue, Pandoc, Text};
use weavon_core::shared::{Quotes, escape_html, sha256_hex};
use weavon_core::{
    Context, Diagnostic, Error, Extension, MediaItem, Reader, ReaderOptions, Result, Sources,
    default_extensions,
};

/// Maximum nesting depth for ZIP-inside-ZIP archives (outer export + inner `Export-*.zip`).
pub(crate) const MAX_ZIP_DEPTH: usize = 2;

/// Maximum byte length accepted when percent-decoding a relative link or path.
const MAX_DECODED_PATH_BYTES: usize = 4_096;

/// Returns `true` if `bytes` begins with a ZIP local-file or empty-archive signature.
pub(crate) fn is_zip_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && (bytes[0..4] == [0x50, 0x4B, 0x03, 0x04] || bytes[0..4] == [0x50, 0x4B, 0x05, 0x06])
}

/// Decodes UTF-8 text (stripping any leading BOM and `\r`), falling back to Latin-1.
pub(crate) fn decode_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut text = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
    };
    if text.contains('\r') {
        text.retain(|c| c != '\r');
    }
    text
}

/// Validates a ZIP entry path against directory traversal, absolute paths,
/// backslashes, Windows drive prefixes, NUL bytes, and `.` / `..` components.
pub(crate) fn validate_archive_entry_path(name: &str) -> Result<()> {
    if name.is_empty()
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.contains('\\')
        || name.contains('\0')
    {
        return Err(Error::Parse(
            weavon_ast::join_text!("unsafe archive entry path '", name, "'").into_text(),
        ));
    }
    let trimmed = name.trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(());
    }
    for segment in trimmed.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains(':')
            || segment.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err(Error::Parse(
                weavon_ast::join_text!("unsafe archive entry path '", name, "'").into_text(),
            ));
        }
    }
    Ok(())
}

/// Returns `true` for macOS metadata entries that should be ignored inside exports.
pub(crate) fn is_ignored_archive_entry(name: &str) -> bool {
    name.starts_with("__MACOSX/")
        || name == "__MACOSX"
        || name
            .rsplit('/')
            .next()
            .is_some_and(|base| base == ".DS_Store" || base.starts_with("._"))
}

/// Shared decompression budget across nested ZIP unpacking.
pub(crate) struct ZipBudget {
    /// Remaining cumulative decompressed bytes allowed.
    pub remaining_bytes: u64,
    /// Remaining cumulative entry count allowed.
    pub remaining_entries: usize,
}

impl ZipBudget {
    /// Builds a budget from [`weavon_core::Limits`].
    pub(crate) fn from_limits(limits: &weavon_core::Limits) -> Self {
        Self {
            remaining_bytes: limits.max_archive_size,
            remaining_entries: limits.max_archive_entries,
        }
    }
}

/// Unpacks a bounded ZIP archive (including nested `.zip` archives up to
/// [`MAX_ZIP_DEPTH`]) into `(normalized_path, bytes)` pairs, rejecting any
/// path-traversal or budget violation.
pub(crate) fn unpack_zip_entries(
    bytes: &[u8],
    prefix: &str,
    depth: usize,
    limits: &weavon_core::Limits,
    budget: &mut ZipBudget,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<()> {
    if depth > MAX_ZIP_DEPTH {
        return Err(Error::Parse(
            "nested archive exceeds maximum nesting depth".into(),
        ));
    }
    let mut archive_limits = ArchiveLimits::from_limits(limits);
    archive_limits.max_total = archive_limits.max_total.min(budget.remaining_bytes);
    archive_limits.max_entries = archive_limits.max_entries.min(budget.remaining_entries);

    let mut archive = Archive::open(bytes, archive_limits).map_err(|err| {
        Error::Parse(weavon_ast::join_text!("invalid archive: ", err).into_text())
    })?;

    let names: Vec<String> = archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    if names.len() > budget.remaining_entries {
        return Err(Error::Parse(weavon_core::shared::text_from(
            "archive entry count exceeds configured limit",
        )));
    }
    budget.remaining_entries = budget.remaining_entries.saturating_sub(names.len());

    // Validate every entry path up front so traversal attempts fail immediately.
    for name in &names {
        validate_archive_entry_path(name)?;
    }

    for name in names {
        if name.ends_with('/') || is_ignored_archive_entry(&name) {
            continue;
        }
        let data = archive
            .read(&name)
            .map_err(|err| {
                Error::Parse(
                    weavon_ast::join_text!("archive entry '", name, "': ", err).into_text(),
                )
            })?
            .unwrap_or_default();
        let data_len = data.len() as u64;
        if data_len > budget.remaining_bytes {
            return Err(Error::Parse(weavon_core::shared::text_from(
                "decompressed archive size exceeds configured limit",
            )));
        }
        budget.remaining_bytes = budget.remaining_bytes.saturating_sub(data_len);

        let full_path = if prefix.is_empty() {
            name.clone()
        } else {
            weavon_ast::join_text!(prefix, "/", name)
        };

        if name.to_ascii_lowercase().ends_with(".zip") && is_zip_bytes(&data) {
            if depth >= MAX_ZIP_DEPTH {
                return Err(Error::Parse(weavon_core::shared::text_from(
                    "nested archive exceeds maximum nesting depth",
                )));
            }
            let inner_prefix = match full_path.rsplit_once('/') {
                Some((dir, _)) => dir.to_owned(),
                None => String::new(),
            };
            unpack_zip_entries(&data, &inner_prefix, depth + 1, limits, budget, out)?;
        } else {
            out.push((full_path, data));
        }
    }
    Ok(())
}

/// Converts text into a clean lowercase ASCII URL/anchor slug.
pub(crate) fn slugify(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_dash = true;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "section".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Percent-decodes a relative path or URL segment safely.
pub(crate) fn percent_decode_str(raw: &str) -> String {
    decode_percent_bytes(raw, MAX_DECODED_PATH_BYTES)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_else(|| raw.to_owned())
}

/// Resolves a relative link path against a virtual archive directory, clamping
/// safely inside the archive root (`None` if traversal escapes root).
pub(crate) fn resolve_virtual_path(base_dir: &str, rel: &str) -> Option<String> {
    if rel.starts_with('/') || rel.contains('\\') || rel.contains('\0') || rel.contains(':') {
        return None;
    }
    let mut parts: Vec<&str> = if base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

/// Emits a structured warning when a ZIP archive image URL escapes the archive root.
pub(crate) fn warn_escaping_archive_image(context: &mut Context, raw_url: &str) {
    context.emit_diagnostic(Diagnostic::warning(
        "unsafe-archive-image-path",
        weavon_ast::join_text!(
            "archive image URL '",
            raw_url,
            "' escapes archive root and was cleared to prevent host filesystem reads"
        ),
    ));
}

/// Seeds media deduplication tables from any entries already present in `context.media`.
pub(crate) fn init_media_dedup(context: &Context) -> (HashMap<String, Text>, HashSet<String>) {
    let mut hash_to_key = HashMap::new();
    let mut used_keys = HashSet::new();
    for (key, item) in context.media.iter() {
        used_keys.insert(key.to_string());
        hash_to_key
            .entry(sha256_hex(&item.contents))
            .or_insert_with(|| key.clone());
    }
    (hash_to_key, used_keys)
}

/// Builds a canonical Weavon callout `Div` that also carries `callout-<kind>`.
#[cfg(feature = "format-markdown")]
pub(crate) fn make_callout_block(
    kind: CalloutKind,
    title: Option<Text>,
    collapse: CalloutCollapse,
    mut extra_classes: Vec<Text>,
    body: Vec<Block>,
) -> Block {
    let kind_class =
        weavon_core::shared::text_owned(weavon_ast::join_text!("callout-", kind.as_str()));
    if !extra_classes.contains(&kind_class) {
        extra_classes.insert(0, kind_class);
    }
    let mut callout = Callout::new(kind, body);
    callout.title = title;
    callout.collapse = collapse;
    callout.extra_classes = extra_classes;
    callout.into_block()
}

/// Stores a media resource in `context.media` under a clean, safe, content-deduplicated path.
pub(crate) fn store_dedup_media(
    context: &mut Context,
    clean_stem: &str,
    ext: Option<&str>,
    bytes: Vec<u8>,
    hash_to_key: &mut HashMap<String, Text>,
    used_keys: &mut HashSet<String>,
) -> Text {
    let digest = sha256_hex(&bytes);
    if let Some(existing) = hash_to_key.get(&digest) {
        return existing.clone();
    }
    let safe_ext = ext
        .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e.len() <= 16 && e.bytes().all(|b| b.is_ascii_alphanumeric()));
    let mime = image_size_and_mime(&bytes, safe_ext.as_deref())
        .1
        .or_else(|| safe_ext.as_deref().and_then(mime_from_extension))
        .unwrap_or("application/octet-stream");

    let slug = slugify(clean_stem);
    let make_path = |base: &str| match &safe_ext {
        Some(ext) => weavon_ast::join_text!("media/", base, ".", ext),
        None => weavon_ast::join_text!("media/", base),
    };
    let is_taken = |cand: &str, used: &HashSet<String>, ctx: &Context| {
        !is_safe_media_path(cand) || used.contains(cand) || ctx.media.get(cand).is_some()
    };
    let mut candidate = make_path(&slug);
    if is_taken(&candidate, used_keys, context) {
        let short_hash = digest.get(..12.min(digest.len())).unwrap_or(&digest);
        candidate = make_path(&weavon_ast::join_text!(slug, "-", short_hash));
        if is_taken(&candidate, used_keys, context) {
            let h16 = digest.get(..16.min(digest.len())).unwrap_or(&digest);
            candidate = make_path(h16);
            let mut suffix = 1usize;
            while is_taken(&candidate, used_keys, context) {
                candidate = make_path(&weavon_ast::join_text!(h16, "-", suffix));
                suffix += 1;
            }
        }
    }
    used_keys.insert(candidate.clone());
    let key = weavon_core::shared::text_owned(candidate);
    context.media.insert(
        key.clone(),
        MediaItem {
            mime_type: weavon_core::shared::text_from(mime),
            contents: bytes,
        },
    );
    hash_to_key.insert(digest, key.clone());
    key
}

/// Parses an HTML fragment with `weavon-html-reader` using native-friendly extensions.
#[cfg(feature = "format-html")]
pub(crate) fn read_html_fragment(
    html: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let mut opts = options.clone();
    opts.extensions = default_extensions("html");
    opts.extensions.enable(Extension::NativeDivs);
    opts.extensions.enable(Extension::NativeSpans);
    opts.extensions.enable(Extension::AutoIdentifiers);
    opts.extensions.enable(Extension::TaskLists);
    opts.native_features = true;
    let Some(Reader::Text(reader)) = weavon_html_reader::reader("html") else {
        return Err(Error::UnknownReader(weavon_core::shared::text_from("html")));
    };
    reader.read(&Sources::from_text(html), &opts, context)
}

/// Converts a plain string into inline `Str`/`Space` nodes for metadata values.
pub(crate) fn meta_inlines(text: &str) -> MetaValue {
    MetaValue::MetaInlines(words_to_inlines(text))
}

/// Sets or inserts a level-1 heading carrying `slug` at the start of `doc`.
#[cfg(feature = "format-html")]
pub(crate) fn ensure_page_anchor(doc: &mut Pandoc, title: &str, slug: &str) {
    if let Some(Block::Header(h)) = doc.blocks.first_mut() {
        h.1.id = weavon_core::shared::text_from(slug);
        return;
    }
    if !title.is_empty() {
        doc.blocks.insert_at(
            0,
            Block::header(
                1,
                Attr::new(slug, Vec::new(), Vec::new()),
                words_to_inlines(title),
            ),
        );
    }
}

/// O(1)-amortized allocator for unique slugs, appending `-1`, `-2`, ... on collisions.
#[cfg(feature = "format-html")]
#[derive(Default)]
pub(crate) struct SlugPool {
    used: HashSet<String>,
    next: HashMap<String, usize>,
}

#[cfg(feature = "format-html")]
impl SlugPool {
    pub(crate) fn allocate(&mut self, base: &str) -> String {
        if self.used.insert(base.to_owned()) {
            return base.to_owned();
        }
        let counter = self.next.entry(base.to_owned()).or_insert(1);
        loop {
            let n = *counter;
            *counter = n + 1;
            let candidate = weavon_ast::join_text!(base, "-", n);
            if self.used.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

/// Merges `part`'s metadata (first page wins) and blocks into `combined`.
#[cfg(feature = "format-html")]
pub(crate) fn merge_page_into(combined: &mut Pandoc, part: Pandoc, is_first: bool) {
    if is_first {
        combined.meta = part.meta;
    } else {
        for (k, v) in part.meta.0 {
            combined.meta.0.entry(k).or_insert(v);
        }
    }
    combined.blocks.extend(part.blocks);
}

/// Returns `true` for HTML/XHTML void element names (already lowercase).
#[cfg(feature = "format-html")]
pub(crate) fn is_html_void(lower: &str) -> bool {
    weavon_ast::is_name!(
        lower,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Escapes HTML text content.
pub(crate) fn escape_html_text(text: &str) -> String {
    escape_html(text, Quotes::None)
}

/// Escapes an HTML double-quoted attribute value.
pub(crate) fn escape_html_attr(text: &str) -> String {
    escape_html(text, Quotes::Double)
}
