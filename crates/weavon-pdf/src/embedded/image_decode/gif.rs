//! GIF87a / GIF89a decoder.

use weavon_ast::slicing::CopyExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::Context;

use super::super::image::{ColorSpace, Failure, skip, skip_str};
use super::scale::{downscale_buffers, downscale_output_bytes, target_dimensions};
use super::{
    DecodedImage, MAX_INPUT_PIXELS, check_input_dimensions, check_source_budget,
    source_decode_budget,
};

pub(in super::super) fn is_gif(bytes: &[u8]) -> bool {
    bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
}

pub(in super::super) fn decode_gif(
    bytes: &[u8],
    context: &Context,
    max_bytes: usize,
) -> Result<DecodedImage, Failure> {
    if bytes.len() < 13 || !is_gif(bytes) {
        return skip("the GIF header is invalid");
    }
    let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    check_input_dimensions(width, height)?;
    let (dst_w, dst_h) = target_dimensions(width, height, 3, true, max_bytes)?;
    let max_peak = source_decode_budget(max_bytes);
    let w = width as usize;
    let h = height as usize;
    let canvas_pixels = w.checked_mul(h);
    let canvas_bytes = canvas_pixels.and_then(|p| p.checked_mul(4));
    let min_canvas_bytes = canvas_pixels.and_then(|p| p.checked_mul(3));
    let min_downscale_bytes = downscale_output_bytes(width, height, dst_w, dst_h, 3, false);
    let header_peak = match (
        canvas_bytes,
        min_canvas_bytes.and_then(|c| min_downscale_bytes.and_then(|d| c.checked_add(d))),
    ) {
        (Some(a), Some(b)) => Some(a.max(b)),
        _ => None,
    };
    check_source_budget(header_peak, max_peak)?;

    let packed = bytes[10];
    let has_gct = (packed & 0x80) != 0;
    let gct_size = 1usize << ((packed & 0x07) + 1);
    let mut pos = 13usize;
    let gct = if has_gct {
        let len = gct_size * 3;
        let Some(slice) = bytes.get(pos..pos + len) else {
            return skip("the GIF global color table is truncated");
        };
        pos += len;
        Some(slice)
    } else {
        None
    };

    let screen = GifScreen {
        width,
        height,
        dst_w,
        dst_h,
        max_peak,
        gct,
    };
    let mut transparent_idx: Option<u8> = None;
    let mut blocks_seen = 0usize;
    while pos < bytes.len() {
        blocks_seen += 1;
        if blocks_seen.is_multiple_of(256) {
            context.check_deadline()?;
        }
        match bytes[pos] {
            0x3B => break,
            0x21 => pos = read_gif_extension(bytes, pos, &mut transparent_idx)?,
            0x2C => return decode_gif_image(bytes, pos, &screen, transparent_idx, context),
            _ => pos += 1,
        }
    }
    skip("the GIF file contains no image frames")
}

fn read_gif_extension(
    bytes: &[u8],
    mut pos: usize,
    transparent_idx: &mut Option<u8>,
) -> Result<usize, Failure> {
    pos += 1;
    let Some(&label) = bytes.get(pos) else {
        return skip("the GIF extension is truncated");
    };
    pos += 1;
    if label == 0xF9 {
        let Some(&sz) = bytes.get(pos) else {
            return skip("the GIF graphics control extension is truncated");
        };
        pos += 1;
        if sz >= 4
            && let Some(ext) = bytes.get(pos..pos + usize::from(sz))
        {
            *transparent_idx = if (ext[0] & 0x01) != 0 {
                Some(ext[3])
            } else {
                None
            };
        }
        pos = pos.saturating_add(usize::from(sz));
    }
    skip_gif_subblocks(bytes, pos)
}

struct GifScreen<'a> {
    width: u32,
    height: u32,
    dst_w: u32,
    dst_h: u32,
    max_peak: usize,
    gct: Option<&'a [u8]>,
}

