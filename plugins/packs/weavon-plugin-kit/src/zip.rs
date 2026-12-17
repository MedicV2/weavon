//! A ZIP archive (PKWARE APPNOTE) that reads each entry at its offset.

use flate2::{Crc, Decompress, FlushDecompress, Status};
use weavon_plugin_sdk::{Failure, Input, MAX_READ};

use crate::charset::cp437;
use crate::{read, read_failure};

/// The signature of a local file header, the first bytes of a ZIP archive.
pub const LOCAL: &[u8; 4] = b"PK\x03\x04";

/// The compression ratio cap applies only to an entry with a decompressed
/// size, in bytes, larger than this value.
pub const RATIO_MIN_BYTES: u64 = 1 << 20;

/// The caps of an [`Archive`]. An archive or an entry that passes a cap
/// ends with [`Failure::Limit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The largest number of entries.
    pub entries: usize,
    /// The largest central directory, in bytes.
    pub directory_bytes: u64,
    /// The largest entry, in bytes, before and after decompression.
    pub entry_bytes: u64,
    /// The largest sum, in bytes, of the decompressed entries that the
    /// plugin reads.
    pub inflated_bytes: u64,
    /// The largest compression ratio of an entry. See [`RATIO_MIN_BYTES`].
    pub ratio: u64,
}

const CENTRAL: [u8; 4] = *b"PK\x01\x02";
const END: [u8; 4] = *b"PK\x05\x06";
const ZIP64_END: [u8; 4] = *b"PK\x06\x06";
const ZIP64_LOCATOR: [u8; 4] = *b"PK\x06\x07";
const LOCAL_LEN: u64 = 30;
const END_LEN: usize = 22;
const ZIP64_END_LEN: u64 = 56;
const ZIP64_END_HEAD: u64 = 12;
const ZIP64_LOCATOR_LEN: u64 = 20;
const MAX_COMMENT: usize = 0xFFFF;
const ZIP64_EXTRA: u16 = 1;
const UNICODE_PATH_EXTRA: u16 = 0x7075;
const WIDE: u64 = 0xFFFF_FFFF;
const ENCRYPTED: u16 = 1;
const UTF8_NAME: u16 = 1 << 11;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;

struct Record<'b> {
    bytes: &'b [u8],
}

impl<'b> Record<'b> {
    fn take(&mut self, len: usize) -> Result<&'b [u8], Failure> {
        if len > self.bytes.len() {
            return Err(Failure::Malformed);
        }
        let (taken, rest) = self.bytes.split_at(len);
        self.bytes = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Failure> {
        self.take(N)?.try_into().map_err(|_| Failure::Malformed)
    }

    fn u16(&mut self) -> Result<u16, Failure> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32, Failure> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, Failure> {
        self.array().map(u64::from_le_bytes)
    }

    fn signature(&mut self, signature: [u8; 4]) -> Result<(), Failure> {
        if self.array()? == signature {
            Ok(())
        } else {
            Err(Failure::Malformed)
        }
    }
}

struct Directory {
    offset: u64,
    size: u64,
    count: u64,
    end_records: u64,
}

