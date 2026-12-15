//! The crate's one decimal grammar, `[+-]digits[.digits]`, and the serde string
//! codec used by `Amount`, `ExactDecimal` and the serde impls.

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
    // rust_decimal parses integer digits recursively. Skip leading zeros
    // before every call, retaining one digit for zero and proper fractions.
    let digits = lexed.int.trim_start_matches('0').len().max(1);
    if digits > 29 {
        return Err(ErrorKind::Overflow.into());
    }
    let unsigned = &lexed.unsigned[lexed.int.len() - digits..];
    let int = &unsigned[..digits];
    let exact = Decimal::from_str_exact(unsigned).ok().or_else(|| {
        let frac = trim_zeros(lexed.frac);
        if frac.len() == lexed.frac.len() {
            return None;
        }
        let shortened = &unsigned[..digits + 1 + frac.len().max(1)];
        Decimal::from_str_exact(shortened)
            .ok()
            .or_else(|| frac.is_empty().then(|| Decimal::from_str_exact(int).ok())?)
    });
    if let Some(d) = exact {
        return Ok(if lexed.negative { -d } else { d });
    }
    // A 29-digit integer can still fit. At MAX any remaining nonzero
    // fraction puts the value out of range, even if it rounds back to MAX.
    if digits == 29 && Decimal::from_str_exact(int).map_or(true, |v| v >= Decimal::MAX) {
        return Err(ErrorKind::Overflow.into());
    }
    let rounded = unsigned
        .parse::<Decimal>()
        .map_err(|_| ErrorKind::Overflow)?;
    let value = if lexed.negative { -rounded } else { rounded };
    Err(ErrorKind::ExcessPrecision {
        value,
        decimals: value.scale() as u8,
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
    if q == 0 {
        return Err(ErrorKind::DivisionByZero.into());
    }
    Fraction {
        negative: (n < 0) != (q < 0),
        n: U256::from_u128(n.unsigned_abs()),
        d: U256::from_u128(q.unsigned_abs()),
        e: i64::from(qs) - i64::from(ns),
        beyond: 0,
    }
    .units(decimals, rounding)
}

/// `±n/d · 10^e` with `d > 0`: an exact ratio of `Decimal` factors.
pub(crate) struct Fraction {
    negative: bool,
    n: U256,
    d: U256,
    e: i64,
    /// Nonzero when denominator factors past 256 bits were left out of `d`:
    /// then the true denominator is at least `2^beyond`.
    beyond: u64,
}

/// `⌊n·10^k / d⌋` and where the dropped rest lies against one half.
struct Scaled {
    q: U256,
    /// The rest against `½`, as `r` against `d − r`.
    half: core::cmp::Ordering,
    /// The rest is zero.
    exact: bool,
}

const fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

impl Fraction {
    /// `Π num / Π den` (an empty product is 1). When a plain product would
    /// pass 256 bits, the factors go in again alternately (den, num, den, …),
    /// each divided by its common factor with the other side's product first,
    /// so `MAX × MAX × MAX / (MAX × MAX)` never forms `MAX³`. A denominator
    /// factor that still does not fit is left out of `d` and only bounds the
    /// value from above (`beyond`). Linear in the number of factors; no
    /// allocation.
    ///
    /// [`ErrorKind::DivisionByZero`] for a zero in `den`;
    /// [`ErrorKind::Overflow`] if the cancelled numerator passes 256 bits.
    pub(crate) fn of(num: &[Decimal], den: &[Decimal]) -> Result<Self> {
        // Plain products first; cancellation only when one passes 256 bits.
        let product = |ds: &[Decimal]| {
            let (mut neg, mut m, mut s) = (false, U256::from_u128(1), 0i64);
            for d in ds {
                let d = d.normalize();
                neg ^= d.is_sign_negative() && !d.is_zero();
                m = m.checked_mul(d.mantissa().unsigned_abs())?;
                s += i64::from(d.scale());
            }
            Some((neg, m, s))
        };
        if let (Some((nn, n, ns)), Some((dn, d, ds))) = (product(num), product(den)) {
            if d.is_zero() {
                return Err(ErrorKind::DivisionByZero.into());
            }
            let zero = n.is_zero();
            return Ok(Self {
                negative: nn != dn && !zero,
                n,
                d: if zero { U256::from_u128(1) } else { d },
                e: if zero { 0 } else { ds - ns },
                beyond: 0,
            });
        }
        Self::build(num, den)
    }

    fn build(num: &[Decimal], den: &[Decimal]) -> Result<Self> {
        if den.iter().any(Decimal::is_zero) {
            return Err(ErrorKind::DivisionByZero.into());
        }
        if num.iter().any(Decimal::is_zero) {
            return Self::of(&[Decimal::ZERO], &[]);
        }
        let one = U256::from_u128(1);
        let mut f = Self {
            negative: false,
            n: one,
            d: one,
            e: 0,
            beyond: 0,
        };
        // Σ(bits − 1) of the denominator factors left out: their product is
        // at least 2^skipped.
        let mut skipped: Option<u64> = None;
        let (mut nums, mut dens) = (num.iter(), den.iter());
        loop {
            let (d, n) = (dens.next(), nums.next());
            if d.is_none() && n.is_none() {
                break;
            }
            for (x, in_den) in [(d, true), (n, false)] {
                let Some(x) = x else { continue };
                let x = x.normalize();
                f.negative ^= x.is_sign_negative() && !x.is_zero();
                let s = i64::from(x.scale());
                f.e = if in_den {
                    f.e.saturating_add(s)
                } else {
                    f.e.saturating_sub(s)
                };
                if let Some(rest) = f.insert(x.mantissa().unsigned_abs(), in_den) {
                    if !in_den {
                        return Err(ErrorKind::Overflow.into());
                    }
                    let bits = u64::from(127 - rest.leading_zeros());
                    skipped = Some(skipped.unwrap_or(0).saturating_add(bits));
                }
            }
        }
        if f.n.is_zero() {
            return Ok(Self {
                negative: false,
                n: U256::ZERO,
                d: one,
                e: 0,
                beyond: 0,
            });
        }
        if let Some(bits) = skipped {
            // d ≥ 2^(bits(d) − 1), so the true denominator is at least this.
            f.beyond = (f.d.bits() as u64).saturating_sub(1).saturating_add(bits);
        }
        Ok(f)
    }

    /// Multiply `m` into one side after cancelling it against the other; the
    /// cancelled factor if it does not fit.
    fn insert(&mut self, m: u128, in_den: bool) -> Option<u128> {
        if self.n.is_zero() {
            return None;
        }
        if m == 0 {
            self.n = U256::ZERO;
            return None;
        }
        let (mine, other) = if in_den {
            (&mut self.d, &mut self.n)
        } else {
            (&mut self.n, &mut self.d)
        };
        // `other mod m < m` fits u128.
        let g = gcd(
            other.div_rem(U256::from_u128(m)).1.to_u128().unwrap_or(0),
            m,
        );
        let m = m / g;
        if g > 1 {
            *other = other.div_rem(U256::from_u128(g)).0;
        }
        match mine.checked_mul(m) {
            Some(p) => {
                *mine = p;
                None
            }
            None => Some(m),
        }
    }

    /// `⌊n·10^k / d⌋`, and digit by digit where `n·10^k` would pass 256
    /// bits. [`ErrorKind::Overflow`] once the quotient passes `limit`.
    #[inline]
    fn scaled(&self, k: i64, limit: U256) -> Result<Scaled> {
        let overflow = || Error::from(ErrorKind::Overflow);
        let below = |q: U256| if q > limit { Err(overflow()) } else { Ok(q) };
        if self.beyond > 0 {
            return self.scaled_long(k, limit);
        }
        let j = u32::try_from(k.unsigned_abs()).unwrap_or(u32::MAX);
        // The common case: 10^k moves to one side, one division.
        let (sn, sd) = if k >= 0 {
            (self.n.checked_mul_pow10(j), Some(self.d))
        } else {
            (Some(self.n), self.d.checked_mul_pow10(j))
        };
        if let (Some(sn), Some(sd)) = (sn, sd) {
            let (q, r) = sn.div_rem(sd);
            return Ok(Scaled {
                q: below(q)?,
                half: r.cmp(&r.rest_of(sd)),
                exact: r.is_zero(),
            });
        }
        self.scaled_long(k, limit)
    }

    /// [`Self::scaled`] where `10^k` does not fit beside the quotient, or the
    /// denominator was left incomplete.
    #[cold]
    #[inline(never)]
    fn scaled_long(&self, k: i64, limit: U256) -> Result<Scaled> {
        let overflow = || Error::from(ErrorKind::Overflow);
        let below = |q: U256| if q > limit { Err(overflow()) } else { Ok(q) };
        let j = u32::try_from(k.unsigned_abs()).unwrap_or(u32::MAX);
        if self.beyond > 0 {
            // n·10^k < 2^(beyond − 1) ≤ d/2 puts the value below ½; log2 10 < 3.322.
            let k_bits = u64::try_from(k.max(0))
                .unwrap_or(u64::MAX)
                .saturating_mul(3322)
                .div_ceil(1000);
            let n_bits = self.n.bits() as u64;
            return if n_bits.saturating_add(k_bits) < self.beyond {
                Ok(Scaled {
                    q: U256::ZERO,
                    half: core::cmp::Ordering::Less,
                    exact: false,
                })
            } else {
                Err(overflow())
            };
        }
        let (mut q, mut r) = self.n.div_rem(self.d);
        if k < 0 {
            // d·10^j passes 256 bits: ⌊⌊n/d⌋ / 10^j⌋ = ⌊n / (d·10^j)⌋, and past
            // 10^77 every quotient is 0.
            let (q2, r2, half) = match U256::pow10(j) {
                Some(p) => {
                    let (q2, r2) = q.div_rem(p);
                    (q2, r2, r2.cmp(&r2.rest_of(p)))
                }
                None => (U256::ZERO, q, core::cmp::Ordering::Less),
            };
            let half = match half {
                core::cmp::Ordering::Equal if !r.is_zero() => core::cmp::Ordering::Greater,
                h => h,
            };
            return Ok(Scaled {
                q: below(q2)?,
                half,
                exact: r2.is_zero() && r.is_zero(),
            });
        }
        // n·10^k passes 256 bits: one digit at a time. The quotient passes
        // `limit` within ~270 digits (n ≥ 1, d < 2^256), so this is bounded.
        q = below(q)?;
        for _ in 0..j {
            let (digit, rest) = r.next_digit(self.d);
            q = q
                .checked_mul(10)
                .and_then(|q| q.checked_add(U256::from_u128(u128::from(digit))))
                .ok_or_else(overflow)?;
            q = below(q)?;
            r = rest;
        }
        Ok(Scaled {
            q,
            half: r.cmp(&r.rest_of(self.d)),
            exact: r.is_zero(),
        })
    }

    /// The value in units of `10^-decimals`, rounded once by `rounding`.
    /// [`ErrorKind::Overflow`] past `i128`.
    pub(crate) fn units(&self, decimals: u32, rounding: Rounding) -> Result<i128> {
        if self.n.is_zero() {
            return Ok(0);
        }
        let k = self.e.saturating_add(i64::from(decimals));
        let s = self.scaled(k, U256::from_u128(i128::MAX.unsigned_abs()))?;
        let up = rounding.rounds_up(s.q.is_odd(), s.exact, s.half);
        let mag = s.q.to_u128().ok_or(ErrorKind::Overflow)? + u128::from(up);
        let mag = i128::try_from(mag).map_err(|_| ErrorKind::Overflow)?;
        Ok(if self.negative { -mag } else { mag })
    }

    /// The `Decimal` `rounding` selects for this value, normalised: the
    /// value itself when representable; otherwise its neighbour below or above
    /// in the set `{ m·10^-s : m < 2^96, s ≤ 28 }`, where just above
    /// `(2^96 − 1)·10^-s` the neighbour below is on the finer grid.
    /// [`ErrorKind::Overflow`] when the magnitude reaches `MAX + 1` or the
    /// mode rounds it past `MAX`.
    pub(crate) fn to_decimal(&self, rounding: Rounding) -> Result<Decimal> {
        self.project(rounding, false)
    }

    pub(crate) fn exact_price(
        q: Decimal,
        price: Decimal,
        den: Decimal,
        base: Decimal,
    ) -> Result<crate::ExactDecimal> {
        if base.is_zero() {
            return Err(ErrorKind::InvalidBaseQuantity.into());
        }
        if den == Decimal::ONE && base == Decimal::ONE {
            return crate::exact::mul(q, price).map(Into::into);
        }
        Self::of(&[q, price], &[den, base])?
            .project(Rounding::HalfEven, true)
            .map(Into::into)
    }

    /// At five places the tolerance is 2000 raw units. Both integers
    /// bracketing the signed quotient must lie in the closed interval.
    pub(crate) fn within_slack(&self, observed: crate::Amount) -> Result<bool> {
        let center = i128::from(observed.to_raw());
        let s = self.scaled(
            self.e.saturating_add(5),
            U256::from_u128(i128::MAX.unsigned_abs()),
        )?;
        let mag =
            s.q.to_u128()
                .and_then(|v| i128::try_from(v).ok())
                .ok_or(ErrorKind::Overflow)?;
        let t = if self.negative { -mag } else { mag };
        let range = center - 2000..=center + 2000;
        Ok(range.contains(&t)
            && (s.exact || range.contains(&(t + if self.negative { -1 } else { 1 }))))
    }

    fn project(&self, rounding: Rounding, strict: bool) -> Result<Decimal> {
        use core::cmp::Ordering::{Equal, Greater, Less};
        const M: u128 = (1 << 96) - 1;
        if self.n.is_zero() {
            return Ok(Decimal::ZERO);
        }
        let overflow = || Error::from(ErrorKind::Overflow);
        // X = ⌊|v|·10^28⌋ < (M + 1)·10^28.
        let top = U256::from_u128(M + 1)
            .checked_mul_pow10(28)
            .ok_or_else(overflow)?;
        let s = self.scaled(self.e.saturating_add(28), top)?;
        let x = s.q;
        if x >= top {
            return Err(overflow());
        }
        // The finest grid 10^j (scale 28 − j) whose significand ⌊X/10^j⌋ fits.
        let mut j = 0u32;
        let mut bound = U256::from_u128(M + 1);
        while x >= bound {
            j += 1;
            bound = bound.checked_mul(10).ok_or_else(overflow)?;
        }
        let p = U256::pow10(j).ok_or_else(overflow)?;
        let (m, rest) = x.div_rem(p);
        let m = m.to_u128().ok_or_else(overflow)?;
        let scale = 28 - j;
        // Neighbours as (units of 10^-28, (significand, scale)).
        let mut lo = (m, scale);
        let mut band = false;
        if j > 0 {
            let alt = U256::from_u128(M)
                .checked_mul_pow10(j - 1)
                .ok_or_else(overflow)?;
            if alt
                > U256::from_u128(m)
                    .checked_mul_pow10(j)
                    .ok_or_else(overflow)?
            {
                lo = (M, scale + 1);
                band = true;
            }
        }
        let exact = s.exact && rest.is_zero() && !band;
        // Above MAX the neighbour is MAX + 1: picking it is an overflow.
        let hi = if m < M {
            (m + 1, scale)
        } else if scale > 0 {
            (m / 10 + 1, scale - 1)
        } else {
            (M + 1, 0)
        };
        let at = |(sig, sc): (u128, u32)| {
            U256::from_u128(sig)
                .checked_mul_pow10(28 - sc)
                .ok_or_else(overflow)
        };
        let pick = if exact {
            lo
        } else {
            // 2(X + f) against lo + hi, f ∈ [0, 1) the dropped rest.
            let sum = at(lo)?.checked_add(at(hi)?).ok_or_else(overflow)?;
            let twice = x.checked_add(x).ok_or_else(overflow)?;
            let vs_mid = if twice > sum {
                Greater
            } else if twice == sum {
                if s.exact { Equal } else { Greater }
            } else if twice.checked_add(U256::from_u128(1)) == Some(sum) {
                // 2f against 1.
                if s.exact { Less } else { s.half }
            } else {
                Less
            };
            let odd = band || lo.0 % 2 == 1;
            if rounding.rounds_up(odd, false, vs_mid) {
                hi
            } else {
                lo
            }
        };
        let (sig, sc) = pick;
        if sig > M {
            return Err(overflow());
        }
        let sig = i128::try_from(sig).map_err(|_| overflow())?;
        let d = Decimal::try_from_i128_with_scale(if self.negative { -sig } else { sig }, sc)
            .map_err(|_| overflow())?;
        if strict && !exact {
            if lo == (M, 0) {
                return Err(overflow());
            }
            return Err(ErrorKind::ExcessPrecision {
                value: d,
                decimals: u8::try_from(sc).map_err(|_| overflow())?,
            }
            .into());
        }
        Ok(d.normalize())
    }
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
            ErrorKind::ExcessPrecision { decimals: 1, .. }
        ));
        assert!(matches!(
            parse("70000000000000000000000000000.5").unwrap_err().kind(),
            ErrorKind::ExcessPrecision { decimals: 0, .. }
        ));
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
