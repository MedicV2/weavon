use std::ops::Range;
use weavon_ast::slicing::SliceExt as _;

use super::super::font::Font;
use super::super::layout::{ImagePiece, MathPiece, RunStyle};
use super::*;

/// Converts a CJK-bearing `Piece::Break`-free slice into a Knuth–Plass item
/// stream with stretchable/shrinkable inter-character glue (`kanjiskip`),
/// automatic CJK–Latin/digit spacing (`text-autospace`), adjacent fullwidth
/// punctuation compression and line-edge trimming (`text-spacing-trim`), and
/// full CLReq/JLReq/KLReq kinsoku rules across inline boundaries.
pub(super) fn build_items_cjk(
    pieces: &[Piece],
    config: BreakConfig,
    ts: &mut Typeset,
) -> Option<BuiltItems> {
    // Fast linear pre-check so adversarial 100,000-char CJK paragraphs bail
    // out before building an oversized item stream.
    let est_atoms = estimate_cjk_atoms(pieces)?;

    let has_cjk_fallback = ts.fonts_mut().has_cjk_fallback();
    let cap = (est_atoms * 2 + 4).min(MAX_KP_ITEMS + 2);
    let mut stream = CjkItemStream {
        config,
        ts,
        has_cjk_fallback,
        items: Vec::with_capacity(cap),
        anchors: Vec::new(),
        has_rtl: false,
        prev_side: None,
        prev_was_ruby: false,
        pending_space: None,
        pending_soft: false,
    };

    for (piece_idx, piece) in pieces.iter().enumerate() {
        if stream.items.len() > MAX_KP_ITEMS {
            return None;
        }
        match piece {
            Piece::Anchor(id) => stream.anchors.push((stream.items.len(), id.clone())),
            Piece::Space(style) => stream.space(*style),
            Piece::Soft => stream.soft(),
            Piece::Break => {}
            Piece::Text(raw_text, style_id) => {
                stream.text(raw_text, *style_id)?;
                continue;
            }
            Piece::Image(image) => stream.image(image),
            Piece::Math(math) => stream.math(math),
            Piece::Checkbox(kind, style_id) => stream.checkbox(*kind, *style_id),
            Piece::Ruby(ruby) => stream.ruby(ruby, pieces, piece_idx + 1),
            Piece::TocPage(text, style_id, _) => stream.toc_page(text, *style_id),
        }
        if stream.items.len() > MAX_KP_ITEMS {
            return None;
        }
    }

    stream.finish()
}

fn estimate_cjk_atoms(pieces: &[Piece]) -> Option<usize> {
    let mut est_atoms = 0usize;
    for piece in pieces {
        match piece {
            Piece::Text(text, _) => {
                est_atoms += if text.len() <= 4 {
                    1
                } else {
                    text.chars().count()
                };
            }
            Piece::Image(_)
            | Piece::Math(_)
            | Piece::Checkbox(..)
            | Piece::Ruby(_)
            | Piece::TocPage(..) => {
                est_atoms += 1;
            }
            Piece::Space(_) | Piece::Soft | Piece::Break | Piece::Anchor(_) => {}
        }
        if est_atoms * 2 > MAX_KP_ITEMS {
            return None;
        }
    }
    Some(est_atoms)
}

#[derive(Clone, Copy)]
struct AtomStyle {
    id: StyleId,
    size: f64,
    font: Font,
    expandable: bool,
    is_sup_sub: bool,
}

struct CjkItemStream<'t> {
    config: BreakConfig,
    ts: &'t mut Typeset,
    has_cjk_fallback: bool,
    items: Vec<KpItem>,
    anchors: Vec<(usize, String)>,
    has_rtl: bool,
    prev_side: Option<BoundarySide>,
    prev_was_ruby: bool,
    pending_space: Option<StyleId>,
    pending_soft: bool,
}

