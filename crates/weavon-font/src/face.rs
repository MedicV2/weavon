//! The SFNT table directory, the basic tables and TrueType outlines.

mod cff_tables;
mod cmap;
mod glyf;
mod metrics;
mod names;

use std::borrow::Cow;
use std::fmt;
use weavon_ast::slicing::SliceExt as _;

pub use cff_tables::CidSystemInfo;
pub(crate) use cff_tables::cff_is_cid_keyed;
use cmap::select_cmap;
use glyf::glyf_has_vector_outline;
pub(crate) use glyf::{GlyphData, comp, parse_composite, parse_simple};

use crate::collection::{self, FaceStyle, TTCF};
use crate::error::{FontError, FontLimits};
use crate::fallback::{ScriptId, is_cluster_visible};
use crate::reader::{i16_at, slice, tag_at, u16_at, u32_at};

/// A glyph index in a font.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GlyphId(pub u16);

/// A glyph bounding box in font units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    /// The minimum x coordinate.
    pub x_min: i16,
    /// The minimum y coordinate.
    pub y_min: i16,
    /// The maximum x coordinate.
    pub x_max: i16,
    /// The maximum y coordinate.
    pub y_max: i16,
}

/// Compact script and Unicode-page coverage summary extracted from a font's
/// `cmap` table for fast system-font indexing and cache serialization.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CoverageSummary {
    /// Bitmask of [`ScriptId`] values covered by this face (`1 << (script as u8)`).
    pub script_mask: u64,
    /// 256-bit bitmap covering BMP 256-code-point pages (`0x0000..=0xFFFF`).
    pub bmp_pages: [u64; 4],
    /// 64-bit bitmap covering SMP 1024-code-point blocks (`0x10000..=0x1FBFF`,
    /// bits `0..=62`) and supplementary ideographic/other planes (`>= 0x20000`,
    /// bit `63`).
    pub smp_pages: u64,
}

impl CoverageSummary {
    /// Marks a mapped Unicode scalar range `start..=end` in the page bitmaps.
    pub fn mark_range(&mut self, start: u32, end: u32) {
        if start > end {
            return;
        }
        if start <= 0xFFFF {
            let first_page = (start >> 8) as usize;
            let last_page = (end.min(0xFFFF) >> 8) as usize;
            for page in first_page..=last_page {
                *self.bmp_pages.at_mut(page / 64) |= 1u64 << (page % 64);
            }
        }
        if end >= 0x10000 {
            let smp_start = start.max(0x10000);
            if smp_start <= 0x1FBFF {
                let first_bit = ((smp_start - 0x10000) >> 10) as usize;
                let last_bit = ((end.min(0x1FBFF) - 0x10000) >> 10) as usize;
                for bit in first_bit..=last_bit.min(62) {
                    self.smp_pages |= 1u64 << bit;
                }
            }
            if end >= 0x20000 {
                self.smp_pages |= 1u64 << 63;
            }
        }
    }

    /// Returns `true` when the font's `cmap` maps at least one code point in
    /// the Unicode page containing `c`.
    pub fn may_cover_char(&self, c: char) -> bool {
        let cp = u32::from(c);
        if cp <= 0xFFFF {
            let page = (cp >> 8) as usize;
            (self.bmp_pages[page / 64] & (1u64 << (page % 64))) != 0
        } else if cp <= 0x1FBFF {
            let bit = ((cp - 0x10000) >> 10) as usize;
            (self.smp_pages & (1u64 << bit)) != 0
        } else {
            (self.smp_pages & (1u64 << 63)) != 0
        }
    }

    /// Returns `true` when the font's page bitmaps cover every visible code
    /// point in `cluster`.
    pub fn may_cover_cluster(&self, cluster: &str) -> bool {
        let mut any = false;
        for c in cluster.chars() {
            if is_cluster_visible(c) {
                any = true;
                if !self.may_cover_char(c) {
                    return false;
                }
            }
        }
        any
    }

    /// Returns `true` when `script` is marked in `script_mask`.
    pub const fn has_script(&self, script: ScriptId) -> bool {
        (self.script_mask & script.bit()) != 0
    }
}

