use std::io;
use std::time::Instant;

use weavon_ast::Text;

use super::{Accounts, AddressPolicy, EntryAccess, files};
use crate::control::CancelToken;
use crate::error::{Error, Result};
use crate::logging::LogMessage;

/// A point in time with the local time zone offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Timestamp {
    /// The seconds since 1970-01-01 00:00:00 UTC.
    pub unix_seconds: i64,
    /// The nanoseconds in the current second.
    pub nanoseconds: u32,
    /// The offset of local time from UTC, in minutes.
    pub utc_offset_minutes: i32,
}

/// The kind of the file system object at a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    /// No object is at the path. A symbolic link to nothing is missing when
    /// the query follows links.
    Missing,
    /// An object that is not a directory or a symbolic link, for example a
    /// regular file or a device.
    File,
    /// A directory.
    Directory,
    /// A symbolic link. Only a query that does not follow links gives it.
    SymbolicLink,
}

/// The times of a file system object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathTimes {
    /// The time of the last change of the contents.
    pub modified: Timestamp,
    /// The time of the last read.
    pub accessed: Timestamp,
}

/// The program and settings for one child process.
#[derive(Debug)]
pub struct ProcessRequest<'a> {
    /// The program name or path.
    pub program: &'a str,
    /// The command-line arguments, without the program name.
    pub arguments: &'a [Text],
    /// The bytes to write to standard input.
    pub input: &'a [u8],
    /// The child working directory. `None` uses the host directory.
    pub working_directory: Option<&'a str>,
    /// Child environment changes. A value of `None` removes the variable.
    pub environment: &'a [(Text, Option<Text>)],
    /// The maximum number of standard output bytes. `None` sets no limit.
    pub max_stdout_bytes: Option<u64>,
    /// The maximum number of standard error bytes. `None` sets no limit.
    pub max_stderr_bytes: Option<u64>,
}

/// The result of a process that ran to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    /// The exit code: 0 for success. A process that a signal stopped has the
    /// negative signal number, as in Haskell.
    pub exit_code: i32,
    /// The bytes that the process wrote to standard output.
    pub stdout: Vec<u8>,
    /// The bytes that the process wrote to standard error.
    pub stderr: Vec<u8>,
}

/// One HTTP or HTTPS request of [`Host::fetch`].
///
/// ```
/// use weavon_core::FetchRequest;
///
/// let request = FetchRequest::new("https://example.org/a.png", &[]);
/// assert_eq!(request.max_redirects, 10);
/// assert_eq!(request.no_redirects().max_redirects, 0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchRequest<'a> {
    /// The absolute `http` or `https` URL.
    pub url: &'a str,
    /// The request headers, as name and value.
    pub headers: &'a [(Text, Text)],
    /// The largest permitted body size in bytes.
    pub max_bytes: u64,
    /// The longest permitted time for the full request. `None` sets no limit.
    pub timeout: Option<std::time::Duration>,
    /// The largest number of redirects that the host follows. With 0, a
    /// redirect response is the result, with its `Location` in
    /// [`FetchResponse::location`].
    pub max_redirects: u32,
    /// The network addresses that the request can reach. A host that sends
    /// requests to the network applies it to each hop.
    pub addresses: AddressPolicy,
}

impl<'a> FetchRequest<'a> {
    /// The default number of redirects that a fetch follows.
    pub const DEFAULT_MAX_REDIRECTS: u32 = 10;

    /// The default largest body size: 1 GiB, the default of
    /// [`Limits::max_resource_size`](super::Limits::max_resource_size).
    pub const DEFAULT_MAX_BYTES: u64 = 1 << 30;

    /// The idle timeout of [`Host::fetch`] on a host that sends requests to
    /// the network. It matches the 30-second response timeout of
    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
    pub const DEFAULT_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

    /// The idle timeout of [`Host::fetch_with_idle`] for interactive
    /// native-mode command-line requests.
    pub const NATIVE_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

    /// Makes a request with the default limits: 1 GiB, a time limit of
    /// 300 seconds, and 10 redirects.
    pub fn new(url: &'a str, headers: &'a [(Text, Text)]) -> Self {
        FetchRequest {
            url,
            headers,
            max_bytes: Self::DEFAULT_MAX_BYTES,
            timeout: Some(std::time::Duration::from_secs(300)),
            max_redirects: Self::DEFAULT_MAX_REDIRECTS,
            addresses: AddressPolicy::Any,
        }
    }

    /// Returns the same request with the address policy `addresses`.
    #[must_use]
    pub fn with_addresses(self, addresses: AddressPolicy) -> Self {
        FetchRequest { addresses, ..self }
    }

