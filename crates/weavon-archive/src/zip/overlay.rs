use std::borrow::Cow;

use super::{Archive, ArchiveError, ArchiveLimits, ArchiveWriter, RawEntry, STORED, write_error};

/// The EPUB OCF and ODF entry that must come first, stored, with no extra
/// field.
const MIMETYPE: &str = "mimetype";

enum Change {
    Keep,
    Replace(Vec<u8>),
    Remove,
}

#[derive(Clone, Copy)]
enum Slot {
    Source(usize),
    Added(usize),
}

/// Changes to the entries of a ZIP package, such as DOCX, PPTX, XLSX, ODT,
/// or EPUB, that [`ArchiveOverlay::write`] applies to a copy.
///
/// The copy keeps the entry order. An entry with no change is a byte copy
/// of its local header, compressed data, and data descriptor
/// ([`ArchiveWriter::copy_raw`]), so its timestamps, flags, and extra fields
/// stay the same. A manifest such as `[Content_Types].xml` or
/// `META-INF/manifest.xml` changes only when a call replaces it.
///
/// A part has the name that [`Archive`] reads. An entry whose raw name is
/// not that name, such as a CP437 name or a name with an Info-ZIP Unicode
/// Path field, has no part name, and the copy keeps its bytes. The limits of
/// [`ArchiveOverlay::open`] apply to the copy: `max_entry` to each new part,
/// `max_entries` to the entry count, and `max_total` to the sum of the
/// entry sizes.
pub struct ArchiveOverlay<'a> {
    archive: Archive<'a>,
    limits: ArchiveLimits,
    entries: Vec<(RawEntry<'a>, Change)>,
    added: Vec<(String, Vec<u8>)>,
}

/// The result of [`ArchiveOverlay::write`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OverlayOutput {
    /// The ZIP bytes of the package.
    pub bytes: Vec<u8>,
    /// The replaced parts, in archive order.
    pub changed_parts: Vec<String>,
    /// The added parts, in archive order.
    pub added_parts: Vec<String>,
    /// The removed parts, in archive order.
    pub removed_parts: Vec<String>,
    /// The number of entries that are byte copies of the source.
    pub kept_count: usize,
}

