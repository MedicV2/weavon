use std::fmt;
use std::hint::black_box;

use super::PackError;
use super::field::Fe;
use super::sha512::Sha512Hasher;
use crate::revision::Sha256Digest;

/// The length of a seed, the secret key of RFC 8032, in bytes.
pub const SEED_LEN: usize = 32;
/// The length of a signature, in bytes.
pub const SIGNATURE_LEN: usize = 64;

/// The low part of the group order L = 2^252 + this value.
const L_LOW: u128 = 27_742_317_777_372_353_535_851_937_790_883_648_493;
const L: [u64; 4] = [L_LOW as u64, (L_LOW >> 64) as u64, 0, 1 << 60];

/// d = -121665/121666 of section 5.1.
const D: Fe = Fe::from_limbs([
    0x34dca135978a3,
    0x1a8283b156ebd,
    0x5e7a26001c029,
    0x739c663a03cbb,
    0x52036cee2b6ff,
]);

const D2: Fe = Fe::from_limbs([
    0x69b9426b2f159,
    0x35050762add7a,
    0x3cf44c0038052,
    0x6738cc7407977,
    0x2406d9dc56dff,
]);

/// The base point B of section 5.1, with y = 4/5 and an even x.
const BASE: Point = Point {
    x: Fe::from_limbs([
        0x62d608f25d51a,
        0x412a4b4f6592a,
        0x75b7171a4b31d,
        0x1ff60527118fe,
        0x216936d3cd6e5,
    ]),
    y: Fe::from_limbs([
        0x6666666666658,
        0x4cccccccccccc,
        0x1999999999999,
        0x3333333333333,
        0x6666666666666,
    ]),
    z: Fe::ONE,
    t: Fe::from_limbs([
        0x68ab3a5b7dda3,
        0x00eea2a5eadbb,
        0x2af8df483c27e,
        0x332b375274732,
        0x67875f0fd78b7,
    ]),
};

/// A point in extended coordinates (X, Y, Z, T), with x = X/Z, y = Y/Z
/// and x * y = T/Z.
#[derive(Clone, Copy)]
struct Point {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

impl Point {
    const IDENTITY: Point = Point {
        x: Fe::ZERO,
        y: Fe::ONE,
        z: Fe::ONE,
        t: Fe::ZERO,
    };

    /// Point addition of section 5.1.4.
    #[inline(never)]
    fn add(&self, other: &Point) -> Point {
        let a = self.y.sub(self.x).mul(other.y.sub(other.x));
        let b = self.y.add(self.x).mul(other.y.add(other.x));
        let c = self.t.mul(D2).mul(other.t);
        let d = self.z.add(self.z).mul(other.z);
        let (e, f, g, h) = (b.sub(a), d.sub(c), d.add(c), b.add(a));
        Point {
            x: e.mul(f),
            y: g.mul(h),
            t: e.mul(h),
            z: f.mul(g),
        }
    }

    /// Point doubling of section 5.1.4.
    #[inline(never)]
    fn double(&self) -> Point {
        let a = self.x.square();
        let b = self.y.square();
        let c = self.z.square().add(self.z.square());
        let h = a.add(b);
        let e = h.sub(self.x.add(self.y).square());
        let g = a.sub(b);
        let f = c.add(g);
        Point {
            x: e.mul(f),
            y: g.mul(h),
            t: e.mul(h),
            z: f.mul(g),
        }
    }

    fn select(self, other: Point, choice: u64) -> Point {
        Point {
            x: self.x.select(other.x, choice),
            y: self.y.select(other.y, choice),
            z: self.z.select(other.z, choice),
            t: self.t.select(other.t, choice),
        }
    }

