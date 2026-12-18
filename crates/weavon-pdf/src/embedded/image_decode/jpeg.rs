//! Pure-Rust JPEG decoder (baseline SOF0 + progressive SOF2, CMYK/YCCK/RGB/Gray).

use weavon_ast::slicing::CopyExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::Context;

use super::super::image::{ColorSpace, Failure, skip, skip_str};
use super::scale::{downscale_buffers, target_dimensions};
use super::{DecodedImage, check_input_dimensions, check_source_budget, source_decode_budget};

const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[derive(Clone, Default)]
struct HuffTable {
    codes: Vec<(u16, u8, u8)>, // (code, len, symbol)
    max_code: [i32; 17],
    min_code: [i32; 17],
    val_offset: [usize; 17],
    values: Vec<u8>,
}

impl HuffTable {
    fn build(counts: &[u8; 16], symbols: &[u8]) -> Result<Self, Failure> {
        let mut table = HuffTable {
            codes: Vec::with_capacity(symbols.len()),
            max_code: [-1; 17],
            min_code: [0; 17],
            val_offset: [0; 17],
            values: symbols.to_vec(),
        };
        let mut code = 0i32;
        let mut sym_idx = 0usize;
        for bits in 1..=16usize {
            let count = usize::from(counts.copy_at(bits - 1));
            let limit = 1i32 << bits;
            table.min_code[bits] = code;
            table.val_offset[bits] = sym_idx;
            for _ in 0..count {
                if code >= limit {
                    return skip("over-subscribed JPEG Huffman table");
                }
                let Some(&sym) = symbols.get(sym_idx) else {
                    return skip("truncated JPEG Huffman table");
                };
                table.codes.push((code as u16, bits as u8, sym));
                code += 1;
                sym_idx += 1;
            }
            table.max_code[bits] = if count > 0 { code - 1 } else { -1 };
            code <<= 1;
        }
        Ok(table)
    }
}

struct JpegBits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    bits: u8,
    hit_marker: Option<u8>,
}

