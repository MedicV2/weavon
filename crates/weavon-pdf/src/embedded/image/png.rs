use super::*;
use weavon_ast::slicing::CopyExt as _;

// PNG.

pub(super) const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

pub(super) struct PngHeader {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) depth: u8,
    pub(super) color_type: u8,
    pub(super) interlace: u8,
}

impl PngHeader {
    pub(super) fn channels(&self) -> usize {
        match self.color_type {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }

    pub(super) fn row_stride(&self, width: usize) -> Option<usize> {
        let bits = self.channels() * usize::from(self.depth);
        width
            .checked_mul(bits)
            .and_then(|row_bits| row_bits.checked_add(7))
            .map(|row_bits| row_bits / 8)
    }
}

pub(super) const ADAM7_PASSES: [(u8, u8, u8, u8); 7] = [
    (0, 0, 8, 8),
    (4, 0, 8, 8),
    (0, 4, 4, 8),
    (2, 0, 4, 4),
    (0, 2, 2, 4),
    (1, 0, 2, 2),
    (0, 1, 1, 2),
];

/// The buffer sizes of a PNG image, from its header.
pub(super) struct PngLayout {
    /// Expected total decompressed bytes across all scanlines (with filter bytes).
    pub(super) raw_len: usize,
    pub(super) dst_w: u32,
    pub(super) dst_h: u32,
    pub(super) out_channels: usize,
    pub(super) has_alpha: bool,
    pub(super) color_len: usize,
    pub(super) alpha_len: usize,
    /// The decoded bytes that the work limit counts: the scanlines and the
    /// samples.
    pub(super) work_cost: u64,
}

impl PngLayout {
    pub(super) fn new(
        header: &PngHeader,
        transparency: bool,
        budget: Budget,
    ) -> std::result::Result<Self, Failure> {
        let width = header.width as usize;
        let height = header.height as usize;
        let too_large = || {
            skip_str(weavon_ast::join_text!(
                "the decoded image needs more than ",
                MAX_IMAGE_BYTES,
                " bytes"
            ))
        };
        let raw_len = if header.interlace == 0 {
            let stride = header.row_stride(width).ok_or_else(too_large)?;
            stride
                .checked_add(1)
                .and_then(|row| row.checked_mul(height))
                .ok_or_else(too_large)?
        } else {
            let mut total = 0usize;
            for &(x0, y0, xs, ys) in &ADAM7_PASSES {
                let (x0, y0, xs, ys) = (
                    usize::from(x0),
                    usize::from(y0),
                    usize::from(xs),
                    usize::from(ys),
                );
                let pw = width.saturating_sub(x0).div_ceil(xs);
                let ph = height.saturating_sub(y0).div_ceil(ys);
                if pw == 0 || ph == 0 {
                    continue;
                }
                let pstride = header.row_stride(pw).ok_or_else(too_large)?;
                let pass_bytes = pstride
                    .checked_add(1)
                    .and_then(|row| row.checked_mul(ph))
                    .ok_or_else(too_large)?;
                total = total.checked_add(pass_bytes).ok_or_else(too_large)?;
            }
            total
        };
        let out_channels = if matches!(header.color_type, 2 | 3 | 6) {
            3
        } else {
            1
        };
        let has_alpha = matches!(header.color_type, 4 | 6) || transparency;
        let downscale_cap = if header.interlace == 1 {
            // Interlaced downscaling uses u64 accumulators (8x bytes per channel + count).
            MAX_IMAGE_BYTES / 10
        } else {
            MAX_IMAGE_BYTES
        };
        let (dst_w, dst_h) = target_dimensions(
            header.width,
            header.height,
            out_channels,
            has_alpha,
            downscale_cap,
        )?;
        let out_pixels = (dst_w as usize)
            .checked_mul(dst_h as usize)
            .ok_or_else(too_large)?;
        let color_len = out_pixels.checked_mul(out_channels).ok_or_else(too_large)?;
        let alpha_len = if has_alpha { out_pixels } else { 0 };
        let cost = color_len.checked_add(alpha_len).ok_or_else(too_large)?;
        let work_cost = (cost as u64).saturating_add(raw_len as u64);
        budget.decode(work_cost, color_len as u64)?;
        Ok(PngLayout {
            raw_len,
            dst_w,
            dst_h,
            out_channels,
            has_alpha,
            color_len,
            alpha_len,
            work_cost,
        })
    }