    /// Returns `scalar` times the point, for a little-endian scalar. Each bit
    /// costs one doubling and one addition, so the time does not depend on
    /// the bits of a secret scalar.
    #[inline(never)]
    fn mul(&self, scalar: &[u8; 32]) -> Point {
        let mut result = Point::IDENTITY;
        for byte in scalar.iter().rev() {
            for bit in (0..8).rev() {
                result = result.double();
                let sum = result.add(self);
                result = result.select(sum, u64::from((byte >> bit) & 1));
            }
        }
        result
    }

    /// Encoding of section 5.1.2.
    fn encode(&self) -> [u8; 32] {
        let z_inverse = self.z.invert();
        let mut bytes = self.y.mul(z_inverse).to_bytes();
        bytes[31] |= u8::from(self.x.mul(z_inverse).is_odd()) << 7;
        bytes
    }

    /// Decoding of section 5.1.3. It refuses a y that is not below p, and
    /// a sign bit of 1 for x = 0.
    #[inline(never)]
    fn decode(bytes: &[u8; 32]) -> Option<Point> {
        let mut y_bytes = *bytes;
        let sign = y_bytes[31] >> 7 == 1;
        y_bytes[31] &= 0x7f;
        let y = Fe::from_bytes(&y_bytes);
        if y.to_bytes() != y_bytes {
            return None;
        }
        recover(y, sign)
    }

