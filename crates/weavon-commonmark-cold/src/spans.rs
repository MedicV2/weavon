//! Source spans for [`weavon_core::Context::track_source_spans`].
//!
//! The block parser records points: a line from 1 and a column from 1 that
//! counts the characters of the line after tab expansion. This module maps
//! the points back to byte offsets of the reader input.

use std::cell::RefCell;
use std::ops::Range;
use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::SortCold;
use weavon_core::{LineIndex, NodeKind, SourceSpan, SpanRecorder};

use crate::sourcepos::{Anchor, BlockPos, Point};

/// The inline spans of one inline parse: offsets into the trimmed text.
pub type InlineSink = RefCell<Vec<(NodeKind, Range<usize>)>>;

/// Maps the points of the parser to offsets of the reader input.
pub struct SpanMap {
    text: String,
    lines: LineIndex,
    tab_stop: usize,
}

impl SpanMap {
    pub fn new(text: String, tab_stop: i64) -> Self {
        let tab_stop = if tab_stop <= 0 {
            0
        } else {
            usize::try_from(tab_stop.clamp(1, 256)).unwrap_or(256)
        };
        SpanMap {
            lines: LineIndex::new(&text),
            text,
            tab_stop,
        }
    }

    /// Returns the byte offset of a point. A column after the end of the
    /// line gives the end of the line.
    pub fn offset(&self, point: Point) -> Option<usize> {
        let range = self
            .lines
            .line_range(&self.text, point.line.checked_sub(1)?)?;
        let row = self.text.get(range.clone())?;
        let mut col = 1;
        for (index, c) in row.char_indices() {
            if col >= point.col {
                return Some(range.start + index);
            }
            col = match c {
                '\t' if self.tab_stop > 0 => col + self.tab_stop - (col - 1) % self.tab_stop,
                _ => col + 1,
            };
        }
        Some(range.end)
    }

    /// Returns the span of a block. The end point is the start of the line
    /// after the block, so the span ends at the end of the line before it.
    pub fn block_span(&self, pos: &BlockPos) -> Option<SourceSpan> {
        let (first, end) = pos.bounds()?;
        let start = self.offset(first)?;
        let end = if end.col == 1 && end.line > first.line {
            let previous = Point {
                line: end.line - 1,
                col: usize::MAX,
            };
            self.offset(previous)?
        } else {
            self.offset(end)?
        };
        // A container can count the blank lines after it.
        let text = self.text.get(start..end.max(start))?;
        let end = start + text.trim_end().len();
        SourceSpan::from_range(start..end)
    }

    /// Returns the spans of the inlines of one block, in the order of
    /// `ranges`. Each range holds offsets into the inline text after the
    /// first `origin` bytes of the block content. An inline without a span
    /// is left out.
    ///
    /// The function maps the endpoints in increasing order with a cursor
    /// that only moves forward on each line, so a line with many inlines
    /// takes linear time.
    pub fn inline_spans(
        &self,
        content: &str,
        anchors: &[Anchor],
        origin: usize,
        ranges: Vec<(NodeKind, Range<usize>)>,
    ) -> Vec<(NodeKind, SourceSpan)> {
        let mut points: Vec<usize> = ranges
            .iter()
            .flat_map(|(_, range)| [origin + range.start, origin + range.end])
            .collect();
        points.sort_cold();
        points.dedup();
        let mut cursor: Option<Cursor> = None;
        let offsets: Vec<Option<usize>> = points
            .iter()
            .map(|&at| {
                let index = anchors.partition_point(|a| a.offset <= at).checked_sub(1)?;
                if cursor.as_ref().is_none_or(|c| c.anchor != index) {
                    cursor = Some(self.cursor(anchors, index)?);
                }
                let cursor = cursor.as_mut()?;
                cursor.advance(self, content, at)
            })
            .collect();
        let offset_of = |at: usize| offsets.copy_at(points.binary_search(&at).ok()?);
        ranges
            .into_iter()
            .filter_map(|(kind, range)| {
                let start = offset_of(origin + range.start)?;
                let end = offset_of(origin + range.end)?;
                Some((kind, SourceSpan::from_range(start..end.max(start))?))
            })
            .collect()
    }

    /// Returns a cursor at the start of the line of an anchor.
    fn cursor(&self, anchors: &[Anchor], index: usize) -> Option<Cursor> {
        let anchor = anchors.copy_at(index);
        let row = self
            .lines
            .line_range(&self.text, anchor.point.line.checked_sub(1)?)?;
        Some(Cursor {
            anchor: index,
            content: anchor.offset,
            chars: 0,
            anchor_col: anchor.point.col,
            byte: row.start,
            col: 1,
            row,
        })
    }
}

/// A place on one source line, for [`SpanMap::inline_spans`]: the content
/// offset of the last endpoint with its column, and the input offset with
/// its column.
struct Cursor {
    /// The index of the anchor of the line.
    anchor: usize,
    /// The content offset of the last endpoint.
    content: usize,
    /// The number of characters from the anchor to `content`.
    chars: usize,
    /// The column of the anchor.
    anchor_col: usize,
    /// The input offset on the line.
    byte: usize,
    /// The column of `byte`, after tab expansion.
    col: usize,
    /// The input range of the line.
    row: Range<usize>,
}

impl Cursor {
    /// Moves to the content offset `at`, which is not before the last
    /// endpoint, and returns its input offset. A column after the end of
    /// the line gives the end of the line, as [`SpanMap::offset`] does.
    fn advance(&mut self, map: &SpanMap, content: &str, at: usize) -> Option<usize> {
        self.chars += content.get(self.content..at)?.chars().count();
        self.content = at;
        let goal = self.anchor_col + self.chars;
        let row = map.text.get(self.byte..self.row.end)?;
        for c in row.chars() {
            if self.col >= goal {
                return Some(self.byte);
            }
            self.col = match c {
                '\t' if map.tab_stop > 0 => self.col + map.tab_stop - (self.col - 1) % map.tab_stop,
                _ => self.col + 1,
            };
            self.byte += c.len_utf8();
        }
        Some(self.row.end)
    }
}

/// The span state of one conversion.
pub struct Spans {
    pub map: SpanMap,
    pub recorder: RefCell<SpanRecorder>,
}

impl Spans {
    pub fn record(&self, kind: NodeKind, span: SourceSpan) {
        self.recorder.write_ref().record(kind, span);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn span_map_clamps_huge_tab_stop_and_keeps_zero() {
        let clamped = SpanMap::new("\ta".into(), i64::MAX);
        assert_eq!(clamped.tab_stop, 256);
        assert_eq!(clamped.offset(Point { line: 1, col: 257 }), Some(1));

        let preserved = SpanMap::new("\ta".into(), 0);
        assert_eq!(preserved.tab_stop, 0);
        assert_eq!(preserved.offset(Point { line: 1, col: 2 }), Some(1));
    }
}
