use std::num::NonZeroU32;
use std::ops::Range;

use weavon_archive::ooxml::ReplaceError;
use weavon_archive::xml::first_invalid_xml_char;
use weavon_archive::zip::ArchiveLimits;
use weavon_core::locator::{Loc, Locator, PlainPath};
use weavon_core::revision::Sha256Digest;

use super::attribution::Attribution;
use super::error::{DocxEditError, StaleAddress};
use super::index::{FreshIds, Package, PackagePart, ParaIdMatch, PartKind, block_locator};
use super::output::{Budget, Sink};
use super::publish::{DocxEditOutput, Origin, PartEdit, publish};
use super::runs::{Cuts, Markup, Runs, groups};

/// The text parts that an [`EditTarget::WholeDocument`] edit searches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum EditScope {
    /// The main document part.
    #[default]
    Body,
    /// The main document part and each header and footer part.
    BodyHeadersFooters,
    /// Each text part of [`DocxIndex`](super::DocxIndex).
    AllParts,
}

/// The place of a [`TextEdit`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EditTarget {
    /// The text parts of the scope, in the order of the index.
    WholeDocument(EditScope),
    /// One XML part of the package, by its path.
    Part(String),
    /// One paragraph of the main document part, by its block number.
    Block(NonZeroU32),
    /// The one paragraph with this `w14:paraId`, by rules 10 to 13 of
    /// `docs/adr/0012-revisions-and-anchors.md`. The edit refuses the target
    /// when no paragraph or two or more paragraphs have the `w14:paraId`, or
    /// when the text of the paragraph has another SHA-256.
    ParaId {
        /// The `w14:paraId`.
        para_id: u32,
        /// The SHA-256 of the text of the paragraph when the caller read it,
        /// as [`DocxParagraph::text_sha256`](super::DocxParagraph::text_sha256)
        /// gives it.
        expect_text_sha256: Sha256Digest,
    },
}

/// A replacement of text in one target.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextEdit {
    /// The place of the edit.
    pub target: EditTarget,
    /// The text to find. A match can cross run boundaries but not paragraph
    /// boundaries. The text of a paragraph does not include the text of a
    /// paragraph in it, for example in a text box.
    pub old: String,
    /// The new text. A `\t` is a `w:tab`, and a `\n` is a `w:br`.
    pub new: String,
    /// Replace each match. When `false`, the text must occur exactly once in
    /// the target.
    pub replace_all: bool,
    /// The SHA-256 that the source must have. A [`EditTarget::ParaId`]
    /// target does not use it, because its anchor names the paragraph in a
    /// changed source (rule 12 of `docs/adr/0012-revisions-and-anchors.md`).
    pub expect_source_sha256: Option<Sha256Digest>,
    /// The author and the date of a tracked change. With `Some`, each match
    /// is a `w:del` deletion and the new text a `w:ins` insertion after the
    /// first deleted run of the match (ECMA-376 Part 1 section 17.13.5).
    /// A reader that accepts each change reads the text of the replacement
    /// without tracking, and a reader that rejects each change reads the
    /// source text.
    pub track: Option<Attribution>,
}

impl TextEdit {
    /// Returns the edit that replaces the one match of `old` in `target`
    /// with `new`, in a source with any SHA-256.
    pub fn new(target: EditTarget, old: impl Into<String>, new: impl Into<String>) -> Self {
        TextEdit {
            target,
            old: old.into(),
            new: new.into(),
            replace_all: false,
            expect_source_sha256: None,
            track: None,
        }
    }

    /// Sets whether the edit replaces each match.
    #[must_use]
    pub fn with_replace_all(mut self, replace_all: bool) -> Self {
        self.replace_all = replace_all;
        self
    }

    /// Sets the SHA-256 that the source must have.
    #[must_use]
    pub fn with_expected_source(mut self, digest: Sha256Digest) -> Self {
        self.expect_source_sha256 = Some(digest);
        self
    }

