mod pattern;
mod rewrite;
mod structure;
mod verify;
mod walk;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

pub use verify::{LeakPlace, RedactionLeak, RedactionReport, verify_redaction};

use crate::content;
use crate::doc::CosDoc;
use crate::edit::Rect;
use crate::error::{CosError, Result, skip_damage};
use crate::font::{Font, StandardFont};
use crate::forms::FieldTree;
use crate::forms::flatten::prune_field_tree;
use crate::geometry::{Bounds, Matrix, number};
use crate::object::{Dict, ObjRef, Object, PdfString};
use crate::output::Layout;
use crate::overlay::{Node, Overlay, Rewrite, Stream};
use crate::page_edit::{PageEdit, content_refs, join_content};
use crate::pages::{Page, PageTree};
use crate::text::{self, text_string};
use pattern::Pattern;
use rewrite::{Redactor, encoded};
use structure::{Removed, redact_structure};

/// What [`redact_pdf`] removes.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum RedactTarget {
    /// Each glyph, path, image and annotation that a rectangle of a page
    /// overlaps.
    Region {
        /// The 1-based number of the page.
        page: usize,
        /// The rectangle in default user space units.
        rect: Rect,
    },
    /// Each occurrence of a text, with any whitespace between its
    /// characters.
    Text {
        /// The text.
        text: String,
        /// Matches the text in any case.
        ignore_case: bool,
    },
}

/// How [`redact_pdf`] marks the removed content.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RedactOptions {
    /// The red, green and blue components of the box that [`redact_pdf`]
    /// paints over each removed area, or `None` for no box.
    pub fill: Option<[f64; 3]>,
    /// The text in the box of each region, such as `REDACTED`.
    pub label: Option<String>,
    /// Also removes the text from the XMP metadata streams.
    pub metadata: bool,
}

impl Default for RedactOptions {
    /// Returns black boxes with no label, and the removal of the text from
    /// the XMP metadata.
    fn default() -> Self {
        RedactOptions {
            fill: Some([0.0; 3]),
            label: None,
            metadata: true,
        }
    }
}

/// The counts of one [`redact_pdf`] run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RedactStats {
    /// The glyphs that left a content stream.
    pub glyphs: u64,
    /// The images that left a content stream.
    pub images: u64,
    /// The paths that left a content stream, or became a clip only.
    pub paths: u64,
    /// The shadings that left a content stream.
    pub shadings: u64,
    /// The annotations that left a page.
    pub annotations: u64,
    /// The strings that lost text.
    pub strings: u64,
    /// The streams other than content that lost text, or that became
    /// empty because they held the text.
    pub streams: u64,
    /// The streams that are not image data and that the redaction cannot
    /// decode, so a match in them stays. [`verify_redaction`] lists them
    /// in [`RedactionReport::unchecked`].
    pub unchecked: u64,
}

const UNDECODED_IMAGE_FILTERS: [&[u8]; 4] = [
    b"DCTDecode",
    b"JPXDecode",
    b"JBIG2Decode",
    b"CCITTFaxDecode",
];

pub(crate) fn is_image(dict: &Dict) -> bool {
    let filters = match dict.get(b"Filter") {
        Some(Object::Name(name)) => vec![name.clone()],
        Some(Object::Array(items)) => items.iter().filter_map(Object::as_name).cloned().collect(),
        _ => Vec::new(),
    };
    filters
        .iter()
        .any(|filter| UNDECODED_IMAGE_FILTERS.contains(&filter.as_bytes()))
}