impl<'a> JpegBits<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        JpegBits {
            data,
            pos,
            buf: 0,
            bits: 0,
            hit_marker: None,
        }
    }

    fn refill(&mut self) {
        while self.bits <= 24 {
            if self.hit_marker.is_some() {
                return;
            }
            let Some(&b) = self.data.get(self.pos) else {
                return;
            };
            self.pos += 1;
            if b == 0xFF {
                while self.data.get(self.pos) == Some(&0xFF) {
                    self.pos += 1;
                }
                match self.data.get(self.pos).copied() {
                    Some(0x00) => {
                        self.pos += 1;
                        self.buf = (self.buf << 8) | 0xFF;
                        self.bits += 8;
                    }
                    Some(m) => {
                        self.pos += 1;
                        self.hit_marker = Some(m);
                        return;
                    }
                    None => return,
                }
            } else {
                self.buf = (self.buf << 8) | u32::from(b);
                self.bits += 8;
            }
        }
    }

    fn read_bits(&mut self, n: u8) -> Result<u16, Failure> {
        if n == 0 {
            return Ok(0);
        }
        if n > 16 {
            return skip("invalid JPEG bit count");
        }
        self.refill();
        if self.bits < n {
            let pad = n - self.bits;
            let val = if self.bits == 0 {
                0
            } else {
                self.buf & ((1u32 << self.bits) - 1)
            };
            self.bits = 0;
            return Ok(((val << pad) & 0xFFFF) as u16);
        }
        self.bits -= n;
        let mask = 1u32
            .checked_shl(u32::from(n))
            .ok_or_else(|| skip_str("invalid JPEG bit mask".to_owned()))?
            - 1;
        let val = (self.buf >> self.bits) & mask;
        Ok(val as u16)
    }

    fn decode_huff(&mut self, table: &HuffTable) -> Result<u8, Failure> {
        let mut code = 0i32;
        for bits in 1..=16usize {
            let bit = i32::from(self.read_bits(1)?);
            code = (code << 1) | bit;
            if table.max_code.copy_at(bits) >= 0 && code <= table.max_code[bits] {
                let idx = table.val_offset[bits] + (code - table.min_code[bits]) as usize;
                return table
                    .values
                    .get(idx)
                    .copied()
                    .ok_or_else(|| skip_str("invalid JPEG Huffman symbol".to_owned()));
            }
        }
        skip("invalid JPEG Huffman code")
    }

    fn receive_extend(&mut self, n: u8) -> Result<i16, Failure> {
        if n == 0 {
            return Ok(0);
        }
        if n >= 16 {
            return skip("invalid JPEG Huffman magnitude category");
        }
        let v = i32::from(self.read_bits(n)?);
        let threshold = 1i32
            .checked_shl(u32::from(n - 1))
            .ok_or_else(|| skip_str("invalid JPEG shift count".to_owned()))?;
        let full = 1i32
            .checked_shl(u32::from(n))
            .ok_or_else(|| skip_str("invalid JPEG shift count".to_owned()))?;
        if v < threshold {
            Ok((v - (full - 1)) as i16)
        } else {
            Ok(v as i16)
        }
    }

    fn consume_restart(&mut self) {
        self.buf = 0;
        self.bits = 0;
        if let Some(m) = self.hit_marker {
            if (0xD0..=0xD7).contains(&m) {
                self.hit_marker = None;
                return;
            }
            return;
        }
        while let Some(&b) = self.data.get(self.pos) {
            if b == 0xFF {
                let mut next_pos = self.pos + 1;
                while self.data.get(next_pos) == Some(&0xFF) {
                    next_pos += 1;
                }
                if let Some(&m) = self.data.get(next_pos) {
                    if (0xD0..=0xD7).contains(&m) {
                        self.pos = next_pos + 1;
                        return;
                    }
                    if m != 0x00 {
                        return;
                    }
                }
            }
            self.pos += 1;
        }
    }

    fn advance_to_next_marker(&mut self) -> usize {
        if let Some(m) = self.hit_marker
            && m != 0x00
        {
            return self.pos.saturating_sub(2);
        }
        while self.pos < self.data.len() {
            if self.data[self.pos] == 0xFF {
                let mut next = self.pos + 1;
                while self.data.get(next) == Some(&0xFF) {
                    next += 1;
                }
                match self.data.get(next).copied() {
                    Some(0x00) => {
                        self.pos = next + 1;
                        continue;
                    }
                    Some(0xD0..=0xD7) => {
                        self.pos = next + 1;
                        continue;
                    }
                    Some(_) => return next - 1,
                    None => return self.data.len(),
                }
            }
            self.pos += 1;
        }
        self.data.len()
    }
}

#[derive(Clone)]
struct JpegComp {
    id: u8,
    h: usize,
    v: usize,
    qt: usize,
    blocks_w: usize,
    blocks_h: usize,
    coeffs: Vec<[i16; 64]>,
}