    /// The largest compressed size: stored deflate blocks add 5 bytes for
    /// each 65535 bytes, and zlib adds 6 bytes.
    pub(super) fn max_compressed(&self) -> usize {
        self.raw_len + self.raw_len / 1024 + 1024
    }
}

/// Reads the PNG chunk at `pos`. Returns its type, its data and the
/// position of the next chunk.
pub(super) fn png_chunk(
    bytes: &[u8],
    pos: usize,
) -> std::result::Result<(&[u8], &[u8], usize), Failure> {
    let truncated = "the PNG file has a truncated chunk";
    let Some(length) = be32(bytes, pos).and_then(|length| usize::try_from(length).ok()) else {
        return skip(truncated);
    };
    let Some(kind) = bytes.get(pos + 4..pos + 8) else {
        return skip(truncated);
    };
    let start = pos + 8;
    let Some(end) = start
        .checked_add(length)
        .filter(|end| end.checked_add(4).is_some_and(|crc| crc <= bytes.len()))
    else {
        return skip(truncated);
    };
    Ok((kind, &bytes[start..end], end + 4))
}

pub(super) fn read_png_scanline<R: Read>(
    reader: &mut R,
    buf: &mut [u8],
) -> std::result::Result<(), Failure> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(buf.at_mut(filled..)) {
            Ok(0) => return skip("the PNG image data is truncated"),
            Ok(n) => filled += n,
            Err(_) => return skip("the PNG image data is corrupt"),
        }
    }
    Ok(())
}

/// Decodes a non-interlaced or Adam7-interlaced PNG file to 8-bit color and
/// alpha samples, streaming scanlines and safely downscaling oversized images.
pub(super) fn decode_png(
    bytes: &[u8],
    context: &Context,
    budget: Budget,
    work: &mut u64,
) -> std::result::Result<(Image, u32, u32), Failure> {
    let (kind, data, pos) = png_chunk(bytes, PNG_SIGNATURE.len())?;
    if kind != b"IHDR" {
        return skip("the PNG file does not start with a header chunk");
    }
    if data.len() != 13 {
        return skip("the PNG file has an invalid header chunk");
    }
    let header = parse_png_header(data)?;
    let PngChunks {
        palette,
        transparency,
        layout,
        compressed,
    } = read_png_chunks(bytes, pos, &header, context, budget, work)?;
    let Some(layout) = layout else {
        return skip("the PNG file has no image data");
    };
    if header.color_type == 3 && palette.is_none() {
        return skip("the indexed PNG file has no palette");
    }
    let PngLayout {
        raw_len,
        dst_w,
        dst_h,
        out_channels,
        has_alpha,
        color_len,
        alpha_len,
        ..
    } = layout;
    let width = header.width as usize;
    let height = header.height as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let bits = header.channels() * usize::from(header.depth);
    let filter_step = (bits / 8).max(1);

    let limit = u64::try_from(raw_len).unwrap_or(u64::MAX).saturating_add(1);
    let mut reader = ZlibDecoder::new(compressed.as_slice()).take(limit);
    let _reserve_hint = inflate_reserve(compressed.len(), raw_len);

    let rows = PngRows {
        header: &header,
        palette,
        transparency,
        width,
        height,
        dw,
        dh,
        out_channels,
        has_alpha,
        filter_step,
        color_len,
        alpha_len,
    };
    let (color, alpha) = if header.interlace == 0 {
        rows.sequential(&mut reader, context)?
    } else if dw == width && dh == height {
        rows.interlaced(&mut reader, context)?
    } else {
        rows.interlaced_scaled(&mut reader, context)?
    };

    let mut extra = [0u8; 1];
    match reader.read(&mut extra) {
        Ok(0) => {}
        Ok(_) => return skip("the PNG image data is longer than the header allows"),
        Err(_) => return skip("the PNG image data is corrupt"),
    }
    drop(compressed);
    context.check_deadline()?;
    let opaque = alpha.iter().all(|&value| value == 255);
    let alpha = if has_alpha && !opaque {
        Some(zlib(&alpha)?)
    } else {
        None
    };
    let image = Image {
        width: dst_w,
        height: dst_h,
        color: if out_channels == 3 {
            ColorSpace::Rgb
        } else {
            ColorSpace::Gray
        },
        filter: Filter::Flate,
        data: zlib(&color)?,
        inverted: false,
        alpha,
        natural: (0.0, 0.0),
        form: None,
        baseline: None,
    };
    Ok((image, header.width, header.height))
}

