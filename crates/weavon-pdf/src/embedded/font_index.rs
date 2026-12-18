//! Cross-platform system font index and on-disk cache for the embedded PDF engine.
//!
//! Discovers installed system fonts outside `--sandbox` and without
//! `WEAVON_NO_SYSTEM_FONTS` on macOS, Linux (fontconfig XML `<dir>` and
//! `<include>` declarations parsed in pure Rust plus the standard font folders),
//! and Windows (`%WINDIR%/Fonts` and `%LOCALAPPDATA%/Microsoft/Windows/Fonts`).
//!
//! All filesystem and environment reads route through [`Context::host`], keeping
//! `--sandbox`, `PureHost`, and WebAssembly builds intact. A compact binary cache
//! stores face metadata and `cmap` page bitmaps keyed by directory modification
//! times so subsequent runs skip scanning font folders.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use weavon_ast::SortCold as _;
use weavon_core::{Context, PathKind, PathTimes};
use weavon_font::{
    Collection, CoverageSummary, Face, FaceData, FaceStyle, FontLimits, ScriptId,
    grapheme_clusters, is_cluster_visible, normalize_nfc,
};

use super::font::{
    CjkLang, FontClass, FontFile, Role, classify_font_name, language_score, normalize_font_key,
};

mod cache_format;
mod fallback;
mod scan;
mod script_families;

pub(super) use fallback::discover_for_uncovered_clusters;
use scan::{scan_dirs, script_preference};

/// Binary cache header magic and format version.
const CACHE_MAGIC: &[u8; 8] = b"WVNFI001";

/// Largest font file read during system indexing (128 MiB). Skips huge
/// bitmap-only color emoji collections while accommodating large CJK `.ttc`
/// files such as `Songti.ttc` and `PingFang.ttc`.
const MAX_INDEX_FILE_BYTES: usize = 128 << 20;

/// Largest cached index file loaded from disk (16 MiB).
const MAX_CACHE_BYTES: usize = 16 << 20;

/// Largest fontconfig XML file parsed on Linux (256 KiB).
#[cfg(any(all(unix, not(target_os = "macos")), test))]
const MAX_FONTCONFIG_BYTES: usize = 256 << 10;

/// Maximum recursion depth for `<include>` inside fontconfig XML files.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
const MAX_FONTCONFIG_DEPTH: usize = 4;

/// Maximum fontconfig XML files read in one discovery pass.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
const MAX_FONTCONFIG_FILES: usize = 64;

/// Maximum directory entries inspected during a cold system font scan.
const MAX_SCAN_ENTRIES: usize = 16_384;

/// Maximum directory recursion depth on Linux/Unix font trees.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
const UNIX_FONT_DEPTH: usize = 4;

/// Typographic style class stored in the index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum IndexedClass {
    Sans = 0,
    Serif = 1,
    Mono = 2,
}

impl IndexedClass {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Serif,
            2 => Self::Mono,
            _ => Self::Sans,
        }
    }

    pub(super) fn matches_body(self, class: FontClass, want_mono: bool) -> bool {
        if want_mono {
            self == Self::Mono
        } else {
            match class {
                FontClass::Sans => self == Self::Sans,
                FontClass::Serif => self == Self::Serif,
            }
        }
    }
}

/// Directory path and last modification timestamp recorded in the cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DirStamp {
    pub(super) path: String,
    pub(super) mtime_sec: i64,
    pub(super) mtime_nsec: u32,
}

/// Indexed metadata for one vector font face in a system font file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct IndexedFace {
    /// Index into [`FontIndex::paths`].
    pub(super) path_id: u32,
    /// Face index inside a `.ttc`/`.otc` collection (`0` for single fonts).
    pub(super) face_index: u16,
    /// Preferred or legacy family name.
    pub(super) family: String,
    /// PostScript name.
    pub(super) postscript: String,
    /// Weight, italic flag, and width class.
    pub(super) style: FaceStyle,
    /// Classified style (sans, serif, or monospaced).
    pub(super) class: IndexedClass,
    /// `true` for CFF/OpenType outlines, `false` for TrueType `glyf`.
    pub(super) is_cff: bool,
    /// `true` for hidden interface faces (names starting with `.`).
    pub(super) is_hidden_ui: bool,
    /// `true` for generic pan-Unicode catch-all families.
    pub(super) is_pan_unicode: bool,
    /// Units per em from `head`.
    pub(super) units_per_em: u16,
    /// Measured x-height (`0` if unavailable).
    pub(super) x_height: i16,
    /// Cap height from `OS/2` or `'H'`.
    pub(super) cap_height: i16,
    /// Measured ideographic glyph height (`0` if unavailable).
    pub(super) ideo_height: i16,
    /// Compact script bitmask and BMP/SMP coverage page bitmaps.
    pub(super) coverage: CoverageSummary,
}

