use super::*;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

impl Fonts {
    /// `true` when a run of CJK text selects one face for the full run.
    pub(in super::super) fn cjk_runs(&self) -> bool {
        self.cjk_runs
    }

    /// Lets each run of CJK text select one face for the full run. Use it
    /// when the document has no CJK `lang`.
    pub(in super::super) fn set_cjk_runs(&mut self, on: bool) {
        self.cjk_runs = on;
    }

    /// Returns `font` with the CJK chain for the CJK text `run`, or `font`
    /// itself when the default chain is correct.
    ///
    /// A run of Chinese or Japanese text keeps one face: the face of the
    /// chain that has the most characters of the run, and of these faces the
    /// first. Without this rule, a Japanese face that is first in the chain
    /// gives most characters of a Chinese paragraph, and a Chinese face
    /// gives the characters that the Japanese face does not have. The
    /// characters that the selected face does not have use the chain after
    /// it.
    pub(in super::super) fn cjk_run_font(&mut self, font: Font, run: &str) -> Font {
        let font = font.with_cjk(0);
        if !self.cjk_runs || self.prepare_stack(font).is_err() {
            return font;
        }
        let css_len = self.css_stack(font).map_or(0, |pair| pair.css_len);
        let (stack, order) = self.stack_for(font, false);
        let mut chars: Vec<char> = run.chars().filter(|&c| is_han_run_char(c)).collect();
        if !chars.is_sorted() {
            chars.sort_cold();
        }
        chars.dedup();
        let mut default_pos: Option<usize> = None;
        let mut one_face = true;
        let mut first_cjk = usize::MAX;
        for &c in &chars {
            if let Some((pos, _)) = stack.resolve_char(c) {
                first_cjk = first_cjk.min(pos);
                match default_pos {
                    None => default_pos = Some(pos),
                    Some(p) if p != pos => one_face = false,
                    Some(_) => {}
                }
            }
        }
        if one_face {
            return font;
        }
        let faces: Vec<weavon_font::Face<'_>> = stack.faces.iter().map(|f| f.face()).collect();
        // A dedicated CJK face wins over a pan-Unicode face, such as Arial
        // Unicode, that has the same number of characters.
        let mut best: Option<(usize, (usize, bool))> = None;
        for (pos, face) in faces.iter().enumerate() {
            let count = chars.iter().filter(|&&c| face.glyph(c).is_some()).count();
            let dedicated = order
                .get(pos)
                .and_then(|&index| self.faces.get(index))
                .is_some_and(|entry| !is_generic_unicode_fallback(&entry.data));
            let rank = (count, dedicated);
            if count > 0 && best.is_none_or(|(_, n)| rank > n) {
                best = Some((pos, rank));
            }
        }
        let Some((best_pos, _)) = best else {
            return font;
        };
        if best_pos == first_cjk || best_pos < css_len {
            // The face that is first in the chain already has the most
            // characters, or the `font-family` list orders the face. The
            // other characters need the chain after it.
            return font;
        }
        let Some(&face) = order.get(best_pos) else {
            return font;
        };
        if let Some(index) = self
            .cjk_chains
            .iter()
            .position(|chain| chain.base == font && chain.face == face)
        {
            return font.with_cjk(u16::try_from(index + 1).unwrap_or(0));
        }
        let Ok(id) = u16::try_from(self.cjk_chains.len() + 1) else {
            return font;
        };
        let moved = |chain: &Chain| -> Chain {
            let (stack, order) = chain;
            let first = chars
                .iter()
                .filter_map(|&c| stack.resolve_char(c).map(|(pos, _)| pos))
                .min()
                .unwrap_or(0)
                .max(css_len);
            let mut order: Vec<usize> = order.clone();
            if let Some(from) = order.iter().position(|&index| index == face)
                && from > first
            {
                let index = order.remove(from);
                order.insert_at(first, index);
            }
            let mut stack = FontStack::new();
            for &index in &order {
                if let Some(entry) = self.faces.get(index) {
                    stack.push(Arc::clone(&entry.data));
                }
            }
            (stack, order)
        };
        let chain = moved(self.stack_for(font, false));
        let cjk_first = match self.css_stack(font) {
            Some(pair) => pair.cjk_first.as_ref().map(moved),
            None => self
                .cjk_stacks
                .as_ref()
                .map(|stacks| moved(&stacks[font.family()])),
        };
        self.cjk_chains.push(CjkChain {
            base: font,
            face,
            chain,
            cjk_first,
        });
        font.with_cjk(id)
    }

