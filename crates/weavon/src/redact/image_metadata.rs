//! Removes and reports the metadata of JPEG, PNG and GIF images.

pub(super) type ImageScrubber = fn(&[u8]) -> Option<Vec<u8>>;

// Check marker framing up to the end of the primary JPEG image.
// When `leaks` is `Some`, collects surviving metadata segment descriptions;
// when `None`, validates framing and returns the stripped JPEG bytes.
#[inline(never)]
fn scan_jpeg(bytes: &[u8], mut leaks: Option<&mut Vec<String>>) -> Option<Vec<u8>> {
    if !bytes.starts_with(b"\xff\xd8") {
        return None;
    }
    let strict = leaks.is_none();
    let mut pos = 2;
    let mut scanned = false;
    let mut frame_components = 0;
    let mut entropy = false;
    let mut removed = Vec::new();
    while pos < bytes.len() {
        if entropy {
            pos += bytes.get(pos..)?.iter().position(|&b| b == 0xff)?;
        }
        let start = pos;
        if bytes.get(pos) != Some(&0xff) {
            return None;
        }
        while bytes.get(pos) == Some(&0xff) {
            pos += 1;
        }
        let marker = *bytes.get(pos)?;
        pos += 1;
        if entropy && matches!(marker, 0x00 | 0x01 | 0xd0..=0xd7) {
            continue;
        }
        if marker == 0xd9 {
            if !strict || !scanned {
                return None;
            }
            let mut clean = Vec::new();
            let mut previous = 0;
            for (start, end) in removed {
                clean.extend_from_slice(bytes.get(previous..start)?);
                previous = end;
            }
            clean.extend_from_slice(bytes.get(previous..pos)?);
            return Some(clean);
        }
        if marker == 0x01 {
            entropy = false;
            continue;
        }
        if !(0xc0..=0xfe).contains(&marker) || matches!(marker, 0xd0..=0xd8) {
            return None;
        }
        let size = usize::from(u16::from_be_bytes(
            bytes.get(pos..pos + 2)?.try_into().ok()?,
        ));
        let segment = bytes.get(pos..pos + size)?;
        if size < 2 {
            return None;
        }
        if strict {
            if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
                frame_components = usize::from(*segment.get(7)?);
                if frame_components == 0 || size != 8 + 3 * frame_components {
                    return None;
                }
            }
            entropy = marker == 0xda;
            if entropy {
                let components = usize::from(*segment.get(2)?);
                if !(1..=frame_components.min(4)).contains(&components)
                    || size != 6 + 2 * components
                {
                    return None;
                }
                scanned = true;
            }
        } else {
            entropy = marker == 0xda;
        }
        pos += size;
        let payload = segment.get(2..).unwrap_or(&[]);
        let is_meta = matches!(marker, 0xe1 | 0xe3..=0xef | 0xfe)
            || (marker == 0xe2 && !payload.starts_with(b"ICC_PROFILE\0"));
        if is_meta {
            if let Some(out) = leaks.as_deref_mut() {
                if marker == 0xe1 {
                    let kind = if payload.starts_with(b"Exif\0") {
                        "JPEG APP1 EXIF segment"
                    } else if payload.starts_with(b"http://ns.adobe.com/xap/") {
                        "JPEG APP1 XMP segment"
                    } else {
                        "JPEG APP1 metadata segment"
                    };
                    out.push(kind.to_owned());
                } else if marker == 0xfe {
                    out.push("JPEG COM comment segment".to_owned());
                } else {
                    out.push(weavon_ast::join_text!(
                        "JPEG APP",
                        marker - 0xe0,
                        " metadata segment"
                    ));
                }
            } else {
                removed.push((start, pos));
            }
        }
    }
    None
}

pub(super) const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

pub(super) fn strip_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut remaining = bytes.strip_prefix(PNG_SIGNATURE)?;
    let mut clean = PNG_SIGNATURE.to_vec();
    let mut first = true;
    let mut has_image = false;
    loop {
        let size = u32::from_be_bytes(remaining.get(..4)?.try_into().ok()?);
        if size > i32::MAX as u32 {
            return None;
        }
        let end = (size as usize).checked_add(8)?;
        let kind = remaining.get(4..8)?;
        let crc = u32::from_be_bytes(remaining.get(end..end + 4)?.try_into().ok()?);
        if crc != png_crc(remaining.get(4..end)?) || !kind.iter().all(u8::is_ascii_alphabetic) {
            return None;
        }
        if first != (kind == b"IHDR") || (first && size != 13) {
            return None;
        }
        first = false;
        has_image |= kind == b"IDAT";
        let (chunk, rest) = remaining.split_at_checked(end + 4)?;
        if !matches!(kind, b"tEXt" | b"iTXt" | b"zTXt" | b"eXIf" | b"tIME") {
            clean.extend_from_slice(chunk);
        }
        if kind == b"IEND" {
            return (has_image && size == 0).then_some(clean);
        }
        remaining = rest;
    }
}

