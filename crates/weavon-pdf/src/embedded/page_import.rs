//! Imports the first page of a PDF file as a form XObject.
//!
//! The importer finds each object through the cross-reference table or
//! stream that `startxref` names, with the `/Prev` chain and the trailer,
//! and it reads object streams (`/ObjStm`). It walks
//! the page tree to the first page, decodes the page content, and copies
//! the objects that the page resources reach. Each copied reference gets a
//! new local number; the writer gives each local number an object number.
//! All work is bounded: the object count, the stream bytes and the nesting.

use std::collections::{HashMap, HashSet, VecDeque};

/// Compact 8-byte boxed string error for internal page-import functions.
#[derive(Debug)]
#[allow(
    clippy::box_collection,
    reason = "the box keeps the error at 8 bytes, so each `Result` stays small"
)]
struct StrErr(Box<String>);

type IResult<T> = std::result::Result<T, StrErr>;

impl From<&str> for StrErr {
    #[cold]
    #[inline(never)]
    fn from(s: &str) -> Self {
        Self(Box::new(s.to_owned()))
    }
}

impl From<String> for StrErr {
    #[cold]
    #[inline(never)]
    fn from(s: String) -> Self {
        Self(Box::new(s))
    }
}

impl From<StrErr> for String {
    #[cold]
    #[inline(never)]
    fn from(e: StrErr) -> Self {
        *e.0
    }
}
use std::fmt::Write as _;
use std::io::Read as _;
use std::rc::Rc;

use flate2::read::ZlibDecoder;

mod content_scan;
mod copier;
mod source;
mod syntax;

#[cfg(test)]
use content_scan::is_bare_page_number_block;
use content_scan::{
    content_stream_uses_device_cmyk, decode_form_stream_bounded, obj_references_device_cmyk,
    strip_bare_pagination_footer,
};
use copier::{Copier, CopyMode};
use source::Source;
use syntax::{Parser, serialize_dict_with_length, unescape_name, write_obj};

use crate::reader::parser::{find, is_delimiter, is_white};

/// The deepest nesting of arrays and dictionaries.
const MAX_DEPTH: usize = 64;

/// The largest number of page tree nodes visited while importing all pages.
const MAX_PAGE_NODES: usize = 10_000;

/// A PDF object. In an imported page, a reference holds a local number.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Obj {
    Null,
    Bool(bool),
    /// A number as the source wrote it.
    Num(String),
    /// A name without the slash, as raw bytes.
    Name(Vec<u8>),
    Str(Vec<u8>),
    Array(Vec<Obj>),
    Dict(Vec<(Vec<u8>, Obj)>),
    Ref(u32),
    /// Reference to an imported standalone page by its 0-based index in [`ImportedDocument::pages`].
    PageRef(usize),
}

impl Obj {
    fn get(&self, key: &str) -> Option<&Obj> {
        match self {
            Obj::Dict(entries) => entries
                .iter()
                .find(|(name, _)| name == key.as_bytes())
                .map(|(_, value)| value),
            _ => None,
        }
    }

    fn is_name(&self, name: &str) -> bool {
        matches!(self, Obj::Name(bytes) if bytes == name.as_bytes())
    }

    fn number(&self) -> Option<f64> {
        match self {
            Obj::Num(text) => text.parse().ok(),
            _ => None,
        }
    }
}

/// A copied object: its value and, for a stream, its raw data.
#[derive(Debug)]
pub(super) struct Copied {
    pub(super) value: Obj,
    pub(super) stream: Option<Vec<u8>>,
}

/// The first page of a PDF file, ready for a form XObject.
#[derive(Debug)]
pub(super) struct ImportedPage {
    /// The crop box or the media box: x1, y1, x2, y2.
    pub(super) bbox: [f64; 4],
    /// The decoded page content.
    pub(super) content: Vec<u8>,
    /// The resource dictionary, with local references.
    pub(super) resources: Obj,
    /// The copied objects, by local number.
    pub(super) objects: Vec<Copied>,
}

/// One standalone page imported from an external PDF for page assembly.
#[derive(Debug)]
pub(super) struct ImportedStandalonePage {
    /// The page `/MediaBox`: x1, y1, x2, y2.
    pub(super) media_box: [f64; 4],
    /// Optional `/CropBox`: x1, y1, x2, y2.
    pub(super) crop_box: Option<[f64; 4]>,
    /// Optional `/Rotate` angle (0, 90, 180, or 270).
    pub(super) rotate: Option<i64>,
    /// Optional `/Annots` array with remapped references.
    pub(super) annots: Option<Obj>,
    /// Optional `/Group` transparency group dictionary/reference.
    pub(super) group: Option<Obj>,
    /// Optional `/UserUnit` scale factor.
    pub(super) user_unit: Option<f64>,
    /// The decoded page content stream bytes.
    pub(super) content: Vec<u8>,
    /// The resource dictionary, with local references into [`ImportedDocument::objects`].
    pub(super) resources: Obj,
}

