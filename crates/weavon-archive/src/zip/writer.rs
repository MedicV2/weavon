//! The deterministic ZIP archive writer.

use std::collections::HashSet;
use std::io::{self, Write};
use weavon_ast::slicing::CopyExt as _;

use flate2::Compression;
use flate2::write::DeflateEncoder;
use weavon_core::shared::civil_date;

use super::raw::RawEntry;
use super::{
    ArchiveError, CENTRAL_SIG, DEFLATED, DOS_EPOCH, EOCD_SIG, FLAG_UTF8, HOST_UNIX, LOCAL_SIG,
    SENTINEL16, SENTINEL32, STORED, UNIX_FILE_MODE, ZIP64_EOCD_LEN, ZIP64_EOCD_SIG, ZIP64_EXTRA_ID,
    ZIP64_LOCATOR_SIG, crc32_bytes, put16, put32, put64, write_error,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Stored,
    Deflated,
    /// `Deflated` when compression reduces the size, otherwise `Stored`.
    Smallest,
}

/// The header fields of one written entry.
struct Record {
    method: u16,
    flags: u16,
    time: u16,
    date: u16,
    crc: u32,
    compressed: u64,
    uncompressed: u64,
    offset: u64,
    /// Both sizes go in a ZIP64 extra field.
    zip64_sizes: bool,
}

impl Record {
    fn zip64_offset(&self) -> bool {
        self.offset >= SENTINEL32
    }

    fn version_needed(&self) -> u16 {
        if self.zip64_sizes || self.zip64_offset() {
            45
        } else if self.method == DEFLATED {
            20
        } else {
            10
        }
    }

    fn size32(&self, size: u64) -> u32 {
        if self.zip64_sizes {
            u32::MAX
        } else {
            u32::try_from(size).unwrap_or(u32::MAX)
        }
    }

    /// Writes the fields that local and central headers share, from
    /// "version needed" to the uncompressed size.
    fn put_common(&self, out: &mut Vec<u8>) {
        put16(out, self.version_needed());
        put16(out, self.flags);
        put16(out, self.method);
        put16(out, self.time);
        put16(out, self.date);
        put32(out, self.crc);
        put32(out, self.size32(self.compressed));
        put32(out, self.size32(self.uncompressed));
    }

    fn local_header(&self, name: &[u8], name_len: u16, out: &mut Vec<u8>) {
        put32(out, LOCAL_SIG);
        self.put_common(out);
        put16(out, name_len);
        put16(out, if self.zip64_sizes { 20 } else { 0 });
        out.extend_from_slice(name);
        if self.zip64_sizes {
            put16(out, ZIP64_EXTRA_ID);
            put16(out, 16);
            put64(out, self.uncompressed);
            put64(out, self.compressed);
        }
    }

    fn central_header(&self, name: &[u8], name_len: u16, out: &mut Vec<u8>) {
        let zip64_len =
            if self.zip64_sizes { 16 } else { 0 } + if self.zip64_offset() { 8 } else { 0 };
        put32(out, CENTRAL_SIG);
        put16(out, HOST_UNIX | self.version_needed());
        self.put_common(out);
        put16(out, name_len);
        put16(out, if zip64_len == 0 { 0 } else { 4 + zip64_len });
        put16(out, 0); // comment length
        put16(out, 0); // disk number
        put16(out, 0); // internal attributes
        put32(out, UNIX_FILE_MODE << 16);
        put32(out, u32::try_from(self.offset).unwrap_or(u32::MAX));
        out.extend_from_slice(name);
        if zip64_len != 0 {
            put16(out, ZIP64_EXTRA_ID);
            put16(out, zip64_len);
            if self.zip64_sizes {
                put64(out, self.uncompressed);
                put64(out, self.compressed);
            }
            if self.zip64_offset() {
                put64(out, self.offset);
            }
        }
    }
}

/// The largest DEFLATE output for `len` input bytes (zlib `compressBound`).
fn deflate_bound(len: u64) -> u64 {
    len + (len >> 12) + (len >> 14) + (len >> 25) + 13
}

/// `Stoppable` checks `stop` on the output because a split of the input
/// changes the deflated bytes.
struct Stoppable<'a> {
    out: &'a mut Vec<u8>,
    stop: &'a mut dyn FnMut() -> bool,
}

impl Write for Stoppable<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if (self.stop)() {
            return Err(io::Error::other("the caller stopped the entry"));
        }
        self.out.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn deflate_into(
    out: &mut Vec<u8>,
    bytes: &[u8],
    stop: &mut dyn FnMut() -> bool,
) -> io::Result<()> {
    let mut encoder = DeflateEncoder::new(Stoppable { out, stop }, Compression::default());
    encoder.write_all(bytes)?;
    encoder.finish().map(drop)
}

