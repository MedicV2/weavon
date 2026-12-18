//! Source coordinates for the block and inline parsers.

use std::fmt::Write;
use std::ops::Range;
use weavon_ast::slicing::SliceExt as _;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub line: usize,
    pub col: usize,
}

impl Point {
    /// Returns the later point of `self` and `other`.
    pub fn max_point(self, other: Point) -> Point {
        if (other.line, other.col) > (self.line, self.col) {
            other
        } else {
            self
        }
    }

    pub fn next_line(self) -> Self {
        Self {
            line: self.line + 1,
            col: 1,
        }
    }
}

/// A block starts a new range each time a line starts after column one.
#[derive(Clone, Debug, Default)]
pub struct BlockPos {
    starts: Vec<Point>,
    end: Point,
    /// A setext underline or table divider has its own range before the block range.
    pub marker: Option<Point>,
    /// Line origins inside the block's raw text, for inline source positions.
    pub anchors: Vec<Anchor>,
}

impl BlockPos {
    pub fn add_line(&mut self, point: Point) {
        if self.end.line > point.line {
            return;
        }
        if self.starts.is_empty() || point.col > 1 {
            self.starts.push(point);
        }
        self.end = point.next_line();
    }

    /// Returns the first point and the end point of the block.
    pub fn bounds(&self) -> Option<(Point, Point)> {
        let first = *self.starts.first()?;
        let first = match self.marker {
            Some(marker) if marker.line < first.line => marker,
            _ => first,
        };
        Some((first, self.end.max_point(first)))
    }

    pub fn finish_at(&mut self, line: usize) {
        self.starts.retain(|point| point.line < line);
        self.end = Point { line, col: 1 };
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        if let Some(marker) = self.marker {
            push_range(&mut out, marker, marker.next_line());
        }
        for (i, &start) in self.starts.iter().enumerate() {
            let end = self.starts.get(i + 1).map_or(self.end, |next| Point {
                line: next.line,
                col: 1,
            });
            push_range(&mut out, start, end);
        }
        out
    }
}

/// The origin of each line in the text passed to the inline parser.
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    pub offset: usize,
    pub point: Point,
}

/// Source information for a table cell after the table parser removes pipe escapes.
#[derive(Debug)]
pub struct CellPos {
    pub anchor: Anchor,
    pub escapes: Vec<usize>,
}

#[derive(Clone, Copy)]
pub struct InlineSource<'a> {
    pub anchors: &'a [Anchor],
    pub origin: usize,
    pub escapes: &'a [usize],
}

/// Maps inline byte ranges to the original line and character columns.
pub struct InlinePos<'a> {
    lines: Vec<Anchor>,
    /// Empty for ASCII text without tabs. Otherwise indexed by byte offset.
    columns: Vec<usize>,
    text_start: usize,
    origin: usize,
    escapes: &'a [usize],
}

impl<'a> InlinePos<'a> {
    pub fn new(text: &str, source: InlineSource<'a>, trim: usize) -> Self {
        let InlineSource {
            anchors,
            origin,
            escapes,
        } = source;
        let lines: Vec<_> = anchors
            .iter()
            .copied()
            .filter(|a| a.offset >= origin && a.offset <= origin + text.len())
            .collect();
        let columns = if text.is_ascii() && !text.contains('\t') {
            Vec::new()
        } else {
            let mut columns = vec![0; text.len() + 1];
            let mut col = lines.first().map_or(1, |a| a.point.col);
            let mut anchors = lines.iter().peekable();
            for (offset, ch) in text.char_indices() {
                if anchors.peek().is_some_and(|a| a.offset == origin + offset)
                    && let Some(anchor) = anchors.next()
                {
                    col = anchor.point.col;
                }
                *columns.at_mut(offset) = col;
                col = match ch {
                    '\n' => 1,
                    '\t' => col + 4 - (col - 1) % 4,
                    _ => col + 1,
                };
            }
            *columns.at_mut(text.len()) = col;
            columns
        };
        Self {
            lines,
            columns,
            text_start: origin + trim,
            origin,
            escapes,
        }
    }

    pub fn render(&self, range: Range<usize>) -> String {
        if range.is_empty() {
            return String::new();
        }
        let start = self.text_start + range.start;
        let end = self.text_start + range.end;
        let Some(first) = self
            .lines
            .partition_point(|a| a.offset <= start)
            .checked_sub(1)
        else {
            return String::new();
        };
        let mut out = String::new();
        let mut line = self.lines.copy_at(first);
        let mut from = self.point(line, start);
        for &next in &self.lines[first + 1..] {
            if next.offset >= end {
                break;
            }
            if next.point.col != 1 {
                push_range(&mut out, from, self.point(line, next.offset - 1));
                from = next.point;
            }
            line = next;
        }
        push_range(&mut out, from, self.point(line, end));
        out
    }

    fn point(&self, line: Anchor, offset: usize) -> Point {
        let escapes = self
            .escapes
            .partition_point(|&at| at <= offset - self.origin);
        Point {
            line: line.point.line,
            col: self
                .columns
                .get(offset - self.origin)
                .copied()
                .unwrap_or(line.point.col + offset - line.offset)
                + escapes,
        }
    }
}

fn push_range(out: &mut String, start: Point, end: Point) {
    if start == end {
        return;
    }
    if !out.is_empty() {
        out.push(';');
    }
    let _ = write!(out, "{}:{}-{}:{}", start.line, start.col, end.line, end.col);
}