fn directory(input: &Input, limits: &Limits) -> Result<Directory, Failure> {
    let len = input.len();
    let tail_len = len.min((END_LEN + MAX_COMMENT) as u64);
    let tail_start = len - tail_len;
    let tail = read(input, tail_start, tail_len, tail_len)?;
    let last = tail.len().checked_sub(END_LEN).ok_or(Failure::Malformed)?;
    let comment_len = |record: &[u8]| {
        let len = record.get(20..22)?.try_into().ok()?;
        Some(usize::from(u16::from_le_bytes(len)))
    };
    let at = (0..=last)
        .rev()
        .find(|&at| {
            let record = tail.get(at..).unwrap_or_default();
            record.starts_with(&END) && comment_len(record) == Some(record.len() - END_LEN)
        })
        .ok_or(Failure::Malformed)?;
    let end_offset = tail_start + at as u64;
    let mut end = Record {
        bytes: tail.get(at + END.len()..).unwrap_or_default(),
    };
    let (disk, directory_disk) = (end.u16()?, end.u16()?);
    let (on_disk, count) = (end.u16()?, end.u16()?);
    let (size, offset) = (end.u32()?, end.u32()?);
    let directory = if count == u16::MAX || u64::from(size) == WIDE || u64::from(offset) == WIDE {
        zip64_directory(input, end_offset)?
    } else if disk != 0 || directory_disk != 0 || on_disk != count {
        return Err(Failure::Malformed);
    } else {
        Directory {
            offset: offset.into(),
            size: size.into(),
            count: count.into(),
            end_records: end_offset,
        }
    };
    if directory.count > limits.entries as u64 || directory.size > limits.directory_bytes {
        return Err(Failure::Limit);
    }
    if directory
        .offset
        .checked_add(directory.size)
        .is_none_or(|end| end > directory.end_records)
    {
        return Err(Failure::Malformed);
    }
    Ok(directory)
}

fn zip64_directory(input: &Input, end_offset: u64) -> Result<Directory, Failure> {
    let locator_offset = end_offset
        .checked_sub(ZIP64_LOCATOR_LEN)
        .ok_or(Failure::Malformed)?;
    let locator = read(input, locator_offset, ZIP64_LOCATOR_LEN, ZIP64_LOCATOR_LEN)?;
    let mut locator = Record { bytes: &locator };
    locator.signature(ZIP64_LOCATOR)?;
    let (disk, record, disks) = (locator.u32()?, locator.u64()?, locator.u32()?);
    if disk != 0 || disks > 1 || record.saturating_add(ZIP64_END_LEN) > locator_offset {
        return Err(Failure::Malformed);
    }
    let bytes = read(input, record, ZIP64_END_LEN, ZIP64_END_LEN)?;
    let mut end = Record { bytes: &bytes };
    end.signature(ZIP64_END)?;
    let record_len = end.u64()?;
    if record_len < ZIP64_END_LEN - ZIP64_END_HEAD
        || record
            .checked_add(ZIP64_END_HEAD)
            .and_then(|start| start.checked_add(record_len))
            .is_none_or(|record_end| record_end > locator_offset)
    {
        return Err(Failure::Malformed);
    }
    end.take(4)?;
    let (disk, directory_disk) = (end.u32()?, end.u32()?);
    let (on_disk, count) = (end.u64()?, end.u64()?);
    let (size, offset) = (end.u64()?, end.u64()?);
    if disk != 0 || directory_disk != 0 || on_disk != count {
        return Err(Failure::Malformed);
    }
    Ok(Directory {
        offset,
        size,
        count,
        end_records: record,
    })
}

#[derive(Clone, Copy)]
struct Location {
    flags: u16,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    offset: u64,
}

impl Location {
    /// Takes the values that the central header holds as `0xFFFFFFFF` from
    /// the ZIP64 extra field, in the order of APPNOTE 4.5.3.
    fn widen(mut self, extra: &[u8]) -> Result<Self, Failure> {
        if ![self.size, self.compressed, self.offset].contains(&WIDE) {
            return Ok(self);
        }
        let mut fields = Record { bytes: extra };
        while !fields.bytes.is_empty() {
            let (id, len) = (fields.u16()?, fields.u16()?);
            let data = fields.take(len.into())?;
            if id != ZIP64_EXTRA {
                continue;
            }
            let mut values = Record { bytes: data };
            for value in [&mut self.size, &mut self.compressed, &mut self.offset] {
                if *value == WIDE {
                    *value = values.u64()?;
                }
            }
            return Ok(self);
        }
        Err(Failure::Malformed)
    }
}

/// An entry of the central directory.
pub struct Entry {
    /// The name of the entry.
    pub name: String,
    raw_name: Vec<u8>,
    location: Location,
}

impl Entry {
    /// Tells whether the entry is encrypted.
    pub fn is_encrypted(&self) -> bool {
        self.location.flags & ENCRYPTED != 0
    }
}