/// Deterministic ZIP archive writer supporting uncompressed `Stored` first
/// entries (such as ODF/EPUB `mimetype`) and `Deflated` entries.
pub struct ArchiveWriter {
    out: Vec<u8>,
    central: Vec<u8>,
    count: u64,
    names: HashSet<Vec<u8>>,
    remaining_input: u64,
}

impl Default for ArchiveWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl ArchiveWriter {
    /// Creates an empty in-memory ZIP writer.
    pub fn new() -> Self {
        Self::with_input_limit(u64::MAX)
    }

    /// Creates a writer with a limit on the total uncompressed entry bytes.
    pub fn with_input_limit(max: u64) -> Self {
        Self {
            out: Vec::new(),
            central: Vec::new(),
            count: 0,
            names: HashSet::new(),
            remaining_input: max,
        }
    }

    /// Returns the number of bytes that the writer holds now, in the written
    /// entries and in the central directory.
    pub fn written_len(&self) -> usize {
        self.out.len() + self.central.len()
    }

    /// Writes an uncompressed (`Stored`) entry with the deterministic default
    /// DOS timestamp (`1980-01-01 00:00:00`) and no extra fields.
    pub fn write_stored(&mut self, name: &str, bytes: &[u8]) -> Result<(), ArchiveError> {
        self.write_stored_with_time(name, bytes, None)
    }

    /// Writes an uncompressed (`Stored`) entry with an optional Unix timestamp.
    pub fn write_stored_with_time(
        &mut self,
        name: &str,
        bytes: &[u8],
        unix_seconds: Option<i64>,
    ) -> Result<(), ArchiveError> {
        self.write_entry(name, bytes, Method::Stored, unix_seconds, &mut || false)
    }

    /// Writes a `Deflated` entry with the deterministic default DOS timestamp.
    pub fn write_deflated(&mut self, name: &str, bytes: &[u8]) -> Result<(), ArchiveError> {
        self.write_deflated_with_time(name, bytes, None)
    }

    /// Writes a `Deflated` entry with an optional Unix timestamp.
    pub fn write_deflated_with_time(
        &mut self,
        name: &str,
        bytes: &[u8],
        unix_seconds: Option<i64>,
    ) -> Result<(), ArchiveError> {
        self.write_entry(name, bytes, Method::Deflated, unix_seconds, &mut || false)
    }