fn decode_gif_image(
    bytes: &[u8],
    mut pos: usize,
    screen: &GifScreen<'_>,
    transparent_idx: Option<u8>,
    context: &Context,
) -> Result<DecodedImage, Failure> {
    let &GifScreen {
        width,
        height,
        dst_w,
        dst_h,
        max_peak,
        gct,
    } = screen;
    let w = width as usize;
    let h = height as usize;
    let canvas_pixels = w.checked_mul(h);
    if bytes.len().saturating_sub(pos) < 10 {
        return skip("the GIF image descriptor is truncated");
    }
    let left = usize::from(u16::from_le_bytes([
        bytes.copy_at(pos + 1),
        bytes.copy_at(pos + 2),
    ]));
    let top = usize::from(u16::from_le_bytes([
        bytes.copy_at(pos + 3),
        bytes.copy_at(pos + 4),
    ]));
    let img_w = usize::from(u16::from_le_bytes([
        bytes.copy_at(pos + 5),
        bytes.copy_at(pos + 6),
    ]));
    let img_h = usize::from(u16::from_le_bytes([
        bytes.copy_at(pos + 7),
        bytes.copy_at(pos + 8),
    ]));
    let img_packed = bytes.copy_at(pos + 9);
    pos += 10;
    let has_lct = (img_packed & 0x80) != 0;
    let interlaced = (img_packed & 0x40) != 0;
    let lct = if has_lct {
        let len = (1usize << ((img_packed & 0x07) + 1)) * 3;
        let Some(slice) = bytes.get(pos..pos + len) else {
            return skip("the GIF local color table is truncated");
        };
        pos += len;
        Some(slice)
    } else {
        None
    };
    let Some(palette) = lct.or(gct) else {
        return skip("the GIF frame has no color table");
    };
    let Some(&min_code_size) = bytes.get(pos) else {
        return skip("the GIF image data is truncated");
    };
    pos += 1;
    if !(2..=8).contains(&min_code_size) {
        return skip(weavon_ast::join_text!(
            "invalid GIF LZW code size ",
            min_code_size
        ));
    }
    let expected_pixels = img_w.saturating_mul(img_h);
    if expected_pixels == 0 || expected_pixels > MAX_INPUT_PIXELS {
        return skip("the GIF frame dimensions are invalid");
    }
    let sub_rect =
        left > 0 || top > 0 || left.saturating_add(img_w) < w || top.saturating_add(img_h) < h;
    let need_alpha = transparent_idx.is_some() || sub_rect;
    let canvas_bpp = if need_alpha { 4usize } else { 3usize };
    let subblock_start = pos;
    let mut lzw_payload_bytes = 0usize;
    let mut scan_pos = subblock_start;
    while let Some(&sub_len) = bytes.get(scan_pos) {
        scan_pos += 1;
        if sub_len == 0 {
            break;
        }
        let n = usize::from(sub_len);
        if bytes.get(scan_pos..scan_pos + n).is_none() {
            return skip("the GIF image sub-block is truncated");
        }
        lzw_payload_bytes = lzw_payload_bytes
            .checked_add(n)
            .ok_or_else(|| skip_str("the GIF image payload size overflows".to_owned()))?;
        scan_pos += n;
    }
    let frame_canvas_bytes = canvas_pixels.and_then(|p| p.checked_mul(canvas_bpp));
    let downscale_bytes = downscale_output_bytes(width, height, dst_w, dst_h, 3, need_alpha);
    let lzw_peak = lzw_payload_bytes.checked_add(expected_pixels);
    let blit_peak = frame_canvas_bytes.and_then(|c| c.checked_add(expected_pixels));
    let downscale_peak =
        frame_canvas_bytes.and_then(|c| downscale_bytes.and_then(|d| c.checked_add(d)));
    let peak = match (lzw_peak, blit_peak, downscale_peak) {
        (Some(a), Some(b), Some(c)) => Some(a.max(b).max(c)),
        _ => None,
    };
    check_source_budget(peak, max_peak)?;

    let mut lzw_data = Vec::with_capacity(lzw_payload_bytes);
    while let Some(&sub_len) = bytes.get(pos) {
        pos += 1;
        if sub_len == 0 {
            break;
        }
        let n = usize::from(sub_len);
        let Some(chunk) = bytes.get(pos..pos + n) else {
            return skip("the GIF image sub-block is truncated");
        };
        lzw_data.extend_from_slice(chunk);
        pos += n;
    }
    let indices = gif_lzw_decode(&lzw_data, min_code_size, expected_pixels, context)?;
    drop(lzw_data);
    let mut color = vec![0u8; w * h * 3];
    // Initialize uncovered logical-screen pixels as transparent whenever the first
    // frame uses transparency or only paints a sub-rectangle of the canvas.
    let mut alpha = need_alpha.then(|| vec![0u8; w * h]);
    let mut src_row = 0usize;
    let passes: &[(usize, usize)] = if interlaced {
        &[(0, 8), (4, 8), (2, 4), (1, 2)]
    } else {
        &[(0, 1)]
    };
    for &(start_y, step_y) in passes {
        let mut ly = start_y;
        while ly < img_h {
            let dy = top.saturating_add(ly);
            if dy < h {
                for lx in 0..img_w {
                    let dx = left.saturating_add(lx);
                    if dx >= w {
                        continue;
                    }
                    let idx = indices.get(src_row * img_w + lx).copied().unwrap_or(0);
                    let dst = dy * w + dx;
                    if transparent_idx == Some(idx) {
                        if let Some(a) = alpha.as_mut() {
                            *a.at_mut(dst) = 0;
                        }
                    } else {
                        let p = usize::from(idx) * 3;
                        if let Some(rgb) = palette.get(p..p + 3) {
                            color.at_mut(dst * 3..dst * 3 + 3).copy_all(rgb);
                        }
                        if let Some(a) = alpha.as_mut() {
                            *a.at_mut(dst) = 255;
                        }
                    }
                }
            }
            src_row += 1;
            ly += step_y;
        }
    }
    drop(indices);
    let alpha = alpha.filter(|a| a.iter().any(|&v| v != 255));
    let (color, alpha) = downscale_buffers(width, height, 3, color, alpha, dst_w, dst_h);
    Ok(DecodedImage {
        width: dst_w,
        height: dst_h,
        color_space: ColorSpace::Rgb,
        color,
        alpha,
    })
}

