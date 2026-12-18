use super::*;

/// Adds the normalised family and PostScript names of `face` to `keys`,
/// without a duplicate.
pub(super) fn push_face_keys(face: &FaceData, keys: &mut Vec<String>) {
    for name in [face.family_name(), face.postscript_name()]
        .into_iter()
        .flatten()
    {
        let key = normalize_font_key(name);
        if !key.is_empty() && !keys.contains(&key) {
            keys.push(key);
        }
    }
}

/// The number of core faces: Arimo regular, Arimo bold, and Cousine.
pub(super) const CORE_FACE_COUNT: usize = 3;

/// The most families that CSS `font-family` names may add to one document.
pub(super) const MAX_CSS_FAMILIES: usize = 16;

/// Adds the installed faces of each CSS `font-family` name that no loaded
/// face covers. The regular face of each name comes first, then the bold,
/// italic and bold italic faces while `budget` bytes remain. A name that no
/// installed family matches, a face that does not load and a bitmap-only
/// face add nothing. A name past the family limit or the byte budget gives
/// one warning.
pub(super) fn add_css_family_faces(
    context: &mut Context,
    names: &[String],
    extras: &mut Vec<(Role, Arc<FaceData>)>,
    budget: usize,
) {
    if names.is_empty() || font_index::system_fonts_disabled(context) {
        return;
    }
    let mut covered: Vec<String> = Vec::new();
    for (_, face) in extras.iter() {
        push_face_keys(face, &mut covered);
    }
    let mut reader = FamilyReader {
        files: Vec::new(),
        budget,
    };
    let mut index: Option<Arc<font_index::FontIndex>> = None;
    let mut companions: Vec<FontFile> = Vec::new();
    let mut skipped: Vec<&str> = Vec::new();
    let mut added = 0usize;
    for name in names {
        let key = normalize_font_key(name);
        if key.is_empty() || covered.contains(&key) || is_bundled_core_family(Role::Family, name) {
            continue;
        }
        let index = index.get_or_insert_with(|| font_index::load_or_build(context).0);
        let mut files = index.family_files(name).into_iter();
        let Some(regular) = files.next() else {
            continue;
        };
        if added >= MAX_CSS_FAMILIES {
            skipped.push(name);
            continue;
        }
        match reader.face(context, &regular) {
            Some(face) => {
                push_face_keys(&face, &mut covered);
                extras.push((Role::Family, face));
                added += 1;
                companions.extend(files);
            }
            None if reader.budget == 0 => skipped.push(name),
            None => {}
        }
    }
    for file in &companions {
        if let Some(face) = reader.face(context, file) {
            extras.push((Role::Family, face));
        }
    }
    if !skipped.is_empty() {
        context.emit_diagnostic(
            Diagnostic::warning(
                "W_PDF_FONT_UNAVAILABLE",
                format!(
                    "The embedded PDF engine loads at most {MAX_CSS_FAMILIES} font-family names in {budget} bytes. It does not load {}.",
                    skipped.join(", ")
                ),
            )
            .with_help("Name fewer installed families in the font-family lists of the style sheet."),
        );
    }
}

/// Reads the faces of installed families. A file of several faces is read
/// one time.
struct FamilyReader {
    files: Vec<(String, Arc<Vec<u8>>)>,
    /// The bytes that are left for new files.
    budget: usize,
}

impl FamilyReader {
    fn face(&mut self, context: &mut Context, file: &FontFile) -> Option<Arc<FaceData>> {
        let bytes = match self.files.iter().find(|(path, _)| *path == file.path) {
            Some((_, bytes)) => Arc::clone(bytes),
            None => {
                let bytes = Arc::new(context.host().read_font(&file.path, self.budget).ok()?);
                self.budget = self.budget.saturating_sub(bytes.len());
                self.files.push((file.path.clone(), Arc::clone(&bytes)));
                bytes
            }
        };
        let face = FaceData::from_arc_index(bytes, file.index.unwrap_or(0), &FontLimits::default())
            .ok()?;
        (!face.is_bitmap_only()).then(|| Arc::new(face))
    }
}

