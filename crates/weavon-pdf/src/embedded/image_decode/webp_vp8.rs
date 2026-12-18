//! VP8 lossy WebP decoder (RFC 6386 intra keyframe).

use weavon_ast::slicing::CopyExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::Context;

use super::super::image::{Failure, skip, skip_str};
use super::jpeg::ycbcr_to_rgb;
use super::scale::target_dimensions;
use super::webp_vp8_tables::{
    VP8_BMODE_TREE, VP8_COEFF_BANDS, VP8_COEFF_TREE, VP8_KF_UV_PROBS, VP8_KF_YMODE_PROBS,
    VP8_KF_YMODE_TREE, VP8_UV_MODE_TREE, VP8_ZIGZAG, Vp8Tables, vp8_tables,
};
use super::{check_input_dimensions, check_source_budget};

struct BoolDec<'a> {
    data: &'a [u8],
    pos: usize,
    value: u32,
    range: u32,
    count: i32,
}

impl<'a> BoolDec<'a> {
    fn new(data: &'a [u8]) -> Result<Self, Failure> {
        if data.len() < 2 {
            return skip("truncated VP8 bool stream");
        }
        let value = (u32::from(data[0]) << 8) | u32::from(data[1]);
        Ok(BoolDec {
            data,
            pos: 2,
            value,
            range: 255,
            count: 0,
        })
    }

    fn read_bool(&mut self, prob: u8) -> u8 {
        let split = 1 + (((self.range - 1) * u32::from(prob)) >> 8);
        let bigsplit = split << 8;
        let bit = if self.value >= bigsplit {
            self.range -= split;
            self.value -= bigsplit;
            1u8
        } else {
            self.range = split;
            0u8
        };
        while self.range < 128 {
            self.range <<= 1;
            self.value <<= 1;
            self.count += 1;
            if self.count == 8 {
                self.count = 0;
                if self.pos < self.data.len() {
                    self.value |= u32::from(self.data[self.pos]);
                    self.pos += 1;
                }
            }
        }
        bit
    }

    fn read_flag(&mut self) -> bool {
        self.read_bool(128) != 0
    }

    fn read_lit(&mut self, n: u8) -> u32 {
        let mut v = 0u32;
        for _ in 0..n {
            v = (v << 1) | u32::from(self.read_bool(128));
        }
        v
    }

    fn read_signed(&mut self, n: u8) -> i32 {
        let v = self.read_lit(n) as i32;
        if self.read_flag() { -v } else { v }
    }

    fn read_tree(&mut self, tree: &[i8], probs: &[u8]) -> i8 {
        let mut i = 0i8;
        loop {
            let bit = self.read_bool(probs.copy_at((i >> 1) as usize));
            i = tree.copy_at(usize::from((i as u8) + bit));
            if i <= 0 {
                return -i;
            }
        }
    }
}

