mod structure;

use std::collections::BTreeSet;
use std::io::Write;

use crate::doc::{CosDoc, resolve_readable};
use crate::error::{CosError, Result};
use crate::forms::merge::acro_form;
use crate::layers::optional_content;
use crate::limits::CosLimits;
use crate::object::{Dict, Name, ObjRef, Object};
use crate::outline::Outline;
use crate::output::{Layout, Trailer};
use crate::page_range::{PageRange, PageRangeError};
use crate::pages::{Page, PageTree};
use crate::rewrite::{Copier, Destinations, Source, Unreadable};
use crate::xref::Version;

/// Writes to `out` a new file with the pages of `pages` in the order of
/// the list. Use it to split a file, to change the order of its pages, or
/// to delete pages.
///
/// The new file keeps the document information dictionary, `/Lang` and
/// `/MarkInfo`. For a tagged source, it keeps `/Metadata`, `/ViewerPreferences`
/// and `/OutputIntents`. The structure tree keeps the logical reading order
/// of the selected content (ISO 32000-1, 14.7).
///
/// Each page keeps the `/Resources`, `/MediaBox`, `/CropBox` and `/Rotate`
/// that it inherits. A reference to an omitted page becomes `null`.
/// Each retained link and `GoTo` action gets an explicit destination
/// to the new page. A link or an outline item loses its
/// `/Dest`, or its `GoTo` action in `/A`, when the list does not select
/// the page or the destination is not valid (ISO 32000-1, 12.3.2). An
/// annotation that only pages outside the list have is left out, also from
/// the `/Kids` of its form field. The `/AcroForm` of the new file lists the
/// top-level fields that the selected pages reach, and its `/OCProperties`
/// lists the layers that they reach. Each layer keeps the state that the
/// default configuration of the source gives it, so a layer that is off by
/// default stays off. Each stream keeps its bytes, and its `/Length` is
/// their count.
///
/// # Errors
///
/// Returns [`CosError::Pages`] for an invalid page list. An invalid structure
/// tree can cause [`CosError::Malformed`]. A repeated structure element
/// causes [`CosError::Cycle`]. A tree or output that exceeds [`CosLimits`] causes
/// [`CosError::Limit`] before any output. Source and output errors propagate.
pub fn extract_pages(doc: &CosDoc<'_>, pages: &PageRange, out: &mut dyn Write) -> Result<()> {
    let tree = doc.page_tree(doc.limits())?;
    let picked = pages.resolve(tree.pages.len())?;
    let part = Part { doc, tree, picked };
    assemble(&[part], doc.limits(), Outlines::Drop, out)
}

