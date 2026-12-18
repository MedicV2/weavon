//! Content-addressed persistent on-disk incremental build cache (`.weavon-cache/`).
//!
//! Stores verified, integrity-checked artifacts across `weavon build` invocations:
//! - Parsed (and `x_include`-expanded) [`Pandoc`] ASTs (`ast/<hex>.wvc`)
//! - Rendered diagram SVGs (`diagrams/<hex>.wvc`)
//! - Cross-reference indices (`crossref/<hex>.wvc`)
//!
//! Every entry is keyed by a deterministic length-prefixed SHA-256 digest of
//! [`crate::WEAVON_VERSION`], [`CACHE_SCHEMA_VERSION`], format/extension options,
//! normalized source bytes, and dependency digests. Entries carry a magic header,
//! schema version, size bounds, optional zlib compression (`flate2`), a SHA-256
//! integrity checksum, and dynamic dependency digests (`x_include` files, etc.)
//! that are re-hashed on every lookup.
//!
//! Corrupt, truncated, version-mismatched, tampered, symlinked, or stale cache
//! files are never trusted: they are treated cleanly as cache misses and
//! replaced atomically via a sibling temporary file and rename.

use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use weavon_ast::slicing::SliceExt as _;

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use weavon_ast::Pandoc;
use weavon_ast::json::{JsonTape, JsonWriter, from_json_with_limit, to_json};
use weavon_core::shared::sha256_hex;

use crate::WEAVON_VERSION;
use crate::crossref::{CrossrefEntry, CrossrefIndex, CrossrefKind};

/// The default persistent cache folder name inside a project or build root.
pub const DEFAULT_CACHE_DIR: &str = ".weavon-cache";

/// The binary envelope schema version for `.wvc` cache entries.
pub const CACHE_SCHEMA_VERSION: u32 = 1;

/// String version tag folded into every cache key.
pub const CACHE_SCHEMA_TAG: &str = "weavon-cache-v1";

/// Magic bytes at the start of every `.wvc` cache entry.
const MAGIC: &[u8; 4] = b"WVC1";

/// Flag indicating an uncompressed payload.
const FLAG_RAW: u8 = 0;

/// Flag indicating a zlib-compressed payload (`flate2`).
const FLAG_ZLIB: u8 = 1;

/// Minimum payload length (in bytes) before applying zlib compression.
const COMPRESS_THRESHOLD: usize = 256;

/// Largest on-disk cache file read into memory (32 MiB).
pub const MAX_CACHE_ENTRY_BYTES: u64 = 32 * 1024 * 1024;

/// Largest decompressed payload accepted from a cache file (64 MiB), guarding
/// against zip bombs.
pub const MAX_DECOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;

/// Largest dependency file hashed during cache validation (32 MiB).
pub const MAX_DEP_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// Largest AST JSON nesting depth decoded from a cached AST entry.
const MAX_AST_JSON_DEPTH: usize = 4096;

/// Largest number of JSON values decoded from a single cached payload.
const MAX_CACHE_JSON_VALUES: usize = 4 << 20;

/// Header size: 4 (magic) + 4 (schema) + 1 (flags) + 8 (uncompressed len) + 64 (sha256 hex).
const HEADER_LEN: usize = 4 + 4 + 1 + 8 + 64;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Deterministic, length-prefixed SHA-256 key builder for content-addressed
/// cache entries.
#[derive(Debug, Clone)]
pub struct CacheKeyBuilder {
    buf: Vec<u8>,
}

impl CacheKeyBuilder {
    /// Starts a new cache key scoped to `namespace`, automatically mixing in
    /// [`WEAVON_VERSION`] and [`CACHE_SCHEMA_TAG`].
    #[must_use]
    pub fn new(namespace: &str) -> Self {
        let builder = Self {
            buf: Vec::with_capacity(256),
        };
        builder
            .field_str("weavon_version", WEAVON_VERSION)
            .field_str("cache_schema", CACHE_SCHEMA_TAG)
            .field_str("namespace", namespace)
    }

    /// Appends a length-prefixed named byte field.
    #[must_use]
    pub fn field(mut self, name: &str, value: &[u8]) -> Self {
        self.push_bytes(name.as_bytes());
        self.push_bytes(value);
        self
    }

    /// Appends a length-prefixed named UTF-8 string field.
    #[must_use]
    pub fn field_str(self, name: &str, value: &str) -> Self {
        self.field(name, value.as_bytes())
    }

    /// Appends a length-prefixed named `u64` field.
    #[must_use]
    pub fn field_u64(self, name: &str, value: u64) -> Self {
        self.field(name, &value.to_le_bytes())
    }

