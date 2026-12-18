//! Shared file state for parallel batch builds (ADR 32).
//!
//! A [`BatchCache`] keeps the files that many conversions of one batch read:
//! templates, CSL styles, bibliographies, style sheets and `weavon.yaml`.
//! The worker threads share one cache behind an [`Arc`]. Each entry is
//! immutable and has a [`FileKey`]: the normalized path, the modification
//! time and the length of the file. A changed file gets a new key, so a
//! stale entry is never returned.
//!
//! [`CachedHost`] puts the cache in front of a host for the file reads of a
//! conversion. It keeps the bytes of a file version from its second read
//! only, so the batch inputs, which each worker reads one time, do not fill
//! the memory.
//!
//! The cache keeps regular files only. All entries together hold at most
//! [`MAX_CACHED_TOTAL_BYTES`] bytes, and the entry tables have fixed
//! limits. After a limit, the cache reads each new file version each time.

use weavon_core::shared::IntoText;
mod cached_host;
pub use cached_host::CachedHost;

pub mod persistent;

pub use persistent::{
    CACHE_SCHEMA_TAG, CACHE_SCHEMA_VERSION, CacheKeyBuilder, CachedAst, DEFAULT_CACHE_DIR,
    DepDigest, MAX_CACHE_ENTRY_BYTES, MAX_DECOMPRESSED_BYTES, PersistentCache,
    PersistentCacheStats, hash_file_content, is_safe_cache_dir, is_valid_hex_key, verify_deps,
};

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::SystemTime;

use weavon_core::shared::sha256_hex;
use weavon_core::templates::{CompileError, Template};
use weavon_core::{Context, Diagnostic, Error, LogMessage, Result};

use cached_host::{file_too_large, read_file_bounded};

/// The largest file that the cache keeps. A larger file is read each time.
pub const MAX_CACHED_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// The default largest number of bytes that all byte entries of a cache
/// hold together. See [`BatchCache::with_budget`].
pub const MAX_CACHED_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

/// The largest number of file versions that the cache records as read one
/// time.
pub const MAX_SEEN_ENTRIES: usize = 100_000;

/// The largest number of parsed values that the cache keeps.
pub const MAX_PARSED_ENTRIES: usize = 10_000;

/// The identity of one version of a file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileKey {
    /// The canonical path, or the absolute path with no `.` or `..` parts
    /// when the file system cannot give the canonical path.
    pub path: PathBuf,
    /// The time of the last change of the contents.
    pub modified: Option<SystemTime>,
    /// The length in bytes.
    pub len: u64,
}

impl FileKey {
    /// Reads the key of the regular file at `path` from the file system.
    ///
    /// # Errors
    ///
    /// A missing file or a file that the program cannot read gives the
    /// error of [`std::fs::metadata`]. A path that is not a regular file,
    /// such as a folder, a FIFO or a device, gives an error of the kind
    /// [`io::ErrorKind::InvalidInput`], because its length does not limit
    /// its contents.
    pub fn of(path: impl AsRef<Path>) -> io::Result<FileKey> {
        let path = path.as_ref();
        let metadata = std::fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                weavon_ast::join_text!(path.display(), ": not a regular file"),
            ));
        }
        Ok(FileKey {
            path: std::fs::canonicalize(path).unwrap_or_else(|_| normalize(path)),
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })
    }
}

/// Returns an absolute path with no `.` or `..` parts.
fn normalize(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The counters of a [`BatchCache`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BatchCacheStats {
    /// The lookups that found an entry.
    pub hits: u64,
    /// The lookups that read or parsed a file.
    pub misses: u64,
    /// The entries that the cache holds now.
    pub entries: u64,
}

type Parsed = Arc<dyn Any + Send + Sync>;

/// A parsed value with the messages and diagnostics of its parse.
struct Reported<T> {
    value: Arc<T>,
    messages: Vec<LogMessage>,
    diagnostics: Vec<Diagnostic>,
}

/// Cache key for a parsed file value: file identity, Rust result type, and
/// parse settings (such as bibliography format or nesting depth limit).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ParsedKey {
    file: FileKey,
    ty: TypeId,
    settings: String,
}

/// Cache key for a compiled template identified by name/path, content digest,
/// and nesting limit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TemplateDigestKey {
    name: String,
    digest: String,
    max_depth: usize,
}

