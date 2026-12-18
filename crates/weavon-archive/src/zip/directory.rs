//! The end of central directory record and the central directory entries.

use std::ops::Range;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::sort::SortCold;

use super::{
    ArchiveError, ArchiveOpenError, CENTRAL_LEN, CENTRAL_SIG, EOCD_LEN, EOCD_SIG, FLAG_UTF8,
    Fields, LOCAL_SIG, MAX_COMMENT_LEN, SENTINEL32, UNICODE_PATH_EXTRA_ID, ZIP64_EOCD_LEN,
    ZIP64_EOCD_SIG, ZIP64_EXTRA_ID, ZIP64_LOCATOR_LEN, ZIP64_LOCATOR_SIG, crc32_bytes, le_u16,
    le_u32, le_u64,
};

/// Returns the data of the first extra field with header `id`.
pub(super) fn extra_field(extra: &[u8], id: u16) -> Option<&[u8]> {
    extra.get(extra_field_range(extra, id)?)
}

pub(super) fn extra_field_range(extra: &[u8], id: u16) -> Option<Range<usize>> {
    let mut fields = Fields { rest: extra };
    while let (Some(header), Some(len)) = (fields.u16(), fields.u16()) {
        let start = extra.len() - fields.rest.len();
        let data = fields.take(usize::from(len))?;
        if header == id {
            return Some(start..start + data.len());
        }
    }
    None
}

/// Yields each end-of-central-directory signature position in the last
/// 65,535 + 22 bytes whose comment length fits the input, from the end.
pub(super) fn next_eocd(bytes: &[u8], cursor: &mut Option<usize>, first: usize) -> Option<usize> {
    while let Some(pos) = *cursor {
        *cursor = (pos > first).then(|| pos - 1);
        if le_u32(bytes, pos) == Some(EOCD_SIG)
            && le_u16(bytes, pos + 20)
                .is_some_and(|len| usize::from(len) <= bytes.len() - pos - EOCD_LEN)
        {
            return Some(pos);
        }
    }
    None
}

pub(super) fn eocd_start(bytes: &[u8]) -> (Option<usize>, usize) {
    let first = bytes.len().saturating_sub(EOCD_LEN + MAX_COMMENT_LEN);
    (bytes.len().checked_sub(EOCD_LEN), first)
}

/// Returns the position of the ZIP64 end-of-central-directory record that the
/// locator directly before `eocd` names, if both records are valid.
pub(super) fn zip64_eocd(bytes: &[u8], eocd: usize) -> Option<usize> {
    let locator = eocd.checked_sub(ZIP64_LOCATOR_LEN)?;
    if le_u32(bytes, locator)? != ZIP64_LOCATOR_SIG {
        return None;
    }
    let record = usize::try_from(le_u64(bytes, locator + 8)?).ok()?;
    let fits = record
        .checked_add(ZIP64_EOCD_LEN)
        .is_some_and(|end| end <= locator);
    (fits && le_u32(bytes, record)? == ZIP64_EOCD_SIG).then_some(record)
}

/// Pre-checks the raw end-of-central-directory (and ZIP64 record when present)
/// entry count of every candidate before the central directory is parsed,
/// preventing unbounded allocation on crafted archives.
pub(super) fn precheck_eocd_entry_count(
    bytes: &[u8],
    max_entries: usize,
) -> Result<(), ArchiveError> {
    let (mut cursor, first) = eocd_start(bytes);
    while let Some(eocd) = next_eocd(bytes, &mut cursor, first) {
        let declared = match zip64_eocd(bytes, eocd) {
            Some(record) => le_u64(bytes, record + 24)
                .unwrap_or(0)
                .max(le_u64(bytes, record + 32).unwrap_or(0)),
            None => u64::from(
                le_u16(bytes, eocd + 8)
                    .unwrap_or(0)
                    .max(le_u16(bytes, eocd + 10).unwrap_or(0)),
            ),
        };
        if declared > max_entries as u64 {
            return Err(ArchiveError::TooManyEntries {
                count: usize::try_from(declared).unwrap_or(usize::MAX),
                limit: max_entries,
            });
        }
    }
    Ok(())
}

/// One central directory entry, with offsets relative to the input start.
#[derive(Debug, Clone, Copy)]
pub(super) struct Entry<'a> {
    /// Raw name bytes from the central directory.
    pub(super) raw: &'a [u8],
    pub(super) central_header: &'a [u8],
    /// The name, when the entry is addressable by its raw UTF-8 bytes.
    pub(super) name: Option<&'a str>,
    pub(super) flags: u16,
    pub(super) method: u16,
    pub(super) time: u16,
    pub(super) date: u16,
    pub(super) crc: u32,
    pub(super) compressed: u64,
    pub(super) uncompressed: u64,
    pub(super) header_start: u64,
    /// The end of the bytes that the entry may use: the next local header or
    /// the central directory start, whichever comes first.
    pub(super) end: u64,
}

pub(super) struct Directory<'a> {
    pub(super) entries: Vec<Entry<'a>>,
    pub(super) start: u64,
}

