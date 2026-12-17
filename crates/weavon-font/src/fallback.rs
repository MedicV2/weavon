//! Fallback chain data model, script classification, and grapheme-cluster lookup.
//!
//! # Data Shape
//!
//! A fallback chain for one run of text is a [`FallbackChain`]: an ordered list
//! of [`FallbackEntry`] values (`face`, `tier`, `scale`) sorted by
//! [`FallbackTier`] in strict preference order:
//!
//! 1. [`FallbackTier::Selected`] — the font that the document or the user
//!    selected (`mainfont`, `monofont`, `CJKmainfont`, `pdf-font`, or the
//!    bundled core face when none was selected).
//! 2. [`FallbackTier::SameFamilyStyle`] — faces of the same family and matching
//!    style (bold, italic, or regular companions of a selected or matched family).
//! 3. [`FallbackTier::DocumentScriptLang`] — fonts for the script and language
//!    of the document (for example Simplified Chinese vs Traditional Chinese vs
//!    Japanese vs Korean, or the document's declared BCP-47 script).
//! 4. [`FallbackTier::CharacterScript`] — dedicated fonts for the [`ScriptId`]
//!    of the grapheme cluster being resolved.
//! 5. [`FallbackTier::LastResort`] — pan-Unicode catch-all fonts with real
//!    glyphs (excluding placeholder-box fonts such as macOS `LastResort`).
//!
//! Within each tier, relative order is preserved (for example matching
//! typographic class — serif with serif, sans with sans, mono with mono —
//! matching weight, and subsettable TrueType ahead of non-subsettable CFF).
//!
//! # Selection Rule
//!
//! Lookup operates on each extended grapheme cluster ([`grapheme_clusters`],
//! UAX #29) rather than on individual Unicode scalar values:
//!
//! - A base letter and its combining marks (such as `q` + `U+0307`), an emoji
//!   modifier sequence (such as `👍🏽`), an emoji ZWJ sequence (such as `👩‍💻`),
//!   and a variation sequence (such as `☺\u{FE0E}`) form a single cluster.
//! - [`FallbackChain::resolve_cluster`] (and [`crate::FontStack::resolve_cluster`])
//!   picks the first face in the chain whose `cmap` covers every visible
//!   (non-ignorable) code point in the cluster so the entire cluster stays in
//!   one font.
//! - Only if no single face in the chain covers every visible code point of the
//!   cluster does shaping fall back to per-code-point resolution.
//! - Cluster-internal variation selectors (`U+FE00..=U+FE0F`,
//!   `U+E0100..=U+E01EF`), tag characters (`U+E0020..=U+E007F`), and emoji
//!   `U+200D` (ZWJ) remain attached to the preceding glyph's cluster byte range
//!   so PDF `/ToUnicode` maps recover the original source text verbatim.

use std::ops::Range;
use std::sync::Arc;

use weavon_ast::SortCold as _;

use crate::facedata::FaceData;

/// Preference tier of a face inside a [`FallbackChain`].
///
/// The enum order is the fallback priority order: smaller variants win.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FallbackTier {
    /// The font that the document or the user selected.
    Selected = 0,
    /// Fonts of the same family and matching style.
    SameFamilyStyle = 1,
    /// Fonts for the script and language of the document.
    DocumentScriptLang = 2,
    /// Dedicated fonts for the script of the grapheme cluster.
    CharacterScript = 3,
    /// Pan-Unicode catch-all font with real glyphs.
    LastResort = 4,
}

/// One face in a [`FallbackChain`], paired with its selection tier and optical
/// size correction factor relative to the primary font.
#[derive(Clone, Debug)]
pub struct FallbackEntry {
    /// The parsed font program.
    pub face: Arc<FaceData>,
    /// The fallback tier that placed this face in the chain.
    pub tier: FallbackTier,
    /// Multiplicative font-size correction (`1.0` for no scaling) so x-height
    /// or ideographic height aligns with the primary font.
    pub scale: f64,
}

/// Ordered fallback chain for one run of text.
///
/// Faces are ordered by [`FallbackTier`] (stable within each tier). Lookups
/// resolve whole grapheme clusters so base characters, combining marks,
/// variation selectors, and emoji sequences stay in one font.
#[derive(Clone, Debug, Default)]
pub struct FallbackChain {
    entries: Vec<FallbackEntry>,
}

