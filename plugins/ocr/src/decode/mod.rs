//! Reads the page image from the bytes of standard input: a PDF file, a PNG
//! image, a JPEG image, or a binary PNM image (`P4`, `P5`, `P6`).

mod ccitt;
mod jpeg;
pub(crate) mod pdf;
mod png;
mod pnm;

use std::io::Read as _;

use crate::error::{Failure, Result};
use crate::image::Gray;

/// The largest page image, in pixels, that a run decodes.
pub const MAX_PIXELS: usize = 100_000_000;

/// The most bytes that one image decoder holds at a time, and the most bytes
/// that a PDF filter gives to the next filter of its chain.
pub const MAX_DECODE_BYTES: usize = 1 << 30;

/// Returns the gray image of the page. `page` is the 1-based page number to
/// read from a PDF file with more than one page.
///
/// # Errors
///
/// [`Failure::Input`] for an input in no known format or a malformed one,
/// and [`Failure::Limit`] for an image above [`MAX_PIXELS`].
pub fn decode(bytes: &[u8], page: usize) -> Result<Gray> {
    let head = &bytes[..bytes.len().min(1024)];
    if head.windows(5).any(|window| window == b"%PDF-") {
        pdf::page_image(bytes, page)
    } else if bytes.starts_with(png::SIGNATURE) {
        png::decode(bytes)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        jpeg::image(bytes)
    } else if matches!(bytes, [b'P', b'4' | b'5' | b'6', ..]) {
        pnm::decode(bytes)
    } else {
        Err(Failure::Input(
            "The input is not a PDF file, a PNG image, a JPEG image or a binary PNM image."
                .to_owned(),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Colour {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
    Cmyk,
    Palette(Vec<[u8; 3]>),
}

impl Colour {
    fn components(&self) -> usize {
        match self {
            Colour::Gray | Colour::Palette(_) => 1,
            Colour::GrayAlpha => 2,
            Colour::Rgb => 3,
            Colour::Rgba | Colour::Cmyk => 4,
        }
    }
}

/// Packed rows of samples, with no padding between rows except to a byte.
struct Raster<'a> {
    width: usize,
    height: usize,
    bits: u8,
    colour: Colour,
    invert: bool,
    data: &'a [u8],
}

impl Raster<'_> {
    fn row_bytes(width: usize, components: usize, bits: u8) -> usize {
        (width * components * usize::from(bits)).div_ceil(8)
    }

    fn to_gray(&self) -> Result<Gray> {
        let components = self.colour.components();
        let row_bytes = Raster::row_bytes(self.width, components, self.bits);
        if self.data.len() < row_bytes * self.height {
            return Err(Failure::Input(
                "The image has fewer bytes than its size needs.".to_owned(),
            ));
        }
        let max = (1u32 << self.bits.min(8)) - 1;
        let mut pixels = Vec::with_capacity(self.width * self.height);
        let mut samples = vec![0u32; components];
        for row in self.data.chunks(row_bytes).take(self.height) {
            for x in 0..self.width {
                for (c, sample) in samples.iter_mut().enumerate() {
                    *sample = sample_at(row, x * components + c, self.bits);
                }
                let scale = |value: u32| (value * 255 / max) as u8;
                let gray = match &self.colour {
                    Colour::Gray => scale(samples[0]),
                    Colour::GrayAlpha => over_white(scale(samples[0]), scale(samples[1])),
                    Colour::Rgb => luma(scale(samples[0]), scale(samples[1]), scale(samples[2])),
                    Colour::Rgba => over_white(
                        luma(scale(samples[0]), scale(samples[1]), scale(samples[2])),
                        scale(samples[3]),
                    ),
                    Colour::Cmyk => {
                        let ink = |value: u32| u32::from(scale(value));
                        let k = ink(samples[3]);
                        let cmy =
                            (299 * ink(samples[0]) + 587 * ink(samples[1]) + 114 * ink(samples[2]))
                                / 1000;
                        (255 - (cmy + k).min(255)) as u8
                    }
                    Colour::Palette(palette) => {
                        let [r, g, b] =
                            palette.get(samples[0] as usize).copied().ok_or_else(|| {
                                Failure::Input("A palette index is outside the palette.".to_owned())
                            })?;
                        luma(r, g, b)
                    }
                };
                pixels.push(if self.invert { 255 - gray } else { gray });
            }
        }
        Gray::from_pixels(self.width, self.height, pixels)
            .ok_or_else(|| Failure::Input("The image size is invalid.".to_owned()))
    }
}

fn sample_at(row: &[u8], index: usize, bits: u8) -> u32 {
    match bits {
        16 => u32::from(row[index * 2]),
        8 => u32::from(row[index]),
        _ => {
            let bit = index * usize::from(bits);
            let byte = row[bit / 8];
            let shift = 8 - usize::from(bits) - bit % 8;
            (u32::from(byte) >> shift) & ((1 << bits) - 1)
        }
    }
}

fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b)) / 1000) as u8
}

