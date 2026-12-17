//! Decodes JPEG images (ITU-T T.81) of the baseline, extended sequential and
//! progressive processes with Huffman coding and 8-bit samples.

use super::{Colour, MAX_DECODE_BYTES, Raster, check_size};
use crate::error::{Failure, Result};
use crate::image::Gray;

const TEM: u8 = 0x01;
const SOF0: u8 = 0xC0;
const SOF2: u8 = 0xC2;
const DHT: u8 = 0xC4;
const RST0: u8 = 0xD0;
const RST7: u8 = 0xD7;
const SOI: u8 = 0xD8;
const EOI: u8 = 0xD9;
const SOS: u8 = 0xDA;
const DQT: u8 = 0xDB;
const DRI: u8 = 0xDD;
const APP14: u8 = 0xEE;

const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

fn malformed(what: &str) -> Failure {
    Failure::Input(format!("The JPEG image is malformed. {what}"))
}

fn ends_early() -> Failure {
    malformed("Its scan data ends early.")
}

struct Jpeg {
    width: usize,
    height: usize,
    colour: Colour,
    adobe: bool,
    samples: Vec<u8>,
}

pub(super) fn image(bytes: &[u8]) -> Result<Gray> {
    let mut jpeg = decode(bytes, None, MAX_DECODE_BYTES)?;
    if jpeg.adobe && jpeg.colour == Colour::Cmyk {
        jpeg.samples
            .iter_mut()
            .for_each(|sample| *sample = 255 - *sample);
    }
    Raster {
        width: jpeg.width,
        height: jpeg.height,
        bits: 8,
        colour: jpeg.colour,
        invert: false,
        data: &jpeg.samples,
    }
    .to_gray()
}

pub(super) fn samples(
    bytes: &[u8],
    color_transform: Option<bool>,
    limit: usize,
) -> Result<Vec<u8>> {
    decode(bytes, color_transform, limit).map(|jpeg| jpeg.samples)
}

fn decode(bytes: &[u8], color_transform: Option<bool>, limit: usize) -> Result<Jpeg> {
    if !bytes.starts_with(&[0xFF, SOI]) {
        return Err(malformed("It does not start with a start of image marker."));
    }
    let mut tables = Tables::default();
    let mut frame: Option<Frame> = None;
    let mut scans = 0;
    let mut at = 2;
    loop {
        if bytes.get(at) != Some(&0xFF) {
            return Err(malformed("It ends before its end of image marker."));
        }
        while bytes.get(at) == Some(&0xFF) {
            at += 1;
        }
        let marker = *bytes
            .get(at)
            .ok_or_else(|| malformed("It ends before its end of image marker."))?;
        at += 1;
        match marker {
            EOI => break,
            TEM | RST0..=RST7 => continue,
            _ => {}
        }
        let segment = bytes
            .get(at..at + 2)
            .map(|length| usize::from(u16::from_be_bytes([length[0], length[1]])))
            .filter(|&length| length >= 2)
            .and_then(|length| bytes.get(at + 2..at + length))
            .ok_or_else(|| malformed("A segment is cut short."))?;
        at += 2 + segment.len();
        match marker {
            SOF0..=SOF2 if frame.is_none() => {
                frame = Some(Frame::parse(segment, marker == SOF2, limit)?);
            }
            SOF0..=SOF2 => return Err(malformed("It has more than one frame.")),
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err(Failure::Input(
                    "The JPEG image uses a lossless, hierarchical or arithmetic process, which is not supported."
                        .to_owned(),
                ));
            }
            DHT => tables.read_huffman(segment)?,
            DQT => tables.read_quantization(segment)?,
            DRI => {
                let [high, low, ..] = segment else {
                    return Err(malformed("A restart interval segment is cut short."));
                };
                tables.restart = usize::from(u16::from_be_bytes([*high, *low]));
            }
            APP14 if segment.len() >= 12 && segment.starts_with(b"Adobe") => {
                tables.adobe = Some(segment[11]);
            }
            SOS => {
                let frame = frame
                    .as_mut()
                    .ok_or_else(|| malformed("A scan comes before the frame header."))?;
                at = frame.scan(bytes, at, segment, &tables)?;
                scans += 1;
            }
            _ => {}
        }
    }
    let frame = frame.ok_or_else(|| malformed("It has no frame header."))?;
    if scans == 0 {
        return Err(malformed("It has no scan."));
    }
    frame.samples(&tables, color_transform)
}