    /// Makes the edit a tracked change by `by`.
    #[must_use]
    pub fn with_tracked_changes(mut self, by: Attribution) -> Self {
        self.track = Some(by);
        self
    }
}

/// Replaces text in the DOCX package `bytes`, and returns the edited package
/// after the check before publish.
///
/// The new text takes the formatting of the run where each match starts.
/// A tracked edit gives each new `w:del`, `w:ins`, and copied `w:rPrChange`
/// a `w:id` that no element of a text part has. Each ZIP entry other than
/// the edited parts is a byte copy of the source entry. `source_id` names
/// the package in the receipt and in each locator.
/// Each edited part can have `limits.max_entry` bytes, and the edited parts
/// together can have `limits.max_total` bytes.
///
/// # Errors
///
/// The package or a part is not valid, the target is stale, the text to
/// replace does not occur exactly once when `replace_all` is `false`, an
/// edited part is larger than the limits, or the written package fails the
/// check.
pub fn edit_docx_text(
    bytes: &[u8],
    source_id: &str,
    edit: &TextEdit,
    limits: ArchiveLimits,
) -> Result<DocxEditOutput, DocxEditError> {
    check_texts(edit)?;
    let mut package = Package::open(bytes, source_id, limits)?;
    let actual = package.index.revision.digest;
    if let Some(expected) = edit.expect_source_sha256
        && expected != actual
        && !matches!(edit.target, EditTarget::ParaId { .. })
    {
        let loc = target_loc(&package, &edit.target);
        return Err(StaleAddress::SourceDigest {
            expected,
            actual,
            loc,
        }
        .into());
    }
    if let EditTarget::Part(path) = &edit.target {
        package.load_part(path)?;
    }
    let found = find_matches(&package, edit)?;
    let mut ids = package.fresh_ids();
    let markup = edit.track.as_ref().map(Markup::Track);
    let mut budget = Budget::new(limits);
    let mut edits = Vec::with_capacity(found.len());
    for (part, groups) in found {
        edits.push(write_part(
            &package,
            part,
            &groups,
            markup,
            &mut ids,
            &mut budget,
        )?);
    }
    publish(package.source, &package.index.revision, edits, limits)
}

pub(super) fn find_matches<'p, 'e>(
    package: &'p Package<'_>,
    edit: &'e TextEdit,
) -> Result<MatchedParts<'p, 'e>, DocxEditError> {
    let mut found = Found::default();
    for target in resolve(package, &edit.target)? {
        find(package, target, edit, &mut found)?;
    }
    match found.count {
        0 => Err(DocxEditError::NoMatch),
        count if found.refused(edit) => Err(DocxEditError::ManyMatches {
            count,
            candidates: found.candidates,
        }),
        _ => Ok(found.parts),
    }
}

fn check_texts(edit: &TextEdit) -> Result<(), DocxEditError> {
    if edit.old.is_empty() {
        return Err(DocxEditError::Replace(ReplaceError::EmptyOld));
    }
    check_new_text(&edit.new)
}

/// Refuses text that a `w:t` cannot hold, and a CR, which a `w:t` holds
/// only as a reference.
pub(super) fn check_new_text(text: &str) -> Result<(), DocxEditError> {
    let invalid = first_invalid_xml_char(text)
        .map(|(offset, _)| offset)
        .into_iter()
        .chain(text.find('\r'))
        .min();
    match invalid {
        Some(offset) => Err(DocxEditError::Replace(ReplaceError::InvalidChar { offset })),
        None => Ok(()),
    }
}

pub(super) struct Target<'p> {
    pub(super) part: &'p PackagePart,
    pub(super) paragraphs: Range<usize>,
}

pub(super) struct GroupEdit<'e> {
    paragraphs: Range<usize>,
    runs: Runs,
    cuts: Cuts<'e>,
}

pub(super) type MatchedParts<'p, 'e> = Vec<(&'p PackagePart, Vec<GroupEdit<'e>>)>;