impl FallbackChain {
    /// Creates an empty fallback chain.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a face at `tier` with unit scale (`1.0`).
    pub fn push(&mut self, face: Arc<FaceData>, tier: FallbackTier) {
        self.push_scaled(face, tier, 1.0);
    }

    /// Appends a face at `tier` with an explicit optical size `scale`.
    pub fn push_scaled(&mut self, face: Arc<FaceData>, tier: FallbackTier, scale: f64) {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        self.entries.push(FallbackEntry { face, tier, scale });
    }

    /// Sorts entries by [`FallbackTier`], preserving insertion order within
    /// each tier.
    pub fn sort_by_tier(&mut self) {
        self.entries.sort_cold_by_key(|entry| entry.tier);
    }

    /// Returns the ordered entries of the chain.
    pub fn entries(&self) -> &[FallbackEntry] {
        &self.entries
    }

    /// Returns the number of entries in the chain.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the chain has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the index of the first entry in the chain whose face covers
    /// every visible code point in `cluster`.
    ///
    /// Returns `None` if `cluster` has no visible code points or if no single
    /// face covers all of them.
    pub fn resolve_cluster(&self, cluster: &str) -> Option<usize> {
        resolve_cluster_in_faces(self.entries.iter().map(|e| &e.face), cluster)
    }

    /// Builds a [`crate::FontStack`] carrying the faces in chain order.
    pub fn to_font_stack(&self) -> crate::FontStack {
        let mut stack = crate::FontStack::new();
        for entry in &self.entries {
            stack.push(Arc::clone(&entry.face));
        }
        stack
    }
}

/// Resolves a grapheme cluster against an ordered sequence of faces, returning
/// the index of the first face that covers every visible (non-ignorable) code
/// point in `cluster`.
pub(crate) fn resolve_cluster_in_faces<'a>(
    faces: impl Iterator<Item = &'a Arc<FaceData>>,
    cluster: &str,
) -> Option<usize> {
    let mut visible_count = 0usize;
    let mut stack_buf = ['\0'; 8];
    let mut heap_buf = Vec::new();
    for c in cluster.chars() {
        if is_cluster_visible(c) {
            if visible_count < stack_buf.len() {
                stack_buf[visible_count] = c;
            } else {
                if heap_buf.is_empty() {
                    heap_buf.extend_from_slice(&stack_buf);
                }
                heap_buf.push(c);
            }
            visible_count += 1;
        }
    }
    if visible_count == 0 {
        return None;
    }
    let needed: &[char] = if heap_buf.is_empty() {
        &stack_buf[..visible_count]
    } else {
        &heap_buf
    };
    for (idx, face_data) in faces.enumerate() {
        let face = face_data.face();
        if needed.iter().all(|&c| face.glyph(c).is_some()) {
            return Some(idx);
        }
    }
    None
}

/// Script identifier used for font indexing, fallback tiering, and diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum ScriptId {
    /// ASCII, Latin-1, Latin Extended, and Vietnamese.
    Latin = 0,
    /// Greek and polytonic Greek Extended.
    Greek = 1,
    /// Cyrillic and Cyrillic Extended.
    Cyrillic = 2,
    /// Armenian.
    Armenian = 3,
    /// Georgian (Mkhedruli, Asomtavruli, Mtavruli, Nuskhuri).
    Georgian = 4,
    /// Hebrew.
    Hebrew = 5,
    /// Arabic, Arabic Supplement, Extended, and Presentation Forms.
    Arabic = 6,
    /// Devanagari.
    Devanagari = 7,
    /// Bengali.
    Bengali = 8,
    /// Gurmukhi.
    Gurmukhi = 9,
    /// Gujarati.
    Gujarati = 10,
    /// Oriya (Odia).
    Oriya = 11,
    /// Tamil.
    Tamil = 12,
    /// Telugu.
    Telugu = 13,
    /// Kannada.
    Kannada = 14,
    /// Malayalam.
    Malayalam = 15,
    /// Sinhala.
    Sinhala = 16,
    /// Thai.
    Thai = 17,
    /// Lao.
    Lao = 18,
    /// Tibetan.
    Tibetan = 19,
    /// Myanmar.
    Myanmar = 20,
    /// Khmer.
    Khmer = 21,
    /// Ethiopic.
    Ethiopic = 22,
    /// Han ideographs, CJK radicals, Bopomofo, and CJK punctuation.
    Han = 23,
    /// Supplementary-plane / rare CJK ideographs.
    RareHan = 24,
    /// Japanese Hiragana and Katakana.
    Kana = 25,
    /// Korean Hangul syllables and compatibility jamo.
    Hangul = 26,
    /// Conjoining / archaic Hangul Jamo.
    HangulJamo = 27,
    /// Fullwidth and halfwidth CJK punctuation and ASCII forms (`U+FF01..=U+FFEE`).
    FullwidthPunct = 28,
    /// Mathematical operators and Mathematical Alphanumeric Symbols.
    Math = 29,
    /// Arrows, box drawing, geometric shapes, and technical symbols.
    Symbols = 30,
    /// Emoji and pictographs (BMP dingbats/misc symbols and SMP emoji blocks).
    Emoji = 31,
    /// Common punctuation, digits, or unclassified Unicode blocks.
    Other = 32,
}

