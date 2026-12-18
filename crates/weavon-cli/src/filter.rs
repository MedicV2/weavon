//! JSON filters: external programs that read the document as JSON on
//! standard input and write the changed document as JSON on standard output.

use weavon::ast::Pandoc;
use weavon::search_path::Platform;
use weavon::shared::{IntoText, text_from};
use weavon::{Context, Error, LogMessage, ReaderOptions, Result, Text, TrackChanges, Verbosity};

use crate::convert::data_file;
use crate::native::FilterApiVersion;
use weavon::config::ScriptKind;

/// The legacy Pandoc version exposed in `PANDOC_VERSION` when `--filter-api=1.22`
/// is active in native mode.
const LEGACY_PANDOC_VERSION_1_22: &str = "2.19.2";

#[cfg(feature = "lua")]
mod scoped_api {
    use std::cell::Cell;

    use crate::native::FilterApiVersion;

    thread_local! {
        static CURRENT: Cell<FilterApiVersion> = const { Cell::new(FilterApiVersion::V1_23) };
    }

    pub(crate) struct Guard(FilterApiVersion);

    impl Drop for Guard {
        fn drop(&mut self) {
            CURRENT.with(|cell| cell.set(self.0));
        }
    }

    pub(crate) fn enter(version: FilterApiVersion) -> Guard {
        let prev = CURRENT.with(|cell| cell.replace(version));
        Guard(prev)
    }

    pub(crate) fn current() -> FilterApiVersion {
        CURRENT.with(Cell::get)
    }
}

#[cfg(feature = "lua")]
pub(crate) use scoped_api::{current as current_lua_api_version, enter as scope_lua_api_version};

/// The environment variables that the filter search and the filter runner
/// read through the host: `PATH`, and the variables that a filter gets.
/// Native mode also gives a filter `PANDOC_API_VERSION`.
pub(crate) const ENVIRONMENT_VARIABLES: [&str; 4] = [
    "PATH",
    "PANDOC_VERSION",
    "PANDOC_READER_OPTIONS",
    "PANDOC_API_VERSION",
];

/// The interpreter that Pandoc selects by the file extension of a filter
/// that is not executable.
pub(crate) fn interpreter(path: &str) -> Option<&'static str> {
    let extension = path.rsplit_once('.').map(|(_, e)| e)?;
    Some(weavon::ast::match_name! { extension,
        "py" => "python",
        "hs" => "runhaskell",
        "pl" => "perl",
        "rb" => "ruby",
        "php" => "php",
        "js" => "node",
        "r" => "Rscript",
        _ => return None,
    })
}

/// The paths that the search for the filter `path` checks, in order: the
/// path itself, `filters/PATH` of the user data folder and any
/// `PANDOC_DATA_DIRS` folders, and for a name without `/` each folder of
/// `path_variable`.
#[cfg(test)]
pub(crate) fn candidates(path: &str, data_dir: &str, path_variable: &str) -> Vec<String> {
    candidates_with_extra(path, data_dir, &[], path_variable)
}

pub(crate) fn candidates_with_extra(
    path: &str,
    data_dir: &str,
    extra_data_dirs: &[String],
    path_variable: &str,
) -> Vec<String> {
    let mut out = script_candidates(ScriptKind::JsonFilter, path, data_dir, extra_data_dirs);
    if !path.contains(['/', '\\']) {
        out.extend(
            path_folders(path_variable, Platform::current())
                .map(|dir| weavon::ast::join_text!(dir, "/", path)),
        );
    }
    out
}

pub(crate) fn script_candidates(
    kind: ScriptKind,
    path: &str,
    data_dir: &str,
    extra_data_dirs: &[String],
) -> Vec<String> {
    let sub = match kind {
        ScriptKind::Custom => "custom",
        ScriptKind::LuaFilter | ScriptKind::JsonFilter => "filters",
        ScriptKind::Program if path.contains(['/', '\\']) => return vec![path.to_owned()],
        ScriptKind::Program => return Vec::new(),
    };
    std::iter::once(path.to_owned())
        .chain(
            std::iter::once(data_dir)
                .chain(extra_data_dirs.iter().map(String::as_str))
                .map(|dir| data_file(dir, sub, path)),
        )
        .collect()
}

pub(crate) fn locate_script(
    kind: ScriptKind,
    path: &str,
    data_dir: &str,
    extra_data_dirs: &[String],
    host: &mut dyn weavon::Host,
) -> Option<String> {
    script_candidates(kind, path, data_dir, extra_data_dirs)
        .into_iter()
        .find(|candidate| host.file_exists(candidate))
}