    /// Returns the font resource of a face in a style, and makes it on
    /// first use. The core resources keep fixed names: `F1` Arimo, `F2`
    /// Arimo Bold, `F3` and `F4` their oblique forms, `F5` Cousine and `F6`
    /// Cousine with synthetic bold.
    pub(super) fn variant(&mut self, face: usize, font: Font) -> usize {
        let entry = self.faces.get(face);
        let bold = font.bold() && !entry.is_some_and(|f| f.bold);
        let italic = font.italic() && !entry.is_some_and(|f| f.italic || f.no_synthetic_italic);
        if let Some(&(_, known)) = self
            .by_variant
            .iter()
            .find(|&&(k, _)| k == (face, bold, italic))
        {
            return known;
        }
        let name = match (face, bold, italic) {
            (0, false, false) => "F1".to_owned(),
            (1, false, false) => "F2".to_owned(),
            (0, false, true) => "F3".to_owned(),
            (1, false, true) => "F4".to_owned(),
            (2, false, false) => "F5".to_owned(),
            (2, true, false) => "F6".to_owned(),
            _ => {
                self.extra_names += 1;
                weavon_ast::join_text!("F", 6 + self.extra_names)
            }
        };
        self.variants.push(Variant {
            face,
            bold,
            italic,
            name,
        });
        let index = self.variants.len() - 1;
        self.by_variant.push(((face, bold, italic), index));
        index
    }

