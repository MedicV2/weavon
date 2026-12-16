use std::fmt;
use std::time::Instant;

use weavon_core::{CancelToken, Context};

use crate::error::{CosError, Result};

/// The limits that a read of untrusted PDF bytes keeps.
///
/// Each read stops with [`CosError::Limit`] when the input passes a limit.
/// The defaults read each file that a usual PDF writer makes.
#[derive(Debug, Clone)]
pub struct CosLimits {
    /// The most nested arrays and dictionaries in one object.
    pub max_depth: usize,
    /// The most array and dictionary entries in one object, at all levels.
    pub max_entries: usize,
    /// The most bytes in one string.
    pub max_string_len: usize,
    /// The most bytes in one name.
    pub max_name_len: usize,
    /// The most object numbers in the cross-reference index, with the free
    /// object 0. A new file of these limits opens under the same limits.
    pub max_objects: u32,
    /// The most cross-reference sections on the `/Prev` chain.
    pub max_revisions: usize,
    /// The most indirect references that one lookup follows.
    pub max_ref_depth: usize,
    /// The most bytes of a decoded stream.
    pub max_decoded_len: u64,
    /// The largest file that a repair scan reads. A repair scan reads a
    /// file with damaged cross-reference data. Set 0 to turn it off.
    pub max_repair_len: u64,
    /// The most bytes of a file that a write makes, such as a new file of
    /// [`extract_pages`](crate::extract_pages) or the source and the
    /// update of [`IncrementalWriter::write_to`](crate::IncrementalWriter::write_to).
    pub max_output_len: u64,
    /// A token that stops each read with [`CosError::Cancelled`].
    pub cancel: Option<CancelToken>,
    /// A time after which each read stops with [`CosError::Timeout`].
    pub deadline: Option<Instant>,
}

impl Default for CosLimits {
    fn default() -> Self {
        CosLimits {
            max_depth: 256,
            max_entries: 1 << 20,
            max_string_len: 32 << 20,
            max_name_len: 4096,
            max_objects: 8_388_607,
            max_revisions: 1024,
            max_ref_depth: 64,
            max_decoded_len: 256 << 20,
            max_repair_len: 1 << 30,
            max_output_len: 1 << 32,
            cancel: None,
            deadline: None,
        }
    }
}

impl CosLimits {
    pub(crate) fn check(&self) -> Result<()> {
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            return Err(CosError::Cancelled);
        }
        Context::check_deadline_at(self.deadline).map_err(|_| CosError::Timeout)
    }
}

/// A limit of [`CosLimits`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Limit {
    /// [`CosLimits::max_depth`].
    Depth,
    /// [`CosLimits::max_entries`].
    Entries,
    /// [`CosLimits::max_string_len`].
    StringLen,
    /// [`CosLimits::max_name_len`].
    NameLen,
    /// [`CosLimits::max_objects`].
    Objects,
    /// [`CosLimits::max_revisions`].
    Revisions,
    /// [`CosLimits::max_ref_depth`].
    RefDepth,
    /// [`CosLimits::max_decoded_len`].
    DecodedLen,
    /// [`CosLimits::max_output_len`].
    OutputLen,
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Limit::Depth => "max_depth",
            Limit::Entries => "max_entries",
            Limit::StringLen => "max_string_len",
            Limit::NameLen => "max_name_len",
            Limit::Objects => "max_objects",
            Limit::Revisions => "max_revisions",
            Limit::RefDepth => "max_ref_depth",
            Limit::DecodedLen => "max_decoded_len",
            Limit::OutputLen => "max_output_len",
        })
    }
}