    fn has_small_order(&self) -> bool {
        let eight = self.double().double().double();
        eight.x.is_zero() && eight.y.equals(eight.z)
    }
}

/// Returns the point with the coordinate `y` and the sign `sign` of x, by
/// steps 2 to 4 of section 5.1.3.
fn recover(y: Fe, sign: bool) -> Option<Point> {
    let y2 = y.square();
    let u = y2.sub(Fe::ONE);
    let v = D.mul(y2).add(Fe::ONE);
    let v3 = v.square().mul(v);
    let v7 = v3.square().mul(v);
    let mut x = u.mul(v3).mul(u.mul(v7).pow_p58());
    let vx2 = v.mul(x.square());
    if vx2.equals(u.neg()) {
        x = x.mul(Fe::SQRT_MINUS_ONE);
    } else if !vx2.equals(u) {
        return None;
    }
    if x.is_zero() && sign {
        return None;
    }
    if x.is_odd() != sign {
        x = x.neg();
    }
    Some(Point {
        x,
        y,
        z: Fe::ONE,
        t: x.mul(y),
    })
}

fn scalar_from_le(bytes: &[u8]) -> [u64; 8] {
    let mut limbs = [0u64; 8];
    for (limb, word) in limbs.iter_mut().zip(bytes.as_chunks::<8>().0) {
        *limb = u64::from_le_bytes(*word);
    }
    limbs
}

fn scalar_to_le(limbs: [u64; 4]) -> [u8; 32] {
    let mut bytes = [0u8; 32];
    for (word, limb) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(limbs) {
        *word = limb.to_le_bytes();
    }
    bytes
}

fn is_canonical_scalar(bytes: &[u8; 32]) -> bool {
    let limbs = scalar_from_le(bytes);
    for i in (0..4).rev() {
        if limbs[i] != L[i] {
            return limbs[i] < L[i];
        }
    }
    false
}

/// Returns the wide value modulo L, one bit at a time from the top bit,
/// with no branch on the bits.
fn reduce(wide: [u64; 8]) -> [u64; 4] {
    let mut r = [0u64; 4];
    for limb in wide.iter().rev() {
        for bit in (0..64).rev() {
            let mut carry = (limb >> bit) & 1;
            for word in &mut r {
                let next = *word >> 63;
                *word = (*word << 1) | carry;
                carry = next;
            }
            let mut diff = [0u64; 4];
            let mut borrow = 0u64;
            for i in 0..4 {
                let (d1, b1) = r[i].overflowing_sub(L[i]);
                let (d2, b2) = d1.overflowing_sub(borrow);
                diff[i] = d2;
                borrow = u64::from(b1 | b2);
            }
            let keep = borrow.wrapping_neg();
            for (word, d) in r.iter_mut().zip(diff) {
                *word = (*word & keep) | (d & !keep);
            }
        }
    }
    r
}

fn mul_add(k: [u64; 4], a: [u64; 4], r: [u64; 4]) -> [u64; 4] {
    let mut wide = [0u128; 8];
    for i in 0..4 {
        for j in 0..4 {
            let product = u128::from(k[i]) * u128::from(a[j]);
            wide[i + j] += product & u128::from(u64::MAX);
            wide[i + j + 1] += product >> 64;
        }
    }
    for (slot, limb) in wide.iter_mut().zip(r) {
        *slot += u128::from(limb);
    }
    let mut limbs = [0u64; 8];
    let mut carry = 0u128;
    for (limb, slot) in limbs.iter_mut().zip(wide) {
        let sum = slot + carry;
        *limb = sum as u64;
        carry = sum >> 64;
    }
    reduce(limbs)
}

fn first_four(limbs: [u64; 8]) -> [u64; 4] {
    [limbs[0], limbs[1], limbs[2], limbs[3]]
}

fn scalar_of(mut hasher: Sha512Hasher, parts: &[&[u8]]) -> [u64; 4] {
    for part in parts {
        hasher.update(part);
    }
    let mut hash = hasher.finish();
    let mut wide = scalar_from_le(&hash);
    let scalar = reduce(wide);
    hash.fill(0);
    wide.fill(0);
    black_box((&hash, &wide));
    scalar
}

/// Returns k of sections 5.1.6 and 5.1.7, the SHA-512 of R, A and the
/// message, modulo L.
fn challenge(r: &[u8; 32], public: &[u8; 32], parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha512Hasher::new();
    hasher.update(r);
    hasher.update(public);
    scalar_to_le(scalar_of(hasher, parts))
}

/// Compares with no early exit, so the time does not depend on where the
/// bytes differ.
fn same_bytes(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// An Ed25519 public key, the encoding of a point.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    /// Returns the key with the encoding `bytes`. [`PublicKey::verify`]
    /// refuses each signature of a key that is not a valid point or is a
    /// point of small order.
    pub const fn from_bytes(bytes: [u8; 32]) -> PublicKey {
        PublicKey(bytes)
    }

    /// Returns the key of 64 lowercase hexadecimal digits, the form of
    /// `index.json`, or `None` for each other text.
    pub fn from_hex(text: &str) -> Option<PublicKey> {
        let digits: Sha256Digest = text.parse().ok()?;
        Some(PublicKey(*digits.as_bytes()))
    }

    /// Returns `true` when the key is a point of the curve that is not of
    /// small order. [`PublicKey::verify`] refuses each signature of a key
    /// for which this method returns `false`, so check a key from outside
    /// the binary with this method when it is read.
    pub fn is_valid(&self) -> bool {
        Point::decode(&self.0).is_some_and(|point| !point.has_small_order())
    }

    /// Returns the encoding.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Checks `signature` of `message`.
    ///
    /// # Errors
    ///
    /// [`PackError::BadSignature`] by the rules of [`PublicKey::verify_with_domain`].
    pub fn verify(&self, message: &[u8], signature: &Signature) -> Result<(), PackError> {
        self.verify_parts(&[message], signature)
    }

    /// Checks `signature` of the message `domain` followed by `message`,
    /// for example [`PACK_DOMAIN`](super::PACK_DOMAIN) and a manifest.
    ///
    /// The check refuses S at or above the group order L, a key or an R
    /// that does not decode, an encoding of y at or above p, a sign bit
    /// of 1 for x = 0, and a key or an R of small order. Then it accepts
    /// only when \[S\]B = R + \[k\]A.
    ///
    /// # Errors
    ///
    /// [`PackError::BadSignature`] when a check fails.
    pub fn verify_with_domain(
        &self,
        domain: &[u8],
        message: &[u8],
        signature: &Signature,
    ) -> Result<(), PackError> {
        self.verify_parts(&[domain, message], signature)
    }

    fn verify_parts(&self, parts: &[&[u8]], signature: &Signature) -> Result<(), PackError> {
        let (r_bytes, s_bytes) = signature.halves();
        if !is_canonical_scalar(&s_bytes) {
            return Err(PackError::BadSignature);
        }
        let (Some(a), Some(r)) = (Point::decode(&self.0), Point::decode(&r_bytes)) else {
            return Err(PackError::BadSignature);
        };
        if a.has_small_order() || r.has_small_order() {
            return Err(PackError::BadSignature);
        }
        let k = challenge(&r_bytes, &self.0, parts);
        let left = BASE.mul(&s_bytes).encode();
        let right = r.add(&a.mul(&k)).encode();
        if same_bytes(&left, &right) {
            Ok(())
        } else {
            Err(PackError::BadSignature)
        }
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({self})")
    }
}

/// An Ed25519 signature, the encoding of R followed by the scalar S.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Signature([u8; SIGNATURE_LEN]);

impl Signature {
    /// Returns the signature with the bytes `bytes`.
    pub const fn from_bytes(bytes: [u8; SIGNATURE_LEN]) -> Signature {
        Signature(bytes)
    }

