//! Reads the structures of a `CFF ` or `CFF2` table: INDEX, DICT, FDSelect,
//! charset and the region counts of the variation store.
//!
//! The formats are in Adobe Technical Note 5176 (CFF) and in the OpenType
//! `CFF2` chapter. Each read checks its bounds against the table, and no
//! count from the font sizes an allocation before the bytes that it counts
//! are known to exist.

use crate::error::FontError;
use crate::reader::{slice, u8_at, u16_at, u32_at};
use weavon_ast::slicing::SliceExt as _;

/// The table that a structure belongs to, for error messages and for the
/// differences between `CFF ` and `CFF2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Kind {
    pub(super) tag: [u8; 4],
    pub(super) cff2: bool,
}

impl Kind {
    pub(super) fn bad(self, reason: &'static str) -> FontError {
        FontError::BadTable {
            tag: self.tag,
            reason,
        }
    }

    pub(super) fn truncated(self) -> FontError {
        FontError::Truncated(self.tag)
    }
}

/// A CFF INDEX: an array of byte strings.
#[derive(Clone, Copy, Debug)]
pub(super) struct Index<'a> {
    table: &'a [u8],
    count: usize,
    off_size: usize,
    /// The position of the offset array.
    offsets: usize,
    /// The position one byte before the data (offsets start at 1).
    base: usize,
    /// The position after the INDEX.
    pub(super) end: usize,
}

impl<'a> Index<'a> {
    /// Reads the INDEX at `pos`. A `CFF2` INDEX has a 32-bit count.
    pub(super) fn parse(table: &'a [u8], pos: usize, kind: Kind) -> Result<Self, FontError> {
        let (count, header) = if kind.cff2 {
            (u32_at(table, pos).map(|c| c as usize), 4)
        } else {
            (u16_at(table, pos).map(usize::from), 2)
        };
        let count = count.ok_or(kind.truncated())?;
        let start = pos.checked_add(header).ok_or(kind.truncated())?;
        if count == 0 {
            return Ok(Self {
                table,
                count,
                off_size: 1,
                offsets: start,
                base: start,
                end: start,
            });
        }
        let off_size = usize::from(u8_at(table, start).ok_or(kind.truncated())?);
        if !(1..=4).contains(&off_size) {
            return Err(kind.bad("an INDEX has an offset size outside 1 to 4"));
        }
        let offsets = start + 1;
        // The offset array must exist before any offset is read, so a huge
        // count gives an error here and allocates nothing.
        let array = count
            .checked_add(1)
            .and_then(|n| n.checked_mul(off_size))
            .ok_or(kind.truncated())?;
        slice(table, offsets, array).ok_or(kind.truncated())?;
        let base = offsets + array - 1;
        let mut index = Self {
            table,
            count,
            off_size,
            offsets,
            base,
            end: 0,
        };
        if index.offset(0, kind)? != 1 {
            return Err(kind.bad("the first offset of an INDEX is not 1"));
        }
        let end = base
            .checked_add(index.offset(count, kind)?)
            .ok_or(kind.truncated())?;
        if end > table.len() {
            return Err(kind.truncated());
        }
        index.end = end;
        Ok(index)
    }

    pub(super) fn len(&self) -> usize {
        self.count
    }

    fn offset(&self, k: usize, kind: Kind) -> Result<usize, FontError> {
        let bytes = slice(self.table, self.offsets + k * self.off_size, self.off_size)
            .ok_or(kind.truncated())?;
        Ok(bytes
            .iter()
            .fold(0usize, |acc, b| (acc << 8) | usize::from(*b)))
    }

    /// Returns element `k`.
    pub(super) fn get(&self, k: usize, kind: Kind) -> Result<&'a [u8], FontError> {
        if k >= self.count {
            return Err(kind.bad("an INDEX element is out of range"));
        }
        let (start, end) = (self.offset(k, kind)?, self.offset(k + 1, kind)?);
        if start == 0 || end < start {
            return Err(kind.bad("the offsets of an INDEX are not in order"));
        }
        self.table
            .get(self.base + start..self.base + end)
            .ok_or(kind.truncated())
    }
}

/// A DICT operand. A real number keeps its encoded bytes, so that a copy
/// of the DICT keeps the exact value, and its value, which the parser
/// checks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Operand<'a> {
    Int(i32),
    Real { bytes: &'a [u8], value: f64 },
}

