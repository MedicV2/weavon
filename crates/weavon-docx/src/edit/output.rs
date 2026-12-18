use std::ops::Range;

use weavon_archive::zip::{ArchiveError, ArchiveLimits};

use super::error::DocxEditError;

pub(super) trait Sink {
    fn copy(&mut self, range: Range<usize>) -> Result<(), DocxEditError>;
    fn push(&mut self, bytes: &[u8]) -> Result<(), DocxEditError>;
    fn check_fits(&self, len: usize) -> Result<(), DocxEditError>;
}

pub(super) struct Budget {
    limits: ArchiveLimits,
    total_left: u64,
}

impl Budget {
    pub(super) fn new(limits: ArchiveLimits) -> Self {
        Budget {
            limits,
            total_left: limits.max_total,
        }
    }

    pub(super) fn part<'a>(&'a mut self, path: &'a str, source: &'a [u8]) -> PartOutput<'a> {
        PartOutput {
            path,
            source,
            bytes: Vec::new(),
            entry_left: self.limits.max_entry,
            budget: self,
        }
    }
}

pub(super) struct PartOutput<'a> {
    path: &'a str,
    source: &'a [u8],
    bytes: Vec<u8>,
    entry_left: u64,
    budget: &'a mut Budget,
}

impl PartOutput<'_> {
    pub(super) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    fn take(&mut self, len: usize) -> Result<(), DocxEditError> {
        self.check_fits(len)?;
        let len = u64::try_from(len).unwrap_or(u64::MAX);
        self.entry_left -= len;
        self.budget.total_left -= len;
        Ok(())
    }
}

impl Sink for PartOutput<'_> {
    fn check_fits(&self, len: usize) -> Result<(), DocxEditError> {
        let len = u64::try_from(len).unwrap_or(u64::MAX);
        let limits = self.budget.limits;
        if len > self.entry_left {
            return Err(ArchiveError::EntryTooLarge {
                name: self.path.into(),
                limit: limits.max_entry,
            }
            .into());
        }
        if len > self.budget.total_left {
            return Err(ArchiveError::TotalTooLarge {
                limit: limits.max_total,
            }
            .into());
        }
        Ok(())
    }

    fn copy(&mut self, range: Range<usize>) -> Result<(), DocxEditError> {
        let source = self.source;
        let bytes = source.get(range).ok_or_else(|| {
            DocxEditError::verify(Some(self.path), "a copied range is not in the part")
        })?;
        self.push(bytes)
    }

    fn push(&mut self, bytes: &[u8]) -> Result<(), DocxEditError> {
        self.take(bytes.len())?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
}
