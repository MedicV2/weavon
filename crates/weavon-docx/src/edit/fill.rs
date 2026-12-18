use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use weavon_archive::zip::ArchiveLimits;
use weavon_core::locator::Locator;

use super::error::DocxEditError;
use super::index::{Package, PackagePart, PartKind};
use super::output::Budget;
use super::publish::{DocxEditOutput, PartEdit, publish};

mod render;
mod tags;
mod template;

const LINT_SOURCE: &str = "template.docx";

/// A value of the data of a template fill.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TemplateValue {
    /// A text. A `\t` is a tab, and a `\n` is a line break.
    Text(String),
    /// A condition.
    Bool(bool),
    /// The items of a loop.
    List(Vec<BTreeMap<String, TemplateValue>>),
    /// A group of named values, for dotted keys such as `client.name`.
    Map(BTreeMap<String, TemplateValue>),
    /// No value. A variable is empty, and a section is false.
    Null,
}

/// What a fill does with a key that the data does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum MissingKeyPolicy {
    /// Refuse the fill.
    #[default]
    Error,
    /// Keep the tag of a variable. A section is false.
    Keep,
    /// Write an empty text for a variable. A section is false.
    Empty,
}

/// The settings of [`fill_docx_template`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct FillOptions {
    /// What the fill does with a missing key.
    pub missing: MissingKeyPolicy,
}

impl FillOptions {
    /// Sets what the fill does with a missing key.
    #[must_use]
    pub fn with_missing(mut self, missing: MissingKeyPolicy) -> Self {
        self.missing = missing;
        self
    }
}

/// The keys and the problems of a template.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct TemplateLint {
    /// Each key of a variable or a section, as the template writes it.
    pub keys: BTreeSet<String>,
    /// Each problem, in part order and then in document order.
    pub issues: Vec<TemplateIssue>,
}

impl TemplateLint {
    /// Returns `true` when the template has no problem.
    pub fn is_valid(&self) -> bool {
        self.issues.is_empty()
    }
}

/// One problem of a template.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TemplateIssue {
    /// The paragraph of the tag.
    pub locator: Locator,
    /// The problem.
    pub kind: TemplateIssueKind,
}

impl fmt::Display for TemplateIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.kind, self.locator)
    }
}

/// The kind of a [`TemplateIssue`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TemplateIssueKind {
    /// A `{{` with no `}}` after it in the paragraph, or a tag whose name is
    /// not a key.
    InvalidTag {
        /// The text of the tag.
        tag: String,
    },
    /// A `{{#name}}` or `{{^name}}` with no `{{/name}}`.
    Unclosed {
        /// The key of the section.
        name: String,
    },
    /// A `{{/name}}` with no open section.
    UnexpectedClose {
        /// The key of the tag.
        name: String,
    },
    /// A `{{/close}}` that ends a section with another key.
    Mismatched {
        /// The key of the open section.
        open: String,
        /// The key of the end tag.
        close: String,
    },
    /// The tags of a section are not in one paragraph, not in the rows of
    /// one table, and not each alone in a paragraph with the same parent.
    Placement {
        /// The key of the section.
        name: String,
    },
}

impl fmt::Display for TemplateIssueKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TemplateIssueKind::InvalidTag { tag } => write!(f, "the tag {tag} is not valid"),
            TemplateIssueKind::Unclosed { name } => {
                write!(f, "the section {name} has no end tag")
            }
            TemplateIssueKind::UnexpectedClose { name } => {
                write!(f, "the end tag of {name} has no open section")
            }
            TemplateIssueKind::Mismatched { open, close } => {
                write!(f, "the end tag of {close} ends the open section {open}")
            }
            TemplateIssueKind::Placement { name } => write!(
                f,
                "the tags of the section {name} are not in one paragraph, in the rows of one table, or alone in paragraphs with one parent"
            ),
        }
    }
}

/// Why the data of a fill has no usable value for a tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DataProblem {
    /// The data has no value for the key, and the policy is
    /// [`MissingKeyPolicy::Error`].
    Missing,
    /// A variable has a list or a map value.
    NotText,
    /// A section in one paragraph has a list with items. Only a section in
    /// rows or in paragraphs can repeat.
    InlineList,
    /// The text has a character that a DOCX part cannot hold.
    InvalidText,
    /// The sections repeat their content too many times. The fill stops
    /// after 1,000,000 steps, and a step is one pass through the body of a
    /// section or one item of that body.
    RepeatLimit,
}

