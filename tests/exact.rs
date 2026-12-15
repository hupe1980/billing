//! `exact::{add, sub, mul}`: the mathematical result or a typed refusal, never a
//! value `Decimal` rounded to fit. Named regressions for the reported cases, and
//! properties against a 256-bit oracle that uses no `Decimal` arithmetic and
//! nothing from the crate.

use billing::{Decimal, ErrorKind, ExactDecimal, exact};
use proptest::prelude::*;
use rust_decimal::dec;
use std::cmp::Ordering;

// ── Named regressions ───────────────────────────────────────────────────────

/// SR-001, SR-004. Preserve scale and reject a nonzero 29th place.
#[test]
fn wire_precision_survives_until_settlement() {
    use billing::{Amount, AmountScale, Rounding};
    assert_eq!(size_of::<ExactDecimal>(), size_of::<Decimal>());
    let tiny = ExactDecimal::from(Decimal::new(1, 28));
    let price: ExactDecimal = "0.50".parse().unwrap();
    let quantity = tiny.checked_add(tiny).unwrap();
    let net = quantity.checked_mul(price).unwrap();
    assert_eq!(net.checked_sub(tiny).unwrap(), ExactDecimal::ZERO);
    assert_eq!(net.value().scale(), 28);
    assert_eq!(net, tiny);
    assert!(matches!(
        tiny.checked_mul(price).unwrap_err().kind(),
        ErrorKind::ExcessPrecision { .. }
    ));
    assert!(Amount::<18>::try_from(net).is_err());
    let delta = Amount::<8>::parse("-0.78518532").unwrap();
    assert_eq!(
        Amount::<8>::try_from(ExactDecimal::from(delta)).unwrap(),
        delta
    );
    let half: ExactDecimal = "1.005".parse().unwrap();
    assert!(Amount::<2>::try_from(half).is_err());
    let scale = AmountScale::new(2, Rounding::HalfAwayFromZero).unwrap();
    assert_eq!(scale.reduce::<2>(half.into()).unwrap().to_string(), "1.01");
    assert_eq!(price.checked_mul(quantity).unwrap().value().scale(), 28);
    assert_eq!(
        price
            .checked_mul(ExactDecimal::from(dec!(4)))
            .unwrap()
            .to_string(),
        "2.00"
    );
}

#[test]
fn fractional_overshoot_is_overflow_even_if_decimal_rounds_back() {
    for sign in [Decimal::ONE, -Decimal::ONE] {
        let edge = sign * Decimal::MAX;
        let tenth = sign * dec!(0.1);
        for result in [
            exact::add(edge, tenth),
            exact::add(tenth, edge),
            exact::sub(edge, -tenth),
            exact::mul(sign * dec!(2.3), dec!(34447027180114929388497369711)),
        ] {
            assert_eq!(result.unwrap_err().kind(), &ErrorKind::Overflow);
        }
        assert!(matches!(
            exact::mul(sign * dec!(1.1), dec!(72025602285694852357767227577))
                .unwrap_err()
                .kind(),
            ErrorKind::ExcessPrecision { .. }
        ));
    }
}

/// SR-002, SR-003. Text uses the same strict grammar with or without serde.
#[test]
fn strict_wire_text() {
    for s in ["1_000", "1e2", ".1", "1.", " 0", "１２", "1\n"] {
        assert!(matches!(
            s.parse::<ExactDecimal>().unwrap_err().kind(),
            ErrorKind::Malformed { .. }
        ));
    }
    let zeros = "0".repeat(65_536);
    for (tail, expected) in [("1.50", "1.50"), (".01", "0.01"), ("", "0")] {
        let text = format!("{zeros}{tail}");
        assert_eq!(text.parse::<ExactDecimal>().unwrap().to_string(), expected);
    }
    let max = Decimal::MAX;
    let x = format!("{max}.{}", "0".repeat(8192))
        .parse::<ExactDecimal>()
        .unwrap();
    assert_eq!(x.value(), max);
    assert_eq!(format!("{x:.3}"), format!("{max}.000"));
    assert_eq!(
        format!("{max}.1")
            .parse::<ExactDecimal>()
            .unwrap_err()
            .kind(),
        &ErrorKind::Overflow
    );
    for s in [
        "10000000000000000000000000000.1",
        "0.00000000000000000000000000001",
    ] {
        assert!(matches!(
            s.parse::<ExactDecimal>().unwrap_err().kind(),
            ErrorKind::ExcessPrecision { .. }
        ));
    }
}

