//! The file header, the cross-reference sections and the `/Prev` chain
//! (ISO 32000-1, 7.5).

use std::collections::{HashMap, HashSet};
use std::fmt;

use weavon_core::byte_source::ByteSource;

use crate::cursor::{Cursor, read_range};
use crate::error::{CosError, Result};
use crate::lexer::{Keyword, Token, is_whitespace, next_token};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Object};
use crate::parser::{Parsed, Parser, parse_indirect};
use crate::stream;

const HEADER_SEARCH_LEN: usize = 1024;
const STARTXREF_SEARCH_LEN: usize = 1024;
const OBJECT_NUMBERS: u64 = 1 << 32;

/// The PDF version of the file header, as in `%PDF-1.7`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// The number before the point.
    pub major: u8,
    /// The number after the point.
    pub minor: u8,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// One entry of the cross-reference index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum XrefEntry {
    /// The object number is free.
    Free {
        /// The next free object number.
        next: u32,
        /// The generation that the object number gets when it is used again.
        generation: u16,
    },
    /// The object is at a byte offset of the file.
    InUse {
        /// The offset of `N G obj`.
        offset: u64,
        /// The generation of the object.
        generation: u16,
    },
    /// The object is in an object stream, with generation 0.
    Compressed {
        /// The object number of the object stream.
        stream: u32,
        /// The place of the object in the object stream.
        index: u32,
    },
    /// A row of a cross-reference stream has a type that ISO 32000-1 does
    /// not define, so the object is null (7.5.8.3). The entry hides the
    /// entries of older revisions for the same object number.
    Null,
}

/// The form and the place of the cross-reference data of a revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum XrefKind {
    /// A cross-reference table at `offset`.
    Table {
        /// The offset of the `xref` keyword.
        offset: u64,
    },
    /// A cross-reference table at `offset` with an `/XRefStm` stream.
    Hybrid {
        /// The offset of the `xref` keyword.
        offset: u64,
        /// The offset of the cross-reference stream.
        stream_offset: u64,
    },
    /// A cross-reference stream at `offset`.
    Stream {
        /// The offset of the stream object.
        offset: u64,
    },
    /// A repair scan made the index, because the cross-reference data is
    /// damaged.
    Repaired,
}

/// One revision of the file, which is an original body or an incremental
/// update.
#[derive(Debug, Clone, PartialEq)]
pub struct Revision {
    /// The cross-reference data of the revision.
    pub xref: XrefKind,
    /// The trailer dictionary, or the dictionary of the cross-reference
    /// stream.
    pub trailer: Dict,
}

pub(crate) struct Chain {
    pub(crate) revisions: Vec<Revision>,
    pub(crate) index: HashMap<u32, XrefEntry>,
}

pub(crate) fn find_header(src: &dyn ByteSource) -> Result<Version> {
    let head = read_range(src, 0, HEADER_SEARCH_LEN)?;
    let missing = || CosError::malformed(0, "the first 1024 bytes have no %PDF-x.y header");
    let at = head
        .windows(5)
        .position(|window| window == b"%PDF-")
        .ok_or_else(missing)?;
    let rest = &head[at + 5..];
    let digits = |bytes: &[u8]| -> Option<u8> {
        let end = bytes
            .iter()
            .position(|byte| !byte.is_ascii_digit())
            .unwrap_or(bytes.len());
        std::str::from_utf8(&bytes[..end]).ok()?.parse().ok()
    };
    let major = digits(rest).ok_or_else(missing)?;
    let point = rest
        .iter()
        .position(|&byte| byte == b'.')
        .ok_or_else(missing)?;
    let minor = digits(&rest[point + 1..]).ok_or_else(missing)?;
    Ok(Version { major, minor })
}

pub(crate) struct Footer {
    pub(crate) offset: u64,
    pub(crate) ends_with_eof: bool,
}