    /// Returns the signature of a slice of exactly [`SIGNATURE_LEN`] bytes.
    pub fn from_slice(bytes: &[u8]) -> Option<Signature> {
        bytes.try_into().ok().map(Signature)
    }

    /// Returns the bytes.
    pub const fn to_bytes(&self) -> [u8; SIGNATURE_LEN] {
        self.0
    }

    fn halves(&self) -> ([u8; 32], [u8; 32]) {
        let mut r = [0u8; 32];
        let mut s = [0u8; 32];
        r.copy_from_slice(&self.0[..32]);
        s.copy_from_slice(&self.0[32..]);
        (r, s)
    }
}

impl fmt::Debug for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Signature(")?;
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))?;
        f.write_str(")")
    }
}

/// An Ed25519 signing key, made from a seed of [`SEED_LEN`] bytes.
///
/// Signing is deterministic, by section 5.1.6, so it needs no random
/// numbers. The key overwrites its secret bytes when it drops, and its
/// [`Debug`](fmt::Debug) form shows only the public key.
pub struct SigningKey {
    scalar: [u8; 32],
    prefix: [u8; 32],
    public: PublicKey,
}

impl SigningKey {
    /// Returns the key of `seed`, by section 5.1.5.
    pub fn from_seed(mut seed: [u8; SEED_LEN]) -> SigningKey {
        let mut hasher = Sha512Hasher::new();
        hasher.update(&seed);
        seed.fill(0);
        black_box(&seed);
        let mut hash = hasher.finish();
        let mut scalar = [0u8; 32];
        let mut prefix = [0u8; 32];
        scalar.copy_from_slice(&hash[..32]);
        prefix.copy_from_slice(&hash[32..]);
        hash.fill(0);
        black_box(&hash);
        scalar[0] &= 248;
        scalar[31] &= 127;
        scalar[31] |= 64;
        let public = PublicKey(BASE.mul(&scalar).encode());
        SigningKey {
            scalar,
            prefix,
            public,
        }
    }

    /// Returns the public key.
    pub fn public_key(&self) -> PublicKey {
        self.public
    }

    /// Returns the signature of `message`, by section 5.1.6.
    pub fn sign(&self, message: &[u8]) -> Signature {
        self.sign_parts(&[message])
    }

    /// Returns the signature of the message `domain` followed by `message`.
    pub fn sign_with_domain(&self, domain: &[u8], message: &[u8]) -> Signature {
        self.sign_parts(&[domain, message])
    }

