//! Recognition of OLE compound files ([MS-CFB]).
//!
//! An OLE compound file holds a legacy binary Office document (`.doc`,
//! `.xls`, `.ppt`) or a password-protected OOXML document. A protected
//! document keeps its encrypted package in the stream `EncryptedPackage`
//! ([MS-OFFCRYPTO] 2.3.4.4) and its key data in the stream `EncryptionInfo`.

use crate::Error;
use crate::shared::IntoText;
use weavon_ast::slicing::SliceExt as _;

const SIGNATURE: &[u8; 8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";
const MAJOR_VERSION_AT: usize = 0x1A;
const BYTE_ORDER_AT: usize = 0x1C;
const LITTLE_ENDIAN: u16 = 0xFFFE;
const SECTOR_SHIFT_AT: usize = 0x1E;
const FAT_SECTORS_AT: usize = 0x2C;
const FIRST_DIRECTORY_SECTOR_AT: usize = 0x30;
const FIRST_DIFAT_SECTOR_AT: usize = 0x44;
const HEADER_DIFAT_AT: usize = 0x4C;
/// The number of FAT sector numbers in the header ([MS-CFB] 2.2).
const HEADER_DIFAT_SLOTS: usize = 109;
/// The largest regular sector number ([MS-CFB] 2.1). A larger number ends
/// a chain.
const MAX_REGULAR_SECTOR: u32 = 0xFFFF_FFFA;
const DIRECTORY_ENTRY_LEN: usize = 128;
const NAME_LEN_AT: usize = 64;
const OBJECT_TYPE_AT: usize = 66;
const LEFT_SIBLING_AT: usize = 0x44;
const RIGHT_SIBLING_AT: usize = 0x48;
const CHILD_AT: usize = 0x4C;
const STREAM_OBJECT: u8 = 2;

/// The kind of an OLE compound file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompoundFile {
    /// A password-protected Office document. The file has the streams
    /// `EncryptionInfo` and `EncryptedPackage`.
    Encrypted,
    /// A different compound file, for example a Word 97-2003 document.
    Binary,
}

/// Returns the kind of compound file when `bytes` start with the compound
/// file signature. The file is [`CompoundFile::Encrypted`] when its root
/// storage has the streams `EncryptionInfo` and `EncryptedPackage`.
pub fn sniff(bytes: &[u8]) -> Option<CompoundFile> {
    if !bytes.starts_with(SIGNATURE) {
        return None;
    }
    let mut seen = [false; 2];
    root_streams(bytes, |name| {
        for (flag, wanted) in seen.iter_mut().zip(["EncryptionInfo", "EncryptedPackage"]) {
            *flag |= same_name(name, wanted);
        }
    });
    Some(if seen == [true, true] {
        CompoundFile::Encrypted
    } else {
        CompoundFile::Binary
    })
}

/// The sectors after the header of a compound file ([MS-CFB] 2.2). Sector
/// `n` starts at byte `(n + 1) << shift`.
struct Sectors<'a> {
    bytes: &'a [u8],
    shift: u32,
    count: u32,
}

impl<'a> Sectors<'a> {
    fn new(bytes: &'a [u8], shift: u32) -> Self {
        let whole = (bytes.len() >> shift).saturating_sub(1);
        Sectors {
            bytes,
            shift,
            count: u32::try_from(whole).unwrap_or(u32::MAX),
        }
    }

    fn get(&self, index: u32) -> Option<&'a [u8]> {
        if index >= self.count {
            return None;
        }
        let start = (index as usize + 1) << self.shift;
        self.bytes.get(start..start + (1 << self.shift))
    }

    fn numbers_per_sector(&self) -> usize {
        (1 << self.shift) / 4
    }

    fn number(&self, sector: u32, slot: usize) -> Option<u32> {
        let bytes = self.get(sector)?.get(slot * 4..)?;
        Some(u32::from_le_bytes(*bytes.first_chunk()?))
    }

    /// Returns the sector after `index` in its chain, from the FAT.
    fn next(&self, fat: &[u32], index: u32) -> Option<u32> {
        let per_sector = self.numbers_per_sector();
        self.number(
            *fat.get(index as usize / per_sector)?,
            index as usize % per_sector,
        )
    }
}

