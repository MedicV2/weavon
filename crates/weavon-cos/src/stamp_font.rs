use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use weavon_core::shared::sha256;

use crate::error::{CosError, Result};
use crate::filters::flate_encode;
use crate::font::{Font, StandardFont};
use crate::geometry::number;
use crate::object::{Dict, Name, Object, PdfString};
use crate::overlay::{Node, Overlay, Stream};

/// The font of a text stamp.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum StampFont {
    /// A standard font that the file names but does not hold. PDF/A and
    /// PDF/UA need each font in the file, so use
    /// [`StampFont::Embedded`] for such a file.
    Standard(StandardFont),
    /// A TrueType font program that the stamp puts in the file.
    Embedded(EmbeddedFont),
}

impl From<StandardFont> for StampFont {
    fn from(font: StandardFont) -> Self {
        StampFont::Standard(font)
    }
}

/// A TrueType font program for a text stamp, with the glyph and the
/// advance width of each character of the stamp text. The stamp puts it
/// in the file as a `Type0` font with the `Identity-H` encoding (ISO
/// 32000-1, 9.7.4 and 9.7.6), so a code of the text is a glyph ID of the
/// program.
///
/// The lengths are in thousandths of an em.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct EmbeddedFont {
    /// The PostScript name, such as `Arimo-Regular`. The stamp puts a
    /// subset tag of six capital letters before it.
    pub name: String,
    /// The TrueType font program, for `/FontFile2`.
    pub program: Vec<u8>,
    /// The glyph ID and the advance width of each character.
    pub glyphs: BTreeMap<char, (u16, f64)>,
    /// The height above the baseline.
    pub ascent: f64,
    /// The depth below the baseline, as a negative number.
    pub descent: f64,
    /// The height of a capital letter.
    pub cap_height: f64,
    /// The box of the glyphs: left, bottom, right and top.
    pub bbox: [f64; 4],
    /// The angle of italic text in degrees counterclockwise from the
    /// vertical.
    pub italic_angle: f64,
}

impl EmbeddedFont {
    /// Returns the font with no glyph and no metrics.
    pub fn new(name: impl Into<String>, program: Vec<u8>) -> Self {
        EmbeddedFont {
            name: name.into(),
            program,
            glyphs: BTreeMap::new(),
            ascent: 0.0,
            descent: 0.0,
            cap_height: 0.0,
            bbox: [0.0; 4],
            italic_angle: 0.0,
        }
    }
}

impl fmt::Debug for EmbeddedFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmbeddedFont")
            .field("name", &self.name)
            .field("program", &format_args!("{} bytes", self.program.len()))
            .field("glyphs", &self.glyphs.len())
            .finish_non_exhaustive()
    }
}

pub(crate) struct Lettering {
    pub(crate) font: Object,
    pub(crate) encoded: PdfString,
    pub(crate) width: f64,
    pub(crate) ascent: f64,
    pub(crate) descent: f64,
}

fn no_glyph() -> CosError {
    CosError::Invalid("the font has no glyph for a character of the stamp text")
}

impl StampFont {
    pub(crate) fn letter(
        &self,
        overlay: &mut Overlay<'_, '_>,
        text: &str,
        size: f64,
    ) -> Result<Lettering> {
        let scale = size / 1000.0;
        match self {
            StampFont::Standard(font) => {
                let metrics = Font::standard(*font);
                let encoded = metrics.encode(text).ok_or_else(no_glyph)?;
                let r = overlay.add(Node::Object(Object::Dict(font.dict())))?;
                Ok(Lettering {
                    font: Object::Ref(r),
                    width: metrics.text_width(&encoded) * scale,
                    ascent: metrics.ascent * scale,
                    descent: metrics.descent * scale,
                    encoded: PdfString::literal(encoded),
                })
            }
            StampFont::Embedded(font) => font.letter(overlay, text, scale),
        }
    }
}

