//! The crate's one decimal grammar, `[+-]digits[.digits]`, and the serde string
//! codec built on it. Private: the public entry points are `Amount::parse` and the
//! serde impls.

use rust_decimal::Decimal;

use crate::wide::U256;
use crate::{Error, ErrorKind, Result, Rounding};

/// A lexically valid decimal: sign, integer digits, fraction digits (possibly
/// empty). Leading and trailing zeros are kept as written.
pub(crate) struct Lexed<'a> {
    pub(crate) negative: bool,
    /// `s` without its sign.
    pub(crate) unsigned: &'a str,
    pub(crate) int: &'a str,
    pub(crate) frac: &'a str,
}

/// Lex `s` against `[+-]digits[.digits]`: ASCII digits only, `.` as the only
/// separator, at least one digit on each side of a `.`, no spaces, no exponent.
pub(crate) fn lex(s: &str) -> Result<Lexed<'_>> {
    let malformed = || ErrorKind::Malformed { input: s.into() };
    let (negative, body) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    // Bytes, not chars: the grammar is ASCII, and a char search would link
    // UTF-8 decoding into every binary that parses an amount.
    let (int, frac) = match body.bytes().position(|b| b == b'.') {
        Some(i) => {
            if i + 1 == body.len() {
                return Err(malformed().into());
            }
            (&body[..i], &body[i + 1..])
        }
        None => (body, ""),
    };
    let digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    if int.is_empty() || !digits(int) || !digits(frac) {
        return Err(malformed().into());
    }
    Ok(Lexed {
        negative,
        unsigned: body,
        int,
        frac,
    })
}

/// `frac` without its trailing zeros (bytes: the grammar is ASCII).
pub(crate) fn trim_zeros(frac: &str) -> &str {
    &frac[..frac.bytes().rposition(|b| b != b'0').map_or(0, |i| i + 1)]
}

/// Parse a `Decimal` in the crate grammar, keeping the written scale
/// (`"1.50"` has scale 2). Refuses what `Decimal` cannot hold exactly.
pub(crate) fn parse(s: &str) -> Result<Decimal> {
    let lexed = lex(s)?;
    // Acceptance is by value: trailing zeros a `Decimal` cannot carry — past
    // its 28 decimals, or past its 96-bit mantissa ("11." and 28 zeros) —
    // carry nothing. A written scale is kept wherever it fits ("1.50" stays
    // scale 2); where it does not, one fraction digit is kept ("1.0"), then
    // none (the integer alone, for "79228162514264337593543950335.0").
    let frac = trim_zeros(lexed.frac);
    let exact = Decimal::from_str_exact(lexed.unsigned)
        .ok()
        .or_else(|| {
            let kept = lexed.frac.get(..frac.len().max(1))?;
            Decimal::from_str_exact(&alloc::format!("{}.{}", lexed.int, kept)).ok()
        })
        .or_else(|| {
            frac.is_empty()
                .then(|| Decimal::from_str_exact(lexed.int).ok())?
        });
    if let Some(d) = exact {
        return Ok(if lexed.negative { -d } else { d });
    }
    let zeros = lexed.int.bytes().take_while(|&b| b == b'0').count();
    // 29 integer digits can exceed 2^96 − 1; more always do.
    if lexed.int.len() - zeros > 28 {
        return Err(ErrorKind::Overflow.into());
    }
    // Too many fraction digits: report the value rounded to Decimal's 28
    // decimals, the most it can say.
    let rounded = lexed
        .unsigned
        .parse::<Decimal>()
        .map_err(|_| ErrorKind::Overflow)?;
    let value = if lexed.negative { -rounded } else { rounded };
    Err(ErrorKind::ExcessPrecision {
        value,
        decimals: 28,
    }
    .into())
}

/// `10^n` as `i128`, `None` past `10^38`.
pub(crate) const fn pow10(n: u32) -> Option<i128> {
    10i128.checked_pow(n)
}

