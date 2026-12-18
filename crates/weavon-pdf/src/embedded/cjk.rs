//! CJK (Chinese, Japanese, Korean) typography rules for the embedded PDF engine.
//!
//! Implements the character classes, automatic inter-script spacing
//! (`text-autospace`, xeCJK/LuaTeX-ja `xkanjiskip`), fullwidth punctuation
//! compression and line-edge trimming (`text-spacing-trim`, CLReq §3.1.6,
//! JLReq §3.1.2–3.1.4 & §3.8), inter-character glue (`kanjiskip`), Hangul
//! word-space preference (KLReq §2.3 & §2.6), and CJK emphasis marks
//! (`text-emphasis`, CSS Text Decoration, CLReq §3.2.4, JLReq §3.3.9).

use std::fmt::Write as _;

use weavon_font::{
    Direction, LineBreakStrictness, WordBreak, is_indivisible_pair, is_no_line_end,
    is_no_line_start,
};

use super::font::{Font, Fonts, Rgb};
use super::pdf::Num;

mod emphasis;

#[cfg(test)]
pub(super) use emphasis::{EmphasisFill, EmphasisShape};
pub(super) use emphasis::{
    EmphasisPosition, EmphasisStyle, draw_emphasis_marks, parse_emphasis_position,
    parse_emphasis_style,
};

/// CSS Text Level 4 `text-autospace` policy (and xeCJK / LuaTeX-ja default).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum TextAutospace {
    /// Automatically insert 1/4 em glue between CJK ideographs/kana and
    /// non-CJK letters or digits (excluding Hangul per KLReq and CSS Text 4).
    #[default]
    Normal,
    /// Disable automatic inter-script spacing.
    NoAutospace,
    /// Fine-grained selection of `ideograph-alpha` and `ideograph-numeric`.
    Custom {
        ideograph_alpha: bool,
        ideograph_numeric: bool,
    },
}

impl TextAutospace {
    /// Parses a CSS `text-autospace` value or boolean metadata flag.
    pub(super) fn parse(value: &str) -> Option<Self> {
        let lower = value.trim().to_ascii_lowercase();
        weavon_ast::match_name! { lower.as_str(),
            "normal" | "true" | "yes" | "on" | "1" | "auto" => return Some(Self::Normal),
            "no-autospace" | "none" | "false" | "no" | "off" | "0" => {
                return Some(Self::NoAutospace);
            },
            _ => {}
        }
        let mut alpha = false;
        let mut numeric = false;
        let mut any = false;
        for tok in lower.split_whitespace() {
            weavon_ast::match_name! { tok,
                "ideograph-alpha" => {
                    alpha = true;
                    any = true;
                },
                "ideograph-numeric" => {
                    numeric = true;
                    any = true;
                },
                "normal" => return Some(Self::Normal),
                "no-autospace" => return Some(Self::NoAutospace),
                _ => {}
            }
        }
        any.then_some(Self::Custom {
            ideograph_alpha: alpha,
            ideograph_numeric: numeric,
        })
    }

    pub(super) fn ideograph_alpha(self) -> bool {
        match self {
            Self::Normal => true,
            Self::NoAutospace => false,
            Self::Custom {
                ideograph_alpha, ..
            } => ideograph_alpha,
        }
    }

    pub(super) fn ideograph_numeric(self) -> bool {
        match self {
            Self::Normal => true,
            Self::NoAutospace => false,
            Self::Custom {
                ideograph_numeric, ..
            } => ideograph_numeric,
        }
    }
}

/// CSS Text Level 4 `text-spacing-trim` policy (CLReq §3.1.6, JLReq §3.1.2–3.1.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum TextSpacingTrim {
    /// Compress adjacent fullwidth punctuation pairs, trim opening brackets at
    /// line start and closing/stop/comma punctuation at line end, and feed the
    /// freed width back as stretchable justification glue.
    #[default]
    Normal,
    /// Keep all fullwidth punctuation at full advance with no compression or
    /// line-edge trimming.
    SpaceAll,
    /// Keep paragraph-initial opening punctuation full-width while trimming
    /// wrapped line starts, line ends, and adjacent punctuation pairs.
    SpaceFirst,
    /// Trim opening punctuation at every line start (including paragraph start),
    /// trim line ends, and compress adjacent punctuation pairs.
    TrimStart,
    /// Trim both line starts and line ends and compress adjacent punctuation
    /// pairs.
    TrimBoth,
    /// Set all trimmable fullwidth punctuation half-width unconditionally, with
    /// freed width available as stretchable justification glue.
    TrimAll,
}