impl CjkItemStream<'_> {
    fn transition(&mut self, next_side: BoundarySide) {
        emit_cjk_transition(
            &mut self.items,
            self.prev_side,
            next_side,
            &mut self.pending_space,
            &mut self.pending_soft,
            self.config,
            self.ts,
        );
    }

    fn space(&mut self, style: StyleId) {
        if self.prev_side.is_some() && self.pending_space.is_none() {
            self.pending_space = Some(style);
            self.pending_soft = false;
        }
    }

    fn soft(&mut self) {
        if self.prev_side.is_some() && self.pending_space.is_none() {
            self.pending_soft = true;
        }
    }

    fn text(&mut self, raw_text: &str, style_id: StyleId) -> Option<()> {
        // Fast zero-allocation path for single-character CJK atoms
        // (the common case after `words()` splits CJK text at UAX #14
        // break points): skips `strip_soft_hyphens`, `RunStyle::clone`,
        // and `grapheme_clusters`.
        if self.try_push_cjk_atom_fast(raw_text, style_id) {
            return Some(());
        }

        let (clean, soft_offsets) = hyphen::strip_soft_hyphens(raw_text);
        if clean.is_empty() {
            return Some(());
        }
        self.prev_was_ruby = false;
        if clean.chars().any(is_rtl) {
            self.has_rtl = true;
        }
        let style = self.ts.style(style_id).clone();
        let atom_style = AtomStyle {
            id: style_id,
            size: style.font_size(),
            font: style.font(),
            expandable: !style.mono,
            is_sup_sub: style.rise.abs() > 0.05 && style.scale < 0.85,
        };

        if style.mono && !cjk::has_cjk(&clean) {
            self.push_mono_text(&clean, atom_style);
            return Some(());
        }

        // Walk grapheme clusters, splitting CJK atoms individually and
        // keeping contiguous non-CJK words intact for Latin hyphenation.
        let clusters = grapheme_clusters(&clean);
        let mut ci = 0usize;
        while ci < clusters.len() {
            if self.items.len() > MAX_KP_ITEMS {
                return None;
            }
            let cluster = clusters.copy_at(ci);
            let first_ch = cluster.chars().next().unwrap_or(' ');
            let is_latin_apostrophe = first_ch == '’'
                && ci > 0
                && ci + 1 < clusters.len()
                && clusters
                    .copy_at(ci - 1)
                    .chars()
                    .last()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
                && clusters
                    .copy_at(ci + 1)
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric());
            if cjk::is_cjk_atom(first_ch) && !is_latin_apostrophe {
                self.push_cjk_atom(cluster, first_ch, atom_style);
                ci += 1;
            } else {
                let run_start_ptr = cluster.as_ptr() as usize;
                let base_ptr = clean.as_ptr() as usize;
                let run_byte_start = run_start_ptr.saturating_sub(base_ptr);
                let mut run_byte_end = run_byte_start + cluster.len();
                ci += 1;
                while ci < clusters.len() {
                    let next_c = clusters.at(ci).chars().next().unwrap_or(' ');
                    let next_is_latin_apos = next_c == '’'
                        && ci + 1 < clusters.len()
                        && clusters
                            .copy_at(ci - 1)
                            .chars()
                            .last()
                            .is_some_and(|c| c.is_ascii_alphanumeric())
                        && clusters
                            .copy_at(ci + 1)
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphanumeric());
                    if cjk::is_cjk_atom(next_c) && !next_is_latin_apos {
                        break;
                    }
                    run_byte_end += clusters.at(ci).len();
                    ci += 1;
                }
                let run = clean.get(run_byte_start..run_byte_end).unwrap_or("");
                if run.is_empty() {
                    continue;
                }
                self.push_latin_run(
                    run,
                    run_byte_start..run_byte_end,
                    &soft_offsets,
                    &style,
                    atom_style,
                )?;
            }
        }
        (self.items.len() <= MAX_KP_ITEMS).then_some(())
    }

    fn try_push_cjk_atom_fast(&mut self, raw_text: &str, style_id: StyleId) -> bool {
        let mut fast_chars = raw_text.chars();
        if let (Some(first_ch), None) = (fast_chars.next(), fast_chars.next())
            && first_ch != '\u{00AD}'
            && first_ch != '’'
            && cjk::is_cjk_atom(first_ch)
            && !is_rtl(first_ch)
        {
            self.prev_was_ruby = false;
            let atom_style = {
                let st = self.ts.style(style_id);
                AtomStyle {
                    id: style_id,
                    size: st.font_size(),
                    font: st.font(),
                    expandable: !st.mono,
                    is_sup_sub: st.rise.abs() > 0.05 && st.scale < 0.85,
                }
            };
            self.push_cjk_atom(raw_text, first_ch, atom_style);
            return true;
        }
        false
    }

    fn push_cjk_atom(&mut self, atom: &str, first_ch: char, style: AtomStyle) {
        let class = cjk::classify_char(first_ch);
        let mut pm = if atom.chars().count() == 1 && class.is_fullwidth_punct() {
            cjk::measure_punct(
                first_ch,
                class,
                style.font,
                style.size,
                self.config.spacing_trim,
                self.ts.fonts_mut(),
            )
        } else {
            let w = self.ts.measure_prefer_cjk(atom, style.id);
            PunctMetrics {
                raw_width: w,
                left_trim: 0.0,
                right_trim: 0.0,
            }
        };
        if self.prev_side.is_none()
            && pm.left_trim > 0.0
            && !self.config.spacing_trim.trims_para_start()
        {
            pm.left_trim = 0.0;
        }
        self.transition(BoundarySide {
            ch: first_ch,
            class,
            trim: pm.left_trim,
            size: style.size,
            is_sup_sub: style.is_sup_sub,
        });
        let ink_w = pm.ink_width();
        self.items.push(KpItem::Box {
            width: ink_w,
            expandable_width: if style.expandable { ink_w } else { 0.0 },
            payload: BoxPayload::Text {
                text: atom.to_owned(),
                style: style.id,
                expandable: style.expandable,
                left_prot: 0.0,
                right_prot: 0.0,
                raw_width: pm.raw_width,
                lead_shift: -pm.left_trim,
                prefer_cjk_font: self.has_cjk_fallback,
            },
        });
        self.prev_side = Some(BoundarySide {
            ch: first_ch,
            class,
            trim: pm.right_trim,
            size: style.size,
            is_sup_sub: style.is_sup_sub,
        });
    }

    fn push_mono_text(&mut self, clean: &str, style: AtomStyle) {
        let first_ch = clean.chars().next().unwrap_or(' ');
        let last_ch = clean.chars().next_back().unwrap_or(' ');
        let first_class = mono_edge_class(first_ch);
        let last_class = mono_edge_class(last_ch);
        self.transition(BoundarySide {
            ch: first_ch,
            class: first_class,
            trim: 0.0,
            size: style.size,
            is_sup_sub: style.is_sup_sub,
        });
        push_text_box(&mut self.items, clean, style.id, style.expandable, self.ts);
        self.prev_side = Some(BoundarySide {
            ch: last_ch,
            class: last_class,
            trim: 0.0,
            size: style.size,
            is_sup_sub: style.is_sup_sub,
        });
    }

    fn push_latin_run(
        &mut self,
        run: &str,
        run_bytes: Range<usize>,
        soft_offsets: &[usize],
        run_style: &RunStyle,
        style: AtomStyle,
    ) -> Option<()> {
        let r_first = run.chars().next().unwrap_or(' ');
        let r_last = run.chars().next_back().unwrap_or(' ');
        let r_first_class = if run_style.mono {
            mono_edge_class(r_first)
        } else {
            cjk::classify_char(r_first)
        };
        let r_last_class = if run_style.mono {
            mono_edge_class(r_last)
        } else {
            cjk::classify_char(r_last)
        };
        self.transition(BoundarySide {
            ch: r_first,
            class: r_first_class,
            trim: 0.0,
            size: style.size,
            is_sup_sub: style.is_sup_sub,
        });

        let run_breaks = self.latin_run_breaks(run, run_bytes, soft_offsets, run_style, style.id);
        let needs_hyphen_w = run_breaks.iter().any(|(_, kind)| {
            matches!(
                kind,
                CjkRunBreak::ExplicitHyphen
                    | CjkRunBreak::AutoHyphen
                    | CjkRunBreak::EmergencyHyphen
            )
        });
        let hyphen_w = if needs_hyphen_w {
            self.ts.measure("-", style.id)
        } else {
            0.0
        };
        let hyphen_rp = hyphen_w * right_protrusion_factor('-');
        let mut prev_off = 0usize;
        for (offset, kind) in run_breaks {
            if offset <= prev_off || offset >= run.len() || !run.is_char_boundary(offset) {
                continue;
            }
            push_text_box(
                &mut self.items,
                run.get(prev_off..offset).unwrap_or(""),
                style.id,
                style.expandable,
                self.ts,
            );
            self.items
                .push(run_break_penalty(kind, hyphen_w, hyphen_rp, style.id));
            if self.items.len() > MAX_KP_ITEMS {
                return None;
            }
            prev_off = offset;
        }
        push_text_box(
            &mut self.items,
            run.get(prev_off..).unwrap_or(""),
            style.id,
            style.expandable,
            self.ts,
        );
        self.prev_side = Some(BoundarySide {
            ch: r_last,
            class: r_last_class,
            trim: 0.0,
            size: style.size,
            is_sup_sub: style.is_sup_sub,
        });
        Some(())
    }

    fn latin_run_breaks(
        &mut self,
        run: &str,
        run_bytes: Range<usize>,
        soft_offsets: &[usize],
        run_style: &RunStyle,
        style_id: StyleId,
    ) -> Vec<(usize, CjkRunBreak)> {
        // Apply soft-hyphen, UAX #14 non-hyphen breaks, or
        // automatic Liang hyphenation to Latin runs inside
        // mixed CJK paragraphs (including long identifiers and
        // URLs). Never emit a non-hyphen break except where
        // UAX #14 permits one.
        let rel_soft: Vec<usize> = soft_offsets
            .iter()
            .copied()
            .filter(|&o| o > run_bytes.start && o < run_bytes.end)
            .map(|o| o - run_bytes.start)
            .collect();
        let config = self.config;
        let allow_auto = config.hyphens == Hyphens::Auto
            && !run_style.mono
            && !run_style.caps
            && run_style.scale >= 0.85
            && rel_soft.is_empty();
        let hyph_lang = config.lang.or(Some(HyphenLang::EnUs));
        if !rel_soft.is_empty() {
            if config.hyphens == Hyphens::None {
                Vec::new()
            } else {
                rel_soft
                    .into_iter()
                    .map(|o| (o, CjkRunBreak::ExplicitHyphen))
                    .collect()
            }
        } else {
            cjk_latin_run_breaks(run, hyph_lang, allow_auto, config.width, style_id, self.ts)
        }
    }

    fn image(&mut self, image: &ImagePiece) {
        self.prev_was_ruby = false;
        let size = self.ts.style(image.style).font_size();
        self.transition(BoundarySide {
            ch: '\u{FFFC}',
            class: CjkClass::Other,
            trim: 0.0,
            size,
            is_sup_sub: false,
        });
        let (w, h) = fit(
            (image.width, image.height),
            self.config.width,
            image.inline_cap(),
        );
        self.items.push(KpItem::Box {
            width: w,
            expandable_width: 0.0,
            payload: BoxPayload::Image {
                index: image.index,
                height: h,
                alt: image.alt.clone(),
                style: image.style,
                align: image.align,
                baseline: image.baseline_at(h),
            },
        });
        self.prev_side = Some(BoundarySide {
            ch: '\u{FFFC}',
            class: CjkClass::Other,
            trim: 0.0,
            size,
            is_sup_sub: false,
        });
    }

    fn math(&mut self, math: &MathPiece) {
        self.prev_was_ruby = false;
        let size = self.ts.style(math.style).font_size();
        let side = BoundarySide {
            ch: 'x',
            class: CjkClass::Alpha,
            trim: 0.0,
            size,
            is_sup_sub: false,
        };
        self.transition(side);
        self.items.push(KpItem::Box {
            width: math.width,
            expandable_width: 0.0,
            payload: BoxPayload::Math(*math),
        });
        self.prev_side = Some(side);
    }

    fn checkbox(&mut self, kind: Checkbox, style_id: StyleId) {
        self.prev_was_ruby = false;
        let size = self.ts.style(style_id).font_size();
        let side = BoundarySide {
            ch: '\u{2610}',
            class: CjkClass::Other,
            trim: 0.0,
            size,
            is_sup_sub: false,
        };
        self.transition(side);
        self.items.push(KpItem::Box {
            width: Checkbox::advance(size),
            expandable_width: 0.0,
            payload: BoxPayload::Checkbox(kind, style_id),
        });
        self.prev_side = Some(side);
    }

    fn ruby(&mut self, ruby: &RubyPiece, pieces: &[Piece], next_idx: usize) {
        let size = self.ts.style(ruby.style).font_size();
        let first_ch = ruby.base.chars().next().unwrap_or('漢');
        let last_ch = ruby.base.chars().next_back().unwrap_or('漢');
        // JLReq §3.3.3: ruby wider than its base may overhang adjacent
        // kana or fullwidth punctuation by up to half the ruby size,
        // but never into kanji, another ruby box, or Latin text.
        let mut adj_ruby = ruby.clone();
        let max_oh = adj_ruby.ruby_size * 0.5;
        let half_excess = ((adj_ruby.ruby_width - adj_ruby.base_width) * 0.5).max(0.0);
        if half_excess > 1e-4 {
            let left_ok = !self.prev_was_ruby
                && self.pending_space.is_none()
                && self
                    .prev_side
                    .is_some_and(|p| cjk::allows_ruby_overhang(p.ch));
            let right_ok =
                peek_next_piece_char(pieces, next_idx).is_some_and(cjk::allows_ruby_overhang);
            if left_ok {
                adj_ruby.left_overhang = half_excess.min(max_oh);
            }
            if right_ok {
                adj_ruby.right_overhang = half_excess.min(max_oh);
            }
            adj_ruby.width =
                (adj_ruby.ruby_width - adj_ruby.left_overhang - adj_ruby.right_overhang)
                    .max(adj_ruby.base_width);
        }
        self.transition(BoundarySide {
            ch: first_ch,
            class: CjkClass::Ideograph,
            trim: 0.0,
            size,
            is_sup_sub: false,
        });
        let eff_width = adj_ruby.width;
        self.items.push(KpItem::Box {
            width: eff_width,
            expandable_width: 0.0,
            payload: BoxPayload::Ruby(adj_ruby),
        });
        self.prev_side = Some(BoundarySide {
            ch: last_ch,
            class: CjkClass::Ideograph,
            trim: 0.0,
            size,
            is_sup_sub: false,
        });
        self.prev_was_ruby = true;
    }

    fn toc_page(&mut self, text: &str, style_id: StyleId) {
        self.prev_was_ruby = false;
        let size = self.ts.style(style_id).font_size();
        let side = BoundarySide {
            ch: '0',
            class: CjkClass::Numeric,
            trim: 0.0,
            size,
            is_sup_sub: false,
        };
        self.transition(side);
        let expandable = !self.ts.style(style_id).mono;
        push_text_box(&mut self.items, text, style_id, expandable, self.ts);
        self.prev_side = Some(side);
    }

    fn finish(self) -> Option<BuiltItems> {
        let CjkItemStream {
            mut items,
            anchors,
            has_rtl,
            ..
        } = self;
        while matches!(
            items.last(),
            Some(KpItem::Glue { .. } | KpItem::Penalty { .. })
        ) {
            items.pop();
        }
        if items.is_empty() {
            return Some(BuiltItems {
                items,
                anchors,
                has_rtl,
                has_cjk_items: true,
            });
        }

        items.push(KpItem::Glue {
            width: 0.0,
            stretch: INF_STRETCH,
            shrink: 0.0,
            kind: GlueKind::Finishing,
        });
        items.push(KpItem::Penalty {
            width: 0.0,
            penalty: NEG_INF_PENALTY,
            flagged: false,
            auto_hyphen: false,
            insert_hyphen: None,
            hyphen_right_prot: 0.0,
        });
        if items.len() > MAX_KP_ITEMS {
            return None;
        }

        Some(BuiltItems {
            items,
            anchors,
            has_rtl,
            has_cjk_items: true,
        })
    }
}

