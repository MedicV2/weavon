//! `weavon watch`: converts a document again after each change of a file
//! that the conversion read (ADR 34 item 5).
//!
//! Each pass runs the full native conversion with a fresh
//! [`RecordingHost`]. The [`weavon::DependencyLog`] of the host gives the
//! tracked files: the input, each `x_include` file, `weavon.yaml`, the
//! templates, the bibliographies and the other files that the conversion
//! read or looked for. A pass writes the output to a temporary file in the
//! output folder and renames it to the output path, so a reader never sees
//! a partial file. A failed pass does not change the output file.
//!
//! A run with `--sandbox` tracks the input files and `weavon.yaml` only,
//! because the sandbox host reads the other files.

use std::hash::{DefaultHasher, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use weavon::ast::SortCold as _;
use weavon::{Error, GuardedNativeHost, RecordingHost, Result};

use super::document::note;
use crate::NativeRun;
use crate::convert::RunHooks;
use crate::terminal::{Event, Kind, Progress, Status};

/// The default time between two checks for changes.
const DEFAULT_INTERVAL: Duration = Duration::from_millis(250);

/// The shortest time between two checks for changes.
const MIN_INTERVAL: Duration = Duration::from_millis(50);

/// The wait after a change, so that an editor can finish its writes.
const DEBOUNCE: Duration = Duration::from_millis(50);

/// The largest file that a snapshot reads for its hash. A larger file is
/// compared by time and length only.
const MAX_HASHED_BYTES: u64 = 4 * 1024 * 1024;

/// The age below which a second write can keep the time of a file, because
/// a file system keeps times with a limited resolution. Only a file this
/// recent gets a hash of its contents.
const RECENT: Duration = Duration::from_secs(2);

/// The options of `weavon watch`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WatchOptions {
    interval: Duration,
    once: bool,
    max_rebuilds: Option<u64>,
    /// The conversion options.
    rest: Vec<String>,
}

fn parse(arguments: &[String]) -> Result<WatchOptions> {
    let mut options = WatchOptions {
        interval: DEFAULT_INTERVAL,
        once: false,
        max_rebuilds: None,
        rest: Vec::new(),
    };
    let mut iter = arguments.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            options.rest.push(arg.clone());
            options.rest.extend(iter.by_ref().cloned());
            break;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| iter.next().cloned())
                .ok_or_else(|| option_error(&weavon_data::concat2(&*name, " needs a value.")))
        };
        weavon::ast::match_name! { name,
            "--once" => options.once = true,
            "--interval" => {
                let text = value(name)?;
                let millis: u64 = text.parse().map_err(|_| {
                    option_error(&weavon_data::concat3(
                        "--interval needs milliseconds, not '",
                        &text,
                        "'.",
                    ))
                })?;
                options.interval = Duration::from_millis(millis).max(MIN_INTERVAL);
            },
            "--max-rebuilds" => {
                let text = value(name)?;
                let count = text.parse().map_err(|_| {
                    option_error(&weavon_data::concat3(
                        "--max-rebuilds needs a number, not '",
                        &text,
                        "'.",
                    ))
                })?;
                options.max_rebuilds = Some(count);
            },
            _ => options.rest.push(arg.clone()),
        }
    }
    Ok(options)
}

fn option_error(message: &str) -> Error {
    crate::opt_err_fmt(format_args!(
        "weavon watch: {message}\nTry weavon watch --help for more information."
    ))
}

/// The state of one tracked file or folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileState {
    /// The time of the last change. A folder has no time.
    modified: Option<SystemTime>,
    /// The length in bytes.
    len: u64,
    /// A hash of the contents of a [`RECENT`] file, or `None`.
    hash: Option<u64>,
}

/// The state of one tracked path. A missing path has no state.
type PathState = Option<FileState>;

/// The state of each tracked path.
type Snapshot = Vec<(PathBuf, PathState)>;

/// Reads the state of a path. A file with a [`RECENT`] time also gets a
/// hash of its contents.
fn path_state(path: &Path) -> PathState {
    let metadata = std::fs::metadata(path).ok()?;
    // A folder counts by its existence only, so a write in the folder of
    // the project (such as a `.git` folder) does not start a pass.
    if metadata.is_dir() {
        return Some(FileState {
            modified: None,
            len: 0,
            hash: None,
        });
    }
    let modified = metadata.modified().ok();
    let hash = if metadata.is_file() && is_recent(modified) {
        file_hash(path, metadata.len())
    } else {
        None
    };
    Some(FileState {
        modified,
        len: metadata.len(),
        hash,
    })
}