impl TextSpacingTrim {
    /// Parses a CSS `text-spacing-trim` value or boolean metadata flag.
    pub(super) fn parse(value: &str) -> Option<Self> {
        weavon_ast::match_name! { value.trim().to_ascii_lowercase().as_str(),
            "normal" | "auto" | "true" | "yes" | "on" | "1" => Some(Self::Normal),
            "space-all" | "none" | "false" | "no" | "off" | "0" => Some(Self::SpaceAll),
            "space-first" => Some(Self::SpaceFirst),
            "trim-start" => Some(Self::TrimStart),
            "trim-both" => Some(Self::TrimBoth),
            "trim-all" => Some(Self::TrimAll),
            _ => None,
        }
    }

    pub(super) fn enabled(self) -> bool {
        self != Self::SpaceAll
    }

    pub(super) fn trims_para_start(self) -> bool {
        matches!(
            self,
            Self::Normal | Self::TrimStart | Self::TrimBoth | Self::TrimAll
        )
    }

    pub(super) fn trims_all(self) -> bool {
        self == Self::TrimAll
    }
}

/// Parses a CSS `line-break` value (`loose`, `normal`, `strict`, `auto`).
pub(super) fn parse_line_break(value: &str) -> Option<LineBreakStrictness> {
    weavon_ast::match_name! { value.trim().to_ascii_lowercase().as_str(),
        "loose" => Some(LineBreakStrictness::Loose),
        "normal" | "auto" => Some(LineBreakStrictness::Normal),
        "strict" => Some(LineBreakStrictness::Strict),
        _ => None,
    }
}

/// Parses a CSS `word-break` value (`normal`, `keep-all`).
pub(super) fn parse_word_break(value: &str) -> Option<WordBreak> {
    match value.trim().to_ascii_lowercase().as_str() {
        "normal" => Some(WordBreak::Normal),
        "keep-all" => Some(WordBreak::KeepAll),
        _ => None,
    }
}

/// CJK typographic character class for spacing, punctuation compression, and
/// justification glue generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CjkClass {
    /// Han ideographs, Hiragana, Katakana, Bopomofo, CJK iteration/number marks.
    /// Receives `text-autospace` next to Latin letters and digits.
    Ideograph,
    /// Korean Hangul syllables and Jamo. Does NOT receive `text-autospace` next
    /// to Latin letters or digits (KLReq & CSS Text Level 4).
    Hangul,
    /// Fullwidth opening brackets and quotes (ink on the right half).
    OpenPunct,
    /// Fullwidth closing brackets and quotes (ink on the left half).
    ClosePunct,
    /// Fullwidth full stops (`。`, `．`).
    Stop,
    /// Fullwidth commas (`，`, `、`).
    Comma,
    /// Fullwidth colons and semicolons (`：`, `；`).
    ColonSemi,
    /// Fullwidth middle dots (`・`, fullwidth `·`, `‧`).
    MiddleDot,
    /// Fullwidth dividing marks (`！`, `？`, `‼`, `⁇`, `⁈`, `⁉`).
    Dividing,
    /// Non-CJK alphabetic letter (Latin, Greek, Cyrillic, etc.).
    Alpha,
    /// ASCII / Western digit (`0..=9`).
    Numeric,
    /// Spaces, Western punctuation, and other symbols.
    Other,
}

impl CjkClass {
    pub(super) fn is_cjk(self) -> bool {
        matches!(
            self,
            Self::Ideograph
                | Self::Hangul
                | Self::OpenPunct
                | Self::ClosePunct
                | Self::Stop
                | Self::Comma
                | Self::ColonSemi
                | Self::MiddleDot
                | Self::Dividing
        )
    }

    pub(super) fn is_fullwidth_punct(self) -> bool {
        matches!(
            self,
            Self::OpenPunct
                | Self::ClosePunct
                | Self::Stop
                | Self::Comma
                | Self::ColonSemi
                | Self::MiddleDot
                | Self::Dividing
        )
    }
}

