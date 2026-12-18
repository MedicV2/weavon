//! Discovery of installed system fonts for the embedded PDF engine.
//!
//! The engine uses a system font only in native mode, only outside
//! `--sandbox`, and only for the CJK language of the document whose font
//! pack is absent. Every read goes through [`Context::host`], so the engine
//! has no direct file access. The search is bounded in folders, depth and
//! entries, and the candidates are sorted, so one machine always picks the
//! same font.

use weavon_ast::SortCold as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::{Context, PathKind};
use weavon_font::normalize_nfc;

use super::font::{CjkLang, FontClass, FontFile};

/// The deepest folder below a font folder that the search enters. Linux
/// keeps fonts in vendor folders such as `truetype/noto`.
#[cfg(all(unix, not(target_os = "macos")))]
const MAX_DEPTH: usize = 3;

/// The largest number of directory entries that one search reads.
const MAX_ENTRIES: usize = 8192;

/// The number of candidate files that the search returns. Several slots let
/// the next family stand in when a file does not load, and keep
/// opposite-class fallbacks when a host has only one style.
const MAX_CANDIDATES: usize = 8;

/// A font file that the search found.
#[derive(Debug, PartialEq, Eq)]
struct Candidate {
    path: String,
    /// `0` when the file matches the requested [`FontClass`], `1` for an
    /// opposite-class fallback.
    class_tier: usize,
    /// The position of the matching family hint: a smaller value is better.
    hint: usize,
    /// The penalty for a non-regular style, such as `bold` or `light`.
    style: usize,
}

/// The entries that the search has left to read.
struct Budget {
    entries: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            entries: MAX_ENTRIES,
        }
    }
}

impl Budget {
    fn take(&mut self) -> bool {
        if self.entries == 0 {
            return false;
        }
        self.entries -= 1;
        true
    }
}

/// Returns up to [`MAX_CANDIDATES`] installed font files for `lang` matching
/// `class`, best first. Opposite-class fonts follow as a fallback when no
/// font of `class` is installed. Returns no file under `--sandbox`, where only
/// the files that the caller names and the font packs read.
pub(super) fn discover(context: &mut Context, lang: CjkLang, class: FontClass) -> Vec<FontFile> {
    if context.host().is_sandboxed() || disabled(context) {
        return Vec::new();
    }
    let dirs = font_dirs(context);
    discover_in(context, lang, class, dirs)
}

/// Returns up to [`MAX_CANDIDATES`] installed bold companion font files for
/// `lang` and `class`, preferring files from the same family as `regular_path`.
pub(super) fn discover_bold(
    context: &mut Context,
    lang: CjkLang,
    class: FontClass,
    regular_path: &str,
) -> Vec<FontFile> {
    if context.host().is_sandboxed() || disabled(context) {
        return Vec::new();
    }
    let dirs = font_dirs(context);
    discover_bold_in(context, lang, class, regular_path, dirs)
}

/// Returns `true` when `WEAVON_NO_SYSTEM_FONTS` asks for no discovery. A
/// conversion with installed fonts on different machines otherwise gives
/// different PDF files.
fn disabled(context: &mut Context) -> bool {
    context
        .host()
        .environment_variable("WEAVON_NO_SYSTEM_FONTS")
        .is_some_and(|value| !value.is_empty() && value != "0")
}

/// Returns the candidates for `lang` and `class` in `dirs`, best first.
fn discover_in(
    context: &mut Context,
    lang: CjkLang,
    class: FontClass,
    dirs: Vec<(String, usize)>,
) -> Vec<FontFile> {
    let mut found = Vec::new();
    let mut budget = Budget::default();
    for (dir, depth) in dirs {
        scan(context, &dir, depth, lang, class, &mut found, &mut budget);
    }
    ranked_files(found, lang)
}