/// The folders of a `PATH` value. A drive letter on Windows has a colon, so
/// the platform decides the separator.
fn path_folders(path_variable: &str, platform: Platform) -> impl Iterator<Item = &str> {
    path_variable
        .split(platform.separator())
        .filter(|dir| !dir.is_empty())
}

/// A filter program that the search found.
struct Found {
    /// The name in the log and in an error: the path of a file, or the
    /// name that the `PATH` finds.
    label: String,
    /// The program to start.
    program: String,
    /// The path of the file that the search found.
    file: String,
}

fn find(path: &str, data_dir: &str, context: &mut Context) -> Option<Found> {
    let path_variable = context
        .host()
        .environment_variable("PATH")
        .unwrap_or_default();
    let extra: Vec<String> = context
        .state
        .data_dirs
        .iter()
        .map(|d| d.as_str().to_owned())
        .collect();
    let list = candidates_with_extra(path, data_dir, &extra, &path_variable);
    let index = list
        .iter()
        .position(|candidate| context.host().file_exists(candidate))?;
    let candidate = list.get(index)?.clone();
    Some(if index < 2 + extra.len() {
        // A relative file path starts with `./` (or `.\` on Windows), so that
        // the system does not search the `PATH` for it.
        let program =
            if candidate.starts_with('/') || std::path::Path::new(&candidate).is_absolute() {
                candidate.clone()
            } else if cfg!(windows) {
                weavon::ast::join_text!(".\\", candidate.replace('/', "\\"))
            } else {
                weavon::ast::join_text!("./", candidate)
            };
        Found {
            label: candidate.clone(),
            program,
            file: candidate,
        }
    } else {
        Found {
            label: path.to_owned(),
            program: path.to_owned(),
            file: candidate,
        }
    })
}

pub(crate) fn find_on_path(name: &str, host: &mut dyn weavon::Host) -> Option<String> {
    let path_variable = host.environment_variable("PATH").unwrap_or_default();
    find_in(
        name,
        path_folders(&path_variable, Platform::current()),
        host,
    )
}

fn find_in<'a>(
    name: &str,
    mut folders: impl Iterator<Item = &'a str>,
    host: &mut dyn weavon::Host,
) -> Option<String> {
    folders.find_map(|dir| {
        let file = weavon::ast::join_text!(dir, "/", name);
        if host.file_exists(&file) {
            return Some(file);
        }
        let exe = weavon::ast::join_text!(file, ".exe");
        (cfg!(windows) && host.file_exists(&exe)).then_some(exe)
    })
}

/// Returns true when a program `name` is in a folder of the `PATH`.
fn on_path(name: &str, context: &mut Context) -> bool {
    find_on_path(name, context.host()).is_some()
}

/// The error status of a filter: the error of the system for a program that
/// cannot start, which `ENOEXEC` (8) marks for a file without a `#!` line.
const NOT_EXECUTABLE_FORMAT: i32 = 8;

