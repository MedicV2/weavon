//! The system access of full mode that the `Host` contract of `weavon-core`
//! does not give: the copy of a file through a temporary file, the
//! environment of `pandoc.system.with_environment`, and processes with a
//! working directory, an environment and the standard error of Pandoc.
//!
//! Pandoc changes the environment of its process in `with_environment`.
//! A change of the process environment is `unsafe` in Rust when other
//! threads run, so this state keeps the replacement and gives it to each
//! child process. The coordinator decides whether these parts move into
//! the `Host` contract (report of session 5).

use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::process::{Command, Stdio};
use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::{IntoText, text_from};

use weavon_ast::{SortCold as _, Text};
use weavon_core::{ProcessOutput, ProcessRequest, StartGuard};

/// Names and values of environment variables, kept sorted by name.
pub(crate) type Variables = Vec<(String, String)>;

/// Inserts or replaces an environment variable in sorted order.
pub(crate) fn set_variable(vars: &mut Variables, name: String, value: String) {
    match vars.binary_search_by(|(k, _)| k.cmp(&name)) {
        Ok(idx) => vars[idx].1 = value,
        Err(idx) => vars.insert_at(idx, (name, value)),
    }
}

/// Converts a list of `(name, value)` pairs into a sorted [`Variables`] list,
/// keeping the last value for duplicate names.
pub(crate) fn variables_from_pairs(mut pairs: Vec<(String, String)>) -> Variables {
    pairs.sort_cold_by(|a, b| a.0.cmp(&b.0));
    pairs.dedup_by(|later, earlier| {
        if later.0 == earlier.0 {
            earlier.1 = std::mem::take(&mut later.1);
            true
        } else {
            false
        }
    });
    pairs
}

/// The environment that the system functions of one Lua state see.
#[derive(Debug, Default)]
pub(crate) struct Os {
    /// The environment of the innermost `with_environment`, or `None` for
    /// the environment of the process.
    replaced: Option<Variables>,
    /// The environments to restore, the innermost last.
    saved: Vec<Option<Variables>>,
    host_directory: Option<String>,
}

/// Where the standard error of a child process goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorStream {
    /// Into [`ProcessOutput::stderr`], as `pandoc.system.command` needs.
    Capture,
    /// Into the standard error of this process, as `pandoc.pipe` needs.
    Inherit,
}

/// The process options of `pandoc.system.command`.
#[derive(Debug, Default)]
pub(crate) struct ProcessOptions {
    /// The working directory of the child.
    pub(crate) cwd: Option<String>,
    /// The whole environment of the child.
    pub(crate) environment: Option<Variables>,
}

/// A failed step of [`copy_file`], with the path and the operation that
/// GHC shows in its message.
#[derive(Debug)]
pub(crate) struct CopyFailure {
    /// The path at the start of the message, if GHC shows one.
    pub(crate) path: Option<String>,
    /// The names of the operations, outermost first.
    pub(crate) operation: String,
    /// The error of the step.
    pub(crate) error: io::Error,
}

impl Os {
    pub(crate) fn set_host_directory(&mut self, directory: Option<String>) {
        self.host_directory = directory;
    }

    pub(crate) fn resolve(&self, path: &str) -> String {
        match &self.host_directory {
            Some(directory) => resolve_in(directory, path),
            None => path.to_owned(),
        }
    }

    /// Each variable with its value. Each byte of a name or a value that is
    /// not part of valid UTF-8 gives one U+FFFD, as in Pandoc.
    pub(crate) fn variables(&self) -> Vec<(String, String)> {
        match &self.replaced {
            Some(variables) => variables
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            None => std::env::vars_os()
                .map(|(name, value)| (os_text(&name), os_text(&value)))
                .collect(),
        }
    }

    /// The bytes of one variable.
    pub(crate) fn variable(&self, name: &str) -> Option<Vec<u8>> {
        match &self.replaced {
            Some(variables) => variables
                .binary_search_by(|(k, _)| k.as_str().cmp(name))
                .ok()
                .map(|idx| variables[idx].1.as_bytes().to_vec()),
            None => std::env::var_os(name).map(|value| os_bytes(&value)),
        }
    }

    /// The text of one variable.
    pub(crate) fn variable_text(&self, name: &str) -> Option<String> {
        self.variable(name)
            .map(|bytes| crate::peek::text_from_bytes(&bytes).into_string())
    }