/// Decodes the name of an entry. An Info-ZIP Unicode Path field counts only
/// when its CRC-32 is that of `raw` and its name is UTF-8 (APPNOTE 4.6.9).
/// Without one, bit 11 of the flags selects UTF-8 or code page 437 (APPNOTE
/// appendix D).
fn entry_name(raw: &[u8], flags: u16, extra: &[u8]) -> String {
    if let Some(name) = unicode_path(raw, extra) {
        name
    } else if flags & UTF8_NAME != 0 {
        String::from_utf8_lossy(raw).into_owned()
    } else {
        cp437(raw)
    }
}

fn unicode_path(raw: &[u8], extra: &[u8]) -> Option<String> {
    let mut fields = Record { bytes: extra };
    while !fields.bytes.is_empty() {
        let (id, len) = (fields.u16().ok()?, fields.u16().ok()?);
        let data = fields.take(len.into()).ok()?;
        let mut field = Record { bytes: data };
        if id != UNICODE_PATH_EXTRA || field.array::<1>().ok()? != [1] {
            continue;
        }
        let mut crc = Crc::new();
        crc.update(raw);
        if field.u32().ok()? == crc.sum() {
            return std::str::from_utf8(field.bytes).ok().map(str::to_owned);
        }
    }
    None
}

fn entries(directory: &[u8], count: u64) -> Result<Vec<Entry>, Failure> {
    let mut record = Record { bytes: directory };
    let mut names = Vec::new();
    let mut entries = Vec::new();
    for _ in 0..count {
        record.signature(CENTRAL)?;
        record.take(4)?;
        let (flags, method) = (record.u16()?, record.u16()?);
        record.take(4)?;
        let crc = record.u32()?;
        let (compressed, size) = (record.u32()?, record.u32()?);
        let (name_len, extra_len, comment_len) = (record.u16()?, record.u16()?, record.u16()?);
        record.take(8)?;
        let offset = record.u32()?;
        let name = record.take(name_len.into())?;
        let extra = record.take(extra_len.into())?;
        record.take(comment_len.into())?;
        let location = Location {
            flags,
            method,
            crc,
            compressed: compressed.into(),
            size: size.into(),
            offset: offset.into(),
        }
        .widen(extra)?;
        names.push(name);
        entries.push(Entry {
            name: entry_name(name, flags, extra),
            raw_name: name.to_vec(),
            location,
        });
    }
    names.sort_unstable();
    if names.windows(2).any(|pair| pair.first() == pair.get(1)) {
        return Err(Failure::Malformed);
    }
    Ok(entries)
}

/// A ZIP archive that reads its central directory once and each entry at
/// its offset, so its memory does not depend on the size of the archive.
pub struct Archive<'i> {
    input: &'i Input,
    limits: Limits,
    entries: Vec<Entry>,
    data_end: u64,
    inflated: u64,
}

impl<'i> Archive<'i> {
    /// Reads the central directory of `input`.
    ///
    /// # Errors
    ///
    /// [`Failure::UnknownFormat`] when the input does not start with
    /// [`LOCAL`], [`Failure::Limit`] when the directory passes a cap of
    /// `limits`, and [`Failure::Malformed`] for a directory that breaks the
    /// format.
    pub fn open(input: &'i Input, limits: Limits) -> Result<Self, Failure> {
        let mut magic = [0; 4];
        match input.read_exact_at(0, &mut magic) {
            Ok(()) if magic == *LOCAL => {}
            Ok(()) => return Err(Failure::UnknownFormat),
            Err(error) => return Err(read_failure(error)),
        }
        let directory = directory(input, &limits)?;
        let bytes = read(
            input,
            directory.offset,
            directory.size,
            limits.directory_bytes,
        )?;
        Ok(Archive {
            input,
            limits,
            entries: entries(&bytes, directory.count)?,
            data_end: directory.offset,
            inflated: 0,
        })
    }

