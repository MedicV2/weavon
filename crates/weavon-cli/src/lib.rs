//! The command-line program of Weavon.
//!
//! The program accepts the options of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. The steps are: resolve
//! the conversion mode ([`native::resolve_mode`]), parse the arguments
//! ([`opts`]), apply them to the [`settings::Settings`] ([`cli`],
//! [`defaults`]), then run an information command ([`info`]) or the
//! conversion ([`convert`]).
//!
//! Compat mode (ADR 28) keeps each option, message, exit code and output of
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. Native mode adds the native options ([`native`]),
//! `weavon.yaml`, "did you mean?" hints and the subcommands of
//! [`subcommands`].

use weavon::ast::slicing::SliceExt as _;
use weavon::shared::IntoText;
pub mod cli;
mod cold_text;
pub mod convert;
mod data_files;
pub mod defaults;
mod envelope;
mod filter;
mod help;
pub mod info;
mod licenses;
mod lua;
pub mod memory;
pub mod native;
mod node;
mod report;
pub use report::JsonMode;
pub mod opts;
pub mod settings;
mod stderr;
mod steps;
pub mod subcommands;
pub mod subsystem;
pub mod template;
mod terminal;

use std::io::{IsTerminal, Write};

use weavon::{CompatMode, Error, FormatId, Result, search_path::Platform};

use crate::cli::{Environment, Step};
use crate::settings::Settings;

type CliResult<T> = std::result::Result<T, weavon::error::BoxError>;

/// The stack size of the conversion thread. Deep documents need a large stack.
/// The system gives memory to the stack only when the program uses it.
pub(crate) const CONVERSION_STACK_BYTES: usize = 1 << 30;

/// The nesting limit for the conversion thread. A debug build uses less than
/// 32 KB of stack for one level, so this depth fits in the stack.
pub const CLI_MAX_NESTING_DEPTH: usize = 16_384;

#[cold]
#[inline(never)]
pub(crate) fn opt_err(msg: &str) -> Error {
    Error::Option(msg.into_text())
}

#[cold]
#[inline(never)]
pub(crate) fn opt_err_fmt(args: std::fmt::Arguments<'_>) -> Error {
    Error::Option(std::fmt::format(args).into_text())
}

pub(crate) use weavon::error::{app_err, app_err_fmt};

#[cold]
#[inline(never)]
pub(crate) fn parse_err_fmt(args: std::fmt::Arguments<'_>) -> Error {
    Error::Parse(std::fmt::format(args).into_text())
}

#[cold]
#[inline(never)]
pub(crate) fn io_err(msg: &str) -> Error {
    Error::Io(msg.into_text())
}

#[cold]
#[inline(never)]
pub(crate) fn io_err_fmt(args: std::fmt::Arguments<'_>) -> Error {
    Error::Io(std::fmt::format(args).into_text())
}

#[cold]
#[inline(never)]
pub(crate) fn pdf_err_fmt(args: std::fmt::Arguments<'_>) -> Error {
    Error::Pdf(std::fmt::format(args).into_text())
}

#[cold]
#[inline(never)]
pub(crate) fn unknown_writer_err(name: &str) -> Error {
    Error::UnknownWriter(name.into_text())
}

#[cold]
#[inline(never)]
pub(crate) fn unknown_reader_err(name: &str) -> Error {
    Error::UnknownReader(name.into_text())
}

#[cold]
#[inline(never)]
pub(crate) fn data_file_err(name: &str) -> Error {
    Error::CouldNotFindDataFile(name.into_text())
}

/// Fast path for `weavon --version` / `weavon -v` (and `pandoc --version` /
/// `pandoc -v`) invoked directly from `main` before panic-hook setup or
/// argument vector allocation.
///
/// Returns `Some(exit_code)` when handled, or `None` to fall back to
/// [`main_with_args`].
pub fn try_fast_version() -> Option<i32> {
    let mut args = std::env::args_os();
    let arg0 = args.next()?;
    let arg1 = args.next()?;
    if args.next().is_some() || (arg1 != "--version" && arg1 != "-v") {
        return None;
    }
    let arg0 = arg0.to_string_lossy();
    let program = fast_version_program(&arg0)?;
    let mode = resolve_fast_version_mode(program).filter(|mode| memory::rts::no_options(*mode))?;
    let display_program = if mode.is_native() { "weavon" } else { program };
    let text = info::version_text(display_program, &default_user_data_dir());
    Some(exit_code(write_stdout_text(&text).map(|()| 0), None))
}

/// Returns `"pandoc"` or `"weavon"` for the `--version` fast path, or `None`
/// for server / Lua executable names that use their own dispatch.
fn fast_version_program(arg0: &str) -> Option<&'static str> {
    let base = arg0.rsplit(['/', '\\']).next().unwrap_or(arg0);
    let bytes = base.as_bytes();
    let stem = if bytes.len() >= 4 && bytes.at(bytes.len() - 4..).eq_ignore_ascii_case(b".exe") {
        base.at(..base.len() - 4)
    } else {
        base
    };
    if stem.eq_ignore_ascii_case("pandoc-server")
        || stem.eq_ignore_ascii_case("weavon-server")
        || stem.eq_ignore_ascii_case("pandoc-server.cgi")
        || stem.eq_ignore_ascii_case("weavon-server.cgi")
        || stem.eq_ignore_ascii_case("pandoc-lua")
    {
        return None;
    }
    if stem.eq_ignore_ascii_case("pandoc") {
        Some("pandoc")
    } else {
        Some("weavon")
    }
}

