use super::*;
use weavon_ast::slicing::EditExt as _;

impl Fonts {
    /// Makes the font set with the core faces only.
    pub(in super::super) fn core() -> Result<Self> {
        Self::with_extras(Vec::new())
    }

    /// Makes the font set with the core faces, the font packs in the user
    /// data directory and the font files that `explicit` names. Only native
    /// mode reads files; compat mode uses the core faces only. A file that
    /// does not load gives the warning `W_PDF_FONT_UNAVAILABLE`.
    ///
    /// `lang` orders the CJK font packs by the document language and, when
    /// the pack of that language is absent and the host is not sandboxed,
    /// lets an installed system font take its place. Compat mode reads no
    /// font files.
    #[cfg(test)]
    pub(in super::super) fn load(
        context: &mut Context,
        explicit: &[(Role, FontFile)],
        lang: Option<CjkLang>,
    ) -> Result<Self> {
        Self::load_for_text(context, explicit, lang, "", &[])
    }

    /// Loads the font set like [`Fonts::load`] and resolves system fallback
    /// faces on demand for any grapheme cluster in `doc_text` not covered by
    /// the selected, core, or pack fonts. A name in `css_families` that no
    /// loaded face covers gets the installed system font of that family.
    pub(in super::super) fn load_for_text(
        context: &mut Context,
        explicit: &[(Role, FontFile)],
        lang: Option<CjkLang>,
        doc_text: &str,
        css_families: &[String],
    ) -> Result<Self> {
        let mut extras: Vec<(Role, Arc<FaceData>)> = Vec::new();
        if !context.compat_mode().is_native() {
            return Self::core();
        }
        let read_limit = FontLimits::default().max_collection_bytes;
        for (role, file) in explicit {
            match read_faces(context, *role, file, true, false, read_limit) {
                Ok(faces) => extras.extend(faces),
                Err(error) if error.bitmap_only => {
                    context.emit_diagnostic(
                        Diagnostic::error("E_PDF_FONT_BITMAP_ONLY", error.reason.clone())
                            .with_help(
                                "Use a TrueType (`glyf`) or OpenType (`CFF`) vector font, or render with an external engine such as `--pdf-engine=lualatex` or `--pdf-engine=weasyprint`.",
                            ),
                    );
                    return Err(pdf_err(error.reason));
                }
                Err(error) => {
                    let help = if error.missing && context.host().is_sandboxed() {
                        "With --sandbox, only the font files that the command line names with -V or -M load, for example `-V mainfont=/path/font.ttc`."
                    } else {
                        "Give the path of a TrueType or OpenType font file or collection (.ttf, .otf, .ttc, .otc). Add `#N` to select face N of a collection."
                    };
                    context.emit_diagnostic(
                        Diagnostic::warning(
                            "W_PDF_FONT_UNAVAILABLE",
                            weavon_ast::join_text!(
                                "The embedded PDF engine cannot load the font file ",
                                file.path,
                                " (",
                                error.reason,
                                "). It uses the core fonts."
                            ),
                        )
                        .with_help(help),
                    );
                }
            }
        }
        let main_explicit = extras
            .iter()
            .find(|(role, _)| *role == Role::Main)
            .map(|(_, face)| Arc::clone(face));
        let body_class = main_explicit
            .as_ref()
            .map_or(FontClass::Sans, |face| classify_face(face));
        let main_weight = main_explicit
            .as_ref()
            .map_or(400u16, |face| face.face().style().weight);
        let main_family_key = main_explicit
            .as_ref()
            .and_then(|face| face.family_name())
            .map(normalize_font_key)
            .filter(|k| !k.is_empty());
        let user_data_dir = context.state.user_data_dir.clone();
        // A pack for the document's language and font class makes system
        // discovery unnecessary. Discovery stays in native mode and never
        // reads a file under `--sandbox`.
        let discovered = match lang {
            Some(lang)
                if !primary_pack_matches_class(
                    context,
                    user_data_dir.as_deref(),
                    lang,
                    body_class,
                ) =>
            {
                system_fonts::discover(context, lang, body_class)
            }
            _ => Vec::new(),
        };
        // Pair the CJK fallback class (sans or serif) with the Latin body
        // font first, and a dedicated CJK family before a pan-Unicode font.
        let (system, mut system_faces, system_matches_class) =
            match choose_system_font(context, &discovered, body_class) {
                Some((file, mut faces)) => {
                    let matches = faces
                        .first()
                        .is_some_and(|(_, face)| classify_face(face) == body_class);
                    if let Some(cjk_lang) = lang
                        && !faces.iter().any(|(role, _)| *role == Role::FallbackBold)
                    {
                        let bold_files =
                            system_fonts::discover_bold(context, cjk_lang, body_class, &file.path);
                        if let Some(bold_face) =
                            choose_system_bold_face(context, &bold_files, body_class)
                        {
                            faces.push((Role::FallbackBold, bold_face));
                        }
                    }
                    (vec![file], Some(faces), matches)
                }
                None => (Vec::new(), None, false),
            };
        // Optional packs load in language-aware fallback order, with the
        // discovered system font after the pack of the document language (or
        // ahead of the sans-only packs when the body font is serif and a serif
        // system font was found). A missing pack is silent, while an existing
        // pack that fails to read or parse emits `W_PDF_FONT_UNAVAILABLE`.
        let prefer_system_first = body_class == FontClass::Serif && system_matches_class;
        let mut fallback_list = fallback_files(user_data_dir.as_deref(), lang, system);
        if prefer_system_first
            && let Some(pos) = fallback_list.iter().position(|file| file.lang.is_some())
        {
            let sys = fallback_list.remove_at(pos);
            fallback_list.insert(0, sys);
        }
        for file in fallback_list {
            if file.lang.is_some() {
                if let Some(faces) = system_faces.take() {
                    extras.extend(faces);
                }
                continue;
            }
            match read_faces(context, Role::Fallback, &file, false, false, read_limit) {
                Ok(faces) => extras.extend(faces),
                Err(error) if error.missing => {}
                Err(error) => {
                    context.emit_diagnostic(
                        Diagnostic::warning(
                            "W_PDF_FONT_UNAVAILABLE",
                            weavon_ast::join_text!("The embedded PDF engine cannot load the font pack ", file.path, " (", error.reason, ")."),
                        )
                        .with_help(
                            "Check the file permissions or reinstall the font pack with `weavon setup --fonts`.",
                        ),
                    );
                }
            }
        }

        add_css_family_faces(context, css_families, &mut extras, read_limit);

        let mut scaled_extras: Vec<(Role, Arc<FaceData>, f64)> = extras
            .into_iter()
            .map(|(role, face)| (role, face, 1.0))
            .collect();

        // Multi-script on-demand discovery: only runs when `doc_text` contains
        // at least one grapheme cluster uncovered by the current fonts. Pure
        // Latin documents with default fonts skip this completely.
        if !doc_text.is_empty() {
            let core = core_faces()?;
            let primary_face = main_explicit
                .clone()
                .unwrap_or_else(|| Arc::clone(&core[0]));
            let prefer_before_core_sans = main_explicit.is_some() && body_class == FontClass::Serif;
            let primary_cjk = scaled_extras
                .iter()
                .find(|(role, _, _)| *role == Role::Fallback)
                .map(|(_, face, _)| Arc::clone(face));
            let mut existing_regular: Vec<Arc<FaceData>> = Vec::new();
            if let Some(main) = &main_explicit {
                existing_regular.push(Arc::clone(main));
            }
            if !prefer_before_core_sans {
                existing_regular.push(Arc::clone(&core[0]));
            }
            for (role, face, _) in &scaled_extras {
                if matches!(role, Role::Fallback | Role::StyledFallback | Role::Family) {
                    existing_regular.push(Arc::clone(face));
                }
            }
            let extra_fallbacks = font_index::discover_for_uncovered_clusters(
                context,
                doc_text,
                &existing_regular,
                &primary_face,
                primary_cjk.as_ref(),
                lang,
                body_class,
                main_weight,
                main_family_key.as_deref(),
                prefer_before_core_sans,
            );
            scaled_extras.extend(extra_fallbacks);
        }

        Self::with_extras_scaled(scaled_extras)
    }