struct PngChunks<'a> {
    palette: Option<&'a [u8]>,
    transparency: Option<&'a [u8]>,
    layout: Option<PngLayout>,
    compressed: Vec<u8>,
}

fn read_png_chunks<'a>(
    bytes: &'a [u8],
    mut pos: usize,
    header: &PngHeader,
    context: &Context,
    budget: Budget,
    work: &mut u64,
) -> std::result::Result<PngChunks<'a>, Failure> {
    let mut palette: Option<&[u8]> = None;
    let mut transparency: Option<&[u8]> = None;
    let mut layout: Option<PngLayout> = None;
    let mut compressed: Vec<u8> = Vec::new();
    let mut chunks = 0usize;
    while pos < bytes.len() {
        if chunks.is_multiple_of(1024) {
            context.check_deadline()?;
        }
        chunks += 1;
        let (kind, data, next) = png_chunk(bytes, pos)?;
        match kind {
            b"IHDR" => return skip("the PNG file has more than one header chunk"),
            b"PLTE" | b"tRNS" if layout.is_some() => {
                return skip(
                    "the PNG file has a palette or transparency chunk after the image data",
                );
            }
            b"PLTE" => {
                if data.is_empty() || !data.len().is_multiple_of(3) || data.len() > 768 {
                    return skip("the PNG file has an invalid palette");
                }
                palette = Some(data);
            }
            b"tRNS" => transparency = Some(data),
            b"IDAT" => {
                let layout = match &mut layout {
                    Some(layout) => layout,
                    None => {
                        let new = PngLayout::new(header, transparency.is_some(), budget)?;
                        *work = work.saturating_add(new.work_cost);
                        layout.insert(new)
                    }
                };
                if compressed.len() + data.len() > layout.max_compressed() {
                    return skip("the PNG image data is longer than the header allows");
                }
                compressed.extend_from_slice(data);
            }
            b"IEND" => break,
            _ if kind.first().is_some_and(|b| b & 0x20 == 0) => {
                return skip(weavon_ast::join_text!(
                    "the PNG file has the unknown critical chunk ",
                    String::from_utf8_lossy(kind)
                ));
            }
            _ => {}
        }
        pos = next;
    }
    Ok(PngChunks {
        palette,
        transparency,
        layout,
        compressed,
    })
}

struct PngRows<'a> {
    header: &'a PngHeader,
    palette: Option<&'a [u8]>,
    transparency: Option<&'a [u8]>,
    width: usize,
    height: usize,
    dw: usize,
    dh: usize,
    out_channels: usize,
    has_alpha: bool,
    filter_step: usize,
    color_len: usize,
    alpha_len: usize,
}

