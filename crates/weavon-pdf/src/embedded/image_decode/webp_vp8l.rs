//! VP8L lossless WebP decoder.

use weavon_ast::slicing::SliceExt as _;
use weavon_core::Context;

use super::super::image::{Failure, skip, skip_str};
use super::scale::target_dimensions;
use super::{MAX_INPUT_PIXELS, check_input_dimensions, check_source_budget};

/// Maximum number of VP8L Huffman meta-groups permitted in one stream.
const MAX_VP8L_GROUPS: usize = 4096;

/// Valid VP8L distance prefix alphabet size (0..40).
const VP8L_DISTANCE_ALPHABET: usize = 40;

struct LsbBits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u64,
    bits: u32,
}

impl<'a> LsbBits<'a> {
    fn new(data: &'a [u8]) -> Self {
        LsbBits {
            data,
            pos: 0,
            buf: 0,
            bits: 0,
        }
    }

    fn refill(&mut self) {
        while self.bits <= 56 && self.pos < self.data.len() {
            self.buf |= u64::from(self.data[self.pos]) << self.bits;
            self.bits += 8;
            self.pos += 1;
        }
    }

    fn read(&mut self, n: u32) -> Result<u32, Failure> {
        if n == 0 {
            return Ok(0);
        }
        if n > 32 {
            return skip("invalid VP8L bit read width");
        }
        self.refill();
        if self.bits < n {
            return skip("truncated VP8L bitstream");
        }
        let val = (self.buf & ((1u64 << n) - 1)) as u32;
        self.buf >>= n;
        self.bits -= n;
        Ok(val)
    }

    fn peek(&mut self, n: u32) -> u32 {
        self.refill();
        (self.buf & ((1u64 << n) - 1)) as u32
    }

    fn consume(&mut self, n: u32) {
        self.buf >>= n;
        self.bits = self.bits.saturating_sub(n);
    }
}

#[derive(Clone)]
struct Vp8lTree {
    single: Option<u16>,
    // Sorted canonical decoding: (code_len, first_code, first_index, count) + symbols.
    lens: Vec<(u8, u32, usize, u32)>,
    symbols: Vec<u16>,
    max_bits: u8,
}

impl Vp8lTree {
    fn from_lengths(code_lengths: &[u8]) -> Result<Self, Failure> {
        let mut counts = [0u32; 16];
        let mut non_zero = 0usize;
        let mut last_sym = 0u16;
        let mut max_bits = 0u8;
        for (sym, &len) in code_lengths.iter().enumerate() {
            if len > 15 {
                return skip("invalid VP8L Huffman code length");
            }
            if len > 0 {
                counts[usize::from(len)] += 1;
                non_zero += 1;
                last_sym = sym as u16;
                max_bits = max_bits.max(len);
            }
        }
        if non_zero == 0 {
            return Ok(Vp8lTree {
                single: Some(0),
                lens: Vec::new(),
                symbols: Vec::new(),
                max_bits: 0,
            });
        }
        if non_zero == 1 {
            return Ok(Vp8lTree {
                single: Some(last_sym),
                lens: Vec::new(),
                symbols: Vec::new(),
                max_bits: 0,
            });
        }
        let mut next_code = [0u32; 16];
        let mut code = 0u32;
        for b in 1..=15 {
            code = (code + counts.copy_at(b - 1)) << 1;
            *next_code.at_mut(b) = code;
        }
        let mut by_len: [Vec<u16>; 16] = Default::default();
        for (sym, &len) in code_lengths.iter().enumerate() {
            if len > 0 {
                by_len.at_mut(usize::from(len)).push(sym as u16);
            }
        }
        let mut lens = Vec::new();
        let mut symbols = Vec::with_capacity(non_zero);
        for b in 1..=15usize {
            if counts.copy_at(b) > 0 {
                lens.push((b as u8, next_code[b], symbols.len(), counts[b]));
                symbols.extend_from_slice(&by_len[b]);
            }
        }
        Ok(Vp8lTree {
            single: None,
            lens,
            symbols,
            max_bits,
        })
    }

