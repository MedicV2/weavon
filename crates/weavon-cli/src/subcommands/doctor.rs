//! `weavon doctor`: the environment checks (ADR 34 item 5).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use weavon::ast::SortCold as _;
use weavon::ast::json::JsonWriter;
use weavon::{NativeHost, Result, WEAVON_VERSION};

use super::args::{Arg, Args};
use super::document::write_output;

const KNOWN: &str = "json help";

/// The status of the embedded engine. It is part of the program, so it is
/// always present.
const EMBEDDED_STATUS: &str = "built-in (pure Rust)";

/// The external PDF engines that `--pdf-engine` can run, one per line.
const PDF_ENGINES_TEXT: &str = "\
pdflatex
xelatex
lualatex
typst
tectonic
wkhtmltopdf
weasyprint
prince
groff
context
pdfroff
";

/// The facts of the environment.
struct Report {
    lua: bool,
    server: bool,
    syntaxes: usize,
    data_dir: String,
    data_dir_exists: bool,
    csl_locales: usize,
    config: Option<String>,
    pandoc: Pandoc,
    engines: Vec<(&'static str, Option<PathBuf>)>,
}

/// The `pandoc` program that the PATH finds.
pub(super) enum Pandoc {
    /// No `pandoc` on the PATH.
    Missing,
    /// `pandoc` is this program, through a link or a copy (drop-in mode).
    Weavon(PathBuf),
    /// `pandoc` is another program.
    Other(PathBuf),
}

impl Pandoc {
    pub(super) fn find(path: &std::ffi::OsStr) -> Pandoc {
        let Some(found) = find_program("pandoc", path) else {
            return Pandoc::Missing;
        };
        if is_this_program(&found) {
            Pandoc::Weavon(found)
        } else {
            Pandoc::Other(found)
        }
    }

    fn path(&self) -> Option<&Path> {
        match self {
            Pandoc::Missing => None,
            Pandoc::Weavon(path) | Pandoc::Other(path) => Some(path),
        }
    }

    fn line(&self) -> String {
        match self {
            Pandoc::Missing => {
                "not found\n  hint: run weavon setup pandoc to turn drop-in mode on".to_owned()
            }
            Pandoc::Weavon(path) => format!(
                "{} (weavon, drop-in mode is on)\n  hint: run weavon setup pandoc --undo to turn \
                 drop-in mode off",
                path.display()
            ),
            Pandoc::Other(path) => weavon::ast::join_text!(
                path.display(),
                " (another program)\n  hint: run weavon setup pandoc to turn drop-in mode on"
            ),
        }
    }
}

/// Returns the folder that holds `path`.
pub(super) fn folder_of(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Returns the resolved file of `path` and the resolved file of this
/// program. On Windows the PATH search gives the name without `.exe`.
fn resolved_with_this(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let this = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .ok()?;
    let candidate = if path.is_file() {
        path.to_path_buf()
    } else {
        path.with_extension("exe")
    };
    Some((std::fs::canonicalize(candidate).ok()?, this))
}

/// Returns whether `path` is the file of this program after the symbolic
/// links are resolved. A hard link or a copy is another file.
pub(super) fn is_this_file(path: &Path) -> bool {
    resolved_with_this(path).is_some_and(|(candidate, this)| candidate == this)
}

/// Returns whether `path` runs this program: the same file after the links
/// are resolved, or a copy with the same bytes (a Windows `pandoc.exe`).
pub(super) fn is_this_program(path: &Path) -> bool {
    let Some((candidate, this)) = resolved_with_this(path) else {
        return false;
    };
    if candidate == this {
        return true;
    }
    let same_size = match (candidate.metadata(), this.metadata()) {
        (Ok(a), Ok(b)) => a.len() == b.len(),
        _ => false,
    };
    same_size
        && matches!(
            (std::fs::read(&candidate), std::fs::read(&this)),
            (Ok(a), Ok(b)) if a == b
        )
}

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("doctor", KNOWN, arguments);
    let mut json = false;
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Option(name, value) if name == "--json" => {
                args.flag(&name, value)?;
                json = true;
            }
            Arg::Option(name, _) => return Err(args.unknown(&name)),
            Arg::Positional(path) => return Err(args.extra(&path)),
        }
    }
    let report = collect();
    let text = if json {
        report_json(&report)
    } else {
        report_text(&report)
    };
    write_output(None, text.as_bytes())?;
    Ok(0)
}

