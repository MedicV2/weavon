//! Decodes CCITT Group 4 bi-level image data (ITU-T T.6), the data of a
//! `CCITTFaxDecode` stream with a negative `/K`.

use crate::error::{Failure, Result};

fn malformed(what: &str) -> Failure {
    Failure::Input(format!("The CCITT Group 4 data is malformed. {what}"))
}

pub(super) struct Parameters {
    pub(super) columns: usize,
    pub(super) rows: Option<usize>,
    pub(super) black_is_1: bool,
    pub(super) byte_align: bool,
}

pub(super) fn decode(data: &[u8], parameters: &Parameters, limit: usize) -> Result<Vec<u8>> {
    let columns = parameters.columns;
    let row_bytes = columns.div_ceil(8);
    let paper = if parameters.black_is_1 { 0x00 } else { 0xFF };
    let mut bits = Bits { data, at: 0 };
    let mut reference = vec![columns, columns];
    let mut changes = Vec::new();
    let mut out = Vec::new();
    let mut rows = 0;
    while parameters.rows.is_none_or(|count| rows < count) {
        if parameters.byte_align {
            bits.align();
        }
        if bits.peek(24) == END_OF_BLOCK {
            break;
        }
        if bits.peek(12) == END_OF_LINE {
            bits.consume(12)?;
            continue;
        }
        if bits.rest_is_zero() {
            if parameters.rows.is_none() {
                break;
            }
            return Err(malformed("It ends before its last row."));
        }
        if out.len() + row_bytes > limit {
            return Err(Failure::Limit(format!(
                "The CCITT image gives more than the {limit} bytes that the image needs."
            )));
        }
        decode_row(&mut bits, &reference, &mut changes, columns)?;
        let start = out.len();
        out.resize(start + row_bytes, paper);
        for black in changes.chunks(2) {
            for x in black[0]..black.get(1).copied().unwrap_or(columns) {
                out[start + x / 8] ^= 0x80 >> (x % 8);
            }
        }
        reference.clear();
        reference.extend_from_slice(&changes);
        reference.extend_from_slice(&[columns, columns]);
        rows += 1;
    }
    if parameters.rows.is_some_and(|count| rows < count) {
        return Err(malformed("It ends before its last row."));
    }
    Ok(out)
}

fn decode_row(
    bits: &mut Bits<'_>,
    reference: &[usize],
    changes: &mut Vec<usize>,
    columns: usize,
) -> Result<()> {
    changes.clear();
    let mut a0: Option<usize> = None;
    let mut white = true;
    let mut index = 0usize;
    while a0.is_none_or(|a0| a0 < columns) {
        let start = a0.unwrap_or(0);
        index = index.saturating_sub(1);
        while let Some(&element) = reference.get(index) {
            let starts_black = index.is_multiple_of(2);
            if a0.is_none_or(|a0| element > a0) && starts_black == white {
                break;
            }
            index += 1;
        }
        let b1 = reference.get(index).copied().unwrap_or(columns);
        let b2 = reference.get(index + 1).copied().unwrap_or(columns);
        match read_mode(bits)? {
            Mode::Pass => a0 = Some(b2),
            Mode::Horizontal => {
                let (first, second) = if white {
                    (&WHITE, &BLACK)
                } else {
                    (&BLACK, &WHITE)
                };
                let a1 = start + read_run(bits, first, columns)?;
                let a2 = a1 + read_run(bits, second, columns)?;
                if a2 > columns {
                    return Err(malformed("A run passes the end of its row."));
                }
                changes.extend_from_slice(&[a1, a2]);
                a0 = Some(a2);
            }
            Mode::Vertical(delta) => {
                let a1 = b1
                    .checked_add_signed(delta)
                    .filter(|a1| (start..=columns).contains(a1))
                    .ok_or_else(|| malformed("A vertical code points outside its row."))?;
                changes.push(a1);
                a0 = Some(a1);
                white = !white;
            }
        }
    }
    Ok(())
}

enum Mode {
    Pass,
    Horizontal,
    Vertical(isize),
}