    fn decode(&self, bits: &mut LsbBits<'_>) -> Result<u16, Failure> {
        if let Some(sym) = self.single {
            return Ok(sym);
        }
        let peeked = bits.peek(u32::from(self.max_bits));
        let mut rev = 0u32;
        let mut prev_len = 0u8;
        for &(len, first_code, first_idx, count) in &self.lens {
            for bit_pos in prev_len..len {
                rev = (rev << 1) | ((peeked >> bit_pos) & 1);
            }
            prev_len = len;
            if rev >= first_code && rev - first_code < count {
                bits.consume(u32::from(len));
                return self
                    .symbols
                    .get(first_idx + (rev - first_code) as usize)
                    .copied()
                    .ok_or_else(|| skip_str("VP8L Huffman symbol out of bounds".to_owned()));
            }
        }
        skip("invalid VP8L Huffman code")
    }
}

fn read_vp8l_tree(bits: &mut LsbBits<'_>, alphabet_size: usize) -> Result<Vp8lTree, Failure> {
    if alphabet_size == 0 {
        return skip("empty VP8L Huffman alphabet");
    }
    let is_simple = bits.read(1)?;
    if is_simple == 1 {
        let num_symbols = bits.read(1)? + 1;
        let is_first_8bits = bits.read(1)?;
        let s0 = bits.read(if is_first_8bits == 1 { 8 } else { 1 })? as u16;
        if usize::from(s0) >= alphabet_size {
            return skip("VP8L simple Huffman symbol exceeds alphabet");
        }
        if num_symbols == 1 {
            return Ok(Vp8lTree {
                single: Some(s0),
                lens: Vec::new(),
                symbols: Vec::new(),
                max_bits: 0,
            });
        }
        let s1 = bits.read(8)? as u16;
        if usize::from(s1) >= alphabet_size {
            return skip("VP8L simple Huffman symbol exceeds alphabet");
        }
        let mut lens = vec![0u8; alphabet_size];
        *lens.at_mut(usize::from(s0)) = 1;
        *lens.at_mut(usize::from(s1)) = 1;
        return Vp8lTree::from_lengths(&lens);
    }
    const ORDER: [u8; 19] = [
        17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
    ];
    let num_code_lengths = (bits.read(4)? + 4) as usize;
    if num_code_lengths > 19 {
        return skip("invalid VP8L code length count");
    }
    let mut cl_lens = [0u8; 19];
    for &idx in ORDER.iter().take(num_code_lengths) {
        cl_lens[usize::from(idx)] = bits.read(3)? as u8;
    }
    let cl_tree = Vp8lTree::from_lengths(&cl_lens)?;
    let max_symbol = if bits.read(1)? == 1 {
        let length_nbits = 2 + 2 * bits.read(3)?;
        let ms = bits.read(length_nbits)? as usize + 2;
        if ms > alphabet_size {
            return skip("VP8L max_symbol exceeds alphabet");
        }
        ms
    } else {
        alphabet_size
    };
    let mut lengths = vec![0u8; alphabet_size];
    let mut sym = 0usize;
    let mut prev_non_zero = 8u8;
    let mut remaining = max_symbol;
    while sym < alphabet_size && remaining > 0 {
        remaining -= 1;
        let code = cl_tree.decode(bits)?;
        match code {
            0..=15 => {
                *lengths.at_mut(sym) = code as u8;
                if code > 0 {
                    prev_non_zero = code as u8;
                }
                sym += 1;
            }
            16 => {
                let repeat = bits.read(2)? as usize + 3;
                for _ in 0..repeat {
                    if sym >= alphabet_size {
                        return skip("VP8L code length repeat overflow");
                    }
                    *lengths.at_mut(sym) = prev_non_zero;
                    sym += 1;
                }
            }
            17 => {
                let repeat = bits.read(3)? as usize + 3;
                sym = sym.saturating_add(repeat);
            }
            18 => {
                let repeat = bits.read(7)? as usize + 11;
                sym = sym.saturating_add(repeat);
            }
            _ => return skip("invalid VP8L code length symbol"),
        }
    }
    Vp8lTree::from_lengths(&lengths)
}

