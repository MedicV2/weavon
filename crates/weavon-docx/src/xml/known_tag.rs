use super::*;

/// Compact classification of the hottest OOXML local element names, packed into
/// 7 bits of [`ElemData::attr_meta`] for O(1) integer dispatch without slice compares.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KnownTag {
    Other = 0,
    P,
    R,
    T,
    B,
    I,
    U,
    Br,
    Cr,
    Tr,
    Tc,
    Jc,
    PPr,
    RPr,
    Tbl,
    Tab,
    Ins,
    Del,
    Sdt,
    Ind,
    Sym,
    Ilvl,
    PBdr,
    Pict,
    TcPr,
    TrPr,
    PgSz,
    Body,
    NumPr,
    NumId,
    TblPr,
    Style,
    PgMar,
    PStyle,
    RStyle,
    RFonts,
    SectPr,
    MoveTo,
    Object,
    Strike,
    FldChar,
    DelText,
    Drawing,
    TblGrid,
    FramePr,
    DStrike,
    MoveFrom,
    SmartTag,
    Footnote,
    Endnote,
    Hyperlink,
    InstrText,
    FldSimple,
    CustomXml,
    SmallCaps,
    Caps,
    VertAlign,
    Highlight,
    SdtContent,
    SdtPr,
    BookmarkStart,
    CommentRangeStart,
    CommentRangeEnd,
    FootnoteReference,
    EndnoteReference,
    SoftHyphen,
    NoBreakHyphen,
    DelInstrText,
    OMath,
    OMathPara,
    AlternateContent,
    Choice,
    Fallback,
    Rtl,
}

const _: () = assert!(KnownTag::Rtl as u32 <= KNOWN_TAG_MASK);

impl KnownTag {
    #[inline]
    pub(super) fn from_bits(bits: u8) -> Self {
        match bits {
            1 => Self::P,
            2 => Self::R,
            3 => Self::T,
            4 => Self::B,
            5 => Self::I,
            6 => Self::U,
            7 => Self::Br,
            8 => Self::Cr,
            9 => Self::Tr,
            10 => Self::Tc,
            11 => Self::Jc,
            12 => Self::PPr,
            13 => Self::RPr,
            14 => Self::Tbl,
            15 => Self::Tab,
            16 => Self::Ins,
            17 => Self::Del,
            18 => Self::Sdt,
            19 => Self::Ind,
            20 => Self::Sym,
            21 => Self::Ilvl,
            22 => Self::PBdr,
            23 => Self::Pict,
            24 => Self::TcPr,
            25 => Self::TrPr,
            26 => Self::PgSz,
            27 => Self::Body,
            28 => Self::NumPr,
            29 => Self::NumId,
            30 => Self::TblPr,
            31 => Self::Style,
            32 => Self::PgMar,
            33 => Self::PStyle,
            34 => Self::RStyle,
            35 => Self::RFonts,
            36 => Self::SectPr,
            37 => Self::MoveTo,
            38 => Self::Object,
            39 => Self::Strike,
            40 => Self::FldChar,
            41 => Self::DelText,
            42 => Self::Drawing,
            43 => Self::TblGrid,
            44 => Self::FramePr,
            45 => Self::DStrike,
            46 => Self::MoveFrom,
            47 => Self::SmartTag,
            48 => Self::Footnote,
            49 => Self::Endnote,
            50 => Self::Hyperlink,
            51 => Self::InstrText,
            52 => Self::FldSimple,
            53 => Self::CustomXml,
            54 => Self::SmallCaps,
            55 => Self::Caps,
            56 => Self::VertAlign,
            57 => Self::Highlight,
            58 => Self::SdtContent,
            59 => Self::SdtPr,
            60 => Self::BookmarkStart,
            61 => Self::CommentRangeStart,
            62 => Self::CommentRangeEnd,
            63 => Self::FootnoteReference,
            64 => Self::EndnoteReference,
            65 => Self::SoftHyphen,
            66 => Self::NoBreakHyphen,
            67 => Self::DelInstrText,
            68 => Self::OMath,
            69 => Self::OMathPara,
            70 => Self::AlternateContent,
            71 => Self::Choice,
            72 => Self::Fallback,
            73 => Self::Rtl,
            _ => Self::Other,
        }
    }
}