/// SR-002. JSON numbers must never pass through floating point.
#[cfg(feature = "serde")]
#[test]
fn wire_strings_only() {
    for s in [
        "1.50",
        "-0.0000000000000000000000000001",
        "79228162514264337593543950335",
    ] {
        let json = format!("\"{s}\"");
        let value: ExactDecimal = serde_json::from_str(&json).unwrap();
        assert_eq!(serde_json::to_string(&value).unwrap(), json);
    }
    for bad in [
        "1.50",
        "null",
        "\"1e0\"",
        "\"0.00000000000000000000000000001\"",
    ] {
        assert!(serde_json::from_str::<ExactDecimal>(bad).is_err());
    }
}

#[test]
fn exact_values_are_decimals_own() {
    assert_eq!(exact::add(dec!(1.5), dec!(-0.25)).unwrap(), dec!(1.25));
    assert_eq!(exact::sub(dec!(1.5), dec!(-0.25)).unwrap(), dec!(1.75));
    assert_eq!(exact::mul(dec!(1.5), dec!(-0.25)).unwrap(), dec!(-0.375));
    let ten = exact::mul(dec!(2.50), dec!(4)).unwrap();
    assert_eq!((ten, ten.scale()), (dec!(10), 2));
    let three = exact::add(dec!(1.50), dec!(1.50)).unwrap();
    assert_eq!((three, three.scale()), (dec!(3), 2));
}

/// mako: `Decimal::MAX − 0.1` is in range but needs 30 digits.
#[test]
fn max_minus_a_tenth_is_excess_precision() {
    assert_eq!(
        exact::sub(Decimal::MAX, dec!(0.1)).unwrap_err().kind(),
        &ErrorKind::ExcessPrecision {
            value: Decimal::MAX,
            decimals: 0
        }
    );
}

/// mako: `1e-28 × 0.5` needs 29 decimals.
#[test]
fn a_29th_decimal_is_excess_precision() {
    let err = exact::mul(Decimal::new(1, 28), dec!(0.5)).unwrap_err();
    assert!(matches!(
        err.kind(),
        ErrorKind::ExcessPrecision { decimals: 28, .. }
    ));
    // 1.5 × 3e-28 = 4.5e-28: Decimal says 4e-28.
    assert!(exact::mul(dec!(1.5), Decimal::new(3, 28)).is_err());
}

#[test]
fn past_the_range_is_overflow() {
    assert_eq!(
        exact::add(Decimal::MAX, dec!(1)).unwrap_err().kind(),
        &ErrorKind::Overflow
    );
    assert_eq!(
        exact::mul(Decimal::MAX, dec!(2)).unwrap_err().kind(),
        &ErrorKind::Overflow
    );
    assert_eq!(
        exact::sub(Decimal::MIN, dec!(1)).unwrap_err().kind(),
        &ErrorKind::Overflow
    );
}

#[test]
fn trailing_zeros_past_28_decimals_carry_nothing() {
    assert_eq!(
        exact::mul(dec!(0.00000000000002), dec!(0.000000000000005)).unwrap(),
        Decimal::new(1, 28)
    );
    // A zero written at scale 28 does not push MAX out of range.
    assert_eq!(
        exact::add(Decimal::MAX, Decimal::new(0, 28)).unwrap(),
        Decimal::MAX
    );
}

/// 0.17's private product refused this: normalised mantissas 2^90 and 5^38
/// multiply past `i128`, yet the product is 2^52 · 10^38 — exact at scale 18.
#[test]
fn a_product_past_i128_with_trailing_zeros_is_exact() {
    let a = Decimal::from_i128_with_scale(1i128 << 90, 28);
    let b = Decimal::from_i128_with_scale(5i128.pow(38), 28);
    let p = exact::mul(a, b).unwrap();
    assert_eq!(p, Decimal::from_i128_with_scale(1i128 << 52, 18));
    // The sign survives the 256-bit path.
    assert_eq!(exact::mul(-a, b).unwrap(), -p);
    assert_eq!(exact::mul(-a, -b).unwrap(), p);
}

/// en16931, 2026-12-03: exact products whose stripped 256-bit mantissa lands in
/// [2^127, 2^128) were refused (0.19.0) although `Decimal` holds them.
#[test]
fn a_product_between_2_pow_127_and_2_pow_128_is_exact() {
    for (a, b, p) in [
        (
            dec!(30517578125000.000000000000),
            dec!(10995116277760),
            dec!(335544320000000000000000000.00),
        ),
        (
            dec!(472236648286964521369600),
            dec!(40000.000000000000000000000),
            dec!(18889465931478580854784000000),
        ),
        (
            dec!(24999999975),
            dec!(6866455078125000.000000000000),
            dec!(171661376781463623046875000.00),
        ),
    ] {
        for (x, y, want) in [(a, b, p), (-a, b, -p), (a, -b, -p), (-a, -b, p)] {
            let got = exact::mul(x, y).unwrap();
            assert_eq!((got, got.scale()), (want, want.scale()), "{x} × {y}");
        }
    }
}