enum Vp8lTransform {
    Predictor {
        bits: u32,
        w: usize,
        data: Vec<u32>,
    },
    Color {
        bits: u32,
        w: usize,
        data: Vec<u32>,
    },
    SubtractGreen,
    ColorIndexing {
        orig_width: usize,
        width_bits: u32,
        palette: Vec<u32>,
    },
}

pub(super) fn decode_vp8l(
    bytes: &[u8],
    context: &Context,
    max_bytes: usize,
    max_peak: usize,
) -> Result<(u32, u32, Vec<u32>), Failure> {
    if bytes.len() < 5 || bytes[0] != 0x2F {
        return skip("invalid VP8L signature");
    }
    let mut bits = LsbBits::new(bytes.at(1..));
    let width = bits.read(14)? + 1;
    let height = bits.read(14)? + 1;
    let _alpha_used = bits.read(1)?;
    let version = bits.read(3)?;
    if version != 0 {
        return skip("unsupported VP8L version");
    }
    check_input_dimensions(width, height)?;
    let _ = target_dimensions(width, height, 3, true, max_bytes)?;
    // Account for ARGB (4B/px) + RGB (3B/px) + alpha (1B/px) peak during conversion.
    let total_peak = (width as usize)
        .checked_mul(height as usize)
        .and_then(|p| p.checked_mul(8));
    check_source_budget(total_peak, max_peak)?;
    let mut mem_left = max_peak;
    let pixels = decode_vp8l_stream(
        &mut bits,
        width as usize,
        height as usize,
        true,
        context,
        &mut mem_left,
    )?;
    Ok((width, height, pixels))
}

pub(super) fn decode_vp8l_raw_image(
    bytes: &[u8],
    width: usize,
    height: usize,
    context: &Context,
    mem_left: &mut usize,
) -> Result<Vec<u32>, Failure> {
    let mut bits = LsbBits::new(bytes);
    decode_vp8l_stream(&mut bits, width, height, true, context, mem_left)
}

fn reserve_vp8l_mem(mem_left: &mut usize, bytes: Option<usize>) -> Result<(), Failure> {
    let Some(needed) = bytes else {
        return skip("VP8L decode memory calculation overflowed");
    };
    if needed > *mem_left {
        return skip("the WebP image exceeds the decode working memory limit");
    }
    *mem_left -= needed;
    Ok(())
}

