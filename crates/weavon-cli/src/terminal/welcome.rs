//! The greeting under the help of `weavon` when a person runs it with no
//! arguments in a terminal. The first time, the page forms from scattered
//! ink, folds its corners, wakes and looks at two commands to try. Later
//! runs show the page at rest at once, so they take no time.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use weavon::ast::slicing::SliceExt as _;

use weavon::ast::SortCold as _;

use super::Surface;
use super::canvas::screen;
use super::line::{BOLD, FAINT, NORMAL};
use super::reader::{Pose, ease};

const FRAME: Duration = Duration::from_millis(50);
const LENGTH: f32 = 1.6;
const FORMED: f32 = 0.4;
const GAP: &str = "    ";
const EXAMPLE: &str = "weavon notes.md -o notes.html";
const HELP: &str = "weavon help convert";
const SHORT_HELP: &str = "weavon help";
/// The rows under the greeting that it leaves free: the row of the prompt
/// and one row to spare.
const SPARE_ROWS: usize = 2;
/// The size of a terminal that does not tell its size.
const UNKNOWN_SIZE: (usize, usize) = (80, 24);

const LEFT: &[(f32, f32)] = &[(0.0, 0.0), (0.39, 0.0), (0.69, 1.0)];
const RIGHT: &[(f32, f32)] = &[(0.0, 0.0), (0.52, 0.0), (0.82, 1.0)];
const FACE: &[(f32, f32)] = &[(0.0, 0.0), (0.76, 0.0), (0.92, 1.0)];
const EYES: &[(f32, f32)] = &[(0.0, 0.0), (0.92, 0.0), (1.13, 1.12), (1.35, 1.0)];
const GAZE: &[(f32, f32)] = &[(0.0, 0.0), (1.12, 0.0), (1.52, 0.55)];

/// The page at rest after a later run: glad eyes on the commands.
const GLAD: Pose = Pose {
    left: 1.0,
    right: 1.0,
    gaze: 0.5,
    eyes: -0.6,
    face: 1.0,
    bend: 0.0,
    blush: 0.0,
};

/// Writes the greeting to standard error when standard output and standard
/// error are terminals. Call it after the help is on the terminal, so that
/// the greeting is the last text on the screen. A terminal with no room for
/// the page gets the text at once. Only a greeting that ends with the page
/// on the screen counts as the first greeting.
pub(crate) fn welcome() {
    let surface = super::stderr_surface();
    if surface < Surface::Still || !super::stdout_surface().styled() {
        return;
    }
    let first = marker().filter(|path| {
        std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    });
    let Some(marker) = first else {
        still(GLAD, 12);
        return;
    };
    let room = super::size().is_some_and(|(columns, rows)| layout(columns, rows, 24).is_some());
    let seen = match surface {
        Surface::Live if room => animate(),
        _ => still(pose(LENGTH), 16),
    };
    if seen {
        remember(&marker);
    }
}

/// Plays the first greeting. Each frame fits the size of the terminal at
/// that frame. Returns `true` when the last frame shows the page.
fn animate() -> bool {
    let started = Instant::now();
    loop {
        let at = started.elapsed().as_secs_f32().min(LENGTH);
        let size = super::size();
        let (columns, rows) = size.unwrap_or(UNKNOWN_SIZE);
        let frame = compose(at, pose(at), columns, rows, 24);
        let mut canvas = screen();
        if canvas.show(&frame, columns).is_err() {
            return false;
        }
        if at >= LENGTH || size.is_none() {
            canvas.keep();
            drop(canvas);
            let ended = frame.is_empty() || super::write_stderr(b"\n").is_ok();
            return ended && size.is_some() && layout(columns, rows, 24).is_some();
        }
        drop(canvas);
        std::thread::sleep(FRAME);
    }
}

/// Writes the last frame once, with no cursor moves and no wait. Returns
/// `true` when the frame shows the page.
fn still(pose: Pose, largest: usize) -> bool {
    let (columns, rows) = super::size().unwrap_or(UNKNOWN_SIZE);
    let text: String = compose(LENGTH, pose, columns, rows, largest)
        .into_iter()
        .map(|row| row + "\n")
        .collect();
    super::write_stderr(text.as_bytes()).is_ok() && layout(columns, rows, largest).is_some()
}