/// All pages imported from an external PDF, sharing one remapped object table.
#[derive(Debug)]
pub(super) struct ImportedDocument {
    /// Standalone pages in document order.
    pub(super) pages: Vec<ImportedStandalonePage>,
    /// Copied indirect objects referenced by all pages, indexed by local number.
    pub(super) objects: Vec<Copied>,
    /// Total stream/import budget bytes consumed while importing this document.
    pub(super) bytes_used: usize,
}

impl ImportedDocument {
    /// Strips standalone numeric-only `/Artifact <</Type /Pagination /Subtype /Footer>> BDC ... EMC`
    /// blocks from imported pages so assembled PDFs with Bates stamps do not show stale per-file
    /// page numbers (such as `1` on every page).
    pub(super) fn strip_bare_pagination_footers(&mut self) {
        for page in &mut self.pages {
            strip_bare_pagination_footer(&mut page.content, &page.resources, &self.objects);
        }
    }

    /// Writes an object as PDF syntax. `ids` maps local numbers to final PDF object IDs,
    /// and `page_ids` maps imported page indices to final `/Page` object IDs.
    pub(super) fn serialize(&self, obj: &Obj, ids: &[u32], page_ids: &[u32]) -> String {
        let mut out = String::new();
        write_obj(&mut out, obj, ids, page_ids);
        out
    }

    /// Writes a stream dictionary with a new `/Length`.
    pub(super) fn serialize_dict(
        &self,
        obj: &Obj,
        ids: &[u32],
        page_ids: &[u32],
        length: Option<usize>,
    ) -> String {
        serialize_dict_with_length(obj, ids, page_ids, length)
    }

    /// Returns `true` if any imported page, resource, image, or Form XObject uses
    /// the uncalibrated `DeviceCMYK` color space (incompatible with an sRGB PDF/A-2 OutputIntent).
    pub(super) fn uses_device_cmyk(&self) -> bool {
        for page in &self.pages {
            if content_stream_uses_device_cmyk(&page.content)
                || obj_references_device_cmyk(&page.resources, 0)
                || page
                    .group
                    .as_ref()
                    .is_some_and(|g| obj_references_device_cmyk(g, 0))
                || page
                    .annots
                    .as_ref()
                    .is_some_and(|a| obj_references_device_cmyk(a, 0))
            {
                return true;
            }
        }
        for copied in &self.objects {
            if obj_references_device_cmyk(&copied.value, 0) {
                return true;
            }
            if copied
                .value
                .get("Subtype")
                .is_some_and(|s| s.is_name("Form"))
                && let Some(raw) = &copied.stream
            {
                match decode_form_stream_bounded(&copied.value, raw, 16 << 20) {
                    Some(decoded) if content_stream_uses_device_cmyk(&decoded) => return true,
                    Some(_) => {}
                    // Fail closed if a Form stream uses an unsupported filter under PDF/A-2u.
                    None => return true,
                }
            }
        }
        false
    }
}

fn resolve_imported<'a>(obj: &'a Obj, objects: &'a [Copied]) -> Option<&'a Obj> {
    let mut cur = obj;
    for _ in 0..8 {
        match cur {
            Obj::Ref(id) => cur = &objects.get(*id as usize)?.value,
            other => return Some(other),
        }
    }
    None
}

fn decode_imported_font_cmap(
    font_name: &[u8],
    resources: &Obj,
    objects: &[Copied],
) -> Option<crate::reader::cmap::CMap> {
    let res = resolve_imported(resources, objects)?;
    let fonts = resolve_imported(res.get("Font")?, objects)?;
    let font_entry = fonts.get(std::str::from_utf8(font_name).ok()?)?;
    let font_dict = resolve_imported(font_entry, objects)?;
    let tu_ref = font_dict.get("ToUnicode")?;
    let Obj::Ref(tu_id) = tu_ref else {
        return None;
    };
    let copied = objects.get(*tu_id as usize)?;
    let raw = copied.stream.as_deref()?;
    let decoded = if copied
        .value
        .get("Filter")
        .is_some_and(|f| f.is_name("FlateDecode"))
    {
        let mut out = Vec::new();
        ZlibDecoder::new(raw)
            .take(1 << 20)
            .read_to_end(&mut out)
            .ok()?;
        out
    } else {
        raw.to_vec()
    };
    let mut steps = crate::reader::budget::Steps::new(50_000, None);
    crate::reader::cmap::parse_cmap(&decoded, &mut steps, 1 << 20).ok()
}

