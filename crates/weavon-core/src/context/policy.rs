//! A capability policy and a host that applies it (ADR 30).

use crate::shared::text_from;
use std::collections::BTreeSet;
use std::io;
use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};

use weavon_ast::Text;

use crate::error::{Error, Result};
use crate::logging::LogMessage;

use super::files::{is_plain_file_name, is_windows_device_name};
use super::{
    Accounts, EntryAccess, FetchRequest, FetchResponse, Host, PathKind, PathTimes, ProcessOutput,
    ProcessRequest, StandardStream, Timestamp,
};

/// The system access that a [`PolicyHost`] permits.
///
/// The policy denies all access by default. Use it for a server with many
/// users, for WebAssembly and for filters that are not trusted. Each
/// builder method adds one permission.
///
/// ```
/// use weavon_core::{CapabilityPolicy, Host, PolicyHost, PureHost};
///
/// let policy = CapabilityPolicy::deny_all()
///     .allow_read_root("/srv/input")
///     .allow_network_host("example.org");
/// let mut host = PolicyHost::new(PureHost::default(), policy);
/// assert!(host.read_file("/etc/passwd").is_err());
/// assert!(host.is_sandboxed());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityPolicy {
    /// The directories in which the host can read. A path is in a root when
    /// its canonical form starts with the canonical form of the root.
    pub read_roots: Vec<String>,
    /// Single files that the host can read, also outside `read_roots`.
    pub allowed_read_files: BTreeSet<String>,
    /// The directories in which the host can write. Empty denies each write.
    pub write_roots: Vec<String>,
    /// The environment variables that the host shows. Empty hides each one.
    pub allowed_env_vars: BTreeSet<String>,
    /// The host names of the URLs that the host can fetch, in lowercase.
    /// Empty denies each fetch.
    pub allow_network_hosts: BTreeSet<String>,
    /// `true` permits child processes.
    pub allow_processes: bool,
    /// The value of [`Host::is_sandboxed`].
    pub sandboxed: bool,
}

impl Default for CapabilityPolicy {
    fn default() -> Self {
        CapabilityPolicy::deny_all()
    }
}

impl CapabilityPolicy {
    /// Returns a policy that denies all system access, in sandbox mode.
    pub fn deny_all() -> Self {
        CapabilityPolicy {
            read_roots: Vec::new(),
            allowed_read_files: BTreeSet::new(),
            write_roots: Vec::new(),
            allowed_env_vars: BTreeSet::new(),
            allow_network_hosts: BTreeSet::new(),
            allow_processes: false,
            sandboxed: true,
        }
    }

    /// Permits reads in the directory `root` and below it.
    #[must_use]
    pub fn allow_read_root(mut self, root: impl Into<String>) -> Self {
        self.read_roots.push(root.into());
        self
    }

    /// Permits reads of the file `path`.
    #[must_use]
    pub fn allow_read_file(mut self, path: impl Into<String>) -> Self {
        self.allowed_read_files.insert(path.into());
        self
    }

    /// Permits writes in the directory `root` and below it.
    #[must_use]
    pub fn allow_write_root(mut self, root: impl Into<String>) -> Self {
        self.write_roots.push(root.into());
        self
    }

    /// Shows the environment variable `name`.
    #[must_use]
    pub fn allow_env(mut self, name: impl Into<String>) -> Self {
        self.allowed_env_vars.insert(name.into());
        self
    }

    /// Permits fetches of `http` and `https` URLs on the host `host`.
    ///
    /// The policy checks each URL of a fetch: the first one and the target
    /// of each redirect, which [`PolicyHost`] follows itself. An IP address
    /// matches in its canonical form, for example `::1` for `[0:0::1]`.
    #[must_use]
    pub fn allow_network_host(mut self, host: impl Into<String>) -> Self {
        self.allow_network_hosts
            .insert(host.into().to_ascii_lowercase());
        self
    }

    /// Permits or denies child processes.
    #[must_use]
    pub fn allow_processes(mut self, allow: bool) -> Self {
        self.allow_processes = allow;
        self
    }
}

/// A host that gives the access of a [`CapabilityPolicy`] to an inner
/// host, and denies all other access with [`io::ErrorKind::PermissionDenied`].
///
/// The host resolves each `.` and `..` part and each symbolic link of a
/// path before it compares the path with the roots, so that a path cannot
/// leave a root. A read or a write uses the canonical path of the check,
/// and a read accepts only a regular file, so that a FIFO or a device
/// cannot stop a read. After a read, the host checks the canonical path
/// again and refuses the bytes when it changed. The host cannot prevent
/// each race in which another process changes a link during the access.
#[derive(Debug)]
pub struct PolicyHost<H> {
    inner: H,
    policy: CapabilityPolicy,
    read_roots: Vec<PathBuf>,
    read_files: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
}

/// The kind of access that a path check is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    Write,
}