/// Returns bold companion files for `lang` and `class` in `dirs`, preferring
/// the same family hint as `regular_path`.
fn discover_bold_in(
    context: &mut Context,
    lang: CjkLang,
    class: FontClass,
    regular_path: &str,
    dirs: Vec<(String, usize)>,
) -> Vec<FontFile> {
    let regular_name = regular_path.rsplit('/').next().unwrap_or(regular_path);
    let regular_lower = normalize_nfc(regular_name).to_lowercase();
    let regular_hint = file_hint_for_class(&regular_lower, lang, class);
    let mut found = Vec::new();
    let mut budget = Budget::default();
    for (dir, depth) in dirs {
        scan_bold(
            context,
            &dir,
            depth,
            lang,
            class,
            regular_path,
            regular_hint,
            &mut found,
            &mut budget,
        );
    }
    ranked_files(found, lang)
}

fn ranked_files(mut found: Vec<Candidate>, lang: CjkLang) -> Vec<FontFile> {
    found.sort_cold_by(|a, b| {
        (a.class_tier, a.hint, a.style, a.path.as_str()).cmp(&(
            b.class_tier,
            b.hint,
            b.style,
            b.path.as_str(),
        ))
    });
    found.dedup_by(|a, b| a.path == b.path);
    found.truncate(MAX_CANDIDATES);
    found
        .into_iter()
        .map(|candidate| FontFile {
            path: candidate.path,
            index: None,
            lang: Some(lang),
        })
        .collect()
}

/// Reads the font folders of `dir` and returns the matching files. A folder
/// that the host cannot read gives no file.
fn scan(
    context: &mut Context,
    dir: &str,
    depth: usize,
    lang: CjkLang,
    class: FontClass,
    out: &mut Vec<Candidate>,
    budget: &mut Budget,
) {
    if depth == 0 {
        return;
    }
    let Ok(mut names) = context.host().list_directory(dir) else {
        return;
    };
    // The host gives the entries in read_dir order. Sorting first keeps the
    // budget deterministic when a folder is close to `MAX_ENTRIES`.
    names.sort_cold_by(|a, b| a.as_str().cmp(b.as_str()));
    for name in names {
        if !budget.take() {
            return;
        }
        let name = name.as_str();
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        // APFS stores some Japanese font names in NFD. The hints are NFC, so
        // normalize the name before matching it.
        let lower = normalize_nfc(name).to_lowercase();
        if is_font_name(&lower) {
            if let Some(hint) = file_hint_for_class(&lower, lang, class) {
                out.push(Candidate {
                    path: join(dir, name),
                    class_tier: 0,
                    hint,
                    style: style_penalty(&lower),
                });
            } else if let Some(hint) = file_hint_for_class(&lower, lang, class.opposite()) {
                out.push(Candidate {
                    path: join(dir, name),
                    class_tier: 1,
                    hint,
                    style: style_penalty(&lower),
                });
            }
        } else if depth > 1 {
            let path = join(dir, name);
            if context.host().path_kind(&path, true).ok() == Some(PathKind::Directory) {
                scan(context, &path, depth - 1, lang, class, out, budget);
            }
        }
    }
}

/// Reads the font folders of `dir` and collects bold companion files of `class`.
#[expect(
    clippy::too_many_arguments,
    reason = "recursive directory scan carries language, class, regular family anchor, and budget"
)]
fn scan_bold(
    context: &mut Context,
    dir: &str,
    depth: usize,
    lang: CjkLang,
    class: FontClass,
    regular_path: &str,
    regular_hint: Option<usize>,
    out: &mut Vec<Candidate>,
    budget: &mut Budget,
) {
    if depth == 0 {
        return;
    }
    let Ok(mut names) = context.host().list_directory(dir) else {
        return;
    };
    names.sort_cold_by(|a, b| a.as_str().cmp(b.as_str()));
    for name in names {
        if !budget.take() {
            return;
        }
        let name = name.as_str();
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        let lower = normalize_nfc(name).to_lowercase();
        if is_font_name(&lower) {
            let path = join(dir, name);
            if path == regular_path {
                continue;
            }
            if let Some(hint) = file_hint_for_class(&lower, lang, class)
                && let Some(style) = bold_style_penalty(&lower)
            {
                let family_tier = usize::from(regular_hint != Some(hint));
                out.push(Candidate {
                    path,
                    class_tier: family_tier,
                    hint,
                    style,
                });
            }
        } else if depth > 1 {
            let path = join(dir, name);
            if context.host().path_kind(&path, true).ok() == Some(PathKind::Directory) {
                scan_bold(
                    context,
                    &path,
                    depth - 1,
                    lang,
                    class,
                    regular_path,
                    regular_hint,
                    out,
                    budget,
                );
            }
        }
    }
}

