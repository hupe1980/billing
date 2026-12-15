//! A 256-bit unsigned integer: the products of cancelled `Decimal` mantissas
//! and the long division that reduces them. Also compares products
//! near the edge of the decimal range for [`crate::exact::mul`].

use core::cmp::Ordering;

/// Little-endian 64-bit limbs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct U256([u64; 4]);

impl U256 {
    pub(crate) const ZERO: Self = Self([0; 4]);

    #[allow(clippy::cast_possible_truncation)]
    pub(crate) const fn from_u128(v: u128) -> Self {
        Self([v as u64, (v >> 64) as u64, 0, 0])
    }

    /// The value, if it fits `u128`.
    pub(crate) const fn to_u128(self) -> Option<u128> {
        if self.0[2] != 0 || self.0[3] != 0 {
            return None;
        }
        Some((self.0[1] as u128) << 64 | self.0[0] as u128)
    }

    pub(crate) const fn is_zero(self) -> bool {
        self.0[0] == 0 && self.0[1] == 0 && self.0[2] == 0 && self.0[3] == 0
    }

    pub(crate) const fn is_odd(self) -> bool {
        self.0[0] & 1 == 1
    }

    /// `self × rhs`, `None` past 256 bits. The one multiplication: a factor
    /// is a `Decimal` mantissa (< 2^96) or a power of ten (≤ 10^38).
    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn checked_mul(self, rhs: u128) -> Option<Self> {
        let rhs = [rhs as u64, (rhs >> 64) as u64];
        let mut out = [0u64; 6];
        for (i, &a) in self.0.iter().enumerate() {
            let mut carry = 0u128;
            for (j, &b) in rhs.iter().enumerate() {
                let t = u128::from(a) * u128::from(b) + u128::from(out[i + j]) + carry;
                out[i + j] = t as u64;
                carry = t >> 64;
            }
            out[i + 2] = carry as u64;
        }
        if out[4] != 0 || out[5] != 0 {
            return None;
        }
        Some(Self([out[0], out[1], out[2], out[3]]))
    }

    /// `self × 10^n`, `None` past 256 bits.
    pub(crate) fn checked_mul_pow10(mut self, n: u32) -> Option<Self> {
        // 10^19 is the largest power of ten in a `u64` limb; n ≤ 77 here.
        let mut left = n;
        while left > 0 {
            let k = left.min(19);
            self = self.checked_mul(u128::from(10u64.pow(k)))?;
            left -= k;
        }
        Some(self)
    }

    /// `10^n`, `None` past 256 bits (`n > 77`).
    pub(crate) fn pow10(n: u32) -> Option<Self> {
        Self::from_u128(1).checked_mul_pow10(n)
    }

    /// `self + rhs`, `None` past 256 bits.
    pub(crate) fn checked_add(self, rhs: Self) -> Option<Self> {
        let mut out = [0u64; 4];
        let mut carry = false;
        for (i, slot) in out.iter_mut().enumerate() {
            let (s, c1) = self.0[i].overflowing_add(rhs.0[i]);
            let (s, c2) = s.overflowing_add(u64::from(carry));
            *slot = s;
            carry = c1 || c2;
        }
        (!carry).then_some(Self(out))
    }

    fn sub(self, rhs: Self) -> Self {
        let mut out = [0u64; 4];
        let mut borrow = false;
        for (i, slot) in out.iter_mut().enumerate() {
            let (d, b1) = self.0[i].overflowing_sub(rhs.0[i]);
            let (d, b2) = d.overflowing_sub(u64::from(borrow));
            *slot = d;
            borrow = b1 || b2;
        }
        Self(out)
    }

