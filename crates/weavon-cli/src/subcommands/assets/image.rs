//! The decoding, the downscale and the encoding of PNG and BMP images.

use super::*;
use weavon::ast::slicing::CopyExt as _;

/// Maximum single image dimension (width or height) accepted by the decoder.
pub(crate) const MAX_IMAGE_DIM: u32 = 16_384;

/// Maximum pixel count (`width * height`) accepted by the decoder (64 MP).
const MAX_IMAGE_PIXELS: u64 = 64_000_000;

/// Maximum decompressed PNG scanline buffer size (256 MiB).
const MAX_PNG_RAW_BYTES: usize = 256 << 20;

/// Byte threshold above which in-bounds PNGs are opportunistically recompressed at level 9.
const PNG_RECOMPRESS_THRESHOLD: usize = 64 * 1024;

/// Standard 8-byte PNG signature.
pub(super) const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// Decoded 8-bit straight RGBA pixel buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Metadata extracted from a verified image file signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VerifiedImage {
    pub dims: Option<(u32, u32)>,
    pub mime: &'static str,
    pub ext: &'static str,
}

/// Verifies that `bytes` begins with a recognized image format signature.
///
/// Never trusts filename extensions alone so unrecognized/non-image files are
/// never copied into `<output_dir>/assets/`.
pub(crate) fn detect_verified_image(bytes: &[u8]) -> Option<VerifiedImage> {
    match image_type(bytes) {
        Some(ImageType::Png) => {
            if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
                return None;
            }
            let (dims, _) = image_size_and_mime(bytes, None);
            let (w, h) = dims?;
            if w == 0 || h == 0 {
                return None;
            }
            Some(VerifiedImage {
                dims: Some((w, h)),
                mime: "image/png",
                ext: "png",
            })
        }
        Some(ImageType::Jpeg) => {
            let (dims, _) = image_size_and_mime(bytes, None);
            Some(VerifiedImage {
                dims,
                mime: "image/jpeg",
                ext: "jpg",
            })
        }
        Some(ImageType::Gif) => {
            if bytes.len() < 10 {
                return None;
            }
            let (dims, _) = image_size_and_mime(bytes, None);
            Some(VerifiedImage {
                dims,
                mime: "image/gif",
                ext: "gif",
            })
        }
        Some(ImageType::Svg) => {
            let (dims, _) = image_size_and_mime(bytes, None);
            Some(VerifiedImage {
                dims,
                mime: "image/svg+xml",
                ext: "svg",
            })
        }
        Some(ImageType::Webp) => {
            if bytes.len() < 30 {
                return None;
            }
            let (dims, _) = image_size_and_mime(bytes, None);
            Some(VerifiedImage {
                dims,
                mime: "image/webp",
                ext: "webp",
            })
        }
        Some(ImageType::Tiff) => Some(VerifiedImage {
            dims: None,
            mime: "image/tiff",
            ext: "tif",
        }),
        _ => {
            if bytes.len() >= 26 && bytes.starts_with(b"BM") {
                let dib_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
                let raw_w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
                let raw_h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
                if dib_size >= 12 && raw_w > 0 && raw_h != 0 {
                    return Some(VerifiedImage {
                        dims: Some((raw_w.unsigned_abs(), raw_h.unsigned_abs())),
                        mime: "image/bmp",
                        ext: "bmp",
                    });
                }
            }
            None
        }
    }
}

