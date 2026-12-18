//! The child process of a command-line conversion with a memory limit.
//!
//! Above two times the limit the allocator refuses an allocation, and the
//! standard library aborts the process. Only a parent can then give the
//! named error, so the `weavon` program runs a conversion with a limit in a
//! child process of itself.

use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, Command, ExitStatus, Stdio};
use std::sync::OnceLock;
use weavon::ast::slicing::SliceExt as _;

use weavon::memory::{ALLOCATION_FAILURE, MEMORY_EXIT_CODE, MemoryLimit, STOP_MARK};

use super::OnStop;

const CHILD_ARGUMENT: &str = "__weavon-limited";

const RECORD_VARIABLE: &str = "WEAVON_OUTPUT_RECORD";

const UNFORWARDED_STDERR_BYTES: usize = 4096;

#[cfg(unix)]
const PARENT_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// Lines of standard error that start with this mark carry a stage of the
/// conversion from the child to the parent, which draws it.
const STAGE_MARK: &[u8] = b"\0weavon-stage\0";

/// What the standard error of the parent is, as the child sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stream {
    Pipe,
    Terminal,
    /// A terminal with a progress drawing of the parent. The child sends
    /// its stages to the parent.
    Drawing,
}

enum Role {
    Parent { args: Vec<String> },
    Child { stream: Stream, record: PathBuf },
}

static ROLE: OnceLock<Role> = OnceLock::new();

/// Sets the role of the `weavon` program from its arguments, and returns the
/// arguments of the conversion. A child gets its arguments without the child
/// marker and the standard error kind.
pub fn enter(args: Vec<String>) -> Vec<String> {
    let record = std::env::var_os(RECORD_VARIABLE).map(PathBuf::from);
    let (role, args) = match record.and_then(|record| Some((record, child_args(&args)?))) {
        Some((record, (stream, child_args))) => {
            super::count_from_now();
            end_with_parent();
            (Role::Child { stream, record }, child_args)
        }
        None => (Role::Parent { args: args.clone() }, args),
    };
    let _ = ROLE.set(role);
    args
}

fn child_args(args: &[String]) -> Option<(Stream, Vec<String>)> {
    let [_, marker, program, stderr, rest @ ..] = args else {
        return None;
    };
    (marker == CHILD_ARGUMENT).then(|| {
        let args = std::iter::once(program).chain(rest).cloned().collect();
        let stream = match stderr.as_str() {
            "tty" => Stream::Terminal,
            "drawing" => Stream::Drawing,
            _ => Stream::Pipe,
        };
        (stream, args)
    })
}

pub(crate) fn limit(limit: MemoryLimit, report: String) -> io::Result<Option<i32>> {
    match ROLE.get() {
        Some(Role::Parent { args }) => run_child(args, &report).map(Some),
        Some(Role::Child { .. }) => super::start_watch(limit, OnStop::Mark).map(|()| None),
        None => {
            let report = weavon::terminal_text(&report).into_owned();
            super::start_watch(limit, OnStop::Report(report.into_bytes().into())).map(|()| None)
        }
    }
}

pub(crate) fn in_child() -> bool {
    matches!(ROLE.get(), Some(Role::Child { .. }))
}

pub(crate) fn stderr_is_terminal() -> bool {
    match ROLE.get() {
        Some(Role::Child { stream, .. }) => *stream != Stream::Pipe,
        _ => io::stderr().is_terminal(),
    }
}

/// Returns `true` in a child whose parent draws the stages of the
/// conversion.
pub(crate) fn sends_stages() -> bool {
    matches!(
        ROLE.get(),
        Some(Role::Child {
            stream: Stream::Drawing,
            ..
        })
    )
}

/// Sends the start of a stage to the parent as one line of standard error.
pub(crate) fn send_stage(stage: &str, message: Option<&str>) {
    let mut line = STAGE_MARK.to_vec();
    line.extend_from_slice(stage.as_bytes());
    if let Some(message) = message {
        line.push(0);
        line.extend_from_slice(message.replace(['\n', '\r', '\0'], " ").as_bytes());
    }
    line.push(b'\n');
    let _ = io::stderr().lock().write_all(&line);
}