pub(super) fn decode_vp8_lossy(
    bytes: &[u8],
    context: &Context,
    max_bytes: usize,
    max_peak: usize,
    has_alpha: bool,
) -> Result<(u32, u32, Vec<u8>), Failure> {
    if bytes.len() < 10 {
        return skip("truncated VP8 frame header");
    }
    let tag = u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16);
    if (tag & 1) != 0 {
        return skip("VP8 inter-frame is not supported in still WebP");
    }
    let part0_len = (tag >> 5) as usize;
    if bytes[3] != 0x9D || bytes[4] != 0x01 || bytes[5] != 0x2A {
        return skip("invalid VP8 keyframe start code");
    }
    let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]) & 0x3FFF);
    let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]) & 0x3FFF);
    check_input_dimensions(width, height)?;
    let _ = target_dimensions(width, height, 3, has_alpha, max_bytes)?;

    let mb_w = (width as usize).div_ceil(16);
    let mb_h = (height as usize).div_ceil(16);
    let y_stride = mb_w.checked_mul(16);
    let uv_stride = mb_w.checked_mul(8);
    let y_bytes = y_stride
        .and_then(|s| s.checked_mul(mb_h))
        .and_then(|n| n.checked_mul(16));
    let uv_bytes = uv_stride
        .and_then(|s| s.checked_mul(mb_h))
        .and_then(|n| n.checked_mul(8));
    let rgb_bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|p| p.checked_mul(3));
    let peak = y_bytes
        .and_then(|y| uv_bytes.and_then(|uv| y.checked_add(uv.checked_mul(2)?)))
        .and_then(|yuv| rgb_bytes.and_then(|rgb| yuv.checked_add(rgb)));
    check_source_budget(peak, max_peak)?;
    let y_stride = y_stride.unwrap_or(0);
    let uv_stride = uv_stride.unwrap_or(0);

    let part0_end = 10usize
        .checked_add(part0_len)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| skip_str("truncated VP8 partition 0".to_owned()))?;

    let mut hdr = BoolDec::new(&bytes[10..part0_end])?;
    let header = read_vp8_frame_header(&mut hdr);
    let num_parts = header.num_parts;

    // Token partitions.
    let mut part_start = part0_end + (num_parts - 1) * 3;
    if part_start > bytes.len() {
        return skip("truncated VP8 token partition table");
    }
    let mut parts = Vec::with_capacity(num_parts);
    for i in 0..num_parts {
        let len = if i + 1 < num_parts {
            let off = part0_end + i * 3;
            usize::from(bytes.copy_at(off))
                | (usize::from(bytes.copy_at(off + 1)) << 8)
                | (usize::from(bytes.copy_at(off + 2)) << 16)
        } else {
            bytes.len().saturating_sub(part_start)
        };
        let end = part_start.saturating_add(len).min(bytes.len());
        parts.push(BoolDec::new(&bytes[part_start..end])?);
        part_start = end;
    }

    let mut frame = Vp8Frame {
        y_plane: vec![128u8; y_stride * mb_h * 16],
        u_plane: vec![128u8; uv_stride * mb_h * 8],
        v_plane: vec![128u8; uv_stride * mb_h * 8],
        y_stride,
        uv_stride,
        above_bmode: vec![0u8; mb_w * 4],
        above_y_nz: vec![0u8; mb_w * 4],
        above_u_nz: vec![0u8; mb_w * 2],
        above_v_nz: vec![0u8; mb_w * 2],
        above_y2_nz: vec![0u8; mb_w],
    };

    for mby in 0..mb_h {
        if mby.is_multiple_of(8) {
            context.check_deadline()?;
        }
        let mut left = Vp8Left::default();
        let part = parts.at_mut(mby % num_parts);

        for mbx in 0..mb_w {
            let mb = frame.read_macroblock(&mut hdr, &header, &mut left, mbx);
            frame.reconstruct(part, &header.coeff_probs, &mut left, &mb, mbx, mby);
        }
    }

    let w = width as usize;
    let h = height as usize;
    let mut rgb = vec![0u8; w * h * 3];
    for y in 0..h {
        if y.is_multiple_of(64) {
            context.check_deadline()?;
        }
        for x in 0..w {
            let yv = frame.y_plane.copy_at(y * y_stride + x);
            let uv_idx = (y / 2) * uv_stride + (x / 2);
            let (r, g, b) = ycbcr_to_rgb(
                yv,
                frame.u_plane.copy_at(uv_idx),
                frame.v_plane.copy_at(uv_idx),
            );
            let o = (y * w + x) * 3;
            *rgb.at_mut(o) = r;
            *rgb.at_mut(o + 1) = g;
            *rgb.at_mut(o + 2) = b;
        }
    }
    Ok((width, height, rgb))
}

struct Vp8FrameHeader {
    seg_enabled: bool,
    seg_update_map: bool,
    seg_abs: bool,
    seg_q: [i32; 4],
    seg_probs: [u8; 3],
    num_parts: usize,
    y_ac_qi: i32,
    y_dc_delta: i32,
    y2_dc_delta: i32,
    y2_ac_delta: i32,
    uv_dc_delta: i32,
    uv_ac_delta: i32,
    tables: &'static Vp8Tables,
    coeff_probs: [[[[u8; 11]; 3]; 8]; 4],
    mb_no_skip: bool,
    skip_prob: u8,
}