fn decode_vp8l_stream(
    bits: &mut LsbBits<'_>,
    mut width: usize,
    height: usize,
    top_level: bool,
    context: &Context,
    mem_left: &mut usize,
) -> Result<Vec<u32>, Failure> {
    let transforms = if top_level {
        read_vp8l_transforms(bits, &mut width, height, context, mem_left)?
    } else {
        Vec::new()
    };

    let color_cache_bits = if bits.read(1)? == 1 {
        let cb = bits.read(4)?;
        if !(1..=11).contains(&cb) {
            return skip("invalid VP8L color cache size");
        }
        cb
    } else {
        0
    };
    let mut color_cache = if color_cache_bits > 0 {
        vec![0u32; 1usize << color_cache_bits]
    } else {
        Vec::new()
    };

    let (meta_bits, meta_w, meta_img, num_groups) = if top_level && bits.read(1)? == 1 {
        let mb = bits.read(3)? + 2;
        let mw = width.div_ceil(1usize << mb);
        let mh = height.div_ceil(1usize << mb);
        let img = decode_vp8l_stream(bits, mw, mh, false, context, mem_left)?;
        let max_g = img
            .iter()
            .map(|&px| ((px >> 8) & 0xFFFF) as usize)
            .max()
            .unwrap_or(0);
        (mb, mw, Some(img), max_g + 1)
    } else {
        (0, 0, None, 1)
    };
    if num_groups > MAX_VP8L_GROUPS {
        return skip("too many VP8L Huffman groups");
    }

    let green_size = 256
        + 24
        + if color_cache_bits > 0 {
            1usize << color_cache_bits
        } else {
            0
        };
    let mut groups = Vec::with_capacity(num_groups);
    for _ in 0..num_groups {
        let g = read_vp8l_tree(bits, green_size)?;
        let r = read_vp8l_tree(bits, 256)?;
        let b = read_vp8l_tree(bits, 256)?;
        let a = read_vp8l_tree(bits, 256)?;
        let d = read_vp8l_tree(bits, VP8L_DISTANCE_ALPHABET)?;
        groups.push((g, r, b, a, d));
    }

    let total = width
        .checked_mul(height)
        .filter(|&n| n <= MAX_INPUT_PIXELS)
        .ok_or_else(|| skip_str("VP8L image dimensions overflow".to_owned()))?;
    reserve_vp8l_mem(mem_left, total.checked_mul(4))?;
    let mut out = vec![0u32; total];
    let mut idx = 0usize;
    while idx < total {
        if idx.is_multiple_of(8192) {
            context.check_deadline()?;
        }
        let group_idx = if let Some(ref mimg) = meta_img {
            let x = idx % width;
            let y = idx / width;
            let m = mimg.copy_at((y >> meta_bits) * meta_w + (x >> meta_bits));
            ((m >> 8) & 0xFFFF) as usize
        } else {
            0
        };
        let Some((g_tree, r_tree, b_tree, a_tree, d_tree)) = groups.get(group_idx) else {
            return skip("invalid VP8L Huffman group index");
        };
        let sym = usize::from(g_tree.decode(bits)?);
        if sym < 256 {
            let r = u32::from(r_tree.decode(bits)?);
            let b = u32::from(b_tree.decode(bits)?);
            let a = u32::from(a_tree.decode(bits)?);
            let px = (a << 24) | (r << 16) | ((sym as u32) << 8) | b;
            *out.at_mut(idx) = px;
            if color_cache_bits > 0 {
                let hash = (px.wrapping_mul(0x1e35_a7bd)) >> (32 - color_cache_bits);
                *color_cache.at_mut(hash as usize) = px;
            }
            idx += 1;
        } else if sym < 256 + 24 {
            let len = vp8l_prefix_code(bits, (sym - 256) as u32)?;
            let d_sym = u32::from(d_tree.decode(bits)?);
            if d_sym >= VP8L_DISTANCE_ALPHABET as u32 {
                return skip("invalid VP8L distance symbol");
            }
            let dist_code = vp8l_prefix_code(bits, d_sym)?;
            let dist = vp8l_plane_to_code(width, dist_code);
            if dist == 0 || dist > idx {
                return skip("invalid VP8L backreference distance");
            }
            for _ in 0..len {
                if idx >= total {
                    return skip("VP8L backreference exceeds image size");
                }
                let px = out.copy_at(idx - dist);
                *out.at_mut(idx) = px;
                if color_cache_bits > 0 {
                    let hash = (px.wrapping_mul(0x1e35_a7bd)) >> (32 - color_cache_bits);
                    *color_cache.at_mut(hash as usize) = px;
                }
                idx += 1;
            }
        } else {
            let cache_idx = sym - 256 - 24;
            let Some(&px) = color_cache.get(cache_idx) else {
                return skip("invalid VP8L color cache index");
            };
            *out.at_mut(idx) = px;
            idx += 1;
        }
    }

    for transform in transforms.into_iter().rev() {
        match transform {
            Vp8lTransform::SubtractGreen => {
                for px in &mut out {
                    *px = add_green(*px);
                }
            }
            Vp8lTransform::Color {
                bits: sbits,
                w: tw,
                data,
            } => inverse_color_transform(&mut out, width, height, sbits, tw, &data),
            Vp8lTransform::Predictor {
                bits: sbits,
                w: tw,
                data,
            } => inverse_predictor(&mut out, width, height, sbits, tw, &data),
            Vp8lTransform::ColorIndexing {
                orig_width,
                width_bits,
                palette,
            } => {
                out = inverse_color_indexing(
                    &out, width, height, orig_width, width_bits, &palette, mem_left,
                )?;
                width = orig_width;
            }
        }
    }
    Ok(out)
}