    /// Starts the environment of a `with_environment` call.
    pub(crate) fn enter(&mut self, variables: Variables) {
        crate::steps::add(variables.len() + self.saved.len() + 1);
        self.saved.push(self.replaced.replace(variables));
    }

    /// Restores the environment before the innermost [`Os::enter`].
    pub(crate) fn leave(&mut self) {
        self.replaced = self.saved.pop().flatten();
    }

    /// A shell command that runs `command` with the replaced environment,
    /// for `io.popen` and `os.execute` of the Lua library. Without a
    /// replacement the command stays as it is.
    ///
    /// `None`: the shell cannot get the environment in the command text.
    /// `cmd.exe` reads quotes, `&`, `|` and `%NAME%` in each value, so on
    /// Windows the prelude runs the command with [`Os::run_shell`], which
    /// gives the environment to the process and not to the command text.
    pub(crate) fn shell_command(&self, command: &str) -> Option<String> {
        if self.replaced.is_none() && self.host_directory.is_none() {
            return Some(command.to_string());
        }
        if cfg!(windows) || emulated_shell() {
            return None;
        }
        let command = match &self.replaced {
            Some(variables) => posix_command(&env_program(), variables, command),
            None => command.to_string(),
        };
        Some(match &self.host_directory {
            Some(directory) => format!("cd {} && {command}", shell_quote(directory)),
            None => command,
        })
    }

    /// Runs `command` with the shell of the system (`cmd.exe /c` on
    /// Windows, `/bin/sh -c` elsewhere) and the replaced environment, and
    /// waits for its end. `input` goes to the standard input of the command;
    /// without it the command reads the standard input of this process.
    /// With `capture` the result has the standard output of the command;
    /// else the output goes to the standard output of this process.
    pub(crate) fn run_shell(
        &self,
        command: &str,
        input: Option<&[u8]>,
        capture: bool,
    ) -> io::Result<ProcessOutput> {
        let mut process = shell_process(command);
        if let Some(directory) = &self.host_directory {
            process.current_dir(directory);
        }
        if let Some(variables) = &self.replaced {
            process
                .env_clear()
                .envs(variables.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        }
        process
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::inherit()
            })
            .stdout(if capture {
                Stdio::piped()
            } else {
                Stdio::inherit()
            })
            .stderr(Stdio::inherit());
        finish(process, input.unwrap_or_default())
    }

    /// Runs a program with arguments, writes `input` to its standard input,
    /// and waits for its end.
    pub(crate) fn run_process(
        &self,
        guard: Option<&dyn StartGuard>,
        program: &str,
        arguments: &[String],
        input: &[u8],
        options: &ProcessOptions,
        errors: ErrorStream,
    ) -> io::Result<ProcessOutput> {
        let variables = options.environment.as_ref().or(self.replaced.as_ref());
        let cwd = match &options.cwd {
            Some(directory) => Some(self.resolve(directory)),
            None => self.host_directory.clone(),
        };
        let file = match guard {
            Some(guard) => {
                let path = variables.map(|variables| {
                    let value = variables
                        .iter()
                        .find(|(name, _)| is_path(name))
                        .map(|(_, value)| text_from(value.as_str()));
                    (text_from("PATH"), value)
                });
                let arguments: Vec<Text> =
                    arguments.iter().map(|a| a.as_str().into_text()).collect();
                let request = ProcessRequest {
                    program,
                    arguments: &arguments,
                    input,
                    working_directory: cwd.as_deref(),
                    environment: path.as_slice(),
                    max_stdout_bytes: None,
                    max_stderr_bytes: None,
                };
                guard.program(&request)?.into_string()
            }
            None => program.to_owned(),
        };
        let file = match (&self.host_directory, &cwd) {
            (Some(_), Some(directory)) if file.contains(['/', '\\']) => {
                resolve_in(directory, &file)
            }
            _ => file,
        };
        let mut command = Command::new(file);
        command
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(match errors {
                ErrorStream::Capture => Stdio::piped(),
                ErrorStream::Inherit => Stdio::inherit(),
            });
        if let Some(directory) = &cwd {
            command.current_dir(directory);
        }
        if let Some(variables) = variables {
            command
                .env_clear()
                .envs(variables.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        }
        finish(command, input)
    }
}