fn read_vp8_frame_header(hdr: &mut BoolDec<'_>) -> Vp8FrameHeader {
    let _color_space = hdr.read_flag();
    let _clamping = hdr.read_flag();

    // Segmentation header.
    let seg_enabled = hdr.read_flag();
    let mut seg_update_map = false;
    let mut seg_abs = false;
    let mut seg_q = [0i32; 4];
    let mut seg_probs = [255u8; 3];
    if seg_enabled {
        seg_update_map = hdr.read_flag();
        let update_data = hdr.read_flag();
        if update_data {
            seg_abs = hdr.read_flag();
            for q in &mut seg_q {
                if hdr.read_flag() {
                    *q = hdr.read_signed(7);
                }
            }
            for _ in 0..4 {
                if hdr.read_flag() {
                    let _ = hdr.read_signed(6);
                }
            }
        }
        if seg_update_map {
            for p in &mut seg_probs {
                if hdr.read_flag() {
                    *p = hdr.read_lit(8) as u8;
                }
            }
        }
    }

    // Loop filter header (skip values cleanly).
    let _filter_type = hdr.read_flag();
    let _filter_level = hdr.read_lit(6);
    let _sharpness = hdr.read_lit(3);
    if hdr.read_flag() && hdr.read_flag() {
        for _ in 0..4 {
            if hdr.read_flag() {
                let _ = hdr.read_signed(6);
            }
        }
        for _ in 0..4 {
            if hdr.read_flag() {
                let _ = hdr.read_signed(6);
            }
        }
    }

    let log2_parts = hdr.read_lit(2) as usize;
    let num_parts = 1usize << log2_parts;
    let y_ac_qi = hdr.read_lit(7) as i32;
    let y_dc_delta = read_quant_delta(hdr);
    let y2_dc_delta = read_quant_delta(hdr);
    let y2_ac_delta = read_quant_delta(hdr);
    let uv_dc_delta = read_quant_delta(hdr);
    let uv_ac_delta = read_quant_delta(hdr);
    let _refresh_entropy = hdr.read_flag();

    let tables = vp8_tables();
    let mut coeff_probs = tables.default_coeff_probs;
    for (t_probs, t_upd) in coeff_probs.iter_mut().zip(&tables.coeff_update_probs) {
        for (b_probs, b_upd) in t_probs.iter_mut().zip(t_upd) {
            for (c_probs, c_upd) in b_probs.iter_mut().zip(b_upd) {
                for (prob, &upd) in c_probs.iter_mut().zip(c_upd) {
                    if hdr.read_bool(upd) != 0 {
                        *prob = hdr.read_lit(8) as u8;
                    }
                }
            }
        }
    }
    let mb_no_skip = hdr.read_flag();
    let skip_prob = if mb_no_skip { hdr.read_lit(8) as u8 } else { 0 };
    Vp8FrameHeader {
        seg_enabled,
        seg_update_map,
        seg_abs,
        seg_q,
        seg_probs,
        num_parts,
        y_ac_qi,
        y_dc_delta,
        y2_dc_delta,
        y2_ac_delta,
        uv_dc_delta,
        uv_ac_delta,
        tables,
        coeff_probs,
        mb_no_skip,
        skip_prob,
    }
}

fn read_quant_delta(hdr: &mut BoolDec<'_>) -> i32 {
    if hdr.read_flag() {
        hdr.read_signed(4)
    } else {
        0
    }
}

struct Vp8Macroblock {
    y_mode: u8,
    bmodes: [u8; 16],
    uv_mode: u8,
    skip_coeffs: bool,
    q_ydc: i16,
    q_yac: i16,
    q_y2dc: i16,
    q_y2ac: i16,
    q_uvdc: i16,
    q_uvac: i16,
}

struct Vp8Frame {
    y_plane: Vec<u8>,
    u_plane: Vec<u8>,
    v_plane: Vec<u8>,
    y_stride: usize,
    uv_stride: usize,
    above_bmode: Vec<u8>,
    above_y_nz: Vec<u8>,
    above_u_nz: Vec<u8>,
    above_v_nz: Vec<u8>,
    above_y2_nz: Vec<u8>,
}

#[derive(Default)]
struct Vp8Left {
    bmode: [u8; 4],
    y_nz: [u8; 4],
    u_nz: [u8; 2],
    v_nz: [u8; 2],
    y2_nz: u8,
}