/// Returns the font folders of the system, with the depth to search in
/// each one.
fn font_dirs(context: &mut Context) -> Vec<(String, usize)> {
    let variable = |context: &mut Context, name: &str| {
        context
            .host()
            .environment_variable(name)
            .map(|value| value.replace('\\', "/"))
    };
    #[cfg(target_os = "windows")]
    {
        let windows = variable(context, "WINDIR").unwrap_or_else(|| "C:/Windows".to_owned());
        let mut dirs = vec![(format!("{}/Fonts", windows.trim_end_matches('/')), 1)];
        if let Some(local) = variable(context, "LOCALAPPDATA") {
            dirs.push((
                weavon_ast::join_text!(local.trim_end_matches('/'), "/Microsoft/Windows/Fonts"),
                1,
            ));
        }
        dirs
    }
    #[cfg(target_os = "macos")]
    {
        let mut dirs = vec![
            ("/System/Library/Fonts".to_owned(), 1),
            ("/System/Library/Fonts/Supplemental".to_owned(), 1),
            ("/Library/Fonts".to_owned(), 1),
        ];
        if let Some(home) = variable(context, "HOME") {
            dirs.push((
                weavon_ast::join_text!(home.trim_end_matches('/'), "/Library/Fonts"),
                1,
            ));
        }
        dirs
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut dirs = vec![
            ("/usr/share/fonts".to_owned(), MAX_DEPTH),
            ("/usr/local/share/fonts".to_owned(), MAX_DEPTH),
        ];
        if let Some(home) = variable(context, "HOME") {
            dirs.push((
                weavon_ast::join_text!(home.trim_end_matches('/'), "/.local/share/fonts"),
                MAX_DEPTH,
            ));
            dirs.push((
                weavon_ast::join_text!(home.trim_end_matches('/'), "/.fonts"),
                MAX_DEPTH,
            ));
        }
        dirs
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = (context, variable);
        Vec::new()
    }
}

/// Returns the position of the first file name hint that matches `lang` and
/// `class`, or `None`. The hints are in preference order. `name` is
/// NFC-normalized and lowercase.
fn file_hint_for_class(name: &str, lang: CjkLang, class: FontClass) -> Option<usize> {
    if lang == CjkLang::Japanese && name.contains("hiragino") && name.contains("gb") {
        return None;
    }
    if lang == CjkLang::Korean && class == FontClass::Sans && name.contains("myeongjo") {
        return None;
    }
    if lang == CjkLang::Japanese {
        if class == FontClass::Sans && (name.contains("明朝") || name.contains("mincho")) {
            return None;
        }
        if class == FontClass::Serif
            && (name.contains("角ゴ")
                || name.contains("丸ゴ")
                || name.contains("gothic")
                || name.contains("sans"))
        {
            return None;
        }
    }
    class_file_hints(lang, class)
        .iter()
        .position(|hint| name.contains(hint))
}

