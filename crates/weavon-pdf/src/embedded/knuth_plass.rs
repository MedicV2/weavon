//! Knuth–Plass paragraph-wide optimal line breaking and microtypography.
//!
//! Implements the box/glue/penalty dynamic-programming algorithm of Knuth and
//! Plass (*Breaking Paragraphs into Lines*, 1981) integrated with:
//! - Language-aware Liang/Knuth hyphenation ([`super::hyphen`]) as flagged
//!   discretionary penalties (`penalty = 50`).
//! - Multi-pass tolerance & emergency stretch (tight pass without automatic
//!   hyphenation, hyphenated passes, emergency stretch pass, and clean
//!   fallback to greedy UAX #14 wrapping when no feasible break sequence exists).
//! - Optical margin alignment (character protrusion / hanging punctuation).
//! - Full justification with bounded subtle horizontal glyph expansion
//!   (`Tz` strictly clamped to `98.0..=102.0`, ±2% max).

use weavon_font::{LineBreakStrictness, WordBreak};

use super::cjk::{
    self, BoundarySide, CjkClass, CjkGlueKind, PunctMetrics, TextAutospace, TextSpacingTrim,
};
use super::hyphen::{self, HyphenLang, Hyphens};
use super::image::fit;
use super::layout::{
    Align, Checkbox, Line, Piece, RubyPiece, Seg, SegBox, SegImage, StyleId, Typeset,
    grapheme_clusters, is_rtl, wrap_with_soft_hyphens,
};

mod cjk_items;
mod cjk_lines;
mod cjk_runs;
mod items;
mod lines;
mod solve;

use cjk_items::build_items_cjk;
use cjk_lines::build_lines_cjk;
use cjk_runs::{CjkRunBreak, cjk_latin_run_breaks, emit_cjk_transition, mono_edge_class};
use items::{BuiltItems, build_items, peek_next_piece_char, push_space_glue, push_text_box};
use lines::{build_lines, payload_to_seg_take};
use solve::{line_left_protrusion, line_right_protrusion, solve_dp};

/// Penalty representing an impossible break (`+infinity`).
const INF_PENALTY: i32 = 10_000;
/// Penalty representing a forced break (`-infinity`).
const NEG_INF_PENALTY: i32 = -10_000;
/// Penalty for breaking at an automatic or soft hyphen.
const HYPHEN_PENALTY: i32 = 50;
/// Penalty for breaking after an explicit hyphen (`well-known`).
const EXPLICIT_HYPHEN_PENALTY: i32 = 50;
/// Penalty for breaking at a non-hyphen UAX #14 opportunity (e.g. `/` or CJK).
const SOFT_PENALTY: i32 = 10;
/// Infinite finishing stretchability for the last line of a paragraph.
const INF_STRETCH: f64 = 1.0e7;
/// Sentinel ratio when a line is infeasible.
const INF_RATIO: f64 = 1.0e6;
/// Base line penalty `l` in Knuth–Plass demerits `(l + b)^2`.
const LINE_PENALTY: f64 = 10.0;
/// Extra demerits for two consecutive flagged (hyphenated) lines.
const FLAGGED_DEMERITS: f64 = 3_000.0;
/// Extra demerits for adjacent lines whose fitness classes differ by > 1.
const FITNESS_DEMERITS: f64 = 3_000.0;
/// Maximum horizontal glyph expansion/compression ratio (±2%, i.e. `Tz` in 98..=102).
const MAX_EXPANSION: f64 = 0.02;
/// Minimum `Tz` percentage allowed by microtypography.
pub(super) const MIN_TZ: f64 = 98.0;
/// Maximum `Tz` percentage allowed by microtypography.
pub(super) const MAX_TZ: f64 = 102.0;
/// Hard cap on item stream length for Knuth–Plass before falling back to greedy
/// wrapping, ensuring adversarial paragraphs stay strictly linear.
const MAX_KP_ITEMS: usize = 16_384;
/// Hard cap on active-node inner-loop evaluations across all passes of one
/// paragraph before aborting and falling back to greedy wrapping.
const MAX_KP_WORK_BUDGET: usize = 250_000;

/// Configuration for breaking a prose paragraph into lines.
#[derive(Clone, Copy, Debug)]
pub(super) struct BreakConfig {
    /// Available line width in points.
    pub(super) width: f64,
    /// Paragraph base font size in points.
    pub(super) base_size: f64,
    /// Target horizontal alignment.
    pub(super) align: Align,
    /// Hyphenation mode (`None`, `Manual`, `Auto`).
    pub(super) hyphens: Hyphens,
    /// Document hyphenation language (from BCP-47 `lang`).
    pub(super) lang: Option<HyphenLang>,
    /// Enable optical margin alignment (hanging punctuation).
    pub(super) protrusion: bool,
    /// Enable bounded horizontal glyph expansion (`Tz` in `98.0..=102.0`).
    pub(super) expansion: bool,
    /// Maximum left protrusion permitted by available physical left page margin.
    pub(super) max_left_protrusion: f64,
    /// Maximum right protrusion permitted by available physical right page margin.
    pub(super) max_right_protrusion: f64,
    /// Automatic CJK–Latin and CJK–digit spacing policy (`text-autospace`).
    pub(super) autospace: TextAutospace,
    /// Fullwidth CJK punctuation compression and line-edge trimming (`text-spacing-trim`).
    pub(super) spacing_trim: TextSpacingTrim,
    /// CJK kinsoku strictness (`line-break`).
    pub(super) line_break: LineBreakStrictness,
    /// CJK / Hangul word-breaking mode (`word-break`).
    pub(super) word_break: WordBreak,
    /// First-line paragraph indentation in points (`text-indent`).
    pub(super) text_indent: f64,
}

/// Returns the right-margin protrusion factor (fraction of the character's
/// advance width that may hang into the right margin).
pub(super) fn right_protrusion_factor(ch: char) -> f64 {
    match ch {
        '-' | '\u{2010}' | '\u{00AD}' => 0.65,
        '.' | ',' => 0.60,
        '\'' | '\u{2019}' => 0.55,
        '"' | '\u{201D}' | '\u{00BB}' => 0.50,
        ';' | ':' => 0.40,
        ')' | ']' | '\u{2013}' | '\u{2014}' => 0.25,
        '!' | '?' => 0.15,
        _ => 0.0,
    }
}

/// Returns the left-margin protrusion factor (fraction of the character's
/// advance width that may hang into the left margin).
pub(super) fn left_protrusion_factor(ch: char) -> f64 {
    match ch {
        '\'' | '\u{2018}' => 0.55,
        '"' | '\u{201C}' | '\u{00AB}' => 0.50,
        '(' | '[' => 0.25,
        _ => 0.0,
    }
}

/// One box fragment owned by the Knuth–Plass item stream.
enum BoxPayload {
    Text {
        text: String,
        style: StyleId,
        expandable: bool,
        left_prot: f64,
        right_prot: f64,
        /// Natural font advance width in points (equals box width unless trimmed).
        raw_width: f64,
        /// Visual x-origin offset in points (negative when leading punctuation
        /// side-bearing is trimmed).
        lead_shift: f64,
        /// `true` for CJK atoms so shared marks (`——`, `……`, `“”`, `‘’`, `·`)
        /// resolve from CJK fallback faces ahead of Latin primary faces.
        prefer_cjk_font: bool,
    },
    Image {
        index: usize,
        height: f64,
        alt: super::layout::ImageAlt,
        style: StyleId,
        align: Option<super::css::VerticalAlign>,
        /// The baseline that the image states for itself, scaled to `height`.
        baseline: Option<f64>,
    },
    Math(super::layout::MathPiece),
    Checkbox(Checkbox, StyleId),
    Ruby(RubyPiece),
}

