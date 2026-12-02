//! Exact arithmetic on `Decimal`: a sum, difference or product that is either
//! the mathematical result or a typed refusal — never a value `Decimal` rounded
//! to fit.
//!
//! `Decimal`'s own `checked_add` and `checked_mul` return `Some` with a
//! *rounded* result when the exact one needs more than 28 decimals or 96
//! mantissa bits. Before you publish an adjustment, a share or a fee computed on
//! your own decimals, these functions tell the two apart:
//!
//! ```
//! use billing::{Decimal, ErrorKind, exact};
//! use rust_decimal::dec;
//!
//! assert_eq!(exact::mul(dec!(2.50), dec!(4))?, dec!(10.00));
//! assert_eq!(exact::sub(dec!(1.5), dec!(-0.25))?, dec!(1.75));
//!
//! // Decimal::MAX − 0.1 is in range but needs 30 digits: Decimal says MAX.
//! let err = exact::sub(Decimal::MAX, dec!(0.1)).unwrap_err();
//! assert_eq!(err.kind(), &ErrorKind::ExcessPrecision { value: Decimal::MAX, decimals: 0 });
//!
//! // 1e-28 × 0.5 needs 29 decimals.
//! let tiny = Decimal::new(1, 28);
//! assert!(matches!(exact::mul(tiny, dec!(0.5)).unwrap_err().kind(), ErrorKind::ExcessPrecision { .. }));
//!
//! // Past ±Decimal::MAX.
//! assert_eq!(exact::add(Decimal::MAX, dec!(1)).unwrap_err().kind(), &ErrorKind::Overflow);
//! # Ok::<(), billing::Error>(())
//! ```
//!
//! **The result's scale is `Decimal`'s own** — the larger input scale for a sum,
//! their sum for a product (`1.50 + 1.50 = 3.00`, `2.50 × 4 = 10.00`) — so
//! whenever `Decimal` is exact, `exact::op(a, b)` equals `checked_op(a, b)`,
//! scale included. Trailing zeros are dropped only as far as the value needs to
//! fit (past 28 decimals or 96 mantissa bits).
//!
//! There is no division: an exact quotient is the exception. To divide and round
//! once, use [`AmountScale::reduce_ratio`](crate::AmountScale::reduce_ratio).

use crate::decimal::pow10;
use crate::wide::U256;
use crate::{Decimal, Error, ErrorKind, Result};

/// `a + b`, exactly.
///
/// # Errors
/// [`ErrorKind::Overflow`] outside ±`Decimal::MAX`;
/// [`ErrorKind::ExcessPrecision`] when the exact sum is in range but needs more
/// digits than a `Decimal` carries (`value` is `Decimal`'s rounded sum,
/// `decimals` its scale).
pub fn add(a: Decimal, b: Decimal) -> Result<Decimal> {
    sum(a, b).ok_or_else(|| refused(a.checked_add(b)))
}

/// `a − b`, exactly (negating `b` is always exact).
///
/// # Errors
/// As [`add`].
pub fn sub(a: Decimal, b: Decimal) -> Result<Decimal> {
    add(a, -b)
}

/// `a × b`, exactly.
///
/// # Errors
/// [`ErrorKind::Overflow`] outside ±`Decimal::MAX`;
/// [`ErrorKind::ExcessPrecision`] when the exact product is in range but needs
/// more digits than a `Decimal` carries (`value` is `Decimal`'s rounded
/// product, `decimals` its scale).
pub fn mul(a: Decimal, b: Decimal) -> Result<Decimal> {
    product(a, b).ok_or_else(|| refused(a.checked_mul(b)))
}

/// Why an exact result was refused, from what `Decimal` itself would answer.
fn refused(rounded: Option<Decimal>) -> Error {
    match rounded {
        None => ErrorKind::Overflow.into(),
        Some(value) => ErrorKind::ExcessPrecision {
            value,
            #[allow(clippy::cast_possible_truncation)] // a scale is ≤ 28
            decimals: value.scale() as u8,
        }
        .into(),
    }
}

/// `a + b` at the larger scale, `None` where that is not exact.
pub(crate) fn sum(a: Decimal, b: Decimal) -> Option<Decimal> {
    // As written first (Decimal's own scale). If aligning overflows `i128`,
    // normalised: then an overflow means the exact sum cannot fit (the scaled
    // addend is ≥ 2^127, the other < 2^96, and the last digit is non-zero).
    aligned_sum(a, b).or_else(|| aligned_sum(a.normalize(), b.normalize()))
}

fn aligned_sum(a: Decimal, b: Decimal) -> Option<Decimal> {
    let s = a.scale().max(b.scale());
    let up = |d: Decimal| d.mantissa().checked_mul(pow10(s - d.scale())?);
    fit(up(a)?.checked_add(up(b)?)?, s)
}

/// `a × b` at the summed scale, `None` where that is not exact.
pub(crate) fn product(a: Decimal, b: Decimal) -> Option<Decimal> {
    let s = a.scale() + b.scale();
    if let Some(m) = a.mantissa().checked_mul(b.mantissa()) {
        return fit(m, s);
    }
    // Past `i128` the product may still fit once its trailing zeros go:
    // 2^90 · 5^38 = 2^52 · 10^38. Strip them in 256 bits, then fit.
    let ten = U256::from_u128(10);
    let (mut m, mut s) = (
        U256::from_u128(a.mantissa().unsigned_abs()).checked_mul(b.mantissa().unsigned_abs())?,
        s,
    );
    while m.to_u128().is_none() && s > 0 {
        let (q, r) = m.div_rem(ten);
        if !r.is_zero() {
            return None;
        }
        (m, s) = (q, s - 1);
    }
    let m = i128::try_from(m.to_u128()?).ok()?;
    let negative = a.is_sign_negative() != b.is_sign_negative();
    fit(if negative { -m } else { m }, s)
}

/// `m · 10^-s` as a `Decimal`, dropping trailing zeros only while the scale is
/// past 28 or the mantissa past 96 bits; `None` if it does not fit exactly.
fn fit(mut m: i128, mut s: u32) -> Option<Decimal> {
    const MANTISSA: u128 = 1 << 96;
    while s > 0 && (s > 28 || m.unsigned_abs() >= MANTISSA) && m % 10 == 0 {
        m /= 10;
        s -= 1;
    }
    Decimal::try_from_i128_with_scale(m, s).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::dec;

    #[test]
    fn fit_strips_only_what_it_must() {
        assert_eq!(fit(150, 2).map(|d| d.scale()), Some(2));
        // 2^96 · 10 at scale 1 is 2^96: too wide as written, exact without the zero.
        let wide = i128::try_from(1u128 << 96).unwrap();
        assert_eq!(fit(wide * 10, 1), None);
        assert_eq!(fit((wide - 1) * 10, 1), Some(Decimal::MAX));
        assert_eq!(fit(5, 29), None);
        assert_eq!(fit(50, 29), Some(Decimal::new(5, 28)));
    }

    #[test]
    fn sums_and_products_keep_decimals_own_scale() {
        assert_eq!(sum(dec!(1.50), dec!(1.50)).unwrap().scale(), 2);
        assert_eq!(product(dec!(2.50), dec!(4)).unwrap().scale(), 2);
        // A zero at scale 28 does not make MAX overflow.
        assert_eq!(sum(Decimal::MAX, Decimal::new(0, 28)), Some(Decimal::MAX));
    }
}