impl Operand<'_> {
    pub(super) fn int(self) -> Option<i32> {
        match self {
            Self::Int(v) => Some(v),
            Self::Real { .. } => None,
        }
    }

    pub(super) fn value(self) -> f64 {
        match self {
            Self::Int(v) => f64::from(v),
            Self::Real { value, .. } => value,
        }
    }

    /// Appends the DICT encoding of the operand.
    pub(super) fn encode(self, out: &mut Vec<u8>) {
        match self {
            Self::Int(v) => encode_dict_int(out, v),
            Self::Real { bytes, .. } => out.extend_from_slice(bytes),
        }
    }
}

/// Reads the real number at the start of `data` (after the byte 30).
/// Returns the value and the number of bytes, with the byte 30. A nibble
/// that the format does not define, or a text that is not a finite
/// number, gives `None`.
fn parse_real(data: &[u8]) -> Option<(f64, usize)> {
    let mut text = String::new();
    for (k, &b) in data.iter().enumerate() {
        for nibble in [b >> 4, b & 0x0F] {
            match nibble {
                0..=9 => text.push(char::from(b'0' + nibble)),
                0xA => text.push('.'),
                0xB => text.push('E'),
                0xC => text.push_str("E-"),
                0xE => text.push('-'),
                0xF => {
                    let value = text.parse::<f64>().ok().filter(|v| v.is_finite())?;
                    return Some((value, k + 2));
                }
                _ => return None,
            }
        }
    }
    None
}

/// Appends the DICT encoding of a finite real number, as a decimal
/// number with at most 9 significant digits and no exponent. CoreGraphics
/// does not read the embedded font when a real number has the exponent
/// form of `{:e}` with 16 digits.
pub(super) fn encode_real(out: &mut Vec<u8>, v: f64) {
    const DIGITS: i32 = 9;
    let magnitude = if v == 0.0 {
        0
    } else {
        v.abs().log10().floor() as i32
    };
    let decimals = usize::try_from(DIGITS - 1 - magnitude).unwrap_or(0);
    let mut text = format!("{v:.decimals$}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_owned();
    }
    let mut nibbles: Vec<u8> = text
        .bytes()
        .map(|c| match c {
            b'.' => 0xA,
            b'-' => 0xE,
            digit => digit - b'0',
        })
        .collect();
    nibbles.push(0xF);
    if nibbles.len() % 2 == 1 {
        nibbles.push(0xF);
    }
    out.push(30);
    out.extend(nibbles.chunks(2).map(|p| (p[0] << 4) | p.copy_at(1)));
}

/// A DICT operator: one byte, or `0x0C00 | b` for the two-byte form `12 b`.
pub(super) type Op = u16;

pub(super) mod op {
    use super::Op;
    pub(crate) const FONT_BBOX: Op = 5;
    pub(crate) const CHARSET: Op = 15;
    pub(crate) const CHAR_STRINGS: Op = 17;
    pub(crate) const PRIVATE: Op = 18;
    pub(crate) const SUBRS: Op = 19;
    pub(crate) const VSINDEX: Op = 22;
    pub(crate) const BLEND: Op = 23;
    pub(crate) const VSTORE: Op = 24;
    pub(crate) const CHARSTRING_TYPE: Op = 0x0C06;
    pub(crate) const FONT_MATRIX: Op = 0x0C07;
    pub(crate) const ROS: Op = 0x0C1E;
    pub(crate) const FD_ARRAY: Op = 0x0C24;
    pub(crate) const FD_SELECT: Op = 0x0C25;
}

/// The largest number of operands before one DICT operator. `CFF2` allows
/// 513 (its `maxstack` limit); `CFF ` allows 48.
const MAX_DICT_OPERANDS: usize = 513;

/// One DICT entry: an operator and its operands.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entry<'a> {
    pub(super) op: Op,
    pub(super) operands: Vec<Operand<'a>>,
}

