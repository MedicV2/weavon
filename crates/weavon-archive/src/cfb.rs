//! Bounded random-access reader of Compound File Binary files (MS-CFB),
//! also called OLE2 compound files.
//!
//! A compound file holds a small file system of storages and streams.
//! Legacy Office documents (`.doc`, `.xls`, `.ppt`), Outlook messages
//! (`.msg`), and encrypted OOXML packages use it. [`CfbArchive`] reads the
//! header, the FAT, and the directory through a [`ByteSource`], and then
//! reads one stream at a time.
//!
//! Each read enforces [`CfbLimits`]. A sector chain that loops, a directory
//! tree with a cycle, and a size that the file cannot hold give a
//! [`CfbError`]. The reader never allocates from a count in the file before
//! it checks the count against the file length and the limits.

use std::io::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use weavon_core::Limits;
use weavon_core::byte_source::{ByteSource, SliceSource};

mod directory;
mod error;
mod header;
mod sectors;

pub use error::{CfbError, CfbFault};

use directory::{Children, Directory};
use header::{HEADER_LEN, Header, MINI_STREAM_CUTOFF};
use sectors::{Chain, Geometry, Layout, MiniStream, Piece, Pieces};

/// Resource bounds of one [`CfbArchive`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CfbLimits {
    /// The largest input, in bytes.
    pub max_input_bytes: u64,
    /// The largest number of directory entries, the root entry included.
    pub max_entries: usize,
    /// The deepest nesting of storages. The entries in the root storage
    /// have depth 1.
    pub max_depth: usize,
    /// The largest stream that one read returns, in bytes.
    pub max_stream_bytes: u64,
    /// The largest sum, in bytes, of the streams that one archive reads.
    pub max_total_bytes: u64,
    /// The largest number of sectors in the FAT.
    pub max_fat_sectors: usize,
    /// The largest number of sectors in the mini FAT.
    pub max_mini_fat_sectors: usize,
}

impl CfbLimits {
    /// Derives the bounds from [`weavon_core::Limits`]. The FAT and mini FAT
    /// limits are the numbers of sectors that an input of `max_input_size`
    /// bytes needs with the smallest sectors of MS-CFB. The mini FAT limit is
    /// the larger one, because a mini FAT sector maps mini sectors, which are
    /// smaller than the sectors that a FAT sector maps.
    pub fn from_limits(limits: &Limits) -> Self {
        let sectors_to_map = |shift: u32| {
            usize::try_from(limits.max_input_size >> shift)
                .unwrap_or(usize::MAX)
                .saturating_add(1)
        };
        CfbLimits {
            max_input_bytes: limits.max_input_size,
            max_entries: limits.max_archive_entries,
            max_depth: limits.max_nesting_depth,
            max_stream_bytes: limits.max_resource_size.min(limits.max_archive_size),
            max_total_bytes: limits.max_archive_size,
            max_fat_sectors: sectors_to_map(16),
            max_mini_fat_sectors: sectors_to_map(13),
        }
    }
}

impl Default for CfbLimits {
    fn default() -> Self {
        Self::from_limits(&Limits::default())
    }
}

/// The major version of a compound file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CfbVersion {
    /// Version 3, with a sector shift of 9.
    V3,
    /// Version 4, with a sector shift of 12.
    V4,
}

/// The object type of a directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CfbEntryKind {
    /// The root storage. Its path is the empty string.
    RootStorage,
    /// A storage, which holds other entries.
    Storage,
    /// A stream, which holds bytes.
    Stream,
}

/// One storage or stream of a compound file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfbEntry {
    /// The names from the root to the entry, joined with `/`. The root
    /// storage has the empty path.
    pub path: String,
    /// The name. A name that is not valid UTF-16 has U+FFFD in place of
    /// each unpaired surrogate.
    pub name: String,
    /// The object type.
    pub kind: CfbEntryKind,
    /// The stream size in bytes. In a version 3 file the size is the low 32
    /// bits of the field, because MS-CFB recommends that readers of version 3
    /// files ignore the high bits.
    pub size: u64,
    /// The class identifier, as stored.
    pub clsid: [u8; 16],
    /// The creation time as a Windows FILETIME, or 0 when it is not set.
    pub created_filetime: u64,
    /// The modification time as a Windows FILETIME, or 0 when it is not set.
    pub modified_filetime: u64,
    start_sector: u32,
}