/// Removes the content of each target from `doc`, and writes a new file
/// with no earlier revision to `out`.
///
/// A text target removes the glyphs of each match from the content of
/// each page, of each form XObject and of each annotation appearance. The
/// next glyphs keep their places. Content that holds the text in other
/// bytes, such as in a comment, gets new bytes from its operations. A text
/// target also removes the text from each string, such as the document
/// information, an outline title or an annotation `/Contents`, from the
/// XMP metadata, and it empties each other stream that holds the text. A
/// region target removes each glyph, path, image, shading and annotation
/// that the rectangle overlaps. A page with a removed area gets a box of
/// [`RedactOptions::fill`], and the page thumbnail goes.
///
/// Each page gets the resources that it inherits, and the page tree nodes
/// lose theirs. The resources of a changed page or form keep only the
/// XObjects and the shadings that its content draws, so a removed image
/// and the form that a redacted copy replaces leave the file. The
/// replacement text, the alternate description and the expansion of
/// marked content that lost glyphs go, in the content, in its property
/// list and in the structure tree, with the structure elements above it.
/// The structure tree loses each reference to a removed annotation. A
/// stream that the redaction cannot decode stays, and
/// [`RedactStats::unchecked`] counts it.
///
/// # Errors
///
/// [`CosError::Invalid`] for a text target with no character other than
/// whitespace, a fill component outside 0 to 1, or a label with a
/// character that Helvetica cannot show. [`CosError::Page`] for
/// a region on a page that the document does not have, and for a page
/// whose content cannot be decoded, because its text cannot be removed.
/// [`CosError::Limit`] when a form XObject or the structure tree nests
/// deeper than [`CosLimits::max_depth`](crate::CosLimits::max_depth), when
/// the content streams of a page pass
/// [`CosLimits::max_decoded_len`](crate::CosLimits::max_decoded_len)
/// together, or when the new file passes a limit, with no output. The
/// errors of a read of an object.
pub fn redact_pdf(
    doc: &CosDoc<'_>,
    targets: &[RedactTarget],
    options: &RedactOptions,
    out: &mut dyn Write,
) -> Result<RedactStats> {
    let PageTree { pages, nodes } = doc.page_tree(doc.limits())?;
    let mut patterns = Vec::new();
    let mut regions: BTreeMap<usize, Vec<Bounds>> = BTreeMap::new();
    for target in targets {
        match target {
            RedactTarget::Region { page, rect } => {
                if !(1..=pages.len()).contains(page) {
                    return Err(CosError::Page {
                        number: *page,
                        reason: "the document has no page with this number",
                    });
                }
                regions
                    .entry(page - 1)
                    .or_default()
                    .push(Bounds::of_rect(*rect));
            }
            RedactTarget::Text { text, ignore_case } => {
                patterns.push(Pattern::new(text, *ignore_case).ok_or(CosError::Invalid(
                    "a text target has no character other than whitespace",
                ))?)
            }
        }
    }
    if let Some(fill) = options.fill
        && !fill.iter().all(|part| (0.0..=1.0).contains(part))
    {
        return Err(CosError::Invalid(
            "a fill component is not a number from 0 to 1",
        ));
    }
    let label = match options.label.as_deref().filter(|label| !label.is_empty()) {
        Some(label) => Some(
            Font::standard(StandardFont::Helvetica)
                .encode(label)
                .ok_or(CosError::Invalid(
                    "Helvetica has no glyph for a character of the label",
                ))?,
        ),
        None => None,
    };
    let mut overlay = Overlay::new(doc);
    let tree = FieldTree::read(&overlay)?;
    let mut run = Run {
        redactor: Redactor::new(&patterns),
        patterns: &patterns,
        options,
        label,
        removed: BTreeSet::new(),
        stats: RedactStats::default(),
    };
    for (index, page) in pages.iter().enumerate() {
        let empty = Vec::new();
        let regions = regions.get(&index).unwrap_or(&empty);
        run.page(&mut overlay, page, index + 1, regions)?;
    }
    for node in nodes.iter() {
        if let Some(mut dict) = overlay.dict(Some(&Object::Ref(node.r)))?
            && dict.remove(b"Resources").is_some()
        {
            overlay.set_object(node.r, Object::Dict(dict));
        }
    }
    if let Some(tree) = &tree {
        let widgets: Vec<ObjRef> = run
            .removed
            .iter()
            .copied()
            .filter(|r| tree.parents.contains_key(r))
            .collect();
        if !widgets.is_empty() {
            prune_field_tree(&mut overlay, tree, &widgets)?;
        }
    }
    let removed = Removed {
        annotations: &run.removed,
        lost_spans: &run.redactor.lost,
        copies: &run.redactor.copies,
    };
    run.stats.strings += redact_structure(&mut overlay, &removed)?;
    if !patterns.is_empty() {
        run.sweep(&mut overlay)?;
    }
    let rewrite = Rewrite {
        layout: Layout::Plain,
        redirects: BTreeMap::new(),
        keep_id: false,
    };
    overlay.write_rewrite(&rewrite, out)?;
    let found = run.redactor.stats;
    Ok(RedactStats {
        glyphs: found.glyphs,
        images: found.images,
        paths: found.paths,
        shadings: found.shadings,
        strings: found.strings + run.stats.strings,
        ..run.stats
    })
}

struct Run<'r> {
    redactor: Redactor<'r>,
    patterns: &'r [Pattern],
    options: &'r RedactOptions,
    label: Option<Vec<u8>>,
    removed: BTreeSet<ObjRef>,
    stats: RedactStats,
}