fn resolve_fast_version_mode(program: &str) -> Option<CompatMode> {
    match std::env::var_os(native::COMPAT_VARIABLE) {
        None => Some(if program == "pandoc" {
            CompatMode::Pandoc3_14
        } else {
            CompatMode::Native
        }),
        Some(value) if value.is_empty() => Some(if program == "pandoc" {
            CompatMode::Pandoc3_14
        } else {
            CompatMode::Native
        }),
        Some(value) => value.to_str().and_then(CompatMode::parse),
    }
}

/// Runs the program with the given arguments and returns the exit code.
///
/// The first argument is the program name.
pub fn main_with_args(mut args: Vec<String>) -> i32 {
    let program = program_name(&args);
    #[cfg(feature = "server")]
    if let Some((first, arguments)) = args.get(1..).unwrap_or_default().split_first()
        && weavon_server::worker::is_worker_start(first)
    {
        let arguments = arguments.to_vec();
        return on_conversion_thread(move || memory::serve_child(&arguments));
    }
    if let Some(code) = memory::rts::apply(&program, &mut args) {
        return code;
    }
    let rest = args.get(1..).unwrap_or_default();
    if is_main_thread_info_request(&program, rest) {
        if matches!(rest, [flag] if flag == "--version" || flag == "-v")
            && let Some(mode) = resolve_fast_version_mode(&program)
        {
            let display_program = if mode.is_native() { "weavon" } else { &program };
            let dir = default_user_data_dir();
            let text = info::version_text(display_program, &dir);
            return exit_code(write_stdout_text(&text).map(|()| 0), None);
        }
        return run(&args);
    }
    #[cfg(feature = "server")]
    {
        let variable = std::env::var(native::COMPAT_VARIABLE).ok();
        match server_dispatch(&program, rest, variable.as_deref()) {
            Some(ServerDispatch::Cgi(arguments)) => {
                let result = if version_requested(arguments) {
                    write_stdout_text(&info::version_text(
                        server_program(&program),
                        &default_user_data_dir(),
                    ))
                } else {
                    memory::child_isolation().and_then(|isolation| {
                        weavon_server::run_cgi_with_isolation(&isolation)
                            .map_err(|error| Error::App(error.to_string().into_text()))
                    })
                };
                return server_result(result);
            }
            Some(ServerDispatch::Http(mode, arguments)) => {
                return run_server(&program, mode, arguments);
            }
            Some(ServerDispatch::Invalid(error)) => return exit_code(Err(error), None),
            None => {}
        }
    }
    on_conversion_thread(move || run(&args))
}

fn on_conversion_thread(work: impl FnOnce() -> i32 + Send + 'static) -> i32 {
    let worker = std::thread::Builder::new()
        .stack_size(CONVERSION_STACK_BYTES)
        .spawn(work);
    match worker.map(std::thread::JoinHandle::join) {
        Ok(Ok(code)) => code,
        // The thread did not start or it panicked. Pandoc uses 62 for an internal error.
        _ => 62,
    }
}

fn is_main_thread_info_request(program: &str, rest: &[String]) -> bool {
    if weavon::ast::is_name!(
        program,
        "pandoc-server"
            | "weavon-server"
            | "pandoc-server.cgi"
            | "weavon-server.cgi"
            | "pandoc-lua"
    ) {
        return false;
    }
    matches!(
        rest,
        [flag] if matches!(flag.as_str(), "--version" | "-v" | "--help" | "-h" | "--help-all")
    )
}

#[cfg(feature = "server")]
#[derive(Debug, PartialEq)]
enum ServerDispatch<'a> {
    /// The CGI service. It is always in compat mode.
    Cgi(&'a [String]),
    /// The HTTP service in a mode, with the server arguments.
    Http(CompatMode, Vec<String>),
    /// A `weavon-server` command line with a bad `--compat` value.
    Invalid(Error),
}

/// Selects the server service from the program name and the arguments.
///
/// `pandoc-server` keeps its arguments and is always in compat mode. For
/// `weavon-server` and the `server` subcommand, the mode comes from
/// `--compat`, then `WEAVON_COMPAT` (`variable`), then the program name, as
/// for a conversion. So `weavon server` serves the native routes and
/// `pandoc server` and `weavon --compat=pandoc server` do not.
#[cfg(feature = "server")]
fn server_dispatch<'a>(
    program: &str,
    arguments: &'a [String],
    variable: Option<&str>,
) -> Option<ServerDispatch<'a>> {
    weavon::ast::match_name! { program,
        "weavon-server.cgi" | "pandoc-server.cgi" => Some(ServerDispatch::Cgi(arguments)),
        "pandoc-server" => Some(ServerDispatch::Http(
            CompatMode::Pandoc3_14,
            arguments.to_vec(),
        )),
        "weavon-server" => Some(match native::resolve_mode(arguments, variable, program) {
            Ok((mode, rest)) => ServerDispatch::Http(mode, rest),
            Err(error) => ServerDispatch::Invalid(error),
        }),
        _ => {
            // A bad `--compat` value is an error of the conversion.
            let (mode, rest) = native::resolve_mode(arguments, variable, program).ok()?;
            let (command, rest) = rest.split_first()?;
            (command == "server" || (mode.is_native() && command == "serve"))
                .then(|| ServerDispatch::Http(mode, rest.to_vec()))
        }
    }
}