impl fmt::Display for DataProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DataProblem::Missing => "has no value in the data",
            DataProblem::NotText => "has a list or a map value and not a text",
            DataProblem::InlineList => "repeats a section in one paragraph",
            DataProblem::InvalidText => "has a character that a DOCX part cannot hold",
            DataProblem::RepeatLimit => "repeats its content more times than a fill can",
        })
    }
}

/// Reads the tags of the template `bytes` and returns its keys and its
/// problems.
///
/// The tags are `{{key}}`, `{{#key}}`, `{{^key}}`, and `{{/key}}` in the
/// run text of the main document part and of each header, footer,
/// footnotes, and endnotes part. A tag can cross run boundaries.
///
/// # Errors
///
/// The package or a part is not valid.
pub fn lint_docx_template(
    bytes: &[u8],
    limits: ArchiveLimits,
) -> Result<TemplateLint, DocxEditError> {
    let package = Package::open(bytes, LINT_SOURCE, limits)?;
    Ok(read_template(&package).0)
}

/// Fills the tags of the template `bytes` with `data`, and returns the
/// filled package after the check before publish.
///
/// A section keeps, drops, or repeats the content between its tags. When
/// both tags are in one paragraph, the section keeps or drops the text
/// between them. When the tags are in rows of one table, the section
/// repeats the rows. When each tag is alone in a paragraph and the two
/// paragraphs have the same parent, the section repeats the content between
/// the two paragraphs. A copy of a paragraph with a `w14:paraId` after the
/// first copy gets a new `w14:paraId` that the package does not use. Each
/// ZIP entry other than the filled parts is a byte copy of the source entry.
///
/// Each filled part can have `limits.max_entry` bytes, and the filled parts
/// together can have `limits.max_total` bytes.
///
/// # Errors
///
/// The template has a problem that [`lint_docx_template`] reports, the data
/// has no usable value for a tag, the sections repeat their content too
/// many times, a filled part is larger than the limits, or the written
/// package fails the check.
pub fn fill_docx_template(
    bytes: &[u8],
    source_id: &str,
    data: &BTreeMap<String, TemplateValue>,
    options: &FillOptions,
    limits: ArchiveLimits,
) -> Result<DocxEditOutput, DocxEditError> {
    let package = Package::open(bytes, source_id, limits)?;
    let (lint, templates) = read_template(&package);
    if !lint.is_valid() {
        return Err(DocxEditError::Template(lint.issues));
    }
    let mut shared = render::Shared::new(Budget::new(limits), package.index.fresh_para_ids());
    let mut edits = Vec::with_capacity(templates.len());
    for (part, template) in &templates {
        let base = package.paragraphs(part);
        let (filled, origins) =
            render::render_part(part, base, template, data, options.missing, &mut shared)?;
        edits.push(PartEdit {
            path: part.path.clone(),
            kind: part.kind,
            source_bytes: Some(&part.bytes),
            base,
            bytes: filled,
            origins,
        });
    }
    publish(package.source, &package.index.revision, edits, limits)
}

fn read_template<'p>(
    package: &'p Package<'_>,
) -> (TemplateLint, Vec<(&'p PackagePart, template::PartTemplate)>) {
    let mut lint = TemplateLint::default();
    let mut templates = Vec::new();
    for part in &package.parts {
        let template_part = matches!(
            part.kind,
            PartKind::Document
                | PartKind::Header
                | PartKind::Footer
                | PartKind::Footnotes
                | PartKind::Endnotes
        );
        if !template_part {
            continue;
        }
        let mut found = Vec::new();
        let template =
            template::read_part(part, package.paragraphs(part), &mut lint.keys, &mut found);
        found.sort_by_key(|found| (found.paragraph_index, found.offset));
        lint.issues
            .extend(found.into_iter().map(|found| found.issue));
        if !template.is_empty() {
            templates.push((part, template));
        }
    }
    (lint, templates)
}