impl Run<'_> {
    fn page(
        &mut self,
        overlay: &mut Overlay<'_, '_>,
        page: &Page,
        number: usize,
        regions: &[Bounds],
    ) -> Result<()> {
        overlay.limits().check()?;
        self.redactor.next_page(page.r);
        let mut dict = match overlay.changed(page.r) {
            Some(Node::Object(Object::Dict(dict))) => dict.clone(),
            _ => page.dict.clone(),
        };
        if let Some(inherited) = page.inherited(b"Resources") {
            dict.insert("Resources", inherited.clone());
        }
        let refuse = || CosError::Page {
            number,
            reason: "a content stream of the page cannot be decoded",
        };
        let mut data = Vec::new();
        for r in content_refs(overlay, dict.get(b"Contents"))? {
            let (_, stream) = overlay.stream(Some(&Object::Ref(r)))?.ok_or_else(refuse)?;
            let part = skip_damage(overlay.decode(&stream))?.ok_or_else(refuse)?;
            join_content(&mut data, &part, overlay.limits())?;
        }
        let items = skip_damage(content::parse(&data, overlay.limits()))?.ok_or_else(refuse)?;
        let stale = self.redactor.holds_pattern(&data);
        let resources = overlay.dict(dict.get(b"Resources"))?.unwrap_or_default();
        let outcome = self
            .redactor
            .redact(overlay, items, resources, Matrix::IDENTITY, regions)?;
        if outcome.changed || stale || !regions.is_empty() {
            let r = overlay.add(Node::Stream(encoded(Dict::new(), &outcome.items)?))?;
            self.redactor.redacted.insert(r);
            dict.insert("Contents", Object::Ref(r));
            dict.insert("Resources", Object::Dict(outcome.resources));
        }
        dict.remove(b"Thumb");
        let annots = overlay.array(dict.get(b"Annots"))?.unwrap_or_default();
        let mut kept = Vec::with_capacity(annots.len());
        for annot in &annots {
            let Some(annot_dict) = overlay.dict(Some(annot))? else {
                kept.push(annot.clone());
                continue;
            };
            if self.removes_annotation(overlay, &annot_dict, regions)? {
                self.removed.extend(annot.as_reference());
                self.stats.annotations += 1;
            } else {
                self.redact_appearances(overlay, &annot_dict)?;
                kept.push(annot.clone());
            }
        }
        if kept.len() < annots.len() {
            match kept.is_empty() {
                true => dict.remove(b"Annots"),
                false => dict.insert("Annots", Object::Array(kept)),
            };
        }
        overlay.set_object(page.r, Object::Dict(dict));
        let mut boxes: Vec<(Bounds, bool)> = regions.iter().map(|region| (*region, true)).collect();
        boxes.extend(outcome.boxes.iter().map(|cover| (*cover, false)));
        match self.options.fill {
            Some(fill) if !boxes.is_empty() => self.paint(overlay, page, fill, &boxes),
            _ => Ok(()),
        }
    }

    fn removes_annotation(
        &self,
        overlay: &Overlay<'_, '_>,
        dict: &Dict,
        regions: &[Bounds],
    ) -> Result<bool> {
        let rect = overlay
            .array(dict.get(b"Rect"))?
            .and_then(|rect| Bounds::from_objects(&rect));
        let covered = rect.is_some_and(|rect| regions.iter().any(|region| region.overlaps(rect)));
        let orphan = dict
            .get_ref(b"Parent")
            .is_some_and(|parent| self.removed.contains(&parent));
        Ok(covered || orphan)
    }

    fn redact_appearances(&mut self, overlay: &mut Overlay<'_, '_>, dict: &Dict) -> Result<()> {
        if self.patterns.is_empty() {
            return Ok(());
        }
        let Some(appearances) = overlay.dict(dict.get(b"AP"))? else {
            return Ok(());
        };
        for (_, value) in appearances.iter() {
            let mut streams = Vec::new();
            match overlay.stream(Some(value))? {
                Some((r, _)) => streams.push(r),
                None => {
                    for (_, state) in overlay.dict(Some(value))?.unwrap_or_default().iter() {
                        streams.extend(state.as_reference());
                    }
                }
            }
            for r in streams {
                if self.redactor.redacted.insert(r) {
                    self.redactor.appearance(overlay, r)?;
                }
            }
        }
        Ok(())
    }

    fn paint(
        &mut self,
        overlay: &mut Overlay<'_, '_>,
        page: &Page,
        fill: [f64; 3],
        boxes: &[(Bounds, bool)],
    ) -> Result<()> {
        let mut edit = PageEdit::new(overlay, page)?;
        let mut drawn = b"q\n".to_vec();
        drawn.extend(content::op_bytes(b"rg", &fill.map(number)));
        for (area, _) in boxes {
            drawn.extend(content::op_bytes(
                b"re",
                &[
                    number(area.x0),
                    number(area.y0),
                    number(area.width()),
                    number(area.height()),
                ],
            ));
            drawn.extend_from_slice(b"f\n");
        }
        if let Some(encoded) = &self.label {
            let font = Font::standard(StandardFont::Helvetica);
            let width = font.text_width(encoded) / 1000.0;
            let name = edit.add_resource(
                overlay,
                "Font",
                "F",
                Object::Dict(StandardFont::Helvetica.dict()),
            )?;
            let light = 0.299 * fill[0] + 0.587 * fill[1] + 0.114 * fill[2] < 0.5;
            drawn.extend(content::op_bytes(b"g", &[Object::Int(i64::from(light))]));
            for (area, _) in boxes.iter().filter(|(_, region)| *region) {
                let size =
                    (area.height() * 0.6).min(area.width() * 0.9 / width.max(f64::MIN_POSITIVE));
                if size < 4.0 {
                    continue;
                }
                let x = area.x0 + (area.width() - width * size) / 2.0;
                let y = area.y0 + (area.height() - size * 0.7) / 2.0;
                drawn.extend_from_slice(b"BT\n");
                drawn.extend(content::op_bytes(
                    b"Tf",
                    &[Object::Name(name.clone()), number(size)],
                ));
                drawn.extend(content::op_bytes(b"Td", &[number(x), number(y)]));
                drawn.extend(content::op_bytes(
                    b"Tj",
                    &[Object::String(PdfString::literal(encoded.clone()))],
                ));
                drawn.extend_from_slice(b"ET\n");
            }
        }
        drawn.extend_from_slice(b"Q\n");
        edit.draw_over(&drawn);
        edit.finish(overlay)
    }

    fn sweep(&mut self, overlay: &mut Overlay<'_, '_>) -> Result<()> {
        if let Some(info @ Object::Dict(_)) = overlay.info().cloned()
            && let Some(clean) = self.scrub(&info)
        {
            overlay.set_info(Some(clean));
        }
        for r in overlay.reachable()? {
            overlay.limits().check()?;
            match overlay.get(r)? {
                Node::Object(object) => {
                    if let Some(clean) = self.scrub(&object) {
                        overlay.set_object(r, clean);
                    }
                }
                Node::Stream(mut stream) => {
                    let mut changed = false;
                    if let Some(Object::Dict(clean)) =
                        self.scrub(&Object::Dict(stream.dict.clone()))
                    {
                        stream.dict = clean;
                        changed = true;
                    }
                    if !self.redactor.redacted.contains(&r)
                        && let Some(clean) = self.scrub_stream(overlay, &stream)?
                    {
                        stream = clean;
                        changed = true;
                    }
                    if changed {
                        overlay.set(r, Node::Stream(stream));
                    }
                }
            }
        }
        Ok(())
    }

    fn scrub(&mut self, object: &Object) -> Option<Object> {
        match object {
            Object::String(string) => {
                let clean = pattern::scrub(self.patterns, &text::decode(&string.bytes))?;
                self.stats.strings += 1;
                Some(Object::String(text_string(&clean)))
            }
            Object::Array(items) => {
                let mut changed = false;
                let clean = items
                    .iter()
                    .map(|item| match self.scrub(item) {
                        Some(clean) => {
                            changed = true;
                            clean
                        }
                        None => item.clone(),
                    })
                    .collect();
                changed.then_some(Object::Array(clean))
            }
            Object::Dict(dict) => {
                let mut changed = false;
                let mut clean = Dict::new();
                for (key, value) in dict.iter() {
                    let value = match self.scrub(value) {
                        Some(value) => {
                            changed = true;
                            value
                        }
                        None => value.clone(),
                    };
                    clean.insert(key.clone(), value);
                }
                changed.then_some(Object::Dict(clean))
            }
            _ => None,
        }
    }

    fn scrub_stream(
        &mut self,
        overlay: &Overlay<'_, '_>,
        stream: &Stream,
    ) -> Result<Option<Stream>> {
        if is_image(&stream.dict) {
            return Ok(None);
        }
        let Some(data) = skip_damage(overlay.decode(stream))? else {
            self.stats.unchecked += 1;
            return Ok(None);
        };
        let mut dict = stream.dict.clone();
        for key in [&b"Filter"[..], b"DecodeParms", b"Length", b"DL"] {
            dict.remove(key);
        }
        if stream.dict.has_name(b"Type", b"Metadata") {
            if !self.options.metadata {
                return Ok(None);
            }
            let Some(clean) = pattern::scrub_xml(self.patterns, &String::from_utf8_lossy(&data))
            else {
                return Ok(None);
            };
            self.stats.streams += 1;
            return Ok(Some(Stream::owned(dict, clean.into_bytes())));
        }
        if !self
            .patterns
            .iter()
            .any(|pattern| pattern::in_bytes(pattern, &data))
        {
            return Ok(None);
        }
        self.stats.streams += 1;
        Ok(Some(Stream::owned(dict, Vec::new())))
    }
}
