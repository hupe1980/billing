//! `Rounding::ratio`: `Π num / Π den` rounded once onto the `Decimal`s. Named
//! regressions (mako's proration rows, the mantissa band, false overflows) and
//! properties against an oracle that uses its own big integers, no `Decimal`
//! arithmetic and nothing from the crate but the call under test.

use billing::{Amount, AmountScale, Decimal, ErrorKind, Rounding};
use proptest::prelude::*;
use rust_decimal::dec;
use std::cmp::Ordering;

const MODES: [Rounding; 4] = [
    Rounding::HalfAwayFromZero,
    Rounding::HalfEven,
    Rounding::AwayFromZero,
    Rounding::TowardZero,
];
/// The largest `Decimal` mantissa, 2^96 − 1.
const M: u128 = (1 << 96) - 1;

fn d(m: i128, s: u32) -> Decimal {
    Decimal::from_i128_with_scale(m, s)
}

fn kind(r: billing::Result<Decimal>) -> ErrorKind {
    r.unwrap_err().kind().clone()
}

// ── Named regressions ───────────────────────────────────────────────────────

/// mako's request (FEEDBACK_BILLING, 2026-12-05), rows re-derived.
#[test]
fn makos_rows() {
    for m in MODES {
        assert_eq!(
            m.ratio(&[dec!(-31), dec!(16)], &[dec!(31)]).unwrap(),
            dec!(-16)
        );
        assert_eq!(
            m.ratio(&[Decimal::MAX, dec!(31)], &[dec!(31)]).unwrap(),
            Decimal::MAX
        );
    }
    let third = |m: Rounding| m.ratio(&[dec!(1)], &[dec!(31)]).unwrap();
    assert_eq!(
        third(Rounding::HalfEven),
        dec!(0.0322580645161290322580645161)
    );
    assert_eq!(
        third(Rounding::HalfAwayFromZero),
        dec!(0.0322580645161290322580645161)
    );
    assert_eq!(
        third(Rounding::TowardZero),
        dec!(0.0322580645161290322580645161)
    );
    assert_eq!(
        third(Rounding::AwayFromZero),
        dec!(0.0322580645161290322580645162)
    );
    // Terminating past 28 decimals: rounded, not refused.
    let half = |m: Rounding| {
        m.ratio(&[dec!(1.0000000000000000000000000001)], &[dec!(2)])
            .unwrap()
    };
    assert_eq!(half(Rounding::HalfEven), dec!(0.5));
    assert_eq!(
        half(Rounding::HalfAwayFromZero),
        dec!(0.5000000000000000000000000001)
    );
    // Below 1e-28: rounded like any other quotient.
    let tiny = |m: Rounding| m.ratio(&[d(1, 28), dec!(16)], &[dec!(31)]).unwrap();
    assert_eq!(tiny(Rounding::HalfEven), d(1, 28));
    assert_eq!(tiny(Rounding::TowardZero), Decimal::ZERO);
    assert!(!tiny(Rounding::TowardZero).is_sign_negative());
}

/// mako's `prorated_fee` tests, computed through `Rounding::ratio`.
#[test]
fn makos_prorated_fee_tests() {
    let r = Rounding::HalfAwayFromZero;
    assert_eq!(
        kind(r.ratio(&[Decimal::MAX, dec!(32)], &[dec!(31)])),
        ErrorKind::Overflow
    );
    let min = Decimal::from(i64::MIN);
    assert_eq!(r.ratio(&[Decimal::MIN, min], &[min]).unwrap(), Decimal::MIN);
    assert_eq!(
        r.ratio(&[dec!(-2), dec!(1)], &[dec!(3)]).unwrap(),
        dec!(-0.6666666666666666666666666667)
    );
    assert_eq!(
        kind(r.ratio(&[dec!(1)], &[dec!(0)])),
        ErrorKind::DivisionByZero
    );
    // 7922816251426433759354395033.571…: the finer neighbour MAX·10⁻¹ is nearer.
    assert_eq!(
        r.ratio(&[dec!(55459713759985036315480765235)], &[dec!(7)])
            .unwrap(),
        d(M as i128, 1)
    );
}