impl PngRows<'_> {
    fn sequential<R: Read>(
        &self,
        reader: &mut R,
        context: &Context,
    ) -> std::result::Result<(Vec<u8>, Vec<u8>), Failure> {
        let PngRows {
            header,
            palette,
            transparency,
            width,
            height,
            dw,
            dh,
            out_channels,
            has_alpha,
            filter_step,
            color_len,
            alpha_len,
            ..
        } = *self;
        let stride = header.row_stride(width).unwrap_or(0);
        let mut scanline = vec![0u8; stride + 1];
        let mut prev_row = vec![0u8; stride];
        let mut color = Vec::with_capacity(color_len);
        let mut alpha = Vec::with_capacity(alpha_len);
        if dw == width && dh == height {
            for row in 0..height {
                if row % 64 == 0 {
                    context.check_deadline()?;
                }
                read_png_scanline(reader, &mut scanline)?;
                let filter = scanline.copy_at(0);
                let current = scanline.at_mut(1..);
                unfilter(
                    filter,
                    current,
                    (row > 0).then_some(prev_row.as_slice()),
                    filter_step,
                )?;
                convert_row(
                    current,
                    header,
                    width,
                    palette,
                    transparency,
                    &mut color,
                    has_alpha.then_some(&mut alpha),
                )?;
                prev_row.copy_all(current);
            }
        } else {
            let mut row_color = Vec::with_capacity(width * out_channels);
            let mut row_alpha = Vec::with_capacity(if has_alpha { width } else { 0 });
            let mut acc_c = vec![0u64; dw * out_channels];
            let mut acc_a = vec![0u64; if has_alpha { dw } else { 0 }];
            let mut acc_n = vec![0u64; dw];
            let mut sy = 0usize;
            for dy in 0..dh {
                let y1 = ((dy + 1) * height / dh).max(sy + 1).min(height);
                acc_c.fill(0);
                acc_a.fill(0);
                acc_n.fill(0);
                while sy < y1 {
                    if sy.is_multiple_of(64) {
                        context.check_deadline()?;
                    }
                    read_png_scanline(reader, &mut scanline)?;
                    let filter = scanline.copy_at(0);
                    let current = scanline.at_mut(1..);
                    unfilter(
                        filter,
                        current,
                        (sy > 0).then_some(prev_row.as_slice()),
                        filter_step,
                    )?;
                    row_color.clear();
                    row_alpha.clear();
                    convert_row(
                        current,
                        header,
                        width,
                        palette,
                        transparency,
                        &mut row_color,
                        has_alpha.then_some(&mut row_alpha),
                    )?;
                    prev_row.copy_all(current);
                    for (sx, rgb) in row_color.chunks_exact(out_channels).enumerate().take(width) {
                        let dx = sx * dw / width;
                        let di = dx * out_channels;
                        if has_alpha {
                            let av = u64::from(row_alpha.copy_at(sx));
                            *acc_a.at_mut(dx) += av;
                            for (c, &v) in rgb.iter().enumerate() {
                                *acc_c.at_mut(di + c) += u64::from(v) * av;
                            }
                        } else {
                            for (c, &v) in rgb.iter().enumerate() {
                                *acc_c.at_mut(di + c) += u64::from(v);
                            }
                        }
                        *acc_n.at_mut(dx) += 1;
                    }
                    sy += 1;
                }
                for (dx, &count) in acc_n.iter().enumerate() {
                    let n = count.max(1);
                    let di = dx * out_channels;
                    if has_alpha {
                        let sum_a = acc_a.copy_at(dx);
                        for c in 0..out_channels {
                            color.push(
                                (acc_c.copy_at(di + c) + sum_a / 2)
                                    .checked_div(sum_a)
                                    .unwrap_or(0) as u8,
                            );
                        }
                        alpha.push(((sum_a + n / 2) / n) as u8);
                    } else {
                        for c in 0..out_channels {
                            color.push(((acc_c.copy_at(di + c) + n / 2) / n) as u8);
                        }
                    }
                }
            }
        }
        Ok((color, alpha))
    }

    fn interlaced<R: Read>(
        &self,
        reader: &mut R,
        context: &Context,
    ) -> std::result::Result<(Vec<u8>, Vec<u8>), Failure> {
        let PngRows {
            header,
            palette,
            transparency,
            width,
            height,
            out_channels,
            has_alpha,
            filter_step,
            color_len,
            alpha_len,
            ..
        } = *self;
        let mut color = vec![0u8; color_len];
        let mut alpha = vec![255u8; alpha_len];
        let mut row_color = Vec::new();
        let mut row_alpha = Vec::new();
        for &(x0, y0, xs, ys) in &ADAM7_PASSES {
            let (x0, y0, xs, ys) = (
                usize::from(x0),
                usize::from(y0),
                usize::from(xs),
                usize::from(ys),
            );
            let pw = width.saturating_sub(x0).div_ceil(xs);
            let ph = height.saturating_sub(y0).div_ceil(ys);
            if pw == 0 || ph == 0 {
                continue;
            }
            let pstride = header.row_stride(pw).unwrap_or(0);
            let mut scanline = vec![0u8; pstride + 1];
            let mut prev_row = vec![0u8; pstride];
            for py in 0..ph {
                if py % 64 == 0 {
                    context.check_deadline()?;
                }
                read_png_scanline(reader, &mut scanline)?;
                let filter = scanline.copy_at(0);
                let current = scanline.at_mut(1..);
                unfilter(
                    filter,
                    current,
                    (py > 0).then_some(prev_row.as_slice()),
                    filter_step,
                )?;
                row_color.clear();
                row_alpha.clear();
                convert_row(
                    current,
                    header,
                    pw,
                    palette,
                    transparency,
                    &mut row_color,
                    has_alpha.then_some(&mut row_alpha),
                )?;
                prev_row.copy_all(current);
                let fy = y0 + py * ys;
                for (px, rgb) in row_color.chunks_exact(out_channels).enumerate().take(pw) {
                    let fx = x0 + px * xs;
                    let dst = fy * width + fx;
                    color[dst * out_channels..dst * out_channels + out_channels].copy_all(rgb);
                    if has_alpha {
                        *alpha.at_mut(dst) = row_alpha.copy_at(px);
                    }
                }
            }
        }
        Ok((color, alpha))
    }

    fn interlaced_scaled<R: Read>(
        &self,
        reader: &mut R,
        context: &Context,
    ) -> std::result::Result<(Vec<u8>, Vec<u8>), Failure> {
        let PngRows {
            header,
            palette,
            transparency,
            width,
            height,
            dw,
            dh,
            out_channels,
            has_alpha,
            filter_step,
            color_len,
            alpha_len,
            ..
        } = *self;
        let mut acc_c = vec![0u64; dw * dh * out_channels];
        let mut acc_a = vec![0u64; if has_alpha { dw * dh } else { 0 }];
        let mut acc_n = vec![0u64; dw * dh];
        let mut row_color = Vec::new();
        let mut row_alpha = Vec::new();
        for &(x0, y0, xs, ys) in &ADAM7_PASSES {
            let (x0, y0, xs, ys) = (
                usize::from(x0),
                usize::from(y0),
                usize::from(xs),
                usize::from(ys),
            );
            let pw = width.saturating_sub(x0).div_ceil(xs);
            let ph = height.saturating_sub(y0).div_ceil(ys);
            if pw == 0 || ph == 0 {
                continue;
            }
            let pstride = header.row_stride(pw).unwrap_or(0);
            let mut scanline = vec![0u8; pstride + 1];
            let mut prev_row = vec![0u8; pstride];
            for py in 0..ph {
                if py % 64 == 0 {
                    context.check_deadline()?;
                }
                read_png_scanline(reader, &mut scanline)?;
                let filter = scanline.copy_at(0);
                let current = scanline.at_mut(1..);
                unfilter(
                    filter,
                    current,
                    (py > 0).then_some(prev_row.as_slice()),
                    filter_step,
                )?;
                row_color.clear();
                row_alpha.clear();
                convert_row(
                    current,
                    header,
                    pw,
                    palette,
                    transparency,
                    &mut row_color,
                    has_alpha.then_some(&mut row_alpha),
                )?;
                prev_row.copy_all(current);
                let fy = y0 + py * ys;
                let dy = fy * dh / height;
                for (px, rgb) in row_color.chunks_exact(out_channels).enumerate().take(pw) {
                    let fx = x0 + px * xs;
                    let dx = fx * dw / width;
                    let d = dy * dw + dx;
                    if has_alpha {
                        let av = u64::from(row_alpha.copy_at(px));
                        *acc_a.at_mut(d) += av;
                        for (c, &v) in rgb.iter().enumerate() {
                            *acc_c.at_mut(d * out_channels + c) += u64::from(v) * av;
                        }
                    } else {
                        for (c, &v) in rgb.iter().enumerate() {
                            *acc_c.at_mut(d * out_channels + c) += u64::from(v);
                        }
                    }
                    *acc_n.at_mut(d) += 1;
                }
            }
        }
        let mut color = Vec::with_capacity(color_len);
        let mut alpha = Vec::with_capacity(alpha_len);
        for (d, &count) in acc_n.iter().enumerate() {
            let n = count.max(1);
            if has_alpha {
                let sum_a = acc_a.copy_at(d);
                for c in 0..out_channels {
                    color.push(
                        (acc_c.copy_at(d * out_channels + c) + sum_a / 2)
                            .checked_div(sum_a)
                            .unwrap_or(0) as u8,
                    );
                }
                alpha.push(((sum_a + n / 2) / n) as u8);
            } else {
                for c in 0..out_channels {
                    color.push(((acc_c.copy_at(d * out_channels + c) + n / 2) / n) as u8);
                }
            }
        }
        Ok((color, alpha))
    }
}