/// Optimizes raw image bytes.
///
/// Returns `Some((output_bytes, output_ext, mime_type, was_resized_or_shrunk))`
/// for verified image bytes, or `None` for unrecognized/non-image inputs.
pub(crate) fn optimize_image_bytes(
    bytes: &[u8],
    max_width: u32,
) -> Option<(Vec<u8>, &'static str, &'static str, bool)> {
    let VerifiedImage {
        dims,
        mime,
        ext: canonical_ext,
    } = detect_verified_image(bytes)?;

    // PNG path: downscale when wider than `max_width`, or recompress large PNGs at level 9.
    // Animated PNGs (`acTL`) are rejected by `decode_png_rgba8` so they stay byte-exact.
    if bytes.starts_with(&PNG_SIGNATURE) {
        if let Some((w, h)) = dims
            && w > max_width
            && w <= MAX_IMAGE_DIM
            && h <= MAX_IMAGE_DIM
            && let Some(img) = decode_png_rgba8(bytes)
        {
            let target_h = ((u64::from(h) * u64::from(max_width)) / u64::from(w)).max(1) as u32;
            let resized = downscale_rgba(&img, max_width, target_h);
            if let Some(encoded) = encode_png_best(&resized) {
                return Some((encoded, "png", "image/png", true));
            }
        }
        if bytes.len() > PNG_RECOMPRESS_THRESHOLD
            && let Some(img) = decode_png_rgba8(bytes)
            && let Some(encoded) = encode_png_best(&img)
            && encoded.len() < bytes.len()
        {
            return Some((encoded, "png", "image/png", true));
        }
        return Some((bytes.to_vec(), "png", "image/png", false));
    }

    // Uncompressed BMP path: convert/downscale to compressed PNG.
    if bytes.starts_with(b"BM")
        && let Some(img) = decode_bmp_rgba8(bytes)
    {
        let out_img = if img.width > max_width {
            let target_h = ((u64::from(img.height) * u64::from(max_width)) / u64::from(img.width))
                .max(1) as u32;
            downscale_rgba(&img, max_width, target_h)
        } else {
            img
        };
        if let Some(encoded) = encode_png_best(&out_img)
            && (out_img.width < dims.map_or(u32::MAX, |(w, _)| w) || encoded.len() < bytes.len())
        {
            return Some((encoded, "png", "image/png", true));
        }
    }

    // Other verified image formats (JPEG, SVG, GIF, WebP, TIFF): preserve byte-exact.
    Some((bytes.to_vec(), canonical_ext, mime, false))
}

/// Decodes a non-interlaced PNG image into straight 8-bit RGBA pixels.
pub(crate) fn decode_png_rgba8(bytes: &[u8]) -> Option<RgbaImage> {
    if bytes.len() < 33 || !bytes.starts_with(&PNG_SIGNATURE) {
        return None;
    }
    let mut pos = PNG_SIGNATURE.len();
    let (kind, ihdr, next) = read_png_chunk(bytes, pos)?;
    if kind != b"IHDR" || ihdr.len() != 13 {
        return None;
    }
    pos = next;

    let width = u32::from_be_bytes([ihdr[0], ihdr[1], ihdr[2], ihdr[3]]);
    let height = u32::from_be_bytes([ihdr[4], ihdr[5], ihdr[6], ihdr[7]]);
    let bit_depth = ihdr[8];
    let color_type = ihdr[9];
    let compression = ihdr[10];
    let filter_method = ihdr[11];
    let interlace = ihdr[12];

    if width == 0
        || height == 0
        || width > MAX_IMAGE_DIM
        || height > MAX_IMAGE_DIM
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
        || compression != 0
        || filter_method != 0
        || interlace != 0
    {
        return None;
    }

    let channels: usize = match (color_type, bit_depth) {
        (0, 1 | 2 | 4 | 8 | 16) => 1,
        (2, 8 | 16) => 3,
        (3, 1 | 2 | 4 | 8) => 1,
        (4, 8 | 16) => 2,
        (6, 8 | 16) => 4,
        _ => return None,
    };

    let mut palette: Option<&[u8]> = None;
    let mut trns: Option<&[u8]> = None;
    let mut idat: Vec<u8> = Vec::new();

    while pos < bytes.len() {
        let (ctype, data, next_pos) = read_png_chunk(bytes, pos)?;
        match ctype {
            // Animated PNG (APNG): skip re-encoding so animation frames are preserved verbatim.
            b"acTL" | b"fcTL" | b"fdAT" => return None,
            b"PLTE" => {
                if data.is_empty() || !data.len().is_multiple_of(3) || data.len() > 768 {
                    return None;
                }
                palette = Some(data);
            }
            b"tRNS" => trns = Some(data),
            b"IDAT" => {
                if idat.len().checked_add(data.len())? > MAX_ASSET_INPUT_BYTES {
                    return None;
                }
                idat.extend_from_slice(data);
            }
            b"IEND" => break,
            _ => {}
        }
        pos = next_pos;
    }

    if idat.is_empty() || (color_type == 3 && palette.is_none()) {
        return None;
    }

    let bits_per_pixel = channels.checked_mul(usize::from(bit_depth))?;
    let stride = (usize::try_from(width).ok()?.checked_mul(bits_per_pixel)?).div_ceil(8);
    let height_usize = usize::try_from(height).ok()?;
    let raw_len = height_usize.checked_mul(stride.checked_add(1)?)?;
    if raw_len > MAX_PNG_RAW_BYTES {
        return None;
    }

    let mut decoder = ZlibDecoder::new(idat.as_slice()).take(raw_len as u64 + 1);
    let mut raw = Vec::with_capacity(raw_len.min(1 << 20));
    decoder.read_to_end(&mut raw).ok()?;
    if raw.len() != raw_len {
        return None;
    }

    let filter_step = (bits_per_pixel / 8).max(1);
    for row in 0..height_usize {
        let row_start = row * (stride + 1);
        let (before, rest) = raw.split_at_mut(row_start);
        let (&mut filter_type, current) = rest.get_mut(..=stride)?.split_first_mut()?;
        let prev = if row > 0 {
            Some(before.at(row_start - stride..row_start))
        } else {
            None
        };
        unfilter_scanline(filter_type, current, prev, filter_step)?;
    }

    let pixel_count = usize::try_from(width).ok()?.checked_mul(height_usize)?;
    let mut rgba = Vec::with_capacity(pixel_count.checked_mul(4)?);
    let width_usize = usize::try_from(width).ok()?;

    for row in 0..height_usize {
        let line = raw.at(row * (stride + 1) + 1..row * (stride + 1) + 1 + stride);
        decode_png_row(
            line,
            width_usize,
            color_type,
            bit_depth,
            palette,
            trns,
            &mut rgba,
        )?;
    }

    Some(RgbaImage {
        width,
        height,
        data: rgba,
    })
}