/// Unified cache key sharing one `HashMap` monomorphization across `BatchCache`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CacheKey {
    Bytes(FileKey),
    Seen(FileKey),
    Parsed(ParsedKey),
    Template(TemplateDigestKey),
}

/// The single-flight lock of one template key, and the number of callers
/// that use it. The count changes only under the lock of the gate list.
struct TemplateGate {
    key: CacheKey,
    lock: Arc<Mutex<()>>,
    users: usize,
}

enum CacheVal {
    Bytes(Arc<[u8]>),
    Seen,
    Parsed(Parsed),
}

/// Immutable parsed files, shared by the worker threads of a batch.
pub struct BatchCache {
    entries: RwLock<HashMap<CacheKey, CacheVal>>,
    /// Per-key gates preventing duplicate concurrent template compilations.
    template_gates: Mutex<Vec<TemplateGate>>,
    seen_count: AtomicUsize,
    parsed_count: AtomicUsize,
    template_count: AtomicUsize,
    hits: AtomicU64,
    misses: AtomicU64,
    /// The bytes that the entries of `bytes` hold together.
    cached_bytes: AtomicU64,
    /// The largest value of `cached_bytes`.
    budget: u64,
}

impl Default for BatchCache {
    fn default() -> Self {
        BatchCache {
            entries: RwLock::default(),
            template_gates: Mutex::default(),
            seen_count: AtomicUsize::default(),
            parsed_count: AtomicUsize::default(),
            template_count: AtomicUsize::default(),
            hits: AtomicU64::default(),
            misses: AtomicU64::default(),
            cached_bytes: AtomicU64::default(),
            budget: MAX_CACHED_TOTAL_BYTES,
        }
    }
}