impl Access {
    fn name(self) -> &'static str {
        match self {
            Access::Read => "read",
            Access::Write => "write",
        }
    }
}

impl<H: Host> PolicyHost<H> {
    /// Makes a host that applies `policy` to `inner`. The inner host
    /// resolves the roots of the policy one time, here.
    pub fn new(mut inner: H, policy: CapabilityPolicy) -> Self {
        let resolve_all = |inner: &mut dyn Host, paths: &mut dyn Iterator<Item = &String>| {
            paths
                .filter_map(|path| resolve(inner, path))
                .collect::<Vec<_>>()
        };
        let read_roots = resolve_all(&mut inner, &mut policy.read_roots.iter());
        let read_files = resolve_all(&mut inner, &mut policy.allowed_read_files.iter());
        let write_roots = resolve_all(&mut inner, &mut policy.write_roots.iter());
        PolicyHost {
            inner,
            policy,
            read_roots,
            read_files,
            write_roots,
        }
    }

    /// Returns the policy.
    pub fn policy(&self) -> &CapabilityPolicy {
        &self.policy
    }

    /// Returns the inner host.
    pub fn inner(&self) -> &H {
        &self.inner
    }

    /// Returns the inner host and drops the policy.
    pub fn into_inner(self) -> H {
        self.inner
    }

    /// Returns the canonical form of `path` as text when the policy
    /// permits the access.
    fn permitted(&mut self, path: &str, access: Access) -> io::Result<String> {
        let (roots, files): (&[PathBuf], &[PathBuf]) = match access {
            Access::Read => (&self.read_roots, &self.read_files),
            Access::Write => (&self.write_roots, &[]),
        };
        permitted_dyn(&mut self.inner, roots, files, path, access)
    }

    fn check(&mut self, path: &str, access: Access) -> io::Result<()> {
        self.permitted(path, access).map(drop)
    }

    /// Refuses a path that is not a regular file. A host without file kinds
    /// passes.
    fn ensure_regular(&mut self, canonical: &str) -> io::Result<()> {
        ensure_regular_dyn(&mut self.inner, canonical)
    }

    /// Reads a permitted regular file through its canonical path. The
    /// canonical path must be the same after the read.
    fn read_checked(
        &mut self,
        path: &str,
        read: impl FnOnce(&mut H, &str) -> io::Result<Vec<u8>>,
    ) -> io::Result<Vec<u8>> {
        let canonical = self.permitted(path, Access::Read)?;
        self.ensure_regular(&canonical)?;
        let bytes = read(&mut self.inner, &canonical)?;
        match self.permitted(path, Access::Read) {
            Ok(again) if again == canonical => Ok(bytes),
            _ => Err(denied(path, "read of a changed path")),
        }
    }

    /// Checks a write that removes or moves `path`. The path must be below
    /// a write root, so a write root cannot remove or rename itself.
    fn check_below_write_root(&mut self, path: &str) -> io::Result<()> {
        check_below_write_root_dyn(&mut self.inner, &self.write_roots, path)
    }

    fn check_process(&self, program: &str) -> io::Result<()> {
        if self.policy.allow_processes {
            Ok(())
        } else {
            Err(denied(program, "process"))
        }
    }

    /// Rejects writes to directories, FIFOs, devices, sockets and symbolic
    /// links even when the policy grants write-only access (so metadata
    /// checks on the outer policy host are denied). Missing paths and hosts
    /// that do not support metadata probes proceed normally.
    fn ensure_writable_regular(&mut self, path: &str) -> io::Result<()> {
        ensure_writable_regular_dyn(&mut self.inner, path)
    }
}

#[inline(never)]
fn permitted_dyn(
    inner: &mut dyn Host,
    roots: &[PathBuf],
    files: &[PathBuf],
    path: &str,
    access: Access,
) -> io::Result<String> {
    resolve(inner, path)
        .filter(|resolved| {
            files.contains(resolved) || roots.iter().any(|root| resolved.starts_with(root))
        })
        .and_then(|resolved| resolved.to_str().map(str::to_owned))
        .ok_or_else(|| denied(path, access.name()))
}

#[inline(never)]
fn ensure_regular_dyn(inner: &mut dyn Host, canonical: &str) -> io::Result<()> {
    let kind = match inner.is_regular_file(canonical) {
        Ok(true) => return Ok(()),
        Ok(false) => inner.path_kind(canonical, false),
        Err(error) => Err(error),
    };
    match kind {
        Ok(PathKind::Missing) => Err(io::Error::new(
            io::ErrorKind::NotFound,
            weavon_ast::join_text!(canonical, ": does not exist"),
        )),
        Ok(PathKind::Directory) => Err(io::Error::from(io::ErrorKind::IsADirectory)),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            weavon_ast::join_text!(canonical, ": not a regular file"),
        )),
        Err(error) if error.kind() == io::ErrorKind::Unsupported => Ok(()),
        Err(error) => Err(error),
    }
}

