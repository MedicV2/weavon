//! Edits of a DOCX package that keep each byte that the edit does not change.
//!
//! [`index_docx`] lists the paragraphs of the text parts of a package.
//! [`edit_docx_text`] replaces text in one target, also as a tracked change,
//! [`comment_docx`] adds a comment, and [`fill_docx_template`] fills the
//! `{{key}}` tags of a template. Each edit copies each ZIP entry that it does
//! not change with its exact stored bytes.
//! Before an edit returns, it opens the written package again and checks the
//! copied entries, the changed XML parts, and the text of each paragraph of
//! the changed parts. The
//! [`Receipt`](weavon_core::revision::Receipt) of the result names the revision before
//! and after the edit, as `docs/adr/0012-revisions-and-anchors.md` tells.

mod attribution;
mod comment;
mod error;
mod fill;
mod index;
mod insert;
mod output;
mod publish;
mod replace;
mod runs;
mod scan;

pub use attribution::{Attribution, AttributionError};
pub use comment::{CommentAnchor, DocxComment, comment_docx};
pub use error::{DocxEditError, StaleAddress};
pub use fill::{
    DataProblem, FillOptions, MissingKeyPolicy, TemplateIssue, TemplateIssueKind, TemplateLint,
    TemplateValue, fill_docx_template, lint_docx_template,
};
pub use index::{DocxIndex, DocxParagraph, ParaIdMatch, index_docx};
pub use insert::{DocxInsert, ParagraphAnchor, insert_docx};
pub use publish::DocxEditOutput;
pub use replace::{EditScope, EditTarget, TextEdit, edit_docx_text};

/// The `segmentation_version` of the [`AnalysisId`](weavon_core::revision::AnalysisId)
/// of each revision that this module makes. A block number is the position
/// of a paragraph in its part.
pub const SEGMENTATION_VERSION: &str = "docx-edit-1";
