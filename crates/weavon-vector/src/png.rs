//! Pure-Rust PNG encoder (`IHDR`, Paeth-filtered `IDAT`, `IEND`) backed by `flate2`.

use std::io::Write as _;
use weavon_ast::slicing::SliceExt as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;

use crate::VectorError;
use crate::raster::Rgba8;

/// Standard 8-byte PNG file signature.
const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// Encodes an 8-bit straight RGBA image as a valid PNG byte stream (`IHDR`
/// color type 6, Paeth scanline filter, zlib-compressed `IDAT`, `IEND`).
///
/// # Errors
///
/// Returns [`VectorError::InvalidParameter`] if `image.width == 0`,
/// `image.height == 0`, or `image.data.len() != width * height * 4`, or
/// [`VectorError::Encoding`] if zlib compression fails.
pub fn encode_png(image: &Rgba8) -> Result<Vec<u8>, VectorError> {
    if image.width == 0 || image.height == 0 {
        return Err(VectorError::InvalidParameter(
            "PNG image dimensions must be non-zero",
        ));
    }
    let row_bytes = (image.width as usize)
        .checked_mul(4)
        .ok_or(VectorError::InvalidParameter("PNG row size overflow"))?;
    let expected = row_bytes
        .checked_mul(image.height as usize)
        .ok_or(VectorError::InvalidParameter("PNG buffer size overflow"))?;
    if image.data.len() != expected {
        return Err(VectorError::InvalidParameter(
            "Rgba8 buffer length does not match width * height * 4",
        ));
    }

    // Filter each scanline with Paeth (filter type 4) and stream into zlib.
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    let mut filtered = Vec::with_capacity(row_bytes + 1);
    let mut prev_row: &[u8] = &[];

    for y in 0..(image.height as usize) {
        let row = image.data.at(y * row_bytes..(y + 1) * row_bytes);
        filtered.clear();
        filtered.push(4); // Paeth filter
        for (i, &cur) in row.iter().enumerate() {
            let a = if i >= 4 { row.copy_at(i - 4) } else { 0 };
            let b = prev_row.get(i).copied().unwrap_or(0);
            let c = if i >= 4 {
                prev_row.get(i - 4).copied().unwrap_or(0)
            } else {
                0
            };
            filtered.push(cur.wrapping_sub(paeth_predictor(a, b, c)));
        }
        encoder
            .write_all(&filtered)
            .map_err(|_| VectorError::Encoding("zlib compression write failed"))?;
        prev_row = row;
    }
    let compressed = encoder
        .finish()
        .map_err(|_| VectorError::Encoding("zlib compression finish failed"))?;

    let mut out = Vec::with_capacity(8 + 25 + 12 + compressed.len() + 12);
    out.extend_from_slice(&PNG_SIGNATURE);

    // IHDR: width, height, bit_depth=8, color_type=6 (RGBA), compression=0, filter=0, interlace=0
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&image.width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&image.height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6;
    ihdr[10] = 0;
    ihdr[11] = 0;
    ihdr[12] = 0;
    write_chunk(&mut out, *b"IHDR", &ihdr)?;

    write_chunk(&mut out, *b"IDAT", &compressed)?;
    write_chunk(&mut out, *b"IEND", &[])?;
    Ok(out)
}

/// Returns the Paeth predictor of PNG filter type 4 for the left byte `a`, the
/// upper byte `b` and the upper-left byte `c`.
#[inline]
pub fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let a = i32::from(a);
    let b = i32::from(b);
    let c = i32::from(c);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

fn write_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], data: &[u8]) -> Result<(), VectorError> {
    let len = u32::try_from(data.len())
        .map_err(|_| VectorError::Encoding("PNG chunk exceeds 4 GiB limit"))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_chunks(&chunk_type, data);
    out.extend_from_slice(&crc.to_be_bytes());
    Ok(())
}

/// Computes IEEE 802.3 CRC-32 over `chunk_type || data` using a compact nibble table.
fn crc32_chunks(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    const TABLE: [u32; 16] = make_crc_nibble_table();
    let mut crc = 0xFFFF_FFFF_u32;
    for &byte in chunk_type.iter().chain(data.iter()) {
        crc ^= u32::from(byte);
        crc = (crc >> 4) ^ TABLE[(crc & 0x0F) as usize];
        crc = (crc >> 4) ^ TABLE[(crc & 0x0F) as usize];
    }
    !crc
}

const fn make_crc_nibble_table() -> [u32; 16] {
    let mut table = [0u32; 16];
    let mut i = 0usize;
    while i < 16 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 4 {
            if (c & 1) != 0 {
                c = (c >> 1) ^ 0xEDB8_8320;
            } else {
                c >>= 1;
            }
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}