/// File name fragments that select a family of `class` for `lang`, in
/// preference order. Dedicated sans families pair with sans Latin body fonts
/// (such as Arimo), and dedicated serif families pair with serif Latin body
/// fonts (such as Times or Georgia).
fn class_file_hints(lang: CjkLang, class: FontClass) -> &'static [&'static str] {
    match (lang, class) {
        (CjkLang::ChineseSimplified, FontClass::Sans) => &[
            "msyh",
            "stheiti",
            "heiti",
            "simhei",
            "dengxian",
            "deng",
            "pingfang",
            "hiragino sans gb",
            "hiraginosansgb",
            "wqy-microhei",
            "wqy-zenhei",
            "wqy",
            "notosanssc",
            "notosanscjk",
            "sourcehansans",
            "arial unicode",
        ],
        (CjkLang::ChineseSimplified, FontClass::Serif) => &[
            "songti",
            "simsun",
            "nsimsun",
            "stsong",
            "fangsong",
            "notoserifsc",
            "notoserifcjk",
            "sourcehanserif",
            "uming",
            "kaiti",
            "ukai",
        ],
        (CjkLang::ChineseTraditional, FontClass::Sans) => &[
            "msjh",
            "stheiti",
            "heiti",
            "pingfang",
            "wqy-microhei",
            "wqy-zenhei",
            "wqy",
            "notosanstc",
            "notosanscjk",
            "sourcehansans",
            "hiragino sans gb",
            "hiraginosansgb",
            "arial unicode",
        ],
        (CjkLang::ChineseTraditional, FontClass::Serif) => &[
            "songti",
            "mingliu",
            "pmingliu",
            "stsong",
            "uming",
            "notoseriftc",
            "notoserifcjk",
            "sourcehanserif",
            "kaiti",
            "ukai",
        ],
        (CjkLang::Japanese, FontClass::Sans) => &[
            "meiryo",
            "yugoth",
            "yu gothic",
            "msgothic",
            "ms p gothic",
            "ヒラギノ角ゴシック",
            "hiragino sans",
            "hiragino kaku",
            "ipag",
            "osaka",
            "takao",
            "notosansjp",
            "notosanscjk",
            "sourcehansans",
            "ヒラギノ丸ゴ",
            "arial unicode",
        ],
        (CjkLang::Japanese, FontClass::Serif) => &[
            "yumin",
            "yu mincho",
            "msmincho",
            "ms p mincho",
            "ヒラギノ明朝",
            "hiragino mincho",
            "ipam",
            "notoserifjp",
            "notoserifcjk",
            "sourcehanserif",
        ],
        (CjkLang::Korean, FontClass::Sans) => &[
            "malgun",
            "applegothic",
            "applesdgothic",
            "gulim",
            "dotum",
            "nanumgothic",
            "nanum",
            "notosanskr",
            "notosanscjk",
            "sourcehansans",
            "arial unicode",
        ],
        (CjkLang::Korean, FontClass::Serif) => &[
            "applemyungjo",
            "myungjo",
            "myeongjo",
            "batang",
            "nanummyeongjo",
            "gungsuh",
            "notoserifkr",
            "notoserifcjk",
            "sourcehanserif",
        ],
    }
}