pub(super) fn parse_png_header(data: &[u8]) -> std::result::Result<PngHeader, Failure> {
    let width = be32(data, 0).unwrap_or(0);
    let height = be32(data, 4).unwrap_or(0);
    let (depth, color_type, compression, filter, interlace) =
        (data[8], data[9], data[10], data[11], data[12]);
    check_input_dimensions(width, height)?;
    if compression != 0 || filter != 0 {
        return skip("the PNG file uses an unknown compression or filter method");
    }
    if interlace > 1 {
        return skip(weavon_ast::join_text!(
            "the PNG file uses an unknown interlace method ",
            interlace
        ));
    }
    let valid = match color_type {
        0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
        3 => matches!(depth, 1 | 2 | 4 | 8),
        2 | 4 | 6 => matches!(depth, 8 | 16),
        _ => false,
    };
    if !valid {
        return skip(weavon_ast::join_text!(
            "the PNG file has color type ",
            color_type,
            " with bit depth ",
            depth
        ));
    }
    Ok(PngHeader {
        width,
        height,
        depth,
        color_type,
        interlace,
    })
}

/// Returns the initial buffer size for decompressed data. A truncated or
/// corrupt file stops early, so the buffer does not reserve `expected`
/// bytes before the data is there.
pub(super) fn inflate_reserve(compressed: usize, expected: usize) -> usize {
    expected
        .min(compressed.saturating_mul(4))
        .min(INFLATE_RESERVE)
}

