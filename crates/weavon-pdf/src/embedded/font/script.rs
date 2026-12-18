use super::*;

/// Returns `true` for an invisible formatting character.
pub(super) fn is_format(c: char) -> bool {
    matches!(u32::from(c), 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0xFEFF | 0xAD)
}

/// The script of a character that no embedded font has, for the warning
/// `W_PDF_GLYPH_MISSING`. A script with a font pack has only the blocks
/// that the pack fonts cover; the cmap tables of the pinned files show the
/// coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Script {
    /// Precomposed syllables and compatibility jamo: Nanum Gothic has them.
    Hangul,
    /// Standalone or archaic conjoining jamo that did not compose to Hangul syllables.
    HangulJamo,
    Kana,
    /// The CJK ideographs, radicals, strokes, Bopomofo, punctuation and
    /// fullwidth forms that Chocolate Classical Sans has.
    Han,
    /// The CJK ideographs of the supplementary planes and the DPRK
    /// compatibility ideographs: the packs have only a small part of them.
    RareHan,
    Arabic,
    Hebrew,
    Vietnamese,
    LatinExtended,
    Greek,
    Cyrillic,
    Devanagari,
    Bengali,
    Gurmukhi,
    Gujarati,
    Oriya,
    Tamil,
    Telugu,
    Kannada,
    Malayalam,
    Sinhala,
    Thai,
    Lao,
    Tibetan,
    Myanmar,
    Khmer,
    Georgian,
    Armenian,
    Ethiopic,
    Math,
    Symbols,
    Emoji,
    Other,
}

impl Script {
    pub(super) fn of(c: char) -> Script {
        match u32::from(c) {
            0x3131..=0x3163 | 0x3165..=0x318E | 0xAC00..=0xD7A3 => Script::Hangul,
            0x1100..=0x11FF | 0x3164 | 0xA960..=0xA97F | 0xD7B0..=0xD7FF | 0xFFA0..=0xFFDC => {
                Script::HangulJamo
            }
            0x3041..=0x3096 | 0x3099..=0x30FF | 0x31F0..=0x31FF | 0xFF61..=0xFF9F => Script::Kana,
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
            | 0xF900..=0xFA6D
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE4F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0xFFE8..=0xFFEE => Script::Han,
            0xFA70..=0xFAD9 | 0x20000..=0x3FFFF => Script::RareHan,
            0x0600..=0x06FF
            | 0x0750..=0x077F
            | 0x08A0..=0x08FF
            | 0xFB50..=0xFDFF
            | 0xFE70..=0xFEFF => Script::Arabic,
            0x0590..=0x05FF | 0xFB1D..=0xFB4F => Script::Hebrew,
            0x1EA0..=0x1EF9 | 0x20AB => Script::Vietnamese,
            0x0180..=0x024F | 0x0300..=0x036F | 0x1E00..=0x1E9F | 0x1EFA..=0x1EFF => {
                Script::LatinExtended
            }
            0x0370..=0x03FF | 0x1F00..=0x1FFF => Script::Greek,
            0x0400..=0x052F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => Script::Cyrillic,
            0x0900..=0x097F | 0xA8E0..=0xA8FF => Script::Devanagari,
            0x0980..=0x09FF => Script::Bengali,
            0x0A00..=0x0A7F => Script::Gurmukhi,
            0x0A80..=0x0AFF => Script::Gujarati,
            0x0B00..=0x0B7F => Script::Oriya,
            0x0B80..=0x0BFF => Script::Tamil,
            0x0C00..=0x0C7F => Script::Telugu,
            0x0C80..=0x0CFF => Script::Kannada,
            0x0D00..=0x0D7F => Script::Malayalam,
            0x0D80..=0x0DFF => Script::Sinhala,
            0x0E00..=0x0E7F => Script::Thai,
            0x0E80..=0x0EFF => Script::Lao,
            0x0F00..=0x0FFF => Script::Tibetan,
            0x1000..=0x109F | 0xA9E0..=0xA9FF | 0xAA60..=0xAA7F => Script::Myanmar,
            0x1780..=0x17FF | 0x19E0..=0x19FF => Script::Khmer,
            0x10A0..=0x10FF | 0x1C90..=0x1CBF | 0x2D00..=0x2D2F => Script::Georgian,
            0x0530..=0x058F | 0xFB13..=0xFB17 => Script::Armenian,
            0x1200..=0x139F | 0x2D80..=0x2DDF | 0xAB00..=0xAB2F => Script::Ethiopic,
            0x2190..=0x21FF | 0x2500..=0x25FF | 0x27F0..=0x27FF | 0x2900..=0x297F => {
                Script::Symbols
            }
            0x2200..=0x22FF | 0x27C0..=0x27EF | 0x2980..=0x2AFF | 0x1D400..=0x1D7FF => Script::Math,
            0x2600..=0x27BF | 0x1F000..=0x1FAFF => Script::Emoji,
            _ => Script::Other,
        }
    }

