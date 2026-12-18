use super::*;

// JPEG.

/// Reads the frame header of a JPEG file. The pixels stay compressed, and
/// the caller puts the file bytes in [`Image::data`].
pub(super) fn parse_jpeg(bytes: &[u8]) -> std::result::Result<Image, Failure> {
    let truncated = "the JPEG file is truncated";
    let mut pos = 2;
    let mut frame: Option<(u32, u32, u8)> = None;
    let mut adobe = false;
    let mut scan = false;
    loop {
        if bytes.get(pos) != Some(&0xFF) {
            return skip(if pos >= bytes.len() {
                truncated
            } else {
                "the JPEG file has an invalid marker"
            });
        }
        while bytes.get(pos) == Some(&0xFF) {
            pos += 1;
        }
        let Some(&marker) = bytes.get(pos) else {
            return skip(truncated);
        };
        pos += 1;
        match marker {
            0x01 | 0xD0..=0xD7 => continue,
            0xD8 | 0x00 => return skip("the JPEG file has an invalid marker"),
            0xD9 => break,
            _ => {}
        }
        let Some(length) = be16(bytes, pos).map(usize::from) else {
            return skip(truncated);
        };
        if length < 2 {
            return skip("the JPEG file has an invalid segment length");
        }
        let Some(end) = pos.checked_add(length).filter(|end| *end <= bytes.len()) else {
            return skip(truncated);
        };
        let segment = &bytes[pos + 2..end];
        match marker {
            0xDA => {
                scan = true;
                break;
            }
            0xC0 | 0xC2 => {
                if frame.is_some() {
                    return skip("the JPEG file has more than one frame");
                }
                frame = Some(parse_frame(segment)?);
            }
            0xC1 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xDE => {
                return skip(
                    "the JPEG file uses a coding process other than baseline or progressive",
                );
            }
            0xEE if segment.len() >= 12 && segment.starts_with(b"Adobe") => adobe = true,
            _ => {}
        }
        pos = end;
    }
    let Some((width, height, components)) = frame else {
        return skip("the JPEG file has no frame header");
    };
    if !scan {
        return skip("the JPEG file has no image data");
    }
    let color = match components {
        1 => ColorSpace::Gray,
        3 => ColorSpace::Rgb,
        4 => ColorSpace::Cmyk,
        _ => {
            return skip(weavon_ast::join_text!(
                "the JPEG file has ",
                components,
                " color components"
            ));
        }
    };
    Ok(Image {
        width,
        height,
        color,
        filter: Filter::Dct,
        data: Vec::new(),
        inverted: color == ColorSpace::Cmyk && adobe,
        alpha: None,
        natural: (0.0, 0.0),
        form: None,
        baseline: None,
    })
}

/// Reads the precision, the height, the width and the component count of
/// a frame header.
pub(super) fn parse_frame(segment: &[u8]) -> std::result::Result<(u32, u32, u8), Failure> {
    if segment.len() < 6 {
        return skip("the JPEG frame header is truncated");
    }
    if segment[0] != 8 {
        return skip(weavon_ast::join_text!(
            "the JPEG file has ",
            segment[0],
            "-bit samples, and only 8-bit samples are supported"
        ));
    }
    let height = u32::from(u16::from_be_bytes([segment[1], segment[2]]));
    let width = u32::from(u16::from_be_bytes([segment[3], segment[4]]));
    let components = segment[5];
    if segment.len() < 6 + 3 * usize::from(components) {
        return skip("the JPEG frame header is truncated");
    }
    check_input_dimensions(width, height)?;
    Ok((width, height, components))
}
