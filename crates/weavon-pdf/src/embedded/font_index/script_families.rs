use super::*;

pub(super) fn preferred_families(
    script: ScriptId,
    body_class: FontClass,
) -> impl Iterator<Item = &'static str> {
    let names = match (script, body_class) {
        (ScriptId::Arabic, FontClass::Serif) => ARABIC_SERIF,
        (ScriptId::Arabic, FontClass::Sans) => ARABIC_SANS,
        (ScriptId::Hebrew, FontClass::Serif) => HEBREW_SERIF,
        (ScriptId::Hebrew, FontClass::Sans) => HEBREW_SANS,
        (ScriptId::Devanagari, FontClass::Serif) => DEVANAGARI_SERIF,
        (ScriptId::Devanagari, FontClass::Sans) => DEVANAGARI_SANS,
        (ScriptId::Thai, FontClass::Serif) => THAI_SERIF,
        (ScriptId::Thai, FontClass::Sans) => THAI_SANS,
        (ScriptId::Armenian, FontClass::Serif) => ARMENIAN_SERIF,
        (ScriptId::Armenian, FontClass::Sans) => ARMENIAN_SANS,
        (ScriptId::Georgian, FontClass::Serif) => GEORGIAN_SERIF,
        (ScriptId::Georgian, FontClass::Sans) => GEORGIAN_SANS,
        (ScriptId::Hangul, FontClass::Serif) => HANGUL_SERIF,
        (ScriptId::Hangul, FontClass::Sans) => HANGUL_SANS,
        (ScriptId::Kana, FontClass::Serif) => KANA_SERIF,
        (ScriptId::Kana, FontClass::Sans) => KANA_SANS,
        (ScriptId::Han | ScriptId::FullwidthPunct, FontClass::Serif) => HAN_SERIF,
        (ScriptId::Han | ScriptId::FullwidthPunct, FontClass::Sans) => HAN_SANS,
        (ScriptId::Math, _) => MATH,
        (ScriptId::Symbols, _) => SYMBOLS,
        (ScriptId::Emoji, _) => EMOJI,
        (ScriptId::Greek | ScriptId::Cyrillic | ScriptId::Latin, FontClass::Serif) => LATIN_SERIF,
        (ScriptId::Greek | ScriptId::Cyrillic | ScriptId::Latin, FontClass::Sans) => LATIN_SANS,
        _ => "",
    };
    names.split_terminator('|')
}

// One string per list avoids a pointer and a relocation for each name.
macro_rules! families {
    ($($name:literal,)+) => { concat!($($name, "|",)+) };
}

const ARABIC_SERIF: &str = families![
    "geeza pro",
    "geezapro",
    "noto naskh arabic",
    "notonaskharabic",
    "amiri",
    "times new roman",
    "al nile",
    "damascus",
    "arial",
];

const ARABIC_SANS: &str = families![
    "sf arabic",
    "sfarabic",
    "geeza pro",
    "geezapro",
    "damascus",
    "noto sans arabic",
    "notosansarabic",
    "arial",
    "tahoma",
    "segoe ui",
];

const HEBREW_SERIF: &str = families![
    "times new roman",
    "noto serif hebrew",
    "frank ruehl",
    "david",
    "arial hebrew",
    "arialhb",
    "sf hebrew",
    "sfhebrew",
];

const HEBREW_SANS: &str = families![
    "arial hebrew",
    "arialhb",
    "sf hebrew",
    "sfhebrew",
    "noto sans hebrew",
    "notosanshebrew",
    "arial",
    "tahoma",
    "segoe ui",
];

const DEVANAGARI_SERIF: &str = families![
    "devanagari mt",
    "devanagarimt",
    "itf devanagari",
    "itfdevanagari",
    "noto serif devanagari",
    "kohinoor devanagari",
    "kohinoor",
];

