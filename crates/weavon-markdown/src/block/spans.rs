//! Source spans for `Context::track_source_spans`.
//!
//! The block parser records the span of each block that one step of
//! `blocks_in_scope` makes. The inline parser records the spans of inline
//! elements in the text of a paragraph, and an [`OffsetMap`] maps them to
//! offsets of the input. The inline parse of most paragraphs comes after
//! all blocks (placeholders), so the inline records go in at the end with
//! [`SpanRecorder::record_nested`].

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use weavon_ast::slicing::SliceExt as _;

use weavon_core::{LineIndex, NodeKind, SourceSpan, SpanRecorder};

use super::{InlineSink, Ln};

/// Maps offsets of a paragraph text to offsets of the input.
#[derive(Debug, Clone, Default)]
pub(crate) struct OffsetMap {
    /// For each line: the offset in the text, the offset in the input and
    /// the length.
    segments: Vec<(usize, usize, usize)>,
}

impl OffsetMap {
    /// Returns the input offset of a text offset. An offset at the end of a
    /// line maps to the end of that line.
    pub(crate) fn map(&self, at: usize) -> Option<usize> {
        let index = self
            .segments
            .partition_point(|(text, _, _)| *text <= at)
            .checked_sub(1)?;
        let (text, input, len) = self.segments.copy_at(index);
        (at - text <= len).then_some(input + (at - text))
    }
}

/// The span state of one parse.
#[derive(Debug)]
pub(crate) struct SpanState {
    pub(crate) recorder: SpanRecorder,
    /// The input text that the lines share.
    src: Rc<str>,
    lines: LineIndex,
    /// The offset maps of paragraph texts that wait for their inline parse.
    texts: HashMap<Box<str>, VecDeque<OffsetMap>>,
    inlines: Vec<(NodeKind, SourceSpan)>,
    /// The body is parsed: later block parses (metadata) record nothing.
    pub(crate) blocks_done: bool,
}

impl SpanState {
    pub(crate) fn new(src: Rc<str>) -> Self {
        SpanState {
            recorder: SpanRecorder::new(),
            lines: LineIndex::new(&src),
            src,
            texts: HashMap::new(),
            inlines: Vec::new(),
            blocks_done: false,
        }
    }

    /// Returns the input offset of the first character of a line after
    /// its leading spaces.
    pub(crate) fn line_start(&self, line: &Ln) -> Option<usize> {
        if let Some((start, _)) = line.source_bounds(&self.src) {
            return Some(start);
        }
        let range = self.line_range(line)?;
        let text = self.src.get(range.clone())?;
        Some(range.start + (text.len() - text.trim_start().len()))
    }

    /// Returns the input offset of the end of a line.
    pub(crate) fn line_end(&self, line: &Ln) -> Option<usize> {
        if let Some((_, end)) = line.source_bounds(&self.src) {
            return Some(end);
        }
        let range = self.line_range(line)?;
        let text = self.src.get(range.clone())?;
        Some(range.start + text.trim_end().len())
    }

    /// The input line of a line that does not share the input text, by
    /// its line number.
    fn line_range(&self, line: &Ln) -> Option<std::ops::Range<usize>> {
        let index = usize::try_from(line.n.checked_sub(1)?).ok()?;
        self.lines.line_range(&self.src, index)
    }

    /// Returns the map of a paragraph text: the lines joined with `\n`,
    /// without the first `trim` bytes.
    pub(crate) fn offset_map(&self, lines: &[Ln], trim: usize) -> OffsetMap {
        let mut segments = Vec::with_capacity(lines.len());
        let mut at = 0usize;
        for line in lines {
            let text = line.t();
            if let Some((start, _)) = line.source_bounds(&self.src) {
                // `source_bounds` starts after the spaces; the text starts
                // at the line offset.
                let spaces = text.len() - text.trim_start_matches(' ').len();
                let input = start - spaces.min(start);
                segments.push((at, input, text.len()));
            }
            at += text.len() + 1;
        }
        // The trimmed text starts `trim` bytes into the joined text.
        let segments = segments
            .into_iter()
            .filter_map(|(text, input, len)| {
                if text + len < trim {
                    return None;
                }
                let skip = trim.saturating_sub(text);
                Some((text + skip - trim, input + skip, len - skip))
            })
            .collect();
        OffsetMap { segments }
    }

    /// Keeps the map of a text that is a slice of the input text, for
    /// example the text of a heading.
    pub(crate) fn expect_slice(&mut self, text: &str) {
        let base = self.src.as_ptr() as usize;
        let at = text.as_ptr() as usize;
        if at >= base && at + text.len() <= base + self.src.len() {
            let map = OffsetMap {
                segments: vec![(0, at - base, text.len())],
            };
            self.expect_text(text, map);
        }
    }

    /// Keeps the map of a paragraph text until its inline parse.
    pub(crate) fn expect_text(&mut self, text: &str, map: OffsetMap) {
        self.texts
            .entry(Box::from(text))
            .or_default()
            .push_back(map);
    }

    /// Returns the map of a paragraph text, the oldest first.
    pub(crate) fn take_text(&mut self, text: &str) -> Option<OffsetMap> {
        let queue = self.texts.get_mut(text)?;
        let map = queue.pop_front();
        if queue.is_empty() {
            self.texts.remove(text);
        }
        map
    }

    /// Maps the entries of an inline parse to input offsets and keeps them.
    pub(crate) fn add_inlines(&mut self, map: &OffsetMap, sink: InlineSink) {
        for (kind, start, end) in sink.entries {
            if let (Some(start), Some(end)) = (map.map(start), map.map(end))
                && let Some(span) = SourceSpan::from_range(start..end.max(start))
            {
                self.inlines.push((kind, span));
            }
        }
    }

    /// Returns the recorder with the inline records.
    pub(crate) fn finish(mut self) -> SpanRecorder {
        for (kind, span) in std::mem::take(&mut self.inlines) {
            self.recorder.record_nested(kind, span);
        }
        self.recorder
    }
}