/// Cached index of embeddable vector system font faces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct FontIndex {
    /// Root directories configured for this scan.
    pub(super) roots: Vec<String>,
    /// All watched directories (roots plus scanned subdirectories) with mtimes.
    pub(super) watched: Vec<DirStamp>,
    /// Deduplicated font file paths referenced by `IndexedFace::path_id`.
    pub(super) paths: Vec<String>,
    /// Indexed vector faces.
    pub(super) faces: Vec<IndexedFace>,
}

/// A ranked fallback candidate returned by [`FontIndex::candidates_for_cluster`].
#[derive(Clone, Debug)]
pub(super) struct RankedCandidate {
    pub(super) path: String,
    pub(super) face_index: usize,
    pub(super) family: String,
    pub(super) class: IndexedClass,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct CandidateRank<'a> {
    effective_tier: u8,
    hidden_rank: u8,
    class_mismatch: u8,
    pref: u16,
    italic_mismatch: u8,
    weight_dist: u16,
    width_dist: u16,
    path: &'a str,
    face_index: u16,
}

/// Process-wide in-memory cache so repeated conversions avoid disk I/O.
struct ProcessCache {
    cache_path: Option<String>,
    index: Arc<FontIndex>,
}

static PROCESS_CACHE: Mutex<Option<ProcessCache>> = Mutex::new(None);

/// Returns `true` when system font discovery is disabled by `--sandbox` or
/// `WEAVON_NO_SYSTEM_FONTS`.
pub(super) fn system_fonts_disabled(context: &mut Context) -> bool {
    context.host().is_sandboxed()
        || context
            .host()
            .environment_variable("WEAVON_NO_SYSTEM_FONTS")
            .is_some_and(|value| !value.is_empty() && value != "0")
}

/// Loads the system font index from the in-process or on-disk cache, or scans
/// system font folders on a cache miss. Returns `(index, cache_hit)`.
///
/// Returns an empty index without touching the filesystem when `--sandbox` or
/// `WEAVON_NO_SYSTEM_FONTS` is active.
pub(super) fn load_or_build(context: &mut Context) -> (Arc<FontIndex>, bool) {
    if system_fonts_disabled(context) {
        return (Arc::new(FontIndex::default()), false);
    }
    let roots = platform_font_dirs(context);
    let cache = cache_file_path(context);
    load_or_build_in(context, &roots, cache.as_deref())
}

/// Testable core of [`load_or_build`] accepting explicit `(dir, depth)` roots and
/// an optional cache file path.
pub(super) fn load_or_build_in(
    context: &mut Context,
    roots: &[(String, usize)],
    cache_path: Option<&str>,
) -> (Arc<FontIndex>, bool) {
    if system_fonts_disabled(context) {
        return (Arc::new(FontIndex::default()), false);
    }
    let root_paths: Vec<String> = roots.iter().map(|(d, _)| d.clone()).collect();

    // 1. Check in-process cache.
    if let Ok(guard) = PROCESS_CACHE.lock()
        && let Some(cached) = guard.as_ref()
        && cached.cache_path.as_deref() == cache_path
        && cached.index.roots == root_paths
        && stamps_fresh(context, &cached.index.watched)
    {
        return (Arc::clone(&cached.index), true);
    }

    // 2. Check on-disk cache.
    if let Some(path) = cache_path
        && let Ok(bytes) = context.host().read_font(path, MAX_CACHE_BYTES)
        && let Some(index) = FontIndex::deserialize(&bytes)
        && index.roots == root_paths
        && stamps_fresh(context, &index.watched)
    {
        let arc = Arc::new(index);
        store_process_cache(cache_path, &arc);
        return (arc, true);
    }

    // 3. Cold scan of font folders.
    let index = scan_dirs(context, roots);
    if let Some(path) = cache_path {
        let encoded = index.serialize();
        write_cache(context, path, &encoded);
    }
    let arc = Arc::new(index);
    store_process_cache(cache_path, &arc);
    (arc, false)
}