#[cfg(feature = "server")]
fn server_program(program: &str) -> &str {
    if weavon::ast::is_name!(program, "pandoc" | "pandoc-server" | "pandoc-server.cgi") {
        "pandoc"
    } else {
        "weavon"
    }
}

#[cfg(feature = "server")]
fn write_native_server_help(program: &str) -> Result<()> {
    let text = cold_text::get(cold_text::LIB_NATIVE_SERVER_HELP);
    if program == "weavon-server" {
        write_stdout(
            text.replacen("weavon server", "weavon-server", 1)
                .as_bytes(),
        )
    } else {
        write_stdout(text.as_bytes())
    }
}

#[cfg(feature = "server")]
fn run_server(program: &str, mode: CompatMode, mut arguments: Vec<String>) -> i32 {
    use weavon_server::ServerCliAction;

    let json = mode.is_native() && JsonMode::take(&mut arguments).enabled();
    let parsed = if mode.is_native() {
        weavon_server::parse_native_server_args(&arguments)
    } else {
        weavon_server::parse_server_args(&arguments)
    };
    let result = match parsed {
        Ok(ServerCliAction::Run(config)) => memory::child_isolation().and_then(|isolation| {
            weavon_server::run_server(&weavon_server::ServerConfig {
                isolation,
                ..config.with_compat(mode)
            })
        }),
        Ok(ServerCliAction::Help(text)) => {
            if mode.is_native() {
                write_native_server_help(program)
            } else {
                write_stdout_text(&text)
            }
        }
        // Pandoc prints the text of `pandoc --version`.
        Ok(ServerCliAction::Version(_)) => write_stdout_text(&info::version_text(
            server_program(program),
            &default_user_data_dir(),
        )),
        Err(error) if json => Err(Error::Option(error.to_string().into())),
        Err(error) => {
            let _ = stderr::text(&error.to_string());
            return error.exit_code();
        }
    };
    if json && let Err(error) = &result {
        return report::exit(error);
    }
    server_result(result)
}

#[cfg(feature = "server")]
fn server_result(result: Result<()>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(error) => {
            let _ = stderr::text(&weavon::ast::join_text!(error, "\n"));
            error.exit_code()
        }
    }
}

fn run(args: &[String]) -> i32 {
    let program = &program_name(args);
    let rest = args.get(1..).unwrap_or_default();
    // `pandoc lua ARGS` and a program called `pandoc-lua` run the Lua
    // interpreter. Its arguments belong to the script, so no `--compat`
    // is removed from them.
    if program == "pandoc-lua" {
        return exit_code(lua_interpreter(program, rest).map(|()| 0), None);
    }
    if let Some(("lua", arguments)) = rest.split_first().map(|(a, r)| (a.as_str(), r)) {
        return exit_code(lua_interpreter("pandoc lua", arguments).map(|()| 0), None);
    }
    let variable = std::env::var(native::COMPAT_VARIABLE).ok();
    let (mode, mut rest, compat_explicit) =
        match native::resolve_mode_with_origin(rest, variable.as_deref(), program) {
            Ok(resolved) => resolved,
            Err(error) if program != "pandoc" && JsonMode::take(&mut rest.to_vec()).enabled() => {
                return report::exit(&error);
            }
            Err(error) => return exit_code(Err(error), None),
        };
    if mode.is_native() {
        let json = JsonMode::take(&mut rest);
        if json.enabled() {
            return json
                .run(program, compat_explicit, rest)
                .unwrap_or_else(|error| report::exit(&error));
        }
    }
    let result = run_checked(program, mode, compat_explicit, &rest, JsonMode::Off);
    exit_code(result, mode.is_native().then_some(rest.as_slice()))
}

/// Prints the error of a run and returns the exit code. In native mode
/// (`native_args` is the command line), an unknown format or extension gets
/// a "did you mean?" line.
fn exit_code(result: Result<i32>, native_args: Option<&[String]>) -> i32 {
    let error = match result {
        Ok(code) => return code,
        Err(error) => error,
    };
    // A native diagnostic already showed this message.
    if native_args.is_some() && convert::native_steps::take_shown(&error) {
        return error.exit_code();
    }
    // A failure to write the message must not change the exit code.
    let hint = match &error {
        Error::UnknownWriter(format) if format == FormatId::Pdf => {
            "To create a pdf using pandoc, use -t latex|beamer|context|ms|html5|typst\n\
             and specify an output file with .pdf extension (-o filename.pdf)."
                .to_owned()
        }
        _ => native_args
            .and_then(|args| native::hints::error_hint(&error, args))
            .map_or_else(String::new, |hint| weavon_data::concat2("\n", &hint)),
    };
    // `--diagnostics=json` and `sarif` keep standard error one document,
    // also for an error before the conversion, such as a bad option.
    if let Some(format) = native_args.and_then(|args| {
        convert::native_steps::machine_format().or_else(|| native::machine_diagnostics(args))
    }) {
        let help = Some(hint.trim_start().to_owned()).filter(|hint| !hint.is_empty());
        let suggestion = native_args.and_then(|args| native::hints::error_suggestion(&error, args));
        let text = convert::native_steps::render_error(&error, help, suggestion, format);
        let _ = stderr::text(&text);
        return error.exit_code();
    }
    let _ = stderr::text(&weavon::ast::join_text!(error, "", hint, "\n"));
    error.exit_code()
}