pub(in super::super) fn decode_jpeg(
    bytes: &[u8],
    context: &Context,
    max_bytes: usize,
) -> Result<DecodedImage, Failure> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return skip("the JPEG file is invalid");
    }
    let max_peak = source_decode_budget(max_bytes);
    let mut pos = 2usize;
    let mut state = JpegState {
        max_h: 1,
        max_v: 1,
        ..JpegState::default()
    };

    while pos < bytes.len() {
        context.check_deadline()?;
        while bytes.get(pos) == Some(&0xFF) {
            pos += 1;
        }
        let Some(&marker) = bytes.get(pos) else {
            break;
        };
        pos += 1;
        match marker {
            0xD9 => break,
            0x01 | 0xD0..=0xD7 => continue,
            0x00 | 0xD8 => return skip("the JPEG file has an invalid marker"),
            _ => {}
        }
        let Some(len_pair) = bytes.get(pos..pos + 2) else {
            return skip("the JPEG file is truncated");
        };
        let seg_len = usize::from(u16::from_be_bytes([len_pair[0], len_pair[1]]));
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return skip("the JPEG segment is truncated");
        }
        let seg = &bytes[pos + 2..pos + seg_len];
        pos += seg_len;

        match marker {
            0xDB => parse_dqt(seg, &mut state.qtables)?,
            0xC4 => parse_dht(seg, &mut state.dc_tables, &mut state.ac_tables)?,
            0xDD => {
                if seg.len() < 2 {
                    return skip("truncated JPEG DRI");
                }
                state.restart_interval = usize::from(u16::from_be_bytes([seg[0], seg[1]]));
            }
            0xEE if seg.len() >= 12 && seg.starts_with(b"Adobe") => {
                state.adobe_transform = Some(seg[11]);
            }
            0xC0 | 0xC2 => state.parse_sof(marker, seg, max_bytes, max_peak)?,
            0xDA => pos = state.decode_sos(bytes, pos, seg, context)?,
            _ => {}
        }
    }

    if state.comps.is_empty() || state.scans_decoded == 0 {
        return skip("the JPEG file has no decodable scan");
    }

    let out_channels = if state.comps.len() == 1 { 1 } else { 3 };
    let (dst_w, dst_h) =
        target_dimensions(state.width, state.height, out_channels, false, max_bytes)?;

    // Inverse DCT per component plane, freeing each coefficient array as we go.
    let mut planes: Vec<(usize, usize, Vec<u8>)> = Vec::with_capacity(state.comps.len());
    for comp in &mut state.comps {
        let Some(qt) = state.qtables.copy_at(comp.qt) else {
            return skip("JPEG component references missing quantization table");
        };
        let coeffs_vec = std::mem::take(&mut comp.coeffs);
        let pw = comp.blocks_w * 8;
        let ph = comp.blocks_h * 8;
        let mut plane = vec![0u8; pw * ph];
        for by in 0..comp.blocks_h {
            if by.is_multiple_of(32) {
                context.check_deadline()?;
            }
            for bx in 0..comp.blocks_w {
                let coeffs = coeffs_vec.at(by * comp.blocks_w + bx);
                let block = idct_8x8(coeffs, &qt);
                for y in 0..8 {
                    let row = (by * 8 + y) * pw + bx * 8;
                    plane
                        .at_mut(row..row + 8)
                        .copy_all(&block[y * 8..y * 8 + 8]);
                }
            }
        }
        planes.push((pw, ph, plane));
    }

    let w = state.width as usize;
    let h = state.height as usize;
    let mut out = vec![0u8; w * h * out_channels];
    let sample = |comp_idx: usize, x: usize, y: usize| -> u8 {
        let comp = state.comps.at(comp_idx);
        let (pw, _ph, plane) = planes.at(comp_idx);
        let sx = x * comp.h / state.max_h;
        let sy = y * comp.v / state.max_v;
        plane.copy_at(sy * pw + sx)
    };

    for y in 0..h {
        if y.is_multiple_of(64) {
            context.check_deadline()?;
        }
        for x in 0..w {
            match state.comps.len() {
                1 => {
                    *out.at_mut(y * w + x) = sample(0, x, y);
                }
                3 => {
                    let c0 = sample(0, x, y);
                    let c1 = sample(1, x, y);
                    let c2 = sample(2, x, y);
                    let (r, g, b) = if state.adobe_transform == Some(0) {
                        (c0, c1, c2)
                    } else {
                        ycbcr_to_rgb(c0, c1, c2)
                    };
                    let idx = (y * w + x) * 3;
                    *out.at_mut(idx) = r;
                    *out.at_mut(idx + 1) = g;
                    *out.at_mut(idx + 2) = b;
                }
                4 => {
                    let c0 = sample(0, x, y);
                    let c1 = sample(1, x, y);
                    let c2 = sample(2, x, y);
                    let k = sample(3, x, y);
                    let (r, g, b) = cmyk_pixel(c0, c1, c2, k, state.adobe_transform);
                    let idx = (y * w + x) * 3;
                    *out.at_mut(idx) = r;
                    *out.at_mut(idx + 1) = g;
                    *out.at_mut(idx + 2) = b;
                }
                _ => {}
            }
        }
    }
    drop(planes);

    let (color, _) = downscale_buffers(
        state.width,
        state.height,
        out_channels,
        out,
        None,
        dst_w,
        dst_h,
    );
    Ok(DecodedImage {
        width: dst_w,
        height: dst_h,
        color_space: if out_channels == 1 {
            ColorSpace::Gray
        } else {
            ColorSpace::Rgb
        },
        color,
        alpha: None,
    })
}

