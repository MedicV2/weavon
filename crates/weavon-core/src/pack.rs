//! Signed packs, the signed pack index and the install of a pack, by
//! `docs/adr/0013-pack-signatures.md`.
//!
//! A pack is one `.wvpk` file: a header, a JSON manifest, the Ed25519
//! signature of the manifest, and the bytes of the files. The manifest
//! gives the offset, the size, the SHA-256 and the licence of each file.
//!
//! [`PackIndex::verify_update`] accepts an `index.json` that a root key of a
//! [`RootKeyRing`] signed. [`verify_pack`] checks a pack against the index
//! in the order of rule 5, and reads the pack through a [`ByteSource`]
//! in bounded pieces. [`install_pack`] writes a download through a
//! [`PackStore`] and gives the same result when it runs again after a stop.
//! [`PluginDescriptor`] reads `plugin.json`, the file that names the
//! formats and the modules of a pack of kind `wasm`.
//!
//! This module calls no file system. `FsPackStore` is the [`PackStore`] of a
//! folder on Unix and Windows.
//!
//! [`ByteSource`]: crate::byte_source::ByteSource

use std::fmt;

use crate::context::{Limits, is_safe_media_segment};

mod ed25519;
mod error;
mod field;
mod fields;
mod index;
mod install;
mod manifest;
mod plugin_descriptor;
mod scan;
mod sha512;
mod wvpk;

#[cfg(test)]
mod ed25519_tests;
#[cfg(test)]
mod index_tests;
#[cfg(test)]
mod install_tests;
#[cfg(test)]
mod plugin_descriptor_tests;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod wvpk_tests;

#[cfg(any(unix, windows))]
pub use crate::context::FsPackStore;
pub use ed25519::{PublicKey, SEED_LEN, SIGNATURE_LEN, Signature, SigningKey};
pub use error::PackError;
pub use index::{IndexPackEntry, PackIndex, RootKeyRing, SigningKeyInfo};
pub use install::{InstallOutcome, PackStore, StagedPack, install_pack};
pub use manifest::{PERMITTED_LICENCES, PackFileEntry, PackManifest};
pub use plugin_descriptor::{PluginDescriptor, PluginFormat};
pub use sha512::{Sha512Hasher, sha384, sha512};
pub use wvpk::{PackBuilder, VerifiedPack, verify_pack};

/// The domain tag of a pack signature, by rule 4. The signed message is
/// the tag followed by the manifest.
pub const PACK_DOMAIN: &[u8] = b"weavon-pack-v1\0";

/// The domain tag of an index signature, by rule 7. The signed message is
/// the tag followed by `index.json`.
pub const INDEX_DOMAIN: &[u8] = b"weavon-index-v1\0";

const READ_CHUNK: usize = 1 << 16;

/// The kind of a pack, by rule 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PackKind {
    /// Data files, for example fonts or templates.
    Data,
    /// One WebAssembly module of the plugin interface `weavon-plugin-1`.
    Wasm,
    /// A program for one target, for example an OCR engine and its model.
    Executable,
}

impl PackKind {
    /// Returns the text of the kind in a manifest and in the index.
    pub fn as_str(self) -> &'static str {
        match self {
            PackKind::Data => "data",
            PackKind::Wasm => "wasm",
            PackKind::Executable => "executable",
        }
    }

    fn parse(text: &str) -> Option<PackKind> {
        [PackKind::Data, PackKind::Wasm, PackKind::Executable]
            .into_iter()
            .find(|kind| kind.as_str() == text)
    }
}

/// The name of a pack. A pack store keeps the pack in the file `NAME.wvpk`.
///
/// A name starts with a lowercase ASCII letter or digit, and has only
/// lowercase ASCII letters, digits, `_` and `-`. It is not a Windows device
/// name, for example `con` or `lpt1`. So a name can never name a different
/// folder or a device.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackName(String);

impl PackName {
    /// The largest length of a name, in bytes.
    pub const MAX_LEN: usize = 64;

    /// Returns the name `name`.
    ///
    /// # Errors
    ///
    /// [`PackError::InvalidName`] when `name` breaks a rule of [`PackName`].
    pub fn new(name: &str) -> Result<PackName, PackError> {
        let mut bytes = name.bytes();
        let valid = name.len() <= Self::MAX_LEN
            && bytes
                .next()
                .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
            && bytes.all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
            })
            && is_safe_media_segment(name);
        if valid {
            Ok(PackName(name.to_owned()))
        } else {
            Err(PackError::InvalidName(name.to_owned()))
        }
    }

    /// Returns the text of the name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PackName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The limits of a pack check, by rule 5.
///
/// [`PackLimits::new`] takes the archive limits of [`Limits`], so
/// `--sandbox` lowers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackLimits {
    /// The largest manifest, in bytes. Weavon checks it before it
    /// allocates memory for the manifest.
    pub max_manifest_bytes: u64,
    /// The largest `index.json`, in bytes.
    pub max_index_bytes: u64,
    /// The largest number of files in one pack.
    pub max_files: usize,
    /// The largest total size of the files of one pack, in bytes.
    pub max_total_bytes: u64,
}

impl PackLimits {
    /// The largest manifest and the largest index, in bytes, when the
    /// input limit is higher.
    pub const MAX_JSON_BYTES: u64 = 16 << 20;

    /// Returns the limits that follow `limits`. The JSON limits are the
    /// smaller of [`PackLimits::MAX_JSON_BYTES`] and
    /// [`Limits::max_input_size`]. The file limits are
    /// [`Limits::max_archive_entries`] and [`Limits::max_archive_size`].
    pub fn new(limits: &Limits) -> PackLimits {
        let max_json = Self::MAX_JSON_BYTES.min(limits.max_input_size);
        PackLimits {
            max_manifest_bytes: max_json,
            max_index_bytes: max_json,
            max_files: limits.max_archive_entries,
            max_total_bytes: limits.max_archive_size,
        }
    }
}

impl Default for PackLimits {
    fn default() -> Self {
        PackLimits::new(&Limits::default())
    }
}
