//! The live drawing at the bottom of standard error: the status line and,
//! on a long job, the reader above it. One drawing runs at a time. Each
//! other write of the program to the terminal goes through
//! [`write_stderr`] or the stream writer of the native host, which clear
//! the drawing, write the bytes above it and draw it again.

use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use weavon::{ProgressEvent, ProgressSink, StandardStream};

use super::Surface;
use super::canvas::{Canvas, screen};
use super::line::{BOLD, FAINT, Line, NORMAL, SPIN, WAIT, elapsed};
use super::reader::{Activity, Event, Reader};

const FRAME: Duration = Duration::from_millis(70);
/// A job that ends sooner shows nothing.
const QUIET: f32 = 0.5;
/// A job that runs longer gets the reader above its line.
const SCENE: f32 = 2.5;
/// The widest mark of a job: a larger one takes too many rows.
const SCENE_MARK: usize = 20;

/// What the drawing follows.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A job with steps, for example the files of a build.
    Steps,
    /// One conversion. Each stage of the conversion names the line.
    Convert { input: String, output: String },
    /// `weavon watch`: the drawing shows at once and stays.
    Watch,
}

/// The facts of the status line.
#[derive(Debug, Default)]
pub(crate) struct Status {
    /// The work, for example `Building 24 files`.
    pub label: String,
    /// The steps that are done and all the steps. The line shows a bar.
    pub count: Option<(usize, usize)>,
    /// The item in work, for example a file name.
    pub detail: String,
    /// The job waits for a change, so the line shows no time.
    pub waiting: bool,
}

struct Board {
    kind: Kind,
    status: Status,
    started: Instant,
    since: Instant,
    reader: Option<Reader>,
    pending: Option<Event>,
    partial: bool,
    shown: bool,
    frame: usize,
}

static BOARD: Mutex<Option<Board>> = Mutex::new(None);

fn board() -> MutexGuard<'static, Option<Board>> {
    BOARD.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Board {
    fn seconds(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }

    fn react(&mut self, event: Event) {
        let now = self.seconds();
        match self.reader.as_mut() {
            Some(reader) => reader.react(event, now),
            None => self.pending = Some(event),
        }
    }

    fn paint(&mut self, canvas: &mut Canvas) {
        let seconds = self.seconds();
        if self.partial || (self.kind != Kind::Watch && seconds < QUIET) {
            return;
        }
        let Some((columns, rows)) = super::size() else {
            return;
        };
        let lines = self.compose(seconds, columns, rows);
        self.shown |= canvas.show(&lines, columns).is_ok();
    }

    fn compose(&mut self, seconds: f32, columns: usize, rows: usize) -> Vec<String> {
        let mut lines = Vec::new();
        let share = self
            .status
            .count
            .map(|(done, total)| done as f32 / total.max(1) as f32);
        let activity = if self.status.waiting {
            Activity::Waiting
        } else {
            Activity::Working(share)
        };
        let due = self.kind == Kind::Watch || seconds >= SCENE;
        let fit = super::mark_fit(
            SCENE_MARK,
            columns.saturating_sub(6),
            rows.saturating_sub(8),
        );
        if let (true, Some((width, height))) = (due, fit) {
            let reader = self.reader.get_or_insert_with(|| Reader::new(seconds));
            if let Some(event) = self.pending.take() {
                reader.react(event, seconds);
            }
            let pose = reader.pose(seconds, activity);
            let symbol = reader.symbol(seconds, height);
            let palette = super::palette::palette();
            let inks = super::mark::paint(width, pose);
            for (row, art) in pose.rows(width).into_iter().enumerate() {
                let ink = inks.get(row).map_or(&[][..], Vec::as_slice);
                let mut line = String::from("  ");
                line.push_str(&palette.art(&art, ink));
                if let Some((at, mark)) = symbol
                    && at == row
                {
                    line.push(' ');
                    line.push(mark);
                }
                lines.push(line);
            }
            lines.push(String::new());
        }
        self.frame += 1;
        let glyph = if self.status.waiting {
            WAIT
        } else {
            SPIN[(self.frame / 2) % SPIN.len()]
        };
        let line = Line {
            glyph,
            label: &self.status.label,
            count: self.status.count,
            seconds: (!self.status.waiting).then(|| self.since.elapsed().as_secs_f32()),
            detail: &self.status.detail,
        };
        lines.push(line.render(columns));
        lines
    }
}

/// A drawing on standard error. Dropping it clears the drawing.
pub(crate) struct Progress {
    stop: Arc<AtomicBool>,
    ticker: Option<JoinHandle<()>>,
}