/// Fast length-bucketed lookup for hot OOXML local element names using inline
/// integer/byte compares so `opt-level = "z"` never emits out-of-line `bcmp` calls.
pub(super) fn classify_local_tag(bytes: &[u8]) -> KnownTag {
    match bytes.len() {
        1 => match bytes[0] {
            b'r' => KnownTag::R,
            b't' => KnownTag::T,
            b'p' => KnownTag::P,
            b'b' => KnownTag::B,
            b'i' => KnownTag::I,
            b'u' => KnownTag::U,
            _ => KnownTag::Other,
        },
        2 => match u16::from_ne_bytes([bytes[0], bytes[1]]) {
            x if x == u16::from_ne_bytes(*b"br") => KnownTag::Br,
            x if x == u16::from_ne_bytes(*b"cr") => KnownTag::Cr,
            x if x == u16::from_ne_bytes(*b"tr") => KnownTag::Tr,
            x if x == u16::from_ne_bytes(*b"tc") => KnownTag::Tc,
            x if x == u16::from_ne_bytes(*b"jc") => KnownTag::Jc,
            _ => KnownTag::Other,
        },
        3 => match (bytes[0], bytes[1], bytes[2]) {
            (b'r', b'P', b'r') => KnownTag::RPr,
            (b'r', b't', b'l') => KnownTag::Rtl,
            (b'p', b'P', b'r') => KnownTag::PPr,
            (b't', b'b', b'l') => KnownTag::Tbl,
            (b't', b'a', b'b') => KnownTag::Tab,
            (b'i', b'n', b's') => KnownTag::Ins,
            (b'd', b'e', b'l') => KnownTag::Del,
            (b's', b'd', b't') => KnownTag::Sdt,
            (b'i', b'n', b'd') => KnownTag::Ind,
            (b's', b'y', b'm') => KnownTag::Sym,
            _ => KnownTag::Other,
        },
        4 => match u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) {
            x if x == u32::from_ne_bytes(*b"ilvl") => KnownTag::Ilvl,
            x if x == u32::from_ne_bytes(*b"pBdr") => KnownTag::PBdr,
            x if x == u32::from_ne_bytes(*b"pict") => KnownTag::Pict,
            x if x == u32::from_ne_bytes(*b"tcPr") => KnownTag::TcPr,
            x if x == u32::from_ne_bytes(*b"trPr") => KnownTag::TrPr,
            x if x == u32::from_ne_bytes(*b"pgSz") => KnownTag::PgSz,
            x if x == u32::from_ne_bytes(*b"body") => KnownTag::Body,
            x if x == u32::from_ne_bytes(*b"caps") => KnownTag::Caps,
            _ => KnownTag::Other,
        },
        5 => {
            let head = u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            let tail = bytes[4];
            if head == u32::from_ne_bytes(*b"numP") && tail == b'r' {
                KnownTag::NumPr
            } else if head == u32::from_ne_bytes(*b"numI") && tail == b'd' {
                KnownTag::NumId
            } else if head == u32::from_ne_bytes(*b"oMat") && tail == b'h' {
                KnownTag::OMath
            } else if head == u32::from_ne_bytes(*b"tblP") && tail == b'r' {
                KnownTag::TblPr
            } else if head == u32::from_ne_bytes(*b"styl") && tail == b'e' {
                KnownTag::Style
            } else if head == u32::from_ne_bytes(*b"pgMa") && tail == b'r' {
                KnownTag::PgMar
            } else if head == u32::from_ne_bytes(*b"sdtP") && tail == b'r' {
                KnownTag::SdtPr
            } else {
                KnownTag::Other
            }
        }
        6 => {
            let head = u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            let tail = u16::from_ne_bytes([bytes[4], bytes[5]]);
            if tail == u16::from_ne_bytes(*b"le") {
                if head == u32::from_ne_bytes(*b"rSty") {
                    KnownTag::RStyle
                } else if head == u32::from_ne_bytes(*b"pSty") {
                    KnownTag::PStyle
                } else {
                    KnownTag::Other
                }
            } else if head == u32::from_ne_bytes(*b"rFon") && tail == u16::from_ne_bytes(*b"ts") {
                KnownTag::RFonts
            } else if head == u32::from_ne_bytes(*b"sect") && tail == u16::from_ne_bytes(*b"Pr") {
                KnownTag::SectPr
            } else if head == u32::from_ne_bytes(*b"move") && tail == u16::from_ne_bytes(*b"To") {
                KnownTag::MoveTo
            } else if head == u32::from_ne_bytes(*b"obje") && tail == u16::from_ne_bytes(*b"ct") {
                KnownTag::Object
            } else if head == u32::from_ne_bytes(*b"stri") && tail == u16::from_ne_bytes(*b"ke") {
                KnownTag::Strike
            } else if head == u32::from_ne_bytes(*b"Choi") && tail == u16::from_ne_bytes(*b"ce") {
                KnownTag::Choice
            } else {
                KnownTag::Other
            }
        }
        _ => classify_local_tag_long(bytes),
    }
}

