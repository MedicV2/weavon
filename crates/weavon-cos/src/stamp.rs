use std::io::Write;

use crate::content;
use crate::doc::CosDoc;
use crate::edit::{Rect, Rotation, rect_of, rotation_of};
use crate::error::{CosError, Result};
use crate::filters::flate_encode;
use crate::font::{Font, StandardFont};
use crate::geometry::{Matrix, number};
use crate::object::{Dict, Name, Object, PdfString};
use crate::overlay::{Node, Overlay, Stream};
use crate::page_edit::PageEdit;
use crate::page_range::PageRange;
use crate::pages::Page;

/// A stamp with its content, its place on the page, its opacity, its
/// rotation and its layer.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Stamp {
    /// What the stamp shows.
    pub content: StampContent,
    /// Where the stamp goes on the page as a viewer shows it.
    pub placement: Placement,
    /// The opacity from 0 (invisible) to 1 (opaque).
    pub opacity: f64,
    /// The counterclockwise rotation in degrees around the center of the
    /// stamp.
    pub rotation: f64,
    /// Over or under the page content.
    pub layer: Layer,
}

impl Stamp {
    /// Returns an opaque stamp at the center of the page, over the page
    /// content, with no rotation.
    pub fn new(content: StampContent) -> Self {
        Stamp {
            content,
            placement: Placement::Center,
            opacity: 1.0,
            rotation: 0.0,
            layer: Layer::Foreground,
        }
    }
}

/// What a stamp shows.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum StampContent {
    /// One line of text.
    Text(TextStamp),
    /// An image.
    Image(ImageStamp),
}

/// One line of text in a standard font.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TextStamp {
    /// The text. A character that the WinAnsi encoding does not have shows
    /// as `?`.
    pub text: String,
    /// The font.
    pub font: StandardFont,
    /// The font size in points.
    pub size: f64,
    /// The red, green and blue components, each from 0 to 1.
    pub color: [f64; 3],
}

impl TextStamp {
    /// Returns black text.
    pub fn new(text: impl Into<String>, font: StandardFont, size: f64) -> Self {
        TextStamp {
            text: text.into(),
            font,
            size,
            color: [0.0; 3],
        }
    }
}

/// An image and its size on the page.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ImageStamp {
    /// The pixels.
    pub image: StampImage,
    /// The width on the page in points.
    pub width: f64,
    /// The height on the page in points.
    pub height: f64,
}

impl ImageStamp {
    /// Returns the image with the size `width` by `height` points.
    pub fn new(image: StampImage, width: f64, height: f64) -> Self {
        ImageStamp {
            image,
            width,
            height,
        }
    }
}

/// The pixels of an image stamp.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StampImage {
    /// Rows of 8-bit red, green and blue samples, from the top row.
    Rgb {
        /// The number of pixels in a row.
        width: u32,
        /// The number of rows.
        height: u32,
        /// One red, one green and one blue byte for each pixel, row by row
        /// from the top.
        pixels: Vec<u8>,
    },
    /// Rows of 8-bit gray samples, from the top row.
    Gray {
        /// The number of pixels in a row.
        width: u32,
        /// The number of rows.
        height: u32,
        /// One gray byte for each pixel, row by row from the top.
        pixels: Vec<u8>,
    },
    /// A baseline or progressive JPEG file of 8-bit samples.
    Jpeg(Vec<u8>),
}

/// Where a stamp goes on the page as a viewer shows it, after the
/// `/Rotate` of the page.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Placement {
    /// The lower-left corner of the stamp at (`x`, `y`) points from the
    /// lower-left corner of the page.
    At {
        /// The distance from the left edge.
        x: f64,
        /// The distance from the bottom edge.
        y: f64,
    },
    /// At the center of the page.
    Center,
    /// At the center of the page, along the diagonal from the lower-left
    /// corner to the upper-right corner.
    Diagonal,
    /// At the center of the top edge, half an inch from it.
    Header,
    /// At the center of the bottom edge, half an inch from it.
    Footer,
}

/// Where a stamp goes in the drawing order of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
    /// Over the page content.
    Foreground,
    /// Under the page content.
    Background,
}

const MARGIN: f64 = 36.0;