    /// Returns the same request for one hop: the host does not follow a
    /// redirect.
    #[must_use]
    pub fn no_redirects(self) -> Self {
        FetchRequest {
            max_redirects: 0,
            ..self
        }
    }
}

/// The response of [`Host::fetch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchResponse {
    /// The HTTP status code of the last response.
    pub status: u16,
    /// The body of the last response.
    pub body: Vec<u8>,
    /// The value of the `Content-Type` header, if any.
    pub content_type: Option<Text>,
    /// The URL of the last response, after each followed redirect.
    pub final_url: Text,
    /// The absolute target of a redirect response that the host did not
    /// follow. `None` for each other response.
    pub location: Option<Text>,
}

impl FetchResponse {
    /// Returns `true` for a status from 200 to 299.
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Returns `true` for a status from 300 to 399 with a target.
    pub fn is_redirect(&self) -> bool {
        (300..400).contains(&self.status) && self.location.is_some()
    }
}

/// A standard stream of the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StandardStream {
    /// The standard output.
    Output,
    /// The standard error output.
    Error,
}

/// The services that a conversion gets from its environment.
///
/// A reader or a writer must not use the file system, the network, the clock
/// or a random source directly. It calls the [`Context`](super::Context), and the context
/// calls the host. [`NativeHost`](super::NativeHost) gives access to the real system.
/// [`PureHost`](super::PureHost) gives access to memory only.
///
/// Each method has a default that reports "not supported", so that a new
/// method does not break a host.
pub trait Host: Send {
    /// Returns `true` if the host runs the conversion in sandbox mode.
    fn is_sandboxed(&self) -> bool {
        false
    }

    /// Reads a file.
    fn read_file(&mut self, path: &str) -> io::Result<Vec<u8>> {
        Err(files::unsupported(path))
    }

