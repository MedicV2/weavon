use std::fmt;
use std::ops::Range;

use crate::error::IndexError;

const MAX_PATH_BYTES: usize = 4096;
const MAX_LOCATOR_BYTES: usize = 256;

/// The path of a document, relative to the root of its corpus.
///
/// The parts are separated by `/`. No part is empty, `.` or `..`, the path
/// does not start with `/`, and it holds no `\` and no control character.
/// The index orders documents by this path, byte by byte.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocPath(String);

impl DocPath {
    /// Returns the path `path` after a check of its form.
    ///
    /// # Errors
    ///
    /// [`IndexError::InvalidPath`] when the path is not relative, has an
    /// empty, `.` or `..` part, holds `\` or a control character, or is
    /// longer than the path limit of the format.
    pub fn new(path: impl Into<String>) -> Result<Self, IndexError> {
        let path = path.into();
        let valid = !path.is_empty()
            && path.len() <= MAX_PATH_BYTES
            && !path.chars().any(|c| c == '\\' || c.is_control())
            && path.split('/').all(|part| !matches!(part, "" | "." | ".."));
        if valid {
            Ok(DocPath(path))
        } else {
            Err(IndexError::InvalidPath(path))
        }
    }

    /// Returns the path.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DocPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The modification time and the size of a file. [`IndexBuilder::sync`]
/// reads a document again only when its stamp changed.
///
/// [`IndexBuilder::sync`]: crate::IndexBuilder::sync
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileStamp {
    /// The seconds of the modification time since the Unix epoch.
    pub mtime_secs: i64,
    /// The part of the modification time after `mtime_secs`, in nanoseconds.
    pub mtime_nanos: u32,
    /// The size of the file in bytes.
    pub size: u64,
}

/// The field of a block for BM25F ranking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BlockKind {
    /// A title of the document.
    Title,
    /// A heading.
    Heading,
    /// Body text, for example a paragraph, a list item, a table cell or a caption.
    Body,
}

impl BlockKind {
    pub(crate) const ALL: [BlockKind; 3] = [BlockKind::Title, BlockKind::Heading, BlockKind::Body];

    pub(crate) fn code(self) -> u8 {
        self as u8
    }

    pub(crate) fn from_code(code: u8) -> Option<Self> {
        BlockKind::ALL.get(usize::from(code)).copied()
    }
}

/// The part of an ADR 0002 locator that names a block, for example `b3`,
/// `p1/b2` or `h4.2`. A locator is shown after the path and a `#`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BlockLocator(pub(crate) String);

impl BlockLocator {
    /// Returns the locator `part` after a check of its form.
    ///
    /// # Errors
    ///
    /// [`IndexError::InvalidLocator`] when the text is empty, longer than 256
    /// bytes, or holds `#` or a control character.
    pub fn new(part: impl Into<String>) -> Result<Self, IndexError> {
        let part = part.into();
        if is_locator(&part) {
            Ok(BlockLocator(part))
        } else {
            Err(IndexError::InvalidLocator(part))
        }
    }

    /// Returns the locator of the part `part` of `weavon_core`.
    pub fn from_part(part: &weavon_core::locator::Part) -> Self {
        BlockLocator(part.to_string())
    }

    /// Returns the locator text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Returns the ADR 0002 locator `PATH#PART` of the part `part` of the file
/// `path`. Each `%` of the path becomes `%25` and each `#` becomes `%23`,
/// so the one `#` of the locator splits the path from the part.
///
/// ```
/// assert_eq!(weavon_index::address("notes#2.md", "b3"), "notes%232.md#b3");
/// ```
pub fn address(path: &str, part: &str) -> String {
    let mut out = String::with_capacity(path.len() + part.len() + 1);
    for c in path.chars() {
        match c {
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            c => out.push(c),
        }
    }
    out.push('#');
    out.push_str(part);
    out
}

pub(crate) fn is_locator(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_LOCATOR_BYTES
        && !text.chars().any(|c| c == '#' || c.is_control())
}

/// One block of extracted text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextBlock {
    /// The field of the block.
    pub kind: BlockKind,
    /// The place of the block in the document.
    pub locator: BlockLocator,
    /// The text of the block.
    pub text: String,
    /// The byte range of the block in the source file, when the reader knows it.
    pub source_span: Option<Range<u64>>,
}