/// Stamps each page of `pages` and writes the source and an incremental
/// update to `out`.
///
/// The update puts the content of each page between `q` and `Q`, so a
/// change of the graphics state in the page content does not change the
/// stamp. The resources of the stamp get names that the page does not
/// use.
///
/// # Errors
///
/// [`CosError::Invalid`] for a number that is not finite, an opacity or a
/// color component outside 0 to 1, a size of 0 or less, empty text, a
/// character that the font cannot show, image data that does not fit its
/// size, or JPEG data with no frame header, scan or end of image marker.
/// [`CosError::Page`] for a page with no valid `/MediaBox` and no valid
/// `/CropBox`, or whose `/CropBox` does not overlap its `/MediaBox`.
/// [`CosError::Pages`] when `pages` does not fit the document, and the
/// errors of [`CosDoc::pages`] and of
/// [`IncrementalWriter::write_to`](crate::IncrementalWriter::write_to).
pub fn stamp_pages(
    doc: &CosDoc<'_>,
    pages: &PageRange,
    stamp: &Stamp,
    out: &mut dyn Write,
) -> Result<()> {
    let mut overlay = Overlay::new(doc);
    let drawing = Drawing::new(&mut overlay, stamp)?;
    let all = doc.pages()?;
    for (number, page) in pages.select(&all)? {
        overlay.limits().check()?;
        let page_box = visible_box(doc, page, number)?;
        let turn = rotation_of(doc, page)?.unwrap_or(Rotation::Deg0);
        let mut edit = PageEdit::new(&overlay, page)?;
        let bytes = drawing.draw(&overlay, &mut edit, page_box.coords(), turn, stamp)?;
        match stamp.layer {
            Layer::Foreground => edit.draw_over(&bytes),
            Layer::Background => edit.draw_under(&bytes),
        }
        edit.finish(&mut overlay)?;
    }
    overlay.write_update(out)
}

/// Returns the part of the page that a viewer shows, which is the
/// `/CropBox` clipped to the `/MediaBox` (ISO 32000-1, 14.11.2.1).
fn visible_box(doc: &CosDoc<'_>, page: &Page, number: usize) -> Result<Rect> {
    let refuse = |reason| CosError::Page { number, reason };
    let rect = |key: &[u8]| page.get(key).map_or(Ok(None), |value| rect_of(doc, value));
    match (rect(b"MediaBox")?, rect(b"CropBox")?) {
        (Some(media), Some(crop)) => media
            .intersect(crop)
            .ok_or_else(|| refuse("the /CropBox does not overlap the /MediaBox")),
        (media, crop) => media
            .or(crop)
            .ok_or_else(|| refuse("the page has no valid /MediaBox")),
    }
}

struct Drawing {
    width: f64,
    height: f64,
    kind: Kind,
}

enum Kind {
    Text {
        font: Object,
        encoded: Vec<u8>,
        size: f64,
        baseline: f64,
        color: [f64; 3],
    },
    Image(Object),
}

impl Drawing {
    fn new(overlay: &mut Overlay<'_, '_>, stamp: &Stamp) -> Result<Drawing> {
        if !(0.0..=1.0).contains(&stamp.opacity) {
            return Err(CosError::Invalid("the opacity is not a number from 0 to 1"));
        }
        if !stamp.rotation.is_finite() {
            return Err(CosError::Invalid("the rotation is not a finite number"));
        }
        if let Placement::At { x, y } = stamp.placement
            && !(x.is_finite() && y.is_finite())
        {
            return Err(CosError::Invalid("the position is not a finite number"));
        }
        match &stamp.content {
            StampContent::Text(text) => {
                if !(text.size.is_finite() && text.size > 0.0) {
                    return Err(CosError::Invalid("the font size is not a number above 0"));
                }
                if !text.color.iter().all(|part| (0.0..=1.0).contains(part)) {
                    return Err(CosError::Invalid(
                        "a color component is not a number from 0 to 1",
                    ));
                }
                if text.text.is_empty() {
                    return Err(CosError::Invalid("the stamp text is empty"));
                }
                let metrics = Font::standard(text.font);
                let encoded = metrics.encode(&text.text).ok_or(CosError::Invalid(
                    "the font has no glyph for a character of the stamp text",
                ))?;
                let font = overlay.add(Node::Object(Object::Dict(text.font.dict())))?;
                Ok(Drawing {
                    width: metrics.text_width(&encoded) * text.size / 1000.0,
                    height: (metrics.ascent - metrics.descent) * text.size / 1000.0,
                    kind: Kind::Text {
                        font: Object::Ref(font),
                        encoded,
                        size: text.size,
                        baseline: -metrics.descent * text.size / 1000.0,
                        color: text.color,
                    },
                })
            }
            StampContent::Image(image) => {
                if !(image.width.is_finite()
                    && image.width > 0.0
                    && image.height.is_finite()
                    && image.height > 0.0)
                {
                    return Err(CosError::Invalid("the image size is not a number above 0"));
                }
                let stream = image_stream(&image.image)?;
                let image_ref = overlay.add(Node::Stream(stream))?;
                Ok(Drawing {
                    width: image.width,
                    height: image.height,
                    kind: Kind::Image(Object::Ref(image_ref)),
                })
            }
        }
    }