    /// Appends a length-prefixed named `bool` field.
    #[must_use]
    pub fn field_bool(self, name: &str, value: bool) -> Self {
        self.field(name, &[u8::from(value)])
    }

    /// Finishes the key and returns its 64-character lowercase hex SHA-256 digest.
    #[must_use]
    pub fn finish(self) -> String {
        sha256_hex(&self.buf)
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        self.buf
            .extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        self.buf.extend_from_slice(bytes);
    }
}

/// A file dependency and the SHA-256 digest of its contents at cache write time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepDigest {
    /// Path to the dependency file.
    pub path: String,
    /// Lowercase SHA-256 hex digest of the file's bytes.
    pub sha256: String,
}

impl DepDigest {
    /// Hashes a regular file at `path`. Returns `None` if the file does not
    /// exist, is not a regular file, exceeds `MAX_DEP_FILE_BYTES`, or cannot
    /// be read.
    pub fn from_path(path: impl AsRef<Path>) -> Option<Self> {
        let path = path.as_ref();
        let digest = hash_file_content(path)?;
        Some(Self {
            path: path.to_string_lossy().into_owned(),
            sha256: digest,
        })
    }

    /// Builds a dependency digest from bytes already read by the host during
    /// conversion, avoiding a second disk read and preventing TOCTOU races.
    /// Returns `None` if `bytes > MAX_DEP_FILE_BYTES` or `sha256` is not a
    /// valid 64-char hex digest.
    #[must_use]
    pub fn from_recorded(path: impl Into<String>, sha256: String, bytes: u64) -> Option<Self> {
        if bytes > MAX_DEP_FILE_BYTES || !is_valid_hex_key(&sha256) {
            return None;
        }
        Some(Self {
            path: path.into(),
            sha256,
        })
    }
}

/// Computes the SHA-256 hex digest of a regular file's contents.
///
/// Returns `None` if `path` is missing, not a regular file, larger than
/// `MAX_DEP_FILE_BYTES`, or unreadable. Reads are strictly bounded to
/// `MAX_DEP_FILE_BYTES + 1` bytes so a growing or special file cannot exhaust
/// memory.
pub fn hash_file_content(path: &Path) -> Option<String> {
    // Inspect symlink metadata first so named pipes/devices cannot block on
    // open() and symlinks cannot bypass include-root validation on cache hits.
    let sym_meta = std::fs::symlink_metadata(path).ok()?;
    if !sym_meta.file_type().is_file() || sym_meta.len() > MAX_DEP_FILE_BYTES {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_DEP_FILE_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_DEP_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_DEP_FILE_BYTES {
        return None;
    }
    Some(sha256_hex(&bytes))
}

/// Returns `true` when every recorded dependency still exists as a regular file
/// with identical SHA-256 content.
pub fn verify_deps(deps: &[DepDigest]) -> bool {
    deps.iter().all(|dep| {
        hash_file_content(Path::new(&dep.path)).is_some_and(|current| current == dep.sha256)
    })
}

/// A cached parsed (and optionally `x_include`-expanded) document AST along
/// with its recorded transitive dependencies.
#[derive(Debug, Clone)]
pub struct CachedAst {
    /// The parsed document tree.
    pub document: Pandoc,
    /// Files transitively included during `x_include` expansion.
    pub included_files: Vec<String>,
    /// Content digests of all dynamic/transitive dependencies to revalidate on load.
    pub deps: Vec<DepDigest>,
}

/// Hit and miss counters for a [`PersistentCache`] session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PersistentCacheStats {
    /// Parsed AST cache hits.
    pub ast_hits: u64,
    /// Parsed AST cache misses.
    pub ast_misses: u64,
    /// Rendered diagram cache hits.
    pub diagram_hits: u64,
    /// Rendered diagram cache misses.
    pub diagram_misses: u64,
    /// Cross-reference index cache hits.
    pub crossref_hits: u64,
    /// Cross-reference index cache misses.
    pub crossref_misses: u64,
}

impl PersistentCacheStats {
    /// Total hits across all artifact categories.
    #[must_use]
    pub fn total_hits(&self) -> u64 {
        self.ast_hits + self.diagram_hits + self.crossref_hits
    }

    /// Total misses across all artifact categories.
    #[must_use]
    pub fn total_misses(&self) -> u64 {
        self.ast_misses + self.diagram_misses + self.crossref_misses
    }

    /// Formats a human-readable summary line for `--verbose` output.
    #[must_use]
    pub fn summary_line(&self) -> String {
        format!(
            "Cache: {} hits / {} misses (ast: {}/{}, diagrams: {}/{}, crossref: {}/{})",
            self.total_hits(),
            self.total_misses(),
            self.ast_hits,
            self.ast_misses,
            self.diagram_hits,
            self.diagram_misses,
            self.crossref_hits,
            self.crossref_misses,
        )
    }