pub(crate) fn record_output(path: &Path) {
    let Some(Role::Child { record, .. }) = ROLE.get() else {
        return;
    };
    let Ok(path) = std::path::absolute(path) else {
        return;
    };
    let made: Vec<&Path> = path
        .ancestors()
        .filter(|path| fs::symlink_metadata(path).is_err())
        .collect();
    let mut text = String::new();
    for path in made.into_iter().rev() {
        text.push_str(&path.to_string_lossy());
        text.push('\0');
    }
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(record)
        .and_then(|mut file| file.write_all(text.as_bytes()));
}

fn remove_recorded(record: &Path) {
    let Ok(text) = fs::read_to_string(record) else {
        return;
    };
    for path in text.split('\0').rev().filter(|path| !path.is_empty()) {
        let _ = match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() => fs::remove_dir(path),
            Ok(_) => fs::remove_file(path),
            Err(_) => Ok(()),
        };
    }
}

fn run_child(args: &[String], report: &str) -> io::Result<i32> {
    let program = args.first().map_or("weavon", String::as_str);
    let drawing = crate::terminal::draws_stages();
    let stderr = if drawing {
        "drawing"
    } else if io::stderr().is_terminal() {
        "tty"
    } else {
        "pipe"
    };
    let record = std::env::temp_dir().join(format!(
        "weavon-outputs-{}-{:016x}",
        std::process::id(),
        RandomState::new().hash_one(0_u8)
    ));
    let mut child = Command::new(super::this_program()?)
        .args([CHILD_ARGUMENT, program, stderr])
        .args(args.get(1..).unwrap_or_default())
        .env(RECORD_VARIABLE, &record)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::piped())
        .spawn()?;
    let stderr = child
        .stderr
        .take()
        .map(|stderr| forward(stderr, drawing))
        .unwrap_or_default();
    let code = child.wait().map(|status| {
        if memory_stop(status, &stderr) {
            remove_recorded(&record);
            let _ = crate::stderr::text(report);
            return MEMORY_EXIT_CODE;
        }
        crate::stderr::child(&stderr.from_allocation_failure);
        status.code().unwrap_or_else(|| signal_exit_code(status))
    });
    let _ = fs::remove_file(&record);
    code
}

#[derive(Default)]
struct Unforwarded {
    from_allocation_failure: Vec<u8>,
    stop_marked: bool,
}

/// Copies the standard error of the child to the standard error of this
/// process. When this process draws, the lines with [`STAGE_MARK`] name the
/// stages of the drawing and are not copied.
fn forward(stderr: ChildStderr, drawing: bool) -> Unforwarded {
    let mut reader = BufReader::new(stderr);
    let mut line = Vec::new();
    let mut unforwarded = Unforwarded::default();
    while matches!(reader.read_until(b'\n', &mut line), Ok(1..)) {
        let stage = (drawing && unforwarded.from_allocation_failure.is_empty())
            .then(|| find(&line, STAGE_MARK))
            .flatten();
        if find(&line, STOP_MARK).is_some() {
            unforwarded.stop_marked = true;
        } else if let Some(at) = stage {
            if at > 0 {
                crate::stderr::child(line.at(..at));
            }
            relay(line.at(at + STAGE_MARK.len()..));
        } else if unforwarded.from_allocation_failure.is_empty()
            && !line.starts_with(ALLOCATION_FAILURE.as_bytes())
        {
            crate::stderr::child(&line);
        } else if unforwarded.from_allocation_failure.len() < UNFORWARDED_STDERR_BYTES {
            unforwarded.from_allocation_failure.extend_from_slice(&line);
        }
        line.clear();
    }
    unforwarded
}