    /// Places the glyphs of a text in visual order after NFC normalization.
    pub(super) fn place<'a>(
        &self,
        text: &'a str,
        font: Font,
        dir: Direction,
    ) -> (Vec<Placed>, Vec<char>, Cow<'a, str>) {
        self.place_with_cjk_pref(text, font, dir, false)
    }

    /// Returns the fallback chain of `font`. A font with a `font-family`
    /// list that [`Fonts::prepare_stack`] did not prepare takes the chain of
    /// its style.
    pub(super) fn stack_for(&self, font: Font, prefer_cjk: bool) -> &Chain {
        if let Some(chain) = usize::from(font.cjk)
            .checked_sub(1)
            .and_then(|index| self.cjk_chains.get(index))
        {
            return match &chain.cjk_first {
                Some(cjk_first) if prefer_cjk => cjk_first,
                _ => &chain.chain,
            };
        }
        if let Some(pair) = self.css_stack(font) {
            return match &pair.cjk_first {
                Some(cjk_first) if prefer_cjk => cjk_first,
                _ => &pair.normal,
            };
        }
        if prefer_cjk && let Some(cjk) = &self.cjk_stacks {
            &cjk[font.family()]
        } else {
            &self.stacks[font.family()]
        }
    }

    /// Places the glyphs of a text in visual order after NFC normalization,
    /// optionally resolving shared punctuation from CJK fallback faces first.
    pub(super) fn place_with_cjk_pref<'a>(
        &self,
        text: &'a str,
        font: Font,
        dir: Direction,
        prefer_cjk: bool,
    ) -> (Vec<Placed>, Vec<char>, Cow<'a, str>) {
        let norm = normalize_nfc(text);
        let (stack, order) = self.stack_for(font, prefer_cjk);
        self.place_in(norm, stack, order, dir)
    }

    /// Places the glyphs of the NFC text `norm` with the chain `stack`, whose
    /// entries are the face indexes in `order`.
    pub(super) fn place_in<'a>(
        &self,
        norm: Cow<'a, str>,
        stack: &FontStack,
        order: &[usize],
        dir: Direction,
    ) -> (Vec<Placed>, Vec<char>, Cow<'a, str>) {
        let shaped = shape(&norm, stack, dir);
        let primary = order.first().copied().unwrap_or(0);
        let mut placed = Vec::with_capacity(shaped.glyphs.len());
        for glyph in &shaped.glyphs {
            let Some(&face) = order.get(glyph.face) else {
                continue;
            };
            let Some(face_entry) = self.faces.get(face) else {
                continue;
            };
            let scale = face_entry.scale;
            let mut entry = Placed {
                face,
                glyph: glyph.glyph.0,
                advance: 0.0,
                kern: 0.0,
                raw_kern: 0.0,
                scale,
                cluster: glyph.cluster.clone(),
                substitute: false,
                mirrored: glyph.mirrored,
            };
            let data = face_entry.data.face();
            let upem = f64::from(data.units_per_em().max(1));
            if glyph.glyph.0 == 0 {
                // PDF/A forbids `.notdef`. A missing glyph becomes the `?` of
                // the first face or of the core face. A missing control
                // character draws nothing.
                let visible = norm
                    .get(glyph.cluster.clone())
                    .and_then(|s| s.chars().next())
                    .is_some_and(|c| !c.is_control() && !is_format(c));
                let question = [primary, 0].into_iter().find_map(|index| {
                    let face = self.faces.get(index)?.data.face();
                    let question = face.glyph('?')?;
                    let advance =
                        f64::from(face.advance(question)) / f64::from(face.units_per_em().max(1));
                    Some((index, question, advance))
                });
                let Some((index, question, advance)) = question.filter(|_| visible) else {
                    continue;
                };
                entry.face = index;
                entry.glyph = question.0;
                entry.scale = 1.0;
                entry.substitute = true;
                entry.mirrored = false;
                entry.advance = advance;
            } else {
                let raw_adv = f64::from(glyph.advance) / upem;
                let raw_kern = f64::from(glyph.kern) / upem;
                entry.raw_kern = raw_kern;
                if scale == 1.0 {
                    entry.advance = raw_adv;
                    entry.kern = raw_kern;
                } else {
                    entry.advance = raw_adv * scale;
                    entry.kern = raw_kern * scale;
                }
            }
            placed.push(entry);
        }
        (placed, shaped.missing_chars, norm)
    }

    /// Returns `true` when at least one fallback font face is loaded ahead of
    /// the core Latin fonts for CJK-preferred shared punctuation lookup.
    pub(in super::super) fn has_cjk_fallback(&self) -> bool {
        self.cjk_stacks.is_some()
    }

    /// Returns `true` when a face of the fallback chain of `font` has `c`.
    pub(in super::super) fn covers(&self, c: char, font: Font) -> bool {
        self.stack_for(font, false).0.resolve_char(c).is_some()
    }

    /// Returns `(advance_em, gpos_halfwidth_trims, centered_hint)` for `c` in
    /// `font`, querying OpenType `GPOS` `halt`/`palt` first and recording
    /// whether the glyph is centered in its em-box (for Traditional Chinese
    /// fullwidth stops/commas when `GPOS` is absent). Cached per `(font, c)`.
    pub(in super::super) fn char_punct_metrics_with_cjk_pref(
        &mut self,
        c: char,
        font: Font,
        prefer_cjk: bool,
    ) -> Option<PunctMetricsEntry> {
        let prefer = prefer_cjk && self.cjk_stacks.is_some();
        let key = (font, prefer, c);
        if let Some(&cached) = self.box_metrics.get(&key) {
            return cached;
        }
        let (stack, order) = self.stack_for(font, prefer);
        let computed = stack.resolve_char(c).and_then(|(stack_idx, gid)| {
            let face_idx = *order.get(stack_idx)?;
            let face_entry = self.faces.get(face_idx)?;
            let data = face_entry.data.face();
            let upem = f64::from(data.units_per_em().max(1));
            let scale = face_entry.scale;
            let raw_adv = f64::from(data.advance(gid)) / upem;
            let adv = if scale == 1.0 {
                raw_adv
            } else {
                raw_adv * scale
            };
            let gpos_trims = data.punct_halfwidth_adjust(gid).map(|(xp, xa)| {
                let left = (f64::from(-xp) / upem).max(0.0);
                let right = (f64::from(xp.saturating_sub(xa)) / upem).max(0.0);
                if scale == 1.0 {
                    (left, right)
                } else {
                    (left * scale, right * scale)
                }
            });
            let centered_hint = if let Some(rect) = data.bbox(gid) {
                let left = (f64::from(rect.x_min) / upem).max(0.0);
                let right = (raw_adv - f64::from(rect.x_max) / upem).max(0.0);
                left >= 0.22 * raw_adv && right >= 0.22 * raw_adv
            } else {
                let left = (f64::from(data.lsb(gid)) / upem).max(0.0);
                left >= 0.22 * raw_adv && left <= 0.38 * raw_adv
            };
            Some((adv, gpos_trims, centered_hint))
        });
        if self.box_metrics.len() >= 4096 {
            self.box_metrics.clear();
        }
        self.box_metrics.insert(key, computed);
        computed
    }

    /// Returns the OpenType `GPOS` `chws` advance adjustment in em for adjacent
    /// punctuation characters `(a, b)` when both resolve in the same face and
    /// that face defines `chws` for the pair.
    pub(in super::super) fn pair_chws_em(
        &self,
        a: char,
        b: char,
        font: Font,
        prefer_cjk: bool,
    ) -> Option<f64> {
        let prefer = prefer_cjk && self.cjk_stacks.is_some();
        let (stack, order) = self.stack_for(font, prefer);
        let (sa, ga) = stack.resolve_char(a)?;
        let (sb, gb) = stack.resolve_char(b)?;
        if sa != sb {
            return None;
        }
        let face_entry = self.faces.get(*order.get(sa)?)?;
        let data = face_entry.data.face();
        let adj = data.chws_adjust(ga, gb)?;
        Some(f64::from(adj) / f64::from(data.units_per_em().max(1)))
    }

    /// Fast single-character `(face_idx, gid, advance_em)` cache for plain
    /// BMP/non-combining LTR glyphs. Returns `None` for characters that need
    /// NFC composition, complex shaping, RTL mirroring, or fallback `?`. The
    /// advance includes the optical size of the face.
    pub(super) fn resolve_char_fast(
        &mut self,
        c: char,
        font: Font,
        prefer_cjk: bool,
    ) -> Option<(usize, u16, f64)> {
        let cp = u32::from(c);
        if c.is_control()
            || is_format(c)
            || matches!(
                cp,
                0x0300..=0x036F
                    | 0x0590..=0x08FF
                    | 0x1AB0..=0x1AFF
                    | 0x1DC0..=0x1DFF
                    | 0x20D0..=0x20FF
                    | 0x3099..=0x309A
                    | 0xFB1D..=0xFEFF
            )
            || needs_complex_shaper(c).is_some()
        {
            return None;
        }
        let prefer = prefer_cjk && self.cjk_stacks.is_some();
        let key = (font, prefer, c);
        if let Some(&cached) = self.char_fast.get(&key) {
            return cached;
        }
        let mut buf = [0u8; 4];
        let s = c.encode_utf8(&mut buf);
        let computed = if matches!(normalize_nfc(s), Cow::Owned(_)) {
            None
        } else {
            let (stack, order) = self.stack_for(font, prefer);
            stack.resolve_char(c).and_then(|(stack_idx, gid)| {
                let face_idx = *order.get(stack_idx)?;
                let face = self.faces.get(face_idx)?;
                let data = face.data.face();
                let adv = f64::from(data.advance(gid)) / f64::from(data.units_per_em().max(1));
                Some((face_idx, gid.0, adv * face.scale))
            })
        };
        if self.char_fast.len() >= 8192 {
            self.char_fast.clear();
        }
        self.char_fast.insert(key, computed);
        computed
    }

    /// Returns `true` when adjacent characters `(a, b)` in `(font, prefer_cjk)`
    /// have zero pairwise kerning. The check is O(1) when the resolved face
    /// has no `GPOS`/`kern`.
    pub(in super::super) fn pair_has_zero_kern(
        &mut self,
        a: char,
        b: char,
        font: Font,
        prefer_cjk: bool,
    ) -> bool {
        let Some((fa, ga, _)) = self.resolve_char_fast(a, font, prefer_cjk) else {
            return false;
        };
        let Some((fb, gb, _)) = self.resolve_char_fast(b, font, prefer_cjk) else {
            return false;
        };
        if fa != fb {
            return true;
        }
        let Some(face_entry) = self.faces.get(fa) else {
            return false;
        };
        let data = face_entry.data.face();
        if !data.has_kerning() {
            return true;
        }
        data.kern(GlyphId(ga), GlyphId(gb)) == 0
    }

    /// Resolves a single plain LTR character directly to `(variant_idx, gid)`
    /// and records its glyph use without shaping or string formatting. Returns
    /// `None` when the character requires `/ActualText`, synthetic styling,
    /// an optical size, or the general shaping path.
    pub(in super::super) fn resolve_single_glyph_cjk(
        &mut self,
        c: char,
        font: Font,
        prefer_cjk: bool,
    ) -> Option<(usize, u16)> {
        let (face_idx, gid, _) = self.resolve_char_fast(c, font, prefer_cjk)?;
        let face_entry = self
            .faces
            .get_mut(face_idx)
            .filter(|face| face.scale == 1.0)?;
        match face_entry.used.get(&GlyphId(gid)) {
            Some(first) if first.len() != 1 || first.copy_at(0) != c => return None,
            Some(_) => {}
            None => {
                face_entry.used.insert(GlyphId(gid), vec![c]);
            }
        }
        let variant_idx = self.variant(face_idx, font);
        let variant = self.variants.get(variant_idx)?;
        if variant.bold || variant.italic {
            return None;
        }
        Some((variant_idx, gid))
    }

    /// Returns the PDF resource name (e.g. `"F7"`) of a font variant.
    pub(in super::super) fn variant_name(&self, variant_idx: usize) -> Option<&str> {
        self.variants.get(variant_idx).map(|v| v.name.as_str())
    }
}