    fn shl1_with(self, bit: bool) -> Self {
        let mut out = [0u64; 4];
        let mut carry = u64::from(bit);
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = (self.0[i] << 1) | carry;
            carry = self.0[i] >> 63;
        }
        Self(out)
    }

    fn bit(self, i: usize) -> bool {
        self.0[i / 64] >> (i % 64) & 1 == 1
    }

    /// `(self / d, self % d)`; `d > 0`.
    #[inline]
    pub(crate) fn div_rem(self, d: Self) -> (Self, Self) {
        debug_assert!(!d.is_zero());
        match (self.to_u128(), d.to_u128()) {
            (Some(n), Some(d)) => (Self::from_u128(n / d), Self::from_u128(n % d)),
            _ => self.div_rem_long(d),
        }
    }

    /// Shift-and-subtract over the dividend's significant bits.
    #[cold]
    #[inline(never)]
    fn div_rem_long(self, d: Self) -> (Self, Self) {
        let (mut q, mut r) = (Self::ZERO, Self::ZERO);
        for i in (0..self.bits()).rev() {
            r = r.shl1_with(self.bit(i));
            q = q.shl1_with(false);
            if r >= d {
                r = r.sub(d);
                q.0[0] |= 1;
            }
        }
        (q, r)
    }

    /// The number of significant bits.
    pub(crate) fn bits(self) -> usize {
        (0..4)
            .rev()
            .find(|&i| self.0[i] != 0)
            .map_or(0, |i| 64 * i + 64 - self.0[i].leading_zeros() as usize)
    }

    /// `(⌊10·self / d⌋, 10·self mod d)` for `self < d`, without forming
    /// `10·self`: ten modular additions, so any `d` below 2^256 works.
    pub(crate) fn next_digit(self, d: Self) -> (u8, Self) {
        let (mut digit, mut acc) = (0u8, Self::ZERO);
        for _ in 0..10 {
            let gap = acc.rest_of(d); // d − acc > 0
            if self >= gap {
                acc = gap.rest_of(self); // acc + self − d
                digit += 1;
            } else {
                acc = acc.add_below(self);
            }
        }
        (digit, acc)
    }

    /// `self + rhs` where the sum is known to fit.
    fn add_below(self, rhs: Self) -> Self {
        self.checked_add(rhs).unwrap_or(self)
    }

    /// `d − self` for `self ≤ d`.
    pub(crate) fn rest_of(self, d: Self) -> Self {
        d.sub(self)
    }
}

impl PartialOrd for U256 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for U256 {
    fn cmp(&self, other: &Self) -> Ordering {
        let mut i = 4;
        while i > 0 {
            i -= 1;
            if self.0[i] != other.0[i] {
                return self.0[i].cmp(&other.0[i]);
            }
        }
        Ordering::Equal
    }
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)]
mod tests {
    use super::*;
    // Older proptest releases (the declared floor) call `format!` unqualified
    // in their assertion macros; newer ones do not, hence the allow.
    #[allow(unused_imports)]
    use alloc::format;

    #[test]
    fn matches_u128_where_it_fits() {
        let cases: [(u128, u128); 6] = [
            (0, 1),
            (7, 3),
            (u128::MAX, 1),
            (u128::MAX, u128::MAX),
            (10u128.pow(30) + 7, 10u128.pow(12) + 3),
            (u64::MAX as u128 * 3, u64::MAX as u128),
        ];
        for (n, d) in cases {
            let (q, r) = U256::from_u128(n).div_rem(U256::from_u128(d));
            assert_eq!(
                (q.to_u128(), r.to_u128()),
                (Some(n / d), Some(n % d)),
                "{n}/{d}"
            );
        }
    }

    #[test]
    fn wide_products_divide_back() {
        // (2^96 − 1)² · 10^9 does not fit u128; dividing by one factor returns the other.
        let f = (1u128 << 96) - 1;
        let m = U256::from_u128(f);
        let p = m.checked_mul(f).unwrap().checked_mul_pow10(9).unwrap();
        assert!(p.to_u128().is_none());
        let (q, r) = p.div_rem(m.checked_mul_pow10(9).unwrap());
        assert_eq!((q, r), (m, U256::ZERO));
        // (2^96 − 1)³ needs 288 bits.
        assert!(m.checked_mul(f).unwrap().checked_mul(f).is_none());
        assert!(U256::from_u128(1).checked_mul_pow10(78).is_none());
        assert!(U256::from_u128(1).checked_mul_pow10(77).is_some());
    }