/// Returns the program name without the directory and without a `.exe`
/// suffix, in ASCII lower case.
fn program_name(args: &[String]) -> String {
    let path = args.first().map_or("weavon", String::as_str);
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let name = name.to_ascii_lowercase();
    match name.strip_suffix(".exe") {
        Some(stem) => stem.to_owned(),
        None => name,
    }
}

/// Returns the default user data directory: `$XDG_DATA_HOME/pandoc`, else
/// `$HOME/.local/share/pandoc`, else `$HOME/.pandoc` when only that exists.
pub fn default_user_data_dir() -> String {
    if let Some(xdg) = std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|v| !v.is_empty())
    {
        let mut dir = defaults::collapse_separators(&xdg);
        dir.push_str("/pandoc");
        return dir;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let home = defaults::collapse_separators(&home);
    let mut xdg = String::with_capacity(home.len() + "/.local/share/pandoc".len());
    xdg.push_str(&home);
    xdg.push_str("/.local/share/pandoc");
    if std::path::Path::new(&xdg).is_dir() {
        return xdg;
    }
    let mut legacy = String::with_capacity(home.len() + "/.pandoc".len());
    legacy.push_str(&home);
    legacy.push_str("/.pandoc");
    if std::path::Path::new(&legacy).is_dir() {
        legacy
    } else {
        xdg
    }
}

/// Returns the raw `PANDOC_DATA_DIRS` environment variable value when set.
pub fn pandoc_data_dirs_raw() -> Option<String> {
    std::env::var("PANDOC_DATA_DIRS").ok()
}

/// Returns the absolute directories listed in `PANDOC_DATA_DIRS`, in order.
/// Empty entries and relative paths are ignored, matching <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
pub fn pandoc_data_dirs() -> Vec<String> {
    let Some(raw) = std::env::var_os("PANDOC_DATA_DIRS") else {
        return Vec::new();
    };
    parse_pandoc_data_dirs(&raw)
}

/// Parses a `PANDOC_DATA_DIRS` value into its absolute directory paths.
pub(crate) fn parse_pandoc_data_dirs(raw: &std::ffi::OsStr) -> Vec<String> {
    weavon::search_path::split_search_path(&raw.to_string_lossy(), Platform::current())
        .into_iter()
        .filter(|path| std::path::Path::new(path).is_absolute())
        .collect()
}

/// Strips a Windows `\\?\` verbatim prefix when the path is a standard drive
/// or UNC path so downstream relative-segment joins (`${.}/../x`) stay valid
/// Win32 paths.
pub(crate) fn strip_verbatim_prefix(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            let bytes = rest.as_bytes();
            if bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'\\'
            {
                return rest.to_owned();
            }
        }
    }
    text.into_owned()
}

/// The system services of the option phase.
#[derive(Default)]
struct NativeEnvironment {
    defaults_stack: Vec<String>,
    defaults_read: Vec<String>,
}

impl Environment for NativeEnvironment {
    fn warn(&mut self, text: &str) {
        let _ = stderr::text(text);
    }

    fn apply_defaults(&mut self, settings: &mut Settings, name: &str) -> Result<()> {
        let mut stack = std::mem::take(&mut self.defaults_stack);
        let result = defaults::apply(settings, name, self, &mut stack);
        self.defaults_stack = stack;
        result
    }
}

impl defaults::Loader for NativeEnvironment {
    fn read(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
        let bytes = std::fs::read(path).map_err(|error| {
            if cfg!(windows) {
                if error.kind() == std::io::ErrorKind::PermissionDenied
                    && std::path::Path::new(path).is_dir()
                {
                    return std::io::Error::new(std::io::ErrorKind::IsADirectory, "Is a directory");
                }
                if error.kind() == std::io::ErrorKind::NotFound
                    && std::path::Path::new(path)
                        .ancestors()
                        .skip(1)
                        .any(|ancestor| {
                            !ancestor.as_os_str().is_empty()
                                && std::fs::metadata(ancestor).is_ok_and(|meta| !meta.is_dir())
                        })
                {
                    return std::io::Error::new(
                        std::io::ErrorKind::NotADirectory,
                        "Not a directory",
                    );
                }
            }
            error
        })?;
        self.defaults_read.push(path.to_owned());
        Ok(bytes)
    }

    fn user_data_dir(&mut self, data_dir: Option<&str>) -> String {
        data_dir.map_or_else(default_user_data_dir, str::to_owned)
    }

    fn extra_data_dirs(&mut self) -> Vec<String> {
        pandoc_data_dirs()
    }

    fn absolute(&mut self, path: &str) -> String {
        let path = if std::path::Path::new(path).is_absolute() || path.starts_with('/') {
            path.to_owned()
        } else {
            let cwd = std::env::current_dir().unwrap_or_default();
            format!("{}/{path}", strip_verbatim_prefix(&cwd))
        };
        defaults::collapse_separators(&path)
    }

