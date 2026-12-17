//! The field of integers modulo p = 2^255 - 19, by section 5.1 of RFC 8032.

const MASK: u64 = (1 << 51) - 1;

const P_MINUS_2: [u8; 32] = exponent(0xeb, 0x7f);
const P_MINUS_5_OVER_8: [u8; 32] = exponent(0xfd, 0x0f);

const fn exponent(low: u8, high: u8) -> [u8; 32] {
    let mut bytes = [0xff; 32];
    bytes[0] = low;
    bytes[31] = high;
    bytes
}

/// Five limbs of 51 bits. Each operation keeps each limb below 2^54, so
/// that a product of two limbs fits in a `u128`.
#[derive(Clone, Copy)]
pub(super) struct Fe([u64; 5]);

impl Fe {
    pub(super) const ZERO: Fe = Fe([0; 5]);
    pub(super) const ONE: Fe = Fe([1, 0, 0, 0, 0]);

    /// 2^((p - 1) / 4), a square root of -1.
    pub(super) const SQRT_MINUS_ONE: Fe = Fe([
        0x61b274a0ea0b0,
        0x0d5a5fc8f189d,
        0x7ef5e9cbd0c60,
        0x78595a6804c9e,
        0x2b8324804fc1d,
    ]);

    pub(super) const fn from_limbs(limbs: [u64; 5]) -> Fe {
        Fe(limbs)
    }

    #[cfg(test)]
    pub(super) const fn small(value: u64) -> Fe {
        Fe([value & MASK, value >> 51, 0, 0, 0])
    }

    /// Ignores bit 255. `Point::decode` reads that bit as the sign of x and
    /// refuses a value at or above p.
    pub(super) fn from_bytes(bytes: &[u8; 32]) -> Fe {
        let mut w = [0u64; 4];
        for (word, chunk) in w.iter_mut().zip(bytes.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*chunk);
        }
        Fe([
            w[0] & MASK,
            (w[0] >> 51 | w[1] << 13) & MASK,
            (w[1] >> 38 | w[2] << 26) & MASK,
            (w[2] >> 25 | w[3] << 39) & MASK,
            (w[3] >> 12) & MASK,
        ])
    }

    #[inline(never)]
    pub(super) fn to_bytes(self) -> [u8; 32] {
        let mut t = self.carry().0;
        let mut q = (t[0] + 19) >> 51;
        for limb in &t[1..] {
            q = (limb + q) >> 51;
        }
        t[0] += 19 * q;
        for i in 0..4 {
            t[i + 1] += t[i] >> 51;
            t[i] &= MASK;
        }
        t[4] &= MASK;
        let words = [
            t[0] | t[1] << 51,
            t[1] >> 13 | t[2] << 38,
            t[2] >> 26 | t[3] << 25,
            t[3] >> 39 | t[4] << 12,
        ];
        let mut bytes = [0u8; 32];
        for (chunk, word) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(words) {
            *chunk = word.to_le_bytes();
        }
        bytes
    }

    fn carry(self) -> Fe {
        let mut t = self.0;
        for i in 0..4 {
            t[i + 1] += t[i] >> 51;
            t[i] &= MASK;
        }
        t[0] += 19 * (t[4] >> 51);
        t[4] &= MASK;
        Fe(t)
    }

    pub(super) fn add(self, other: Fe) -> Fe {
        let mut t = self.0;
        for (limb, o) in t.iter_mut().zip(other.0) {
            *limb += o;
        }
        Fe(t).carry()
    }

    pub(super) fn sub(self, other: Fe) -> Fe {
        let two_p = [(MASK - 18) * 2, MASK * 2, MASK * 2, MASK * 2, MASK * 2];
        let mut t = self.0;
        for ((limb, o), bias) in t.iter_mut().zip(other.0).zip(two_p) {
            *limb = *limb + bias - o;
        }
        Fe(t).carry()
    }

    pub(super) fn neg(self) -> Fe {
        Fe::ZERO.sub(self)
    }

    /// A product of limbs i and j adds to limb i + j. Limb i + j - 5 takes
    /// it times 19, because 2^255 = 19 modulo p.
    #[inline(never)]
    pub(super) fn mul(self, other: Fe) -> Fe {
        let mut c = [0u128; 5];
        for (i, &a) in self.0.iter().enumerate() {
            for (j, &b) in other.0.iter().enumerate() {
                let product = u128::from(a) * u128::from(b);
                c[(i + j) % 5] += if i + j < 5 { product } else { 19 * product };
            }
        }
        let mut t = [0u64; 5];
        let mut carry = 0u128;
        for (limb, wide) in t.iter_mut().zip(c) {
            let sum = wide + carry;
            *limb = sum as u64 & MASK;
            carry = sum >> 51;
        }
        let low = u128::from(t[0]) + 19 * carry;
        t[0] = low as u64 & MASK;
        t[1] += (low >> 51) as u64;
        Fe(t)
    }

    pub(super) fn square(self) -> Fe {
        self.mul(self)
    }

    #[inline(never)]
    fn pow(self, exponent: &[u8; 32]) -> Fe {
        let mut result = Fe::ONE;
        for byte in exponent.iter().rev() {
            for bit in (0..8).rev() {
                result = result.square();
                if (byte >> bit) & 1 == 1 {
                    result = result.mul(self);
                }
            }
        }
        result
    }

    pub(super) fn invert(self) -> Fe {
        self.pow(&P_MINUS_2)
    }

    pub(super) fn pow_p58(self) -> Fe {
        self.pow(&P_MINUS_5_OVER_8)
    }

    pub(super) fn is_zero(self) -> bool {
        self.to_bytes() == [0; 32]
    }

    pub(super) fn is_odd(self) -> bool {
        self.to_bytes()[0] & 1 == 1
    }

    pub(super) fn equals(self, other: Fe) -> bool {
        self.sub(other).is_zero()
    }

    /// Returns `other` when `choice` is 1 and `self` when it is 0, with no
    /// branch on `choice`.
    pub(super) fn select(self, other: Fe, choice: u64) -> Fe {
        let mask = choice.wrapping_neg();
        let mut t = self.0;
        for (limb, o) in t.iter_mut().zip(other.0) {
            *limb ^= mask & (*limb ^ o);
        }
        Fe(t)
    }
}

