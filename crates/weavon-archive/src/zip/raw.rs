use super::directory::{Entry, extra_field_range};
use super::reader::{Layout, LocalRecord, local_record};
use super::{
    Archive, ArchiveError, CENTRAL_LEN, FLAG_DESCRIPTOR, Fields, SENTINEL32, STORED,
    ZIP64_EXTRA_ID, corrupt, le_u16, le_u32, put16, write_error,
};

const DESCRIPTOR_SIG: u32 = 0x0807_4b50;
const VERSION_NEEDED_AT: usize = 6;
const SIZES_AT: usize = 20;
const EXTRA_LEN_AT: usize = 30;
const LOCAL_HEADER_OFFSET_AT: usize = 42;
const ZIP64_VERSION: u16 = 45;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OffsetSlot {
    Fixed,
    Zip64At(usize),
}

/// One archive entry as the exact bytes that the archive stores for it.
///
/// [`Archive::raw_entry`] makes a raw entry, and
/// [`ArchiveWriter::copy_raw`](super::ArchiveWriter::copy_raw) writes it
/// without a change. The copy keeps the compressed data, the times, the
/// flags, and the extra fields of the entry.
#[derive(Debug, Clone, Copy)]
pub struct RawEntry<'a> {
    name: &'a [u8],
    local_header: &'a [u8],
    data: &'a [u8],
    data_descriptor: Option<&'a [u8]>,
    central_header: &'a [u8],
    local_header_offset: u64,
    flags: u16,
    method: u16,
    uncompressed: u64,
    offset_slot: OffsetSlot,
}

impl<'a> RawEntry<'a> {
    /// Returns the raw name bytes of the entry.
    pub fn name(&self) -> &'a [u8] {
        self.name
    }

    /// Returns the local file header, from its signature to the end of its
    /// extra field.
    pub fn local_header(&self) -> &'a [u8] {
        self.local_header
    }

    /// Returns the compressed data.
    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    /// Returns the data descriptor after the data, with its signature when
    /// it has one. Only an entry with general purpose flag bit 3 has a data
    /// descriptor.
    pub fn data_descriptor(&self) -> Option<&'a [u8]> {
        self.data_descriptor
    }

    /// Returns the central directory header, with its name, extra field, and
    /// comment.
    pub fn central_header(&self) -> &'a [u8] {
        self.central_header
    }

    /// Returns the position of the local header in the archive bytes.
    pub fn local_header_offset(&self) -> u64 {
        self.local_header_offset
    }

    /// Returns the general purpose bit flags.
    pub fn flags(&self) -> u16 {
        self.flags
    }

    /// Returns the compression method. `0` is stored, and `8` is deflated.
    pub fn method(&self) -> u16 {
        self.method
    }

    pub(super) fn input_size(&self) -> u64 {
        self.uncompressed.max(self.data.len() as u64)
    }

    pub(super) fn local_record(&self) -> [&'a [u8]; 3] {
        [
            self.local_header,
            self.data,
            self.data_descriptor.unwrap_or_default(),
        ]
    }

    pub(super) fn central_header_at(&self, offset: u64) -> Result<Vec<u8>, ArchiveError> {
        let fixed = u32::try_from(offset)
            .ok()
            .filter(|&offset| u64::from(offset) < SENTINEL32);
        let (at, value) = match (self.offset_slot, fixed) {
            (OffsetSlot::Fixed, Some(offset)) => {
                (LOCAL_HEADER_OFFSET_AT, offset.to_le_bytes().to_vec())
            }
            (OffsetSlot::Zip64At(at), _) => (at, offset.to_le_bytes().to_vec()),
            (OffsetSlot::Fixed, None) => {
                return self.with_zip64_offset(offset).ok_or_else(|| {
                    write_error(weavon_ast::join_text!(
                        "the central header of ZIP entry '",
                        String::from_utf8_lossy(self.name),
                        "' has no room for a ZIP64 offset"
                    ))
                });
            }
        };
        let mut header = self.central_header.to_vec();
        header
            .get_mut(at..at + value.len())
            .ok_or_else(|| write_error("the central header has no room for the offset"))?
            .copy_from_slice(&value);
        Ok(header)
    }

    /// The ZIP64 field order puts the offset after the size values and before
    /// the disk number (APPNOTE.TXT 4.5.3).
    fn with_zip64_offset(&self, offset: u64) -> Option<Vec<u8>> {
        let central = self.central_header;
        let mut fields = Fields::at(central, SIZES_AT)?;
        let sizes = [fields.u32()?, fields.u32()?];
        let name_len = usize::from(fields.u16()?);
        let extra_len = usize::from(fields.u16()?);
        let extra_start = CENTRAL_LEN.checked_add(name_len)?;
        let extra_end = extra_start.checked_add(extra_len)?;
        let extra = central.get(extra_start..extra_end)?;
        let (before, values, after) = match extra_field_range(extra, ZIP64_EXTRA_ID) {
            Some(range) => (
                extra.get(..range.start.checked_sub(4)?)?,
                extra.get(range.clone())?,
                extra.get(range.end..)?,
            ),
            None => (extra, &[][..], &[][..]),
        };
        let size_values = 8 * sizes
            .iter()
            .filter(|&&size| u64::from(size) == SENTINEL32)
            .count();
        let mut zip64 = values.get(..size_values)?.to_vec();
        zip64.extend_from_slice(&offset.to_le_bytes());
        zip64.extend_from_slice(values.get(size_values..)?);
        let zip64_len = u16::try_from(zip64.len()).ok()?;
        let new_extra_len = u16::try_from(before.len() + 4 + zip64.len() + after.len()).ok()?;

        let mut header = central.get(..extra_start)?.to_vec();
        let needed = le_u16(central, VERSION_NEEDED_AT)?.max(ZIP64_VERSION);
        header
            .get_mut(VERSION_NEEDED_AT..VERSION_NEEDED_AT + 2)?
            .copy_from_slice(&needed.to_le_bytes());
        header
            .get_mut(EXTRA_LEN_AT..EXTRA_LEN_AT + 2)?
            .copy_from_slice(&new_extra_len.to_le_bytes());
        header
            .get_mut(LOCAL_HEADER_OFFSET_AT..LOCAL_HEADER_OFFSET_AT + 4)?
            .copy_from_slice(&u32::MAX.to_le_bytes());
        header.extend_from_slice(before);
        put16(&mut header, ZIP64_EXTRA_ID);
        put16(&mut header, zip64_len);
        header.extend_from_slice(&zip64);
        header.extend_from_slice(after);
        header.extend_from_slice(central.get(extra_end..)?);
        Some(header)
    }
}