/// Reverses the PNG filter of one row in place.
pub(super) fn unfilter(
    filter: u8,
    current: &mut [u8],
    previous: Option<&[u8]>,
    step: usize,
) -> std::result::Result<(), Failure> {
    let above = |index: usize| {
        previous
            .and_then(|row| row.get(index).copied())
            .unwrap_or(0)
    };
    match filter {
        0 => {}
        1 => {
            for index in step..current.len() {
                current[index] = current[index].wrapping_add(current[index - step]);
            }
        }
        2 => {
            if let Some(row) = previous {
                for (value, up) in current.iter_mut().zip(row) {
                    *value = value.wrapping_add(*up);
                }
            }
        }
        3 => {
            for index in 0..current.len() {
                let left = if index >= step {
                    current[index - step]
                } else {
                    0
                };
                let mean = (u16::from(left) + u16::from(above(index))) / 2;
                current[index] = current[index].wrapping_add(mean as u8);
            }
        }
        4 => {
            for index in 0..current.len() {
                let (left, corner) = if index >= step {
                    (current[index - step], above(index - step))
                } else {
                    (0, 0)
                };
                current[index] = current[index].wrapping_add(paeth(left, above(index), corner));
            }
        }
        _ => {
            return skip(weavon_ast::join_text!(
                "the PNG file has the unknown row filter ",
                filter
            ));
        }
    }
    Ok(())
}

