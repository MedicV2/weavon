//! The bounded ZIP archive reader.

use std::collections::{HashMap, HashSet};
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;

use flate2::{Decompress, FlushDecompress, Status};
use weavon_core::CompatMode;
use weavon_core::cfb;

use super::directory::{
    Directory, Entry, ends_file, eocd_start, extra_field, missing_directory, next_eocd,
    orphans_data, parse_directory, precheck_eocd_entry_count, set_entry_ends,
};
use super::{
    ArchiveError, ArchiveLimits, ArchiveOpenError, DEFLATED, FLAG_DESCRIPTOR, FLAG_ENCRYPTED,
    FLAGS_MUST_MATCH, Fields, LOCAL_SIG, MAX_EOCD_ATTEMPTS, RATIO_CHECK_MIN_BYTES, SENTINEL32,
    STORED, ZIP64_EXTRA_ID, corrupt, crc32_bytes, sequential,
};

/// How an [`Archive`] found its entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    /// The central directory from the end record names each entry. A read
    /// checks the local header, the size and the CRC-32 of the entry.
    Directory,
    /// The layout that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> reads. The data range of each entry is
    /// known at open, and a read checks only the limits.
    Sequential,
}

/// A bounded, read-only ZIP archive backed by an in-memory byte slice.
pub struct Archive<'a> {
    pub(super) bytes: &'a [u8],
    limits: ArchiveLimits,
    pub(super) layout: Layout,
    pub(super) entries: Vec<Entry<'a>>,
    index: HashMap<&'a str, usize>,
    used: u64,
}

impl<'a> Archive<'a> {
    /// Opens a ZIP archive from `bytes`, validating input size, entry count,
    /// duplicate entry names, and UTF-8 addressability.
    pub fn open(bytes: &'a [u8], limits: ArchiveLimits) -> Result<Self, ArchiveError> {
        Ok(Self::open_in_mode(bytes, limits, CompatMode::Native)?)
    }