#[cfg(test)]
mod tests {
    use super::{Fe, exponent};

    fn p_bytes() -> [u8; 32] {
        let mut bytes = [0xff; 32];
        bytes[0] = 0xed;
        bytes[31] = 0x7f;
        bytes
    }

    #[test]
    fn to_bytes_reduces_each_value_at_or_above_p() {
        assert_eq!(Fe::from_bytes(&p_bytes()).to_bytes(), [0; 32]);
        let mut p_plus_one = p_bytes();
        p_plus_one[0] += 1;
        assert_eq!(Fe::from_bytes(&p_plus_one).to_bytes(), Fe::ONE.to_bytes());
        let mut top = [0xff; 32];
        top[31] = 0x7f;
        let mut eighteen = [0u8; 32];
        eighteen[0] = 18;
        assert_eq!(Fe::from_bytes(&top).to_bytes(), eighteen);
    }

    #[test]
    fn the_inverse_and_the_square_root_of_minus_one_hold() {
        let x = Fe::small(121_666);
        assert!(x.mul(x.invert()).equals(Fe::ONE));
        let p_minus_1_over_4 = exponent(0xfb, 0x1f);
        let i = Fe::SQRT_MINUS_ONE;
        assert!(i.equals(Fe::small(2).pow(&p_minus_1_over_4)));
        assert!(i.square().equals(Fe::ONE.neg()));
        assert!(Fe::ZERO.sub(Fe::ONE).add(Fe::ONE).is_zero());
    }

    #[test]
    fn select_takes_the_second_value_only_for_one() {
        let a = Fe::small(5);
        let b = Fe::small(9);
        assert!(a.select(b, 0).equals(a));
        assert!(a.select(b, 1).equals(b));
    }
}
