use super::*;
use weavon_ast::slicing::SliceExt as _;

/// Returns the distinct Chinese and Japanese characters of each run of CJK
/// text in `text`, for runs with more than one such character. A letter of a
/// script other than CJK, such as a Latin word, ends a run.
pub(super) fn cjk_runs(text: &str) -> Vec<String> {
    let mut runs: Vec<String> = Vec::new();
    let mut run: Vec<char> = Vec::new();
    let mut flush = |run: &mut Vec<char>| {
        if !run.is_sorted() {
            run.sort_cold();
        }
        run.dedup();
        if run.len() > 1 {
            runs.push(run.iter().collect());
        }
        run.clear();
    };
    for c in text.chars() {
        if super::super::font::is_han_run_char(c) {
            if is_cluster_visible(c) && !c.is_whitespace() {
                run.push(c);
            }
        } else if c.is_alphabetic() && !super::super::cjk::is_unambiguous_cjk(c) {
            flush(&mut run);
        }
    }
    flush(&mut run);
    runs
}

/// Maximum number of additional system fallback faces loaded per document for
/// uncovered scripts/clusters.
pub(super) const MAX_EXTRA_FALLBACK_FACES: usize = 32;

/// Returns `true` when `face` covers every visible code point in `cluster`.
pub(in super::super) fn face_covers_cluster(face: &Face<'_>, cluster: &str) -> bool {
    let mut any = false;
    for c in cluster.chars() {
        if is_cluster_visible(c) {
            any = true;
            if face.glyph(c).is_none() {
                return false;
            }
        }
    }
    any
}

/// Computes an optical size correction factor so a fallback face's x-height or
/// ideographic height fits the primary face (and, for secondary CJK fallbacks,
/// the primary CJK face).
pub(in super::super) fn compute_fallback_scale(
    main_face: &Face<'_>,
    fallback_face: &Face<'_>,
    primary_cjk: Option<&Face<'_>>,
    script: ScriptId,
) -> f64 {
    let main_upem = f64::from(main_face.units_per_em().max(1));
    let fb_upem = f64::from(fallback_face.units_per_em().max(1));

    let raw = if script.is_ideographic() {
        if let Some(fb_ideo) = fallback_face.measured_ideographic_height() {
            let fb_ratio = f64::from(fb_ideo) / fb_upem;
            if let Some(cjk) = primary_cjk
                && let Some(cjk_ideo) = cjk.measured_ideographic_height()
            {
                let cjk_ratio = f64::from(cjk_ideo) / f64::from(cjk.units_per_em().max(1));
                let r = cjk_ratio / fb_ratio;
                if (r - 1.0).abs() < 0.025 {
                    1.0
                } else {
                    r.clamp(0.85, 1.18)
                }
            } else {
                let main_cap = f64::from(main_face.metrics().cap_height) / main_upem;
                let target = (main_cap * 1.24).clamp(0.78, 0.96);
                let r = target / fb_ratio;
                if (r - 1.0).abs() < 0.04 {
                    1.0
                } else {
                    r.clamp(0.85, 1.18)
                }
            }
        } else {
            1.0
        }
    } else if let (Some(main_x), Some(fb_x)) = (
        main_face.measured_x_height(),
        fallback_face.measured_x_height(),
    ) {
        let main_ratio = f64::from(main_x) / main_upem;
        let fb_ratio = f64::from(fb_x) / fb_upem;
        let r = main_ratio / fb_ratio;
        if (r - 1.0).abs() < 0.025 {
            1.0
        } else {
            r.clamp(0.80, 1.25)
        }
    } else {
        let main_cap = f64::from(main_face.metrics().cap_height) / main_upem;
        let fb_cap = f64::from(fallback_face.metrics().cap_height) / fb_upem;
        if main_cap > 0.0 && fb_cap > 0.0 {
            let r = main_cap / fb_cap;
            if (r - 1.0).abs() < 0.03 {
                1.0
            } else {
                r.clamp(0.80, 1.25)
            }
        } else {
            1.0
        }
    };
    if !raw.is_finite() || (raw - 1.0).abs() < 0.005 {
        1.0
    } else {
        (raw * 1000.0).round() / 1000.0
    }
}

