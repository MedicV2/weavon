mod reading_order;

use std::io::Write;

use crate::doc::CosDoc;
use crate::error::{CosError, Result};
use crate::geometry::number;
use crate::incremental::IncrementalWriter;
use crate::object::{Dict, Indirect, ObjRef, Object};
use crate::page_range::PageRange;
use crate::pages::Page;
use crate::text::text_string;
use crate::xref::XrefEntry;

/// A clockwise rotation of a page in quarter turns, as the `/Rotate`
/// entry holds it (ISO 32000-1, 7.7.3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rotation {
    /// No rotation.
    Deg0,
    /// A quarter turn.
    Deg90,
    /// A half turn.
    Deg180,
    /// Three quarter turns.
    Deg270,
}

impl Rotation {
    /// Returns the rotation of `degrees` modulo 360, so -90 and 270 both
    /// give [`Rotation::Deg270`]. Returns `None` when `degrees` is not a
    /// multiple of 90.
    pub fn from_degrees(degrees: i64) -> Option<Self> {
        match degrees.rem_euclid(360) {
            0 => Some(Rotation::Deg0),
            90 => Some(Rotation::Deg90),
            180 => Some(Rotation::Deg180),
            270 => Some(Rotation::Deg270),
            _ => None,
        }
    }

    /// Returns the rotation in degrees, which is 0, 90, 180 or 270.
    pub fn degrees(self) -> i64 {
        match self {
            Rotation::Deg0 => 0,
            Rotation::Deg90 => 90,
            Rotation::Deg180 => 180,
            Rotation::Deg270 => 270,
        }
    }

    fn turned(self, by: Rotation) -> Rotation {
        match (self.degrees() + by.degrees()) % 360 {
            0 => Rotation::Deg0,
            90 => Rotation::Deg90,
            180 => Rotation::Deg180,
            _ => Rotation::Deg270,
        }
    }
}

/// How [`rotate_pages`] changes the rotation of a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Turn {
    /// Sets the rotation.
    To(Rotation),
    /// Adds the rotation to the rotation that the page has.
    By(Rotation),
}

/// A rectangle in default user space units, as a `/MediaBox` or a
/// `/CropBox` holds it (ISO 32000-1, 7.9.5). Its coordinates are finite,
/// and its width and its height are above 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    left: f64,
    bottom: f64,
    right: f64,
    top: f64,
}

impl Rect {
    /// Returns the rectangle with the opposite corners (`x1`, `y1`) and
    /// (`x2`, `y2`) in any order. Returns `None` when a coordinate is not
    /// finite, or when the width or the height is 0.
    pub fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Option<Self> {
        if ![x1, y1, x2, y2].iter().all(|value| value.is_finite()) {
            return None;
        }
        Self::ordered(x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2))
    }

    fn ordered(left: f64, bottom: f64, right: f64, top: f64) -> Option<Self> {
        (left < right && bottom < top).then_some(Rect {
            left,
            bottom,
            right,
            top,
        })
    }

    /// Returns the coordinates as `[left, bottom, right, top]`.
    pub fn coords(self) -> [f64; 4] {
        [self.left, self.bottom, self.right, self.top]
    }

    /// Returns the area that this rectangle and `other` share, or `None`
    /// when they share no area.
    pub fn intersect(self, other: Rect) -> Option<Rect> {
        Self::ordered(
            self.left.max(other.left),
            self.bottom.max(other.bottom),
            self.right.min(other.right),
            self.top.min(other.top),
        )
    }

    fn to_object(self) -> Object {
        Object::Array(self.coords().map(number).to_vec())
    }
}

/// A text entry of the document information dictionary (ISO 32000-1,
/// 14.3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InfoKey {
    /// `/Title`.
    Title,
    /// `/Author`.
    Author,
    /// `/Subject`.
    Subject,
    /// `/Keywords`.
    Keywords,
    /// `/Creator`.
    Creator,
    /// `/Producer`.
    Producer,
}

impl InfoKey {
    /// Returns the key without its leading slash.
    pub fn name(self) -> &'static str {
        match self {
            InfoKey::Title => "Title",
            InfoKey::Author => "Author",
            InfoKey::Subject => "Subject",
            InfoKey::Keywords => "Keywords",
            InfoKey::Creator => "Creator",
            InfoKey::Producer => "Producer",
        }
    }
}