const DEVANAGARI_SANS: &str = families![
    "kohinoor devanagari",
    "kohinoor",
    "devanagari sangam",
    "noto sans devanagari",
    "notosansdevanagari",
    "nirmala ui",
    "mangal",
];

const THAI_SERIF: &str = families![
    "angsana",
    "cordia",
    "noto serif thai",
    "thonburi",
    "sathu",
    "ayuthaya",
];

const THAI_SANS: &str = families![
    "thonburi",
    "noto sans thai",
    "notosansthai",
    "sukhumvit",
    "ayuthaya",
    "krungthep",
    "sathu",
    "tahoma",
    "leelawadee",
];

const ARMENIAN_SERIF: &str = families![
    "mshtakan",
    "noto serif armenian",
    "sylfaen",
    "noto sans armenian",
    "sf armenian",
    "sfarmenian",
];

const ARMENIAN_SANS: &str = families![
    "noto sans armenian",
    "notosansarmenian",
    "sf armenian",
    "sfarmenian",
    "mshtakan",
    "dejavu sans",
    "segoe ui",
];

const GEORGIAN_SERIF: &str = families![
    "noto serif georgian",
    "sylfaen",
    "sf georgian",
    "sfgeorgian",
    "noto sans georgian",
    "dejavu serif",
];

const GEORGIAN_SANS: &str = families![
    "sf georgian",
    "sfgeorgian",
    "noto sans georgian",
    "notosansgeorgian",
    "dejavu sans",
    "segoe ui",
    "menlo",
];

const HANGUL_SERIF: &str = families![
    "applemyungjo",
    "myungjo",
    "myeongjo",
    "batang",
    "noto serif kr",
    "noto serif cjk kr",
    "nanum myeongjo",
];

const HANGUL_SANS: &str = families![
    "apple sd gothic",
    "applesdgothic",
    "malgun",
    "nanum gothic",
    "nanumgothic",
    "noto sans kr",
    "noto sans cjk kr",
    "applegothic",
    "gulim",
    "dotum",
];

const KANA_SERIF: &str = families![
    "hiragino mincho",
    "hiramin",
    "yu mincho",
    "yumin",
    "ms mincho",
    "noto serif jp",
    "noto serif cjk jp",
    "ipam",
];

const KANA_SANS: &str = families![
    "hiragino sans",
    "hiragino kaku",
    "hirakaku",
    "meiryo",
    "yu gothic",
    "yugoth",
    "noto sans jp",
    "noto sans cjk jp",
    "aquakana",
    "ipag",
    "stheiti",
];

const HAN_SERIF: &str = families![
    "songti",
    "simsun",
    "mingliu",
    "hiragino mincho",
    "noto serif cjk",
    "noto serif sc",
];

const HAN_SANS: &str = families![
    "stheiti",
    "pingfang",
    "msyh",
    "microsoft yahei",
    "hiragino sans",
    "apple sd gothic",
    "applesdgothic",
    "noto sans cjk",
    "noto sans sc",
];

const MATH: &str = families![
    "stix two math",
    "stixtwomath",
    "stixgeneral",
    "stix general",
    "cambria math",
    "latin modern math",
    "dejavu math",
    "apple symbols",
];

const SYMBOLS: &str = families![
    "apple symbols",
    "applesymbols",
    "dejavu sans",
    "noto sans symbols",
    "segoe ui symbol",
    "menlo",
    "arial unicode",
];

const EMOJI: &str = families![
    "noto emoji",
    "notoemoji",
    "segoe ui emoji",
    "symbola",
    "apple symbols",
];

const LATIN_SERIF: &str = families![
    "times new roman",
    "georgia",
    "stix two text",
    "liberation serif",
    "dejavu serif",
    "noto serif",
    "pt serif",
    "cambria",
];

const LATIN_SANS: &str = families![
    "arial",
    "helvetica",
    "liberation sans",
    "dejavu sans",
    "noto sans",
    "segoe ui",
    "geneva",
    "avenir",
];
