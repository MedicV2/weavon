use std::collections::BTreeSet;

use weavon_core::byte_source::ByteSource;

use crate::content::{self, Item};
use crate::cursor::read_range;
use crate::doc::CosDoc;
use crate::encoding::BaseEncoding;
use crate::error::{CosError, Result, skip_damage};
use crate::geometry::Matrix;
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Indirect, ObjRef, Object, StreamRef};
use crate::objstm::ObjStm;
use crate::overlay::{Overlay, collect_refs};
use crate::page_edit::{content_refs, join_content};
use crate::redact::is_image;
use crate::redact::pattern::{self, Pattern};
use crate::redact::walk::{Fonts, Glyph, Mark, reading_order, walk};
use crate::repair;
use crate::text;
use crate::xref::XrefEntry;

/// The result of [`verify_redaction`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RedactionReport {
    /// `true` when the check found no text of the list and read each
    /// object and stream that it had to read.
    pub clean: bool,
    /// Each place that holds a text of the list. For each text, the list
    /// keeps a fixed number of [`LeakPlace::Bytes`] places, the first in
    /// the file.
    pub leaks: Vec<RedactionLeak>,
    /// The objects that the check cannot read, so a text of the list can
    /// hide in them. These are objects that do not parse, streams that are
    /// not image data and that the check cannot decode, content that does
    /// not parse, and form XObjects past
    /// [`CosLimits::max_depth`](crate::CosLimits::max_depth). A stream with
    /// a reference in its `/Filter` or `/DecodeParms` is also here when it
    /// is of an earlier revision. A stream with such a reference, or with a
    /// reference as its `/Length`, is also here when the newest trailer does
    /// not reach it.
    pub unchecked: Vec<ObjRef>,
}

/// One place that holds a text of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RedactionLeak {
    /// The index of the text in the list.
    pub pattern: usize,
    /// Where the text is.
    pub place: LeakPlace,
}

/// Where [`verify_redaction`] found a text.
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
}

const CHUNK: usize = 1 << 20;

const MAX_OFFSETS: usize = 32;

/// Looks for each text of `patterns` in the file of `source`, in any case.
///
/// The check reads the bytes of the file, the strings of each object of
/// each revision and of each object stream, the decoded data of each
/// stream, and the text of each page with its form XObjects and its
/// annotation appearances. A match of a text in a string or in the text
/// of a page skips whitespace. A pattern that is also PDF syntax, such as
/// `Page`, matches the syntax.
///
/// # Errors
///
/// [`CosError::Invalid`] for a pattern with no character other than
/// whitespace, [`CosError::Limit`] when the file has more object headers
/// than [`CosLimits::max_objects`] or when the content streams of a page
/// pass [`CosLimits::max_decoded_len`] together, the errors of
/// [`CosDoc::open`], and [`CosError::Cancelled`] or [`CosError::Timeout`]
/// from the limits.
pub fn verify_redaction(
    source: &dyn ByteSource,
    patterns: &[&str],
    limits: CosLimits,
) -> Result<RedactionReport> {
    let compiled: Vec<Pattern> = patterns
        .iter()
        .map(|text| Pattern::new(text, true))
        .collect::<Option<_>>()
        .ok_or(CosError::Invalid(
            "a pattern has no character other than whitespace",
        ))?;
    let needles: Vec<Vec<Vec<u8>>> = patterns.iter().map(|text| needles(text)).collect();
    let mut check = Check {
        patterns: &compiled,
        leaks: BTreeSet::new(),
        unchecked: BTreeSet::new(),
        reachable: None,
        fonts: Fonts::default(),
        page: 0,
    };
    check.bytes(source, &needles, &limits)?;
    let doc = CosDoc::open(source, limits)?;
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

struct Check<'p> {
    patterns: &'p [Pattern],
    leaks: BTreeSet<RedactionLeak>,
    unchecked: BTreeSet<ObjRef>,
    reachable: Option<BTreeSet<ObjRef>>,
    fonts: Fonts,
    page: usize,
}

impl Check<'_> {
    fn leak(&mut self, pattern: usize, place: LeakPlace) {
        self.leaks.insert(RedactionLeak { pattern, place });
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
                        if self.leaks.insert(RedactionLeak { pattern, place }) {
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
        for (index, page) in doc.pages()?.iter().enumerate() {
            self.page = index + 1;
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
            self.page_text(&shown);
            for annot in overlay.array(page.dict.get(b"Annots"))?.unwrap_or_default() {
                let dict = overlay.dict(Some(&annot))?.unwrap_or_default();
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
                        self.page_text(&shown);
                    }
                }
            }
        }
        Ok(())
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
    ) -> Result<Vec<Glyph>> {
        let Some(items) = skip_damage(content::parse(data, overlay.limits()))? else {
            self.unchecked.extend(owners);
            return Ok(Vec::new());
        };
        self.marked_content(&items);
        let found = walk(overlay, &items, resources, ctm, &mut self.fonts)?;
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
            out.extend(self.glyphs(overlay, &form, &[*r], &own, *ctm, stack)?);
            stack.pop();
        }
        out.extend(glyphs);
        Ok(out)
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