#[inline(never)]
fn check_below_write_root_dyn(
    inner: &mut dyn Host,
    write_roots: &[PathBuf],
    path: &str,
) -> io::Result<()> {
    let below = resolve(inner, path).is_some_and(|resolved| {
        write_roots
            .iter()
            .any(|root| resolved != *root && resolved.starts_with(root))
    });
    if below {
        Ok(())
    } else {
        Err(denied(path, "removal or rename"))
    }
}

#[inline(never)]
fn check_url(policy: &CapabilityPolicy, url: &str) -> Result<()> {
    let permitted = url_host(url).is_some_and(|host| {
        let host = canonical_host(&host);
        policy
            .allow_network_hosts
            .iter()
            .any(|allowed| canonical_host(allowed) == host)
    });
    if permitted {
        Ok(())
    } else {
        Err(Error::Http {
            url: text_from(url),
            message: text_from("the capability policy does not permit this fetch"),
        })
    }
}

#[inline(never)]
fn fetch_dyn(
    inner: &mut dyn Host,
    policy: &CapabilityPolicy,
    request: &FetchRequest<'_>,
    idle_timeout: Option<std::time::Duration>,
) -> Result<FetchResponse> {
    if !inner.supports_single_hop_fetch() {
        return Err(Error::Http {
            url: text_from(request.url),
            message: text_from("the capability policy cannot check the redirects of this host"),
        });
    }
    super::net::follow_redirects(
        request,
        |hop| inner.fetch_with_idle(hop, idle_timeout),
        |url| check_url(policy, url),
    )
}

#[inline(never)]
fn ensure_writable_regular_dyn(inner: &mut dyn Host, path: &str) -> io::Result<()> {
    match inner.path_kind(path, false) {
        Ok(PathKind::Missing) => Ok(()),
        Ok(PathKind::Directory) => Err(io::Error::from(io::ErrorKind::IsADirectory)),
        Ok(PathKind::File) => match inner.is_regular_file(path) {
            Ok(true) => Ok(()),
            Ok(false) => Err(io::Error::from(io::ErrorKind::InvalidInput)),
            Err(error) if matches!(error.kind(), io::ErrorKind::Unsupported) => Ok(()),
            Err(error) => Err(error),
        },
        Ok(PathKind::SymbolicLink) => Err(io::Error::from(io::ErrorKind::InvalidInput)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::Unsupported
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn denied(subject: &str, what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        weavon_ast::join_text!(
            subject,
            ": the capability policy does not permit this ",
            what
        ),
    )
}

/// Returns the canonical form of `path`: absolute when the host has a
/// working directory, with each `.` and `..` part and each symbolic link
/// resolved by the host. A missing end of the path stays as text after the
/// canonical form of its nearest existing parent; a `..` part in that end
/// gives `None`. A path with a dangling symbolic link or a link loop
/// gives `None`. A host without real files gives the form without `.` and
/// `..`, or `None` for a relative path that leaves its start with `..`.
#[inline(never)]
fn resolve(host: &mut dyn Host, path: &str) -> Option<PathBuf> {
    let given = Path::new(path);
    let absolute = if given.is_absolute() {
        given.to_path_buf()
    } else {
        match host.working_directory() {
            Ok(directory) => Path::new(&directory).join(given),
            Err(_) => given.to_path_buf(),
        }
    };
    // The host resolves `..` after a link to the parent of the link
    // target, so the text form must not replace the host form here.
    let mut existing = absolute.as_path();
    let mut missing = Vec::new();
    loop {
        let text = existing.to_str()?;
        match host.canonical_path(if text.is_empty() { "." } else { text }) {
            Ok(canonical) => {
                let mut out = PathBuf::from(canonical);
                out.extend(missing.iter().rev());
                return Some(out);
            }
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                return normalize(&absolute);
            }
            Err(_) => {
                // A path that exists but has no canonical form is a dangling
                // symbolic link or a link loop. A write through it can
                // create a file outside the root, so the path has no form.
                if host
                    .path_kind(text, false)
                    .is_ok_and(|kind| kind != PathKind::Missing)
                {
                    return None;
                }
                let name = existing.file_name()?;
                if cfg!(windows) && name.to_str().is_some_and(is_windows_device_name) {
                    return None;
                }
                missing.push(name.to_owned());
                existing = existing.parent()?;
            }
        }
    }
}

/// Removes each `.` part and resolves each `..` part as text. Returns
/// `None` when a `..` part leaves the start of a relative path.
fn normalize(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    let mut depth = 0usize;
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if depth == 0 {
                    if path.has_root() {
                        continue;
                    }
                    return None;
                }
                out.pop();
                depth -= 1;
            }
            Component::Normal(name) => {
                out.push(name);
                depth += 1;
            }
            Component::RootDir | Component::Prefix(_) => out.push(component),
        }
    }
    Some(out)
}