    fn file_dir(&mut self, path: &str) -> String {
        if let Ok(canonical) = std::fs::canonicalize(path)
            && let Some(parent) = canonical.parent()
        {
            return defaults::collapse_separators(&strip_verbatim_prefix(parent));
        }
        let dir = match path.rfind(['/', '\\']) {
            Some(0) => "/",
            Some(index) => path.at(..index),
            None => ".",
        };
        self.absolute(dir)
    }

    fn env_var(&mut self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn warn(&mut self, text: &str) {
        Environment::warn(self, text);
    }

    fn max_depth(&self) -> usize {
        CLI_MAX_NESTING_DEPTH
    }
}

/// Parses the arguments and returns the settings, or the information command.
pub fn settings_from_args(
    args: &[String],
    env: &mut dyn Environment,
) -> Result<(Settings, Vec<String>, Option<cli::InfoCommand>)> {
    let parsed = opts::parse(args);
    check_parsed(&parsed, CompatMode::Pandoc3_14)?;
    let (settings, command) = apply_actions(&parsed, Settings::default(), env)?;
    Ok((settings, parsed.positional, command))
}

/// Returns the error for the parse errors and the unknown options. Native
/// mode adds a "did you mean?" line after each unknown option.
fn check_parsed(parsed: &opts::Parsed, mode: CompatMode) -> Result<()> {
    if parsed.errors.is_empty() && parsed.unknown.is_empty() {
        return Ok(());
    }
    let mut message = parsed.errors.concat();
    for name in &parsed.unknown {
        message.push_str(&weavon_data::concat3("Unknown option ", name, ".\n"));
        if let Some(hint) = mode
            .is_native()
            .then(|| native::hints::option_hint(name))
            .flatten()
        {
            message.push_str(&weavon_data::concat2(&hint, "\n"));
        }
    }
    let help_hint = if mode.is_native() {
        "Try weavon --help-all or weavon help convert for more information."
    } else {
        "Try pandoc --help for more information."
    };
    Err(Error::Option(
        weavon_data::concat2(&message, help_hint).into_text(),
    ))
}

/// Applies the options to the settings, up to an information command.
fn apply_actions(
    parsed: &opts::Parsed,
    mut settings: Settings,
    env: &mut dyn Environment,
) -> Result<(Settings, Option<cli::InfoCommand>)> {
    for action in &parsed.actions {
        if let Step::Info(command) = cli::apply(&mut settings, action, env)? {
            return Ok((settings, Some(command)));
        }
    }
    Ok((settings, None))
}

fn check_mistyped_subcommand(positional: &[String]) -> Result<()> {
    let Some(first) = positional.first() else {
        return Ok(());
    };
    if first == "-"
        || convert::is_http_url(first)
        || first.contains(['.', '/', '\\'])
        || std::path::Path::new(first).is_file()
    {
        return Ok(());
    }
    if let Some(near) = native::hints::subcommand_hint(first) {
        return Err(Error::Option(
            weavon_data::concat5(
                "error: no file or command '",
                first,
                "'\nhint: did you mean 'weavon ",
                near,
                "'?",
            )
            .into_text(),
        ));
    }
    Ok(())
}

fn run_checked(
    program: &str,
    mode: CompatMode,
    compat_explicit: bool,
    rest: &[String],
    json: JsonMode,
) -> Result<i32> {
    if version_requested(rest) {
        let display_program = if mode.is_native() { "weavon" } else { program };
        write_stdout_text(&info::version_text(
            display_program,
            &default_user_data_dir(),
        ))?;
        return Ok(0);
    }
    if mode.is_native() {
        if rest.is_empty() && std::io::stdin().is_terminal() {
            write_stdout_text(&info::native_help())?;
            terminal::welcome();
            return Ok(0);
        }
        if let Some((name, arguments)) = rest.split_first() {
            if name == "help" {
                return help::run(arguments);
            }
            if name == "version" && arguments.is_empty() && !std::path::Path::new(name).is_file() {
                write_stdout(info::version_text("weavon", &default_user_data_dir()).as_bytes())?;
                return Ok(0);
            }
            if matches!(name.as_str(), "licenses" | "licences")
                && !std::path::Path::new(name).is_file()
            {
                return licenses::run(arguments);
            }
            if name == "convert" {
                if arguments.is_empty() && std::io::stdin().is_terminal()
                    || matches!(arguments, [flag] if matches!(flag.as_str(), "-h" | "--help"))
                {
                    write_stdout(cold_text::local(cold_text::LOCAL_CONVERT_HELP).as_bytes())?;
                    return Ok(0);
                }
                return run_native_with_origin(program, arguments, compat_explicit, false, json);
            }
            if let Some(command) = subcommands::Subcommand::from_name(name) {
                return subcommands::run_with_mode(command, arguments, json);
            }
            if let Some((command, option)) = subcommands::Subcommand::from_alias(name) {
                let arguments: Vec<String> = std::iter::once(option.to_owned())
                    .chain(arguments.iter().cloned())
                    .collect();
                return subcommands::run(command, &arguments);
            }
        }
        return run_native_with_origin(program, rest, compat_explicit, true, json);
    }
    let mut env = NativeEnvironment::default();
    let (settings, positional, command) = settings_from_args(rest, &mut env)?;
    if let Some(command) = command {
        run_info(&command, program, &settings)?;
    } else {
        convert::run_once(settings, positional)?;
    }
    Ok(0)
}

fn run_info(command: &cli::InfoCommand, program: &str, settings: &Settings) -> Result<()> {
    let data_dir = settings
        .data_dir
        .clone()
        .unwrap_or_else(default_user_data_dir);
    let bytes = info::run(command, program, &data_dir, settings.native.mode)?;
    let bytes = if info::command_uses_native_eol(command, &bytes) {
        info::apply_native_eol(bytes, cfg!(windows))
    } else {
        bytes
    };
    write_stdout(&bytes)
}

fn write_stdout_text(text: &str) -> Result<()> {
    let bytes = info::apply_native_eol(text.as_bytes().to_vec(), cfg!(windows));
    write_stdout(&bytes)
}

/// Runs a conversion in native mode: the native options, `weavon.yaml`,
/// `--print-config` and the batch of `--output-dir`.
fn run_native_with_origin(
    program: &str,
    rest: &[String],
    compat_explicit: bool,
    allow_subcommand_hint: bool,
    json: JsonMode,
) -> Result<i32> {
    let (run, after_separator) = native_settings_with_origin(
        program,
        rest,
        compat_explicit,
        native::config::ProjectConfig::Find,
        &mut weavon::NativeHost,
    )?;
    match run {
        NativeRun::Exit(code) => Ok(code),
        NativeRun::Convert(mut settings, positional) => {
            settings.native.json = json;
            convert::native_steps::set_machine_format(settings.native.diagnostics);
            if allow_subcommand_hint && !after_separator {
                check_mistyped_subcommand(&positional)?;
            }
            if settings.native.output_dir.is_some() {
                return subcommands::batch::run_conversion_batch(*settings, positional);
            }
            convert::run_native(settings, positional)
        }
    }
}

/// The result of [`native_settings`].
pub(crate) enum NativeRun {
    /// An information command or `--print-config` ran.
    Exit(i32),
    /// The settings and the positional arguments of a conversion.
    Convert(Box<Settings>, Vec<String>),
}

/// Applies the native options, `weavon.yaml` and the other options of a
/// native command line. `host` reads `weavon.yaml`, so a recording host
/// records it.
pub(crate) fn native_settings(
    program: &str,
    rest: &[String],
    project: native::config::ProjectConfig,
    host: &mut dyn weavon::Host,
) -> Result<NativeRun> {
    Ok(native_settings_with_origin(program, rest, false, project, host)?.0)
}

fn native_settings_with_origin(
    program: &str,
    rest: &[String],
    compat_explicit: bool,
    project: native::config::ProjectConfig,
    host: &mut dyn weavon::Host,
) -> Result<(NativeRun, bool)> {
    let parsed = opts::parse_with_native(rest, native::native_options());
    check_parsed(&parsed, CompatMode::Native)?;
    let mut base = Settings::default();
    base.native.mode = CompatMode::Native;
    base.native.compat_explicit = compat_explicit;
    base.native.offline = native::offline_from_env();
    for action in &parsed.native {
        native::apply(&mut base.native, action)?;
    }
    if base.native.help_all {
        run_info(&cli::InfoCommand::HelpAll, program, &base)?;
        return Ok((NativeRun::Exit(0), false));
    }
    let applied = native::config::select(project, &base.native, &parsed, host)?;
    let plain = applied.as_ref().map(|_| base.clone());
    let mut config_to = None;
    let mut include_root = None;
    let mut config_path = None;
    let config = applied.map(|applied| {
        config_to = native::config::ConfigTo::of(&applied);
        base.native.trusted = applied.scripts;
        include_root = applied.include_root;
        config_path = Some(applied.path);
        applied.config
    });
    if let Some(config) = &config {
        let cwd = host.working_directory().ok();
        native::config::apply(config, &mut base, cwd.as_ref().map(|cwd| cwd.as_str()));
        if base.native.include_root.is_none() {
            base.native.include_root = include_root;
        }
        base.to = None;
        // Clear repeatable CLI attachment lists before re-applying CLI native
        // flags so attachments are not duplicated on the second pass.
        base.native.pdf_prepend.clear();
        base.native.pdf_append.clear();
        // The command line wins over the project file.
        for action in &parsed.native {
            native::apply(&mut base.native, action)?;
        }
    }
    let mut env = NativeEnvironment::default();
    let (mut settings, mut command) = apply_actions(&parsed, base, &mut env)?;
    let (outputs, map) = convert::outputs(&parsed)?;
    if settings.to.is_none()
        && let Some(config_to) = config_to
    {
        let formats: Vec<&str> = outputs
            .iter()
            .map(|output| &output.path)
            .chain(&settings.output_file)
            .filter(|path| *path != "-")
            .filter_map(|path| convert::format_from_extension(path))
            .collect();
        let output_format = formats
            .iter()
            .find(|format| **format == FormatId::Pdf)
            .or(formats.first());
        settings.to = config_to.resolve(output_format.copied());
    }
    // A defaults file can turn on the sandbox. The project file then does
    // not apply.
    let config = if settings.sandbox && config.is_some() {
        if let Some(plain) = plain {
            (settings, command) = apply_actions(&parsed, plain, &mut env)?;
        }
        None
    } else {
        config
    };
    if settings.native.math_svg {
        settings.html_math_method = weavon::HtmlMathMethod::MathSvg;
    }
    if outputs
        .last()
        .is_some_and(|last| settings.output_file.as_ref() != Some(&last.path))
    {
        return Err(opt_err(
            "weavon: a defaults file sets output-file after the last -o. Give each output with -o.",
        ));
    }
    settings.native.outputs = outputs;
    settings.native.map = map;
    let config_path = config.as_ref().and(config_path.as_ref());
    for path in env.defaults_read.iter().chain(config_path) {
        settings.native.record_read(path);
    }
    if let Some(command) = command {
        run_info(&command, program, &settings)?;
        return Ok((NativeRun::Exit(0), false));
    }
    if settings.native.print_config {
        write_stdout(native::config::print(config, &parsed, &settings).as_bytes())?;
        return Ok((NativeRun::Exit(0), false));
    }
    let after_separator = parsed.first_positional_after_separator;
    Ok((
        NativeRun::Convert(Box::new(settings), parsed.positional),
        after_separator,
    ))
}

/// Returns the host of a conversion without `--sandbox`: the real system,
/// with the network policy and native SSRF guard of the conversion. Each
/// conversion has its own host, so the policy of one conversion does not
/// change another.
pub(crate) fn native_host(settings: &Settings, inputs: &[String]) -> weavon::GuardedNativeHost {
    weavon::GuardedNativeHost::for_mode(settings.native.mode, settings.native.offline, inputs)
}

/// Returns `true` when the command line turns on the sandbox: the last
/// `--sandbox` option has no value or a value other than `false`.
pub(crate) fn sandbox_requested(parsed: &opts::Parsed) -> bool {
    parsed
        .actions
        .iter()
        .rfind(|action| action.opt == opts::Opt::Sandbox)
        .is_some_and(|action| {
            !action
                .value
                .as_deref()
                .is_some_and(|value| value.eq_ignore_ascii_case("false"))
        })
}

fn version_requested(arguments: &[String]) -> bool {
    arguments
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "-v" || arg == "--version")
}