/// Classification of one [`KpItem::Glue`] for line construction and
/// priority-tiered CJK justification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GlueKind {
    /// Normal inter-word space drawing `" "` in `StyleId`.
    WordSpace(StyleId),
    /// Paragraph finishing glue (0 + inf - 0).
    Finishing,
    /// CJK inter-character, autospace, or punctuation spacing glue.
    Cjk(CjkGlueKind),
}

/// One item in the Knuth–Plass box/glue/penalty stream.
enum KpItem {
    Box {
        width: f64,
        expandable_width: f64,
        payload: BoxPayload,
    },
    Glue {
        width: f64,
        stretch: f64,
        shrink: f64,
        kind: GlueKind,
    },
    Penalty {
        width: f64,
        penalty: i32,
        flagged: bool,
        /// When `true`, this penalty came from automatic pattern hyphenation
        /// and is disabled during the tight no-hyphenation Pass 1.
        auto_hyphen: bool,
        /// If taken, append a hyphen in this style at the end of the line.
        insert_hyphen: Option<StyleId>,
        /// Right protrusion of the inserted hyphen (points).
        hyphen_right_prot: f64,
    },
}

/// Prefix sums up to (excluding) each item index, plus O(1) box navigation.
struct Prefix {
    w: Vec<f64>,
    y: Vec<f64>,
    z: Vec<f64>,
    exp: Vec<f64>,
    /// Index of the first `KpItem::Box` at or after index `i` (or `items.len()`).
    next_box: Vec<usize>,
    /// Index of the last `KpItem::Box` strictly before index `i` (or `None`).
    prev_box: Vec<Option<usize>>,
}

impl Prefix {
    fn build(items: &[KpItem]) -> Self {
        let n = items.len();
        let mut w = Vec::with_capacity(n + 1);
        let mut y = Vec::with_capacity(n + 1);
        let mut z = Vec::with_capacity(n + 1);
        let mut exp = Vec::with_capacity(n + 1);
        let mut prev_box = Vec::with_capacity(n + 1);
        let (mut cw, mut cy, mut cz, mut ce) = (0.0, 0.0, 0.0, 0.0);
        let mut last_box: Option<usize> = None;
        w.push(0.0);
        y.push(0.0);
        z.push(0.0);
        exp.push(0.0);
        prev_box.push(None);
        for (idx, item) in items.iter().enumerate() {
            match *item {
                KpItem::Box {
                    width,
                    expandable_width,
                    ..
                } => {
                    cw += width;
                    ce += expandable_width;
                    last_box = Some(idx);
                }
                KpItem::Glue {
                    width,
                    stretch,
                    shrink,
                    ..
                } => {
                    cw += width;
                    cy += stretch;
                    cz += shrink;
                }
                KpItem::Penalty { .. } => {}
            }
            w.push(cw);
            y.push(cy);
            z.push(cz);
            exp.push(ce);
            prev_box.push(last_box);
        }
        let mut next_box = vec![n; n + 1];
        let mut next = n;
        for idx in (0..n).rev() {
            if matches!(items.get(idx), Some(KpItem::Box { .. })) {
                next = idx;
            }
            if let Some(slot) = next_box.get_mut(idx) {
                *slot = next;
            }
        }
        Self {
            w,
            y,
            z,
            exp,
            next_box,
            prev_box,
        }
    }
}

/// A DP node representing an optimal break at `pos`.
#[derive(Clone, Copy)]
struct Node {
    /// Index in `items` where this line ended (`0` for the virtual start node).
    pos: usize,
    /// First non-discardable item index on the next line after `pos`.
    next_start: usize,
    /// Cached prefix sums at `next_start` to keep the DP inner loop hot.
    start_w: f64,
    start_y: f64,
    start_z: f64,
    start_exp: f64,
    /// Left protrusion (in points) of the line starting at `next_start`.
    next_left_prot: f64,
    /// Fitness class (`0..=3`) of the line ending at `pos`.
    fitness: u8,
    /// Whether the break at `pos` was flagged (hyphenated).
    flagged: bool,
    /// Minimum total demerits from paragraph start up to `pos`.
    demerits: f64,
    /// Parent node index in the node pool (`None` for root).
    prev: Option<usize>,
    /// Line index (1-based for real breaks, 0 for root).
    line_no: usize,
}

/// Returns `true` when `pieces` contains any unambiguous CJK character,
/// fullwidth CJK punctuation, or ruby annotation.
pub(super) fn pieces_have_cjk(pieces: &[Piece]) -> bool {
    pieces.iter().any(|piece| match piece {
        Piece::Text(text, _) | Piece::TocPage(text, _, _) => cjk::has_cjk(text),
        Piece::Ruby(_) => true,
        _ => false,
    })
}

/// Measures the natural (single-line) and minimum (widest indivisible run)
/// widths of a table cell's pieces, applying CJK autospace, punctuation
/// compression, line-edge trimming, and kinsoku boundaries when CJK text is
/// present.
pub(super) fn measure_cell_bounds(
    pieces: &[Piece],
    config: BreakConfig,
    ts: &mut Typeset,
) -> (f64, f64) {
    if !pieces_have_cjk(pieces) {
        let lines = super::layout::wrap(pieces, f64::INFINITY, ts);
        let natural = lines.iter().map(|line| line.width).fold(0.0, f64::max);
        let minimum = super::layout::widest_word(pieces, ts);
        return (natural, minimum);
    }
    let mut max_natural = 0.0f64;
    let mut max_minimum = 0.0f64;
    let mut start = 0usize;
    for (idx, piece) in pieces.iter().enumerate() {
        if matches!(piece, Piece::Break) {
            let sub = pieces.get(start..idx).unwrap_or_default();
            let (nat, min_w) = measure_cjk_subparagraph_bounds(sub, config, ts);
            max_natural = max_natural.max(nat);
            max_minimum = max_minimum.max(min_w);
            start = idx + 1;
        }
    }
    let tail = pieces.get(start..).unwrap_or_default();
    if !tail.is_empty() {
        let (nat, min_w) = measure_cjk_subparagraph_bounds(tail, config, ts);
        max_natural = max_natural.max(nat);
        max_minimum = max_minimum.max(min_w);
    }
    (max_natural, max_minimum)
}

fn measure_cjk_subparagraph_bounds(
    pieces: &[Piece],
    config: BreakConfig,
    ts: &mut Typeset,
) -> (f64, f64) {
    if let Some(BuiltItems { items, .. }) = build_items_cjk(pieces, config, ts) {
        // Trim finishing glue + forced break penalty when measuring natural width.
        let content_end = items.len().saturating_sub(2);
        let slice = items.get(..content_end).unwrap_or_default();
        let mut natural = 0.0f64;
        let mut max_run = 0.0f64;
        let mut cur_run = 0.0f64;
        for (idx, item) in slice.iter().enumerate() {
            match *item {
                KpItem::Box { width, .. } => {
                    natural += width;
                    cur_run += width;
                }
                KpItem::Glue { width, .. } => {
                    natural += width;
                    let legal_break =
                        idx > 0 && matches!(slice.get(idx - 1), Some(KpItem::Box { .. }));
                    if legal_break {
                        max_run = max_run.max(cur_run);
                        cur_run = 0.0;
                    } else {
                        cur_run += width;
                    }
                }
                KpItem::Penalty { penalty, .. } => {
                    if penalty < INF_PENALTY {
                        max_run = max_run.max(cur_run);
                        cur_run = 0.0;
                    }
                }
            }
        }
        let mut minimum = max_run.max(cur_run);
        // Keep short CJK labels (<= 3.2 em, e.g. 2–3 character row/column
        // headers like "华东区") unbroken whenever the table has room, instead
        // of starving them to a 1-character minimum against spanned prose rows.
        if natural > 0.0 && natural <= config.base_size * 3.2 {
            minimum = minimum.max(natural);
        }
        return (natural, minimum);
    }
    let lines = super::layout::wrap(pieces, f64::INFINITY, ts);
    let natural = lines.iter().map(|line| line.width).fold(0.0, f64::max);
    let minimum = super::layout::widest_word(pieces, ts);
    (natural, minimum)
}

