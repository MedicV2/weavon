//! Dimension budgeting and premultiplied-alpha box downscaling.

use super::super::image::{Failure, MAX_DIMENSION, MAX_IMAGE_BYTES, skip};
use weavon_ast::slicing::SliceExt as _;

/// Computes output dimensions fitting within `MAX_DIMENSION` per side and
/// `max_bytes` total decoded output (`out_channels + has_alpha` bytes/pixel).
pub(in super::super) fn target_dimensions(
    width: u32,
    height: u32,
    out_channels: usize,
    has_alpha: bool,
    max_bytes: usize,
) -> Result<(u32, u32), Failure> {
    let bpp = out_channels + usize::from(has_alpha);
    let cap = max_bytes.min(MAX_IMAGE_BYTES);
    if cap < bpp {
        return skip(weavon_ast::join_text!(
            "the decoded image needs more than ",
            MAX_IMAGE_BYTES,
            " bytes"
        ));
    }
    let mut scale = 1.0f64;
    if width > MAX_DIMENSION {
        scale = scale.min(f64::from(MAX_DIMENSION) / f64::from(width));
    }
    if height > MAX_DIMENSION {
        scale = scale.min(f64::from(MAX_DIMENSION) / f64::from(height));
    }
    let mut dst_w = ((f64::from(width) * scale).floor() as u32).clamp(1, MAX_DIMENSION);
    let mut dst_h = ((f64::from(height) * scale).floor() as u32).clamp(1, MAX_DIMENSION);
    let needed = (dst_w as usize)
        .saturating_mul(dst_h as usize)
        .saturating_mul(bpp);
    if needed > cap {
        let ratio = (cap as f64 / needed as f64).sqrt();
        dst_w = ((f64::from(dst_w) * ratio).floor() as u32).max(1);
        dst_h = ((f64::from(dst_h) * ratio).floor() as u32).max(1);
        while (dst_w as usize)
            .saturating_mul(dst_h as usize)
            .saturating_mul(bpp)
            > cap
        {
            if dst_w >= dst_h && dst_w > 1 {
                dst_w -= 1;
            } else if dst_h > 1 {
                dst_h -= 1;
            } else {
                break;
            }
        }
    }
    Ok((dst_w, dst_h))
}

/// Returns the extra output buffer bytes allocated concurrently with the
/// source buffers when downscaling, or `0` when the dimensions match.
pub(super) fn downscale_output_bytes(
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    channels: usize,
    has_alpha: bool,
) -> Option<usize> {
    if src_w == dst_w && src_h == dst_h {
        return Some(0);
    }
    let bpp = channels.checked_add(usize::from(has_alpha))?;
    (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|pixels| pixels.checked_mul(bpp))
}

/// Box-averages a decoded image buffer to `(dst_w, dst_h)` when smaller.
///
/// When an alpha plane is present, color channels are premultiplied by alpha
/// before averaging and un-premultiplied afterward so transparent pixels do not
/// tint visible edges.
pub(super) fn downscale_buffers(
    src_w: u32,
    src_h: u32,
    channels: usize,
    color: Vec<u8>,
    alpha: Option<Vec<u8>>,
    dst_w: u32,
    dst_h: u32,
) -> (Vec<u8>, Option<Vec<u8>>) {
    if src_w == dst_w && src_h == dst_h {
        return (color, alpha);
    }
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut out_color = vec![0u8; dw * dh * channels];
    let mut out_alpha = alpha.as_ref().map(|_| vec![0u8; dw * dh]);
    for dy in 0..dh {
        let y0 = dy * sh / dh;
        let y1 = ((dy + 1) * sh / dh).max(y0 + 1).min(sh);
        for dx in 0..dw {
            let x0 = dx * sw / dw;
            let x1 = ((dx + 1) * sw / dw).max(x0 + 1).min(sw);
            let mut sum = [0u64; 3];
            let mut sum_a = 0u64;
            let mut count = 0u64;
            for sy in y0..y1 {
                let row = sy * sw;
                for sx in x0..x1 {
                    let idx = (row + sx) * channels;
                    if let Some(a) = &alpha {
                        let av = u64::from(a.get(row + sx).copied().unwrap_or(255));
                        sum_a += av;
                        for (c, slot) in sum.iter_mut().take(channels).enumerate() {
                            *slot += u64::from(color.get(idx + c).copied().unwrap_or(0)) * av;
                        }
                    } else {
                        for (c, slot) in sum.iter_mut().take(channels).enumerate() {
                            *slot += u64::from(color.get(idx + c).copied().unwrap_or(0));
                        }
                    }
                    count += 1;
                }
            }
            let out_idx = (dy * dw + dx) * channels;
            if let Some(oa) = out_alpha.as_mut() {
                *oa.at_mut(dy * dw + dx) = ((sum_a + count / 2) / count.max(1)) as u8;
                for (c, &s) in sum.iter().take(channels).enumerate() {
                    *out_color.at_mut(out_idx + c) =
                        (s + sum_a / 2).checked_div(sum_a).unwrap_or(0) as u8;
                }
            } else {
                for (c, &s) in sum.iter().take(channels).enumerate() {
                    *out_color.at_mut(out_idx + c) = ((s + count / 2) / count.max(1)) as u8;
                }
            }
        }
    }
    (out_color, out_alpha)
}