fn find(line: &[u8], mark: &[u8]) -> Option<usize> {
    line.windows(mark.len()).position(|window| window == mark)
}

/// Draws a stage that the child sent after [`STAGE_MARK`].
fn relay(fields: &[u8]) {
    let fields = String::from_utf8_lossy(fields.strip_suffix(b"\n").unwrap_or(fields));
    let (stage, message) = match fields.split_once('\0') {
        Some((stage, message)) => (stage, Some(message)),
        None => (fields.as_ref(), None),
    };
    crate::terminal::relay_stage(stage, message);
}

fn memory_stop(status: ExitStatus, unforwarded: &Unforwarded) -> bool {
    (status.code() == Some(MEMORY_EXIT_CODE) && unforwarded.stop_marked)
        || (!unforwarded.from_allocation_failure.is_empty() && aborted(status))
}

#[cfg(unix)]
fn aborted(status: ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    const SIGABRT: i32 = 6;
    status.signal() == Some(SIGABRT)
}

#[cfg(not(unix))]
fn aborted(status: ExitStatus) -> bool {
    !status.success()
}

/// Returns the exit code that a shell gives a process that a signal ended.
#[cfg(unix)]
fn signal_exit_code(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    128 + status.signal().unwrap_or(0)
}

#[cfg(not(unix))]
fn signal_exit_code(_: ExitStatus) -> i32 {
    1
}

/// Ends the child when its parent ends, for example by a signal. The
/// operating system then gives the child a new parent.
#[cfg(unix)]
fn end_with_parent() {
    let parent = std::os::unix::process::parent_id();
    let _ = std::thread::Builder::new()
        .name("weavon-parent".into())
        .stack_size(32 << 10)
        .spawn(move || {
            loop {
                std::thread::sleep(PARENT_POLL);
                if std::os::unix::process::parent_id() != parent {
                    std::process::exit(1);
                }
            }
        });
}

#[cfg(not(unix))]
fn end_with_parent() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_memory_stop_removes_the_recorded_paths_and_keeps_other_files() {
        let dir = std::env::temp_dir().join(format!("weavon-record-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("kept")).unwrap();
        fs::write(dir.join("kept/old.txt"), "old").unwrap();
        fs::create_dir_all(dir.join("made/sub")).unwrap();
        fs::write(dir.join("made/sub/new.txt"), "new").unwrap();
        fs::write(dir.join("kept/new.txt"), "new").unwrap();
        let record = dir.join("record");
        let paths = [
            "made",
            "made/sub",
            "made/sub/new.txt",
            "kept/new.txt",
            "gone.txt",
        ];
        let text: String = paths
            .iter()
            .map(|path| format!("{}\0", dir.join(path).display()))
            .collect();
        fs::write(&record, text).unwrap();
        remove_recorded(&record);
        assert!(!dir.join("made").exists());
        assert!(!dir.join("kept/new.txt").exists());
        assert!(dir.join("kept/old.txt").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_child_gets_the_program_and_the_arguments_without_the_marker() {
        let args = |words: &[&str]| -> Vec<String> {
            words.iter().map(|word| (*word).to_owned()).collect()
        };
        assert_eq!(
            child_args(&args(&[
                "/bin/weavon",
                CHILD_ARGUMENT,
                "pandoc",
                "tty",
                "-t",
                "html"
            ])),
            Some((Stream::Terminal, args(&["pandoc", "-t", "html"])))
        );
        assert_eq!(
            child_args(&args(&["/bin/weavon", CHILD_ARGUMENT, "weavon", "pipe"])),
            Some((Stream::Pipe, args(&["weavon"])))
        );
        assert_eq!(
            child_args(&args(&["/bin/weavon", CHILD_ARGUMENT, "weavon", "drawing"])),
            Some((Stream::Drawing, args(&["weavon"])))
        );
        assert_eq!(
            child_args(&args(&["/bin/weavon", "-t", "html", "in.md"])),
            None
        );
    }
}