/// Returns the canonical form of a host name: the standard text of an IP
/// address, or the lowercase name without a final dot.
fn canonical_host(host: &str) -> String {
    let host = host.trim_end_matches('.');
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    match bare.parse::<IpAddr>() {
        Ok(address) => address.to_string(),
        Err(_) => host.to_ascii_lowercase(),
    }
}

/// Returns the lowercase host name of an `http` or `https` URL, without
/// the user information and the port. An authority with `\`, an ASCII
/// control character or white space gives `None`, because a WHATWG URL
/// parser reads such an authority differently.
fn url_host(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains(|c: char| c == '\\' || c.is_ascii_control() || c.is_whitespace()) {
        return None;
    }
    let host_port = authority.rsplit('@').next()?;
    let host = if let Some(bracketed) = host_port.strip_prefix('[') {
        bracketed.split(']').next()?
    } else {
        host_port.split(':').next()?
    };
    let host = host.trim_end_matches('.');
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

impl<H: Host> Host for PolicyHost<H> {
    fn is_sandboxed(&self) -> bool {
        self.policy.sandboxed
    }

    fn read_file(&mut self, path: &str) -> io::Result<Vec<u8>> {
        self.read_checked(path, |inner, canonical| {
            inner.read_regular_file(canonical, None)
        })
    }

    fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        self.read_checked(path, |inner, canonical| {
            inner.read_regular_file(canonical, Some(max_bytes))
        })
    }

    fn read_regular_file(&mut self, path: &str, max_bytes: Option<usize>) -> io::Result<Vec<u8>> {
        self.read_checked(path, |inner, canonical| {
            inner.read_regular_file(canonical, max_bytes)
        })
    }

    fn read_font(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        self.read_checked(path, |inner, canonical| {
            inner.read_font(canonical, max_bytes)
        })
    }

    fn file_exists(&mut self, path: &str) -> bool {
        self.permitted(path, Access::Read)
            .is_ok_and(|canonical| self.inner.file_exists(&canonical))
    }

    /// Writes through the canonical path of the check. The parent of the
    /// path is in a write root, and a symbolic link at the path is refused.
    fn write_file(&mut self, path: &str, contents: &[u8]) -> io::Result<()> {
        let canonical = self.permitted(path, Access::Write)?;
        self.ensure_writable_regular(&canonical)?;
        self.inner.write_file(&canonical, contents)
    }

    fn write_media_file(
        &mut self,
        root_dir: &str,
        rel_path: &str,
        contents: &[u8],
    ) -> io::Result<()> {
        super::files::validate_relative_media_path(rel_path)?;
        let full = Path::new(root_dir).join(rel_path);
        let full = full.to_str().unwrap_or(root_dir);
        self.check(full, Access::Write)?;
        self.ensure_writable_regular(full)?;
        self.inner.write_media_file(root_dir, rel_path, contents)
    }

    fn fetch_url(
        &mut self,
        url: &str,
        headers: &[(Text, Text)],
    ) -> Result<(Vec<u8>, Option<Text>)> {
        let response = self.fetch(&FetchRequest::new(url, headers))?;
        super::native::success_body(url, response)
    }

    fn supports_single_hop_fetch(&self) -> bool {
        true
    }

    /// Follows each redirect itself and checks each URL, so that a
    /// redirect cannot lead to a host outside the policy. The inner host
    /// gets each request with [`FetchRequest::max_redirects`] 0. An inner
    /// host that cannot give a redirect response without following it
    /// ([`Host::supports_single_hop_fetch`]) gets no request.
    fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<FetchResponse> {
        self.fetch_with_idle(request, Some(FetchRequest::DEFAULT_IDLE_TIMEOUT))
    }

    fn fetch_with_idle(
        &mut self,
        request: &FetchRequest<'_>,
        idle_timeout: Option<std::time::Duration>,
    ) -> Result<FetchResponse> {
        fetch_dyn(&mut self.inner, &self.policy, request, idle_timeout)
    }

    fn current_time(&mut self) -> Timestamp {
        self.inner.current_time()
    }

    fn random_bytes(&mut self, count: usize) -> Vec<u8> {
        self.inner.random_bytes(count)
    }

    fn environment_variable(&mut self, name: &str) -> Option<Text> {
        if self.policy.allowed_env_vars.contains(name) {
            self.inner.environment_variable(name)
        } else {
            None
        }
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
        self.check(path, Access::Read)?;
        self.inner.list_directory(path)
    }

    fn create_directory(&mut self, path: &str, parents: bool) -> io::Result<()> {
        self.check(path, Access::Write)?;
        self.inner.create_directory(path, parents)
    }

    fn remove_file(&mut self, path: &str) -> io::Result<()> {
        self.check(path, Access::Write)?;
        self.inner.remove_file(path)
    }

    fn remove_directory(&mut self, path: &str, recursive: bool) -> io::Result<()> {
        self.check_below_write_root(path)?;
        self.inner.remove_directory(path, recursive)
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.check_below_write_root(from)?;
        self.check(to, Access::Write)?;
        self.inner.rename(from, to)
    }

    fn copy_file(&mut self, from: &str, to: &str) -> io::Result<()> {
        let from = self.permitted(from, Access::Read)?;
        self.ensure_regular(&from)?;
        let canonical_to = self.permitted(to, Access::Write)?;
        // Check the raw destination before using its canonical target so a
        // final symbolic link inside the write root is rejected.
        self.ensure_writable_regular(to)?;
        self.ensure_writable_regular(&canonical_to)?;
        self.inner.copy_file(&from, &canonical_to)
    }

    fn path_kind(&mut self, path: &str, follow_links: bool) -> io::Result<PathKind> {
        self.check(path, Access::Read)?;
        self.inner.path_kind(path, follow_links)
    }

    fn is_regular_file(&mut self, path: &str) -> io::Result<bool> {
        self.check(path, Access::Read)?;
        self.inner.is_regular_file(path)
    }

    fn path_times(&mut self, path: &str) -> io::Result<PathTimes> {
        self.check(path, Access::Read)?;
        self.inner.path_times(path)
    }

    fn canonical_path(&mut self, path: &str) -> io::Result<Text> {
        self.check(path, Access::Read)?;
        self.inner.canonical_path(path)
    }

    fn read_link(&mut self, path: &str) -> io::Result<Text> {
        self.check(path, Access::Read)?;
        self.inner.read_link(path)
    }

    fn entry_access(&mut self, paths: &[&str]) -> io::Result<Vec<EntryAccess>> {
        for path in paths {
            self.check(path, Access::Read)?;
        }
        self.inner.entry_access(paths)
    }

    fn accounts(&mut self) -> io::Result<Accounts> {
        if self.policy.sandboxed {
            return Err(denied("the accounts of the system", "query"));
        }
        self.inner.accounts()
    }

    fn user_id(&mut self) -> io::Result<u32> {
        if self.policy.sandboxed {
            return Err(denied("the user ID", "query"));
        }
        self.inner.user_id()
    }

    fn working_directory(&mut self) -> io::Result<Text> {
        self.inner.working_directory()
    }

    fn set_working_directory(&mut self, path: &str) -> io::Result<()> {
        Err(denied(path, "working directory change"))
    }

    fn environment(&mut self) -> io::Result<Vec<(Text, Text)>> {
        let mut variables = self.inner.environment()?;
        variables.retain(|(name, _)| self.policy.allowed_env_vars.contains(name.as_str()));
        Ok(variables)
    }

    fn set_environment_variable(&mut self, name: &str, value: Option<&str>) -> io::Result<()> {
        if !self.policy.allowed_env_vars.contains(name) {
            return Err(denied(name, "environment change"));
        }
        self.inner.set_environment_variable(name, value)
    }

    fn run_process(
        &mut self,
        program: &str,
        arguments: &[Text],
        input: &[u8],
    ) -> io::Result<ProcessOutput> {
        self.check_process(program)?;
        self.inner.run_process(program, arguments, input)
    }

    fn run_process_with(&mut self, request: &ProcessRequest<'_>) -> io::Result<ProcessOutput> {
        self.check_process(request.program)?;
        self.inner.run_process_with(request)
    }

    fn run_process_until(
        &mut self,
        request: &ProcessRequest<'_>,
        deadline: Option<std::time::Instant>,
        cancel: Option<&crate::CancelToken>,
    ) -> io::Result<ProcessOutput> {
        self.check_process(request.program)?;
        self.inner.run_process_until(request, deadline, cancel)
    }

    fn create_temporary_directory(&mut self, parent: &str, template: &str) -> io::Result<Text> {
        if !is_plain_file_name(template) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                weavon_ast::join_text!(template, ": the template is not a plain file name"),
            ));
        }
        let probe = Path::new(parent).join(template);
        self.check(probe.to_str().unwrap_or(parent), Access::Write)?;
        self.inner.create_temporary_directory(parent, template)
    }

    fn processor_time(&mut self) -> io::Result<std::time::Duration> {
        self.inner.processor_time()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{NativeHost, PureHost};

    /// A new empty directory for one test, in canonical form.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "weavon-policy-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap()
    }

    fn text(path: &Path) -> String {
        path.to_str().unwrap().to_owned()
    }

    #[test]
    fn deny_all_blocks_reads_writes_environment_network_and_processes() {
        let dir = scratch("deny");
        let file = dir.join("a.txt");
        std::fs::write(&file, "a").unwrap();
        let mut host = PolicyHost::new(NativeHost, CapabilityPolicy::deny_all());
        assert!(host.is_sandboxed());
        fn denied<T>(result: io::Result<T>) -> bool {
            matches!(result, Err(error) if error.kind() == io::ErrorKind::PermissionDenied)
        }
        assert!(denied(host.read_file(&text(&file))));
        assert!(denied(host.read_file_limited(&text(&file), 10)));
        assert!(!host.file_exists(&text(&file)));
        assert!(denied(host.path_kind(&text(&file), true)));
        assert!(denied(host.is_regular_file(&text(&file))));
        assert!(denied(host.list_directory(&text(&dir))));
        assert!(denied(host.path_times(&text(&file))));
        assert!(denied(host.write_file(&text(&dir.join("b.txt")), b"b")));
        assert!(denied(host.write_media_file(&text(&dir), "m/b.png", b"b")));
        assert!(denied(host.create_directory(&text(&dir.join("d")), true)));
        assert!(denied(host.remove_file(&text(&file))));
        assert!(denied(host.remove_directory(&text(&dir), true)));
        assert!(denied(host.rename(&text(&file), &text(&dir.join("c")))));
        assert!(denied(host.copy_file(&text(&file), &text(&dir.join("c")))));
        assert!(denied(host.create_temporary_directory(&text(&dir), "t")));
        assert!(host.environment_variable("PATH").is_none());
        assert!(host.environment().unwrap().is_empty());
        assert!(denied(host.set_environment_variable("X", Some("1"))));
        assert!(matches!(
            host.fetch_url("https://example.org/a", &[]),
            Err(Error::Http { .. })
        ));
        assert!(denied(host.run_process("true", &[], b"")));
        assert!(std::fs::read(&file).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn allowed_roots_read_and_write_and_dot_dot_cannot_leave_them() {
        let dir = scratch("roots");
        let input = dir.join("in");
        let output = dir.join("out");
        std::fs::create_dir_all(input.join("sub")).unwrap();
        std::fs::create_dir_all(&output).unwrap();
        std::fs::write(input.join("a.txt"), "a").unwrap();
        std::fs::write(dir.join("secret.txt"), "s").unwrap();
        std::fs::write(dir.join("single.txt"), "1").unwrap();
        let policy = CapabilityPolicy::deny_all()
            .allow_read_root(text(&input))
            .allow_read_file(text(&dir.join("single.txt")))
            .allow_write_root(text(&output));
        let mut host = PolicyHost::new(NativeHost, policy);
        assert_eq!(host.read_file(&text(&input.join("a.txt"))).unwrap(), b"a");
        assert_eq!(
            host.read_file(&text(&input.join("sub/../a.txt"))).unwrap(),
            b"a"
        );
        assert_eq!(
            host.read_file(&text(&dir.join("single.txt"))).unwrap(),
            b"1"
        );
        assert!(host.list_directory(&text(&input)).is_ok());
        let escape = format!("{}/../secret.txt", text(&input));
        assert!(host.read_file(&escape).is_err());
        let deep = format!("{}/sub/../../secret.txt", text(&input));
        assert!(host.read_file(&deep).is_err());
        // A root does not match a longer name with the same start.
        std::fs::create_dir_all(dir.join("in2")).unwrap();
        std::fs::write(dir.join("in2/x.txt"), "x").unwrap();
        assert!(host.read_file(&text(&dir.join("in2/x.txt"))).is_err());
        // Writes: inside the write root only; a read root is not writable.
        host.write_file(&text(&output.join("new.txt")), b"n")
            .unwrap();
        host.create_directory(&text(&output.join("x/y")), true)
            .unwrap();
        host.write_media_file(&text(&output), "media/p.png", b"p")
            .unwrap();
        assert!(host.write_file(&text(&input.join("w.txt")), b"w").is_err());
        let out_escape = format!("{}/../in/w.txt", text(&output));
        assert!(host.write_file(&out_escape, b"w").is_err());
        assert!(
            host.copy_file(&text(&input.join("a.txt")), &text(&output.join("c.txt")))
                .is_ok()
        );
        assert!(
            host.rename(&text(&output.join("c.txt")), &text(&input.join("c.txt")))
                .is_err()
        );
        let temporary = host
            .create_temporary_directory(&text(&output), "t")
            .unwrap();
        assert!(Path::new(&temporary).starts_with(&output));
        assert!(
            host.create_temporary_directory(&text(&output), "../t")
                .is_err()
        );
        assert!(!input.join("w.txt").exists());
        // A write root cannot remove or rename itself.
        assert!(host.remove_directory(&text(&output), true).is_err());
        assert!(
            host.rename(&text(&output), &text(&output.join("moved")))
                .is_err()
        );
        assert!(output.is_dir());
        host.remove_directory(&text(&output.join("x")), true)
            .unwrap();
        assert!(!output.join("x").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_cannot_leave_a_root() {
        let dir = scratch("link");
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(dir.join("secret.txt"), "s").unwrap();
        std::os::unix::fs::symlink(dir.join("secret.txt"), root.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(&dir, root.join("up")).unwrap();
        let policy = CapabilityPolicy::deny_all()
            .allow_read_root(text(&root))
            .allow_write_root(text(&root));
        let mut host = PolicyHost::new(NativeHost, policy);
        assert!(host.read_file(&text(&root.join("link.txt"))).is_err());
        assert!(host.read_file(&text(&root.join("up/secret.txt"))).is_err());
        assert!(
            host.write_file(&text(&root.join("up/new.txt")), b"n")
                .is_err()
        );
        // `..` after a link goes to the parent of the link target.
        std::fs::create_dir_all(dir.join("other/deep")).unwrap();
        std::os::unix::fs::symlink(dir.join("other/deep"), root.join("d")).unwrap();
        std::fs::write(dir.join("other/x.txt"), "x").unwrap();
        assert!(host.read_file(&text(&root.join("d/../x.txt"))).is_err());
        assert!(
            host.write_file(&text(&root.join("d/../y.txt")), b"y")
                .is_err()
        );
        assert!(!dir.join("other/y.txt").exists());
        assert!(!dir.join("new.txt").exists());
        // A dangling link in the root cannot create its target outside.
        std::fs::create_dir_all(dir.join("outside")).unwrap();
        std::os::unix::fs::symlink(dir.join("outside/new.txt"), root.join("dangling")).unwrap();
        assert!(
            host.write_file(&text(&root.join("dangling")), b"x")
                .is_err()
        );
        assert!(
            host.write_media_file(&text(&root), "dangling", b"x")
                .is_err()
        );
        // A link loop also has no canonical form.
        std::os::unix::fs::symlink(root.join("loop"), root.join("loop")).unwrap();
        assert!(host.write_file(&text(&root.join("loop")), b"x").is_err());
        assert!(!dir.join("outside/new.txt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pure_host_checks_the_normal_form_of_the_path() {
        let mut inner = PureHost::default();
        inner.files.insert("docs/a.md".into(), b"a".to_vec());
        inner.files.insert("secret.md".into(), b"s".to_vec());
        let mut host = PolicyHost::new(inner, CapabilityPolicy::deny_all().allow_read_root("docs"));
        assert_eq!(host.read_file("docs/a.md").unwrap(), b"a");
        // The inner host gets the normal form of the path.
        assert_eq!(host.read_file("./docs/x/../a.md").unwrap(), b"a");
        assert_eq!(
            host.read_file("docs/missing.md").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert!(host.read_file("secret.md").is_err());
        assert!(host.read_file("docs/../secret.md").is_err());
        assert!(host.read_file("../docs/a.md").is_err());
    }

    #[test]
    fn allowed_environment_variables_and_network_hosts_pass() {
        let mut inner = PureHost::default();
        inner.environment.insert("LANG".into(), "C".into());
        inner.environment.insert("SECRET".into(), "s".into());
        let policy = CapabilityPolicy::deny_all()
            .allow_env("LANG")
            .allow_network_host("Example.ORG");
        let mut host = PolicyHost::new(inner, policy);
        assert_eq!(host.environment_variable("LANG").as_deref(), Some("C"));
        assert_eq!(host.environment_variable("SECRET"), None);
        // The pure host has no network: an allowed host reaches the inner host.
        let message = |result: Result<_>| match result {
            Err(Error::Http { message, .. }) => message,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            message(host.fetch_url("https://user@example.org:8443/a?b", &[])),
            "network access is not available"
        );
        assert_eq!(
            message(host.fetch_url("https://example.org.evil.com/a", &[])),
            "the capability policy does not permit this fetch"
        );
        assert_eq!(
            message(host.fetch_url("file:///etc/passwd", &[])),
            "the capability policy does not permit this fetch"
        );
    }

    #[test]
    fn url_host_reads_the_authority() {
        assert_eq!(url_host("http://a.b/c").as_deref(), Some("a.b"));
        assert_eq!(url_host("HTTPS://U:P@A.B:1/").as_deref(), Some("a.b"));
        assert_eq!(url_host("http://[::1]:80/").as_deref(), Some("::1"));
        assert_eq!(url_host("http://a.b#x@c.d").as_deref(), Some("a.b"));
        assert_eq!(url_host("ftp://a.b/"), None);
        assert_eq!(url_host("http:///x"), None);
        assert_eq!(url_host("http://evil.example\\@allowed.example/"), None);
        assert_eq!(url_host("http://evil.example\t@allowed.example/"), None);
    }

    #[cfg(unix)]
    #[test]
    fn an_allowed_process_runs() {
        let mut host = PolicyHost::new(
            NativeHost,
            CapabilityPolicy::deny_all().allow_processes(true),
        );
        let output = host.run_process("true", &[], b"").unwrap();
        assert_eq!(output.exit_code, 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_read_refuses_a_fifo_and_a_folder_without_waiting() {
        let dir = scratch("fifo");
        let fifo = dir.join("pipe");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .is_ok_and(|status| status.success());
        let mut host = PolicyHost::new(
            NativeHost,
            CapabilityPolicy::deny_all().allow_read_root(text(&dir)),
        );
        if made {
            let started = std::time::Instant::now();
            for result in [
                host.read_file_limited(&text(&fifo), 10),
                host.read_file(&text(&fifo)),
            ] {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
            }
            assert!(host.copy_file(&text(&fifo), &text(&dir.join("c"))).is_err());
            if std::env::var_os("WEAVON_TIMING").is_some() {
                assert!(started.elapsed() < std::time::Duration::from_secs(5));
            }
        }
        assert_eq!(
            host.read_file_limited(&text(&dir), 10).unwrap_err().kind(),
            io::ErrorKind::IsADirectory
        );
        // A link in the root to a file in the root reads its target.
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        std::os::unix::fs::symlink(dir.join("a.txt"), dir.join("l.txt")).unwrap();
        assert_eq!(
            host.read_file_limited(&text(&dir.join("l.txt")), 4)
                .unwrap(),
            b"a"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_only_policy_root_still_rejects_non_regular_files() {
        struct NonRegularHost {
            wrote: bool,
        }
        impl Host for NonRegularHost {
            fn path_kind(&mut self, _path: &str, _follow_links: bool) -> io::Result<PathKind> {
                Ok(PathKind::File)
            }
            fn is_regular_file(&mut self, _path: &str) -> io::Result<bool> {
                Ok(false)
            }
            fn write_file(&mut self, _path: &str, _contents: &[u8]) -> io::Result<()> {
                self.wrote = true;
                Ok(())
            }
        }
        let policy = CapabilityPolicy::deny_all().allow_write_root("/out");
        let mut host = PolicyHost::new(NonRegularHost { wrote: false }, policy);
        // Metadata probe through the policy host is denied (write-only root).
        assert_eq!(
            host.path_kind("/out/pipe", true).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        // Writing must still reject the non-regular file before calling inner.write_file.
        assert_eq!(
            host.write_file("/out/pipe", b"hi").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(!host.inner.wrote);
    }

    #[test]
    fn set_working_directory_is_denied_and_copy_file_validates_destination() {
        let dir = scratch("cwd-copy");
        let src = dir.join("src.txt");
        std::fs::write(&src, b"hello").unwrap();
        let policy = CapabilityPolicy::deny_all()
            .allow_read_root(text(&dir))
            .allow_write_root(text(&dir));
        let mut host = PolicyHost::new(NativeHost, policy);
        let cwd_before = std::env::current_dir().unwrap();
        assert_eq!(
            host.set_working_directory(&text(&dir)).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(std::env::current_dir().unwrap(), cwd_before);

        // Copying to a normal file inside the write root succeeds.
        let dst = dir.join("dst.txt");
        host.copy_file(&text(&src), &text(&dst)).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"hello");

        #[cfg(unix)]
        {
            // Copying onto a symlink inside the write root must be rejected
            // without overwriting its target.
            let target = dir.join("target.txt");
            std::fs::write(&target, b"keep").unwrap();
            let link = dir.join("link.txt");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert_eq!(
                host.copy_file(&text(&src), &text(&link))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(std::fs::read(&target).unwrap(), b"keep");
            // A non-regular destination like a directory must fail `ensure_writable_regular`.
            let subdir = dir.join("sub");
            std::fs::create_dir(&subdir).unwrap();
            assert_eq!(
                host.copy_file(&text(&src), &text(&subdir))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::IsADirectory
            );
            // Also verify `copy_file` refuses a non-regular target via a mock host.
            struct NonRegCopy {
                copied: bool,
                canonical_to: String,
            }
            impl Host for NonRegCopy {
                fn path_kind(&mut self, _path: &str, _follow_links: bool) -> io::Result<PathKind> {
                    Ok(PathKind::File)
                }
                fn is_regular_file(&mut self, path: &str) -> io::Result<bool> {
                    Ok(path.ends_with("src.txt"))
                }
                fn copy_file(&mut self, _from: &str, to: &str) -> io::Result<()> {
                    self.copied = true;
                    self.canonical_to = to.to_owned();
                    Ok(())
                }
            }
            let policy = CapabilityPolicy::deny_all()
                .allow_read_root("/work")
                .allow_write_root("/work");
            let mut mock = PolicyHost::new(
                NonRegCopy {
                    copied: false,
                    canonical_to: String::new(),
                },
                policy,
            );
            assert_eq!(
                mock.copy_file("/work/src.txt", "/work/sub/../fifo")
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
            assert!(!mock.inner.copied);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
#[path = "policy_windows_tests.rs"]
mod windows_tests;