fn store_process_cache(cache_path: Option<&str>, index: &Arc<FontIndex>) {
    if let Ok(mut guard) = PROCESS_CACHE.lock() {
        *guard = Some(ProcessCache {
            cache_path: cache_path.map(str::to_owned),
            index: Arc::clone(index),
        });
    }
}

fn dir_stamp(context: &mut Context, dir: &str) -> Option<DirStamp> {
    let times: PathTimes = context.host().path_times(dir).ok()?;
    Some(DirStamp {
        path: dir.to_owned(),
        mtime_sec: times.modified.unix_seconds,
        mtime_nsec: times.modified.nanoseconds,
    })
}

fn stamps_fresh(context: &mut Context, watched: &[DirStamp]) -> bool {
    if watched.is_empty() {
        return false;
    }
    watched.iter().all(|stamp| {
        context
            .host()
            .path_times(&stamp.path)
            .ok()
            .is_some_and(|t| {
                t.modified.unix_seconds == stamp.mtime_sec
                    && t.modified.nanoseconds == stamp.mtime_nsec
            })
    })
}

fn write_cache(context: &mut Context, path: &str, bytes: &[u8]) {
    if let Some((parent, _)) = path.rsplit_once('/')
        && !parent.is_empty()
    {
        let _ = context.host().create_directory(parent, true);
    }
    let tmp = weavon_ast::join_text!(path, ".tmp");
    if context.host().write_file(&tmp, bytes).is_ok() {
        if context.host().rename(&tmp, path).is_err() {
            let _ = context.host().remove_file(&tmp);
            let _ = context.host().write_file(path, bytes);
        }
    } else {
        let _ = context.host().write_file(path, bytes);
    }
}

