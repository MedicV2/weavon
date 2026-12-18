//! A host that records the paths that a conversion reads, for watch mode
//! and for build caches.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use weavon_ast::slicing::EditExt as _;

use weavon_ast::Text;

use crate::error::Result;
use crate::logging::LogMessage;
use crate::shared::sha256_hex;

use super::{
    Accounts, EntryAccess, FetchRequest, FetchResponse, Host, PathKind, PathTimes, ProcessOutput,
    ProcessRequest, StandardStream, Timestamp,
};

/// Observed content digest of a file read through a [`RecordingHost`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadDigest {
    /// Every successful read of this path during the session returned bytes
    /// matching this lowercase SHA-256 hex digest and byte length.
    Consistent {
        /// Lowercase SHA-256 hex digest of the bytes returned by the host.
        sha256: String,
        /// Byte length of the returned payload.
        bytes: u64,
    },
    /// Two reads of the same path returned different bytes, or a read failed.
    /// Cache writers must refuse to store entries that depend on this path.
    Inconsistent,
}

#[derive(Debug, Default)]
struct LogState {
    paths: Vec<String>,
    read_digests: BTreeMap<String, ReadDigest>,
    untrackable: bool,
}

/// The paths and content digests that a [`RecordingHost`] recorded. Each clone
/// shares the same underlying log.
#[derive(Debug, Clone, Default)]
pub struct DependencyLog(Arc<Mutex<LogState>>);

impl DependencyLog {
    fn lock(&self) -> MutexGuard<'_, LogState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn record(&self, path: &str) {
        let mut state = self.lock();
        if let Err(idx) = state.paths.binary_search_by(|p| p.as_str().cmp(path)) {
            state.paths.insert_at(idx, path.to_owned());
        }
    }

    fn record_read(&self, path: &str, result: &io::Result<Vec<u8>>) {
        let mut state = self.lock();
        if let Err(idx) = state.paths.binary_search_by(|p| p.as_str().cmp(path)) {
            state.paths.insert_at(idx, path.to_owned());
        }
        match result {
            Ok(bytes) => {
                let sha256 = sha256_hex(bytes);
                let len = bytes.len() as u64;
                match state.read_digests.get_mut(path) {
                    None => {
                        state.read_digests.insert(
                            path.to_owned(),
                            ReadDigest::Consistent { sha256, bytes: len },
                        );
                    }
                    Some(ReadDigest::Consistent {
                        sha256: prev,
                        bytes: prev_len,
                    }) => {
                        if *prev != sha256 || *prev_len != len {
                            state
                                .read_digests
                                .insert(path.to_owned(), ReadDigest::Inconsistent);
                        }
                    }
                    Some(ReadDigest::Inconsistent) => {}
                }
            }
            Err(_) => {
                state
                    .read_digests
                    .insert(path.to_owned(), ReadDigest::Inconsistent);
            }
        }
    }

    fn mark_untrackable(&self) {
        self.lock().untrackable = true;
    }

    /// Returns `true` when the step used an input that no path and digest
    /// describe: the network, the clock, random bytes, an environment
    /// variable, a directory list or a program.
    pub fn untrackable(&self) -> bool {
        self.lock().untrackable
    }

    /// Returns each recorded path once, in sorted order.
    pub fn paths(&self) -> Vec<String> {
        self.lock().paths.clone()
    }

    /// Returns the content digests computed directly from the bytes returned
    /// by each read call on the host.
    pub fn read_digests(&self) -> BTreeMap<String, ReadDigest> {
        self.lock().read_digests.clone()
    }

    /// Removes each recorded path and read digest.
    pub fn clear(&self) {
        let mut state = self.lock();
        state.paths.clear();
        state.read_digests.clear();
        state.untrackable = false;
    }
}

/// A host that forwards each call to an inner host without a change and
/// records each path that a read, a file query or a directory list uses.
/// It also records when the step uses an input that no path describes
/// (see [`DependencyLog::untrackable`]).
///
/// The log has the path as the caller gave it, also when the call fails:
/// a missing file is a dependency too, because it can appear later.
#[derive(Debug)]
pub struct RecordingHost<H> {
    inner: H,
    log: DependencyLog,
}

impl<H: Host> RecordingHost<H> {
    /// Makes a host that records the reads of `inner`, and the log that
    /// gets the paths.
    pub fn new(inner: H) -> (Self, DependencyLog) {
        let log = DependencyLog::default();
        (
            RecordingHost {
                inner,
                log: log.clone(),
            },
            log,
        )
    }