/// 0.19.0 returned these at another scale than `Decimal` (values were right).
#[test]
fn a_result_has_decimals_own_scale() {
    let (a, b) = (
        dec!(156250.000000000000000000),
        dec!(2596058650764609350604279112.0),
    );
    let sum = exact::add(a, b).unwrap();
    assert_eq!(
        (sum, sum.scale()),
        (dec!(2596058650764609350604435362.0), 1)
    );
    let zero = exact::mul(dec!(0), dec!(0.00)).unwrap();
    assert_eq!((zero, zero.scale()), (Decimal::ZERO, 0));
}

/// `Decimal` drops two digits to fit this sum; they are `.5 + .50 = 1.00`, so the
/// sum is exact although neither operand's last digit is zero.
#[test]
fn dropped_digits_of_two_scales_can_cancel() {
    let a = dec!(7900000000000000000000000000.5);
    let b = dec!(40000000000000000000000000.50);
    let sum = exact::add(a, b).unwrap();
    assert_eq!((sum, sum.scale()), (dec!(7940000000000000000000000001), 0));
    // One unit at the last place more, and it is not.
    assert!(exact::add(a, b + Decimal::new(1, 2)).is_err());
}

#[test]
fn the_range_edges_of_a_product() {
    assert_eq!(
        exact::mul(Decimal::MIN, Decimal::MIN).unwrap_err().kind(),
        &ErrorKind::Overflow
    );
    assert_eq!(exact::mul(Decimal::MAX, dec!(-1)).unwrap(), Decimal::MIN);
    let tiny = Decimal::new(1, 28);
    assert!(matches!(
        exact::mul(tiny, tiny).unwrap_err().kind(),
        ErrorKind::ExcessPrecision { .. }
    ));
    // A zero factor is exact at any scale; the scale is Decimal's own.
    let zero = exact::mul(Decimal::new(0, 20), Decimal::new(0, 20)).unwrap();
    assert_eq!(zero, Decimal::ZERO);
    assert_eq!(
        Some(zero),
        Decimal::new(0, 20).checked_mul(Decimal::new(0, 20))
    );
}

// ── The oracle ──────────────────────────────────────────────────────────────
//
// The mathematical product or sum of two `Decimal`s in four `u64` limbs (two
// 96-bit mantissas multiply below 2^192; one aligned to scale 28 stays below
// 2^190), fitted the way a `Decimal` must hold it: trailing zeros go only while
// the scale is past 28 or the mantissa is 2^96 or more. Adapted from en16931's
// `arith_oracle.rs`.

/// A magnitude below 2^256, least significant limb first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Wide([u64; 4]);

#[allow(clippy::cast_possible_truncation)] // splitting into limbs
impl Wide {
    const fn from_u128(v: u128) -> Self {
        Self([v as u64, (v >> 64) as u64, 0, 0])
    }

    fn product(a: u128, b: u128) -> Self {
        let (a, b) = (Self::from_u128(a).0, Self::from_u128(b).0);
        let mut r = [0u64; 4];
        for i in 0..2 {
            let mut carry = 0u128;
            for j in 0..2 {
                let t = u128::from(r[i + j]) + u128::from(a[i]) * u128::from(b[j]) + carry;
                r[i + j] = t as u64;
                carry = t >> 64;
            }
            r[i + 2] = carry as u64;
        }
        Self(r)
    }

    fn times10(self) -> Self {
        let mut r = [0u64; 4];
        let mut carry = 0u128;
        for (out, limb) in r.iter_mut().zip(self.0) {
            let t = u128::from(limb) * 10 + carry;
            *out = t as u64;
            carry = t >> 64;
        }
        assert_eq!(carry, 0);
        Self(r)
    }

    fn plus(self, o: Self) -> Self {
        let (mut r, mut carry) = ([0u64; 4], false);
        for (i, out) in r.iter_mut().enumerate() {
            let (s, c1) = self.0[i].overflowing_add(o.0[i]);
            let (s, c2) = s.overflowing_add(u64::from(carry));
            (*out, carry) = (s, c1 || c2);
        }
        assert!(!carry);
        Self(r)
    }