/// Runs the Lua interpreter with the arguments after `pandoc lua`.
fn lua_interpreter(program: &str, arguments: &[String]) -> Result<()> {
    lua::interpreter(program, arguments)
}

/// Writes bytes to standard output. A closed downstream pipe (`BrokenPipe`)
/// exits cleanly like standard Unix CLI tools.
pub fn write_stdout(bytes: &[u8]) -> Result<()> {
    memory::end_watch_before_output();
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(bytes).and_then(|()| stdout.flush()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(Error::Io(
            weavon::ast::join_text!("<stdout>: ", error).into_text(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoEnvironment;

    impl Environment for NoEnvironment {
        fn warn(&mut self, _: &str) {}
        fn apply_defaults(&mut self, _: &mut Settings, name: &str) -> Result<()> {
            Err(Error::Io(name.into()))
        }
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[cfg(feature = "server")]
    #[test]
    fn server_dispatch_uses_the_executable_name_first() {
        use CompatMode::{Native, Pandoc3_14};

        for (program, mode) in [
            ("/bin/weavon-server", Native),
            ("/bin/pandoc-server", Pandoc3_14),
        ] {
            let named = args(&[program, "server", "--help"]);
            assert_eq!(
                server_dispatch(&program_name(&named), &named[1..], None),
                Some(ServerDispatch::Http(mode, named[1..].to_vec()))
            );
        }
        for program in ["/bin/weavon-server.cgi", "C:\\bin\\Pandoc-Server.CGI.EXE"] {
            let named = args(&[program, "server", "--help"]);
            assert_eq!(
                server_dispatch(&program_name(&named), &named[1..], Some("native")),
                Some(ServerDispatch::Cgi(&named[1..]))
            );
        }
        let subcommand = args(&["server", "--port=0"]);
        let port = args(&["--port=0"]);
        for (program, mode) in [
            ("weavon", Native),
            ("", Native),
            ("..", Native),
            ("pandoc", Pandoc3_14),
        ] {
            assert_eq!(
                server_dispatch(program, &subcommand, None),
                Some(ServerDispatch::Http(mode, port.clone()))
            );
        }
        for ordinary in [
            &["--server"][..],
            &["--", "server"],
            &[],
            &["--compat=x", "server"],
        ] {
            assert_eq!(server_dispatch("weavon", &args(ordinary), None), None);
        }
    }

    #[cfg(feature = "server")]
    #[test]
    fn server_mode_follows_the_compat_option_and_the_variable() {
        use CompatMode::{Native, Pandoc3_14};

        let http = |mode, rest: &[&str]| Some(ServerDispatch::Http(mode, args(rest)));
        let compat = args(&["--compat=pandoc-3.14", "server", "--port=0"]);
        assert_eq!(
            server_dispatch("weavon", &compat, None),
            http(Pandoc3_14, &["--port=0"])
        );
        let subcommand = args(&["server"]);
        assert_eq!(
            server_dispatch("weavon", &subcommand, Some("pandoc-3.14")),
            http(Pandoc3_14, &[])
        );
        assert_eq!(
            server_dispatch("pandoc", &subcommand, Some("native")),
            http(Native, &[])
        );
        let option = args(&["--compat", "pandoc-3.14"]);
        assert_eq!(
            server_dispatch("weavon-server", &option, None),
            http(Pandoc3_14, &[])
        );
        assert_eq!(
            server_dispatch("weavon-server", &[], Some("pandoc")),
            http(Pandoc3_14, &[])
        );
        // `pandoc-server` does not know `--compat` and stays in compat mode.
        let native = args(&["--compat=native"]);
        assert_eq!(
            server_dispatch("pandoc-server", &native, Some("native")),
            http(Pandoc3_14, &["--compat=native"])
        );
        assert!(matches!(
            server_dispatch("weavon-server", &args(&["--compat=x"]), None),
            Some(ServerDispatch::Invalid(Error::Option(_)))
        ));
    }

    #[test]
    fn program_names_ignore_the_directory_the_suffix_and_the_case() {
        for (path, name) in [
            ("/usr/bin/pandoc", "pandoc"),
            ("C:\\bin\\Pandoc-Lua.Exe", "pandoc-lua"),
            ("pandoc.exe", "pandoc"),
            ("", ""),
        ] {
            assert_eq!(program_name(&args(&[path])), name);
        }
        assert_eq!(program_name(&[]), "weavon");
    }

    #[test]
    fn errors_come_before_unknown_options() {
        let error =
            settings_from_args(&args(&["--nosuch", "--to"]), &mut NoEnvironment).unwrap_err();
        assert_eq!(
            error.to_string(),
            "option `--to' requires an argument FORMAT\nUnknown option --nosuch.\nTry pandoc --help for more information."
        );
        let error = settings_from_args(&args(&["--zz", "-x"]), &mut NoEnvironment).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Unknown option --zz.\nUnknown option -x.\nTry pandoc --help for more information."
        );
        assert_eq!(error.exit_code(), 6);
    }

    #[test]
    fn an_information_command_stops_the_options() {
        let (_, _, command) = settings_from_args(
            &args(&["--list-input-formats", "--toc-depth=9"]),
            &mut NoEnvironment,
        )
        .unwrap();
        assert_eq!(command, Some(cli::InfoCommand::ListInputFormats));
        assert!(settings_from_args(&args(&["--toc-depth=9", "-h"]), &mut NoEnvironment).is_err());
    }

    #[test]
    fn main_thread_info_fast_path_matches_simple_flags_only() {
        for program in ["weavon", "pandoc", ""] {
            for flag in ["--version", "-v", "--help", "-h"] {
                assert!(
                    is_main_thread_info_request(program, &args(&[flag])),
                    "{program} {flag}"
                );
            }
        }
        for program in [
            "pandoc-server",
            "weavon-server",
            "pandoc-server.cgi",
            "weavon-server.cgi",
            "pandoc-lua",
        ] {
            for flag in ["--version", "-v", "--help", "-h"] {
                assert!(
                    !is_main_thread_info_request(program, &args(&[flag])),
                    "{program} {flag}"
                );
            }
        }
        for rest in [
            &[][..],
            &["--version", "input.md"],
            &["--compat=pandoc-3.14", "--version"],
            &["server", "--help"],
            &["-sv"],
        ] {
            assert!(!is_main_thread_info_request("weavon", &args(rest)));
        }
        let dir = default_user_data_dir();
        assert_eq!(
            info::version_text(&program_name(&args(&["/usr/local/bin/weavon"])), &dir),
            info::version_text("weavon", &dir)
        );
        assert_eq!(
            info::version_text(&program_name(&args(&["/usr/local/bin/pandoc"])), &dir),
            info::version_text("pandoc", &dir)
        );
        assert_eq!(
            fast_version_program("/usr/local/bin/weavon"),
            Some("weavon")
        );
        assert_eq!(fast_version_program("C:\\bin\\PANDOC.EXE"), Some("pandoc"));
        assert_eq!(fast_version_program("/usr/bin/pandoc"), Some("pandoc"));
        assert_eq!(fast_version_program("🦀a"), Some("weavon"));
        for special in [
            "pandoc-server",
            "/bin/WEAVON-SERVER.EXE",
            "pandoc-server.cgi",
            "weavon-server.cgi",
            "C:\\bin\\Pandoc-Lua.exe",
        ] {
            assert_eq!(fast_version_program(special), None, "{special}");
        }
    }

    #[test]
    fn native_version_word_prints_version_when_no_file_exists() {
        assert!(!std::path::Path::new("version").exists());
        let code = run_checked(
            "weavon",
            CompatMode::Native,
            false,
            &args(&["version"]),
            JsonMode::Off,
        )
        .unwrap();
        assert_eq!(code, 0);
        let compat_err = run_checked(
            "weavon",
            CompatMode::Pandoc3_14,
            true,
            &args(&["version"]),
            JsonMode::Off,
        )
        .unwrap_err();
        assert_eq!(compat_err.exit_code(), 1);
    }

    #[test]
    fn unknown_option_points_to_help_all_in_native_mode_and_stays_pandoc_in_compat() {
        let parsed = opts::parse_with_native(&args(&["--unknown-flag"]), native::native_options());
        let native_err = check_parsed(&parsed, CompatMode::Native).unwrap_err();
        assert_eq!(
            native_err.to_string(),
            "Unknown option --unknown-flag.\nTry weavon --help-all or weavon help convert for more information."
        );
        let compat_parsed = opts::parse(&args(&["--clean"]));
        let compat_err = check_parsed(&compat_parsed, CompatMode::Pandoc3_14).unwrap_err();
        assert_eq!(
            compat_err.to_string(),
            "Unknown option --clean.\nTry pandoc --help for more information."
        );
    }
}
