//! Bidirectional reordering, line break opportunities and script detection.

use std::ops::Range;
use weavon_ast::slicing::SliceExt as _;

use unicode_bidi::{BidiInfo, Level};

use crate::bidi::Data;

/// The direction of a run of text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Left to right.
    Ltr,
    /// Right to left.
    Rtl,
}

/// A run of text with one embedding level, in visual order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BidiRun {
    /// The byte range of the run in the paragraph text.
    pub range: Range<usize>,
    /// The resolved embedding level (even is left to right).
    pub level: u8,
    /// The direction of the run.
    pub direction: Direction,
}

/// Splits text into runs with the Unicode Bidirectional Algorithm (UAX #9)
/// and returns the runs in visual order.
///
/// The text can have more than one paragraph. Paragraphs stay in logical
/// order. `base_dir` sets the paragraph direction; `None` finds it from the
/// first strong character.
pub fn reorder_bidi(paragraph: &str, base_dir: Option<Direction>) -> Vec<BidiRun> {
    let level = base_dir.map(|d| match d {
        Direction::Ltr => Level::ltr(),
        Direction::Rtl => Level::rtl(),
    });
    let info = BidiInfo::new_with_data_source(&Data, paragraph, level);
    let mut out = Vec::new();
    for para in &info.paragraphs {
        let (levels, runs) = info.visual_runs(para, para.range.clone());
        for run in runs {
            let level = levels.get(run.start).map_or(0, |l| l.number());
            out.push(BidiRun {
                range: run,
                level,
                direction: if level % 2 == 0 {
                    Direction::Ltr
                } else {
                    Direction::Rtl
                },
            });
        }
    }
    out
}

/// Returns the base direction of `paragraph` from its first strong
/// directional character (UAX #9 rules P2 and P3), defaulting to
/// [`Direction::Ltr`].
pub fn paragraph_direction(paragraph: &str) -> Direction {
    let info = BidiInfo::new_with_data_source(&Data, paragraph, None);
    info.paragraphs.first().map_or(Direction::Ltr, |para| {
        if para.level.is_rtl() {
            Direction::Rtl
        } else {
            Direction::Ltr
        }
    })
}

/// A position where a line can break.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BreakOpportunity {
    /// The byte offset of the first character of the next line.
    pub offset: usize,
    /// True when the line must break here (after a hard line break, and at
    /// the end of the text).
    pub mandatory: bool,
}

/// Strictness of CJK line-breaking prohibition rules (CSS Text `line-break`,
/// CLReq §3.1.4, JLReq §3.1.7, KLReq §2.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LineBreakStrictness {
    /// Relaxes line-start prohibitions on small kana, iteration marks,
    /// prolonged sound marks, middle dots, and wave dashes (suitable for
    /// narrow columns).
    Loose,
    /// Standard CLReq, JLReq, and KLReq prohibition rules.
    #[default]
    Normal,
    /// Applies full strict kinsoku including wave dashes and hyphens at line
    /// start.
    Strict,
}

/// Word-breaking mode for CJK and Hangul text (CSS Text `word-break`,
/// KLReq §2.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WordBreak {
    /// Standard UAX #14 plus CJK kinsoku breaking between CJK characters and
    /// Hangul syllables.
    #[default]
    Normal,
    /// Word-based wrapping (`word-break: keep-all`): never breaks inside
    /// contiguous CJK, Kana, Hangul, or alphanumeric runs without whitespace
    /// or punctuation.
    KeepAll,
}

/// Core characters that must never start a line in any strictness level
/// (closing brackets/quotes, full stops, commas, colons, semicolons, dividing
/// punctuation, and postfix symbols per CLReq §3.1.4, JLReq §3.1.7, KLReq §2.3).
const NO_LINE_START_CORE: &str =
    "、。，．：；？！‼⁇⁈⁉）」』】〉》〕］｝〗〙〛｠｣〟〞”’｡､﹑﹒﹔﹕﹖﹗％‰℃℉°′″";

/// Additional characters prohibited at line start under `Normal` and `Strict`
/// rules (prolonged sound marks, iteration marks, middle dots, and small kana).
const NO_LINE_START_NORMAL: &str =
    "ーｰ々〻ゝゞヽヾ・･·‧ぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶｧｨｩｪｫｯｬｭｮ";

/// Additional characters prohibited at line start only under `Strict` rules
/// (hyphens and wave dashes per JLReq cl-03 / KLReq cl-05).
const NO_LINE_START_STRICT: &str = "‐–〜～゠";

/// Characters that must never end a line (opening brackets/quotes and CJK
/// prefix currency/unit symbols per CLReq §3.1.4, JLReq §3.1.7, KLReq §2.3).
const NO_LINE_END: &str = "（「『【〈《〔［｛〖〘〚｟｢〝“‘￥＄￡¥₩№〒";