fn next_marker(bytes: &[u8], mut at: usize) -> usize {
    while let Some(&[first, second]) = bytes.get(at..at + 2) {
        if first == 0xFF && !matches!(second, 0x00 | 0xFF | RST0..=RST7) {
            return at;
        }
        at += 1;
    }
    bytes.len()
}

/// A Huffman table in the form of T.81 Annex F.2.2.3.
struct Huffman {
    lengths: [Length; 16],
    symbols: Vec<u8>,
}

#[derive(Clone, Copy, Default)]
struct Length {
    first_code: i32,
    count: i32,
    first_symbol: usize,
}

impl Huffman {
    fn new(counts: &[u8], symbols: &[u8]) -> Result<Huffman> {
        let mut lengths = [Length::default(); 16];
        let (mut code, mut index) = (0i32, 0usize);
        for (length, (&count, bit_count)) in lengths.iter_mut().zip(counts.iter().zip(1..)) {
            *length = Length {
                first_code: code,
                count: i32::from(count),
                first_symbol: index,
            };
            code += i32::from(count);
            index += usize::from(count);
            if code > 1 << bit_count {
                return Err(malformed("A Huffman table has too many codes."));
            }
            code <<= 1;
        }
        Ok(Huffman {
            lengths,
            symbols: symbols.to_vec(),
        })
    }

    fn decode(&self, bits: &mut Bits<'_>) -> Result<u8> {
        let mut code = 0i32;
        for length in &self.lengths {
            code = (code << 1) | bits.bit()?;
            let offset = code - length.first_code;
            if (0..length.count).contains(&offset) {
                return self
                    .symbols
                    .get(length.first_symbol + offset as usize)
                    .copied()
                    .ok_or_else(|| malformed("A Huffman code has no symbol."));
            }
        }
        Err(malformed("A Huffman code is not in its table."))
    }
}

#[derive(Default)]
struct Tables {
    quantization: [Option<[u16; 64]>; 4],
    dc: [Option<Huffman>; 4],
    ac: [Option<Huffman>; 4],
    restart: usize,
    adobe: Option<u8>,
}

impl Tables {
    fn read_quantization(&mut self, mut segment: &[u8]) -> Result<()> {
        while let [info, rest @ ..] = segment {
            let wide = info >> 4 != 0;
            let size = if wide { 128 } else { 64 };
            let values = rest
                .get(..size)
                .ok_or_else(|| malformed("A quantization table is cut short."))?;
            let slot = self
                .quantization
                .get_mut(usize::from(info & 0x0F))
                .ok_or_else(|| malformed("A quantization table has a bad number."))?;
            let mut table = [0u16; 64];
            for (k, &position) in ZIGZAG.iter().enumerate() {
                table[usize::from(position)] = if wide {
                    u16::from_be_bytes([values[2 * k], values[2 * k + 1]])
                } else {
                    u16::from(values[k])
                };
            }
            *slot = Some(table);
            segment = &rest[size..];
        }
        Ok(())
    }

    fn read_huffman(&mut self, mut segment: &[u8]) -> Result<()> {
        while let [info, rest @ ..] = segment {
            let counts = rest
                .get(..16)
                .ok_or_else(|| malformed("A Huffman table is cut short."))?;
            let total: usize = counts.iter().map(|&count| usize::from(count)).sum();
            let symbols = rest
                .get(16..16 + total)
                .ok_or_else(|| malformed("A Huffman table is cut short."))?;
            let tables = if info >> 4 == 0 {
                &mut self.dc
            } else {
                &mut self.ac
            };
            let slot = tables
                .get_mut(usize::from(info & 0x0F))
                .ok_or_else(|| malformed("A Huffman table has a bad number."))?;
            *slot = Some(Huffman::new(counts, symbols)?);
            segment = &rest[16 + total..];
        }
        Ok(())
    }
}