    /// The name of the script in the warning.
    pub(super) fn name(self) -> &'static str {
        match self {
            Script::Hangul => "Korean (Hangul)",
            Script::HangulJamo => "Korean (Hangul Jamo)",
            Script::Kana => "Japanese (kana)",
            Script::Han => "Chinese/Japanese (CJK)",
            Script::RareHan => "rare CJK ideograph",
            Script::Arabic => "Arabic",
            Script::Hebrew => "Hebrew",
            Script::Vietnamese => "Vietnamese",
            Script::LatinExtended => "Latin Extended",
            Script::Greek => "Greek",
            Script::Cyrillic => "Cyrillic",
            Script::Devanagari => "Devanagari",
            Script::Bengali => "Bengali",
            Script::Gurmukhi => "Gurmukhi",
            Script::Gujarati => "Gujarati",
            Script::Oriya => "Oriya",
            Script::Tamil => "Tamil",
            Script::Telugu => "Telugu",
            Script::Kannada => "Kannada",
            Script::Malayalam => "Malayalam",
            Script::Sinhala => "Sinhala",
            Script::Thai => "Thai",
            Script::Lao => "Lao",
            Script::Tibetan => "Tibetan",
            Script::Myanmar => "Myanmar",
            Script::Khmer => "Khmer",
            Script::Georgian => "Georgian",
            Script::Armenian => "Armenian",
            Script::Ethiopic => "Ethiopic",
            Script::Math => "math symbol",
            Script::Symbols => "arrow or box-drawing symbol",
            Script::Emoji => "emoji or pictograph",
            Script::Other => "other script or Unicode symbol",
        }
    }

    /// Names the font (or font pack / system family) that is missing for this
    /// script so the missing-glyph diagnostic identifies what to install or
    /// supply.
    pub(super) fn missing_font_name(self) -> &'static str {
        match self {
            Script::Hangul | Script::HangulJamo => {
                "Nanum Gothic or a Korean font (Apple SD Gothic Neo / Malgun Gothic / Noto Sans KR)"
            }
            Script::Kana => "Kosugi or a Japanese font (Hiragino Sans / Meiryo / Noto Sans JP)",
            Script::Han | Script::RareHan => {
                "Chocolate Classical Sans or a CJK font (PingFang / STHeiti / Microsoft YaHei / Noto Sans CJK)"
            }
            Script::Arabic => {
                "Droid Naskh or an Arabic font (Geeza Pro / SF Arabic / Noto Sans Arabic)"
            }
            Script::Hebrew => "a Hebrew font (Arial Hebrew / Noto Sans Hebrew)",
            Script::Vietnamese | Script::LatinExtended => {
                "a Latin Extended font (Arimo / Noto Sans / Liberation Sans)"
            }
            Script::Greek => "a Greek font (Arimo / Times New Roman / Noto Sans)",
            Script::Cyrillic => "a Cyrillic font (Arimo / Times New Roman / Noto Sans)",
            Script::Devanagari => "a Devanagari font (Kohinoor Devanagari / Noto Sans Devanagari)",
            Script::Bengali => "a Bengali font (Kohinoor Bangla / Noto Sans Bengali)",
            Script::Gurmukhi => "a Gurmukhi font (Mukta Mahee / Noto Sans Gurmukhi)",
            Script::Gujarati => "a Gujarati font (Kohinoor Gujarati / Noto Sans Gujarati)",
            Script::Oriya => "an Oriya font (Noto Sans Oriya)",
            Script::Tamil => "a Tamil font (Tamil Sangam MN / Noto Sans Tamil)",
            Script::Telugu => "a Telugu font (Kohinoor Telugu / Noto Sans Telugu)",
            Script::Kannada => "a Kannada font (Noto Sans Kannada)",
            Script::Malayalam => "a Malayalam font (Malayalam Sangam MN / Noto Sans Malayalam)",
            Script::Sinhala => "a Sinhala font (Sinhala Sangam MN / Noto Sans Sinhala)",
            Script::Thai => "a Thai font (Thonburi / Noto Sans Thai)",
            Script::Lao => "a Lao font (Lao Sangam MN / Noto Sans Lao)",
            Script::Tibetan => "a Tibetan font (Kailasa / Noto Serif Tibetan)",
            Script::Myanmar => "a Myanmar font (Noto Sans Myanmar)",
            Script::Khmer => "a Khmer font (Khmer Sangam MN / Noto Sans Khmer)",
            Script::Georgian => "a Georgian font (SF Georgian / Noto Sans Georgian)",
            Script::Armenian => "an Armenian font (Noto Sans Armenian / Mshtakan)",
            Script::Ethiopic => "an Ethiopic font (Kefa / Noto Sans Ethiopic)",
            Script::Math => "STIX Two Math (or Cambria Math / Latin Modern Math)",
            Script::Symbols => {
                "a Unicode symbol font (Apple Symbols / DejaVu Sans / Noto Sans Symbols)"
            }
            Script::Emoji => "a vector emoji font (Noto Emoji / Segoe UI Emoji)",
            Script::Other => "a Unicode font covering these code points",
        }
    }

    /// The argument of `weavon setup --fonts` that installs a font for the
    /// script, if a font pack has the script.
    pub(super) fn pack(self) -> Option<&'static str> {
        match self {
            Script::Hangul | Script::Kana | Script::Han => Some("cjk"),
            Script::Arabic => Some("arabic"),
            Script::Math => Some("math"),
            _ => None,
        }
    }

    /// The argument of `weavon setup --fonts` that installs a font for `c`,
    /// checked against the exact `cmap` coverage of the pinned pack fonts.
    pub(super) fn pack_for(self, c: char) -> Option<&'static str> {
        self.pack()
            .filter(|pack| super::super::pack_coverage::covers(pack, c))
    }

    /// The help text of the warning.
    pub(super) fn help_for(self, pack: Option<&'static str>) -> String {
        match pack {
            Some(pack) => weavon_ast::join_text!("Run `weavon setup --fonts ", pack, "`, set `pdf-font` metadata to a local TTF/OTF/TTC, or use `--pdf-engine=lualatex`."),
            None if self == Script::HangulJamo => "Modern decomposed Hangul composes automatically to syllables. For standalone or archaic Hangul Jamo, set `pdf-font` metadata to a local TTF/OTF/TTC with jamo glyphs, or use `--pdf-engine=lualatex`.".to_owned(),
            None => "Set `pdf-font` metadata to a local TTF/OTF/TTC with these characters, or use `--pdf-engine=lualatex`.".to_owned(),
        }
    }
}