/// Classifies a single Unicode scalar value for CJK layout rules.
pub(super) fn classify_char(c: char) -> CjkClass {
    match c {
        '（' | '［' | '｛' | '｟' | '「' | '『' | '【' | '〔' | '〖' | '〘' | '〚' | '〈'
        | '《' | '〝' | '“' | '‘' => CjkClass::OpenPunct,
        '）' | '］' | '｝' | '｠' | '」' | '』' | '】' | '〕' | '〗' | '〙' | '〛' | '〉'
        | '》' | '〟' | '〞' | '”' | '’' => CjkClass::ClosePunct,
        '。' | '．' => CjkClass::Stop,
        '，' | '、' => CjkClass::Comma,
        '：' | '；' => CjkClass::ColonSemi,
        '・' | '·' | '‧' => CjkClass::MiddleDot,
        '！' | '？' | '‼' | '⁇' | '⁈' | '⁉' => CjkClass::Dividing,
        '0'..='9' => CjkClass::Numeric,
        _ => {
            let cp = u32::from(c);
            match cp {
                // Hangul syllables and Jamo.
                0x1100..=0x11FF
                | 0x3131..=0x318E
                | 0xA960..=0xA97F
                | 0xAC00..=0xD7AF
                | 0xD7B0..=0xD7FF => CjkClass::Hangul,
                // Han ideographs, Kana, Bopomofo, radicals, CJK symbols like 々〇〆ー.
                0x2E80..=0x2FDF
                | 0x3005..=0x3007
                | 0x303B
                | 0x3041..=0x309F
                | 0x30A1..=0x30FF
                | 0x3105..=0x312F
                | 0x31A0..=0x31BF
                | 0x31F0..=0x31FF
                | 0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xF900..=0xFAFF
                | 0xFF66..=0xFF9F
                | 0x20000..=0x323AF => CjkClass::Ideograph,
                _ if c.is_alphabetic() => CjkClass::Alpha,
                _ => CjkClass::Other,
            }
        }
    }
}

/// Returns `true` when `c` is an unambiguous CJK script character or fullwidth
/// CJK punctuation mark (excluding shared Western curly quotes and middle dots
/// so Latin-only documents stay completely untouched).
pub(super) fn is_unambiguous_cjk(c: char) -> bool {
    let cp = u32::from(c);
    matches!(
        cp,
        0x1100..=0x11FF
            | 0x2E80..=0x2FDF
            | 0x3000..=0x30FF
            | 0x3105..=0x312F
            | 0x3131..=0x318E
            | 0x31A0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7FF
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF01..=0xFF65
            | 0xFF66..=0xFF9F
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x323AF
    )
}

/// Returns `true` when `text` contains at least one unambiguous CJK character
/// or fullwidth CJK punctuation mark.
pub(super) fn has_cjk(text: &str) -> bool {
    !text.is_ascii() && text.chars().any(is_unambiguous_cjk)
}

/// Returns `true` for punctuation marks shared between Latin and CJK scripts
/// that must resolve from CJK fallback faces inside CJK paragraphs so two-em
/// dashes (`——`), vertically centered ellipses (`……`), fullwidth curly quotes
/// (`“”`, `‘’`), and CJK middle dots (`·`) match the CJK baseline and pitch.
pub(super) fn is_shared_cjk_punct(c: char) -> bool {
    matches!(c, '“' | '”' | '‘' | '’' | '—' | '―' | '…' | '‥' | '·' | '‧')
}

/// Returns `true` when ruby annotation overhang is allowed onto an adjacent
/// character per JLReq §3.3.3 (hiragana, katakana, or fullwidth CJK
/// punctuation, but NOT kanji/Han ideographs, Hangul, Latin, or digits).
pub(super) fn allows_ruby_overhang(c: char) -> bool {
    let cp = u32::from(c);
    matches!(
        cp,
        0x3041..=0x309F | 0x30A1..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F
    ) || classify_char(c).is_fullwidth_punct()
}

/// Returns `true` when `c` is an ideograph/kana/Hangul/symbol that should be
/// split into individual character boxes inside a CJK Knuth-Plass stream.
pub(super) fn is_cjk_atom(c: char) -> bool {
    is_unambiguous_cjk(c) || is_shared_cjk_punct(c) || c == '⋯'
}

