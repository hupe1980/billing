//! `split_gross_lines`: one net per line of a gross-priced VAT group.

use billing::{
    Amount, AmountScale, ErrorKind, Location, Percent, Rounding, Vat, split_gross,
    split_gross_lines,
};
use proptest::prelude::*;
use rust_decimal::{Decimal, dec};

fn vat(rate: Decimal) -> Vat {
    if rate.is_zero() {
        Vat::zero_rated()
    } else {
        Vat::standard(Percent::new(rate)).unwrap()
    }
}

fn amounts(xs: &[&str]) -> Vec<Amount> {
    xs.iter().map(|x| Amount::parse(x).unwrap()).collect()
}

fn sum(xs: &[Amount]) -> Amount {
    xs.iter().copied().fold(Amount::ZERO, |a, b| a + b)
}

/// Units of `10^-decimals` of a value that fits.
fn units(d: Decimal, decimals: u8) -> i128 {
    let d = d.round_dp(u32::from(decimals));
    d.mantissa() * 10i128.pow(u32::from(decimals) - d.scale())
}

/// Oracle: `net` is the floor or ceiling of `g × 100 / (100 + r)` in units,
/// checked as `|net·(100 + r) − g·100| < 100 + r` over integers.
fn within_one_unit(g: Decimal, net: Amount, rate: Decimal, decimals: u8) -> bool {
    let r = rate.normalize();
    let s = r.scale();
    let den = (Decimal::ONE_HUNDRED + r).normalize();
    let den = den.mantissa() * 10i128.pow(s - den.scale());
    let num = units(g, decimals) * 100 * 10i128.pow(s);
    (units(net.to_decimal(), decimals) * den - num).abs() < den
}

/// `g·100·10^s mod D`: the remainder of the exact net, comparable across lines.
fn remainder(g: Decimal, rate: Decimal, decimals: u8) -> i128 {
    let base = (Decimal::ONE_HUNDRED + rate).normalize();
    (units(g, decimals) * 100 * 10i128.pow(base.scale())).rem_euclid(base.mantissa())
}

// ── telco's groups (FR-1) ─────────────────────────────────────────────────────

#[test]
fn telco_discount_group() {
    let lines = [dec!(49.99), dec!(4.99), dec!(-5.00)];
    let (nets, tax) = split_gross_lines(&lines, &vat(dec!(19)), AmountScale::EN16931).unwrap();
    assert_eq!(nets, amounts(&["42.01", "4.19", "-4.20"]));
    assert_eq!(tax, Amount::parse("7.98").unwrap());
    let (net, group_tax) = split_gross(dec!(49.98), &vat(dec!(19)), AmountScale::EN16931).unwrap();
    assert_eq!((sum(&nets), tax), (net, group_tax));
}

#[test]
fn telco_full_credit_group() {
    let v = vat(dec!(19));
    let (nets, tax) =
        split_gross_lines(&[dec!(10.00), dec!(-10.00)], &v, AmountScale::EN16931).unwrap();
    assert_eq!(nets, amounts(&["8.40", "-8.40"]));
    assert_eq!(tax, Amount::ZERO);
    let (nets, _) =
        split_gross_lines(&[dec!(-10.00), dec!(10.00)], &v, AmountScale::EN16931).unwrap();
    assert_eq!(nets, amounts(&["-8.40", "8.40"]));
}

#[test]
fn zero_rate_whole_quota_and_empty() {
    let (nets, tax) =
        split_gross_lines(&[dec!(3.33), dec!(-1)], &vat(dec!(0)), AmountScale::EN16931).unwrap();
    assert_eq!((nets, tax), (amounts(&["3.33", "-1"]), Amount::ZERO));

    // 11.90 at 19 % is exactly 10.00 net: untouched by the residual of its neighbour.
    let (nets, _) = split_gross_lines(
        &[dec!(11.90), dec!(0.05)],
        &vat(dec!(19)),
        AmountScale::EN16931,
    )
    .unwrap();
    assert_eq!(nets[0], Amount::parse("10.00").unwrap());

    assert_eq!(
        split_gross_lines(&[], &vat(dec!(19)), AmountScale::EN16931).unwrap(),
        (vec![], Amount::ZERO)
    );
}

/// telco's 0.18 loop: each share rounded alone, the whole residual to the largest
/// line. Ten lines of 0.05 put two units on one line; largest remainder does not.
#[test]
fn residual_to_the_largest_line_breaks_the_bound() {
    let lines = [dec!(0.05); 10];
    let rate = dec!(19);
    let (net, _) = split_gross(dec!(0.50), &vat(rate), AmountScale::EN16931).unwrap();
    let mut old: Vec<Decimal> = lines
        .iter()
        .map(|g| (g * net.to_decimal() / dec!(0.50)).round_dp(2))
        .collect();
    let residual = net.to_decimal() - old.iter().sum::<Decimal>();
    old[0] += residual;
    assert_eq!(old[0], dec!(0.06));
    assert!(!within_one_unit(
        lines[0],
        Amount::from_decimal(old[0]).unwrap(),
        rate,
        2
    ));

    let (nets, _) = split_gross_lines(&lines, &vat(rate), AmountScale::EN16931).unwrap();
    assert_eq!(sum(&nets), net);
    assert!(
        nets.iter()
            .all(|n| within_one_unit(dec!(0.05), *n, rate, 2))
    );
    assert_eq!(nets[..3], amounts(&["0.05", "0.05", "0.04"])[..]);
}