/// The vertical metrics and style values of a font, in font units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VMetrics {
    /// The number of font units in one em.
    pub units_per_em: u16,
    /// The distance from the baseline to the top of the line (positive).
    pub ascender: i16,
    /// The distance from the baseline to the bottom of the line (negative).
    pub descender: i16,
    /// The extra space between lines.
    pub line_gap: i16,
    /// The height of capital letters.
    pub cap_height: i16,
    /// The height of lowercase letters such as `x`.
    pub x_height: i16,
    /// The italic angle in degrees counterclockwise from vertical.
    pub italic_angle: f32,
    /// True when all glyphs have the same advance width.
    pub is_fixed_pitch: bool,
}

/// The kind of glyph outlines in a font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineFormat {
    /// Quadratic outlines in the `glyf` table.
    TrueType,
    /// Cubic outlines in the `CFF ` or `CFF2` table.
    Cff,
    /// Bitmap-only glyphs (`sbix`, `CBDT`/`CBLC`, or `EBDT`/`EBLC`) without
    /// vector `glyf` or `CFF`/`CFF2` outline tables.
    Bitmap,
}

/// Receives the segments of a glyph outline, in font units.
pub trait PathSink {
    /// Starts a new contour at (`x`, `y`).
    fn move_to(&mut self, x: f32, y: f32);
    /// Adds a straight line to (`x`, `y`).
    fn line_to(&mut self, x: f32, y: f32);
    /// Adds a quadratic curve with the control point (`x1`, `y1`).
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32);
    /// Adds a cubic curve with two control points.
    fn cubic_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32);
    /// Closes the current contour.
    fn close(&mut self);
}

/// Table tags.
pub(crate) mod tag {
    pub(crate) const HEAD: [u8; 4] = *b"head";
    pub(crate) const HHEA: [u8; 4] = *b"hhea";
    pub(crate) const MAXP: [u8; 4] = *b"maxp";
    pub(crate) const HMTX: [u8; 4] = *b"hmtx";
    pub(crate) const CMAP: [u8; 4] = *b"cmap";
    pub(crate) const LOCA: [u8; 4] = *b"loca";
    pub(crate) const GLYF: [u8; 4] = *b"glyf";
    pub(crate) const KERN: [u8; 4] = *b"kern";
    pub(crate) const GPOS: [u8; 4] = *b"GPOS";
    pub(crate) const GSUB: [u8; 4] = *b"GSUB";
    pub(crate) const OS2: [u8; 4] = *b"OS/2";
    pub(crate) const POST: [u8; 4] = *b"post";
    pub(crate) const NAME: [u8; 4] = *b"name";
    pub(crate) const CFF: [u8; 4] = *b"CFF ";
    pub(crate) const CFF2: [u8; 4] = *b"CFF2";
    pub(crate) const SBIX: [u8; 4] = *b"sbix";
    pub(crate) const CBDT: [u8; 4] = *b"CBDT";
    pub(crate) const CBLC: [u8; 4] = *b"CBLC";
    pub(crate) const EBDT: [u8; 4] = *b"EBDT";
    pub(crate) const EBLC: [u8; 4] = *b"EBLC";
    pub(crate) const SFNT: [u8; 4] = *b"sfnt";
    pub(crate) const DSIG: [u8; 4] = *b"DSIG";
}

/// The location of a table in the font file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) off: usize,
    pub(crate) len: usize,
}

/// The selected `cmap` subtable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CmapSub {
    span: Span,
    format: u16,
    symbol: bool,
}