/// Runs the JSON filter `path` on the document with the given arguments.
#[expect(
    clippy::too_many_arguments,
    reason = "a filter gets the document, its options, the API version, the dependency record and the context"
)]
pub(crate) fn run(
    path: &str,
    doc: &Pandoc,
    args: &[Text],
    data_dir: &str,
    reader_options: &ReaderOptions,
    filter_api: FilterApiVersion,
    depfile: Option<&crate::convert::Depfile>,
    context: &mut Context,
) -> Result<Pandoc> {
    let Some(found) = find(path, data_dir, context) else {
        report_progress(context, LogMessage::RunningFilter(path.into_text()));
        return Err(failure(
            path,
            weavon::ast::join_text!("Could not find executable ", path),
        ));
    };
    let label = found.label.as_str();
    report_progress(context, LogMessage::RunningFilter(label.into_text()));
    let started = std::time::Instant::now();
    let use_v1_22 = context.compat_mode().is_native() && filter_api.is_v1_22();
    let input = if use_v1_22 {
        weavon::ast::json::to_json_v1_22(doc).into_bytes()
    } else {
        weavon::ast::json::to_json(doc).into_bytes()
    };
    let pandoc_version = if use_v1_22 {
        LEGACY_PANDOC_VERSION_1_22
    } else {
        weavon::PANDOC_VERSION
    };
    // The variables are for the filter alone: a later Lua filter sees the
    // environment of the program.
    let mut variables = vec![
        ("PANDOC_VERSION", pandoc_version.to_owned()),
        (
            "PANDOC_READER_OPTIONS",
            reader_options_json(reader_options, &reader_options.typst_inputs),
        ),
    ];
    // Pandoc gives no API version; native mode tells a filter the version
    // of the JSON that it gets.
    if context.compat_mode().is_native() {
        let api_version = if use_v1_22 {
            weavon::ast::json::show_version(&weavon::ast::json::LEGACY_API_VERSION_1_22)
        } else {
            weavon::ast::json::show_version(&weavon::ast::API_VERSION)
        };
        variables.push(("PANDOC_API_VERSION", api_version));
    }
    // Native mode runs a WebAssembly filter in the sandboxed interpreter.
    // Compat mode starts it as a program, as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does.
    let output = if context.compat_mode().is_native() && is_wasm(path) {
        wasm::run(&found, args, &input, &variables, context)?
    } else {
        start_with_variables(&found, args, &input, &variables, context)?
    };
    // The filter shares the standard error of Pandoc.
    crate::stderr::child(&output.stderr);
    if output.exit_code != 0 {
        let mut message =
            weavon::ast::join_text!("Filter returned error status ", output.exit_code);
        if context.compat_mode().is_native()
            && !use_v1_22
            && stderr_mentions_api_version(&output.stderr)
        {
            message.push_str(
                "\nThis filter may expect Pandoc 2 JSON (pandoc-api-version 1.22). \
                 Pass --filter-api=1.22 to send version 1.22.2.1 JSON to filters.",
            );
        }
        return Err(failure(label, message));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let doc = if context.compat_mode().is_native() {
        read_output(label, &text, use_v1_22, context)?
    } else {
        weavon::ast::json::from_json_with_limit(&text, context.limits.max_nesting_depth).map_err(
            |error| {
                if error.stops_scientific() {
                    weavon::json_format::scientific_stop()
                } else {
                    failure(label, error.to_string())
                }
            },
        )?
    };
    // Pandoc checks the JSON syntax first and decodes the bytes of each
    // string strictly: a byte that is not UTF-8 outside a string is a
    // syntax error, and one inside a string is this error.
    if std::str::from_utf8(&output.stdout).is_err() {
        return Err(failure(
            label,
            "Cannot decode input: Data.Text.Internal.Encoding.decodeUtf8: Invalid UTF-8 stream"
                .to_owned(),
        ));
    }
    let milliseconds = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    report_progress(
        context,
        LogMessage::FilterCompleted(label.into_text(), milliseconds),
    );
    if let Some(depfile) = depfile {
        depfile.record(&found.file);
    }
    Ok(doc)
}

/// Returns `true` when filter stderr hints at a Pandoc JSON API version mismatch.
fn stderr_mentions_api_version(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    text.contains("pandoc-api-version")
        || text.contains("1.22")
        || text.contains("1.23")
        || (text.contains("figure")
            && [
                "unknown tag",
                "unknown constructor",
                "keyerror",
                "parsing block",
                "expecting a block",
                "unsupported block",
            ]
            .iter()
            .any(|needle| text.contains(needle)))
}

/// The help of an API version error.
const API_HELP: &str = "Update the filter, or its library (for example pandoc-types, \
pandocfilters or panflute), to a version for Pandoc 3, or pass --filter-api=1.22 \
to send pandoc-api-version 1.22.2.1 JSON to legacy filters.";

/// Reads the output of a filter in native mode. A document of API version
/// 1.22 changes to version 1.23 (see [`weavon::ast::json::from_json_compat`]).
/// A document of another version gives an error that names the version of
/// the filter and the versions of Weavon.
fn read_output(label: &str, text: &str, use_v1_22: bool, context: &mut Context) -> Result<Pandoc> {
    use weavon::ast::json::{
        ApiCompatibility, LEGACY_API_VERSION_1_22, api_compatibility, from_json_compat,
        from_json_with_limit, show_version,
    };
    let depth = context.limits.max_nesting_depth;
    let ours = show_version(&weavon::ast::API_VERSION);
    let sent = if use_v1_22 {
        show_version(&LEGACY_API_VERSION_1_22)
    } else {
        ours.clone()
    };
    match api_compatibility(text, depth) {
        ApiCompatibility::Current | ApiCompatibility::Missing => {
            from_json_with_limit(text, depth).map_err(|error| failure(label, error.to_string()))
        }
        ApiCompatibility::Legacy(version) => {
            let version = show_version(&version);
            let doc = from_json_compat(text, depth).map_err(|error| {
                failure(
                    label,
                    format!(
                        "{error}\nThe filter wrote pandoc-api-version {version}, which Weavon \
                         reads with a change to version {ours}."
                    ),
                )
            })?;
            if !use_v1_22 {
                context.emit_diagnostic(
                    weavon::Diagnostic::info(
                        "I_FILTER_API",
                        format!(
                            "the filter {label} wrote pandoc-api-version {version}; Weavon changed \
                             the document to version {ours}"
                        ),
                    )
                    .with_help(API_HELP),
                );
            }
            Ok(doc)
        }
        ApiCompatibility::Malformed(found) => Err(failure(
            label,
            format!(
                "The filter wrote pandoc-api-version {found}, which is not a list of version \
                 numbers.\nWeavon writes pandoc-api-version {sent} to filters.\n{API_HELP}"
            ),
        )),
        ApiCompatibility::Unsupported(found) => Err(failure(
            label,
            format!(
                "The filter wrote pandoc-api-version {}, which Weavon cannot read.\n\
                 Weavon writes pandoc-api-version {sent} to filters. It reads versions 1.23.x, \
                 and 1.22.x with a change to version {ours}.\n{API_HELP}",
                show_version(&found)
            ),
        )),
    }
}

/// Starts the filter program with the filter variables in its environment.
fn start_with_variables(
    found: &Found,
    args: &[Text],
    input: &[u8],
    variables: &[(&str, String)],
    context: &mut Context,
) -> Result<weavon::ProcessOutput> {
    let label = found.label.as_str();
    let saved: Vec<(&str, Option<weavon::ast::Text>)> = variables
        .iter()
        .map(|(name, _)| (*name, context.host().environment_variable(name)))
        .collect();
    let output = variables
        .iter()
        .try_for_each(|(name, value)| context.host().set_environment_variable(name, Some(value)))
        .map_err(|error| failure(label, error.to_string()))
        .and_then(|()| start(found, args, input, context));
    for (name, value) in saved {
        let _ = context
            .host()
            .set_environment_variable(name, value.as_deref());
    }
    output
}

/// Returns true for a WebAssembly filter: a path that ends with `.wasm`
/// in any letter case.
fn is_wasm(path: &str) -> bool {
    path.len() >= 5
        && path
            .get(path.len() - 5..)
            .is_some_and(|end| end.eq_ignore_ascii_case(".wasm"))
}

/// WebAssembly filters of native mode.
mod wasm {
    use std::time::{Duration, Instant};

    use super::{Found, failure, on_path};
    use weavon::{Context, ProcessOutput, ProcessRequest, Result, Text};
    use weavon_wasm_filter::{WasmError, WasmFilterLimits};

    /// The largest standard error text of the fallback runtime.
    const MAX_STDERR: u64 = 1 << 20;
    /// The external runtime. Only `wasmtime` is used, because its `-W`
    /// options set hard memory, stack and time limits.
    const RUNTIME: &str = "wasmtime";
    /// The longest run of the fallback runtime.
    const MAX_TIMEOUT: Duration = Duration::from_secs(30);
    /// The largest WebAssembly stack of the fallback runtime in bytes.
    const MAX_WASM_STACK: u64 = 1 << 20;
    /// The host variables that the runtime process keeps. The runtime
    /// gets no other variable of the host, and the guest gets only the
    /// filter variables.
    const KEPT_VARIABLES: [&str; 6] = ["PATH", "HOME", "TMPDIR", "TEMP", "TMP", "SYSTEMROOT"];

    /// Runs the filter in the interpreter. A module that uses a proposal
    /// that the interpreter does not support runs in `wasmtime` when it is
    /// on the `PATH`, with no preopened directory.
    pub(super) fn run(
        found: &Found,
        args: &[Text],
        input: &[u8],
        variables: &[(&str, String)],
        context: &mut Context,
    ) -> Result<ProcessOutput> {
        let label = found.label.as_str();
        let limits = WasmFilterLimits::default();
        let bytes = context.read_file_limited(&found.file, limits.max_module_bytes)?;
        context
            .check_contents(&found.program, &bytes)
            .map_err(|error| failure(label, error.to_string()))?;
        let wasi_args: Vec<Text> = std::iter::once(weavon::shared::text_from(label))
            .chain(args.iter().cloned())
            .collect();
        let env: Vec<(Text, Text)> = variables
            .iter()
            .map(|(name, value)| {
                (
                    weavon::shared::text_from(name),
                    weavon::shared::text_from(value.as_str()),
                )
            })
            .collect();
        let output =
            weavon_wasm_filter::run_module(&bytes, input, &wasi_args, &env, &limits, context);
        match output.status {
            Ok(exit_code) => Ok(ProcessOutput {
                exit_code,
                stdout: output.stdout,
                stderr: output.stderr,
            }),
            Err(WasmError::UnsupportedFeature(feature)) => {
                if on_path(RUNTIME, context) {
                    fallback(found, args, input, variables, &limits, context)
                } else {
                    Err(failure(
                        label,
                        format!(
                            "unsupported WebAssembly feature: {feature}. \
                             Install wasmtime to run this filter."
                        ),
                    ))
                }
            }
            Err(WasmError::Interrupted(error)) => Err(error),
            Err(error) => {
                crate::stderr::child(&output.stderr);
                Err(failure(label, error.to_string()))
            }
        }
    }

    /// The time limit of the fallback runtime: the time that remains
    /// before the deadline, at most [`MAX_TIMEOUT`] and at least 1 ms.
    pub(super) fn timeout(deadline: Option<Instant>, now: Instant) -> Duration {
        deadline.map_or(MAX_TIMEOUT, |deadline| {
            deadline
                .saturating_duration_since(now)
                .clamp(Duration::from_millis(1), MAX_TIMEOUT)
        })
    }

    /// The arguments of `wasmtime run`: the filter variables as the guest
    /// environment, the memory, table, stack and time limits, then the module
    /// and the filter arguments.
    pub(super) fn arguments(
        file: &str,
        args: &[Text],
        variables: &[(&str, String)],
        max_memory_bytes: u64,
        max_table_elements: u32,
        timeout: Duration,
    ) -> Vec<Text> {
        let mut arguments: Vec<Text> = vec!["run".into()];
        for (name, value) in variables {
            arguments.push("--env".into());
            arguments.push(weavon::ast::join_text!(name, "=", value).into());
        }
        for limit in [
            weavon::ast::join_text!("max-memory-size=", max_memory_bytes),
            "max-memories=1".to_owned(),
            "max-tables=64".to_owned(),
            weavon::ast::join_text!("max-table-elements=", max_table_elements),
            weavon::ast::join_text!("max-wasm-stack=", MAX_WASM_STACK),
            weavon::ast::join_text!("timeout=", timeout.as_millis(), "ms"),
        ] {
            arguments.push("-W".into());
            arguments.push(limit.into());
        }
        arguments.push("--".into());
        arguments.push(file.into());
        arguments.extend(args.iter().cloned());
        arguments
    }

    /// The environment changes of the runtime process: each host variable
    /// that is not in [`KEPT_VARIABLES`] is removed.
    pub(super) fn environment(host: &[(Text, Text)]) -> Vec<(Text, Option<Text>)> {
        host.iter()
            .filter(|(name, _)| !KEPT_VARIABLES.contains(&name.as_str()))
            .map(|(name, _)| (name.clone(), None))
            .chain(
                super::ENVIRONMENT_VARIABLES
                    .iter()
                    .filter(|name| !KEPT_VARIABLES.contains(name))
                    .map(|name| (weavon::shared::text_from(name), None)),
            )
            .collect()
    }

    /// Runs the filter in `wasmtime`. The guest gets no directory and only
    /// the filter variables as its environment. The runtime process gets a
    /// minimal environment, and hard memory, stack and time limits.
    fn fallback(
        found: &Found,
        args: &[Text],
        input: &[u8],
        variables: &[(&str, String)],
        limits: &WasmFilterLimits,
        context: &mut Context,
    ) -> Result<ProcessOutput> {
        context.check_deadline()?;
        let now = Instant::now();
        let timeout = timeout(context.deadline(), now);
        let process_deadline = now.checked_add(timeout);
        let cancel = context.cancel_token().cloned();
        let arguments = arguments(
            &found.file,
            args,
            variables,
            limits.max_memory_bytes,
            limits.max_table_elements,
            timeout,
        );
        let host = context.host().environment().unwrap_or_default();
        let environment = environment(&host);
        let max_stdout = limits.max_output_bytes.min(context.limits.max_output_size);
        let request = ProcessRequest {
            program: RUNTIME,
            arguments: &arguments,
            input,
            working_directory: None,
            environment: &environment,
            max_stdout_bytes: Some(max_stdout),
            max_stderr_bytes: Some(MAX_STDERR),
        };
        context
            .host()
            .run_process_until(&request, process_deadline, cancel.as_ref())
            .map_err(|error| failure(found.label.as_str(), error.to_string()))
    }
}

/// Starts the filter program or its interpreter.
fn start(
    found: &Found,
    args: &[Text],
    input: &[u8],
    context: &mut Context,
) -> Result<weavon::ProcessOutput> {
    let label = found.label.as_str();
    match context.host().run_process(&found.program, args, input) {
        // The system does not run a file that is not executable; Pandoc
        // then starts the interpreter of its extension.
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            match interpreter(&found.program) {
                Some(interpreter) if on_path(interpreter, context) => {
                    start_script(found, interpreter, args, input, context)
                }
                Some(interpreter) => {
                    return Err(failure(
                        label,
                        weavon::ast::join_text!("Could not find executable ", interpreter),
                    ));
                }
                None => Err(error),
            }
        }
        // A file without a `#!` line runs in the shell, as `execvp` does.
        Err(error) if error.raw_os_error() == Some(NOT_EXECUTABLE_FORMAT) => {
            start_script(found, "/bin/sh", args, input, context)
        }
        other => other,
    }
    .map_err(|error| failure(label, error.to_string()))
}