#[inline]
fn classify_local_tag_long(bytes: &[u8]) -> KnownTag {
    match bytes.len() {
        7 => match bytes {
            b"fldChar" => KnownTag::FldChar,
            b"delText" => KnownTag::DelText,
            b"drawing" => KnownTag::Drawing,
            b"tblGrid" => KnownTag::TblGrid,
            b"framePr" => KnownTag::FramePr,
            b"dstrike" => KnownTag::DStrike,
            b"endnote" => KnownTag::Endnote,
            _ => KnownTag::Other,
        },
        8 => match bytes {
            b"moveFrom" => KnownTag::MoveFrom,
            b"smartTag" => KnownTag::SmartTag,
            b"footnote" => KnownTag::Footnote,
            b"Fallback" => KnownTag::Fallback,
            _ => KnownTag::Other,
        },
        9 => match bytes {
            b"hyperlink" => KnownTag::Hyperlink,
            b"instrText" => KnownTag::InstrText,
            b"fldSimple" => KnownTag::FldSimple,
            b"oMathPara" => KnownTag::OMathPara,
            b"customXml" => KnownTag::CustomXml,
            b"smallCaps" => KnownTag::SmallCaps,
            b"vertAlign" => KnownTag::VertAlign,
            b"highlight" => KnownTag::Highlight,
            _ => KnownTag::Other,
        },
        10 => match bytes {
            b"sdtContent" => KnownTag::SdtContent,
            b"softHyphen" => KnownTag::SoftHyphen,
            _ => KnownTag::Other,
        },
        12 => match bytes {
            b"delInstrText" => KnownTag::DelInstrText,
            _ => KnownTag::Other,
        },
        13 => match bytes {
            b"bookmarkStart" => KnownTag::BookmarkStart,
            b"noBreakHyphen" => KnownTag::NoBreakHyphen,
            _ => KnownTag::Other,
        },
        15 => match bytes {
            b"commentRangeEnd" => KnownTag::CommentRangeEnd,
            _ => KnownTag::Other,
        },
        16 => match bytes {
            b"endnoteReference" => KnownTag::EndnoteReference,
            b"AlternateContent" => KnownTag::AlternateContent,
            _ => KnownTag::Other,
        },
        17 => match bytes {
            b"commentRangeStart" => KnownTag::CommentRangeStart,
            b"footnoteReference" => KnownTag::FootnoteReference,
            _ => KnownTag::Other,
        },
        _ => KnownTag::Other,
    }
}