/// `round((n / 10^ns) / (q / 10^qs))` in units of `10^-decimals`, exactly: one
/// integer division, one rounding by `rounding`. [`ErrorKind::DivisionByZero`]
/// for `q = 0`, [`ErrorKind::Overflow`] past `i128`.
pub(crate) fn ratio_units(
    (n, ns): (i128, u32),
    (q, qs): (i128, u32),
    decimals: u32,
    rounding: Rounding,
) -> Result<i128> {
    let wide = |m: i128| (m < 0, U256::from_u128(m.unsigned_abs()));
    ratio_units_wide((wide(n), ns), (wide(q), qs), decimals, rounding)
}

/// A signed 256-bit magnitude: (negative, |m|).
pub(crate) type Wide = (bool, U256);

/// [`ratio_units`] on 256-bit magnitudes: the exact quotient is computed with a
/// 256-bit intermediate, so [`ErrorKind::Overflow`] means the scaled numerator
/// or denominator passes 256 bits, or the rounded result passes `i128`.
pub(crate) fn ratio_units_wide(
    ((n_neg, mut n), ns): (Wide, u32),
    ((q_neg, mut q), qs): (Wide, u32),
    decimals: u32,
    rounding: Rounding,
) -> Result<i128> {
    let overflow = || Error::from(ErrorKind::Overflow);
    if q.is_zero() {
        return Err(ErrorKind::DivisionByZero.into());
    }
    if n.is_zero() {
        return Ok(0);
    }
    let e = i64::from(qs) + i64::from(decimals) - i64::from(ns);
    let k = u32::try_from(e.unsigned_abs()).map_err(|_| overflow())?;
    if e >= 0 {
        n = n.checked_mul_pow10(k).ok_or_else(overflow)?;
    } else {
        q = q.checked_mul_pow10(k).ok_or_else(overflow)?;
    }
    let (quot, rem) = n.div_rem(q);
    let up = rounding.rounds_up(quot.is_odd(), rem.is_zero(), rem.cmp(&rem.rest_of(q)));
    let mag = quot.to_u128().ok_or_else(overflow)?;
    let mag = mag.checked_add(u128::from(up)).ok_or_else(overflow)?;
    let mag = i128::try_from(mag).map_err(|_| overflow())?;
    Ok(if n_neg == q_neg { mag } else { -mag })
}

/// `num / den` rounded once to `decimals` (`0..=28`) by `rounding`, exactly
/// (integer arithmetic on the mantissas). [`ErrorKind::DivisionByZero`] for a
/// zero `den`, [`ErrorKind::Overflow`] past `i128` or `Decimal`,
/// [`ErrorKind::ScaleMismatch`] for `decimals > 28`.
pub(crate) fn round_ratio(
    num: Decimal,
    den: Decimal,
    decimals: u8,
    rounding: Rounding,
) -> Result<Decimal> {
    if decimals > MAX_DECIMALS {
        return Err(ErrorKind::ScaleMismatch.into());
    }
    let (num, den) = (num.normalize(), den.normalize());
    let units = ratio_units(
        (num.mantissa(), num.scale()),
        (den.mantissa(), den.scale()),
        u32::from(decimals),
        rounding,
    )?;
    Ok(
        Decimal::try_from_i128_with_scale(units, u32::from(decimals))
            .map_err(|_| ErrorKind::Overflow)?,
    )
}

/// Write `value` then `suffix`. A formatter **precision** prints that many
/// decimals, rounded half away from zero (EN 16931's rounding) or padded with
/// zeros; a value that rounds to zero prints without a sign. Width, fill,
/// alignment and the `+` flag apply to the whole text. Never panics (unlike
/// `Decimal`'s own `{:.N}` at 27+ integer digits).
pub(crate) fn fmt_decimal(
    f: &mut core::fmt::Formatter<'_>,
    value: Decimal,
    suffix: &str,
) -> core::fmt::Result {
    use alloc::string::ToString;
    let v = match f.precision() {
        Some(p) => Rounding::HalfAwayFromZero.round(value, u32::try_from(p).unwrap_or(u32::MAX)),
        None => value,
    };
    // `Decimal`'s own text is the digits with exactly `scale` decimals, so the
    // scale says where the point is: pad to the precision without searching.
    let scale = v.scale() as usize;
    let mut s = v.abs().to_string();
    if let Some(p) = f.precision().filter(|&p| p > scale) {
        if scale == 0 {
            s.push('.');
        }
        for _ in scale..p {
            s.push('0');
        }
    }
    s.push_str(suffix);
    f.pad_integral(!v.is_sign_negative() || v.is_zero(), "", &s)
}

