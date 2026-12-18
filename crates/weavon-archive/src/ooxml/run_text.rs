use std::fmt;
use std::ops::Range;

use crate::xml::{SpliceError, Splices, escape_xml_attr, first_invalid_xml_char};
use crate::zip::crc32_bytes;

mod edit;
mod scan;

pub use scan::{extract_run_text, extract_run_text_with_namespaces};

/// The XML vocabulary of a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Dialect {
    /// WordprocessingML, with `w:r` runs that hold `w:t` text, `w:tab` tabs,
    /// and `w:br` and `w:cr` line breaks. A page or column break is not
    /// text. The runs in `w:del` and `w:moveFrom` are deleted text, and
    /// `w:delText` and `w:instrText` are not text.
    Word,
    /// DrawingML, with `a:r` runs that hold `a:t` text, and `a:br` breaks
    /// between runs.
    Drawing,
}

/// Transitional and Strict OOXML name each vocabulary with a different URI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Namespace {
    Word,
    Drawing,
    Compatibility,
    Other,
}

impl Namespace {
    fn of_uri(uri: &str) -> Self {
        match uri {
            WORD_URI | "http://purl.oclc.org/ooxml/wordprocessingml/main" => Self::Word,
            DRAWING_URI | "http://purl.oclc.org/ooxml/drawingml/main" => Self::Drawing,
            "http://schemas.openxmlformats.org/markup-compatibility/2006" => Self::Compatibility,
            _ => Self::Other,
        }
    }

    fn of_unbound(prefix: &str) -> Self {
        weavon_ast::match_name! { prefix,
            "w" => Self::Word,
            "a" => Self::Drawing,
            "mc" => Self::Compatibility,
            _ => Self::Other,
        }
    }
}

const WORD_URI: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const DRAWING_URI: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

struct Vocabulary {
    namespace: Namespace,
    prefix: &'static str,
    uri: &'static str,
    paragraph: &'static str,
    run: &'static str,
    properties: &'static str,
    text: &'static str,
    run_symbols: &'static [(&'static str, char)],
    text_wrapping_breaks: &'static [&'static str],
    paragraph_symbols: &'static [(&'static str, char)],
    new_symbols: &'static [(char, &'static str)],
    symbols_in_run: bool,
    skipped: &'static [(Namespace, &'static str)],
    /// The text element keeps leading and trailing spaces only with
    /// `xml:space="preserve"`.
    preserve_space: bool,
}

const WORD: Vocabulary = Vocabulary {
    namespace: Namespace::Word,
    prefix: "w",
    uri: WORD_URI,
    paragraph: "p",
    run: "r",
    properties: "rPr",
    text: "t",
    run_symbols: &[("tab", '\t'), ("br", '\n'), ("cr", '\n')],
    text_wrapping_breaks: &["br"],
    paragraph_symbols: &[],
    new_symbols: &[('\t', "tab"), ('\n', "br")],
    symbols_in_run: true,
    skipped: &[
        (Namespace::Word, "del"),
        (Namespace::Word, "moveFrom"),
        (Namespace::Compatibility, "Fallback"),
    ],
    preserve_space: true,
};

const DRAWING: Vocabulary = Vocabulary {
    namespace: Namespace::Drawing,
    prefix: "a",
    uri: DRAWING_URI,
    paragraph: "p",
    run: "r",
    properties: "rPr",
    text: "t",
    run_symbols: &[],
    text_wrapping_breaks: &[],
    paragraph_symbols: &[("br", '\n')],
    new_symbols: &[('\n', "br")],
    symbols_in_run: false,
    skipped: &[(Namespace::Compatibility, "Fallback")],
    preserve_space: false,
};

const XML_SPACE: [char; 4] = [' ', '\t', '\n', '\r'];
const TEXT_WRAPPING: &str = "textWrapping";

impl Dialect {
    fn vocabulary(self) -> &'static Vocabulary {
        match self {
            Dialect::Word => &WORD,
            Dialect::Drawing => &DRAWING,
        }
    }
}