impl ScriptId {
    /// All concrete script variants (excluding [`ScriptId::Other`]).
    pub const ALL: &[Self] = &[
        Self::Latin,
        Self::Greek,
        Self::Cyrillic,
        Self::Armenian,
        Self::Georgian,
        Self::Hebrew,
        Self::Arabic,
        Self::Devanagari,
        Self::Bengali,
        Self::Gurmukhi,
        Self::Gujarati,
        Self::Oriya,
        Self::Tamil,
        Self::Telugu,
        Self::Kannada,
        Self::Malayalam,
        Self::Sinhala,
        Self::Thai,
        Self::Lao,
        Self::Tibetan,
        Self::Myanmar,
        Self::Khmer,
        Self::Ethiopic,
        Self::Han,
        Self::RareHan,
        Self::Kana,
        Self::Hangul,
        Self::HangulJamo,
        Self::FullwidthPunct,
        Self::Math,
        Self::Symbols,
        Self::Emoji,
    ];

    /// Bitmask value (`1u64 << (self as u8)`) for compact index storage.
    pub const fn bit(self) -> u64 {
        1u64 << (self as u8)
    }

    /// Classifies a Unicode scalar value into its [`ScriptId`].
    pub fn of(c: char) -> Self {
        match u32::from(c) {
            0x0041..=0x005A
            | 0x0061..=0x007A
            | 0x00C0..=0x024F
            | 0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x1E00..=0x1EFF
            | 0x2C60..=0x2C7F
            | 0xA720..=0xA7FF
            | 0xAB30..=0xAB6F => Self::Latin,
            0x0370..=0x03FF | 0x1F00..=0x1FFF => Self::Greek,
            0x0400..=0x052F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => Self::Cyrillic,
            0x0530..=0x058F | 0xFB13..=0xFB17 => Self::Armenian,
            0x0590..=0x05FF | 0xFB1D..=0xFB4F => Self::Hebrew,
            0x0600..=0x06FF
            | 0x0750..=0x077F
            | 0x08A0..=0x08FF
            | 0xFB50..=0xFDFF
            | 0xFE70..=0xFEFF => Self::Arabic,
            0x0900..=0x097F | 0xA8E0..=0xA8FF => Self::Devanagari,
            0x0980..=0x09FF => Self::Bengali,
            0x0A00..=0x0A7F => Self::Gurmukhi,
            0x0A80..=0x0AFF => Self::Gujarati,
            0x0B00..=0x0B7F => Self::Oriya,
            0x0B80..=0x0BFF => Self::Tamil,
            0x0C00..=0x0C7F => Self::Telugu,
            0x0C80..=0x0CFF => Self::Kannada,
            0x0D00..=0x0D7F => Self::Malayalam,
            0x0D80..=0x0DFF => Self::Sinhala,
            0x0E00..=0x0E7F => Self::Thai,
            0x0E80..=0x0EFF => Self::Lao,
            0x0F00..=0x0FFF => Self::Tibetan,
            0x1000..=0x109F | 0xA9E0..=0xA9FF | 0xAA60..=0xAA7F => Self::Myanmar,
            0x10A0..=0x10FF | 0x1C90..=0x1CBF | 0x2D00..=0x2D2F => Self::Georgian,
            0x1100..=0x11FF | 0x3164 | 0xA960..=0xA97F | 0xD7B0..=0xD7FF | 0xFFA0..=0xFFDC => {
                Self::HangulJamo
            }
            0x1200..=0x139F | 0x2D80..=0x2DDF | 0xAB00..=0xAB2F => Self::Ethiopic,
            0x1780..=0x17FF | 0x19E0..=0x19FF => Self::Khmer,
            0x2190..=0x21FF | 0x2500..=0x25FF | 0x27F0..=0x27FF | 0x2900..=0x297F => Self::Symbols,
            0x2200..=0x22FF
            | 0x27C0..=0x27EF
            | 0x2980..=0x2AFF
            | 0x1D400..=0x1D7FF
            | 0x2100..=0x214F => Self::Math,
            0x2600..=0x27BF | 0x1F000..=0x1FAFF => Self::Emoji,
            0x3041..=0x3096 | 0x3099..=0x30FF | 0x31F0..=0x31FF | 0xFF61..=0xFF9F => Self::Kana,
            0x3131..=0x3163 | 0x3165..=0x318E | 0xAC00..=0xD7A3 => Self::Hangul,
            0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0xFFE8..=0xFFEE
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE4F => Self::FullwidthPunct,
            0x2E80..=0x2E99
            | 0x2E9B..=0x2EF3
            | 0x2F00..=0x2FD5
            | 0x2FF0..=0x2FFF
            | 0x3000..=0x303F
            | 0x3105..=0x312F
            | 0x3190..=0x31E3
            | 0x3200..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFA6D => Self::Han,
            0xFA70..=0xFAD9 | 0x20000..=0x3FFFF => Self::RareHan,
            _ => Self::Other,
        }
    }