/// Writes to `out` a new file with the pages of each file of `docs`, in
/// order.
///
/// The objects of each source get new numbers, so two sources can use the
/// same object numbers. The top-level outline items of the sources follow
/// one another in the outline of the new file. Each source contributes
/// the fields in its `/AcroForm` and the layers in its `/OCProperties`.
///
/// The structure tree keeps the reading order and language of each source.
/// The merge assigns new names to conflicting roles and classes and new
/// IDs to elements with duplicate IDs. It combines `/MarkInfo`, and
/// `/Marked` is true only when each source has a structure tree and
/// `/Marked true`. The catalog keeps `/Lang` when each source has the same
/// `/Lang`. In other cases the `/Lang` of each source goes to its top-level
/// structure elements that have no `/Lang`. If the first source has a
/// structure tree, it supplies `/Metadata`, `/ViewerPreferences` and
/// `/OutputIntents`.
///
/// The first source supplies the document information dictionary.
/// `limits` applies to the new file and the total work for all sources.
/// The limits of each source apply to its reads.
///
/// # Errors
///
/// Returns [`CosError::Pages`] when the sources have no pages. A repeated
/// outline item or structure element in one source causes [`CosError::Cycle`].
/// The other errors of [`extract_pages`] also apply.
pub fn merge_documents(
    docs: &[&CosDoc<'_>],
    limits: &CosLimits,
    out: &mut dyn Write,
) -> Result<()> {
    let mut parts = Vec::with_capacity(docs.len());
    for &doc in docs {
        limits.check()?;
        let tree = doc.page_tree(limits)?;
        let picked = (0..tree.pages.len()).collect();
        parts.push(Part { doc, tree, picked });
    }
    assemble(&parts, limits, Outlines::Merge, out)
}

/// Writes to `out` a new file with the catalog of `doc`, its document
/// information dictionary and each object that they reach.
///
/// Open a damaged file with a repair scan (see [`CosDoc::open`]) and write
/// it again with this function. The new file has one cross-reference
/// table with an entry for each object, a `/Size` that counts them, and
/// the exact `/Length` of each stream, so a reader needs no repair scan.
/// An object that cannot be read becomes `null`.
///
/// # Errors
///
/// [`CosError::Limit`] when the new file passes
/// [`CosLimits::max_objects`] or [`CosLimits::max_output_len`], and the
/// errors of the source.
pub fn repair_document(doc: &CosDoc<'_>, out: &mut dyn Write) -> Result<()> {
    let source = Source::plain(0, doc);
    let mut copier = Copier::new(doc.limits(), Unreadable::Null, Destinations::Keep);
    let root = doc
        .root()
        .ok_or_else(|| CosError::malformed(0, "the trailer names no catalog dictionary"))?;
    let root = copier.enqueue(source, root)?;
    let info = copier.copy_info(source, doc.trailer().get(b"Info"))?;
    let first_id = doc.id().map(|(first, _)| first.clone());
    let trailer = Trailer {
        root,
        info,
        first_id,
    };
    copier.write(doc.version(), &trailer, Layout::Plain, out)?;
    Ok(())
}

struct Part<'a, 's> {
    doc: &'a CosDoc<'s>,
    tree: PageTree,
    picked: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outlines {
    Drop,
    Merge,
}

fn assemble(
    parts: &[Part<'_, '_>],
    limits: &CosLimits,
    outlines: Outlines,
    out: &mut dyn Write,
) -> Result<()> {
    let mut copier = Copier::new(limits, Unreadable::Error, Destinations::Rewrite);
    let catalog = copier.reserve()?;
    let pages_root = copier.reserve()?;
    let sources: Vec<Source<'_, '_>> = parts
        .iter()
        .enumerate()
        .map(|(index, part)| Source::plain(index, part.doc))
        .collect();
    let mut kids: Vec<(Source<'_, '_>, &Page, ObjRef)> = Vec::new();
    for (&source, part) in sources.iter().zip(parts) {
        if let Some(root) = part.doc.root() {
            copier.redirect(source, root, Object::Ref(catalog));
        }
        let tree = &part.tree;
        for node in tree.nodes.iter() {
            copier.redirect(source, node.r, Object::Null);
        }
        for page in &tree.pages {
            copier.map_page(source, page.r, None);
        }
        for page in part.picked.iter().filter_map(|&at| tree.pages.get(at)) {
            let to = copier.reserve()?;
            copier.map_page(source, page.r, Some(to));
            kids.push((source, page, to));
        }
        drop_omitted_annotations(&mut copier, source, part, limits)?;
    }
    if kids.is_empty() {
        return Err(CosError::Pages(PageRangeError::Empty));
    }
    let mut catalog_dict = Dict::new();
    catalog_dict.insert("Type", Object::Name(Name::from("Catalog")));
    catalog_dict.insert("Pages", Object::Ref(pages_root));
    structure::assemble(&mut copier, &sources, &mut catalog_dict, limits)?;
    let outline = match outlines {
        Outlines::Merge => Outline::plan(&mut copier, &sources, limits)?,
        Outlines::Drop => None,
    };
    for &(source, page, to) in &kids {
        let mut dict = page.materialized();
        dict.remove(b"Parent");
        copier.set_parent_key(source, page.r, &mut dict);
        let mut dict = copier.remap_dict(source, &dict)?;
        dict.insert("Parent", Object::Ref(pages_root));
        copier.put(to, &Object::Dict(dict))?;
    }
    let outline = outline
        .map(|outline| outline.write(&mut copier))
        .transpose()?;
    let count = kids.len() as i64;
    let kids = kids.into_iter().map(|(_, _, to)| Object::Ref(to)).collect();
    let mut pages_dict = Dict::new();
    pages_dict.insert("Type", Object::Name(Name::from("Pages")));
    pages_dict.insert("Kids", Object::Array(kids));
    pages_dict.insert("Count", Object::Int(count));
    copier.put(pages_root, &Object::Dict(pages_dict))?;
    let info = match sources.first() {
        Some(&source) => copier.copy_info(source, source.doc.trailer().get(b"Info"))?,
        None => None,
    };
    let form = acro_form(&mut copier, &sources)?;
    let layers = optional_content(&mut copier, &sources, limits)?;
    if let Some(outline) = outline {
        catalog_dict.insert("Outlines", Object::Ref(outline));
    }
    if let Some(form) = form {
        catalog_dict.insert("AcroForm", form);
    }
    if let Some(layers) = layers {
        catalog_dict.insert("OCProperties", layers);
    }
    copier.put(catalog, &Object::Dict(catalog_dict))?;
    let mut version = Version { major: 1, minor: 0 };
    for part in parts {
        version = version.max(version_of(part.doc)?);
    }
    let trailer = Trailer {
        root: catalog,
        info,
        first_id: None,
    };
    copier.write(version, &trailer, Layout::Plain, out)?;
    Ok(())
}

/// The `/P` entry of an annotation is optional, and many files have widgets
/// with no `/P`. So the `/Annots` arrays of the pages are the record of the
/// page of each annotation (ISO 32000-1, Table 30 and Table 164).
fn drop_omitted_annotations<'a, 's>(
    copier: &mut Copier<'a, 's>,
    source: Source<'a, 's>,
    part: &Part<'a, 's>,
    limits: &CosLimits,
) -> Result<()> {
    if part.picked.len() == part.tree.pages.len() {
        return Ok(());
    }
    let picked: BTreeSet<usize> = part.picked.iter().copied().collect();
    let mut kept = BTreeSet::new();
    let mut omitted = BTreeSet::new();
    for (at, page) in part.tree.pages.iter().enumerate() {
        limits.check()?;
        let owners = if picked.contains(&at) {
            &mut kept
        } else {
            &mut omitted
        };
        if let Some(Object::Array(annots)) = resolve_readable(part.doc, page.dict.get(b"Annots"))? {
            owners.extend(annots.iter().filter_map(Object::as_reference));
        }
    }
    for &annot in omitted.difference(&kept) {
        copier.drop_annotation(source, annot);
    }
    Ok(())
}

fn version_of(doc: &CosDoc<'_>) -> Result<Version> {
    let catalog = doc.catalog()?;
    let declared = catalog.get_name(b"Version").and_then(|name| {
        let text = std::str::from_utf8(name.as_bytes()).ok()?;
        let (major, minor) = text.split_once('.')?;
        Some(Version {
            major: major.parse().ok()?,
            minor: minor.parse().ok()?,
        })
    });
    Ok(declared.map_or(doc.version(), |declared| declared.max(doc.version())))
}