    /// Opens a ZIP archive from `bytes` as `mode` reads it. In compat mode
    /// the reader accepts and refuses the archives that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> accepts
    /// and refuses, with the same messages, and a later entry with the name
    /// of an earlier entry stays hidden. The limits apply in each mode.
    pub fn open_in_mode(
        bytes: &'a [u8],
        mut limits: ArchiveLimits,
        mode: CompatMode,
    ) -> Result<Self, ArchiveOpenError> {
        let size = bytes.len() as u64;
        if size > limits.max_input {
            return Err(ArchiveError::InputTooLarge {
                size,
                limit: limits.max_input,
            }
            .into());
        }
        if bytes.len() < 4 {
            return Err(ArchiveError::NotEnoughBytes.into());
        }
        // A compound file is not an archive, also when a ZIP archive follows
        // it. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does not read such a file either.
        if let Some(file) = cfb::sniff(bytes) {
            return Err(ArchiveOpenError::CompoundFile(file));
        }
        if let Some(ratio) = limits.max_ratio {
            limits.max_total = limits
                .max_total
                .min(size.saturating_mul(ratio).max(RATIO_CHECK_MIN_BYTES));
        }
        if !mode.is_native() {
            let entries = sequential::entries(bytes, &limits)?;
            let mut index = HashMap::with_capacity(entries.len());
            for (idx, entry) in entries.iter().enumerate() {
                if let Some(name) = entry.name {
                    index.entry(name).or_insert(idx);
                }
            }
            return Ok(Self {
                bytes,
                limits,
                layout: Layout::Sequential,
                entries,
                index,
                used: 0,
            });
        }
        precheck_eocd_entry_count(bytes, limits.max_entries)?;
        let (mut cursor, first) = eocd_start(bytes);
        let mut directory = None;
        let mut saw_eocd = false;
        for _ in 0..MAX_EOCD_ATTEMPTS {
            let Some(eocd) = next_eocd(bytes, &mut cursor, first) else {
                break;
            };
            saw_eocd |= ends_file(bytes, eocd);
            if let Some(dir) = parse_directory(bytes, eocd).filter(|dir| !orphans_data(bytes, dir))
            {
                directory = Some(dir);
                break;
            }
        }
        let Directory { mut entries, start } =
            directory.ok_or_else(|| missing_directory(bytes, saw_eocd))?;
        let count = entries.len();
        if count > limits.max_entries {
            return Err(ArchiveError::TooManyEntries {
                count,
                limit: limits.max_entries,
            }
            .into());
        }
        let mut seen = HashSet::with_capacity(count);
        if !entries.iter().all(|entry| seen.insert(entry.raw)) {
            return Err(ArchiveError::DuplicateNames.into());
        }
        set_entry_ends(&mut entries, start);
        let index = entries
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| Some((entry.name?, idx)))
            .collect();
        Ok(Self {
            bytes,
            limits,
            layout: Layout::Directory,
            entries,
            index,
            used: 0,
        })
    }

    /// Returns the total number of entries in the archive.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if the archive has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the cumulative decompressed bytes read so far.
    pub fn used_bytes(&self) -> u64 {
        self.used
    }

    /// Returns `true` if an addressable entry with exact raw name `name` exists.
    pub fn contains(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    pub(super) fn position(&self, name: &str) -> Option<usize> {
        self.index.get(name).copied()
    }

    /// Returns all addressable entry names in archive order.
    pub fn entry_names(&self) -> Vec<&str> {
        self.entries.iter().filter_map(|entry| entry.name).collect()
    }

    /// Returns the DOS modification time of the entry as Unix seconds.
    pub fn entry_modified(&self, idx: usize) -> Option<i64> {
        let entry = self.entries.get(idx)?;
        let [year, month, day, hour, minute, second] = dos_date_time(entry.date, entry.time)?;
        // Days since 1970-01-01, with March as the first month of the year.
        let year = year - i64::from(month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let month_from_march = if month > 2 { month - 3 } else { month + 9 };
        let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
        let days = era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100
            + day_of_year
            - 719_468;
        Some(days * 86_400 + hour * 3600 + minute * 60 + second)
    }

    /// Reads an entry by exact raw name. Returns `Ok(None)` if absent or not
    /// addressable. Enforces `max_entry`, `max_total`, and `max_ratio`.
    pub fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, ArchiveError> {
        let Some(idx) = self.position(name) else {
            return Ok(None);
        };
        self.read_index(idx).map(Some)
    }

    /// Reads the entry at `idx`, enforcing per-entry, cumulative, and ratio limits.
    pub fn read_index(&mut self, idx: usize) -> Result<Vec<u8>, ArchiveError> {
        let entry = *self
            .entries
            .get(idx)
            .ok_or_else(|| corrupt("", weavon_ast::join_text!("no entry at index ", idx)))?;
        let name = entry.name.unwrap_or("");
        // The size and the CRC-32 that the data must have, when known.
        let (data, expected) = match self.layout {
            Layout::Directory => {
                if entry.flags & FLAG_ENCRYPTED != 0 {
                    return Err(corrupt(name, "encrypted entries are not supported"));
                }
                let data = local_record(self.bytes, &entry)
                    .map_err(|detail| corrupt(name, detail))?
                    .data;
                (data, Some((entry.uncompressed, entry.crc)))
            }
            Layout::Sequential => (
                self.bytes
                    .at(entry.header_start as usize..entry.end as usize),
                None,
            ),
        };
        if !matches!(entry.method, STORED | DEFLATED) {
            return Err(corrupt(
                name,
                weavon_ast::join_text!("unsupported compression method ", entry.method),
            ));
        }
        let compressed = data.len() as u64;
        let declared = match expected {
            Some((size, _)) => size,
            None if entry.method == STORED => compressed,
            None => 0,
        };
        let remaining_total = self.limits.max_total.saturating_sub(self.used);
        self.check_declared(name, declared, compressed, remaining_total)?;
        let read_cap = self.limits.max_entry.min(remaining_total);
        if entry.method == STORED {
            return self.read_stored(name, data, expected, declared, read_cap);
        }
        self.inflate_entry(name, data, expected, read_cap)
    }

    fn check_declared(
        &self,
        name: &str,
        declared: u64,
        compressed: u64,
        remaining_total: u64,
    ) -> Result<(), ArchiveError> {
        if let Some(max_ratio) = self.limits.max_ratio
            && declared > RATIO_CHECK_MIN_BYTES
        {
            let ratio = declared.div_ceil(compressed.max(1));
            if ratio > max_ratio {
                return Err(ArchiveError::CompressionRatioExceeded {
                    name: name.into_text(),
                    ratio,
                    limit: max_ratio,
                });
            }
        }
        if declared > self.limits.max_entry {
            return Err(ArchiveError::EntryTooLarge {
                name: name.into_text(),
                limit: self.limits.max_entry,
            });
        }
        if declared > remaining_total {
            return Err(ArchiveError::TotalTooLarge {
                limit: self.limits.max_total,
            });
        }
        Ok(())
    }

    fn read_stored(
        &mut self,
        name: &str,
        data: &[u8],
        expected: Option<(u64, u32)>,
        declared: u64,
        read_cap: u64,
    ) -> Result<Vec<u8>, ArchiveError> {
        let compressed = data.len() as u64;
        if compressed == declared {
            self.used = self.used.saturating_add(declared);
            if let Some((_, crc)) = expected
                && crc32_bytes(data) != crc
            {
                return Err(corrupt(name, "CRC-32 does not match the central directory"));
            }
            return Ok(data.to_vec());
        }
        let read_limit = declared.min(read_cap).saturating_add(1);
        let actual = compressed.min(read_limit);
        self.used = self.used.saturating_add(actual);
        self.check_actual(name, actual, compressed)?;
        Err(corrupt(
            name,
            "entry size does not match the declared uncompressed size",
        ))
    }

    #[inline]
    fn check_actual(&self, name: &str, actual: u64, compressed: u64) -> Result<(), ArchiveError> {
        if actual > self.limits.max_entry {
            return Err(ArchiveError::EntryTooLarge {
                name: name.into_text(),
                limit: self.limits.max_entry,
            });
        }
        if let Some(max_ratio) = self.limits.max_ratio
            && actual > RATIO_CHECK_MIN_BYTES
        {
            let ratio = actual.div_ceil(compressed.max(1));
            if ratio > max_ratio {
                return Err(ArchiveError::CompressionRatioExceeded {
                    name: name.into_text(),
                    ratio,
                    limit: max_ratio,
                });
            }
        }
        if self.used > self.limits.max_total {
            return Err(ArchiveError::TotalTooLarge {
                limit: self.limits.max_total,
            });
        }
        Ok(())
    }

    #[inline(always)]
    fn inflate_entry(
        &mut self,
        name: &str,
        data: &[u8],
        expected: Option<(u64, u32)>,
        read_cap: u64,
    ) -> Result<Vec<u8>, ArchiveError> {
        let compressed = data.len() as u64;
        let ratio_cap = self.limits.max_ratio.map_or(u64::MAX, |max_ratio| {
            RATIO_CHECK_MIN_BYTES.max(max_ratio.saturating_mul(compressed.max(1)))
        });
        // Maximum valid output bytes that can satisfy declared, entry/total,
        // and compression-ratio limits before a 1-byte overflow probe.
        let target = expected.map_or(u64::MAX, |(size, _)| size);
        let safe_target = target.min(read_cap).min(ratio_cap);
        let initial_cap = usize::try_from(safe_target.min(MAX_PREALLOC_BYTES)).unwrap_or(0);
        let mut buf = Vec::with_capacity(initial_cap);
        let mut actual: u64 = 0;
        let mut crc = flate2::Crc::new();
        let mut decomp = Decompress::new(false);
        let mut in_pos = 0usize;
        let mut stream_done = false;

        // Inflate directly into `buf`'s spare capacity (zero intermediate chunk
        // copy) while bounding buffer growth to `safe_target`.
        while actual < safe_target {
            if buf.len() == buf.capacity() {
                let Some(extra) = next_zip_buffer_extra(buf.len(), 1, safe_target, read_cap) else {
                    break;
                };
                buf.reserve_exact(extra);
            }
            let prev_in = decomp.total_in();
            let prev_out = decomp.total_out();
            let prev_len = buf.len();
            let status = decomp
                .decompress_vec(data.at(in_pos..), &mut buf, FlushDecompress::None)
                .map_err(|error| corrupt(name, error.to_string()))?;
            let consumed = (decomp.total_in() - prev_in) as usize;
            let produced = decomp.total_out() - prev_out;
            in_pos += consumed;
            actual = actual.saturating_add(produced);
            // Charge inflated bytes immediately so failed reads (CRC/ratio/limit)
            // cannot escape the cumulative archive budget.
            self.used = self.used.saturating_add(produced);
            if buf.len() > prev_len {
                crc.update(buf.at(prev_len..));
            }
            match status {
                Status::StreamEnd => {
                    stream_done = true;
                    break;
                }
                Status::Ok => {
                    if consumed == 0 && produced == 0 {
                        return Err(corrupt(name, "truncated deflate stream"));
                    }
                }
                Status::BufError => {
                    if buf.len() < buf.capacity()
                        && (in_pos >= data.len() || (consumed == 0 && produced == 0))
                    {
                        return Err(corrupt(name, "truncated deflate stream"));
                    }
                }
            }
        }

        // Probe one byte past `safe_target` when the stream has not yet emitted
        // `Status::StreamEnd`, detecting lying sizes and limit violations
        // without allocating past `safe_target`.
        if !stream_done {
            let mut probe = [0u8; 1];
            loop {
                let prev_in = decomp.total_in();
                let prev_out = decomp.total_out();
                let status = decomp
                    .decompress(data.at(in_pos..), &mut probe, FlushDecompress::None)
                    .map_err(|error| corrupt(name, error.to_string()))?;
                let consumed = (decomp.total_in() - prev_in) as usize;
                let produced = decomp.total_out() - prev_out;
                in_pos += consumed;
                actual = actual.saturating_add(produced);
                self.used = self.used.saturating_add(produced);
                self.check_actual(name, actual, compressed)?;
                if produced > 0 {
                    break;
                }
                match status {
                    Status::StreamEnd => break,
                    Status::Ok if consumed > 0 => continue,
                    Status::Ok | Status::BufError => {
                        return Err(corrupt(name, "truncated deflate stream"));
                    }
                }
            }
        }
        let Some((size, expected_crc)) = expected else {
            return Ok(buf);
        };
        if actual != size {
            return Err(corrupt(
                name,
                "entry size does not match the declared uncompressed size",
            ));
        }
        if crc.sum() != expected_crc {
            return Err(corrupt(name, "CRC-32 does not match the central directory"));
        }
        Ok(buf)
    }
}

pub(super) struct LocalRecord<'a> {
    pub(super) header: &'a [u8],
    pub(super) data: &'a [u8],
    pub(super) after_data: &'a [u8],
}