fn run_break_penalty(
    kind: CjkRunBreak,
    hyphen_w: f64,
    hyphen_rp: f64,
    style_id: StyleId,
) -> KpItem {
    match kind {
        CjkRunBreak::Uax14 => KpItem::Penalty {
            width: 0.0,
            penalty: 30,
            flagged: false,
            auto_hyphen: false,
            insert_hyphen: None,
            hyphen_right_prot: 0.0,
        },
        CjkRunBreak::ExplicitHyphen => KpItem::Penalty {
            width: hyphen_w,
            penalty: HYPHEN_PENALTY,
            flagged: true,
            auto_hyphen: false,
            insert_hyphen: Some(style_id),
            hyphen_right_prot: hyphen_rp,
        },
        CjkRunBreak::AutoHyphen => KpItem::Penalty {
            width: hyphen_w,
            penalty: HYPHEN_PENALTY,
            flagged: true,
            auto_hyphen: true,
            insert_hyphen: Some(style_id),
            hyphen_right_prot: hyphen_rp,
        },
        CjkRunBreak::EmergencyHyphen => KpItem::Penalty {
            width: hyphen_w,
            penalty: HYPHEN_PENALTY + 200,
            flagged: true,
            auto_hyphen: true,
            insert_hyphen: Some(style_id),
            hyphen_right_prot: hyphen_rp,
        },
    }
}