    /// `self − o` for `self ≥ o`.
    fn minus(self, o: Self) -> Self {
        let (mut r, mut borrow) = ([0u64; 4], false);
        for (i, out) in r.iter_mut().enumerate() {
            let (d, b1) = self.0[i].overflowing_sub(o.0[i]);
            let (d, b2) = d.overflowing_sub(u64::from(borrow));
            (*out, borrow) = (d, b1 || b2);
        }
        assert!(!borrow);
        Self(r)
    }

    fn div10(self) -> (Self, u64) {
        let (mut q, mut rem) = ([0u64; 4], 0u128);
        for i in (0..4).rev() {
            let cur = (rem << 64) | u128::from(self.0[i]);
            q[i] = (cur / 10) as u64;
            rem = cur % 10;
        }
        (Self(q), rem as u64)
    }
}

impl Ord for Wide {
    fn cmp(&self, o: &Self) -> Ordering {
        self.0.iter().rev().cmp(o.0.iter().rev())
    }
}

impl PartialOrd for Wide {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

/// `±magnitude · 10^-scale`, exactly.
struct Exact {
    negative: bool,
    magnitude: Wide,
    scale: u32,
}

fn magnitude(d: Decimal) -> Wide {
    Wide::from_u128(d.mantissa().unsigned_abs())
}

impl Exact {
    fn product(a: Decimal, b: Decimal) -> Self {
        Self {
            negative: (a.mantissa() < 0) != (b.mantissa() < 0),
            magnitude: Wide::product(a.mantissa().unsigned_abs(), b.mantissa().unsigned_abs()),
            scale: a.scale() + b.scale(),
        }
    }

    fn sum(a: Decimal, b: Decimal) -> Self {
        let scale = a.scale().max(b.scale());
        let up = |d: Decimal| (d.scale()..scale).fold(magnitude(d), |w, _| w.times10());
        let (na, ma, nb, mb) = (a.mantissa() < 0, up(a), b.mantissa() < 0, up(b));
        let (negative, magnitude) = if na == nb {
            (na, ma.plus(mb))
        } else if ma >= mb {
            (na, ma.minus(mb))
        } else {
            (nb, mb.minus(ma))
        };
        Self {
            negative,
            magnitude,
            scale,
        }
    }
}

/// What a `Decimal` can say about an exact value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    Value(Decimal),
    /// `|x| > MAX`.
    Range,
    /// `|x| ≤ MAX`, but more digits than a `Decimal` carries.
    Places,
}

/// 2^96, one past the largest mantissa.
const LIMIT: Wide = Wide([0, 1 << 32, 0, 0]);

fn expect(e: &Exact) -> Expected {
    let (mut m, mut s) = (e.magnitude, e.scale);
    while s > 0 && (s > 28 || m >= LIMIT) {
        let (q, r) = m.div10();
        if r != 0 {
            break;
        }
        (m, s) = (q, s - 1);
    }
    if s <= 28 && m < LIMIT {
        let v = i128::from(m.0[0]) | (i128::from(m.0[1]) << 64);
        return Expected::Value(Decimal::from_i128_with_scale(
            if e.negative { -v } else { v },
            s,
        ));
    }
    let (mut whole, mut fraction) = (e.magnitude, false);
    for _ in 0..e.scale {
        let (q, r) = whole.div10();
        fraction |= r != 0;
        whole = q;
    }
    match whole.cmp(&LIMIT.minus(Wide::from_u128(1))) {
        Ordering::Less => Expected::Places,
        Ordering::Equal if !fraction => Expected::Places,
        Ordering::Equal => Expected::Range,
        Ordering::Greater => Expected::Range,
    }
}

/// `got` is the oracle's value (and `Decimal`'s, scale included), or a refusal
/// the oracle says is owed, carrying what `Decimal` itself would answer.
fn agrees(got: &billing::Result<Decimal>, want: Expected, rounded: Option<Decimal>) -> bool {
    match (got, want) {
        (Ok(d), Expected::Value(v)) => {
            *d == v && rounded.is_some_and(|r| r == *d && r.scale() == d.scale())
        }
        (Err(e), Expected::Range | Expected::Places) => match e.kind() {
            ErrorKind::Overflow => want == Expected::Range,
            ErrorKind::ExcessPrecision { value, decimals } => {
                want != Expected::Range
                    && rounded == Some(*value)
                    && u32::from(*decimals) == value.scale()
            }
            _ => false,
        },
        _ => false,
    }
}