    fn sign_parts(&self, parts: &[&[u8]]) -> Signature {
        let mut nonce = Sha512Hasher::new();
        nonce.update(&self.prefix);
        let mut r = scalar_of(nonce, parts);
        let mut r_le = scalar_to_le(r);
        let r_bytes = BASE.mul(&r_le).encode();
        let k = first_four(scalar_from_le(&challenge(&r_bytes, &self.public.0, parts)));
        let mut a_wide = scalar_from_le(&self.scalar);
        let mut a = first_four(a_wide);
        let s = mul_add(k, a, r);
        r.fill(0);
        r_le.fill(0);
        a_wide.fill(0);
        a.fill(0);
        black_box((&r, &r_le, &a_wide, &a));
        let mut bytes = [0u8; SIGNATURE_LEN];
        bytes[..32].copy_from_slice(&r_bytes);
        bytes[32..].copy_from_slice(&scalar_to_le(s));
        Signature(bytes)
    }
}

impl Drop for SigningKey {
    fn drop(&mut self) {
        self.scalar.fill(0);
        self.prefix.fill(0);
        black_box(&self.scalar);
        black_box(&self.prefix);
    }
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningKey")
            .field("public", &self.public)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
pub(super) mod testing {
    use super::{
        BASE, L, Point, Signature, SigningKey, challenge, first_four, mul_add, scalar_from_le,
        scalar_to_le,
    };

    pub(in crate::pack) fn decodes(bytes: &[u8; 32]) -> bool {
        Point::decode(bytes).is_some()
    }

    pub(in crate::pack) fn decodes_to_small_order(bytes: &[u8; 32]) -> bool {
        Point::decode(bytes).is_some_and(|point| point.has_small_order())
    }

    pub(in crate::pack) fn group_order() -> [u8; 32] {
        scalar_to_le(L)
    }

    pub(in crate::pack) fn equation_holds(
        public: &[u8; 32],
        message: &[u8],
        signature: &Signature,
    ) -> bool {
        let (r_bytes, s_bytes) = signature.halves();
        let (Some(a), Some(r)) = (Point::decode(public), Point::decode(&r_bytes)) else {
            return false;
        };
        let k = challenge(&r_bytes, public, &[message]);
        BASE.mul(&s_bytes).encode() == r.add(&a.mul(&k)).encode()
    }

    pub(in crate::pack) fn identity_r_signature(key: &SigningKey, message: &[u8]) -> Signature {
        let r_bytes = Point::IDENTITY.encode();
        let k = first_four(scalar_from_le(&challenge(
            &r_bytes,
            &key.public.0,
            &[message],
        )));
        let s = mul_add(k, first_four(scalar_from_le(&key.scalar)), [0; 4]);
        let mut bytes = [0u8; 64];
        bytes[..32].copy_from_slice(&r_bytes);
        bytes[32..].copy_from_slice(&scalar_to_le(s));
        Signature::from_bytes(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::{BASE, D, D2, Fe, L, recover, scalar_to_le};

    #[test]
    fn the_curve_constants_follow_their_definitions_in_section_5_1() {
        let d = Fe::small(121_665).neg().mul(Fe::small(121_666).invert());
        assert!(D.equals(d));
        assert!(D2.equals(d.add(d)));
        assert!(Fe::SQRT_MINUS_ONE.square().equals(Fe::ONE.neg()));

        let base_y = Fe::small(4).mul(Fe::small(5).invert());
        let recovered = recover(base_y, false).unwrap();
        assert!(BASE.y.equals(base_y));
        assert!(BASE.x.equals(recovered.x));
        assert!(BASE.z.equals(Fe::ONE));
        assert!(BASE.t.equals(BASE.x.mul(BASE.y)));
        let (x2, y2) = (BASE.x.square(), BASE.y.square());
        assert!(y2.sub(x2).equals(Fe::ONE.add(d.mul(x2).mul(y2))));

        assert!(!BASE.has_small_order());
        let l_base = BASE.mul(&scalar_to_le(L));
        assert!(l_base.x.is_zero() && l_base.y.equals(l_base.z));
    }
}
