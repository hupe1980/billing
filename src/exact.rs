//! Exact arithmetic on `Decimal`: a sum, difference or product that is either
//! the mathematical result or a typed refusal — never a value `Decimal` rounded
//! to fit.
//!
//! `Decimal`'s own `checked_add` and `checked_mul` return `Some` with a
//! *rounded* result when the exact one needs more than 28 decimals or 96
//! mantissa bits. Before you publish an adjustment, a share or a fee computed on
//! your own decimals, use [`ExactDecimal`] for a chain of operations or these
//! functions for a single step:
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
//! **An accepted result is `Decimal`'s own**: `exact::op(a, b)` is
//! `checked_op(a, b)`, scale included (`1.50 + 1.50 = 3.00`,
//! `2.50 × 4 = 10.00`), kept only when every digit `Decimal` dropped to fit was
//! zero.
//!
//! There is no division: an exact quotient is the exception. To divide, round once
//! with [`Rounding::ratio`](crate::Rounding::ratio) (a `Decimal`) or
//! [`AmountScale::reduce_ratio`](crate::AmountScale::reduce_ratio) (an amount).

use core::{fmt, str::FromStr};

use crate::wide::U256;
use crate::{Amount, Decimal, Error, ErrorKind, Result, decimal};

/// A decimal whose checked arithmetic never rounds to fit.
///
/// Holds the full signed magnitude (96 bits) and scale (0–28) of a [`Decimal`].
/// Equality and ordering compare values, so `1.50` equals `1.5`. Parsing and
/// optional serde use decimal strings (`[+-]digits[.digits]`) and keep the
/// written scale when it fits. Wrapping a previously rounded `Decimal` cannot
/// recover lost digits.
///
/// Use [`Amount::try_from`] for an exact conversion to fixed units. To settle
/// with rounding, pass [`value()`](Self::value) to [`crate::AmountScale::reduce`].
/// A precision on `Display` rounds only the displayed text, half away from zero.
///
/// ```
/// use billing::{Amount, ExactDecimal};
///
/// let quantity: ExactDecimal = "0.0000000000000000000000000002".parse()?;
/// let net = quantity.checked_mul("0.50".parse()?)?;
/// assert_eq!(net.to_string(), "0.0000000000000000000000000001");
/// assert!(Amount::<18>::try_from(net).is_err());
/// assert!(net.checked_mul("0.50".parse()?).is_err());
/// # Ok::<(), billing::Error>(())
/// ```
///
/// ```compile_fail
/// use billing::ExactDecimal;
/// let x = ExactDecimal::ZERO;
/// let _ = x * x;
/// ```
#[repr(transparent)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct ExactDecimal(#[cfg_attr(feature = "serde", serde(with = "crate::decimal_str"))] Decimal);

impl ExactDecimal {
    /// Zero at scale zero, for accumulating with [`Self::checked_add`].
    pub const ZERO: Self = Self(Decimal::ZERO);

    /// Wrap a decimal without changing its scale.
    #[must_use]
    pub const fn new(value: Decimal) -> Self {
        Self(value)
    }

    /// The stored decimal, including its scale.
    #[must_use]
    pub const fn value(self) -> Decimal {
        self.0
    }

    /// Add exactly, preserving the result scale of [`add`].
    ///
    /// # Errors
    /// [`ErrorKind::Overflow`] outside the decimal range or
    /// [`ErrorKind::ExcessPrecision`] if a nonzero digit would be lost.
    #[inline]
    pub fn checked_add(self, rhs: Self) -> Result<Self> {
        add(self.0, rhs.0).map(Self)
    }

    /// Subtract exactly, preserving the result scale of [`sub`].
    ///
    /// # Errors
    /// As [`Self::checked_add`].
    #[inline]
    pub fn checked_sub(self, rhs: Self) -> Result<Self> {
        sub(self.0, rhs.0).map(Self)
    }

    /// Multiply exactly, preserving the result scale of [`mul`].
    ///
    /// # Errors
    /// As [`Self::checked_add`].
    #[inline]
    pub fn checked_mul(self, rhs: Self) -> Result<Self> {
        mul(self.0, rhs.0).map(Self)
    }
}

impl From<Decimal> for ExactDecimal {
    fn from(value: Decimal) -> Self {
        Self(value)
    }
}

impl From<ExactDecimal> for Decimal {
    fn from(value: ExactDecimal) -> Self {
        value.0
    }
}

impl<const P: u8> From<Amount<P>> for ExactDecimal {
    fn from(value: Amount<P>) -> Self {
        Self(value.to_decimal())
    }
}

impl<const P: u8> TryFrom<ExactDecimal> for Amount<P> {
    type Error = Error;

    fn try_from(value: ExactDecimal) -> Result<Self> {
        Self::from_decimal(value.0)
    }
}

impl FromStr for ExactDecimal {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        decimal::parse(s).map(Self)
    }
}

impl fmt::Display for ExactDecimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        decimal::fmt_decimal(f, self.0, "")
    }
}