/// Returns the non-regular style penalty of `name` for regular-face discovery.
fn style_penalty(name: &str) -> usize {
    const STYLES: &[&str] = &[
        "bold",
        "italic",
        "oblique",
        "light",
        "thin",
        "black",
        "heavy",
        "semibold",
        "medium",
        "extended",
        "condensed",
        "-vf",
        "variable",
    ];
    let mut penalty = STYLES.iter().filter(|style| name.contains(*style)).count();
    // Prefer `STHeiti Medium.ttc` (weight 400) over `STHeiti Light.ttc` (weight 300).
    if name.contains("light") || name.contains("thin") {
        penalty += 1;
    }
    // Hiragino Kaku Gothic splits weights across `W0.ttc`..`W9.ttc`: W3/W4 are
    // body text weights, while W0..W2 are hairline/ultra-light and W6..W9 are bold.
    if let Some((stem, _)) = name.rsplit_once('.') {
        if stem.ends_with(" w0")
            || stem.ends_with("-w0")
            || stem.ends_with(" w1")
            || stem.ends_with("-w1")
            || stem.ends_with(" w2")
            || stem.ends_with("-w2")
        {
            penalty += 3;
        } else if stem.ends_with(" w5") || stem.ends_with("-w5") {
            penalty += 1;
        } else if stem.ends_with(" w6")
            || stem.ends_with("-w6")
            || stem.ends_with(" w7")
            || stem.ends_with("-w7")
            || stem.ends_with(" w8")
            || stem.ends_with("-w8")
            || stem.ends_with(" w9")
            || stem.ends_with("-w9")
        {
            penalty += 2;
        }
    }
    // Several Windows families mark the style with one trailing letter,
    // for example `YuGothR.ttc` (regular) and `YuGothM.ttc` (medium).
    const LETTER_STYLES: &[&str] = &[
        "deng", "simsun", "msyh", "msjh", "malgun", "yugoth", "gulim", "batang", "dotum",
    ];
    if let Some((stem, _)) = name.rsplit_once('.')
        && let Some(family) = LETTER_STYLES
            .iter()
            .find(|family| stem.starts_with(**family))
    {
        // Check the suffix after the family name, not the last letter of the
        // family itself: `gulim.ttc` and `dotum.ttc` end in `m` but are
        // regular.
        let suffix = stem.at(family.len()..);
        penalty += if suffix.ends_with("bd") {
            2
        } else {
            match suffix.chars().last() {
                Some('r') => 0,
                Some('m') => 1,
                Some('b') => 2,
                Some('l') => 3,
                _ => 0,
            }
        };
    }
    penalty
}

/// Returns a preference score when `name` names an upright bold companion file
/// (`0` for standard Bold / W6 / W7, higher for Semibold / Heavy / Black).
fn bold_style_penalty(name: &str) -> Option<usize> {
    if name.contains("italic")
        || name.contains("oblique")
        || name.contains("condensed")
        || name.contains("-vf")
        || name.contains("variable")
    {
        return None;
    }
    if name.contains("semibold") || name.contains("demibold") {
        return Some(1);
    }
    if name.contains("bold") {
        return Some(0);
    }
    if let Some((stem, _)) = name.rsplit_once('.') {
        if stem.ends_with(" w6")
            || stem.ends_with("-w6")
            || stem.ends_with(" w7")
            || stem.ends_with("-w7")
        {
            return Some(0);
        }
        if stem.ends_with(" w8")
            || stem.ends_with("-w8")
            || stem.ends_with(" w9")
            || stem.ends_with("-w9")
        {
            return Some(2);
        }
        const LETTER_STYLES: &[&str] = &[
            "deng", "simsun", "msyh", "msjh", "malgun", "yugoth", "gulim", "batang", "dotum",
        ];
        if let Some(family) = LETTER_STYLES
            .iter()
            .find(|family| stem.starts_with(**family))
        {
            let suffix = stem.at(family.len()..);
            if suffix.ends_with("bd") || suffix.ends_with('b') {
                return Some(0);
            }
        }
    }
    if name.contains("heavy") || name.contains("black") {
        return Some(2);
    }
    None
}

/// Returns `true` when `name` ends with a font extension.
fn is_font_name(name: &str) -> bool {
    [".ttf", ".otf", ".ttc", ".otc"]
        .iter()
        .any(|extension| name.ends_with(extension))
}

/// Joins a folder and an entry name with `/`, the separator of host paths.
fn join(dir: &str, name: &str) -> String {
    weavon_ast::join_text!(dir.trim_end_matches('/'), "/", name)
}

#[cfg(test)]
mod tests {
    use super::super::font::language_score;
    use super::*;
    use weavon_core::PureHost;

    fn context(files: &[(&str, &[u8])], sandboxed: bool) -> Context {
        let mut host = PureHost {
            sandboxed,
            ..PureHost::default()
        };
        for (path, bytes) in files {
            host.files.insert((*path).into(), bytes.to_vec());
        }
        Context::new(Box::new(host))
    }