impl<'a> Archive<'a> {
    /// Returns the exact stored bytes of the entry at `index`.
    ///
    /// The local header must agree with the central directory, and the local
    /// record must end before the next entry or the central directory. With
    /// flag bit 3, a data descriptor with the CRC-32 and the sizes of the
    /// central directory must follow the data. Only an archive opened in
    /// native mode has raw entries.
    pub fn raw_entry(&self, index: usize) -> Result<RawEntry<'a>, ArchiveError> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| corrupt("", weavon_ast::join_text!("no entry at index ", index)))?;
        let name = entry.name.unwrap_or("");
        if self.layout != Layout::Directory {
            return Err(corrupt(
                name,
                "only an archive opened in native mode has raw entries",
            ));
        }
        if entry.method == STORED && entry.compressed != entry.uncompressed {
            return Err(corrupt(
                name,
                "the stored entry has a compressed size that is not its size",
            ));
        }
        let record = local_record(self.bytes, entry).map_err(|detail| corrupt(name, detail))?;
        let data_descriptor = if entry.flags & FLAG_DESCRIPTOR == 0 {
            None
        } else {
            let descriptor = data_descriptor(&record, entry).ok_or_else(|| {
                corrupt(
                    name,
                    "the data descriptor does not match the central directory",
                )
            })?;
            Some(descriptor)
        };
        let offset_slot = offset_slot(entry.central_header)
            .ok_or_else(|| corrupt(name, "the central header has no valid ZIP64 offset"))?;
        Ok(RawEntry {
            name: entry.raw,
            local_header: record.header,
            data: record.data,
            data_descriptor,
            central_header: entry.central_header,
            local_header_offset: entry.header_start,
            flags: entry.flags,
            method: entry.method,
            uncompressed: entry.uncompressed,
            offset_slot,
        })
    }

    /// Returns the raw entry of each entry, in archive order.
    pub fn raw_entries(&self) -> impl Iterator<Item = Result<RawEntry<'a>, ArchiveError>> + '_ {
        (0..self.len()).map(|index| self.raw_entry(index))
    }
}

/// The data descriptor can start with a signature (APPNOTE.TXT 4.3.9.3). Its
/// sizes are 64-bit numbers when the local header has a ZIP64 extra field, or
/// when a size does not fit in 32 bits (APPNOTE.TXT 4.3.9.2).
fn data_descriptor<'a>(record: &LocalRecord<'a>, entry: &Entry<'_>) -> Option<&'a [u8]> {
    let extra_len = usize::from(le_u16(record.header, 28)?);
    let extra = record
        .header
        .get(record.header.len().checked_sub(extra_len)?..)?;
    let zip64 = extra_field_range(extra, ZIP64_EXTRA_ID).is_some()
        || entry.compressed >= SENTINEL32
        || entry.uncompressed >= SENTINEL32;
    let matching_len = |start: usize| -> Option<usize> {
        let mut fields = Fields::at(record.after_data, start)?;
        let crc = fields.u32()?;
        let (compressed, uncompressed) = if zip64 {
            (fields.u64()?, fields.u64()?)
        } else {
            (u64::from(fields.u32()?), u64::from(fields.u32()?))
        };
        let matches = crc == entry.crc
            && compressed == entry.compressed
            && uncompressed == entry.uncompressed;
        matches.then(|| record.after_data.len() - fields.rest.len())
    };
    let signed = le_u32(record.after_data, 0) == Some(DESCRIPTOR_SIG);
    let len = signed
        .then(|| matching_len(4))
        .flatten()
        .or_else(|| matching_len(0))?;
    record.after_data.get(..len)
}

/// Finds where the central header `central` stores the local header offset.
/// The values of the ZIP64 extra field come in a fixed order, and a value is
/// there only when its fixed field holds the sentinel.
fn offset_slot(central: &[u8]) -> Option<OffsetSlot> {
    if u64::from(le_u32(central, LOCAL_HEADER_OFFSET_AT)?) != SENTINEL32 {
        return Some(OffsetSlot::Fixed);
    }
    let mut fields = Fields::at(central, 20)?;
    let sizes = [fields.u32()?, fields.u32()?];
    let name_len = usize::from(fields.u16()?);
    let extra_len = usize::from(fields.u16()?);
    let extra_start = CENTRAL_LEN.checked_add(name_len)?;
    let extra = central.get(extra_start..extra_start.checked_add(extra_len)?)?;
    let zip64 = extra_field_range(extra, ZIP64_EXTRA_ID)?;
    let before = sizes
        .iter()
        .filter(|&&size| u64::from(size) == SENTINEL32)
        .count();
    let at = extra_start + zip64.start + 8 * before;
    (at + 8 <= extra_start + zip64.end).then_some(OffsetSlot::Zip64At(at))
}

#[cfg(test)]
mod tests;