pub(crate) fn read_footer(src: &dyn ByteSource, limits: &CosLimits) -> Result<Footer> {
    let start = src.len().saturating_sub(STARTXREF_SEARCH_LEN as u64);
    let tail = read_range(src, start, STARTXREF_SEARCH_LEN)?;
    let Some(at) = tail.windows(9).rposition(|window| window == b"startxref") else {
        return Err(CosError::malformed(
            start,
            "the last 1024 bytes have no startxref keyword",
        ));
    };
    let mut cur = Cursor::new(src, start + at as u64 + 9, limits);
    let offset = match next_token(&mut cur)? {
        Some(Token::Int(offset)) if (0..src.len() as i64).contains(&offset) => offset as u64,
        _ => {
            return Err(CosError::malformed(
                start + at as u64,
                "the startxref value is not an offset in the file",
            ));
        }
    };
    let rest = usize::try_from(cur.pos() - start)
        .ok()
        .and_then(|end| tail.get(end..))
        .unwrap_or_default();
    let marker = rest
        .iter()
        .position(|&byte| !is_whitespace(byte))
        .map_or(&[][..], |first| &rest[first..]);
    let ends_with_eof = marker
        .strip_prefix(b"%%EOF")
        .is_some_and(|after| after.iter().all(|&byte| is_whitespace(byte)));
    Ok(Footer {
        offset,
        ends_with_eof,
    })
}

/// Reads each cross-reference section from the last `startxref` along the
/// `/Prev` chain. A newer section hides the entries of an older one.
pub(crate) fn read_chain(src: &dyn ByteSource, limits: &CosLimits) -> Result<Chain> {
    let mut offset = read_footer(src, limits)?.offset;
    let mut chain = Chain {
        revisions: Vec::new(),
        index: HashMap::new(),
    };
    let mut seen = HashSet::new();
    loop {
        limits.check()?;
        if !seen.insert(offset) {
            return Err(CosError::malformed(
                offset,
                "the /Prev chain comes back to a section that it read before",
            ));
        }
        if chain.revisions.len() == limits.max_revisions {
            return Err(CosError::Limit(Limit::Revisions));
        }
        let (revision, entries) = read_section(src, offset, limits)?;
        for (num, entry) in entries {
            if chain.index.len() >= limits.max_objects as usize && !chain.index.contains_key(&num) {
                return Err(CosError::Limit(Limit::Objects));
            }
            chain.index.entry(num).or_insert(entry);
        }
        let prev = revision.trailer.get(b"Prev").cloned();
        chain.revisions.push(revision);
        offset = match prev {
            None => return Ok(chain),
            Some(Object::Int(prev)) if prev >= 0 => prev as u64,
            Some(_) => {
                return Err(CosError::malformed(
                    offset,
                    "the /Prev value is not an offset",
                ));
            }
        };
    }
}

/// Reads the section at `offset`. In a hybrid section, an entry of the
/// table comes first, then the stream fills the numbers that the table
/// leaves free (ISO 32000-1, 7.5.8.4).
fn read_section(
    src: &dyn ByteSource,
    offset: u64,
    limits: &CosLimits,
) -> Result<(Revision, Vec<(u32, XrefEntry)>)> {
    let mut cur = Cursor::new(src, offset, limits);
    if next_token(&mut cur)? != Some(Token::Keyword(Keyword::Xref)) {
        let (trailer, entries) = read_stream_section(src, offset, limits)?;
        return Ok((
            Revision {
                xref: XrefKind::Stream { offset },
                trailer,
            },
            entries,
        ));
    }
    let (trailer, table) = read_table(&mut cur, offset)?;
    let Some(stream_offset) = trailer.get_int(b"XRefStm") else {
        return Ok((
            Revision {
                xref: XrefKind::Table { offset },
                trailer,
            },
            table,
        ));
    };
    let stream_offset = u64::try_from(stream_offset)
        .map_err(|_| CosError::malformed(offset, "the /XRefStm value is not an offset"))?;
    let (_, from_stream) = read_stream_section(src, stream_offset, limits)?;
    let (free, used): (Vec<_>, Vec<_>) = table
        .into_iter()
        .partition(|(_, entry)| matches!(entry, XrefEntry::Free { .. }));
    let entries = used.into_iter().chain(from_stream).chain(free).collect();
    Ok((
        Revision {
            xref: XrefKind::Hybrid {
                offset,
                stream_offset,
            },
            trailer,
        },
        entries,
    ))
}