/// The local header must agree with the central directory: the signature,
/// the compression method, the flag bits of [`FLAGS_MUST_MATCH`], the name,
/// and the CRC and sizes. With flag bit 3, the local CRC and sizes may be
/// zero, and the central directory values apply. The whole compressed range
/// must end before the next entry or the central directory.
pub(super) fn local_record<'a>(
    bytes: &'a [u8],
    entry: &Entry<'_>,
) -> Result<LocalRecord<'a>, &'static str> {
    const OUT_OF_BOUNDS: &str = "local file header is invalid or out of bounds";
    let start = usize::try_from(entry.header_start).map_err(|_| OUT_OF_BOUNDS)?;
    let end = usize::try_from(entry.end).map_err(|_| OUT_OF_BOUNDS)?;
    let record = bytes.get(start..end).ok_or(OUT_OF_BOUNDS)?;
    let mut fields = Fields { rest: record };
    let mut header = || -> Option<_> {
        if fields.u32()? != LOCAL_SIG {
            return None;
        }
        fields.take(2)?; // version needed
        let flags = fields.u16()?;
        let method = fields.u16()?;
        fields.take(4)?; // time, date
        let crc = fields.u32()?;
        let compressed = u64::from(fields.u32()?);
        let uncompressed = u64::from(fields.u32()?);
        let name_len = usize::from(fields.u16()?);
        let extra_len = usize::from(fields.u16()?);
        let name = fields.take(name_len)?;
        let extra = fields.take(extra_len)?;
        Some((flags, method, crc, compressed, uncompressed, name, extra))
    };
    let (flags, method, crc, compressed, uncompressed, name, extra) =
        header().ok_or(OUT_OF_BOUNDS)?;
    let header = record
        .get(..record.len() - fields.rest.len())
        .ok_or(OUT_OF_BOUNDS)?;
    if method != entry.method {
        return Err("local header compression method does not match the central directory");
    }
    if (flags ^ entry.flags) & FLAGS_MUST_MATCH != 0 {
        return Err("local header flags do not match the central directory");
    }
    if name != entry.raw {
        return Err("local header name does not match the central directory");
    }
    let (compressed, uncompressed) = if compressed == SENTINEL32 || uncompressed == SENTINEL32 {
        // A local ZIP64 extra field holds both sizes.
        let mut zip64 = Fields {
            rest: extra_field(extra, ZIP64_EXTRA_ID).ok_or(OUT_OF_BOUNDS)?,
        };
        let uncompressed = zip64.u64().ok_or(OUT_OF_BOUNDS)?;
        let compressed = zip64.u64().ok_or(OUT_OF_BOUNDS)?;
        (compressed, uncompressed)
    } else {
        (compressed, uncompressed)
    };
    let agrees =
        |local: u64, central: u64| local == central || (flags & FLAG_DESCRIPTOR != 0 && local == 0);
    if !agrees(u64::from(crc), u64::from(entry.crc))
        || !agrees(compressed, entry.compressed)
        || !agrees(uncompressed, entry.uncompressed)
    {
        return Err("local header CRC-32 or sizes do not match the central directory");
    }
    let len = usize::try_from(entry.compressed).map_err(|_| OUT_OF_BOUNDS)?;
    let data = fields
        .take(len)
        .ok_or("compressed data runs past the next entry or the central directory")?;
    Ok(LocalRecord {
        header,
        data,
        after_data: fields.rest,
    })
}