fn read_png_chunk(bytes: &[u8], pos: usize) -> Option<(&[u8], &[u8], usize)> {
    let len_bytes = bytes.get(pos..pos + 4)?;
    let len = usize::try_from(u32::from_be_bytes([
        len_bytes[0],
        len_bytes[1],
        len_bytes[2],
        len_bytes[3],
    ]))
    .ok()?;
    let ctype = bytes.get(pos + 4..pos + 8)?;
    let start = pos + 8;
    let end = start.checked_add(len)?;
    let next = end.checked_add(4)?;
    if next > bytes.len() {
        return None;
    }
    Some((ctype, &bytes[start..end], next))
}

fn unfilter_scanline(
    filter: u8,
    current: &mut [u8],
    prev: Option<&[u8]>,
    step: usize,
) -> Option<()> {
    match filter {
        0 => Some(()),
        1 => {
            for i in step..current.len() {
                current[i] = current[i].wrapping_add(current[i - step]);
            }
            Some(())
        }
        2 => {
            if let Some(prev) = prev {
                for (cur, &up) in current.iter_mut().zip(prev) {
                    *cur = cur.wrapping_add(up);
                }
            }
            Some(())
        }
        3 => {
            for i in 0..current.len() {
                let left = if i >= step { current[i - step] } else { 0 };
                let up = prev.and_then(|p| p.get(i).copied()).unwrap_or(0);
                let avg = ((u16::from(left) + u16::from(up)) / 2) as u8;
                current[i] = current[i].wrapping_add(avg);
            }
            Some(())
        }
        4 => {
            for i in 0..current.len() {
                let a = if i >= step { current[i - step] } else { 0 };
                let b = prev.and_then(|p| p.get(i).copied()).unwrap_or(0);
                let c = if i >= step {
                    prev.and_then(|p| p.get(i - step).copied()).unwrap_or(0)
                } else {
                    0
                };
                current[i] = current[i].wrapping_add(paeth_predictor(a, b, c));
            }
            Some(())
        }
        _ => None,
    }
}