#[derive(Default)]
struct JpegState {
    qtables: [Option<[u16; 64]>; 4],
    dc_tables: [Option<HuffTable>; 4],
    ac_tables: [Option<HuffTable>; 4],
    restart_interval: usize,
    adobe_transform: Option<u8>,
    progressive: bool,
    width: u32,
    height: u32,
    comps: Vec<JpegComp>,
    max_h: usize,
    max_v: usize,
    scans_decoded: usize,
}

impl JpegState {
    fn parse_sof(
        &mut self,
        marker: u8,
        seg: &[u8],
        max_bytes: usize,
        max_peak: usize,
    ) -> Result<(), Failure> {
        if !self.comps.is_empty() {
            return skip("the JPEG file has more than one frame");
        }
        self.progressive = marker == 0xC2;
        if seg.len() < 6 || seg[0] != 8 {
            return skip("unsupported JPEG precision or truncated SOF");
        }
        self.height = u32::from(u16::from_be_bytes([seg[1], seg[2]]));
        self.width = u32::from(u16::from_be_bytes([seg[3], seg[4]]));
        check_input_dimensions(self.width, self.height)?;
        let nf = usize::from(seg[5]);
        if !matches!(nf, 1 | 3 | 4) || seg.len() < 6 + 3 * nf {
            return skip("unsupported JPEG component count");
        }
        let out_channels = if nf == 1 { 1 } else { 3 };
        let _ = target_dimensions(self.width, self.height, out_channels, false, max_bytes)?;
        self.max_h = 1;
        self.max_v = 1;
        for c in 0..nf {
            let id = seg[6 + 3 * c];
            let sf = seg[6 + 3 * c + 1];
            let h = usize::from(sf >> 4);
            let v = usize::from(sf & 0x0F);
            let qt = usize::from(seg[6 + 3 * c + 2]);
            if h == 0 || h > 4 || v == 0 || v > 4 || qt >= 4 {
                return skip("invalid JPEG sampling factors");
            }
            self.max_h = self.max_h.max(h);
            self.max_v = self.max_v.max(v);
            self.comps.push(JpegComp {
                id,
                h,
                v,
                qt,
                blocks_w: 0,
                blocks_h: 0,
                coeffs: Vec::new(),
            });
        }
        let mcu_cols = (self.width as usize).div_ceil(self.max_h * 8);
        let mcu_rows = (self.height as usize).div_ceil(self.max_v * 8);
        let mut total_blocks = 0usize;
        let mut block_counts = Vec::with_capacity(self.comps.len());
        for comp in &mut self.comps {
            comp.blocks_w = mcu_cols
                .checked_mul(comp.h)
                .ok_or_else(|| skip_str("JPEG dimensions overflow".to_owned()))?;
            comp.blocks_h = mcu_rows
                .checked_mul(comp.v)
                .ok_or_else(|| skip_str("JPEG dimensions overflow".to_owned()))?;
            let n = comp
                .blocks_w
                .checked_mul(comp.blocks_h)
                .ok_or_else(|| skip_str("JPEG block count overflow".to_owned()))?;
            total_blocks = total_blocks
                .checked_add(n)
                .ok_or_else(|| skip_str("JPEG block count overflow".to_owned()))?;
            block_counts.push(n);
        }
        // Budget peak memory before allocating any coefficient, plane, or RGB buffers.
        let coeffs_bytes = total_blocks.checked_mul(std::mem::size_of::<[i16; 64]>());
        let planes_bytes = total_blocks.checked_mul(64);
        let rgb_bytes = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|p| p.checked_mul(out_channels));
        let peak_idct = coeffs_bytes.and_then(|c| planes_bytes.and_then(|p| c.checked_add(p)));
        let peak_rgb = planes_bytes.and_then(|p| rgb_bytes.and_then(|r| p.checked_add(r)));
        let peak = match (peak_idct, peak_rgb) {
            (Some(a), Some(b)) => Some(a.max(b)),
            _ => None,
        };
        check_source_budget(peak, max_peak)?;
        for (comp, n) in self.comps.iter_mut().zip(block_counts) {
            comp.coeffs = vec![[0i16; 64]; n];
        }
        Ok(())
    }

    fn decode_sos(
        &mut self,
        bytes: &[u8],
        pos: usize,
        seg: &[u8],
        context: &Context,
    ) -> Result<usize, Failure> {
        if self.comps.is_empty() {
            return skip("JPEG SOS before SOF");
        }
        if seg.is_empty() {
            return skip("truncated JPEG SOS");
        }
        let ns = usize::from(seg[0]);
        if ns == 0 || seg.len() < 1 + 2 * ns + 3 {
            return skip("truncated JPEG SOS header");
        }
        let mut scan_comps = Vec::with_capacity(ns);
        for i in 0..ns {
            let cid = seg.copy_at(1 + 2 * i);
            let td_ta = seg.copy_at(1 + 2 * i + 1);
            let td = usize::from(td_ta >> 4);
            let ta = usize::from(td_ta & 0x0F);
            let Some(cidx) = self.comps.iter().position(|c| c.id == cid) else {
                return skip("JPEG SOS references unknown component");
            };
            if td >= 4 || ta >= 4 {
                return skip("invalid JPEG Huffman table selector");
            }
            scan_comps.push((cidx, td, ta));
        }
        let ss = usize::from(seg[1 + 2 * ns]);
        let se = usize::from(seg[1 + 2 * ns + 1]);
        let ah_al = seg[1 + 2 * ns + 2];
        let ah = ah_al >> 4;
        let al = ah_al & 0x0F;
        if ss > se || se >= 64 {
            return skip("invalid JPEG spectral selection");
        }
        let mut bits = JpegBits::new(bytes, pos);
        decode_jpeg_scan(
            &mut bits,
            &mut self.comps,
            &scan_comps,
            &self.dc_tables,
            &self.ac_tables,
            self.max_h,
            self.max_v,
            self.width as usize,
            self.height as usize,
            self.restart_interval,
            self.progressive,
            ss,
            se,
            ah,
            al,
            context,
        )?;
        self.scans_decoded += 1;
        Ok(bits.advance_to_next_marker())
    }
}

