#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BaseEncoding {
    Standard,
    WinAnsi,
    MacRoman,
    PdfDoc,
}

impl BaseEncoding {
    pub(crate) fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"StandardEncoding" => Some(Self::Standard),
            b"WinAnsiEncoding" => Some(Self::WinAnsi),
            b"MacRomanEncoding" | b"MacExpertEncoding" => Some(Self::MacRoman),
            b"PDFDocEncoding" => Some(Self::PdfDoc),
            _ => None,
        }
    }

    pub(crate) fn decode(self, code: u8) -> Option<char> {
        match self {
            Self::Standard => standard(code),
            Self::WinAnsi => win_ansi(code),
            Self::MacRoman => mac_roman(code),
            Self::PdfDoc => pdf_doc(code),
        }
    }

    pub(crate) fn encode(self, c: char) -> Option<u8> {
        (0..=255u8).find(|&code| self.decode(code) == Some(c))
    }
}

fn ascii(code: u8) -> Option<char> {
    (0x20..0x7F).contains(&code).then(|| char::from(code))
}

fn from_table(code: u8, start: u8, table: &[u16]) -> Option<char> {
    let index = usize::from(code.checked_sub(start)?);
    match *table.get(index)? {
        0 => None,
        value => char::from_u32(u32::from(value)),
    }
}

fn win_ansi(code: u8) -> Option<char> {
    match code {
        0x20..=0x7E => ascii(code),
        0x80..=0x9F => from_table(code, 0x80, &CP1252_HIGH),
        0xA0 => Some(' '),
        0xAD => Some('-'),
        0xA1..=0xFF => Some(char::from(code)),
        _ => None,
    }
}

fn mac_roman(code: u8) -> Option<char> {
    match code {
        0x20..=0x7E => ascii(code),
        0x80..=0xFF => from_table(code, 0x80, &MAC_ROMAN_HIGH),
        _ => None,
    }
}

fn standard(code: u8) -> Option<char> {
    match code {
        0x27 => Some('\u{2019}'),
        0x60 => Some('\u{2018}'),
        0x20..=0x7E => ascii(code),
        0xA0..=0xFF => from_table(code, 0xA0, &STANDARD_HIGH),
        _ => None,
    }
}

pub(crate) fn pdf_doc(code: u8) -> Option<char> {
    match code {
        0x09 | 0x0A | 0x0D => Some(char::from(code)),
        0x18..=0x1F => from_table(code, 0x18, &PDF_DOC_LOW),
        0x20..=0x7E => ascii(code),
        0x80..=0xA0 => from_table(code, 0x80, &PDF_DOC_HIGH),
        0xA1..=0xFF => Some(char::from(code)),
        _ => None,
    }
}

fn glyph_name(span: Span) -> &'static str {
    GLYPH_TEXT
        .get(usize::from(span.0)..usize::from(span.1))
        .unwrap_or_default()
}

pub(crate) fn glyph_text(name: &str) -> Option<String> {
    let base = name.split('.').next().unwrap_or(name);
    if let Some(&(_, text)) = LIGATURES
        .iter()
        .find(|&&(glyph, _)| glyph_name(glyph) == base)
    {
        return Some(glyph_name(text).to_owned());
    }
    if let Ok(index) = GLYPHS.binary_search_by(|&(glyph, _)| glyph_name(glyph).cmp(base)) {
        return Some(GLYPHS[index].1.to_string());
    }
    if base.contains('_') {
        return base.split('_').map(glyph_text).collect();
    }
    if let Some(digits) = base.strip_prefix("uni")
        && digits.len() >= 4
        && digits.len() % 4 == 0
    {
        let units: Option<Vec<u16>> = digits
            .as_bytes()
            .chunks(4)
            .map(|chunk| u16::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok())
            .collect();
        return units.map(|units| {
            char::decode_utf16(units)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        });
    }
    if let Some(digits) = base.strip_prefix('u')
        && (4..=6).contains(&digits.len())
        && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return u32::from_str_radix(digits, 16)
            .ok()
            .and_then(char::from_u32)
            .map(String::from);
    }
    None
}

type Span = (u16, u16);