    /// Returns the inner host.
    pub fn inner(&self) -> &H {
        &self.inner
    }

    /// Returns the inner host for a change.
    pub fn inner_mut(&mut self) -> &mut H {
        &mut self.inner
    }

    /// Returns the inner host and stops the recording.
    pub fn into_inner(self) -> H {
        self.inner
    }
}

impl<H: Host> Host for RecordingHost<H> {
    fn is_sandboxed(&self) -> bool {
        self.inner.is_sandboxed()
    }

    fn read_file(&mut self, path: &str) -> io::Result<Vec<u8>> {
        let result = self.inner.read_file(path);
        self.log.record_read(path, &result);
        result
    }

    fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        let result = self.inner.read_file_limited(path, max_bytes);
        self.log.record_read(path, &result);
        result
    }

    fn read_font(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        let result = self.inner.read_font(path, max_bytes);
        self.log.record_read(path, &result);
        result
    }

    fn read_regular_file(&mut self, path: &str, max_bytes: Option<usize>) -> io::Result<Vec<u8>> {
        let result = self.inner.read_regular_file(path, max_bytes);
        self.log.record_read(path, &result);
        result
    }

    fn file_exists(&mut self, path: &str) -> bool {
        self.log.record(path);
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
        self.log.mark_untrackable();
        self.inner.fetch_url(url, headers)
    }

    fn supports_single_hop_fetch(&self) -> bool {
        self.inner.supports_single_hop_fetch()
    }

    fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<FetchResponse> {
        self.log.mark_untrackable();
        self.inner.fetch(request)
    }

    fn fetch_with_idle(
        &mut self,
        request: &FetchRequest<'_>,
        idle_timeout: Option<std::time::Duration>,
    ) -> Result<FetchResponse> {
        self.log.mark_untrackable();
        self.inner.fetch_with_idle(request, idle_timeout)
    }

    fn current_time(&mut self) -> Timestamp {
        self.log.mark_untrackable();
        self.inner.current_time()
    }

    fn random_bytes(&mut self, count: usize) -> Vec<u8> {
        self.log.mark_untrackable();
        self.inner.random_bytes(count)
    }

    fn environment_variable(&mut self, name: &str) -> Option<Text> {
        self.log.mark_untrackable();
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
        self.log.record(path);
        self.log.mark_untrackable();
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
        self.log.record(from);
        self.inner.copy_file(from, to)
    }

    fn path_kind(&mut self, path: &str, follow_links: bool) -> io::Result<PathKind> {
        self.log.record(path);
        self.inner.path_kind(path, follow_links)
    }

    fn is_regular_file(&mut self, path: &str) -> io::Result<bool> {
        self.log.record(path);
        self.inner.is_regular_file(path)
    }

    fn path_times(&mut self, path: &str) -> io::Result<PathTimes> {
        self.log.record(path);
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
        self.log.mark_untrackable();
        self.inner.run_process(program, arguments, input)
    }

    fn run_process_with(&mut self, request: &ProcessRequest<'_>) -> io::Result<ProcessOutput> {
        self.log.mark_untrackable();
        self.inner.run_process_with(request)
    }

    fn run_process_until(
        &mut self,
        request: &ProcessRequest<'_>,
        deadline: Option<std::time::Instant>,
        cancel: Option<&crate::CancelToken>,
    ) -> io::Result<ProcessOutput> {
        self.log.mark_untrackable();
        self.inner.run_process_until(request, deadline, cancel)
    }

    fn create_temporary_directory(&mut self, parent: &str, template: &str) -> io::Result<Text> {
        self.inner.create_temporary_directory(parent, template)
    }

    fn processor_time(&mut self) -> io::Result<std::time::Duration> {
        self.inner.processor_time()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{Context, PureHost};

    fn pure() -> PureHost {
        let mut host = PureHost::default();
        host.files.insert("dir/a.md".into(), b"a".to_vec());
        host.files.insert("b.md".into(), b"b".to_vec());
        host.environment.insert("LANG".into(), "C".into());
        host.time.unix_seconds = 7;
        host
    }

    #[test]
    fn an_input_that_no_path_describes_marks_the_log_untrackable() {
        let (mut host, log) = RecordingHost::new(pure());
        assert_eq!(host.read_file("b.md").unwrap(), b"b");
        assert!(!log.untrackable());
        assert_eq!(host.environment_variable("LANG").as_deref(), Some("C"));
        assert!(log.untrackable());
        log.clear();
        assert!(!log.untrackable());
        let _ = host.current_time();
        assert!(log.untrackable());
    }

    #[test]
    fn each_read_query_and_list_records_its_path_once() {
        let (mut host, log) = RecordingHost::new(pure());
        assert_eq!(host.read_file("dir/a.md").unwrap(), b"a");
        assert_eq!(host.read_file("dir/a.md").unwrap(), b"a");
        assert!(host.read_file_limited("b.md", 0).is_err());
        assert!(!host.file_exists("missing.md"));
        assert_eq!(host.path_kind("dir", true).unwrap(), PathKind::Directory);
        assert!(host.is_regular_file("b.md").unwrap());
        assert_eq!(host.list_directory("dir").unwrap(), ["a.md"]);
        assert!(host.path_times("b.md").is_err());
        assert_eq!(
            log.paths(),
            ["b.md", "dir", "dir/a.md", "missing.md"].map(String::from)
        );
        log.clear();
        assert!(log.paths().is_empty());
    }

    #[test]
    fn the_host_forwards_each_call_without_a_change() {
        let (mut host, log) = RecordingHost::new(pure());
        let mut plain = pure();
        assert_eq!(host.is_sandboxed(), plain.is_sandboxed());
        assert_eq!(host.current_time(), plain.current_time());
        assert_eq!(host.random_bytes(4), plain.random_bytes(4));
        assert_eq!(
            host.environment_variable("LANG"),
            plain.environment_variable("LANG")
        );
        assert_eq!(host.environment().unwrap(), plain.environment().unwrap());
        host.write_file("c.md", b"c").unwrap();
        assert_eq!(
            host.inner().files.get("c.md").map(Vec::as_slice),
            Some(&b"c"[..])
        );
        host.rename("c.md", "d.md").unwrap();
        host.remove_file("d.md").unwrap();
        assert!(host.fetch_url("https://example.org", &[]).is_err());
        assert!(host.run_process("true", &[], b"").is_err());
        assert!(log.paths().is_empty());
        // A context with the host gives the log the reads of a conversion.
        let mut context = Context::new(Box::new(host));
        assert!(context.read_file("b.md").is_ok());
        assert_eq!(log.paths(), ["b.md"]);
    }

    #[test]
    fn records_consistent_and_disagreeing_read_digests() {
        let (mut host, log) = RecordingHost::new(pure());
        assert_eq!(host.read_file("dir/a.md").unwrap(), b"a");
        assert_eq!(host.read_file_limited("dir/a.md", 16).unwrap(), b"a");
        assert_eq!(
            log.read_digests().get("dir/a.md"),
            Some(&ReadDigest::Consistent {
                sha256: sha256_hex(b"a"),
                bytes: 1,
            })
        );
        // Mutating the backing file between two reads marks the digest inconsistent.
        host.inner_mut()
            .files
            .insert("dir/a.md".into(), b"mutated".to_vec());
        assert_eq!(host.read_file("dir/a.md").unwrap(), b"mutated");
        assert_eq!(
            log.read_digests().get("dir/a.md"),
            Some(&ReadDigest::Inconsistent)
        );
        // A failed read also marks the path inconsistent.
        assert!(host.read_file("missing.md").is_err());
        assert_eq!(
            log.read_digests().get("missing.md"),
            Some(&ReadDigest::Inconsistent)
        );
    }

    #[test]
    fn forwards_run_process_until_deadline_and_cancel() {
        struct ProbeHost {
            saw_deadline: bool,
            saw_cancel: bool,
        }
        impl Host for ProbeHost {
            fn run_process_until(
                &mut self,
                _request: &ProcessRequest<'_>,
                deadline: Option<std::time::Instant>,
                cancel: Option<&crate::CancelToken>,
            ) -> io::Result<ProcessOutput> {
                self.saw_deadline = deadline.is_some();
                self.saw_cancel = cancel.is_some();
                Ok(ProcessOutput {
                    exit_code: 0,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            }
        }
        let (mut host, _log) = RecordingHost::new(ProbeHost {
            saw_deadline: false,
            saw_cancel: false,
        });
        let cancel = crate::CancelToken::new();
        let request = ProcessRequest {
            program: "true",
            arguments: &[],
            input: b"",
            working_directory: None,
            environment: &[],
            max_stdout_bytes: None,
            max_stderr_bytes: None,
        };
        host.run_process_until(&request, Some(std::time::Instant::now()), Some(&cancel))
            .unwrap();
        assert!(host.inner().saw_deadline);
        assert!(host.inner().saw_cancel);
    }
}
