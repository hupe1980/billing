//! A 256-bit unsigned integer, just wide enough to reduce an exact product of
//! two `Decimal` mantissas (≤ 96 bits each) times a power of ten without a
//! false overflow. Private: it exists for [`ratio_units`](crate::decimal::ratio_units).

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

    /// `self × rhs`, `None` past 256 bits.
    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn checked_mul(self, rhs: Self) -> Option<Self> {
        let mut out = [0u64; 8];
        for (i, &a) in self.0.iter().enumerate() {
            let mut carry = 0u128;
            for (j, &b) in rhs.0.iter().enumerate() {
                let t = u128::from(a) * u128::from(b) + u128::from(out[i + j]) + carry;
                out[i + j] = t as u64;
                carry = t >> 64;
            }
            out[i + 4] = carry as u64;
        }
        if out[4..].iter().any(|&l| l != 0) {
            return None;
        }
        Some(Self([out[0], out[1], out[2], out[3]]))
    }

    /// `self × 10^n`, `None` past 256 bits.
    pub(crate) fn checked_mul_pow10(mut self, n: u32) -> Option<Self> {
        const CHUNK: u32 = 38; // 10^38 < 2^128
        let mut left = n;
        while left > 0 {
            let k = left.min(CHUNK);
            self = self.checked_mul(Self::from_u128(10u128.pow(k)))?;
            left -= k;
        }
        Some(self)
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
    pub(crate) fn div_rem(self, d: Self) -> (Self, Self) {
        debug_assert!(!d.is_zero());
        if let (Some(n), Some(d)) = (self.to_u128(), d.to_u128()) {
            return (Self::from_u128(n / d), Self::from_u128(n % d));
        }
        let (mut q, mut r) = (Self::ZERO, Self::ZERO);
        for i in (0..256).rev() {
            r = r.shl1_with(self.bit(i));
            q = q.shl1_with(false);
            if r >= d {
                r = r.sub(d);
                q.0[0] |= 1;
            }
        }
        (q, r)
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
        self.0.iter().rev().cmp(other.0.iter().rev())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let m = U256::from_u128((1u128 << 96) - 1);
        let p = m.checked_mul(m).unwrap().checked_mul_pow10(9).unwrap();
        assert!(p.to_u128().is_none());
        let (q, r) = p.div_rem(m.checked_mul_pow10(9).unwrap());
        assert_eq!((q, r), (m, U256::ZERO));
        // (2^96 − 1)³ needs 288 bits.
        assert!(m.checked_mul(m).unwrap().checked_mul(m).is_none());
        assert!(U256::from_u128(1).checked_mul_pow10(78).is_none());
        assert!(U256::from_u128(1).checked_mul_pow10(77).is_some());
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
