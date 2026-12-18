use std::fmt;
use std::num::NonZeroU32;

use weavon_archive::ooxml::ReplaceError;
use weavon_archive::zip::ArchiveError;
use weavon_core::locator::{Loc, Locator, LocatorError};
use weavon_core::revision::Sha256Digest;
use weavon_core::{Diagnostic, DiagnosticEntry};

use super::fill::{DataProblem, TemplateIssue};

/// An error of an edit, an index, or a template fill. An edit that returns
/// an error writes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DocxEditError {
    /// The package cannot be opened, read, or written.
    Archive(ArchiveError),
    /// The source identifier cannot be the path of a locator.
    SourceId(LocatorError),
    /// The package has no part with this path.
    MissingPart {
        /// The path of the part in the package.
        part: String,
    },
    /// A part is not UTF-8 or not well-formed XML.
    MalformedPart {
        /// The path of the part in the package.
        part: String,
        /// The byte offset of the fault in the part.
        offset: usize,
        /// The fault.
        detail: String,
    },
    /// The address of the edit does not name exactly one part of the current
    /// source (`E_ADDRESS_STALE`).
    Stale(Box<StaleAddress>),
    /// The text to find does not occur in the target.
    NoMatch,
    /// The text to find occurs more than once, and the edit asked for one
    /// match.
    ManyMatches {
        /// The number of matches.
        count: usize,
        /// The locator of each paragraph with a match, in document order.
        candidates: Vec<Locator>,
    },
    /// The text to replace is empty, or the new text has a character that
    /// a DOCX part cannot hold.
    Replace(ReplaceError),
    /// The template has tags that do not make a valid template.
    Template(Vec<TemplateIssue>),
    /// The data of a template fill has no usable value for a tag.
    TemplateData {
        /// The key of the tag, as the template writes it.
        key: String,
        /// The paragraph of the tag.
        locator: Locator,
        /// The problem.
        problem: DataProblem,
    },
    /// The table does not exist, or it cannot take the new row at this
    /// position with this number of cells.
    TableRow {
        /// The table, by its position in the main document part.
        table: NonZeroU32,
        /// The fault.
        detail: String,
    },
    /// The anchor of a comment is not in the main document part.
    CommentOutsideBody {
        /// The part of the anchor.
        part: String,
    },
    /// The written package did not pass the check before the edit returns it.
    Verify {
        /// The part that failed the check, or `None` for the package.
        part: Option<String>,
        /// The fault.
        detail: String,
    },
}

impl DocxEditError {
    pub(super) fn verify(part: Option<&str>, detail: impl Into<String>) -> Self {
        DocxEditError::Verify {
            part: part.map(str::to_owned),
            detail: detail.into(),
        }
    }
}

impl From<ArchiveError> for DocxEditError {
    fn from(error: ArchiveError) -> Self {
        DocxEditError::Archive(error)
    }
}

impl From<StaleAddress> for DocxEditError {
    fn from(stale: StaleAddress) -> Self {
        DocxEditError::Stale(Box::new(stale))
    }
}

impl fmt::Display for DocxEditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocxEditError::Archive(error) => write!(f, "the DOCX package is not valid ({error})"),
            DocxEditError::SourceId(error) => {
                write!(f, "the source identifier is not valid ({error})")
            }
            DocxEditError::MissingPart { part } => write!(f, "the package has no part {part}"),
            DocxEditError::MalformedPart {
                part,
                offset,
                detail,
            } => write!(
                f,
                "the part {part} is not valid at byte {offset} ({detail})"
            ),
            DocxEditError::Stale(stale) => stale.fmt(f),
            DocxEditError::NoMatch => f.write_str("the text to find does not occur"),
            DocxEditError::ManyMatches { count, .. } => {
                write!(f, "the text to find occurs {count} times, not once")
            }
            DocxEditError::Replace(error) => error.fmt(f),
            DocxEditError::Template(issues) => match issues.as_slice() {
                [issue] => issue.fmt(f),
                _ => write!(f, "the template has {} problems", issues.len()),
            },
            DocxEditError::TemplateData {
                key,
                locator,
                problem,
            } => write!(f, "the tag {key} in {locator} {problem}"),
            DocxEditError::TableRow { table, detail } => {
                write!(f, "table {table} cannot take the new row ({detail})")
            }
            DocxEditError::CommentOutsideBody { part } => write!(
                f,
                "a comment can mark only text of the main document part, and the anchor is in {part}"
            ),
            DocxEditError::Verify { part, detail } => match part {
                Some(part) => write!(f, "the written part {part} failed the check ({detail})"),
                None => write!(f, "the written package failed the check ({detail})"),
            },
        }
    }
}