fn read_table(cur: &mut Cursor<'_>, offset: u64) -> Result<(Dict, Vec<(u32, XrefEntry)>)> {
    let limits = cur.limits();
    let mut entries = Vec::new();
    let mut subsections = Vec::new();
    loop {
        let start = cur.pos();
        let not_subsection = || {
            CosError::malformed(
                start,
                "a cross-reference table has a line that is not a subsection",
            )
        };
        let first = match next_token(cur)? {
            Some(Token::Keyword(Keyword::Trailer)) => break,
            Some(Token::Int(first)) => first,
            _ => return Err(not_subsection()),
        };
        let Some(Token::Int(count)) = next_token(cur)? else {
            return Err(not_subsection());
        };
        let subsection = Subsection::new(first, count).ok_or_else(|| {
            CosError::malformed(
                start,
                "a cross-reference subsection has a negative count or an object number past 4294967295",
            )
        })?;
        if entries.len() as u64 + u64::from(subsection.count) > u64::from(limits.max_objects) {
            return Err(CosError::Limit(Limit::Objects));
        }
        for num in subsection.nums() {
            let at = cur.pos();
            let entry = match (next_token(cur)?, next_token(cur)?, next_token(cur)?) {
                (
                    Some(Token::Int(field)),
                    Some(Token::Int(generation)),
                    Some(Token::Keyword(kind)),
                ) => table_entry(field, generation, kind),
                _ => None,
            };
            let Some(entry) = entry else {
                return Err(CosError::malformed(
                    at,
                    "a cross-reference table entry is not N G n or N G f",
                ));
            };
            entries.push((num, entry));
        }
        subsections.push(subsection);
    }
    check_disjoint(subsections, offset)?;
    let at = cur.pos();
    match Parser::new(cur).object(0)? {
        Object::Dict(trailer) => Ok((trailer, entries)),
        _ => Err(CosError::malformed(at, "the trailer is not a dictionary")),
    }
}

#[derive(Clone, Copy)]
struct Subsection {
    first: u32,
    count: u32,
}

impl Subsection {
    fn new(first: i64, count: i64) -> Option<Self> {
        let subsection = Subsection {
            first: u32::try_from(first).ok()?,
            count: u32::try_from(count).ok()?,
        };
        (subsection.end() <= OBJECT_NUMBERS).then_some(subsection)
    }

    fn end(self) -> u64 {
        u64::from(self.first) + u64::from(self.count)
    }

    fn nums(self) -> impl Iterator<Item = u32> {
        (0..self.count).map(move |place| self.first + place)
    }
}

fn check_disjoint(mut subsections: Vec<Subsection>, offset: u64) -> Result<()> {
    subsections.sort_unstable_by_key(|subsection| subsection.first);
    if subsections
        .windows(2)
        .any(|pair| u64::from(pair[1].first) < pair[0].end())
    {
        return Err(CosError::malformed(
            offset,
            "two subsections of a cross-reference section share an object number",
        ));
    }
    Ok(())
}

fn table_entry(field: i64, generation: i64, kind: Keyword) -> Option<XrefEntry> {
    let generation = u16::try_from(generation).ok()?;
    match kind {
        Keyword::InUse => Some(XrefEntry::InUse {
            offset: u64::try_from(field).ok()?,
            generation,
        }),
        Keyword::Free => Some(XrefEntry::Free {
            next: u32::try_from(field).ok()?,
            generation,
        }),
        _ => None,
    }
}

fn read_stream_section(
    src: &dyn ByteSource,
    offset: u64,
    limits: &CosLimits,
) -> Result<(Dict, Vec<(u32, XrefEntry)>)> {
    let mut cur = Cursor::new(src, offset, limits);
    let (_, parsed) = parse_indirect(&mut cur)?;
    let Parsed::Stream { dict, data_offset } = parsed else {
        return Err(CosError::malformed(
            offset,
            "the cross-reference offset names no xref table and no stream",
        ));
    };
    if !dict.has_name(b"Type", b"XRef") {
        return Err(CosError::malformed(
            offset,
            "the cross-reference stream has no /Type /XRef",
        ));
    }
    let layout = RowLayout::read(&dict, offset)?;
    if layout.rows() > u64::from(limits.max_objects) {
        return Err(CosError::Limit(Limit::Objects));
    }
    let data_len = stream::extent(src, data_offset, dict.get_int(b"Length"), limits)?;
    let mut direct = |object: &Object| match object {
        Object::Ref(_) => Err(CosError::malformed(
            offset,
            "a cross-reference stream has an indirect filter value",
        )),
        other => Ok(other.clone()),
    };
    let chain = stream::filter_chain(&dict, data_offset, &mut direct)?;
    let data = stream::decode_data(src, data_offset, data_len, &chain, limits)?;
    let entries = layout.entries(&data, offset)?;
    Ok((dict, entries))
}