/// The parsed table offsets and header values of a font. The index holds no
/// reference, so [`crate::FaceData`] can keep it next to the owned bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FaceIndex {
    /// The offset of the table directory in the file: 0 for a single font.
    pub(crate) dir: usize,
    /// The index of the face in its collection: 0 for a single font.
    pub(crate) face_index: usize,
    /// True when the file is a font collection (`ttcf`).
    pub(crate) in_collection: bool,
    pub(crate) head: Span,
    pub(crate) hhea: Span,
    pub(crate) maxp: Span,
    pub(crate) hmtx: Span,
    pub(crate) loca: Option<Span>,
    pub(crate) glyf: Option<Span>,
    pub(crate) cmap: Option<CmapSub>,
    pub(crate) kern: Option<Span>,
    pub(crate) gpos: Option<Span>,
    pub(crate) gsub: Option<Span>,
    pub(crate) os2: Option<Span>,
    pub(crate) post: Option<Span>,
    pub(crate) name: Option<Span>,
    pub(crate) cff: Option<Span>,
    pub(crate) cff2: Option<Span>,
    pub(crate) units_per_em: u16,
    pub(crate) num_glyphs: u16,
    pub(crate) num_h_metrics: u16,
    pub(crate) loca_long: bool,
    pub(crate) outline: OutlineFormat,
    pub(crate) max_depth: u8,
    /// The `CFF ` table is CID-keyed: its Top DICT has the `ROS` operator.
    pub(crate) cid_keyed: bool,
    /// True when the font contains bitmap glyph tables (`sbix`, `CBDT`/`CBLC`,
    /// or `EBDT`/`EBLC`).
    pub(crate) has_bitmap: bool,
    /// True when the font has no usable vector outlines (`glyf`/`CFF`/`CFF2`)
    /// and relies on bitmap strikes (for example `sbix` or `CBDT`/`CBLC` emoji
    /// fonts, including `sbix` fonts whose `glyf` table holds only empty or
    /// degenerate dummy contours).
    pub(crate) bitmap_only: bool,
}

/// A parsed font that borrows its bytes.
///
/// Parsing checks the table directory and the header tables. Each lookup
/// checks its own bounds, so a damaged glyph or layout table gives `None`,
/// zero or an error, never a panic.
#[derive(Clone, Copy)]
pub struct Face<'a> {
    pub(crate) data: &'a [u8],
    pub(crate) idx: FaceIndex,
}

impl fmt::Debug for Face<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Face")
            .field("len", &self.data.len())
            .field("num_glyphs", &self.idx.num_glyphs)
            .field("outline", &self.idx.outline)
            .finish()
    }
}

fn bad(tag: [u8; 4], reason: &'static str) -> FontError {
    FontError::BadTable { tag, reason }
}

/// Reads the table records of the directory at `dir`. The offsets in the
/// records count from the start of the file, also in a collection.
fn table_records(
    data: &[u8],
    dir: usize,
    limits: &FontLimits,
) -> Result<Vec<([u8; 4], Span)>, FontError> {
    let magic = u32_at(data, dir).ok_or(FontError::Truncated(tag::SFNT))?;
    match magic {
        0x0001_0000 | 0x7472_7565 | 0x4F54_544F => {}
        TTCF => return Err(FontError::BadCollection("a face is a nested collection")),
        other => return Err(FontError::BadMagic(other)),
    }
    let num_tables = u16_at(data, dir + 4).ok_or(FontError::Truncated(tag::SFNT))?;
    if num_tables > limits.max_table_count {
        return Err(FontError::TooManyTables(num_tables));
    }
    let mut tables: Vec<([u8; 4], Span)> = Vec::with_capacity(usize::from(num_tables));
    for i in 0..usize::from(num_tables) {
        let rec = dir + 12 + 16 * i;
        let t = tag_at(data, rec).ok_or(FontError::Truncated(tag::SFNT))?;
        let off = u32_at(data, rec + 8).ok_or(FontError::Truncated(tag::SFNT))?;
        let len = u32_at(data, rec + 12).ok_or(FontError::Truncated(tag::SFNT))?;
        let off = usize::try_from(off).map_err(|_| FontError::Truncated(t))?;
        let len = usize::try_from(len).map_err(|_| FontError::Truncated(t))?;
        if slice(data, off, len).is_none() {
            return Err(FontError::Truncated(t));
        }
        tables.push((t, Span { off, len }));
    }
    Ok(tables)
}

impl<'a> Face<'a> {
    /// Parses a TrueType or OpenType font. For a font collection (`.ttc`,
    /// `.otc`), parses the first face; [`Face::parse_index`] selects another
    /// face.
    ///
    /// # Errors
    ///
    /// Returns an error if the font is larger than a limit, if a required
    /// table is missing, or if a header table is truncated or not valid.
    pub fn parse(data: &'a [u8], limits: &FontLimits) -> Result<Self, FontError> {
        Self::parse_index(data, 0, limits)
    }