/// Everyday, full 96-bit, `2^a · 5^b` mantissas (whose products carry the
/// trailing zeros that bring a product past 2^127 back into range), and the
/// fixed points.
fn any_decimal() -> impl Strategy<Value = Decimal> {
    prop_oneof![
        (any::<i64>(), 0u32..=28).prop_map(|(m, s)| Decimal::new(m, s)),
        (
            any::<u32>(),
            any::<u32>(),
            any::<u32>(),
            any::<bool>(),
            0u32..=28
        )
            .prop_map(|(lo, mid, hi, neg, s)| Decimal::from_parts(lo, mid, hi, neg, s)),
        (0u32..=41, 0u32..=95, 0u32..=28, any::<bool>()).prop_map(|(p5, p2, s, neg)| {
            let five = 5u128.pow(p5);
            let room = 96 - (128 - five.leading_zeros());
            let m = i128::try_from(five << (p2 % (room + 1))).unwrap();
            Decimal::from_i128_with_scale(if neg { -m } else { m }, s)
        }),
        prop::sample::select(vec![
            Decimal::ZERO,
            Decimal::new(0, 2),
            Decimal::new(0, 28),
            Decimal::ONE,
            Decimal::new(1, 28),
            Decimal::new(-1, 28),
            Decimal::MAX,
            Decimal::MIN,
        ]),
    ]
}

fn config() -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000);
    ProptestConfig::with_cases(cases)
}

// ── Properties ──────────────────────────────────────────────────────────────

proptest! {
    #![proptest_config(config())]

    /// SR-001: a product is the exact value or an owed refusal.
    #[test]
    fn mul_matches_the_oracle(a in any_decimal(), b in any_decimal()) {
        let (got, want) = (exact::mul(a, b), expect(&Exact::product(a, b)));
        let typed = ExactDecimal::from(a).checked_mul(b.into()).map(Decimal::from);
        prop_assert!(agrees(&typed, want, a.checked_mul(b)));
        prop_assert!(agrees(&got, want, a.checked_mul(b)), "{a} × {b}: {got:?}, oracle {want:?}");
    }

    /// SR-002: likewise a sum and a difference.
    #[test]
    fn add_and_sub_match_the_oracle(a in any_decimal(), b in any_decimal()) {
        let (got, want) = (exact::add(a, b), expect(&Exact::sum(a, b)));
        let typed = ExactDecimal::from(a).checked_add(b.into()).map(Decimal::from);
        prop_assert!(agrees(&typed, want, a.checked_add(b)));
        prop_assert!(agrees(&got, want, a.checked_add(b)), "{a} + {b}: {got:?}, oracle {want:?}");
        let (got, want) = (exact::sub(a, b), expect(&Exact::sum(a, -b)));
        let typed = ExactDecimal::from(a).checked_sub(b.into()).map(Decimal::from);
        prop_assert!(agrees(&typed, want, a.checked_sub(b)));
        prop_assert!(agrees(&got, want, a.checked_sub(b)), "{a} − {b}: {got:?}, oracle {want:?}");
    }

    /// SR-003: sub is add of the negation; x − x is zero.
    #[test]
    fn sub_is_add_of_the_negation(a in any_decimal(), b in any_decimal()) {
        prop_assert_eq!(exact::sub(a, b).ok(), exact::add(a, -b).ok());
        prop_assert_eq!(exact::sub(a, a).unwrap(), Decimal::ZERO);
    }
}

/// The oracle on values checked by hand.
#[test]
fn the_oracle_fits_and_classifies() {
    let max = Wide::from_u128((1 << 96) - 1);
    let at = |magnitude: Wide, scale: u32| Exact {
        negative: false,
        magnitude,
        scale,
    };
    assert_eq!(expect(&at(max, 0)), Expected::Value(Decimal::MAX));
    assert_eq!(
        expect(&at(max.times10().plus(Wide::from_u128(5)), 1)),
        Expected::Range
    );
    assert_eq!(
        expect(&at(max.plus(Wide::from_u128(1)), 0)),
        Expected::Range
    );
    assert_eq!(expect(&at(Wide::from_u128(1), 29)), Expected::Places);
    let eleven = (0..28).fold(Wide::from_u128(11), |w, _| w.times10());
    assert_eq!(expect(&at(eleven, 28)), Expected::Value(dec!(11)));
    assert_eq!(
        expect(&Exact::product(
            dec!(30517578125000.000000000000),
            dec!(10995116277760)
        )),
        Expected::Value(dec!(335544320000000000000000000))
    );
    assert_eq!(
        expect(&Exact::sum(Decimal::new(-0, 3), Decimal::ZERO)),
        Expected::Value(Decimal::ZERO)
    );
}