fn skip_gif_subblocks(bytes: &[u8], mut pos: usize) -> Result<usize, Failure> {
    while let Some(&len) = bytes.get(pos) {
        pos += 1;
        if len == 0 {
            return Ok(pos);
        }
        pos = pos
            .checked_add(usize::from(len))
            .filter(|&p| p <= bytes.len())
            .ok_or_else(|| skip_str("the GIF sub-block is truncated".to_owned()))?;
    }
    Ok(pos)
}

fn gif_lzw_decode(
    data: &[u8],
    min_code_size: u8,
    max_pixels: usize,
    context: &Context,
) -> Result<Vec<u8>, Failure> {
    let clear = 1u16 << min_code_size;
    let eoi = clear + 1;
    let mut code_size = min_code_size + 1;
    let mut next_code = eoi + 1;
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    for i in 0..clear {
        *suffix.at_mut(usize::from(i)) = i as u8;
    }
    let mut out = Vec::with_capacity(max_pixels.min(262_144));
    let mut stack = Vec::with_capacity(4096);
    let mut bit_buf = 0u32;
    let mut bit_count = 0u8;
    let mut byte_pos = 0usize;
    let mut prev_code: Option<u16> = None;
    let mut first_char = 0u8;
    let mut iter = 0usize;

    loop {
        iter += 1;
        if iter.is_multiple_of(8192) {
            context.check_deadline()?;
        }
        while bit_count < code_size {
            let Some(&b) = data.get(byte_pos) else {
                break;
            };
            byte_pos += 1;
            bit_buf |= u32::from(b) << bit_count;
            bit_count += 8;
        }
        if bit_count < code_size {
            break;
        }
        let code = (bit_buf & ((1u32 << code_size) - 1)) as u16;
        bit_buf >>= code_size;
        bit_count -= code_size;

        if code == clear {
            code_size = min_code_size + 1;
            next_code = eoi + 1;
            prev_code = None;
            continue;
        }
        if code == eoi {
            break;
        }
        let mut cur = code;
        stack.clear();
        if cur >= next_code {
            if cur == next_code
                && let Some(prev) = prev_code
            {
                stack.push(first_char);
                cur = prev;
            } else {
                return skip("corrupt GIF LZW code stream");
            }
        }
        let mut steps = 0usize;
        while cur >= clear {
            steps += 1;
            if steps > 4096 {
                return skip("cyclic GIF LZW dictionary");
            }
            stack.push(suffix.copy_at(usize::from(cur)));
            cur = prefix[usize::from(cur)];
        }
        first_char = suffix.copy_at(usize::from(cur));
        stack.push(first_char);
        for &pixel in stack.iter().rev() {
            if out.len() >= max_pixels {
                return Ok(out);
            }
            if out.len() == out.capacity() {
                let remaining = max_pixels.saturating_sub(out.len());
                let grow = remaining.min(out.capacity().max(65_536));
                out.reserve_exact(grow);
            }
            out.push(pixel);
        }
        if let Some(prev) = prev_code
            && next_code < 4096
        {
            prefix[usize::from(next_code)] = prev;
            suffix[usize::from(next_code)] = first_char;
            next_code += 1;
            if next_code == (1u16 << code_size) && code_size < 12 {
                code_size += 1;
            }
        }
        prev_code = Some(code);
        if out.len() >= max_pixels {
            break;
        }
    }
    Ok(out)
}
