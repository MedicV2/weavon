//! Legacy single-byte and CJK text encodings for `pandoc.text.fromencoding`
//! and `pandoc.text.toencoding`.
//!
//! `tools/gen_encodings.py` stores differences between consecutive code
//! points in `encodings.zlib`. The first conversion decodes the tables.

use std::io::Read as _;
use std::sync::OnceLock;
use weavon_ast::slicing::CopyExt as _;
use weavon_ast::slicing::SliceExt as _;

use flate2::read::ZlibDecoder;

const SINGLE_BYTE_COUNT: usize = 31;
const SINGLE_BYTE_LEN: usize = 128;
const JIS_LEN: usize = 94 * 94;
const GBK_LEN: usize = 126 * 190;
const BIG5_LEN: usize = 126 * 157;
const CP949_LEN: usize = 126 * 178;
const TOTAL_U16: usize =
    SINGLE_BYTE_COUNT * SINGLE_BYTE_LEN + JIS_LEN + GBK_LEN + BIG5_LEN + CP949_LEN;

static COMPRESSED_TABLES: &[u8] = include_bytes!("encodings.zlib");

/// All supported legacy encodings beyond UTF-8/16/32, ASCII, and Latin-1.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LegacyKind {
    SingleByte(usize),
    ShiftJis,
    EucJp,
    Iso2022Jp,
    Gb2312,
    Gbk,
    Gb18030,
    Big5,
    EucKr,
    Cp949,
}

/// Error handling policy from encoding suffixes (`//IGNORE`, `//TRANSLIT`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorMode {
    Strict,
    Ignore,
    Translit,
}

struct Reverse(Vec<(u8, u8)>);

impl Reverse {
    const UNMAPPED: (u8, u8) = (0xff, 0xff);

    fn new(table: &[u16], width: usize, first: u8, trail: fn(usize) -> u8) -> Self {
        let mut pairs = vec![Self::UNMAPPED; 1 << 16];
        for (row, cells) in table.chunks_exact(width).enumerate() {
            for (col, &cp) in cells.iter().enumerate() {
                let slot = pairs.at_mut(usize::from(cp));
                if cp != 0 && *slot == Self::UNMAPPED {
                    *slot = (first + row as u8, trail(col));
                }
            }
        }
        Self(pairs)
    }

    fn get(&self, cp: u16) -> Option<(u8, u8)> {
        let pair = self.0.copy_at(usize::from(cp));
        (pair != Self::UNMAPPED).then_some(pair)
    }
}

struct Tables {
    single_byte: Vec<[u16; SINGLE_BYTE_LEN]>,
    jis0208: Vec<u16>,
    gbk: Vec<u16>,
    big5: Vec<u16>,
    cp949: Vec<u16>,
    jis_rev: OnceLock<Reverse>,
    gbk_rev: OnceLock<Reverse>,
    big5_rev: OnceLock<Reverse>,
    cp949_rev: OnceLock<Reverse>,
    gb18030_bmp: OnceLock<Vec<u16>>,
}

static TABLES: OnceLock<Tables> = OnceLock::new();