impl Vp8Frame {
    fn read_macroblock(
        &mut self,
        hdr: &mut BoolDec<'_>,
        header: &Vp8FrameHeader,
        left: &mut Vp8Left,
        mbx: usize,
    ) -> Vp8Macroblock {
        let tables = header.tables;
        let seg_id = if header.seg_enabled && header.seg_update_map {
            let b0 = hdr.read_bool(header.seg_probs[0]);
            if b0 == 0 {
                usize::from(hdr.read_bool(header.seg_probs[1]))
            } else {
                2 + usize::from(hdr.read_bool(header.seg_probs[2]))
            }
        } else {
            0
        };
        let base_q = if header.seg_enabled {
            if header.seg_abs {
                header.seg_q[seg_id]
            } else {
                header.y_ac_qi + header.seg_q[seg_id]
            }
        } else {
            header.y_ac_qi
        };
        let clamp_q = |q: i32| q.clamp(0, 127) as usize;
        let q_ydc = tables.dc_qlookup[clamp_q(base_q + header.y_dc_delta)];
        let q_yac = tables.ac_qlookup[clamp_q(base_q)];
        let q_y2dc = (i32::from(tables.dc_qlookup[clamp_q(base_q + header.y2_dc_delta)]) * 2)
            .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let q_y2ac = (i32::from(tables.ac_qlookup[clamp_q(base_q + header.y2_ac_delta)]) * 155
            / 100)
            .clamp(8, i32::from(i16::MAX)) as i16;
        let q_uvdc = tables.dc_qlookup[clamp_q(base_q + header.uv_dc_delta)].min(132);
        let q_uvac = tables.ac_qlookup[clamp_q(base_q + header.uv_ac_delta)];

        let skip_coeffs = if header.mb_no_skip {
            hdr.read_bool(header.skip_prob) != 0
        } else {
            false
        };
        let y_mode = hdr.read_tree(&VP8_KF_YMODE_TREE, &VP8_KF_YMODE_PROBS) as u8;
        let mut bmodes = [0u8; 16];
        if y_mode == 4 {
            for r in 0..4 {
                for c in 0..4 {
                    let a = usize::from(self.above_bmode.copy_at(mbx * 4 + c));
                    let l = usize::from(left.bmode[r]);
                    let m = hdr.read_tree(&VP8_BMODE_TREE, &tables.kf_bmode_probs[a][l]) as u8;
                    bmodes[r * 4 + c] = m;
                    *self.above_bmode.at_mut(mbx * 4 + c) = m;
                    left.bmode[r] = m;
                }
            }
        } else {
            let bm = match y_mode {
                1 => 2, // V_PRED -> B_VE_PRED
                2 => 3, // H_PRED -> B_HE_PRED
                3 => 1, // TM_PRED -> B_TM_PRED
                _ => 0, // DC_PRED -> B_DC_PRED
            };
            for c in 0..4 {
                *self.above_bmode.at_mut(mbx * 4 + c) = bm;
                left.bmode[c] = bm;
            }
        }
        let uv_mode = hdr.read_tree(&VP8_UV_MODE_TREE, &VP8_KF_UV_PROBS) as u8;
        Vp8Macroblock {
            y_mode,
            bmodes,
            uv_mode,
            skip_coeffs,
            q_ydc,
            q_yac,
            q_y2dc,
            q_y2ac,
            q_uvdc,
            q_uvac,
        }
    }