/// Resolves the cache file path through `Context::host().environment_variable`.
fn cache_file_path(context: &mut Context) -> Option<String> {
    if let Some(custom) = context.host().environment_variable("WEAVON_FONT_CACHE") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.replace('\\', "/"));
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = context.host().environment_variable("HOME")
        && !home.is_empty()
    {
        return Some(weavon_ast::join_text!(
            home.trim_end_matches('/'),
            "/Library/Caches/weavon/font-index-v1.bin"
        ));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = context.host().environment_variable("XDG_CACHE_HOME")
            && !xdg.is_empty()
        {
            return Some(weavon_ast::join_text!(
                xdg.trim_end_matches('/'),
                "/weavon/font-index-v1.bin"
            ));
        }
        if let Some(home) = context.host().environment_variable("HOME")
            && !home.is_empty()
        {
            return Some(weavon_ast::join_text!(
                home.trim_end_matches('/'),
                "/.cache/weavon/font-index-v1.bin"
            ));
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(local) = context.host().environment_variable("LOCALAPPDATA")
        && !local.is_empty()
    {
        return Some(weavon_ast::join_text!(
            local.replace('\\', "/").trim_end_matches('/'),
            "/weavon/cache/font-index-v1.bin"
        ));
    }
    context
        .state
        .user_data_dir
        .as_deref()
        .filter(|d| !d.is_empty())
        .map(|d| weavon_ast::join_text!(d.trim_end_matches('/'), "/font-index-v1.bin"))
}

/// Returns platform system font directories with search depths.
pub(super) fn platform_font_dirs(context: &mut Context) -> Vec<(String, usize)> {
    let var = |ctx: &mut Context, name: &str| {
        ctx.host()
            .environment_variable(name)
            .filter(|v| !v.is_empty())
            .map(|v| v.replace('\\', "/"))
    };
    #[cfg(target_os = "macos")]
    {
        let mut dirs = vec![
            ("/System/Library/Fonts".to_owned(), 1),
            ("/System/Library/Fonts/Supplemental".to_owned(), 1),
            ("/Library/Fonts".to_owned(), 1),
        ];
        if let Some(home) = var(context, "HOME") {
            dirs.push((
                weavon_ast::join_text!(home.trim_end_matches('/'), "/Library/Fonts"),
                2,
            ));
        }
        dirs
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut dirs = collect_fontconfig_dirs(context);
        let mut defaults = vec![
            "/usr/share/fonts".to_owned(),
            "/usr/local/share/fonts".to_owned(),
        ];
        if let Some(xdg) = var(context, "XDG_DATA_HOME") {
            defaults.push(weavon_ast::join_text!(xdg.trim_end_matches('/'), "/fonts"));
        }
        if let Some(home) = var(context, "HOME") {
            let base = home.trim_end_matches('/');
            defaults.push(weavon_ast::join_text!(base, "/.local/share/fonts"));
            defaults.push(weavon_ast::join_text!(base, "/.fonts"));
        }
        for d in defaults {
            if !dirs.iter().any(|(existing, _)| existing == &d) {
                dirs.push((d, UNIX_FONT_DEPTH));
            }
        }
        dirs
    }
    #[cfg(target_os = "windows")]
    {
        let win = var(context, "WINDIR").unwrap_or_else(|| "C:/Windows".to_owned());
        let mut dirs = vec![(format!("{}/Fonts", win.trim_end_matches('/')), 1)];
        if let Some(local) = var(context, "LOCALAPPDATA") {
            dirs.push((
                weavon_ast::join_text!(local.trim_end_matches('/'), "/Microsoft/Windows/Fonts"),
                1,
            ));
        } else if let Some(profile) = var(context, "USERPROFILE") {
            dirs.push((
                weavon_ast::join_text!(
                    profile.trim_end_matches('/'),
                    "/AppData/Local/Microsoft/Windows/Fonts"
                ),
                1,
            ));
        }
        dirs
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = (context, var);
        Vec::new()
    }
}

/// Parses Linux fontconfig configuration files in pure Rust to extract `<dir>`
/// font folders without linking `libfontconfig`.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub(super) fn collect_fontconfig_dirs(context: &mut Context) -> Vec<(String, usize)> {
    let mut seeds = Vec::new();
    if let Some(file) = context.host().environment_variable("FONTCONFIG_FILE")
        && !file.is_empty()
    {
        seeds.push(file.to_string());
    }
    seeds.push("/etc/fonts/fonts.conf".to_owned());
    seeds.push("/etc/fonts/local.conf".to_owned());
    if let Some(xdg) = context.host().environment_variable("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        seeds.push(weavon_ast::join_text!(
            xdg.trim_end_matches('/'),
            "/fontconfig/fonts.conf"
        ));
    } else if let Some(home) = context.host().environment_variable("HOME")
        && !home.is_empty()
    {
        let base = home.trim_end_matches('/');
        seeds.push(weavon_ast::join_text!(
            base,
            "/.config/fontconfig/fonts.conf"
        ));
        seeds.push(weavon_ast::join_text!(base, "/.fonts.conf"));
    }

    let mut out = Vec::new();
    let mut visited_files = HashSet::new();
    for seed in seeds {
        parse_fontconfig_file(context, &seed, 0, &mut visited_files, &mut out);
    }
    out
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn parse_fontconfig_file(
    context: &mut Context,
    path: &str,
    depth: usize,
    visited: &mut HashSet<String>,
    out: &mut Vec<(String, usize)>,
) {
    if depth >= MAX_FONTCONFIG_DEPTH || visited.len() >= MAX_FONTCONFIG_FILES {
        return;
    }
    if !visited.insert(path.to_owned()) {
        return;
    }
    let Ok(bytes) = context.host().read_font(path, MAX_FONTCONFIG_BYTES) else {
        return;
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return;
    };
    let parent_dir = path.rsplit_once('/').map_or("/", |(p, _)| p);
    let cleaned = strip_xml_comments(text);
    let mut includes = Vec::new();
    for (tag, prefix, value) in extract_fontconfig_tags(&cleaned) {
        let resolved = resolve_fc_path(context, prefix.as_deref(), &value, parent_dir);
        if resolved.is_empty() {
            continue;
        }
        if tag == "dir" {
            if !out.iter().any(|(d, _)| d == &resolved) {
                out.push((resolved, UNIX_FONT_DEPTH));
            }
        } else if tag == "include" {
            includes.push(resolved);
        }
    }
    for inc in includes {
        if context.host().path_kind(&inc, true).ok() == Some(PathKind::Directory) {
            if let Ok(mut names) = context.host().list_directory(&inc) {
                names.sort_cold_by(|a, b| a.as_str().cmp(b.as_str()));
                for name in names {
                    if name.ends_with(".conf") {
                        let child = weavon_ast::join_text!(inc.trim_end_matches('/'), "/", name);
                        parse_fontconfig_file(context, &child, depth + 1, visited, out);
                    }
                }
            }
        } else {
            parse_fontconfig_file(context, &inc, depth + 1, visited, out);
        }
    }
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn strip_xml_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start + 4..].find("-->") {
            Some(end) => rest = &rest[start + 4 + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Extracts `(tag_name, optional_prefix_attr, inner_text)` for `<dir>` and
/// `<include>` elements in fontconfig XML.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn extract_fontconfig_tags(xml: &str) -> Vec<(&'static str, Option<String>, String)> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    let bytes = xml.as_bytes();
    while pos < bytes.len() {
        let Some(rel) = xml[pos..].find('<') else {
            break;
        };
        let open = pos + rel;
        let tail = &xml[open + 1..];
        let tag = if tail.starts_with("dir")
            && tail
                .as_bytes()
                .get(3)
                .is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\n' | b'\r'))
        {
            "dir"
        } else if tail.starts_with("include")
            && tail
                .as_bytes()
                .get(7)
                .is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\n' | b'\r'))
        {
            "include"
        } else {
            pos = open + 1;
            continue;
        };
        let Some(gt_rel) = tail.find('>') else {
            break;
        };
        let header = &tail[tag.len()..gt_rel];
        let content_start = open + 1 + gt_rel + 1;
        let close_pat = if tag == "dir" { "</dir>" } else { "</include>" };
        let Some(close_rel) = xml[content_start..].find(close_pat) else {
            pos = content_start;
            continue;
        };
        let inner = xml[content_start..content_start + close_rel].trim();
        if !inner.is_empty() {
            let prefix = extract_attr(header, "prefix");
            out.push((tag, prefix, inner.to_owned()));
        }
        pos = content_start + close_rel + close_pat.len();
    }
    out
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn extract_attr(header: &str, name: &str) -> Option<String> {
    let idx = header.find(name)?;
    let after = header[idx + name.len()..].trim_start();
    let after = after.strip_prefix('=')?.trim_start();
    let quote = after.bytes().next()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let rest = &after[1..];
    let end = rest.find(char::from(quote))?;
    Some(rest[..end].to_owned())
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn resolve_fc_path(
    context: &mut Context,
    prefix: Option<&str>,
    raw: &str,
    parent_dir: &str,
) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return match context.host().environment_variable("HOME") {
            Some(home) if !home.is_empty() => format!("{}/{rest}", home.trim_end_matches('/')),
            _ => String::new(),
        };
    }
    match prefix {
        Some("xdg") => {
            if let Some(xdg) = context.host().environment_variable("XDG_DATA_HOME")
                && !xdg.is_empty()
            {
                return weavon_ast::join_text!(
                    xdg.trim_end_matches('/'),
                    "/",
                    trimmed.trim_start_matches('/')
                );
            }
            if let Some(home) = context.host().environment_variable("HOME")
                && !home.is_empty()
            {
                return weavon_ast::join_text!(
                    home.trim_end_matches('/'),
                    "/.local/share/",
                    trimmed.trim_start_matches('/')
                );
            }
            String::new()
        }
        Some("relative") => {
            if trimmed.starts_with('/') {
                trimmed.to_owned()
            } else {
                weavon_ast::join_text!(parent_dir.trim_end_matches('/'), "/", trimmed)
            }
        }
        _ => {
            if trimmed.starts_with('/') {
                trimmed.to_owned()
            } else {
                weavon_ast::join_text!(parent_dir.trim_end_matches('/'), "/", trimmed)
            }
        }
    }
}

impl FontIndex {
    /// Returns ranked fallback candidates whose `cmap` page bitmap may cover
    /// every visible code point in `cluster`, ordered by the 5-tier fallback
    /// rule, style class match, and weight/italic match.
    #[expect(
        clippy::too_many_arguments,
        reason = "candidate lookup needs cluster, script, document language, style class, weight, italic, mono, and preferred family"
    )]
    pub(super) fn candidates_for_cluster(
        &self,
        cluster: &str,
        script: ScriptId,
        doc_lang: Option<CjkLang>,
        body_class: FontClass,
        want_weight: u16,
        want_italic: bool,
        want_mono: bool,
        prefer_family_key: Option<&str>,
        limit: usize,
    ) -> Vec<RankedCandidate> {
        let mut scored: Vec<(CandidateRank<'_>, usize)> = Vec::new();

        for (idx, face) in self.faces.iter().enumerate() {
            if !face.coverage.may_cover_cluster(cluster) {
                continue;
            }
            let Some(path) = self.paths.get(face.path_id as usize) else {
                continue;
            };
            let lower_fam = face.family.to_ascii_lowercase();
            let lower_ps = face.postscript.to_ascii_lowercase();
            let fam_key: String = lower_fam
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            let same_family =
                prefer_family_key.is_some_and(|pref| !pref.is_empty() && fam_key == pref);
            let matches_doc_lang = matches!(
                script,
                ScriptId::Han | ScriptId::Kana | ScriptId::Hangul | ScriptId::FullwidthPunct
            ) && doc_lang.is_some_and(|lang| {
                language_score(&face.postscript, lang)
                    .or_else(|| language_score(&face.family, lang))
                    .is_some()
            });
            let tier_rank = if same_family {
                0u8
            } else if matches_doc_lang && !face.is_pan_unicode {
                1u8
            } else if face.coverage.has_script(script) && !face.is_pan_unicode {
                2u8
            } else if !face.is_pan_unicode {
                3u8
            } else {
                4u8
            };

            let hidden_rank = u8::from(face.is_hidden_ui);
            let class_mismatch = u8::from(!face.class.matches_body(body_class, want_mono));
            let pref = script_preference(script, doc_lang, body_class, &lower_fam, &lower_ps);
            let italic_mismatch = u8::from(face.style.italic != want_italic);
            let weight_dist = face.style.weight.abs_diff(want_weight);
            let width_dist = face.style.width.abs_diff(5);

            // For curated non-CJK scripts, style class match comes ahead of
            // family preference; ornamental fonts (pref >= 900) are always
            // demoted behind clean text fonts of either class.
            let ornamental = u8::from(pref >= 900);
            let effective_tier = tier_rank.saturating_add(ornamental * 2);

            scored.push((
                CandidateRank {
                    effective_tier,
                    hidden_rank,
                    class_mismatch,
                    pref,
                    italic_mismatch,
                    weight_dist,
                    width_dist,
                    path: path.as_str(),
                    face_index: face.face_index,
                },
                idx,
            ));
        }

        scored.sort_cold_by(|a, b| a.0.cmp(&b.0));
        scored
            .into_iter()
            .take(limit)
            .filter_map(|(_, idx)| {
                let face = self.faces.get(idx)?;
                let path = self.paths.get(face.path_id as usize)?.clone();
                Some(RankedCandidate {
                    path,
                    face_index: usize::from(face.face_index),
                    family: face.family.clone(),
                    class: face.class,
                })
            })
            .collect()
    }

    /// Finds a bold companion face (`weight >= 600`, upright) in the same family
    /// as `family`.
    pub(super) fn bold_companion_for(
        &self,
        family: &str,
        want_weight: u16,
    ) -> Option<(String, usize)> {
        let target_key: String = family
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if target_key.is_empty() {
            return None;
        }
        self.faces
            .iter()
            .filter_map(|face| {
                if face.style.italic || !face.style.is_bold() {
                    return None;
                }
                let key: String = face
                    .family
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                if key != target_key {
                    return None;
                }
                let path = self.paths.get(face.path_id as usize)?;
                Some((
                    (
                        u8::from(face.is_hidden_ui),
                        face.style.weight.abs_diff(want_weight),
                        face.style.width.abs_diff(5),
                        path.as_str(),
                        face.face_index,
                    ),
                    (path.clone(), usize::from(face.face_index)),
                ))
            })
            .min_by(|a, b| a.0.cmp(&b.0))
            .map(|(_, hit)| hit)
    }

    /// Returns the faces of the family that `name` names. Each style
    /// (regular, bold, italic and bold italic) gets the face that matches it
    /// best. The regular face comes first, and each face comes once. A name
    /// that matches only the PostScript name of a face selects that face
    /// alone. Names match after normalization.
    pub(super) fn family_files(&self, name: &str) -> Vec<FontFile> {
        let target = normalize_font_key(name);
        if target.is_empty() {
            return Vec::new();
        }
        let matches = |key: fn(&IndexedFace) -> &str| -> Vec<&IndexedFace> {
            self.faces
                .iter()
                .filter(|face| normalize_font_key(key(face)) == target)
                .collect()
        };
        let mut faces = matches(|face| &face.family);
        let pinned = faces.is_empty();
        if pinned {
            faces = matches(|face| &face.postscript);
        }
        let wanted = [
            FaceStyle::REGULAR,
            FaceStyle::BOLD,
            FaceStyle::ITALIC,
            FaceStyle::BOLD_ITALIC,
        ];
        let styles = if pinned { &wanted[..1] } else { &wanted[..] };
        let mut out: Vec<FontFile> = Vec::new();
        for want in styles {
            let best = faces
                .iter()
                .filter_map(|face| {
                    let path = self.paths.get(face.path_id as usize)?;
                    Some((style_distance(face.style, *want), path, face.face_index))
                })
                .min();
            let Some((_, path, face_index)) = best else {
                continue;
            };
            let file = FontFile {
                path: path.clone(),
                index: Some(usize::from(face_index)),
                lang: None,
            };
            if !out.contains(&file) {
                out.push(file);
            }
        }
        out
    }
}