    /// Returns the primary script of a grapheme cluster.
    ///
    /// Prefers the first non-`Other` visible code point in `cluster`, with
    /// emoji sequences (`U+1F3FB..=U+1F3FF`, `U+FE0F`, or `U+200D` with
    /// pictographs) classified as [`ScriptId::Emoji`].
    pub fn for_cluster(cluster: &str) -> Self {
        let mut first_specific = None;
        for c in cluster.chars() {
            if is_emoji_modifier(c) || c == '\u{FE0F}' {
                return Self::Emoji;
            }
            if !is_cluster_visible(c) {
                continue;
            }
            let s = Self::of(c);
            if s == Self::Emoji {
                return Self::Emoji;
            }
            if first_specific.is_none() && s != Self::Other {
                first_specific = Some(s);
            }
        }
        first_specific.unwrap_or(Self::Other)
    }

    /// Returns `true` for CJK ideographic/syllabic scripts whose optical size
    /// aligns by ideographic height rather than Latin x-height.
    pub const fn is_ideographic(self) -> bool {
        matches!(
            self,
            Self::Han | Self::RareHan | Self::Kana | Self::Hangul | Self::FullwidthPunct
        )
    }

    /// Returns the human-readable script name used in diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Latin => "Latin",
            Self::Greek => "Greek",
            Self::Cyrillic => "Cyrillic",
            Self::Armenian => "Armenian",
            Self::Georgian => "Georgian",
            Self::Hebrew => "Hebrew",
            Self::Arabic => "Arabic",
            Self::Devanagari => "Devanagari",
            Self::Bengali => "Bengali",
            Self::Gurmukhi => "Gurmukhi",
            Self::Gujarati => "Gujarati",
            Self::Oriya => "Oriya",
            Self::Tamil => "Tamil",
            Self::Telugu => "Telugu",
            Self::Kannada => "Kannada",
            Self::Malayalam => "Malayalam",
            Self::Sinhala => "Sinhala",
            Self::Thai => "Thai",
            Self::Lao => "Lao",
            Self::Tibetan => "Tibetan",
            Self::Myanmar => "Myanmar",
            Self::Khmer => "Khmer",
            Self::Ethiopic => "Ethiopic",
            Self::Han => "Chinese/Japanese (CJK)",
            Self::RareHan => "rare CJK ideograph",
            Self::Kana => "Japanese (kana)",
            Self::Hangul => "Korean (Hangul)",
            Self::HangulJamo => "Korean (Hangul Jamo)",
            Self::FullwidthPunct => "fullwidth CJK punctuation",
            Self::Math => "math symbol",
            Self::Symbols => "arrow or box-drawing symbol",
            Self::Emoji => "emoji or pictograph",
            Self::Other => "other script or Unicode symbol",
        }
    }

    /// Representative probe code points used to detect script coverage in a
    /// font's `cmap` table during system font indexing.
    pub const fn probe_chars(self) -> &'static [char] {
        match self {
            Self::Latin => &['A', 'a', 'e', '\u{00E9}'],
            Self::Greek => &['\u{0391}', '\u{03B1}', '\u{03A9}'],
            Self::Cyrillic => &['\u{0410}', '\u{0430}', '\u{0416}'],
            Self::Armenian => &['\u{0531}', '\u{0561}', '\u{0540}'],
            Self::Georgian => &['\u{10D0}', '\u{10D1}', '\u{10E1}'],
            Self::Hebrew => &['\u{05D0}', '\u{05D1}', '\u{05E9}'],
            Self::Arabic => &['\u{0627}', '\u{0628}', '\u{0645}'],
            Self::Devanagari => &['\u{0915}', '\u{0928}', '\u{092E}'],
            Self::Bengali => &['\u{0995}', '\u{09AC}'],
            Self::Gurmukhi => &['\u{0A15}', '\u{0A38}'],
            Self::Gujarati => &['\u{0A95}', '\u{0AA8}'],
            Self::Oriya => &['\u{0B15}', '\u{0B28}'],
            Self::Tamil => &['\u{0B95}', '\u{0BA4}'],
            Self::Telugu => &['\u{0C15}', '\u{0C28}'],
            Self::Kannada => &['\u{0C95}', '\u{0CA8}'],
            Self::Malayalam => &['\u{0D15}', '\u{0D28}'],
            Self::Sinhala => &['\u{0D9A}', '\u{0DB1}'],
            Self::Thai => &['\u{0E01}', '\u{0E02}', '\u{0E2A}'],
            Self::Lao => &['\u{0E81}', '\u{0E99}'],
            Self::Tibetan => &['\u{0F40}', '\u{0F53}'],
            Self::Myanmar => &['\u{1000}', '\u{1014}'],
            Self::Khmer => &['\u{1780}', '\u{1793}'],
            Self::Ethiopic => &['\u{1200}', '\u{1208}'],
            Self::Han => &['\u{4E2D}', '\u{6587}', '\u{6C34}'],
            Self::RareHan => &['\u{20000}', '\u{20021}'],
            Self::Kana => &['\u{3042}', '\u{3044}', '\u{30A2}'],
            Self::Hangul => &['\u{AC00}', '\u{D55C}', '\u{C548}'],
            Self::HangulJamo => &['\u{1100}', '\u{1161}'],
            Self::FullwidthPunct => &['\u{FF5E}', '\u{FF0C}', '\u{FF01}'],
            Self::Math => &['\u{1D400}', '\u{2200}', '\u{222B}'],
            Self::Symbols => &['\u{2192}', '\u{250C}', '\u{2500}'],
            Self::Emoji => &['\u{1F44D}', '\u{1F600}', '\u{2764}'],
            Self::Other => &[],
        }
    }
}