impl Progress {
    /// Starts a drawing when standard error is a live terminal of a known
    /// size and no other drawing runs. A job that ends within half a second
    /// shows nothing.
    pub(crate) fn start(kind: Kind, status: Status) -> Option<Progress> {
        if super::stderr_surface() != Surface::Live || super::size().is_none() {
            return None;
        }
        {
            let mut slot = board();
            if slot.is_some() {
                return None;
            }
            let _ = weavon::set_stream_writer(|stream, bytes| {
                let _ = match stream {
                    StandardStream::Output => write_stdout(bytes),
                    _ => write_stderr(bytes),
                };
            });
            let now = Instant::now();
            *slot = Some(Board {
                kind,
                status,
                started: now,
                since: now,
                reader: None,
                pending: None,
                partial: false,
                shown: false,
                frame: 0,
            });
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let ticker = thread::Builder::new()
            .name("weavon-progress".into())
            .stack_size(256 << 10)
            .spawn(move || {
                while !flag.load(Ordering::Acquire) {
                    thread::park_timeout(FRAME);
                    if flag.load(Ordering::Acquire) {
                        return;
                    }
                    if let Some(board) = board().as_mut() {
                        board.paint(&mut screen());
                    }
                }
            });
        match ticker {
            Ok(ticker) => Some(Progress {
                stop,
                ticker: Some(ticker),
            }),
            Err(_) => {
                *board() = None;
                None
            }
        }
    }

    /// Changes the facts of the status line.
    pub(crate) fn update(&self, change: impl FnOnce(&mut Status)) {
        if let Some(board) = board().as_mut() {
            change(&mut board.status);
        }
    }

    /// Starts a new piece of work: the time of the line counts from now.
    pub(crate) fn begin(&self, change: impl FnOnce(&mut Status)) {
        if let Some(board) = board().as_mut() {
            board.since = Instant::now();
            change(&mut board.status);
        }
    }

    /// Counts one finished step of a job with steps. A failed step makes
    /// the reader droop.
    pub(crate) fn step(&self, succeeded: bool) {
        if let Some(board) = board().as_mut() {
            if let Some((done, _)) = &mut board.status.count {
                *done += 1;
            }
            if !succeeded {
                board.react(Event::Failure);
            }
        }
    }

    /// Shows a real event of the job to the reader.
    pub(crate) fn react(&self, event: Event) {
        if let Some(board) = board().as_mut() {
            board.react(event);
        }
    }

    /// Ends the drawing of a conversion. After a drawing that the person
    /// saw, a conversion that succeeded leaves one line that names the
    /// output and the time.
    pub(crate) fn finish(self, succeeded: bool) {
        let summary = board().as_ref().and_then(|board| match &board.kind {
            Kind::Convert { output, .. } if succeeded && board.shown => Some(format!(
                "{BOLD}✓{NORMAL} Wrote {output} {FAINT}in {}{NORMAL}\n",
                elapsed(board.seconds())
            )),
            _ => None,
        });
        drop(self);
        if let Some(summary) = summary {
            let _ = write_stderr(summary.as_bytes());
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(ticker) = self.ticker.take() {
            ticker.thread().unpark();
            let _ = ticker.join();
        }
        // The board stays locked until the frame is gone, so that no other
        // write lands inside the frame.
        let mut slot = board();
        *slot = None;
        let _ = screen().clear();
    }
}

/// Writes `bytes` to standard error above the drawing. Text that does not
/// end a line stops the drawing until a later write ends the line.
///
/// # Errors
///
/// The write to standard error fails.
pub(crate) fn write_stderr(bytes: &[u8]) -> io::Result<()> {
    write_above(bytes, true, |bytes| io::stderr().lock().write_all(bytes))
}

/// Writes `bytes` to standard output, above the drawing when standard
/// output is a terminal, for example the output of `print` in a Lua filter.
fn write_stdout(bytes: &[u8]) -> io::Result<()> {
    write_above(bytes, io::stdout().is_terminal(), |bytes| {
        let mut stdout = io::stdout().lock();
        stdout.write_all(bytes).and_then(|()| stdout.flush())
    })
}

/// Writes `bytes` with `write`. When the bytes go to the terminal of the
/// drawing, the drawing moves below them.
fn write_above(
    bytes: &[u8],
    on_terminal: bool,
    write: impl FnOnce(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut slot = board();
    let Some(board) = slot.as_mut().filter(|_| on_terminal && !bytes.is_empty()) else {
        return write(bytes);
    };
    let mut canvas = screen();
    let written = canvas.clear().and_then(|()| write(bytes));
    board.partial = !bytes.ends_with(b"\n");
    board.paint(&mut canvas);
    written
}

/// Returns `true` when a drawing follows the stages of one conversion.
pub(crate) fn draws_stages() -> bool {
    matches!(board().as_ref(), Some(board) if matches!(board.kind, Kind::Convert { .. }))
}

/// Returns the receiver of the stages of a conversion when a drawing follows
/// them: the drawing of this process, or the drawing of the parent of a
/// memory limit.
pub(crate) fn stage_sink() -> Option<Arc<dyn ProgressSink>> {
    if crate::memory::child::sends_stages() {
        return Some(Arc::new(|event: &ProgressEvent| {
            crate::memory::child::send_stage(event.stage.as_str(), event.message.as_deref());
        }));
    }
    draws_stages().then(|| {
        Arc::new(|event: &ProgressEvent| {
            relay_stage(event.stage.as_str(), event.message.as_deref());
        }) as Arc<dyn ProgressSink>
    })
}

/// Names the line of a conversion after the stage that starts, for example
/// `Typesetting book.pdf`. The parent of a memory limit gets the stages of
/// its child through this function.
pub(crate) fn relay_stage(stage: &str, message: Option<&str>) {
    let mut slot = board();
    let Some(board) = slot.as_mut() else {
        return;
    };
    let Kind::Convert { input, output } = &board.kind else {
        return;
    };
    let label = weavon::ast::match_name! { stage,
        "read" => format!("Reading {input}"),
        "include" => format!("Including the files of {input}"),
        "filter" => format!(
            "Running {}",
            message.map_or("a filter".into(), super::file_name)
        ),
        "crossref" => "Numbering the cross-references".to_owned(),
        "citeproc" => "Formatting the citations".to_owned(),
        "layout" => format!("Typesetting {output}"),
        "write" => format!("Writing {output}"),
        _ => return,
    };
    board.status.label = weavon::terminal_text(&label).into_owned();
}