// ── refusals ─────────────────────────────────────────────────────────────────

#[test]
fn a_line_finer_than_the_scale_is_located() {
    let e = split_gross_lines(
        &[dec!(1), dec!(0.001)],
        &vat(dec!(19)),
        AmountScale::EN16931,
    )
    .unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::ExcessPrecision { .. }), "{e}");
    assert_eq!(e.location(), Some(&Location::Line(1)));
}

#[test]
fn a_sum_past_the_amount_range_is_overflow() {
    let big = dec!(90000000000000);
    let e = split_gross_lines(&[big, big], &vat(dec!(19)), AmountScale::EN16931).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::Overflow);
}

// ── properties ───────────────────────────────────────────────────────────────

fn rounding() -> impl Strategy<Value = Rounding> {
    prop_oneof![
        Just(Rounding::HalfAwayFromZero),
        Just(Rounding::HalfEven),
        Just(Rounding::AwayFromZero),
        Just(Rounding::TowardZero),
    ]
}

fn group() -> impl Strategy<Value = (Vec<Decimal>, Decimal, AmountScale)> {
    (
        prop::collection::vec(-1_000_000_000i64..=1_000_000_000, 0..12),
        0u32..=3000,
        0u8..=4,
        rounding(),
    )
        .prop_map(|(raw, rate, decimals, mode)| {
            let lines = raw
                .into_iter()
                .map(|u| Decimal::new(u, u32::from(decimals)))
                .collect();
            (
                lines,
                Decimal::new(i64::from(rate), 2),
                AmountScale::new(decimals, mode).unwrap(),
            )
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// FR-002, FR-002a, FR-003: the group's split_gross, each line the floor or
    /// ceiling of its exact net, and a tax BR-CO-17 accepts.
    #[test]
    fn agrees_with_split_gross_and_bounds_every_line((lines, rate, scale) in group()) {
        let v = vat(rate);
        let (nets, tax) = split_gross_lines(&lines, &v, scale).unwrap();
        prop_assert_eq!(nets.len(), lines.len());
        let total: Decimal = lines.iter().sum();
        let (net, group_tax) = split_gross(total, &v, scale).unwrap();
        prop_assert_eq!((sum(&nets), tax), (net, group_tax));
        for (g, n) in lines.iter().zip(&nets) {
            prop_assert!(within_one_unit(*g, *n, rate, scale.decimals), "{g} → {n}");
            if g.is_zero() {
                prop_assert_eq!(*n, Amount::ZERO);
            }
        }
        let derived = Rounding::HalfAwayFromZero
            .round(net.to_decimal() * rate / dec!(100), u32::from(scale.decimals));
        let unit = Decimal::new(1, u32::from(scale.decimals));
        prop_assert!((tax.to_decimal() - derived).abs() <= unit, "tax {tax} vs {derived}");
    }

    /// FR-004: when every remainder is distinct, swapping two lines swaps their nets.
    #[test]
    fn swapping_lines_swaps_nets((lines, rate, scale) in group(), a in any::<usize>(), b in any::<usize>()) {
        prop_assume!(lines.len() >= 2);
        let (a, b) = (a % lines.len(), b % lines.len());
        let v = vat(rate);
        let (nets, _) = split_gross_lines(&lines, &v, scale).unwrap();
        let mut swapped = lines.clone();
        swapped.swap(a, b);
        let (snets, _) = split_gross_lines(&swapped, &v, scale).unwrap();
        let mut rems: Vec<i128> = lines.iter().map(|g| remainder(*g, rate, scale.decimals)).collect();
        rems.sort_unstable();
        let distinct = rems.windows(2).all(|w| w[0] != w[1]);
        if distinct {
            let mut expected = nets.clone();
            expected.swap(a, b);
            prop_assert_eq!(snets, expected);
        }
    }

    /// FR-005: never a panic, whatever the values and the rate's scale.
    #[test]
    fn never_panics(
        raw in prop::collection::vec(any::<i64>(), 0..6),
        scale_in in 0u32..=28,
        rate_m in any::<u32>(),
        rate_s in 0u32..=28,
    ) {
        let lines: Vec<Decimal> = raw.into_iter().map(|m| Decimal::new(m, scale_in)).collect();
        let v = Vat::standard(Percent::new(Decimal::new(i64::from(rate_m), rate_s)));
        if let Ok(v) = v {
            let _ = split_gross_lines(&lines, &v, AmountScale::EN16931);
        }
    }
}
