use std::collections::{BTreeMap, BTreeSet};

use weavon_core::byte_source::ByteSource;

use crate::content::{self, Item};
use crate::cursor::read_range;
use crate::doc::CosDoc;
use crate::encoding::BaseEncoding;
use crate::error::{CosError, Result, skip_damage};
use crate::geometry::{Bounds, Matrix};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Indirect, ObjRef, Object, StreamRef};
use crate::objstm::ObjStm;
use crate::overlay::{Overlay, collect_refs};
use crate::page_edit::{content_refs, join_content};
use crate::redact::pattern::{self, Pattern};
use crate::redact::walk::{Fonts, Glyph, Mark, reading_order, walk};
use crate::redact::{RedactTarget, is_image};
use crate::repair;
use crate::text;
use crate::xref::XrefEntry;

/// The result of [`verify_redaction`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RedactionReport {
    /// `true` when the check found no target of the list and read each
    /// object and stream that it had to read. A region checks page geometry.
    /// Only a text target triggers a search across all revisions.
    pub clean: bool,
    /// Each place that holds a target of the list. For each text, the
    /// list keeps a fixed number of [`LeakPlace::Bytes`] places, the first
    /// in the file.
    pub leaks: Vec<RedactionLeak>,
    /// The objects that the check cannot read, so a target of the list
    /// can hide in them. These are objects that do not parse, streams that
    /// are not image data and that the check cannot decode, content that
    /// does not parse, and form XObjects past
    /// [`CosLimits::max_depth`](crate::CosLimits::max_depth). A stream with
    /// a reference in its `/Filter` or `/DecodeParms` is also here when it
    /// is of an earlier revision. A stream with such a reference, or with a
    /// reference as its `/Length`, is also here when the newest trailer does
    /// not reach it.
    pub unchecked: Vec<ObjRef>,
}

/// One place that holds a target of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RedactionLeak {
    /// The index of the target in the list.
    pub target: usize,
    /// Where the target is.
    pub place: LeakPlace,
}

/// Where [`verify_redaction`] found a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum LeakPlace {
    /// The bytes of the file at this offset, as UTF-8, PDFDocEncoding,
    /// UTF-16BE or hexadecimal digits.
    Bytes {
        /// The offset of the first byte.
        offset: u64,
    },
    /// A string of an object, in any revision or object stream.
    Object(ObjRef),
    /// The decoded data of a stream, in any revision.
    Stream(ObjRef),
    /// The text that a page shows, with its forms and its annotations.
    PageText {
        /// The 1-based number of the page.
        page: usize,
    },
    /// The area of a [`RedactTarget::Region`]: a glyph, an image, a
    /// shading or an annotation of the page that the rectangle overlaps.
    Area {
        /// The 1-based number of the page.
        page: usize,
    },
}

const CHUNK: usize = 1 << 20;

const MAX_OFFSETS: usize = 32;