fn read_vp8l_transforms(
    bits: &mut LsbBits<'_>,
    width: &mut usize,
    height: usize,
    context: &Context,
    mem_left: &mut usize,
) -> Result<Vec<Vp8lTransform>, Failure> {
    let mut transforms = Vec::new();
    let mut seen = [false; 4];
    while bits.read(1)? == 1 {
        let kind = bits.read(2)? as usize;
        if seen.copy_at(kind) {
            return skip("duplicate VP8L transform");
        }
        seen[kind] = true;
        match kind {
            0 => {
                let sbits = bits.read(3)? + 2;
                let tw = width.div_ceil(1usize << sbits);
                let th = height.div_ceil(1usize << sbits);
                let data = decode_vp8l_stream(bits, tw, th, false, context, mem_left)?;
                transforms.push(Vp8lTransform::Predictor {
                    bits: sbits,
                    w: tw,
                    data,
                });
            }
            1 => {
                let sbits = bits.read(3)? + 2;
                let tw = width.div_ceil(1usize << sbits);
                let th = height.div_ceil(1usize << sbits);
                let data = decode_vp8l_stream(bits, tw, th, false, context, mem_left)?;
                transforms.push(Vp8lTransform::Color {
                    bits: sbits,
                    w: tw,
                    data,
                });
            }
            2 => transforms.push(Vp8lTransform::SubtractGreen),
            3 => {
                let palette_size = bits.read(8)? as usize + 1;
                let mut palette =
                    decode_vp8l_stream(bits, palette_size, 1, false, context, mem_left)?;
                for i in 1..palette.len() {
                    *palette.at_mut(i) = add_pixels(palette.copy_at(i), palette.copy_at(i - 1));
                }
                let width_bits = if palette_size <= 2 {
                    3
                } else if palette_size <= 4 {
                    2
                } else if palette_size <= 16 {
                    1
                } else {
                    0
                };
                let orig_width = *width;
                *width = width.div_ceil(1usize << width_bits);
                transforms.push(Vp8lTransform::ColorIndexing {
                    orig_width,
                    width_bits,
                    palette,
                });
            }
            _ => return skip("unknown VP8L transform"),
        }
    }
    Ok(transforms)
}

fn inverse_color_transform(
    out: &mut [u32],
    width: usize,
    height: usize,
    sbits: u32,
    tw: usize,
    data: &[u32],
) {
    for y in 0..height {
        for x in 0..width {
            let c = data.copy_at((y >> sbits) * tw + (x >> sbits));
            let g_to_r = (c & 0xFF) as i8 as i32;
            let g_to_b = ((c >> 8) & 0xFF) as i8 as i32;
            let r_to_b = ((c >> 16) & 0xFF) as i8 as i32;
            let px = out.copy_at(y * width + x);
            let g = ((px >> 8) & 0xFF) as i8 as i32;
            let mut r = ((px >> 16) & 0xFF) as i32;
            let mut b = (px & 0xFF) as i32;
            r = (r + ((g_to_r * g) >> 5)) & 0xFF;
            let r_signed = (r as u8) as i8 as i32;
            b = (b + ((g_to_b * g) >> 5) + ((r_to_b * r_signed) >> 5)) & 0xFF;
            out[y * width + x] = (px & 0xFF00_FF00) | ((r as u32) << 16) | (b as u32);
        }
    }
}

fn inverse_predictor(
    out: &mut [u32],
    width: usize,
    height: usize,
    sbits: u32,
    tw: usize,
    data: &[u32],
) {
    if !out.is_empty() {
        out[0] = add_pixels(out[0], 0xFF00_0000);
    }
    for x in 1..width {
        out[x] = add_pixels(out.copy_at(x), out[x - 1]);
    }
    for y in 1..height {
        out[y * width] = add_pixels(out.copy_at(y * width), out.copy_at((y - 1) * width));
        for x in 1..width {
            let mode = (data.copy_at((y >> sbits) * tw + (x >> sbits)) >> 8) & 0xFF;
            let l = out[y * width + x - 1];
            let t = out.copy_at((y - 1) * width + x);
            let tl = out[(y - 1) * width + x - 1];
            let tr = if x + 1 < width {
                out.copy_at((y - 1) * width + x + 1)
            } else {
                out[y * width]
            };
            let pred = match mode {
                0 => 0xFF00_0000,
                1 => l,
                2 => t,
                3 => tr,
                4 => tl,
                5 => avg2(avg2(l, tr), t),
                6 => avg2(l, tl),
                7 => avg2(l, t),
                8 => avg2(tl, t),
                9 => avg2(t, tr),
                10 => avg2(avg2(l, tl), avg2(t, tr)),
                11 => select_pred(l, t, tl),
                12 => clamp_add_sub_full(l, t, tl),
                13 => clamp_add_sub_half(avg2(l, t), tl),
                _ => 0xFF00_0000,
            };
            out[y * width + x] = add_pixels(out.copy_at(y * width + x), pred);
        }
    }
}