fn parse_dqt(seg: &[u8], qtables: &mut [Option<[u16; 64]>; 4]) -> Result<(), Failure> {
    let mut i = 0usize;
    while i < seg.len() {
        let info = seg[i];
        i += 1;
        let prec = info >> 4;
        let id = usize::from(info & 0x0F);
        if id >= 4 {
            return skip("invalid JPEG quantization table id");
        }
        let mut qt = [0u16; 64];
        if prec == 0 {
            if i + 64 > seg.len() {
                return skip("truncated JPEG DQT");
            }
            for k in 0..64 {
                qt[usize::from(ZIGZAG[k])] = u16::from(seg.copy_at(i + k));
            }
            i += 64;
        } else {
            if i + 128 > seg.len() {
                return skip("truncated JPEG 16-bit DQT");
            }
            for k in 0..64 {
                qt[usize::from(ZIGZAG[k])] =
                    u16::from_be_bytes([seg.copy_at(i + 2 * k), seg[i + 2 * k + 1]]);
            }
            i += 128;
        }
        qtables[id] = Some(qt);
    }
    Ok(())
}

fn parse_dht(
    seg: &[u8],
    dc_tables: &mut [Option<HuffTable>; 4],
    ac_tables: &mut [Option<HuffTable>; 4],
) -> Result<(), Failure> {
    let mut i = 0usize;
    while i < seg.len() {
        let info = seg[i];
        i += 1;
        let tc = info >> 4;
        let th = usize::from(info & 0x0F);
        if th >= 4 || i + 16 > seg.len() {
            return skip("invalid JPEG DHT");
        }
        let mut counts = [0u8; 16];
        counts.copy_from_slice(&seg[i..i + 16]);
        i += 16;
        let total: usize = counts.iter().map(|&c| usize::from(c)).sum();
        if i + total > seg.len() {
            return skip("truncated JPEG DHT symbols");
        }
        let table = HuffTable::build(&counts, seg.at(i..i + total))?;
        i += total;
        if tc == 0 {
            dc_tables[th] = Some(table);
        } else {
            ac_tables[th] = Some(table);
        }
    }
    Ok(())
}

