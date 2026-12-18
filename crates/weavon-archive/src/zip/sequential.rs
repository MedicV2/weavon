//! The archive layout that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> reads, for compat mode.
//!
//! The local entries start at byte 0 and follow each other. The central
//! entries follow the last local entry, and the end-of-central-directory
//! record follows the last central entry. The name and the compression
//! method of an entry come from its central entry. The data comes from the
//! local entry at the central offset. The reader ignores the CRC, the
//! encryption flag, the central sizes and the fields of the end record.

use flate2::{Decompress, FlushDecompress, Status};
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;

use super::directory::{Entry, addressable_name};
use super::{
    ArchiveError, ArchiveLimits, ArchiveOpenError, CENTRAL_SIG, DEFLATED, EOCD_LEN, EOCD_SIG,
    FLAG_DESCRIPTOR, Fields, LOCAL_SIG, Malformed, STORED, corrupt, le_u32,
};

const LOCAL_LEN: usize = 30;
const DESCRIPTOR_SIG: [u8; 4] = *b"PK\x07\x08";
/// The local compressed size that means "see the ZIP64 extra field".
const ZIP64_SIZE: u32 = u32::MAX;
/// The highest ZIP version, 2.0, that a central entry may need. The low byte
/// of the field holds the version (APPNOTE.TXT 4.4.3).
const MAX_VERSION_NEEDED: u16 = 20;

/// The data range of one local entry.
struct Local {
    offset: usize,
    data: std::ops::Range<usize>,
}

/// Returns the entries of `bytes` in central directory order. The
/// `header_start` and `end` of each entry hold its data range.
pub(super) fn entries<'a>(
    bytes: &'a [u8],
    limits: &ArchiveLimits,
) -> Result<Vec<Entry<'a>>, ArchiveOpenError> {
    let mut pos = 0;
    let mut locals = Vec::new();
    while signature(bytes, pos)? == LOCAL_SIG {
        let (data, next) = local_entry(bytes, pos, limits)?;
        locals.push(Local { offset: pos, data });
        count_entry(locals.len(), limits)?;
        pos = next;
    }
    let mut entries = Vec::new();
    while signature(bytes, pos)? == CENTRAL_SIG {
        let mut entry = central_entry(bytes, &mut pos)?;
        let offset = entry.header_start;
        let local = usize::try_from(offset)
            .ok()
            .and_then(|offset| {
                let found = locals.binary_search_by_key(&offset, |local| local.offset);
                found.ok().map(|idx| &locals[idx])
            })
            .ok_or(ArchiveOpenError::Malformed(Malformed::NoDataAtOffset(
                offset,
            )))?;
        entry.header_start = local.data.start as u64;
        entry.end = local.data.end as u64;
        entry.compressed = local.data.len() as u64;
        entries.push(entry);
        count_entry(entries.len(), limits)?;
    }
    if signature(bytes, pos)? != EOCD_SIG {
        return Err(ArchiveError::NoCentralDirectory.into());
    }
    let comment = usize::from(super::le_u16(bytes, pos + EOCD_LEN - 2).ok_or(not_enough())?);
    if bytes.len() < pos + EOCD_LEN + comment {
        return Err(not_enough().into());
    }
    Ok(entries)
}

fn not_enough() -> ArchiveError {
    ArchiveError::NotEnoughBytes
}

fn signature(bytes: &[u8], pos: usize) -> Result<u32, ArchiveError> {
    le_u32(bytes, pos).ok_or(not_enough())
}

fn count_entry(count: usize, limits: &ArchiveLimits) -> Result<(), ArchiveError> {
    if count > limits.max_entries {
        return Err(ArchiveError::TooManyEntries {
            count,
            limit: limits.max_entries,
        });
    }
    Ok(())
}

fn check_method(method: u16) -> Result<(), ArchiveOpenError> {
    match method {
        STORED | DEFLATED => Ok(()),
        _ => Err(ArchiveOpenError::Malformed(Malformed::UnknownMethod(
            method,
        ))),
    }
}