pub(super) fn paeth(left: u8, above: u8, corner: u8) -> u8 {
    let estimate = i16::from(left) + i16::from(above) - i16::from(corner);
    let to_left = (estimate - i16::from(left)).abs();
    let to_above = (estimate - i16::from(above)).abs();
    let to_corner = (estimate - i16::from(corner)).abs();
    if to_left <= to_above && to_left <= to_corner {
        left
    } else if to_above <= to_corner {
        above
    } else {
        corner
    }
}

/// Returns sample `index` of a row at the bit depth of the file.
pub(super) fn sample(row: &[u8], index: usize, depth: u8) -> u16 {
    match depth {
        16 => u16::from_be_bytes([
            row.get(2 * index).copied().unwrap_or(0),
            row.get(2 * index + 1).copied().unwrap_or(0),
        ]),
        8 => u16::from(row.get(index).copied().unwrap_or(0)),
        _ => {
            let depth = usize::from(depth);
            let bit = index * depth;
            let shift = 8usize.saturating_sub(depth + bit % 8);
            u16::from((row.get(bit / 8).copied().unwrap_or(0) >> shift) & ((1u8 << depth) - 1))
        }
    }
}

/// Scales a sample to 8 bits.
pub(super) fn to_8_bits(value: u16, depth: u8) -> u8 {
    match depth {
        16 => (value >> 8) as u8,
        8 => value as u8,
        _ => (u32::from(value) * 255)
            .checked_div((1u32 << depth.min(16)).saturating_sub(1))
            .unwrap_or(0) as u8,
    }
}

/// Appends the 8-bit color samples and the alpha samples of one row.
pub(super) fn convert_row(
    row: &[u8],
    header: &PngHeader,
    row_width: usize,
    palette: Option<&[u8]>,
    transparency: Option<&[u8]>,
    color: &mut Vec<u8>,
    mut alpha: Option<&mut Vec<u8>>,
) -> std::result::Result<(), Failure> {
    let depth = header.depth;
    let channels = header.channels();
    let key = |offset: usize| transparency.and_then(|data| be16(data, offset));
    for x in 0..row_width {
        let base = x * channels;
        let opacity = match header.color_type {
            0 => {
                let gray = sample(row, base, depth);
                color.push(to_8_bits(gray, depth));
                if key(0) == Some(gray) { 0 } else { 255 }
            }
            2 => {
                let rgb = [0, 1, 2].map(|channel| sample(row, base + channel, depth));
                color.extend(rgb.map(|value| to_8_bits(value, depth)));
                let keys = [key(0), key(2), key(4)];
                if keys.iter().zip(rgb).all(|(key, value)| *key == Some(value)) {
                    0
                } else {
                    255
                }
            }
            3 => {
                let index = usize::from(sample(row, base, depth));
                let entries = palette.unwrap_or_default();
                let Some(entry) = entries.get(index * 3..index * 3 + 3) else {
                    return skip("the PNG file uses a color outside its palette");
                };
                color.extend_from_slice(entry);
                transparency
                    .and_then(|table| table.get(index).copied())
                    .unwrap_or(255)
            }
            4 => {
                color.push(to_8_bits(sample(row, base, depth), depth));
                to_8_bits(sample(row, base + 1, depth), depth)
            }
            _ => {
                let rgb = [0, 1, 2].map(|channel| sample(row, base + channel, depth));
                color.extend(rgb.map(|value| to_8_bits(value, depth)));
                to_8_bits(sample(row, base + 3, depth), depth)
            }
        };
        if let Some(alpha) = alpha.as_deref_mut() {
            alpha.push(opacity);
        }
    }
    Ok(())
}
