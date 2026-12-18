//! Source positions for native mode (ADR 34 item 3).
//!
//! A [`SourceMap`] holds each input file and maps a byte offset to a line
//! and a column. A [`SpanTable`] maps the path of an AST node to the
//! [`SourceSpan`] of its source text (see [`weavon_ast::source`]). The AST
//! types and the Pandoc JSON form do not change. A reader fills the span
//! table only when the caller turns on
//! [`Context::set_track_source_spans`](crate::Context::set_track_source_spans).

use std::fmt;
use weavon_ast::slicing::SliceExt as _;

pub use weavon_ast::source::{
    LineCol, LineIndex, NodeKind, NodePath, RecorderMark, SourceSpan, SpanRecorder,
};

use crate::format::Sources;

/// The source span of each AST node, by node path. The spans are offsets
/// into the text that the reader parsed.
pub type SpanTable = weavon_ast::source::SourceMap;

/// The identifier of one file in a [`SourceMap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(pub u32);

/// A range of bytes in one file. `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ByteSpan {
    /// The file.
    pub file: FileId,
    /// The byte offset of the first byte.
    pub start: u32,
    /// The byte offset after the last byte.
    pub end: u32,
}

impl ByteSpan {
    /// Makes a span.
    pub fn new(file: FileId, start: u32, end: u32) -> Self {
        ByteSpan { file, start, end }
    }
}

/// A [`ByteSpan`] with its file name, lines and columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRange {
    /// The file name. An empty name means standard input.
    pub file_name: String,
    /// The position of the first character.
    pub start: LineCol,
    /// The position after the last character.
    pub end: LineCol,
    /// The byte span.
    pub byte_span: ByteSpan,
}

/// The place that transcluded a file, for example an `x_include` directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncludeOrigin {
    /// The span of the directive in the including file.
    pub included_from: ByteSpan,
}

#[derive(Clone)]
struct SourceFile {
    name: String,
    content: String,
    lines: LineIndex,
    origin: Option<IncludeOrigin>,
}

impl SourceFile {
    fn new(name: String, content: String, origin: Option<IncludeOrigin>) -> Self {
        SourceFile {
            name,
            lines: LineIndex::new(&content),
            content,
            origin,
        }
    }

    fn line_col(&self, offset: u32) -> Option<LineCol> {
        self.lines.line_col(&self.content, offset)
    }

    fn line_text(&self, line: u32) -> Option<&str> {
        let index = usize::try_from(line.checked_sub(1)?).ok()?;
        let range = self.lines.line_range(&self.content, index)?;
        self.content.get(range)
    }
}

/// One source of a [`Sources::concat`] result.
#[derive(Debug, Clone, Copy)]
struct ConcatSegment {
    /// The offset of the source text in the joined text.
    start: u32,
    file: FileId,
    /// The length of the source text, without the added newlines.
    len: u32,
}

/// The files of a conversion, with a line index for each file.
///
/// Line and column lookups take the time of a [`LineIndex`] lookup.
#[derive(Clone, Default)]
pub struct SourceMap {
    files: Vec<SourceFile>,
    segments: Vec<ConcatSegment>,
}

