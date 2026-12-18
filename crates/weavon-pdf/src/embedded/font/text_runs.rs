use super::*;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

/// Appends glyph IDs as a `Tj` hex string, or as a `TJ` array when a glyph
/// has an adjustment.
pub(in super::super) fn push_glyphs(out: &mut String, glyphs: &[(u16, i32)]) {
    if glyphs.iter().all(|(_, adjust)| *adjust == 0) {
        out.push('<');
        for (glyph, _) in glyphs {
            let _ = write!(out, "{glyph:04X}");
        }
        out.push_str("> Tj ");
        return;
    }
    out.push_str("[<");
    for (index, (glyph, adjust)) in glyphs.iter().enumerate() {
        let _ = write!(out, "{glyph:04X}");
        if *adjust != 0 && index + 1 < glyphs.len() {
            let _ = write!(out, "> {adjust} <");
        }
    }
    out.push_str(">] TJ ");
}

impl Fonts {
    /// Returns the width of a text at size 1, resolving shared CJK punctuation
    /// from CJK fallback faces first when fallback faces are loaded.
    pub(in super::super) fn measure_prefer_cjk(&mut self, text: &str, font: Font) -> f64 {
        if self.cjk_stacks.is_none() {
            return self.measure(text, font);
        }
        let mut chars = text.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && let Some((_, _, adv)) = self.resolve_char_fast(c, font, true)
        {
            return adv;
        }
        let (placed, _, _) = self.place_with_cjk_pref(text, font, Direction::Ltr, true);
        placed.iter().map(|glyph| glyph.advance + glyph.kern).sum()
    }

    /// Returns the width, the ascent and the descent of a text at size 1.
    /// The call records no glyph use.
    pub(in super::super) fn extent(&self, text: &str, font: Font) -> Extent {
        let (placed, _, _) = self.place(text, font, Direction::Ltr);
        let mut extent = Extent::default();
        for glyph in &placed {
            extent.width += glyph.advance + glyph.kern;
            let Some(face_entry) = self.faces.get(glyph.face) else {
                continue;
            };
            let data = face_entry.data.face();
            let upem = f64::from(data.units_per_em().max(1));
            if let Some(bbox) = data.bbox(GlyphId(glyph.glyph)) {
                let asc = f64::from(bbox.y_max) / upem;
                let desc = -f64::from(bbox.y_min) / upem;
                if glyph.scale == 1.0 {
                    extent.ascent = extent.ascent.max(asc);
                    extent.descent = extent.descent.max(desc);
                } else {
                    extent.ascent = extent.ascent.max(asc * glyph.scale);
                    extent.descent = extent.descent.max(desc * glyph.scale);
                }
            }
        }
        extent
    }

    /// Returns the width of a text at size 1 shaped in the given direction.
    /// The call records no glyph use.
    pub(in super::super) fn measure_with_dir(&self, text: &str, font: Font, dir: Direction) -> f64 {
        let (placed, _, _) = self.place(text, font, dir);
        placed.iter().map(|glyph| glyph.advance + glyph.kern).sum()
    }

    /// Returns the width of a text at size 1, from a cache.
    pub(in super::super) fn measure(&mut self, text: &str, font: Font) -> f64 {
        let mut chars = text.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && let Some((_, _, adv)) = self.resolve_char_fast(c, font, false)
        {
            return adv;
        }
        if let Some(&width) = self.widths.get(&font).and_then(|cache| cache.get(text)) {
            return width;
        }
        let width = self.extent(text, font).width;
        if self.cached_widths >= MAX_CACHED_WIDTHS {
            self.widths.clear();
            self.cached_widths = 0;
        }
        self.widths
            .entry(font)
            .or_default()
            .insert(text.into(), width);
        self.cached_widths += 1;
        width
    }

    /// Shapes a text, records its glyphs and returns the glyph runs.
    pub(in super::super) fn runs(
        &mut self,
        text: &str,
        font: Font,
        dir: Direction,
    ) -> Vec<GlyphRun> {
        self.runs_with_cjk_pref(text, font, dir, false)
    }