/// Discovers and loads system fallback faces (with bold companions and optical
/// size scaling) for every grapheme cluster in `doc_text` not covered by
/// `existing_regular`.
///
/// Returns an empty list without touching the filesystem when every cluster is
/// already covered, when `--sandbox` or `WEAVON_NO_SYSTEM_FONTS` is active, or
/// in compat mode.
#[expect(
    clippy::too_many_arguments,
    reason = "fallback discovery needs context, document text, existing faces, primary anchors, style class, language, and main family"
)]
pub(in super::super) fn discover_for_uncovered_clusters(
    context: &mut Context,
    doc_text: &str,
    existing_regular: &[Arc<FaceData>],
    main_face: &Arc<FaceData>,
    primary_cjk: Option<&Arc<FaceData>>,
    lang: Option<CjkLang>,
    body_class: FontClass,
    main_weight: u16,
    main_family_key: Option<&str>,
    prefer_before_core_sans: bool,
) -> Vec<(Role, Arc<FaceData>, f64)> {
    if doc_text.is_empty() || !context.compat_mode().is_native() || system_fonts_disabled(context) {
        return Vec::new();
    }
    let norm = normalize_nfc(doc_text);
    let mut uncovered: Vec<String> = Vec::new();
    let mut seen_clusters: HashSet<&str> = HashSet::new();
    for range in grapheme_clusters(&norm) {
        let cluster = norm.at(range);
        if cluster.trim().is_empty() || !seen_clusters.insert(cluster) {
            continue;
        }
        let has_visible = cluster.chars().any(is_cluster_visible);
        if !has_visible {
            continue;
        }
        if existing_regular
            .iter()
            .any(|face| face_covers_cluster(&face.face(), cluster))
        {
            continue;
        }
        uncovered.push(cluster.to_owned());
    }
    let runs: Vec<String> = cjk_runs(&norm)
        .into_iter()
        .filter(|run| {
            !existing_regular
                .iter()
                .any(|face| face_covers_cluster(&face.face(), run))
        })
        .collect();
    if uncovered.is_empty() && runs.is_empty() {
        return Vec::new();
    }

    let (index, _) = load_or_build(context);
    if index.faces.is_empty() {
        return Vec::new();
    }

    let limits = FontLimits::default();
    let mut file_bytes: HashMap<String, Arc<Vec<u8>>> = HashMap::new();
    let mut loaded_keys: HashSet<(String, usize)> = HashSet::new();
    let mut added_regular: Vec<Arc<FaceData>> = Vec::new();
    let mut out: Vec<(Role, Arc<FaceData>, f64)> = Vec::new();
    let bold_weight = main_weight.saturating_add(300).clamp(600, 900);

    // Each face loads once. `None` marks a face that cannot be used.
    let mut faces: HashMap<(String, usize), Option<Arc<FaceData>>> = HashMap::new();
    let mut load_face = |ctx: &mut Context, path: &str, face_idx: usize| -> Option<Arc<FaceData>> {
        let key = (path.to_owned(), face_idx);
        if let Some(loaded) = faces.get(&key) {
            return loaded.clone();
        }
        let bytes = if let Some(cached) = file_bytes.get(path) {
            Some(Arc::clone(cached))
        } else {
            ctx.host()
                .read_font(path, limits.max_collection_bytes)
                .ok()
                .map(|raw| {
                    let arc = Arc::new(raw);
                    file_bytes.insert(path.to_owned(), Arc::clone(&arc));
                    arc
                })
        };
        let face = bytes
            .and_then(|bytes| FaceData::from_arc_index(bytes, face_idx, &limits).ok())
            .filter(|face| {
                !face.is_bitmap_only()
                    && !face.face().is_many_to_one_cmap()
                    && !(face.is_cid_keyed_cff() && face.face().cid_map().is_none())
            })
            .map(Arc::new);
        faces.insert(key, face.clone());
        face
    };

    let primary_cjk_key = primary_cjk
        .and_then(|face| face.family_name())
        .map(|name| {
            name.chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|c| c.to_ascii_lowercase())
                .collect::<String>()
        })
        .filter(|key| !key.is_empty());

    // A run of CJK text first gets one face that has the full run, when the
    // fonts so far have no such face, so that the layout can keep one face
    // for the run (see `Fonts::cjk_run_font`). Then each cluster that no
    // face has gets the first indexed face that has it.
    let units = runs.iter().map(|run| (run.as_str(), ScriptId::Han)).chain(
        uncovered
            .iter()
            .map(|cluster| (cluster.as_str(), ScriptId::for_cluster(cluster))),
    );
    for (unit, script) in units {
        if added_regular.len() >= MAX_EXTRA_FALLBACK_FACES {
            break;
        }
        if existing_regular
            .iter()
            .chain(added_regular.iter())
            .any(|face| face_covers_cluster(&face.face(), unit))
        {
            continue;
        }
        let is_cjk = matches!(
            script,
            ScriptId::Han | ScriptId::Kana | ScriptId::Hangul | ScriptId::FullwidthPunct
        );
        let prefer_family = if is_cjk {
            primary_cjk_key.as_deref().or(main_family_key)
        } else {
            main_family_key
        };
        let candidates = index.candidates_for_cluster(
            unit,
            script,
            lang,
            body_class,
            main_weight,
            false,
            false,
            prefer_family,
            usize::MAX,
        );
        for cand in candidates {
            let key = (cand.path.clone(), cand.face_index);
            if loaded_keys.contains(&key) {
                continue;
            }
            let Some(face_data) = load_face(context, &cand.path, cand.face_index) else {
                continue;
            };
            if !face_covers_cluster(&face_data.face(), unit) {
                continue;
            }
            loaded_keys.insert(key);
            let scale = compute_fallback_scale(
                &main_face.face(),
                &face_data.face(),
                primary_cjk.map(|f| f.face()).as_ref(),
                script,
            );
            let role = if prefer_before_core_sans && cand.class == IndexedClass::Serif {
                Role::StyledFallback
            } else {
                Role::Fallback
            };
            out.push((role, Arc::clone(&face_data), scale));
            added_regular.push(Arc::clone(&face_data));

            // Load matching bold companion from the same family when available.
            if let Some((b_path, b_idx)) = index.bold_companion_for(&cand.family, bold_weight) {
                let b_key = (b_path.clone(), b_idx);
                if !loaded_keys.contains(&b_key)
                    && let Some(bold_data) = load_face(context, &b_path, b_idx)
                    && face_covers_cluster(&bold_data.face(), unit)
                {
                    loaded_keys.insert(b_key);
                    let bold_role = if role == Role::StyledFallback {
                        Role::StyledFallbackBold
                    } else {
                        Role::FallbackBold
                    };
                    out.push((bold_role, bold_data, scale));
                }
            }
            break;
        }
    }

    out
}