#[derive(Default)]
struct Found<'p, 'e> {
    count: usize,
    candidates: Vec<Locator>,
    parts: MatchedParts<'p, 'e>,
}

impl Found<'_, '_> {
    fn refused(&self, edit: &TextEdit) -> bool {
        self.count > 1 && !edit.replace_all
    }
}

fn target_loc(package: &Package<'_>, target: &EditTarget) -> Loc {
    let source_id = package.index.revision.source_id.as_str();
    let source = || package.source_loc.clone();
    match target {
        EditTarget::Block(block) => {
            block_locator(source_id, None, *block).map_or_else(|_| source(), Loc::Locator)
        }
        EditTarget::Part(path) => {
            PlainPath::new(format!("{source_id}/{path}")).map_or_else(source, Loc::Path)
        }
        EditTarget::WholeDocument(_) | EditTarget::ParaId { .. } => source(),
    }
}

pub(super) fn resolve<'p>(
    package: &'p Package<'_>,
    target: &EditTarget,
) -> Result<Vec<Target<'p>>, DocxEditError> {
    let whole = |part: &'p PackagePart| Target {
        part,
        paragraphs: 0..package.paragraphs(part).len(),
    };
    match target {
        EditTarget::WholeDocument(scope) => Ok(package
            .parts
            .iter()
            .filter(|part| match scope {
                EditScope::Body => part.kind == PartKind::Document,
                EditScope::BodyHeadersFooters => matches!(
                    part.kind,
                    PartKind::Document | PartKind::Header | PartKind::Footer
                ),
                EditScope::AllParts => part.kind != PartKind::Other,
            })
            .map(whole)
            .collect()),
        EditTarget::Part(path) => Ok(vec![whole(part(package, path)?)]),
        EditTarget::Block(block) => {
            let main = package.main_part()?;
            let paragraphs = package.paragraphs(main);
            let at = paragraphs
                .iter()
                .position(|paragraph| paragraph.block_number == *block)
                .ok_or_else(|| StaleAddress::MissingBlock {
                    block: *block,
                    blocks: paragraphs.len(),
                    loc: target_loc(package, target),
                })?;
            Ok(vec![Target {
                part: main,
                paragraphs: at..at + 1,
            }])
        }
        EditTarget::ParaId {
            para_id,
            expect_text_sha256,
        } => {
            let para_id = *para_id;
            let loc = package.source_loc.clone();
            let paragraph = match package.index.para_id(para_id) {
                ParaIdMatch::Missing => {
                    return Err(StaleAddress::MissingParaId { para_id, loc }.into());
                }
                ParaIdMatch::Duplicate(found) => {
                    let candidates = found.iter().map(|p| p.locator.clone()).collect();
                    return Err(StaleAddress::DuplicateParaId {
                        para_id,
                        candidates,
                        loc,
                    }
                    .into());
                }
                ParaIdMatch::Unique(paragraph) => paragraph,
            };
            if paragraph.text_sha256 != *expect_text_sha256 {
                return Err(StaleAddress::TextDigest {
                    para_id,
                    locator: paragraph.locator.clone(),
                    expected: *expect_text_sha256,
                    actual: paragraph.text_sha256,
                }
                .into());
            }
            let part = part(package, &paragraph.part_path)?;
            let at = package
                .paragraphs(part)
                .iter()
                .position(|candidate| candidate.block_number == paragraph.block_number)
                .unwrap_or_default();
            Ok(vec![Target {
                part,
                paragraphs: at..at + 1,
            }])
        }
    }
}

fn part<'p>(package: &'p Package<'_>, path: &str) -> Result<&'p PackagePart, DocxEditError> {
    package
        .parts
        .iter()
        .find(|part| part.path == path)
        .ok_or_else(|| DocxEditError::MissingPart {
            part: path.to_owned(),
        })
}