/// The most decimals a `Decimal` carries.
pub(crate) const MAX_DECIMALS: u8 = 28;

/// `a + b`, exactly: `None` where `Decimal`'s own addition would round or
/// overflow ([`crate::exact::add`] without the reason).
pub(crate) fn exact_add(a: Decimal, b: Decimal) -> Option<Decimal> {
    crate::exact::sum(a, b)
}

/// `a × b`, exactly, of the normalised factors (so an internal product carries
/// no scale its factors only wrote): `None` where it would round or overflow.
pub(crate) fn exact_mul(a: Decimal, b: Decimal) -> Option<Decimal> {
    crate::exact::product(a.normalize(), b.normalize())
}

#[cfg(feature = "serde")]
pub mod serde_str {
    //! Serde for a `Decimal` as a **string in the crate's grammar** —
    //! `[+-]digits[.digits]`, `.` as the only separator, no exponent, no `_`,
    //! no grouping — and **never a number**. Use it on your own decimal fields
    //! so they follow the same rule as [`Amount`](crate::Amount) and
    //! [`Price`](crate::Price):
    //!
    //! ```
    //! use billing::Decimal;
    //! use rust_decimal::dec;
    //!
    //! #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
    //! struct Effect {
    //!     #[serde(with = "billing::decimal_str")]
    //!     change: Decimal,
    //!     #[serde(default, with = "billing::decimal_str::option")]
    //!     share: Option<Decimal>,
    //! }
    //!
    //! let e: Effect = serde_json::from_str(r#"{"change":"-12.50"}"#)?;
    //! assert_eq!(e, Effect { change: dec!(-12.50), share: None });
    //! assert_eq!(serde_json::to_string(&e)?, r#"{"change":"-12.50","share":null}"#);
    //! for bad in [r#"{"change":12.5}"#, r#"{"change":"1e3"}"#, r#"{"change":"1_000"}"#, r#"{"change":"1,000"}"#] {
    //!     assert!(serde_json::from_str::<Effect>(bad).is_err());
    //! }
    //! # Ok::<(), serde_json::Error>(())
    //! ```
    //!
    //! A bare `Decimal` field without this attribute uses `rust_decimal`'s own
    //! serde (enabled by this crate's `serde` feature), which **accepts JSON
    //! numbers** — binary floats — and other spellings.
    //!
    //! Acceptance is by value: trailing zeros past 28 decimals are accepted; a
    //! value `Decimal` cannot hold exactly is refused, never rounded.

    use core::fmt;
    use core::marker::PhantomData;

    use rust_decimal::Decimal;
    use serde::de::{self, Visitor};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    /// Serialise `d` as its decimal string (`"12.50"`, the scale as stored).
    ///
    /// # Errors
    /// The serializer's own.
    pub fn serialize<S: Serializer>(d: &Decimal, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(d)
    }