fn tables() -> &'static Tables {
    TABLES.get_or_init(|| {
        let mut raw = Vec::with_capacity(TOTAL_U16 * 2);
        let mut decoder = ZlibDecoder::new(COMPRESSED_TABLES);
        let _ = decoder.read_to_end(&mut raw);
        let mut u16s = vec![0u16; TOTAL_U16];
        if raw.len() == TOTAL_U16 * 2 {
            let (hi, lo) = raw.split_at(TOTAL_U16);
            let mut previous = 0u16;
            for (slot, (&h, &l)) in u16s.iter_mut().zip(hi.iter().zip(lo)) {
                let zigzag = u16::from_be_bytes([h, l]);
                let delta = (zigzag >> 1) ^ (zigzag & 1).wrapping_neg();
                previous = previous.wrapping_add(delta);
                *slot = previous;
            }
        }
        let mut offset = 0;
        let mut single_byte = Vec::with_capacity(SINGLE_BYTE_COUNT);
        for _ in 0..SINGLE_BYTE_COUNT {
            let mut arr = [0u16; SINGLE_BYTE_LEN];
            arr.copy_all(u16s.at(offset..offset + SINGLE_BYTE_LEN));
            single_byte.push(arr);
            offset += SINGLE_BYTE_LEN;
        }
        let jis0208 = u16s.at(offset..offset + JIS_LEN).to_vec();
        offset += JIS_LEN;
        let gbk = u16s.at(offset..offset + GBK_LEN).to_vec();
        offset += GBK_LEN;
        let big5 = u16s.at(offset..offset + BIG5_LEN).to_vec();
        offset += BIG5_LEN;
        let cp949 = u16s.at(offset..offset + CP949_LEN).to_vec();
        Tables {
            single_byte,
            jis0208,
            gbk,
            big5,
            cp949,
            jis_rev: OnceLock::new(),
            gbk_rev: OnceLock::new(),
            big5_rev: OnceLock::new(),
            cp949_rev: OnceLock::new(),
            gb18030_bmp: OnceLock::new(),
        }
    })
}

impl Tables {
    fn jis_rev(&self) -> &Reverse {
        self.jis_rev
            .get_or_init(|| Reverse::new(&self.jis0208, 94, 0, |col| col as u8))
    }

    fn gbk_rev(&self) -> &Reverse {
        self.gbk_rev
            .get_or_init(|| Reverse::new(&self.gbk, 190, 0x81, gbk_trail_byte))
    }

    fn big5_rev(&self) -> &Reverse {
        self.big5_rev
            .get_or_init(|| Reverse::new(&self.big5, 157, 0x81, big5_trail_byte))
    }

    fn cp949_rev(&self) -> &Reverse {
        self.cp949_rev
            .get_or_init(|| Reverse::new(&self.cp949, 178, 0x81, cp949_trail_byte))
    }

    fn gb18030_bmp(&self) -> &[u16] {
        self.gb18030_bmp.get_or_init(|| {
            let rev = self.gbk_rev();
            let mut unmapped = Vec::with_capacity(40_000);
            for cp in 0x0080u16..=0xFFFF {
                if (0xD800..=0xDFFF).contains(&cp) {
                    continue;
                }
                if rev.get(cp).is_none() {
                    unmapped.push(cp);
                }
            }
            unmapped
        })
    }
}

fn gbk_trail_index(b2: u8) -> Option<usize> {
    match b2 {
        0x40..=0x7E => Some(usize::from(b2 - 0x40)),
        0x80..=0xFE => Some(usize::from(b2 - 0x80) + 63),
        _ => None,
    }
}

fn gbk_trail_byte(idx: usize) -> u8 {
    if idx < 63 {
        0x40 + idx as u8
    } else {
        0x80 + (idx - 63) as u8
    }
}

fn big5_trail_index(b2: u8) -> Option<usize> {
    match b2 {
        0x40..=0x7E => Some(usize::from(b2 - 0x40)),
        0xA1..=0xFE => Some(usize::from(b2 - 0xA1) + 63),
        _ => None,
    }
}

fn big5_trail_byte(idx: usize) -> u8 {
    if idx < 63 {
        0x40 + idx as u8
    } else {
        0xA1 + (idx - 63) as u8
    }
}

fn cp949_trail_index(b2: u8) -> Option<usize> {
    match b2 {
        0x41..=0x5A => Some(usize::from(b2 - 0x41)),
        0x61..=0x7A => Some(usize::from(b2 - 0x61) + 26),
        0x81..=0xFE => Some(usize::from(b2 - 0x81) + 52),
        _ => None,
    }
}

fn cp949_trail_byte(idx: usize) -> u8 {
    if idx < 26 {
        0x41 + idx as u8
    } else if idx < 52 {
        0x61 + (idx - 26) as u8
    } else {
        0x81 + (idx - 52) as u8
    }
}