/// Returns the letters and digits of a font name in lowercase. Letters of
/// any script stay, so a localized family name keeps its key.
pub(in super::super) fn normalize_font_key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Returns `true` when `family` explicitly requests one of the core fonts
/// already bundled with the embedded PDF engine for `role` (Arimo for main/fallback,
/// Cousine for mono/fallback), so it resolves cleanly even under `--sandbox`.
pub(in super::super) fn is_bundled_core_family(role: Role, family: &str) -> bool {
    let key = normalize_font_key(family);
    match role {
        Role::Main | Role::MainBold => {
            weavon_ast::is_name!(key.as_str(), "arimo" | "arimoregular" | "arimobold")
        }
        Role::Mono => matches!(key.as_str(), "cousine" | "cousineregular"),
        Role::Fallback
        | Role::FallbackBold
        | Role::StyledFallback
        | Role::StyledFallbackBold
        | Role::Family => weavon_ast::is_name!(
            key.as_str(),
            "arimo" | "arimoregular" | "arimobold" | "cousine" | "cousineregular"
        ),
    }
}

pub(super) fn style_distance_regular(style: FaceStyle) -> u32 {
    let slope = if style.italic { 100_000 } else { 0 };
    let width = u32::from(style.width.abs_diff(FaceStyle::REGULAR.width)) * 1000;
    slope + width + u32::from(style.weight.abs_diff(FaceStyle::REGULAR.weight))
}

pub(super) fn match_name_rank(name: &str, nid: u16, target: &str) -> Option<u8> {
    let key = normalize_font_key(name);
    if key.is_empty() {
        return None;
    }
    if key == target {
        return Some(match nid {
            16 | 1 => 0,
            _ => 1,
        });
    }
    if key
        .strip_prefix(target)
        .is_some_and(|rest| rest == "regular" || rest == "roman")
    {
        return Some(2);
    }
    // macOS system UI collections (such as `.PingFang UI SC`) insert `ui` into
    // the family name; accept them as a lower-priority fallback match.
    if matches!(nid, 16 | 1) && key.contains("ui") && key.replace("ui", "") == target {
        return Some(3);
    }
    None
}