    /// Reads a file of at most `max_bytes` bytes. A larger file gives an
    /// error of the kind [`io::ErrorKind::FileTooLarge`]. A host with
    /// access to real files stops the read after `max_bytes + 1` bytes;
    /// the default reads the whole file first.
    fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        let bytes = self.read_file(path)?;
        if bytes.len() > max_bytes {
            return Err(files::too_large(max_bytes));
        }
        Ok(bytes)
    }

    /// Reads a font file of at most `max_bytes` bytes for a font loader.
    ///
    /// A host that limits file access can permit a font file here only, so
    /// that an image, an include or a package of a document cannot read
    /// it. The default calls [`Host::read_file_limited`].
    fn read_font(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        self.read_file_limited(path, max_bytes)
    }

    /// Reads a regular file, rejecting directories, FIFOs, sockets, and devices
    /// on the opened file handle without blocking. When `max_bytes` is `Some`,
    /// stops after `max_bytes + 1` bytes.
    fn read_regular_file(&mut self, path: &str, max_bytes: Option<usize>) -> io::Result<Vec<u8>> {
        match max_bytes {
            Some(limit) => self.read_file_limited(path, limit),
            None => self.read_file(path),
        }
    }

    /// Returns `true` when the file exists.
    fn file_exists(&mut self, _path: &str) -> bool {
        false
    }

    /// Writes a file.
    fn write_file(&mut self, path: &str, _contents: &[u8]) -> io::Result<()> {
        Err(files::unsupported(path))
    }

    /// Writes a media file at safe relative POSIX path `rel_path` inside `root_dir`,
    /// creating intermediate subdirectories and refusing to traverse or overwrite symlinks.
    fn write_media_file(
        &mut self,
        root_dir: &str,
        rel_path: &str,
        contents: &[u8],
    ) -> io::Result<()> {
        files::validate_relative_media_path(rel_path)?;
        let root = files::media_root(root_dir)?;
        let full = if root.ends_with(files::SEPARATORS) {
            weavon_ast::join_text!(root, rel_path)
        } else {
            weavon_ast::join_text!(root, "/", rel_path)
        };
        if let Some((parent, _)) = full.rsplit_once('/')
            && !parent.is_empty()
            && let Err(err) = self.create_directory(parent, true)
            && err.kind() != io::ErrorKind::Unsupported
        {
            return Err(err);
        }
        self.write_file(&full, contents)
    }

    /// Fetches a URL. Returns the body and the content type.
    fn fetch_url(
        &mut self,
        url: &str,
        _headers: &[(Text, Text)],
    ) -> Result<(Vec<u8>, Option<Text>)> {
        Err(Error::Http {
            url: crate::shared::text_from(url),
            message: crate::shared::text_from("network access is not available"),
        })
    }

    /// Returns `true` when [`Host::fetch`] sends one request for a request
    /// with [`FetchRequest::max_redirects`] 0 and gives a redirect response
    /// as the result. [`PolicyHost`](super::PolicyHost) needs that to check each redirect
    /// target. The default is `false`, because the default [`Host::fetch`]
    /// calls [`Host::fetch_url`], which can follow redirects that no check
    /// sees.
    fn supports_single_hop_fetch(&self) -> bool {
        false
    }

    /// Fetches an `http` or `https` URL with limits, and gives the status
    /// and the redirect target.
    ///
    /// A host that checks URLs, for example [`PolicyHost`](super::PolicyHost), calls the inner
    /// host with [`FetchRequest::max_redirects`] 0 and follows each
    /// redirect itself, so that it checks each URL.
    ///
    /// The default calls [`Host::fetch_url`], so that a host that has only
    /// `fetch_url` keeps its behaviour. Its response has the status 200.
    fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<FetchResponse> {
        let (body, content_type) = self.fetch_url(request.url, request.headers)?;
        if body.len() as u64 > request.max_bytes {
            return Err(Error::Http {
                url: crate::shared::text_from(request.url),
                message: crate::shared::text_owned(weavon_ast::join_text!(
                    "the response exceeds ",
                    request.max_bytes,
                    " bytes"
                )),
            });
        }
        Ok(FetchResponse {
            status: 200,
            body,
            content_type,
            final_url: crate::shared::text_from(request.url),
            location: None,
        })
    }

    /// [`Host::fetch`] that stops the request when no data arrives for
    /// `idle_timeout`. The idle timeout also limits the connection time.
    /// `None` sets no idle limit. A host that sends requests to the network
    /// uses [`FetchRequest::DEFAULT_IDLE_TIMEOUT`] in [`Host::fetch`].
    ///
    /// The default calls [`Host::fetch`]. A host that wraps another host
    /// gives `idle_timeout` to it.
    fn fetch_with_idle(
        &mut self,
        request: &FetchRequest<'_>,
        idle_timeout: Option<std::time::Duration>,
    ) -> Result<FetchResponse> {
        let _ = idle_timeout;
        self.fetch(request)
    }

    /// Returns the current time.
    fn current_time(&mut self) -> Timestamp {
        Timestamp::default()
    }

    /// Returns `count` random bytes.
    fn random_bytes(&mut self, count: usize) -> Vec<u8> {
        vec![0; count]
    }

    /// Returns the value of an environment variable.
    fn environment_variable(&mut self, _name: &str) -> Option<Text> {
        None
    }

    /// Shows a log message to the user. The context calls this method only
    /// for a message that the verbosity level permits.
    fn show_log_message(&mut self, _message: &LogMessage) {}

    /// Shows the standard error output of a child process to the user, as
    /// Pandoc passes it through.
    fn show_process_stderr(&mut self, _bytes: &[u8]) {}

    /// Writes the bytes that a script gives to a standard stream of the
    /// program. The default drops the bytes.
    fn write_standard_stream(&mut self, _stream: StandardStream, _bytes: &[u8]) {}

    /// Returns the names of the entries of a directory, without `.` and `..`,
    /// in the order of the system.
    fn list_directory(&mut self, path: &str) -> io::Result<Vec<Text>> {
        Err(files::unsupported(path))
    }

    /// Makes a directory. With `parents`, also makes each missing parent and
    /// accepts a directory that exists.
    fn create_directory(&mut self, path: &str, _parents: bool) -> io::Result<()> {
        Err(files::unsupported(path))
    }

    /// Removes a file.
    fn remove_file(&mut self, path: &str) -> io::Result<()> {
        Err(files::unsupported(path))
    }

    /// Removes a directory. Without `recursive`, the directory must be empty.
    fn remove_directory(&mut self, path: &str, _recursive: bool) -> io::Result<()> {
        Err(files::unsupported(path))
    }

    /// Gives a file or a directory a new path.
    fn rename(&mut self, from: &str, _to: &str) -> io::Result<()> {
        Err(files::unsupported(from))
    }

    /// Copies a file with its permissions. The copy replaces a file at `to`.
    fn copy_file(&mut self, from: &str, _to: &str) -> io::Result<()> {
        Err(files::unsupported(from))
    }

    /// Returns the kind of the object at a path. With `follow_links`, the
    /// result is the kind of the object that a symbolic link points to.
    fn path_kind(&mut self, path: &str, _follow_links: bool) -> io::Result<PathKind> {
        Err(files::unsupported(path))
    }

    /// Returns `true` when a regular file is at the path. A symbolic link,
    /// a directory, a device and a FIFO give `false`, so a read cannot
    /// follow a link or wait for a writer. The default asks
    /// [`Host::path_kind`] without following links.
    fn is_regular_file(&mut self, path: &str) -> io::Result<bool> {
        Ok(self.path_kind(path, false)? == PathKind::File)
    }

    /// Returns the modification and access times of a file or a directory.
    fn path_times(&mut self, path: &str) -> io::Result<PathTimes> {
        Err(files::unsupported(path))
    }

    /// Returns the absolute form of a path with each symbolic link and each
    /// `.` and `..` part resolved. A host without real files has no links
    /// and gives an error of the kind [`io::ErrorKind::Unsupported`].
    fn canonical_path(&mut self, path: &str) -> io::Result<Text> {
        Err(files::unsupported(path))
    }

    /// Returns the target of the symbolic link at a path, as the link holds
    /// it.
    fn read_link(&mut self, path: &str) -> io::Result<Text> {
        Err(files::unsupported(path))
    }

    /// Returns the owner of each path and the other principals that can
    /// change it, in the order of `paths`. A query does not follow a final
    /// symbolic link. The rule for a trusted program of `weavon trust` reads
    /// these facts.
    fn entry_access(&mut self, paths: &[&str]) -> io::Result<Vec<EntryAccess>> {
        Err(files::unsupported(
            paths.first().copied().unwrap_or_default(),
        ))
    }

    /// Returns the accounts of the system that the rule for a trusted
    /// program needs.
    fn accounts(&mut self) -> io::Result<Accounts> {
        Err(files::not_available("the accounts of the system"))
    }

    /// Returns the effective user ID of the process on Unix.
    fn user_id(&mut self) -> io::Result<u32> {
        Err(files::not_available("the user ID"))
    }

    /// Returns the absolute path of the working directory.
    fn working_directory(&mut self) -> io::Result<Text> {
        Err(files::not_available("the working directory"))
    }

    /// Changes the working directory.
    fn set_working_directory(&mut self, path: &str) -> io::Result<()> {
        Err(files::unsupported(path))
    }

    /// Returns each environment variable with its value.
    fn environment(&mut self) -> io::Result<Vec<(Text, Text)>> {
        Err(files::not_available("the environment"))
    }

    /// Sets an environment variable, or removes it when `value` is `None`.
    fn set_environment_variable(&mut self, name: &str, _value: Option<&str>) -> io::Result<()> {
        Err(files::not_available(name))
    }

    /// Runs a program with arguments, writes `input` to its standard input,
    /// and waits for its end. The system search path finds `program`.
    fn run_process(
        &mut self,
        program: &str,
        _arguments: &[Text],
        _input: &[u8],
    ) -> io::Result<ProcessOutput> {
        Err(files::not_available(program))
    }

    /// Runs a child process with optional directory, environment, and output limits.
    ///
    /// Hosts that implement only `run_process` accept requests with no overrides.
    fn run_process_with(&mut self, request: &ProcessRequest<'_>) -> io::Result<ProcessOutput> {
        if request.working_directory.is_none()
            && request.environment.is_empty()
            && request.max_stdout_bytes.is_none()
            && request.max_stderr_bytes.is_none()
        {
            self.run_process(request.program, request.arguments, request.input)
        } else {
            Err(files::not_available(request.program))
        }
    }

    /// Runs a child process bounded by an optional wall-clock `deadline` and
    /// `cancel` token, terminating the child if either fires before exit.
    ///
    /// The default delegates to [`Host::run_process_with`].
    fn run_process_until(
        &mut self,
        request: &ProcessRequest<'_>,
        deadline: Option<Instant>,
        cancel: Option<&CancelToken>,
    ) -> io::Result<ProcessOutput> {
        let _ = (deadline, cancel);
        self.run_process_with(request)
    }

    /// Runs a child process bounded by an optional stdout idle timeout
    /// `idle_timeout`, terminating the child if no stdout byte arrives for that
    /// duration.
    ///
    /// The default delegates to [`Host::run_process_with`].
    fn run_process_with_idle(
        &mut self,
        request: &ProcessRequest<'_>,
        idle_timeout: Option<std::time::Duration>,
    ) -> io::Result<ProcessOutput> {
        let _ = idle_timeout;
        self.run_process_with(request)
    }

    /// Makes a new directory in `parent` whose name starts with `template`,
    /// and returns its path.
    fn create_temporary_directory(&mut self, parent: &str, _template: &str) -> io::Result<Text> {
        Err(files::unsupported(parent))
    }

    /// Returns the processor time that the process used.
    fn processor_time(&mut self) -> io::Result<std::time::Duration> {
        Err(files::not_available("the processor time"))
    }
}