    pub(super) fn runs_with_cjk_pref(
        &mut self,
        text: &str,
        font: Font,
        dir: Direction,
        prefer_cjk: bool,
    ) -> Vec<GlyphRun> {
        let (placed, missing, norm) = self.place_with_cjk_pref(text, font, dir, prefer_cjk);
        for c in missing {
            if !c.is_control()
                && !is_format(c)
                && !c.is_whitespace()
                && let Err(pos) = self.missing.binary_search(&c)
            {
                self.missing.insert_at(pos, c);
            }
        }
        let mut runs: Vec<GlyphRun> = Vec::new();
        for glyph in placed {
            let mut chars: Vec<char> = if glyph.substitute {
                vec!['?']
            } else {
                norm.get(glyph.cluster.clone())
                    .map(|s| s.chars().collect())
                    .unwrap_or_default()
            };
            // Only record a complex-shaper warning when at least one glyph of
            // that script actually rendered instead of falling back to `?`.
            if !glyph.substitute {
                for &c in &chars {
                    if let Some(script) = needs_complex_shaper(c)
                        && !self.complex.contains(&script)
                    {
                        self.complex.push(script);
                    }
                }
            }
            // In visual-order RTL PDF streams, multi-character ligatures (such
            // as lam-alef or Allah) must emit their Unicode characters in
            // visual left-to-right order so readers reversing the RTL span
            // recover the logical string cleanly.
            if dir == Direction::Rtl && !glyph.substitute && !glyph.mirrored && chars.len() > 1 {
                chars.reverse();
            }
            // `/ToUnicode` keeps the first text of a glyph. A glyph that a
            // font shares between characters, for example U+2044 and
            // U+2215 in Arimo, gets its other texts as `/ActualText`.
            // A mirrored RTL bracket keeps its visual character in `/ToUnicode`
            // (so LTR uses of the same glyph stay accurate) and always carries
            // its logical character in `/ActualText`.
            let Some(face_entry) = self.faces.get_mut(glyph.face) else {
                continue;
            };
            let used = &mut face_entry.used;
            let actual = if glyph.mirrored && !chars.is_empty() {
                let visual = mirror_bidi_char(chars.copy_at(0)).unwrap_or(chars.copy_at(0));
                if used.get(&GlyphId(glyph.glyph)).is_none() {
                    used.insert(GlyphId(glyph.glyph), vec![visual]);
                }
                Some(chars.iter().collect::<String>())
            } else {
                match used.get(&GlyphId(glyph.glyph)) {
                    Some(first) if *first != chars && !chars.is_empty() => {
                        Some(chars.iter().collect::<String>())
                    }
                    Some(_) => None,
                    None => {
                        used.insert(GlyphId(glyph.glyph), chars);
                        None
                    }
                }
            };
            let variant = self.variant(glyph.face, font);
            let adjust = -(glyph.raw_kern * 1000.0).round() as i32;
            match runs.last_mut() {
                Some(run)
                    if run.variant == variant
                        && (run.scale - glyph.scale).abs() < 1e-6
                        && run.actual.is_none()
                        && actual.is_none() =>
                {
                    run.glyphs.push((glyph.glyph, adjust));
                }
                _ => runs.push(GlyphRun {
                    variant,
                    glyphs: vec![(glyph.glyph, adjust)],
                    scale: glyph.scale,
                    actual,
                }),
            }
        }
        runs
    }