/// Writes `doc` to `out` with an incremental update that rotates the pages
/// of `pages`. Each byte of the source stays unchanged.
///
/// The update writes the dictionary of each page with a `/Rotate` entry.
/// With [`Turn::By`], the turn adds to the rotation that the page has
/// from its own dictionary or from an ancestor.
///
/// # Errors
///
/// [`CosError::Pages`] when `pages` does not fit the document,
/// [`CosError::Page`] for [`Turn::By`] on a page whose `/Rotate` is not an
/// integer multiple of 90, and the errors of [`CosDoc::pages`],
/// [`IncrementalWriter::new`] and [`IncrementalWriter::write_to`].
pub fn rotate_pages(
    doc: &CosDoc<'_>,
    pages: &PageRange,
    turn: Turn,
    out: &mut dyn Write,
) -> Result<()> {
    update_pages(doc, pages, out, |page, number| {
        let rotation = match turn {
            Turn::To(rotation) => rotation,
            Turn::By(delta) => rotation_of(doc, page)?
                .ok_or(CosError::Page {
                    number,
                    reason: "the /Rotate value is not a multiple of 90",
                })?
                .turned(delta),
        };
        Ok(("Rotate", Object::Int(rotation.degrees())))
    })
}

/// Writes `doc` to `out` with an incremental update that sets the
/// `/CropBox` of the pages of `pages` to `crop`. Each byte of the source
/// stays unchanged.
///
/// The crop box of each page is the part of `crop` inside the `/MediaBox`
/// of the page, because a viewer clips the crop box to the media box
/// (ISO 32000-1, 14.11.2).
///
/// # Errors
///
/// [`CosError::Pages`] when `pages` does not fit the document,
/// [`CosError::Page`] for a page with no valid `/MediaBox` or whose
/// `/MediaBox` does not overlap `crop`, and the errors of
/// [`CosDoc::pages`], [`IncrementalWriter::new`] and
/// [`IncrementalWriter::write_to`].
pub fn crop_pages(
    doc: &CosDoc<'_>,
    pages: &PageRange,
    crop: Rect,
    out: &mut dyn Write,
) -> Result<()> {
    update_pages(doc, pages, out, |page, number| {
        let media = match page.get(b"MediaBox") {
            Some(media) => rect_of(doc, media)?,
            None => None,
        }
        .ok_or(CosError::Page {
            number,
            reason: "the page has no valid /MediaBox",
        })?;
        let rect = crop.intersect(media).ok_or(CosError::Page {
            number,
            reason: "the crop box does not overlap the /MediaBox",
        })?;
        Ok(("CropBox", rect.to_object()))
    })
}

/// Writes `doc` to `out` with an incremental update that puts the pages in
/// the order of `order`. Each byte of the source stays unchanged.
///
/// The update writes the root node of the page tree with each page as its
/// kid. In a tagged PDF, sibling tags follow the new page order when
/// their page ranges permit it. Tags on the same page keep their order.
/// A page under another node gets the root as its parent, and its
/// dictionary gets the attributes that it inherits (ISO 32000-1, 7.7.3.4).
///
/// # Errors
///
/// [`CosError::Pages`] when `order` does not fit the document or names a
/// page two times, [`CosError::Invalid`] when `order` leaves out a page,
/// and the errors of [`CosDoc::pages`], [`IncrementalWriter::new`] and
/// [`IncrementalWriter::write_to`].
pub fn reorder_pages(doc: &CosDoc<'_>, order: &PageRange, out: &mut dyn Write) -> Result<()> {
    let all = doc.pages()?;
    let order = order.resolve(all.len())?;
    if order.len() != all.len() {
        return Err(CosError::Invalid("the page order leaves out a page"));
    }
    let catalog = doc.catalog()?;
    let root = catalog
        .get_ref(b"Pages")
        .ok_or_else(|| CosError::malformed(0, "the catalog has no /Pages reference"))?;
    let mut node = live_dict(doc, root)?
        .ok_or_else(|| CosError::malformed(0, "the /Pages root is not a dictionary"))?;
    node.insert(
        "Kids",
        Object::Array(order.iter().map(|&i| Object::Ref(all[i].r)).collect()),
    );
    node.insert("Count", Object::Int(all.len() as i64));
    let mut writer = IncrementalWriter::new(doc)?;
    writer.set_object(root, Object::Dict(node));
    if let Some(tree) = catalog.get(b"StructTreeRoot") {
        let ranks = order
            .iter()
            .enumerate()
            .map(|(rank, &i)| (all[i].r, rank))
            .collect();
        reading_order::reorder(doc, &mut writer, tree, &ranks)?;
    }
    for page in all
        .iter()
        .filter(|page| page.dict.get_ref(b"Parent") != Some(root))
    {
        let mut dict = page.materialized();
        dict.insert("Parent", Object::Ref(root));
        writer.set_object(page.r, Object::Dict(dict));
    }
    writer.write_to(out)
}