fn jis_to_sjis(row: u8, col: u8) -> (u8, u8) {
    let lead = row / 2;
    let b1 = if lead < 31 { 0x81 + lead } else { 0xC1 + lead };
    let b2 = if row.is_multiple_of(2) {
        let raw = 0x40 + col;
        if raw >= 0x7F { raw + 1 } else { raw }
    } else {
        0x9F + col
    };
    (b1, b2)
}

fn sjis_to_jis(b1: u8, b2: u8) -> Option<(u8, u8)> {
    let lead = match b1 {
        0x81..=0x9F => b1 - 0x81,
        0xE0..=0xFC => b1 - 0xC1,
        _ => return None,
    };
    let (row, col) = match b2 {
        0x40..=0x7E => (lead * 2, b2 - 0x40),
        0x80..=0x9E => (lead * 2, b2 - 0x41),
        0x9F..=0xFC => (lead * 2 + 1, b2 - 0x9F),
        _ => return None,
    };
    (row < 94 && col < 94).then_some((row, col))
}

/// Parses an uppercase alphanumeric encoding key (with `-` and `_` stripped)
/// into a [`LegacyKind`].
pub(crate) fn parse_legacy(key: &str) -> Option<LegacyKind> {
    use LegacyKind::*;
    Some(weavon_ast::match_name! { key,
        "ISO88592" | "LATIN2" | "L2" => SingleByte(0),
        "ISO88593" | "LATIN3" | "L3" => SingleByte(1),
        "ISO88594" | "LATIN4" | "L4" => SingleByte(2),
        "ISO88595" | "CYRILLIC" => SingleByte(3),
        "ISO88596" | "ARABIC" => SingleByte(4),
        "ISO88597" | "GREEK" | "GREEK8" => SingleByte(5),
        "ISO88598" | "HEBREW" => SingleByte(6),
        "ISO88599" | "LATIN5" | "L5" => SingleByte(7),
        "ISO885910" | "LATIN6" | "L6" => SingleByte(8),
        "ISO885911" | "TIS620" => SingleByte(9),
        "ISO885913" | "LATIN7" | "L7" => SingleByte(10),
        "ISO885914" | "LATIN8" | "L8" => SingleByte(11),
        "ISO885915" | "LATIN9" | "L9" => SingleByte(12),
        "ISO885916" | "LATIN10" | "L10" => SingleByte(13),
        "CP1250" | "WINDOWS1250" | "MSEE" => SingleByte(14),
        "CP1251" | "WINDOWS1251" | "MSCYRL" => SingleByte(15),
        "CP1252" | "WINDOWS1252" | "MSANSI" => SingleByte(16),
        "CP1253" | "WINDOWS1253" | "MSGREEK" => SingleByte(17),
        "CP1254" | "WINDOWS1254" | "MSTURK" => SingleByte(18),
        "CP1255" | "WINDOWS1255" | "MSHEBR" => SingleByte(19),
        "CP1256" | "WINDOWS1256" | "MSARAB" => SingleByte(20),
        "CP1257" | "WINDOWS1257" => SingleByte(21),
        "CP1258" | "WINDOWS1258" => SingleByte(22),
        "KOI8R" => SingleByte(23),
        "KOI8U" => SingleByte(24),
        "MACINTOSH" | "MACROMAN" | "MAC" => SingleByte(25),
        "CP437" | "IBM437" => SingleByte(26),
        "CP850" | "IBM850" => SingleByte(27),
        "CP852" | "IBM852" => SingleByte(28),
        "CP866" | "IBM866" => SingleByte(29),
        "CP874" | "WINDOWS874" => SingleByte(30),
        "SHIFTJIS" | "SJIS" | "MSKANJI" | "CP932" | "WINDOWS31J" | "MS932" => ShiftJis,
        "EUCJP" => EucJp,
        "ISO2022JP" => Iso2022Jp,
        "GB2312" | "EUCCN" => Gb2312,
        "GBK" | "CP936" | "MS936" | "WINDOWS936" => Gbk,
        "GB18030" => Gb18030,
        "BIG5" | "BIG5HKSCS" | "CP950" => Big5,
        "EUCKR" | "KSC5601" => EucKr,
        "CP949" | "MS949" | "UHC" => Cp949,
        _ => return None,
    })
}