/// Wraps a paragraph's `pieces` using Knuth–Plass optimal line breaking,
/// hyphenation, and microtypography. Falls back cleanly to greedy UAX #14
/// wrapping if any sub-paragraph cannot be feasibly broken (for example, an
/// unbreakable URL wider than `config.width`).
pub(super) fn break_paragraph(
    pieces: &[Piece],
    config: BreakConfig,
    ts: &mut Typeset,
) -> Vec<Line> {
    let allow_soft_hyphens = config.hyphens != Hyphens::None;
    if !config.width.is_finite() || config.width <= 0.0 {
        return wrap_with_soft_hyphens(pieces, config.width, allow_soft_hyphens, ts);
    }

    // Clamp first-line indentation safely so narrow columns never collapse.
    let clamped_indent = if config.text_indent.is_finite() {
        config
            .text_indent
            .max(-config.width)
            .min(config.width * 0.45)
    } else {
        0.0
    };

    // In degenerate ultra-narrow columns (< 6 em, e.g. 36pt clamped columns),
    // avoid justifying or automatically chopping short words; keep ragged-left
    // breaking while still honoring explicit soft hyphens.
    let config = if config.width < 6.0 * config.base_size {
        BreakConfig {
            align: if config.align == Align::Justify {
                Align::Left
            } else {
                config.align
            },
            hyphens: match config.hyphens {
                Hyphens::Auto => Hyphens::Manual,
                other => other,
            },
            protrusion: false,
            expansion: false,
            text_indent: clamped_indent,
            ..config
        }
    } else {
        BreakConfig {
            text_indent: clamped_indent,
            ..config
        }
    };

    let mut work_budget = MAX_KP_WORK_BUDGET;
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut is_first_sub = true;
    for (idx, piece) in pieces.iter().enumerate() {
        if matches!(piece, Piece::Break) {
            let sub = pieces.get(start..idx).unwrap_or_default();
            let sub_cfg = if is_first_sub {
                config
            } else {
                BreakConfig {
                    text_indent: 0.0,
                    ..config
                }
            };
            let mut sub_lines = break_subparagraph(sub, sub_cfg, &mut work_budget, ts);
            if sub_lines.is_empty() {
                sub_lines.push(Line::default());
            }
            if let Some(last) = sub_lines.last_mut() {
                last.hard_break_after = true;
            }
            out.extend(sub_lines);
            start = idx + 1;
            is_first_sub = false;
        }
    }
    let tail = pieces.get(start..).unwrap_or_default();
    if !tail.is_empty() {
        let sub_cfg = if is_first_sub {
            config
        } else {
            BreakConfig {
                text_indent: 0.0,
                ..config
            }
        };
        out.extend(break_subparagraph(tail, sub_cfg, &mut work_budget, ts));
    }
    out
}