fn inverse_color_indexing(
    out: &[u32],
    width: usize,
    height: usize,
    orig_width: usize,
    width_bits: u32,
    palette: &[u32],
    mem_left: &mut usize,
) -> Result<Vec<u32>, Failure> {
    let expanded_pixels = orig_width
        .checked_mul(height)
        .filter(|&n| n <= MAX_INPUT_PIXELS)
        .ok_or_else(|| skip_str("VP8L color-index dimensions overflow".to_owned()))?;
    reserve_vp8l_mem(mem_left, expanded_pixels.checked_mul(4))?;
    let mut expanded = vec![0u32; expanded_pixels];
    let pixels_per_unit = 1usize << width_bits;
    let shift_bits = 8 >> width_bits;
    let mask = (1u32 << shift_bits) - 1;
    for y in 0..height {
        for x in 0..orig_width {
            let packed_px = out.copy_at(y * width + (x >> width_bits));
            let g = (packed_px >> 8) & 0xFF;
            let shift = (x & (pixels_per_unit - 1)) * shift_bits;
            let p_idx = ((g >> shift) & mask) as usize;
            *expanded.at_mut(y * orig_width + x) = palette.get(p_idx).copied().unwrap_or(0);
        }
    }
    Ok(expanded)
}

pub(super) fn add_green(px: u32) -> u32 {
    let g = ((px >> 8) & 0xFF) as u8;
    let r = (((px >> 16) & 0xFF) as u8).wrapping_add(g);
    let b = ((px & 0xFF) as u8).wrapping_add(g);
    (px & 0xFF00_FF00) | (u32::from(r) << 16) | u32::from(b)
}

fn add_pixels(a: u32, b: u32) -> u32 {
    let aa = ((a >> 24).wrapping_add(b >> 24)) & 0xFF;
    let rr = (((a >> 16) & 0xFF).wrapping_add((b >> 16) & 0xFF)) & 0xFF;
    let gg = (((a >> 8) & 0xFF).wrapping_add((b >> 8) & 0xFF)) & 0xFF;
    let bb = ((a & 0xFF).wrapping_add(b & 0xFF)) & 0xFF;
    (aa << 24) | (rr << 16) | (gg << 8) | bb
}

fn avg2(a: u32, b: u32) -> u32 {
    (((a ^ b) & 0xFEFE_FEFE) >> 1) + (a & b)
}

fn select_pred(l: u32, t: u32, tl: u32) -> u32 {
    let mut pl = 0i32;
    let mut pt = 0i32;
    for shift in [0, 8, 16, 24] {
        let lc = ((l >> shift) & 0xFF) as i32;
        let tc = ((t >> shift) & 0xFF) as i32;
        let tlc = ((tl >> shift) & 0xFF) as i32;
        let p = lc + tc - tlc;
        pl += (p - lc).abs();
        pt += (p - tc).abs();
    }
    if pl < pt { l } else { t }
}

fn clamp_add_sub_full(a: u32, b: u32, c: u32) -> u32 {
    let mut out = 0u32;
    for shift in [0, 8, 16, 24] {
        let av = ((a >> shift) & 0xFF) as i32;
        let bv = ((b >> shift) & 0xFF) as i32;
        let cv = ((c >> shift) & 0xFF) as i32;
        out |= ((av + bv - cv).clamp(0, 255) as u32) << shift;
    }
    out
}

