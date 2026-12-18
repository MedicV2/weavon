use std::collections::BTreeSet;

use weavon_archive::xml::{XmlOptions, parse};
use weavon_archive::zip::{Archive, ArchiveLimits, ArchiveOverlay};
use weavon_core::revision::{AddressMove, EditChange, Receipt, Revision, Sha256Digest};

use super::error::DocxEditError;
use super::index::{DocxParagraph, PartKind, index_part, xml_limits};

mod central;

/// The result of an edit that passed the check before publish.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DocxEditOutput {
    /// The ZIP bytes of the edited package.
    pub bytes: Vec<u8>,
    /// The revisions before and after the edit, each changed paragraph, and
    /// each paragraph with a new block number.
    pub receipt: Receipt,
    /// The changed parts, in archive order.
    pub modified_parts: Vec<String>,
    /// The new parts, in archive order after the source entries.
    pub added_parts: Vec<String>,
    /// The number of ZIP entries that are byte copies of the source.
    pub untouched_entries: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Origin {
    pub(super) source_paragraph: Option<usize>,
    pub(super) text_sha256: Sha256Digest,
}

pub(super) struct PartEdit<'p> {
    pub(super) path: String,
    pub(super) kind: PartKind,
    pub(super) source_bytes: Option<&'p [u8]>,
    pub(super) base: &'p [DocxParagraph],
    pub(super) bytes: Vec<u8>,
    pub(super) origins: Vec<Origin>,
}

struct Written<'p> {
    path: String,
    kind: PartKind,
    base: &'p [DocxParagraph],
    digest: Sha256Digest,
    origins: Vec<Origin>,
}

pub(super) fn publish(
    source: &[u8],
    base: &Revision,
    edits: Vec<PartEdit<'_>>,
    limits: ArchiveLimits,
) -> Result<DocxEditOutput, DocxEditError> {
    let edits: Vec<_> = edits
        .into_iter()
        .filter(|edit| edit.source_bytes != Some(edit.bytes.as_slice()))
        .collect();
    let paths: BTreeSet<String> = edits.iter().map(|edit| edit.path.clone()).collect();
    let added: BTreeSet<String> = edits
        .iter()
        .filter(|edit| edit.source_bytes.is_none())
        .map(|edit| edit.path.clone())
        .collect();
    if paths.len() != edits.len() {
        return Err(DocxEditError::verify(
            None,
            "the edit changes one part twice",
        ));
    }
    let mut overlay = ArchiveOverlay::open(source, limits)?;
    let mut parts = Vec::with_capacity(edits.len());
    for edit in edits {
        let PartEdit {
            path,
            kind,
            source_bytes,
            base,
            bytes,
            origins,
        } = edit;
        let digest = Sha256Digest::of(&bytes);
        match source_bytes {
            Some(_) => overlay.replace(path.clone(), bytes)?,
            None => overlay.add(path.clone(), bytes)?,
        }
        parts.push(Written {
            path,
            kind,
            base,
            digest,
            origins,
        });
    }
    let output = overlay.write()?;
    let changed: BTreeSet<&str> = output.changed_parts.iter().map(String::as_str).collect();
    let new: BTreeSet<&str> = output.added_parts.iter().map(String::as_str).collect();
    let added: BTreeSet<&str> = added.iter().map(String::as_str).collect();
    let paths: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let replaced: BTreeSet<&str> = paths.difference(&added).copied().collect();
    if changed != replaced || new != added || !output.removed_parts.is_empty() {
        return Err(DocxEditError::verify(
            None,
            "the written package does not change exactly the edited parts",
        ));
    }
    let mut written = Archive::open(&output.bytes, limits)?;
    let untouched_entries = check_copies(source, &written, &replaced, &output.added_parts, limits)?;
    if untouched_entries != output.kept_count {
        return Err(DocxEditError::verify(
            None,
            "the count of copied entries is not the count of the writer",
        ));
    }
    let result = Revision::new(
        base.source_id.clone(),
        Sha256Digest::of(&output.bytes),
        base.analysis.clone(),
    );
    let mut receipt = Receipt::new(base.clone(), result);
    for part in &parts {
        let paragraphs = check_part(&mut written, &base.source_id, part, limits)?;
        record_changes(&mut receipt, part.base, &paragraphs, &part.origins);
    }
    Ok(DocxEditOutput {
        bytes: output.bytes,
        receipt,
        modified_parts: output.changed_parts,
        added_parts: output.added_parts,
        untouched_entries,
    })
}

