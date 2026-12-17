use super::{Colour, Raster, check_size, inflate, unfilter};
use crate::error::{Failure, Result};
use crate::image::Gray;

pub(super) const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

pub(super) fn decode(bytes: &[u8]) -> Result<Gray> {
    let malformed = |what: &str| Failure::Input(format!("The PNG image is malformed. {what}"));
    let mut at = SIGNATURE.len();
    let mut header = None;
    let mut palette = Vec::new();
    let mut compressed = Vec::new();
    loop {
        let length = bytes
            .get(at..at + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or_else(|| malformed("It ends before the IEND chunk."))?;
        let kind = bytes
            .get(at + 4..at + 8)
            .ok_or_else(|| malformed("It ends in a chunk header."))?;
        let data = at
            .checked_add(8 + length)
            .and_then(|end| bytes.get(at + 8..end))
            .ok_or_else(|| malformed("A chunk is longer than the file."))?;
        match kind {
            b"IHDR" if data.len() == 13 => header = Some(Header::parse(data)?),
            b"PLTE" => {
                palette = data.as_chunks::<3>().0.to_vec();
            }
            b"IDAT" => compressed.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        at += 12 + length;
    }
    let header = header.ok_or_else(|| malformed("It has no IHDR chunk."))?;
    check_size(header.width, header.height)?;
    let colour = match header.colour_type {
        0 => Colour::Gray,
        2 => Colour::Rgb,
        3 if !palette.is_empty() => Colour::Palette(palette),
        3 => return Err(malformed("A palette image has no PLTE chunk.")),
        4 => Colour::GrayAlpha,
        6 => Colour::Rgba,
        other => return Err(malformed(&format!("The colour type {other} is unknown."))),
    };
    let components = colour.components();
    let row_bytes = Raster::row_bytes(header.width, components, header.bits);
    let size = (row_bytes + 1) * header.height;
    let filtered = inflate(&compressed, size, size)?;
    let bpp = (components * usize::from(header.bits)).div_ceil(8).max(1);
    let data = unfilter(&filtered, header.height, row_bytes, bpp)?;
    Raster {
        width: header.width,
        height: header.height,
        bits: header.bits,
        colour,
        invert: false,
        data: &data,
    }
    .to_gray()
}

struct Header {
    width: usize,
    height: usize,
    bits: u8,
    colour_type: u8,
}

impl Header {
    fn parse(data: &[u8]) -> Result<Header> {
        let number =
            |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        let header = Header {
            width: number(0) as usize,
            height: number(4) as usize,
            bits: data[8],
            colour_type: data[9],
        };
        let valid_bits = match header.colour_type {
            0 => matches!(header.bits, 1 | 2 | 4 | 8 | 16),
            3 => matches!(header.bits, 1 | 2 | 4 | 8),
            2 | 4 | 6 => matches!(header.bits, 8 | 16),
            _ => true,
        };
        if !valid_bits {
            return Err(Failure::Input(format!(
                "The PNG image has {} bits for its colour type {}.",
                header.bits, header.colour_type
            )));
        }
        if data[12] != 0 {
            return Err(Failure::Input(
                "Interlaced PNG images are not supported.".to_owned(),
            ));
        }
        Ok(header)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::decode;
    use crate::error::Failure;

    fn chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = (data.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&[0; 4]);
        out
    }

    fn png(
        width: u32,
        height: u32,
        bits: u8,
        colour: u8,
        raw: &[u8],
        extra: &[Vec<u8>],
    ) -> Vec<u8> {
        let mut header = width.to_be_bytes().to_vec();
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[bits, colour, 0, 0, 0]);
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(raw).unwrap();
        let mut out = super::SIGNATURE.to_vec();
        out.extend(chunk(b"IHDR", &header));
        for part in extra {
            out.extend_from_slice(part);
        }
        out.extend(chunk(b"IDAT", &encoder.finish().unwrap()));
        out.extend(chunk(b"IEND", &[]));
        out
    }

    #[test]
    fn gray_rgb_palette_and_one_bit_images_decode_to_gray() {
        let gray = decode(&png(2, 1, 8, 0, &[0, 0, 255], &[])).unwrap();
        assert_eq!(gray.pixels(), [0, 255]);
        let rgb = decode(&png(1, 1, 8, 2, &[0, 0, 255, 0], &[])).unwrap();
        assert_eq!(rgb.pixels(), [149]);
        let palette = chunk(b"PLTE", &[0, 0, 0, 255, 255, 255]);
        let indexed = decode(&png(2, 1, 1, 3, &[0, 0b0100_0000], &[palette])).unwrap();
        assert_eq!(indexed.pixels(), [0, 255]);
        let bits = decode(&png(3, 1, 1, 0, &[0, 0b1010_0000], &[])).unwrap();
        assert_eq!(bits.pixels(), [255, 0, 255]);
        let alpha = decode(&png(1, 1, 8, 4, &[0, 0, 0], &[])).unwrap();
        assert_eq!(alpha.pixels(), [255]);
    }

    #[test]
    fn a_truncated_or_interlaced_png_is_an_input_failure() {
        let image = png(4, 4, 8, 0, &[0; 20], &[]);
        for cut in [9, 20, 33, image.len() - 13] {
            assert!(
                matches!(decode(&image[..cut]), Err(Failure::Input(_))),
                "{cut}"
            );
        }
        let mut interlaced = image.clone();
        interlaced[28] = 1;
        assert!(matches!(decode(&interlaced), Err(Failure::Input(_))));
        let short = png(4, 4, 8, 0, &[0; 6], &[]);
        assert!(matches!(decode(&short), Err(Failure::Input(_))));
    }

    #[test]
    fn a_huge_declared_size_is_a_limit_failure_before_any_allocation() {
        let image = png(100_000, 100_000, 8, 0, &[0], &[]);
        assert!(matches!(decode(&image), Err(Failure::Limit(_))));
    }
}