    /// Encodes the counters into a JSON writer object.
    pub fn write_json(&self, writer: &mut JsonWriter) {
        writer.object(|w| {
            w.field_u64("hits", self.total_hits())
                .field_u64("misses", self.total_misses())
                .field("ast", |w| {
                    w.object(|w| {
                        w.field_u64("hits", self.ast_hits)
                            .field_u64("misses", self.ast_misses);
                    });
                })
                .field("diagrams", |w| {
                    w.object(|w| {
                        w.field_u64("hits", self.diagram_hits)
                            .field_u64("misses", self.diagram_misses);
                    });
                })
                .field("crossref", |w| {
                    w.object(|w| {
                        w.field_u64("hits", self.crossref_hits)
                            .field_u64("misses", self.crossref_misses);
                    });
                });
        });
    }
}

/// Thread-safe, content-addressed persistent build cache rooted at a directory
/// (typically `.weavon-cache/`).
#[derive(Debug)]
pub struct PersistentCache {
    root: PathBuf,
    ast_hits: AtomicU64,
    ast_misses: AtomicU64,
    diagram_hits: AtomicU64,
    diagram_misses: AtomicU64,
    crossref_hits: AtomicU64,
    crossref_misses: AtomicU64,
}

impl PersistentCache {
    /// Opens a persistent cache rooted at `dir`.
    ///
    /// Returns `None` when `dir` is unsafe (empty, a filesystem root such as
    /// `/`, or contains control characters). The directory is created lazily on
    /// the first write so read-only or empty runs leave no files behind.
    pub fn open(dir: impl Into<PathBuf>) -> Option<Self> {
        let root = dir.into();
        if !is_safe_cache_dir(&root) {
            return None;
        }
        Some(Self {
            root,
            ast_hits: AtomicU64::new(0),
            ast_misses: AtomicU64::new(0),
            diagram_hits: AtomicU64::new(0),
            diagram_misses: AtomicU64::new(0),
            crossref_hits: AtomicU64::new(0),
            crossref_misses: AtomicU64::new(0),
        })
    }

    /// Returns the root directory of this persistent cache.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the hit/miss statistics accumulated by this cache handle.
    #[must_use]
    pub fn stats(&self) -> PersistentCacheStats {
        PersistentCacheStats {
            ast_hits: self.ast_hits.load(Ordering::Relaxed),
            ast_misses: self.ast_misses.load(Ordering::Relaxed),
            diagram_hits: self.diagram_hits.load(Ordering::Relaxed),
            diagram_misses: self.diagram_misses.load(Ordering::Relaxed),
            crossref_hits: self.crossref_hits.load(Ordering::Relaxed),
            crossref_misses: self.crossref_misses.load(Ordering::Relaxed),
        }
    }