/// Trimmable empty side-bearings of one fullwidth punctuation character in points.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PunctMetrics {
    /// Natural font advance width in points.
    pub(super) raw_width: f64,
    /// Trimmable empty left side-bearing in points (non-zero for fullwidth
    /// opening punctuation, middle dots, and centered Traditional Chinese marks).
    pub(super) left_trim: f64,
    /// Trimmable empty right side-bearing in points (non-zero for fullwidth
    /// closing brackets, stops, commas, colons, semicolons, and middle dots).
    pub(super) right_trim: f64,
}

impl PunctMetrics {
    /// Width of the glyph's ink box after removing trimmable side-bearings.
    pub(super) fn ink_width(self) -> f64 {
        (self.raw_width - self.left_trim - self.right_trim).max(0.0)
    }
}

/// Measures a fullwidth punctuation character `c` in `(font, size)` using
/// OpenType `GPOS` `halt`/`palt` data first and the em-box [`CjkClass`]
/// geometry (not glyph ink bounding boxes) as fallback.
///
/// Proportional glyphs (advance < 0.75 em, e.g. Latin curly quotes in Arimo)
/// and missing glyphs always return zero trims so glyphs never overlap.
pub(super) fn measure_punct(
    c: char,
    class: CjkClass,
    font: Font,
    size: f64,
    trim_mode: TextSpacingTrim,
    fonts: &mut Fonts,
) -> PunctMetrics {
    let mut buf = [0u8; 4];
    let s = c.encode_utf8(&mut buf);
    let prefer_cjk = is_shared_cjk_punct(c);
    let raw_width = if prefer_cjk {
        fonts.measure_prefer_cjk(s, font) * size
    } else {
        fonts.measure(s, font) * size
    };
    if !trim_mode.enabled() || !class.is_fullwidth_punct() {
        return PunctMetrics {
            raw_width,
            left_trim: 0.0,
            right_trim: 0.0,
        };
    }
    let Some((adv_em, gpos_trims, centered_hint)) =
        fonts.char_punct_metrics_with_cjk_pref(c, font, prefer_cjk)
    else {
        return PunctMetrics {
            raw_width,
            left_trim: 0.0,
            right_trim: 0.0,
        };
    };
    // Only fullwidth glyphs (>= 0.75 em) carry trimmable half-em blank space.
    if adv_em < 0.75 {
        return PunctMetrics {
            raw_width,
            left_trim: 0.0,
            right_trim: 0.0,
        };
    }
    let (left_em, right_em) = if let Some((l, r)) = gpos_trims {
        (l.clamp(0.0, 0.50 * adv_em), r.clamp(0.0, 0.50 * adv_em))
    } else {
        match class {
            CjkClass::OpenPunct => (0.50 * adv_em, 0.0),
            CjkClass::ClosePunct => (0.0, 0.50 * adv_em),
            CjkClass::Stop | CjkClass::Comma | CjkClass::ColonSemi => {
                if centered_hint {
                    (0.25 * adv_em, 0.25 * adv_em)
                } else {
                    (0.0, 0.50 * adv_em)
                }
            }
            CjkClass::MiddleDot => (0.25 * adv_em, 0.25 * adv_em),
            CjkClass::Dividing => (0.0, 0.0),
            _ => (0.0, 0.0),
        }
    };
    PunctMetrics {
        raw_width,
        left_trim: left_em * size,
        right_trim: right_em * size,
    }
}

/// Classification of a non-space CJK glue in the Knuth-Plass stream, used for
/// CLReq §3.4.2 / JLReq §3.8.2–3.8.3 / KLReq §2.6 priority-tiered justification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CjkGlueKind {
    /// Inter-character CJK glue (`kanjiskip`): zero natural width, small stretch/shrink.
    InterChar,
    /// Inter-script autospace (`xkanjiskip` / CSS `text-autospace`).
    Autospace,
    /// Outer half-em / quarter-em space adjacent to fullwidth punctuation.
    PunctOuter,
    /// Compressed space between adjacent fullwidth punctuation marks where the
    /// freed width acts as stretchable glue.
    PunctCompressed,
}