fn decode_hex_bytes(hex: &[u8]) -> Option<Vec<u8>> {
    let digits: Vec<u8> = hex
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if digits.is_empty() || !digits.len().is_multiple_of(2) {
        return None;
    }
    let hex_val = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    let mut out = Vec::with_capacity(digits.len() / 2);
    for pair in digits.as_chunks::<2>().0 {
        out.push((hex_val(pair[0])? << 4) | hex_val(pair[1])?);
    }
    Some(out)
}

/// Keys that point back into the page tree or document metadata/structure.
/// Note: `/P` is NOT globally skipped — it is only omitted on annotation and
/// structure-element dictionaries so `/P` resource names in `/Resources` are preserved.
const SKIPPED: [&[u8]; 6] = [
    b"Parent",
    b"StructParent",
    b"StructParents",
    b"PieceInfo",
    b"Metadata",
    b"Annots",
];

/// Subdictionary keys inside a PDF `/Resources` dictionary whose keys are
/// user-chosen resource names (never structural metadata keys).
const RESOURCE_SUBDICTS: [&[u8]; 7] = [
    b"Font",
    b"XObject",
    b"ExtGState",
    b"ColorSpace",
    b"Pattern",
    b"Shading",
    b"Properties",
];

fn parse_box(source: &mut Source<'_>, obj: Option<&Obj>) -> IResult<Option<[f64; 4]>> {
    let Some(Obj::Array(items)) = obj else {
        return Ok(None);
    };
    if items.len() != 4 {
        return Ok(None);
    }
    let mut values = [0.0f64; 4];
    for (slot, item) in values.iter_mut().zip(items) {
        let resolved = source.resolve(item)?;
        let Some(num) = resolved.number().filter(|v| v.is_finite()) else {
            return Ok(None);
        };
        *slot = num;
    }
    let [a, b, c, d] = values;
    let rect = [a.min(c), b.min(d), a.max(c), b.max(d)];
    Ok((rect[2] - rect[0] > 0.0 && rect[3] - rect[1] > 0.0).then_some(rect))
}

fn decode_page_contents(source: &mut Source<'_>, node: &Obj) -> IResult<Vec<u8>> {
    let mut content = Vec::new();
    let parts: Vec<Obj> = match node.get("Contents") {
        Some(Obj::Array(items)) => items.clone(),
        Some(Obj::Ref(number)) => match source.get(*number)? {
            (Obj::Array(items), None) => items,
            _ => vec![Obj::Ref(*number)],
        },
        _ => Vec::new(),
    };
    for part in parts {
        let Obj::Ref(number) = part else {
            continue;
        };
        let (dict, raw) = source.get(number)?;
        let Some(raw) = raw else {
            continue;
        };
        // The budget pays for each part and its separator before the
        // copy, so a part that `/Contents` repeats pays each time.
        let decoded = source.decode(&dict, raw)?;
        source.charge(1)?;
        content.extend_from_slice(&decoded);
        content.push(b'\n');
    }
    Ok(content)
}

/// Imports the first page of `data`. `max_objects` limits the copied
/// objects. `max_bytes` limits all stream bytes that the import makes: the
/// decoded cross-reference and object streams, each content part (also a
/// part without a filter, each time that `/Contents` names it) with its
/// separator, and the copied resource streams.
pub(super) fn import_first_page(
    data: &[u8],
    max_objects: usize,
    max_bytes: usize,
) -> Result<ImportedPage, String> {
    let mut source = Source::open(data, max_bytes)?;
    let root = source.root.clone();
    let root = source.resolve(&root)?;
    let pages = root
        .get("Pages")
        .ok_or("the catalog has no /Pages entry")?
        .clone();
    let mut node = source.resolve(&pages)?;
    let mut resources = None;
    let mut media_box = None;
    let mut crop_box = None;
    for _ in 0..MAX_DEPTH {
        if let Some(value) = node.get("Resources") {
            resources = Some(source.resolve(value)?);
        }
        if let Some(value) = node.get("MediaBox") {
            media_box = Some(source.resolve(value)?);
        }
        if let Some(value) = node.get("CropBox") {
            crop_box = Some(source.resolve(value)?);
        }
        let kids = match node.get("Kids") {
            Some(kids) => source.resolve(kids)?,
            None => break,
        };
        let Some(first) = (match &kids {
            Obj::Array(items) => items.first().cloned(),
            _ => None,
        }) else {
            return Err("the page tree has no pages".into());
        };
        node = source.resolve(&first)?;
    }
    if node.get("Kids").is_some() {
        return Err("the page tree nests too deeply".into());
    }
    let bbox = match parse_box(&mut source, crop_box.as_ref())? {
        Some(rect) => rect,
        None => {
            parse_box(&mut source, media_box.as_ref())?.ok_or("the page has no valid media box")?
        }
    };
    let content = decode_page_contents(&mut source, &node)?;

    let mut copier = Copier::new(&mut source, max_objects, HashMap::new());
    let resources = match resources {
        Some(value) => copier.copy_resources(&value)?,
        None => Obj::Dict(Vec::new()),
    };
    copier.drain()?;
    Ok(ImportedPage {
        bbox,
        content,
        resources,
        objects: copier.objects,
    })
}