/// Reads the entries of a DICT.
///
/// In a `CFF2` DICT, `blend` keeps the default values of its operands and
/// drops the deltas, which gives the default instance of a variable font,
/// and `vsindex` selects the region count for `blend`. `blend` does not
/// stay in the result. `regions` gives the region count of a `vsindex`.
pub(super) fn dict<'a>(
    data: &'a [u8],
    kind: Kind,
    regions: &[u16],
) -> Result<Vec<Entry<'a>>, FontError> {
    let mut out = Vec::new();
    let mut operands: Vec<Operand<'a>> = Vec::new();
    let mut vsindex = 0usize;
    let mut pos = 0;
    while let Some(&b0) = data.get(pos) {
        let byte = |k: usize| {
            data.get(pos + k)
                .copied()
                .map(i32::from)
                .ok_or(kind.truncated())
        };
        let (operand, size) = match b0 {
            b if b <= 21 || (kind.cff2 && b <= 24) => {
                let (op, size) = if b0 == 12 {
                    (0x0C00 | byte(1)? as u16, 2)
                } else {
                    (u16::from(b0), 1)
                };
                pos += size;
                if kind.cff2 && op == op::BLEND {
                    blend_dict(&mut operands, regions.get(vsindex).copied(), kind)?;
                    continue;
                }
                if kind.cff2 && op == op::VSINDEX {
                    vsindex = operands
                        .last()
                        .and_then(|v| v.int())
                        .and_then(|v| usize::try_from(v).ok())
                        .ok_or(kind.bad("vsindex has no valid operand"))?;
                    // The entry stays: the charstrings of a Private DICT
                    // start with its `vsindex`.
                }
                out.push(Entry {
                    op,
                    operands: std::mem::take(&mut operands),
                });
                continue;
            }
            28 => {
                let v = i16::from_be_bytes([byte(1)? as u8, byte(2)? as u8]);
                (Operand::Int(i32::from(v)), 3)
            }
            29 => {
                let b = slice(data, pos + 1, 4).ok_or(kind.truncated())?;
                (
                    Operand::Int(i32::from_be_bytes([b[0], b[1], b[2], b[3]])),
                    5,
                )
            }
            30 => {
                let rest = data.get(pos + 1..).unwrap_or_default();
                let (value, size) = parse_real(rest)
                    .ok_or(kind.bad("a DICT has a real number that is not valid"))?;
                let bytes = data.get(pos..pos + size).ok_or(kind.truncated())?;
                (Operand::Real { bytes, value }, size)
            }
            32..=246 => (Operand::Int(i32::from(b0) - 139), 1),
            247..=250 => (
                Operand::Int((i32::from(b0) - 247) * 256 + byte(1)? + 108),
                2,
            ),
            251..=254 => (
                Operand::Int(-(i32::from(b0) - 251) * 256 - byte(1)? - 108),
                2,
            ),
            _ => return Err(kind.bad("a DICT has a reserved byte")),
        };
        operands.push(operand);
        if operands.len() > MAX_DICT_OPERANDS {
            return Err(kind.bad("a DICT has too many operands"));
        }
        pos += size;
    }
    Ok(out)
}

/// Applies a DICT `blend` at the default instance: of `n * (k + 1)`
/// values and the count `n`, the first `n` values stay.
fn blend_dict(
    operands: &mut Vec<Operand<'_>>,
    k: Option<u16>,
    kind: Kind,
) -> Result<(), FontError> {
    let k = usize::from(k.ok_or(kind.bad("vsindex selects no variation data"))?);
    let n = operands
        .pop()
        .and_then(|v| v.int())
        .and_then(|v| usize::try_from(v).ok())
        .ok_or(kind.bad("blend has no valid count"))?;
    let total = n
        .checked_mul(k + 1)
        .filter(|&t| t <= operands.len())
        .ok_or(kind.bad("blend has too few operands"))?;
    let first = operands.len() - total;
    operands.truncate(first + n);
    Ok(())
}

/// Returns the operands of the first entry with `op`.
pub(super) fn find<'d, 'a>(entries: &'d [Entry<'a>], op: Op) -> Option<&'d [Operand<'a>]> {
    entries
        .iter()
        .find(|e| e.op == op)
        .map(|e| e.operands.as_slice())
}