/// Decodes `bytes` using `kind`. Returns `Err(first_bad_byte)` on the first
/// invalid sequence when `mode != ErrorMode::Ignore`.
pub(crate) fn decode_legacy(kind: LegacyKind, mode: ErrorMode, bytes: &[u8]) -> Result<String, u8> {
    let tbl = tables();
    let mut out = String::with_capacity(bytes.len());
    match kind {
        LegacyKind::SingleByte(slot) => decode_single_byte(tbl, slot, mode, bytes, &mut out)?,
        LegacyKind::ShiftJis => decode_shift_jis(tbl, mode, bytes, &mut out)?,
        LegacyKind::EucJp => decode_euc_jp(tbl, mode, bytes, &mut out)?,
        LegacyKind::Iso2022Jp => decode_iso_2022_jp(tbl, mode, bytes, &mut out)?,
        LegacyKind::Gb2312 | LegacyKind::Gbk | LegacyKind::Gb18030 => {
            decode_gb(tbl, kind, mode, bytes, &mut out)?
        }
        LegacyKind::Big5 => decode_big5(tbl, mode, bytes, &mut out)?,
        LegacyKind::EucKr | LegacyKind::Cp949 => decode_euc_kr(tbl, kind, mode, bytes, &mut out)?,
    }
    Ok(out)
}

fn fail(mode: ErrorMode, b: u8) -> Result<(), u8> {
    if mode == ErrorMode::Ignore {
        Ok(())
    } else {
        Err(b)
    }
}

fn decode_single_byte(
    tbl: &Tables,
    slot: usize,
    mode: ErrorMode,
    bytes: &[u8],
    out: &mut String,
) -> Result<(), u8> {
    let map = tbl.single_byte.at(slot);
    for &b in bytes {
        if b < 0x80 {
            out.push(char::from(b));
        } else {
            let cp = map[usize::from(b - 0x80)];
            match char::from_u32(u32::from(cp)).filter(|_| cp != 0) {
                Some(c) => out.push(c),
                None => fail(mode, b)?,
            }
        }
    }
    Ok(())
}

fn decode_shift_jis(
    tbl: &Tables,
    mode: ErrorMode,
    bytes: &[u8],
    out: &mut String,
) -> Result<(), u8> {
    let mut i = 0;
    while let Some(&b1) = bytes.get(i) {
        if b1 < 0x80 {
            out.push(char::from(b1));
            i += 1;
        } else if (0xA1..=0xDF).contains(&b1) {
            if let Some(c) = char::from_u32(0xFF61 + u32::from(b1 - 0xA1)) {
                out.push(c);
            }
            i += 1;
        } else if let Some(&b2) = bytes.get(i + 1)
            && let Some((row, col)) = sjis_to_jis(b1, b2)
            && let Some(c) = char::from_u32(u32::from(
                tbl.jis0208
                    .copy_at(usize::from(row) * 94 + usize::from(col)),
            ))
            .filter(|c| *c != '\0')
        {
            out.push(c);
            i += 2;
        } else {
            fail(mode, b1)?;
            i += 1;
        }
    }
    Ok(())
}

fn decode_euc_jp(tbl: &Tables, mode: ErrorMode, bytes: &[u8], out: &mut String) -> Result<(), u8> {
    let mut i = 0;
    while let Some(&b1) = bytes.get(i) {
        if b1 < 0x80 {
            out.push(char::from(b1));
            i += 1;
        } else if b1 == 0x8E
            && let Some(&b2) = bytes.get(i + 1)
            && (0xA1..=0xDF).contains(&b2)
        {
            if let Some(c) = char::from_u32(0xFF61 + u32::from(b2 - 0xA1)) {
                out.push(c);
            }
            i += 2;
        } else if (0xA1..=0xFE).contains(&b1)
            && let Some(&b2) = bytes.get(i + 1)
            && (0xA1..=0xFE).contains(&b2)
            && let Some(c) = char::from_u32(u32::from(
                tbl.jis0208
                    .copy_at(usize::from(b1 - 0xA1) * 94 + usize::from(b2 - 0xA1)),
            ))
            .filter(|c| *c != '\0')
        {
            out.push(c);
            i += 2;
        } else {
            fail(mode, b1)?;
            i += 1;
        }
    }
    Ok(())
}