/// Reads the entropy-coded data of a scan, one bit at a time, with the
/// stuffed zero byte after each `0xFF` byte removed.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    byte: u8,
    left: u32,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<i32> {
        if self.left == 0 {
            let byte = *self.data.get(self.at).ok_or_else(ends_early)?;
            if byte == 0xFF && self.data.get(self.at + 1) != Some(&0x00) {
                return Err(ends_early());
            }
            self.at += if byte == 0xFF { 2 } else { 1 };
            self.byte = byte;
            self.left = 8;
        }
        self.left -= 1;
        Ok(i32::from((self.byte >> self.left) & 1))
    }

    fn bits(&mut self, count: u8) -> Result<i32> {
        let mut value = 0;
        for _ in 0..count {
            value = (value << 1) | self.bit()?;
        }
        Ok(value)
    }

    /// Reads `size` bits and extends them to a signed value (T.81 F.2.2.1).
    fn signed(&mut self, size: u8) -> Result<i32> {
        if size > 15 {
            return Err(malformed("A coefficient has more than 15 bits."));
        }
        let value = self.bits(size)?;
        Ok(if size > 0 && value < 1 << (size - 1) {
            value - (1 << size) + 1
        } else {
            value
        })
    }

    fn restart(&mut self) -> Result<()> {
        self.left = 0;
        let mut at = self.at;
        while self.data.get(at) == Some(&0xFF) {
            at += 1;
        }
        match self.data.get(at) {
            Some(RST0..=RST7) if at > self.at => {
                self.at = at + 1;
                Ok(())
            }
            _ => Err(malformed("A restart marker is missing.")),
        }
    }
}

struct Component {
    id: u8,
    h: usize,
    v: usize,
    table: usize,
    blocks_wide: usize,
    blocks_high: usize,
    coefficients: Vec<[i16; 64]>,
}

struct Frame {
    progressive: bool,
    width: usize,
    height: usize,
    max_h: usize,
    max_v: usize,
    components: Vec<Component>,
}

impl Frame {
    fn parse(segment: &[u8], progressive: bool, limit: usize) -> Result<Frame> {
        let [precision, h1, h0, w1, w0, count, rest @ ..] = segment else {
            return Err(malformed("The frame header is cut short."));
        };
        if *precision != 8 {
            return Err(Failure::Input(format!(
                "The JPEG image has {precision}-bit samples, and only 8-bit samples are supported."
            )));
        }
        let height = usize::from(u16::from_be_bytes([*h1, *h0]));
        let width = usize::from(u16::from_be_bytes([*w1, *w0]));
        check_size(width, height)?;
        let count = usize::from(*count);
        let fields = rest
            .get(..3 * count)
            .filter(|_| matches!(count, 1 | 3 | 4))
            .ok_or_else(|| malformed("The frame header has a bad component count."))?;
        let mut components = Vec::with_capacity(count);
        for field in fields.as_chunks::<3>().0 {
            let (h, v, table) = (
                usize::from(field[1] >> 4),
                usize::from(field[1] & 0x0F),
                usize::from(field[2]),
            );
            if !(1..=4).contains(&h) || !(1..=4).contains(&v) || table > 3 {
                return Err(malformed("A component has bad sampling factors."));
            }
            components.push(Component {
                id: field[0],
                h,
                v,
                table,
                blocks_wide: 0,
                blocks_high: 0,
                coefficients: Vec::new(),
            });
        }
        let max_h = components.iter().map(|c| c.h).max().unwrap_or(1);
        let max_v = components.iter().map(|c| c.v).max().unwrap_or(1);
        let mcu_columns = width.div_ceil(8 * max_h);
        let mcu_rows = height.div_ceil(8 * max_v);
        let mut blocks = 0usize;
        for component in &mut components {
            component.blocks_wide = mcu_columns * component.h;
            component.blocks_high = mcu_rows * component.v;
            blocks += component.blocks_wide * component.blocks_high;
        }
        let samples = width * height * count;
        if samples > limit {
            return Err(Failure::Limit(format!(
                "The JPEG image gives {samples} bytes of samples, more than the {limit} bytes that the image needs."
            )));
        }
        let planes = blocks * 64;
        let peak = (planes + blocks * size_of::<[i16; 64]>()).max(planes + samples);
        if peak > MAX_DECODE_BYTES {
            return Err(Failure::Limit(format!(
                "The JPEG image needs {peak} bytes to decode, and the limit is {MAX_DECODE_BYTES}."
            )));
        }
        for component in &mut components {
            component.coefficients = vec![[0; 64]; component.blocks_wide * component.blocks_high];
        }
        Ok(Frame {
            progressive,
            width,
            height,
            max_h,
            max_v,
            components,
        })
    }