fn find<'p, 'e>(
    package: &Package<'_>,
    target: Target<'p>,
    edit: &'e TextEdit,
    found: &mut Found<'p, 'e>,
) -> Result<(), DocxEditError> {
    let part = target.part;
    let paragraphs = package.paragraphs(part);
    let ranges: Vec<_> = paragraphs
        .iter()
        .map(|paragraph| paragraph.xml_range.clone())
        .collect();
    let mut edits = Vec::new();
    for group in groups(&ranges) {
        let wanted = group.paragraphs.start.max(target.paragraphs.start)
            ..group.paragraphs.end.min(target.paragraphs.end);
        let wanted_paragraphs = paragraphs.get(wanted.clone()).unwrap_or_default();
        let has_match = wanted_paragraphs
            .iter()
            .any(|paragraph| paragraph.text.contains(edit.old.as_str()));
        if !has_match {
            continue;
        }
        if found.refused(edit) && group.paragraphs.len() == 1 {
            for paragraph in wanted_paragraphs {
                found.count += paragraph.text.matches(edit.old.as_str()).count();
                found.candidates.push(paragraph.locator.clone());
            }
            continue;
        }
        let runs = Runs::read(&part.bytes, &part.path, &part.tree, &group)?;
        let mut cuts = Vec::new();
        for at in wanted {
            let own = at - group.paragraphs.start;
            let text = runs.text(own);
            let before = found.count;
            for segment in runs.segments(own) {
                let matches = text
                    .get(segment.clone())
                    .unwrap_or_default()
                    .match_indices(&edit.old);
                for (start, matched) in matches {
                    found.count += 1;
                    if found.refused(edit) {
                        continue;
                    }
                    let start = segment.start + start;
                    let cut = runs
                        .cut(own, start..start + matched.len(), &edit.new)
                        .ok_or_else(|| {
                            DocxEditError::verify(Some(&part.path), "a match is not in one segment")
                        })?;
                    cuts.push(cut);
                }
            }
            if found.count > before
                && let Some(paragraph) = paragraphs.get(at)
            {
                found.candidates.push(paragraph.locator.clone());
            }
        }
        if !cuts.is_empty() && !found.refused(edit) {
            edits.push(GroupEdit {
                paragraphs: group.paragraphs,
                runs,
                cuts: cuts.into(),
            });
        }
    }
    if !edits.is_empty() {
        found.parts.push((part, edits));
    }
    Ok(())
}

pub(super) fn write_part<'p>(
    package: &'p Package<'_>,
    part: &'p PackagePart,
    groups: &[GroupEdit<'_>],
    markup: Option<Markup<'_>>,
    ids: &mut FreshIds,
    budget: &mut Budget,
) -> Result<PartEdit<'p>, DocxEditError> {
    let base = package.paragraphs(part);
    let mut origins: Vec<Origin> = base
        .iter()
        .enumerate()
        .map(|(at, paragraph)| Origin {
            source_paragraph: Some(at),
            text_sha256: paragraph.text_sha256,
        })
        .collect();
    let mut out = budget.part(&part.path, &part.bytes);
    let mut at = 0;
    for group in groups {
        let range = base
            .get(group.paragraphs.start)
            .map_or(at..at, |paragraph| paragraph.xml_range.clone());
        out.copy(at..range.start)?;
        match markup {
            Some(markup) => group
                .runs
                .write_marked(part, &group.cuts, markup, ids, &mut out)?,
            None => group.runs.write(&part.bytes, &group.cuts, &mut out)?,
        }
        at = range.end;
        let texts = group.runs.edited_texts(&group.cuts);
        for (origin, text) in origins
            .get_mut(group.paragraphs.clone())
            .unwrap_or_default()
            .iter_mut()
            .zip(&texts)
        {
            origin.text_sha256 = Sha256Digest::of(text.as_bytes());
        }
    }
    out.copy(at..part.bytes.len())?;
    Ok(PartEdit {
        path: part.path.clone(),
        kind: part.kind,
        source_bytes: Some(&part.bytes),
        base,
        bytes: out.into_bytes(),
        origins,
    })
}