impl EmbeddedFont {
    fn letter(&self, overlay: &mut Overlay<'_, '_>, text: &str, scale: f64) -> Result<Lettering> {
        let metrics = [
            self.ascent,
            self.descent,
            self.cap_height,
            self.italic_angle,
        ];
        let mut numbers = metrics
            .iter()
            .chain(&self.bbox)
            .chain(self.glyphs.values().map(|(_, width)| width));
        if self.program.is_empty() || !numbers.all(|value| value.is_finite()) {
            return Err(CosError::Invalid(
                "the stamp font has no program or a number that is not finite",
            ));
        }
        let mut encoded = Vec::with_capacity(text.len() * 2);
        let mut width = 0.0;
        for c in text.chars() {
            let &(glyph, advance) = self.glyphs.get(&c).ok_or_else(no_glyph)?;
            encoded.extend(glyph.to_be_bytes());
            width += advance;
        }
        let name = Name::from(self.tagged_name().as_str());
        let mut program = Dict::new();
        program.insert("Filter", Object::Name(Name::from("FlateDecode")));
        program.insert("Length1", Object::Int(self.program.len() as i64));
        let program = Stream::owned(program, flate_encode(&self.program)?);
        let program = overlay.add(Node::Stream(program))?;
        let mut descriptor = Dict::new();
        descriptor.insert("Type", Object::Name(Name::from("FontDescriptor")));
        descriptor.insert("FontName", Object::Name(name.clone()));
        descriptor.insert("Flags", Object::Int(4));
        descriptor.insert("FontBBox", Object::Array(self.bbox.map(number).to_vec()));
        descriptor.insert("ItalicAngle", number(self.italic_angle));
        descriptor.insert("Ascent", number(self.ascent));
        descriptor.insert("Descent", number(self.descent));
        descriptor.insert("CapHeight", number(self.cap_height));
        descriptor.insert("StemV", Object::Int(80));
        descriptor.insert("FontFile2", Object::Ref(program));
        let descriptor = overlay.add(Node::Object(Object::Dict(descriptor)))?;
        let mut system = Dict::new();
        system.insert("Registry", Object::String(PdfString::literal("Adobe")));
        system.insert("Ordering", Object::String(PdfString::literal("Identity")));
        system.insert("Supplement", Object::Int(0));
        let by_glyph = self.by_glyph();
        let widths = by_glyph
            .iter()
            .flat_map(|(&glyph, &(_, width))| {
                [
                    Object::Int(i64::from(glyph)),
                    Object::Array(vec![number(width)]),
                ]
            })
            .collect();
        let mut cid_font = Dict::new();
        cid_font.insert("Type", Object::Name(Name::from("Font")));
        cid_font.insert("Subtype", Object::Name(Name::from("CIDFontType2")));
        cid_font.insert("BaseFont", Object::Name(name.clone()));
        cid_font.insert("CIDSystemInfo", Object::Dict(system));
        cid_font.insert("FontDescriptor", Object::Ref(descriptor));
        cid_font.insert("W", Object::Array(widths));
        cid_font.insert("CIDToGIDMap", Object::Name(Name::from("Identity")));
        let cid_font = overlay.add(Node::Object(Object::Dict(cid_font)))?;
        let mut cmap = Dict::new();
        cmap.insert("Filter", Object::Name(Name::from("FlateDecode")));
        let cmap = Stream::owned(cmap, flate_encode(&to_unicode(&by_glyph))?);
        let to_unicode = overlay.add(Node::Stream(cmap))?;
        let mut font = Dict::new();
        font.insert("Type", Object::Name(Name::from("Font")));
        font.insert("Subtype", Object::Name(Name::from("Type0")));
        font.insert("BaseFont", Object::Name(name));
        font.insert("Encoding", Object::Name(Name::from("Identity-H")));
        font.insert(
            "DescendantFonts",
            Object::Array(vec![Object::Ref(cid_font)]),
        );
        font.insert("ToUnicode", Object::Ref(to_unicode));
        let font = overlay.add(Node::Object(Object::Dict(font)))?;
        Ok(Lettering {
            font: Object::Ref(font),
            encoded: PdfString::hex(encoded),
            width: width * scale,
            ascent: self.ascent * scale,
            descent: self.descent * scale,
        })
    }

    fn by_glyph(&self) -> BTreeMap<u16, (char, f64)> {
        let mut out = BTreeMap::new();
        for (&c, &(glyph, width)) in &self.glyphs {
            out.entry(glyph).or_insert((c, width));
        }
        out
    }

    /// See ISO 32000-1, 9.6.4.
    fn tagged_name(&self) -> String {
        let tag: String = sha256(&self.program)[..6]
            .iter()
            .map(|byte| char::from(b'A' + byte % 26))
            .collect();
        let base: String = self
            .name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .take(48)
            .collect();
        if base.is_empty() {
            return format!("{tag}+Font");
        }
        format!("{tag}+{base}")
    }
}

/// See ISO 32000-1, 9.10.3.
fn to_unicode(by_glyph: &BTreeMap<u16, (char, f64)>) -> Vec<u8> {
    let mut out = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    let entries: Vec<(u16, char)> = by_glyph
        .iter()
        .map(|(&glyph, &(c, _))| (glyph, c))
        .collect();
    for block in entries.chunks(100) {
        let _ = writeln!(out, "{} beginbfchar", block.len());
        for (glyph, c) in block {
            let _ = write!(out, "<{glyph:04X}> <");
            for unit in c.encode_utf16(&mut [0; 2]) {
                let _ = write!(out, "{unit:04X}");
            }
            out.push_str(">\n");
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out.into_bytes()
}