/// Imports every page of `data` as standalone pages sharing one remapped object table.
///
/// Enforces `max_pages`, `max_objects`, `max_bytes`, page-tree nesting depth,
/// node count, and cycle detection. Rejects encrypted or malformed PDFs.
pub(super) fn import_all_pages(
    data: &[u8],
    max_pages: usize,
    max_objects: usize,
    max_bytes: usize,
) -> Result<ImportedDocument, String> {
    #[derive(Clone)]
    struct Inherited {
        resources: Option<Rc<Obj>>,
        media_box: Option<Rc<Obj>>,
        crop_box: Option<Rc<Obj>>,
        rotate: Option<i64>,
    }

    let mut source = Source::open(data, max_bytes)?;
    let root = source.root.clone();
    let root = source.resolve(&root)?;
    let pages_root = root
        .get("Pages")
        .ok_or("the catalog has no /Pages entry")?
        .clone();

    struct RawPage {
        media_box: [f64; 4],
        crop_box: Option<[f64; 4]>,
        rotate: Option<i64>,
        annots: Option<Obj>,
        group: Option<Obj>,
        user_unit: Option<f64>,
        content: Vec<u8>,
        resources: Option<Rc<Obj>>,
    }

    let mut raw_pages = Vec::new();
    let mut page_obj_to_index: HashMap<u32, usize> = HashMap::new();
    let mut visited_nodes: HashSet<u32> = HashSet::new();
    let mut nodes_seen = 0usize;
    let mut stack: Vec<(Obj, Inherited, usize)> = vec![(
        pages_root,
        Inherited {
            resources: None,
            media_box: None,
            crop_box: None,
            rotate: None,
        },
        0,
    )];

    while let Some((node_ref, mut inherited, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            return Err("the page tree nests too deeply".into());
        }
        nodes_seen += 1;
        if nodes_seen > MAX_PAGE_NODES {
            return Err("the page tree has too many nodes".into());
        }
        if let Obj::Ref(number) = node_ref
            && !visited_nodes.insert(number)
        {
            return Err("the page tree has a cycle".into());
        }
        let node = source.resolve(&node_ref)?;
        if let Some(value) = node.get("Resources") {
            inherited.resources = Some(Rc::new(source.resolve(value)?));
        }
        if let Some(value) = node.get("MediaBox") {
            inherited.media_box = Some(Rc::new(source.resolve(value)?));
        }
        if let Some(value) = node.get("CropBox") {
            inherited.crop_box = Some(Rc::new(source.resolve(value)?));
        }
        if let Some(value) = node.get("Rotate") {
            let resolved = source.resolve(value)?;
            if let Some(angle) = resolved.number()
                && angle.fract() == 0.0
            {
                let norm = (angle as i64).rem_euclid(360);
                if matches!(norm, 0 | 90 | 180 | 270) {
                    inherited.rotate = Some(norm);
                }
            }
        }

        let is_pages = node.get("Type").is_some_and(|t| t.is_name("Pages"));
        let is_page = node.get("Type").is_some_and(|t| t.is_name("Page"));
        if is_pages || (!is_page && node.get("Kids").is_some()) {
            let Some(kids_val) = node.get("Kids") else {
                continue;
            };
            let Obj::Array(items) = source.resolve(kids_val)? else {
                return Err("a /Pages node has an invalid /Kids entry".into());
            };
            if nodes_seen + stack.len() + items.len() > MAX_PAGE_NODES {
                return Err("the page tree has too many nodes".into());
            }
            for kid in items.into_iter().rev() {
                stack.push((kid, inherited.clone(), depth + 1));
            }
            continue;
        }

        if raw_pages.len() >= max_pages {
            return Err(weavon_ast::join_text!(
                "the PDF exceeds the ",
                max_pages,
                "-page limit"
            ));
        }
        let media_box = parse_box(&mut source, inherited.media_box.as_deref())?
            .ok_or("a page in the PDF has no valid /MediaBox")?;
        let crop_box = parse_box(&mut source, inherited.crop_box.as_deref())?;
        let annots = match node.get("Annots") {
            Some(value) => match source.resolve(value)? {
                Obj::Array(items) if !items.is_empty() => Some(Obj::Array(items)),
                _ => None,
            },
            None => None,
        };
        let group = node.get("Group").cloned();
        let user_unit = match node.get("UserUnit") {
            Some(value) => source
                .resolve(value)?
                .number()
                .filter(|v| v.is_finite() && *v > 0.0),
            None => None,
        };
        let content = decode_page_contents(&mut source, &node)?;
        if let Obj::Ref(page_num) = node_ref {
            page_obj_to_index.insert(page_num, raw_pages.len());
        }
        raw_pages.push(RawPage {
            media_box,
            crop_box,
            rotate: inherited.rotate,
            annots,
            group,
            user_unit,
            content,
            resources: inherited.resources,
        });
    }

    if raw_pages.is_empty() {
        return Err("the PDF has no pages".into());
    }

    let mut copier = Copier::new(&mut source, max_objects, page_obj_to_index);
    let mut pages = Vec::with_capacity(raw_pages.len());
    for raw in raw_pages {
        let resources = match raw.resources {
            Some(value) => copier.copy_resources(&value)?,
            None => Obj::Dict(Vec::new()),
        };
        let annots = match raw.annots {
            Some(value) => Some(copier.copy_annots(&value)?),
            None => None,
        };
        let group = match raw.group {
            Some(value) => Some(copier.copy_inner(&value, 0, CopyMode::Normal)?),
            None => None,
        };
        pages.push(ImportedStandalonePage {
            media_box: raw.media_box,
            crop_box: raw.crop_box,
            rotate: raw.rotate,
            annots,
            group,
            user_unit: raw.user_unit,
            content: raw.content,
            resources,
        });
    }
    copier.drain()?;
    let objects = copier.objects;
    let bytes_used = max_bytes.saturating_sub(source.budget);
    Ok(ImportedDocument {
        pages,
        objects,
        bytes_used,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn deflate(bytes: &[u8]) -> Vec<u8> {
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = encoder.write_all(bytes);
        encoder.finish().unwrap_or_default()
    }

    /// A PDF with the page tree and the font in an object stream, and a
    /// cross-reference stream. With `predictor`, the cross-reference
    /// stream has the PNG Up predictor and `/FlateDecode`.
    fn object_stream_pdf_with(predictor: bool) -> Vec<u8> {
        let objects = [
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (
                2,
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 100] >>",
            ),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>",
            ),
            (
                4,
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Note (a\\)b) >>",
            ),
        ];
        let mut header = String::new();
        let mut body = String::new();
        for (number, text) in objects {
            let _ = write!(header, "{number} {} ", body.len());
            body.push_str(text);
            body.push('\n');
        }
        let stream = deflate(format!("{header}{body}").as_bytes());
        let content = deflate(b"BT /F1 12 Tf 10 10 Td (Hi) Tj ET");
        let mut pdf = b"%PDF-1.5\n".to_vec();
        let at5 = pdf.len();
        pdf.extend(format!("5 0 obj\n<< /Type /ObjStm /N 4 /First {} /Filter /FlateDecode /Length {} >>\nstream\n", header.len(), stream.len()).bytes());
        pdf.extend(&stream);
        pdf.extend(b"\nendstream\nendobj\n");
        let at6 = pdf.len();
        pdf.extend(
            format!(
                "6 0 obj\n<< /Length {} /Filter /FlateDecode >>\nstream\n",
                content.len()
            )
            .bytes(),
        );
        pdf.extend(&content);
        pdf.extend(b"\nendstream\nendobj\n");
        let at7 = pdf.len();
        let mut rows: Vec<[u8; 6]> = vec![[0, 0, 0, 0, 0xFF, 0xFF]];
        for index in 0..4u8 {
            rows.push([2, 0, 0, 0, 5, index]);
        }
        for offset in [at5, at6, at7] {
            let [.., a, b, c, d] = (offset as u64).to_be_bytes();
            rows.push([1, a, b, c, d, 0]);
        }
        let (data, extra) = if predictor {
            let mut previous = [0u8; 6];
            let mut out = Vec::new();
            for row in &rows {
                out.push(2);
                out.extend(row.iter().zip(previous).map(|(x, up)| x.wrapping_sub(up)));
                previous = *row;
            }
            (
                deflate(&out),
                " /Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 6 >>",
            )
        } else {
            (rows.concat(), "")
        };
        pdf.extend(
            format!(
                "7 0 obj\n<< /Type /XRef /Root 1 0 R /Size 8 /W [1 4 1]{extra} /Length {} >>\nstream\n",
                data.len()
            )
            .bytes(),
        );
        pdf.extend(&data);
        pdf.extend(format!("\nendstream\nendobj\nstartxref\n{at7}\n%%EOF\n").bytes());
        pdf
    }

    fn object_stream_pdf() -> Vec<u8> {
        object_stream_pdf_with(false)
    }

    /// A PDF with a classic cross-reference table. Each object is text;
    /// `None` is a free entry.
    fn table_pdf(objects: &[Option<String>]) -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(object.as_ref().map(|text| {
                let at = pdf.len();
                pdf.extend(format!("{} 0 obj\n{text}\nendobj\n", index + 1).bytes());
                at
            }));
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            match offset {
                Some(at) => pdf.extend(format!("{at:010} 00000 n \n").bytes()),
                None => pdf.extend(b"0000000000 00000 f \n"),
            }
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        pdf
    }

    fn stream(dict: &str, data: &str) -> String {
        format!(
            "<< {dict} /Length {} >>\nstream\n{data}\nendstream",
            data.len()
        )
    }

    #[test]
    fn imports_a_page_from_object_streams() {
        let page = import_first_page(&object_stream_pdf(), 100, 1 << 20).unwrap();
        assert_eq!(page.bbox, [0.0, 0.0, 200.0, 100.0]);
        assert_eq!(page.content, b"BT /F1 12 Tf 10 10 Td (Hi) Tj ET\n");
        assert_eq!(page.objects.len(), 1);
        let ids = [42];
        assert_eq!(
            page.serialize(&page.resources, &ids),
            "<< /Font << /F1 42 0 R >> >>"
        );
        assert!(
            page.serialize(&page.objects[0].value, &ids)
                .contains("/BaseFont /Helvetica /Note <612962>")
        );
    }

    #[test]
    fn literal_strings_read_each_end_of_line_as_a_line_feed() {
        let pdf = table_pdf(&[
            Some("<< /Type /Catalog /Pages 2 0 R >>".into()),
            Some("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
            Some(
                "<< /Type /Page /MediaBox [0 0 50 40] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>"
                    .into(),
            ),
            Some("<< /Type /Font /Note (a\r\nb\rc\\\r\nd) /Hex <4142 4> >>".into()),
            Some(stream("", "BT /F1 12 Tf ET")),
        ]);
        let page = import_first_page(&pdf, 100, 1 << 20).unwrap();
        let font = page.serialize(&page.objects[0].value, &[42]);
        assert!(font.contains("/Note <610A620A6364>"), "{font}");
        assert!(font.contains("/Hex <414240>"), "{font}");
    }

    #[test]
    fn reads_predicted_cross_reference_streams() {
        let page = import_first_page(&object_stream_pdf_with(true), 100, 1 << 20).unwrap();
        assert_eq!(page.content, b"BT /F1 12 Tf 10 10 Td (Hi) Tj ET\n");
        assert_eq!(page.objects.len(), 1);
    }

    #[test]
    fn object_headers_and_root_inside_a_stream_do_not_count() {
        // The content stream holds text that looks like a catalog and a
        // trailer; only the cross-reference table finds objects.
        let fake = "9 0 obj << /Type /Catalog /Pages 9 0 R >> endobj trailer << /Root 9 0 R >>";
        let pdf = table_pdf(&[
            Some("<< /Type /Catalog /Pages 2 0 R >>".into()),
            Some("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
            Some("<< /Type /Page /MediaBox [0 0 50 40] /Contents 4 0 R >>".into()),
            Some(stream("", fake)),
        ]);
        let page = import_first_page(&pdf, 100, 1 << 20).unwrap();
        assert_eq!(page.bbox, [0.0, 0.0, 50.0, 40.0]);
        assert_eq!(page.content, format!("{fake}\n").as_bytes());
    }

    #[test]
    fn repeated_unfiltered_contents_pay_each_time() {
        let data = "0 0 m 10 10 l S ".repeat(64);
        let page = |count: usize| {
            let parts = vec!["4 0 R"; count].join(" ");
            table_pdf(&[
                Some("<< /Type /Catalog /Pages 2 0 R >>".into()),
                Some("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
                Some(format!(
                    "<< /Type /Page /MediaBox [0 0 50 40] /Contents [{parts}] >>"
                )),
                Some(stream("", &data)),
            ])
        };
        let part = data.len() + 1;
        let imported = import_first_page(&page(3), 100, 3 * part).unwrap();
        assert_eq!(imported.content.len(), 3 * part);
        assert!(import_first_page(&page(3), 100, 3 * part - 1).is_err());
        let error = import_first_page(&page(5000), 100, 1 << 20).unwrap_err();
        assert!(error.contains("too many bytes"), "{error}");
    }

    #[test]
    fn damaged_cross_reference_data_is_an_error() {
        let good = table_pdf(&[
            Some("<< /Type /Catalog /Pages 2 0 R >>".into()),
            Some("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
            Some("<< /Type /Page /MediaBox [0 0 50 40] >>".into()),
        ]);
        assert!(import_first_page(&good, 100, 1 << 20).is_ok());
        let text = String::from_utf8(good.clone()).unwrap();
        let xref = text.find("xref\n").unwrap();

        let no_startxref = text.replace("startxref", "startxrex");
        let wrong_offset = text.replace(&format!("startxref\n{xref}"), "startxref\n12");
        let bad_entry = text.replacen("00000 n ", "00000 x ", 1);
        let shifted = text.replacen("0000000009 00000 n", "0000000010 00000 n", 1);
        let no_root = text.replace("/Root 1 0 R", "/Rot 1 0 R");
        let encrypted = text.replace("/Root 1 0 R", "/Root 1 0 R /Encrypt 9 0 R");
        let looped = text.replace(" /Root 1 0 R", &format!(" /Root 1 0 R /Prev {xref}"));
        for (name, pdf, expected) in [
            ("no startxref", no_startxref, "startxref"),
            ("wrong offset", wrong_offset, "cross-reference"),
            ("bad entry", bad_entry, "cross-reference table is damaged"),
            ("shifted offset", shifted, "object header"),
            ("no root", no_root, "/Root"),
            ("encrypted", encrypted, "encrypted"),
        ] {
            let error = import_first_page(pdf.as_bytes(), 100, 1 << 20).unwrap_err();
            assert!(error.contains(expected), "{name}: {error}");
        }
        // A /Prev chain that points back to itself ends.
        assert!(import_first_page(looped.as_bytes(), 100, 1 << 20).is_ok());
    }

    #[test]
    fn refuses_damaged_and_unbounded_input() {
        assert!(import_first_page(b"not a pdf", 10, 1000).is_err());
        let pdf = object_stream_pdf();
        assert!(
            import_first_page(&pdf, 0, 1 << 20).is_err(),
            "the object limit"
        );
        assert!(import_first_page(&pdf, 100, 10).is_err(), "the byte limit");
        for end in (0..pdf.len()).step_by(7) {
            let _ = import_first_page(&pdf[..end], 100, 1 << 20);
        }
    }

    #[test]
    fn resolves_indirect_box_coordinates_and_objstm_length() {
        // Put the /Length integer (object 4) and /MediaBox coordinate (object 5) inside an /ObjStm!
        let content = b"BT /F1 12 Tf (Hi) Tj ET";
        let len_str = content.len().to_string();
        let objects = [
            (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
            (
                2,
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 5 0 R 120] >>".to_owned(),
            ),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /Contents 7 0 R >>".to_owned(),
            ),
            (4, len_str),
            (5, "240".to_owned()),
        ];
        let mut header = String::new();
        let mut body = String::new();
        for (num, text) in &objects {
            let _ = write!(header, "{num} {} ", body.len());
            body.push_str(text);
            body.push('\n');
        }
        let stm_data = deflate(format!("{header}{body}").as_bytes());
        let mut pdf = b"%PDF-1.5\n".to_vec();
        let at6 = pdf.len();
        pdf.extend(
            format!(
                "6 0 obj\n<< /Type /ObjStm /N 5 /First {} /Filter /FlateDecode /Length {} >>\nstream\n",
                header.len(),
                stm_data.len()
            )
            .bytes(),
        );
        pdf.extend(&stm_data);
        pdf.extend(b"\nendstream\nendobj\n");
        let at7 = pdf.len();
        pdf.extend(b"7 0 obj\n<< /Length 4 0 R >>\nstream\n");
        pdf.extend(content);
        pdf.extend(b"\nendstream\nendobj\n");
        let at8 = pdf.len();
        let mut rows: Vec<[u8; 6]> = vec![[0, 0, 0, 0, 0xFF, 0xFF]];
        for idx in 0..5u8 {
            rows.push([2, 0, 0, 0, 6, idx]);
        }
        for offset in [at6, at7, at8] {
            let [.., a, b, c, d] = (offset as u64).to_be_bytes();
            rows.push([1, a, b, c, d, 0]);
        }
        let xref_data = rows.concat();
        pdf.extend(
            format!(
                "8 0 obj\n<< /Type /XRef /Root 1 0 R /Size 9 /W [1 4 1] /Length {} >>\nstream\n",
                xref_data.len()
            )
            .bytes(),
        );
        pdf.extend(&xref_data);
        pdf.extend(format!("\nendstream\nendobj\nstartxref\n{at8}\n%%EOF\n").bytes());

        let imported = import_all_pages(&pdf, 10, 100, 1 << 20).unwrap();
        assert_eq!(imported.pages.len(), 1);
        assert_eq!(imported.pages[0].media_box, [0.0, 0.0, 240.0, 120.0]);
        assert_eq!(imported.pages[0].content, b"BT /F1 12 Tf (Hi) Tj ET\n");
    }

    #[test]
    fn preserves_p_resource_name_annots_group_userunit_and_propagates_corrupt_resource() {
        let pdf = table_pdf(&[
            Some("<< /Type /Catalog /Pages 2 0 R >>".into()),
            Some("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
            Some(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /UserUnit 2.5 \
                 /Group << /Type /Group /S /Transparency /CS /DeviceRGB >> \
                 /Annots [5 0 R] \
                 /Resources << /Font << /P 4 0 R >> >> >>"
                    .into(),
            ),
            Some("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into()),
            Some(
                "<< /Type /Annot /Subtype /Link /P 3 0 R /Rect [10 10 80 30] \
                 /A << /S /URI /URI (https://example.org) >> >>"
                    .into(),
            ),
        ]);
        let doc = import_all_pages(&pdf, 10, 100, 1 << 20).unwrap();
        assert_eq!(doc.pages.len(), 1);
        let page = &doc.pages[0];
        let ids: Vec<u32> = (10..10 + doc.objects.len() as u32).collect();
        let res_str = doc.serialize(&page.resources, &ids, &[100]);
        assert!(
            res_str.contains("/Font << /P "),
            "/P font resource name must be preserved: {res_str}"
        );
        assert_eq!(page.user_unit, Some(2.5));
        assert!(page.group.is_some(), "/Group must be preserved");
        assert!(page.annots.is_some(), "/Annots must be preserved");
        // Annotation /P parent backlink must NOT be copied into objects.
        for copied in &doc.objects {
            let s = doc.serialize(&copied.value, &ids, &[100]);
            if s.contains("/Subtype /Link") {
                assert!(
                    !s.contains(" /P "),
                    "annotation /P backlink must be stripped: {s}"
                );
            }
        }

        // Corrupt referenced resource must propagate an error instead of substituting null.
        let corrupt = table_pdf(&[
            Some("<< /Type /Catalog /Pages 2 0 R >>".into()),
            Some("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
            Some(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /Font << /F1 4 0 R >> >> >>"
                    .into(),
            ),
            Some("<< /Type /Font /Broken".into()), // unterminated dict
        ]);
        assert!(
            import_all_pages(&corrupt, 10, 100, 1 << 20).is_err(),
            "corrupt referenced resource must return an error"
        );
    }

    #[test]
    fn rejects_overflowing_xref_stream_index_without_panic() {
        let mut pdf = b"%PDF-1.5\n".to_vec();
        let at1 = pdf.len();
        let rows: Vec<u8> = vec![1, 0, 0, 0, 9, 0, 1, 0, 0, 0, 9, 0];
        pdf.extend(
            format!(
                "1 0 obj\n<< /Type /XRef /Root 1 0 R /Size 2 /Index [4294967295 2] /W [1 4 1] /Length {} >>\nstream\n",
                rows.len()
            )
            .bytes(),
        );
        pdf.extend(&rows);
        pdf.extend(format!("\nendstream\nendobj\nstartxref\n{at1}\n%%EOF\n").bytes());
        assert!(import_first_page(&pdf, 100, 1 << 20).is_err());
    }

    #[test]
    fn footer_page_number_scanner_terminates_on_stray_delimiters() {
        let empty_res = Obj::Dict(Vec::new());
        for block in [
            b"BT /F1 10 Tf ) (1) Tj ET".as_slice(),
            b"BT /F1 10 Tf > (1) Tj ET".as_slice(),
            b")".as_slice(),
            b">".as_slice(),
        ] {
            assert!(
                !is_bare_page_number_block(block, &empty_res, &[]),
                "stray delimiter block must terminate and fail closed"
            );
        }

        let mut content =
            b"/Artifact <</Type /Pagination /Subtype /Footer>> BDC BT /F1 10 Tf ) (1) Tj ET EMC"
                .to_vec();
        let original = content.clone();
        strip_bare_pagination_footer(&mut content, &empty_res, &[]);
        assert_eq!(content, original);

        let mut clean =
            b"/Artifact <</Type /Pagination /Subtype /Footer>> BDC BT /F1 10 Tf (1) Tj ET EMC"
                .to_vec();
        strip_bare_pagination_footer(&mut clean, &empty_res, &[]);
        assert!(clean.is_empty());
    }
}