/// Attempts to locate an installed system font file matching a logical family
/// name (such as `"Georgia"`, `"PingFang SC"`, or `"Hiragino Sans"`). Routes
/// all environment, directory, and font reads through `context.host()` and
/// never touches the filesystem when the host is sandboxed or in compat mode.
pub(in super::super) fn resolve_system_font_family(
    context: &mut Context,
    family: &str,
) -> Option<FontFile> {
    const MAX_NAME_SCAN_FILES: usize = 64;
    if !context.compat_mode().is_native() || font_index::system_fonts_disabled(context) {
        return None;
    }
    let target = normalize_font_key(family);
    if target.is_empty() {
        return None;
    }
    #[allow(
        unused_mut,
        reason = "only macOS, Linux and Windows builds push to the list"
    )]
    let mut dirs: Vec<String> = Vec::new();
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = context.host().environment_variable("HOME")
            && !home.is_empty()
        {
            dirs.push(weavon_ast::join_text!(
                home.trim_end_matches('/'),
                "/Library/Fonts"
            ));
        }
        dirs.push("/Library/Fonts".to_owned());
        dirs.push("/System/Library/Fonts".to_owned());
        dirs.push("/System/Library/Fonts/Supplemental".to_owned());
        dirs.push(
            "/System/Library/PrivateFrameworks/FontServices.framework/Resources/Reserved"
                .to_owned(),
        );
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(home) = context.host().environment_variable("HOME")
            && !home.is_empty()
        {
            let base = home.trim_end_matches('/');
            dirs.push(weavon_ast::join_text!(base, "/.local/share/fonts"));
            dirs.push(weavon_ast::join_text!(base, "/.fonts"));
        }
        dirs.push("/usr/local/share/fonts".to_owned());
        dirs.push("/usr/share/fonts".to_owned());
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(windir) = context.host().environment_variable("WINDIR")
            && !windir.is_empty()
        {
            dirs.push(weavon_ast::join_text!(
                windir.trim_end_matches(['/', '\\']),
                "/Fonts"
            ));
        }
    }

    let mut stack: Vec<(String, usize)> = dirs.into_iter().map(|d| (d, 0)).collect();
    let mut best_stem: Option<(u8, String)> = None;
    let mut candidates: Vec<(u8, String)> = Vec::new();
    let mut visited = 0usize;
    let prefix = target.get(..target.len().min(5)).unwrap_or("");
    while let Some((dir, depth)) = stack.pop() {
        if depth > 3 || visited > 4096 {
            continue;
        }
        let Ok(entries) = context.host().list_directory(&dir) else {
            continue;
        };
        let dir_prefix = dir.trim_end_matches(['/', '\\']);
        for entry in entries {
            visited += 1;
            if visited > 4096 {
                break;
            }
            let name = entry.as_str();
            let path = weavon_ast::join_text!(dir_prefix, "/", name);
            if context.host().path_kind(&path, true).ok() == Some(PathKind::Directory) {
                if depth < 3 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            let Some((stem, ext)) = name.rsplit_once('.') else {
                continue;
            };
            if !weavon_ast::is_name!(
                ext.to_ascii_lowercase().as_str(),
                "ttf" | "otf" | "ttc" | "otc"
            ) {
                continue;
            }
            let key = normalize_font_key(stem);
            if key == target {
                return Some(FontFile {
                    path,
                    index: None,
                    lang: None,
                });
            }
            if key
                .strip_prefix(&target)
                .is_some_and(|rest| rest == "regular" || rest == "roman")
                && best_stem.as_ref().is_none_or(|(b, _)| 1 < *b)
            {
                best_stem = Some((1, path.clone()));
            }
            let priority = if !key.is_empty()
                && ((key.len() >= 4 && (target.contains(&key) || key.contains(&target)))
                    || (prefix.len() >= 4 && key.starts_with(prefix)))
            {
                0
            } else if !stem.is_ascii() {
                1
            } else {
                2
            };
            candidates.push((priority, path));
        }
    }

    if let Some((_, path)) = best_stem {
        return Some(FontFile {
            path,
            index: None,
            lang: None,
        });
    }

    // Fast filename pass did not match; inspect the OpenType `name` table
    // (IDs 16, 1, 4, 6) of a bounded set of prioritized candidate font files.
    candidates.sort_cold_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let limits = FontLimits::default();
    let mut best_face: Option<(u8, u32, FontFile)> = None;
    for (_, path) in candidates.into_iter().take(MAX_NAME_SCAN_FILES) {
        let Ok(bytes) = context.host().read_font(&path, limits.max_collection_bytes) else {
            continue;
        };
        let Ok(collection) = Collection::parse(&bytes, &limits) else {
            continue;
        };
        for face_idx in 0..collection.len() {
            let Ok(face) = collection.face(face_idx) else {
                continue;
            };
            let Some(rank) = face
                .lookup_names()
                .iter()
                .filter_map(|(nid, name)| match_name_rank(name, *nid, &target))
                .min()
            else {
                continue;
            };
            let dist = style_distance_regular(face.style());
            let file = FontFile {
                path: path.clone(),
                index: collection.is_collection().then_some(face_idx),
                lang: None,
            };
            if best_face
                .as_ref()
                .is_none_or(|(br, bd, _)| (rank, dist) < (*br, *bd))
            {
                best_face = Some((rank, dist, file));
            }
        }
        if best_face
            .as_ref()
            .is_some_and(|(rank, dist, _)| *rank == 0 && *dist == 0)
        {
            break;
        }
    }
    best_face.map(|(_, _, file)| file)
}

/// Why a font file does not load.
pub(super) struct FontLoadError {
    /// The reason, for the warning.
    pub(super) reason: String,
    /// True when the host does not find or does not permit the file.
    pub(super) missing: bool,
    /// True when an explicitly requested font is bitmap-only (`sbix`/`CBDT`/`CBLC`)
    /// without usable vector outlines.
    pub(super) bitmap_only: bool,
}

impl From<FontError> for FontLoadError {
    fn from(error: FontError) -> Self {
        Self {
            reason: error.to_string(),
            missing: false,
            bitmap_only: false,
        }
    }
}

/// Returns `true` when `face` is an internal macOS system UI/interface face
/// (PostScript or family name starts with `.`).
pub(super) fn is_hidden_interface_face(face: &weavon_font::Face<'_>) -> bool {
    face.postscript_name()
        .is_some_and(|name| name.starts_with('.'))
        || face.family_name().is_some_and(|name| name.starts_with('.'))
}