    /// The entries, in the order of the central directory.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The index of the entry `name`, with no regard to ASCII case.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.name.eq_ignore_ascii_case(name))
    }

    /// Reads and checks the entry at `index`, at most `cap` bytes.
    ///
    /// # Errors
    ///
    /// [`Failure::Encrypted`] for an encrypted entry, [`Failure::Limit`]
    /// when the entry passes `cap` or a cap of the archive, and
    /// [`Failure::Malformed`] for an entry that breaks the format.
    pub fn read(&mut self, index: usize, cap: u64) -> Result<Vec<u8>, Failure> {
        let entry = self.entries.get(index).ok_or(Failure::Malformed)?;
        let location = entry.location;
        if entry.is_encrypted() {
            return Err(Failure::Encrypted);
        }
        if !matches!(location.method, STORED | DEFLATED) {
            return Err(Failure::Malformed);
        }
        let cap = cap
            .min(self.limits.entry_bytes)
            .min(self.limits.inflated_bytes.saturating_sub(self.inflated));
        let ratio = location.size.div_ceil(location.compressed.max(1));
        if location.size > cap
            || location.compressed > self.limits.entry_bytes
            || (location.size > RATIO_MIN_BYTES && ratio > self.limits.ratio)
        {
            return Err(Failure::Limit);
        }
        let start = self.data_start(entry)?;
        let end = start
            .checked_add(location.compressed)
            .filter(|end| *end <= self.data_end)
            .ok_or(Failure::Malformed)?;
        let data = if location.method == STORED {
            if location.compressed != location.size {
                return Err(Failure::Malformed);
            }
            read(self.input, start, location.size, cap)?
        } else {
            inflate(self.input, start, end, location.size)?
        };
        let mut crc = Crc::new();
        crc.update(&data);
        if crc.sum() != location.crc {
            return Err(Failure::Malformed);
        }
        self.inflated += location.size;
        Ok(data)
    }

    fn data_start(&self, entry: &Entry) -> Result<u64, Failure> {
        let name = entry.raw_name.as_slice();
        let header_len = LOCAL_LEN + name.len() as u64;
        let header = read(self.input, entry.location.offset, header_len, header_len)?;
        let mut local = Record { bytes: &header };
        local.signature(*LOCAL)?;
        local.take(22)?;
        let (name_len, extra_len) = (local.u16()?, local.u16()?);
        if local.take(name_len.into())? != name {
            return Err(Failure::Malformed);
        }
        entry
            .location
            .offset
            .checked_add(header_len + u64::from(extra_len))
            .ok_or(Failure::Malformed)
    }
}

fn inflate(input: &Input, mut offset: u64, end: u64, size: u64) -> Result<Vec<u8>, Failure> {
    let room = usize::try_from(size).map_err(|_| Failure::Limit)?;
    let compressed = end - offset;
    let mut out = Vec::with_capacity(room);
    let mut inflater = Decompress::new(false);
    let mut chunk = vec![0; compressed.min(MAX_READ as u64) as usize];
    let (mut start, mut filled) = (0, 0);
    loop {
        if start == filled && offset < end {
            filled = (end - offset).min(chunk.len() as u64) as usize;
            let buf = chunk.get_mut(..filled).ok_or(Failure::Malformed)?;
            input.read_exact_at(offset, buf).map_err(read_failure)?;
            offset += filled as u64;
            start = 0;
        }
        let pending = chunk.get(start..filled).ok_or(Failure::Malformed)?;
        let (before_in, before_out) = (inflater.total_in(), inflater.total_out());
        let status = inflater
            .decompress_vec(pending, &mut out, FlushDecompress::None)
            .map_err(|_| Failure::Malformed)?;
        start += (inflater.total_in() - before_in) as usize;
        if status == Status::StreamEnd {
            return if out.len() as u64 == size && inflater.total_in() == compressed {
                Ok(out)
            } else {
                Err(Failure::Malformed)
            };
        }
        if inflater.total_in() == before_in && inflater.total_out() == before_out {
            return Err(Failure::Malformed);
        }
    }
}