    /// Writes a text object that shows `text` with its baseline origin at
    /// `(x, y)`. `stretch` scales the glyphs vertically.
    #[expect(
        clippy::too_many_arguments,
        reason = "one text object needs each value"
    )]
    pub(in super::super) fn show(
        &mut self,
        out: &mut String,
        text: &str,
        font: Font,
        size: f64,
        color: Rgb,
        at: (f64, f64),
        dir: Direction,
        stretch: f64,
    ) {
        self.show_inner(out, text, None, font, size, color, at, dir, stretch, false);
    }

    /// Writes a text object like [`Fonts::show`], resolving shared CJK marks
    /// (`——`, `……`, `“”`, `‘’`, `·`) from the CJK fallback faces first.
    #[expect(
        clippy::too_many_arguments,
        reason = "one text object needs each value"
    )]
    pub(in super::super) fn show_prefer_cjk(
        &mut self,
        out: &mut String,
        text: &str,
        font: Font,
        size: f64,
        color: Rgb,
        at: (f64, f64),
        dir: Direction,
        stretch: f64,
    ) {
        self.show_inner(out, text, None, font, size, color, at, dir, stretch, true);
    }

    /// Writes a text object that renders `text` visually while wrapping each
    /// glyph run in `/Span << /ActualText ... >> BDC ... EMC` with `actual`
    /// (for example `U+00AD` on discretionary line-break hyphens per ISO
    /// 32000-1 §14.8.2.2.3).
    #[expect(
        clippy::too_many_arguments,
        reason = "one text object needs each value"
    )]
    pub(in super::super) fn show_with_actual(
        &mut self,
        out: &mut String,
        text: &str,
        actual: &str,
        font: Font,
        size: f64,
        color: Rgb,
        at: (f64, f64),
        dir: Direction,
        stretch: f64,
    ) {
        self.show_inner(
            out,
            text,
            Some(actual),
            font,
            size,
            color,
            at,
            dir,
            stretch,
            false,
        );
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "one text object needs each value"
    )]
    pub(super) fn show_inner(
        &mut self,
        out: &mut String,
        text: &str,
        actual_override: Option<&str>,
        font: Font,
        size: f64,
        color: Rgb,
        (x, y): (f64, f64),
        dir: Direction,
        stretch: f64,
        prefer_cjk: bool,
    ) {
        let runs = self.runs_with_cjk_pref(text, font, dir, prefer_cjk);
        if runs.is_empty() {
            return;
        }
        let synthetic = runs
            .iter()
            .any(|run| self.variants.get(run.variant).is_some_and(|v| v.bold));
        let [r, g, b] = color;
        if synthetic {
            out.push_str("q ");
        }
        let _ = write!(out, "BT {} {} {} rg ", Num(r), Num(g), Num(b));
        if synthetic {
            let _ = write!(
                out,
                "{} {} {} RG {} w ",
                Num(r),
                Num(g),
                Num(b),
                Num((size * 0.03).max(0.1))
            );
        }
        let any_italic = runs
            .iter()
            .any(|run| self.variants.get(run.variant).is_some_and(|v| v.italic));
        let all_italic = runs
            .iter()
            .all(|run| self.variants.get(run.variant).is_some_and(|v| v.italic));
        let mixed_italic = any_italic && !all_italic;
        let initial_skew = if all_italic { OBLIQUE * stretch } else { 0.0 };
        if !mixed_italic {
            if initial_skew != 0.0 || (stretch - 1.0).abs() > 1e-6 {
                let _ = write!(
                    out,
                    "1 0 {} {} {} {} Tm ",
                    Num(initial_skew),
                    Num(stretch),
                    Num(x),
                    Num(y)
                );
            } else {
                let _ = write!(out, "{} {} Td ", Num(x), Num(y));
            }
        }
        if let Some(actual) = actual_override {
            let _ = write!(out, "/Span << /ActualText {} >> BDC ", text_string(actual));
        }
        let mut mode = 0;
        let mut cur_x = x;
        for run in &runs {
            let Some(variant) = self.variants.get(run.variant) else {
                continue;
            };
            if mixed_italic {
                let run_skew = if variant.italic {
                    OBLIQUE * stretch
                } else {
                    0.0
                };
                let _ = write!(
                    out,
                    "1 0 {} {} {} {} Tm ",
                    Num(run_skew),
                    Num(stretch),
                    Num(cur_x),
                    Num(y)
                );
            }
            let want = if variant.bold { 2 } else { 0 };
            if want != mode {
                let _ = write!(out, "{want} Tr ");
                mode = want;
            }
            let actual = if actual_override.is_none() {
                run.actual.as_deref()
            } else {
                None
            };
            if let Some(actual) = actual {
                let _ = write!(out, "/Span << /ActualText {} >> BDC ", text_string(actual));
            }
            let run_size = if run.scale == 1.0 {
                size
            } else {
                size * run.scale
            };
            let _ = write!(out, "/{} {} Tf ", variant.name, Num(run_size));
            push_glyphs(out, &run.glyphs);
            if actual.is_some() {
                out.push_str("EMC ");
            }
            if mixed_italic && let Some(face_entry) = self.faces.get(variant.face) {
                let data = face_entry.data.face();
                let upem = f64::from(data.units_per_em().max(1));
                for &(gid, adjust) in &run.glyphs {
                    let adv =
                        f64::from(data.advance(GlyphId(gid))) / upem - f64::from(adjust) / 1000.0;
                    cur_x += adv * size;
                }
            }
        }
        if actual_override.is_some() {
            out.push_str("EMC ");
        }
        out.push_str("ET");
        if synthetic {
            out.push_str(" Q");
        }
        out.push('\n');
    }

    /// Reports the missing glyphs and the scripts that need a complex
    /// shaper, each one time.
    pub(in super::super) fn report(&self, context: &mut Context) {
        for script in &self.complex {
            context.emit_diagnostic(
                Diagnostic::warning(
                    "W_PDF_SCRIPT_NEEDS_SHAPER",
                    weavon_ast::join_text!(
                        "The embedded PDF engine has no complex shaper for ",
                        script,
                        " text. Rendered glyphs appear without reordering or conjuncts."
                    ),
                )
                .with_help(
                    "Use an external engine, for example --pdf-engine=lualatex, for this script.",
                ),
            );
        }
        type MissingGroup = ((Script, Option<&'static str>), Vec<char>);
        let mut groups: Vec<MissingGroup> = Vec::new();
        for &c in &self.missing {
            let script = Script::of(c);
            let pack = script.pack_for(c);
            let key = (script, pack);
            if let Some((_, chars)) = groups.iter_mut().find(|(k, _)| *k == key) {
                chars.push(c);
            } else {
                groups.push((key, vec![c]));
            }
        }
        groups.sort_cold_by_key(|&(k, _)| k);
        for ((script, pack), chars) in groups {
            let shown: Vec<String> = chars
                .iter()
                .take(8)
                .map(|c| format!("U+{:04X}", u32::from(*c)))
                .collect();
            let more = if chars.len() > 8 { ", ..." } else { "" };
            let count = chars.len();
            let noun = if count == 1 {
                "character"
            } else {
                "characters"
            };
            context.emit_diagnostic(
                Diagnostic::warning(
                    "W_PDF_GLYPH_MISSING",
                    format!(
                        "No embedded font has a glyph for {count} distinct {} {noun} ({}{more}); missing font: {}. The PDF shows `?`.",
                        script.name(),
                        shown.join(", "),
                        script.missing_font_name()
                    ),
                )
                .with_help(script.help_for(pack)),
            );
        }
    }
}