/// Looks for each target of `targets` in the file of `source`.
///
/// For a text target, the check reads the bytes of the file, the strings
/// of each object of each revision and of each object stream, the decoded
/// data of each stream, and the text of each page with its form XObjects
/// and its annotation appearances. It finds the text in any case, also
/// when the target does not ignore the case. A match of a text in a string
/// or in the text of a page skips whitespace. A pattern that is also PDF
/// syntax, such as `Page`, matches the syntax.
///
/// For a region target, the check reads the content of the page with its
/// form XObjects, and finds each glyph, image, shading and annotation that
/// the rectangle overlaps, as [`redact_pdf`](crate::redact_pdf) does. A
/// glyph that a clip hides counts, and so does a glyph with no finite box.
/// The check does not take paths. It takes the glyphs of a
/// [`RedactOptions::label`](crate::RedactOptions::label).
///
/// # Errors
///
/// [`CosError::Invalid`] for a text target with no character other than
/// whitespace and for a region on a page that the document does not have,
/// [`CosError::Limit`] when the file has more object headers than
/// [`CosLimits::max_objects`] or when the content streams of a page pass
/// [`CosLimits::max_decoded_len`] together, the errors of
/// [`CosDoc::open`], and [`CosError::Cancelled`] or [`CosError::Timeout`]
/// from the limits.
pub fn verify_redaction(
    source: &dyn ByteSource,
    targets: &[RedactTarget],
    limits: CosLimits,
) -> Result<RedactionReport> {
    let mut compiled = Vec::new();
    let mut texts = Vec::new();
    let mut forms = Vec::new();
    let mut areas: BTreeMap<usize, Vec<(usize, Bounds)>> = BTreeMap::new();
    for (index, target) in targets.iter().enumerate() {
        match target {
            RedactTarget::Text { text, .. } => {
                compiled.push(Pattern::new(text, true).ok_or(CosError::Invalid(
                    "a text target has no character other than whitespace",
                ))?);
                forms.push(needles(text));
                texts.push(index);
            }
            RedactTarget::Region { page, rect } => {
                areas
                    .entry(*page)
                    .or_default()
                    .push((index, Bounds::of_rect(*rect)));
            }
        }
    }
    let mut check = Check {
        patterns: &compiled,
        texts,
        areas,
        leaks: BTreeSet::new(),
        unchecked: BTreeSet::new(),
        reachable: None,
        fonts: Fonts::default(),
        page: 0,
    };
    let doc = CosDoc::open(source, limits)?;
    if !compiled.is_empty() {
        check.bytes(source, &forms, doc.limits())?;
        let mut headers = Vec::new();
        repair::headers_and_trailer(source, doc.limits(), |r, offset| {
            if headers.len() >= doc.limits().max_objects as usize {
                return Err(CosError::Limit(Limit::Objects));
            }
            headers.push((r, offset));
            Ok(())
        })?;
        for (r, offset) in headers {
            match skip_damage(doc.object_at(offset))? {
                Some((r, Indirect::Object(object))) => check.object(r, &object),
                Some((r, Indirect::Stream(stream))) => check.stream(&doc, r, offset, &stream)?,
                None => {
                    check.unchecked.insert(r);
                }
            }
        }
    }
    check.pages(&doc)?;
    let leaks: Vec<RedactionLeak> = check.leaks.into_iter().collect();
    let unchecked: Vec<ObjRef> = check.unchecked.into_iter().collect();
    Ok(RedactionReport {
        clean: leaks.is_empty() && unchecked.is_empty(),
        leaks,
        unchecked,
    })
}

fn needles(text: &str) -> Vec<Vec<u8>> {
    let mut forms = BTreeSet::new();
    for case in [text.to_owned(), text.to_lowercase(), text.to_uppercase()] {
        let utf8 = case.as_bytes().to_vec();
        let pdf_doc: Option<Vec<u8>> = case
            .chars()
            .map(|c| BaseEncoding::PdfDoc.encode(c))
            .collect();
        let utf16: Vec<u8> = case.encode_utf16().flat_map(u16::to_be_bytes).collect();
        for form in [Some(utf8), pdf_doc, Some(utf16)].into_iter().flatten() {
            let hex: Vec<u8> = form
                .iter()
                .flat_map(|byte| format!("{byte:02x}").into_bytes())
                .collect();
            forms.insert(hex);
            forms.insert(form);
        }
    }
    forms
        .into_iter()
        .map(|form| form.to_ascii_lowercase())
        .collect()
}

#[derive(Default)]
struct Shown {
    glyphs: Vec<Glyph>,
    painted: Vec<Bounds>,
}

struct Check<'p> {
    patterns: &'p [Pattern],
    texts: Vec<usize>,
    areas: BTreeMap<usize, Vec<(usize, Bounds)>>,
    leaks: BTreeSet<RedactionLeak>,
    unchecked: BTreeSet<ObjRef>,
    reachable: Option<BTreeSet<ObjRef>>,
    fonts: Fonts,
    page: usize,
}

