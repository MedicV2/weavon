//! The host that reads files through a shared [`BatchCache`].

use std::io;
use std::path::Path;
use std::sync::Arc;

use weavon_ast::Text;
use weavon_core::{
    Accounts, EntryAccess, FetchRequest, FetchResponse, Host, LogMessage, PathKind, PathTimes,
    ProcessOutput, ProcessRequest, Result, StandardStream, Timestamp,
};

use super::{BatchCache, FileKey};

/// A host that reads files through a shared [`BatchCache`] and forwards
/// each other call to an inner host without a change.
///
/// The cache reads the real file system. So when the inner host is in
/// sandbox mode, each read goes to the inner host, and the cache is not
/// used. A relative path is relative to the working directory of the inner
/// host, such as a [`weavon_core::ScopedNativeHost`]. A path that is not a
/// regular file goes to the inner host.
#[derive(Debug)]
pub struct CachedHost<H> {
    pub(super) inner: H,
    cache: Arc<BatchCache>,
}

impl<H: Host> CachedHost<H> {
    /// Makes a host that reads files through `cache`.
    pub fn new(inner: H, cache: Arc<BatchCache>) -> Self {
        CachedHost { inner, cache }
    }

    /// Returns the absolute form of `path` against the working directory
    /// of the inner host, or `None` when the cache must not read it.
    fn cached_path(&mut self, path: &str) -> Option<String> {
        if self.inner.is_sandboxed() {
            return None;
        }
        if Path::new(path).is_relative() {
            let directory = self.inner.working_directory().ok()?;
            return Path::new(&directory).join(path).to_str().map(str::to_owned);
        }
        Some(path.to_owned())
    }
}

impl<H: Host> Host for CachedHost<H> {
    fn is_sandboxed(&self) -> bool {
        self.inner.is_sandboxed()
    }

    fn read_file(&mut self, path: &str) -> io::Result<Vec<u8>> {
        match self.cached_path(path) {
            Some(full) if FileKey::of(&full).is_ok() => {
                self.cache.read_shared(&full).map(|bytes| bytes.to_vec())
            }
            _ => self.inner.read_file(path),
        }
    }

    fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        let Some(full) = self.cached_path(path) else {
            return self.inner.read_file_limited(path, max_bytes);
        };
        match FileKey::of(&full) {
            Ok(key) if key.len <= max_bytes as u64 => self
                .cache
                .read_shared_bounded(Path::new(&full), Some(max_bytes))
                .map(|bytes| bytes.to_vec()),
            _ => self.inner.read_file_limited(path, max_bytes),
        }
    }

    fn read_font(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        self.inner.read_font(path, max_bytes)
    }

    fn read_regular_file(&mut self, path: &str, max_bytes: Option<usize>) -> io::Result<Vec<u8>> {
        let Some(full) = self.cached_path(path) else {
            return self.inner.read_regular_file(path, max_bytes);
        };
        match FileKey::of(&full) {
            Ok(key) if max_bytes.is_none_or(|max| key.len <= max as u64) => self
                .cache
                .read_shared_bounded(Path::new(&full), max_bytes)
                .map(|bytes| bytes.to_vec()),
            _ => self.inner.read_regular_file(path, max_bytes),
        }
    }

    fn file_exists(&mut self, path: &str) -> bool {
        self.inner.file_exists(path)
    }

    fn write_file(&mut self, path: &str, contents: &[u8]) -> io::Result<()> {
        self.inner.write_file(path, contents)
    }

    fn write_media_file(
        &mut self,
        root_dir: &str,
        rel_path: &str,
        contents: &[u8],
    ) -> io::Result<()> {
        self.inner.write_media_file(root_dir, rel_path, contents)
    }

    fn fetch_url(
        &mut self,
        url: &str,
        headers: &[(Text, Text)],
    ) -> Result<(Vec<u8>, Option<Text>)> {
        self.inner.fetch_url(url, headers)
    }

    fn supports_single_hop_fetch(&self) -> bool {
        self.inner.supports_single_hop_fetch()
    }

    // The default of `Host::fetch` calls `fetch_url`, which follows each
    // redirect in the inner host. A `PolicyHost` around this host must see
    // each hop, so the call goes to the `fetch` of the inner host.
    fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<FetchResponse> {
        self.inner.fetch(request)
    }

    fn fetch_with_idle(
        &mut self,
        request: &FetchRequest<'_>,
        idle_timeout: Option<std::time::Duration>,
    ) -> Result<FetchResponse> {
        self.inner.fetch_with_idle(request, idle_timeout)
    }

    fn current_time(&mut self) -> Timestamp {
        self.inner.current_time()
    }

    fn random_bytes(&mut self, count: usize) -> Vec<u8> {
        self.inner.random_bytes(count)
    }

    fn environment_variable(&mut self, name: &str) -> Option<Text> {
        self.inner.environment_variable(name)
    }

    fn show_log_message(&mut self, message: &LogMessage) {
        self.inner.show_log_message(message);
    }

    fn show_process_stderr(&mut self, bytes: &[u8]) {
        self.inner.show_process_stderr(bytes);
    }

    fn write_standard_stream(&mut self, stream: StandardStream, bytes: &[u8]) {
        self.inner.write_standard_stream(stream, bytes);
    }

    fn list_directory(&mut self, path: &str) -> io::Result<Vec<Text>> {
        self.inner.list_directory(path)
    }

    fn create_directory(&mut self, path: &str, parents: bool) -> io::Result<()> {
        self.inner.create_directory(path, parents)
    }

    fn remove_file(&mut self, path: &str) -> io::Result<()> {
        self.inner.remove_file(path)
    }

    fn remove_directory(&mut self, path: &str, recursive: bool) -> io::Result<()> {
        self.inner.remove_directory(path, recursive)
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.inner.rename(from, to)
    }

    fn copy_file(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.inner.copy_file(from, to)
    }

    fn path_kind(&mut self, path: &str, follow_links: bool) -> io::Result<PathKind> {
        self.inner.path_kind(path, follow_links)
    }

    fn is_regular_file(&mut self, path: &str) -> io::Result<bool> {
        self.inner.is_regular_file(path)
    }

    fn path_times(&mut self, path: &str) -> io::Result<PathTimes> {
        self.inner.path_times(path)
    }

    fn canonical_path(&mut self, path: &str) -> io::Result<Text> {
        self.inner.canonical_path(path)
    }

    fn read_link(&mut self, path: &str) -> io::Result<Text> {
        self.inner.read_link(path)
    }

    fn entry_access(&mut self, paths: &[&str]) -> io::Result<Vec<EntryAccess>> {
        self.inner.entry_access(paths)
    }

    fn accounts(&mut self) -> io::Result<Accounts> {
        self.inner.accounts()
    }

    fn user_id(&mut self) -> io::Result<u32> {
        self.inner.user_id()
    }

    fn working_directory(&mut self) -> io::Result<Text> {
        self.inner.working_directory()
    }

    fn set_working_directory(&mut self, path: &str) -> io::Result<()> {
        self.inner.set_working_directory(path)
    }

    fn environment(&mut self) -> io::Result<Vec<(Text, Text)>> {
        self.inner.environment()
    }

    fn set_environment_variable(&mut self, name: &str, value: Option<&str>) -> io::Result<()> {
        self.inner.set_environment_variable(name, value)
    }

    fn run_process(
        &mut self,
        program: &str,
        arguments: &[Text],
        input: &[u8],
    ) -> io::Result<ProcessOutput> {
        self.inner.run_process(program, arguments, input)
    }

    fn run_process_with(&mut self, request: &ProcessRequest<'_>) -> io::Result<ProcessOutput> {
        self.inner.run_process_with(request)
    }

    fn run_process_until(
        &mut self,
        request: &ProcessRequest<'_>,
        deadline: Option<std::time::Instant>,
        cancel: Option<&weavon_core::CancelToken>,
    ) -> io::Result<ProcessOutput> {
        self.inner.run_process_until(request, deadline, cancel)
    }

    fn create_temporary_directory(&mut self, parent: &str, template: &str) -> io::Result<Text> {
        self.inner.create_temporary_directory(parent, template)
    }

    fn processor_time(&mut self) -> io::Result<std::time::Duration> {
        self.inner.processor_time()
    }
}

pub(super) fn file_too_large(path: &Path, max_bytes: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        format!(
            "{}: the file is larger than {max_bytes} bytes",
            path.display()
        ),
    )
}

pub(super) fn read_bounded(
    mut reader: impl io::Read,
    path: &Path,
    max_bytes: Option<usize>,
) -> io::Result<Vec<u8>> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    match max_bytes {
        Some(max) => {
            let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
            reader.take(limit).read_to_end(&mut bytes)?;
            if bytes.len() > max {
                return Err(file_too_large(path, max));
            }
        }
        None => {
            reader.read_to_end(&mut bytes)?;
        }
    }
    Ok(bytes)
}

pub(super) fn read_file_bounded(path: &Path, max_bytes: Option<usize>) -> io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::IsADirectory,
            weavon_ast::join_text!(path.display(), ": is a directory"),
        ));
    }
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            weavon_ast::join_text!(path.display(), ": not a regular file"),
        ));
    }
    read_bounded(file, path, max_bytes)
}