    /// Deserialise a decimal string in the crate grammar; refuse a number.
    ///
    /// # Errors
    /// A non-string, a malformed string, or a value `Decimal` cannot hold.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        from_str(d, super::parse, "a decimal string such as \"12.50\"")
    }

    /// `Option<Decimal>` as an optional decimal string: `null` (or, with
    /// `#[serde(default)]`, an absent field) is `None`.
    pub mod option {
        use super::*;

        #[derive(Serialize, Deserialize)]
        #[serde(transparent)]
        struct Str(#[serde(with = "super")] Decimal);

        /// Serialise `None` as `null`, `Some(d)` as `d`'s decimal string.
        ///
        /// # Errors
        /// The serializer's own.
        #[allow(clippy::ref_option)]
        pub fn serialize<S: Serializer>(v: &Option<Decimal>, s: S) -> Result<S::Ok, S::Error> {
            v.map(Str).serialize(s)
        }

        /// Deserialise `null` as `None`, a decimal string as `Some`.
        ///
        /// # Errors
        /// As [`deserialize`](super::deserialize).
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Decimal>, D::Error> {
            Ok(Option::<Str>::deserialize(d)?.map(|s| s.0))
        }
    }

    /// Deserialise a string (never a number) through `parse`.
    pub(crate) fn from_str<'de, D, T>(
        d: D,
        parse: fn(&str) -> crate::Result<T>,
        expecting: &'static str,
    ) -> Result<T, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct StrVisitor<T> {
            parse: fn(&str) -> crate::Result<T>,
            expecting: &'static str,
            marker: PhantomData<T>,
        }
        impl<T> Visitor<'_> for StrVisitor<T> {
            type Value = T;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.expecting)
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
                (self.parse)(v).map_err(E::custom)
            }
        }
        d.deserialize_str(StrVisitor {
            parse,
            expecting,
            marker: PhantomData,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use rust_decimal::dec;

    #[test]
    fn round_ratio_rounds_once_in_every_mode() {
        use Rounding::{AwayFromZero, HalfAwayFromZero, HalfEven, TowardZero};
        let r = |n: Decimal, d: Decimal, k: u8, m: Rounding| round_ratio(n, d, k, m).unwrap();
        // 7201 s → 3 started hours; 7200 s → exactly 2.
        assert_eq!(r(dec!(7201), dec!(3600), 0, AwayFromZero), dec!(3));
        assert_eq!(r(dec!(7200), dec!(3600), 0, AwayFromZero), dec!(2));
        assert_eq!(r(dec!(1536), dec!(1024), 0, TowardZero), dec!(1));
        // Ties: 5/2 = 2.5 and −2.5, 7/2 = 3.5.
        for (n, half_away, half_even, away, toward) in [
            (dec!(5), 3, 2, 3, 2),
            (dec!(-5), -3, -2, -3, -2),
            (dec!(7), 4, 4, 4, 3),
            (dec!(-7), -4, -4, -4, -3),
        ] {
            let two = dec!(2);
            assert_eq!(
                r(n, two, 0, HalfAwayFromZero),
                Decimal::from(half_away),
                "{n}"
            );
            assert_eq!(r(n, two, 0, HalfEven), Decimal::from(half_even), "{n}");
            assert_eq!(r(n, two, 0, AwayFromZero), Decimal::from(away), "{n}");
            assert_eq!(r(n, two, 0, TowardZero), Decimal::from(toward), "{n}");
        }
        // Not a tie: 1/3 at 2 dp; 2/3 at 28 dp.
        assert_eq!(r(dec!(1), dec!(3), 2, HalfEven), dec!(0.33));
        assert_eq!(r(dec!(1), dec!(3), 2, AwayFromZero), dec!(0.34));
        assert_eq!(r(dec!(2), dec!(3), 2, HalfAwayFromZero), dec!(0.67));
        assert_eq!(r(dec!(-2), dec!(3), 2, TowardZero), dec!(-0.66));
        // A negative denominator moves the sign to the numerator.
        assert_eq!(r(dec!(1), dec!(-4), 1, HalfAwayFromZero), dec!(-0.3));
        assert_eq!(r(dec!(0), dec!(7), 3, AwayFromZero), dec!(0));
        assert_eq!(
            round_ratio(dec!(1), dec!(0), 0, TowardZero)
                .unwrap_err()
                .kind(),
            &ErrorKind::DivisionByZero
        );
        assert_eq!(
            round_ratio(dec!(1), dec!(3), 29, TowardZero)
                .unwrap_err()
                .kind(),
            &ErrorKind::ScaleMismatch
        );
        assert_eq!(
            round_ratio(
                Decimal::MAX,
                dec!(0.0000000000000000000000000001),
                28,
                TowardZero
            )
            .unwrap_err()
            .kind(),
            &ErrorKind::Overflow
        );
        assert_eq!(r(dec!(1), dec!(3), 28, TowardZero).scale(), 28);
    }

    #[test]
    fn exact_add_and_mul_refuse_what_would_round() {
        assert_eq!(exact_add(dec!(1.5), dec!(-0.25)), Some(dec!(1.25)));
        assert_eq!(exact_mul(dec!(1.5), dec!(-0.25)), Some(dec!(-0.375)));
        assert_eq!(exact_mul(dec!(2.50), dec!(4)), Some(dec!(10)));
        // 10^28 + 0.1 needs 30 digits; Decimal would round it away.
        let big = Decimal::from_i128_with_scale(10i128.pow(28), 0);
        assert_eq!(exact_add(big, dec!(0.1)), None);
        assert_eq!(exact_add(Decimal::MAX, dec!(1)), None);
        assert_eq!(exact_mul(Decimal::MAX, dec!(2)), None);
        // 0.1^15 needs 30 decimals.
        let tiny = dec!(0.000000000000001);
        assert_eq!(exact_mul(tiny, tiny), None);
        // A product at exactly 28 decimals keeps its scale.
        let at_28 = exact_mul(dec!(0.0000000000000000000000000002), dec!(5)).unwrap();
        assert_eq!(
            (at_28, at_28.scale()),
            (dec!(0.000000000000000000000000001), 28)
        );
        // Trailing zeros past 28 decimals are dropped, not refused.
        assert_eq!(
            exact_mul(dec!(0.00000000000002), dec!(0.000000000000005)),
            Some(dec!(0.0000000000000000000000000001))
        );
    }

    /// Leading zeros are not integer digits: 30 of them before a 1 do not make
    /// a value with too many decimals an overflow.
    #[test]
    fn leading_zeros_do_not_count_as_integer_digits() {
        let s = "0000000000000000000000000000001.00000000000000000000000000001";
        assert!(matches!(
            parse(s).unwrap_err().kind(),
            ErrorKind::ExcessPrecision { decimals: 28, .. }
        ));
        let big = "9".repeat(29);
        assert_eq!(parse(&big).unwrap_err().kind(), &ErrorKind::Overflow);
    }

    #[test]
    fn grammar_accepts_only_dot_decimals() {
        for ok in ["0", "1", "-1", "+1", "1.5", "-0.001", "007.100"] {
            assert!(parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", "-", "+", ".5", "5.", "1,5", "1e3", "1E3", " 1", "1 ", "1_000", "--1", "+-1",
            "1.2.3", "0x10", "١", "NaN", "inf",
        ] {
            assert!(
                matches!(parse(bad).unwrap_err().kind(), ErrorKind::Malformed { .. }),
                "{bad}"
            );
        }
    }

    #[test]
    fn parse_keeps_scale_and_sign() {
        assert_eq!(parse("1.50").unwrap().to_string(), "1.50");
        assert_eq!(parse("-1.50").unwrap().to_string(), "-1.50");
        assert_eq!(parse("+2").unwrap().to_string(), "2");
    }

    #[test]
    fn parse_refuses_what_decimal_cannot_hold() {
        assert_eq!(
            parse("123456789012345678901234567890").unwrap_err().kind(),
            &ErrorKind::Overflow
        );
        assert!(matches!(
            parse("0.12345678901234567890123456789").unwrap_err().kind(),
            ErrorKind::ExcessPrecision { decimals: 28, .. }
        ));
        // 28 integer digits always fit: too many digits overall is excess
        // precision, not overflow.
        assert!(matches!(
            parse("1234567890123456789012345678.12").unwrap_err().kind(),
            ErrorKind::ExcessPrecision { decimals: 28, .. }
        ));
        // 29 integer digits are refused as overflow even when they would fit
        // 2^96 once the fraction is rounded away.
        assert_eq!(
            parse("70000000000000000000000000000.5").unwrap_err().kind(),
            &ErrorKind::Overflow
        );
        // The reported value keeps the sign.
        let ErrorKind::ExcessPrecision { value, .. } = *parse("-0.12345678901234567890123456789")
            .unwrap_err()
            .kind()
        else {
            panic!("excess precision expected");
        };
        assert!(value.is_sign_negative());
    }
}