    /// An independent oracle: little-endian `u32` limbs, schoolbook only.
    fn limbs(v: U256) -> [u32; 8] {
        let mut out = [0u32; 8];
        for (i, l) in v.0.iter().enumerate() {
            out[2 * i] = *l as u32;
            out[2 * i + 1] = (*l >> 32) as u32;
        }
        out
    }

    /// `a × b` in 16 limbs (never overflows).
    fn oracle_mul(a: &[u32; 8], b: &[u32; 8]) -> [u32; 16] {
        let mut out = [0u32; 16];
        for i in 0..8 {
            let mut carry = 0u64;
            for j in 0..8 {
                let t = u64::from(a[i]) * u64::from(b[j]) + u64::from(out[i + j]) + carry;
                out[i + j] = t as u32;
                carry = t >> 32;
            }
            out[i + 8] = carry as u32;
        }
        out
    }

    fn oracle_u128(v: u128) -> [u32; 8] {
        limbs(U256::from_u128(v))
    }

    fn fits(wide: &[u32; 16]) -> Option<[u32; 8]> {
        wide[8..]
            .iter()
            .all(|&l| l == 0)
            .then(|| wide[..8].try_into().unwrap())
    }

    proptest::proptest! {
        /// Products of up to three 96-bit mantissas times 10^k (k ≤ 77): the
        /// compact multiply equals the oracle, and refuses exactly past 256 bits.
        #[test]
        fn multiply_matches_oracle(
            ms in proptest::collection::vec(0u128..(1u128 << 96), 1..=3),
            k in 0u32..=77,
        ) {
            let mut got = Some(U256::from_u128(1));
            let mut want = Some(oracle_u128(1));
            for &m in &ms {
                got = got.and_then(|g| g.checked_mul(m));
                want = want.and_then(|w| fits(&oracle_mul(&w, &oracle_u128(m))));
            }
            // 10^k ≤ 10^77 < 2^256, so the oracle's power always fits.
            let mut ten = oracle_u128(1);
            for _ in 0..k {
                ten = fits(&oracle_mul(&ten, &oracle_u128(10))).expect("10^77 < 2^256");
            }
            got = got.and_then(|g| g.checked_mul_pow10(k));
            want = want.and_then(|w| fits(&oracle_mul(&w, &ten)));
            proptest::prop_assert_eq!(got.map(limbs), want);
        }

        /// `div_rem`: n = q·d + r and r < d, checked with the oracle multiply.
        #[test]
        fn division_matches_oracle(
            a in 0u128..(1u128 << 96), b in 0u128..(1u128 << 96), c in 0u128..(1u128 << 64),
            k in 0u32..=30, d in 1u128..u128::MAX, dk in 0u32..=20,
        ) {
            let Some(n) = U256::from_u128(a).checked_mul(b).and_then(|x| x.checked_mul(c.max(1)))
                .and_then(|x| x.checked_mul_pow10(k)) else { return Ok(()); };
            let Some(dd) = U256::from_u128(d).checked_mul_pow10(dk) else { return Ok(()); };
            let (q, r) = n.div_rem(dd);
            proptest::prop_assert!(r < dd);
            let qd = fits(&oracle_mul(&limbs(q), &limbs(dd))).expect("q·d ≤ n fits");
            // qd + r == n, limb by limb.
            let (rl, nl) = (limbs(r), limbs(n));
            let mut carry = 0u64;
            for i in 0..8 {
                let t = u64::from(qd[i]) + u64::from(rl[i]) + carry;
                proptest::prop_assert_eq!(t as u32, nl[i]);
                carry = t >> 32;
            }
            proptest::prop_assert_eq!(carry, 0);
        }
    }

    #[test]
    fn order_and_rest() {
        let a = U256::from_u128(5);
        let b = U256::from_u128(1).checked_mul_pow10(40).unwrap();
        assert!(a < b && b > a);
        assert_eq!(a.rest_of(U256::from_u128(9)), U256::from_u128(4));
        assert!(U256::from_u128(3).is_odd() && !U256::from_u128(4).is_odd());
    }
}