enum Source<'a> {
    Borrowed(&'a dyn ByteSource),
    Slice(SliceSource<&'a [u8]>),
}

/// An open compound file.
///
/// [`CfbArchive::open`] reads the header, the FAT, and the directory. The
/// mini FAT and the mini stream map load on the first read of a stream that
/// is smaller than the mini stream cutoff.
pub struct CfbArchive<'a> {
    source: Source<'a>,
    limits: CfbLimits,
    version: CfbVersion,
    geometry: Geometry,
    first_mini_fat: u32,
    fat: Vec<u32>,
    entries: Vec<CfbEntry>,
    children: Children,
    mini: OnceLock<MiniStream>,
    used: AtomicU64,
}

impl<'a> CfbArchive<'a> {
    /// Opens the compound file in `source`.
    ///
    /// # Errors
    ///
    /// The input is larger than the limit, is not a compound file, breaks a
    /// rule of MS-CFB, passes a limit, or does not read.
    pub fn open(source: &'a dyn ByteSource, limits: CfbLimits) -> Result<Self, CfbError> {
        Self::open_source(Source::Borrowed(source), limits)
    }

    /// Opens the compound file in `bytes`.
    ///
    /// # Errors
    ///
    /// The same errors as [`CfbArchive::open`].
    pub fn open_slice(bytes: &'a [u8], limits: CfbLimits) -> Result<Self, CfbError> {
        Self::open_source(Source::Slice(SliceSource(bytes)), limits)
    }

    fn open_source(source: Source<'a>, limits: CfbLimits) -> Result<Self, CfbError> {
        let input = match &source {
            Source::Borrowed(source) => *source,
            Source::Slice(slice) => slice as &dyn ByteSource,
        };
        let len = input.len();
        if len > limits.max_input_bytes {
            return Err(CfbError::InputTooLarge {
                size: len,
                limit: limits.max_input_bytes,
            });
        }
        let header = read_header(input)?;
        let geometry = Geometry::new(header.shift, len);
        let fat = sectors::read_fat(input, &header, geometry, &limits)?;
        let directory = Directory {
            source: input,
            geometry,
            sectors: Chain::new(&fat, header.first_directory, geometry.count)
                .collect::<Result<_, _>>()?,
            version: header.version,
        };
        let (entries, children) = directory::walk(&directory, &limits)?;
        Ok(CfbArchive {
            limits,
            version: header.version,
            geometry,
            first_mini_fat: header.first_mini_fat,
            fat,
            entries,
            children,
            mini: OnceLock::new(),
            used: AtomicU64::new(0),
            source,
        })
    }

    /// Returns the major version.
    pub fn version(&self) -> CfbVersion {
        self.version
    }

    /// Returns each entry, the root storage first. The entries of one
    /// storage come in the order of its directory tree, and the entries
    /// under a storage come right after it.
    pub fn entries(&self) -> &[CfbEntry] {
        &self.entries
    }

    /// Returns the entry whose path matches `path`. The match ignores empty
    /// components, so `/a//b/` matches `a/b`. Names match when they are
    /// equal after each character becomes its simple uppercase form of
    /// Unicode, as MS-CFB compares names.
    pub fn entry(&self, path: &str) -> Option<&CfbEntry> {
        let mut at = 0;
        for name in path.split('/').filter(|name| !name.is_empty()) {
            at = *self.children.get(&(at, upper_name(name)))?;
        }
        self.entries.get(at)
    }

    /// Returns the bytes of the stream at `path`.
    ///
    /// # Errors
    ///
    /// The errors of [`CfbArchive::read_stream_to_writer`].
    pub fn read_stream(&self, path: &str) -> Result<Vec<u8>, CfbError> {
        let mut bytes = Vec::new();
        self.read_stream_to_writer(path, &mut bytes)?;
        Ok(bytes)
    }