fn decode_iso_2022_jp(
    tbl: &Tables,
    mode: ErrorMode,
    bytes: &[u8],
    out: &mut String,
) -> Result<(), u8> {
    let mut i = 0;
    let mut kanji = false;
    while let Some(&b1) = bytes.get(i) {
        if b1 == 0x1B
            && let Some(seq) = bytes.get(i..i + 3)
        {
            match seq {
                [0x1B, b'$', b'B' | b'@'] => {
                    kanji = true;
                    i += 3;
                    continue;
                }
                [0x1B, b'(', b'B' | b'J'] => {
                    kanji = false;
                    i += 3;
                    continue;
                }
                _ => {}
            }
        }
        if kanji {
            if (0x21..=0x7E).contains(&b1)
                && let Some(&b2) = bytes.get(i + 1)
                && (0x21..=0x7E).contains(&b2)
                && let Some(c) = char::from_u32(u32::from(
                    tbl.jis0208
                        .copy_at(usize::from(b1 - 0x21) * 94 + usize::from(b2 - 0x21)),
                ))
                .filter(|c| *c != '\0')
            {
                out.push(c);
                i += 2;
            } else {
                fail(mode, b1)?;
                i += 1;
            }
        } else if b1 < 0x80 {
            out.push(char::from(b1));
            i += 1;
        } else {
            fail(mode, b1)?;
            i += 1;
        }
    }
    Ok(())
}

fn decode_gb(
    tbl: &Tables,
    kind: LegacyKind,
    mode: ErrorMode,
    bytes: &[u8],
    out: &mut String,
) -> Result<(), u8> {
    let mut i = 0;
    while let Some(&b1) = bytes.get(i) {
        if b1 < 0x80 {
            out.push(char::from(b1));
            i += 1;
            continue;
        }
        if kind == LegacyKind::Gb18030
            && (0x81..=0xFE).contains(&b1)
            && let Some([_, b2, b3, b4]) = bytes
                .get(i..i + 4)
                .and_then(|s| <[u8; 4]>::try_from(s).ok())
            && (0x30..=0x39).contains(&b2)
            && (0x81..=0xFE).contains(&b3)
            && (0x30..=0x39).contains(&b4)
        {
            let linear = (u32::from(b1 - 0x81) * 10 + u32::from(b2 - 0x30)) * 1260
                + u32::from(b3 - 0x81) * 10
                + u32::from(b4 - 0x30);
            let decoded = if linear >= 189_000 {
                char::from_u32(0x10000 + (linear - 189_000))
            } else {
                tbl.gb18030_bmp()
                    .get(linear as usize)
                    .and_then(|&cp| char::from_u32(u32::from(cp)))
            };
            if let Some(c) = decoded {
                out.push(c);
                i += 4;
                continue;
            }
        }
        let in_lead = if kind == LegacyKind::Gb2312 {
            (0xA1..=0xFE).contains(&b1)
        } else {
            (0x81..=0xFE).contains(&b1)
        };
        if in_lead
            && let Some(&b2) = bytes.get(i + 1)
            && (kind != LegacyKind::Gb2312 || (0xA1..=0xFE).contains(&b2))
            && let Some(tidx) = gbk_trail_index(b2)
            && let Some(c) = char::from_u32(u32::from(
                tbl.gbk.copy_at(usize::from(b1 - 0x81) * 190 + tidx),
            ))
            .filter(|c| *c != '\0')
        {
            out.push(c);
            i += 2;
        } else {
            fail(mode, b1)?;
            i += 1;
        }
    }
    Ok(())
}