    /// Parses the face at `index` of a font collection. Index 0 is the only
    /// face of a single font.
    ///
    /// # Errors
    ///
    /// Returns [`FontError::FaceIndexOutOfRange`] for an index that the file
    /// does not have, an error for a damaged collection header, or the
    /// error of [`Face::parse`].
    pub fn parse_index(
        data: &'a [u8],
        index: usize,
        limits: &FontLimits,
    ) -> Result<Self, FontError> {
        let (dir, in_collection) = collection::directory(data, index, limits)?;
        Self::parse_at(data, dir, index, in_collection, limits)
    }

    /// Parses the face whose table directory starts at `dir`. The caller
    /// checks the size of the file.
    pub(crate) fn parse_at(
        data: &'a [u8],
        dir: usize,
        face_index: usize,
        in_collection: bool,
        limits: &FontLimits,
    ) -> Result<Self, FontError> {
        let tables = table_records(data, dir, limits)?;
        let find = |t: [u8; 4]| tables.iter().find(|(x, _)| *x == t).map(|(_, s)| *s);
        let need = |t: [u8; 4]| find(t).ok_or(FontError::MissingTable(t));
        let get = |s: Span| data.get(s.off..s.off + s.len).unwrap_or_default();

        let head = need(tag::HEAD)?;
        let head_d = get(head);
        if head_d.len() < 54 {
            return Err(FontError::Truncated(tag::HEAD));
        }
        let units_per_em = u16_at(head_d, 18).unwrap_or(0);
        if !(16..=16384).contains(&units_per_em) {
            return Err(bad(tag::HEAD, "unitsPerEm is out of range"));
        }
        let loca_long = match i16_at(head_d, 50) {
            Some(0) => false,
            Some(1) => true,
            _ => return Err(bad(tag::HEAD, "indexToLocFormat is not 0 or 1")),
        };
        let maxp = need(tag::MAXP)?;
        let num_glyphs = u16_at(get(maxp), 4).ok_or(FontError::Truncated(tag::MAXP))?;
        if num_glyphs == 0 {
            return Err(bad(tag::MAXP, "the font has no glyphs"));
        }
        if num_glyphs > limits.max_glyphs {
            return Err(FontError::TooManyGlyphs(num_glyphs));
        }
        let hhea = need(tag::HHEA)?;
        let hhea_d = get(hhea);
        if hhea_d.len() < 36 {
            return Err(FontError::Truncated(tag::HHEA));
        }
        let num_h_metrics = u16_at(hhea_d, 34).unwrap_or(0);
        if num_h_metrics == 0 || num_h_metrics > num_glyphs {
            return Err(bad(tag::HHEA, "numberOfHMetrics is out of range"));
        }
        let hmtx = need(tag::HMTX)?;
        if hmtx.len < 4 * usize::from(num_h_metrics) {
            return Err(FontError::Truncated(tag::HMTX));
        }
        let has_cff = find(tag::CFF).is_some() || find(tag::CFF2).is_some();
        let has_glyf = find(tag::GLYF).is_some() && find(tag::LOCA).is_some();
        let has_color_bitmap =
            find(tag::SBIX).is_some() || find(tag::CBDT).is_some() || find(tag::CBLC).is_some();
        let has_bitmap = has_color_bitmap || find(tag::EBDT).is_some() || find(tag::EBLC).is_some();
        let outline = if has_cff {
            OutlineFormat::Cff
        } else if has_glyf {
            OutlineFormat::TrueType
        } else if has_bitmap {
            OutlineFormat::Bitmap
        } else {
            OutlineFormat::TrueType
        };
        let (loca, glyf) = match outline {
            OutlineFormat::Cff => (find(tag::LOCA), find(tag::GLYF)),
            OutlineFormat::Bitmap => (None, None),
            OutlineFormat::TrueType => {
                let loca = need(tag::LOCA)?;
                let glyf = need(tag::GLYF)?;
                let entry = if loca_long { 4 } else { 2 };
                if loca.len < (usize::from(num_glyphs) + 1) * entry {
                    return Err(FontError::Truncated(tag::LOCA));
                }
                (Some(loca), Some(glyf))
            }
        };
        let bitmap_only = match outline {
            OutlineFormat::Bitmap => true,
            OutlineFormat::Cff => false,
            OutlineFormat::TrueType => {
                if !has_color_bitmap {
                    false
                } else if let (Some(loca_span), Some(glyf_span)) = (loca, glyf) {
                    let start_gid = if num_glyphs > 1 { 1 } else { 0 };
                    let total = usize::from(num_glyphs - start_gid).max(1);
                    let mut vector = 0usize;
                    for gid in start_gid..num_glyphs {
                        if glyf_has_vector_outline(data, loca_span, glyf_span, loca_long, gid) {
                            vector += 1;
                        }
                    }
                    vector == 0 || vector * 2 < total
                } else {
                    true
                }
            }
        };
        let cmap = find(tag::CMAP).and_then(|s| {
            let mut sub = select_cmap(get(s))?;
            sub.span.off += s.off;
            Some(sub)
        });
        Ok(Self {
            data,
            idx: FaceIndex {
                dir,
                face_index,
                in_collection,
                head,
                hhea,
                maxp,
                hmtx,
                loca,
                glyf,
                cmap,
                kern: find(tag::KERN),
                gpos: find(tag::GPOS),
                gsub: find(tag::GSUB),
                os2: find(tag::OS2),
                post: find(tag::POST),
                name: find(tag::NAME),
                cff: find(tag::CFF),
                cff2: find(tag::CFF2),
                units_per_em,
                num_glyphs,
                num_h_metrics,
                loca_long,
                outline,
                max_depth: limits.max_composite_depth,
                cid_keyed: find(tag::CFF).is_some_and(|span| cff_is_cid_keyed(get(span))),
                has_bitmap,
                bitmap_only,
            },
        })
    }

