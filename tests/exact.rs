//! `exact::{add, sub, mul}`: the mathematical result or a typed refusal, never a
//! value `Decimal` rounded to fit. Named regressions for the reported cases, and
//! properties against an `i128` oracle written independently of the crate.

use billing::{Decimal, ErrorKind, exact};
use proptest::prelude::*;
use rust_decimal::dec;

// ── Named regressions ───────────────────────────────────────────────────────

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

// ── Properties ──────────────────────────────────────────────────────────────

/// The oracle: `m · 10^-s` with trailing zeros stripped only as needed to fit
/// 28 decimals and 96 bits — plain `i128` arithmetic, none of the crate's.
fn oracle_fit(mut m: i128, mut s: u32) -> Option<(i128, u32)> {
    while s > 0 && (s > 28 || m.unsigned_abs() >= 1 << 96) && m % 10 == 0 {
        m /= 10;
        s -= 1;
    }
    (s <= 28 && m.unsigned_abs() < 1 << 96).then_some((m, s))
}

fn parts(d: Decimal) -> (i128, u32) {
    (d.mantissa(), d.scale())
}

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
        Just(Decimal::MAX),
        Just(Decimal::MIN),
        Just(Decimal::ZERO),
        Just(Decimal::new(1, 28)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(5_000))]

    /// SR-002: sums of mantissas below 2^40 at scales 0..=28 against the
    /// oracle, which aligns them in `i128` (cases it cannot align are skipped;
    /// the named regressions cover the edges).
    #[test]
    fn sum_matches_oracle(ma in -(1i64 << 40)..(1i64 << 40), sa in 0u32..=28,
                          mb in -(1i64 << 40)..(1i64 << 40), sb in 0u32..=28) {
        let (a, b) = (Decimal::new(ma, sa), Decimal::new(mb, sb));
        let s = sa.max(sb);
        let up = |m: i64, sm: u32| i128::from(m).checked_mul(10i128.pow(s - sm));
        let Some(want) = up(ma, sa).zip(up(mb, sb)).and_then(|(x, y)| x.checked_add(y)) else {
            return Ok(());
        };
        match (oracle_fit(want, s), exact::add(a, b)) {
            (Some(w), Ok(got)) => {
                prop_assert_eq!(parts(got), w);
                if let Some(d) = a.checked_add(b) {
                    prop_assert_eq!(parts(d), w, "Decimal is exact here, so equal with scale");
                }
            }
            (None, Err(_)) => {}
            (w, got) => prop_assert!(false, "{a} + {b}: oracle {w:?}, exact {got:?}"),
        }
    }

    /// SR-002: products of mantissas below 2^63 (the oracle's product fits
    /// `i128`) at scales 0..=28.
    #[test]
    fn product_matches_oracle(ma in any::<i64>(), sa in 0u32..=28, mb in any::<i64>(), sb in 0u32..=28) {
        let (a, b) = (Decimal::new(ma, sa), Decimal::new(mb, sb));
        let want = oracle_fit(i128::from(ma) * i128::from(mb), sa + sb);
        match (want, exact::mul(a, b)) {
            (Some(w), Ok(got)) => {
                prop_assert_eq!(parts(got), w);
                if let Some(d) = a.checked_mul(b) {
                    prop_assert_eq!(d, got, "Decimal is exact here");
                }
            }
            (None, Err(e)) => {
                // The refusal names what Decimal would have said.
                match (a.checked_mul(b), e.kind()) {
                    (None, ErrorKind::Overflow) => {}
                    (Some(r), ErrorKind::ExcessPrecision { value, .. }) => prop_assert_eq!(&r, value),
                    (r, k) => prop_assert!(false, "{a} × {b}: Decimal {r:?}, refusal {k:?}"),
                }
            }
            (w, got) => prop_assert!(false, "{a} × {b}: oracle {w:?}, exact {got:?}"),
        }
    }

    /// SR-004: no operation panics; an accepted result is consistent with
    /// `Decimal` (equal whenever `Decimal` agrees in value); sub is add of the
    /// negation; x − x is zero.
    #[test]
    fn exact_ops_never_panic(a in any_decimal(), b in any_decimal()) {
        for (got, dec) in [
            (exact::add(a, b), a.checked_add(b)),
            (exact::sub(a, b), a.checked_sub(b)),
            (exact::mul(a, b), a.checked_mul(b)),
        ] {
            match got {
                Ok(x) => prop_assert_eq!(Some(x), dec),
                Err(e) => {
                    let refused = matches!(e.kind(), ErrorKind::Overflow | ErrorKind::ExcessPrecision { .. });
                    prop_assert!(refused, "{:?}", e.kind());
                }
            }
        }
        prop_assert_eq!(exact::sub(a, b).ok(), exact::add(a, -b).ok());
        prop_assert_eq!(exact::sub(a, a).unwrap(), Decimal::ZERO);
    }
}