    /// Looks up a cached parsed AST by content-addressed hex key.
    ///
    /// Revalidates the entry checksum, schema version, AST JSON syntax, and
    /// every recorded transitive dependency file digest before returning a hit.
    pub fn get_ast(&self, key: &str) -> Option<CachedAst> {
        let payload = match self.read_envelope("ast", key) {
            Some(bytes) => bytes,
            None => {
                self.ast_misses.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        };
        let Some(entry) = decode_ast_payload(&payload) else {
            self.ast_misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        if !verify_deps(&entry.deps) {
            self.ast_misses.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        self.ast_hits.fetch_add(1, Ordering::Relaxed);
        Some(entry)
    }

    /// Stores a parsed AST entry atomically under `key`.
    ///
    /// I/O errors are returned to the caller, who may ignore them when cache
    /// persistence is best-effort.
    pub fn put_ast(&self, key: &str, entry: &CachedAst) -> io::Result<()> {
        self.put_ast_borrowed(key, &entry.document, &entry.included_files, &entry.deps)
    }

    /// Stores a parsed AST entry atomically under `key` without cloning the
    /// [`Pandoc`] tree or dependency lists.
    pub fn put_ast_borrowed(
        &self,
        key: &str,
        document: &Pandoc,
        included_files: &[String],
        deps: &[DepDigest],
    ) -> io::Result<()> {
        let payload = encode_ast_parts(document, included_files, deps);
        self.write_envelope("ast", key, payload.as_bytes())
    }

    /// Looks up a cached rendered diagram SVG by content-addressed hex key and
    /// verifies that it passes `is_safe_svg` for
    /// `expected_ids`.
    pub fn get_diagram(&self, key: &str, expected_ids: &str) -> Option<String> {
        let payload = match self.read_envelope("diagrams", key) {
            Some(bytes) => bytes,
            None => {
                self.diagram_misses.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        };
        let Some(svg) = decode_diagram_payload(&payload, expected_ids) else {
            self.diagram_misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        if !crate::diagrams::is_safe_svg(&svg, expected_ids) {
            self.diagram_misses.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        self.diagram_hits.fetch_add(1, Ordering::Relaxed);
        Some(svg)
    }

    /// Stores a validated rendered diagram SVG atomically under `key`.
    pub fn put_diagram(&self, key: &str, expected_ids: &str, svg: &str) -> io::Result<()> {
        if !crate::diagrams::is_safe_svg(svg, expected_ids) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "refusing to cache unsafe diagram SVG",
            ));
        }
        let payload = encode_diagram_payload(expected_ids, svg);
        self.write_envelope("diagrams", key, payload.as_bytes())
    }

    /// Looks up a cached [`CrossrefIndex`] by content-addressed hex key and
    /// revalidates all recorded dependency digests.
    pub fn get_crossref(&self, key: &str) -> Option<CrossrefIndex> {
        let payload = match self.read_envelope("crossref", key) {
            Some(bytes) => bytes,
            None => {
                self.crossref_misses.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        };
        let Some((index, deps)) = decode_crossref_payload(&payload) else {
            self.crossref_misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        if !verify_deps(&deps) {
            self.crossref_misses.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        self.crossref_hits.fetch_add(1, Ordering::Relaxed);
        Some(index)
    }

    /// Stores a [`CrossrefIndex`] and its dependency digests atomically under `key`.
    pub fn put_crossref(
        &self,
        key: &str,
        index: &CrossrefIndex,
        deps: &[DepDigest],
    ) -> io::Result<()> {
        let payload = encode_crossref_payload(index, deps);
        self.write_envelope("crossref", key, payload.as_bytes())
    }

    fn entry_path(&self, namespace: &str, key: &str) -> Option<PathBuf> {
        if !is_valid_namespace(namespace) || !is_valid_hex_key(key) {
            return None;
        }
        Some(
            self.root
                .join(namespace)
                .join(weavon_ast::join_text!(key, ".wvc")),
        )
    }

    fn read_envelope(&self, namespace: &str, key: &str) -> Option<Vec<u8>> {
        let path = self.entry_path(namespace, key)?;
        // Reject symlinks or non-directories on cache root and namespace subdir.
        if !is_existing_regular_dir(&self.root) {
            return None;
        }
        let ns_dir = self.root.join(namespace);
        if !is_existing_regular_dir(&ns_dir) {
            return None;
        }
        // Reject symlinks, directories, FIFOs, and oversized files.
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if meta.file_type().is_symlink()
            || !meta.file_type().is_file()
            || meta.len() > MAX_CACHE_ENTRY_BYTES
        {
            return None;
        }
        let file = std::fs::File::open(&path).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut raw = Vec::new();
        file.take(MAX_CACHE_ENTRY_BYTES + 1)
            .read_to_end(&mut raw)
            .ok()?;
        if raw.len() as u64 > MAX_CACHE_ENTRY_BYTES {
            return None;
        }
        decode_envelope(&raw, namespace, key)
    }

    fn write_envelope(&self, namespace: &str, key: &str, payload: &[u8]) -> io::Result<()> {
        let Some(path) = self.entry_path(namespace, key) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid persistent cache namespace or key",
            ));
        };
        if payload.len() as u64 > MAX_DECOMPRESSED_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "cache payload exceeds maximum allowed size",
            ));
        }
        let encoded = encode_envelope(namespace, key, payload)?;
        if encoded.len() as u64 > MAX_CACHE_ENTRY_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "encoded cache entry exceeds maximum allowed size",
            ));
        }
        write_atomic_regular(&self.root, &path, &encoded)
    }
}

/// Validates that `key` is a 64-character lowercase hexadecimal SHA-256 digest.
#[must_use]
pub fn is_valid_hex_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_valid_namespace(namespace: &str) -> bool {
    weavon_ast::is_name!(namespace, "ast" | "diagrams" | "crossref")
}

/// Returns `true` when `dir` is a safe cache directory path (non-empty, not a
/// filesystem root, and free of control characters).
#[must_use]
pub fn is_safe_cache_dir(dir: &Path) -> bool {
    let text = dir.to_string_lossy();
    let trimmed = text.trim_end_matches(['/', '\\']);
    !trimmed.is_empty() && !trimmed.ends_with(':') && !text.chars().any(char::is_control)
}

