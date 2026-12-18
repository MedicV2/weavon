//! What the program may show on its standard output and its standard error.
//! Each decision about escape codes, art and motion on a stream comes from
//! [`stdout_surface`] or [`stderr_surface`].
//!
//! The drawings use printable characters, carriage returns, line breaks,
//! cursor moves up, line erases, the bold and faint styles and the colours
//! of the mark. They never change a mode of the terminal and never read
//! input.

mod canvas;
mod line;
mod live;
mod mark;
mod palette;
mod reader;
mod welcome;

use std::ffi::OsString;
use std::io::IsTerminal;
use std::sync::OnceLock;

pub(crate) use live::{
    Kind, Progress, Status, draws_stages, relay_stage, stage_sink, write_stderr,
};
pub(crate) use reader::Event;
pub(crate) use welcome::welcome;

/// What a stream can show. A later variant can show more.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Surface {
    /// Bytes with no escape codes: a pipe, a file, `NO_COLOR` or
    /// `TERM=dumb`.
    Plain,
    /// Styles but no art: `CI`, `WEAVON_MOTION=off` or a locale without
    /// UTF-8.
    Styled,
    /// Styles and still art, but no cursor moves: a terminal of an unknown
    /// type or of an unknown size, such as Windows Terminal.
    Still,
    /// Styles, art and motion.
    Live,
}

impl Surface {
    /// Returns `true` when the stream takes the codes of styles and colors.
    pub(crate) fn styled(self) -> bool {
        self != Surface::Plain
    }

    /// Decides from the facts of the stream and the environment. On Windows
    /// the program has no safe way to read the size of the console, so a
    /// console gets no motion. Windows Terminal (`WT_SESSION`) shows each
    /// character with no UTF-8 locale. An older console gets no art.
    fn of(terminal: bool, windows: bool, var: impl Fn(&str) -> Option<OsString>) -> Surface {
        let set = |name: &str| var(name).is_some_and(|value| !value.is_empty());
        let term = var("TERM").filter(|term| !term.is_empty());
        if !terminal || set("NO_COLOR") || term.as_deref() == Some("dumb".as_ref()) {
            return Surface::Plain;
        }
        let ci = var("CI").is_some_and(|value| !matches!(value.to_str(), Some("" | "0" | "false")));
        let still = var("WEAVON_MOTION").is_some_and(|value| value.eq_ignore_ascii_case("off"));
        let utf8 = ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .find_map(|name| var(name).filter(|value| !value.is_empty()))
            .is_some_and(|locale| {
                let locale = locale.to_string_lossy().to_ascii_lowercase();
                locale.contains("utf-8") || locale.contains("utf8")
            });
        let windows_terminal = windows && set("WT_SESSION");
        if ci || still || !(utf8 || windows_terminal) {
            Surface::Styled
        } else if term.is_none() || windows {
            Surface::Still
        } else {
            Surface::Live
        }
    }
}