fn collect() -> Report {
    let data_dir = crate::default_user_data_dir();
    let csl = Path::new(&data_dir).join("csl");
    let csl_locales = std::fs::read_dir(&csl).map_or(0, |entries| {
        entries
            .filter_map(std::result::Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("locales-"))
            .count()
    });
    let path = std::env::var_os("PATH").unwrap_or_default();
    let engines = PDF_ENGINES_TEXT
        .lines()
        .map(|engine| (engine, find_program(engine, &path)))
        .collect();
    Report {
        pandoc: Pandoc::find(&path),
        lua: cfg!(feature = "lua"),
        server: cfg!(feature = "server"),
        syntaxes: weavon_highlight::Registry::embedded()
            .language_names()
            .len(),
        data_dir_exists: Path::new(&data_dir).is_dir(),
        data_dir,
        csl_locales,
        config: crate::native::config::discover(".", &mut NativeHost),
        engines,
    }
}

/// Returns the absolute folders of `path`, in order. A relative entry, such
/// as `.` or an empty entry, names the working folder, which can hold
/// untrusted files, so weavon never uses one.
pub(super) fn path_dirs(path: &std::ffi::OsStr) -> impl Iterator<Item = PathBuf> + '_ {
    std::env::split_paths(path).filter(|dir| dir.is_absolute())
}

/// Returns the path of an executable file with the name in a folder of
/// `path`.
pub(super) fn find_program(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    path_dirs(path).find_map(|dir| {
        let candidate = dir.join(name);
        is_executable(&candidate).then_some(candidate)
    })
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file() || path.with_extension("exe").is_file()
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn report_text(report: &Report) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "weavon {WEAVON_VERSION}");
    let _ = writeln!(out, "mode: native (--compat=pandoc selects compat mode)");
    let _ = writeln!(out, "lua: {} (Lua 5.4 with LPeg)", yes_no(report.lua));
    let _ = writeln!(out, "server: {}", yes_no(report.server));
    let _ = writeln!(out, "highlight syntaxes: {}", report.syntaxes);
    let _ = writeln!(
        out,
        "user data directory: {} ({})",
        report.data_dir,
        if report.data_dir_exists {
            "found"
        } else {
            "missing"
        }
    );
    let _ = writeln!(out, "csl locales in user data: {}", report.csl_locales);
    let _ = writeln!(
        out,
        "config: {}",
        report.config.as_deref().unwrap_or("none")
    );
    let _ = writeln!(out, "pandoc on path: {}", report.pandoc.line());
    out.push_str("pdf engines:\n");
    let _ = writeln!(out, "  {}: {EMBEDDED_STATUS}", weavon_pdf::EMBEDDED_ENGINE);
    for (engine, found) in &report.engines {
        match found {
            Some(path) => {
                let _ = writeln!(out, "  {engine}: {}", path.display());
            }
            None => {
                let _ = writeln!(out, "  {engine}: not found");
            }
        }
    }
    weavon::terminal_text(&out).into_owned()
}

fn report_json(report: &Report) -> String {
    let mut engines: Vec<(&str, Option<String>)> = Vec::with_capacity(report.engines.len() + 1);
    engines.push((
        weavon_pdf::EMBEDDED_ENGINE,
        Some(EMBEDDED_STATUS.to_owned()),
    ));
    for (engine, found) in &report.engines {
        let val = found.as_ref().map(|path| path.display().to_string());
        if let Some(entry) = engines.iter_mut().find(|(k, _)| k == engine) {
            entry.1 = val;
        } else {
            engines.push((engine, val));
        }
    }
    engines.sort_cold_by_key(|(k, _)| *k);
    let pandoc_path = report.pandoc.path().map(|path| path.display().to_string());
    let mut writer = JsonWriter::pretty(2);
    writer.object(|w| {
        w.field_opt_str("config", report.config.as_deref())
            .field_usize("csl_locales", report.csl_locales)
            .field_usize("highlight_syntaxes", report.syntaxes)
            .field_bool("lpeg", report.lua)
            .field_bool("lua", report.lua)
            .field_str("mode", "native")
            .field_bool(
                "pandoc_is_weavon",
                matches!(report.pandoc, Pandoc::Weavon(_)),
            )
            .field_opt_str("pandoc_on_path", pandoc_path.as_deref())
            .field("pdf_engines", |w| {
                w.object(|w| {
                    for (engine, value) in &engines {
                        w.field_opt_str(engine, value.as_deref());
                    }
                });
            })
            .field_bool("server", report.server)
            .field_str("user_data_dir", &report.data_dir)
            .field_bool("user_data_dir_exists", report.data_dir_exists)
            .field_str("version", WEAVON_VERSION);
    });
    let mut text = writer.into_string();
    text.push('\n');
    text
}