    #[test]
    fn file_names_rank_the_regular_family_first() {
        assert_eq!(
            file_hint_for_class("msyh.ttc", CjkLang::ChineseSimplified, FontClass::Sans),
            Some(0)
        );
        assert!(
            file_hint_for_class(
                "notosanscjk-regular.ttc",
                CjkLang::ChineseSimplified,
                FontClass::Sans
            )
            .is_some()
        );
        assert!(
            file_hint_for_class("simhei.ttf", CjkLang::ChineseSimplified, FontClass::Sans)
                .is_some()
        );
        assert!(
            file_hint_for_class("simsun.ttc", CjkLang::ChineseSimplified, FontClass::Serif)
                .is_some()
        );
        assert_eq!(
            file_hint_for_class("meiryo.ttc", CjkLang::Japanese, FontClass::Sans),
            Some(0)
        );
        assert_eq!(
            file_hint_for_class("malgun.ttf", CjkLang::Korean, FontClass::Sans),
            Some(0)
        );
        assert_eq!(
            file_hint_for_class("readme.txt", CjkLang::ChineseSimplified, FontClass::Sans),
            None
        );
        assert_eq!(style_penalty("msyh.ttc"), 0);
        assert_eq!(style_penalty("yugothr.ttc"), 0);
        assert_eq!(style_penalty("yugothm.ttc"), 1);
        assert_eq!(style_penalty("msyhbd.ttc"), 2);
        assert_eq!(style_penalty("notosanscjk-bold.otf"), 1);
        assert!(style_penalty("stheiti medium.ttc") < style_penalty("stheiti light.ttc"));
        assert!(
            style_penalty("ヒラギノ角ゴシック w3.ttc") < style_penalty("ヒラギノ角ゴシック w0.ttc")
        );
        // The family name itself can end in a letter that looks like a style
        // suffix.
        assert_eq!(style_penalty("gulim.ttc"), 0);
        assert_eq!(style_penalty("dotum.ttc"), 0);
        assert_eq!(style_penalty("gulimb.ttc"), 2);
        assert_eq!(style_penalty("dotuml.ttc"), 3);
    }

    #[test]
    fn the_decomposed_japanese_name_matches_and_gb_is_not_japanese() {
        // APFS stores this name in NFD: ギ is キ plus U+3099, and ゴ is コ
        // plus U+3099.
        let nfd = "ヒラキ\u{3099}ノ角コ\u{3099}シック W3.ttc";
        let nfc = normalize_nfc(nfd).to_lowercase();
        let hint = file_hint_for_class(&nfc, CjkLang::Japanese, FontClass::Sans)
            .expect("the NFC Japanese sans hint");
        assert_eq!(
            class_file_hints(CjkLang::Japanese, FontClass::Sans)[hint],
            "ヒラギノ角ゴシック"
        );
        assert_eq!(
            file_hint_for_class(&nfc, CjkLang::Japanese, FontClass::Serif),
            None
        );
        let mincho = normalize_nfc("ヒラキ\u{3099}ノ明朝 ProN.ttc").to_lowercase();
        assert!(file_hint_for_class(&mincho, CjkLang::Japanese, FontClass::Serif).is_some());
        assert_eq!(
            file_hint_for_class(&mincho, CjkLang::Japanese, FontClass::Sans),
            None
        );
        assert_eq!(
            file_hint_for_class("hiragino sans gb.ttc", CjkLang::Japanese, FontClass::Sans),
            None
        );
        assert!(
            file_hint_for_class(
                "hiragino sans gb.ttc",
                CjkLang::ChineseSimplified,
                FontClass::Sans
            )
            .is_some()
        );
    }