/// Returns the empty file that records the first greeting, in the state
/// folder of Weavon: `$XDG_STATE_HOME/weavon`, else
/// `$HOME/.local/state/weavon`, and `%LOCALAPPDATA%\weavon` on Windows. A
/// relative folder gives no file, so the greeting never writes in the
/// current folder.
fn marker() -> Option<PathBuf> {
    let folder = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    };
    let state = if cfg!(windows) {
        folder("LOCALAPPDATA")?
    } else {
        folder("XDG_STATE_HOME").or_else(|| Some(folder("HOME")?.join(".local").join("state")))?
    };
    Some(state.join("weavon").join("welcomed"))
}

/// Makes the marker file. The exclusive create never replaces a file or
/// follows a link that is already there.
fn remember(path: &Path) {
    let mut folder = std::fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    if let Some(dir) = path.parent()
        && folder.create(dir).is_ok()
    {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path);
    }
}

/// Returns the pose of the first greeting at `at` seconds.
fn pose(at: f32) -> Pose {
    Pose {
        bend: super::reader::welcome_bend(at),
        blush: 0.0,
        left: ease(LEFT, at),
        right: ease(RIGHT, at),
        gaze: ease(GAZE, at),
        eyes: ease(EYES, at),
        face: ease(FACE, at),
    }
}

/// A line of text of the greeting, in the order of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Text {
    /// The name and the version.
    Title,
    Example,
    Help,
    /// The help command for a terminal too narrow for [`Text::Help`].
    ShortHelp,
}

impl Text {
    fn line(self) -> String {
        match self {
            Text::Title => weavon::ast::join_text!("weavon ", weavon::WEAVON_VERSION),
            Text::Example => EXAMPLE.to_owned(),
            Text::Help => HELP.to_owned(),
            Text::ShortHelp => SHORT_HELP.to_owned(),
        }
    }

    /// When the line starts and ends to type in, in seconds.
    fn typing(self) -> (f32, f32) {
        match self {
            Text::Title => (0.95, 1.2),
            Text::Example => (1.15, 1.42),
            Text::Help | Text::ShortHelp => (1.35, 1.6),
        }
    }
}

/// The lines beside the page and below it, from the best layout to the
/// least. A terminal that is too small for each of them gets the text with
/// no page.
const LAYOUTS: [(&[Text], &[Text]); 6] = [
    (&[Text::Title, Text::Example, Text::Help], &[]),
    (&[Text::Title, Text::Help], &[]),
    (&[Text::Title], &[Text::Help]),
    (&[], &[Text::Title, Text::Help]),
    (&[Text::Title, Text::ShortHelp], &[]),
    (&[Text::Title], &[]),
];

/// The place of the page and the text in a terminal.
#[derive(Debug, PartialEq, Eq)]
struct Layout {
    width: usize,
    height: usize,
    beside: &'static [Text],
    below: &'static [Text],
}

/// Returns the first of [`LAYOUTS`] that fits a terminal of `columns` and
/// `rows`, with the largest page up to `largest` that fits it.
fn layout(columns: usize, rows: usize, largest: usize) -> Option<Layout> {
    let widest = |texts: &[Text]| texts.iter().map(|text| text.line().len()).max();
    LAYOUTS.into_iter().find_map(|(beside, below)| {
        let room = match widest(beside) {
            Some(wide) => columns.checked_sub(2 + GAP.len() + wide + 1)?,
            None => columns.checked_sub(3)?,
        };
        if widest(below).is_some_and(|wide| wide + 3 > columns) {
            return None;
        }
        let under = if below.is_empty() { 0 } else { below.len() + 1 };
        let free = rows.checked_sub(SPARE_ROWS + 1 + under)?;
        let (width, height) = super::mark_fit(largest, room, free)?;
        (height >= block(beside)).then_some(Layout {
            width,
            height,
            beside,
            below,
        })
    })
}

/// Returns the rows of the text beside the page: the title, then a blank
/// row before the commands.
fn block(beside: &[Text]) -> usize {
    match beside.len() {
        count @ (0 | 1) => count,
        count => count + 1,
    }
}