pub(super) fn style_distance_bold(style: FaceStyle) -> u32 {
    let slope = if style.italic { 100_000 } else { 0 };
    let width = u32::from(style.width.abs_diff(FaceStyle::BOLD.width)) * 1000;
    slope + width + u32::from(style.weight.abs_diff(FaceStyle::BOLD.weight))
}

/// Returns the regular face of a collection, preferring the face whose
/// name marks `lang`, for example `SC` in `Noto Sans CJK SC`. A single
/// font gives its face.
pub(super) fn regular_face(collection: &Collection<'_>, lang: Option<CjkLang>) -> Option<usize> {
    if let Some(lang) = lang
        && collection.is_collection()
        && let Some((_, _, _, index)) = (0..collection.len())
            .filter_map(|index| {
                let face = collection.face(index).ok()?;
                let score = [face.postscript_name(), face.family_name()]
                    .into_iter()
                    .flatten()
                    .filter_map(|name| language_score(&name, lang))
                    .min()?;
                Some((
                    is_hidden_interface_face(&face),
                    score,
                    style_distance_regular(face.style()),
                    index,
                ))
            })
            .min()
    {
        return Some(index);
    }
    collection.best_match(FaceStyle::REGULAR)
}

/// Returns an upright bold face (`weight >= 600`) from `collection` matching
/// `lang` and distinct from `regular`. When `regular` is a valid index, the
/// chosen bold face must not have a worse language score than `regular` so a
/// Simplified Chinese bold face is never paired onto a Traditional Chinese
/// regular face.
pub(super) fn bold_face(
    collection: &Collection<'_>,
    lang: Option<CjkLang>,
    regular: Option<usize>,
) -> Option<usize> {
    if let Some(lang) = lang
        && collection.is_collection()
    {
        let regular_score = regular.and_then(|idx| {
            let face = collection.face(idx).ok()?;
            [face.postscript_name(), face.family_name()]
                .into_iter()
                .flatten()
                .filter_map(|name| language_score(&name, lang))
                .min()
        });
        if let Some((_, _, _, index)) = (0..collection.len())
            .filter_map(|index| {
                if Some(index) == regular {
                    return None;
                }
                let face = collection.face(index).ok()?;
                let style = face.style();
                if style.italic || !style.is_bold() {
                    return None;
                }
                let score = [face.postscript_name(), face.family_name()]
                    .into_iter()
                    .flatten()
                    .filter_map(|name| language_score(&name, lang))
                    .min()?;
                if let Some(reg_score) = regular_score
                    && score > reg_score
                {
                    return None;
                }
                Some((
                    is_hidden_interface_face(&face),
                    score,
                    style_distance_bold(style),
                    index,
                ))
            })
            .min()
        {
            return Some(index);
        }
    }
    collection
        .best_match(FaceStyle::BOLD)
        .filter(|&bold| Some(bold) != regular)
        .filter(|&bold| {
            collection
                .face(bold)
                .is_ok_and(|face| !face.style().italic && face.style().is_bold())
        })
}

/// Returns the position of the first language marker in a face name, or
/// `None`. A smaller position is a better match. A face of the requested
/// Chinese variant comes before a generic Chinese family, and both come
/// before the other variant.
pub(in super::super) fn language_score(name: &str, lang: CjkLang) -> Option<usize> {
    let lower = name.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let markers: &[&str] = match lang {
        CjkLang::ChineseSimplified => &[
            "sc",
            "cn",
            "gb",
            "hans",
            "sg",
            "simsun",
            "songti",
            "song",
            "hei",
            "simhei",
            "heiti",
            "yahei",
            "dengxian",
            "pingfang",
            "tc",
            "tw",
            "hk",
            "mo",
            "big5",
            "hant",
            "traditional",
            "jhenghei",
            "mingliu",
            "pmingliu",
            "ming",
            "kai",
        ],
        CjkLang::ChineseTraditional => &[
            "tc",
            "tw",
            "hk",
            "mo",
            "big5",
            "hant",
            "traditional",
            "jhenghei",
            "mingliu",
            "pmingliu",
            "ming",
            "songti",
            "song",
            "kai",
            "hei",
            "simhei",
            "heiti",
            "yahei",
            "dengxian",
            "pingfang",
            "simsun",
            "sc",
            "cn",
            "gb",
            "hans",
            "sg",
        ],
        CjkLang::Japanese => &[
            "jp",
            "japan",
            "gothic",
            "mincho",
            "meiryo",
            "hiragino",
            "hiraginosans",
            "hirakaku",
            "hiramin",
            "ipag",
            "ipam",
            "takao",
        ],
        CjkLang::Korean => &[
            "kr",
            "korea",
            "gothic",
            "nanum",
            "malgun",
            "gulim",
            "batang",
            "dotum",
            "applegothic",
            "applesdgothic",
            "myungjo",
            "myeongjo",
            "applemyungjo",
            "gungsuh",
        ],
    };
    markers.iter().position(|marker| words.contains(marker))
}

