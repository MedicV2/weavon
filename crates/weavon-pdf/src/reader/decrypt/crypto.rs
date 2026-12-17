//! The ciphers of the standard security handler. They are RC4, and AES-128
//! and AES-256 (FIPS 197) in CBC mode.

/// The AES S-box (FIPS 197, 5.1.1).
const SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

/// An RC4 key stream. `apply` continues the stream where it stopped.
pub(super) struct Rc4 {
    state: [u8; 256],
    i: u8,
    j: u8,
}

impl Rc4 {
    pub(super) fn new(key: &[u8], round: u8) -> Self {
        let mut state: [u8; 256] = std::array::from_fn(|index| index as u8);
        let mut j = 0u8;
        for (i, &byte) in (0..256).zip(key.iter().cycle()) {
            j = j.wrapping_add(state[i]).wrapping_add(byte ^ round);
            state.swap(i, usize::from(j));
        }
        Self { state, i: 0, j: 0 }
    }

    pub(super) fn apply(&mut self, data: &mut [u8]) {
        let Self { state, i, j } = self;
        for byte in data {
            *i = i.wrapping_add(1);
            *j = j.wrapping_add(state[usize::from(*i)]);
            state.swap(usize::from(*i), usize::from(*j));
            *byte ^=
                state[usize::from(state[usize::from(*i)].wrapping_add(state[usize::from(*j)]))];
        }
    }
}

pub(super) enum Decryption {
    Rc4(Rc4),
    Aes(Aes, [u8; 16]),
}

impl Decryption {
    pub(super) fn apply(&mut self, data: &mut [u8]) {
        match self {
            Self::Rc4(rc4) => rc4.apply(data),
            Self::Aes(aes, chain) => aes.cbc_decrypt(chain, data.as_chunks_mut().0),
        }
    }
}

/// Multiplies by x in GF(2^8) (FIPS 197, 4.2.1).
fn xtime(byte: u8) -> u8 {
    (byte << 1) ^ if byte & 0x80 == 0 { 0 } else { 0x1b }
}

fn mix_columns(block: &mut [u8; 16]) {
    for column in block.as_chunks_mut::<4>().0 {
        let [a, b, c, d] = *column;
        let all = a ^ b ^ c ^ d;
        *column = [
            a ^ all ^ xtime(a ^ b),
            b ^ all ^ xtime(b ^ c),
            c ^ all ^ xtime(c ^ d),
            d ^ all ^ xtime(d ^ a),
        ];
    }
}

/// Multiplies each column by the polynomial 4x^2 + 5. The inverse of
/// `mix_columns` is this product, then `mix_columns`.
fn multiply_by_4x2_plus_5(block: &mut [u8; 16]) {
    for column in block.as_chunks_mut::<4>().0 {
        let even = xtime(xtime(column[0] ^ column[2]));
        let odd = xtime(xtime(column[1] ^ column[3]));
        column[0] ^= even;
        column[1] ^= odd;
        column[2] ^= even;
        column[3] ^= odd;
    }
}

/// Returns the index of the byte that the ShiftRows step of FIPS 197, 5.1.2,
/// moves to `index`.
fn shifted(index: usize) -> usize {
    let (column, row) = (index / 4, index % 4);
    row + 4 * ((column + row) % 4)
}

fn shift_rows(block: &mut [u8; 16]) {
    let old = *block;
    for (index, byte) in block.iter_mut().enumerate() {
        *byte = old[shifted(index)];
    }
}

fn inv_shift_rows(block: &mut [u8; 16]) {
    let old = *block;
    for (index, &byte) in old.iter().enumerate() {
        block[shifted(index)] = byte;
    }
}

fn add_round_key(block: &mut [u8; 16], key: &[u8; 16]) {
    for (byte, key) in block.iter_mut().zip(key) {
        *byte ^= key;
    }
}

/// The number of rounds of AES-128 and of AES-256 (FIPS 197, 5).
#[derive(Clone, Copy)]
enum Rounds {
    Aes128 = 10,
    Aes256 = 14,
}

/// An AES-128 or AES-256 key schedule (FIPS 197, 5.2).
pub(super) struct Aes {
    round_keys: [[u8; 16]; 15],
    rounds: Rounds,
}

impl Aes {
    pub(super) fn new(key: &[u8]) -> Self {
        let rounds = if key.len() == 32 {
            Rounds::Aes256
        } else {
            Rounds::Aes128
        };
        let length = rounds as usize - 6;
        let mut round_keys = [[0u8; 16]; 15];
        let words = round_keys.as_flattened_mut().as_chunks_mut::<4>().0;
        for (word, part) in words.iter_mut().zip(key.as_chunks().0) {
            *word = *part;
        }
        let mut round_constant = 1u8;
        for i in length..words.len() {
            let mut word = words[i - 1];
            let first = i % length == 0;
            if first {
                word.rotate_left(1);
            }
            if first || (length > 6 && i % length == 4) {
                word = word.map(|byte| SBOX[usize::from(byte)]);
            }
            if first {
                word[0] ^= round_constant;
                round_constant = xtime(round_constant);
            }
            for (byte, earlier) in word.iter_mut().zip(words[i - length]) {
                *byte ^= earlier;
            }
            words[i] = word;
        }
        Self { round_keys, rounds }
    }

    /// Encrypts one block (FIPS 197, 5.1).
    fn encrypt(&self, block: &mut [u8; 16]) {
        let rounds = self.rounds as usize;
        for round in 0..rounds {
            add_round_key(block, &self.round_keys[round]);
            for byte in block.iter_mut() {
                *byte = SBOX[usize::from(*byte)];
            }
            shift_rows(block);
            if round + 1 < rounds {
                mix_columns(block);
            }
        }
        add_round_key(block, &self.round_keys[rounds]);
    }