/// Decodes a DOS date and time into year, month, day, hour, minute, and
/// second. Returns `None` for a value that is not a valid calendar time.
fn dos_date_time(date: u16, time: u16) -> Option<[i64; 6]> {
    let year = (date >> 9) + 1980;
    let month = (date >> 5) & 0x0F;
    let day = date & 0x1F;
    let hour = time >> 11;
    let minute = (time >> 5) & 0x3F;
    let second = (time & 0x1F) * 2;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u16::from(leap),
        _ => return None,
    };
    let valid = (1..=max_day).contains(&day) && hour <= 23 && minute <= 59 && second <= 60;
    valid.then(|| [year, month, day, hour, minute, second.min(58)].map(i64::from))
}

/// Maximum initial pre-allocation and minimum geometric growth step when reading a ZIP entry.
const MAX_PREALLOC_BYTES: u64 = 4 * 1024 * 1024;

/// Computes the next geometric growth increment for a ZIP decompression buffer.
///
/// Grows by `buf.len().max(4 MiB)` (doubling once past 4 MiB) while never
/// exceeding `min(declared, read_cap)` so accurate declared sizes avoid
/// overshooting and huge bogus declared sizes stay within archive limits.
pub(super) fn next_zip_buffer_extra(
    cur_len: usize,
    needed: usize,
    declared: u64,
    read_cap: u64,
) -> Option<usize> {
    let cur = cur_len as u64;
    let remaining = declared.min(read_cap).saturating_sub(cur);
    let step = cur.max(MAX_PREALLOC_BYTES).min(remaining);
    let extra = usize::try_from(step).ok()?;
    (extra >= needed).then_some(extra)
}