    /// Writes a `Deflated` entry like [`ArchiveWriter::write_deflated_with_time`],
    /// and calls `check` before it adds each part of the deflated data. When
    /// `check` fails, the writer drops the entry and returns the error of
    /// `check`. The archive bytes are the same as those of
    /// [`ArchiveWriter::write_deflated_with_time`].
    pub fn write_deflated_checked<E>(
        &mut self,
        name: &str,
        bytes: &[u8],
        unix_seconds: Option<i64>,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<Result<(), ArchiveError>, E> {
        let mut failure = None;
        let written = self.write_entry(name, bytes, Method::Deflated, unix_seconds, &mut || {
            if failure.is_none() {
                failure = check().err();
            }
            failure.is_some()
        });
        failure.map_or(Ok(written), Err)
    }

    /// Writes a deflated entry when compression reduces the size.
    /// Otherwise, writes a stored entry.
    pub fn write_smallest_with_time(
        &mut self,
        name: &str,
        bytes: &[u8],
        unix_seconds: Option<i64>,
    ) -> Result<(), ArchiveError> {
        self.write_entry(name, bytes, Method::Smallest, unix_seconds, &mut || false)
    }

    /// Writes `entry` with its exact local header, compressed data, and data
    /// descriptor, and without compressing again. The central header keeps
    /// each byte except the offset of the local header. At offset
    /// `0xFFFFFFFF` or later, the central header gets a ZIP64 offset value.
    /// Returns an error when its extra field has no room for that value.
    pub fn copy_raw(&mut self, entry: &RawEntry<'_>) -> Result<(), ArchiveError> {
        let remaining = self.admit(entry.name(), entry.input_size())?;
        let central = entry.central_header_at(self.out.len() as u64)?;
        for part in entry.local_record() {
            self.out.extend_from_slice(part);
        }
        self.central.extend_from_slice(&central);
        self.count += 1;
        self.names.insert(entry.name().to_vec());
        self.remaining_input = remaining;
        Ok(())
    }

    fn admit(&self, name: &[u8], size: u64) -> Result<u64, ArchiveError> {
        let remaining = self
            .remaining_input
            .checked_sub(size)
            .ok_or_else(|| write_error("ZIP input exceeds the uncompressed byte limit"))?;
        if self.names.contains(name) {
            return Err(write_error(weavon_ast::join_text!(
                "duplicate ZIP entry name '",
                String::from_utf8_lossy(name),
                "'"
            )));
        }
        Ok(remaining)
    }

    fn write_entry(
        &mut self,
        name: &str,
        bytes: &[u8],
        method: Method,
        unix_seconds: Option<i64>,
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<(), ArchiveError> {
        let remaining = self.admit(name.as_bytes(), bytes.len() as u64)?;
        let name_len = u16::try_from(name.len())
            .map_err(|_| write_error("ZIP entry name is longer than 65535 bytes"))?;
        let (time, date) = unix_seconds.map_or(DOS_EPOCH, unix_seconds_to_dos_datetime);
        let uncompressed = bytes.len() as u64;
        let start = self.out.len();
        let mut record = Record {
            method: STORED,
            flags: if name.is_ascii() { 0 } else { FLAG_UTF8 },
            time,
            date,
            crc: crc32_bytes(bytes),
            compressed: uncompressed,
            uncompressed,
            offset: start as u64,
            zip64_sizes: uncompressed >= SENTINEL32,
        };

        if method != Method::Stored {
            // The header goes first with a placeholder size, so the encoder
            // writes straight into the archive buffer.
            record.method = DEFLATED;
            record.zip64_sizes = deflate_bound(uncompressed) >= SENTINEL32;
            record.local_header(name.as_bytes(), name_len, &mut self.out);
            let data_start = self.out.len();
            if let Err(error) = deflate_into(&mut self.out, bytes, stop) {
                self.out.truncate(start);
                return Err(write_error(error.to_string()));
            }
            record.compressed = (self.out.len() - data_start) as u64;
            if method == Method::Smallest && record.compressed >= uncompressed {
                self.out.truncate(start);
                record.method = STORED;
                record.compressed = uncompressed;
                record.zip64_sizes = uncompressed >= SENTINEL32;
            } else {
                let mut header = Vec::with_capacity(data_start - start);
                record.local_header(name.as_bytes(), name_len, &mut header);
                if let Some(slot) = self.out.get_mut(start..data_start) {
                    slot.copy_all(&header);
                }
            }
        }
        if record.method == STORED {
            record.local_header(name.as_bytes(), name_len, &mut self.out);
            self.out.extend_from_slice(bytes);
        }

        record.central_header(name.as_bytes(), name_len, &mut self.central);
        self.count += 1;
        self.names.insert(name.as_bytes().to_vec());
        self.remaining_input = remaining;
        Ok(())
    }

    /// Finishes the ZIP archive and returns the complete byte buffer.
    pub fn finish(mut self) -> Result<Vec<u8>, ArchiveError> {
        let offset = self.out.len() as u64;
        let size = self.central.len() as u64;
        self.out.append(&mut self.central);
        let count16 = u16::try_from(self.count)
            .ok()
            .filter(|&count| count != SENTINEL16);
        let size32 = u32::try_from(size).ok().filter(|&size| size != u32::MAX);
        let offset32 = u32::try_from(offset)
            .ok()
            .filter(|&offset| offset != u32::MAX);
        let out = &mut self.out;
        if count16.is_none() || size32.is_none() || offset32.is_none() {
            let record = out.len() as u64;
            put32(out, ZIP64_EOCD_SIG);
            put64(out, (ZIP64_EOCD_LEN - 12) as u64);
            put16(out, HOST_UNIX | 45);
            put16(out, 45);
            put32(out, 0); // this disk
            put32(out, 0); // disk with the central directory
            put64(out, self.count);
            put64(out, self.count);
            put64(out, size);
            put64(out, offset);
            put32(out, ZIP64_LOCATOR_SIG);
            put32(out, 0); // disk with the ZIP64 record
            put64(out, record);
            put32(out, 1); // total disks
        }
        put32(out, EOCD_SIG);
        put16(out, 0); // this disk
        put16(out, 0); // disk with the central directory
        put16(out, count16.unwrap_or(SENTINEL16));
        put16(out, count16.unwrap_or(SENTINEL16));
        put32(out, size32.unwrap_or(u32::MAX));
        put32(out, offset32.unwrap_or(u32::MAX));
        put16(out, 0); // comment length
        Ok(self.out)
    }
}

/// Converts a UTC Unix timestamp to a DOS `(time, date)` pair, clamping years
/// to the valid DOS range `1980..=2107`. DOS times have 2-second resolution.
fn unix_seconds_to_dos_datetime(unix_seconds: i64) -> (u16, u16) {
    // 1980-01-01 00:00:00 UTC is 315532800.
    const MIN_DOS_UNIX: i64 = 315_532_800;
    // 2107-12-31 23:59:58 UTC.
    const MAX_DOS_UNIX: i64 = 4_354_819_198;
    let secs = unix_seconds.clamp(MIN_DOS_UNIX, MAX_DOS_UNIX);
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = (secs_of_day / 3600) as u16;
    let minute = ((secs_of_day % 3600) / 60) as u16;
    let second = (secs_of_day % 60) as u16;
    let (year, month, day) = civil_date(days);
    let time = (hour << 11) | (minute << 5) | (second / 2);
    let date = (((year - 1980) as u16) << 9) | (u16::from(month) << 5) | u16::from(day);
    (time, date)
}

#[cfg(test)]
mod tests;