/// Returns `true` when `c` is prohibited at the start of a line under
/// `strictness`.
pub fn is_no_line_start(c: char, strictness: LineBreakStrictness) -> bool {
    if NO_LINE_START_CORE.contains(c) {
        return true;
    }
    if strictness == LineBreakStrictness::Loose {
        return false;
    }
    if NO_LINE_START_NORMAL.contains(c) || ('\u{31F0}'..='\u{31FF}').contains(&c) {
        return true;
    }
    strictness == LineBreakStrictness::Strict && NO_LINE_START_STRICT.contains(c)
}

/// Returns `true` when `c` is prohibited at the end of a line.
pub fn is_no_line_end(c: char) -> bool {
    NO_LINE_END.contains(c)
}

/// Returns `true` when `(prev, next)` forms an indivisible character sequence
/// that must never be split across a line break (CLReq §3.1.5, JLReq cl-08,
/// KLReq §2.3): two-em dashes, two-cell ellipses, and chained dividing marks.
pub fn is_indivisible_pair(prev: char, next: char) -> bool {
    matches!(
        (prev, next),
        ('\u{2014}', '\u{2014}')
            | ('\u{2015}', '\u{2015}')
            | ('\u{2014}', '\u{2015}')
            | ('\u{2015}', '\u{2014}')
            | ('\u{2026}', '\u{2026}')
            | ('\u{2025}', '\u{2025}')
            | ('\u{22EF}', '\u{22EF}')
    ) || (is_dividing_mark(prev) && is_dividing_mark(next))
}

fn is_dividing_mark(c: char) -> bool {
    matches!(
        c,
        '！' | '？' | '!' | '?' | '\u{203C}' | '\u{2047}' | '\u{2048}' | '\u{2049}'
    )
}

/// Returns `true` when `c` is a CJK ideograph, kana, bopomofo, or Hangul
/// syllable/jamo character treated as an unbroken word unit under
/// [`WordBreak::KeepAll`].
fn is_keep_all_word_char(c: char) -> bool {
    let cp = u32::from(c);
    matches!(
        cp,
        0x1100..=0x11FF
            | 0x2E80..=0x2FDF
            | 0x3005..=0x3007
            | 0x3041..=0x309F
            | 0x30A1..=0x30FF
            | 0x3105..=0x312F
            | 0x3131..=0x318E
            | 0x31A0..=0x31BF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7AF
            | 0xD7B0..=0xD7FF
            | 0xF900..=0xFAFF
            | 0xFF66..=0xFF9F
            | 0x20000..=0x323AF
    ) || c.is_alphanumeric()
}

/// Returns `true` when `c` belongs to a CJK script or fullwidth CJK
/// punctuation block, used to scope ambiguous Western/CJK quote rules so
/// Latin-only text stays untouched.
fn is_cjk_or_fullwidth(c: char) -> bool {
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
            | 0xFF00..=0xFFEF
            | 0x20000..=0x323AF
    )
}

/// Returns the line break opportunities of `text` from the Unicode Line
/// Breaking Algorithm (UAX #14), with the default CLReq/JLReq/KLReq kinsoku
/// and indivisible-sequence rules on top.
///
/// The last opportunity is the end of the text. Example: `"a b"` gives the
/// offsets 2 and 3.
pub fn line_break_opportunities(text: &str) -> Vec<BreakOpportunity> {
    line_break_opportunities_with(text, LineBreakStrictness::Normal, WordBreak::Normal)
}

