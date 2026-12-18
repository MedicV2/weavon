//! WebP RIFF container and ALPH chunk decoder.

use weavon_ast::slicing::SliceExt as _;
use weavon_core::Context;

use super::super::image::{ColorSpace, Failure, skip};
use super::scale::{downscale_buffers, target_dimensions};
use super::webp_vp8::decode_vp8_lossy;
use super::webp_vp8l::{decode_vp8l, decode_vp8l_raw_image};
use super::{DecodedImage, check_input_dimensions, check_source_budget, source_decode_budget};

pub(in super::super) fn is_webp(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
}

pub(in super::super) fn decode_webp(
    bytes: &[u8],
    context: &Context,
    max_bytes: usize,
) -> Result<DecodedImage, Failure> {
    if !is_webp(bytes) {
        return skip("the WebP header is invalid");
    }
    let max_peak = source_decode_budget(max_bytes);
    let mut pos = 12usize;
    let mut alph_chunk: Option<&[u8]> = None;
    let mut canvas_dims: Option<(u32, u32)> = None;

    while pos + 8 <= bytes.len() {
        context.check_deadline()?;
        let fourcc = bytes.at(pos..pos + 4);
        let size = u32::from_le_bytes([
            bytes.copy_at(pos + 4),
            bytes.copy_at(pos + 5),
            bytes.copy_at(pos + 6),
            bytes.copy_at(pos + 7),
        ]) as usize;
        pos += 8;
        let Some(chunk) = bytes.get(pos..pos.saturating_add(size)) else {
            return skip("the WebP chunk is truncated");
        };
        pos = pos.saturating_add(size).saturating_add(size & 1);
        match fourcc {
            b"VP8X" if chunk.len() >= 10 => {
                let cw = 1
                    + (u32::from(chunk[4])
                        | (u32::from(chunk[5]) << 8)
                        | (u32::from(chunk[6]) << 16));
                let ch = 1
                    + (u32::from(chunk[7])
                        | (u32::from(chunk[8]) << 8)
                        | (u32::from(chunk[9]) << 16));
                check_input_dimensions(cw, ch)?;
                canvas_dims = Some((cw, ch));
            }
            b"ALPH" => alph_chunk = Some(chunk),
            b"VP8L" => {
                let (w, h, argb) = decode_vp8l(chunk, context, max_bytes, max_peak)?;
                let (dst_w, dst_h) = target_dimensions(w, h, 3, true, max_bytes)?;
                let mut color = Vec::with_capacity(argb.len() * 3);
                let mut alpha = Vec::with_capacity(argb.len());
                let mut any_trans = false;
                for px in argb {
                    let a = (px >> 24) as u8;
                    color.push((px >> 16) as u8);
                    color.push((px >> 8) as u8);
                    color.push(px as u8);
                    alpha.push(a);
                    any_trans |= a != 255;
                }
                let alpha = any_trans.then_some(alpha);
                let (color, alpha) = downscale_buffers(w, h, 3, color, alpha, dst_w, dst_h);
                return Ok(DecodedImage {
                    width: dst_w,
                    height: dst_h,
                    color_space: ColorSpace::Rgb,
                    color,
                    alpha,
                });
            }
            b"VP8 " => {
                let has_alph = alph_chunk.is_some();
                let (w, h, rgb) = decode_vp8_lossy(chunk, context, max_bytes, max_peak, has_alph)?;
                let alpha = if let Some(ac) = alph_chunk {
                    let (aw, ah) = canvas_dims.unwrap_or((w, h));
                    if aw == w && ah == h {
                        let rgb_bytes = rgb.len();
                        let alph_budget = max_peak.saturating_sub(rgb_bytes);
                        decode_webp_alph(ac, w, h, context, alph_budget)?
                    } else {
                        None
                    }
                } else {
                    None
                };
                let has_alpha = alpha.is_some();
                let (dst_w, dst_h) = target_dimensions(w, h, 3, has_alpha, max_bytes)?;
                let (color, alpha) = downscale_buffers(w, h, 3, rgb, alpha, dst_w, dst_h);
                return Ok(DecodedImage {
                    width: dst_w,
                    height: dst_h,
                    color_space: ColorSpace::Rgb,
                    color,
                    alpha,
                });
            }
            _ => {}
        }
    }
    skip("the WebP file contains no supported image stream")
}

fn decode_webp_alph(
    chunk: &[u8],
    w: u32,
    h: u32,
    context: &Context,
    max_peak: usize,
) -> Result<Option<Vec<u8>>, Failure> {
    let Some(&header) = chunk.first() else {
        return Ok(None);
    };
    let comp = header & 0x03;
    let filter = (header >> 2) & 0x03;
    let payload = chunk.at(1..);
    let n = (w as usize).checked_mul(h as usize);
    let mut plane = match comp {
        0 => {
            check_source_budget(n, max_peak)?;
            let n = n.unwrap_or(0);
            if payload.len() < n {
                return skip("truncated raw WebP ALPH plane");
            }
            payload[..n].to_vec()
        }
        1 => {
            // VP8L-compressed ALPH holds u32 pixels (4B/px) before extracting green bytes (1B/px).
            check_source_budget(n.and_then(|p| p.checked_mul(5)), max_peak)?;
            let mut mem_left = max_peak;
            let argb =
                decode_vp8l_raw_image(payload, w as usize, h as usize, context, &mut mem_left)?;
            argb.into_iter()
                .map(|px| ((px >> 8) & 0xFF) as u8)
                .collect()
        }
        _ => return skip("unknown WebP ALPH compression method"),
    };
    let width = w as usize;
    let height = h as usize;
    if filter != 0 {
        for y in 0..height {
            if y.is_multiple_of(64) {
                context.check_deadline()?;
            }
            for x in 0..width {
                let idx = y * width + x;
                let pred = match filter {
                    1 => {
                        if x > 0 {
                            plane.copy_at(idx - 1)
                        } else if y > 0 {
                            plane.copy_at(idx - width)
                        } else {
                            0
                        }
                    }
                    2 => {
                        if y > 0 {
                            plane.copy_at(idx - width)
                        } else if x > 0 {
                            plane.copy_at(idx - 1)
                        } else {
                            0
                        }
                    }
                    3 => {
                        if x > 0 && y > 0 {
                            let l = i16::from(plane.copy_at(idx - 1));
                            let t = i16::from(plane.copy_at(idx - width));
                            let tl = i16::from(plane.copy_at(idx - width - 1));
                            (l + t - tl).clamp(0, 255) as u8
                        } else if x > 0 {
                            plane.copy_at(idx - 1)
                        } else if y > 0 {
                            plane.copy_at(idx - width)
                        } else {
                            0
                        }
                    }
                    _ => 0,
                };
                *plane.at_mut(idx) = plane.at(idx).wrapping_add(pred);
            }
        }
    }
    Ok(plane.iter().any(|&a| a != 255).then_some(plane))
}
