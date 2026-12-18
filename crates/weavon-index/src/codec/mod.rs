//! The frame of an index file, version 2. All numbers are little endian.
//!
//! | Offset | Size | Field |
//! | --- | --- | --- |
//! | 0 | 8 | The magic number `WVIDX\0\r\n` |
//! | 8 | 2 | The format version, 2 |
//! | 10 | 2 | The flags, 0 |
//! | 12 | 4 | The number of sections, 7 |
//! | 16 | 8 | The length of the file |
//! | 24 | 4 | The CRC-32 of gzip and ZIP over the file with this field set to zero |
//! | 28 | 4 | Zero |
//! | 32 | 7 x 24 | The kind, 4 zero bytes, the offset and the length of each section |
//!
//! The sections follow the table one after the other, in the order of
//! [`Section`], up to the end of the file.

pub(crate) mod bytes;

use crate::entity::EntityKind;
use crate::error::IndexError;
use crate::limits::IndexLimits;

const MAGIC: [u8; 8] = *b"WVIDX\0\r\n";
pub(crate) const VERSION: u16 = 2;
const CHECKSUM_AT: usize = 24;
const CHECKSUM_END: usize = 28;
const HEADER_LEN: usize = 32;
const ENTRY_LEN: usize = 24;
const SECTIONS: usize = 7;
const BODY_AT: usize = HEADER_LEN + SECTIONS * ENTRY_LEN;

/// The sections of an index file, in file order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Meta,
    /// One record for each document, in path order.
    Docs,
    /// One record for each block, document after document.
    Blocks,
    /// The text of all blocks, one after the other.
    Text,
    /// The terms in byte order, each with its document count and the
    /// length of its postings.
    Terms,
    /// The postings of all terms, one after the other.
    Postings,
    /// The entities, in the order of [`EntityOrder`].
    Entities,
}

/// The order of the rows of [`Section::Entities`].
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct EntityOrder<'a> {
    pub(crate) kind: EntityKind,
    pub(crate) key: &'a str,
    pub(crate) doc: u32,
    pub(crate) block: u32,
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) raw: &'a str,
}

impl Section {
    pub(crate) const ALL: [Section; SECTIONS] = [
        Section::Meta,
        Section::Docs,
        Section::Blocks,
        Section::Text,
        Section::Terms,
        Section::Postings,
        Section::Entities,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Section::Meta => "meta",
            Section::Docs => "documents",
            Section::Blocks => "blocks",
            Section::Text => "text",
            Section::Terms => "terms",
            Section::Postings => "postings",
            Section::Entities => "entities",
        }
    }

    fn kind(self) -> u32 {
        self as u32 + 1
    }
}

pub(crate) fn frame(
    sections: [Vec<u8>; SECTIONS],
    limits: &IndexLimits,
) -> Result<Vec<u8>, IndexError> {
    let total = BODY_AT as u64 + sections.iter().map(|part| part.len() as u64).sum::<u64>();
    crate::limits::check_limit("max_index_bytes", total, max_bytes(limits))?;
    let mut file = Vec::with_capacity(total as usize);
    file.extend_from_slice(&MAGIC);
    file.extend_from_slice(&VERSION.to_le_bytes());
    file.extend_from_slice(&0u16.to_le_bytes());
    file.extend_from_slice(&(SECTIONS as u32).to_le_bytes());
    file.extend_from_slice(&total.to_le_bytes());
    file.extend_from_slice(&[0u8; HEADER_LEN - CHECKSUM_AT]);
    let mut offset = BODY_AT as u64;
    for (section, part) in Section::ALL.iter().zip(&sections) {
        file.extend_from_slice(&section.kind().to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&offset.to_le_bytes());
        file.extend_from_slice(&(part.len() as u64).to_le_bytes());
        offset += part.len() as u64;
    }
    for part in &sections {
        file.extend_from_slice(part);
    }
    let checksum = checksum(&file);
    file[CHECKSUM_AT..CHECKSUM_END].copy_from_slice(&checksum);
    Ok(file)
}

pub(crate) fn unframe<'a>(
    file: &'a [u8],
    limits: &IndexLimits,
) -> Result<[&'a [u8]; SECTIONS], IndexError> {
    if file.len() < HEADER_LEN || file[..8] != MAGIC {
        return Err(IndexError::NotAnIndex);
    }
    let version = u16::from_le_bytes([file[8], file[9]]);
    if version != VERSION {
        return Err(IndexError::UnsupportedVersion(version));
    }
    let flags = u16::from_le_bytes([file[10], file[11]]);
    if flags != 0 {
        return Err(IndexError::UnsupportedFlags(flags));
    }
    crate::limits::check_limit("max_index_bytes", file.len() as u64, max_bytes(limits))?;
    let mut header = bytes::ByteReader::new(&file[12..CHECKSUM_AT], "header");
    let count = header.u32()?;
    let length = header.u64()?;
    if count as usize != SECTIONS || length != file.len() as u64 || file.len() < BODY_AT {
        return Err(header.corrupt("the length or the section count is wrong"));
    }
    if file[CHECKSUM_END..HEADER_LEN] != [0; HEADER_LEN - CHECKSUM_END] {
        return Err(header.corrupt("the bytes after the checksum are not zero"));
    }
    if checksum(file) != file[CHECKSUM_AT..CHECKSUM_END] {
        return Err(IndexError::ChecksumMismatch);
    }
    let mut table = bytes::ByteReader::new(&file[HEADER_LEN..BODY_AT], "header");
    let mut parts = [&file[..0]; SECTIONS];
    let mut expected = BODY_AT as u64;
    for (section, part) in Section::ALL.iter().zip(parts.iter_mut()) {
        let (kind, zero, offset, len) = (table.u32()?, table.u32()?, table.u64()?, table.u64()?);
        let end = offset.checked_add(len).filter(|&end| end <= length);
        let Some(end) = end.filter(|_| kind == section.kind() && zero == 0 && offset == expected)
        else {
            return Err(table.corrupt("the section table is not in order"));
        };
        *part = &file[offset as usize..end as usize];
        expected = end;
    }
    if expected != length {
        return Err(table.corrupt("the sections do not end at the end of the file"));
    }
    Ok(parts)
}

fn checksum(file: &[u8]) -> [u8; 4] {
    let mut crc = flate2::Crc::new();
    crc.update(&file[..CHECKSUM_AT]);
    crc.update(&[0; CHECKSUM_END - CHECKSUM_AT]);
    crc.update(&file[CHECKSUM_END..]);
    crc.sum().to_le_bytes()
}

fn max_bytes(limits: &IndexLimits) -> u64 {
    limits.max_index_bytes.min(u64::from(u32::MAX))
}