/// One piece of the logical text. A piece is the content of a text element,
/// or one tab or break.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPiece {
    /// The range of the piece in [`RunText::text`].
    pub text: Range<usize>,
    /// The character data between the tags of a text element, or the whole
    /// element of a tab or a break.
    pub xml_bytes: Range<usize>,
    /// The run element that holds the piece. A DrawingML break is not in a
    /// run, and this range is the break element.
    pub run_bytes: Range<usize>,
    kind: PieceKind,
    segment: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PieceKind {
    Text(TextElement),
    RunSymbol { run: usize },
    ParagraphSymbol { tags: Tags },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TextElement {
    run: usize,
    start_tag: Range<usize>,
    end_tag: Range<usize>,
    xml_space: Option<XmlSpaceSlot>,
}

impl PieceKind {
    fn run(&self) -> Option<usize> {
        match self {
            PieceKind::Text(TextElement { run, .. }) | PieceKind::RunSymbol { run } => Some(*run),
            PieceKind::ParagraphSymbol { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum XmlSpaceSlot {
    InsertAttributeAt(usize),
    ReplaceValue(Range<usize>),
}

impl XmlSpaceSlot {
    fn edit(&self) -> (Range<usize>, &'static [u8]) {
        match self {
            XmlSpaceSlot::InsertAttributeAt(at) => (*at..*at, b" xml:space=\"preserve\""),
            XmlSpaceSlot::ReplaceValue(value) => (value.clone(), b"preserve"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Tags {
    prefix: Box<str>,
    declared_uri: Option<Box<str>>,
}

impl Tags {
    fn name(&self, local: &str) -> String {
        if self.prefix.is_empty() {
            local.to_owned()
        } else {
            format!("{}:{local}", self.prefix)
        }
    }

    fn open(&self, local: &str) -> String {
        let mut tag = weavon_ast::join_text!("<", self.name(local));
        if let Some(uri) = &self.declared_uri {
            tag.push_str(&weavon_ast::join_text!(" xmlns:", self.prefix, "=\""));
            escape_xml_attr(uri, &mut tag);
            tag.push('"');
        }
        tag
    }

    fn start(&self, local: &str, attributes: &str) -> String {
        format!("{}{attributes}>", self.open(local))
    }

    fn empty(&self, local: &str) -> String {
        weavon_ast::join_text!(self.open(local), "/>")
    }

    fn end(&self, local: &str) -> String {
        weavon_ast::join_text!("</", self.name(local), ">")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Run {
    bytes: Range<usize>,
    start_tag: Range<usize>,
    end_tag: Range<usize>,
    properties: Option<Range<usize>>,
    tags: Tags,
    removable: bool,
}

/// The logical text of the runs in a byte range of a part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunText {
    dialect: Dialect,
    text: String,
    pieces: Vec<RunPiece>,
    runs: Vec<Run>,
    scope: Range<usize>,
    checksum: u32,
}

/// An error from [`extract_run_text`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunTextError {
    /// The scope is not a range of the part.
    Scope {
        /// The scope.
        scope: Range<usize>,
        /// The part length.
        len: usize,
    },
    /// The bytes at `offset` of the part are not UTF-8 or not well-formed XML.
    Syntax {
        /// The byte offset in the part.
        offset: usize,
        /// The fault.
        detail: &'static str,
    },
}

impl fmt::Display for RunTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunTextError::Scope { scope, len } => {
                write!(f, "the scope {scope:?} is not in a part of {len} bytes")
            }
            RunTextError::Syntax { offset, detail } => write!(f, "byte {offset}: {detail}"),
        }
    }
}

impl std::error::Error for RunTextError {}

/// An error from [`RunText::plan_replace`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReplaceError {
    /// The text to find is empty.
    EmptyOld,
    /// The new text has a carriage return, or a character that XML 1.0 does
    /// not allow, at this byte offset of the new text.
    InvalidChar {
        /// The byte offset in the new text.
        offset: usize,
    },
    /// The part is not the part that [`extract_run_text`] read.
    PartChanged,
    /// The text does not occur.
    NoMatch,
    /// The text occurs more than once, and the call asked for one match.
    ManyMatches {
        /// The number of matches.
        count: usize,
        /// The start of each match in [`RunText::text`].
        offsets: Vec<usize>,
    },
    /// Two edits of the plan overlap.
    Conflict(SpliceError),
}

impl fmt::Display for ReplaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReplaceError::EmptyOld => f.write_str("the text to find is empty"),
            ReplaceError::InvalidChar { offset } => write!(
                f,
                "the new text has a carriage return or a character that XML does not allow at byte {offset}"
            ),
            ReplaceError::PartChanged => {
                f.write_str("the part is not the part that the run text came from")
            }
            ReplaceError::NoMatch => f.write_str("the text does not occur"),
            ReplaceError::ManyMatches { count, .. } => {
                write!(f, "the text occurs {count} times, not once")
            }
            ReplaceError::Conflict(error) => write!(f, "the edits overlap: {error}"),
        }
    }
}

impl std::error::Error for ReplaceError {}

/// The edits of a text replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReplacePlan {
    /// The edits of the part. [`Splices::apply`] makes the new part.
    pub splices: Splices,
    /// The range of each replaced match in [`RunText::text`].
    pub matches: Vec<Range<usize>>,
}

impl RunText {
    /// Returns the logical text. A `\n` separates the text of two paragraphs.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the pieces of the logical text in document order.
    pub fn pieces(&self) -> &[RunPiece] {
        &self.pieces
    }

    /// Plans the replacement of `old` with `new` in the logical text of
    /// `part`, the part that [`extract_run_text`] read.
    ///
    /// A match can cross run boundaries but not paragraph boundaries. With
    /// `all` false, `old` must occur exactly once. The new text goes into the
    /// first piece of each match, so it takes the formatting of that run. When
    /// a match starts at a DrawingML break, the new text goes into a new run
    /// with no properties. A `\t` of the new text is a Word tab element, and
    /// a `\n` is a Word break element or a DrawingML break between two runs
    /// with the same properties. The new text cannot have a carriage return.
    /// The plan removes the rest of the match from the other pieces, and
    /// deletes each run that it leaves with no text when the run has only
    /// properties, text, tabs, and breaks. Each byte outside the edited runs
    /// stays the same.
    pub fn plan_replace(
        &self,
        part: &[u8],
        old: &str,
        new: &str,
        all: bool,
    ) -> Result<ReplacePlan, ReplaceError> {
        if old.is_empty() {
            return Err(ReplaceError::EmptyOld);
        }
        let invalid = first_invalid_xml_char(new)
            .map(|(offset, _)| offset)
            .into_iter()
            .chain(new.find('\r'))
            .min();
        if let Some(offset) = invalid {
            return Err(ReplaceError::InvalidChar { offset });
        }
        if part.get(self.scope.clone()).map(crc32_bytes) != Some(self.checksum) {
            return Err(ReplaceError::PartChanged);
        }
        let matches = self.find(old);
        match matches.len() {
            0 => return Err(ReplaceError::NoMatch),
            1 => {}
            count if !all => {
                return Err(ReplaceError::ManyMatches {
                    count,
                    offsets: matches.iter().map(|found| found.start).collect(),
                });
            }
            _ => {}
        }
        let splices = self
            .splices(part, &matches, new)
            .map_err(ReplaceError::Conflict)?;
        Ok(ReplacePlan { splices, matches })
    }

    fn find(&self, old: &str) -> Vec<Range<usize>> {
        self.pieces
            .chunk_by(|a, b| a.segment == b.segment)
            .flat_map(|segment| {
                let start = segment.first().map_or(0, |piece| piece.text.start);
                let end = segment.last().map_or(0, |piece| piece.text.end);
                let text = self.text.get(start..end).unwrap_or_default();
                text.match_indices(old)
                    .map(move |(at, _)| start + at..start + at + old.len())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
