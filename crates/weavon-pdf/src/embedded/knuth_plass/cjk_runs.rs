use super::*;
use weavon_ast::SortCold as _;

pub(super) fn mono_edge_class(c: char) -> CjkClass {
    let class = cjk::classify_char(c);
    if class == CjkClass::Other && c.is_ascii_graphic() {
        CjkClass::Alpha
    } else {
        class
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CjkRunBreak {
    Uax14,
    ExplicitHyphen,
    AutoHyphen,
    EmergencyHyphen,
}

/// Computes legal line-break opportunities inside a non-CJK run belonging to a
/// CJK paragraph.
///
/// - Non-hyphen breaks are emitted ONLY where Unicode UAX #14 explicitly allows
///   breaking (e.g. after `/` in URLs or after an explicit `-`).
/// - Automatic hyphenation (with a discretionary `-`) runs Liang patterns on
///   each contiguous alphabetic sub-slice (and CamelCase words inside long
///   identifiers like `TaiwanSemiconductor...2024Roadmap` or
///   `Electroencephalographically_Measured_...`), keeping digit runs intact.
/// - If an alphabetic sub-slice with no Liang opportunities still exceeds
///   `line_width`, emergency hyphenation points are added so the line neither
///   overflows nor breaks without a hyphen.
pub(super) fn cjk_latin_run_breaks(
    run: &str,
    hyph_lang: Option<HyphenLang>,
    allow_auto: bool,
    line_width: f64,
    style_id: StyleId,
    ts: &mut Typeset,
) -> Vec<(usize, CjkRunBreak)> {
    let is_url_or_path =
        run.contains("://") || run.contains("www.") || run.contains(['@', '/', '\\']);
    let mut out: Vec<(usize, CjkRunBreak)> = Vec::new();

    // 1. UAX #14 non-hyphen break opportunities (e.g. after `/`, `-`).
    for opp in weavon_font::line_break_opportunities(run) {
        if opp.offset > 0 && opp.offset < run.len() && !opp.mandatory {
            out.push((opp.offset, CjkRunBreak::Uax14));
        }
    }

    // 2. Liang hyphenation on alphabetic sub-slices inside non-URL runs.
    if allow_auto && !is_url_or_path {
        let mut idx = 0usize;
        let bytes = run.as_bytes();
        while idx < run.len() {
            let Some(ch) = run.get(idx..).and_then(|s| s.chars().next()) else {
                break;
            };
            if !ch.is_alphabetic() {
                idx += ch.len_utf8();
                continue;
            }
            let sub_start = idx;
            while idx < run.len() {
                let Some(c) = run.get(idx..).and_then(|s| s.chars().next()) else {
                    break;
                };
                if !c.is_alphabetic() {
                    break;
                }
                idx += c.len_utf8();
            }
            let sub_end = idx;
            let Some(sub) = run.get(sub_start..sub_end) else {
                continue;
            };
            let char_count = sub.chars().count();
            let has_lower = sub.chars().any(char::is_lowercase);
            if char_count < 5 || !has_lower {
                continue;
            }
            // Split CamelCase identifiers into word segments (`lower -> UPPER`)
            // while avoiding 1-character stubs (e.g. keep `CoWoS` intact).
            let mut seg_starts: Vec<usize> = vec![0];
            let mut prev_lower = false;
            for (off, c) in sub.char_indices() {
                if prev_lower && c.is_ascii_uppercase() && off >= 2 && sub.len() - off >= 2 {
                    let last_start = *seg_starts.last().unwrap_or(&0);
                    if off - last_start >= 2 {
                        seg_starts.push(off);
                    }
                }
                prev_lower = c.is_ascii_lowercase();
            }
            // Merge any trailing 1-char segment back into the previous segment.
            while seg_starts.len() > 1 {
                let last = *seg_starts.last().unwrap_or(&0);
                if sub.get(last..).is_some_and(|tail| tail.chars().count() < 2) {
                    seg_starts.pop();
                } else {
                    break;
                }
            }
            for w_idx in 0..seg_starts.len() {
                let ws = seg_starts[w_idx];
                let we = seg_starts.get(w_idx + 1).copied().unwrap_or(sub.len());
                if ws >= 2 && sub.len() - ws >= 2 {
                    out.push((sub_start + ws, CjkRunBreak::AutoHyphen));
                }
                if let Some(word) = sub.get(ws..we)
                    && word.chars().count() >= 5
                    && word.chars().any(char::is_lowercase)
                {
                    for h in hyphen::opportunities(word, &[], hyph_lang, Hyphens::Auto) {
                        if h > 0 && h < word.len() {
                            out.push((sub_start + ws + h, CjkRunBreak::AutoHyphen));
                        }
                    }
                }
            }
        }
        let _ = bytes;
    }

    // Sort by offset, keeping Uax14 ahead of AutoHyphen on ties.
    let key = |&(off, kind): &(usize, CjkRunBreak)| {
        let rank = match kind {
            CjkRunBreak::Uax14 => 0u8,
            CjkRunBreak::ExplicitHyphen => 1,
            CjkRunBreak::AutoHyphen => 2,
            CjkRunBreak::EmergencyHyphen => 3,
        };
        (off, rank)
    };
    if !out.is_sorted_by_key(key) {
        out.sort_cold_by_key(key);
    }
    out.dedup_by_key(|(off, _)| *off);

    // 3. Emergency hyphenation ONLY if an unbroken alphabetic chunk alone
    // exceeds `line_width` (never breaks inside digit sequences and never
    // inserts a non-hyphen break where UAX #14 forbids one).
    if allow_auto && !is_url_or_path && line_width > 24.0 {
        let mut extra: Vec<(usize, CjkRunBreak)> = Vec::new();
        let mut prev = 0usize;
        let total_breaks = out.len();
        for idx in 0..=total_breaks {
            let next = out.get(idx).map_or(run.len(), |&(o, _)| o);
            if let Some(chunk) = run.get(prev..next)
                && chunk.len() > 8
                && ts.measure(chunk, style_id) > line_width * 0.92
            {
                let mut acc_w = 0.0f64;
                let max_piece = (line_width * 0.45).max(36.0);
                let mut since_break = 0usize;
                let mut prev_ch: Option<char> = None;
                for (rel_off, ch) in chunk.char_indices() {
                    let mut buf = [0u8; 4];
                    let cw = ts.measure(ch.encode_utf8(&mut buf), style_id);
                    if since_break >= 3
                        && acc_w + cw > max_piece
                        && prev_ch.is_some_and(char::is_alphabetic)
                        && ch.is_alphabetic()
                        && chunk.get(rel_off..).is_some_and(|t| t.chars().count() >= 3)
                    {
                        extra.push((prev + rel_off, CjkRunBreak::EmergencyHyphen));
                        acc_w = cw;
                        since_break = 1;
                    } else {
                        acc_w += cw;
                        since_break += 1;
                    }
                    prev_ch = Some(ch);
                }
            }
            prev = next;
        }
        if !extra.is_empty() {
            out.extend(extra);
            out.sort_cold_by_key(|&(off, _)| off);
            out.dedup_by_key(|(off, _)| *off);
        }
    }

    out
}

pub(super) fn emit_cjk_transition(
    items: &mut Vec<KpItem>,
    prev_side: Option<BoundarySide>,
    next_side: BoundarySide,
    pending_space: &mut Option<StyleId>,
    pending_soft: &mut bool,
    config: BreakConfig,
    ts: &mut Typeset,
) {
    if let Some(space_style) = pending_space.take() {
        push_space_glue(items, space_style, ts);
        *pending_soft = false;
        return;
    }
    let Some(prev) = prev_side else {
        *pending_soft = false;
        return;
    };
    let mut trans = cjk::pair_transition(
        prev,
        next_side,
        config.autospace,
        config.spacing_trim,
        config.line_break,
        config.word_break,
    );
    // Honor OpenType `GPOS` `chws` pair adjustments when both glyphs are
    // fullwidth punctuation and the active face defines `chws` for the pair.
    if config.spacing_trim.enabled()
        && prev.class.is_fullwidth_punct()
        && next_side.class.is_fullwidth_punct()
        && let Some(ref mut g) = trans.glue
        && g.kind == CjkGlueKind::PunctCompressed
        && let Some(chws_em) = ts.fonts_mut().pair_chws_em(
            prev.ch,
            next_side.ch,
            super::super::font::Font::REGULAR,
            cjk::is_shared_cjk_punct(prev.ch),
        )
        && chws_em < 0.0
    {
        let em = prev.size.max(next_side.size);
        let desired_trim = (-chws_em * em).clamp(0.0, 0.50 * em);
        let current_trim = (prev.trim + next_side.trim - g.width).max(0.0);
        if (desired_trim - current_trim).abs() > 0.05 {
            g.width = (prev.trim + next_side.trim - desired_trim).max(0.0);
        }
    }
    if !trans.breakable {
        if let Some(g) = trans.glue {
            items.push(KpItem::Penalty {
                width: 0.0,
                penalty: INF_PENALTY,
                flagged: false,
                auto_hyphen: false,
                insert_hyphen: None,
                hyphen_right_prot: 0.0,
            });
            items.push(KpItem::Glue {
                width: g.width,
                stretch: g.stretch,
                shrink: g.shrink,
                kind: GlueKind::Cjk(g.kind),
            });
        } else if *pending_soft && !prev.class.is_cjk() && !next_side.class.is_cjk() {
            let after_hyphen = matches!(prev.ch, '-' | '\u{2010}');
            items.push(KpItem::Penalty {
                width: 0.0,
                penalty: if after_hyphen {
                    EXPLICIT_HYPHEN_PENALTY
                } else {
                    SOFT_PENALTY
                },
                flagged: after_hyphen,
                auto_hyphen: false,
                insert_hyphen: None,
                hyphen_right_prot: 0.0,
            });
        }
    } else if let Some(g) = trans.glue {
        if trans.penalty > 0 {
            items.push(KpItem::Penalty {
                width: 0.0,
                penalty: trans.penalty,
                flagged: false,
                auto_hyphen: false,
                insert_hyphen: None,
                hyphen_right_prot: 0.0,
            });
        }
        items.push(KpItem::Glue {
            width: g.width,
            stretch: g.stretch,
            shrink: g.shrink,
            kind: GlueKind::Cjk(g.kind),
        });
    } else if *pending_soft {
        let after_hyphen = matches!(prev.ch, '-' | '\u{2010}');
        items.push(KpItem::Penalty {
            width: 0.0,
            penalty: if after_hyphen {
                EXPLICIT_HYPHEN_PENALTY
            } else {
                SOFT_PENALTY
            },
            flagged: after_hyphen,
            auto_hyphen: false,
            insert_hyphen: None,
            hyphen_right_prot: 0.0,
        });
    }
    *pending_soft = false;
}