    #[test]
    fn face_names_mark_the_language() {
        assert_eq!(
            language_score("Noto Sans CJK SC", CjkLang::ChineseSimplified),
            Some(0)
        );
        let simplified_tc = language_score("Noto Sans CJK TC", CjkLang::ChineseSimplified);
        assert!(simplified_tc > language_score("Noto Sans CJK SC", CjkLang::ChineseSimplified));
        assert_eq!(
            language_score("Noto Sans CJK TC", CjkLang::ChineseTraditional),
            Some(0)
        );
        assert!(
            language_score("Noto Sans CJK SC", CjkLang::ChineseTraditional)
                > language_score("Noto Sans CJK TC", CjkLang::ChineseTraditional)
        );
        assert_eq!(
            language_score("Songti SC", CjkLang::ChineseSimplified),
            Some(0)
        );
        assert!(
            language_score("Songti TC", CjkLang::ChineseSimplified)
                > language_score("Songti SC", CjkLang::ChineseSimplified)
        );
        assert_eq!(
            language_score("Songti TC", CjkLang::ChineseTraditional),
            Some(0)
        );
        assert_eq!(
            language_score("Microsoft JhengHei", CjkLang::ChineseTraditional),
            Some(7)
        );
        assert!(language_score("Noto Sans CJK SC", CjkLang::Japanese).is_none());
        assert!(language_score("Meiryo", CjkLang::Japanese).is_some());
        assert!(language_score("Yu Gothic", CjkLang::Japanese).is_some());
        assert!(language_score("Malgun Gothic", CjkLang::Korean).is_some());
        assert!(language_score("Microsoft YaHei", CjkLang::ChineseSimplified).is_some());
        assert!(language_score("SimHei", CjkLang::ChineseSimplified).is_some());
    }