    /// Makes the font set from the core faces and extra faces.
    pub(in super::super) fn with_extras(extras: Vec<(Role, Arc<FaceData>)>) -> Result<Self> {
        Self::with_extras_scaled(
            extras
                .into_iter()
                .map(|(role, data)| (role, data, 1.0))
                .collect(),
        )
    }

    /// Makes the font set from the core faces and extra faces with per-face
    /// optical size multipliers.
    pub(in super::super) fn with_extras_scaled(
        extras: Vec<(Role, Arc<FaceData>, f64)>,
    ) -> Result<Self> {
        let core = core_faces()?;
        let all_extras = extras.clone();
        let mut faces: Vec<Face> = core
            .iter()
            .enumerate()
            .map(|(index, data)| Face {
                data: Arc::clone(data),
                used: GlyphSet::new(),
                bold: index == 1,
                italic: false,
                mono: index == 2,
                scale: 1.0,
                no_synthetic_italic: false,
            })
            .collect();
        let mut main = None;
        let mut main_bold = None;
        // True while the faces come from the file of the selected `mainfont`:
        // only that file gives the bold face of `mainfont`.
        let mut in_main_file = false;
        let mut mono = None;
        let mut styled_fallbacks = Vec::new();
        let mut styled_fallbacks_bold = Vec::new();
        let mut fallbacks = Vec::new();
        let mut fallbacks_bold = Vec::new();
        let mut css_only = Vec::new();
        for (role, data, scale) in extras {
            if data.is_bitmap_only() {
                let label = data
                    .postscript_name()
                    .or_else(|| data.family_name())
                    .unwrap_or("font");
                return Err(pdf_err(weavon_ast::join_text!(
                    "The font '",
                    label,
                    "' is bitmap-only (sbix/CBDT/CBLC) without embeddable vector outlines (glyf/CFF) and cannot be embedded in PDF."
                )));
            }
            let name = data.postscript_name().unwrap_or("").to_ascii_lowercase();
            let fixed = data.face().metrics().is_fixed_pitch;
            let bold = data.face().style().is_bold() || name.contains("bold");
            let italic = data.face().style().italic;
            let no_synthetic_italic =
                matches!(role, Role::Fallback | Role::FallbackBold) && !italic;
            faces.push(Face {
                data,
                used: GlyphSet::new(),
                bold,
                italic,
                mono: fixed,
                scale: if scale.is_finite() && scale > 0.0 {
                    scale
                } else {
                    1.0
                },
                no_synthetic_italic,
            });
            let index = faces.len() - 1;
            let selects_main = role == Role::Main && main.is_none();
            match role {
                Role::Main if selects_main => main = Some(index),
                Role::Main
                    if bold
                        && main_bold.is_none()
                        && main
                            .and_then(|main| faces.get(main))
                            .is_some_and(|main| !main.bold) =>
                {
                    main_bold = Some(index);
                }
                Role::MainBold if in_main_file && main_bold.is_none() => main_bold = Some(index),
                Role::Mono if mono.is_none() => mono = Some(index),
                Role::MainBold => {}
                Role::StyledFallback => styled_fallbacks.push(index),
                Role::StyledFallbackBold => styled_fallbacks_bold.push(index),
                Role::FallbackBold => fallbacks_bold.push(index),
                Role::Family => css_only.push(index),
                _ => fallbacks.push(index),
            }
            in_main_file = selects_main || (in_main_file && role == Role::MainBold);
        }
        let chain = |first: &[Option<usize>],
                     pre_core: &[usize],
                     core: &[usize],
                     extra_fb: &[usize]|
         -> Vec<usize> {
            first
                .iter()
                .flatten()
                .copied()
                .chain(pre_core.iter().copied())
                .chain(core.iter().copied())
                .chain(extra_fb.iter().copied())
                .chain(fallbacks.iter().copied())
                .chain(css_only.iter().copied())
                .collect()
        };
        let styled_bold_chain: Vec<usize> = styled_fallbacks_bold
            .iter()
            .copied()
            .chain(styled_fallbacks.iter().copied())
            .collect();
        let orders = [
            chain(&[main], &styled_fallbacks, &[0], &[]),
            chain(
                &[main_bold, main],
                &styled_bold_chain,
                &[1, 0],
                &fallbacks_bold,
            ),
            chain(&[mono], &[], &[2, 0], &[]),
        ];
        let build_stack = |order: Vec<usize>| {
            let mut stack = FontStack::new();
            for &index in &order {
                if let Some(face) = faces.get(index) {
                    stack.push(Arc::clone(&face.data));
                }
            }
            (stack, order)
        };
        let stacks = orders.map(&build_stack);
        // A core face never answers a `font-family` name, so a name of a
        // bundled family keeps the bundled stacks.
        let mut families: Vec<(String, Vec<usize>)> = Vec::new();
        for (index, face) in faces.iter().enumerate().skip(CORE_FACE_COUNT) {
            let mut keys = Vec::new();
            push_face_keys(&face.data, &mut keys);
            for key in keys {
                match families.iter_mut().find(|(known, _)| *known == key) {
                    Some((_, indexes)) => indexes.push(index),
                    None => families.push((key, vec![index])),
                }
            }
        }
        let cjk_stacks = if fallbacks.is_empty()
            && fallbacks_bold.is_empty()
            && styled_fallbacks.is_empty()
            && styled_fallbacks_bold.is_empty()
        {
            None
        } else {
            let cjk_chain = |extra_fb: &[usize],
                             styled: &[usize],
                             first: &[Option<usize>],
                             core: &[usize]|
             -> Vec<usize> {
                extra_fb
                    .iter()
                    .copied()
                    .chain(fallbacks.iter().copied())
                    .chain(styled.iter().copied())
                    .chain(first.iter().flatten().copied())
                    .chain(core.iter().copied())
                    .chain(css_only.iter().copied())
                    .collect()
            };
            let cjk_orders = [
                cjk_chain(&[], &styled_fallbacks, &[main], &[0]),
                cjk_chain(
                    &fallbacks_bold,
                    &styled_bold_chain,
                    &[main_bold, main],
                    &[1, 0],
                ),
                cjk_chain(&[], &[], &[mono], &[2, 0]),
            ];
            Some(cjk_orders.map(&build_stack))
        };
        Ok(Fonts {
            faces,
            stacks,
            cjk_stacks,
            cjk_chains: Vec::new(),
            cjk_runs: false,
            family_lists: Vec::new(),
            list_ids: HashMap::new(),
            family_ids: HashMap::new(),
            css_stacks: HashMap::new(),
            chain_entries: 0,
            variants: Vec::new(),
            by_variant: Vec::new(),
            widths: HashMap::new(),
            cached_widths: 0,
            box_metrics: HashMap::new(),
            char_fast: HashMap::new(),
            missing: Vec::new(),
            complex: Vec::new(),
            extra_names: 0,
            extras: all_extras,
            families,
        })
    }

    /// Makes the font set again, without glyph use and without the face
    /// `face`. The text then uses the next face of each fallback chain.
    pub(in super::super) fn without(&self, face: &Arc<FaceData>) -> Result<Self> {
        let mut fonts = Self::with_extras_scaled(
            self.extras
                .iter()
                .filter(|(_, data, _)| !Arc::ptr_eq(data, face))
                .cloned()
                .collect(),
        )?;
        fonts.cjk_runs = self.cjk_runs;
        Ok(fonts)
    }
}