fn clamp_add_sub_half(a: u32, b: u32) -> u32 {
    let mut out = 0u32;
    for shift in [0, 8, 16, 24] {
        let av = ((a >> shift) & 0xFF) as i32;
        let bv = ((b >> shift) & 0xFF) as i32;
        out |= ((av + (av - bv) / 2).clamp(0, 255) as u32) << shift;
    }
    out
}

fn vp8l_prefix_code(bits: &mut LsbBits<'_>, prefix: u32) -> Result<usize, Failure> {
    if prefix >= VP8L_DISTANCE_ALPHABET as u32 {
        return skip("invalid VP8L prefix symbol");
    }
    if prefix < 4 {
        return Ok((prefix + 1) as usize);
    }
    let extra_bits = (prefix - 2) >> 1;
    let offset = (2 + (prefix & 1))
        .checked_shl(extra_bits)
        .ok_or_else(|| skip_str("VP8L prefix shift overflow".to_owned()))?;
    let extra = bits.read(extra_bits)?;
    offset
        .checked_add(extra)
        .and_then(|v| v.checked_add(1))
        .map(|v| v as usize)
        .ok_or_else(|| skip_str("VP8L prefix value overflow".to_owned()))
}

fn vp8l_plane_to_code(width: usize, dist_code: usize) -> usize {
    const MAP: [(i8, i8); 120] = [
        (0, 1),
        (1, 0),
        (1, 1),
        (-1, 1),
        (0, 2),
        (2, 0),
        (1, 2),
        (-1, 2),
        (2, 1),
        (-2, 1),
        (2, 2),
        (-2, 2),
        (0, 3),
        (3, 0),
        (1, 3),
        (-1, 3),
        (3, 1),
        (-3, 1),
        (2, 3),
        (-2, 3),
        (3, 2),
        (-3, 2),
        (0, 4),
        (4, 0),
        (1, 4),
        (-1, 4),
        (4, 1),
        (-4, 1),
        (3, 3),
        (-3, 3),
        (2, 4),
        (-2, 4),
        (4, 2),
        (-4, 2),
        (0, 5),
        (3, 4),
        (-3, 4),
        (4, 3),
        (-4, 3),
        (5, 0),
        (1, 5),
        (-1, 5),
        (5, 1),
        (-5, 1),
        (2, 5),
        (-2, 5),
        (5, 2),
        (-5, 2),
        (4, 4),
        (-4, 4),
        (3, 5),
        (-3, 5),
        (5, 3),
        (-5, 3),
        (0, 6),
        (6, 0),
        (1, 6),
        (-1, 6),
        (6, 1),
        (-6, 1),
        (2, 6),
        (-2, 6),
        (6, 2),
        (-6, 2),
        (4, 5),
        (-4, 5),
        (5, 4),
        (-5, 4),
        (3, 6),
        (-3, 6),
        (6, 3),
        (-6, 3),
        (0, 7),
        (7, 0),
        (1, 7),
        (-1, 7),
        (5, 5),
        (-5, 5),
        (7, 1),
        (-7, 1),
        (4, 6),
        (-4, 6),
        (6, 4),
        (-6, 4),
        (2, 7),
        (-2, 7),
        (7, 2),
        (-7, 2),
        (3, 7),
        (-3, 7),
        (7, 3),
        (-7, 3),
        (5, 6),
        (-5, 6),
        (6, 5),
        (-6, 5),
        (8, 0),
        (4, 7),
        (-4, 7),
        (7, 4),
        (-7, 4),
        (8, 1),
        (8, 2),
        (6, 6),
        (-6, 6),
        (8, 3),
        (5, 7),
        (-5, 7),
        (7, 5),
        (-7, 5),
        (8, 4),
        (6, 7),
        (-6, 7),
        (7, 6),
        (-7, 6),
        (8, 5),
        (7, 7),
        (-7, 7),
        (8, 6),
        (8, 7),
    ];
    if dist_code == 0 {
        return 1;
    }
    if dist_code > 120 {
        return dist_code - 120;
    }
    let (xi, yi) = MAP[dist_code - 1];
    let dist = (yi as isize) * (width as isize) + (xi as isize);
    if dist < 1 { 1 } else { dist as usize }
}