/// Parses the central directory that the record at `eocd` describes.
pub(super) fn parse_directory(bytes: &[u8], eocd: usize) -> Option<Directory<'_>> {
    let mut fields = Fields::at(bytes, eocd + 10)?;
    let mut count = u64::from(fields.u16()?);
    let mut size = u64::from(fields.u32()?);
    let mut offset = u64::from(fields.u32()?);
    let mut end = eocd;
    if let Some(record) = zip64_eocd(bytes, eocd) {
        let mut fields = Fields::at(bytes, record + 32)?;
        count = fields.u64()?;
        size = fields.u64()?;
        offset = fields.u64()?;
        end = record;
    }
    // Bytes in front of the archive (for example a self-extractor stub) move
    // every offset by the same amount.
    let start = (end as u64).checked_sub(size)?;
    let prefix = start.checked_sub(offset)?;
    let directory = bytes.get(usize::try_from(start).ok()?..end)?;
    let count = usize::try_from(count).ok()?;
    if count > directory.len() / CENTRAL_LEN {
        return None;
    }
    let mut fields = Fields { rest: directory };
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        entries.push(parse_central_entry(&mut fields, prefix)?);
    }
    Some(Directory { entries, start })
}

fn parse_central_entry<'a>(fields: &mut Fields<'a>, prefix: u64) -> Option<Entry<'a>> {
    let header = fields.rest;
    if fields.u32()? != CENTRAL_SIG {
        return None;
    }
    fields.take(4)?; // version made by, version needed
    let flags = fields.u16()?;
    let method = fields.u16()?;
    let time = fields.u16()?;
    let date = fields.u16()?;
    let crc = fields.u32()?;
    let mut compressed = u64::from(fields.u32()?);
    let mut uncompressed = u64::from(fields.u32()?);
    let name_len = usize::from(fields.u16()?);
    let extra_len = usize::from(fields.u16()?);
    let comment_len = usize::from(fields.u16()?);
    fields.take(8)?; // disk number, internal attributes, external attributes
    let mut offset = u64::from(fields.u32()?);
    let raw = fields.take(name_len)?;
    let extra = fields.take(extra_len)?;
    fields.take(comment_len)?;
    let central_header = header.get(..header.len() - fields.rest.len())?;

    let sentinels = [&mut uncompressed, &mut compressed, &mut offset];
    if sentinels.iter().any(|value| **value == SENTINEL32) {
        let mut zip64 = Fields {
            rest: extra_field(extra, ZIP64_EXTRA_ID)?,
        };
        for value in sentinels {
            if *value == SENTINEL32 {
                *value = zip64.u64()?;
            }
        }
    }

    Some(Entry {
        raw,
        central_header,
        name: addressable_name(raw, flags, extra),
        flags,
        method,
        time,
        date,
        crc,
        compressed,
        uncompressed,
        header_start: offset.checked_add(prefix)?,
        end: 0,
    })
}

/// Returns the name when the raw bytes are the exact entry name: UTF-8 bytes
/// with flag bit 11, or plain ASCII. Other names are CP437 text that other
/// readers transcode, so a lookup by raw bytes would be ambiguous.
pub(super) fn addressable_name<'a>(raw: &'a [u8], flags: u16, extra: &[u8]) -> Option<&'a str> {
    let name = std::str::from_utf8(raw).ok()?;
    if flags & FLAG_UTF8 != 0 {
        return Some(name);
    }
    (name.is_ascii() && !unicode_path_overrides(raw, extra)).then_some(name)
}

/// Returns `true` when a current Info-ZIP Unicode Path extra field (0x7075)
/// names the entry differently from its raw name.
fn unicode_path_overrides(raw: &[u8], extra: &[u8]) -> bool {
    let Some(mut field) = extra_field(extra, UNICODE_PATH_EXTRA_ID).map(|rest| Fields { rest })
    else {
        return false;
    };
    match (field.array::<1>(), field.u32()) {
        (Some([1]), Some(crc)) => crc == crc32_bytes(raw) && field.rest != raw,
        _ => false,
    }
}

/// Returns `true` when the comment of the end record at `eocd` ends the file.
/// A cut-off archive can still hold the signature in its entry data.
pub(super) fn ends_file(bytes: &[u8], eocd: usize) -> bool {
    le_u16(bytes, eocd + 20).is_some_and(|len| eocd + EOCD_LEN + usize::from(len) == bytes.len())
}

/// Returns `true` when a directory with no entries follows a local header, so
/// the directory cannot belong to the archive.
pub(super) fn orphans_data(bytes: &[u8], dir: &Directory<'_>) -> bool {
    dir.entries.is_empty() && le_u32(bytes, 0) == Some(LOCAL_SIG)
}

pub(super) fn missing_directory(bytes: &[u8], saw_eocd: bool) -> ArchiveOpenError {
    if !saw_eocd && le_u32(bytes, 0) == Some(LOCAL_SIG) {
        return ArchiveOpenError::Truncated;
    }
    ArchiveError::NoCentralDirectory.into()
}

/// Sets each entry end to the next local header start or to the directory
/// start. Entries that share a local header get no data, so overlapping
/// entries cannot reuse compressed bytes.
pub(super) fn set_entry_ends(entries: &mut [Entry<'_>], directory_start: u64) {
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_cold_by_key(|&idx| entries.at(idx).header_start);
    let starts: Vec<u64> = order
        .iter()
        .map(|&idx| entries.at(idx).header_start)
        .collect();
    for (pos, &idx) in order.iter().enumerate() {
        let start = starts.copy_at(pos);
        let shared = pos
            .checked_sub(1)
            .is_some_and(|prev| starts.copy_at(prev) == start);
        let next = starts.get(pos + 1).copied().unwrap_or(directory_start);
        entries[idx].end = if shared || next == start {
            start
        } else {
            next.min(directory_start)
        };
    }
}