fn cmyk_pixel(c0: u8, c1: u8, c2: u8, k: u8, adobe_transform: Option<u8>) -> (u8, u8, u8) {
    match adobe_transform {
        Some(2) => {
            // Adobe YCCK: YCbCr encodes (C, M, Y) ink amounts; invert each channel
            // before scaling by inverted K (matching libjpeg-turbo ycck_cmyk_convert).
            let (c_ink, m_ink, y_ink) = ycbcr_to_rgb(c0, c1, c2);
            let c_inv = 255u16 - u16::from(c_ink);
            let m_inv = 255u16 - u16::from(m_ink);
            let y_inv = 255u16 - u16::from(y_ink);
            let k16 = u16::from(k);
            (
                ((c_inv * k16 + 127) / 255) as u8,
                ((m_inv * k16 + 127) / 255) as u8,
                ((y_inv * k16 + 127) / 255) as u8,
            )
        }
        Some(_) => {
            // Adobe inverted CMYK.
            (
                (u16::from(c0) * u16::from(k) / 255) as u8,
                (u16::from(c1) * u16::from(k) / 255) as u8,
                (u16::from(c2) * u16::from(k) / 255) as u8,
            )
        }
        None => {
            // Standard non-inverted CMYK.
            let k_inv = 255u16 - u16::from(k);
            (
                ((255 - u16::from(c0)) * k_inv / 255) as u8,
                ((255 - u16::from(c1)) * k_inv / 255) as u8,
                ((255 - u16::from(c2)) * k_inv / 255) as u8,
            )
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "JPEG scan decoder threads bitstream, components, tables, geometry, and progressive parameters"
)]
fn decode_jpeg_scan(
    bits: &mut JpegBits<'_>,
    comps: &mut [JpegComp],
    scan_comps: &[(usize, usize, usize)],
    dc_tables: &[Option<HuffTable>; 4],
    ac_tables: &[Option<HuffTable>; 4],
    max_h: usize,
    max_v: usize,
    width: usize,
    height: usize,
    restart_interval: usize,
    progressive: bool,
    ss: usize,
    se: usize,
    ah: u8,
    al: u8,
    context: &Context,
) -> Result<(), Failure> {
    let mut dc_pred = [0i16; 4];
    let mut eobrun = 0usize;
    let mut mcus_since_rst = 0usize;

    let interleaved = scan_comps.len() > 1;
    if !interleaved {
        let (cidx, td, ta) = scan_comps.copy_at(0);
        let comp = comps.at_mut(cidx);
        let bw = width.div_ceil(8 * max_h / comp.h).min(comp.blocks_w);
        let bh = height.div_ceil(8 * max_v / comp.v).min(comp.blocks_h);
        for by in 0..bh {
            if by.is_multiple_of(32) {
                context.check_deadline()?;
            }
            for bx in 0..bw {
                if restart_interval > 0 && mcus_since_rst == restart_interval {
                    bits.consume_restart();
                    dc_pred = [0; 4];
                    eobrun = 0;
                    mcus_since_rst = 0;
                }
                let block = comp.coeffs.at_mut(by * comp.blocks_w + bx);
                decode_jpeg_block(
                    bits,
                    block,
                    dc_pred.at_mut(cidx),
                    &mut eobrun,
                    dc_tables.at(td).as_ref(),
                    ac_tables.at(ta).as_ref(),
                    progressive,
                    ss,
                    se,
                    ah,
                    al,
                )?;
                mcus_since_rst += 1;
            }
        }
    } else {
        let mcu_cols = width.div_ceil(max_h * 8);
        let mcu_rows = height.div_ceil(max_v * 8);
        for my in 0..mcu_rows {
            if my.is_multiple_of(32) {
                context.check_deadline()?;
            }
            for mx in 0..mcu_cols {
                if restart_interval > 0 && mcus_since_rst == restart_interval {
                    bits.consume_restart();
                    dc_pred = [0; 4];
                    eobrun = 0;
                    mcus_since_rst = 0;
                }
                for &(cidx, td, ta) in scan_comps {
                    let comp = comps.at_mut(cidx);
                    for v in 0..comp.v {
                        for h in 0..comp.h {
                            let bx = mx * comp.h + h;
                            let by = my * comp.v + v;
                            let block = comp.coeffs.at_mut(by * comp.blocks_w + bx);
                            decode_jpeg_block(
                                bits,
                                block,
                                dc_pred.at_mut(cidx),
                                &mut eobrun,
                                dc_tables.at(td).as_ref(),
                                ac_tables.at(ta).as_ref(),
                                progressive,
                                ss,
                                se,
                                ah,
                                al,
                            )?;
                        }
                    }
                }
                mcus_since_rst += 1;
            }
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "single 8x8 JPEG block decoder needs bitstream, block, predictor, eobrun, tables, and scan params"
)]
fn decode_jpeg_block(
    bits: &mut JpegBits<'_>,
    block: &mut [i16; 64],
    dc_pred: &mut i16,
    eobrun: &mut usize,
    dc_table: Option<&HuffTable>,
    ac_table: Option<&HuffTable>,
    progressive: bool,
    ss: usize,
    se: usize,
    ah: u8,
    al: u8,
) -> Result<(), Failure> {
    if !progressive {
        let Some(dct) = dc_table else {
            return skip("missing JPEG DC Huffman table");
        };
        let Some(act) = ac_table else {
            return skip("missing JPEG AC Huffman table");
        };
        let t = bits.decode_huff(dct)?;
        let diff = bits.receive_extend(t)?;
        *dc_pred = dc_pred.wrapping_add(diff);
        block[0] = *dc_pred;
        let mut k = 1usize;
        while k < 64 {
            let rs = bits.decode_huff(act)?;
            let run = usize::from(rs >> 4);
            let size = rs & 0x0F;
            if size == 0 {
                if run == 15 {
                    k += 16;
                } else {
                    break;
                }
            } else {
                k += run;
                if k >= 64 {
                    break;
                }
                block[usize::from(ZIGZAG[k])] = bits.receive_extend(size)?;
                k += 1;
            }
        }
        return Ok(());
    }

    if ss == 0 {
        if ah == 0 {
            let Some(dct) = dc_table else {
                return skip("missing JPEG progressive DC table");
            };
            let t = bits.decode_huff(dct)?;
            let diff = bits.receive_extend(t)?;
            *dc_pred = dc_pred.wrapping_add(diff);
            block[0] = dc_pred.wrapping_shl(u32::from(al));
        } else {
            let bit = bits.read_bits(1)? as i16;
            block[0] |= bit.wrapping_shl(u32::from(al));
        }
        return Ok(());
    }

    let Some(act) = ac_table else {
        return skip("missing JPEG progressive AC table");
    };
    if ah == 0 {
        if *eobrun > 0 {
            *eobrun -= 1;
            return Ok(());
        }
        let mut k = ss;
        while k <= se {
            let rs = bits.decode_huff(act)?;
            let r = usize::from(rs >> 4);
            let s = rs & 0x0F;
            if s == 0 {
                if r == 15 {
                    k += 16;
                } else {
                    *eobrun = (1usize << r) + usize::from(bits.read_bits(r as u8)?) - 1;
                    break;
                }
            } else {
                k += r;
                if k > se {
                    break;
                }
                block[usize::from(ZIGZAG[k])] = bits.receive_extend(s)?.wrapping_shl(u32::from(al));
                k += 1;
            }
        }
    } else {
        let p1 = 1i16.wrapping_shl(u32::from(al));
        let m1 = (-1i16).wrapping_shl(u32::from(al));
        let mut k = ss;
        if *eobrun > 0 {
            while k <= se {
                let idx = usize::from(ZIGZAG[k]);
                if block[idx] != 0 && bits.read_bits(1)? != 0 {
                    block[idx] = block[idx].wrapping_add(if block[idx] > 0 { p1 } else { m1 });
                }
                k += 1;
            }
            *eobrun -= 1;
            return Ok(());
        }
        while k <= se {
            let rs = bits.decode_huff(act)?;
            let mut r = usize::from(rs >> 4);
            let s = rs & 0x0F;
            let new_val = if s != 0 {
                if bits.read_bits(1)? != 0 { p1 } else { m1 }
            } else {
                if r != 15 {
                    *eobrun = (1usize << r) + usize::from(bits.read_bits(r as u8)?) - 1;
                    while k <= se {
                        let idx = usize::from(ZIGZAG[k]);
                        if block[idx] != 0 && bits.read_bits(1)? != 0 {
                            block[idx] =
                                block[idx].wrapping_add(if block[idx] > 0 { p1 } else { m1 });
                        }
                        k += 1;
                    }
                    break;
                }
                0
            };
            while k <= se {
                let idx = usize::from(ZIGZAG[k]);
                if block[idx] != 0 {
                    if bits.read_bits(1)? != 0 {
                        block[idx] = block[idx].wrapping_add(if block[idx] > 0 { p1 } else { m1 });
                    }
                } else if r == 0 {
                    if new_val != 0 {
                        block[idx] = new_val;
                    }
                    k += 1;
                    break;
                } else {
                    r -= 1;
                }
                k += 1;
            }
        }
    }
    Ok(())
}

fn idct_8x8(coeffs: &[i16; 64], qt: &[u16; 64]) -> [u8; 64] {
    use std::sync::OnceLock;
    static TABLE: OnceLock<[[f64; 8]; 8]> = OnceLock::new();
    let cos = TABLE.get_or_init(|| {
        let mut t = [[0.0f64; 8]; 8];
        for (u, row) in t.iter_mut().enumerate() {
            let alpha = if u == 0 {
                std::f64::consts::FRAC_1_SQRT_2
            } else {
                1.0
            };
            for (x, cell) in row.iter_mut().enumerate() {
                *cell =
                    alpha * 0.5 * (((2 * x + 1) * u) as f64 * std::f64::consts::PI / 16.0).cos();
            }
        }
        t
    });
    let mut deq = [0.0f64; 64];
    for i in 0..64 {
        deq[i] = f64::from(coeffs[i]) * f64::from(qt[i]);
    }
    let mut tmp = [0.0f64; 64];
    for y in 0..8 {
        for x in 0..8 {
            let mut sum = 0.0;
            for u in 0..8 {
                sum += deq[y * 8 + u] * cos[u][x];
            }
            tmp[y * 8 + x] = sum;
        }
    }
    let mut out = [0u8; 64];
    for x in 0..8 {
        for y in 0..8 {
            let mut sum = 0.0;
            for v in 0..8 {
                sum += tmp[v * 8 + x] * cos[v][y];
            }
            out[y * 8 + x] = (sum + 128.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

pub(super) fn ycbcr_to_rgb(y: u8, cb: u8, cr: u8) -> (u8, u8, u8) {
    let yf = f64::from(y);
    let cbf = f64::from(cb) - 128.0;
    let crf = f64::from(cr) - 128.0;
    let r = (yf + 1.402 * crf).round().clamp(0.0, 255.0) as u8;
    let g = (yf - 0.344_136 * cbf - 0.714_136 * crf)
        .round()
        .clamp(0.0, 255.0) as u8;
    let b = (yf + 1.772 * cbf).round().clamp(0.0, 255.0) as u8;
    (r, g, b)
}