/// Calls `visit` with the UTF-16LE name of each stream in the root storage
/// ([MS-CFB] 2.6). The directory chain stops at a header field, a sector
/// number or a chain step that the file does not hold, and after one step
/// for each sector of the file. The children of the root entry are a tree
/// of left and right siblings, and a stream inside a child storage is not
/// a stream of the root.
fn root_streams(bytes: &[u8], mut visit: impl FnMut(&[u8])) -> Option<()> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?));
    let shift = match (
        u16_at(MAJOR_VERSION_AT)?,
        u16_at(BYTE_ORDER_AT)?,
        u16_at(SECTOR_SHIFT_AT)?,
    ) {
        (3, LITTLE_ENDIAN, 9) => 9,
        (4, LITTLE_ENDIAN, 12) => 12,
        _ => return None,
    };
    let sectors = Sectors::new(bytes, shift);
    let header_slots = |slot: usize| u32_at(HEADER_DIFAT_AT + slot * 4);
    let fat = fat_sectors(
        &sectors,
        u32_at(FAT_SECTORS_AT)?,
        u32_at(FIRST_DIFAT_SECTOR_AT)?,
        header_slots,
    )?;
    let mut entries: Vec<&[u8; DIRECTORY_ENTRY_LEN]> = Vec::new();
    let mut sector = u32_at(FIRST_DIRECTORY_SECTOR_AT)?;
    for _ in 0..sectors.count {
        let Some(data) = sectors.get(sector).filter(|_| sector <= MAX_REGULAR_SECTOR) else {
            break;
        };
        entries.extend(data.as_chunks::<DIRECTORY_ENTRY_LEN>().0);
        let Some(next) = sectors.next(&fat, sector) else {
            break;
        };
        sector = next;
    }
    let id = |entry: &[u8; DIRECTORY_ENTRY_LEN], at: usize| {
        usize::try_from(u32::from_le_bytes(*entry.at(at..).first_chunk()?)).ok()
    };
    let mut seen = vec![false; entries.len()];
    let mut stack = vec![id(entries.first()?, CHILD_AT)?];
    while let Some(index) = stack.pop() {
        let Some(entry) = entries.get(index) else {
            continue;
        };
        if std::mem::replace(seen.at_mut(index), true) {
            continue;
        }
        stack.extend(id(entry, LEFT_SIBLING_AT));
        stack.extend(id(entry, RIGHT_SIBLING_AT));
        let name_len = usize::from(u16::from_le_bytes([
            entry[NAME_LEN_AT],
            entry[NAME_LEN_AT + 1],
        ]));
        if entry[OBJECT_TYPE_AT] == STREAM_OBJECT
            && (2..=NAME_LEN_AT).contains(&name_len)
            && name_len % 2 == 0
        {
            visit(entry.at(..name_len - 2));
        }
    }
    Some(())
}

/// Returns the FAT sector numbers: the header slots, then the DIFAT chain
/// ([MS-CFB] 2.5). A file holds at most one FAT sector for each sector.
fn fat_sectors(
    sectors: &Sectors<'_>,
    count: u32,
    first_difat: u32,
    header_slot: impl Fn(usize) -> Option<u32>,
) -> Option<Vec<u32>> {
    let count = count.min(sectors.count) as usize;
    let mut fat = (0..count.min(HEADER_DIFAT_SLOTS))
        .map(header_slot)
        .collect::<Option<Vec<u32>>>()?;
    let numbers_per_difat_sector = sectors.numbers_per_sector() - 1;
    let mut difat = first_difat;
    for _ in 0..sectors.count {
        if fat.len() == count || difat > MAX_REGULAR_SECTOR {
            break;
        }
        for slot in 0..numbers_per_difat_sector.min(count - fat.len()) {
            fat.push(sectors.number(difat, slot)?);
        }
        difat = sectors.number(difat, numbers_per_difat_sector)?;
    }
    Some(fat)
}

/// Compares a UTF-16LE entry name with `wanted` without case, as [MS-CFB]
/// 2.6.4 compares names.
fn same_name(name: &[u8], wanted: &str) -> bool {
    let units = name
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair));
    char::decode_utf16(units)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .flat_map(char::to_uppercase)
        .eq(wanted.chars().flat_map(char::to_uppercase))
}

/// Returns the native-mode refusal of the compound file `name` when no
/// reader takes it. An empty `name` is standard input.
pub fn refusal(file: CompoundFile, name: &str) -> Error {
    let subject = if name.is_empty() {
        "The input".to_owned()
    } else {
        weavon_ast::join_text!("The file '", name, "'")
    };
    let (program, format) = office_program(name);
    let message = match file {
        CompoundFile::Encrypted => weavon_ast::join_text!(
            subject,
            " is encrypted with a password. It is an encrypted OLE compound file, so Weavon cannot read it. Open it in ",
            program,
            " and save it with no password."
        ),
        CompoundFile::Binary => format!(
            "{subject} is a legacy binary Office file (an OLE compound file), which Weavon does not read. Open it in {program} and save it in the {format} format."
        ),
    };
    Error::Parse(message.into_text())
}

