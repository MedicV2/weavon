use std::io;
use std::sync::Arc;

use weavon_ast::Text;

use crate::error::Result;
use crate::logging::LogMessage;

use super::{
    Accounts, EntryAccess, FetchRequest, FetchResponse, Host, PathKind, PathTimes, ProcessOutput,
    ProcessRequest, StandardStream, Timestamp,
};

/// Why a [`StartGuard`] stops a start.
///
/// A host gives [`StartRefusal::Refused`] as an error of the kind
/// [`io::ErrorKind::Other`] that holds this value.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StartRefusal {
    /// No folder of the `PATH` with an absolute path holds the program.
    NotFound(String),
    /// The guard refuses the file, with the reason.
    Refused(String),
}

impl std::fmt::Display for StartRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartRefusal::NotFound(message) | StartRefusal::Refused(message) => {
                f.write_str(message)
            }
        }
    }
}

impl std::error::Error for StartRefusal {}

impl From<StartRefusal> for io::Error {
    fn from(refusal: StartRefusal) -> io::Error {
        match refusal {
            StartRefusal::NotFound(message) => io::Error::new(io::ErrorKind::NotFound, message),
            refused @ StartRefusal::Refused(_) => io::Error::other(refused),
        }
    }
}

/// Decides which file a program request of a [`Context`] starts.
///
/// [`Context`]: super::Context
pub trait StartGuard: Send + Sync {
    /// Returns the file to start for `request`.
    ///
    /// # Errors
    ///
    /// A program that the guard refuses gives the refusal with the reason.
    fn program(&self, request: &ProcessRequest<'_>) -> std::result::Result<Text, StartRefusal>;

    /// Checks `contents`, the bytes of the file `path` that the caller read
    /// and runs itself, for example a WebAssembly module. The default checks
    /// the file at `path`.
    ///
    /// # Errors
    ///
    /// A file that the guard refuses gives the refusal with the reason.
    fn contents(&self, path: &str, contents: &[u8]) -> std::result::Result<(), StartRefusal> {
        let _ = contents;
        self.program(&plain_request(path)).map(drop)
    }
}

/// The host of a [`Context`]. Each start of a program goes through its
/// guard, also after [`Context::replace_host`], which changes only the inner
/// host.
///
/// [`Context`]: super::Context
/// [`Context::replace_host`]: super::Context::replace_host
pub(super) struct GuardedHost {
    pub(super) host: Box<dyn Host>,
    pub(super) guard: Option<Arc<dyn StartGuard>>,
}

impl GuardedHost {
    fn checked(&self, request: &ProcessRequest<'_>) -> io::Result<Option<Text>> {
        self.guard
            .as_ref()
            .map(|guard| guard.program(request))
            .transpose()
            .map_err(io::Error::from)
    }

    pub(super) fn check_file(&self, path: &str) -> io::Result<()> {
        self.checked(&plain_request(path)).map(drop)
    }

    pub(super) fn check_contents(&self, path: &str, contents: &[u8]) -> io::Result<()> {
        match &self.guard {
            Some(guard) => guard.contents(path, contents).map_err(io::Error::from),
            None => Ok(()),
        }
    }

    fn check_fetch(&self, url: &str) -> Result<()> {
        match &self.guard {
            Some(guard) => guard
                .program(&plain_request("curl"))
                .map(drop)
                .map_err(|refusal| super::net::http_error(url, refusal.to_string())),
            None => Ok(()),
        }
    }
}

/// Returns the file of the program `name` in a folder of `path_variable`
/// that has an absolute path. A relative folder, for example `.`, never gives
/// a program.
pub fn find_on_absolute_path<H: Host + ?Sized>(
    name: &str,
    path_variable: &str,
    host: &mut H,
) -> Option<String> {
    let separator = if cfg!(windows) { ';' } else { ':' };
    path_variable
        .split(separator)
        .filter(|dir| !dir.is_empty() && std::path::Path::new(dir).is_absolute())
        .find_map(|dir| {
            let file = weavon_ast::join_text!(dir, "/", name);
            if host.file_exists(&file) {
                return Some(file);
            }
            let exe = weavon_ast::join_text!(file, ".exe");
            (cfg!(windows) && host.file_exists(&exe)).then_some(exe)
        })
}

fn plain_request(program: &str) -> ProcessRequest<'_> {
    ProcessRequest {
        program,
        arguments: &[],
        input: &[],
        working_directory: None,
        environment: &[],
        max_stdout_bytes: None,
        max_stderr_bytes: None,
    }
}

fn with_program<'a>(request: &ProcessRequest<'a>, program: &'a str) -> ProcessRequest<'a> {
    ProcessRequest {
        program,
        ..*request
    }
}

impl Host for GuardedHost {
    fn is_sandboxed(&self) -> bool {
        self.host.is_sandboxed()
    }