/// The text of a document, in blocks, as a reader of its format extracted it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DocumentText {
    /// The format of the source, for example `markdown` or `pdf`.
    pub format: String,
    /// The title of the document. It counts for the title field.
    pub title: String,
    /// The blocks in reading order.
    pub blocks: Vec<TextBlock>,
}

impl DocumentText {
    /// Splits plain text into blocks at blank lines.
    ///
    /// A block whose first line starts with `#` is a heading, and the `#`
    /// characters and the space after them are not part of its text. The
    /// locators are `b1`, `b2` and so on, and each block keeps its byte
    /// range in `text`.
    pub fn from_plain_text(format: &str, title: &str, text: &str) -> Self {
        let mut blocks = Vec::new();
        let mut offset = 0usize;
        for paragraph in text.split("\n\n") {
            let start = offset + (paragraph.len() - paragraph.trim_start().len());
            let trimmed = paragraph.trim();
            offset += paragraph.len() + 2;
            if trimmed.is_empty() {
                continue;
            }
            let (kind, body) = match trimmed.strip_prefix('#') {
                Some(rest) => (
                    BlockKind::Heading,
                    rest.trim_start_matches('#').trim_start(),
                ),
                None => (BlockKind::Body, trimmed),
            };
            blocks.push(TextBlock {
                kind,
                locator: BlockLocator(format!("b{}", blocks.len() + 1)),
                text: body.to_owned(),
                source_span: Some(start as u64..(start + trimmed.len()) as u64),
            });
        }
        DocumentText {
            format: format.to_owned(),
            title: title.to_owned(),
            blocks,
        }
    }

    pub(crate) fn text_bytes(&self) -> u64 {
        let blocks: usize = self.blocks.iter().map(|block| block.text.len()).sum();
        (blocks + self.title.len()) as u64
    }
}

/// A document to put in the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDocument {
    /// The path of the document.
    pub path: DocPath,
    /// The stamp of the file.
    pub stamp: FileStamp,
    /// The SHA-256 of the bytes of the file.
    pub content_hash: [u8; 32],
    /// The extracted text.
    pub text: DocumentText,
}

/// A file of a corpus, as [`Corpus::list`] gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorpusEntry {
    /// The path of the file.
    pub path: DocPath,
    /// The stamp of the file.
    pub stamp: FileStamp,
}

/// The documents of a corpus, for [`IndexBuilder::sync`].
///
/// The caller implements this trait. It lists the files of the corpus,
/// reads their bytes and extracts their text.
///
/// [`IndexBuilder::sync`]: crate::IndexBuilder::sync
pub trait Corpus {
    /// Lists each document of the corpus with its stamp.
    ///
    /// # Errors
    ///
    /// An error of the corpus stops the update.
    fn list(&mut self) -> Result<Vec<CorpusEntry>, IndexError>;

    /// Reads the bytes of the document `path`. The index hashes them.
    ///
    /// # Errors
    ///
    /// An error of the corpus stops the update. A corpus returns
    /// [`IndexError::LimitExceeded`] for a file longer than `max_bytes`.
    fn read(&mut self, path: &DocPath, max_bytes: u64) -> Result<Vec<u8>, IndexError>;

    /// Extracts the text of the document `path` from its bytes.
    ///
    /// # Errors
    ///
    /// An error of the corpus stops the update.
    fn extract(&mut self, path: &DocPath, bytes: &[u8]) -> Result<DocumentText, IndexError>;
}