fn envelope_checksum(namespace: &str, key: &str, uncompressed_len: u64, payload: &[u8]) -> String {
    let mut material =
        Vec::with_capacity(MAGIC.len() + 4 + namespace.len() + key.len() + 8 + payload.len() + 16);
    material.extend_from_slice(MAGIC);
    material.extend_from_slice(&CACHE_SCHEMA_VERSION.to_le_bytes());
    material.extend_from_slice(&(namespace.len() as u64).to_le_bytes());
    material.extend_from_slice(namespace.as_bytes());
    material.extend_from_slice(key.as_bytes());
    material.extend_from_slice(&uncompressed_len.to_le_bytes());
    material.extend_from_slice(payload);
    sha256_hex(&material)
}

fn encode_envelope(namespace: &str, key: &str, payload: &[u8]) -> io::Result<Vec<u8>> {
    let uncompressed_len = payload.len() as u64;
    let checksum = envelope_checksum(namespace, key, uncompressed_len, payload);
    let (flags, body) = if payload.len() >= COMPRESS_THRESHOLD {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(payload)?;
        let compressed = encoder.finish()?;
        if compressed.len() < payload.len() {
            (FLAG_ZLIB, compressed)
        } else {
            (FLAG_RAW, payload.to_vec())
        }
    } else {
        (FLAG_RAW, payload.to_vec())
    };
    let mut out = Vec::with_capacity(HEADER_LEN + body.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&CACHE_SCHEMA_VERSION.to_le_bytes());
    out.push(flags);
    out.extend_from_slice(&uncompressed_len.to_le_bytes());
    out.extend_from_slice(checksum.as_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

fn decode_envelope(raw: &[u8], namespace: &str, key: &str) -> Option<Vec<u8>> {
    if raw.len() < HEADER_LEN || &raw[..4] != MAGIC {
        return None;
    }
    let schema = u32::from_le_bytes(raw[4..8].try_into().ok()?);
    if schema != CACHE_SCHEMA_VERSION {
        return None;
    }
    let flags = raw[8];
    let uncompressed_len = u64::from_le_bytes(raw[9..17].try_into().ok()?);
    if uncompressed_len > MAX_DECOMPRESSED_BYTES {
        return None;
    }
    let stored_checksum = std::str::from_utf8(&raw[17..81]).ok()?;
    let body = raw.at(HEADER_LEN..);
    let payload = match flags {
        FLAG_RAW => {
            if body.len() as u64 != uncompressed_len {
                return None;
            }
            body.to_vec()
        }
        FLAG_ZLIB => {
            let mut decoder = ZlibDecoder::new(body);
            let mut out = Vec::new();
            decoder
                .by_ref()
                .take(uncompressed_len.saturating_add(1))
                .read_to_end(&mut out)
                .ok()?;
            if out.len() as u64 != uncompressed_len {
                return None;
            }
            out
        }
        _ => return None,
    };
    let expected = envelope_checksum(namespace, key, uncompressed_len, &payload);
    if stored_checksum != expected {
        return None;
    }
    Some(payload)
}

fn is_existing_regular_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_dir())
}