    fn read_file(&mut self, path: &str) -> io::Result<Vec<u8>> {
        self.host.read_file(path)
    }

    fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        self.host.read_file_limited(path, max_bytes)
    }

    fn read_font(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        self.host.read_font(path, max_bytes)
    }

    fn read_regular_file(&mut self, path: &str, max_bytes: Option<usize>) -> io::Result<Vec<u8>> {
        self.host.read_regular_file(path, max_bytes)
    }

    fn file_exists(&mut self, path: &str) -> bool {
        self.host.file_exists(path)
    }

    fn write_file(&mut self, path: &str, contents: &[u8]) -> io::Result<()> {
        self.host.write_file(path, contents)
    }

    fn write_media_file(
        &mut self,
        root_dir: &str,
        rel_path: &str,
        contents: &[u8],
    ) -> io::Result<()> {
        self.host.write_media_file(root_dir, rel_path, contents)
    }

    fn fetch_url(
        &mut self,
        url: &str,
        headers: &[(Text, Text)],
    ) -> Result<(Vec<u8>, Option<Text>)> {
        self.check_fetch(url)?;
        self.host.fetch_url(url, headers)
    }

    fn supports_single_hop_fetch(&self) -> bool {
        self.host.supports_single_hop_fetch()
    }

    fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<FetchResponse> {
        self.check_fetch(request.url)?;
        self.host.fetch(request)
    }

    fn fetch_with_idle(
        &mut self,
        request: &FetchRequest<'_>,
        idle_timeout: Option<std::time::Duration>,
    ) -> Result<FetchResponse> {
        self.check_fetch(request.url)?;
        self.host.fetch_with_idle(request, idle_timeout)
    }

    fn current_time(&mut self) -> Timestamp {
        self.host.current_time()
    }

    fn random_bytes(&mut self, count: usize) -> Vec<u8> {
        self.host.random_bytes(count)
    }

    fn environment_variable(&mut self, name: &str) -> Option<Text> {
        self.host.environment_variable(name)
    }

    fn show_log_message(&mut self, message: &LogMessage) {
        self.host.show_log_message(message);
    }

    fn show_process_stderr(&mut self, bytes: &[u8]) {
        self.host.show_process_stderr(bytes);
    }

    fn write_standard_stream(&mut self, stream: StandardStream, bytes: &[u8]) {
        self.host.write_standard_stream(stream, bytes);
    }

    fn list_directory(&mut self, path: &str) -> io::Result<Vec<Text>> {
        self.host.list_directory(path)
    }

    fn create_directory(&mut self, path: &str, parents: bool) -> io::Result<()> {
        self.host.create_directory(path, parents)
    }

    fn remove_file(&mut self, path: &str) -> io::Result<()> {
        self.host.remove_file(path)
    }

    fn remove_directory(&mut self, path: &str, recursive: bool) -> io::Result<()> {
        self.host.remove_directory(path, recursive)
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.host.rename(from, to)
    }

    fn copy_file(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.host.copy_file(from, to)
    }

    fn path_kind(&mut self, path: &str, follow_links: bool) -> io::Result<PathKind> {
        self.host.path_kind(path, follow_links)
    }

    fn is_regular_file(&mut self, path: &str) -> io::Result<bool> {
        self.host.is_regular_file(path)
    }

    fn path_times(&mut self, path: &str) -> io::Result<PathTimes> {
        self.host.path_times(path)
    }

    fn canonical_path(&mut self, path: &str) -> io::Result<Text> {
        self.host.canonical_path(path)
    }

    fn read_link(&mut self, path: &str) -> io::Result<Text> {
        self.host.read_link(path)
    }

    fn entry_access(&mut self, paths: &[&str]) -> io::Result<Vec<EntryAccess>> {
        self.host.entry_access(paths)
    }

    fn accounts(&mut self) -> io::Result<Accounts> {
        self.host.accounts()
    }

    fn user_id(&mut self) -> io::Result<u32> {
        self.host.user_id()
    }

    fn working_directory(&mut self) -> io::Result<Text> {
        self.host.working_directory()
    }

    fn set_working_directory(&mut self, path: &str) -> io::Result<()> {
        self.host.set_working_directory(path)
    }

    fn environment(&mut self) -> io::Result<Vec<(Text, Text)>> {
        self.host.environment()
    }

    fn set_environment_variable(&mut self, name: &str, value: Option<&str>) -> io::Result<()> {
        self.host.set_environment_variable(name, value)
    }

    fn run_process(
        &mut self,
        program: &str,
        arguments: &[Text],
        input: &[u8],
    ) -> io::Result<ProcessOutput> {
        self.run_process_with(&ProcessRequest {
            program,
            arguments,
            input,
            working_directory: None,
            environment: &[],
            max_stdout_bytes: None,
            max_stderr_bytes: None,
        })
    }

    fn run_process_with(&mut self, request: &ProcessRequest<'_>) -> io::Result<ProcessOutput> {
        match self.checked(request)? {
            Some(program) => self.host.run_process_with(&with_program(request, &program)),
            None => self.host.run_process_with(request),
        }
    }

    fn run_process_until(
        &mut self,
        request: &ProcessRequest<'_>,
        deadline: Option<std::time::Instant>,
        cancel: Option<&crate::CancelToken>,
    ) -> io::Result<ProcessOutput> {
        match self.checked(request)? {
            Some(program) => {
                self.host
                    .run_process_until(&with_program(request, &program), deadline, cancel)
            }
            None => self.host.run_process_until(request, deadline, cancel),
        }
    }

    fn run_process_with_idle(
        &mut self,
        request: &ProcessRequest<'_>,
        idle_timeout: Option<std::time::Duration>,
    ) -> io::Result<ProcessOutput> {
        match self.checked(request)? {
            Some(program) => self
                .host
                .run_process_with_idle(&with_program(request, &program), idle_timeout),
            None => self.host.run_process_with_idle(request, idle_timeout),
        }
    }

    fn create_temporary_directory(&mut self, parent: &str, template: &str) -> io::Result<Text> {
        self.host.create_temporary_directory(parent, template)
    }

    fn processor_time(&mut self) -> io::Result<std::time::Duration> {
        self.host.processor_time()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::{CancelToken, Context, PureHost};

    struct Recorder(Arc<Mutex<Vec<String>>>);

    impl Host for Recorder {
        fn run_process_with(&mut self, request: &ProcessRequest<'_>) -> io::Result<ProcessOutput> {
            self.0.lock().unwrap().push(request.program.to_owned());
            Ok(ProcessOutput {
                exit_code: 0,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        }

        fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<FetchResponse> {
            self.0.lock().unwrap().push(request.url.to_owned());
            Err(super::super::net::http_error(request.url, "no network"))
        }
    }

    struct OnlyTools;

    impl StartGuard for OnlyTools {
        fn program(&self, request: &ProcessRequest<'_>) -> std::result::Result<Text, StartRefusal> {
            match request.program {
                "tool" => Ok("/bin/tool".into()),
                other => Err(StartRefusal::Refused(format!("{other} is refused"))),
            }
        }
    }

    fn starts(context: &mut Context, program: &str) -> Vec<io::Result<ProcessOutput>> {
        let request = ProcessRequest {
            program,
            arguments: &[],
            input: b"",
            working_directory: None,
            environment: &[],
            max_stdout_bytes: None,
            max_stderr_bytes: None,
        };
        let host = context.host();
        vec![
            host.run_process(program, &[], b""),
            host.run_process_with(&request),
            host.run_process_until(&request, None, Some(&CancelToken::new())),
            host.run_process_with_idle(&request, None),
        ]
    }

    #[test]
    fn each_start_of_a_context_goes_through_its_guard_after_a_change_of_host() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut context = Context::new(Box::new(PureHost::default()));
        context.set_start_guard(Arc::new(OnlyTools));
        context.replace_host(Box::new(Recorder(Arc::clone(&seen))));
        for result in starts(&mut context, "./evil") {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Other);
            assert_eq!(error.to_string(), "./evil is refused");
        }
        assert!(starts(&mut context, "tool").iter().all(io::Result::is_ok));
        context.with_host_layer(
            |lent| Box::new(lent),
            |context| {
                assert!(starts(context, "./evil").iter().all(io::Result::is_err));
            },
        );
        assert_eq!(*seen.lock().unwrap(), vec!["/bin/tool"; 4]);
    }

    #[test]
    fn a_step_without_the_guard_starts_each_program_and_then_the_guard_comes_back() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut context = Context::new(Box::new(Recorder(Arc::clone(&seen))));
        context.set_start_guard(Arc::new(OnlyTools));
        context.without_start_guard(|context| {
            assert!(context.start_guard().is_none());
            assert!(starts(context, "./mine").iter().all(io::Result::is_ok));
        });
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            context.without_start_guard(|_| panic!("the step stops"))
        }));
        assert!(stopped.is_err());
        assert!(
            starts(&mut context, "./mine")
                .iter()
                .all(io::Result::is_err)
        );
        assert_eq!(*seen.lock().unwrap(), vec!["./mine"; 4]);
    }

    #[test]
    fn a_fetch_of_a_context_checks_its_curl_with_the_guard() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut context = Context::new(Box::new(Recorder(Arc::clone(&seen))));
        context.set_start_guard(Arc::new(OnlyTools));
        let url = "http://a.example/x";
        let refused = context.host().fetch(&FetchRequest::new(url, &[]));
        assert!(refused.is_err_and(|error| error.to_string().contains("curl is refused")),);
        assert!(context.host().fetch_url(url, &[]).is_err());
        assert!(seen.lock().unwrap().is_empty());
    }
}