/// Just above `(2^96 − 1)·10^-s` the neighbour below is on the finer grid.
#[test]
fn the_mantissa_band() {
    use Rounding::*;
    let fine = |s: u32| d(M as i128, s + 1);
    let coarse = |s: u32| d(M as i128 / 10 + 1, s);
    for s in [0, 1, 13, 27] {
        // …033.571·10^-s: nearer the fine neighbour.
        let low = [d(55459713759985036315480765235, s)];
        // …033.857·10^-s: nearer the coarse one.
        let high = [d(55459713759985036315480765237, s)];
        // …033.75·10^-s: a tie between them.
        let tie = [d(31691265005705735037417580135, s)];
        for (m, l, h, t) in [
            (TowardZero, fine(s), fine(s), fine(s)),
            (AwayFromZero, coarse(s), coarse(s), coarse(s)),
            (HalfAwayFromZero, fine(s), coarse(s), coarse(s)),
            (HalfEven, fine(s), coarse(s), coarse(s)),
        ] {
            assert_eq!(m.ratio(&low, &[dec!(7)]).unwrap(), l, "{m:?} low s={s}");
            assert_eq!(m.ratio(&high, &[dec!(7)]).unwrap(), h, "{m:?} high s={s}");
            assert_eq!(m.ratio(&tie, &[dec!(4)]).unwrap(), t, "{m:?} tie s={s}");
            assert_eq!(m.ratio(&[-low[0]], &[dec!(7)]).unwrap(), -l, "{m:?} sign");
        }
    }
}

/// Between `MAX` and `MAX + 1` the next value up is `MAX + 1`: a mode that
/// picks it overflows.
#[test]
fn the_top_of_the_range() {
    use Rounding::*;
    let max = Decimal::MAX;
    // MAX + ¼, MAX + ½, MAX + ¾ as factor lists (2^98 − 3 = 11·37·414503·…).
    let quarter = [
        dec!(11),
        dec!(37),
        dec!(414503),
        dec!(1878527199671292500221),
    ];
    let half = [dec!(11447), dec!(13842607235828485645766393)];
    let three = [
        dec!(3),
        dec!(43),
        dec!(127),
        dec!(19343993777516776559493121),
    ];
    let over = ErrorKind::Overflow;
    for (m, q, h, t) in [
        (TowardZero, Ok(max), Ok(max), Ok(max)),
        (
            AwayFromZero,
            Err(over.clone()),
            Err(over.clone()),
            Err(over.clone()),
        ),
        (
            HalfAwayFromZero,
            Ok(max),
            Err(over.clone()),
            Err(over.clone()),
        ),
        // A tie goes to the even neighbour MAX + 1: MAX is odd.
        (HalfEven, Ok(max), Err(over.clone()), Err(over.clone())),
    ] {
        let r = |num: &[Decimal], k: Decimal| m.ratio(num, &[k]).map_err(|e| e.kind().clone());
        assert_eq!(r(&quarter, dec!(4)), q, "{m:?} MAX + 1/4");
        assert_eq!(r(&half, dec!(2)), h, "{m:?} MAX + 1/2");
        assert_eq!(r(&three, dec!(4)), t, "{m:?} MAX + 3/4");
        assert_eq!(
            kind(m.ratio(&[max, dec!(4)], &[dec!(3)])),
            ErrorKind::Overflow
        );
        assert_eq!(m.ratio(&[max, dec!(2)], &[dec!(2)]).unwrap(), max);
        assert_eq!(m.ratio(&[Decimal::MIN], &[dec!(1)]).unwrap(), Decimal::MIN);
    }
}

#[test]
fn zero_sign_and_empty_lists() {
    for m in MODES {
        assert_eq!(m.ratio(&[], &[]).unwrap(), Decimal::ONE);
        assert_eq!(
            m.ratio(&[dec!(0.000)], &[d(1, 28), d(1, 28)]).unwrap(),
            Decimal::ZERO
        );
        assert_eq!(m.ratio(&[dec!(-3)], &[dec!(-4)]).unwrap(), dec!(0.75));
        assert_eq!(m.ratio(&[dec!(3)], &[dec!(-4)]).unwrap(), dec!(-0.75));
        assert_eq!(
            kind(m.ratio(&[], &[dec!(2), dec!(0)])),
            ErrorKind::DivisionByZero
        );
        // Normalised: no trailing zeros.
        assert_eq!(m.ratio(&[dec!(2.50)], &[dec!(1)]).unwrap().scale(), 1);
        let z = m.ratio(&[d(-1, 28)], &[dec!(3)]).unwrap();
        if z.is_zero() {
            assert!(!z.is_sign_negative());
        }
    }
}