struct RowLayout {
    widths: Vec<usize>,
    subsections: Vec<Subsection>,
}

impl RowLayout {
    fn read(dict: &Dict, offset: u64) -> Result<Self> {
        let malformed = || {
            CosError::malformed(
                offset,
                "the /W, /Index or /Size value of a cross-reference stream is not valid",
            )
        };
        let widths: Vec<usize> = match dict.get(b"W") {
            Some(Object::Array(items)) if items.len() == 3 => items
                .iter()
                .map(|item| {
                    item.as_int()
                        .and_then(|width| usize::try_from(width).ok())
                        .filter(|&width| width <= 8)
                })
                .collect::<Option<_>>()
                .ok_or_else(malformed)?,
            _ => return Err(malformed()),
        };
        if widths.iter().sum::<usize>() == 0 {
            return Err(malformed());
        }
        let size = dict
            .get_int(b"Size")
            .and_then(|size| u64::try_from(size).ok())
            .filter(|&size| size <= OBJECT_NUMBERS)
            .ok_or_else(malformed)?;
        let index: Vec<i64> = match dict.get(b"Index") {
            None => vec![0, size as i64],
            Some(Object::Array(items)) if items.len() % 2 == 0 => items
                .iter()
                .map(Object::as_int)
                .collect::<Option<_>>()
                .ok_or_else(malformed)?,
            Some(_) => return Err(malformed()),
        };
        let subsections: Vec<Subsection> = index
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[first, count]| {
                Subsection::new(first, count).filter(|subsection| subsection.end() <= size)
            })
            .collect::<Option<_>>()
            .ok_or_else(malformed)?;
        check_disjoint(subsections.clone(), offset)?;
        Ok(RowLayout {
            widths,
            subsections,
        })
    }

    fn rows(&self) -> u64 {
        self.subsections
            .iter()
            .map(|subsection| u64::from(subsection.count))
            .sum()
    }

    fn entries(&self, data: &[u8], offset: u64) -> Result<Vec<(u32, XrefEntry)>> {
        let row_len: usize = self.widths.iter().sum();
        let needed = usize::try_from(self.rows())
            .ok()
            .and_then(|rows| rows.checked_mul(row_len));
        if needed.is_none_or(|needed| data.len() < needed) {
            return Err(CosError::malformed(
                offset,
                "the data of a cross-reference stream ends before its last row",
            ));
        }
        let nums = self
            .subsections
            .iter()
            .flat_map(|subsection| subsection.nums());
        nums.zip(data.chunks_exact(row_len))
            .map(|(num, row)| {
                let (kind, rest) = row.split_at(self.widths[0]);
                let (second, third) = rest.split_at(self.widths[1]);
                let kind = if self.widths[0] == 0 { 1 } else { be(kind) };
                let entry = row_entry(kind, be(second), be(third)).ok_or_else(|| {
                    CosError::malformed(
                        offset,
                        "a field of a cross-reference stream row is out of range",
                    )
                })?;
                Ok((num, entry))
            })
            .collect()
    }
}

fn be(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0, |value, &byte| value << 8 | u64::from(byte))
}

fn row_entry(kind: u64, second: u64, third: u64) -> Option<XrefEntry> {
    Some(match kind {
        0 => XrefEntry::Free {
            next: u32::try_from(second).ok()?,
            generation: u16::try_from(third).ok()?,
        },
        1 => XrefEntry::InUse {
            offset: second,
            generation: u16::try_from(third).ok()?,
        },
        2 => XrefEntry::Compressed {
            stream: u32::try_from(second).ok()?,
            index: u32::try_from(third).ok()?,
        },
        _ => XrefEntry::Null,
    })
}