pub(super) fn png_crc(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 * (crc & 1));
        }
    }
    !crc
}

#[inline(never)]
fn scan_gif(bytes: &[u8], mut leaks: Option<&mut Vec<String>>) -> Option<Vec<u8>> {
    if !matches!(bytes.get(..6)?, b"GIF87a" | b"GIF89a") {
        return None;
    }
    let table_size = |packed: u8| {
        if packed & 0x80 == 0 {
            0
        } else {
            3 << ((packed & 7) + 1)
        }
    };
    let mut pos = 13 + table_size(*bytes.get(10)?);
    let mut clean = if leaks.is_none() {
        bytes.get(..pos)?.to_vec()
    } else {
        Vec::new()
    };
    while let Some(&kind) = bytes.get(pos) {
        let start = pos;
        let comment = match kind {
            0x3b => {
                if leaks.is_none() {
                    clean.push(kind);
                    return Some(clean);
                }
                return None;
            }
            0x2c => {
                pos += 11 + table_size(*bytes.get(pos + 9)?);
                false
            }
            0x21 => {
                let label = *bytes.get(pos + 1)?;
                pos += 2;
                label == 0xfe
            }
            _ => return None,
        };
        if comment && let Some(out) = leaks.as_deref_mut() {
            out.push("GIF comment extension".to_owned());
        }
        loop {
            let size = usize::from(*bytes.get(pos)?);
            pos += 1 + size;
            if size == 0 {
                break;
            }
        }
        if !comment && leaks.is_none() {
            clean.extend_from_slice(bytes.get(start..pos)?);
        }
    }
    None
}

pub(super) fn strip_jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
    scan_jpeg(bytes, None)
}

pub(super) fn strip_gif(bytes: &[u8]) -> Option<Vec<u8>> {
    scan_gif(bytes, None)
}

/// Strips EXIF/XMP/comment metadata chunks from JPEG, PNG, or GIF bytes.
///
/// Returns `Some(clean_bytes)` when the input is a valid JPEG, PNG, or GIF
/// (even if no metadata chunks were present), or `None` for unrecognized or
/// malformed image bytes.
pub fn scrub_image_metadata(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.starts_with(b"\xff\xd8") {
        scan_jpeg(bytes, None)
    } else if bytes.starts_with(PNG_SIGNATURE) {
        strip_png(bytes)
    } else if bytes.starts_with(b"GIF") {
        scan_gif(bytes, None)
    } else {
        None
    }
}

/// Inspects raw JPEG, PNG, or GIF bytes and returns descriptions of any
/// surviving metadata segments/chunks (EXIF, XMP, APP3-APP15, COM, PNG
/// `tEXt`/`iTXt`/`zTXt`/`eXIf`/`tIME`, GIF comments).
pub fn image_metadata_leaks(bytes: &[u8]) -> Vec<String> {
    let mut leaks = Vec::new();
    if bytes.starts_with(b"\xff\xd8") {
        let _ = scan_jpeg(bytes, Some(&mut leaks));
    } else if bytes.starts_with(PNG_SIGNATURE) {
        png_metadata_leaks(bytes, &mut leaks);
    } else if bytes.starts_with(b"GIF") {
        let _ = scan_gif(bytes, Some(&mut leaks));
    }
    leaks
}

fn png_metadata_leaks(bytes: &[u8], leaks: &mut Vec<String>) {
    let Some(mut remaining) = bytes.strip_prefix(PNG_SIGNATURE) else {
        return;
    };
    while let Some([a, b, c, d, k0, k1, k2, k3, ..]) = remaining.get(..12) {
        let size = u32::from_be_bytes([*a, *b, *c, *d]);
        let Some(end) = (size as usize).checked_add(8) else {
            break;
        };
        let Some(rest) = remaining.get(end + 4..) else {
            break;
        };
        let kind = &[*k0, *k1, *k2, *k3];
        if matches!(kind, b"tEXt" | b"iTXt" | b"zTXt" | b"eXIf" | b"tIME") {
            let name = std::str::from_utf8(kind).unwrap_or("meta");
            leaks.push(weavon_ast::join_text!("PNG ", name, " metadata chunk"));
        }
        if kind == b"IEND" {
            break;
        }
        remaining = rest;
    }
}