/// Returns the rows of the greeting at `at` seconds for a terminal of
/// `columns` and `rows`: a blank row, then the page, at most `largest`
/// wide, with the text of the best layout that fits. A terminal too small
/// for the page gets only the text, in the rows above the prompt. The blank
/// row goes first when the rows are few.
fn compose(at: f32, pose: Pose, columns: usize, rows: usize, largest: usize) -> Vec<String> {
    let above_prompt = rows.saturating_sub(1);
    let body = match layout(columns, rows, largest) {
        Some(layout) => page(at, pose, &layout),
        None => text_only(at, columns, above_prompt),
    };
    let blank = !body.is_empty() && body.len() < above_prompt;
    blank.then(String::new).into_iter().chain(body).collect()
}

/// Returns at most `room` lines of the text that fit in `columns`. A help
/// command that works comes first, then the title and the example.
fn text_only(at: f32, columns: usize, room: usize) -> Vec<String> {
    let fits = |text: &Text| text.line().len() + 3 <= columns;
    let help = [Text::Help, Text::ShortHelp].into_iter().find(fits);
    let mut shown: Vec<Text> = help
        .into_iter()
        .chain([Text::Title, Text::Example].into_iter().filter(fits))
        .take(room)
        .collect();
    shown.sort_cold();
    shown
        .into_iter()
        .map(|text| weavon::ast::join_text!("  ", typed(text, at)))
        .collect()
}

/// Returns the rows of the page with the text of `layout`: the text beside
/// in the middle of the page, and the text below after a blank row. The
/// ink of the page takes its colours after it forms, and the text keeps the
/// colour of the terminal.
fn page(at: f32, pose: Pose, layout: &Layout) -> Vec<String> {
    let top = (layout.height - block(layout.beside)) / 2;
    let text_at = |row: usize| match row.checked_sub(top)? {
        0 => layout.beside.first(),
        offset if offset >= 2 => layout.beside.get(offset - 1),
        _ => None,
    };
    let palette = super::palette::palette();
    let inks = super::mark::paint(layout.width, pose);
    let mut rows: Vec<String> = formed(pose.rows(layout.width), at)
        .into_iter()
        .enumerate()
        .map(|(row, art)| {
            let ink = inks.get(row).map_or(&[][..], Vec::as_slice);
            let mut line = weavon::ast::join_text!("  ", palette.art(&art, ink));
            if let Some(text) = text_at(row) {
                line.push_str(GAP);
                line.push_str(&typed(*text, at));
            }
            line
        })
        .collect();
    if !layout.below.is_empty() {
        rows.push(String::new());
        rows.extend(
            layout
                .below
                .iter()
                .map(|text| weavon::ast::join_text!("  ", typed(*text, at))),
        );
    }
    rows
}

/// Returns the rows of the page with the ink that has landed at `at`
/// seconds.
fn formed(rows: Vec<String>, at: f32) -> Vec<String> {
    if at >= FORMED {
        return rows;
    }
    let landed = at / FORMED;
    rows.into_iter()
        .enumerate()
        .map(|(row, text)| {
            text.chars()
                .enumerate()
                .map(|(column, c)| {
                    if scatter(row, column) < landed {
                        c
                    } else {
                        ' '
                    }
                })
                .collect()
        })
        .collect()
}

/// Returns a fixed number from 0 to 1 for each cell, so that the ink of the
/// page lands in a scattered order.
fn scatter(row: usize, column: usize) -> f32 {
    let mixed = ((row * 31 + column * 17 + 7) as u32).wrapping_mul(2_654_435_761);
    (mixed >> 8) as f32 / (1u32 << 24) as f32
}