/// Orders the faces of a family for a wanted style. The slope comes first,
/// then the width, then the weight.
fn style_distance(style: FaceStyle, want: FaceStyle) -> (bool, u16, u16) {
    (
        style.italic != want.italic,
        style.width.abs_diff(want.width),
        style.weight.abs_diff(want.weight),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_core::PureHost;
    use weavon_data::fonts::{arimo_bold, arimo_regular, cousine_regular};

    #[test]
    fn parses_linux_fontconfig_dirs_and_includes_without_libfontconfig() {
        let mut host = PureHost::default();
        host.environment.insert("HOME".into(), "/home/alice".into());
        host.environment
            .insert("XDG_DATA_HOME".into(), "/home/alice/.data".into());
        host.files.insert(
            "/etc/fonts/fonts.conf".into(),
            br#"<?xml version="1.0"?>
<fontconfig>
  <!-- <dir>/ignored/comment</dir> -->
  <dir>/usr/share/fonts</dir>
  <dir prefix="xdg">fonts</dir>
  <dir>~/.fonts</dir>
  <include ignore_missing="yes">conf.d</include>
</fontconfig>"#
                .to_vec(),
        );
        host.files.insert(
            "/etc/fonts/conf.d/10-custom.conf".into(),
            b"<fontconfig><dir>/opt/custom-fonts</dir></fontconfig>".to_vec(),
        );
        let mut ctx = Context::new(Box::new(host));
        let dirs = collect_fontconfig_dirs(&mut ctx);
        let paths: Vec<&str> = dirs.iter().map(|(p, _)| p.as_str()).collect();
        assert!(paths.contains(&"/usr/share/fonts"), "{paths:?}");
        assert!(paths.contains(&"/home/alice/.data/fonts"), "{paths:?}");
        assert!(paths.contains(&"/home/alice/.fonts"), "{paths:?}");
        assert!(paths.contains(&"/opt/custom-fonts"), "{paths:?}");
        assert!(!paths.contains(&"/ignored/comment"), "{paths:?}");
    }

    struct FontReadsOnly(PureHost);

    impl weavon_core::Host for FontReadsOnly {
        fn read_file_limited(&mut self, _: &str, _: usize) -> std::io::Result<Vec<u8>> {
            Err(std::io::ErrorKind::PermissionDenied.into())
        }

        fn read_font(&mut self, path: &str, max_bytes: usize) -> std::io::Result<Vec<u8>> {
            self.0.read_file_limited(path, max_bytes)
        }

        fn path_kind(&mut self, path: &str, follow_links: bool) -> std::io::Result<PathKind> {
            self.0.path_kind(path, follow_links)
        }

        fn list_directory(&mut self, path: &str) -> std::io::Result<Vec<weavon_core::Text>> {
            self.0.list_directory(path)
        }

        fn path_times(&mut self, _: &str) -> std::io::Result<PathTimes> {
            let time = weavon_core::Timestamp::default();
            Ok(PathTimes {
                modified: time,
                accessed: time,
            })
        }
    }

    #[test]
    fn the_index_reads_its_config_and_cache_files_as_font_files() {
        let mut host = PureHost::default();
        host.files.insert(
            "/etc/fonts/fonts.conf".into(),
            b"<fontconfig><include>conf.d</include></fontconfig>".to_vec(),
        );
        host.files.insert(
            "/etc/fonts/conf.d/10-opt.conf".into(),
            b"<fontconfig><dir>/opt/fonts</dir></fontconfig>".to_vec(),
        );
        let mut ctx = Context::new(Box::new(FontReadsOnly(host)));
        let dirs = collect_fontconfig_dirs(&mut ctx);
        assert_eq!(
            dirs.first().map(|(dir, _)| dir.as_str()),
            Some("/opt/fonts")
        );

        let index = FontIndex {
            roots: vec!["/fonts".to_owned()],
            watched: vec![DirStamp {
                path: "/fonts".to_owned(),
                mtime_sec: 0,
                mtime_nsec: 0,
            }],
            ..FontIndex::default()
        };
        let mut host = PureHost::default();
        host.files
            .insert("/font-reads/index.bin".into(), index.serialize());
        let mut ctx = Context::new(Box::new(FontReadsOnly(host)));
        let roots = [("/fonts".to_owned(), 1)];
        let (_, hit) = load_or_build_in(&mut ctx, &roots, Some("/font-reads/index.bin"));
        assert!(hit);
    }

    #[test]
    fn binary_cache_round_trips_and_honours_sandbox_and_env() {
        let mut host = PureHost::default();
        host.files
            .insert("/fonts/arimo-reg.ttf".into(), arimo_regular().to_vec());
        host.files
            .insert("/fonts/arimo-bold.ttf".into(), arimo_bold().to_vec());
        host.files
            .insert("/fonts/cousine.ttf".into(), cousine_regular().to_vec());
        let mut ctx = Context::new(Box::new(host));
        let roots = vec![("/fonts".to_owned(), 1)];
        let (index, hit) = load_or_build_in(&mut ctx, &roots, Some("/cache/idx.bin"));
        assert!(!hit);
        assert_eq!(index.faces.len(), 3);

        let bytes = index.serialize();
        let decoded = FontIndex::deserialize(&bytes).expect("round-trip cache");
        assert_eq!(*index, decoded);

        // Bold companion lookup matches Arimo Bold for Arimo Regular.
        let bold = index.bold_companion_for("Arimo", 700);
        assert_eq!(bold, Some(("/fonts/arimo-bold.ttf".to_owned(), 0)));

        // Sandboxed host reads no fonts.
        let mut sb_host = PureHost {
            sandboxed: true,
            ..PureHost::default()
        };
        sb_host
            .files
            .insert("/fonts/arimo-reg.ttf".into(), arimo_regular().to_vec());
        let mut sb_ctx = Context::new(Box::new(sb_host));
        let (sb_index, _) = load_or_build_in(&mut sb_ctx, &roots, Some("/cache/idx.bin"));
        assert!(sb_index.faces.is_empty());

        // WEAVON_NO_SYSTEM_FONTS reads no fonts.
        let mut env_host = PureHost::default();
        env_host
            .environment
            .insert("WEAVON_NO_SYSTEM_FONTS".into(), "1".into());
        env_host
            .files
            .insert("/fonts/arimo-reg.ttf".into(), arimo_regular().to_vec());
        let mut env_ctx = Context::new(Box::new(env_host));
        let (env_index, _) = load_or_build_in(&mut env_ctx, &roots, Some("/cache/idx.bin"));
        assert!(env_index.faces.is_empty());
    }

    #[test]
    fn a_family_name_finds_the_regular_face_of_an_indexed_font() {
        static SERIF: &[u8] =
            include_bytes!("../../../../conformance/fixtures/fonts/weavon-test-serif.otf");
        let mut host = PureHost::default();
        host.files
            .insert("/fonts/renamed.otf".into(), SERIF.to_vec());
        let mut ctx = Context::new(Box::new(host));
        let roots = vec![("/fonts".to_owned(), 1)];
        let (index, _) = load_or_build_in(&mut ctx, &roots, None);
        let expected = FontFile {
            path: "/fonts/renamed.otf".into(),
            index: Some(0),
            lang: None,
        };
        assert_eq!(
            index.family_files("WeavonTestSerif Regular"),
            std::slice::from_ref(&expected)
        );
        assert_eq!(index.family_files("weavontestserif-regular"), [expected]);
        assert_eq!(index.family_files("No Such Family"), []);
    }

    #[test]
    fn a_family_name_finds_each_style_and_a_postscript_name_one_face() {
        let mut host = PureHost::default();
        host.files
            .insert("/fonts/b.ttf".into(), arimo_bold().to_vec());
        host.files
            .insert("/fonts/r.ttf".into(), arimo_regular().to_vec());
        let mut ctx = Context::new(Box::new(host));
        let (index, _) = load_or_build_in(&mut ctx, &[("/fonts".to_owned(), 1)], None);
        let file = |path: &str| FontFile {
            path: path.into(),
            index: Some(0),
            lang: None,
        };
        assert_eq!(
            index.family_files("Arimo"),
            [file("/fonts/r.ttf"), file("/fonts/b.ttf")]
        );
        assert_eq!(index.family_files("Arimo-Bold"), [file("/fonts/b.ttf")]);
    }
}