/// An intermediate product never refuses a value that fits.
#[test]
fn no_false_overflow() {
    let max = Decimal::MAX;
    for m in MODES {
        assert_eq!(m.ratio(&[max, max, max], &[max, max]).unwrap(), max);
        assert_eq!(
            m.ratio(&[max, max, dec!(7)], &[max, max, d(1, 28)])
                .unwrap(),
            dec!(70000000000000000000000000000)
        );
    }
    // reduce_ratio shares the core (it refused all three before 0.20).
    let s = AmountScale::EN16931;
    let a: Amount = s
        .reduce_ratio(&[max, max, dec!(7)], &[max, max, dec!(3)])
        .unwrap();
    assert_eq!(s.decimal(a).unwrap(), dec!(2.33));
    let b: Amount = s.reduce_ratio(&[max, max, max], &[max, max, max]).unwrap();
    assert_eq!(s.decimal(b).unwrap(), dec!(1.00));
    let c: Amount = s.reduce_ratio(&[dec!(1)], &[d(1, 28), max, max]).unwrap();
    assert_eq!(s.decimal(c).unwrap(), dec!(0.00));
}

/// Work is linear in the number of factors.
#[test]
fn many_factors() {
    let twos = vec![dec!(2); 100_000];
    let threes = vec![dec!(3); 100_000];
    for m in MODES {
        assert_eq!(m.ratio(&twos, &twos).unwrap(), Decimal::ONE);
        assert_eq!(kind(m.ratio(&threes, &twos)), ErrorKind::Overflow);
        assert_eq!(kind(m.ratio(&twos, &threes)), ErrorKind::Overflow);
        let tenths = vec![dec!(0.1); 100_000];
        assert_eq!(kind(m.ratio(&[dec!(1)], &tenths)), ErrorKind::Overflow);
        let r = m.ratio(&tenths, &[dec!(1)]).unwrap();
        assert!(r.is_zero() || r == d(1, 28));
        // 1/MAX rounds to 0 under every mode but AwayFromZero.
        let inv = m
            .ratio(&[Decimal::MAX, Decimal::MAX], &[Decimal::MAX; 3])
            .unwrap();
        assert_eq!(
            inv,
            if m == Rounding::AwayFromZero {
                d(1, 28)
            } else {
                Decimal::ZERO
            }
        );
        // A denominator past 256 bits: tiny, not refused.
        let far = m.ratio(&[dec!(7)], &[Decimal::MAX; 4]).unwrap();
        assert_eq!(
            far,
            if m == Rounding::AwayFromZero {
                d(1, 28)
            } else {
                Decimal::ZERO
            }
        );
    }
}

// ── The oracle ──────────────────────────────────────────────────────────────

/// An unsigned big integer: little-endian 32-bit limbs, no trailing zeros.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Big(Vec<u32>);

