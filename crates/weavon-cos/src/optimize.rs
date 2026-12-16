use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;

use weavon_core::shared::Sha256Hasher;

use crate::content::{self, Item};
use crate::cursor::read_range;
use crate::doc::CosDoc;
use crate::error::{CosError, Result, skip_damage};
use crate::filters::flate_encode;
use crate::forms::{FieldTree, has_signature, strip_signatures};
use crate::object::{Dict, Name, ObjRef, Object};
use crate::output::Layout;
use crate::overlay::{Data, Node, Overlay, Rewrite, Stream, collect_refs};
use crate::page_edit::{content_refs, join_content};
use crate::serialize::write_object;
use crate::xref::XrefEntry;

/// What [`optimize_pdf`] removes beyond the objects that the catalog does
/// not reach.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct OptimizeOptions {
    /// Removes the document information dictionary, the `/Metadata`
    /// streams and the `/PieceInfo` data of the catalog and of each
    /// object.
    pub strip_metadata: bool,
    /// Removes the resources that no content stream of a page names.
    pub remove_unused_resources: bool,
    /// Removes each signature and the `/Perms` of the catalog. A new file
    /// breaks each signature of the source, so without this option an
    /// optimize refuses a signed or certified document.
    pub strip_signatures: bool,
}

/// The counts of one [`optimize_pdf`] run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct OptimizeStats {
    /// The objects in use in the cross-reference index of the source.
    pub objects_before: u64,
    /// The objects of the new file, with its object streams and its
    /// cross-reference stream.
    pub objects_after: u64,
    /// The length of the source.
    pub bytes_before: u64,
    /// The length of the new file.
    pub bytes_after: u64,
    /// The objects that became a reference to an equal object.
    pub deduped_objects: u64,
    /// The streams with no filter that Flate made smaller.
    pub compressed_streams: u64,
}

const NEVER_MERGED_TYPES: [&[u8]; 13] = [
    b"Catalog",
    b"Pages",
    b"Page",
    b"Annot",
    b"StructTreeRoot",
    b"StructElem",
    b"OBJR",
    b"MCR",
    b"Outlines",
    b"OCG",
    b"Sig",
    b"Thread",
    b"Bead",
];

const NEVER_MERGED_KEYS: [&[u8]; 4] = [b"Parent", b"Kids", b"P", b"FT"];

/// The color spaces that a page uses with no name in its content (ISO
/// 32000-1, 8.6.5.6).
const DEFAULT_COLOR_SPACES: [&[u8]; 3] = [b"DefaultGray", b"DefaultRGB", b"DefaultCMYK"];

const CHUNK: usize = 1 << 20;

/// The resource categories that a content stream names (ISO 32000-1,
/// Table 33).
const CATEGORIES: [&[u8]; 7] = [
    b"Font",
    b"XObject",
    b"ExtGState",
    b"ColorSpace",
    b"Pattern",
    b"Shading",
    b"Properties",
];

/// Writes a new file with the objects of `doc` that the catalog reaches,
/// and returns the counts. The new file has one revision, so it keeps no
/// earlier revision of an object.
///
/// Two objects with the same SHA-256 digest of their syntax, whose
/// references go to equal objects, become one object. Pages,
/// annotations, form fields, outline items and other objects with an
/// identity never become one. A stream with no filter gets
/// `/FlateDecode` when that makes it smaller. Image data with a DCT, JPX,
/// JBIG2 or CCITT filter and XMP metadata do not change.
///
/// # Errors
///
/// [`CosError::Invalid`] for a signed or certified document without
/// [`OptimizeOptions::strip_signatures`], with no output.
/// [`CosError::Limit`] when the new file passes
/// [`CosLimits::max_objects`](crate::CosLimits::max_objects) or
/// [`CosLimits::max_output_len`](crate::CosLimits::max_output_len), or when
/// the content streams of a page pass
/// [`CosLimits::max_decoded_len`](crate::CosLimits::max_decoded_len)
/// together, with no output. The errors of a read of an object that the
/// catalog reaches.
pub fn optimize_pdf(
    doc: &CosDoc<'_>,
    options: &OptimizeOptions,
    out: &mut dyn Write,
) -> Result<OptimizeStats> {
    let mut overlay = Overlay::new(doc);
    if options.strip_signatures {
        strip_signatures(&mut overlay)?;
    } else if has_signature(&overlay, FieldTree::read(&overlay)?.as_ref())? {
        return Err(CosError::Invalid(
            "an optimize breaks the signature of the document",
        ));
    }
    if options.strip_metadata {
        strip_metadata(&mut overlay)?;
    }
    if options.remove_unused_resources {
        remove_unused_resources(&mut overlay)?;
    }
    let reachable = overlay.reachable()?;
    let redirects = equal_objects(&overlay, &reachable)?;
    let mut compressed_streams = 0;
    for &r in reachable.iter().filter(|r| !redirects.contains_key(r)) {
        overlay.limits().check()?;
        if let Node::Stream(stream) = overlay.get(r)?
            && let Some(smaller) = compress(&overlay, &stream)?
        {
            overlay.set(r, Node::Stream(smaller));
            compressed_streams += 1;
        }
    }
    let deduped_objects = redirects.len() as u64;
    let rewrite = Rewrite {
        layout: Layout::Packed,
        redirects,
        keep_id: true,
    };
    let written = overlay.write_rewrite(&rewrite, out)?;
    let objects_before = doc
        .index()
        .values()
        .filter(|entry| {
            matches!(
                entry,
                XrefEntry::InUse { .. } | XrefEntry::Compressed { .. }
            )
        })
        .count() as u64;
    Ok(OptimizeStats {
        objects_before,
        objects_after: written.objects,
        bytes_before: doc.source().len(),
        bytes_after: written.bytes,
        deduped_objects,
        compressed_streams,
    })
}