/// The CJK language of a document, which selects the first font pack and
/// the face of a collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum CjkLang {
    ChineseSimplified,
    ChineseTraditional,
    Japanese,
    Korean,
}

impl CjkLang {
    /// Returns the language of a BCP-47 tag, for example `zh-Hans` or
    /// `ko-KR`, or `None` for another language. A `zh` tag without a script
    /// or region subtag is Simplified Chinese.
    pub(super) fn from_tag(tag: &str) -> Option<Self> {
        let mut parts = tag.split(['-', '_']);
        let primary = parts.next()?.to_ascii_lowercase();
        weavon_ast::match_name! { primary.as_str(),
            "zh" => {
                let subtag = parts.next().unwrap_or("").to_ascii_lowercase();
                Some(weavon_ast::match_name! { subtag.as_str(),
                    "hant" | "tw" | "hk" | "mo" => Self::ChineseTraditional,
                    _ => Self::ChineseSimplified,
                })
            },
            "ja" => Some(Self::Japanese),
            "ko" => Some(Self::Korean),
            _ => None,
        }
    }

    /// The id of the font pack for the language, as in `FONT_PACKS`.
    pub(super) fn pack(self) -> &'static str {
        match self {
            Self::ChineseSimplified | Self::ChineseTraditional => "chinese",
            Self::Japanese => "japanese",
            Self::Korean => "korean",
        }
    }

    /// The pack ids in preference order. Japanese is already first in
    /// `FONT_PACKS`, so it keeps the default order.
    pub(super) fn preferred_packs(self) -> &'static [&'static str] {
        match self {
            Self::ChineseSimplified | Self::ChineseTraditional => {
                &["chinese", "japanese", "korean", "arabic", "math"]
            }
            Self::Korean => &["korean", "chinese", "japanese", "arabic", "math"],
            Self::Japanese => &[],
        }
    }
}