    fn draw(
        &self,
        overlay: &Overlay<'_, '_>,
        edit: &mut PageEdit,
        [x0, y0, x1, y1]: [f64; 4],
        turn: Rotation,
        stamp: &Stamp,
    ) -> Result<Vec<u8>> {
        let (shown_width, shown_height) = match turn {
            Rotation::Deg90 | Rotation::Deg270 => (y1 - y0, x1 - x0),
            _ => (x1 - x0, y1 - y0),
        };
        let (corner_x, corner_y) = match turn {
            Rotation::Deg0 => (x0, y0),
            Rotation::Deg90 => (x1, y0),
            Rotation::Deg180 => (x1, y1),
            Rotation::Deg270 => (x0, y1),
        };
        let shown_to_user =
            Matrix::rotate(turn.degrees() as f64).then(Matrix::translate(corner_x, corner_y));
        let (center_x, center_y, angle) = match stamp.placement {
            Placement::At { x, y } => (x + self.width / 2.0, y + self.height / 2.0, 0.0),
            Placement::Center => (shown_width / 2.0, shown_height / 2.0, 0.0),
            Placement::Diagonal => (
                shown_width / 2.0,
                shown_height / 2.0,
                shown_height.atan2(shown_width).to_degrees(),
            ),
            Placement::Header => (
                shown_width / 2.0,
                shown_height - MARGIN - self.height / 2.0,
                0.0,
            ),
            Placement::Footer => (shown_width / 2.0, MARGIN + self.height / 2.0, 0.0),
        };
        let matrix = Matrix::translate(-self.width / 2.0, -self.height / 2.0)
            .then(Matrix::rotate(angle + stamp.rotation))
            .then(Matrix::translate(center_x, center_y))
            .then(shown_to_user);
        if !matrix.is_finite() {
            return Err(CosError::Invalid(
                "the stamp does not fit in finite page coordinates",
            ));
        }
        let mut out = b"q\n".to_vec();
        if stamp.opacity < 1.0 {
            let mut state = Dict::new();
            state.insert("Type", Object::Name(Name::from("ExtGState")));
            state.insert("ca", number(stamp.opacity));
            state.insert("CA", number(stamp.opacity));
            let name = edit.add_resource(overlay, "ExtGState", "GS", Object::Dict(state))?;
            out.extend(content::op_bytes(b"gs", &[Object::Name(name)]));
        }
        out.extend(content::op_bytes(b"cm", &matrix.to_objects()));
        match &self.kind {
            Kind::Text {
                font,
                encoded,
                size,
                baseline,
                color,
            } => {
                let name = edit.add_resource(overlay, "Font", "F", font.clone())?;
                out.extend_from_slice(b"BT\n");
                out.extend(content::op_bytes(
                    b"Tf",
                    &[Object::Name(name), number(*size)],
                ));
                out.extend(content::op_bytes(b"rg", &color.map(number)));
                out.extend(content::op_bytes(
                    b"Td",
                    &[Object::Int(0), number(*baseline)],
                ));
                out.extend(content::op_bytes(
                    b"Tj",
                    &[Object::String(PdfString::literal(encoded.clone()))],
                ));
                out.extend_from_slice(b"ET\n");
            }
            Kind::Image(image) => {
                let name = edit.add_resource(overlay, "XObject", "Im", image.clone())?;
                out.extend(content::op_bytes(
                    b"cm",
                    &[
                        number(self.width),
                        Object::Int(0),
                        Object::Int(0),
                        number(self.height),
                        Object::Int(0),
                        Object::Int(0),
                    ],
                ));
                out.extend(content::op_bytes(b"Do", &[Object::Name(name)]));
            }
        }
        out.extend_from_slice(b"Q\n");
        Ok(out)
    }
}