/// Reads a mode code of T.6 Table 1.
fn read_mode(bits: &mut Bits<'_>) -> Result<Mode> {
    let (length, mode) = match bits.peek(7) {
        0b100_0000..=0b111_1111 => (1, Mode::Vertical(0)),
        0b011_0000..=0b011_1111 => (3, Mode::Vertical(1)),
        0b010_0000..=0b010_1111 => (3, Mode::Vertical(-1)),
        0b001_0000..=0b001_1111 => (3, Mode::Horizontal),
        0b000_1000..=0b000_1111 => (4, Mode::Pass),
        0b000_0110..=0b000_0111 => (6, Mode::Vertical(2)),
        0b000_0100..=0b000_0101 => (6, Mode::Vertical(-2)),
        0b000_0011 => (7, Mode::Vertical(3)),
        0b000_0010 => (7, Mode::Vertical(-3)),
        0b000_0001 => {
            return Err(Failure::Input(
                "The CCITT data uses the uncompressed mode, which is not supported.".to_owned(),
            ));
        }
        _ => return Err(malformed("A mode code is unknown.")),
    };
    bits.consume(length)?;
    Ok(mode)
}

fn read_run(bits: &mut Bits<'_>, table: &[Code], columns: usize) -> Result<usize> {
    let mut total = 0;
    loop {
        let peek = bits.peek(13);
        let code = table
            .iter()
            .chain(&EXTENDED)
            .find(|code| peek >> (13 - code.bit_count) == code.bits)
            .ok_or_else(|| malformed("A run length code is unknown."))?;
        bits.consume(code.bit_count)?;
        total += usize::from(code.run);
        if total > columns {
            return Err(malformed("A run is longer than its row."));
        }
        if code.run < 64 {
            return Ok(total);
        }
    }
}

const END_OF_LINE: u32 = 0b0000_0000_0001;
const END_OF_BLOCK: u32 = END_OF_LINE << 12 | END_OF_LINE;

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn peek(&self, count: u32) -> u32 {
        (self.at..self.at + count as usize).fold(0, |value, bit| {
            let byte = self.data.get(bit / 8).copied().unwrap_or(0);
            value << 1 | u32::from(byte >> (7 - bit % 8) & 1)
        })
    }

    fn consume(&mut self, count: u32) -> Result<()> {
        self.at += count as usize;
        if self.at > self.data.len() * 8 {
            return Err(malformed("It ends inside a row."));
        }
        Ok(())
    }

    fn align(&mut self) {
        self.at = self.at.div_ceil(8) * 8;
    }

    fn rest_is_zero(&self) -> bool {
        let byte = self.at / 8;
        let Some(&first) = self.data.get(byte) else {
            return true;
        };
        first << (self.at % 8) == 0 && self.data[byte + 1..].iter().all(|&b| b == 0)
    }
}

/// A run length code of T.4 Tables 2 and 3.
struct Code {
    bit_count: u32,
    bits: u32,
    run: u16,
}

const fn code(text: &str, run: u16) -> Code {
    let text = text.as_bytes();
    let mut bits = 0;
    let mut i = 0;
    while i < text.len() {
        bits = bits << 1 | (text[i] - b'0') as u32;
        i += 1;
    }
    Code {
        bit_count: text.len() as u32,
        bits,
        run,
    }
}

const WHITE: [Code; 91] = [
    code("00110101", 0),
    code("000111", 1),
    code("0111", 2),
    code("1000", 3),
    code("1011", 4),
    code("1100", 5),
    code("1110", 6),
    code("1111", 7),
    code("10011", 8),
    code("10100", 9),
    code("00111", 10),
    code("01000", 11),
    code("001000", 12),
    code("000011", 13),
    code("110100", 14),
    code("110101", 15),
    code("101010", 16),
    code("101011", 17),
    code("0100111", 18),
    code("0001100", 19),
    code("0001000", 20),
    code("0010111", 21),
    code("0000011", 22),
    code("0000100", 23),
    code("0101000", 24),
    code("0101011", 25),
    code("0010011", 26),
    code("0100100", 27),
    code("0011000", 28),
    code("00000010", 29),
    code("00000011", 30),
    code("00011010", 31),
    code("00011011", 32),
    code("00010010", 33),
    code("00010011", 34),
    code("00010100", 35),
    code("00010101", 36),
    code("00010110", 37),
    code("00010111", 38),
    code("00101000", 39),
    code("00101001", 40),
    code("00101010", 41),
    code("00101011", 42),
    code("00101100", 43),
    code("00101101", 44),
    code("00000100", 45),
    code("00000101", 46),
    code("00001010", 47),
    code("00001011", 48),
    code("01010010", 49),
    code("01010011", 50),
    code("01010100", 51),
    code("01010101", 52),
    code("00100100", 53),
    code("00100101", 54),
    code("01011000", 55),
    code("01011001", 56),
    code("01011010", 57),
    code("01011011", 58),
    code("01001010", 59),
    code("01001011", 60),
    code("00110010", 61),
    code("00110011", 62),
    code("00110100", 63),
    code("11011", 64),
    code("10010", 128),
    code("010111", 192),
    code("0110111", 256),
    code("00110110", 320),
    code("00110111", 384),
    code("01100100", 448),
    code("01100101", 512),
    code("01101000", 576),
    code("01100111", 640),
    code("011001100", 704),
    code("011001101", 768),
    code("011010010", 832),
    code("011010011", 896),
    code("011010100", 960),
    code("011010101", 1024),
    code("011010110", 1088),
    code("011010111", 1152),
    code("011011000", 1216),
    code("011011001", 1280),
    code("011011010", 1344),
    code("011011011", 1408),
    code("010011000", 1472),
    code("010011001", 1536),
    code("010011010", 1600),
    code("011000", 1664),
    code("010011011", 1728),
];