/// Writes `bytes` atomically to `path` via a unique sibling temp file and
/// rename, refusing to follow symlinks at `root`, the parent directory, or
/// `path`.
fn write_atomic_regular(root: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(root)
        && (meta.file_type().is_symlink() || !meta.file_type().is_dir())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            weavon_ast::join_text!(root.display(), ": cache root is not a regular directory"),
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "cache entry has no parent"))?;
    if let Ok(meta) = std::fs::symlink_metadata(parent)
        && (meta.file_type().is_symlink() || !meta.file_type().is_dir())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            weavon_ast::join_text!(
                parent.display(),
                ": cache directory is not a regular directory"
            ),
        ));
    }
    std::fs::create_dir_all(root)?;
    if !is_existing_regular_dir(root) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            weavon_ast::join_text!(root.display(), ": cache root is not a regular directory"),
        ));
    }
    std::fs::create_dir_all(parent)?;
    if !is_existing_regular_dir(parent) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            weavon_ast::join_text!(
                parent.display(),
                ": cache directory is not a regular directory"
            ),
        ));
    }
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && (meta.file_type().is_symlink() || !meta.file_type().is_file())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            weavon_ast::join_text!(path.display(), ": cache entry is not a regular file"),
        ));
    }
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("entry");
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{file_name}.{}-{seq}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    drop(file);
    if let Err(err) = std::fs::rename(&tmp, path) {
        #[cfg(windows)]
        {
            if path.is_file()
                && std::fs::remove_file(path).is_ok()
                && std::fs::rename(&tmp, path).is_ok()
            {
                return Ok(());
            }
        }
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn encode_deps(writer: &mut JsonWriter, deps: &[DepDigest]) {
    writer.array(|w| {
        for dep in deps {
            w.item(|w| {
                w.object(|w| {
                    w.field_str("path", &dep.path)
                        .field_str("sha256", &dep.sha256);
                });
            });
        }
    });
}

fn decode_deps(value: weavon_ast::json::JsonValue<'_>) -> Option<Vec<DepDigest>> {
    if !value.is_array() {
        return None;
    }
    let mut deps = Vec::new();
    for item in value.items() {
        let path = item.lookup("path")?.as_str()?.to_owned();
        let sha256 = item.lookup("sha256")?.as_str()?.to_owned();
        if !is_valid_hex_key(&sha256) {
            return None;
        }
        deps.push(DepDigest { path, sha256 });
    }
    Some(deps)
}

fn encode_ast_parts(document: &Pandoc, included_files: &[String], deps: &[DepDigest]) -> String {
    let doc_json = to_json(document);
    let mut writer = JsonWriter::new();
    writer.object(|w| {
        w.field_u64("v", u64::from(CACHE_SCHEMA_VERSION))
            .field("included_files", |w| {
                w.array(|w| {
                    for file in included_files {
                        w.item_str(file);
                    }
                });
            })
            .field("deps", |w| encode_deps(w, deps))
            .field_raw("doc", &doc_json);
    });
    writer.into_string()
}

fn decode_ast_payload(payload: &[u8]) -> Option<CachedAst> {
    let tape = JsonTape::parse_with_max_values(payload, MAX_CACHE_JSON_VALUES).ok()?;
    let root = tape.root();
    if root.lookup("v")?.as_u64()? != u64::from(CACHE_SCHEMA_VERSION) {
        return None;
    }
    let included_val = root.lookup("included_files")?;
    if !included_val.is_array() {
        return None;
    }
    let mut included_files = Vec::new();
    for item in included_val.items() {
        included_files.push(item.as_str()?.to_owned());
    }
    let deps = decode_deps(root.lookup("deps")?)?;
    let doc_val = root.lookup("doc")?;
    let doc_json = doc_val.to_compact_json();
    let document = from_json_with_limit(&doc_json, MAX_AST_JSON_DEPTH).ok()?;
    Some(CachedAst {
        document,
        included_files,
        deps,
    })
}

fn encode_diagram_payload(ids: &str, svg: &str) -> String {
    let mut writer = JsonWriter::new();
    writer.object(|w| {
        w.field_u64("v", u64::from(CACHE_SCHEMA_VERSION))
            .field_str("ids", ids)
            .field_str("svg", svg);
    });
    writer.into_string()
}

fn decode_diagram_payload(payload: &[u8], expected_ids: &str) -> Option<String> {
    let tape = JsonTape::parse_with_max_values(payload, MAX_CACHE_JSON_VALUES).ok()?;
    let root = tape.root();
    if root.lookup("v")?.as_u64()? != u64::from(CACHE_SCHEMA_VERSION) {
        return None;
    }
    if root.lookup("ids")?.as_str()? != expected_ids {
        return None;
    }
    Some(root.lookup("svg")?.as_str()?.to_owned())
}

fn encode_crossref_payload(index: &CrossrefIndex, deps: &[DepDigest]) -> String {
    let mut writer = JsonWriter::new();
    writer.object(|w| {
        w.field_u64("v", u64::from(CACHE_SCHEMA_VERSION))
            .field("deps", |w| encode_deps(w, deps))
            .field_u64("figures", index.figures as u64)
            .field_u64("tables", index.tables as u64)
            .field_u64("equations", index.equations as u64)
            .field_u64("listings", index.listings as u64)
            .field_u64("sections", index.sections as u64)
            .field("labels", |w| {
                w.array(|w| {
                    for (id, entry) in &index.labels {
                        w.item(|w| {
                            w.object(|w| {
                                w.field_str("id", id)
                                    .field_str("kind", entry.kind.as_prefix())
                                    .field_str("number", &entry.number)
                                    .field_str("title", &entry.title);
                            });
                        });
                    }
                });
            });
    });
    writer.into_string()
}

fn decode_crossref_payload(payload: &[u8]) -> Option<(CrossrefIndex, Vec<DepDigest>)> {
    let tape = JsonTape::parse_with_max_values(payload, MAX_CACHE_JSON_VALUES).ok()?;
    let root = tape.root();
    if root.lookup("v")?.as_u64()? != u64::from(CACHE_SCHEMA_VERSION) {
        return None;
    }
    let deps = decode_deps(root.lookup("deps")?)?;
    let figures = usize::try_from(root.lookup("figures")?.as_u64()?).ok()?;
    let tables = usize::try_from(root.lookup("tables")?.as_u64()?).ok()?;
    let equations = usize::try_from(root.lookup("equations")?.as_u64()?).ok()?;
    let listings = usize::try_from(root.lookup("listings")?.as_u64()?).ok()?;
    let sections = usize::try_from(root.lookup("sections")?.as_u64()?).ok()?;
    let labels_val = root.lookup("labels")?;
    if !labels_val.is_array() {
        return None;
    }
    let mut labels = std::collections::BTreeMap::new();
    for item in labels_val.items() {
        let id = item.lookup("id")?.as_str()?.to_owned();
        let kind = CrossrefKind::from_prefix(item.lookup("kind")?.as_str()?)?;
        let number = item.lookup("number")?.as_str()?.to_owned();
        let title = item.lookup("title")?.as_str()?.to_owned();
        labels.insert(
            id,
            CrossrefEntry {
                kind,
                number,
                title,
            },
        );
    }
    Some((
        CrossrefIndex {
            labels,
            figures,
            tables,
            equations,
            listings,
            sections,
        },
        deps,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_ast::{Block, Inline};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "weavon-persistent-cache-{tag}-{}-{}",
                std::process::id(),
                TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn key_builder_separates_fields_deterministically() {
        let a = CacheKeyBuilder::new("ast")
            .field_str("x", "ab")
            .field_str("y", "c")
            .finish();
        let b = CacheKeyBuilder::new("ast")
            .field_str("x", "a")
            .field_str("y", "bc")
            .finish();
        assert_ne!(a, b);
        assert!(is_valid_hex_key(&a));
        let a2 = CacheKeyBuilder::new("ast")
            .field_str("x", "ab")
            .field_str("y", "c")
            .finish();
        assert_eq!(a, a2);
    }

    #[test]
    fn ast_roundtrip_and_dep_invalidation() {
        let temp = TempDir::new("ast-roundtrip");
        let dep_file = temp.0.join("inc.md");
        std::fs::write(&dep_file, "included v1\n").unwrap();
        let dep = DepDigest::from_path(&dep_file).unwrap();

        let cache = PersistentCache::open(temp.0.join(DEFAULT_CACHE_DIR)).unwrap();
        let key = CacheKeyBuilder::new("ast")
            .field_str("src", "# Hello\n")
            .finish();

        // Cold miss
        assert!(cache.get_ast(&key).is_none());
        assert_eq!(cache.stats().ast_misses, 1);

        let doc = Pandoc {
            blocks: vec![Block::Para(vec![Inline::Str("Hello".into())])],
            ..Pandoc::default()
        };
        let entry = CachedAst {
            document: doc.clone(),
            included_files: vec![dep_file.to_string_lossy().into_owned()],
            deps: vec![dep],
        };
        cache.put_ast(&key, &entry).unwrap();

        // Warm hit across a fresh PersistentCache handle
        let cache2 = PersistentCache::open(temp.0.join(DEFAULT_CACHE_DIR)).unwrap();
        let loaded = cache2.get_ast(&key).unwrap();
        assert_eq!(loaded.document, doc);
        assert_eq!(loaded.included_files, entry.included_files);
        assert_eq!(cache2.stats().ast_hits, 1);

        // Mutating the transitive dependency invalidates the entry
        std::fs::write(&dep_file, "included v2\n").unwrap();
        assert!(cache2.get_ast(&key).is_none());
        assert_eq!(cache2.stats().ast_misses, 1);
    }

    #[test]
    fn corrupted_or_version_mismatched_cache_files_miss_cleanly() {
        let temp = TempDir::new("corrupt");
        let cache_dir = temp.0.join(DEFAULT_CACHE_DIR);
        let cache = PersistentCache::open(&cache_dir).unwrap();
        let key = CacheKeyBuilder::new("ast").field_str("s", "x").finish();

        let doc = Pandoc {
            blocks: vec![Block::Para(vec![Inline::Str("OK".into())])],
            ..Pandoc::default()
        };
        cache
            .put_ast(
                &key,
                &CachedAst {
                    document: doc.clone(),
                    included_files: vec![],
                    deps: vec![],
                },
            )
            .unwrap();

        let file_path = cache_dir.join("ast").join(format!("{key}.wvc"));
        assert!(file_path.is_file());

        // Flip a byte inside the stored file
        let mut bytes = std::fs::read(&file_path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        std::fs::write(&file_path, &bytes).unwrap();
        assert!(cache.get_ast(&key).is_none());

        // Truncated file
        std::fs::write(&file_path, b"WVC1\x01").unwrap();
        assert!(cache.get_ast(&key).is_none());

        // Wrong schema version
        let mut bad_ver = encode_envelope("ast", &key, b"{}").unwrap();
        bad_ver[4..8].copy_from_slice(&99u32.to_le_bytes());
        std::fs::write(&file_path, &bad_ver).unwrap();
        assert!(cache.get_ast(&key).is_none());

        // Recovery via atomic overwrite works cleanly
        cache
            .put_ast(
                &key,
                &CachedAst {
                    document: doc.clone(),
                    included_files: vec![],
                    deps: vec![],
                },
            )
            .unwrap();
        assert_eq!(cache.get_ast(&key).unwrap().document, doc);
    }

    #[test]
    fn path_traversal_keys_and_unsafe_dirs_are_rejected() {
        let temp = TempDir::new("security");
        assert!(PersistentCache::open("/").is_none());
        assert!(PersistentCache::open("").is_none());
        let cache = PersistentCache::open(temp.0.join(DEFAULT_CACHE_DIR)).unwrap();
        assert!(cache.get_ast("../escape").is_none());
        assert!(
            cache
                .put_ast(
                    "../escape",
                    &CachedAst {
                        document: Pandoc::default(),
                        included_files: vec![],
                        deps: vec![],
                    }
                )
                .is_err()
        );
    }

    #[test]
    fn diagram_and_crossref_cache_roundtrip_and_validate() {
        let temp = TempDir::new("diag-xref");
        let cache = PersistentCache::open(temp.0.join(DEFAULT_CACHE_DIR)).unwrap();
        let dkey = CacheKeyBuilder::new("diagrams")
            .field_str("src", "flowchart LR\nA-->B")
            .finish();
        let opts = crate::diagrams::DiagramOptions::default();
        let svg =
            crate::diagrams::render_diagram_svg("mermaid", "flowchart LR\nA-->B", &opts).unwrap();
        let diag_ids = crate::diagrams::diagram_ids("mermaid", "flowchart LR\nA-->B", &opts);
        cache.put_diagram(&dkey, &diag_ids, &svg).unwrap();
        assert_eq!(
            cache.get_diagram(&dkey, &diag_ids).as_deref(),
            Some(svg.as_str())
        );
        // Refuses tampered / script-bearing SVG
        assert!(
            cache
                .put_diagram(&dkey, &diag_ids, "<svg><script>alert(1)</script></svg>")
                .is_err()
        );

        let mut index = CrossrefIndex {
            figures: 1,
            ..CrossrefIndex::default()
        };
        index.labels.insert(
            "fig:plot".to_owned(),
            CrossrefEntry {
                kind: CrossrefKind::Figure,
                number: "1".to_owned(),
                title: String::new(),
            },
        );
        let xkey = CacheKeyBuilder::new("crossref")
            .field_str("doc", "sample")
            .finish();
        cache.put_crossref(&xkey, &index, &[]).unwrap();
        assert_eq!(cache.get_crossref(&xkey), Some(index));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_cache_root_and_namespace_dirs_are_rejected_on_read_and_write() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new("symlinks");
        let real_target = temp.0.join("real-target");
        std::fs::create_dir_all(&real_target).unwrap();

        let key = CacheKeyBuilder::new("ast").field_str("k", "v").finish();
        let entry = CachedAst {
            document: Pandoc::default(),
            included_files: vec![],
            deps: vec![],
        };

        // Populate a valid cache entry inside `real_target/ast/<key>.wvc`.
        let legit = PersistentCache::open(&real_target).unwrap();
        legit.put_ast(&key, &entry).unwrap();
        assert!(legit.get_ast(&key).is_some());

        // 1. Symlinked cache root MUST be rejected on both read and write.
        let link_root = temp.0.join("linked-cache");
        symlink(&real_target, &link_root).unwrap();
        let linked_root_cache = PersistentCache::open(&link_root).unwrap();
        assert!(linked_root_cache.get_ast(&key).is_none());
        assert!(linked_root_cache.put_ast(&key, &entry).is_err());

        // 2. Symlinked namespace directory (`ast`) MUST be rejected on both read and write.
        let root_with_linked_ns = temp.0.join("cache-with-linked-ns");
        std::fs::create_dir_all(&root_with_linked_ns).unwrap();
        symlink(real_target.join("ast"), root_with_linked_ns.join("ast")).unwrap();
        let linked_ns_cache = PersistentCache::open(&root_with_linked_ns).unwrap();
        assert!(linked_ns_cache.get_ast(&key).is_none());
        assert!(linked_ns_cache.put_ast(&key, &entry).is_err());
    }
}