/// Returns `true` when `modified` is less than [`RECENT`] before now, or
/// after now.
fn is_recent(modified: Option<SystemTime>) -> bool {
    modified.is_some_and(|modified| {
        SystemTime::now()
            .duration_since(modified)
            .map_or(true, |age| age < RECENT)
    })
}

/// Returns a hash of the contents of a file of `len` bytes, or `None` for
/// a file above [`MAX_HASHED_BYTES`] or a file that cannot be read.
fn file_hash(path: &Path, len: u64) -> Option<u64> {
    if len > MAX_HASHED_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let mut hasher = DefaultHasher::new();
    hasher.write(&bytes);
    Some(hasher.finish())
}

fn snapshot<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> Snapshot {
    paths
        .into_iter()
        .map(|path| (path.clone(), path_state(path)))
        .collect()
}

/// Returns `true` when `path` changed after `state`.
///
/// A new time or length is a change. The check reads the contents only
/// when the time and the length are the same and `state` has a hash, that
/// is, when the file was [`RECENT`] at the snapshot. When the time is no
/// longer recent and the contents are the same, the check removes the
/// hash, because each later write gives a new time.
fn changed(path: &Path, state: &mut PathState) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return state.is_some();
    };
    let Some(old) = state.as_mut() else {
        return true;
    };
    let modified = if metadata.is_dir() {
        None
    } else {
        metadata.modified().ok()
    };
    let len = if metadata.is_dir() { 0 } else { metadata.len() };
    if old.modified != modified || old.len != len {
        return true;
    }
    let Some(hash) = old.hash else {
        return false;
    };
    if file_hash(path, len) != Some(hash) {
        return true;
    }
    if !is_recent(modified) {
        old.hash = None;
    }
    false
}

/// The result of one pass.
struct Pass {
    /// The output path as the command line gives it. `None` when the
    /// options fail.
    output: Option<String>,
    /// The state of each path that the pass read or looked for, from the
    /// end of the conversion, before the output write.
    snapshot: Snapshot,
    /// The error of the pass.
    error: Option<Error>,
}

/// The result of [`build`].
enum Step {
    /// An information command such as `--print-config` ran.
    Exit(i32),
    /// A conversion ran, or its options failed.
    Pass(Pass),
}

/// The settings of one conversion.
struct Prepared {
    settings: crate::settings::Settings,
    positional: Vec<String>,
    output: String,
    inputs: Vec<String>,
}

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let _pool = crate::lua::enable_thread_pool();
    let options = parse(arguments)?;
    let mut tracked = Snapshot::new();
    let mut output = String::new();
    let mut rebuilds: u64 = 0;
    let mut first = true;
    let mut progress: Option<Progress> = None;
    loop {
        let started = Instant::now();
        let pass = match build(&options.rest, &tracked, &mut progress) {
            Step::Exit(code) => return Ok(code),
            Step::Pass(pass) => pass,
        };
        if !first {
            rebuilds += 1;
        }
        match (pass.output, pass.error) {
            // A bad command line stops the first pass, as in a conversion.
            (None, Some(error)) if first => return Err(error),
            (name, error) => {
                if let Some(name) = name {
                    output = name;
                }
                let failed = error.is_some();
                tracked = pass.snapshot;
                let files = tracked
                    .iter()
                    .filter(|(_, state)| state.is_some_and(|state| state.modified.is_some()))
                    .count();
                report(&output, first, started, files, error.as_ref());
                if let Some(progress) = &progress {
                    progress.react(if failed {
                        Event::Failure
                    } else {
                        Event::Success
                    });
                    progress.update(|status| {
                        status.label = weavon::ast::join_text!(
                            "Watching ",
                            crate::terminal::count_of(files, "file")
                        );
                        status.waiting = true;
                    });
                }
                if options.once || options.max_rebuilds.is_some_and(|max| rebuilds >= max) {
                    return Ok(i32::from(failed));
                }
            }
        }
        first = false;
        wait_for_change(&tracked, options.interval);
    }
}