    /// Returns the bytes of the table at `span`.
    pub(crate) fn table(&self, span: Span) -> &'a [u8] {
        self.data
            .get(span.off..span.off.saturating_add(span.len))
            .unwrap_or_default()
    }

    /// Returns the bytes of an optional table, or an empty slice.
    pub(crate) fn opt_table(&self, span: Option<Span>) -> &'a [u8] {
        span.map_or(&[], |s| self.table(s))
    }

    /// Returns the index of the face in its font collection, or 0 for a
    /// single font.
    pub fn collection_index(&self) -> usize {
        self.idx.face_index
    }

    /// Returns true when the face is part of a font collection (`ttcf`).
    pub fn is_collection_face(&self) -> bool {
        self.idx.in_collection
    }

    /// Returns the weight, slope and width of the face.
    ///
    /// The values come from `OS/2` (`usWeightClass`, `usWidthClass` and the
    /// italic and oblique bits of `fsSelection`). Without a valid `OS/2`
    /// table, the bold and italic bits of `head.macStyle` give the values.
    pub fn style(&self) -> FaceStyle {
        let os2 = self.opt_table(self.idx.os2);
        let head = self.table(self.idx.head);
        let mac_style = u16_at(head, 44).unwrap_or(0);
        let weight = u16_at(os2, 4)
            .filter(|w| (1..=1000).contains(w))
            .unwrap_or(if mac_style & 0x01 != 0 { 700 } else { 400 });
        let width = u16_at(os2, 6).filter(|w| (1..=9).contains(w)).unwrap_or(5);
        let selection = u16_at(os2, 62).unwrap_or(0);
        let italic = selection & 0x0201 != 0 || mac_style & 0x02 != 0;
        FaceStyle {
            weight,
            italic,
            width,
        }
    }

    /// Returns the serif vs sans-serif classification from the `OS/2` table
    /// (`sFamilyClass` and `PANOSE` Latin Text serif style), or `None` when
    /// neither field specifies a serif or sans-serif class.
    ///
    /// Returns `Some(true)` for serif faces and `Some(false)` for sans-serif
    /// faces.
    pub fn os2_is_serif(&self) -> Option<bool> {
        let os2 = self.opt_table(self.idx.os2);
        if let Some(sfc) = u16_at(os2, 30) {
            match sfc >> 8 {
                1..=5 | 7 => return Some(true),
                8 => return Some(false),
                _ => {}
            }
        }
        if let (Some(&family_type), Some(&serif_style)) = (os2.get(32), os2.get(33))
            && family_type == 2
        {
            match serif_style {
                2..=10 => return Some(true),
                11..=15 => return Some(false),
                _ => {}
            }
        }
        None
    }

    /// Returns the face as a standalone TrueType or OpenType font.
    ///
    /// A single font comes back as its own bytes. A face of a collection
    /// comes back as a new SFNT file with a copy of each of its tables
    /// (without `DSIG`, because the signature is not valid for the copy),
    /// so a PDF can embed it or another parser can read it.
    ///
    /// # Errors
    ///
    /// Returns an error if the table directory is damaged, or if the
    /// tables together are larger than the collection file.
    pub fn standalone_sfnt(&self) -> Result<Cow<'a, [u8]>, FontError> {
        if !self.idx.in_collection {
            return Ok(Cow::Borrowed(self.data));
        }
        let limits = FontLimits {
            max_table_count: u16::MAX,
            ..FontLimits::default()
        };
        let records = table_records(self.data, self.idx.dir, &limits)?;
        let version = u32_at(self.data, self.idx.dir).ok_or(FontError::Truncated(tag::SFNT))?;
        let mut total = 0usize;
        let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::with_capacity(records.len());
        for (t, span) in records {
            if t == tag::DSIG || tables.iter().any(|(seen, _)| *seen == t) {
                continue;
            }
            // Tables can share bytes, but one face never needs more bytes
            // than the whole file has.
            total = total.saturating_add(span.len);
            if total > self.data.len() {
                return Err(bad(
                    tag::SFNT,
                    "the tables of the face are larger than the file",
                ));
            }
            tables.push((t, self.table(span).to_vec()));
        }
        crate::subset::build_sfnt_version(version, tables).map(Cow::Owned)
    }

    /// Returns the kind of outlines of the font.
    pub fn outline_format(&self) -> OutlineFormat {
        self.idx.outline
    }

    /// Returns `true` when the font has no usable vector outlines (`glyf`,
    /// `CFF `, or `CFF2`) and relies on bitmap tables (`sbix`, `CBDT`/`CBLC`,
    /// or `EBDT`/`EBLC`).
    pub fn is_bitmap_only(&self) -> bool {
        self.idx.bitmap_only
    }

    /// Returns `true` when the font carries embeddable vector outlines.
    pub fn has_vector_outlines(&self) -> bool {
        !self.idx.bitmap_only
    }

    /// Returns `true` when the font contains any bitmap glyph table (`sbix`,
    /// `CBDT`, `CBLC`, `EBDT`, or `EBLC`).
    pub fn has_bitmap_tables(&self) -> bool {
        self.idx.has_bitmap
    }

    /// Returns `true` when glyph `g` has a non-degenerate vector outline.
    pub fn has_glyph_outline(&self, g: GlyphId) -> bool {
        if g.0 >= self.idx.num_glyphs {
            return false;
        }
        match self.idx.outline {
            OutlineFormat::Bitmap => false,
            OutlineFormat::Cff => true,
            OutlineFormat::TrueType => {
                let (Some(loca), Some(glyf)) = (self.idx.loca, self.idx.glyf) else {
                    return false;
                };
                glyf_has_vector_outline(self.data, loca, glyf, self.idx.loca_long, g.0)
            }
        }
    }

    /// Returns `true` when the `CFF ` table is CID-keyed. The glyphs of
    /// such a font have CIDs that can differ from the glyph IDs.
    pub fn is_cid_keyed_cff(&self) -> bool {
        self.idx.cid_keyed
    }

    /// Returns the number of font units in one em.
    pub fn units_per_em(&self) -> u16 {
        self.idx.units_per_em
    }

    /// Returns the number of glyphs.
    pub fn num_glyphs(&self) -> u16 {
        self.idx.num_glyphs
    }
}