impl std::fmt::Debug for BatchCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatchCache")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl BatchCache {
    /// Makes an empty cache to share between threads. Its byte entries
    /// hold at most [`MAX_CACHED_TOTAL_BYTES`] bytes together.
    pub fn new() -> Arc<Self> {
        Arc::new(BatchCache::default())
    }

    /// Makes an empty cache whose byte entries hold at most
    /// `max_total_bytes` bytes together.
    pub fn with_budget(max_total_bytes: u64) -> Arc<Self> {
        Arc::new(BatchCache {
            budget: max_total_bytes,
            ..BatchCache::default()
        })
    }

    /// Takes `len` bytes from the budget. Returns `false`, and takes
    /// nothing, when the budget has fewer bytes.
    fn reserve(&self, len: u64) -> bool {
        let mut used = self.cached_bytes.load(Ordering::Relaxed);
        loop {
            let Some(total) = used.checked_add(len).filter(|total| *total <= self.budget) else {
                return false;
            };
            match self.cached_bytes.compare_exchange_weak(
                used,
                total,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(now) => used = now,
            }
        }
    }

    /// Records the first read of a file version. Returns `false` when the
    /// cache saw the version before. When the table is full, each version
    /// counts as a first read.
    fn first_read(&self, key: FileKey) -> bool {
        let slot = CacheKey::Seen(key);
        let mut map = write(&self.entries);
        if map.contains_key(&slot) {
            return false;
        }
        if self.seen_count.load(Ordering::Relaxed) < MAX_SEEN_ENTRIES {
            map.insert(slot, CacheVal::Seen);
            self.seen_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    /// Keeps a parsed value while the table has space.
    fn keep_parsed(&self, slot: ParsedKey, value: Parsed) {
        let mut map = write(&self.entries);
        match map.entry(CacheKey::Parsed(slot)) {
            Entry::Occupied(mut entry) => {
                entry.insert(CacheVal::Parsed(value));
            }
            Entry::Vacant(entry) => {
                if self.parsed_count.load(Ordering::Relaxed) < MAX_PARSED_ENTRIES {
                    entry.insert(CacheVal::Parsed(value));
                    self.parsed_count.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    fn get_parsed_arc<T: Any + Send + Sync>(&self, key: &CacheKey) -> Option<Arc<T>> {
        if let Some(CacheVal::Parsed(value)) = read(&self.entries).get(key) {
            value.clone().downcast::<T>().ok()
        } else {
            None
        }
    }

    /// Runs `f` under a per-key single-flight lock so concurrent cache misses
    /// for the same template key compile at most once, while distinct keys
    /// compile in parallel.
    fn with_template_gate<R>(&self, key: CacheKey, f: impl FnOnce() -> R) -> R {
        struct Leave<'a> {
            gates: &'a Mutex<Vec<TemplateGate>>,
            key: CacheKey,
        }
        impl Drop for Leave<'_> {
            fn drop(&mut self) {
                let mut list = lock(self.gates);
                if let Some(pos) = list.iter().position(|gate| gate.key == self.key) {
                    list[pos].users -= 1;
                    if list[pos].users == 0 {
                        list.swap_remove(pos);
                    }
                }
            }
        }
        let gate = {
            let mut list = lock(&self.template_gates);
            if let Some(gate) = list.iter_mut().find(|gate| gate.key == key) {
                gate.users += 1;
                Arc::clone(&gate.lock)
            } else {
                let gate = Arc::new(Mutex::new(()));
                list.push(TemplateGate {
                    key: key.clone(),
                    lock: Arc::clone(&gate),
                    users: 1,
                });
                gate
            }
        };
        let _leave = Leave {
            gates: &self.template_gates,
            key,
        };
        let _guard = lock(&gate);
        f()
    }

    /// Returns the bytes of a file. The first call for a file version
    /// reads the file, and the next calls share the bytes.
    ///
    /// # Errors
    ///
    /// A file that the program cannot read gives the I/O error.
    pub fn get_or_load_bytes(&self, path: impl AsRef<Path>) -> io::Result<Arc<[u8]>> {
        self.get_or_load_bytes_bounded(path.as_ref(), None)
    }

    fn get_or_load_bytes_bounded(
        &self,
        path: &Path,
        max_bytes: Option<usize>,
    ) -> io::Result<Arc<[u8]>> {
        let key = FileKey::of(path)?;
        if let Some(max) = max_bytes
            && key.len > max as u64
        {
            return Err(file_too_large(path, max));
        }
        let slot = CacheKey::Bytes(key.clone());
        if let Some(CacheVal::Bytes(bytes)) = read(&self.entries).get(&slot) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            if let Some(max) = max_bytes
                && bytes.len() > max
            {
                return Err(file_too_large(path, max));
            }
            return Ok(bytes.clone());
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        let bytes: Arc<[u8]> = read_file_bounded(path, max_bytes)?.into();
        if key.len <= MAX_CACHED_FILE_BYTES && bytes.len() as u64 == key.len {
            let mut cached = write(&self.entries);
            if !cached.contains_key(&slot) && self.reserve(key.len) {
                cached.insert(slot, CacheVal::Bytes(bytes.clone()));
            }
        }
        Ok(bytes)
    }

    /// Returns the bytes of a file, as [`BatchCache::get_or_load_bytes`]
    /// does, but keeps a file version only from its second read. A file
    /// that the batch reads one time, such as an input, stays out of the
    /// cache.
    ///
    /// # Errors
    ///
    /// A file that the program cannot read gives the I/O error.
    pub fn read_shared(&self, path: impl AsRef<Path>) -> io::Result<Arc<[u8]>> {
        self.read_shared_bounded(path.as_ref(), None)
    }

    fn read_shared_bounded(&self, path: &Path, max_bytes: Option<usize>) -> io::Result<Arc<[u8]>> {
        let key = FileKey::of(path)?;
        if let Some(max) = max_bytes
            && key.len > max as u64
        {
            return Err(file_too_large(path, max));
        }
        let slot = CacheKey::Bytes(key.clone());
        if !read(&self.entries).contains_key(&slot) && self.first_read(key) {
            self.misses.fetch_add(1, Ordering::Relaxed);
            return Ok(read_file_bounded(path, max_bytes)?.into());
        }
        self.get_or_load_bytes_bounded(path, max_bytes)
    }

    /// Returns the value that `parse` makes from the bytes of a file. The
    /// first call for a file version and a value type runs `parse`, and the
    /// next calls share the value. An error is not kept.
    ///
    /// # Errors
    ///
    /// A file that the program cannot read gives [`Error::Io`]. The error
    /// of `parse` is returned as it is.
    pub fn get_or_parse<T, F>(&self, path: impl AsRef<Path>, parse: F) -> Result<Arc<T>>
    where
        T: Any + Send + Sync,
        F: FnOnce(&[u8]) -> Result<T>,
    {
        self.get_or_parse_keyed(path, "", parse)
    }

    /// Returns the value that `parse` makes from the bytes of a file, keyed by
    /// file identity, result type `T`, and `settings` (for example format or
    /// parser options).
    ///
    /// # Errors
    ///
    /// As for [`BatchCache::get_or_parse`].
    pub fn get_or_parse_keyed<T, F>(
        &self,
        path: impl AsRef<Path>,
        settings: &str,
        parse: F,
    ) -> Result<Arc<T>>
    where
        T: Any + Send + Sync,
        F: FnOnce(&[u8]) -> Result<T>,
    {
        let path = path.as_ref();
        let name = path.to_string_lossy();
        let key = FileKey::of(path).map_err(|error| io_error(&name, &error))?;
        let slot = ParsedKey {
            file: key,
            ty: TypeId::of::<T>(),
            settings: settings.to_owned(),
        };
        if let Some(value) = self.get_parsed_arc::<T>(&CacheKey::Parsed(slot.clone())) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(value);
        }
        let bytes = self
            .get_or_load_bytes(path)
            .map_err(|error| io_error(&name, &error))?;
        self.misses.fetch_add(1, Ordering::Relaxed);
        let value = Arc::new(parse(&bytes)?);
        self.keep_parsed(slot, value.clone());
        Ok(value)
    }

    /// Returns the value that `parse` makes from the bytes of a file, as
    /// [`BatchCache::get_or_parse`] does. The cache keeps the messages and
    /// the diagnostics that `parse` adds to its context with the value. A
    /// later call adds them to its own context again, so each conversion
    /// gets the warnings of a file.
    ///
    /// # Errors
    ///
    /// As for [`BatchCache::get_or_parse`].
    pub fn get_or_parse_with_context<T, F>(
        &self,
        path: impl AsRef<Path>,
        context: &mut Context,
        parse: F,
    ) -> Result<Arc<T>>
    where
        T: Any + Send + Sync,
        F: FnOnce(&[u8], &mut Context) -> Result<T>,
    {
        self.get_or_parse_keyed_with_context(path, "", context, parse)
    }

    /// Like [`BatchCache::get_or_parse_with_context`], but includes `settings`
    /// in the cache key so parses with different formats or options never
    /// collide.
    ///
    /// # Errors
    ///
    /// As for [`BatchCache::get_or_parse`].
    pub fn get_or_parse_keyed_with_context<T, F>(
        &self,
        path: impl AsRef<Path>,
        settings: &str,
        context: &mut Context,
        parse: F,
    ) -> Result<Arc<T>>
    where
        T: Any + Send + Sync,
        F: FnOnce(&[u8], &mut Context) -> Result<T>,
    {
        let mut fresh = false;
        let entry = self.get_or_parse_keyed(path, settings, |bytes| {
            fresh = true;
            let first_diagnostic = context.diagnostics().len();
            context.hold_messages();
            let value = parse(bytes, context);
            let messages = context.release_messages();
            match value {
                Ok(value) => Ok(Reported {
                    value: Arc::new(value),
                    messages,
                    diagnostics: context
                        .diagnostics()
                        .get(first_diagnostic..)
                        .unwrap_or_default()
                        .to_vec(),
                }),
                Err(error) => {
                    for message in messages {
                        context.report(message);
                    }
                    Err(error)
                }
            }
        })?;
        for message in &entry.messages {
            context.report(message.clone());
        }
        // The first parse added its diagnostics to the context already.
        if !fresh {
            for diagnostic in &entry.diagnostics {
                context.emit_diagnostic(diagnostic.clone());
            }
        }
        Ok(Arc::clone(&entry.value))
    }

    /// Returns the compiled template of a template file.
    ///
    /// The text loses a byte order mark and each carriage return, as in
    /// Pandoc. `load` gives the text of each partial. The cache keeps a
    /// template with no partial only, because the key does not cover the
    /// partial files. Concurrent misses for the same key share a single
    /// compilation.
    ///
    /// # Errors
    ///
    /// A file that the program cannot read gives [`Error::Io`]. A syntax
    /// error or a template that is nested too deeply gives
    /// [`Error::Template`]. The error of `load` is returned as it is.
    pub fn get_or_compile_template(
        &self,
        path: &str,
        max_depth: usize,
        load: &mut dyn FnMut(&str) -> Result<String>,
    ) -> Result<Arc<Template>> {
        let key = FileKey::of(path).map_err(|error| io_error(path, &error))?;
        let slot = ParsedKey {
            file: key,
            ty: TypeId::of::<Template>(),
            settings: weavon_ast::join_text!("tpl:depth=", max_depth),
        };
        let cache_key = CacheKey::Parsed(slot.clone());
        if let Some(template) = self.get_parsed_arc::<Template>(&cache_key) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(template);
        }
        self.with_template_gate(cache_key.clone(), || {
            if let Some(template) = self.get_parsed_arc::<Template>(&cache_key) {
                self.hits.fetch_add(1, Ordering::Relaxed);
                return Ok(template);
            }
            let bytes = self
                .get_or_load_bytes(path)
                .map_err(|error| io_error(path, &error))?;
            self.misses.fetch_add(1, Ordering::Relaxed);
            let text = clean_template_text(&String::from_utf8_lossy(&bytes));
            let mut partials = 0usize;
            let mut counting = |name: &str| {
                partials += 1;
                load(name)
            };
            let template = Arc::new(compile_template(path, &text, max_depth, &mut counting)?);
            if partials == 0 {
                self.keep_parsed(slot, template.clone());
            }
            Ok(template)
        })
    }

    /// Returns a compiled template keyed by `(name, digest, max_depth)`.
    ///
    /// Use this for built-in or in-memory templates, or when the caller has
    /// already computed a composite digest covering the template and its
    /// partials. Concurrent misses for the same key compile once and share the
    /// resulting `Arc<Template>`.
    ///
    /// # Errors
    ///
    /// A syntax error or excessive nesting gives [`Error::Template`]. Any
    /// partial loader error is returned as it is.
    pub fn get_or_compile_template_by_digest(
        &self,
        name: &str,
        digest: &str,
        source: &str,
        max_depth: usize,
        load: &mut dyn FnMut(&str) -> Result<String>,
    ) -> Result<Arc<Template>> {
        let key = TemplateDigestKey {
            name: name.to_owned(),
            digest: digest.to_owned(),
            max_depth,
        };
        let cache_key = CacheKey::Template(key.clone());
        if let Some(template) = self.get_parsed_arc::<Template>(&cache_key) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(template);
        }
        self.with_template_gate(cache_key.clone(), || {
            if let Some(template) = self.get_parsed_arc::<Template>(&cache_key) {
                self.hits.fetch_add(1, Ordering::Relaxed);
                return Ok(template);
            }
            self.misses.fetch_add(1, Ordering::Relaxed);
            let cleaned = clean_template_text(source);
            let template = Arc::new(compile_template(name, &cleaned, max_depth, load)?);
            self.keep_template(key, Arc::clone(&template));
            Ok(template)
        })
    }

    /// Returns a compiled template keyed by `(name, sha256(source), max_depth)`.
    ///
    /// Templates with no partials are kept in the cache so subsequent targets
    /// or worker threads reuse the compiled `Arc<Template>` directly.
    /// Concurrent misses for the same key compile once.
    ///
    /// # Errors
    ///
    /// As for [`BatchCache::get_or_compile_template_by_digest`].
    pub fn get_or_compile_template_source(
        &self,
        name: &str,
        source: &str,
        max_depth: usize,
        load: &mut dyn FnMut(&str) -> Result<String>,
    ) -> Result<Arc<Template>> {
        let digest = sha256_hex(source.as_bytes());
        let key = TemplateDigestKey {
            name: name.to_owned(),
            digest,
            max_depth,
        };
        let cache_key = CacheKey::Template(key.clone());
        if let Some(template) = self.get_parsed_arc::<Template>(&cache_key) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(template);
        }
        self.with_template_gate(cache_key.clone(), || {
            if let Some(template) = self.get_parsed_arc::<Template>(&cache_key) {
                self.hits.fetch_add(1, Ordering::Relaxed);
                return Ok(template);
            }
            self.misses.fetch_add(1, Ordering::Relaxed);
            let cleaned = clean_template_text(source);
            let mut partials = 0usize;
            let mut counting = |partial: &str| {
                partials += 1;
                load(partial)
            };
            let template = Arc::new(compile_template(name, &cleaned, max_depth, &mut counting)?);
            if partials == 0 {
                self.keep_template(key, Arc::clone(&template));
            }
            Ok(template)
        })
    }

    fn keep_template(&self, key: TemplateDigestKey, template: Arc<Template>) {
        let mut map = write(&self.entries);
        match map.entry(CacheKey::Template(key)) {
            Entry::Occupied(mut entry) => {
                entry.insert(CacheVal::Parsed(template));
            }
            Entry::Vacant(entry) => {
                if self.template_count.load(Ordering::Relaxed) < MAX_PARSED_ENTRIES {
                    entry.insert(CacheVal::Parsed(template));
                    self.template_count.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    /// Returns the references of a BibTeX, BibLaTeX or RIS bibliography.
    ///
    /// The warnings of the parse go to `context` on each call, also when
    /// the references come from the cache.
    ///
    /// # Errors
    ///
    /// A file that the program cannot read gives [`Error::Io`]. A parse
    /// error is returned as it is.
    #[cfg(feature = "citeproc")]
    pub fn get_or_parse_references(
        &self,
        path: &str,
        format: weavon_citeproc::filter::BibFormat,
        context: &mut Context,
    ) -> Result<Arc<Vec<weavon_ast::MetaValue>>> {
        let format_tag = match format {
            weavon_citeproc::filter::BibFormat::BibTeX => "bibtex",
            weavon_citeproc::filter::BibFormat::BibLaTeX => "biblatex",
            weavon_citeproc::filter::BibFormat::Ris => "ris",
        };
        let settings = format!(
            "bib:{format_tag}:compat={:?}:depth={}",
            context.compat_mode(),
            context.limits.max_nesting_depth
        );
        self.get_or_parse_keyed_with_context(path, &settings, context, |bytes, context| {
            weavon_bibtex::references(context, &String::from_utf8_lossy(bytes), path, format)
        })
    }

    /// Returns the parsed bibliography references for `path`, inferring the
    /// format from the file extension (`.bibtex` -> BibTeX, `.ris` -> RIS,
    /// otherwise BibLaTeX).
    ///
    /// # Errors
    ///
    /// As for [`BatchCache::get_or_parse_references`].
    #[cfg(feature = "citeproc")]
    pub fn get_or_parse_bibliography(
        &self,
        path: &str,
        context: &mut Context,
    ) -> Result<Arc<Vec<weavon_ast::MetaValue>>> {
        let ext = path
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let format = match ext.as_str() {
            "bibtex" => weavon_citeproc::filter::BibFormat::BibTeX,
            "ris" => weavon_citeproc::filter::BibFormat::Ris,
            _ => weavon_citeproc::filter::BibFormat::BibLaTeX,
        };
        self.get_or_parse_references(path, format, context)
    }

    /// Returns the parsed CSL style for `path`, parsing each file version at
    /// most once across threads.
    ///
    /// # Errors
    ///
    /// A file that cannot be read gives [`Error::Io`]. Invalid UTF-8 or CSL
    /// XML gives the corresponding [`Error`].
    #[cfg(feature = "citeproc")]
    pub fn get_or_parse_csl_style(
        &self,
        path: &str,
        context: &mut Context,
    ) -> Result<Arc<weavon_citeproc::Style>> {
        let settings = format!(
            "csl-style:compat={:?}:depth={}",
            context.compat_mode(),
            context.limits.max_nesting_depth
        );
        self.get_or_parse_keyed_with_context(path, &settings, context, |bytes, ctx| {
            let text = std::str::from_utf8(bytes).map_err(|_| {
                Error::App(weavon_ast::join_text!(path, ": CSL style is not valid UTF-8").into())
            })?;
            let cleaned = clean_template_text(text);
            weavon_citeproc::parse_style(ctx, &cleaned)
        })
    }

    /// Returns the parsed CSL locale for `path`, parsing each file version at
    /// most once across threads.
    ///
    /// # Errors
    ///
    /// A file that cannot be read gives [`Error::Io`]. Invalid UTF-8 or locale
    /// XML gives [`Error::App`].
    #[cfg(feature = "citeproc")]
    pub fn get_or_parse_csl_locale(
        &self,
        path: &str,
        context: &mut Context,
    ) -> Result<Arc<weavon_citeproc::Locale>> {
        let settings =
            weavon_ast::join_text!("csl-locale:depth=", context.limits.max_nesting_depth);
        self.get_or_parse_keyed_with_context(path, &settings, context, |bytes, ctx| {
            let text = std::str::from_utf8(bytes).map_err(|_| {
                Error::App(weavon_ast::join_text!(path, ": CSL locale is not valid UTF-8").into())
            })?;
            let cleaned = clean_template_text(text);
            weavon_citeproc::parse_locale(&cleaned, ctx.limits.max_nesting_depth)
                .map_err(|err| Error::App(weavon_ast::join_text!(path, ": ", err).into()))
        })
    }

    /// Returns the counters of the cache.
    pub fn stats(&self) -> BatchCacheStats {
        BatchCacheStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            entries: read(&self.entries)
                .len()
                .saturating_sub(self.seen_count.load(Ordering::Relaxed))
                as u64,
        }
    }
}

fn clean_template_text(text: &str) -> String {
    text.strip_prefix('\u{feff}')
        .unwrap_or(text)
        .replace('\r', "")
}

fn compile_template(
    name: &str,
    text: &str,
    max_depth: usize,
    load: &mut dyn FnMut(&str) -> Result<String>,
) -> Result<Template> {
    Template::compile(name, text, max_depth, load).map_err(|error| match error {
        CompileError::Syntax(text) => {
            Error::Template(weavon_ast::join_text!("'", text, "'").into_text())
        }
        CompileError::Partial(error) => error,
        CompileError::TooDeep => Error::Template(
            weavon_ast::join_text!("'", name, "': the template is nested too deeply").into_text(),
        ),
    })
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
}

fn io_error(path: &str, error: &io::Error) -> Error {
    weavon_core::error::io_error(path, "withFile", error)
}

#[cfg(test)]
mod tests;