/// Reads a font file and returns the faces that load for `role`.
///
/// A single font gives its face. A face index gives that face of a
/// collection. A collection without an index gives the face nearest to the
/// regular style and, for `mainfont`, also the nearest bold face as
/// [`Role::MainBold`], so bold text uses the real bold design.
pub(super) fn read_faces(
    context: &mut Context,
    role: Role,
    file: &FontFile,
    explicit: bool,
    quiet: bool,
    max: usize,
) -> std::result::Result<LoadedFaces, FontLoadError> {
    // The parser applies the smaller limit of a single font to each face.
    let limits = FontLimits::default();
    let bytes = context
        .host()
        .read_font(&file.path, max)
        .map_err(|error| FontLoadError {
            reason: match error.kind() {
                std::io::ErrorKind::NotFound => "the file is not found or not permitted".to_owned(),
                std::io::ErrorKind::FileTooLarge => {
                    weavon_ast::join_text!("the file is larger than ", max, " bytes")
                }
                _ => error.to_string(),
            },
            missing: error.kind() == std::io::ErrorKind::NotFound,
            bitmap_only: false,
        })?;
    let bytes = Arc::new(bytes);
    let collection = Collection::parse(bytes.as_slice(), &limits)?;
    let regular = match file.index {
        Some(index) => index,
        None if role == Role::FallbackBold => match bold_face(&collection, file.lang, None)
            .or_else(|| regular_face(&collection, file.lang))
        {
            Some(index) => index,
            None => {
                let error = collection
                    .face(0)
                    .err()
                    .unwrap_or(FontError::BadCollection("no face parses"));
                return Err(error.into());
            }
        },
        None => match regular_face(&collection, file.lang) {
            Some(index) => index,
            None => {
                let error = collection
                    .face(0)
                    .err()
                    .unwrap_or(FontError::BadCollection("no face parses"));
                return Err(error.into());
            }
        },
    };
    let mut picks = vec![(role, regular)];
    if file.index.is_none() && collection.is_collection() {
        if role == Role::Main
            && let Some(bold) = collection
                .best_match(FaceStyle::BOLD)
                .filter(|&bold| bold != regular)
                .filter(|&bold| {
                    collection
                        .face(bold)
                        .is_ok_and(|face| face.style().is_bold())
                })
        {
            picks.push((Role::MainBold, bold));
        } else if role == Role::Fallback
            && let Some(bold) = bold_face(&collection, file.lang, Some(regular))
        {
            picks.push((Role::FallbackBold, bold));
        }
    }
    let mut out = Vec::with_capacity(picks.len());
    for (role, index) in picks {
        let face = FaceData::from_arc_index(Arc::clone(&bytes), index, &limits)?;
        let name = if collection.is_collection() {
            format!("{}#{index}", file.path)
        } else {
            file.path.clone()
        };
        if face.is_bitmap_only() {
            let reason = weavon_ast::join_text!(
                "The font file ",
                name,
                " is a bitmap-only color/bitmap font (sbix/CBDT/CBLC) without embeddable vector outlines (glyf/CFF) and cannot be embedded in PDF."
            );
            if explicit {
                return Err(FontLoadError {
                    reason,
                    missing: false,
                    bitmap_only: true,
                });
            }
            if !quiet {
                context.emit_diagnostic(
                    Diagnostic::warning("W_PDF_FONT_BITMAP_ONLY", reason).with_help(
                        "Use a TrueType (`glyf`) or OpenType (`CFF`) vector font for PDF embedding.",
                    ),
                );
            }
            if role == Role::Main {
                break;
            }
            continue;
        }
        out.push((role, Arc::new(face)));
    }
    Ok(out)
}