fn start_script(
    found: &Found,
    program: &str,
    args: &[Text],
    input: &[u8],
    context: &mut Context,
) -> std::io::Result<weavon::ProcessOutput> {
    context.check_program(&found.program)?;
    let arguments: Vec<Text> = std::iter::once(text_from(found.program.as_str()))
        .chain(args.iter().cloned())
        .collect();
    context.host().run_process(program, &arguments, input)
}

/// Reports the start or the end of a filter. Pandoc makes these records
/// only at the verbosity `INFO`, so the log file has them only then.
pub(crate) fn report_progress(context: &mut Context, message: LogMessage) {
    if context.state.verbosity >= Verbosity::Info {
        context.report(message);
    }
}

fn failure(label: &str, message: String) -> Error {
    Error::Filter {
        filter: label.into_text(),
        message: message.into_text(),
    }
}

/// The JSON form of the reader options that a filter gets in
/// `PANDOC_READER_OPTIONS`, with the fields in the order of Pandoc. The
/// `--typst-input` pairs come last first, as in Pandoc.
fn reader_options_json(options: &ReaderOptions, typst_inputs: &[(Text, Text)]) -> String {
    let mut extensions: Vec<&str> = options.extensions.iter().map(|e| e.name()).collect();
    crate::info::sort_extensions(&mut extensions);
    let track_changes = match options.track_changes {
        TrackChanges::AcceptChanges => "accept-changes",
        TrackChanges::RejectChanges => "reject-changes",
        TrackChanges::AllChanges => "all-changes",
    };
    let mut writer = weavon::ast::json::JsonWriter::new();
    writer.object(|w| {
        w.field("extensions", |w| {
            w.array(|w| {
                for ext in extensions {
                    w.item_str(ext);
                }
            });
        })
        .field_bool("standalone", options.standalone)
        .field_i64("columns", options.columns)
        .field_i64("tab-stop", options.tab_stop)
        .field("indented-code-classes", |w| {
            w.array(|w| {
                for cls in &options.indented_code_classes {
                    w.item_str(cls);
                }
            });
        })
        .field("abbreviations", |w| {
            w.array(|w| {
                for abbr in options.abbreviations.iter() {
                    w.item_str(abbr);
                }
            });
        })
        .field_str("default-image-extension", &options.default_image_extension)
        .field_str("track-changes", track_changes)
        .field_bool("strip-comments", options.strip_comments)
        .field("typst-inputs", |w| {
            w.array(|w| {
                for (key, value) in typst_inputs.iter().rev() {
                    w.item(|w| {
                        w.array(|w| {
                            w.item_str(key).item_str(value);
                        });
                    });
                }
            });
        });
    });
    writer.into_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NonExecutableScripts(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    impl weavon::Host for NonExecutableScripts {
        fn environment_variable(&mut self, name: &str) -> Option<Text> {
            (name == "PATH").then(|| "/bin".into())
        }

        fn file_exists(&mut self, path: &str) -> bool {
            path == "/bin/perl"
        }

        fn run_process_with(
            &mut self,
            request: &weavon::ProcessRequest<'_>,
        ) -> std::io::Result<weavon::ProcessOutput> {
            match request.program {
                "./filt.pl" => Err(std::io::ErrorKind::PermissionDenied.into()),
                "./filt" => Err(std::io::Error::from_raw_os_error(NOT_EXECUTABLE_FORMAT)),
                program => {
                    self.0.lock().unwrap().push(program.to_owned());
                    Ok(weavon::ProcessOutput {
                        exit_code: 0,
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                    })
                }
            }
        }
    }

    struct ChangedAfterFirstCheck(std::sync::atomic::AtomicUsize);

    impl weavon::StartGuard for ChangedAfterFirstCheck {
        fn program(
            &self,
            request: &weavon::ProcessRequest<'_>,
        ) -> std::result::Result<Text, weavon::StartRefusal> {
            let script = request.program.starts_with("./filt");
            if script && self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 {
                return Err(weavon::StartRefusal::Refused(format!(
                    "{} changed",
                    request.program
                )));
            }
            Ok(request.program.into())
        }
    }

    #[test]
    fn the_guard_checks_the_script_of_an_interpreter_and_of_the_shell() {
        for program in ["./filt.pl", "./filt"] {
            let started = std::sync::Arc::default();
            let mut context = Context::new(Box::new(NonExecutableScripts(std::sync::Arc::clone(
                &started,
            ))));
            context.set_start_guard(std::sync::Arc::new(ChangedAfterFirstCheck(
                std::sync::atomic::AtomicUsize::new(0),
            )));
            let found = Found {
                label: program.to_owned(),
                program: program.to_owned(),
                file: program.to_owned(),
            };
            let error = start(&found, &[], b"", &mut context).unwrap_err();
            assert!(error.to_string().contains("changed"), "{program}: {error}");
            assert!(started.lock().unwrap().is_empty(), "{program}");
        }
    }

    struct ChangedModule;

    impl weavon::Host for ChangedModule {
        fn read_file_limited(&mut self, _path: &str, _max: usize) -> std::io::Result<Vec<u8>> {
            Ok(b"\0asm changed".to_vec())
        }
    }

    struct CheckedModule;

    impl weavon::StartGuard for CheckedModule {
        fn program(
            &self,
            request: &weavon::ProcessRequest<'_>,
        ) -> std::result::Result<Text, weavon::StartRefusal> {
            Ok(request.program.into())
        }

        fn contents(
            &self,
            path: &str,
            contents: &[u8],
        ) -> std::result::Result<(), weavon::StartRefusal> {
            if contents == b"\0asm checked" {
                Ok(())
            } else {
                Err(weavon::StartRefusal::Refused(format!("{path} changed")))
            }
        }
    }

    #[test]
    fn a_webassembly_filter_runs_only_the_bytes_that_the_guard_checked() {
        let mut context = Context::new(Box::new(ChangedModule));
        context.set_start_guard(std::sync::Arc::new(CheckedModule));
        let found = Found {
            label: "f.wasm".to_owned(),
            program: "./f.wasm".to_owned(),
            file: "f.wasm".to_owned(),
        };
        let error = wasm::run(&found, &[], b"", &[], &mut context).unwrap_err();
        assert!(error.to_string().contains("./f.wasm changed"), "{error}");
    }

    #[test]
    fn the_search_checks_the_path_the_data_folder_and_the_path_variable() {
        assert_eq!(
            candidates(
                "f.sh",
                "/d",
                &format!("/a{0}{0}/b", Platform::current().separator())
            ),
            ["f.sh", "/d/filters/f.sh", "/a/f.sh", "/b/f.sh"]
        );
        assert_eq!(
            candidates("./f.sh", "/d", "/a"),
            ["./f.sh", "/d/filters/./f.sh"]
        );
        assert_eq!(interpreter("x.py"), Some("python"));
        assert_eq!(interpreter("x.r"), Some("Rscript"));
        assert_eq!(interpreter("x.sh"), None);
    }

    #[test]
    fn windows_p03_p05_p06_p07_p12_the_path_variable_splits_on_semicolons_only() {
        let folders = |text| path_folders(text, Platform::Windows).collect::<Vec<_>>();
        assert_eq!(folders(r"C:\probe\bin"), [r"C:\probe\bin"]);
        assert_eq!(folders(r"C:\probe\bin;"), [r"C:\probe\bin"]);
        assert_eq!(folders(r"C:\a;;C:\b"), [r"C:\a", r"C:\b"]);
        assert_eq!(folders(r"C:\a:C:\b"), [r"C:\a:C:\b"]);
        assert_eq!(folders("C:/probe/bin"), ["C:/probe/bin"]);
    }

    #[test]
    fn windows_p04_p09_a_quote_in_the_path_variable_is_part_of_the_folder() {
        let folders = |text| path_folders(text, Platform::Windows).collect::<Vec<_>>();
        assert_eq!(folders(r#""C:\probe\bin""#), [r#""C:\probe\bin""#]);
    }

    #[test]
    fn unix_the_path_variable_splits_on_colons_and_drops_empty_entries() {
        let folders = |text| path_folders(text, Platform::Unix).collect::<Vec<_>>();
        assert_eq!(folders("/a::/b:"), ["/a", "/b"]);
        assert_eq!(folders("/a;/b"), ["/a;/b"]);
    }

    #[test]
    fn the_wasmtime_fallback_has_hard_limits() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        assert_eq!(wasm::timeout(None, now), Duration::from_secs(30));
        let soon = now + Duration::from_millis(1500);
        assert_eq!(wasm::timeout(Some(soon), now), Duration::from_millis(1500));
        let late = now + Duration::from_secs(600);
        assert_eq!(wasm::timeout(Some(late), now), Duration::from_secs(30));
        assert_eq!(wasm::timeout(Some(now), now), Duration::from_millis(1));
        let variables = [("PANDOC_VERSION", "3.14".to_owned())];
        let arguments = wasm::arguments(
            "f.wasm",
            &["html".into()],
            &variables,
            33_554_432,
            65_536,
            Duration::from_secs(30),
        );
        assert_eq!(
            arguments,
            [
                "run",
                "--env",
                "PANDOC_VERSION=3.14",
                "-W",
                "max-memory-size=33554432",
                "-W",
                "max-memories=1",
                "-W",
                "max-tables=64",
                "-W",
                "max-table-elements=65536",
                "-W",
                "max-wasm-stack=1048576",
                "-W",
                "timeout=30000ms",
                "--",
                "f.wasm",
                "html"
            ]
            .map(Text::from)
        );
    }

    #[test]
    fn the_wasmtime_process_gets_a_minimal_environment() {
        let host: Vec<(Text, Text)> = [
            ("PATH", "/bin"),
            ("HOME", "/home/u"),
            ("AWS_SECRET_ACCESS_KEY", "secret"),
            ("WASMTIME_BACKTRACE_DETAILS", "1"),
        ]
        .map(|(name, value)| (name.into(), value.into()))
        .into();
        let removed: Vec<Text> = wasm::environment(&host)
            .into_iter()
            .map(|(name, value)| {
                assert_eq!(value, None);
                name
            })
            .collect();
        assert_eq!(
            removed,
            [
                "AWS_SECRET_ACCESS_KEY",
                "WASMTIME_BACKTRACE_DETAILS",
                "PANDOC_VERSION",
                "PANDOC_READER_OPTIONS",
                "PANDOC_API_VERSION"
            ]
            .map(Text::from)
        );
    }

    #[test]
    fn reader_options_have_the_fields_of_pandoc() {
        // The start of `PANDOC_READER_OPTIONS` for `pandoc -f markdown-smart+east_asian_line_breaks`
        // is the extension list in the order of `--list-extensions`.
        let mut options = ReaderOptions::default();
        options.extensions = [
            weavon::Extension::Smart,
            weavon::Extension::AllSymbolsEscapable,
        ]
        .into_iter()
        .collect();
        options.abbreviations = ["Mr.".into(), "Dr.".into()].into_iter().collect();
        options.columns = 72;
        assert_eq!(
            reader_options_json(&options, &[]),
            "{\"extensions\":[\"all_symbols_escapable\",\"smart\"],\"standalone\":false,\
             \"columns\":72,\"tab-stop\":4,\"indented-code-classes\":[],\
             \"abbreviations\":[\"Dr.\",\"Mr.\"],\"default-image-extension\":\"\",\
             \"track-changes\":\"accept-changes\",\"strip-comments\":false,\"typst-inputs\":[]}"
        );
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> for `--typst-input=b=1 --typst-input=a=2 --typst-input=b=3`.
        let pairs = [("b", "1"), ("a", "2"), ("b", "3")].map(|(k, v)| (k.into(), v.into()));
        assert!(
            reader_options_json(&options, &pairs)
                .ends_with("\"typst-inputs\":[[\"b\",\"3\"],[\"a\",\"2\"],[\"b\",\"1\"]]}")
        );
    }
}