    /// Decrypts one block (FIPS 197, 5.3).
    fn decrypt(&self, block: &mut [u8; 16], inverse_sbox: &[u8; 256]) {
        let rounds = self.rounds as usize;
        add_round_key(block, &self.round_keys[rounds]);
        for round in (0..rounds).rev() {
            inv_shift_rows(block);
            for byte in block.iter_mut() {
                *byte = inverse_sbox[usize::from(*byte)];
            }
            add_round_key(block, &self.round_keys[round]);
            if round > 0 {
                multiply_by_4x2_plus_5(block);
                mix_columns(block);
            }
        }
    }

    pub(super) fn cbc_encrypt(&self, chain: &mut [u8; 16], blocks: &mut [[u8; 16]]) {
        for block in blocks {
            add_round_key(block, chain);
            self.encrypt(block);
            *chain = *block;
        }
    }

    /// Decrypts `blocks` in CBC mode in place. `chain` is the initialization
    /// vector, and then the last cipher block, so that the next call
    /// continues the chain.
    pub(super) fn cbc_decrypt(&self, chain: &mut [u8; 16], blocks: &mut [[u8; 16]]) {
        let mut inverse_sbox = [0u8; 256];
        for (index, &byte) in SBOX.iter().enumerate() {
            inverse_sbox[usize::from(byte)] = index as u8;
        }
        for block in blocks {
            let cipher = *block;
            self.decrypt(block, &inverse_sbox);
            add_round_key(block, chain);
            *chain = cipher;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Aes, Rc4};

    fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = data.to_vec();
        Rc4::new(key, 0).apply(&mut out);
        out
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn unhex<const N: usize>(text: &str) -> [u8; N] {
        std::array::from_fn(|at| u8::from_str_radix(&text[2 * at..2 * at + 2], 16).unwrap())
    }

    #[test]
    fn rc4_gives_the_rfc_6229_key_streams() {
        let zeros = [0u8; 16];
        assert_eq!(
            hex(&rc4(&unhex::<5>("0102030405"), &zeros)),
            "b2396305f03dc027ccc3524a0a1118a8"
        );
        assert_eq!(
            hex(&rc4(
                &unhex::<16>("0102030405060708090a0b0c0d0e0f10"),
                &zeros
            )),
            "9ac7cc9a609d1ef7b2932899cde41b97"
        );
        let mut secret = *b"Plaintext";
        let mut stream = Rc4::new(b"Key", 0);
        let (head, tail) = secret.split_at_mut(4);
        stream.apply(head);
        stream.apply(tail);
        assert_eq!(hex(&secret), "bbf316e8d940af0ad3");
        assert_eq!(rc4(b"Key", &secret), b"Plaintext");
    }

    /// The examples of FIPS 197, Appendices B and C.
    const FIPS_197: [(&str, &str, &str); 3] = [
        (
            "000102030405060708090a0b0c0d0e0f",
            "00112233445566778899aabbccddeeff",
            "69c4e0d86a7b0430d8cdb78070b4c55a",
        ),
        (
            "2b7e151628aed2a6abf7158809cf4f3c",
            "3243f6a8885a308d313198a2e0370734",
            "3925841d02dc09fbdc118597196a0b32",
        ),
        (
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            "00112233445566778899aabbccddeeff",
            "8ea2b7ca516745bfeafc49904b496089",
        ),
    ];

    fn aes(key: &str) -> Aes {
        match key.len() {
            32 => Aes::new(&unhex::<16>(key)),
            _ => Aes::new(&unhex::<32>(key)),
        }
    }

    #[test]
    fn aes_encrypts_and_decrypts_the_fips_197_examples() {
        for (key, plain, cipher) in FIPS_197 {
            let aes = aes(key);
            let mut block = [unhex(plain)];
            aes.cbc_encrypt(&mut [0; 16], &mut block);
            assert_eq!(hex(&block[0]), cipher, "{key}");
            aes.cbc_decrypt(&mut [0; 16], &mut block);
            assert_eq!(hex(&block[0]), plain, "{key}");
        }
    }

    /// The CBC examples of NIST SP 800-38A, F.2.1 and F.2.5.
    #[test]
    fn aes_cbc_gives_the_sp_800_38a_examples() {
        let plain: [u8; 64] = unhex(
            "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51\
             30c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710",
        );
        for (key, cipher) in [
            (
                "2b7e151628aed2a6abf7158809cf4f3c",
                "7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2\
                 73bed6b8e3c1743b7116e69e222295163ff1caa1681fac09120eca307586e1a7",
            ),
            (
                "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
                "f58c4c04d6e5f1ba779eabfb5f7bfbd69cfc4e967edb808d679f777bc6702c7d\
                 39f23369a9d9bacfa530e26304231461b2eb05e2c39be9fcda6c19078c6a9d1b",
            ),
        ] {
            let aes = aes(key);
            let iv = unhex("000102030405060708090a0b0c0d0e0f");
            let mut data = plain;
            aes.cbc_encrypt(&mut iv.clone(), data.as_chunks_mut().0);
            assert_eq!(hex(&data), cipher, "{key}");
            let (first, second) = data.as_chunks_mut().0.split_at_mut(1);
            let mut chain = iv;
            aes.cbc_decrypt(&mut chain, first);
            aes.cbc_decrypt(&mut chain, second);
            assert_eq!(data, plain, "{key}");
        }
    }
}