/// One glue specification between two adjacent CJK/mixed boxes.
#[derive(Clone, Copy, Debug)]
pub(super) struct PairGlue {
    pub(super) width: f64,
    pub(super) stretch: f64,
    pub(super) shrink: f64,
    pub(super) kind: CjkGlueKind,
}

/// Line-breaking and spacing transition between two adjacent boxes when no
/// explicit whitespace separated them.
#[derive(Clone, Copy, Debug)]
pub(super) struct PairTransition {
    /// Whether a line break is permitted at this boundary.
    pub(super) breakable: bool,
    /// Penalty for breaking here (0 for normal CJK/punct/autospace breaks,
    /// > 0 for mid-word Hangul when spaces are preferred).
    pub(super) penalty: i32,
    /// Optional glue between the two boxes.
    pub(super) glue: Option<PairGlue>,
}

/// Attributes of the boundary side of a box for [`pair_transition`].
#[derive(Clone, Copy, Debug)]
pub(super) struct BoundarySide {
    pub(super) ch: char,
    pub(super) class: CjkClass,
    pub(super) trim: f64,
    pub(super) size: f64,
    pub(super) is_sup_sub: bool,
}

/// Computes the Knuth-Plass line-break permission, penalty, and glue between
/// two adjacent boxes with no intervening explicit space.
pub(super) fn pair_transition(
    prev: BoundarySide,
    next: BoundarySide,
    autospace: TextAutospace,
    trim_mode: TextSpacingTrim,
    strictness: LineBreakStrictness,
    word_break: WordBreak,
) -> PairTransition {
    let em = prev.size.max(next.size).max(1.0);
    let any_cjk = prev.class.is_cjk() || next.class.is_cjk();

    // 1. Line-break eligibility (CLReq §3.1.4–3.1.5, JLReq §3.1.7–3.1.8, KLReq §2.3).
    let ascii_no_start = matches!(
        next.ch,
        ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '%' | '\u{2030}'
    );
    let ascii_no_end = matches!(prev.ch, '(' | '[' | '{' | '$' | '£' | '€');
    let indivisible = is_indivisible_pair(prev.ch, next.ch);
    let keep_all_forbids = word_break == WordBreak::KeepAll
        && matches!(
            prev.class,
            CjkClass::Ideograph | CjkClass::Hangul | CjkClass::Alpha | CjkClass::Numeric
        )
        && matches!(
            next.class,
            CjkClass::Ideograph | CjkClass::Hangul | CjkClass::Alpha | CjkClass::Numeric
        );
    let breakable = if next.is_sup_sub
        || indivisible
        || ascii_no_start
        || ascii_no_end
        || is_no_line_end(prev.ch)
        || is_no_line_start(next.ch, strictness)
        || keep_all_forbids
    {
        false
    } else {
        any_cjk
    };

    let penalty = if !breakable {
        10_000
    } else if prev.class == CjkClass::Hangul && next.class == CjkClass::Hangul {
        // KLReq §2.3 / §2.6: Korean prefers breaking at word spaces over mid-word
        // syllable breaks, while still allowing syllable breaks cleanly when needed.
        35
    } else {
        0
    };

    // 2. Adjacent fullwidth punctuation compression (CLReq §3.1.6, JLReq Table 3, CSS Text 4).
    let prev_has_trim = prev.trim > 1e-4;
    let next_has_trim = next.trim > 1e-4;
    if prev_has_trim || next_has_trim {
        let glue = punctuation_pair_glue(prev, next, em, trim_mode);
        return PairTransition {
            breakable,
            penalty,
            glue: Some(glue),
        };
    }

    // 3. Automatic CJK–Latin and CJK–digit spacing (xeCJK CJKecglue / CSS text-autospace).
    // Note: Hangul is excluded per KLReq (Korean particles attach directly to Latin/digits)
    // and CSS Text Level 4 (`ideograph-alpha` / `ideograph-numeric`).
    if !prev.is_sup_sub && !next.is_sup_sub {
        let is_alpha_boundary = (prev.class == CjkClass::Ideograph
            && next.class == CjkClass::Alpha)
            || (prev.class == CjkClass::Alpha && next.class == CjkClass::Ideograph);
        let is_num_boundary = (prev.class == CjkClass::Ideograph
            && next.class == CjkClass::Numeric)
            || (prev.class == CjkClass::Numeric && next.class == CjkClass::Ideograph);
        if (is_alpha_boundary && autospace.ideograph_alpha())
            || (is_num_boundary && autospace.ideograph_numeric())
        {
            return PairTransition {
                breakable,
                penalty,
                glue: Some(PairGlue {
                    width: 0.25 * em,
                    stretch: 0.15 * em,
                    shrink: 0.08 * em,
                    kind: CjkGlueKind::Autospace,
                }),
            };
        }
    }

    // 4. Inter-character CJK glue (`kanjiskip`) — never inside brackets, before
    // closing/trailing punctuation, or inside indivisible pairs.
    if any_cjk
        && !indivisible
        && !next.is_sup_sub
        && !ascii_no_start
        && !ascii_no_end
        && prev.class != CjkClass::OpenPunct
        && !matches!(
            next.class,
            CjkClass::ClosePunct
                | CjkClass::Stop
                | CjkClass::Comma
                | CjkClass::ColonSemi
                | CjkClass::Dividing
        )
    {
        let (stretch, shrink) = if prev.class == CjkClass::Hangul && next.class == CjkClass::Hangul
        {
            // Hangul uses word spaces first (KLReq §2.6); tight syllable cap.
            (0.03 * em, 0.01 * em)
        } else {
            // xeCJK / LuaTeX-ja `kanjiskip`: ~0.10 em stretch, gentle 0.02 em shrink.
            (0.10 * em, 0.02 * em)
        };
        return PairTransition {
            breakable,
            penalty,
            glue: Some(PairGlue {
                width: 0.0,
                stretch,
                shrink,
                kind: CjkGlueKind::InterChar,
            }),
        };
    }

    PairTransition {
        breakable,
        penalty,
        glue: None,
    }
}

