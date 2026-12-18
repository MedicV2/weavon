//! Writes a CID-keyed `CFF ` table without subroutines.
//!
//! The table has the character collection `Adobe-Identity-0` and an
//! identity charset, so the CID of each glyph is its glyph ID. A PDF
//! embeds the table as a `CIDFontType0C` font program.

use crate::error::FontError;
use crate::face::tag;
use weavon_ast::slicing::SliceExt as _;

use super::parse::{Op, encode_dict_int, encode_dict_int5, encode_op, op};

/// The `CIDCount` operator.
const CID_COUNT: Op = 0x0C22;
/// The first custom string ID: `Adobe` is 391 and `Identity` is 392.
const FIRST_CUSTOM_SID: i32 = 391;

/// A Font DICT of the output, with its Private DICT.
pub(super) struct FontDict {
    /// The encoded `FontMatrix` entry (operands and operator), if any.
    pub(super) matrix: Option<Vec<u8>>,
    /// The encoded Private DICT, without `Subrs`.
    pub(super) private: Vec<u8>,
}

/// The parts of the output table.
pub(super) struct Table<'a> {
    pub(super) name: &'a [u8],
    /// Encoded Top DICT entries that the output keeps (`FontMatrix`,
    /// `FontBBox`).
    pub(super) top: Vec<u8>,
    pub(super) fds: Vec<FontDict>,
    /// The Font DICT of each output glyph.
    pub(super) fd_of: Vec<u8>,
    pub(super) char_strings: Vec<Vec<u8>>,
}

fn overflow() -> FontError {
    FontError::Overflow(tag::CFF)
}

/// Writes a CFF INDEX.
fn index<'b>(items: impl ExactSizeIterator<Item = &'b [u8]> + Clone) -> Result<Vec<u8>, FontError> {
    let count = u16::try_from(items.len()).map_err(|_| overflow())?;
    let mut out = count.to_be_bytes().to_vec();
    if count == 0 {
        return Ok(out);
    }
    let total: usize = items.clone().map(<[u8]>::len).sum();
    let last = total + 1;
    let off_size: u8 = match last {
        0..=0xFF => 1,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFF_FFFF => 3,
        _ => 4,
    };
    out.push(off_size);
    let mut offset = 1usize;
    let put = |out: &mut Vec<u8>, v: usize| {
        let bytes = (v as u32).to_be_bytes();
        out.extend_from_slice(bytes.at(4 - usize::from(off_size)..));
    };
    put(&mut out, offset);
    for item in items.clone() {
        offset += item.len();
        put(&mut out, offset);
    }
    for item in items {
        out.extend_from_slice(item);
    }
    Ok(out)
}

fn offset(v: usize) -> Result<i32, FontError> {
    i32::try_from(v).map_err(|_| overflow())
}

impl Table<'_> {
    /// Writes the table.
    pub(super) fn write(&self) -> Result<Vec<u8>, FontError> {
        let n = self.char_strings.len();
        let header = [1u8, 0, 4, 4];
        let names = index([self.name].into_iter())?;
        let strings = index([&b"Adobe"[..], &b"Identity"[..]].into_iter())?;
        let gsubrs = [0u8, 0];

        // The charset: CIDs 1 to n - 1 for glyphs 1 to n - 1.
        let mut charset = Vec::new();
        if n > 1 {
            charset.push(2);
            charset.extend_from_slice(&1u16.to_be_bytes());
            charset.extend_from_slice(&u16::try_from(n - 2).map_err(|_| overflow())?.to_be_bytes());
        } else {
            charset.push(0);
        }

        // FDSelect format 3: one range for each run of glyphs with the
        // same Font DICT.
        let mut ranges: Vec<(u16, u8)> = Vec::new();
        for (gid, &fd) in self.fd_of.iter().enumerate() {
            if ranges.last().is_none_or(|r| r.1 != fd) {
                ranges.push((u16::try_from(gid).map_err(|_| overflow())?, fd));
            }
        }
        let mut fd_select = vec![3];
        fd_select.extend_from_slice(
            &u16::try_from(ranges.len())
                .map_err(|_| overflow())?
                .to_be_bytes(),
        );
        for (first, fd) in &ranges {
            fd_select.extend_from_slice(&first.to_be_bytes());
            fd_select.push(*fd);
        }
        fd_select.extend_from_slice(&u16::try_from(n).map_err(|_| overflow())?.to_be_bytes());

        let char_strings = index(self.char_strings.iter().map(Vec::as_slice))?;

        // The Top DICT and the Font DICTs hold offsets in the 5-byte form,
        // so their sizes do not depend on the offsets.
        let top_dict = |offsets: [usize; 4]| -> Result<Vec<u8>, FontError> {
            let [charset, fd_select, fd_array, char_strings] = offsets;
            let mut d = Vec::new();
            encode_dict_int(&mut d, FIRST_CUSTOM_SID);
            encode_dict_int(&mut d, FIRST_CUSTOM_SID + 1);
            encode_dict_int(&mut d, 0);
            encode_op(&mut d, op::ROS);
            d.extend_from_slice(&self.top);
            encode_dict_int(&mut d, offset(n)?);
            encode_op(&mut d, CID_COUNT);
            for (value, operator) in [
                (charset, op::CHARSET),
                (fd_select, op::FD_SELECT),
                (fd_array, op::FD_ARRAY),
                (char_strings, op::CHAR_STRINGS),
            ] {
                encode_dict_int5(&mut d, offset(value)?);
                encode_op(&mut d, operator);
            }
            Ok(d)
        };
        let font_dicts = |privates: &[usize]| -> Result<Vec<Vec<u8>>, FontError> {
            self.fds
                .iter()
                .zip(privates)
                .map(|(fd, &at)| {
                    let mut d = fd.matrix.clone().unwrap_or_default();
                    encode_dict_int5(&mut d, offset(fd.private.len())?);
                    encode_dict_int5(&mut d, offset(at)?);
                    encode_op(&mut d, op::PRIVATE);
                    Ok(d)
                })
                .collect()
        };

        let top_len = index([top_dict([0; 4])?.as_slice()].into_iter())?.len();
        let zeros = vec![0; self.fds.len()];
        let fd_array_len = index(font_dicts(&zeros)?.iter().map(Vec::as_slice))?.len();
        let charset_at = header.len() + names.len() + top_len + strings.len() + gsubrs.len();
        let fd_select_at = charset_at + charset.len();
        let fd_array_at = fd_select_at + fd_select.len();
        let char_strings_at = fd_array_at + fd_array_len;
        let mut privates = Vec::with_capacity(self.fds.len());
        let mut at = char_strings_at + char_strings.len();
        for fd in &self.fds {
            privates.push(at);
            at += fd.private.len();
        }

        let top = index(
            [top_dict([charset_at, fd_select_at, fd_array_at, char_strings_at])?.as_slice()]
                .into_iter(),
        )?;
        let fd_array = index(font_dicts(&privates)?.iter().map(Vec::as_slice))?;
        let mut out = Vec::with_capacity(at);
        for part in [
            &header[..],
            &names,
            &top,
            &strings,
            &gsubrs,
            &charset,
            &fd_select,
            &fd_array,
            &char_strings,
        ] {
            out.extend_from_slice(part);
        }
        for fd in &self.fds {
            out.extend_from_slice(&fd.private);
        }
        debug_assert_eq!(out.len(), at);
        Ok(out)
    }
}