/// Returns the part of `text` that is typed at `at` seconds. The title
/// shows the name in bold and the version faint.
fn typed(text: Text, at: f32) -> String {
    let line = text.line();
    let (from, to) = text.typing();
    let shown = (((at - from) / (to - from)).clamp(0.0, 1.0) * line.len() as f32) as usize;
    let typed = line.at(..shown.min(line.len()));
    if text != Text::Title {
        return typed.to_owned();
    }
    let (name, version) = typed.split_at(typed.find(' ').unwrap_or(typed.len()));
    format!("{BOLD}{name}{NORMAL}{FAINT}{version}{NORMAL}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::line::visible;

    fn plain(rows: &[String]) -> Vec<String> {
        rows.iter().map(|row| visible(row)).collect()
    }

    #[test]
    fn the_page_forms_from_nothing_and_ends_looking_at_the_commands() {
        let first = compose(0.0, pose(0.0), 80, 24, 24);
        assert!(plain(&first).iter().all(|row| row.trim().is_empty()));
        let last = plain(&compose(LENGTH, pose(LENGTH), 80, 24, 24));
        assert_eq!(last.len(), 16);
        assert_eq!(last[0], "");
        let title = format!("weavon {}", weavon::WEAVON_VERSION);
        assert!(last[6].ends_with(&title));
        assert!(!last[7].contains("weavon"));
        assert!(last[8].ends_with(EXAMPLE));
        assert!(last[9].ends_with(HELP));
        assert!(pose(LENGTH).gaze > 0.0);
    }

    #[test]
    fn each_row_is_narrower_than_the_terminal_and_fits_its_height() {
        for columns in [20, 40, 50, 60, 80, 120] {
            for rows in [1, 2, 3, 6, 10, 12, 16, 24] {
                let mut at = 0.0;
                while at <= LENGTH {
                    let frame = compose(at, pose(at), columns, rows, 24);
                    assert!(frame.len() < rows, "{columns}x{rows} {frame:#?}");
                    for row in &frame {
                        assert!(
                            visible(row).chars().count() < columns,
                            "{columns}x{rows} {row:?}"
                        );
                        assert!(row.chars().all(|c| c == '\x1b' || !c.is_control()));
                    }
                    at += 0.1;
                }
            }
        }
    }

    #[test]
    fn a_narrow_terminal_drops_the_commands_and_then_the_page() {
        let narrow = plain(&compose(LENGTH, GLAD, 40, 24, 12));
        assert!(narrow.iter().all(|row| !row.contains(EXAMPLE)));
        assert!(narrow.iter().any(|row| row.contains("weavon ")));
        let title = format!("  weavon {}", weavon::WEAVON_VERSION);
        let tiny = plain(&compose(LENGTH, GLAD, 30, 4, 12));
        assert_eq!(tiny, [String::new(), title, format!("  {HELP}")]);
    }

    fn texts(columns: usize, rows: usize) -> Option<(&'static [Text], &'static [Text])> {
        layout(columns, rows, 24).map(|layout| (layout.beside, layout.below))
    }

    #[test]
    fn the_help_command_stays_beside_or_below_the_page_when_it_fits() {
        use Text::{Example, Help, ShortHelp, Title};
        assert_eq!(texts(80, 24), Some((&[Title, Example, Help][..], &[][..])));
        assert_eq!(texts(40, 24), Some((&[Title, Help][..], &[][..])));
        assert_eq!(texts(32, 12), Some((&[Title][..], &[Help][..])));
        assert_eq!(texts(28, 14), Some((&[][..], &[Title, Help][..])));
        assert_eq!(texts(32, 10), Some((&[Title, ShortHelp][..], &[][..])));
        assert_eq!(texts(24, 6), None);
        let rows = plain(&compose(LENGTH, GLAD, 32, 12, 24));
        assert_eq!(rows.last(), Some(&format!("  {HELP}")));
        assert!(rows.len() + SPARE_ROWS <= 12, "{rows:#?}");
    }

    #[test]
    fn the_text_alone_keeps_a_help_command_in_the_rows_above_the_prompt() {
        let text = |columns, rows| plain(&compose(LENGTH, GLAD, columns, rows, 12));
        let title = format!("  weavon {}", weavon::WEAVON_VERSION);
        let help = format!("  {HELP}");
        assert_eq!(text(80, 3), [title.as_str(), help.as_str()]);
        assert_eq!(text(24, 2), [help.as_str()]);
        assert_eq!(text(40, 2), [help.as_str()]);
        assert_eq!(text(16, 2), [format!("  {SHORT_HELP}")]);
        assert_eq!(text(24, 6), ["", title.as_str(), help.as_str()]);
        assert!(text(80, 1).is_empty());
    }

    #[test]
    fn a_terminal_too_small_for_any_text_gets_no_row() {
        assert!(compose(LENGTH, pose(LENGTH), 10, 3, 24).is_empty());
        assert!(compose(LENGTH, GLAD, 10, 3, 12).is_empty());
    }

    #[test]
    fn a_later_run_shows_a_small_glad_page() {
        let rows = compose(LENGTH, GLAD, 80, 24, 12);
        assert_eq!(rows.len(), 8);
        assert!(plain(&rows).iter().any(|row| row.ends_with(HELP)));
    }
}