    #[test]
    fn the_search_sorts_candidates_and_skips_other_scripts() {
        let mut context = context(
            &[
                ("/fonts/msyhbd.ttc", b"x"),
                ("/fonts/msyh.ttc", b"x"),
                ("/fonts/meiryo.ttc", b"x"),
                ("/fonts/readme.txt", b"x"),
            ],
            false,
        );
        let mut out = Vec::new();
        let mut budget = Budget::default();
        scan(
            &mut context,
            "/fonts",
            1,
            CjkLang::ChineseSimplified,
            FontClass::Sans,
            &mut out,
            &mut budget,
        );
        out.sort_by(|a, b| {
            (a.class_tier, a.hint, a.style, a.path.as_str()).cmp(&(
                b.class_tier,
                b.hint,
                b.style,
                b.path.as_str(),
            ))
        });
        let paths: Vec<&str> = out.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["/fonts/msyh.ttc", "/fonts/msyhbd.ttc"]);
    }

    #[test]
    fn the_search_enters_vendor_folders() {
        let mut context = context(
            &[
                ("/fonts/truetype/noto/NotoSansCJK-Regular.ttc", b"x"),
                ("/fonts/opentype/noto/NotoSansCJK-Regular.ttc", b"x"),
            ],
            false,
        );
        let mut out = Vec::new();
        let mut budget = Budget::default();
        scan(
            &mut context,
            "/fonts",
            3,
            CjkLang::ChineseSimplified,
            FontClass::Sans,
            &mut out,
            &mut budget,
        );
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn the_search_budget_reads_names_in_order() {
        let mut context = context(
            &[("/fonts/zmsyh.ttc", b"x"), ("/fonts/amsyh.ttc", b"x")],
            false,
        );
        let mut out = Vec::new();
        let mut budget = Budget { entries: 1 };
        scan(
            &mut context,
            "/fonts",
            1,
            CjkLang::ChineseSimplified,
            FontClass::Sans,
            &mut out,
            &mut budget,
        );
        let paths: Vec<&str> = out
            .iter()
            .map(|candidate| candidate.path.as_str())
            .collect();
        assert_eq!(paths, ["/fonts/amsyh.ttc"]);
    }

    #[test]
    fn the_environment_can_disable_discovery() {
        let mut host = PureHost::default();
        host.files.insert("/fonts/msyh.ttc".into(), b"x".to_vec());
        host.environment
            .insert("WEAVON_NO_SYSTEM_FONTS".into(), "1".into());
        let mut context = Context::new(Box::new(host));
        assert!(discover(&mut context, CjkLang::ChineseSimplified, FontClass::Sans).is_empty());
    }

    #[test]
    fn sandboxed_hosts_discover_no_font() {
        let mut context = context(&[("/fonts/msyh.ttc", b"x")], true);
        // No listing happens at all, not even in the platform folder.
        assert!(discover(&mut context, CjkLang::ChineseSimplified, FontClass::Sans).is_empty());
    }

    #[test]
    fn discovery_returns_language_hinted_candidates() {
        let mut context = context(
            &[
                ("/fonts/msyhbd.ttc", b"x"),
                ("/fonts/msyh.ttc", b"x"),
                ("/fonts/meiryo.ttc", b"x"),
            ],
            false,
        );
        let found = discover_in(
            &mut context,
            CjkLang::ChineseSimplified,
            FontClass::Sans,
            vec![("/fonts".to_owned(), 1)],
        );
        let paths: Vec<&str> = found.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["/fonts/msyh.ttc", "/fonts/msyhbd.ttc"]);
        assert!(
            found
                .iter()
                .all(|file| file.lang == Some(CjkLang::ChineseSimplified))
        );
    }

    #[test]
    fn discovery_pairs_cjk_class_with_sans_and_serif_body_for_all_four_languages() {
        let files: &[(&str, &[u8])] = &[
            ("/fonts/STHeiti Medium.ttc", b"x"),
            ("/fonts/STHeiti Light.ttc", b"x"),
            ("/fonts/Songti.ttc", b"x"),
            ("/fonts/ヒラギノ角ゴシック W0.ttc", b"x"),
            ("/fonts/ヒラギノ角ゴシック W3.ttc", b"x"),
            ("/fonts/ヒラギノ角ゴシック W6.ttc", b"x"),
            ("/fonts/ヒラギノ明朝 ProN.ttc", b"x"),
            ("/fonts/AppleGothic.ttf", b"x"),
            ("/fonts/AppleMyungjo.ttf", b"x"),
        ];
        let mut ctx = context(files, false);
        let dirs = || vec![("/fonts".to_owned(), 1)];
        assert_eq!(
            discover_in(
                &mut ctx,
                CjkLang::ChineseSimplified,
                FontClass::Sans,
                dirs()
            )[0]
            .path,
            "/fonts/STHeiti Medium.ttc"
        );
        assert_eq!(
            discover_in(
                &mut ctx,
                CjkLang::ChineseSimplified,
                FontClass::Serif,
                dirs()
            )[0]
            .path,
            "/fonts/Songti.ttc"
        );
        assert_eq!(
            discover_in(
                &mut ctx,
                CjkLang::ChineseTraditional,
                FontClass::Sans,
                dirs()
            )[0]
            .path,
            "/fonts/STHeiti Medium.ttc"
        );
        assert_eq!(
            discover_in(
                &mut ctx,
                CjkLang::ChineseTraditional,
                FontClass::Serif,
                dirs()
            )[0]
            .path,
            "/fonts/Songti.ttc"
        );
        assert_eq!(
            discover_in(&mut ctx, CjkLang::Japanese, FontClass::Sans, dirs())[0].path,
            "/fonts/ヒラギノ角ゴシック W3.ttc"
        );
        assert_eq!(
            discover_bold_in(
                &mut ctx,
                CjkLang::Japanese,
                FontClass::Sans,
                "/fonts/ヒラギノ角ゴシック W3.ttc",
                dirs()
            )[0]
            .path,
            "/fonts/ヒラギノ角ゴシック W6.ttc"
        );
        assert_eq!(
            discover_in(&mut ctx, CjkLang::Japanese, FontClass::Serif, dirs())[0].path,
            "/fonts/ヒラギノ明朝 ProN.ttc"
        );
        assert_eq!(
            discover_in(&mut ctx, CjkLang::Korean, FontClass::Sans, dirs())[0].path,
            "/fonts/AppleGothic.ttf"
        );
        assert_eq!(
            discover_in(&mut ctx, CjkLang::Korean, FontClass::Serif, dirs())[0].path,
            "/fonts/AppleMyungjo.ttf"
        );
    }
}