/// Returns the CJK language of `doc`: the language tag when it names one,
/// else the script of the text.
///
/// Hiragana decides first, then Hangul, then Han. Katakana alone does not
/// select Japanese, because a Chinese document often quotes Japanese names
/// in katakana.
/// `true` for a character of a run of Chinese or Japanese text: a Han
/// ideograph, a kana letter or a CJK punctuation mark. Hangul is not in the
/// set, as a Korean face, and not the Chinese or Japanese face of the run,
/// gives it.
pub(in super::super) fn is_han_run_char(c: char) -> bool {
    super::super::cjk::is_unambiguous_cjk(c)
        && super::super::cjk::classify_char(c) != super::super::cjk::CjkClass::Hangul
}

/// `true` when the language tag `tag` names Chinese, Japanese or Korean.
pub(in super::super) fn is_cjk_lang_tag(tag: &str) -> bool {
    CjkLang::from_tag(tag).is_some()
}

pub(in super::super) fn document_cjk_lang(doc: &Pandoc, tag: &str) -> Option<CjkLang> {
    if let Some(lang) = CjkLang::from_tag(tag) {
        return Some(lang);
    }
    #[derive(Default)]
    struct Counts {
        hiragana: usize,
        hangul: usize,
        han: usize,
    }
    impl Counts {
        fn add(&mut self, text: &str) {
            for c in text.chars() {
                match u32::from(c) {
                    0x3040..=0x309F => self.hiragana += 1,
                    0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7AF => {
                        self.hangul += 1;
                    }
                    0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF => {
                        self.han += 1;
                    }
                    _ => {}
                }
            }
        }
    }
    impl Visitor for Counts {
        fn inline(&mut self, inline: &Inline) {
            match inline {
                Inline::Str(text) => self.add(text.as_str()),
                Inline::Code(content) => self.add(content.1.as_str()),
                _ => {}
            }
        }
        fn block(&mut self, block: &Block) {
            if let Block::CodeBlock(content) = block {
                self.add(content.1.as_str());
            }
        }
    }
    let mut counts = Counts::default();
    query(doc, &mut counts);
    if counts.hiragana > 0 {
        Some(CjkLang::Japanese)
    } else if counts.hangul > 0 {
        Some(CjkLang::Korean)
    } else if counts.han > 0 {
        Some(CjkLang::ChineseSimplified)
    } else {
        None
    }
}
