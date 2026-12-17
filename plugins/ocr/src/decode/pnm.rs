use super::{Colour, Raster, check_size};
use crate::error::{Failure, Result};
use crate::image::Gray;

pub(super) fn decode(bytes: &[u8]) -> Result<Gray> {
    let malformed = || Failure::Input("The PNM header is malformed.".to_owned());
    let kind = bytes[1];
    let mut at = 2;
    let fields = if kind == b'4' { 2 } else { 3 };
    let mut numbers = Vec::with_capacity(3);
    while numbers.len() < fields {
        while let Some(&byte) = bytes.get(at) {
            if byte == b'#' {
                while bytes.get(at).is_some_and(|&b| b != b'\n') {
                    at += 1;
                }
            } else if byte.is_ascii_whitespace() {
                at += 1;
            } else {
                break;
            }
        }
        let start = at;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        let number = std::str::from_utf8(&bytes[start..at])
            .ok()
            .and_then(|text| text.parse::<usize>().ok())
            .ok_or_else(malformed)?;
        numbers.push(number);
    }
    if !bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
        return Err(malformed());
    }
    let (width, height) = (numbers[0], numbers[1]);
    check_size(width, height)?;
    let max = numbers.get(2).copied().unwrap_or(1);
    if max == 0 || max > 65535 {
        return Err(malformed());
    }
    let data = &bytes[at + 1..];
    let (colour, bits, invert) = match kind {
        b'4' => (Colour::Gray, 1, true),
        b'5' => (Colour::Gray, if max > 255 { 16 } else { 8 }, false),
        _ => (Colour::Rgb, if max > 255 { 16 } else { 8 }, false),
    };
    let image = Raster {
        width,
        height,
        bits,
        colour,
        invert,
        data,
    }
    .to_gray()?;
    if max == 255 || max == 1 || max == 65535 {
        return Ok(image);
    }
    let scale = if max > 255 { max >> 8 } else { max };
    let pixels = image
        .pixels()
        .iter()
        .map(|&value| (usize::from(value) * 255 / scale.max(1)).min(255) as u8)
        .collect();
    Gray::from_pixels(width, height, pixels).ok_or_else(malformed)
}

#[cfg(test)]
mod tests {
    use crate::decode::decode;
    use crate::error::Failure;

    #[test]
    fn binary_pnm_images_decode_to_gray() {
        let gray = decode(b"P5\n# a comment\n2 1\n255\n\x00\xff", 1).unwrap();
        assert_eq!(gray.pixels(), [0, 255]);
        let bitmap = decode(b"P4 3 1\n\xa0", 1).unwrap();
        assert_eq!(bitmap.pixels(), [0, 255, 0]);
        let colour = decode(b"P6 1 1 255\n\xff\xff\xff", 1).unwrap();
        assert_eq!(colour.pixels(), [255]);
        let low = decode(b"P5 1 1 15\n\x0f", 1).unwrap();
        assert_eq!(low.pixels(), [255]);
    }

    #[test]
    fn a_short_or_malformed_pnm_is_an_input_failure() {
        for input in [
            &b"P5 2 2 255\n\x00"[..],
            b"P5 2",
            b"P5 x 2 255\n",
            b"P5 2 2 0\n\x00\x00\x00\x00",
            b"P6 1 1 255",
        ] {
            assert!(
                matches!(decode(input, 1), Err(Failure::Input(_))),
                "{input:?}"
            );
        }
    }
}