fn punctuation_pair_glue(
    prev: BoundarySide,
    next: BoundarySide,
    em: f64,
    trim_mode: TextSpacingTrim,
) -> PairGlue {
    let p_trim = prev.trim;
    let n_trim = next.trim;
    if !trim_mode.enabled() {
        return PairGlue {
            width: p_trim + n_trim,
            stretch: 0.25 * em,
            shrink: 0.0,
            kind: CjkGlueKind::PunctOuter,
        };
    }
    if trim_mode.trims_all() {
        let can_stretch = !matches!(
            next.class,
            CjkClass::ClosePunct
                | CjkClass::Stop
                | CjkClass::Comma
                | CjkClass::ColonSemi
                | CjkClass::Dividing
        ) && !(prev.class == CjkClass::OpenPunct
            && next.class == CjkClass::OpenPunct);
        return PairGlue {
            width: 0.0,
            stretch: if can_stretch {
                (p_trim + n_trim).max(0.25 * em)
            } else {
                0.0
            },
            shrink: 0.0,
            kind: CjkGlueKind::PunctCompressed,
        };
    }

    // Both sides are fullwidth punctuation -> adjacent compression per CLReq §3.1.6 & CSS Text 4.
    // JLReq §3.8.3 / CLReq §3.4.2: justification space may ONLY open after a
    // closing mark or comma (e.g. `」「`, `。「`, `、（`), never before a
    // closing mark/comma (`）、`, `』）`, `。」`) or inside nested openers (`（『`).
    if prev.class.is_fullwidth_punct() && next.class.is_fullwidth_punct() {
        // Open + Open: e.g. （「 -> compress second opener's left half, never stretch inside.
        if prev.class == CjkClass::OpenPunct && next.class == CjkClass::OpenPunct {
            return PairGlue {
                width: p_trim,
                stretch: 0.0,
                shrink: 0.0,
                kind: CjkGlueKind::PunctCompressed,
            };
        }
        // Close/Stop/Comma/ColonSemi/Dividing/MiddleDot + Close/Stop/Comma/ColonSemi/Dividing:
        // e.g. 」，  。」  》）  ）、 -> compress first mark's right half, never open space before
        // the following closing mark or comma.
        if matches!(
            next.class,
            CjkClass::ClosePunct
                | CjkClass::Stop
                | CjkClass::Comma
                | CjkClass::ColonSemi
                | CjkClass::Dividing
        ) {
            return PairGlue {
                width: n_trim,
                stretch: 0.0,
                shrink: n_trim * 0.5,
                kind: CjkGlueKind::PunctCompressed,
            };
        }
        // Close/Stop/Comma/ColonSemi/Dividing/MiddleDot + Open:
        // e.g. 」「  。「  ，「  、「  ：（  ・「 -> collapse double half-em down to one half-em
        // (or quarter-em after middle dot); freed width acts as Tier-1 stretchable glue.
        if next.class == CjkClass::OpenPunct {
            if prev.class == CjkClass::MiddleDot {
                return PairGlue {
                    width: p_trim,
                    stretch: n_trim,
                    shrink: p_trim,
                    kind: CjkGlueKind::PunctCompressed,
                };
            }
            let kept = p_trim.max(n_trim);
            let freed = p_trim.min(n_trim);
            return PairGlue {
                width: kept,
                // Cap Tier-1 expansion at 0.25em so a single `、（` pair on a
                // line cannot open into a wide hole before outer punctuation
                // spaces (Tier 2) share the remaining stretch evenly.
                stretch: freed.min(0.25 * em),
                shrink: kept,
                kind: CjkGlueKind::PunctCompressed,
            };
        }
        // Anything + MiddleDot: e.g. 」・ -> compress prev's right half, keep middle-dot's 0.25em.
        if next.class == CjkClass::MiddleDot {
            return PairGlue {
                width: n_trim,
                stretch: 0.0,
                shrink: n_trim,
                kind: CjkGlueKind::PunctCompressed,
            };
        }
    }

    // Single punctuation next to ideograph / Latin / digit:
    // Full natural outer space, fully shrinkable under tight justification.
    // Never stretch BEFORE a closing mark, stop, comma, colon/semicolon, or dividing mark
    // (including Traditional Chinese centered `，`/`。`/`、`).
    // Match xeCJK's even inter-character stretch (`0.10 em`) instead of opening
    // wide holes after commas and stops while leaving ideograph gaps unstretched.
    let total = p_trim + n_trim;
    let stretch = if matches!(
        next.class,
        CjkClass::ClosePunct
            | CjkClass::Stop
            | CjkClass::Comma
            | CjkClass::ColonSemi
            | CjkClass::Dividing
    ) {
        0.0
    } else {
        0.10 * em
    };
    PairGlue {
        width: total,
        stretch,
        shrink: total,
        kind: CjkGlueKind::PunctOuter,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_cjk_hangul_punct_and_latin() {
        assert_eq!(classify_char('中'), CjkClass::Ideograph);
        assert_eq!(classify_char('あ'), CjkClass::Ideograph);
        assert_eq!(classify_char('カ'), CjkClass::Ideograph);
        assert_eq!(classify_char('한'), CjkClass::Hangul);
        assert_eq!(classify_char('「'), CjkClass::OpenPunct);
        assert_eq!(classify_char('」'), CjkClass::ClosePunct);
        assert_eq!(classify_char('。'), CjkClass::Stop);
        assert_eq!(classify_char('，'), CjkClass::Comma);
        assert_eq!(classify_char('：'), CjkClass::ColonSemi);
        assert_eq!(classify_char('・'), CjkClass::MiddleDot);
        assert_eq!(classify_char('！'), CjkClass::Dividing);
        assert_eq!(classify_char('A'), CjkClass::Alpha);
        assert_eq!(classify_char('9'), CjkClass::Numeric);
        assert_eq!(classify_char(' '), CjkClass::Other);
    }

    #[test]
    fn autospace_inserts_for_ideograph_latin_and_digits_but_not_hangul() {
        let side = |ch: char| BoundarySide {
            ch,
            class: classify_char(ch),
            trim: 0.0,
            size: 12.0,
            is_sup_sub: false,
        };
        let t_alpha = pair_transition(
            side('中'),
            side('R'),
            TextAutospace::Normal,
            TextSpacingTrim::Normal,
            LineBreakStrictness::Normal,
            WordBreak::Normal,
        );
        assert!(t_alpha.breakable);
        let g = t_alpha.glue.expect("expected autospace glue");
        assert_eq!(g.kind, CjkGlueKind::Autospace);
        assert!((g.width - 3.0).abs() < 1e-6);

        let t_num = pair_transition(
            side('第'),
            side('2'),
            TextAutospace::Normal,
            TextSpacingTrim::Normal,
            LineBreakStrictness::Normal,
            WordBreak::Normal,
        );
        assert_eq!(t_num.glue.unwrap().kind, CjkGlueKind::Autospace);

        // Hangul + Latin must NOT get autospace (KLReq & CSS Text 4).
        let t_ko = pair_transition(
            side('2'),
            side('년'),
            TextAutospace::Normal,
            TextSpacingTrim::Normal,
            LineBreakStrictness::Normal,
            WordBreak::Normal,
        );
        assert_ne!(t_ko.glue.map(|g| g.kind), Some(CjkGlueKind::Autospace));

        // Superscript footnote marker after CJK must NOT get autospace or break.
        let mut sup = side('1');
        sup.is_sup_sub = true;
        let t_sup = pair_transition(
            side('文'),
            sup,
            TextAutospace::Normal,
            TextSpacingTrim::Normal,
            LineBreakStrictness::Normal,
            WordBreak::Normal,
        );
        assert!(!t_sup.breakable);
        assert!(t_sup.glue.is_none());
    }

    #[test]
    fn adjacent_punctuation_compresses_and_feeds_freed_width_as_stretch() {
        let close = BoundarySide {
            ch: '」',
            class: CjkClass::ClosePunct,
            trim: 6.0,
            size: 12.0,
            is_sup_sub: false,
        };
        let comma = BoundarySide {
            ch: '，',
            class: CjkClass::Comma,
            trim: 0.0,
            size: 12.0,
            is_sup_sub: false,
        };
        let t = pair_transition(
            close,
            comma,
            TextAutospace::Normal,
            TextSpacingTrim::Normal,
            LineBreakStrictness::Normal,
            WordBreak::Normal,
        );
        assert!(!t.breakable, "must not break before fullwidth comma");
        let g = t.glue.unwrap();
        assert_eq!(g.kind, CjkGlueKind::PunctCompressed);
        assert_eq!(g.width, 0.0);
        assert_eq!(
            g.stretch, 0.0,
            "must never open justification space before comma in 」,"
        );

        // Close + Open (」「): 1 half-em kept, Tier-1 stretch capped at 0.25em.
        let open = BoundarySide {
            ch: '「',
            class: CjkClass::OpenPunct,
            trim: 6.0,
            size: 12.0,
            is_sup_sub: false,
        };
        let t2 = pair_transition(
            close,
            open,
            TextAutospace::Normal,
            TextSpacingTrim::Normal,
            LineBreakStrictness::Normal,
            WordBreak::Normal,
        );
        assert!(t2.breakable);
        let g2 = t2.glue.unwrap();
        assert_eq!(g2.kind, CjkGlueKind::PunctCompressed);
        assert!((g2.width - 6.0).abs() < 1e-6);
        assert!((g2.stretch - 3.0).abs() < 1e-6);
        assert!((g2.shrink - 6.0).abs() < 1e-6);
    }

    #[test]
    fn parses_css_cjk_properties() {
        assert_eq!(TextAutospace::parse("normal"), Some(TextAutospace::Normal));
        assert_eq!(
            TextAutospace::parse("no-autospace"),
            Some(TextAutospace::NoAutospace)
        );
        assert_eq!(
            TextAutospace::parse("ideograph-alpha"),
            Some(TextAutospace::Custom {
                ideograph_alpha: true,
                ideograph_numeric: false,
            })
        );
        assert_eq!(
            TextSpacingTrim::parse("trim-both"),
            Some(TextSpacingTrim::TrimBoth)
        );
        assert_eq!(
            TextSpacingTrim::parse("space-all"),
            Some(TextSpacingTrim::SpaceAll)
        );
        assert_eq!(
            parse_emphasis_style("open sesame"),
            Some(Some((EmphasisShape::Sesame, EmphasisFill::Open)))
        );
        assert_eq!(
            parse_emphasis_style("dot"),
            Some(Some((EmphasisShape::Dot, EmphasisFill::Filled)))
        );
        assert_eq!(parse_emphasis_style("none"), Some(None));
        assert_eq!(
            parse_emphasis_position("under right"),
            Some(EmphasisPosition::Under)
        );
    }
}