fn check_copies(
    source: &[u8],
    written: &Archive<'_>,
    changed: &BTreeSet<&str>,
    added: &[String],
    limits: ArchiveLimits,
) -> Result<usize, DocxEditError> {
    let source = Archive::open(source, limits)?;
    if source.len() + added.len() != written.len() {
        return Err(DocxEditError::verify(
            None,
            format!(
                "the written package has {} entries, and the source has {} and the edit adds {}",
                written.len(),
                source.len(),
                added.len()
            ),
        ));
    }
    for (entry, name) in written.raw_entries().skip(source.len()).zip(added) {
        if entry?.name() != name.as_bytes() {
            return Err(DocxEditError::verify(
                Some(name),
                "an added part is not after the source entries",
            ));
        }
    }
    let mut untouched = 0;
    for (old, new) in source.raw_entries().zip(written.raw_entries()) {
        let (old, new) = (old?, new?);
        let name = String::from_utf8_lossy(old.name());
        if old.name() != new.name() {
            return Err(DocxEditError::verify(
                Some(&name),
                "the written entry at this position has another name",
            ));
        }
        if std::str::from_utf8(old.name()).is_ok_and(|name| changed.contains(name)) {
            continue;
        }
        let same = old.local_header() == new.local_header()
            && old.data() == new.data()
            && old.data_descriptor() == new.data_descriptor()
            && central::moved(old.central_header(), new.local_header_offset()).as_deref()
                == Some(new.central_header());
        if !same {
            return Err(DocxEditError::verify(
                Some(&name),
                "the written entry is not a byte copy of the source entry",
            ));
        }
        untouched += 1;
    }
    Ok(untouched)
}

fn check_part(
    written: &mut Archive<'_>,
    source_id: &str,
    part: &Written<'_>,
    limits: ArchiveLimits,
) -> Result<Vec<DocxParagraph>, DocxEditError> {
    let path = part.path.as_str();
    let fail = |detail: String| DocxEditError::verify(Some(path), detail);
    let bytes = written
        .read(path)?
        .ok_or_else(|| fail("the written package has no such part".to_owned()))?;
    if Sha256Digest::of(&bytes) != part.digest {
        return Err(fail("the written part is not the edited part".to_owned()));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| fail("the part is not UTF-8".to_owned()))?;
    parse(text, &xml_limits(limits), XmlOptions::default())
        .map_err(|error| fail(format!("the part does not parse as XML ({error})")))?;
    let (_, paragraphs) =
        index_part(source_id, path, part.kind, &bytes).map_err(|error| fail(error.to_string()))?;
    if paragraphs.len() != part.origins.len() {
        return Err(fail(format!(
            "the part has {} paragraphs, and the edit made {}",
            paragraphs.len(),
            part.origins.len()
        )));
    }
    for (paragraph, origin) in paragraphs.iter().zip(&part.origins) {
        if paragraph.text_sha256 != origin.text_sha256 {
            return Err(fail(format!(
                "block {} does not have the text of the edit",
                paragraph.block_number
            )));
        }
    }
    Ok(paragraphs)
}

fn record_changes(
    receipt: &mut Receipt,
    base: &[DocxParagraph],
    after: &[DocxParagraph],
    origins: &[Origin],
) {
    let mut kept = vec![false; base.len()];
    for (paragraph, origin) in after.iter().zip(origins) {
        let first_copy = origin.source_paragraph.and_then(|at| {
            kept.get_mut(at).and_then(|seen| {
                let first = !*seen;
                *seen = true;
                first.then(|| base.get(at)).flatten()
            })
        });
        match first_copy {
            Some(old) => {
                if old.text_sha256 != paragraph.text_sha256 {
                    receipt.changes.push(EditChange::Replaced {
                        locator: old.locator.clone(),
                        before: old.text_sha256,
                        after: paragraph.text_sha256,
                    });
                }
                if old.block_number != paragraph.block_number {
                    receipt.moves.push(AddressMove::new(
                        old.locator.clone(),
                        paragraph.locator.clone(),
                    ));
                }
            }
            None => receipt.changes.push(EditChange::Inserted {
                locator: paragraph.locator.clone(),
                after: paragraph.text_sha256,
            }),
        }
    }
    for (old, kept) in base.iter().zip(kept) {
        if !kept {
            receipt.changes.push(EditChange::Removed {
                locator: old.locator.clone(),
                before: old.text_sha256,
            });
        }
    }
}

#[cfg(test)]
mod tests;