/// Returns the program that opens the file `name` and the format to save
/// it in, from the file extension.
fn office_program(name: &str) -> (&'static str, &'static str) {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let extension = file
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    match extension.as_deref() {
        Some("doc" | "dot") => ("Microsoft Word", "DOCX"),
        Some("xls" | "xlt") => ("Microsoft Excel", "XLSX"),
        Some("ppt" | "pps" | "pot") => ("Microsoft PowerPoint", "PPTX"),
        _ => ("Microsoft Office", "DOCX, PPTX or XLSX"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREE: u32 = 0xFFFF_FFFF;
    const END_OF_CHAIN: u32 = 0xFFFF_FFFE;
    const FAT_SECTOR: u32 = 0xFFFF_FFFD;
    const DIFAT_SECTOR: u32 = 0xFFFF_FFFC;
    const ROOT: u8 = 5;
    const STORAGE: u8 = 1;
    const STREAM: u8 = 2;
    const NO_ENTRY: u32 = 0xFFFF_FFFF;

    /// A compound file in memory, laid out as MS-CFB 2.2 says.
    struct Cfb {
        shift: u32,
        bytes: Vec<u8>,
        fat: Vec<u32>,
    }

    impl Cfb {
        /// Makes a file with `sectors` sectors after the header. Sector 0 is
        /// the one FAT sector.
        fn new(shift: u32, sectors: usize) -> Self {
            let sector_len = 1usize << shift;
            let mut file = Cfb {
                shift,
                bytes: vec![0; sector_len * (sectors + 1)],
                fat: vec![0],
            };
            file.bytes[..8].copy_from_slice(SIGNATURE);
            let major: u16 = if shift == 12 { 4 } else { 3 };
            file.put_u16(0x18, 0x3E);
            file.put_u16(0x1A, major);
            file.put_u16(0x1C, 0xFFFE);
            file.put_u16(0x1E, shift as u16);
            file.put_u16(0x20, 6);
            file.put_u32(0x2C, 1);
            file.put_u32(0x30, END_OF_CHAIN);
            file.put_u32(0x38, 0x1000);
            file.put_u32(0x3C, END_OF_CHAIN);
            file.put_u32(0x44, END_OF_CHAIN);
            for slot in 0..109 {
                file.put_u32(0x4C + slot * 4, FREE);
            }
            file.put_u32(0x4C, 0);
            for index in 0..u32::try_from(sector_len / 4).unwrap() {
                file.set_next(index, FREE);
            }
            file.set_next(0, FAT_SECTOR);
            file
        }

        fn sector_len(&self) -> usize {
            1 << self.shift
        }

        fn put_u16(&mut self, at: usize, value: u16) {
            self.bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }

        fn put_u32(&mut self, at: usize, value: u32) {
            self.bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }

        fn sector_at(&self, index: u32) -> usize {
            (index as usize + 1) * self.sector_len()
        }

        /// Sets the FAT entry of sector `index`.
        fn set_next(&mut self, index: u32, next: u32) {
            let per_sector = self.sector_len() / 4;
            let fat_sector = self.fat[index as usize / per_sector];
            let at = self.sector_at(fat_sector) + (index as usize % per_sector) * 4;
            self.put_u32(at, next);
        }

        /// Writes `entries` into the directory chain `chain`, in order. The
        /// root entry is first, and its children are a chain of right
        /// siblings from entry 1.
        fn directory(&mut self, chain: &[u32], entries: &[(&str, u8)]) {
            self.put_u32(0x30, chain[0]);
            for pair in chain.windows(2) {
                self.set_next(pair[0], pair[1]);
            }
            self.set_next(chain[chain.len() - 1], END_OF_CHAIN);
            let per_sector = self.sector_len() / DIRECTORY_ENTRY_LEN;
            for (position, entry) in entries.iter().enumerate() {
                let at = self.sector_at(chain[position / per_sector])
                    + (position % per_sector) * DIRECTORY_ENTRY_LEN;
                self.bytes[at..at + DIRECTORY_ENTRY_LEN].copy_from_slice(&entry_bytes(*entry));
            }
            let last = u32::try_from(entries.len()).unwrap() - 1;
            for position in 0..=last {
                let right = if position == 0 || position == last {
                    NO_ENTRY
                } else {
                    position + 1
                };
                let child = if position == 0 && last > 0 {
                    1
                } else {
                    NO_ENTRY
                };
                self.link(chain, position, [NO_ENTRY, right, child]);
            }
        }

        /// Sets the left sibling, the right sibling and the child of the
        /// entry at `position` in the directory chain `chain`.
        fn link(&mut self, chain: &[u32], position: u32, ids: [u32; 3]) {
            let per_sector = self.sector_len() / DIRECTORY_ENTRY_LEN;
            let position = position as usize;
            let at = self.sector_at(chain[position / per_sector])
                + (position % per_sector) * DIRECTORY_ENTRY_LEN;
            for (offset, id) in [0x44, 0x48, 0x4C].into_iter().zip(ids) {
                self.put_u32(at + offset, id);
            }
        }
    }

    fn entry_bytes((name, kind): (&str, u8)) -> [u8; DIRECTORY_ENTRY_LEN] {
        let mut entry = [0u8; DIRECTORY_ENTRY_LEN];
        let utf16: Vec<u8> = name
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        entry[..utf16.len()].copy_from_slice(&utf16);
        entry[NAME_LEN_AT..NAME_LEN_AT + 2].copy_from_slice(&(utf16.len() as u16).to_le_bytes());
        entry[OBJECT_TYPE_AT] = kind;
        entry
    }

    fn file(shift: u32, streams: &[(&str, u8)]) -> Vec<u8> {
        let mut cfb = Cfb::new(shift, 2);
        let entries: Vec<(&str, u8)> = std::iter::once(("Root Entry", ROOT))
            .chain(streams.iter().copied())
            .collect();
        cfb.directory(&[1], &entries);
        cfb.bytes
    }

    const ENCRYPTED: [(&str, u8); 2] = [("EncryptionInfo", STREAM), ("EncryptedPackage", STREAM)];
    const WORD_97: [(&str, u8); 2] = [("WordDocument", STREAM), ("1Table", STREAM)];

    #[test]
    fn names_an_encrypted_package_and_a_binary_document_at_each_sector_size() {
        for shift in [9, 12] {
            assert_eq!(
                sniff(&file(shift, &ENCRYPTED)),
                Some(CompoundFile::Encrypted)
            );
            assert_eq!(sniff(&file(shift, &WORD_97)), Some(CompoundFile::Binary));
            let only_package = [("EncryptedPackage", STREAM)];
            assert_eq!(
                sniff(&file(shift, &only_package)),
                Some(CompoundFile::Binary)
            );
        }
    }

    #[test]
    fn stream_names_compare_without_case() {
        let upper = [("ENCRYPTIONINFO", STREAM), ("encryptedpackage", STREAM)];
        assert_eq!(sniff(&file(9, &upper)), Some(CompoundFile::Encrypted));
        let longer = [("EncryptionInfoX", STREAM), ("EncryptedPackageX", STREAM)];
        assert_eq!(sniff(&file(9, &longer)), Some(CompoundFile::Binary));
    }

    #[test]
    fn only_a_stream_entry_counts() {
        for kind in [0, STORAGE, ROOT] {
            let entries = [("EncryptionInfo", kind), ("EncryptedPackage", kind)];
            assert_eq!(sniff(&file(9, &entries)), Some(CompoundFile::Binary));
        }
    }

    #[test]
    fn streams_inside_a_storage_do_not_count() {
        let mut cfb = Cfb::new(9, 3);
        let entries = [
            ("Root Entry", ROOT),
            ("WordDocument", STREAM),
            ("ObjectPool", STORAGE),
            ("EncryptionInfo", STREAM),
            ("EncryptedPackage", STREAM),
        ];
        cfb.directory(&[1, 2], &entries);
        cfb.link(&[1, 2], 2, [NO_ENTRY, NO_ENTRY, 3]);
        assert_eq!(sniff(&cfb.bytes), Some(CompoundFile::Binary));
    }

    #[test]
    fn entry_bytes_inside_stream_data_do_not_count() {
        let mut cfb = Cfb::new(9, 3);
        let entries: Vec<(&str, u8)> = std::iter::once(("Root Entry", ROOT))
            .chain(WORD_97)
            .collect();
        cfb.directory(&[1], &entries);
        cfb.set_next(2, END_OF_CHAIN);
        let data = cfb.sector_at(2);
        for (position, entry) in ENCRYPTED.into_iter().enumerate() {
            let at = data + position * DIRECTORY_ENTRY_LEN;
            cfb.bytes[at..at + DIRECTORY_ENTRY_LEN].copy_from_slice(&entry_bytes(entry));
        }
        assert_eq!(sniff(&cfb.bytes), Some(CompoundFile::Binary));
    }

    #[test]
    fn the_directory_follows_its_fat_chain() {
        let mut cfb = Cfb::new(9, 4);
        let mut entries = vec![("Root Entry", ROOT), ("EncryptionInfo", STREAM)];
        entries.extend([("Pad", STREAM); 2]);
        entries.push(("EncryptedPackage", STREAM));
        cfb.directory(&[3, 1], &entries);
        assert_eq!(sniff(&cfb.bytes), Some(CompoundFile::Encrypted));
    }

    #[test]
    fn the_fat_sectors_after_the_header_come_from_the_difat_chain() {
        const HEADER_FAT_SECTORS: u32 = 109;
        const PER_SECTOR: u32 = 128;
        let far = HEADER_FAT_SECTORS * PER_SECTOR;
        let difat = 1 + HEADER_FAT_SECTORS;
        let mut cfb = Cfb::new(9, far as usize + 1);
        cfb.fat = (0..=HEADER_FAT_SECTORS).collect();
        for slot in 0..HEADER_FAT_SECTORS {
            cfb.put_u32(0x4C + slot as usize * 4, slot);
        }
        cfb.put_u32(0x2C, HEADER_FAT_SECTORS + 1);
        cfb.put_u32(0x44, difat);
        cfb.put_u32(0x48, 1);
        let difat_at = cfb.sector_at(difat);
        cfb.put_u32(difat_at, HEADER_FAT_SECTORS);
        for slot in 1..PER_SECTOR as usize {
            cfb.put_u32(difat_at + slot * 4, FREE);
        }
        cfb.put_u32(difat_at + (PER_SECTOR as usize - 1) * 4, END_OF_CHAIN);
        for fat_sector in 1..=HEADER_FAT_SECTORS {
            for index in 0..PER_SECTOR {
                let at = cfb.sector_at(fat_sector) + index as usize * 4;
                cfb.put_u32(at, FREE);
            }
        }
        for fat_sector in 0..=HEADER_FAT_SECTORS {
            cfb.set_next(fat_sector, FAT_SECTOR);
        }
        cfb.set_next(difat, DIFAT_SECTOR);
        let first = difat + 1;
        let entries = [
            ("Root Entry", ROOT),
            ("EncryptionInfo", STREAM),
            ("Pad", STREAM),
            ("Pad", STREAM),
            ("EncryptedPackage", STREAM),
        ];
        cfb.directory(&[first, far], &entries);
        assert_eq!(sniff(&cfb.bytes), Some(CompoundFile::Encrypted));
    }

    #[test]
    fn a_broken_chain_or_header_ends_the_walk() {
        let mut looped = Cfb::new(9, 2);
        looped.directory(&[1], &[("Root Entry", ROOT)]);
        looped.set_next(1, 1);
        assert_eq!(sniff(&looped.bytes), Some(CompoundFile::Binary));
        let mut far = file(9, &ENCRYPTED);
        far[0x30..0x34].copy_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
        assert_eq!(sniff(&far), Some(CompoundFile::Binary));
        let mut many_fat = file(9, &WORD_97);
        many_fat[0x2C..0x30].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(sniff(&many_fat), Some(CompoundFile::Binary));
        let mut bad_shift = file(9, &ENCRYPTED);
        bad_shift[0x1E] = 31;
        assert_eq!(sniff(&bad_shift), Some(CompoundFile::Binary));
    }

    #[test]
    fn a_cut_off_file_is_still_a_compound_file() {
        let whole = file(9, &ENCRYPTED);
        for length in 0..=600 {
            let expected = (length >= SIGNATURE.len()).then_some(CompoundFile::Binary);
            assert_eq!(sniff(&whole[..length]), expected, "{length}");
        }
    }

    #[test]
    fn other_bytes_are_not_a_compound_file() {
        assert_eq!(sniff(b"PK\x03\x04"), None);
        assert_eq!(sniff(&SIGNATURE[..7]), None);
        assert_eq!(sniff(SIGNATURE), Some(CompoundFile::Binary));
    }
}