fn report(output: &str, first: bool, started: Instant, tracked: usize, error: Option<&Error>) {
    match error {
        None => note(&format!(
            "{} {output} in {} ms ({tracked} tracked {})",
            if first { "Built" } else { "Rebuilt" },
            started.elapsed().as_millis(),
            if tracked == 1 { "file" } else { "files" },
        )),
        Some(error) => {
            let kept = if !output.is_empty() && Path::new(output).exists() {
                weavon_data::concat2("kept previous ", output)
            } else {
                "no output written".to_owned()
            };
            note(&format!(
                "Watch error ({kept}): {}",
                error.to_string().trim_end()
            ));
        }
    }
}

/// Waits until a tracked path changes, appears or disappears.
fn wait_for_change(before: &Snapshot, interval: Duration) {
    let mut current = before.clone();
    loop {
        std::thread::sleep(interval);
        // Check each path, also after the first change, so that each hash
        // that a later check does not need is removed.
        let mut any = false;
        for (path, state) in &mut current {
            any |= changed(path, state);
        }
        if any {
            std::thread::sleep(DEBOUNCE);
            return;
        }
    }
}

/// Runs one conversion with a fresh recording host. A failed pass can
/// stop before it reads each file of the last pass, so it keeps watching
/// the `previous` files too. The options of each pass decide the drawing
/// in `progress`. A pass that they do not allow to draw, for example after
/// `weavon.yaml` changes to JSON diagnostics, removes it before the pass
/// starts.
fn build(rest: &[String], previous: &Snapshot, progress: &mut Option<Progress>) -> Step {
    let (mut host, log) = RecordingHost::new(GuardedNativeHost::default());
    let tracked = |inputs: &[String], output: Option<&str>, failed: bool| -> Snapshot {
        // The conversion does not read the temporary file of the output,
        // so only the output itself can be in the log.
        let skip: Vec<PathBuf> = output
            .map(|output| vec![absolute(Path::new(output))])
            .unwrap_or_default();
        let mut paths: Vec<PathBuf> = log
            .paths()
            .iter()
            .chain(inputs)
            .map(|path| absolute(Path::new(path)))
            .filter(|path| !skip.contains(path))
            .collect();
        if failed {
            paths.extend(previous.iter().map(|(path, _)| path.clone()));
        }
        paths.sort_cold();
        paths.dedup();
        snapshot(&paths)
    };
    let prepared = match prepare(rest, &mut host) {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(code)) => return Step::Exit(code),
        Err(error) => {
            return Step::Pass(Pass {
                output: None,
                snapshot: tracked(&[], None, true),
                error: Some(error),
            });
        }
    };
    let Prepared {
        settings,
        positional,
        output,
        inputs,
    } = prepared;
    if !crate::terminal::may_draw(&settings) {
        *progress = None;
    } else if let Some(progress) = progress.as_ref() {
        progress.react(Event::Poke);
        progress.begin(|status| {
            status.label =
                weavon::ast::join_text!("Rebuilding ", crate::terminal::file_name(&output));
            status.waiting = false;
        });
    } else {
        *progress = Progress::start(
            Kind::Watch,
            Status {
                label: weavon::ast::join_text!("Building ", crate::terminal::file_name(&output)),
                ..Status::default()
            },
        );
    }
    let mut bytes = None;
    // The options give the network policy of the conversion.
    *host.inner_mut() = crate::native_host(&settings, &inputs);
    let hooks = RunHooks {
        capture: None,
        post_process: None,
        output: Some(&mut bytes),
        host: Some(Box::new(host)),
        process_exits: false,
        ..RunHooks::default()
    };
    let mut error = crate::convert::run_with(settings, positional, hooks).err();
    let snapshot = tracked(&inputs, Some(&output), error.is_some());
    if error.is_none()
        && let Some(bytes) = bytes
    {
        error = crate::convert::replace_atomically(&output, &bytes).err();
    }
    Step::Pass(Pass {
        output: Some(output),
        snapshot,
        error,
    })
}

