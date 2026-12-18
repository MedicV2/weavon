//! The rows that a drawing left on the terminal, so that the next frame
//! replaces them in place. One canvas holds the drawing of the program on
//! standard error.

use std::io::{self, Write};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::line::visible_columns;

/// The visible width of each row of the last frame.
#[derive(Debug, Default)]
pub(super) struct Canvas {
    widths: Vec<usize>,
}

static SCREEN: Mutex<Canvas> = Mutex::new(Canvas { widths: Vec::new() });

/// Returns the canvas of standard error. A thread that also locks the board
/// of a job locks the board first.
pub(super) fn screen() -> MutexGuard<'static, Canvas> {
    SCREEN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn write(out: &str) -> io::Result<()> {
    io::stderr().lock().write_all(out.as_bytes())
}

fn columns() -> usize {
    super::size().map_or(usize::MAX, |(columns, _)| columns)
}

impl Canvas {
    pub(super) fn is_empty(&self) -> bool {
        self.widths.is_empty()
    }

    /// Writes `rows` to standard error in place of the last frame.
    pub(super) fn show(&mut self, rows: &[String], columns: usize) -> io::Result<()> {
        let mut out = String::new();
        self.draw(rows, columns, &mut out);
        write(&out)
    }

    /// Removes the last frame from standard error.
    pub(super) fn clear(&mut self) -> io::Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        let mut out = String::new();
        self.erase(columns(), &mut out);
        write(&out)
    }

    /// Leaves the last frame on the terminal as ordinary text.
    pub(super) fn keep(&mut self) {
        self.widths.clear();
    }

    /// Moves the cursor from the end of the last frame to its start. A
    /// terminal that became narrower than a row wraps that row again, so
    /// the row then takes more than one line.
    fn home(&self, columns: usize, out: &mut String) {
        let lines: usize = self
            .widths
            .iter()
            .map(|width| (*width).max(1).div_ceil(columns.max(1)))
            .sum();
        if lines == 0 {
            return;
        }
        out.push('\r');
        if lines > 1 {
            out.push_str(&weavon::ast::join_text!("\x1b[", lines - 1, "A"));
        }
    }

    /// Replaces the last frame with `rows`. Each row must be narrower than
    /// the terminal, so that the terminal never wraps it.
    fn draw(&mut self, rows: &[String], columns: usize, out: &mut String) {
        self.home(columns, out);
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            out.push_str(row);
            out.push_str("\x1b[K");
        }
        out.push_str("\x1b[J");
        self.widths = rows.iter().map(|row| visible_columns(row)).collect();
    }

    /// Removes the last frame and leaves the cursor where it started.
    fn erase(&mut self, columns: usize, out: &mut String) {
        if self.is_empty() {
            return;
        }
        self.home(columns, out);
        out.push_str("\x1b[J");
        self.widths.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_returns_to_its_first_row() {
        let mut canvas = Canvas::default();
        let mut out = String::new();
        canvas.draw(&["ab".into(), "cd".into(), "ef".into()], 80, &mut out);
        assert_eq!(out, "ab\x1b[K\ncd\x1b[K\nef\x1b[K\x1b[J");
        out.clear();
        canvas.draw(&["x".into()], 80, &mut out);
        assert_eq!(out, "\r\x1b[2Ax\x1b[K\x1b[J");
        out.clear();
        canvas.erase(80, &mut out);
        assert_eq!(out, "\r\x1b[J");
        assert!(canvas.is_empty());
    }

    #[test]
    fn a_narrower_terminal_counts_the_wrapped_rows() {
        let mut canvas = Canvas::default();
        let mut out = String::new();
        canvas.draw(&["a".repeat(30), "b".repeat(30)], 80, &mut out);
        out.clear();
        canvas.erase(20, &mut out);
        assert_eq!(out, "\r\x1b[3A\x1b[J");
    }
}