const CP1252_HIGH: [u16; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC,
    0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

const MAC_ROMAN_HIGH: [u16; 128] = [
    0xC4, 0xC5, 0xC7, 0xC9, 0xD1, 0xD6, 0xDC, 0xE1, 0xE0, 0xE2, 0xE4, 0xE3, 0xE5, 0xE7, 0xE9,
    0xE8, // 0x80
    0xEA, 0xEB, 0xED, 0xEC, 0xEE, 0xEF, 0xF1, 0xF3, 0xF2, 0xF4, 0xF6, 0xF5, 0xFA, 0xF9, 0xFB,
    0xFC, // 0x90
    0x2020, 0xB0, 0xA2, 0xA3, 0xA7, 0x2022, 0xB6, 0xDF, 0xAE, 0xA9, 0x2122, 0xB4, 0xA8, 0x2260,
    0xC6, 0xD8, // 0xA0
    0x221E, 0xB1, 0x2264, 0x2265, 0xA5, 0xB5, 0x2202, 0x2211, 0x220F, 0x03C0, 0x222B, 0xAA, 0xBA,
    0x03A9, 0xE6, 0xF8, // 0xB0
    0xBF, 0xA1, 0xAC, 0x221A, 0x0192, 0x2248, 0x2206, 0xAB, 0xBB, 0x2026, 0xA0, 0xC0, 0xC3, 0xD5,
    0x0152, 0x0153, // 0xC0
    0x2013, 0x2014, 0x201C, 0x201D, 0x2018, 0x2019, 0xF7, 0x25CA, 0xFF, 0x0178, 0x2044, 0xA4,
    0x2039, 0x203A, 0xFB01, 0xFB02, // 0xD0
    0x2021, 0xB7, 0x201A, 0x201E, 0x2030, 0xC2, 0xCA, 0xC1, 0xCB, 0xC8, 0xCD, 0xCE, 0xCF, 0xCC,
    0xD3, 0xD4, // 0xE0
    0, 0xD2, 0xDA, 0xDB, 0xD9, 0x0131, 0x02C6, 0x02DC, 0xAF, 0x02D8, 0x02D9, 0x02DA, 0xB8, 0x02DD,
    0x02DB, 0x02C7, // 0xF0
];

const STANDARD_HIGH: [u16; 96] = [
    0, 0xA1, 0xA2, 0xA3, 0x2044, 0xA5, 0x0192, 0xA7, 0xA4, 0x27, 0x201C, 0xAB, 0x2039, 0x203A,
    0xFB01, 0xFB02, // 0xA0
    0, 0x2013, 0x2020, 0x2021, 0xB7, 0, 0xB6, 0x2022, 0x201A, 0x201E, 0x201D, 0xBB, 0x2026, 0x2030,
    0, 0xBF, // 0xB0
    0, 0x60, 0xB4, 0x02C6, 0x02DC, 0xAF, 0x02D8, 0x02D9, 0xA8, 0, 0x02DA, 0xB8, 0, 0x02DD, 0x02DB,
    0x02C7, // 0xC0
    0x2014, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0xD0
    0, 0xC6, 0, 0xAA, 0, 0, 0, 0, 0x0141, 0xD8, 0x0152, 0xBA, 0, 0, 0, 0, // 0xE0
    0, 0xE6, 0, 0, 0, 0x0131, 0, 0, 0x0142, 0xF8, 0x0153, 0xDF, 0, 0, 0, 0, // 0xF0
];

const PDF_DOC_LOW: [u16; 8] = [
    0x02D8, 0x02C7, 0x02C6, 0x02D9, 0x02DD, 0x02DB, 0x02DA, 0x02DC,
];

const PDF_DOC_HIGH: [u16; 33] = [
    0x2022, 0x2020, 0x2021, 0x2026, 0x2014, 0x2013, 0x0192, 0x2044, 0x2039, 0x203A, 0x2212, 0x2030,
    0x201E, 0x201C, 0x201D, 0x2018, 0x2019, 0x201A, 0x2122, 0xFB01, 0xFB02, 0x0141, 0x0152, 0x0160,
    0x0178, 0x017D, 0x0131, 0x0142, 0x0153, 0x0161, 0x017E, 0, 0x20AC,
];

const GLYPH_TEXT: &str = concat!(
    "guillemotrightguilsinglrightperiodcenteredquotesinglbaseguillemotleftguilsinglleftquoted",
    "blrightthreequartersthreesuperiorbracketrightgreaterequalhungarumlautordmasculinequestio",
    "ndownquotedblbasequotedblleftAcircumflexEcircumflexIcircumflexOcircumflexUcircumflexacir",
    "cumflexasciicircumbracketleftecircumflexicircumflexocircumflexonesuperiorordfemininepert",
    "housandquotesingletwosuperiorucircumflexarrowrightasciitildebracerightexclamdowngermandb",
    "lslogicalnotnumbersignonequarterparenrightquoterightregisteredunderscoreAdieresisEdieres",
    "isIdieresisOdieresisUdieresisYdieresisadieresisampersandarrowdownarrowleftbackslashbrace",
    "leftbrokenbarcopyrightdaggerdbldotaccentedieresisidieresislessequalodieresisparagraphpar",
    "enleftplusminusquoteleftsemicolonsfthyphentrademarkudieresisydieresisCcedillaasteriskcce",
    "dillacurrencydotlessiellipsisfractioninfinitymultiplynotequalsterlingEpsilonOmicronUpsil",
    "onarrowupepsilonnbspaceomicrononehalfpercentsectionupsilonAacuteAgraveAtildeEacuteEgrave",
    "IacuteIgraveLambdaLslashNtildeOacuteOgraveOslashOtildeScaronUacuteUgraveYacuteZcaronaacu",
    "teagraveatildebulletdegreedividedollareacuteegraveemdashendashfloriniacuteigravelambdals",
    "lashmacronntildeoacuteogonekograveoslashotildescaronsigma1uacuteugraveyacutezcaronAlphaA",
    "ringDeltaGammaKappaOmegaSigmaThetaThornalphaaringbrevecommadeltaeightf_f_if_f_lgammakapp",
    "aomegaseventhetathornBetaEuroIotaZetabetafivefouriotazerozetaChiEtaEthPhiPsiRhoTauchieth",
    "ffifflphirhosixtauyenAEMuNuOEPiXioepiFHJQVWj",
);

static GLYPHS: [(Span, char); 285] = [
    ((205, 206), 'A'),
    ((1429, 1431), '\u{C6}'),
    ((938, 944), '\u{C1}'),
    ((205, 216), '\u{C2}'),
    ((512, 521), '\u{C4}'),
    ((944, 950), '\u{C0}'),
    ((1226, 1231), '\u{391}'),
    ((1231, 1236), '\u{C5}'),
    ((950, 956), '\u{C3}'),
    ((1341, 1342), 'B'),
    ((1341, 1345), '\u{392}'),
    ((773, 774), 'C'),
    ((773, 781), '\u{C7}'),
    ((1381, 1384), '\u{3A7}'),
    ((1236, 1237), 'D'),
    ((1236, 1241), '\u{394}'),
    ((216, 217), 'E'),
    ((956, 962), '\u{C9}'),
    ((216, 227), '\u{CA}'),
    ((521, 530), '\u{CB}'),
    ((962, 968), '\u{C8}'),
    ((861, 868), '\u{395}'),
    ((1384, 1387), '\u{397}'),
    ((1387, 1390), '\u{D0}'),
    ((1345, 1349), '\u{20AC}'),
    ((1445, 1446), 'F'),
    ((1241, 1242), 'G'),
    ((1241, 1246), '\u{393}'),
    ((1446, 1447), 'H'),
    ((227, 228), 'I'),
    ((968, 974), '\u{CD}'),
    ((227, 238), '\u{CE}'),
    ((530, 539), '\u{CF}'),
    ((974, 980), '\u{CC}'),
    ((1349, 1353), '\u{399}'),
    ((1447, 1448), 'J'),
    ((1246, 1247), 'K'),
    ((1246, 1251), '\u{39A}'),
    ((980, 981), 'L'),
    ((980, 986), '\u{39B}'),
    ((986, 992), '\u{141}'),
    ((1431, 1432), 'M'),
    ((1431, 1433), '\u{39C}'),
    ((992, 993), 'N'),
    ((992, 998), '\u{D1}'),
    ((1433, 1435), '\u{39D}'),
    ((238, 239), 'O'),
    ((1435, 1437), '\u{152}'),
    ((998, 1004), '\u{D3}'),
    ((238, 249), '\u{D4}'),
    ((539, 548), '\u{D6}'),
    ((1004, 1010), '\u{D2}'),
    ((1251, 1256), '\u{3A9}'),
    ((868, 875), '\u{39F}'),
    ((1010, 1016), '\u{D8}'),
    ((1016, 1022), '\u{D5}'),
    ((1390, 1391), 'P'),
    ((1390, 1393), '\u{3A6}'),
    ((1437, 1439), '\u{3A0}'),
    ((1393, 1396), '\u{3A8}'),
    ((1448, 1449), 'Q'),
    ((1396, 1397), 'R'),
    ((1396, 1399), '\u{3A1}'),
    ((1022, 1023), 'S'),
    ((1022, 1028), '\u{160}'),
    ((1256, 1261), '\u{3A3}'),
    ((1261, 1262), 'T'),
    ((1399, 1402), '\u{3A4}'),
    ((1261, 1266), '\u{398}'),
    ((1266, 1271), '\u{DE}'),
    ((249, 250), 'U'),
    ((1028, 1034), '\u{DA}'),
    ((249, 260), '\u{DB}'),
    ((548, 557), '\u{DC}'),
    ((1034, 1040), '\u{D9}'),
    ((875, 882), '\u{3A5}'),
    ((1449, 1450), 'V'),
    ((1450, 1451), 'W'),
    ((1439, 1440), 'X'),
    ((1439, 1441), '\u{39E}'),
    ((557, 558), 'Y'),
    ((1040, 1046), '\u{DD}'),
    ((557, 566), '\u{178}'),
    ((1046, 1047), 'Z'),
    ((1046, 1052), '\u{17D}'),
    ((1353, 1357), '\u{396}'),
    ((53, 54), 'a'),
    ((1052, 1058), '\u{E1}'),
    ((260, 271), '\u{E2}'),
    ((939, 944), '\u{B4}'),
    ((566, 575), '\u{E4}'),
    ((1295, 1297), '\u{E6}'),
    ((1058, 1064), '\u{E0}'),
    ((1271, 1276), '\u{3B1}'),
    ((575, 584), '&'),
    ((1276, 1281), '\u{E5}'),
    ((584, 593), '\u{2193}'),
    ((593, 602), '\u{2190}'),
    ((392, 402), '\u{2192}'),
    ((882, 889), '\u{2191}'),
    ((271, 282), '^'),
    ((402, 412), '~'),
    ((781, 789), '*'),
    ((136, 138), '@'),
    ((1064, 1070), '\u{E3}'),
    ((52, 53), 'b'),
    ((602, 611), '\\'),
    ((626, 629), '|'),
    ((1357, 1361), '\u{3B2}'),
    ((611, 620), '{'),
    ((412, 422), '}'),
    ((282, 293), '['),
    ((121, 133), ']'),
    ((1281, 1286), '\u{2D8}'),
    ((620, 629), '\u{A6}'),
    ((1070, 1076), '\u{2022}'),
    ((34, 35), 'c'),
    ((1023, 1028), '\u{2C7}'),
    ((789, 797), '\u{E7}'),
    ((774, 781), '\u{B8}'),
    ((34, 38), '\u{A2}'),
    ((1402, 1405), '\u{3C7}'),
    ((206, 216), '\u{2C6}'),
    ((732, 737), ':'),
    ((1286, 1291), ','),
    ((629, 638), '\u{A9}'),
    ((797, 805), '\u{A4}'),
    ((33, 34), 'd'),
    ((638, 644), '\u{2020}'),
    ((638, 647), '\u{2021}'),
    ((1076, 1082), '\u{B0}'),
    ((1291, 1296), '\u{3B4}'),
    ((513, 521), '\u{A8}'),
    ((1082, 1088), '\u{F7}'),
    ((1088, 1094), '$'),
    ((647, 656), '\u{2D9}'),
    ((805, 813), '\u{131}'),
    ((5, 6), 'e'),
    ((1094, 1100), '\u{E9}'),
    ((293, 304), '\u{EA}'),
    ((656, 665), '\u{EB}'),
    ((1100, 1106), '\u{E8}'),
    ((1296, 1301), '8'),
    ((813, 821), '\u{2026}'),
    ((1106, 1112), '\u{2014}'),
    ((1112, 1118), '\u{2013}'),
    ((889, 896), '\u{3B5}'),
    ((140, 145), '='),
    ((1263, 1266), '\u{3B7}'),
    ((1405, 1408), '\u{F0}'),
    ((422, 428), '!'),
    ((422, 432), '\u{A1}'),
    ((67, 68), 'f'),
    ((1361, 1365), '5'),
    ((1118, 1124), '\u{192}'),
    ((1365, 1369), '4'),
    ((821, 829), '\u{2044}'),
    ((0, 1), 'g'),
    ((1311, 1316), '\u{3B3}'),
    ((432, 442), '\u{DF}'),
    ((945, 950), '`'),
    ((133, 140), '>'),
    ((133, 145), '\u{2265}'),
    ((56, 69), '\u{AB}'),
    ((0, 14), '\u{BB}'),
    ((69, 82), '\u{2039}'),
    ((14, 28), '\u{203A}'),
    ((12, 13), 'h'),
    ((145, 157), '\u{2DD}'),
    ((740, 746), '-'),
    ((2, 3), 'i'),
    ((1124, 1130), '\u{ED}'),
    ((304, 315), '\u{EE}'),
    ((665, 674), '\u{EF}'),
    ((1130, 1136), '\u{EC}'),
    ((829, 837), '\u{221E}'),
    ((1369, 1373), '\u{3B9}'),
    ((1451, 1452), 'j'),
    ((125, 126), 'k'),
    ((1316, 1321), '\u{3BA}'),
    ((3, 4), 'l'),
    ((1136, 1142), '\u{3BB}'),
    ((674, 678), '<'),
    ((674, 683), '\u{2264}'),
    ((442, 452), '\u{AC}'),
    ((1142, 1148), '\u{142}'),
    ((6, 7), 'm'),
    ((1148, 1154), '\u{AF}'),
    ((714, 719), '\u{2212}'),
    ((837, 839), '\u{3BC}'),
    ((837, 845), '\u{D7}'),
    ((20, 21), 'n'),
    ((896, 903), '\u{A0}'),
    ((344, 348), '9'),
    ((845, 853), '\u{2260}'),
    ((1154, 1160), '\u{F1}'),
    ((452, 454), '\u{3BD}'),
    ((452, 462), '#'),
    ((7, 8), 'o'),
    ((1160, 1166), '\u{F3}'),
    ((315, 326), '\u{F4}'),
    ((683, 692), '\u{F6}'),
    ((1441, 1443), '\u{153}'),
    ((1166, 1172), '\u{2DB}'),
    ((1172, 1178), '\u{F2}'),
    ((1321, 1326), '\u{3C9}'),
    ((903, 910), '\u{3BF}'),
    ((326, 329), '1'),
    ((910, 917), '\u{BD}'),
    ((462, 472), '\u{BC}'),
    ((326, 337), '\u{B9}'),
    ((337, 348), '\u{AA}'),
    ((157, 169), '\u{BA}'),
    ((1178, 1184), '\u{F8}'),
    ((1184, 1190), '\u{F5}'),
    ((28, 29), 'p'),
    ((692, 701), '\u{B6}'),
    ((701, 710), '('),
    ((472, 482), ')'),
    ((917, 924), '%'),
    ((28, 34), '.'),
    ((28, 42), '\u{B7}'),
    ((348, 359), '\u{2030}'),
    ((1414, 1417), '\u{3C6}'),
    ((1443, 1445), '\u{3C0}'),
    ((710, 714), '+'),
    ((710, 719), '\u{B1}'),
    ((817, 820), '\u{3C8}'),
    ((42, 43), 'q'),
    ((169, 177), '?'),
    ((169, 181), '\u{BF}'),
    ((82, 90), '"'),
    ((181, 193), '\u{201E}'),
    ((193, 205), '\u{201C}'),
    ((82, 95), '\u{201D}'),
    ((719, 728), '\u{2018}'),
    ((482, 492), '\u{2019}'),
    ((42, 56), '\u{201A}'),
    ((359, 370), '\''),
    ((9, 10), 'r'),
    ((492, 502), '\u{AE}'),
    ((1417, 1420), '\u{3C1}'),
    ((1232, 1236), '\u{2DA}'),
    ((18, 19), 's'),
    ((1190, 1196), '\u{161}'),
    ((924, 931), '\u{A7}'),
    ((728, 737), ';'),
    ((1326, 1331), '7'),
    ((737, 746), '\u{AD}'),
    ((1196, 1201), '\u{3C3}'),
    ((1196, 1202), '\u{3C2}'),
    ((1420, 1423), '6'),
    ((606, 611), '/'),
    ((898, 903), ' '),
    ((853, 861), '\u{A3}'),
    ((8, 9), 't'),
    ((1423, 1426), '\u{3C4}'),
    ((1331, 1336), '\u{3B8}'),
    ((1336, 1341), '\u{FE}'),
    ((95, 100), '3'),
    ((95, 108), '\u{BE}'),
    ((108, 121), '\u{B3}'),
    ((407, 412), '\u{2DC}'),
    ((746, 755), '\u{2122}'),
    ((370, 373), '2'),
    ((370, 381), '\u{B2}'),
    ((1, 2), 'u'),
    ((1202, 1208), '\u{FA}'),
    ((381, 392), '\u{FB}'),
    ((755, 764), '\u{FC}'),
    ((1208, 1214), '\u{F9}'),
    ((502, 512), '_'),
    ((931, 938), '\u{3C5}'),
    ((948, 949), 'v'),
    ((179, 180), 'w'),
    ((215, 216), 'x'),
    ((303, 305), '\u{3BE}'),
    ((632, 633), 'y'),
    ((1214, 1220), '\u{FD}'),
    ((764, 773), '\u{FF}'),
    ((1426, 1429), '\u{A5}'),
    ((1220, 1221), 'z'),
    ((1220, 1226), '\u{17E}'),
    ((1373, 1377), '0'),
    ((1377, 1381), '\u{3B6}'),
];

static LIGATURES: [(Span, Span); 10] = [
    ((1301, 1304), (1408, 1410)),
    ((1301, 1306), (1408, 1411)),
    ((1306, 1311), (1411, 1414)),
    ((1303, 1306), (831, 833)),
    ((1308, 1311), (212, 214)),
    ((1408, 1410), (1408, 1410)),
    ((1408, 1411), (1408, 1411)),
    ((1411, 1414), (1411, 1414)),
    ((831, 833), (831, 833)),
    ((212, 214), (212, 214)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_glyph_table_is_sorted() {
        assert!(
            GLYPHS
                .windows(2)
                .all(|pair| glyph_name(pair[0].0) < glyph_name(pair[1].0))
        );
    }

    #[test]
    fn glyph_names_and_base_encodings_decode() {
        assert_eq!(glyph_text("emdash").as_deref(), Some("\u{2014}"));
        assert_eq!(glyph_text("fi").as_deref(), Some("fi"));
        assert_eq!(glyph_text("uni03B1").as_deref(), Some("\u{3B1}"));
        assert_eq!(glyph_text("Eacute").as_deref(), Some("\u{C9}"));
        assert_eq!(glyph_text("a.sc").as_deref(), Some("a"));
        assert_eq!(glyph_text("g123"), None);
        assert_eq!(BaseEncoding::WinAnsi.decode(0x93), Some('\u{201C}'));
        assert_eq!(BaseEncoding::WinAnsi.encode('\u{201C}'), Some(0x93));
        assert_eq!(BaseEncoding::MacRoman.decode(0x8E), Some('\u{E9}'));
        assert_eq!(BaseEncoding::Standard.decode(0x27), Some('\u{2019}'));
        assert_eq!(pdf_doc(0xA0), Some('\u{20AC}'));
    }
}