    fn scan(&mut self, bytes: &[u8], at: usize, segment: &[u8], tables: &Tables) -> Result<usize> {
        let count = usize::from(*segment.first().unwrap_or(&0));
        let (selectors, rest) = segment
            .get(1..)
            .and_then(|rest| rest.split_at_checked(2 * count))
            .filter(|_| (1..=4).contains(&count))
            .ok_or_else(|| malformed("A scan header is cut short."))?;
        let &[start, end, approximation, ..] = rest else {
            return Err(malformed("A scan header is cut short."));
        };
        let sequential = !self.progressive;
        let mut scan = Scan {
            progressive: self.progressive,
            spectral_start: usize::from(start),
            spectral_end: usize::from(end),
            approximation_high: approximation >> 4,
            approximation_low: approximation & 0x0F,
            eob_run: 0,
            interval: tables.restart,
            units: 0,
        };
        if sequential {
            (
                scan.spectral_start,
                scan.spectral_end,
                scan.approximation_high,
                scan.approximation_low,
            ) = (0, 63, 0, 0);
        } else if scan.spectral_start > scan.spectral_end
            || scan.spectral_end > 63
            || (scan.spectral_start == 0) != (scan.spectral_end == 0)
            || (scan.spectral_start > 0 && count != 1)
            || scan.approximation_high > 13
            || scan.approximation_low > 13
        {
            return Err(malformed("A progressive scan has bad parameters."));
        }
        let mut members = Vec::with_capacity(count);
        for selector in selectors.as_chunks::<2>().0 {
            let index = self
                .components
                .iter()
                .position(|component| component.id == selector[0])
                .ok_or_else(|| malformed("A scan names an unknown component."))?;
            let dc_needed =
                sequential || (scan.spectral_start == 0 && scan.approximation_high == 0);
            let ac_needed = sequential || scan.spectral_start > 0;
            members.push(Member {
                index,
                dc: huffman_table(&tables.dc, selector[1] >> 4, dc_needed)?,
                ac: huffman_table(&tables.ac, selector[1] & 0x0F, ac_needed)?,
                prediction: 0,
            });
        }
        let mut bits = Bits {
            data: bytes,
            at,
            byte: 0,
            left: 0,
        };
        if let [member] = members.as_mut_slice() {
            let component = &mut self.components[member.index];
            let wide = (self.width * component.h).div_ceil(self.max_h).div_ceil(8);
            let high = (self.height * component.v).div_ceil(self.max_v).div_ceil(8);
            for y in 0..high {
                for x in 0..wide {
                    scan.next_unit(&mut bits, std::slice::from_mut(member))?;
                    let block = &mut component.coefficients[y * component.blocks_wide + x];
                    scan.block(&mut bits, block, member)?;
                }
            }
        } else {
            let mcu_columns = self.width.div_ceil(8 * self.max_h);
            let mcu_rows = self.height.div_ceil(8 * self.max_v);
            for row in 0..mcu_rows {
                for column in 0..mcu_columns {
                    scan.next_unit(&mut bits, &mut members)?;
                    for member in &mut members {
                        let component = &mut self.components[member.index];
                        for v in 0..component.v {
                            for h in 0..component.h {
                                let y = row * component.v + v;
                                let x = column * component.h + h;
                                let block =
                                    &mut component.coefficients[y * component.blocks_wide + x];
                                scan.block(&mut bits, block, member)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(next_marker(bytes, bits.at))
    }

    fn samples(self, tables: &Tables, color_transform: Option<bool>) -> Result<Jpeg> {
        let cosines = cosines();
        let mut planes = Vec::with_capacity(self.components.len());
        for component in self.components {
            let table = tables.quantization[component.table]
                .ok_or_else(|| malformed("A component uses a missing quantization table."))?;
            let stride = component.blocks_wide * 8;
            let mut plane = vec![0u8; stride * component.blocks_high * 8];
            for (index, block) in component.coefficients.iter().enumerate() {
                let (x, y) = (
                    index % component.blocks_wide * 8,
                    index / component.blocks_wide * 8,
                );
                let pixels = idct(block, &table, &cosines);
                for (row, values) in pixels.as_chunks::<8>().0.iter().enumerate() {
                    let at = (y + row) * stride + x;
                    plane[at..at + 8].copy_from_slice(values);
                }
            }
            planes.push((component.h, component.v, stride, plane));
        }
        let count = planes.len();
        let transform = tables
            .adobe
            .map(|code| code != 0)
            .or(color_transform)
            .unwrap_or(count == 3);
        let mut samples = Vec::with_capacity(self.width * self.height * count);
        let mut pixel = [0u8; 4];
        for y in 0..self.height {
            for x in 0..self.width {
                for (sample, (h, v, stride, plane)) in pixel.iter_mut().zip(&planes) {
                    *sample = plane[y * v / self.max_v * stride + x * h / self.max_h];
                }
                if transform && count >= 3 {
                    let [r, g, b] = rgb(pixel[0], pixel[1], pixel[2]);
                    pixel[..3].copy_from_slice(&if count == 4 {
                        [255 - r, 255 - g, 255 - b]
                    } else {
                        [r, g, b]
                    });
                }
                samples.extend_from_slice(&pixel[..count]);
            }
        }
        Ok(Jpeg {
            width: self.width,
            height: self.height,
            colour: match count {
                1 => Colour::Gray,
                3 => Colour::Rgb,
                _ => Colour::Cmyk,
            },
            adobe: tables.adobe.is_some(),
            samples,
        })
    }
}

fn huffman_table(
    tables: &[Option<Huffman>; 4],
    number: u8,
    needed: bool,
) -> Result<Option<&Huffman>> {
    match tables.get(usize::from(number)) {
        Some(Some(table)) => Ok(Some(table)),
        _ if needed => Err(malformed("A scan uses a missing Huffman table.")),
        _ => Ok(None),
    }
}

fn required(table: Option<&Huffman>) -> Result<&Huffman> {
    table.ok_or_else(|| malformed("A scan uses a missing Huffman table."))
}

struct Member<'t> {
    index: usize,
    dc: Option<&'t Huffman>,
    ac: Option<&'t Huffman>,
    prediction: i32,
}

struct Scan {
    progressive: bool,
    spectral_start: usize,
    spectral_end: usize,
    approximation_high: u8,
    approximation_low: u8,
    eob_run: usize,
    interval: usize,
    units: usize,
}

impl Scan {
    fn next_unit(&mut self, bits: &mut Bits<'_>, members: &mut [Member<'_>]) -> Result<()> {
        if self.units > 0 && self.units.is_multiple_of(self.interval) {
            bits.restart()?;
            self.eob_run = 0;
            members.iter_mut().for_each(|member| member.prediction = 0);
        }
        self.units += 1;
        Ok(())
    }

    fn block(
        &mut self,
        bits: &mut Bits<'_>,
        block: &mut [i16; 64],
        member: &mut Member<'_>,
    ) -> Result<()> {
        if !self.progressive {
            self.dc_first(bits, block, required(member.dc)?, &mut member.prediction)?;
            return self.ac_first(bits, block, required(member.ac)?, 1, 63);
        }
        match (self.spectral_start, self.approximation_high) {
            (0, 0) => self.dc_first(bits, block, required(member.dc)?, &mut member.prediction),
            (0, _) => {
                block[0] |= (bits.bit()? << self.approximation_low) as i16;
                Ok(())
            }
            (_, 0) => self.ac_first(
                bits,
                block,
                required(member.ac)?,
                self.spectral_start,
                self.spectral_end,
            ),
            _ => self.ac_refine(bits, block, required(member.ac)?),
        }
    }

    fn dc_first(
        &self,
        bits: &mut Bits<'_>,
        block: &mut [i16; 64],
        table: &Huffman,
        prediction: &mut i32,
    ) -> Result<()> {
        let size = table.decode(bits)?;
        *prediction = prediction.wrapping_add(bits.signed(size)?);
        block[0] = (*prediction << self.approximation_low) as i16;
        Ok(())
    }

    fn ac_first(
        &mut self,
        bits: &mut Bits<'_>,
        block: &mut [i16; 64],
        table: &Huffman,
        start: usize,
        end: usize,
    ) -> Result<()> {
        if self.eob_run > 0 {
            self.eob_run -= 1;
            return Ok(());
        }
        let mut k = start;
        while k <= end {
            let symbol = table.decode(bits)?;
            let (run, size) = (usize::from(symbol >> 4), symbol & 0x0F);
            if size == 0 {
                if run < 15 {
                    self.eob_run = (1 << run) + bits.bits(run as u8)? as usize - 1;
                    break;
                }
                k += 16;
                continue;
            }
            k += run;
            if k > end {
                return Err(malformed("A block has a coefficient past its band."));
            }
            block[usize::from(ZIGZAG[k])] = (bits.signed(size)? << self.approximation_low) as i16;
            k += 1;
        }
        Ok(())
    }

    /// Refines the coefficients of the band by one bit (T.81 G.1.2.3).
    fn ac_refine(
        &mut self,
        bits: &mut Bits<'_>,
        block: &mut [i16; 64],
        table: &Huffman,
    ) -> Result<()> {
        let bit = 1i16 << self.approximation_low;
        let mut k = self.spectral_start;
        let correct = |bits: &mut Bits<'_>, value: &mut i16| -> Result<()> {
            if bits.bit()? == 1 {
                *value = value.wrapping_add(if *value > 0 { bit } else { -bit });
            }
            Ok(())
        };
        if self.eob_run == 0 {
            while k <= self.spectral_end {
                let symbol = table.decode(bits)?;
                let (mut run, size) = (symbol >> 4, symbol & 0x0F);
                let new = match size {
                    0 if run < 15 => {
                        self.eob_run = (1 << run) + bits.bits(run)? as usize;
                        break;
                    }
                    0 => 0,
                    1 if bits.bit()? == 1 => bit,
                    1 => -bit,
                    _ => return Err(malformed("A refinement scan has a bad coefficient.")),
                };
                while k <= self.spectral_end {
                    let value = &mut block[usize::from(ZIGZAG[k])];
                    k += 1;
                    if *value != 0 {
                        correct(bits, value)?;
                    } else if run == 0 {
                        *value = new;
                        break;
                    } else {
                        run -= 1;
                    }
                }
            }
        }
        if self.eob_run > 0 {
            while k <= self.spectral_end {
                let value = &mut block[usize::from(ZIGZAG[k])];
                if *value != 0 {
                    correct(bits, value)?;
                }
                k += 1;
            }
            self.eob_run -= 1;
        }
        Ok(())
    }
}

fn cosines() -> [[f64; 8]; 8] {
    let mut table = [[0.0; 8]; 8];
    for (u, row) in table.iter_mut().enumerate() {
        let scale = if u == 0 {
            std::f64::consts::FRAC_1_SQRT_2
        } else {
            1.0
        };
        for (x, value) in row.iter_mut().enumerate() {
            *value = scale / 2.0 * (((2 * x + 1) * u) as f64 * std::f64::consts::PI / 16.0).cos();
        }
    }
    table
}

/// Dequantizes a block and applies the inverse DCT of T.81 A.3.3.
fn idct(block: &[i16; 64], table: &[u16; 64], cosines: &[[f64; 8]; 8]) -> [u8; 64] {
    let mut rows = [0.0f64; 64];
    for y in 0..8 {
        for x in 0..8 {
            rows[y * 8 + x] = (0..8)
                .map(|u| f64::from(block[y * 8 + u]) * f64::from(table[y * 8 + u]) * cosines[u][x])
                .sum();
        }
    }
    let mut out = [0u8; 64];
    for x in 0..8 {
        for y in 0..8 {
            let value: f64 = (0..8).map(|v| rows[v * 8 + x] * cosines[v][y]).sum();
            out[y * 8 + x] = (value + 128.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let (y, cb, cr) = (f64::from(y), f64::from(cb) - 128.0, f64::from(cr) - 128.0);
    let clamp = |value: f64| value.round().clamp(0.0, 255.0) as u8;
    [
        clamp(y + 1.402 * cr),
        clamp(y - 0.344_136 * cb - 0.714_136 * cr),
        clamp(y + 1.772 * cb),
    ]
}