/// Writes `doc` to `out` with an incremental update of its document
/// information dictionary. Each byte of the source stays unchanged.
///
/// An entry with `Some` text sets the key, and an entry with `None`
/// removes it. Text of printable ASCII characters, tabs and line breaks is
/// written as PDFDocEncoding, and other text as UTF-16BE with a byte order
/// mark (ISO 32000-1, 7.9.2.2). A file with no information dictionary gets
/// a new one, and so does a file whose `/Info` names a free object or an
/// old generation of an object number.
///
/// # Errors
///
/// The errors of [`IncrementalWriter::new`], [`CosDoc::get_object`] and
/// [`IncrementalWriter::write_to`].
pub fn set_info(
    doc: &CosDoc<'_>,
    entries: &[(InfoKey, Option<&str>)],
    out: &mut dyn Write,
) -> Result<()> {
    let mut writer = IncrementalWriter::new(doc)?;
    let (r, mut dict) = match doc.trailer().get(b"Info") {
        Some(Object::Ref(r)) => match live_dict(doc, *r)? {
            Some(dict) => (Some(*r), dict),
            None => (None, Dict::new()),
        },
        Some(Object::Dict(dict)) => (None, dict.clone()),
        _ => (None, Dict::new()),
    };
    for &(key, text) in entries {
        match text {
            Some(text) => dict.insert(key.name(), Object::String(text_string(text))),
            None => dict.remove(key.name().as_bytes()),
        };
    }
    match r {
        Some(r) => writer.set_object(r, Object::Dict(dict)),
        None => {
            let r = writer.add_object(Object::Dict(dict));
            writer.set_info_ref(r);
        }
    }
    writer.write_to(out)
}

/// Returns the dictionary of object `r` when the newest revision holds `r`
/// with its generation. A reference to a free object or to an old
/// generation is null (ISO 32000-1, 7.3.10), and its number can belong to
/// another live object.
fn live_dict(doc: &CosDoc<'_>, r: ObjRef) -> Result<Option<Dict>> {
    let live = match doc.xref_entry(r.num) {
        Some(XrefEntry::InUse { generation, .. }) => generation == r.generation,
        Some(XrefEntry::Compressed { .. }) => r.generation == 0,
        _ => false,
    };
    if !live {
        return Ok(None);
    }
    Ok(doc
        .get_object(r)?
        .as_object()
        .and_then(Object::as_dict)
        .cloned())
}

fn update_pages(
    doc: &CosDoc<'_>,
    pages: &PageRange,
    out: &mut dyn Write,
    mut entry: impl FnMut(&Page, usize) -> Result<(&'static str, Object)>,
) -> Result<()> {
    let all = doc.pages()?;
    let mut writer = IncrementalWriter::new(doc)?;
    for (number, page) in pages.select(&all)? {
        doc.limits().check()?;
        let (key, value) = entry(page, number)?;
        let mut dict = page.dict.clone();
        dict.insert(key, value);
        writer.set_object(page.r, Object::Dict(dict));
    }
    writer.write_to(out)
}

pub(crate) fn rotation_of(doc: &CosDoc<'_>, page: &Page) -> Result<Option<Rotation>> {
    let Some(value) = page.get(b"Rotate") else {
        return Ok(Some(Rotation::Deg0));
    };
    Ok(match doc.resolve(value)? {
        Indirect::Object(Object::Int(degrees)) => Rotation::from_degrees(degrees),
        _ => None,
    })
}

/// Resolves the four coordinates of a PDF rectangle.
/// Returns `None` if the object does not specify a rectangle of positive area.
///
/// # Errors
///
/// Returns the errors of [`CosDoc::resolve`].
pub fn rect_of(doc: &CosDoc<'_>, value: &Object) -> Result<Option<Rect>> {
    let Indirect::Object(Object::Array(items)) = doc.resolve(value)? else {
        return Ok(None);
    };
    if items.len() != 4 {
        return Ok(None);
    }
    let mut numbers = Vec::with_capacity(4);
    for item in &items {
        numbers.push(doc.resolve(item)?.as_object().and_then(Object::as_number));
    }
    Ok(match numbers.as_slice() {
        [Some(x1), Some(y1), Some(x2), Some(y2)] => Rect::new(*x1, *y1, *x2, *y2),
        _ => None,
    })
}