/// Breaks one `Piece::Break`-free sub-paragraph via Knuth–Plass multi-pass DP,
/// falling back to `wrap_with_soft_hyphens()` when infeasible or over budget.
fn break_subparagraph(
    pieces: &[Piece],
    config: BreakConfig,
    work_budget: &mut usize,
    ts: &mut Typeset,
) -> Vec<Line> {
    let allow_soft_hyphens = config.hyphens != Hyphens::None;
    // Empty or single display math stays untouched.
    if pieces.is_empty() {
        return Vec::new();
    }
    if matches!(pieces, [Piece::Math(m)] if m.display) {
        return wrap_with_soft_hyphens(pieces, config.width, allow_soft_hyphens, ts);
    }
    if *work_budget == 0 {
        return wrap_with_soft_hyphens(pieces, config.width, allow_soft_hyphens, ts);
    }

    let is_cjk = pieces_have_cjk(pieces);
    let built = if is_cjk {
        build_items_cjk(pieces, config, ts)
    } else {
        build_items(pieces, config, ts)
    };
    let Some(BuiltItems {
        mut items,
        anchors,
        has_rtl,
        has_cjk_items,
    }) = built
    else {
        return wrap_with_soft_hyphens(pieces, config.width, allow_soft_hyphens, ts);
    };
    if items.is_empty() {
        if anchors.is_empty() {
            return Vec::new();
        }
        let mut line = Line::default();
        line.anchors.extend(anchors.into_iter().map(|(_, id)| id));
        return vec![line];
    }

    // Disable optical protrusion on RTL/bidi paragraphs to avoid shifting
    // visual edges across reordered directional runs.
    let eff_config = BreakConfig {
        protrusion: config.protrusion && !has_rtl,
        ..config
    };

    let prefix = Prefix::build(&items);
    let has_auto_hyps = items.iter().any(|it| {
        matches!(
            it,
            KpItem::Penalty {
                auto_hyphen: true,
                ..
            }
        )
    });

    // Multi-pass strategy (matching TeX's pretolerance -> tolerance -> emergencystretch):
    // Pass 1: tight tolerance without automatic hyphenation.
    // Pass 2: normal tolerance with automatic hyphenation (if available).
    // Pass 3: looser tolerance with automatic hyphenation.
    // Pass 4: emergency stretch pass.
    let passes: &[(bool, f64, f64)] = if has_auto_hyps {
        let pass1_max_r = if has_cjk_items { 0.65 } else { 1.0 };
        if has_cjk_items {
            &[
                (false, pass1_max_r, 0.0),
                (true, 1.5, 0.0),
                (true, 2.5, 0.0),
                (true, 10.0, 3.0 * eff_config.base_size),
            ]
        } else {
            &[
                (false, 1.0, 0.0),
                (true, 1.5, 0.0),
                (true, 2.5, 0.0),
                (true, 10.0, 3.0 * eff_config.base_size),
            ]
        }
    } else {
        &[
            (false, 1.5, 0.0),
            (false, 2.5, 0.0),
            (false, 10.0, 3.0 * eff_config.base_size),
        ]
    };

    let breaks = passes.iter().find_map(|&(allow_auto, max_r, emergency)| {
        if *work_budget == 0 {
            return None;
        }
        solve_dp(
            &items,
            &prefix,
            eff_config,
            has_cjk_items,
            allow_auto,
            max_r,
            emergency,
            work_budget,
        )
    });

    let Some(breaks) = breaks else {
        return wrap_with_soft_hyphens(pieces, config.width, allow_soft_hyphens, ts);
    };

    if has_cjk_items {
        build_lines_cjk(
            &mut items, &prefix, &breaks, &anchors, eff_config, has_rtl, ts,
        )
    } else {
        build_lines(&items, &prefix, &breaks, &anchors, eff_config, has_rtl, ts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedded::font::Fonts;
    use crate::embedded::layout::{RunStyle, TEXT, push_words, wrap};
    use std::time::Instant;
    use weavon_core::{Context, Result};

    fn test_typeset() -> Result<(Typeset, StyleId)> {
        let mut ctx = Context::pure();
        let fonts = Fonts::load(&mut ctx, &[], None)?;
        let mut ts = Typeset::new(fonts);
        let style = RunStyle {
            cjk: 0,
            size: 11.0,
            bold: false,
            italic: false,
            mono: false,
            family: None,
            caps: false,
            color: TEXT,
            underline: false,
            strike: false,
            bg: None,
            code_box: None,
            scale: 1.0,
            rise: 0.0,
            link: None,
            emphasis: None,
        };
        let id = ts.intern(&style)?;
        Ok((ts, id))
    }

    fn line_text(line: &Line) -> String {
        line.segs.iter().map(|s| s.text.as_str()).collect()
    }

    /// Computes sum of squared slacks across non-final lines (a direct measure
    /// of line-length unevenness).
    fn line_variance(lines: &[Line], width: f64, ts: &mut Typeset) -> f64 {
        if lines.len() <= 1 {
            return 0.0;
        }
        lines[..lines.len() - 1]
            .iter()
            .map(|line| {
                let natural: f64 = line.segs.iter().map(|s| ts.measure(&s.text, s.style)).sum();
                let slack = (width - natural).max(0.0);
                slack * slack
            })
            .sum()
    }

    #[test]
    fn knuth_plass_beats_greedy_variance_on_classic_paragraph() -> Result<()> {
        let (mut ts, id) = test_typeset()?;
        // Carefully chosen paragraph where greedy packs early lines tightly and
        // leaves a very loose penultimate line before a long word.
        let sample = "In olden times when wishing still helped one, there lived a king whose daughters were all beautiful, and the youngest was so extraordinary that the sun itself wondered whenever it shone upon her face.";
        let mut pieces = Vec::new();
        push_words(&mut pieces, sample, id, false);

        let width = 190.0;
        let greedy = wrap(&pieces, width, &mut ts);
        let kp = break_paragraph(
            &pieces,
            BreakConfig {
                width,
                base_size: 11.0,
                align: Align::Justify,
                hyphens: Hyphens::None,
                lang: Some(HyphenLang::EnUs),
                protrusion: false,
                expansion: false,
                max_left_protrusion: 40.0,
                max_right_protrusion: 40.0,
                autospace: TextAutospace::Normal,
                spacing_trim: TextSpacingTrim::Normal,
                line_break: LineBreakStrictness::Normal,
                word_break: WordBreak::Normal,
                text_indent: 0.0,
            },
            &mut ts,
        );

        assert!(kp.len() >= 3);
        let greedy_var = line_variance(&greedy, width, &mut ts);
        let kp_var = line_variance(&kp, width, &mut ts);
        assert!(
            kp_var < greedy_var,
            "expected Knuth-Plass variance ({kp_var:.1}) < greedy variance ({greedy_var:.1})\ngreedy: {:?}\nkp: {:?}",
            greedy.iter().map(line_text).collect::<Vec<_>>(),
            kp.iter().map(line_text).collect::<Vec<_>>(),
        );
        Ok(())
    }

    #[test]
    fn hyphenation_inserts_discretionary_hyphen_and_respects_none() -> Result<()> {
        let (mut ts, id) = test_typeset()?;
        let sample = "Optimal internationalization algorithms prevent extraordinarily loose justification rivers across narrow columns.";
        let mut pieces = Vec::new();
        push_words(&mut pieces, sample, id, false);

        let with_hyph = break_paragraph(
            &pieces,
            BreakConfig {
                width: 145.0,
                base_size: 11.0,
                align: Align::Justify,
                hyphens: Hyphens::Auto,
                lang: Some(HyphenLang::EnUs),
                protrusion: true,
                expansion: true,
                max_left_protrusion: 40.0,
                max_right_protrusion: 40.0,
                autospace: TextAutospace::Normal,
                spacing_trim: TextSpacingTrim::Normal,
                line_break: LineBreakStrictness::Normal,
                word_break: WordBreak::Normal,
                text_indent: 0.0,
            },
            &mut ts,
        );
        let without_hyph = break_paragraph(
            &pieces,
            BreakConfig {
                width: 145.0,
                base_size: 11.0,
                align: Align::Justify,
                hyphens: Hyphens::None,
                lang: Some(HyphenLang::EnUs),
                protrusion: true,
                expansion: true,
                max_left_protrusion: 40.0,
                max_right_protrusion: 40.0,
                autospace: TextAutospace::Normal,
                spacing_trim: TextSpacingTrim::Normal,
                line_break: LineBreakStrictness::Normal,
                word_break: WordBreak::Normal,
                text_indent: 0.0,
            },
            &mut ts,
        );

        assert!(
            with_hyph
                .iter()
                .any(|l| l.segs.last().is_some_and(|s| s.discretionary_hyphen)),
            "expected at least one line ending in a discretionary hyphen: {:?}",
            with_hyph.iter().map(line_text).collect::<Vec<_>>()
        );
        assert!(
            !without_hyph.iter().any(|l| line_text(l).ends_with('-')),
            "hyphens: none must not insert hyphens"
        );
        Ok(())
    }

    #[test]
    fn justified_lines_fill_width_with_bounded_tz_and_flush_left_last_line() -> Result<()> {
        let (mut ts, id) = test_typeset()?;
        let sample = "\u{201C}Typography exists to honor content,\u{201D} wrote Robert Bringhurst in his celebrated guide to the elements of typographic style and proportion across printed pages.";
        let mut pieces = Vec::new();
        push_words(&mut pieces, sample, id, false);

        let width = 200.0;
        let lines = break_paragraph(
            &pieces,
            BreakConfig {
                width,
                base_size: 11.0,
                align: Align::Justify,
                hyphens: Hyphens::Auto,
                lang: Some(HyphenLang::EnUs),
                protrusion: true,
                expansion: true,
                max_left_protrusion: 40.0,
                max_right_protrusion: 40.0,
                autospace: TextAutospace::Normal,
                spacing_trim: TextSpacingTrim::Normal,
                line_break: LineBreakStrictness::Normal,
                word_break: WordBreak::Normal,
                text_indent: 0.0,
            },
            &mut ts,
        );
        assert!(lines.len() >= 3);
        // First line starts with left double quote -> hangs slightly into left margin.
        assert!(
            lines[0].left_protrusion > 0.5,
            "expected opening-quote left protrusion, got {}",
            lines[0].left_protrusion
        );
        // Every non-final line is justified with Tz strictly in [98, 102].
        for line in &lines[..lines.len() - 1] {
            assert!(line.justified);
            assert!(
                (MIN_TZ..=MAX_TZ).contains(&line.tz),
                "Tz out of bounds: {}",
                line.tz
            );
            let drawn: f64 = line
                .segs
                .iter()
                .map(|s| {
                    let scale = if s.boxed.is_none() && s.expandable {
                        line.tz / 100.0
                    } else {
                        1.0
                    };
                    s.width * scale + s.extra_advance
                })
                .sum();
            // Drawn width must equal `width + left_protrusion + right_protrusion`.
            assert!(
                drawn >= width - 0.02,
                "justified line did not reach margin: drawn={drawn:.2}, width={width:.2}"
            );
        }
        // Final line is flush-left with unscaled Tz = 100.
        let last = &lines[lines.len() - 1];
        assert!(!last.justified);
        assert_eq!(last.tz, 100.0);
        assert!(last.segs.iter().all(|s| s.extra_advance == 0.0));
        Ok(())
    }

    #[test]
    fn falls_back_cleanly_on_unbreakable_overlong_url() -> Result<()> {
        let (mut ts, id) = test_typeset()?;
        let sample = "Visit https://example.org/very/long/unbreakable/path/segment/with/many/characters/that/exceeds/width now.";
        let mut pieces = Vec::new();
        push_words(&mut pieces, sample, id, false);

        let lines = break_paragraph(
            &pieces,
            BreakConfig {
                width: 90.0,
                base_size: 11.0,
                align: Align::Justify,
                hyphens: Hyphens::Auto,
                lang: Some(HyphenLang::EnUs),
                protrusion: true,
                expansion: true,
                max_left_protrusion: 40.0,
                max_right_protrusion: 40.0,
                autospace: TextAutospace::Normal,
                spacing_trim: TextSpacingTrim::Normal,
                line_break: LineBreakStrictness::Normal,
                word_break: WordBreak::Normal,
                text_indent: 0.0,
            },
            &mut ts,
        );
        assert!(lines.len() >= 2);
        let joined: String = lines.iter().map(line_text).collect();
        assert!(joined.contains("https://example.org"));
        assert!(joined.contains("now."));
        Ok(())
    }

    #[test]
    fn bounds_item_construction_and_solver_budget_on_adversarial_inputs() -> Result<()> {
        let (mut ts, id) = test_typeset()?;

        // 1. Single whitespace-free token with 20,000 fragments must abort early
        //    during `build_items` in linear time (no O(N^2) token rescanning).
        let mut huge_token = Vec::with_capacity(40_000);
        for _ in 0..20_000 {
            huge_token.push(Piece::Text("a".to_owned(), id));
            huge_token.push(Piece::Soft);
        }
        let cfg = BreakConfig {
            width: 200.0,
            base_size: 11.0,
            align: Align::Justify,
            hyphens: Hyphens::Auto,
            lang: Some(HyphenLang::EnUs),
            protrusion: true,
            expansion: true,
            max_left_protrusion: 40.0,
            max_right_protrusion: 40.0,
            autospace: TextAutospace::Normal,
            spacing_trim: TextSpacingTrim::Normal,
            line_break: LineBreakStrictness::Normal,
            word_break: WordBreak::Normal,
            text_indent: 0.0,
        };
        let t0 = Instant::now();
        assert!(
            build_items(&huge_token, cfg, &mut ts).is_none(),
            "oversized token must abort incrementally during build_items"
        );
        let lines = break_paragraph(&huge_token, cfg, &mut ts);
        assert!(!lines.is_empty());
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(
                t0.elapsed().as_secs_f64() < 2.0,
                "oversized token took too long: {:?}",
                t0.elapsed()
            );
        }

        // 2. Wide line with thousands of tiny 1-char space-separated tokens
        //    creates a large active set; the solver work budget must cap work
        //    and cleanly fall back to greedy wrapping.
        let mut dense_active = Vec::with_capacity(12_000);
        for i in 0..6_000 {
            if i > 0 {
                dense_active.push(Piece::Space(id));
            }
            dense_active.push(Piece::Text("i".to_owned(), id));
        }
        let wide_cfg = BreakConfig {
            width: 2_000.0,
            ..cfg
        };
        let t1 = Instant::now();
        let BuiltItems { items, .. } = build_items(&dense_active, wide_cfg, &mut ts)
            .expect("6000 1-char words fit under MAX_KP_ITEMS");
        let prefix = Prefix::build(&items);
        let mut budget = MAX_KP_WORK_BUDGET;
        let solved = solve_dp(
            &items,
            &prefix,
            wide_cfg,
            false,
            false,
            10.0,
            0.0,
            &mut budget,
        );
        assert!(
            solved.is_none() && budget == 0,
            "pathological active-node fan-out must exhaust work budget and return None"
        );
        let fallback_lines = break_paragraph(&dense_active, wide_cfg, &mut ts);
        assert!(!fallback_lines.is_empty());
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(
                t1.elapsed().as_secs_f64() < 2.0,
                "pathological active-node paragraph took too long: {:?}",
                t1.elapsed()
            );
        }
        Ok(())
    }

    #[test]
    fn final_line_never_overflows_by_relying_on_unapplied_shrink() -> Result<()> {
        let (mut ts, id) = test_typeset()?;
        // `abcdefghijklmn` at 11pt Arimo is ~73.36pt — slightly wider than 72pt,
        // within 2% expansion tolerance, so a solver that allowed shrinking on
        // the un-justified final line would accept it and overflow 72pt.
        let mut pieces = Vec::new();
        push_words(&mut pieces, "abcdefghijklmn", id, false);
        let width = 72.0;
        let lines = break_paragraph(
            &pieces,
            BreakConfig {
                width,
                base_size: 11.0,
                align: Align::Justify,
                hyphens: Hyphens::None,
                lang: Some(HyphenLang::EnUs),
                protrusion: true,
                expansion: true,
                max_left_protrusion: 0.0,
                max_right_protrusion: 0.0,
                autospace: TextAutospace::Normal,
                spacing_trim: TextSpacingTrim::Normal,
                line_break: LineBreakStrictness::Normal,
                word_break: WordBreak::Normal,
                text_indent: 0.0,
            },
            &mut ts,
        );
        assert!(
            lines.len() >= 2,
            "73.36pt unhyphenated word on 72pt width must break across lines"
        );
        for line in &lines {
            assert!(
                line.width <= width + 0.02,
                "line {:?} overflowed 72pt width: {:.2}pt",
                line_text(line),
                line.width
            );
        }
        Ok(())
    }

    #[test]
    fn greedy_fallback_preserves_explicit_soft_hyphens() -> Result<()> {
        let (mut ts, id) = test_typeset()?;
        // Overlong unbreakable token forces fallback from Knuth–Plass to greedy
        // `wrap_with_soft_hyphens`; explicit U+00AD in the neighboring word must
        // still produce a discretionary hyphen break, and unused U+00AD must be stripped.
        let sample = "super\u{00AD}cali\u{00AD}fragilistic\u{00AD}expialidocious https://example.org/unbreakable/overlong/segment/exceeding/width re\u{00AD}use";
        let mut pieces = Vec::new();
        push_words(&mut pieces, sample, id, false);

        let lines = break_paragraph(
            &pieces,
            BreakConfig {
                width: 90.0,
                base_size: 11.0,
                align: Align::Justify,
                hyphens: Hyphens::Manual,
                lang: Some(HyphenLang::EnUs),
                protrusion: false,
                expansion: false,
                max_left_protrusion: 0.0,
                max_right_protrusion: 0.0,
                autospace: TextAutospace::Normal,
                spacing_trim: TextSpacingTrim::Normal,
                line_break: LineBreakStrictness::Normal,
                word_break: WordBreak::Normal,
                text_indent: 0.0,
            },
            &mut ts,
        );
        assert!(
            lines
                .iter()
                .any(|l| l.segs.last().is_some_and(|s| s.discretionary_hyphen)),
            "greedy fallback under hyphens: manual must break at U+00AD with a discretionary hyphen: {:?}",
            lines.iter().map(line_text).collect::<Vec<_>>()
        );
        for line in &lines {
            assert!(
                !line_text(line).contains('\u{00AD}'),
                "unused U+00AD must be stripped from rendered text"
            );
        }
        let joined: String = lines.iter().map(line_text).collect();
        assert!(
            joined.contains("reuse"),
            "unbroken soft hyphen in `re\\u{{00AD}}use` must render cleanly as `reuse`: {joined:?}"
        );
        Ok(())
    }

    fn build_synthetic_cjk_ttf(chars: &str, centered_tc: bool) -> Vec<u8> {
        let mut uniq: Vec<char> = chars.chars().filter(|c| !c.is_ascii()).collect();
        uniq.sort_unstable();
        uniq.dedup();
        let n = (1 + uniq.len()) as u16;

        let make_rect = |x0: i16, y0: i16, x1: i16, y1: i16| -> Vec<u8> {
            let pts = [(x0, y0), (x0, y1), (x1, y1), (x1, y0)];
            let mut g = Vec::new();
            g.extend(1i16.to_be_bytes());
            for v in [x0, y0, x1, y1] {
                g.extend(v.to_be_bytes());
            }
            g.extend(3u16.to_be_bytes());
            g.extend(0u16.to_be_bytes());
            g.extend([1u8; 4]);
            let mut px = 0i16;
            for &(x, _) in &pts {
                g.extend((x - px).to_be_bytes());
                px = x;
            }
            let mut py = 0i16;
            for &(_, y) in &pts {
                g.extend((y - py).to_be_bytes());
                py = y;
            }
            g
        };

        let mut glyf = Vec::new();
        let mut loca = Vec::new();
        let mut hmtx = Vec::new();
        let mut push_glyph = |adv: u16, x0: i16, y0: i16, x1: i16, y1: i16| {
            loca.extend((glyf.len() as u32).to_be_bytes());
            glyf.extend(make_rect(x0, y0, x1, y1));
            while glyf.len() % 4 != 0 {
                glyf.push(0);
            }
            hmtx.extend(adv.to_be_bytes());
            hmtx.extend(x0.to_be_bytes());
        };
        push_glyph(500, 50, 0, 450, 700); // GID 0: .notdef
        for &c in &uniq {
            let cls = cjk::classify_char(c);
            let (x0, x1) = match cls {
                CjkClass::OpenPunct => (500, 920),
                CjkClass::Stop | CjkClass::Comma | CjkClass::ColonSemi if centered_tc => (360, 640),
                CjkClass::ClosePunct
                | CjkClass::Stop
                | CjkClass::Comma
                | CjkClass::ColonSemi
                | CjkClass::Dividing => (60, 460),
                CjkClass::MiddleDot => (380, 620),
                _ => (50, 950),
            };
            push_glyph(1000, x0, 0, x1, 800);
        }
        loca.extend((glyf.len() as u32).to_be_bytes());

        // Format 12 cmap: one group per char for exact 1:1 GID mapping.
        let mut sub = Vec::new();
        sub.extend(12u16.to_be_bytes());
        sub.extend(0u16.to_be_bytes());
        let sub_len = (16 + uniq.len() * 12) as u32;
        sub.extend(sub_len.to_be_bytes());
        sub.extend(0u32.to_be_bytes());
        sub.extend((uniq.len() as u32).to_be_bytes());
        for (i, &c) in uniq.iter().enumerate() {
            let cp = u32::from(c);
            sub.extend(cp.to_be_bytes());
            sub.extend(cp.to_be_bytes());
            sub.extend(((i + 1) as u32).to_be_bytes());
        }
        let mut cmap = Vec::new();
        cmap.extend([0u16, 1, 3, 10].iter().flat_map(|v| v.to_be_bytes()));
        cmap.extend(12u32.to_be_bytes());
        cmap.extend(sub);

        let mut head = vec![0u8; 54];
        head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        head[36..38].copy_from_slice(&0i16.to_be_bytes());
        head[38..40].copy_from_slice(&(-120i16).to_be_bytes());
        head[40..42].copy_from_slice(&1000i16.to_be_bytes());
        head[42..44].copy_from_slice(&880i16.to_be_bytes());
        head[50..52].copy_from_slice(&1u16.to_be_bytes());

        let mut hhea = vec![0u8; 36];
        hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        hhea[4..6].copy_from_slice(&880i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-120i16).to_be_bytes());
        hhea[34..36].copy_from_slice(&n.to_be_bytes());

        let mut maxp = vec![0u8; 32];
        maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        maxp[4..6].copy_from_slice(&n.to_be_bytes());

        let mut os2 = vec![0u8; 96];
        os2[0..2].copy_from_slice(&4u16.to_be_bytes());
        os2[4..6].copy_from_slice(&400u16.to_be_bytes());
        os2[68..70].copy_from_slice(&880i16.to_be_bytes());
        os2[70..72].copy_from_slice(&(-120i16).to_be_bytes());
        os2[74..76].copy_from_slice(&880u16.to_be_bytes());
        os2[76..78].copy_from_slice(&120u16.to_be_bytes());

        let mut post = vec![0u8; 32];
        post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());

        let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
            (*b"OS/2", os2),
            (*b"cmap", cmap),
            (*b"glyf", glyf),
            (*b"head", head),
            (*b"hhea", hhea),
            (*b"hmtx", hmtx),
            (*b"loca", loca),
            (*b"maxp", maxp),
            (*b"post", post),
        ];
        tables.sort_by_key(|(tag, _)| *tag);
        let num_tables = tables.len() as u16;
        let mut out = Vec::new();
        out.extend(0x0001_0000u32.to_be_bytes());
        out.extend(num_tables.to_be_bytes());
        out.extend(128u16.to_be_bytes());
        out.extend(3u16.to_be_bytes());
        out.extend(((num_tables * 16).saturating_sub(128)).to_be_bytes());
        let mut offset = 12usize + tables.len() * 16;
        let mut body = Vec::new();
        for (tag, data) in tables {
            let len = data.len() as u32;
            let mut sum = 0u32;
            for chunk in data.chunks(4) {
                let mut b = [0u8; 4];
                b[..chunk.len()].copy_from_slice(chunk);
                sum = sum.wrapping_add(u32::from_be_bytes(b));
            }
            out.extend(tag);
            out.extend(sum.to_be_bytes());
            out.extend((offset as u32).to_be_bytes());
            out.extend(len.to_be_bytes());
            body.extend(&data);
            while body.len() % 4 != 0 {
                body.push(0);
            }
            offset = 12 + num_tables as usize * 16 + body.len();
        }
        out.extend(body);
        out
    }

    fn cjk_test_typeset(chars: &str, centered_tc: bool) -> Result<(Typeset, StyleId)> {
        use crate::embedded::font::{FontFile, Role};
        use weavon_core::{CompatMode, PureHost};

        let mut host = PureHost::default();
        host.files.insert(
            "/fonts/synth_cjk.ttf".into(),
            build_synthetic_cjk_ttf(chars, centered_tc),
        );
        let mut ctx = Context::new(Box::new(host)).with_compat(CompatMode::Native);
        let fonts = Fonts::load(
            &mut ctx,
            &[(
                Role::Fallback,
                FontFile {
                    path: "/fonts/synth_cjk.ttf".into(),
                    index: None,
                    lang: None,
                },
            )],
            None,
        )?;
        let mut ts = Typeset::new(fonts);
        let style = RunStyle {
            cjk: 0,
            size: 10.0,
            bold: false,
            italic: false,
            mono: false,
            family: None,
            caps: false,
            color: TEXT,
            underline: false,
            strike: false,
            bg: None,
            code_box: None,
            scale: 1.0,
            rise: 0.0,
            link: None,
            emphasis: None,
        };
        let id = ts.intern(&style)?;
        Ok((ts, id))
    }

    fn cjk_cfg(width: f64) -> BreakConfig {
        BreakConfig {
            width,
            base_size: 10.0,
            align: Align::Justify,
            hyphens: Hyphens::Auto,
            lang: Some(HyphenLang::EnUs),
            protrusion: false,
            expansion: true,
            max_left_protrusion: 0.0,
            max_right_protrusion: 0.0,
            autospace: TextAutospace::Normal,
            spacing_trim: TextSpacingTrim::Normal,
            line_break: LineBreakStrictness::Normal,
            word_break: WordBreak::Normal,
            text_indent: 0.0,
        }
    }

    #[test]
    fn cjk_spaceless_justified_uses_knuth_plass_not_greedy_and_hits_measure() -> Result<()> {
        let text = "中文排版系统在无空格段落中通过汉字之间的可伸缩弹性间距实现均匀两端对齐，\
                    不再退化为贪心断行，也不会通过横向拉伸方块字形来勉强填满行宽，\
                    同时严格遵守行首行尾禁则并保持整段视觉节奏平稳清晰。";
        let (mut ts, id) = cjk_test_typeset(text, false)?;
        let pieces = vec![Piece::Text(text.to_owned(), id)];
        // Measure = 154pt (15.4 em, NOT an integer multiple of 10pt!).
        // Without CJK inter-char glue, 15 chars = 150pt cannot expand to 154pt
        // under 2% Tz (max 153pt) and would fall back to unjustified greedy wrap.
        let measure = 154.0;
        let lines = break_paragraph(&pieces, cjk_cfg(measure), &mut ts);
        assert!(lines.len() >= 5, "expected multi-line CJK paragraph");
        for (idx, line) in lines[..lines.len() - 1].iter().enumerate() {
            assert!(
                line.justified,
                "line {idx} fell back to unjustified greedy wrapping: {:?}",
                line_text(line)
            );
            assert!(
                (line.width - measure).abs() < 0.02,
                "line {idx} width {:.3}pt != measure {measure}pt: {:?}",
                line.width,
                line_text(line)
            );
            assert!(
                (line.tz - 100.0).abs() < 0.01,
                "line {idx} distorted square CJK glyphs with Tz={}",
                line.tz
            );
            let actual_sum: f64 = line.segs.iter().map(|s| s.width + s.extra_advance).sum();
            assert!(
                (actual_sum - measure).abs() < 0.02,
                "line {idx} summed segment advance {actual_sum:.3}pt != {measure}pt"
            );
            assert!(
                line.join_without_space,
                "CJK line break must set join_without_space"
            );
        }
        Ok(())
    }

    #[test]
    fn cjk_autospace_rules_edges_punct_spaces_supsub_and_hangul() -> Result<()> {
        let sample = "中文Rust开发2026年，中文 Rust 2026，中文，ABC中文123한국어PDF를2026년에";
        let (mut ts, id) = cjk_test_typeset(sample, false)?;
        let mut sup_style = ts.style(id).clone();
        sup_style.scale = 0.7;
        sup_style.rise = 4.0;
        let sup_id = ts.intern(&sup_style)?;

        let cfg = BreakConfig {
            align: Align::Left,
            ..cjk_cfg(500.0)
        };
        let measure_single = |pieces: &[Piece], ts: &mut Typeset| -> Line {
            let lines = break_paragraph(pieces, cfg, ts);
            assert_eq!(lines.len(), 1);
            lines.into_iter().next().expect("single line")
        };

        // 1. Mid-line CJK <-> Latin and CJK <-> digit get 0.25em = 2.5pt.
        let l1 = measure_single(&[Piece::Text("中文Rust2026年".into(), id)], &mut ts);
        let seg_文 = l1.segs.iter().find(|s| s.text == "文").expect("文");
        assert!(
            (seg_文.extra_advance - 2.5).abs() < 0.01,
            "expected 2.5pt autospace between 文 and Rust, got {}",
            seg_文.extra_advance
        );
        let seg_2026 = l1
            .segs
            .iter()
            .find(|s| s.text == "Rust2026")
            .expect("Rust2026");
        assert!(
            (seg_2026.extra_advance - 2.5).abs() < 0.01,
            "expected 2.5pt autospace between 2026 and 年, got {}",
            seg_2026.extra_advance
        );

        // 2. Explicit source space suppresses autospace (no double gap).
        let l2 = measure_single(
            &[
                Piece::Text("中文".into(), id),
                Piece::Space(id),
                Piece::Text("Rust".into(), id),
            ],
            &mut ts,
        );
        assert!(
            l2.segs.iter().all(|s| s.extra_advance.abs() < 1e-6),
            "explicit space must not add extra autospace: {:?}",
            l2.segs
                .iter()
                .map(|s| (&s.text, s.extra_advance))
                .collect::<Vec<_>>()
        );
        let expected_w2 = ts.measure("中文", id) + ts.measure(" ", id) + ts.measure("Rust", id);
        assert!(
            (l2.width - expected_w2).abs() < 0.02,
            "explicit space width mismatch: got {:.3}, expected {:.3}",
            l2.width,
            expected_w2
        );

        // 3. Adjacent to fullwidth punctuation: no autospace added on top of punct space.
        let l3 = measure_single(&[Piece::Text("中文，ABC".into(), id)], &mut ts);
        let seg_comma = l3.segs.iter().find(|s| s.text == "，").expect("，");
        assert!(
            (seg_comma.extra_advance - 5.0).abs() < 0.01,
            "comma outer space should be 0.5em (5.0pt), not 7.5pt: {}",
            seg_comma.extra_advance
        );

        // 4. Superscript footnote marker after CJK gets NO autospace.
        let l4 = measure_single(
            &[
                Piece::Text("中文".into(), id),
                Piece::Text("1".into(), sup_id),
            ],
            &mut ts,
        );
        assert!(
            l4.segs.iter().all(|s| s.extra_advance.abs() < 1e-6),
            "superscript footnote marker must not receive autospace: {:?}",
            l4.segs
                .iter()
                .map(|s| (&s.text, s.extra_advance))
                .collect::<Vec<_>>()
        );

        // 5. Korean Hangul <-> Latin/digit gets NO autospace (KLReq & CSS Text 4).
        let l5 = measure_single(&[Piece::Text("한국어PDF를2026년에".into(), id)], &mut ts);
        for seg in &l5.segs {
            assert!(
                seg.extra_advance.abs() < 1e-6,
                "Hangul transition `{}` must not insert autospace, got {}",
                seg.text,
                seg.extra_advance
            );
        }

        // 6. Line break between CJK and Latin discards autospace glue at line edges.
        let narrow = BreakConfig {
            align: Align::Left,
            ..cjk_cfg(25.0)
        };
        let wrapped = break_paragraph(&[Piece::Text("中文Rust".into(), id)], narrow, &mut ts);
        assert_eq!(wrapped.len(), 2);
        let end_seg = wrapped[0].segs.last().expect("last seg on line 0");
        assert!(
            end_seg.extra_advance.abs() < 1e-6,
            "discarded autospace at line end must be 0, got {}",
            end_seg.extra_advance
        );
        assert!(wrapped[1].segs[0].lead_shift.abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn cjk_punctuation_compression_freed_stretch_and_line_edge_trimming() -> Result<()> {
        let sample = "中文（「测试」），下一句。「引言」中文中文中文中文。";
        let (mut ts, id) = cjk_test_typeset(sample, false)?;

        // 1. Natural single-line measurement: adjacent punctuation compresses!
        let left_cfg = BreakConfig {
            align: Align::Left,
            ..cjk_cfg(500.0)
        };
        let lines = break_paragraph(
            &[Piece::Text("中文（「测试」），下一句。".into(), id)],
            left_cfg,
            &mut ts,
        );
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        // Uncompressed 13 chars = 130pt.
        // Compressed:
        //   中(10) 文(10) + outer 5 + （(5) + comp 0 + 「(5) + 测(10) 试(10)
        //   + 」(5) + comp 0 + ）(5) + comp 0 + ，(5) + outer 5 + 下(10) 一(10) 句(10) + 。(5)
        //   = 110pt (1.5em saved from （「, 」）, ）, plus 0.5em trailing trim on 。).
        assert!(
            (line.width - 110.0).abs() < 0.05,
            "expected compressed width 110.0pt (vs 130pt uncompressed), got {:.3}pt",
            line.width
        );

        // 2. Justification spreads slack evenly across character gaps and freed
        //    punctuation space (as xeCJK does) instead of opening wide holes
        //    after single commas or stops, while NEVER opening space before
        //    closing marks/commas (`）」`, `），`) or inside nested openers (`（「`).
        let just_text = "「测」「试」「文中文中文中文中文中文中文。";
        let measure = 98.0;
        let jlines = break_paragraph(
            &[Piece::Text(just_text.into(), id)],
            cjk_cfg(measure),
            &mut ts,
        );
        assert!(jlines.len() >= 2);
        let line0 = &jlines[0];
        assert!(line0.justified && (line0.width - measure).abs() < 0.02);
        let close_q = line0.segs.iter().find(|s| s.text == "」").expect("」");
        assert!(
            close_q.extra_advance >= 5.0 && close_q.extra_advance <= 6.2,
            "compressed pair 」「 should share slack gently without opening a wide hole, got {}",
            close_q.extra_advance
        );
        let inter_char_stretched = line0
            .segs
            .iter()
            .any(|s| s.text == "文" && s.extra_advance > 0.05);
        assert!(
            inter_char_stretched,
            "even xeCJK-style justification must spread slack across inter-character CJK gaps"
        );
        // Verify nested openers `（「` and closing+comma `），` NEVER stretch before `「`/`）`/`，`.
        let nested_just = break_paragraph(
            &[Piece::Text(
                "中（「测」），文中文中文中文中文中文。".into(),
                id,
            )],
            cjk_cfg(98.0),
            &mut ts,
        );
        let nl0 = &nested_just[0];
        for mark in ["（", "」", "）"] {
            let seg = nl0.segs.iter().find(|s| s.text == mark).expect(mark);
            assert!(
                seg.extra_advance.abs() < 1e-6,
                "compressed tight pair after {mark:?} must never stretch, got {}",
                seg.extra_advance
            );
        }

        // 3. Wrapped line start `「` trims lead_shift = -5.0pt flush to left margin,
        //    and line-end `。` trims trailing half-em so ink sits flush at right margin.
        let wrap_sample = "中文中文中文。「新行引言」结束。";
        let wlines = break_paragraph(
            &[Piece::Text(wrap_sample.into(), id)],
            BreakConfig {
                align: Align::Left,
                ..cjk_cfg(70.0)
            },
            &mut ts,
        );
        assert!(wlines.len() >= 2, "expected break after 。 before 「");
        let last_l0 = wlines[0].segs.last().expect("line 0 end");
        assert_eq!(last_l0.text, "。");
        assert!(
            (last_l0.width - 5.0).abs() < 0.01 && last_l0.extra_advance.abs() < 0.01,
            "line-end 。 must trim trailing half-em to 5.0pt: width={} extra={}",
            last_l0.width,
            last_l0.extra_advance
        );
        let first_l1 = &wlines[1].segs[0];
        assert_eq!(first_l1.text, "「");
        assert!(
            (first_l1.lead_shift + 5.0).abs() < 0.01 && (first_l1.width - 5.0).abs() < 0.01,
            "wrapped line-start 「 must trim left half-em (lead_shift=-5.0): shift={} width={}",
            first_l1.lead_shift,
            first_l1.width
        );

        // 4. Paragraph-start `「`: fullwidth in SpaceFirst mode, trimmed in Normal / TrimStart mode.
        let para_open = vec![Piece::Text("「引言」测试。".into(), id)];
        let space_first_p = break_paragraph(
            &para_open,
            BreakConfig {
                spacing_trim: TextSpacingTrim::SpaceFirst,
                ..left_cfg
            },
            &mut ts,
        );
        assert!(
            space_first_p[0].segs[0].lead_shift.abs() < 1e-6,
            "SpaceFirst mode preserves fullwidth 「 at paragraph start"
        );
        let normal_p = break_paragraph(&para_open, left_cfg, &mut ts);
        assert!(
            (normal_p[0].segs[0].lead_shift + 5.0).abs() < 0.01,
            "Normal mode trims 「 at paragraph start"
        );

        // 5. Traditional Chinese centered punctuation trims <= 0.25em per side.
        let (mut tc_ts, tc_id) = cjk_test_typeset("繁體中文，測試。", true)?;
        let tc_lines = break_paragraph(
            &[Piece::Text("繁體中文，測試。".into(), tc_id)],
            left_cfg,
            &mut tc_ts,
        );
        let tc_comma = tc_lines[0]
            .segs
            .iter()
            .find(|s| s.text == "，")
            .expect("，");
        assert!(
            tc_comma.lead_shift < -1.5 && tc_comma.lead_shift >= -2.51,
            "TC centered ， should have balanced ~0.25em left trim, got lead_shift={}",
            tc_comma.lead_shift
        );
        Ok(())
    }

    #[test]
    fn cjk_text_indent_and_word_break_keep_all() -> Result<()> {
        let text = "中文首行缩进两字宽测试段落，其余各行回到版心左边界对齐。";
        let (mut ts, id) = cjk_test_typeset(text, false)?;
        let lines = break_paragraph(
            &[Piece::Text(text.into(), id)],
            BreakConfig {
                text_indent: 20.0,
                ..cjk_cfg(100.0)
            },
            &mut ts,
        );
        assert!(lines.len() >= 3);
        assert!((lines[0].indent - 20.0).abs() < 0.01);
        assert!((lines[0].width - 80.0).abs() < 0.05);
        assert!(lines[1].indent.abs() < 1e-6);
        assert!((lines[1].width - 100.0).abs() < 0.05);

        // word-break: keep-all prevents mid-word Korean syllable splits.
        let ko = "대한민국 한글레이아웃 테스트";
        let (mut ko_ts, ko_id) = cjk_test_typeset(ko, false)?;
        let pieces = vec![
            Piece::Text("대한민국".into(), ko_id),
            Piece::Space(ko_id),
            Piece::Text("한글레이아웃".into(), ko_id),
            Piece::Space(ko_id),
            Piece::Text("테스트".into(), ko_id),
        ];
        let keep_lines = break_paragraph(
            &pieces,
            BreakConfig {
                align: Align::Left,
                word_break: WordBreak::KeepAll,
                ..cjk_cfg(75.0)
            },
            &mut ko_ts,
        );
        let rendered: Vec<String> = keep_lines.iter().map(line_text).collect();
        assert!(
            rendered.iter().any(|l| l.trim() == "한글레이아웃"),
            "word-break: keep-all must keep 한글레이아웃 intact across lines: {rendered:?}"
        );
        Ok(())
    }
}