fn image_stream(image: &StampImage) -> Result<Stream> {
    let mut dict = Dict::new();
    dict.insert("Type", Object::Name(Name::from("XObject")));
    dict.insert("Subtype", Object::Name(Name::from("Image")));
    let data = match image {
        StampImage::Rgb {
            width,
            height,
            pixels,
        }
        | StampImage::Gray {
            width,
            height,
            pixels,
        } => {
            let (space, components) = match image {
                StampImage::Rgb { .. } => ("DeviceRGB", 3u64),
                _ => ("DeviceGray", 1u64),
            };
            let expected = u64::from(*width)
                .checked_mul(u64::from(*height))
                .and_then(|count| count.checked_mul(components));
            if *width == 0 || *height == 0 || expected != Some(pixels.len() as u64) {
                return Err(CosError::Invalid(
                    "the pixel data does not fit the image size",
                ));
            }
            dict.insert("Width", Object::Int(i64::from(*width)));
            dict.insert("Height", Object::Int(i64::from(*height)));
            dict.insert("ColorSpace", Object::Name(Name::from(space)));
            dict.insert("BitsPerComponent", Object::Int(8));
            dict.insert("Filter", Object::Name(Name::from("FlateDecode")));
            flate_encode(pixels)?
        }
        StampImage::Jpeg(data) => {
            let frame = jpeg_frame(data).ok_or(CosError::Invalid(
                "the JPEG data has no 8-bit frame header, scan and end of image",
            ))?;
            let space = match frame.components {
                1 => "DeviceGray",
                3 => "DeviceRGB",
                _ => "DeviceCMYK",
            };
            dict.insert("Width", Object::Int(i64::from(frame.width)));
            dict.insert("Height", Object::Int(i64::from(frame.height)));
            dict.insert("ColorSpace", Object::Name(Name::from(space)));
            dict.insert("BitsPerComponent", Object::Int(8));
            dict.insert("Filter", Object::Name(Name::from("DCTDecode")));
            if frame.components == 4 && frame.adobe {
                let decode = [1, 0, 1, 0, 1, 0, 1, 0].map(Object::Int).to_vec();
                dict.insert("Decode", Object::Array(decode));
            }
            data.clone()
        }
    };
    Ok(Stream::owned(dict, data))
}

struct Frame {
    width: u16,
    height: u16,
    components: u8,
    /// An Adobe `APP14` segment marks CMYK data with inverted samples.
    adobe: bool,
}

/// Reads the frame header of a JPEG file, and checks that a scan and an
/// end of image marker follow it, so the file is not cut after its
/// headers (ITU-T T.81, B.2.1 to B.2.3).
fn jpeg_frame(data: &[u8]) -> Option<Frame> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    let mut adobe = false;
    let mut frame = None;
    loop {
        while *data.get(at)? != 0xFF {
            at += 1;
        }
        while *data.get(at)? == 0xFF {
            at += 1;
        }
        let marker = *data.get(at)?;
        at += 1;
        if matches!(marker, 0x01 | 0xD0..=0xD7) {
            continue;
        }
        let len = usize::from(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
        let segment = data.get(at + 2..at.checked_add(len)?)?;
        match marker {
            0xEE if segment.starts_with(b"Adobe") => adobe = true,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                let [precision, h1, h0, w1, w0, components, ..] = *segment else {
                    return None;
                };
                let found = Frame {
                    width: u16::from_be_bytes([w1, w0]),
                    height: u16::from_be_bytes([h1, h0]),
                    components,
                    adobe,
                };
                let valid = precision == 8 && found.width > 0 && found.height > 0;
                if !(valid && matches!(components, 1 | 3 | 4)) {
                    return None;
                }
                frame = Some(found);
            }
            0xDA => {
                let scan = data.get(at.checked_add(len)?..)?;
                let ends = scan.windows(2).any(|pair| pair == [0xFF, 0xD9]);
                return frame.filter(|_| ends).map(|found| Frame { adobe, ..found });
            }
            0xD9 => return None,
            _ => {}
        }
        at += len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_header_gives_the_size_and_the_components() {
        let mut head = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x4A, 0x46];
        head.extend_from_slice(&[0xFF, 0xEE, 0x00, 0x07, b'A', b'd', b'o', b'b', b'e']);
        head.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x08, 8, 0x01, 0x02, 0x03, 0x04, 4]);
        let mut jpeg = head.clone();
        jpeg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0, 0, 0x3F, 0, 0x55]);
        jpeg.extend_from_slice(&[0xFF, 0x00, 0x66, 0xFF, 0xD9]);
        let frame = jpeg_frame(&jpeg).unwrap();
        assert_eq!(
            (frame.width, frame.height, frame.components, frame.adobe),
            (0x0304, 0x0102, 4, true)
        );
        assert!(
            jpeg_frame(&head).is_none(),
            "a file that ends after the frame"
        );
        assert!(jpeg_frame(&jpeg[..jpeg.len() - 2]).is_none(), "no EOI");
        assert!(jpeg_frame(&head[..head.len() - 3]).is_none());
        assert!(jpeg_frame(b"\xFF\xD8\xFF\xDA\x00\x02").is_none());
        assert!(jpeg_frame(b"GIF89a").is_none());
    }
}