fn resolve_in(directory: &str, path: &str) -> String {
    if path.is_empty() || std::path::Path::new(path).is_absolute() {
        return path.to_owned();
    }
    std::path::Path::new(directory)
        .join(path)
        .to_string_lossy()
        .into_owned()
}

fn is_path(name: &str) -> bool {
    if cfg!(windows) {
        name.eq_ignore_ascii_case("PATH")
    } else {
        name == "PATH"
    }
}

/// Starts `command`, writes `input` to its standard input if it has a pipe
/// there, and waits for its end.
fn finish(mut command: Command, input: &[u8]) -> io::Result<ProcessOutput> {
    let mut child = command.spawn()?;
    let stdin = child.stdin.take();
    let output = std::thread::scope(|scope| {
        // A separate writer, so that a process that writes much output
        // before it reads all of its input does not block both sides.
        if let Some(mut stdin) = stdin {
            scope.spawn(move || {
                // The process can end before it reads all of its input.
                let _ = stdin.write_all(input);
            });
        }
        child.wait_with_output()
    })?;
    Ok(ProcessOutput {
        exit_code: exit_code(output.status),
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

/// The process of the system shell for `command`. The command text goes to
/// `cmd.exe` as it is, as the C library gives it for `system` and `popen`.
#[cfg(windows)]
fn shell_process(command: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let shell = std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into());
    let mut process = Command::new(shell);
    process.arg("/c").raw_arg(command);
    process
}

/// The process of the system shell for `command`.
#[cfg(not(windows))]
fn shell_process(command: &str) -> Command {
    let mut process = Command::new("/bin/sh");
    process.arg("-c").arg(command);
    process
}

#[cfg(test)]
thread_local! {
    /// Makes the tests of this thread use [`Os::run_shell`] as on Windows.
    pub(crate) static EMULATED_SHELL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// True when the prelude runs the shell commands of `with_environment`
/// with [`Os::run_shell`] on a system other than Windows (tests only).
fn emulated_shell() -> bool {
    #[cfg(test)]
    {
        EMULATED_SHELL.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// Copies a file as the `copyFile` of the Haskell package `directory`
/// does: into a new temporary file in the folder of the target, then a
/// rename onto the target. So a copy of a file onto itself keeps its
/// contents, and a failed copy leaves the target as it was.
pub(crate) fn copy_file(source: &str, target: &str) -> Result<(), CopyFailure> {
    const STEM: &str = "copyFile:atomicCopyFileContents:withReplacementFile";
    let fail = |path: Option<&str>, step: &str, error: io::Error| CopyFailure {
        path: path.map(str::to_string),
        operation: weavon_ast::join_text!(STEM, ":", step),
        error,
    };
    let directory =
        crate::path::rules::take_directory(weavon_core::search_path::Platform::current(), target);
    let (temporary, mut file) =
        temporary_file(&directory).map_err(|e| fail(Some(&directory), "openBinaryTempFile", e))?;
    let copied = (|| {
        let mut input = std::fs::File::open(source).map_err(|e| {
            if cfg!(windows)
                && e.kind() == io::ErrorKind::PermissionDenied
                && std::path::Path::new(source).is_dir()
            {
                fail(
                    None,
                    "copyFileToHandle:openFile",
                    io::Error::from(io::ErrorKind::IsADirectory),
                )
            } else {
                fail(Some(source), "copyFileToHandle:openFdAt", e)
            }
        })?;
        let metadata = input
            .metadata()
            .map_err(|e| fail(Some(source), "copyFileToHandle:openFdAt", e))?;
        if metadata.is_dir() {
            return Err(fail(
                None,
                "copyFileToHandle:openFile",
                io::Error::from(io::ErrorKind::IsADirectory),
            ));
        }
        io::copy(&mut input, &mut file)
            .map_err(|e| fail(Some(source), "copyFileToHandle:hGetBuf", e))?;
        drop(file);
        // Pandoc copies the permissions too. A file system without them
        // (exFAT) refuses the change, and the copy is still correct.
        let _ = std::fs::set_permissions(&temporary, metadata.permissions());
        std::fs::rename(&temporary, target).map_err(|e| {
            if e.kind() == io::ErrorKind::IsADirectory
                || (cfg!(windows)
                    && e.kind() == io::ErrorKind::PermissionDenied
                    && std::path::Path::new(target).is_dir())
            {
                fail(
                    Some(target),
                    "renameFile",
                    io::Error::from(io::ErrorKind::IsADirectory),
                )
            } else {
                fail(
                    None,
                    &weavon_ast::join_text!(
                        "renameFile:renamePath:rename '",
                        temporary,
                        "' to '",
                        target,
                        "'"
                    ),
                    e,
                )
            }
        })
    })();
    if copied.is_err() {
        // The temporary file of a failed copy is ours; its removal cannot
        // change the result.
        let _ = std::fs::remove_file(&temporary);
    }
    copied
}

/// Makes a new file `.copyFileNUMBER-COUNT.tmp` in `directory`.
fn temporary_file(directory: &str) -> io::Result<(String, std::fs::File)> {
    let process = std::process::id();
    let mut last_error = io::Error::from(io::ErrorKind::AlreadyExists);
    for count in 0..100_u32 {
        let path = format!("{directory}/.copyFile{process}-{count}.tmp");
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last_error = error,
            Err(error) => return Err(error),
        }
    }
    Err(last_error)
}

/// Returns the first executable `env` in a folder of the `PATH` variable
/// of this process, or `/usr/bin/env`. A Nix build sandbox has no
/// `/usr/bin/env`.
fn env_program() -> String {
    std::env::var_os("PATH")
        .and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|folder| folder.join("env"))
                .find(|path| is_executable(path))
        })
        .and_then(|path| path.to_str().map(str::to_owned))
        .unwrap_or_else(|| "/usr/bin/env".to_owned())
}

/// True when `path` is a regular file that the system can run. On Unix one
/// of its execute bits must be set, so that a plain file named `env` early
/// in `PATH` does not hide the program.
fn is_executable(path: &std::path::Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

/// A POSIX shell command that runs `command` with only `variables`.
fn posix_command(env: &str, variables: &Variables, command: &str) -> String {
    let mut text = weavon_ast::join_text!("exec ", shell_quote(env), " -i --");
    for (name, value) in variables {
        text.push(' ');
        text.push_str(&shell_quote(&weavon_ast::join_text!(name, "=", value)));
    }
    text.push_str(" /bin/sh -c ");
    text.push_str(&shell_quote(command));
    text
}

/// A word in single quotes for `/bin/sh`.
fn shell_quote(word: &str) -> String {
    weavon_ast::join_text!("'", word.replace('\'', r"'\''"), "'")
}

#[cfg(unix)]
fn os_bytes(text: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    text.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn os_bytes(text: &OsStr) -> Vec<u8> {
    text.to_string_lossy().into_owned().into_bytes()
}

fn os_text(text: &OsString) -> String {
    (crate::peek::text_from_bytes(&os_bytes(text))).into_string()
}

#[cfg(unix)]
fn exit_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .or_else(|| status.signal().map(|signal| -signal))
        .unwrap_or(-1)
}

#[cfg(not(unix))]
fn exit_code(status: std::process::ExitStatus) -> i32 {
    status.code().unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variables() -> Variables {
        Variables::from([
            ("A".to_owned(), "x y".to_owned()),
            ("B".to_owned(), "it's".to_owned()),
        ])
    }

    #[test]
    fn the_posix_command_runs_the_shell_with_only_the_variables() {
        assert_eq!(
            posix_command("/nix/store/coreutils/bin/env", &variables(), "echo $A"),
            "exec '/nix/store/coreutils/bin/env' -i -- 'A=x y' 'B=it'\\''s' /bin/sh -c 'echo $A'"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_env_program_is_executable() {
        use std::os::unix::fs::PermissionsExt;
        assert!(is_executable(std::path::Path::new(&env_program())));
        // A regular file without an execute bit, and a folder, are no
        // programs.
        let dir = std::env::temp_dir().join(format!("weavon-lua-os-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let [program, plain] = ["program", "plain"].map(|name| dir.join(name));
        for (path, mode) in [(&program, 0o755), (&plain, 0o644)] {
            std::fs::write(path, "").unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let found = [&program, &plain, &dir].map(|path| is_executable(path));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, [true, false, false]);
    }
}