impl<'a> ArchiveOverlay<'a> {
    /// Opens the package in `bytes`. Each entry must have a valid local
    /// record ([`Archive::raw_entry`]).
    pub fn open(bytes: &'a [u8], limits: ArchiveLimits) -> Result<Self, ArchiveError> {
        let archive = Archive::open(bytes, limits)?;
        let entries = archive
            .raw_entries()
            .map(|entry| entry.map(|entry| (entry, Change::Keep)))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            archive,
            limits,
            entries,
            added: Vec::new(),
        })
    }

    fn slot(&self, name: &str) -> Option<Slot> {
        if let Some(idx) = self.archive.position(name)
            && let Some((_, Change::Keep | Change::Replace(_))) = self.entries.get(idx)
        {
            return Some(Slot::Source(idx));
        }
        self.added
            .iter()
            .position(|(added, _)| added == name)
            .map(Slot::Added)
    }

    /// Returns the bytes of part `name`. These are the new bytes of a
    /// replaced or added part, or the decompressed bytes of a source part.
    /// Returns `Ok(None)` when the package has no such part. A read of a
    /// source part counts toward the limits of the archive.
    pub fn part(&mut self, name: &str) -> Result<Option<Cow<'_, [u8]>>, ArchiveError> {
        match self.slot(name) {
            Some(Slot::Source(idx)) => match self.entries.get(idx) {
                Some((_, Change::Replace(bytes))) => Ok(Some(Cow::Borrowed(bytes))),
                _ => self.archive.read_index(idx).map(|bytes| Some(bytes.into())),
            },
            Some(Slot::Added(pos)) => Ok(self
                .added
                .get(pos)
                .map(|(_, bytes)| Cow::Borrowed(bytes.as_slice()))),
            None => Ok(None),
        }
    }

    /// Sets the bytes of part `name`. A source part keeps its position, its
    /// compression method, and its time. Returns an error when the package
    /// has no part `name`, or when `bytes` is larger than `max_entry`.
    pub fn replace(&mut self, name: impl Into<String>, bytes: Vec<u8>) -> Result<(), ArchiveError> {
        let name = name.into();
        self.check_size(&name, &bytes)?;
        match self.slot(&name) {
            Some(Slot::Source(idx)) => {
                if let Some((_, change)) = self.entries.get_mut(idx) {
                    *change = Change::Replace(bytes);
                }
            }
            Some(Slot::Added(pos)) => {
                if let Some((_, added)) = self.added.get_mut(pos) {
                    *added = bytes;
                }
            }
            None => return Err(part_error(&name, "the package has no part")),
        }
        Ok(())
    }

    /// Adds part `name` after the source entries. A part that
    /// [`ArchiveOverlay::remove`] removed comes back in its source position.
    /// An added `mimetype` part always goes first and is stored, as EPUB and
    /// ODF require. Returns an error when the package already has a part `name`,
    /// when `name` is not a safe relative path, or when `bytes` is larger
    /// than `max_entry`.
    ///
    /// The overlay does not change a manifest or a relationship part.
    /// Replace them when the new part needs a content type or a
    /// relationship.
    pub fn add(&mut self, name: impl Into<String>, bytes: Vec<u8>) -> Result<(), ArchiveError> {
        let name = name.into();
        check_safe_relative_path(&name)?;
        self.check_size(&name, &bytes)?;
        if self.slot(&name).is_some() {
            return Err(part_error(&name, "the package already has a part"));
        }
        if let Some(idx) = self.archive.position(&name)
            && let Some((entry, change)) = self.entries.get_mut(idx)
            && (name != MIMETYPE || (idx == 0 && entry.method() == STORED))
        {
            *change = Change::Replace(bytes);
            return Ok(());
        }
        self.added.push((name, bytes));
        Ok(())
    }

    /// Removes part `name`. Returns an error when the package has no part
    /// `name`.
    pub fn remove(&mut self, name: &str) -> Result<(), ArchiveError> {
        match self.slot(name) {
            Some(Slot::Source(idx)) => {
                if let Some((_, change)) = self.entries.get_mut(idx) {
                    *change = Change::Remove;
                }
            }
            Some(Slot::Added(pos)) => {
                self.added.remove(pos);
            }
            None => return Err(part_error(name, "the package has no part")),
        }
        Ok(())
    }

    fn check_size(&self, name: &str, bytes: &[u8]) -> Result<(), ArchiveError> {
        if bytes.len() as u64 > self.limits.max_entry {
            return Err(ArchiveError::EntryTooLarge {
                name: name.into(),
                limit: self.limits.max_entry,
            });
        }
        Ok(())
    }

    /// Writes the package. A replaced source part is stored when its source
    /// entry is stored, and deflated otherwise. Added parts are deflated,
    /// except `mimetype`. Returns an error when the package has more than
    /// `max_entries` entries, or when the entry sizes add up to more than
    /// `max_total`.
    pub fn write(self) -> Result<OverlayOutput, ArchiveError> {
        let kept = self
            .entries
            .iter()
            .filter(|(_, change)| !matches!(change, Change::Remove))
            .count();
        let count = kept + self.added.len();
        if count > self.limits.max_entries {
            return Err(ArchiveError::TooManyEntries {
                count,
                limit: self.limits.max_entries,
            });
        }
        let mut writer = ArchiveWriter::with_input_limit(self.limits.max_total);
        let mut output = OverlayOutput {
            bytes: Vec::new(),
            changed_parts: Vec::new(),
            added_parts: Vec::new(),
            removed_parts: Vec::new(),
            kept_count: 0,
        };
        let (first, last): (Vec<_>, Vec<_>) = self
            .added
            .into_iter()
            .partition(|(name, _)| name == MIMETYPE);
        for (name, bytes) in first {
            writer.write_stored(&name, &bytes)?;
            output.added_parts.push(name);
        }
        for (idx, (entry, change)) in self.entries.into_iter().enumerate() {
            let name = String::from_utf8_lossy(entry.name());
            match change {
                Change::Keep => {
                    writer.copy_raw(&entry)?;
                    output.kept_count += 1;
                }
                Change::Replace(bytes) => {
                    let time = self.archive.entry_modified(idx);
                    if entry.method() == STORED {
                        writer.write_stored_with_time(&name, &bytes, time)?;
                    } else {
                        writer.write_deflated_with_time(&name, &bytes, time)?;
                    }
                    output.changed_parts.push(name.into_owned());
                }
                Change::Remove => output.removed_parts.push(name.into_owned()),
            }
        }
        for (name, bytes) in last {
            writer.write_deflated(&name, &bytes)?;
            output.added_parts.push(name);
        }
        output.bytes = writer.finish()?;
        Ok(output)
    }
}

fn check_safe_relative_path(name: &str) -> Result<(), ArchiveError> {
    let fault = if name.is_empty() {
        "the part name is empty"
    } else if name.starts_with('/') {
        "the part name starts with '/'"
    } else if name.contains(['\\', '\0']) {
        "the part name has a backslash or a NUL character"
    } else if name.split('/').any(|segment| segment == "..") {
        "the part name has a '..' segment"
    } else if name.len() > usize::from(u16::MAX) {
        "the part name is longer than 65535 bytes"
    } else {
        return Ok(());
    };
    Err(write_error(fault))
}

fn part_error(name: &str, detail: &str) -> ArchiveError {
    write_error(weavon_ast::join_text!(detail, " '", name, "'"))
}

#[cfg(test)]
mod tests;