/// Returns `true` when `c` is a visible (non-ignorable) character that must be
/// mapped by a font's `cmap` table for cluster coverage.
pub fn is_cluster_visible(c: char) -> bool {
    !is_ignorable_char(c)
}

/// Returns `true` for control, format, and variation-selector characters that
/// do not draw standalone glyphs.
pub(crate) fn is_ignorable_char(c: char) -> bool {
    matches!(
        u32::from(c),
        0x0000..=0x001F
            | 0x007F..=0x009F
            | 0x00AD
            | 0x034F
            | 0x061C
            | 0x180B..=0x180F
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0xFE00..=0xFE0F
            | 0xFEFF
            | 0xE0000..=0xE0FFF
    )
}

/// Returns `true` for variation selectors and tag characters that belong to
/// the preceding glyph's Unicode text in `/ToUnicode` even though they draw no
/// glyph of their own.
pub(crate) fn is_preserved_variation_or_tag(c: char) -> bool {
    matches!(
        u32::from(c),
        0xFE00..=0xFE0F | 0xE0020..=0xE007F | 0xE0100..=0xE01EF
    )
}

/// Returns `true` for Emoji Fitzpatrick skin-tone modifiers (`U+1F3FB..=U+1F3FF`).
fn is_emoji_modifier(c: char) -> bool {
    matches!(u32::from(c), 0x1F3FB..=0x1F3FF)
}

/// Returns `true` for Unicode `Regional_Indicator` code points (`U+1F1E6..=U+1F1FF`).
fn is_regional_indicator(c: char) -> bool {
    matches!(u32::from(c), 0x1F1E6..=0x1F1FF)
}