impl std::error::Error for DocxEditError {}

/// An address that does not name exactly one part of the current source.
/// Rules 8, 12, and 13 of `docs/adr/0012-revisions-and-anchors.md` refuse
/// each of these addresses with the error `E_ADDRESS_STALE`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StaleAddress {
    /// The source does not have the expected SHA-256.
    SourceDigest {
        /// The SHA-256 that the edit expects.
        expected: Sha256Digest,
        /// The SHA-256 of the source.
        actual: Sha256Digest,
        /// The block or the part of the edit, or else the source.
        loc: Loc,
    },
    /// The main document part has no paragraph with this block number.
    MissingBlock {
        /// The block number of the edit.
        block: NonZeroU32,
        /// The number of paragraphs of the main document part.
        blocks: usize,
        /// The locator of the block.
        loc: Loc,
    },
    /// No paragraph has this `w14:paraId`.
    MissingParaId {
        /// The `w14:paraId` of the edit.
        para_id: u32,
        /// The source.
        loc: Loc,
    },
    /// Two or more paragraphs have this `w14:paraId`.
    DuplicateParaId {
        /// The `w14:paraId` of the edit.
        para_id: u32,
        /// The locator of each paragraph with the `w14:paraId`.
        candidates: Vec<Locator>,
        /// The source.
        loc: Loc,
    },
    /// The text of the paragraph with this `w14:paraId` changed.
    TextDigest {
        /// The `w14:paraId` of the edit.
        para_id: u32,
        /// The paragraph with the `w14:paraId`.
        locator: Locator,
        /// The SHA-256 of the text that the edit expects.
        expected: Sha256Digest,
        /// The SHA-256 of the current text.
        actual: Sha256Digest,
    },
}

impl StaleAddress {
    /// The diagnostic code of a stale address in `docs/adr/0011-errors.md`.
    pub const CODE: &'static str = "E_ADDRESS_STALE";

    /// Returns the diagnostic of the address. Its `loc` is the place that
    /// the address names. That is the block of a block target, the part of
    /// a part target, or the paragraph of a `w14:paraId` whose text changed.
    /// For other addresses it is the source. Each candidate of a duplicate
    /// `w14:paraId` is a secondary item.
    pub fn to_diagnostic(&self) -> DiagnosticEntry {
        let entry = DiagnosticEntry::from(Diagnostic::error(Self::CODE, self.to_string()));
        match self {
            StaleAddress::TextDigest { locator, .. } => {
                entry.with_loc(Loc::Locator(locator.clone()))
            }
            StaleAddress::DuplicateParaId {
                candidates, loc, ..
            } => candidates
                .iter()
                .fold(entry.with_loc(loc.clone()), |entry, candidate| {
                    entry.with_secondary_loc(Loc::Locator(candidate.clone()), "candidate")
                }),
            StaleAddress::SourceDigest { loc, .. }
            | StaleAddress::MissingBlock { loc, .. }
            | StaleAddress::MissingParaId { loc, .. } => entry.with_loc(loc.clone()),
        }
    }
}

impl fmt::Display for StaleAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StaleAddress::SourceDigest {
                expected, actual, ..
            } => write!(
                f,
                "the source has the SHA-256 {actual}, and the edit expects {expected}"
            ),
            StaleAddress::MissingBlock { block, blocks, .. } => write!(
                f,
                "the main document part has {blocks} paragraphs and no block {block}"
            ),
            StaleAddress::MissingParaId { para_id, .. } => {
                write!(f, "no paragraph has the w14:paraId {para_id:08X}")
            }
            StaleAddress::DuplicateParaId {
                para_id,
                candidates,
                ..
            } => write!(
                f,
                "{} paragraphs have the w14:paraId {para_id:08X}",
                candidates.len()
            ),
            StaleAddress::TextDigest {
                para_id,
                locator,
                expected,
                actual,
            } => write!(
                f,
                "the text of the paragraph {locator} with the w14:paraId {para_id:08X} has the SHA-256 {actual}, and the edit expects {expected}"
            ),
        }
    }
}