/// `a + b`, exactly.
///
/// # Errors
/// [`ErrorKind::Overflow`] outside ±`Decimal::MAX`;
/// [`ErrorKind::ExcessPrecision`] when the exact sum is in range but needs more
/// digits than a `Decimal` carries (`value` is `Decimal`'s rounded sum,
/// `decimals` its scale).
#[inline]
pub fn add(a: Decimal, b: Decimal) -> Result<Decimal> {
    checked(
        a.checked_add(b),
        |s| sum_is_exact(a, b, s),
        || {
            // A sum rounding to ±MAX needs at least one integer operand.
            // Subtract that magnitude first so the comparison itself is exact.
            let (whole, other) = if a.scale() == 0 { (a, b) } else { (b, a) };
            a.is_sign_negative() == b.is_sign_negative() && other.abs() > Decimal::MAX - whole.abs()
        },
    )
}

/// `a − b`, exactly (negating `b` is always exact).
///
/// # Errors
/// As [`add`].
#[inline]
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
#[inline]
pub fn mul(a: Decimal, b: Decimal) -> Result<Decimal> {
    checked(
        a.checked_mul(b),
        |p| product_is_exact(a, b, p),
        || {
            // Compare unrounded magnitudes at the product scale. The product
            // needs at most 192 bits. A larger limit cannot be exceeded.
            let product = U256::from_u128(a.mantissa().unsigned_abs())
                .checked_mul(b.mantissa().unsigned_abs());
            let limit = U256::from_u128(Decimal::MAX.mantissa().unsigned_abs())
                .checked_mul_pow10(a.scale() + b.scale());
            matches!((product, limit), (Some(p), Some(max)) if p > max)
        },
    )
}

/// `Decimal`'s result if `exact` holds for it; otherwise why not.
#[inline]
fn checked(
    rounded: Option<Decimal>,
    exact: impl FnOnce(Decimal) -> bool,
    beyond_limit: impl FnOnce() -> bool,
) -> Result<Decimal> {
    match rounded {
        None => Err(ErrorKind::Overflow.into()),
        Some(value) if exact(value) => Ok(value),
        // An overshoot of less than half a unit can round back into range.
        Some(value) if value.abs() == Decimal::MAX && beyond_limit() => {
            Err(ErrorKind::Overflow.into())
        }
        Some(value) => Err(Error::from(ErrorKind::ExcessPrecision {
            value,
            #[allow(clippy::cast_possible_truncation)] // a scale is ≤ 28
            decimals: value.scale() as u8,
        })),
    }
}

/// `a + b` (`Decimal`'s, scale included), `None` where that is not exact.
pub(crate) fn sum(a: Decimal, b: Decimal) -> Option<Decimal> {
    a.checked_add(b).filter(|&s| sum_is_exact(a, b, s))
}

/// `a × b` (`Decimal`'s, scale included), `None` where that is not exact.
pub(crate) fn product(a: Decimal, b: Decimal) -> Option<Decimal> {
    a.checked_mul(b).filter(|&p| product_is_exact(a, b, p))
}

/// Whether the `d` digits `Decimal` dropped below `s`'s scale were zero: the
/// exact sum is at the larger input scale, so `a + b ≡ 0 (mod 10^d)` there.
fn sum_is_exact(a: Decimal, b: Decimal, s: Decimal) -> bool {
    let at = a.scale().max(b.scale());
    let d = at - s.scale(); // ≤ 28
    if d == 0 {
        return true;
    }
    // `x`'s mantissa at scale `at`, modulo 10^d (each factor below 10^28).
    let rest = |x: Decimal| {
        let shift = at - x.scale();
        x.mantissa().rem_euclid(10i128.pow(d.saturating_sub(shift))) * 10i128.pow(shift)
    };
    (rest(a) + rest(b)).rem_euclid(10i128.pow(d)) == 0
}

/// Whether the `d` digits `Decimal` dropped below `p`'s scale were zero: the
/// exact product's mantissa `ma · mb` must carry `d` factors of 2 and of 5.
fn product_is_exact(a: Decimal, b: Decimal, p: Decimal) -> bool {
    let (ma, mb) = (a.mantissa().unsigned_abs(), b.mantissa().unsigned_abs());
    if ma == 0 || mb == 0 {
        return true;
    }
    let d = (a.scale() + b.scale()).saturating_sub(p.scale());
    if d == 0 {
        return true;
    }
    let fives = |mut m: u128| {
        let mut n = 0;
        while m % 5 == 0 {
            m /= 5;
            n += 1;
        }
        n
    };
    ma.trailing_zeros() + mb.trailing_zeros() >= d && fives(ma) + fives(mb) >= d
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::dec;

    #[test]
    fn sums_and_products_keep_decimals_own_scale() {
        assert_eq!(sum(dec!(1.50), dec!(1.50)).unwrap().scale(), 2);
        assert_eq!(product(dec!(2.50), dec!(4)).unwrap().scale(), 2);
        // A zero at scale 28 does not make MAX overflow.
        assert_eq!(sum(Decimal::MAX, Decimal::new(0, 28)), Some(Decimal::MAX));
    }
}