fn strip_metadata(overlay: &mut Overlay<'_, '_>) -> Result<()> {
    overlay.set_info(None);
    for r in overlay.reachable()? {
        overlay.limits().check()?;
        let node = overlay.get(r)?;
        let Some(dict) = node.dict() else {
            continue;
        };
        if dict.get(b"Metadata").is_none() && dict.get(b"PieceInfo").is_none() {
            continue;
        }
        let mut dict = dict.clone();
        dict.remove(b"Metadata");
        dict.remove(b"PieceInfo");
        overlay.set(
            r,
            match node {
                Node::Object(_) => Node::Object(Object::Dict(dict)),
                Node::Stream(stream) => Node::Stream(Stream { dict, ..stream }),
            },
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    Shared(ObjRef),
    Direct(ObjRef),
}

enum Used {
    All,
    Names(BTreeSet<(Vec<u8>, Vec<u8>)>),
}

fn remove_unused_resources(overlay: &mut Overlay<'_, '_>) -> Result<()> {
    let mut owners: BTreeMap<Owner, (Dict, Used)> = BTreeMap::new();
    for page in overlay.doc().pages()? {
        overlay.limits().check()?;
        let Some(value) = page.get(b"Resources") else {
            continue;
        };
        let owner = match value {
            Object::Ref(r) => Owner::Shared(*r),
            _ => Owner::Direct(page.r),
        };
        let Some(resources) = overlay.dict(Some(value))? else {
            continue;
        };
        let used = used_names(overlay, page.dict.get(b"Contents"))?;
        let entry = owners
            .entry(owner)
            .or_insert((resources, Used::Names(BTreeSet::new())));
        if let (Used::Names(all), Used::Names(used)) = (&mut entry.1, &used) {
            all.extend(used.iter().cloned());
        } else {
            entry.1 = Used::All;
        }
    }
    let only_pages = shared_by_pages_only(overlay, &owners)?;
    for (owner, (resources, used)) in owners {
        let Used::Names(used) = used else {
            continue;
        };
        let mut pruned = resources.clone();
        for category in CATEGORIES {
            let Some(named) = overlay.dict(resources.get(category))? else {
                continue;
            };
            let mut kept = Dict::new();
            for (name, value) in named.iter() {
                let implicit =
                    category == b"ColorSpace" && DEFAULT_COLOR_SPACES.contains(&name.as_bytes());
                if implicit || used.contains(&(category.to_vec(), name.as_bytes().to_vec())) {
                    kept.insert(name.clone(), value.clone());
                }
            }
            if kept.is_empty() {
                pruned.remove(category);
            } else if kept.len() < named.len() {
                pruned.insert(Name::new(category), Object::Dict(kept));
            }
        }
        if pruned == resources {
            continue;
        }
        match owner {
            Owner::Shared(r) if only_pages.contains(&r) => {
                overlay.set_object(r, Object::Dict(pruned))
            }
            Owner::Shared(_) => {}
            Owner::Direct(page) => {
                let mut dict = overlay.dict(Some(&Object::Ref(page)))?.unwrap_or_default();
                dict.insert("Resources", Object::Dict(pruned));
                overlay.set_object(page, Object::Dict(dict));
            }
        }
    }
    Ok(())
}

fn shared_by_pages_only(
    overlay: &Overlay<'_, '_>,
    owners: &BTreeMap<Owner, (Dict, Used)>,
) -> Result<BTreeSet<ObjRef>> {
    let mut shared: BTreeSet<ObjRef> = owners
        .keys()
        .filter_map(|owner| match owner {
            Owner::Shared(r) => Some(*r),
            Owner::Direct(_) => None,
        })
        .collect();
    let mut refs = Vec::new();
    for r in overlay.reachable()? {
        overlay.limits().check()?;
        let node = overlay.get(r)?;
        let Some(dict) = node.dict() else {
            if let Node::Object(object) = &node {
                refs.clear();
                collect_refs(object, &mut refs);
                shared.retain(|owner| !refs.contains(owner));
            }
            continue;
        };
        let in_tree = dict.has_name(b"Type", b"Page") || dict.has_name(b"Type", b"Pages");
        for (key, value) in dict.iter() {
            if in_tree && key.as_bytes() == b"Resources" && matches!(value, Object::Ref(_)) {
                continue;
            }
            refs.clear();
            collect_refs(value, &mut refs);
            shared.retain(|owner| !refs.contains(owner));
        }
    }
    Ok(shared)
}

fn used_names(overlay: &Overlay<'_, '_>, contents: Option<&Object>) -> Result<Used> {
    let mut data = Vec::new();
    for r in content_refs(overlay, contents)? {
        overlay.limits().check()?;
        let Some((_, stream)) = overlay.stream(Some(&Object::Ref(r)))? else {
            return Ok(Used::All);
        };
        let Some(part) = skip_damage(overlay.decode(&stream))? else {
            return Ok(Used::All);
        };
        join_content(&mut data, &part, overlay.limits())?;
    }
    let Some(items) = skip_damage(content::parse(&data, overlay.limits()))? else {
        return Ok(Used::All);
    };
    let mut used = BTreeSet::new();
    for item in &items {
        let (category, name): (&[u8], Option<&Object>) = match item {
            Item::Op { operands, operator } => match operator.as_slice() {
                b"Tf" => (b"Font", operands.first()),
                b"Do" => (b"XObject", operands.first()),
                b"gs" => (b"ExtGState", operands.first()),
                b"cs" | b"CS" => (b"ColorSpace", operands.first()),
                b"scn" | b"SCN" => (b"Pattern", operands.last()),
                b"sh" => (b"Shading", operands.first()),
                b"BDC" | b"DP" => (b"Properties", operands.get(1)),
                _ => continue,
            },
            Item::Image { dict, .. } => (
                b"ColorSpace",
                dict.get(b"CS").or_else(|| dict.get(b"ColorSpace")),
            ),
        };
        if let Some(Object::Name(name)) = name {
            used.insert((category.to_vec(), name.as_bytes().to_vec()));
        }
    }
    Ok(Used::Names(used))
}

fn equal_objects(
    overlay: &Overlay<'_, '_>,
    reachable: &BTreeSet<ObjRef>,
) -> Result<BTreeMap<ObjRef, ObjRef>> {
    let root = overlay.root()?;
    let info = match overlay.info() {
        Some(Object::Ref(r)) => Some(*r),
        _ => None,
    };
    let mut digests: HashMap<[u8; 32], u32> = HashMap::new();
    let mut nodes: Vec<(ObjRef, u32, Vec<ObjRef>)> = Vec::with_capacity(reachable.len());
    for &r in reachable {
        overlay.limits().check()?;
        let node = overlay.get(r)?;
        let mut children = Vec::new();
        let unique = r == root || Some(r) == info || node.dict().is_some_and(never_merged);
        let digest = masked_digest(overlay, &node, &mut children)?;
        let next = digests.len() as u32;
        let class = if unique {
            digests.insert(digest_of_ref(r), next);
            next
        } else {
            *digests.entry(digest).or_insert(next)
        };
        nodes.push((r, class, children));
    }
    let classes = split_by_children(overlay, &nodes, digests.len())?;
    let mut first: HashMap<u32, ObjRef> = HashMap::new();
    let mut redirects = BTreeMap::new();
    for &r in reachable {
        let class = classes[&r];
        match first.get(&class) {
            Some(&to) => {
                redirects.insert(r, to);
            }
            None => {
                first.insert(class, r);
            }
        }
    }
    Ok(redirects)
}

fn split_by_children(
    overlay: &Overlay<'_, '_>,
    nodes: &[(ObjRef, u32, Vec<ObjRef>)],
    mut count: usize,
) -> Result<HashMap<ObjRef, u32>> {
    let mut classes: HashMap<ObjRef, u32> =
        nodes.iter().map(|(r, class, _)| (*r, *class)).collect();
    loop {
        overlay.limits().check()?;
        let mut signatures: HashMap<(u32, Vec<u32>), u32> = HashMap::new();
        let mut next = HashMap::with_capacity(classes.len());
        for (r, _, children) in nodes {
            let signature = (
                classes[r],
                children
                    .iter()
                    .map(|child| classes.get(child).copied().unwrap_or(u32::MAX))
                    .collect(),
            );
            let fresh = signatures.len() as u32;
            next.insert(*r, *signatures.entry(signature).or_insert(fresh));
        }
        classes = next;
        if signatures.len() == count {
            return Ok(classes);
        }
        count = signatures.len();
    }
}

fn never_merged(dict: &Dict) -> bool {
    NEVER_MERGED_TYPES
        .iter()
        .any(|kind| dict.has_name(b"Type", kind))
        || NEVER_MERGED_KEYS.iter().any(|key| dict.get(key).is_some())
        || (dict.get(b"Rect").is_some() && dict.get(b"Subtype").is_some())
}

fn digest_of_ref(r: ObjRef) -> [u8; 32] {
    let mut hasher = Sha256Hasher::new();
    hasher.update(b"identity");
    hasher.update(&r.num.to_be_bytes());
    hasher.update(&r.generation.to_be_bytes());
    hasher.finish()
}

fn masked_digest(
    overlay: &Overlay<'_, '_>,
    node: &Node,
    children: &mut Vec<ObjRef>,
) -> Result<[u8; 32]> {
    let mut hasher = Sha256Hasher::new();
    let mut bytes = Vec::new();
    match node {
        Node::Object(object) => {
            hasher.update(b"object ");
            write_object(&marked(object, children), &mut bytes);
            hasher.update(&bytes);
        }
        Node::Stream(stream) => {
            let mut dict = stream.dict.clone();
            dict.remove(b"Length");
            hasher.update(b"stream ");
            write_object(&marked(&Object::Dict(dict), children), &mut bytes);
            hasher.update(&bytes);
            hasher.update(b" data ");
            match &stream.data {
                Data::Source { offset, len } => {
                    let mut at = 0;
                    while at < *len {
                        overlay.limits().check()?;
                        let part = (*len - at).min(CHUNK as u64) as usize;
                        hasher.update(&read_range(overlay.doc().source(), offset + at, part)?);
                        at += part as u64;
                    }
                }
                Data::Owned(data) => hasher.update(data),
            }
        }
    }
    Ok(hasher.finish())
}

fn marked(object: &Object, children: &mut Vec<ObjRef>) -> Object {
    match object {
        Object::Ref(r) => {
            children.push(*r);
            Object::Ref(ObjRef::new(0, 0))
        }
        Object::Array(items) => {
            Object::Array(items.iter().map(|item| marked(item, children)).collect())
        }
        Object::Dict(dict) => {
            let mut out = Dict::new();
            for (key, value) in dict.iter() {
                out.insert(key.clone(), marked(value, children));
            }
            Object::Dict(out)
        }
        other => other.clone(),
    }
}

fn compress(overlay: &Overlay<'_, '_>, stream: &Stream) -> Result<Option<Stream>> {
    let filtered = stream
        .dict
        .get(b"Filter")
        .is_some_and(|filter| !is_empty_array(filter));
    let metadata = stream.dict.has_name(b"Type", b"Metadata");
    let length = match &stream.data {
        Data::Source { len, .. } => *len,
        Data::Owned(data) => data.len() as u64,
    };
    if filtered || metadata || length > overlay.limits().max_decoded_len {
        return Ok(None);
    }
    let raw = overlay.raw(stream)?;
    let encoded = flate_encode(&raw)?;
    const FILTER_ENTRY: usize = b" /Filter /FlateDecode".len();
    if encoded.len() + FILTER_ENTRY >= raw.len() {
        return Ok(None);
    }
    let mut dict = stream.dict.clone();
    dict.insert("Filter", Object::Name(Name::from("FlateDecode")));
    dict.remove(b"DecodeParms");
    Ok(Some(Stream::owned(dict, encoded)))
}

fn is_empty_array(filter: &Object) -> bool {
    filter.as_array().is_some_and(<[Object]>::is_empty)
}