/// Returns the last operand of `op` as an offset or a size.
pub(super) fn find_usize(entries: &[Entry<'_>], op: Op) -> Option<usize> {
    find(entries, op)?
        .last()?
        .int()
        .and_then(|v| usize::try_from(v).ok())
}

/// Returns the (size, offset) operands of the `Private` operator.
pub(super) fn private_range(
    entries: &[Entry<'_>],
    kind: Kind,
) -> Result<(usize, usize), FontError> {
    match find(entries, op::PRIVATE) {
        Some([size, offset]) => {
            let size = size.int().and_then(|v| usize::try_from(v).ok());
            let offset = offset.int().and_then(|v| usize::try_from(v).ok());
            size.zip(offset)
                .ok_or(kind.bad("the Private operator has a negative operand"))
        }
        _ => Err(kind.bad("a font DICT has no valid Private operator")),
    }
}

/// Appends the DICT encoding of an integer in the shortest form.
pub(super) fn encode_dict_int(out: &mut Vec<u8>, v: i32) {
    match v {
        -107..=107 => out.push((v + 139) as u8),
        108..=1131 => {
            let w = v - 108;
            out.extend_from_slice(&[(w / 256 + 247) as u8, (w % 256) as u8]);
        }
        -1131..=-108 => {
            let w = -v - 108;
            out.extend_from_slice(&[(w / 256 + 251) as u8, (w % 256) as u8]);
        }
        -32768..=32767 => {
            out.push(28);
            out.extend_from_slice(&(v as i16).to_be_bytes());
        }
        _ => encode_dict_int5(out, v),
    }
}

/// Appends the 5-byte DICT encoding of an integer. Offsets use this form,
/// so that their size does not depend on their value.
pub(super) fn encode_dict_int5(out: &mut Vec<u8>, v: i32) {
    out.push(29);
    out.extend_from_slice(&v.to_be_bytes());
}

/// Appends a DICT operator.
pub(super) fn encode_op(out: &mut Vec<u8>, op: Op) {
    if op >= 0x0C00 {
        out.extend_from_slice(&[12, (op & 0xFF) as u8]);
    } else {
        out.push(op as u8);
    }
}

/// How each glyph selects its Font DICT.
#[derive(Clone, Copy, Debug)]
pub(super) enum FdSelect<'a> {
    /// A name-keyed font: one Private DICT for all glyphs.
    Single,
    /// Format 0: one byte for each glyph.
    Format0(&'a [u8]),
    /// Format 3 (`CFF `) or 4 (`CFF2`): ranges of glyphs, then a sentinel.
    Ranges {
        data: &'a [u8],
        count: usize,
        /// 3 for 16-bit glyphs and 8-bit indexes, 4 for 32-bit glyphs and
        /// 16-bit indexes.
        format: u8,
    },
}

impl<'a> FdSelect<'a> {
    pub(super) fn parse(
        table: &'a [u8],
        pos: usize,
        num_glyphs: u16,
        kind: Kind,
    ) -> Result<Self, FontError> {
        let format = u8_at(table, pos).ok_or(kind.truncated())?;
        let rest = table.get(pos + 1..).ok_or(kind.truncated())?;
        match format {
            0 => Ok(Self::Format0(
                rest.get(..usize::from(num_glyphs))
                    .ok_or(kind.truncated())?,
            )),
            3 => {
                let count = usize::from(u16_at(rest, 0).ok_or(kind.truncated())?);
                let data = rest.get(2..2 + count * 3 + 2).ok_or(kind.truncated())?;
                Ok(Self::Ranges {
                    data,
                    count,
                    format,
                })
            }
            4 if kind.cff2 => {
                let count = u32_at(rest, 0).ok_or(kind.truncated())? as usize;
                let len = count
                    .checked_mul(6)
                    .and_then(|n| n.checked_add(4))
                    .ok_or(kind.truncated())?;
                let data = rest.get(4..4 + len).ok_or(kind.truncated())?;
                Ok(Self::Ranges {
                    data,
                    count,
                    format,
                })
            }
            _ => Err(kind.bad("FDSelect has an unknown format")),
        }
    }

    /// Returns the Font DICT index of glyph `gid`. The result is smaller
    /// than `fd_count`, or the function gives an error.
    pub(super) fn fd(&self, gid: u16, fd_count: usize, kind: Kind) -> Result<usize, FontError> {
        let fd = match *self {
            Self::Single => 0,
            Self::Format0(bytes) => usize::from(
                *bytes
                    .get(usize::from(gid))
                    .ok_or(kind.bad("FDSelect does not cover a glyph"))?,
            ),
            Self::Ranges {
                data,
                count,
                format,
            } => {
                let gid = u32::from(gid);
                let first_of = |k: usize| range_at(data, format, k).map(|r| r.0);
                // Binary search for the last range that starts at or before
                // the glyph. Range `count` is the sentinel.
                let (mut lo, mut hi) = (0usize, count);
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    if first_of(mid).ok_or(kind.truncated())? <= gid {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                let k = lo
                    .checked_sub(1)
                    .ok_or(kind.bad("FDSelect does not cover a glyph"))?;
                if first_of(k + 1).ok_or(kind.truncated())? <= gid {
                    return Err(kind.bad("FDSelect does not cover a glyph"));
                }
                range_at(data, format, k).ok_or(kind.truncated())?.1
            }
        };
        if fd >= fd_count {
            return Err(kind.bad("FDSelect selects a Font DICT that does not exist"));
        }
        Ok(fd)
    }
}

/// Returns the first glyph and the Font DICT index of range `k` of an
/// FDSelect in format 3 (16-bit glyph, 8-bit index) or 4 (32-bit glyph,
/// 16-bit index). The sentinel after the last range has only a glyph; its
/// index is 0.
fn range_at(data: &[u8], format: u8, k: usize) -> Option<(u32, usize)> {
    if format == 3 {
        let p = k.checked_mul(3)?;
        Some((
            u32::from(u16_at(data, p)?),
            u8_at(data, p + 2).map_or(0, usize::from),
        ))
    } else {
        let p = k.checked_mul(6)?;
        Some((u32_at(data, p)?, u16_at(data, p + 4).map_or(0, usize::from)))
    }
}

/// Returns the glyph ID of the glyph with the string ID `sid`, from the
/// charset at `offset` of a name-keyed `CFF ` table. The offset 0 selects
/// the predefined ISOAdobe charset, where the glyph ID is the string ID.
pub(super) fn glyph_for_sid(table: &[u8], offset: usize, num_glyphs: u16, sid: u16) -> Option<u16> {
    if sid == 0 {
        return Some(0);
    }
    match offset {
        0 => (sid <= 228 && sid < num_glyphs).then_some(sid),
        1 | 2 => None,
        _ => {
            let format = u8_at(table, offset)?;
            let mut gid = 1u16;
            let mut pos = offset + 1;
            while gid < num_glyphs {
                match format {
                    0 => {
                        if u16_at(table, pos)? == sid {
                            return Some(gid);
                        }
                        gid += 1;
                        pos += 2;
                    }
                    1 | 2 => {
                        let first = u16_at(table, pos)?;
                        let left = if format == 1 {
                            u16::from(u8_at(table, pos + 2)?)
                        } else {
                            u16_at(table, pos + 2)?
                        };
                        if sid >= first && u32::from(sid) <= u32::from(first) + u32::from(left) {
                            let found = u32::from(gid) + u32::from(sid - first);
                            return u16::try_from(found).ok().filter(|&g| g < num_glyphs);
                        }
                        gid = gid.checked_add(left)?.checked_add(1)?;
                        pos += if format == 1 { 3 } else { 4 };
                    }
                    _ => return None,
                }
            }
            None
        }
    }
}

/// Returns the region count of each item variation data of the `CFF2`
/// variation store at `offset`. A charstring or DICT `blend` needs the
/// region count of the data that `vsindex` selects.
pub(super) fn region_counts(
    table: &[u8],
    offset: usize,
    kind: Kind,
) -> Result<Vec<u16>, FontError> {
    // The store starts after a 16-bit length.
    let store = offset.checked_add(2).ok_or(kind.truncated())?;
    let count = usize::from(u16_at(table, store + 6).ok_or(kind.truncated())?);
    slice(table, store + 8, count * 4).ok_or(kind.truncated())?;
    (0..count)
        .map(|k| {
            let data = u32_at(table, store + 8 + k * 4).ok_or(kind.truncated())? as usize;
            u16_at(table, store.checked_add(data).ok_or(kind.truncated())? + 4)
                .ok_or(kind.truncated())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFF: Kind = Kind {
        tag: *b"CFF ",
        cff2: false,
    };

    #[test]
    fn dict_ints_round_trip() {
        for v in [
            0, 107, -107, 108, 1131, -108, -1131, 1132, 32767, -32768, 40000, -70000,
        ] {
            let mut out = Vec::new();
            encode_dict_int(&mut out, v);
            out.push(17);
            let entries = dict(&out, CFF, &[]).unwrap_or_default();
            assert_eq!(entries[0].operands, [Operand::Int(v)], "{v}");
        }
    }

    #[test]
    fn an_index_with_a_huge_count_is_truncated() {
        let table = [0xFF, 0xFF, 1, 1, 2];
        assert_eq!(
            Index::parse(&table, 0, CFF).err(),
            Some(FontError::Truncated(*b"CFF "))
        );
    }
}
