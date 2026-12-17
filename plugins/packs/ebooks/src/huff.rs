use weavon_plugin_sdk::Failure;

use crate::palm::{be_u16, be_u32};
use crate::{MAX_DEPTH, MAX_DICTIONARY_BYTES};

const HUFF: &[u8; 8] = b"HUFF\0\0\0\x18";
const CDIC: &[u8; 8] = b"CDIC\0\0\0\x10";
const CDIC_HEADER: usize = 16;
const MAX_PHRASE_BITS: u32 = 16;
const PHRASE_ENTRY_BYTES: usize = 16;

#[derive(Debug, Clone, Copy, Default)]
struct Lookup {
    length: u32,
    is_final: bool,
    max_code: u64,
}

#[derive(Debug, Clone)]
enum Phrase {
    Packed(Vec<u8>),
    Plain(Vec<u8>),
    Busy,
}

pub(crate) struct Huffman {
    lookup: [Lookup; 256],
    min_code: [u64; 33],
    max_code: [u64; 33],
    phrases: Vec<Phrase>,
    dictionary_bytes: usize,
}

fn shifted(value: u32, length: u32) -> u64 {
    u64::from(value) << (32 - length)
}

impl Huffman {
    pub(crate) fn new(huff: &[u8]) -> Result<Self, Failure> {
        if !huff.starts_with(HUFF) {
            return Err(Failure::Malformed);
        }
        let table = |at: usize| be_u32(huff, at).map(|at| at as usize);
        let (first, second) = (table(8), table(12));
        let (Some(first), Some(second)) = (first, second) else {
            return Err(Failure::Malformed);
        };
        let mut lookup = [Lookup::default(); 256];
        for (index, entry) in lookup.iter_mut().enumerate() {
            let value = be_u32(huff, first + 4 * index).ok_or(Failure::Malformed)?;
            let length = value & 0x1F;
            if length == 0 {
                return Err(Failure::Malformed);
            }
            *entry = Lookup {
                length,
                is_final: value & 0x80 != 0,
                max_code: shifted((value >> 8) + 1, length) - 1,
            };
        }
        let mut min_code = [0; 33];
        let mut max_code = [0; 33];
        for length in 1..=32u32 {
            let at = second + 8 * (length as usize - 1);
            let low = be_u32(huff, at).ok_or(Failure::Malformed)?;
            let high = be_u32(huff, at + 4).ok_or(Failure::Malformed)?;
            min_code[length as usize] = shifted(low, length);
            max_code[length as usize] = shifted(high, length) + (1 << (32 - length)) - 1;
        }
        Ok(Huffman {
            lookup,
            min_code,
            max_code,
            phrases: Vec::new(),
            dictionary_bytes: 0,
        })
    }

    fn charge(&mut self, bytes: usize) -> Result<(), Failure> {
        self.dictionary_bytes = self
            .dictionary_bytes
            .checked_add(bytes)
            .filter(|total| *total <= MAX_DICTIONARY_BYTES)
            .ok_or(Failure::Limit)?;
        Ok(())
    }

    pub(crate) fn read_cdic(&mut self, cdic: &[u8]) -> Result<(), Failure> {
        if !cdic.starts_with(CDIC) {
            return Err(Failure::Malformed);
        }
        let total = be_u32(cdic, 8).ok_or(Failure::Malformed)? as usize;
        let bits = be_u32(cdic, 12).ok_or(Failure::Malformed)?;
        if bits > MAX_PHRASE_BITS {
            return Err(Failure::Malformed);
        }
        let count = (1usize << bits).min(total.saturating_sub(self.phrases.len()));
        for number in 0..count {
            let offset = be_u16(cdic, CDIC_HEADER + 2 * number).ok_or(Failure::Malformed)?;
            let at = CDIC_HEADER + usize::from(offset);
            let header = be_u16(cdic, at).ok_or(Failure::Malformed)?;
            let len = usize::from(header & 0x7FFF);
            let bytes = cdic.get(at + 2..at + 2 + len).ok_or(Failure::Malformed)?;
            self.charge(PHRASE_ENTRY_BYTES + len)?;
            self.phrases.push(if header & 0x8000 != 0 {
                Phrase::Plain(bytes.to_vec())
            } else {
                Phrase::Packed(bytes.to_vec())
            });
        }
        Ok(())
    }

    pub(crate) fn unpack(&mut self, data: &[u8], cap: usize) -> Result<Vec<u8>, Failure> {
        let mut out = Vec::new();
        self.unpack_into(data, cap, 0, &mut out)?;
        Ok(out)
    }

    fn unpack_into(
        &mut self,
        data: &[u8],
        cap: usize,
        depth: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), Failure> {
        if depth > MAX_DEPTH {
            return Err(Failure::Limit);
        }
        let window = |at: usize| {
            let mut bytes = [0; 8];
            for (index, byte) in bytes.iter_mut().enumerate() {
                *byte = data.get(at + index).copied().unwrap_or_default();
            }
            u64::from_be_bytes(bytes)
        };
        let mut bits_left = data.len() as i64 * 8;
        let mut at = 0;
        let mut x = window(at);
        let mut n: i64 = 32;
        loop {
            if n <= 0 {
                at += 4;
                x = window(at);
                n += 32;
            }
            let code = (x >> n) & 0xFFFF_FFFF;
            let entry = self.lookup[(code >> 24) as usize];
            let mut length = entry.length;
            let mut max_code = entry.max_code;
            if !entry.is_final {
                while code < self.min_code[length as usize] {
                    length += 1;
                    if length > 32 {
                        return Err(Failure::Malformed);
                    }
                }
                max_code = self.max_code[length as usize];
            }
            n -= i64::from(length);
            bits_left -= i64::from(length);
            if bits_left < 0 {
                return Ok(());
            }
            let index = max_code.checked_sub(code).ok_or(Failure::Malformed)? >> (32 - length);
            let index = usize::try_from(index).map_err(|_| Failure::Malformed)?;
            self.phrase(index, cap, depth, out)?;
        }
    }

    fn phrase(
        &mut self,
        index: usize,
        cap: usize,
        depth: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), Failure> {
        let slot = self.phrases.get_mut(index).ok_or(Failure::Malformed)?;
        let plain = match std::mem::replace(slot, Phrase::Busy) {
            Phrase::Plain(bytes) => bytes,
            Phrase::Busy => return Err(Failure::Malformed),
            Phrase::Packed(packed) => {
                let mut bytes = Vec::new();
                self.unpack_into(&packed, cap, depth + 1, &mut bytes)?;
                bytes
            }
        };
        if depth > 0 {
            self.charge(plain.len())?;
        }
        out.extend_from_slice(&plain);
        if let Some(slot) = self.phrases.get_mut(index) {
            *slot = Phrase::Plain(plain);
        }
        if out.len() > cap {
            return Err(Failure::Malformed);
        }
        Ok(())
    }
}