impl fmt::Debug for SourceMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SourceMap")
            .field(
                "files",
                &self.files.iter().map(|file| &file.name).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl SourceMap {
    /// Makes an empty map. It allocates nothing.
    pub fn new() -> Self {
        SourceMap::default()
    }

    /// Makes a map with one file for each source, and records where each
    /// source starts in the text of [`Sources::concat`].
    pub fn from_sources(sources: &Sources) -> Self {
        let mut map = SourceMap::new();
        let mut offset: u64 = 0;
        for (index, source) in sources.0.iter().enumerate() {
            if index > 0 {
                offset += 1;
            }
            let file = map.add_file(source.name.as_str(), source.text.as_str());
            let len = source.text.len() as u64;
            if let (Ok(start), Ok(len)) = (u32::try_from(offset), u32::try_from(len)) {
                map.segments.push(ConcatSegment { start, file, len });
            }
            offset += len;
            if !source.text.is_empty() && !source.text.ends_with('\n') {
                offset += 1;
            }
        }
        map
    }

    /// Adds a file and returns its identifier.
    pub fn add_file(&mut self, name: impl Into<String>, content: impl Into<String>) -> FileId {
        self.push(SourceFile::new(name.into(), content.into(), None))
    }

    /// Adds a file that another file transcluded, and returns its identifier.
    pub fn add_included_file(
        &mut self,
        name: impl Into<String>,
        content: impl Into<String>,
        origin: IncludeOrigin,
    ) -> FileId {
        self.push(SourceFile::new(name.into(), content.into(), Some(origin)))
    }

    fn push(&mut self, file: SourceFile) -> FileId {
        let id = FileId(u32::try_from(self.files.len()).unwrap_or(u32::MAX));
        self.files.push(file);
        id
    }

    fn file(&self, file: FileId) -> Option<&SourceFile> {
        self.files.get(usize::try_from(file.0).ok()?)
    }

    /// Returns the number of files.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Returns `true` when the map has no file.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Returns the name of a file.
    pub fn file_name(&self, file: FileId) -> Option<&str> {
        self.file(file).map(|file| file.name.as_str())
    }

    /// Returns the text of a file.
    pub fn file_content(&self, file: FileId) -> Option<&str> {
        self.file(file).map(|file| file.content.as_str())
    }

    /// Returns the line and the column of a byte offset. The offset after
    /// the last byte is valid. An offset inside a character counts as the
    /// start of that character.
    pub fn lookup_line_col(&self, file: FileId, byte_offset: u32) -> Option<LineCol> {
        self.file(file)?.line_col(byte_offset)
    }

    /// Returns the lines and the columns of a span. `None` means an unknown
    /// file, an offset after the end, or an end before the start.
    pub fn lookup_range(&self, span: ByteSpan) -> Option<SourceRange> {
        if span.end < span.start {
            return None;
        }
        let file = self.file(span.file)?;
        Some(SourceRange {
            file_name: file.name.clone(),
            start: file.line_col(span.start)?,
            end: file.line_col(span.end)?,
            byte_span: span,
        })
    }

    /// Returns the text of a line without its line break. Lines start at 1.
    pub fn line_text(&self, file: FileId, line: u32) -> Option<&str> {
        self.file(file)?.line_text(line)
    }

    /// Returns the include directives that lead to a file, nearest first.
    /// The result is empty for a file that no other file includes.
    pub fn include_chain(&self, file: FileId) -> Vec<SourceRange> {
        let mut chain = Vec::new();
        let mut current = file;
        // A chain longer than the number of files has a cycle.
        while chain.len() < self.files.len() {
            let Some(origin) = self.file(current).and_then(|file| file.origin.as_ref()) else {
                break;
            };
            let Some(range) = self.lookup_range(origin.included_from) else {
                break;
            };
            current = origin.included_from.file;
            chain.push(range);
        }
        chain
    }

    /// Maps a byte offset in the text of [`Sources::concat`] to a file and
    /// an offset in that file. A newline that the join added maps to the
    /// end of the source before it. The map must come from
    /// [`SourceMap::from_sources`].
    pub fn map_concat_offset(&self, offset: u32) -> Option<(FileId, u32)> {
        let index = self
            .segments
            .partition_point(|segment| segment.start <= offset)
            .checked_sub(1)?;
        let segment = self.segments.copy_at(index);
        let local = (offset - segment.start).min(segment.len);
        Some((segment.file, local))
    }

    /// Maps a byte range in the text of [`Sources::concat`] to a span. A
    /// range that crosses into the next source ends at the end of its first
    /// source.
    pub fn map_concat_range(&self, start: u32, end: u32) -> Option<ByteSpan> {
        let (file, local_start) = self.map_concat_offset(start)?;
        let (end_file, local_end) = self.map_concat_offset(end.max(start))?;
        let local_end = if end_file == file {
            local_end
        } else {
            let len = self.file(file)?.content.len();
            u32::try_from(len).unwrap_or(u32::MAX)
        };
        Some(ByteSpan::new(file, local_start, local_end))
    }

    /// Maps a [`SourceSpan`] of the text that the reader parsed to a span of
    /// a file. A map from [`SourceMap::from_sources`] maps the span through
    /// the joined sources. Another map that is not empty takes the span as
    /// a span of the first file. An empty map gives `None`.
    pub fn map_reader_span(&self, span: SourceSpan) -> Option<ByteSpan> {
        self.map_concat_range(span.start, span.end)
            .or_else(|| (!self.is_empty()).then(|| ByteSpan::new(FileId(0), span.start, span.end)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::Source;

    fn lc(line: u32, col: u32) -> LineCol {
        LineCol { line, col }
    }

    #[test]
    fn finds_lines_and_columns() {
        let mut map = SourceMap::new();
        let file = map.add_file("a.md", "ab\nçd\r\n\nlast");
        assert_eq!(map.lookup_line_col(file, 0), Some(lc(1, 1)));
        assert_eq!(map.lookup_line_col(file, 2), Some(lc(1, 3)));
        assert_eq!(map.lookup_line_col(file, 3), Some(lc(2, 1)));
        // `ç` has two bytes, so byte 5 is the second character.
        assert_eq!(map.lookup_line_col(file, 5), Some(lc(2, 2)));
        // An offset inside `ç` counts as its start.
        assert_eq!(map.lookup_line_col(file, 4), Some(lc(2, 1)));
        assert_eq!(map.lookup_line_col(file, 7), Some(lc(2, 4)));
        assert_eq!(map.lookup_line_col(file, 8), Some(lc(3, 1)));
        assert_eq!(map.lookup_line_col(file, 9), Some(lc(4, 1)));
        assert_eq!(map.lookup_line_col(file, 13), Some(lc(4, 5)));
        assert_eq!(map.lookup_line_col(file, 14), None);
        assert_eq!(map.lookup_line_col(FileId(7), 0), None);
    }

    #[test]
    fn returns_line_text_without_the_line_break() {
        let mut map = SourceMap::new();
        let file = map.add_file("a.md", "one\ntwo\r\n\nfour\n");
        assert_eq!(map.line_text(file, 1), Some("one"));
        assert_eq!(map.line_text(file, 2), Some("two"));
        assert_eq!(map.line_text(file, 3), Some(""));
        assert_eq!(map.line_text(file, 4), Some("four"));
        assert_eq!(map.line_text(file, 5), Some(""));
        assert_eq!(map.line_text(file, 6), None);
        assert_eq!(map.line_text(file, 0), None);
    }

    #[test]
    fn looks_up_a_range() {
        let mut map = SourceMap::new();
        let file = map.add_file("a.md", "ab\ncd");
        let span = ByteSpan::new(file, 1, 4);
        assert_eq!(
            map.lookup_range(span),
            Some(SourceRange {
                file_name: "a.md".into(),
                start: lc(1, 2),
                end: lc(2, 2),
                byte_span: span,
            })
        );
        assert_eq!(map.lookup_range(ByteSpan::new(file, 3, 2)), None);
        assert_eq!(map.lookup_range(ByteSpan::new(file, 0, 99)), None);
    }

    #[test]
    fn follows_the_include_chain_nearest_first() {
        let mut map = SourceMap::new();
        let main = map.add_file("main.md", "intro\n!include a.md\n");
        let a = map.add_included_file(
            "a.md",
            "x\n!include b.md\n",
            IncludeOrigin {
                included_from: ByteSpan::new(main, 6, 19),
            },
        );
        let b = map.add_included_file(
            "b.md",
            "leaf\n",
            IncludeOrigin {
                included_from: ByteSpan::new(a, 2, 14),
            },
        );
        let chain = map.include_chain(b);
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[0].file_name, "a.md");
        assert_eq!(chain[0].start, lc(2, 1));
        assert_eq!(chain[1].file_name, "main.md");
        assert_eq!(chain[1].start, lc(2, 1));
        assert!(map.include_chain(main).is_empty());
    }

    #[test]
    fn an_include_cycle_ends_the_chain() {
        let mut map = SourceMap::new();
        let a = map.add_included_file(
            "a.md",
            "x",
            IncludeOrigin {
                included_from: ByteSpan::new(FileId(1), 0, 1),
            },
        );
        map.add_included_file(
            "b.md",
            "y",
            IncludeOrigin {
                included_from: ByteSpan::new(a, 0, 1),
            },
        );
        assert_eq!(map.include_chain(a).len(), 2);
    }

    #[test]
    fn maps_offsets_of_joined_sources() {
        let source = |name: &str, text: &str| Source {
            name: name.into(),
            text: text.into(),
        };
        let sources = Sources(vec![
            source("a.md", "aa"),
            source("b.md", "bb\n"),
            source("c.md", ""),
            source("d.md", "d"),
        ]);
        // The joined text is "aa\n" + "\n" + "bb\n" + "\n" + "" + "\n" + "d\n".
        assert_eq!(sources.concat(), "aa\n\nbb\n\n\nd\n");
        let map = SourceMap::from_sources(&sources);
        assert_eq!(map.len(), 4);
        assert_eq!(map.map_concat_offset(1), Some((FileId(0), 1)));
        // The added newlines map to the end of the first source.
        assert_eq!(map.map_concat_offset(2), Some((FileId(0), 2)));
        assert_eq!(map.map_concat_offset(3), Some((FileId(0), 2)));
        assert_eq!(map.map_concat_offset(4), Some((FileId(1), 0)));
        assert_eq!(map.map_concat_offset(6), Some((FileId(1), 2)));
        assert_eq!(map.map_concat_offset(9), Some((FileId(3), 0)));
        assert_eq!(
            map.map_concat_range(5, 10),
            Some(ByteSpan::new(FileId(1), 1, 3))
        );
        assert_eq!(
            map.map_concat_range(9, 10),
            Some(ByteSpan::new(FileId(3), 0, 1))
        );
        assert_eq!(map.file_name(FileId(2)), Some("c.md"));
        assert_eq!(map.file_content(FileId(3)), Some("d"));
        assert_eq!(SourceMap::new().map_concat_offset(0), None);
    }

    #[test]
    fn maps_a_reader_span_to_a_file_span() {
        let sources = Sources(vec![
            Source {
                name: "a.md".into(),
                text: "aa\n".into(),
            },
            Source {
                name: "b.md".into(),
                text: "bbb\n".into(),
            },
        ]);
        let joined = SourceMap::from_sources(&sources);
        assert_eq!(
            joined.map_reader_span(SourceSpan::new(5, 7)),
            Some(ByteSpan::new(FileId(1), 1, 3))
        );
        let mut single = SourceMap::new();
        single.add_file("doc.md", "$x$ and $y$");
        assert_eq!(
            single.map_reader_span(SourceSpan::new(8, 11)),
            Some(ByteSpan::new(FileId(0), 8, 11))
        );
        assert_eq!(
            SourceMap::new().map_reader_span(SourceSpan::new(0, 1)),
            None
        );
    }

    #[test]
    fn the_span_table_keys_spans_by_node_path() {
        let mut table = SpanTable::new();
        assert!(table.is_empty());
        let path = NodePath::from_indices([4]);
        table.insert(path.clone(), NodeKind::Para, SourceSpan::new(3, 8));
        assert_eq!(table.len(), 1);
        assert_eq!(table.get(&path), Some(SourceSpan::new(3, 8)));
        assert_eq!(table.get(&NodePath::from_indices([2])), None);
        table.clear();
        assert!(table.is_empty());
    }
}
