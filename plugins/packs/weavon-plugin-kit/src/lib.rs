//! The parts that the Weavon plugins share. These are a Pandoc JSON writer
//! that writes each block when it ends ([`doc`]), a bounded XML parse
//! ([`xml`]), a ZIP reader that reads entries at their offsets ([`zip`]),
//! and a converter from XML elements to Pandoc blocks with a table of
//! element roles ([`markup`]).
//!
//! The feature `testing` adds the module `testing`, the helpers of the host
//! tests and the WebAssembly tests of a plugin.

#![forbid(unsafe_code)]

mod charset;
pub mod doc;
pub mod markup;
#[cfg(feature = "testing")]
pub mod testing;
pub mod xml;
pub mod zip;

use weavon_plugin_sdk::{Error, Failure, Input};

/// Gives the failure of a plugin for an error of a read of its input.
pub fn read_failure(error: Error) -> Failure {
    match error {
        Error::TooLarge { .. } => Failure::Limit,
        Error::UnexpectedEof => Failure::Malformed,
        _ => Failure::Input,
    }
}

/// Reads `len` bytes of `input` from `offset`.
///
/// # Errors
///
/// [`Failure::Limit`] when `len` is larger than `cap`, [`Failure::Malformed`]
/// when the input ends before `offset + len`, and [`Failure::Input`] when
/// the host refuses the read.
pub fn read(input: &Input, offset: u64, len: u64, cap: u64) -> Result<Vec<u8>, Failure> {
    input.read_slice_at(offset, len, cap).map_err(read_failure)
}

/// Reads all of `input`.
///
/// # Errors
///
/// [`Failure::Limit`] when the input is larger than `cap`, and the errors of
/// [`read`].
pub fn read_all(input: &Input, cap: u64) -> Result<Vec<u8>, Failure> {
    read(input, 0, input.len(), cap)
}