    /// Copies the stream at `path` to `writer`, one sector at a time, and
    /// returns the number of bytes. The reader checks the whole sector
    /// chain before the first write, so a malformed chain writes nothing.
    ///
    /// # Errors
    ///
    /// No stream has the path, the stream passes a limit, its sector chain
    /// is malformed, or the source or the writer fails.
    pub fn read_stream_to_writer(
        &self,
        path: &str,
        writer: &mut dyn Write,
    ) -> Result<u64, CfbError> {
        let entry = self.entry(path).ok_or_else(|| CfbError::NotFound {
            path: path.to_owned(),
        })?;
        if entry.kind != CfbEntryKind::Stream {
            return Err(CfbError::NotAStream {
                path: entry.path.clone(),
            });
        }
        if entry.size > self.limits.max_stream_bytes {
            return Err(CfbError::StreamTooLarge {
                path: entry.path.clone(),
                size: entry.size,
                limit: self.limits.max_stream_bytes,
            });
        }
        let mut pieces = self.pieces(entry)?;
        for piece in pieces.by_ref() {
            piece?;
        }
        self.charge(entry.size)?;
        pieces.rewind();
        let mut buf = [0; 1 << 12];
        for piece in pieces {
            let Piece { offset, len } = piece?;
            let chunk = &mut buf[..len];
            sectors::read_exact(self.input(), offset, chunk)?;
            writer.write_all(chunk).map_err(|error| CfbError::Write {
                detail: error.to_string(),
            })?;
        }
        Ok(entry.size)
    }

    fn pieces(&self, entry: &CfbEntry) -> Result<Pieces<'_>, CfbError> {
        let layout = if entry.size == 0 || entry.size >= MINI_STREAM_CUTOFF {
            Layout::Regular(&self.fat)
        } else {
            Layout::Mini(self.mini_stream()?)
        };
        Ok(Pieces::new(
            layout,
            self.geometry,
            entry.start_sector,
            entry.size,
        ))
    }

    fn input(&self) -> &dyn ByteSource {
        match &self.source {
            Source::Borrowed(source) => *source,
            Source::Slice(slice) => slice,
        }
    }

    fn mini_stream(&self) -> Result<&MiniStream, CfbError> {
        if let Some(mini) = self.mini.get() {
            return Ok(mini);
        }
        let root = &self.entries[0];
        let mini = sectors::read_mini_stream(
            self.input(),
            self.geometry,
            &self.fat,
            self.first_mini_fat,
            (root.start_sector, root.size),
            &self.limits,
        )?;
        Ok(self.mini.get_or_init(|| mini))
    }

    fn charge(&self, size: u64) -> Result<(), CfbError> {
        let limit = self.limits.max_total_bytes;
        let mut used = self.used.load(Ordering::Acquire);
        loop {
            let total = used
                .checked_add(size)
                .filter(|&total| total <= limit)
                .ok_or(CfbError::TotalTooLarge { limit })?;
            match self
                .used
                .compare_exchange_weak(used, total, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return Ok(()),
                Err(now) => used = now,
            }
        }
    }
}

impl std::fmt::Debug for CfbArchive<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CfbArchive")
            .field("version", &self.version)
            .field("entries", &self.entries)
            .finish_non_exhaustive()
    }
}

fn read_header(source: &dyn ByteSource) -> Result<Header, CfbError> {
    let mut bytes = [0; HEADER_LEN];
    let present = usize::try_from(source.len()).map_or(HEADER_LEN, |len| len.min(HEADER_LEN));
    sectors::read_exact(source, 0, &mut bytes[..present])?;
    if !header::starts_with_signature(&bytes[..present]) {
        return Err(CfbError::NotCompoundFile);
    }
    if present < HEADER_LEN {
        return Err(CfbFault::Truncated.into());
    }
    header::parse(&bytes)
}

fn upper_name(name: &str) -> String {
    name.chars().map(simple_upper).collect()
}

/// Returns the simple uppercase mapping of `c` (field 12 of
/// `UnicodeData.txt`). [`char::to_uppercase`] gives the full mapping, which
/// differs where it has more than one character. Of those characters, only
/// the Greek letters with ypogegrammeni have a simple mapping, to the
/// letter with prosgegrammeni.
fn simple_upper(c: char) -> char {
    let prosgegrammeni = match c {
        '\u{1F80}'..='\u{1F87}' | '\u{1F90}'..='\u{1F97}' | '\u{1FA0}'..='\u{1FA7}' => 8,
        '\u{1FB3}' | '\u{1FC3}' | '\u{1FF3}' => 9,
        _ => 0,
    };
    if prosgegrammeni > 0 {
        return char::from_u32(u32::from(c) + prosgegrammeni).unwrap_or(c);
    }
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

#[cfg(test)]
mod tests;