fn environment(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

/// Returns what standard output can show.
pub(crate) fn stdout_surface() -> Surface {
    static STDOUT: OnceLock<Surface> = OnceLock::new();
    *STDOUT.get_or_init(|| Surface::of(std::io::stdout().is_terminal(), cfg!(windows), environment))
}

/// Returns what standard error can show. Motion needs the size of the
/// terminal. In the child process of a memory limit, standard error is a
/// pipe to the parent, so the child gets the styles of the terminal of the
/// parent but never draws: the parent draws.
pub(crate) fn stderr_surface() -> Surface {
    static STDERR: OnceLock<Surface> = OnceLock::new();
    *STDERR.get_or_init(|| {
        let terminal = crate::memory::child::stderr_is_terminal();
        match Surface::of(terminal, cfg!(windows), environment) {
            surface if crate::memory::child::in_child() => surface.min(Surface::Styled),
            Surface::Live if size().is_none() => Surface::Still,
            surface => surface,
        }
    })
}

/// Returns `true` when a native command with `settings` may draw: it is
/// not quiet, its diagnostics are text, and it does not print its
/// arguments.
pub(crate) fn may_draw(settings: &crate::settings::Settings) -> bool {
    let quiet = settings.verbosity == weavon::Verbosity::Error;
    let text = matches!(
        settings.native.diagnostics,
        None | Some(weavon::DiagnosticFormat::Human)
    );
    !quiet && text && !settings.dump_args && !settings.native.json.enabled()
}

/// Starts the drawing of a native command on standard error when the
/// stream is live and [`may_draw`] allows it.
pub(crate) fn progress(
    settings: &crate::settings::Settings,
    kind: Kind,
    status: Status,
) -> Option<Progress> {
    may_draw(settings)
        .then(|| Progress::start(kind, status))
        .flatten()
}

/// Starts the drawing of one native conversion to a file. `inputs` are the
/// inputs that the conversion reads. The line names each stage, for
/// example `Typesetting book.pdf`. A Lua script can write to the terminal
/// itself, with `print`, `io.write` or a command, and a person can type the
/// input on the terminal, so these conversions get no drawing.
pub(crate) fn convert_progress(
    settings: &crate::settings::Settings,
    inputs: &[String],
) -> Option<Progress> {
    let reads_stdin = inputs.is_empty() || inputs.iter().any(|input| input == "-");
    if crate::convert::runs_lua(settings) || (reads_stdin && std::io::stdin().is_terminal()) {
        return None;
    }
    let output = settings
        .output_file
        .as_deref()
        .filter(|output| *output != "-")?;
    let input = match inputs {
        [one] if one != "-" => file_name(one),
        [] | [_] => "standard input".to_owned(),
        many => weavon::ast::join_text!(many.len(), " files"),
    };
    let label = weavon::ast::join_text!("Converting ", input);
    let kind = Kind::Convert {
        input,
        output: file_name(output),
    };
    progress(
        settings,
        kind,
        Status {
            label,
            ..Status::default()
        },
    )
}

/// Returns `count` and `noun`, with the plural of the noun when the count
/// is not one: `1 file`, `2 files`.
pub(crate) fn count_of(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{plural}")
}

/// Returns the last part of `path`, safe to show on one terminal line.
pub(crate) fn file_name(path: &str) -> String {
    let name = std::path::Path::new(path)
        .file_name()
        .map_or(path.into(), |name| name.to_string_lossy());
    line_text(&name)
}

/// Returns `text` safe to show in one terminal line. A control character
/// becomes its Unicode picture, also a line break and a tab. A bidi
/// embedding, override or isolate character becomes U+FFFD, so that the
/// text keeps its order.
pub(crate) fn line_text(text: &str) -> String {
    weavon::terminal_text(text)
        .chars()
        .map(|c| match c {
            '\n' => '\u{240A}',
            '\t' => '\u{2409}',
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => '\u{FFFD}',
            c => c,
        })
        .collect()
}

/// Returns the columns and the rows of the terminal on standard error.
#[cfg(unix)]
fn size() -> Option<(usize, usize)> {
    let size = rustix::termios::tcgetwinsize(std::io::stderr()).ok()?;
    (size.ws_col > 0 && size.ws_row > 0)
        .then(|| (usize::from(size.ws_col), usize::from(size.ws_row)))
}

#[cfg(not(unix))]
fn size() -> Option<(usize, usize)> {
    None
}

/// The widths of the mark, from the largest. Each width gives a different
/// [`mark::height`].
const MARK_WIDTHS: [usize; 4] = [24, 20, 16, 12];

/// Returns the largest mark width up to `largest` whose mark leaves
/// `columns` free columns and `rows` free rows of the terminal, with its
/// rows.
fn mark_fit(largest: usize, columns: usize, rows: usize) -> Option<(usize, usize)> {
    MARK_WIDTHS
        .into_iter()
        .filter(|width| *width <= largest)
        .map(|width| (width, mark::height(width)))
        .find(|&(width, height)| width <= columns && height <= rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface(terminal: bool, vars: &[(&str, &str)]) -> Surface {
        Surface::of(terminal, false, |name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
    }

    const LIVE: [(&str, &str); 2] = [("TERM", "xterm-256color"), ("LANG", "en_US.UTF-8")];

    #[test]
    fn a_terminal_with_a_utf8_locale_is_live() {
        assert_eq!(surface(true, &LIVE), Surface::Live);
        assert_eq!(surface(false, &LIVE), Surface::Plain);
    }

    #[test]
    fn no_color_and_a_dumb_terminal_give_plain_bytes() {
        let with = |extra: (&'static str, &'static str)| {
            let mut vars = LIVE.to_vec();
            vars.insert(0, extra);
            surface(true, &vars)
        };
        assert_eq!(with(("NO_COLOR", "1")), Surface::Plain);
        assert_eq!(with(("NO_COLOR", "")), Surface::Live);
        assert_eq!(with(("TERM", "dumb")), Surface::Plain);
    }

    #[test]
    fn ci_still_motion_and_other_locales_keep_styles_without_art() {
        let with = |extra: (&'static str, &'static str)| {
            let mut vars = LIVE.to_vec();
            vars.insert(0, extra);
            surface(true, &vars)
        };
        assert_eq!(with(("CI", "true")), Surface::Styled);
        assert_eq!(with(("CI", "false")), Surface::Live);
        assert_eq!(with(("WEAVON_MOTION", "off")), Surface::Styled);
        assert_eq!(with(("WEAVON_MOTION", "on")), Surface::Live);
        assert_eq!(with(("LC_ALL", "C")), Surface::Styled);
        assert_eq!(with(("LC_CTYPE", "C.UTF-8")), Surface::Live);
    }

    #[test]
    fn an_unknown_terminal_type_and_windows_terminal_get_still_art() {
        assert_eq!(surface(true, &[("LANG", "en_US.UTF-8")]), Surface::Still);
        let windows = |vars: &'static [&'static str]| {
            Surface::of(true, true, |name| vars.contains(&name).then(|| "1".into()))
        };
        assert_eq!(windows(&["WT_SESSION"]), Surface::Still);
        assert_eq!(windows(&["WT_SESSION", "TERM"]), Surface::Still);
        assert_eq!(windows(&[]), Surface::Styled);
        assert_eq!(windows(&["WT_SESSION", "CI"]), Surface::Styled);
    }

    #[test]
    fn a_file_name_stays_on_one_line_in_its_own_order() {
        let name = file_name("dir/a\nb\tc\r\u{202e}d\u{2066}e.md");
        assert!(
            !name.contains(['\n', '\t', '\r', '\u{202e}', '\u{2066}']),
            "{name:?}"
        );
        assert_eq!(
            name.chars().count(),
            "a\nb\tc\r\u{202e}d\u{2066}e.md".chars().count()
        );
    }

    #[test]
    fn the_largest_mark_that_fits_wins() {
        assert_eq!(mark_fit(24, 200, 60).map(|fit| fit.0), Some(24));
        assert_eq!(mark_fit(20, 200, 60).map(|fit| fit.0), Some(20));
        let (width, rows) = mark_fit(24, 200, 12).unwrap();
        assert!(width < 24 && rows <= 12);
        assert_eq!(mark_fit(24, 11, 60), None);
    }
}