/// Returns `true` for Unicode `Extended_Pictographic` characters that can begin
/// or participate in emoji modifier and ZWJ sequences.
pub(crate) fn is_extended_pictographic(c: char) -> bool {
    matches!(
        u32::from(c),
        0x00A9
            | 0x00AE
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x2199
            | 0x21A9..=0x21AA
            | 0x231A..=0x231B
            | 0x2328
            | 0x23CF
            | 0x23E9..=0x23F3
            | 0x23F8..=0x23FA
            | 0x24C2
            | 0x25AA..=0x25AB
            | 0x25B6
            | 0x25C0
            | 0x25FB..=0x25FE
            | 0x2600..=0x27BF
            | 0x2934..=0x2935
            | 0x2B05..=0x2B07
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
            | 0x1F000..=0x1FAFF
    )
}

/// Returns `true` for UAX #29 `Extend` and `SpacingMark` characters that attach
/// to the preceding base character in an extended grapheme cluster.
fn is_grapheme_extend(c: char) -> bool {
    let cp = u32::from(c);
    if cp < 0x0300 {
        return false;
    }
    matches!(
        cp,
        0x0300..=0x036F // Combining Diacritical Marks
            | 0x0483..=0x0489 // Cyrillic combining marks
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7 // Hebrew marks
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED // Arabic marks
            | 0x0711
            | 0x0730..=0x074A // Syriac
            | 0x08D3..=0x08E1
            | 0x08E3..=0x08FF // Arabic Extended-A
            | 0x0900..=0x0903
            | 0x093A..=0x094F
            | 0x0951..=0x0957
            | 0x0962..=0x0963 // Devanagari marks/matras/virama
            | 0x0981..=0x0983
            | 0x09BC
            | 0x09BE..=0x09C4
            | 0x09C7..=0x09C8
            | 0x09CB..=0x09CD
            | 0x09D7
            | 0x09E2..=0x09E3 // Bengali
            | 0x0A01..=0x0A03
            | 0x0A3C
            | 0x0A3E..=0x0A42
            | 0x0A47..=0x0A48
            | 0x0A4B..=0x0A4D
            | 0x0A51
            | 0x0A70..=0x0A71
            | 0x0A75 // Gurmukhi
            | 0x0A81..=0x0A83
            | 0x0ABC
            | 0x0ABE..=0x0AC5
            | 0x0AC7..=0x0AC9
            | 0x0ACB..=0x0ACD
            | 0x0AE2..=0x0AE3 // Gujarati
            | 0x0B01..=0x0B03
            | 0x0B3C
            | 0x0B3E..=0x0B44
            | 0x0B47..=0x0B48
            | 0x0B4B..=0x0B4D
            | 0x0B55..=0x0B57
            | 0x0B62..=0x0B63 // Oriya
            | 0x0B82
            | 0x0BBE..=0x0BC2
            | 0x0BC6..=0x0BC8
            | 0x0BCA..=0x0BCD
            | 0x0BD7 // Tamil
            | 0x0C00..=0x0C04
            | 0x0C3C
            | 0x0C3E..=0x0C44
            | 0x0C46..=0x0C48
            | 0x0C4A..=0x0C4D
            | 0x0C55..=0x0C56
            | 0x0C62..=0x0C63 // Telugu
            | 0x0C81..=0x0C83
            | 0x0CBC
            | 0x0CBE..=0x0CC4
            | 0x0CC6..=0x0CC8
            | 0x0CCA..=0x0CCD
            | 0x0CD5..=0x0CD6
            | 0x0CE2..=0x0CE3 // Kannada
            | 0x0D00..=0x0D03
            | 0x0D3B..=0x0D3C
            | 0x0D3E..=0x0D44
            | 0x0D46..=0x0D48
            | 0x0D4A..=0x0D4D
            | 0x0D57
            | 0x0D62..=0x0D63 // Malayalam
            | 0x0D81..=0x0D83
            | 0x0DCA
            | 0x0DCF..=0x0DD4
            | 0x0DD6
            | 0x0DD8..=0x0DDF
            | 0x0DF2..=0x0DF3 // Sinhala
            | 0x0E31
            | 0x0E33..=0x0E3A
            | 0x0E47..=0x0E4E // Thai marks
            | 0x0EB1
            | 0x0EB3..=0x0EBC
            | 0x0EC8..=0x0ECE // Lao marks
            | 0x0F18..=0x0F19
            | 0x0F35
            | 0x0F37
            | 0x0F39
            | 0x0F3E..=0x0F3F
            | 0x0F71..=0x0F84
            | 0x0F86..=0x0F87
            | 0x0F8D..=0x0FBC
            | 0x0FC6 // Tibetan
            | 0x102B..=0x103E
            | 0x1056..=0x1059
            | 0x105E..=0x1060
            | 0x1062..=0x1064
            | 0x1067..=0x106D
            | 0x1071..=0x1074
            | 0x1082..=0x108D
            | 0x108F
            | 0x109A..=0x109D // Myanmar
            | 0x135D..=0x135F // Ethiopic
            | 0x17B4..=0x17D3
            | 0x17DD // Khmer
            | 0x1AB0..=0x1AFF // Combining Diacritical Marks Extended
            | 0x1DC0..=0x1DFF // Combining Diacritical Marks Supplement
            | 0x200C // ZWNJ
            | 0x20D0..=0x20FF // Combining Diacritical Marks for Symbols
            | 0x2DE0..=0x2DFF // Cyrillic Extended-A
            | 0x302A..=0x302F
            | 0x3099..=0x309A // Kana voicing marks
            | 0xA66F..=0xA672
            | 0xA674..=0xA67D
            | 0xA69E..=0xA69F // Cyrillic Extended-B
            | 0xA8E0..=0xA8F1 // Devanagari Extended
            | 0xFE00..=0xFE0F // Variation Selectors
            | 0xFE20..=0xFE2F // Combining Half Marks
            | 0xFF9E..=0xFF9F // Halfwidth Kana voicing marks
            | 0x1F3FB..=0x1F3FF // Emoji Fitzpatrick skin-tone modifiers
            | 0xE0020..=0xE007F // Tag characters
            | 0xE0100..=0xE01EF // Variation Selectors Supplement
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HangulKind {
    None,
    L,
    V,
    T,
    Lv,
    Lvt,
}

fn hangul_kind(c: char) -> HangulKind {
    match u32::from(c) {
        0x1100..=0x115F | 0xA960..=0xA97C => HangulKind::L,
        0x1160..=0x11A7 | 0xD7B0..=0xD7C6 => HangulKind::V,
        0x11A8..=0x11FF | 0xD7CB..=0xD7FB => HangulKind::T,
        cp @ 0xAC00..=0xD7A3 => {
            if (cp - 0xAC00).is_multiple_of(28) {
                HangulKind::Lv
            } else {
                HangulKind::Lvt
            }
        }
        _ => HangulKind::None,
    }
}

/// Segments `text` into extended grapheme cluster byte ranges (UAX #29).
///
/// Keeps base letters with combining marks, Hangul Jamo sequences, variation
/// sequences, emoji modifier sequences (skin tones), emoji ZWJ sequences,
/// regional indicator flag pairs, and CRLF together in one cluster.
pub fn grapheme_clusters(text: &str) -> Vec<Range<usize>> {
    if text.is_empty() {
        return Vec::new();
    }
    if text.is_ascii() {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                out.push(i..i + 2);
                i += 2;
            } else {
                out.push(i..i + 1);
                i += 1;
            }
        }
        return out;
    }

    let mut out = Vec::new();
    let mut iter = text.char_indices();
    let Some((mut start, mut prev)) = iter.next() else {
        return out;
    };
    let mut ri_odd = is_regional_indicator(prev);
    let mut ext_pict_chain = is_extended_pictographic(prev);
    let mut prev_was_ext_pict_zwj = false;

    for (idx, curr) in iter {
        let join = if prev == '\r' && curr == '\n' {
            true
        } else if prev == '\r' || prev == '\n' || curr == '\r' || curr == '\n' {
            false
        } else if curr == '\u{200D}' {
            // GB9: Do not break before ZWJ.
            true
        } else if is_grapheme_extend(curr) {
            // GB9 / GB9a: Do not break before Extend or SpacingMark.
            true
        } else if prev_was_ext_pict_zwj && is_extended_pictographic(curr) {
            // GB11: ExtPict Extend* ZWJ x ExtPict.
            true
        } else if is_regional_indicator(prev) && is_regional_indicator(curr) && ri_odd {
            // GB12/GB13: Pair regional indicators.
            true
        } else {
            // GB6/GB7/GB8: Hangul syllable sequences.
            matches!(
                (hangul_kind(prev), hangul_kind(curr)),
                (
                    HangulKind::L,
                    HangulKind::L | HangulKind::V | HangulKind::Lv | HangulKind::Lvt
                ) | (
                    HangulKind::Lv | HangulKind::V,
                    HangulKind::V | HangulKind::T
                ) | (HangulKind::Lvt | HangulKind::T, HangulKind::T)
            )
        };

        if !join {
            out.push(start..idx);
            start = idx;
            ri_odd = is_regional_indicator(curr);
            ext_pict_chain = is_extended_pictographic(curr);
            prev_was_ext_pict_zwj = false;
        } else {
            if is_regional_indicator(curr) {
                ri_odd = !ri_odd;
            } else {
                ri_odd = false;
            }
            if curr == '\u{200D}' {
                prev_was_ext_pict_zwj = ext_pict_chain;
            } else if is_grapheme_extend(curr) {
                prev_was_ext_pict_zwj = false;
            } else if is_extended_pictographic(curr) {
                ext_pict_chain = true;
                prev_was_ext_pict_zwj = false;
            } else {
                ext_pict_chain = false;
                prev_was_ext_pict_zwj = false;
            }
        }
        prev = curr;
    }
    out.push(start..text.len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice_clusters(text: &str) -> Vec<&str> {
        grapheme_clusters(text)
            .into_iter()
            .map(|r| &text[r])
            .collect()
    }

    #[test]
    fn segments_combining_marks_emoji_zwj_and_variation_sequences() {
        assert_eq!(slice_clusters("a\r\nb"), vec!["a", "\r\n", "b"]);
        // Base letter + combining mark stays one cluster.
        assert_eq!(slice_clusters("q\u{0307}x"), vec!["q\u{0307}", "x"]);
        // Emoji + skin tone modifier stays one cluster.
        assert_eq!(slice_clusters("hi 👍🏽!"), vec!["h", "i", " ", "👍🏽", "!"]);
        // Emoji ZWJ sequence stays one cluster.
        assert_eq!(slice_clusters("A👩‍💻B"), vec!["A", "👩‍💻", "B"]);
        assert_eq!(slice_clusters("👨‍👩‍👧"), vec!["👨‍👩‍👧"]);
        // Variation sequence stays one cluster.
        assert_eq!(
            slice_clusters("☺\u{FE0E}❤\u{FE0F}"),
            vec!["☺\u{FE0E}", "❤\u{FE0F}"]
        );
        // Regional indicator flag pair stays one cluster.
        assert_eq!(slice_clusters("🇫🇷🇺🇸"), vec!["🇫🇷", "🇺🇸"]);
    }

    #[test]
    fn fallback_tier_ordering_matches_specification() {
        assert!(FallbackTier::Selected < FallbackTier::SameFamilyStyle);
        assert!(FallbackTier::SameFamilyStyle < FallbackTier::DocumentScriptLang);
        assert!(FallbackTier::DocumentScriptLang < FallbackTier::CharacterScript);
        assert!(FallbackTier::CharacterScript < FallbackTier::LastResort);
    }

    #[test]
    fn script_id_classifies_all_required_scripts() {
        assert_eq!(ScriptId::of('A'), ScriptId::Latin);
        assert_eq!(ScriptId::of('Ω'), ScriptId::Greek);
        assert_eq!(ScriptId::of('Ж'), ScriptId::Cyrillic);
        assert_eq!(ScriptId::of('Ա'), ScriptId::Armenian);
        assert_eq!(ScriptId::of('ა'), ScriptId::Georgian);
        assert_eq!(ScriptId::of('א'), ScriptId::Hebrew);
        assert_eq!(ScriptId::of('م'), ScriptId::Arabic);
        assert_eq!(ScriptId::of('न'), ScriptId::Devanagari);
        assert_eq!(ScriptId::of('ก'), ScriptId::Thai);
        assert_eq!(ScriptId::of('中'), ScriptId::Han);
        assert_eq!(ScriptId::of('あ'), ScriptId::Kana);
        assert_eq!(ScriptId::of('한'), ScriptId::Hangul);
        assert_eq!(ScriptId::of('～'), ScriptId::FullwidthPunct);
        assert_eq!(ScriptId::of('𝐀'), ScriptId::Math);
        assert_eq!(ScriptId::of('→'), ScriptId::Symbols);
        assert_eq!(ScriptId::of('┌'), ScriptId::Symbols);
        assert_eq!(ScriptId::of('👍'), ScriptId::Emoji);
        assert_eq!(ScriptId::for_cluster("👍🏽"), ScriptId::Emoji);
        assert_eq!(ScriptId::for_cluster("👩‍💻"), ScriptId::Emoji);
    }
}