impl Check<'_> {
    fn leak(&mut self, pattern: usize, place: LeakPlace) -> bool {
        let target = self.texts[pattern];
        self.leaks.insert(RedactionLeak { target, place })
    }

    fn bytes(
        &mut self,
        source: &dyn ByteSource,
        needles: &[Vec<Vec<u8>>],
        limits: &CosLimits,
    ) -> Result<()> {
        let longest = needles.iter().flatten().map(Vec::len).max().unwrap_or(1);
        let mut offsets = vec![0; needles.len()];
        let mut at = 0u64;
        let mut window: Vec<u8> = Vec::new();
        let mut base = 0u64;
        while at < source.len() {
            limits.check()?;
            let chunk = read_range(source, at, CHUNK)?;
            if chunk.is_empty() {
                break;
            }
            at += chunk.len() as u64;
            window.extend(chunk.iter().map(u8::to_ascii_lowercase));
            for (pattern, forms) in needles.iter().enumerate() {
                for needle in forms {
                    for found in find_all(&window, needle) {
                        if offsets[pattern] == MAX_OFFSETS {
                            break;
                        }
                        let place = LeakPlace::Bytes {
                            offset: base + found as u64,
                        };
                        if self.leak(pattern, place) {
                            offsets[pattern] += 1;
                        }
                    }
                }
            }
            let keep = window.len().min(longest.saturating_sub(1));
            base += (window.len() - keep) as u64;
            window.drain(..window.len() - keep);
        }
        Ok(())
    }

    fn object(&mut self, r: ObjRef, object: &Object) {
        for (index, pattern) in self.patterns.iter().enumerate() {
            if holds_string(pattern, object) {
                self.leak(index, LeakPlace::Object(r));
            }
        }
    }

    fn stream(
        &mut self,
        doc: &CosDoc<'_>,
        r: ObjRef,
        offset: u64,
        stream: &StreamRef,
    ) -> Result<()> {
        self.object(r, &Object::Dict(stream.dict.clone()));
        let mut refs = Vec::new();
        for key in [&b"Filter"[..], b"DecodeParms"] {
            if let Some(value) = stream.dict.get(key) {
                collect_refs(value, &mut refs);
            }
        }
        let current = doc.is_current(r, offset);
        let length = current && matches!(stream.dict.get(b"Length"), Some(Object::Ref(_)));
        if (!refs.is_empty() || length) && !(current && self.reachable(doc)?.contains(&r)) {
            self.unchecked.insert(r);
            return Ok(());
        }
        let data = match doc.decode_stream(stream) {
            Ok(data) => data,
            Err(error @ (CosError::Cancelled | CosError::Timeout | CosError::Io(_))) => {
                return Err(error);
            }
            Err(_) => {
                if !is_image(&stream.dict) {
                    self.unchecked.insert(r);
                }
                return Ok(());
            }
        };
        for (index, pattern) in self.patterns.iter().enumerate() {
            if pattern::in_bytes(pattern, &data) {
                self.leak(index, LeakPlace::Stream(r));
            }
        }
        if stream.dict.has_name(b"Type", b"ObjStm") {
            let Some(objstm) = skip_damage(ObjStm::parse(
                data,
                &stream.dict,
                stream.data_offset,
                doc.limits(),
            ))?
            else {
                self.unchecked.insert(r);
                return Ok(());
            };
            for (index, (num, _)) in (0u32..).zip(&objstm.objects) {
                let r = ObjRef::new(*num, 0);
                match skip_damage(objstm.get(*num, index, doc.limits()))? {
                    Some(object) => self.object(r, &object),
                    None => {
                        self.unchecked.insert(r);
                    }
                }
            }
        }
        Ok(())
    }

    fn reachable(&mut self, doc: &CosDoc<'_>) -> Result<&BTreeSet<ObjRef>> {
        if self.reachable.is_none() {
            let mut found = skip_damage(Overlay::new(doc).reachable())?.unwrap_or_default();
            let holders: Vec<ObjRef> = found
                .iter()
                .filter_map(|r| match doc.xref_entry(r.num) {
                    Some(XrefEntry::Compressed { stream, .. }) => Some(ObjRef::new(stream, 0)),
                    _ => None,
                })
                .collect();
            found.extend(holders);
            self.reachable = Some(found);
        }
        Ok(self.reachable.get_or_insert_default())
    }

    fn pages(&mut self, doc: &CosDoc<'_>) -> Result<()> {
        let overlay = Overlay::new(doc);
        let pages = doc.pages()?;
        if self
            .areas
            .keys()
            .any(|page| !(1..=pages.len()).contains(page))
        {
            return Err(CosError::Invalid(
                "a region is on a page that the document does not have",
            ));
        }
        for (index, page) in pages.iter().enumerate() {
            self.page = index + 1;
            let areas = self.areas.remove(&self.page).unwrap_or_default();
            let resources = overlay.dict(page.get(b"Resources"))?.unwrap_or_default();
            let refs = content_refs(&overlay, page.dict.get(b"Contents"))?;
            let mut data = Vec::new();
            for &r in &refs {
                let stream = overlay.stream(Some(&Object::Ref(r)))?;
                let part = stream
                    .map(|(_, stream)| skip_damage(overlay.decode(&stream)))
                    .transpose()?
                    .flatten()
                    .unwrap_or_else(|| {
                        self.unchecked.insert(r);
                        Vec::new()
                    });
                join_content(&mut data, &part, doc.limits())?;
            }
            let shown = self.glyphs(
                &overlay,
                &data,
                &refs,
                &resources,
                Matrix::IDENTITY,
                &mut Vec::new(),
            )?;
            self.page_text(&shown.glyphs);
            let glyphs = shown.glyphs.iter().map(|glyph| glyph.bounds);
            self.area_leaks(&areas, shown.painted.iter().copied().chain(glyphs));
            for annot in overlay.array(page.dict.get(b"Annots"))?.unwrap_or_default() {
                let dict = overlay.dict(Some(&annot))?.unwrap_or_default();
                if let Some(rect) = overlay
                    .array(dict.get(b"Rect"))?
                    .and_then(|rect| Bounds::from_objects(&rect))
                {
                    self.area_leaks(&areas, [rect]);
                }
                for (_, value) in overlay.dict(dict.get(b"AP"))?.unwrap_or_default().iter() {
                    let mut streams = Vec::new();
                    match overlay.stream(Some(value))? {
                        Some(found) => streams.push(found),
                        None => {
                            for (_, state) in overlay.dict(Some(value))?.unwrap_or_default().iter()
                            {
                                streams.extend(overlay.stream(Some(state))?);
                            }
                        }
                    }
                    for (r, stream) in streams {
                        let Some(data) = skip_damage(overlay.decode(&stream))? else {
                            self.unchecked.insert(r);
                            continue;
                        };
                        let resources = overlay
                            .dict(stream.dict.get(b"Resources"))?
                            .unwrap_or_default();
                        let shown = self.glyphs(
                            &overlay,
                            &data,
                            &[r],
                            &resources,
                            Matrix::IDENTITY,
                            &mut vec![r],
                        )?;
                        self.page_text(&shown.glyphs);
                    }
                }
            }
        }
        Ok(())
    }

    fn area_leaks(&mut self, areas: &[(usize, Bounds)], marks: impl IntoIterator<Item = Bounds>) {
        let page = self.page;
        for bounds in marks {
            for &(target, area) in areas {
                if !bounds.is_finite() || area.overlaps(bounds) {
                    let place = LeakPlace::Area { page };
                    self.leaks.insert(RedactionLeak { target, place });
                }
            }
        }
    }

    fn page_text(&mut self, glyphs: &[Glyph]) {
        let page = self.page;
        let order = reading_order(glyphs);
        for (index, pattern) in self.patterns.iter().enumerate() {
            let one = std::slice::from_ref(pattern);
            let in_order =
                !pattern::find(one, glyphs.iter().map(|glyph| glyph.text.as_str())).is_empty();
            let read =
                !pattern::find(one, order.iter().map(|&at| glyphs[at].text.as_str())).is_empty();
            if in_order || read {
                self.leak(index, LeakPlace::PageText { page });
            }
        }
    }

    fn glyphs(
        &mut self,
        overlay: &Overlay<'_, '_>,
        data: &[u8],
        owners: &[ObjRef],
        resources: &Dict,
        ctm: Matrix,
        stack: &mut Vec<ObjRef>,
    ) -> Result<Shown> {
        let Some(items) = skip_damage(content::parse(data, overlay.limits()))? else {
            self.unchecked.extend(owners);
            return Ok(Shown::default());
        };
        self.marked_content(&items);
        let found = walk(overlay, &items, resources, ctm, &mut self.fonts)?;
        let mut painted: Vec<Bounds> = found
            .marks
            .values()
            .filter_map(|mark| match mark {
                Mark::Image(bounds) | Mark::Shading { clip: bounds } => Some(*bounds),
                _ => None,
            })
            .collect();
        let mut out = Vec::with_capacity(found.glyphs.len());
        let mut glyphs = found.glyphs.into_iter().peekable();
        for (&index, mark) in &found.marks {
            let Mark::Form { r, ctm, .. } = mark else {
                continue;
            };
            while glyphs.peek().is_some_and(|glyph| glyph.item < index) {
                out.extend(glyphs.next());
            }
            if stack.contains(r) {
                continue;
            }
            if stack.len() >= overlay.limits().max_depth {
                self.unchecked.insert(*r);
                continue;
            }
            let Some((_, stream)) = overlay.stream(Some(&Object::Ref(*r)))? else {
                continue;
            };
            let Some(form) = skip_damage(overlay.decode(&stream))? else {
                self.unchecked.insert(*r);
                continue;
            };
            let own = overlay
                .dict(stream.dict.get(b"Resources"))?
                .unwrap_or_else(|| resources.clone());
            stack.push(*r);
            let inner = self.glyphs(overlay, &form, &[*r], &own, *ctm, stack)?;
            stack.pop();
            out.extend(inner.glyphs);
            painted.extend(inner.painted);
        }
        out.extend(glyphs);
        Ok(Shown {
            glyphs: out,
            painted,
        })
    }

    fn marked_content(&mut self, items: &[Item]) {
        for item in items {
            let Item::Op { operator, operands } = item else {
                continue;
            };
            let Some(properties @ Object::Dict(_)) = operands.get(1) else {
                continue;
            };
            if !matches!(operator.as_slice(), b"BDC" | b"DP") {
                continue;
            }
            for (index, pattern) in self.patterns.iter().enumerate() {
                if holds_string(pattern, properties) {
                    let page = self.page;
                    self.leak(index, LeakPlace::PageText { page });
                }
            }
        }
    }
}

fn holds_string(pattern: &Pattern, object: &Object) -> bool {
    match object {
        Object::String(string) => {
            pattern::contains(pattern, &text::decode(&string.bytes))
                || pattern::in_bytes(pattern, &string.bytes)
        }
        Object::Array(items) => items.iter().any(|item| holds_string(pattern, item)),
        Object::Dict(dict) => dict.iter().any(|(_, value)| holds_string(pattern, value)),
        _ => false,
    }
}

fn find_all<'h>(haystack: &'h [u8], needle: &'h [u8]) -> impl Iterator<Item = usize> + 'h {
    let first = needle.first().copied();
    (0..haystack
        .len()
        .saturating_sub(needle.len().saturating_sub(1)))
        .filter(move |&at| Some(haystack[at]) == first && haystack[at..].starts_with(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_needles_hold_each_encoding_and_case() {
        let forms = needles("Jo");
        for form in [&b"jo"[..], b"\x00j\x00o", b"4a6f", b"6a6f", b"004a006f"] {
            assert!(
                forms.iter().any(|needle| needle == form),
                "{:?}",
                String::from_utf8_lossy(form)
            );
        }
        assert_eq!(find_all(b"xjojo", b"jo").collect::<Vec<_>>(), [1, 3]);
    }
}