fn decode_png_row(
    line: &[u8],
    width: usize,
    color_type: u8,
    bit_depth: u8,
    palette: Option<&[u8]>,
    trns: Option<&[u8]>,
    out: &mut Vec<u8>,
) -> Option<()> {
    match (color_type, bit_depth) {
        (6, 8) => {
            out.extend_from_slice(line.get(..width * 4)?);
        }
        (6, 16) => {
            for px in line.get(..width * 8)?.as_chunks::<8>().0 {
                out.extend_from_slice(&[px[0], px[2], px[4], px[6]]);
            }
        }
        (2, 8) => {
            let trns_rgb = trns.filter(|t| t.len() >= 6).map(|t| {
                [
                    u16::from_be_bytes([t[0], t[1]]),
                    u16::from_be_bytes([t[2], t[3]]),
                    u16::from_be_bytes([t[4], t[5]]),
                ]
            });
            for px in line.get(..width * 3)?.as_chunks::<3>().0 {
                let alpha =
                    if trns_rgb == Some([u16::from(px[0]), u16::from(px[1]), u16::from(px[2])]) {
                        0
                    } else {
                        255
                    };
                out.extend_from_slice(&[px[0], px[1], px[2], alpha]);
            }
        }
        (2, 16) => {
            let trns_rgb16 = trns
                .filter(|t| t.len() >= 6)
                .map(|t| [t[0], t[1], t[2], t[3], t[4], t[5]]);
            for px in line.get(..width * 6)?.as_chunks::<6>().0 {
                let alpha = if trns_rgb16 == Some(*px) { 0 } else { 255 };
                out.extend_from_slice(&[px[0], px[2], px[4], alpha]);
            }
        }
        (4, 8) => {
            for px in line.get(..width * 2)?.as_chunks::<2>().0 {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        (4, 16) => {
            for px in line.get(..width * 4)?.as_chunks::<4>().0 {
                out.extend_from_slice(&[px[0], px[0], px[0], px[2]]);
            }
        }
        (0, 8) => {
            let trns_g = trns
                .filter(|t| t.len() >= 2)
                .map(|t| u16::from_be_bytes([t[0], t[1]]));
            for &g in line.get(..width)? {
                let a = if trns_g == Some(u16::from(g)) { 0 } else { 255 };
                out.extend_from_slice(&[g, g, g, a]);
            }
        }
        (0, 16) => {
            let trns_g16 = trns.filter(|t| t.len() >= 2).map(|t| [t[0], t[1]]);
            for px in line.get(..width * 2)?.as_chunks::<2>().0 {
                let g = px[0];
                let a = if trns_g16 == Some(*px) { 0 } else { 255 };
                out.extend_from_slice(&[g, g, g, a]);
            }
        }
        (0, 1 | 2 | 4) => {
            let max_val = (1u16 << bit_depth) - 1;
            let trns_val = trns
                .filter(|t| t.len() >= 2)
                .map(|t| u16::from_be_bytes([t[0], t[1]]));
            for x in 0..width {
                let sample = read_packed_sample(line, x, bit_depth)?;
                let g = ((u16::from(sample) * 255 + max_val / 2) / max_val) as u8;
                let a = if trns_val == Some(u16::from(sample)) {
                    0
                } else {
                    255
                };
                out.extend_from_slice(&[g, g, g, a]);
            }
        }
        (3, 1 | 2 | 4 | 8) => {
            let pal = palette?;
            for x in 0..width {
                let idx = usize::from(read_packed_sample(line, x, bit_depth)?);
                let base = idx.checked_mul(3)?;
                let r = *pal.get(base)?;
                let g = *pal.get(base + 1)?;
                let b = *pal.get(base + 2)?;
                let a = trns.and_then(|t| t.get(idx).copied()).unwrap_or(255);
                out.extend_from_slice(&[r, g, b, a]);
            }
        }
        _ => return None,
    }
    Some(())
}

fn read_packed_sample(line: &[u8], x: usize, bit_depth: u8) -> Option<u8> {
    match bit_depth {
        8 => line.get(x).copied(),
        4 => {
            let byte = *line.get(x / 2)?;
            Some(if x.is_multiple_of(2) {
                byte >> 4
            } else {
                byte & 0x0F
            })
        }
        2 => {
            let byte = *line.get(x / 4)?;
            let shift = 6 - (x % 4) * 2;
            Some((byte >> shift) & 0x03)
        }
        1 => {
            let byte = *line.get(x / 8)?;
            let shift = 7 - (x % 8);
            Some((byte >> shift) & 0x01)
        }
        _ => None,
    }
}

/// Decodes an uncompressed 24-bit or 32-bit Windows BMP into straight RGBA8.
pub(super) fn decode_bmp_rgba8(bytes: &[u8]) -> Option<RgbaImage> {
    if bytes.len() < 54 || !bytes.starts_with(b"BM") {
        return None;
    }
    let pixel_offset = usize::try_from(u32::from_le_bytes([
        bytes[10], bytes[11], bytes[12], bytes[13],
    ]))
    .ok()?;
    let dib_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
    if dib_size < 40 {
        return None;
    }
    let raw_w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
    let raw_h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
    let bpp = u16::from_le_bytes([bytes[28], bytes[29]]);
    let compression = u32::from_le_bytes([bytes[30], bytes[31], bytes[32], bytes[33]]);
    if raw_w <= 0 || raw_h == 0 || compression != 0 || !matches!(bpp, 24 | 32) {
        return None;
    }
    let width = u32::try_from(raw_w).ok()?;
    let height = raw_h.unsigned_abs();
    let top_down = raw_h < 0;
    if width > MAX_IMAGE_DIM
        || height > MAX_IMAGE_DIM
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return None;
    }
    let bytes_per_px = usize::from(bpp / 8);
    let w_usize = usize::try_from(width).ok()?;
    let h_usize = usize::try_from(height).ok()?;
    let row_stride = (w_usize.checked_mul(bytes_per_px)?).div_ceil(4) * 4;
    let total_needed = pixel_offset.checked_add(row_stride.checked_mul(h_usize)?)?;
    if total_needed > bytes.len() {
        return None;
    }

    let mut rgba = vec![0u8; w_usize.checked_mul(h_usize)?.checked_mul(4)?];
    let mut any_nonzero_alpha = false;
    for y in 0..h_usize {
        let src_y = if top_down { y } else { h_usize - 1 - y };
        let src_row = &bytes[pixel_offset + src_y * row_stride..][..w_usize * bytes_per_px];
        let dst_row = rgba.at_mut(y * w_usize * 4..(y + 1) * w_usize * 4);
        for x in 0..w_usize {
            let b = src_row.copy_at(x * bytes_per_px);
            let g = src_row.copy_at(x * bytes_per_px + 1);
            let r = src_row.copy_at(x * bytes_per_px + 2);
            let a = if bytes_per_px == 4 {
                let raw_a = src_row.copy_at(x * bytes_per_px + 3);
                if raw_a != 0 {
                    any_nonzero_alpha = true;
                }
                raw_a
            } else {
                255
            };
            *dst_row.at_mut(x * 4) = r;
            *dst_row.at_mut(x * 4 + 1) = g;
            *dst_row.at_mut(x * 4 + 2) = b;
            *dst_row.at_mut(x * 4 + 3) = a;
        }
    }

    // 32-bit BI_RGB BMPs whose 4th byte is uniformly 0 are opaque XRGB, not fully transparent.
    if bytes_per_px == 4 && !any_nonzero_alpha {
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }

    Some(RgbaImage {
        width,
        height,
        data: rgba,
    })
}

/// Downscales an RGBA image using alpha-premultiplied integer box/area averaging
/// so transparent edges never bleed dark halos into neighboring colors.
pub(crate) fn downscale_rgba(src: &RgbaImage, dst_w: u32, dst_h: u32) -> RgbaImage {
    let sw = src.width as usize;
    let sh = src.height as usize;
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    let mut dst = vec![0u8; dw * dh * 4];

    for dy in 0..dh {
        let y0 = (dy * sh) / dh;
        let y1 = (((dy + 1) * sh) / dh).max(y0 + 1).min(sh);
        for dx in 0..dw {
            let x0 = (dx * sw) / dw;
            let x1 = (((dx + 1) * sw) / dw).max(x0 + 1).min(sw);
            let mut sum_r: u64 = 0;
            let mut sum_g: u64 = 0;
            let mut sum_b: u64 = 0;
            let mut sum_a: u64 = 0;
            let mut count: u64 = 0;
            for sy in y0..y1 {
                let row_off = sy * sw * 4;
                for sx in x0..x1 {
                    let off = row_off + sx * 4;
                    let a = u64::from(src.data.copy_at(off + 3));
                    sum_r += u64::from(src.data.copy_at(off)) * a;
                    sum_g += u64::from(src.data.copy_at(off + 1)) * a;
                    sum_b += u64::from(src.data.copy_at(off + 2)) * a;
                    sum_a += a;
                    count += 1;
                }
            }
            let dst_off = (dy * dw + dx) * 4;
            if sum_a == 0 {
                *dst.at_mut(dst_off) = 0;
                *dst.at_mut(dst_off + 1) = 0;
                *dst.at_mut(dst_off + 2) = 0;
                *dst.at_mut(dst_off + 3) = 0;
            } else {
                let half_a = sum_a / 2;
                *dst.at_mut(dst_off) = ((sum_r + half_a) / sum_a).min(255) as u8;
                *dst.at_mut(dst_off + 1) = ((sum_g + half_a) / sum_a).min(255) as u8;
                *dst.at_mut(dst_off + 2) = ((sum_b + half_a) / sum_a).min(255) as u8;
                *dst.at_mut(dst_off + 3) = ((sum_a + count / 2) / count).min(255) as u8;
            }
        }
    }

    RgbaImage {
        width: dst_w.max(1),
        height: dst_h.max(1),
        data: dst,
    }
}

/// Encodes an RGBA8 image as a valid PNG using Paeth filtering and `flate2`
/// compression level 9 (`Compression::best()`). Automatically selects color
/// type 2 (RGB) when every pixel is fully opaque to save 25% raw scanline size.
pub(crate) fn encode_png_best(image: &RgbaImage) -> Option<Vec<u8>> {
    if image.width == 0 || image.height == 0 {
        return None;
    }
    let w = usize::try_from(image.width).ok()?;
    let h = usize::try_from(image.height).ok()?;
    if image.data.len() != w.checked_mul(h)?.checked_mul(4)? {
        return None;
    }

    let opaque = image.data.as_chunks::<4>().0.iter().all(|px| px[3] == 255);
    let (color_type, bpp): (u8, usize) = if opaque { (2, 3) } else { (6, 4) };
    let row_bytes = w.checked_mul(bpp)?;

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    let mut cur_row = Vec::with_capacity(row_bytes);
    let mut prev_row: Vec<u8> = Vec::new();
    let mut filtered = Vec::with_capacity(row_bytes + 1);

    for y in 0..h {
        let rgba_row = image.data.at(y * w * 4..(y + 1) * w * 4);
        cur_row.clear();
        if opaque {
            for px in rgba_row.as_chunks::<4>().0 {
                cur_row.extend_from_slice(&px[..3]);
            }
        } else {
            cur_row.extend_from_slice(rgba_row);
        }

        filtered.clear();
        filtered.push(4); // Paeth scanline filter
        for (i, &cur) in cur_row.iter().enumerate() {
            let a = if i >= bpp {
                cur_row.copy_at(i - bpp)
            } else {
                0
            };
            let b = prev_row.get(i).copied().unwrap_or(0);
            let c = if i >= bpp {
                prev_row.get(i - bpp).copied().unwrap_or(0)
            } else {
                0
            };
            filtered.push(cur.wrapping_sub(paeth_predictor(a, b, c)));
        }
        encoder.write_all(&filtered).ok()?;
        std::mem::swap(&mut prev_row, &mut cur_row);
    }

    let compressed = encoder.finish().ok()?;
    let mut out = Vec::with_capacity(8 + 25 + 12 + compressed.len() + 12);
    out.extend_from_slice(&PNG_SIGNATURE);

    let mut ihdr = [0u8; 13];
    ihdr.at_mut(0..4).copy_all(&image.width.to_be_bytes());
    ihdr.at_mut(4..8).copy_all(&image.height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = color_type;
    write_png_chunk(&mut out, *b"IHDR", &ihdr)?;
    write_png_chunk(&mut out, *b"IDAT", &compressed)?;
    write_png_chunk(&mut out, *b"IEND", &[])?;
    Some(out)
}

pub(super) fn write_png_chunk(out: &mut Vec<u8>, ctype: [u8; 4], data: &[u8]) -> Option<()> {
    let len = u32::try_from(data.len()).ok()?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&ctype);
    out.extend_from_slice(data);
    let mut crc = flate2::Crc::new();
    crc.update(&ctype);
    crc.update(data);
    out.extend_from_slice(&crc.sum().to_be_bytes());
    Some(())
}