    fn reconstruct(
        &mut self,
        part: &mut BoolDec<'_>,
        coeff_probs: &[[[[u8; 11]; 3]; 8]; 4],
        left: &mut Vp8Left,
        mb: &Vp8Macroblock,
        mbx: usize,
        mby: usize,
    ) {
        // Decode coefficients.
        let mut y2 = [0i16; 16];
        if mb.y_mode != 4 {
            if !mb.skip_coeffs {
                let ctx = usize::from(self.above_y2_nz.copy_at(mbx) + left.y2_nz);
                let nz =
                    vp8_decode_block(part, &mut y2, 1, 0, ctx, coeff_probs, mb.q_y2dc, mb.q_y2ac);
                *self.above_y2_nz.at_mut(mbx) = nz;
                left.y2_nz = nz;
                vp8_iwht4x4(&mut y2);
            } else {
                *self.above_y2_nz.at_mut(mbx) = 0;
                left.y2_nz = 0;
            }
        }

        if mb.y_mode != 4 {
            vp8_predict_16x16(
                &mut self.y_plane,
                self.y_stride,
                mbx * 16,
                mby * 16,
                mb.y_mode,
            );
        }
        for r in 0..4 {
            for c in 0..4 {
                if mb.y_mode == 4 {
                    vp8_predict_4x4(
                        &mut self.y_plane,
                        self.y_stride,
                        mbx * 16 + c * 4,
                        mby * 16 + r * 4,
                        mb.bmodes[r * 4 + c],
                        mbx == 0 && c == 0,
                        mby == 0 && r == 0,
                    );
                }
                let mut blk = [0i16; 16];
                if mb.y_mode != 4 {
                    blk[0] = y2[r * 4 + c];
                }
                if !mb.skip_coeffs {
                    let btype = if mb.y_mode == 4 { 3 } else { 0 };
                    let first = if mb.y_mode == 4 { 0 } else { 1 };
                    let ctx = usize::from(self.above_y_nz.copy_at(mbx * 4 + c) + left.y_nz[r]);
                    let nz = vp8_decode_block(
                        part,
                        &mut blk,
                        btype,
                        first,
                        ctx,
                        coeff_probs,
                        mb.q_ydc,
                        mb.q_yac,
                    );
                    *self.above_y_nz.at_mut(mbx * 4 + c) = nz;
                    left.y_nz[r] = nz;
                    if nz != 0 || blk[0] != 0 {
                        vp8_idct4x4_add(
                            &blk,
                            &mut self.y_plane,
                            self.y_stride,
                            mbx * 16 + c * 4,
                            mby * 16 + r * 4,
                        );
                    }
                } else {
                    *self.above_y_nz.at_mut(mbx * 4 + c) = 0;
                    left.y_nz[r] = 0;
                    if blk[0] != 0 {
                        vp8_idct4x4_add(
                            &blk,
                            &mut self.y_plane,
                            self.y_stride,
                            mbx * 16 + c * 4,
                            mby * 16 + r * 4,
                        );
                    }
                }
            }
        }

        vp8_predict_8x8(
            &mut self.u_plane,
            self.uv_stride,
            mbx * 8,
            mby * 8,
            mb.uv_mode,
        );
        vp8_predict_8x8(
            &mut self.v_plane,
            self.uv_stride,
            mbx * 8,
            mby * 8,
            mb.uv_mode,
        );
        for (plane, above_nz, left_nz) in [
            (&mut self.u_plane, &mut self.above_u_nz, &mut left.u_nz),
            (&mut self.v_plane, &mut self.above_v_nz, &mut left.v_nz),
        ] {
            for (r, lnz) in left_nz.iter_mut().enumerate() {
                for c in 0..2 {
                    let mut blk = [0i16; 16];
                    if !mb.skip_coeffs {
                        let ctx = usize::from(above_nz.copy_at(mbx * 2 + c) + *lnz);
                        let nz = vp8_decode_block(
                            part,
                            &mut blk,
                            2,
                            0,
                            ctx,
                            coeff_probs,
                            mb.q_uvdc,
                            mb.q_uvac,
                        );
                        *above_nz.at_mut(mbx * 2 + c) = nz;
                        *lnz = nz;
                        if nz != 0 {
                            vp8_idct4x4_add(
                                &blk,
                                plane,
                                self.uv_stride,
                                mbx * 8 + c * 4,
                                mby * 8 + r * 4,
                            );
                        }
                    } else {
                        *above_nz.at_mut(mbx * 2 + c) = 0;
                        *lnz = 0;
                    }
                }
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "VP8 4x4 block token decoder needs bitstream, output, type, start index, context, probs, and quantizers"
)]
fn vp8_decode_block(
    part: &mut BoolDec<'_>,
    out: &mut [i16; 16],
    btype: usize,
    first: usize,
    mut ctx: usize,
    probs: &[[[[u8; 11]; 3]; 8]; 4],
    q_dc: i16,
    q_ac: i16,
) -> u8 {
    const CAT_BASE: [i16; 6] = [5, 7, 11, 19, 35, 67];
    const CAT_PROBS: [&[u8]; 6] = [
        &[159],
        &[165, 145],
        &[173, 148, 140],
        &[176, 155, 140, 135],
        &[180, 157, 141, 134, 130],
        &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129],
    ];
    let mut has_nz = 0u8;
    let mut i = first;
    let mut skip_eob = false;
    while i < 16 {
        let p = &probs[btype][usize::from(VP8_COEFF_BANDS[i])][ctx];
        if !skip_eob && part.read_bool(p[0]) == 0 {
            break;
        }
        let mut node = 2i8;
        let tok = loop {
            let bit = part.read_bool(p.copy_at((node >> 1) as usize));
            node = VP8_COEFF_TREE.copy_at(usize::from((node as u8) + bit));
            if node <= 0 {
                break -node;
            }
        };
        if tok == 0 {
            ctx = 0;
            skip_eob = true;
            i += 1;
            continue;
        }
        skip_eob = false;
        let mag = if tok <= 4 {
            i16::from(tok)
        } else {
            let cat = (tok - 5) as usize;
            let mut extra = 0i16;
            for &cp in CAT_PROBS.copy_at(cat) {
                extra = (extra << 1) | i16::from(part.read_bool(cp));
            }
            CAT_BASE[cat] + extra
        };
        let val = if part.read_flag() { -mag } else { mag };
        let q = if i == 0 { q_dc } else { q_ac };
        out[usize::from(VP8_ZIGZAG[i])] = val.saturating_mul(q);
        has_nz = 1;
        ctx = if mag == 1 { 1 } else { 2 };
        i += 1;
    }
    has_nz
}

fn vp8_iwht4x4(b: &mut [i16; 16]) {
    let mut tmp = [0i32; 16];
    for c in 0..4 {
        let a = i32::from(b[c]) + i32::from(b[12 + c]);
        let b1 = i32::from(b[4 + c]) + i32::from(b[8 + c]);
        let c1 = i32::from(b[4 + c]) - i32::from(b[8 + c]);
        let d = i32::from(b[c]) - i32::from(b[12 + c]);
        tmp[c] = a + b1;
        tmp[4 + c] = c1 + d;
        tmp[8 + c] = a - b1;
        tmp[12 + c] = d - c1;
    }
    for r in 0..4 {
        let o = r * 4;
        let a = tmp[o] + tmp[o + 3];
        let b1 = tmp[o + 1] + tmp[o + 2];
        let c1 = tmp[o + 1] - tmp[o + 2];
        let d = tmp[o] - tmp[o + 3];
        b[o] = ((a + b1 + 3) >> 3).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        b[o + 1] = ((c1 + d + 3) >> 3).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        b[o + 2] = ((a - b1 + 3) >> 3).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        b[o + 3] = ((d - c1 + 3) >> 3).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
    }
}

fn vp8_idct4x4_add(input: &[i16; 16], dst: &mut [u8], stride: usize, x0: usize, y0: usize) {
    const C1: i64 = 20091;
    const C2: i64 = 35468;
    let mut tmp = [0i64; 16];
    for c in 0..4 {
        let i0 = i64::from(input[c]);
        let i1 = i64::from(input[4 + c]);
        let i2 = i64::from(input[8 + c]);
        let i3 = i64::from(input[12 + c]);
        let a1 = i0 + i2;
        let b1 = i0 - i2;
        let t1 = (i1 * C2) >> 16;
        let t2 = i3 + ((i3 * C1) >> 16);
        let c1 = t1 - t2;
        let t1 = i1 + ((i1 * C1) >> 16);
        let t2 = (i3 * C2) >> 16;
        let d1 = t1 + t2;
        tmp[c] = a1 + d1;
        tmp[4 + c] = b1 + c1;
        tmp[8 + c] = b1 - c1;
        tmp[12 + c] = a1 - d1;
    }
    for r in 0..4 {
        let o = r * 4;
        let a1 = tmp[o] + tmp[o + 2];
        let b1 = tmp[o] - tmp[o + 2];
        let t1 = (tmp[o + 1] * C2) >> 16;
        let t2 = tmp[o + 3] + ((tmp[o + 3] * C1) >> 16);
        let c1 = t1 - t2;
        let t1 = tmp[o + 1] + ((tmp[o + 1] * C1) >> 16);
        let t2 = (tmp[o + 3] * C2) >> 16;
        let d1 = t1 + t2;
        let vals = [
            (a1 + d1 + 4) >> 3,
            (b1 + c1 + 4) >> 3,
            (b1 - c1 + 4) >> 3,
            (a1 - d1 + 4) >> 3,
        ];
        let row = (y0 + r) * stride + x0;
        for (c, &v) in vals.iter().enumerate() {
            dst[row + c] = (i64::from(dst.copy_at(row + c)) + v).clamp(0, 255) as u8;
        }
    }
}

fn vp8_predict_block(plane: &mut [u8], stride: usize, x0: usize, y0: usize, size: usize, mode: u8) {
    match mode {
        0 => {
            let mut sum = 0u32;
            let mut sh = 0u32;
            if y0 > 0 {
                for x in 0..size {
                    sum += u32::from(plane.copy_at((y0 - 1) * stride + x0 + x));
                }
                sh += if size == 16 { 4 } else { 3 };
            }
            if x0 > 0 {
                for y in 0..size {
                    sum += u32::from(plane.copy_at((y0 + y) * stride + x0 - 1));
                }
                if y0 > 0 {
                    sh += 1;
                } else {
                    sh += if size == 16 { 4 } else { 3 };
                }
            }
            let dc = if x0 == 0 && y0 == 0 {
                128u8
            } else {
                ((sum + (1u32 << (sh - 1))) >> sh) as u8
            };
            for y in 0..size {
                plane[(y0 + y) * stride + x0..(y0 + y) * stride + x0 + size].fill(dc);
            }
        }
        1 => {
            for y in 0..size {
                for x in 0..size {
                    *plane.at_mut((y0 + y) * stride + x0 + x) = if y0 > 0 {
                        plane.copy_at((y0 - 1) * stride + x0 + x)
                    } else {
                        127
                    };
                }
            }
        }
        2 => {
            for y in 0..size {
                let left = if x0 > 0 {
                    plane.copy_at((y0 + y) * stride + x0 - 1)
                } else {
                    129
                };
                plane[(y0 + y) * stride + x0..(y0 + y) * stride + x0 + size].fill(left);
            }
        }
        _ => {
            let tl = if x0 > 0 && y0 > 0 {
                i32::from(plane.copy_at((y0 - 1) * stride + x0 - 1))
            } else if y0 > 0 {
                129
            } else {
                127
            };
            for y in 0..size {
                let l = if x0 > 0 {
                    i32::from(plane.copy_at((y0 + y) * stride + x0 - 1))
                } else {
                    129
                };
                for x in 0..size {
                    let t = if y0 > 0 {
                        i32::from(plane.copy_at((y0 - 1) * stride + x0 + x))
                    } else {
                        127
                    };
                    *plane.at_mut((y0 + y) * stride + x0 + x) = (l + t - tl).clamp(0, 255) as u8;
                }
            }
        }
    }
}

fn vp8_predict_16x16(plane: &mut [u8], stride: usize, x0: usize, y0: usize, mode: u8) {
    vp8_predict_block(plane, stride, x0, y0, 16, mode);
}

fn vp8_predict_8x8(plane: &mut [u8], stride: usize, x0: usize, y0: usize, mode: u8) {
    vp8_predict_block(plane, stride, x0, y0, 8, mode);
}

fn vp8_predict_4x4(
    plane: &mut [u8],
    stride: usize,
    x0: usize,
    y0: usize,
    mode: u8,
    left_edge: bool,
    top_edge: bool,
) {
    let mut a = [127u8; 8];
    if !top_edge {
        for (i, slot) in a.iter_mut().enumerate().take(4) {
            *slot = plane.copy_at((y0 - 1) * stride + x0 + i);
        }
        let a3 = a[3];
        for (i, slot) in a.iter_mut().enumerate().skip(4) {
            *slot = if x0 + i < stride {
                plane.copy_at((y0 - 1) * stride + x0 + i)
            } else {
                a3
            };
        }
    }
    let mut l = [129u8; 4];
    if !left_edge {
        for (i, slot) in l.iter_mut().enumerate() {
            *slot = plane.copy_at((y0 + i) * stride + x0 - 1);
        }
    }
    let p = if !left_edge && !top_edge {
        plane.copy_at((y0 - 1) * stride + x0 - 1)
    } else if !top_edge {
        129
    } else {
        127
    };
    let avg2_u8 = |x: u8, y: u8| ((u16::from(x) + u16::from(y) + 1) >> 1) as u8;
    let avg3_u8 =
        |x: u8, y: u8, z: u8| ((u16::from(x) + 2 * u16::from(y) + u16::from(z) + 2) >> 2) as u8;

    let mut blk = [[0u8; 4]; 4];
    match mode {
        0 => {
            let sum: u16 = a[..4].iter().chain(&l).map(|&v| u16::from(v)).sum();
            let dc = ((sum + 4) >> 3) as u8;
            blk = [[dc; 4]; 4];
        }
        1 => {
            for r in 0..4 {
                for c in 0..4 {
                    blk[r][c] =
                        (i32::from(l[r]) + i32::from(a[c]) - i32::from(p)).clamp(0, 255) as u8;
                }
            }
        }
        2 => {
            let v = [
                avg3_u8(p, a[0], a[1]),
                avg3_u8(a[0], a[1], a[2]),
                avg3_u8(a[1], a[2], a[3]),
                avg3_u8(a[2], a[3], a[4]),
            ];
            blk = [v; 4];
        }
        3 => {
            let h = [
                avg3_u8(p, l[0], l[1]),
                avg3_u8(l[0], l[1], l[2]),
                avg3_u8(l[1], l[2], l[3]),
                avg3_u8(l[2], l[3], l[3]),
            ];
            for r in 0..4 {
                blk[r] = [h[r]; 4];
            }
        }
        4 => {
            let d = [
                avg3_u8(a[0], a[1], a[2]),
                avg3_u8(a[1], a[2], a[3]),
                avg3_u8(a[2], a[3], a[4]),
                avg3_u8(a[3], a[4], a[5]),
                avg3_u8(a[4], a[5], a[6]),
                avg3_u8(a[5], a[6], a[7]),
                avg3_u8(a[6], a[7], a[7]),
            ];
            for (r, row) in blk.iter_mut().enumerate() {
                row.copy_from_slice(&d[r..r + 4]);
            }
        }
        5 => {
            let e = [l[3], l[2], l[1], l[0], p, a[0], a[1], a[2], a[3]];
            for (r, row) in blk.iter_mut().enumerate() {
                for (c, cell) in row.iter_mut().enumerate() {
                    let k = 3 + c - r;
                    *cell = avg3_u8(e.copy_at(k), e[k + 1], e.copy_at(k + 2));
                }
            }
        }
        6 => {
            let e = [l[3], l[2], l[1], l[0], p, a[0], a[1], a[2], a[3]];
            blk[0][0] = avg2_u8(p, a[0]);
            blk[0][1] = avg2_u8(a[0], a[1]);
            blk[0][2] = avg2_u8(a[1], a[2]);
            blk[0][3] = avg2_u8(a[2], a[3]);
            blk[1][0] = avg3_u8(l[0], p, a[0]);
            blk[1][1] = avg3_u8(p, a[0], a[1]);
            blk[1][2] = avg3_u8(a[0], a[1], a[2]);
            blk[1][3] = avg3_u8(a[1], a[2], a[3]);
            blk[2][0] = avg3_u8(e[1], e[2], e[3]);
            blk[2][1] = blk[0][0];
            blk[2][2] = blk[0][1];
            blk[2][3] = blk[0][2];
            blk[3][0] = avg3_u8(e[0], e[1], e[2]);
            blk[3][1] = blk[1][0];
            blk[3][2] = blk[1][1];
            blk[3][3] = blk[1][2];
        }
        7 => {
            blk[0][0] = avg2_u8(a[0], a[1]);
            blk[0][1] = avg2_u8(a[1], a[2]);
            blk[0][2] = avg2_u8(a[2], a[3]);
            blk[0][3] = avg2_u8(a[3], a[4]);
            blk[1][0] = avg3_u8(a[0], a[1], a[2]);
            blk[1][1] = avg3_u8(a[1], a[2], a[3]);
            blk[1][2] = avg3_u8(a[2], a[3], a[4]);
            blk[1][3] = avg3_u8(a[3], a[4], a[5]);
            blk[2][0] = blk[0][1];
            blk[2][1] = blk[0][2];
            blk[2][2] = blk[0][3];
            blk[2][3] = avg3_u8(a[4], a[5], a[6]);
            blk[3][0] = blk[1][1];
            blk[3][1] = blk[1][2];
            blk[3][2] = blk[1][3];
            blk[3][3] = avg3_u8(a[5], a[6], a[7]);
        }
        8 => {
            blk[0][0] = avg2_u8(l[0], p);
            blk[0][1] = avg3_u8(l[0], p, a[0]);
            blk[0][2] = avg3_u8(p, a[0], a[1]);
            blk[0][3] = avg3_u8(a[0], a[1], a[2]);
            blk[1][0] = avg2_u8(l[1], l[0]);
            blk[1][1] = avg3_u8(l[1], l[0], p);
            blk[1][2] = blk[0][0];
            blk[1][3] = blk[0][1];
            blk[2][0] = avg2_u8(l[2], l[1]);
            blk[2][1] = avg3_u8(l[2], l[1], l[0]);
            blk[2][2] = blk[1][0];
            blk[2][3] = blk[1][1];
            blk[3][0] = avg2_u8(l[3], l[2]);
            blk[3][1] = avg3_u8(l[3], l[2], l[1]);
            blk[3][2] = blk[2][0];
            blk[3][3] = blk[2][1];
        }
        _ => {
            blk[0][0] = avg2_u8(l[0], l[1]);
            blk[0][1] = avg3_u8(l[0], l[1], l[2]);
            blk[0][2] = avg2_u8(l[1], l[2]);
            blk[0][3] = avg3_u8(l[1], l[2], l[3]);
            blk[1][0] = blk[0][2];
            blk[1][1] = blk[0][3];
            blk[1][2] = avg2_u8(l[2], l[3]);
            blk[1][3] = avg3_u8(l[2], l[3], l[3]);
            blk[2][0] = blk[1][2];
            blk[2][1] = blk[1][3];
            blk[2][2] = l[3];
            blk[2][3] = l[3];
            blk[3] = [l[3]; 4];
        }
    }
    for (r, blk_row) in blk.iter().enumerate() {
        let row = (y0 + r) * stride + x0;
        plane.at_mut(row..row + 4).copy_all(blk_row);
    }
}