/// Returns the line break opportunities of `text` using the specified CJK
/// [`LineBreakStrictness`] and [`WordBreak`] policy.
pub fn line_break_opportunities_with(
    text: &str,
    strictness: LineBreakStrictness,
    word_break: WordBreak,
) -> Vec<BreakOpportunity> {
    let mut out: Vec<BreakOpportunity> = unicode_linebreak::linebreaks(text)
        .filter_map(|(offset, kind)| {
            let mandatory = kind == unicode_linebreak::BreakOpportunity::Mandatory;
            if !mandatory {
                let next = text.get(offset..).and_then(|s| s.chars().next());
                let prev = text.get(..offset).and_then(|s| s.chars().next_back());
                if let (Some(p), Some(n)) = (prev, next) {
                    if is_indivisible_pair(p, n) {
                        return None;
                    }
                    // Keep-all forbids breaking inside CJK/Hangul/alphanumeric words.
                    if word_break == WordBreak::KeepAll
                        && is_keep_all_word_char(p)
                        && is_keep_all_word_char(n)
                    {
                        return None;
                    }
                    // Ambiguous curly quotes (“ ” ‘ ’) and middle dot (·) apply
                    // kinsoku prohibitions when adjacent to CJK or fullwidth text,
                    // keeping Latin-only UAX #14 breaks byte-identical.
                    let ambiguous_next = matches!(n, '”' | '’' | '·' | '°' | '′' | '″');
                    let ambiguous_prev = matches!(p, '“' | '‘' | '¥');
                    let cjk_adjacent = is_cjk_or_fullwidth(p) || is_cjk_or_fullwidth(n);
                    if is_no_line_start(n, strictness) && (!ambiguous_next || cjk_adjacent) {
                        return None;
                    }
                    if is_no_line_end(p) && (!ambiguous_prev || cjk_adjacent) {
                        return None;
                    }
                } else if next.is_some_and(|c| is_no_line_start(c, strictness))
                    || prev.is_some_and(is_no_line_end)
                {
                    return None;
                }
            }
            Some(BreakOpportunity { offset, mandatory })
        })
        .collect();

    // Supplement UAX #14 (Unicode 14.0) with CJK East Asian quote boundaries
    // (Unicode 15.1 LB19a: break before “/‘ and after ”/’ in CJK context) and
    // CSS `line-break: loose` relaxations for small kana, iteration marks, and
    // wave dashes. Skipped completely for ASCII-only text.
    if !text.is_ascii() {
        let mut extras: Vec<usize> = Vec::new();
        let mut iter = text.char_indices();
        if let Some((_, mut prev)) = iter.next() {
            for (offset, next) in iter {
                let cjk_quote_break = (matches!(next, '“' | '‘')
                    && is_cjk_or_fullwidth(prev)
                    && !is_no_line_end(prev))
                    || (matches!(prev, '”' | '’')
                        && is_cjk_or_fullwidth(next)
                        && !is_no_line_start(next, strictness));
                let loose_cjk_break = strictness == LineBreakStrictness::Loose
                    && word_break != WordBreak::KeepAll
                    && (is_cjk_or_fullwidth(prev) || is_cjk_or_fullwidth(next))
                    && !is_no_line_end(prev)
                    && !is_indivisible_pair(prev, next)
                    && !is_no_line_start(next, LineBreakStrictness::Loose)
                    && (NO_LINE_START_NORMAL.contains(next)
                        || NO_LINE_START_STRICT.contains(next)
                        || ('\u{31F0}'..='\u{31FF}').contains(&next));
                if cjk_quote_break || loose_cjk_break {
                    extras.push(offset);
                }
                prev = next;
            }
        }
        if !extras.is_empty() {
            let mut merged = Vec::with_capacity(out.len() + extras.len());
            let mut oi = 0usize;
            let mut ei = 0usize;
            while oi < out.len() && ei < extras.len() {
                if out.at(oi).offset < extras.copy_at(ei) {
                    merged.push(out.copy_at(oi));
                    oi += 1;
                } else if extras.copy_at(ei) < out.at(oi).offset {
                    merged.push(BreakOpportunity {
                        offset: extras.copy_at(ei),
                        mandatory: false,
                    });
                    ei += 1;
                } else {
                    merged.push(out.copy_at(oi));
                    oi += 1;
                    ei += 1;
                }
            }
            merged.extend_from_slice(out.at(oi..));
            for &offset in extras.at(ei..) {
                merged.push(BreakOpportunity {
                    offset,
                    mandatory: false,
                });
            }
            out = merged;
        }
    }
    out
}

/// The scripts that need a complex shaper (reordering, conjuncts or mark
/// positioning) that this crate does not have.
const COMPLEX: &[(u32, u32, &str)] = &[
    (0x0900, 0x097F, "Devanagari"),
    (0x0980, 0x09FF, "Bengali"),
    (0x0A00, 0x0A7F, "Gurmukhi"),
    (0x0A80, 0x0AFF, "Gujarati"),
    (0x0B00, 0x0B7F, "Oriya"),
    (0x0B80, 0x0BFF, "Tamil"),
    (0x0C00, 0x0C7F, "Telugu"),
    (0x0C80, 0x0CFF, "Kannada"),
    (0x0D00, 0x0D7F, "Malayalam"),
    (0x0D80, 0x0DFF, "Sinhala"),
    (0x0E00, 0x0E7F, "Thai"),
    (0x0E80, 0x0EFF, "Lao"),
    (0x0F00, 0x0FFF, "Tibetan"),
    (0x1000, 0x109F, "Myanmar"),
    (0x1780, 0x17FF, "Khmer"),
    (0x19E0, 0x19FF, "Khmer"),
    (0xA8E0, 0xA8FF, "Devanagari"),
    (0xA9E0, 0xA9FF, "Myanmar"),
    (0xAA60, 0xAA7F, "Myanmar"),
];

/// Returns the name of the script of `c` if that script needs a complex
/// shaper (Indic and Southeast Asian scripts), else `None`.
pub fn needs_complex_shaper(c: char) -> Option<&'static str> {
    let cp = u32::from(c);
    COMPLEX
        .iter()
        .find(|(lo, hi, _)| (*lo..=*hi).contains(&cp))
        .map(|(_, _, name)| *name)
}