const BLACK: [Code; 91] = [
    code("0000110111", 0),
    code("010", 1),
    code("11", 2),
    code("10", 3),
    code("011", 4),
    code("0011", 5),
    code("0010", 6),
    code("00011", 7),
    code("000101", 8),
    code("000100", 9),
    code("0000100", 10),
    code("0000101", 11),
    code("0000111", 12),
    code("00000100", 13),
    code("00000111", 14),
    code("000011000", 15),
    code("0000010111", 16),
    code("0000011000", 17),
    code("0000001000", 18),
    code("00001100111", 19),
    code("00001101000", 20),
    code("00001101100", 21),
    code("00000110111", 22),
    code("00000101000", 23),
    code("00000010111", 24),
    code("00000011000", 25),
    code("000011001010", 26),
    code("000011001011", 27),
    code("000011001100", 28),
    code("000011001101", 29),
    code("000001101000", 30),
    code("000001101001", 31),
    code("000001101010", 32),
    code("000001101011", 33),
    code("000011010010", 34),
    code("000011010011", 35),
    code("000011010100", 36),
    code("000011010101", 37),
    code("000011010110", 38),
    code("000011010111", 39),
    code("000001101100", 40),
    code("000001101101", 41),
    code("000011011010", 42),
    code("000011011011", 43),
    code("000001010100", 44),
    code("000001010101", 45),
    code("000001010110", 46),
    code("000001010111", 47),
    code("000001100100", 48),
    code("000001100101", 49),
    code("000001010010", 50),
    code("000001010011", 51),
    code("000000100100", 52),
    code("000000110111", 53),
    code("000000111000", 54),
    code("000000100111", 55),
    code("000000101000", 56),
    code("000001011000", 57),
    code("000001011001", 58),
    code("000000101011", 59),
    code("000000101100", 60),
    code("000001011010", 61),
    code("000001100110", 62),
    code("000001100111", 63),
    code("0000001111", 64),
    code("000011001000", 128),
    code("000011001001", 192),
    code("000001011011", 256),
    code("000000110011", 320),
    code("000000110100", 384),
    code("000000110101", 448),
    code("0000001101100", 512),
    code("0000001101101", 576),
    code("0000001001010", 640),
    code("0000001001011", 704),
    code("0000001001100", 768),
    code("0000001001101", 832),
    code("0000001110010", 896),
    code("0000001110011", 960),
    code("0000001110100", 1024),
    code("0000001110101", 1088),
    code("0000001110110", 1152),
    code("0000001110111", 1216),
    code("0000001010010", 1280),
    code("0000001010011", 1344),
    code("0000001010100", 1408),
    code("0000001010101", 1472),
    code("0000001011010", 1536),
    code("0000001011011", 1600),
    code("0000001100100", 1664),
    code("0000001100101", 1728),
];

const EXTENDED: [Code; 13] = [
    code("00000001000", 1792),
    code("00000001100", 1856),
    code("00000001101", 1920),
    code("000000010010", 1984),
    code("000000010011", 2048),
    code("000000010100", 2112),
    code("000000010101", 2176),
    code("000000010110", 2240),
    code("000000010111", 2304),
    code("000000011100", 2368),
    code("000000011101", 2432),
    code("000000011110", 2496),
    code("000000011111", 2560),
];

#[cfg(test)]
mod tests {
    use super::{BLACK, EXTENDED, WHITE};

    #[test]
    fn each_run_length_table_is_a_prefix_code() {
        for table in [&WHITE, &BLACK] {
            let codes: Vec<_> = table.iter().chain(&EXTENDED).collect();
            for (i, a) in codes.iter().enumerate() {
                for b in &codes[i + 1..] {
                    let shorter = a.bit_count.min(b.bit_count);
                    assert_ne!(
                        a.bits >> (a.bit_count - shorter),
                        b.bits >> (b.bit_count - shorter),
                        "runs {} and {}",
                        a.run,
                        b.run
                    );
                }
            }
        }
    }
}