impl Big {
    fn from(mut v: u128) -> Self {
        let mut l = Vec::new();
        while v > 0 {
            l.push(v as u32);
            v >>= 32;
        }
        Big(l)
    }
    fn mul(&self, o: &Big) -> Big {
        let mut out = vec![0u64; self.0.len() + o.0.len() + 1];
        for (i, &a) in self.0.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &b) in o.0.iter().enumerate() {
                let t = out[i + j] + u64::from(a) * u64::from(b) + carry;
                out[i + j] = t & 0xffff_ffff;
                carry = t >> 32;
            }
            let mut k = i + o.0.len();
            while carry > 0 {
                let t = out[k] + carry;
                out[k] = t & 0xffff_ffff;
                carry = t >> 32;
                k += 1;
            }
        }
        let mut l: Vec<u32> = out.into_iter().map(|x| x as u32).collect();
        while l.last() == Some(&0) {
            l.pop();
        }
        Big(l)
    }
    fn add(&self, o: &Big) -> Big {
        let n = self.0.len().max(o.0.len());
        let mut l = Vec::with_capacity(n + 1);
        let mut carry = 0u64;
        for i in 0..n {
            let t = u64::from(*self.0.get(i).unwrap_or(&0))
                + u64::from(*o.0.get(i).unwrap_or(&0))
                + carry;
            l.push(t as u32);
            carry = t >> 32;
        }
        if carry > 0 {
            l.push(carry as u32);
        }
        Big(l)
    }
    fn pow10(n: u32) -> Big {
        (0..n).fold(Big::from(1), |a, _| a.mul(&Big::from(10)))
    }
    fn cmp(&self, o: &Big) -> Ordering {
        self.0
            .len()
            .cmp(&o.0.len())
            .then_with(|| self.0.iter().rev().cmp(o.0.iter().rev()))
    }
}

/// A magnitude `a / b`.
struct Q {
    a: Big,
    b: Big,
}

impl Q {
    /// `|m|·10^-s` read from a `Decimal`'s parts.
    fn of(m: u128, s: u32) -> Q {
        Q {
            a: Big::from(m),
            b: Big::pow10(s),
        }
    }
    fn cmp(&self, o: &Q) -> Ordering {
        self.a.mul(&o.b).cmp(&o.a.mul(&self.b))
    }
    /// `2·self` against `x + y`.
    fn twice_cmp_sum(&self, x: &Q, y: &Q) -> Ordering {
        let lhs = self.a.mul(&x.b).mul(&y.b).add(&self.a.mul(&x.b).mul(&y.b));
        let rhs = x.a.mul(&y.b).add(&y.a.mul(&x.b)).mul(&self.b);
        lhs.cmp(&rhs)
    }
}

/// The finest representation `(m, s)` of `m·10^-s`.
fn finest(mut m: u128, mut s: u32) -> (u128, u32) {
    while s < 28 && m != 0 && m * 10 <= M {
        m *= 10;
        s += 1;
    }
    (m, s)
}

/// The next representable magnitude above `(m, s)` (finest form), if any.
fn up(m: u128, s: u32) -> Option<(u128, u32)> {
    if m < M {
        Some((m + 1, s))
    } else if s > 0 {
        Some((m / 10 + 1, s - 1))
    } else {
        None
    }
}

/// The next representable magnitude below `(m, s)` (finest form, m > 0).
fn down(m: u128, s: u32) -> (u128, u32) {
    let same = (m - 1, s);
    if s < 28 && Q::of(M, s + 1).cmp(&Q::of(m - 1, s)) == Ordering::Greater {
        (M, s + 1)
    } else {
        same
    }
}