/// Reads the local entry at `pos`. Returns its data range and the position
/// after the entry and its data descriptor.
fn local_entry(
    bytes: &[u8],
    pos: usize,
    limits: &ArchiveLimits,
) -> Result<(std::ops::Range<usize>, usize), ArchiveOpenError> {
    let mut fields = Fields::at(bytes, pos + 6).ok_or(not_enough())?;
    let mut header = || -> Option<_> {
        let flags = fields.u16()?;
        let method = fields.u16()?;
        fields.take(8)?; // time, date, CRC-32
        let compressed = fields.u32()?;
        fields.take(4)?; // uncompressed size
        let name = usize::from(fields.u16()?);
        let extra = usize::from(fields.u16()?);
        Some((flags, method, compressed, name + extra))
    };
    let (flags, method, compressed, names) = header().ok_or(not_enough())?;
    check_method(method)?;
    if compressed == ZIP64_SIZE {
        return Err(ArchiveOpenError::Malformed(Malformed::Zip64));
    }
    let start = pos + LOCAL_LEN + names;
    let rest = bytes.get(start..).ok_or(not_enough())?;
    let descriptor = flags & FLAG_DESCRIPTOR != 0;
    let len = match (descriptor, method) {
        (false, _) => compressed as usize,
        (true, STORED) => rest
            .windows(4)
            .position(|window| window == DESCRIPTOR_SIG)
            .ok_or(ArchiveOpenError::Malformed(
                Malformed::NoDescriptorSignature,
            ))?,
        (true, _) => deflate_len(rest, limits)?,
    };
    let end = start.checked_add(len).filter(|&end| end <= bytes.len());
    let end = end.ok_or(not_enough())?;
    if !descriptor {
        return Ok((start..end, end));
    }
    let mut next = end;
    if bytes.get(next..next + 4) == Some(&DESCRIPTOR_SIG) {
        next += 4;
    }
    let declared = le_u32(bytes, next + 4).ok_or(not_enough())?;
    if bytes.len() < next + 12 {
        return Err(not_enough().into());
    }
    if declared as usize != len {
        return Err(ArchiveOpenError::Malformed(Malformed::DescriptorSize {
            expected: declared,
            got: len as u64,
        }));
    }
    Ok((start..end, next + 12))
}

/// Returns the length of the deflate stream at the start of `data`. The
/// stream may inflate to at most the entry and total limits.
fn deflate_len(data: &[u8], limits: &ArchiveLimits) -> Result<usize, ArchiveError> {
    let cap = limits.max_entry.min(limits.max_total);
    let mut inflater = Decompress::new(false);
    let mut scratch = vec![0; 32 * 1024];
    loop {
        let before = (inflater.total_in(), inflater.total_out());
        let status = inflater
            .decompress(
                data.at(before.0 as usize..),
                &mut scratch,
                FlushDecompress::None,
            )
            .map_err(|error| corrupt("", error.to_string()))?;
        if inflater.total_out() > cap {
            return Err(ArchiveError::EntryTooLarge {
                name: "".into_text(),
                limit: cap,
            });
        }
        if status == Status::StreamEnd {
            return Ok(inflater.total_in() as usize);
        }
        // When the inflater makes no progress and has room for output, the
        // input ends inside the stream.
        if (inflater.total_in(), inflater.total_out()) == before {
            return Err(not_enough());
        }
    }
}

/// Reads the central entry at `pos` and moves `pos` past it. The
/// `header_start` of the entry holds the offset of its local entry.
fn central_entry<'a>(bytes: &'a [u8], pos: &mut usize) -> Result<Entry<'a>, ArchiveOpenError> {
    let mut fields = Fields::at(bytes, *pos + 6).ok_or(not_enough())?;
    let version = fields.u16().ok_or(not_enough())?;
    if version & 0xFF > MAX_VERSION_NEEDED {
        return Err(ArchiveOpenError::Malformed(Malformed::VersionNeeded(
            version,
        )));
    }
    let flags = fields.u16().ok_or(not_enough())?;
    let method = fields.u16().ok_or(not_enough())?;
    check_method(method)?;
    let mut header = || -> Option<_> {
        let time = fields.u16()?;
        let date = fields.u16()?;
        fields.take(12)?; // CRC-32, sizes
        let name = usize::from(fields.u16()?);
        let extra = usize::from(fields.u16()?);
        let comment = usize::from(fields.u16()?);
        fields.take(8)?; // disk number, internal and external attributes
        let offset = u64::from(fields.u32()?);
        let raw = fields.take(name)?;
        let extra = fields.take(extra)?;
        fields.take(comment)?;
        Some((time, date, offset, raw, extra))
    };
    let (time, date, offset, raw, extra) = header().ok_or(not_enough())?;
    let end = bytes.len() - fields.rest.len();
    let central_header = bytes.get(*pos..end).ok_or(not_enough())?;
    *pos = end;
    Ok(Entry {
        raw,
        central_header,
        name: addressable_name(raw, flags, extra),
        flags,
        method,
        time,
        date,
        crc: 0,
        compressed: 0,
        uncompressed: 0,
        header_start: offset,
        end: 0,
    })
}

#[cfg(test)]
mod tests;