fn decode_big5(tbl: &Tables, mode: ErrorMode, bytes: &[u8], out: &mut String) -> Result<(), u8> {
    let mut i = 0;
    while let Some(&b1) = bytes.get(i) {
        if b1 < 0x80 {
            out.push(char::from(b1));
            i += 1;
        } else if (0x81..=0xFE).contains(&b1)
            && let Some(&b2) = bytes.get(i + 1)
            && let Some(tidx) = big5_trail_index(b2)
            && let Some(c) = char::from_u32(u32::from(
                tbl.big5.copy_at(usize::from(b1 - 0x81) * 157 + tidx),
            ))
            .filter(|c| *c != '\0')
        {
            out.push(c);
            i += 2;
        } else {
            fail(mode, b1)?;
            i += 1;
        }
    }
    Ok(())
}

fn decode_euc_kr(
    tbl: &Tables,
    kind: LegacyKind,
    mode: ErrorMode,
    bytes: &[u8],
    out: &mut String,
) -> Result<(), u8> {
    let mut i = 0;
    while let Some(&b1) = bytes.get(i) {
        if b1 < 0x80 {
            out.push(char::from(b1));
            i += 1;
        } else {
            let in_lead = if kind == LegacyKind::EucKr {
                (0xA1..=0xFE).contains(&b1)
            } else {
                (0x81..=0xFE).contains(&b1)
            };
            if in_lead
                && let Some(&b2) = bytes.get(i + 1)
                && (kind != LegacyKind::EucKr || (0xA1..=0xFE).contains(&b2))
                && let Some(tidx) = cp949_trail_index(b2)
                && let Some(c) = char::from_u32(u32::from(
                    tbl.cp949.copy_at(usize::from(b1 - 0x81) * 178 + tidx),
                ))
                .filter(|c| *c != '\0')
            {
                out.push(c);
                i += 2;
            } else {
                fail(mode, b1)?;
                i += 1;
            }
        }
    }
    Ok(())
}