/// Whether `(m, s)` is the even choice of a tie with `other`: on the coarser
/// of the two finest grids, a candidate off that grid loses; else parity.
fn even(r: (u128, u32), other: (u128, u32)) -> bool {
    let grid = r.1.min(other.1);
    let on = |(m, s): (u128, u32)| {
        let k = s - grid;
        let p = 10u128.pow(k);
        (m % p == 0).then_some(m / p)
    };
    match (on(r), on(other)) {
        (Some(a), Some(_)) => a % 2 == 0,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Check `got` against the exact quotient under `mode`.
fn check(
    num: &[Decimal],
    den: &[Decimal],
    mode: Rounding,
    got: billing::Result<Decimal>,
) -> Result<(), TestCaseError> {
    if den.iter().any(|x| x.mantissa() == 0) {
        prop_assert_eq!(kind(got), ErrorKind::DivisionByZero);
        return Ok(());
    }
    let part = |ds: &[Decimal]| {
        ds.iter().fold((Big::from(1), 0u32, false), |(m, s, n), x| {
            (
                m.mul(&Big::from(x.mantissa().unsigned_abs())),
                s + x.scale(),
                n ^ (x.mantissa() < 0),
            )
        })
    };
    let (nm, ns, nneg) = part(num);
    let (dm, ds, dneg) = part(den);
    let q = Q {
        a: nm.mul(&Big::pow10(ds)),
        b: dm.mul(&Big::pow10(ns)),
    };
    let negative = (nneg ^ dneg) && !q.a.0.is_empty();
    let max = Q::of(M, 0);
    let got = match got {
        Ok(v) => v,
        Err(e) => {
            prop_assert_eq!(e.kind(), &ErrorKind::Overflow);
            // Owed when |q| ≥ MAX + 1, or the mode rounds past MAX.
            let wide = |b: &Big| {
                b.cmp(&Big::from(1).mul(&Big(vec![0, 0, 0, 0, 0, 0, 0, 0, 1]))) != Ordering::Less
            };
            let over = wide(&nm)
                || wide(&dm)
                || q.cmp(&Q::of(M + 1, 0)) != Ordering::Less
                || match mode {
                    Rounding::TowardZero => false,
                    Rounding::AwayFromZero => q.cmp(&max) == Ordering::Greater,
                    _ => {
                        q.twice_cmp_sum(&max, &Q::of(M + 1, 0)) != Ordering::Less
                            && q.cmp(&max) == Ordering::Greater
                    }
                };
            prop_assert!(over, "refused a quotient that fits");
            return Ok(());
        }
    };
    prop_assert!(
        got.is_zero() || got.scale() == 0 || got.mantissa() % 10 != 0,
        "not normalised"
    );
    if got.is_zero() {
        prop_assert!(!got.is_sign_negative());
    } else {
        prop_assert_eq!(got.is_sign_negative(), negative, "sign");
    }
    let r = finest(got.mantissa().unsigned_abs(), got.scale());
    let rq = Q::of(r.0, r.1);
    match rq.cmp(&q) {
        Ordering::Equal => {}
        Ordering::Less => {
            // r below q: the next value up must lie above q. Past MAX the
            // next value is MAX + 1, which the half modes must refuse.
            let u = up(r.0, r.1).or(Some((M + 1, 0)));
            if let Some(u) = u {
                prop_assert_eq!(
                    Q::of(u.0, u.1).cmp(&q),
                    Ordering::Greater,
                    "a representable value lies between"
                );
            }
            match mode {
                Rounding::AwayFromZero => prop_assert!(false, "AwayFromZero went down"),
                Rounding::TowardZero => {}
                _ => {
                    if let Some(u) = u {
                        let mid = q.twice_cmp_sum(&rq, &Q::of(u.0, u.1));
                        prop_assert!(mid != Ordering::Greater, "nearer neighbour above");
                        if mid == Ordering::Equal {
                            prop_assert!(mode == Rounding::HalfEven && even(r, u), "tie went down");
                        }
                    }
                }
            }
        }
        Ordering::Greater => {
            prop_assert!(r.0 > 0);
            let dn = down(r.0, r.1);
            prop_assert_eq!(
                Q::of(dn.0, dn.1).cmp(&q),
                Ordering::Less,
                "a representable value lies between"
            );
            match mode {
                Rounding::TowardZero => prop_assert!(false, "TowardZero went up"),
                Rounding::AwayFromZero => {}
                _ => {
                    let mid = q.twice_cmp_sum(&rq, &Q::of(dn.0, dn.1));
                    prop_assert!(mid != Ordering::Less, "nearer neighbour below");
                    if mid == Ordering::Equal && mode == Rounding::HalfEven {
                        prop_assert!(even(r, dn), "tie to the odd neighbour");
                    }
                }
            }
        }
    }
    Ok(())
}

fn any_factor() -> impl Strategy<Value = Decimal> {
    let mantissa = prop_oneof![
        0u128..=40,
        (0u32..96, 0u32..41).prop_map(|(a, b)| 2u128
            .saturating_pow(a)
            .saturating_mul(5u128.saturating_pow(b))
            .min(M)),
        0u128..=M,
        Just(M),
        (1u128..=10).prop_map(|k| M - k),
    ];
    (mantissa, 0u32..=28, any::<bool>()).prop_map(|(m, s, neg)| {
        let m = m as i128;
        d(if neg { -m } else { m }, s)
    })
}

/// Quotients in the band: `10n/k ∈ (M, M + 5)` at a random scale.
fn band() -> impl Strategy<Value = (Vec<Decimal>, Vec<Decimal>)> {
    (2u128..=9, 0u128..5, 0u32..=27).prop_map(|(k, i, s)| {
        let n = (M * k / 10 + 1 + i).min(M);
        (vec![d(n as i128, s)], vec![d(k as i128, 0)])
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(10_000))]

    #[test]
    fn ratio_matches_the_oracle(
        num in prop::collection::vec(any_factor(), 0..=3),
        den in prop::collection::vec(any_factor(), 0..=3),
    ) {
        for mode in MODES {
            check(&num, &den, mode, mode.ratio(&num, &den))?;
        }
    }

    #[test]
    fn the_band_matches_the_oracle((num, den) in band()) {
        for mode in MODES {
            check(&num, &den, mode, mode.ratio(&num, &den))?;
        }
    }
}

/// The crate's own quotients share the core: no false overflow, one rounding.
#[test]
fn internal_quotients_round_once() {
    use billing::{Line, Price, Quantity, UnitPrice};
    // MAX × 31 / 31 overflowed `checked_mul` before 0.20.
    let line = Line::new(
        "fee",
        Quantity::new(Decimal::MAX, "C62"),
        UnitPrice::new(Price::new(dec!(31))).with_base_quantity(dec!(31)),
    );
    assert_eq!(line.exact_net().unwrap().value(), Decimal::MAX);
    // A 28-digit price over base 3: one half-even rounding.
    let third = Line::new(
        "kWh",
        Quantity::new(dec!(2), "KWH"),
        UnitPrice::new(Price::new(dec!(1.0000000000000000000000000001)))
            .with_base_quantity(dec!(3)),
    );
    assert_eq!(
        third.preview_net().unwrap(),
        Rounding::HalfEven
            .ratio(&[dec!(2), dec!(1.0000000000000000000000000001)], &[dec!(3)])
            .unwrap()
    );
}

#[test]
fn fixed_ratio_rounds_once() {
    fn check<const P: u8>() {
        for mode in MODES {
            for i in -19i64..=19 {
                let num = [Decimal::new(i, u32::from(P)), dec!(3)];
                let den = [dec!(2), dec!(3)];
                let got = Amount::<P>::from_ratio(&num, &den, mode).unwrap();
                let up = match mode {
                    Rounding::TowardZero => false,
                    Rounding::AwayFromZero | Rounding::HalfAwayFromZero => true,
                    Rounding::HalfEven => i.abs() % 4 == 3,
                };
                assert_eq!(got.to_raw(), i / 2 + i % 2 * i64::from(up));
                if P <= 5 {
                    assert_eq!(
                        got,
                        AmountScale::new(P, mode)
                            .unwrap()
                            .reduce_ratio::<P>(&num, &den)
                            .unwrap()
                    );
                }
            }
            for raw in [i64::MIN, i64::MAX] {
                assert_eq!(
                    Amount::<P>::from_ratio(&[Decimal::new(raw, u32::from(P))], &[], mode)
                        .unwrap()
                        .to_raw(),
                    raw
                );
            }
        }
    }
    check::<0>();
    check::<1>();
    check::<2>();
    check::<3>();
    check::<4>();
    check::<5>();
    check::<6>();
    check::<8>();
    check::<18>();
    let ratio = Amount::<18>::from_ratio;
    let mode = Rounding::HalfEven;
    assert_eq!(
        Amount::<8>::from_ratio(&[dec!(1)], &[dec!(3)], mode)
            .unwrap()
            .to_raw(),
        33333333
    );
    assert!(ratio(&[dec!(9)], &[], mode).is_ok());
    assert_eq!(
        ratio(&[dec!(10)], &[], mode).unwrap_err().kind(),
        &ErrorKind::Overflow
    );
    let num = [Decimal::MAX, Decimal::MAX, Decimal::MAX, Decimal::ZERO];
    assert_eq!(ratio(&num, &[], mode).unwrap(), Amount::ZERO);
    assert_eq!(
        ratio(&num, &[dec!(0)], mode).unwrap_err().kind(),
        &ErrorKind::DivisionByZero
    );
}