/// Applies the options and `weavon.yaml`. An information command gives its
/// exit code as the inner error.
fn prepare(
    rest: &[String],
    host: &mut RecordingHost<GuardedNativeHost>,
) -> Result<std::result::Result<Prepared, i32>> {
    let (settings, positional) = match crate::native_settings(
        "weavon",
        rest,
        crate::native::config::ProjectConfig::Find,
        host,
    )? {
        NativeRun::Exit(code) => return Ok(Err(code)),
        NativeRun::Convert(settings, positional) => (*settings, positional),
    };
    if settings.native.output_dir.is_some() {
        return Err(option_error(
            "--output-dir starts a batch. Use weavon build for a batch.",
        ));
    }
    if !settings.native.outputs.is_empty() {
        return Err(option_error("give one output file with -o OUTPUT."));
    }
    let Some(output) = settings.output_file.clone().filter(|path| path != "-") else {
        return Err(option_error("give the output file with -o OUTPUT."));
    };
    let mut inputs = settings.input_files.clone().unwrap_or_default();
    inputs.extend(positional.iter().cloned());
    if inputs.is_empty() || inputs.iter().any(|input| input == "-") {
        return Err(option_error(
            "give an input file. Standard input cannot be watched.",
        ));
    }
    Ok(Ok(Prepared {
        settings,
        positional,
        output,
        inputs,
    }))
}

/// Returns an absolute path with no `.` or `..` parts.
fn absolute(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn watch_options_are_removed_and_the_rest_is_kept() {
        let options = parse(&strings(&[
            "in.md",
            "--interval=10",
            "-o",
            "out.html",
            "--once",
            "--max-rebuilds",
            "3",
            "-s",
        ]))
        .unwrap();
        assert_eq!(options.interval, MIN_INTERVAL);
        assert!(options.once);
        assert_eq!(options.max_rebuilds, Some(3));
        assert_eq!(options.rest, strings(&["in.md", "-o", "out.html", "-s"]));
        let options = parse(&strings(&["--interval", "400", "--", "--once"])).unwrap();
        assert_eq!(options.interval, Duration::from_millis(400));
        assert!(!options.once);
        assert_eq!(options.rest, strings(&["--", "--once"]));
        assert!(parse(&strings(&["--interval", "x"])).is_err());
        assert!(parse(&strings(&["--max-rebuilds"])).is_err());
    }

    #[test]
    fn a_snapshot_sees_a_change_of_contents_a_new_file_and_a_removal() {
        let dir = std::env::temp_dir().join(format!("weavon-watch-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.md");
        let missing = dir.join("b.md");
        std::fs::write(&file, "one").unwrap();
        let paths: Vec<PathBuf> = vec![file.clone(), missing.clone()];
        let first = snapshot(&paths);
        assert_eq!(first, snapshot(&paths));
        std::fs::write(&file, "two").unwrap();
        let second = snapshot(&paths);
        assert_ne!(first, second);
        std::fs::write(&missing, "").unwrap();
        let third = snapshot(&paths);
        assert_ne!(second, third);
        std::fs::remove_file(&file).unwrap();
        assert_ne!(third, snapshot(&paths));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_check_reads_the_contents_of_a_recent_file_only() {
        let dir = std::env::temp_dir().join(format!("weavon-watch-recent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.md");
        std::fs::write(&file, "one").unwrap();
        let time = std::fs::metadata(&file).unwrap().modified().unwrap();
        let set_time = |time: SystemTime| {
            std::fs::File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(time)
                .unwrap();
        };
        // A recent file gets a hash, so a write with the same time and
        // length is a change.
        let mut state = path_state(&file);
        assert!(state.unwrap().hash.is_some());
        assert!(!changed(&file, &mut state));
        std::fs::write(&file, "two").unwrap();
        set_time(time);
        assert!(changed(&file, &mut state));
        // An old file has no hash, and a check compares time and length.
        let old = SystemTime::now() - Duration::from_secs(3600);
        set_time(old);
        let mut state = path_state(&file);
        assert_eq!(state.unwrap().hash, None);
        assert!(!changed(&file, &mut state));
        std::fs::write(&file, "three").unwrap();
        assert!(changed(&file, &mut state));
        // A hash from the recent period goes away when the file gets old.
        set_time(old);
        // The file system can round the time, so read it back.
        let stored = std::fs::metadata(&file).unwrap().modified().unwrap();
        let mut state = Some(FileState {
            modified: Some(stored),
            len: 5,
            hash: file_hash(&file, 5),
        });
        assert!(!changed(&file, &mut state));
        assert_eq!(state.unwrap().hash, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