/// Encodes `text` using `kind`. Returns `Err(c)` on the first unencodable
/// character when `mode == ErrorMode::Strict`.
pub(crate) fn encode_legacy(
    kind: LegacyKind,
    mode: ErrorMode,
    text: &str,
) -> Result<Vec<u8>, char> {
    let tbl = tables();
    let mut out = Vec::with_capacity(text.len());
    let unencodable = |c: char, out: &mut Vec<u8>| -> Result<(), char> {
        match mode {
            ErrorMode::Strict => Err(c),
            ErrorMode::Ignore => Ok(()),
            ErrorMode::Translit => {
                out.push(b'?');
                Ok(())
            }
        }
    };
    let mut iso_kanji = false;
    for c in text.chars() {
        let code = u32::from(c);
        match kind {
            LegacyKind::SingleByte(slot) => {
                if code < 0x80 {
                    out.push(code as u8);
                } else if let Ok(cp16) = u16::try_from(code)
                    && let Some(pos) = tbl.single_byte.at(slot).iter().position(|&v| v == cp16)
                {
                    out.push(0x80 + pos as u8);
                } else {
                    unencodable(c, &mut out)?;
                }
            }
            LegacyKind::ShiftJis => {
                if code < 0x80 {
                    out.push(code as u8);
                } else if (0xFF61..=0xFF9F).contains(&code) {
                    out.push((0xA1 + (code - 0xFF61)) as u8);
                } else if let Ok(cp16) = u16::try_from(code)
                    && let Some((row, col)) = tbl.jis_rev().get(cp16)
                {
                    let (b1, b2) = jis_to_sjis(row, col);
                    out.push(b1);
                    out.push(b2);
                } else {
                    unencodable(c, &mut out)?;
                }
            }
            LegacyKind::EucJp => {
                if code < 0x80 {
                    out.push(code as u8);
                } else if (0xFF61..=0xFF9F).contains(&code) {
                    out.push(0x8E);
                    out.push((0xA1 + (code - 0xFF61)) as u8);
                } else if let Ok(cp16) = u16::try_from(code)
                    && let Some((row, col)) = tbl.jis_rev().get(cp16)
                {
                    out.push(0xA1 + row);
                    out.push(0xA1 + col);
                } else {
                    unencodable(c, &mut out)?;
                }
            }
            LegacyKind::Iso2022Jp => {
                if code < 0x80 {
                    if iso_kanji {
                        out.extend_from_slice(b"\x1B(B");
                        iso_kanji = false;
                    }
                    out.push(code as u8);
                } else if let Ok(cp16) = u16::try_from(code)
                    && let Some((row, col)) = tbl.jis_rev().get(cp16)
                {
                    if !iso_kanji {
                        out.extend_from_slice(b"\x1B$B");
                        iso_kanji = true;
                    }
                    out.push(0x21 + row);
                    out.push(0x21 + col);
                } else {
                    if iso_kanji && mode == ErrorMode::Translit {
                        out.extend_from_slice(b"\x1B(B");
                        iso_kanji = false;
                    }
                    unencodable(c, &mut out)?;
                }
            }
            LegacyKind::Gb2312 | LegacyKind::Gbk | LegacyKind::Gb18030 => {
                if code < 0x80 {
                    out.push(code as u8);
                } else if let Ok(cp16) = u16::try_from(code)
                    && let Some((b1, b2)) = tbl.gbk_rev().get(cp16)
                    && (kind != LegacyKind::Gb2312 || (b1 >= 0xA1 && b2 >= 0xA1))
                {
                    out.push(b1);
                    out.push(b2);
                } else if kind == LegacyKind::Gb18030 {
                    let linear = if code >= 0x10000 {
                        Some(189_000 + (code - 0x10000))
                    } else if let Ok(cp16) = u16::try_from(code) {
                        tbl.gb18030_bmp()
                            .binary_search(&cp16)
                            .ok()
                            .map(|idx| idx as u32)
                    } else {
                        None
                    };
                    if let Some(linear) = linear {
                        let b4 = (linear % 10) as u8 + 0x30;
                        let r = linear / 10;
                        let b3 = (r % 126) as u8 + 0x81;
                        let r = r / 126;
                        let b2 = (r % 10) as u8 + 0x30;
                        let b1 = (r / 10) as u8 + 0x81;
                        out.extend_from_slice(&[b1, b2, b3, b4]);
                    } else {
                        unencodable(c, &mut out)?;
                    }
                } else {
                    unencodable(c, &mut out)?;
                }
            }
            LegacyKind::Big5 => {
                if code < 0x80 {
                    out.push(code as u8);
                } else if let Ok(cp16) = u16::try_from(code)
                    && let Some((b1, b2)) = tbl.big5_rev().get(cp16)
                {
                    out.push(b1);
                    out.push(b2);
                } else {
                    unencodable(c, &mut out)?;
                }
            }
            LegacyKind::EucKr | LegacyKind::Cp949 => {
                if code < 0x80 {
                    out.push(code as u8);
                } else if let Ok(cp16) = u16::try_from(code)
                    && let Some((b1, b2)) = tbl.cp949_rev().get(cp16)
                    && (kind != LegacyKind::EucKr || (b1 >= 0xA1 && b2 >= 0xA1))
                {
                    out.push(b1);
                    out.push(b2);
                } else {
                    unencodable(c, &mut out)?;
                }
            }
        }
    }
    if iso_kanji {
        out.extend_from_slice(b"\x1B(B");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{ErrorMode, LegacyKind, decode_legacy, encode_legacy};

    #[test]
    fn first_and_last_jis_cells_keep_their_byte_positions() {
        let kind = LegacyKind::EucJp;
        let text = "\u{3000}熙";
        let bytes = [0xa1, 0xa1, 0xf4, 0xa6];
        assert_eq!(
            encode_legacy(kind, ErrorMode::Strict, text).as_deref(),
            Ok(bytes.as_slice())
        );
        assert_eq!(
            decode_legacy(kind, ErrorMode::Strict, &bytes).as_deref(),
            Ok(text)
        );
        assert_eq!(encode_legacy(kind, ErrorMode::Strict, "☃"), Err('☃'));
    }
}