fn over_white(gray: u8, alpha: u8) -> u8 {
    let (gray, alpha) = (u32::from(gray), u32::from(alpha));
    ((gray * alpha + 255 * (255 - alpha)) / 255) as u8
}

fn check_size(width: usize, height: usize) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(Failure::Input("The image has no pixels.".to_owned()));
    }
    match width.checked_mul(height) {
        Some(pixels) if pixels <= MAX_PIXELS => Ok(()),
        _ => Err(Failure::Limit(format!(
            "The image of {width} by {height} pixels has more than {MAX_PIXELS} pixels."
        ))),
    }
}

fn inflate(data: &[u8], enough: usize, limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(enough.min(limit));
    let reader = flate2::read::ZlibDecoder::new(data);
    let result = reader.take(limit as u64 + 1).read_to_end(&mut out);
    if out.len() > limit {
        return Err(Failure::Limit(
            "A compressed image gives more bytes than its size needs.".to_owned(),
        ));
    }
    match result {
        Ok(_) => Ok(out),
        Err(_) if out.len() >= enough => Ok(out),
        Err(error) => Err(Failure::Input(format!(
            "A compressed image is damaged. {error}"
        ))),
    }
}

/// Reverses the PNG row filters. Each row of `data` is one filter byte and
/// `row_bytes` bytes. `bpp` is the count of bytes of one pixel, at least 1.
fn unfilter(data: &[u8], height: usize, row_bytes: usize, bpp: usize) -> Result<Vec<u8>> {
    let stride = row_bytes + 1;
    if data.len() < stride * height {
        return Err(Failure::Input(
            "The image has fewer bytes than its size needs.".to_owned(),
        ));
    }
    let mut out = vec![0u8; row_bytes * height];
    for y in 0..height {
        let filter = data[y * stride];
        let line = &data[y * stride + 1..(y + 1) * stride];
        let (done, rest) = out.split_at_mut(y * row_bytes);
        let previous = done
            .get(done.len().saturating_sub(row_bytes)..)
            .filter(|_| y > 0);
        let current = &mut rest[..row_bytes];
        for i in 0..row_bytes {
            let left = if i >= bpp { current[i - bpp] } else { 0 };
            let up = previous.map_or(0, |p| p[i]);
            let up_left = match previous {
                Some(p) if i >= bpp => p[i - bpp],
                _ => 0,
            };
            let predictor = match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, up_left),
                _ => {
                    return Err(Failure::Input(format!(
                        "The image row filter {filter} is unknown."
                    )));
                }
            };
            current[i] = line[i].wrapping_add(predictor);
        }
    }
    Ok(out)
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

#[cfg(test)]
mod tests {
    use super::{decode, unfilter};
    use crate::error::Failure;

    #[test]
    fn each_png_filter_reverses_to_the_same_rows() {
        let rows = [[10u8, 20, 30, 40], [15, 25, 200, 5]];
        for filter in 0..5u8 {
            let mut data = Vec::new();
            let mut previous = [0u8; 4];
            for row in rows {
                data.push(filter);
                for i in 0..4 {
                    let left = if i >= 1 { row[i - 1] } else { 0 };
                    let up_left = if i >= 1 { previous[i - 1] } else { 0 };
                    let predictor = match filter {
                        0 => 0,
                        1 => left,
                        2 => previous[i],
                        3 => ((u16::from(left) + u16::from(previous[i])) / 2) as u8,
                        _ => super::paeth(left, previous[i], up_left),
                    };
                    data.push(row[i].wrapping_sub(predictor));
                }
                previous = row;
            }
            assert_eq!(
                unfilter(&data, 2, 4, 1).unwrap(),
                rows.concat(),
                "filter {filter}"
            );
        }
    }

    #[test]
    fn an_unknown_input_is_an_input_failure() {
        assert!(matches!(decode(b"GIF89a", 1), Err(Failure::Input(_))));
        assert!(matches!(decode(b"", 1), Err(Failure::Input(_))));
    }
}
