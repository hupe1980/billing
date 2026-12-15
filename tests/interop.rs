//! Amounts leaving the engine (0.17): export at the scale, decimal rounding,
//! exact ratios, single-group VAT, percentages from fractions, the public
//! strings-only serde helper, payment locations, and the named regressions of
//! the 2026-11-29 review (each with the number it must give).

use billing::{
    Advance, Amount, AmountScale, Currency, Decimal, Document, ErrorKind, Line, LineAdjustment,
    Location, PackageRounding, Payment, Percent, Price, Quantity, Rounding, Tariff, UnitPrice, Vat,
    rate_series,
};
use proptest::prelude::*;
use rust_decimal::dec;

const MODES: [Rounding; 4] = [
    Rounding::HalfAwayFromZero,
    Rounding::HalfEven,
    Rounding::AwayFromZero,
    Rounding::TowardZero,
];
const EN: AmountScale = AmountScale::EN16931;

fn a(s: &str) -> Amount {
    Amount::parse(s).unwrap()
}

fn v19() -> Vat {
    Vat::standard(Percent::new(dec!(19))).unwrap()
}

// ── US1: export at the scale ─────────────────────────────────────────────

#[test]
fn scale_export_is_exact_at_the_scale() {
    let d = EN.decimal(a("97.47")).unwrap();
    assert_eq!((d.to_string().as_str(), d.scale()), ("97.47", 2));
    assert_eq!(EN.minor_units(a("97.47")).unwrap(), 9747);
    assert_eq!(EN.minor_units(a("-97.47")).unwrap(), -9747);
    assert_eq!(EN.decimal(a("-97.47")).unwrap().to_string(), "-97.47");
    assert_eq!(EN.decimal(a("-0")).unwrap().to_string(), "0.00");
    assert_eq!(EN.decimal(Amount::<5>::ZERO).unwrap().to_string(), "0.00");
}

#[test]
fn scale_export_at_zero_and_finer_scales() {
    let yen = AmountScale::new(0, Rounding::HalfAwayFromZero).unwrap();
    assert_eq!(yen.decimal(a("1235")).unwrap().to_string(), "1235");
    assert_eq!(yen.minor_units(a("1235")).unwrap(), 1235);
    // An Amount<2> at a 5-decimal scale pads exactly.
    let fine = AmountScale::new(5, Rounding::HalfEven).unwrap();
    let cents = Amount::<2>::parse("1.50").unwrap();
    assert_eq!(fine.decimal(cents).unwrap().to_string(), "1.50000");
    assert_eq!(fine.minor_units(cents).unwrap(), 150_000);
}

#[test]
fn scale_export_refuses_excess_digits_and_bad_scales() {
    let err = EN.decimal(a("97.471")).unwrap_err();
    assert_eq!(
        err.kind(),
        &ErrorKind::ExcessPrecision {
            value: dec!(97.471),
            decimals: 2
        }
    );
    assert_eq!(EN.minor_units(a("97.471")).unwrap_err().kind(), err.kind());
    let six = AmountScale {
        decimals: 6,
        rounding: Rounding::HalfEven,
    };
    assert_eq!(
        six.decimal(a("1")).unwrap_err().kind(),
        &ErrorKind::ScaleMismatch
    );
    assert_eq!(
        six.round(dec!(1)).unwrap_err().kind(),
        &ErrorKind::ScaleMismatch
    );
    assert_eq!(
        six.reduce_ratio::<5>(&[dec!(1)], &[]).unwrap_err().kind(),
        &ErrorKind::ScaleMismatch
    );
}

#[test]
fn document_totals_come_out_at_the_scale() {
    let doc = Document::builder(Currency::EUR, EN)
        .default_vat(v19())
        .line(Line::fixed("works", dec!(81.91)))
        .build()
        .unwrap();
    let s = doc.scale();
    assert_eq!(s.decimal(doc.payable()).unwrap().to_string(), "97.47");
    assert_eq!(s.minor_units(doc.vat_total()).unwrap(), 1556);
}

// ── US2: decimal rounding ────────────────────────────────────────────────

#[test]
fn decimal_rounding_matches_the_document() {
    assert_eq!(EN.round(dec!(2.345)).unwrap().to_string(), "2.35");
    assert_eq!(EN.round(dec!(-2.345)).unwrap().to_string(), "-2.35");
    assert_eq!(EN.round(dec!(2.3)).unwrap().to_string(), "2.30");
    assert_eq!(EN.round(dec!(-0.004)).unwrap().to_string(), "0.00");
    let ties = [
        (Rounding::HalfAwayFromZero, "0.03", "-0.03"),
        (Rounding::HalfEven, "0.02", "-0.02"),
        (Rounding::AwayFromZero, "0.03", "-0.03"),
        (Rounding::TowardZero, "0.02", "-0.02"),
    ];
    for (m, up, down) in ties {
        let s = AmountScale::new(2, m).unwrap();
        assert_eq!(s.round(dec!(0.025)).unwrap().to_string(), up, "{m:?}");
        assert_eq!(s.round(dec!(-0.025)).unwrap().to_string(), down, "{m:?}");
    }
    assert_eq!(Rounding::HalfEven.round(dec!(1.25), 40), dec!(1.25));
    assert_eq!(Rounding::AwayFromZero.round(Decimal::MAX, 0), Decimal::MAX);
}

// ── US3: exact ratios and single-group VAT ───────────────────────────────

#[test]
fn reduce_ratio_rounds_once() {
    let tax: Amount = EN.reduce_ratio(&[dec!(10.02629), dec!(0.19)], &[]).unwrap();
    assert_eq!(tax, a("1.90"));
    let third: Amount = EN.reduce_ratio(&[dec!(1000.00)], &[dec!(3)]).unwrap();
    assert_eq!(third, a("333.33"));
    let one: Amount = EN.reduce_ratio(&[], &[]).unwrap();
    assert_eq!(one, a("1"));
    assert_eq!(
        EN.reduce_ratio::<5>(&[dec!(1)], &[dec!(0)])
            .unwrap_err()
            .kind(),
        &ErrorKind::DivisionByZero
    );
    assert_eq!(
        EN.reduce_ratio::<5>(&[Decimal::MAX, Decimal::MAX, Decimal::MAX], &[])
            .unwrap_err()
            .kind(),
        &ErrorKind::Overflow
    );
    // Sign-symmetric through a negative denominator.
    let neg: Amount = EN.reduce_ratio(&[dec!(1)], &[dec!(-3)]).unwrap();
    assert_eq!(neg, a("-0.33"));
}

#[test]
fn vat_tax_matches_document() {
    for base in ["100.00", "10.02629", "0.03", "12345.67"] {
        let doc = Document::builder(Currency::EUR, EN)
            .default_vat(v19())
            .line(Line::fixed("x", a(base).to_decimal()))
            .build()
            .unwrap();
        let line_net = doc.line_net(0);
        assert_eq!(v19().tax(line_net, EN).unwrap(), doc.vat_total(), "{base}");
    }
    assert_eq!(v19().tax(a("100"), EN).unwrap(), a("19"));
}

// ── US4: percentages ────────────────────────────────────────────────────

#[test]
fn percent_from_fraction_is_exact() {
    assert_eq!(
        Percent::from_fraction(dec!(0.19)).unwrap(),
        Percent::new(dec!(19))
    );
    assert_eq!(
        Percent::from_fraction(dec!(0.009)).unwrap().to_string(),
        "0.9 %"
    );
    assert_eq!(Percent::from_fraction(dec!(1)).unwrap().value(), dec!(100));
    let tiny = Decimal::new(1, 28);
    assert_eq!(
        Percent::from_fraction(tiny).unwrap().value(),
        Decimal::new(1, 26)
    );
    assert_eq!(
        Percent::from_fraction(Decimal::MAX).unwrap_err().kind(),
        &ErrorKind::Overflow
    );
}

#[test]
fn percent_display_is_canonical() {
    use std::hash::{BuildHasher, RandomState};
    assert_eq!(Percent::new(dec!(19.00)).to_string(), "19 %");
    assert_eq!(format!("{:>8}|", Percent::new(dec!(19))), "    19 %|");
    assert_eq!(format!("{:.1}", Percent::new(dec!(19))), "19.0 %");
    assert_eq!(format!("{:.2}", Percent::new(dec!(19.5))), "19.50 %");
    assert_eq!(
        format!("{:>10.3}|", Percent::new(dec!(7.25))),
        "   7.250 %|"
    );
    assert_eq!(Percent::new(dec!(19)), Percent::new(dec!(19.00)));
    let h = RandomState::new();
    assert_eq!(
        h.hash_one(Percent::new(dec!(19))),
        h.hash_one(Percent::new(dec!(19.00)))
    );
}

// ── US5: payment locations and the serde helper ─────────────────────────

#[test]
fn payment_location_is_builder_order() {
    let reduced = Vat::standard(Percent::new(dec!(7))).unwrap();
    let err = Document::builder(Currency::EUR, EN)
        .default_vat(v19())
        .line(Line::fixed("works", dec!(1000)))
        .payment(Payment::Gross {
            description: "A".into(),
            amount: dec!(10),
        })
        .payment(Payment::Advance(Advance {
            vat: reduced,
            net: dec!(100),
            tax: dec!(7),
        }))
        .payment(Payment::Gross {
            description: "C".into(),
            amount: dec!(10),
        })
        .build()
        .unwrap()
        .residual_vat()
        .unwrap_err();
    assert_eq!(err.location(), Some(&Location::Payment(1)));
    assert!(err.to_string().starts_with("payment 1"), "{err}");
}

#[cfg(feature = "serde")]
mod serde_helper {
    use super::*;

    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    struct Effect {
        #[serde(with = "billing::decimal_str")]
        change: Decimal,
        #[serde(default, with = "billing::decimal_str::option")]
        share: Option<Decimal>,
    }

    #[test]
    fn decimal_str_refuses_numbers_and_other_spellings() {
        for bad in [
            r#"{"change":12.5}"#,
            r#"{"change":12}"#,
            r#"{"change":"1e3"}"#,
            r#"{"change":"1_000"}"#,
            r#"{"change":"1,000"}"#,
            r#"{"change":" 1"}"#,
            r#"{"change":"1","share":0.5}"#,
        ] {
            assert!(serde_json::from_str::<Effect>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn decimal_str_round_trips() {
        let e: Effect = serde_json::from_str(r#"{"change":"12.50","share":"0.25"}"#).unwrap();
        assert_eq!(e.change.to_string(), "12.50");
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"change":"12.50","share":"0.25"}"#
        );
        let none: Effect = serde_json::from_str(r#"{"change":"1"}"#).unwrap();
        assert_eq!(none.share, None);
    }

    #[test]
    fn decimal_str_accepts_by_value() {
        let p: Percent = serde_json::from_str("\"1.50000000000000000000000000000\"").unwrap();
        assert_eq!(p.value(), dec!(1.5));
        let e: Effect =
            serde_json::from_str(r#"{"change":"-0.000000000000000000000000000100"}"#).unwrap();
        assert_eq!(e.change, Decimal::new(-1, 28));
        // A digit past 28 decimals is still refused, never rounded.
        assert!(serde_json::from_str::<Percent>("\"0.00000000000000000000000000001\"").is_err());
    }
}

// ── Review regressions (2026-11-29) ─────────────────────────────────────

#[test]
fn price_inconsistent_does_not_panic_at_decimal_max() {
    for q in [-Decimal::MAX, Decimal::MAX] {
        let doc = Document::builder(Currency::EUR, EN)
            .line(
                Line::new(
                    "x",
                    Quantity::new(q, "C62"),
                    UnitPrice::new(Price::new(dec!(1))),
                )
                .with_net(dec!(1))
                .with_adjustment(LineAdjustment::charge(dec!(1))),
            )
            .build()
            .unwrap();
        assert_eq!(doc.price_inconsistent(), [0]);
    }
}

#[test]
fn package_rating_at_decimal_max_is_overflow() {
    let t = Tariff::Package {
        size: dec!(1),
        price: Price::new(dec!(1)),
        rounding: PackageRounding::Down,
    };
    assert_eq!(
        t.rate(Decimal::MAX).unwrap_err().kind(),
        &ErrorKind::Overflow
    );
}

#[test]
fn small_line_with_28_digit_quantity_builds() {
    let doc = Document::builder(Currency::EUR, EN)
        .default_vat(v19())
        .line(Line::new(
            "x",
            Quantity::new(dec!(0.3333333333333333333333333333), "KWH"),
            UnitPrice::new(Price::new(dec!(0.123456789012))),
        ))
        .build()
        .unwrap();
    assert_eq!(doc.line_net(0), a("0.04"));
}

#[test]
fn rate_series_is_exact_or_refused() {
    let tiny = rate_series([(dec!(1.5), Price::new(Decimal::new(3, 28)))]);
    assert_eq!(tiny.unwrap_err().kind(), &ErrorKind::Overflow); // 4.5e-28 needs 29 decimals
    let lost = rate_series([
        (dec!(50000000000000000000000000000), Price::new(dec!(1))),
        (dec!(1), Price::new(dec!(0.1))),
    ]);
    assert_eq!(lost.unwrap_err().kind(), &ErrorKind::Overflow);
    let ok = rate_series([
        (dec!(2), Price::new(dec!(0.1))),
        (dec!(1), Price::new(dec!(0.4))),
    ])
    .unwrap();
    assert_eq!(ok.net, dec!(0.6));
}

#[test]
fn price_display_with_precision_never_panics() {
    assert_eq!(format!("{:.2}", Price::new(dec!(0.125))), "0.13");
    assert_eq!(format!("{:.4}", Price::new(dec!(0.3))), "0.3000");
    assert_eq!(format!("{:.0}", Price::new(dec!(-2.5))), "-3");
    assert_eq!(Price::new(dec!(0.123456)).to_string(), "0.123456");
    let max = format!("{:.3}", Price::new(Decimal::MAX));
    assert!(max.ends_with(".000"), "{max}");
}

#[cfg(feature = "serde")]
#[test]
fn deserialised_exact_ratio_is_canonical() {
    use billing::{Aggregation, Sample};
    let price = UnitPrice::new(Price::new(dec!(1)));
    // A genuine fraction: the mean of 1, 0, 0 is 1/3.
    let third = Aggregation::Mean
        .apply([dec!(1), dec!(0), dec!(0)].map(Sample::new))
        .unwrap()
        .unwrap();
    let built = Line::from_usage("x", third, "KWH", price.clone());
    let mut json = serde_json::to_value(&built).unwrap();
    json["quantity_exact"] = serde_json::json!({"numerator": "2", "denominator": "6"});
    assert_eq!(serde_json::from_value::<Line>(json).unwrap(), built);
    // A ratio with an exact decimal reading is that decimal, with no ratio.
    let half = Line::from_usage("x", billing::Usage::from(dec!(0.5)), "KWH", price);
    for (n, d) in [("2", "4"), ("0.5", "1")] {
        let mut json = serde_json::to_value(&half).unwrap();
        json["quantity_exact"] = serde_json::json!({"numerator": n, "denominator": d});
        assert_eq!(
            serde_json::from_value::<Line>(json).unwrap(),
            half,
            "{n}/{d}"
        );
    }
}

// ── Properties ──────────────────────────────────────────────────────────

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
    ]
}

proptest! {
    /// SC-003: rounding a decimal is the engine's own reduction.
    #[test]
    fn round_matches_reduce(x in any_decimal(), m in prop::sample::select(MODES.to_vec()), d in 0u8..=5) {
        let s = AmountScale::new(d, m).unwrap();
        if let Ok(r) = s.reduce::<5>(x) {
            let rounded = s.round(x).unwrap();
            prop_assert_eq!(rounded, r.to_decimal());
            prop_assert_eq!(rounded.scale(), u32::from(d));
            prop_assert_eq!(s.decimal(r).unwrap(), rounded);
        }
        prop_assert_eq!(m.round(-x, u32::from(d)), -m.round(x, u32::from(d)));
    }

    /// SR-003: no new operation panics; export is exact, minor units its mantissa.
    #[test]
    fn interop_never_panics(xs in prop::collection::vec(any_decimal(), 0..4),
                            ys in prop::collection::vec(any_decimal(), 0..3),
                            m in prop::sample::select(MODES.to_vec()), d in 0u8..=5, raw in any::<i64>()) {
        let s = AmountScale::new(d, m).unwrap();
        let _ = s.reduce_ratio::<5>(&xs, &ys);
        for x in &xs {
            let _ = s.round(*x);
            let _ = m.round(*x, u32::from(d));
            let _ = Percent::from_fraction(*x);
            let _ = format!("{:.3} {:.1}", Price::new(*x), Percent::new(*x));
        }
        let amount = Amount::<5>::from_raw(raw);
        match (s.decimal(amount), s.minor_units(amount)) {
            (Ok(dec), Ok(units)) => {
                prop_assert_eq!(dec.scale(), u32::from(d));
                prop_assert_eq!(Amount::<5>::from_decimal(dec).unwrap(), amount);
                prop_assert_eq!(i128::from(units), dec.mantissa());
            }
            (Err(a), Err(b)) => prop_assert_eq!(a.kind(), b.kind()),
            (Ok(_), Err(e)) => prop_assert_eq!(e.kind(), &ErrorKind::Overflow),
            (Err(e), Ok(_)) => prop_assert!(false, "decimal refused, minor units not: {e}"),
        }
    }

    /// D3: the 256-bit reduction of a product equals the reduction of that
    /// product computed first, wherever `Decimal` holds the product exactly.
    #[test]
    fn reduce_ratio_matches_exact_reduce(a in any_decimal(), b in (any::<i32>(), 0u32..=12).prop_map(|(m, s)| Decimal::new(i64::from(m), s)),
                                         c in (1i64..=1_000_000, 0u32..=6).prop_map(|(m, s)| Decimal::new(m, s)),
                                         m in prop::sample::select(MODES.to_vec())) {
        let s = AmountScale::new(2, m).unwrap();
        let exact = a.checked_mul(b).filter(|p| a.scale() + b.scale() <= 28 && p.scale() == a.scale() + b.scale());
        if let Some(product) = exact {
            let via_ratio = s.reduce_ratio::<5>(&[a, b], &[c]).map_err(|e| e.kind().clone());
            let via_product = s.reduce_ratio::<5>(&[product], &[c]).map_err(|e| e.kind().clone());
            prop_assert_eq!(via_ratio, via_product);
        }
    }
}

// ── Scale boundaries ───────────────────────────────────────────────────

#[test]
fn reduce_ratio_scale_bounds() {
    let fine = AmountScale::new(5, Rounding::HalfEven).unwrap();
    // decimals == P is fine; decimals > P is refused.
    let x: Amount<5> = fine.reduce_ratio(&[dec!(1.23456)], &[]).unwrap();
    assert_eq!(x.to_decimal(), dec!(1.23456));
    assert_eq!(
        fine.reduce_ratio::<2>(&[dec!(1)], &[]).unwrap_err().kind(),
        &ErrorKind::ScaleMismatch
    );
}

#[test]
fn negative_zero_prints_without_sign() {
    let neg_zero = -dec!(0.00);
    assert!(neg_zero.is_sign_negative());
    assert_eq!(Price::new(neg_zero).to_string(), "0.00");
    assert_eq!(format!("{:.1}", Price::new(neg_zero)), "0.0");
    assert_eq!(Percent::new(neg_zero).to_string(), "0 %");
}

#[test]
fn percent_from_fraction_at_scale_one() {
    assert_eq!(Percent::from_fraction(dec!(0.5)).unwrap().value(), dec!(50));
    assert_eq!(
        Percent::from_fraction(dec!(-1.5)).unwrap().value(),
        dec!(-150)
    );
}

#[cfg(feature = "serde")]
#[test]
fn decimal_str_keeps_a_written_scale_of_28() {
    let p: Percent = serde_json::from_str("\"1.5000000000000000000000000000\"").unwrap();
    assert_eq!(p.value().scale(), 28);
}

// ── 032: display and grammar are byte-identical to 0.17 (SR-001, SR-004) ──

/// The display oracle: rust_decimal's own half-away-from-zero rounding and its
/// own `Display`, then zero padding — none of it billing's code.
fn display_oracle(x: Decimal, precision: Option<usize>, suffix: &str) -> String {
    use rust_decimal::RoundingStrategy::MidpointAwayFromZero;
    let r = match precision {
        Some(p) => x.round_dp_with_strategy(u32::try_from(p).unwrap(), MidpointAwayFromZero),
        None => x,
    };
    let mut text = r.abs().to_string();
    if let Some(p) = precision {
        let frac = text.split_once('.').map_or(0, |(_, f)| f.len());
        if p > frac {
            if frac == 0 {
                text.push('.');
            }
            text.extend(core::iter::repeat_n('0', p - frac));
        }
    }
    let sign = if r.is_sign_negative() && !r.is_zero() {
        "-"
    } else {
        ""
    };
    format!("{sign}{text}{suffix}")
}

/// 0.17's grammar, verbatim (char patterns and all), as the oracle for the
/// byte-level rewrite. `Err` carries a tag for the error kind.
fn grammar_oracle(s: &str) -> Result<Decimal, String> {
    let (negative, body) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let (int, frac) = match body.split_once('.') {
        Some((i, f)) => {
            if f.is_empty() {
                return Err("malformed".into());
            }
            (i, f)
        }
        None => (body, ""),
    };
    let digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    if int.is_empty() || !digits(int) || !digits(frac) {
        return Err("malformed".into());
    }
    let written = s.trim_start_matches(['+', '-']);
    let trimmed;
    let unsigned = if frac.len() > 28 {
        let f = frac.trim_end_matches('0');
        let keep = f.len().max(1).min(frac.len());
        trimmed = format!("{int}.{}", &frac[..keep]);
        trimmed.as_str()
    } else {
        written
    };
    match Decimal::from_str_exact(unsigned) {
        Ok(d) => Ok(if negative { -d } else { d }),
        Err(_) => {
            if int.trim_start_matches('0').len() > 28 {
                return Err("overflow".into());
            }
            match unsigned.parse::<Decimal>() {
                Ok(r) => Err(format!("excess {}", if negative { -r } else { r })),
                Err(_) => Err("overflow".into()),
            }
        }
    }
}

/// Decimal text without sign noise, leading or trailing zeros: "-007.50" →
/// "-7.5", "-0.0" → "0". Equal canonical texts are equal values.
fn canonical(text: &str) -> String {
    let (neg, body) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    let int = int.trim_start_matches('0');
    let frac = frac.trim_end_matches('0');
    let int = if int.is_empty() { "0" } else { int };
    let digits = if frac.is_empty() {
        int.to_string()
    } else {
        format!("{int}.{frac}")
    };
    if neg && digits != "0" {
        format!("-{digits}")
    } else {
        digits
    }
}

fn tag(e: &billing::Error) -> String {
    match e.kind() {
        ErrorKind::Malformed { .. } => "malformed".into(),
        ErrorKind::Overflow => "overflow".into(),
        ErrorKind::ExcessPrecision { value, .. } => format!("excess {value}"),
        other => format!("{other:?}"),
    }
}

/// Text in and near the grammar: signs, zero runs, long fractions, lone points.
fn grammar_text() -> impl Strategy<Value = String> {
    prop_oneof![
        "[+-]?[0-9]{0,32}(\\.[0-9]{0,36})?",
        "[+-]?0{0,3}[1-9]{0,3}\\.[0-9]{0,3}0{20,40}",
        "[+-]{0,2}[0-9.eE_, ]{0,12}",
        any::<String>(),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4_000))]

    /// SR-001: `Price` and `Percent` print what the oracle prints, for every
    /// value and precision 0..=40, with and without width.
    #[test]
    fn display_matches_oracle(x in any_decimal(), p in 0usize..=40) {
        let price = Price::new(x);
        prop_assert_eq!(format!("{price}"), display_oracle(x, None, ""));
        prop_assert_eq!(format!("{price:.p$}"), display_oracle(x, Some(p), ""));
        let pct = Percent::new(x);
        let n = x.normalize();
        prop_assert_eq!(format!("{pct}"), display_oracle(n, None, " %"));
        prop_assert_eq!(format!("{pct:.p$}"), display_oracle(n, Some(p), " %"));
        let want = display_oracle(x, Some(p), "");
        prop_assert_eq!(format!("{price:>60.p$}"), format!("{want:>60}"));
        let plus = if want.starts_with('-') { want.clone() } else { format!("+{want}") };
        prop_assert_eq!(format!("{price:+.p$}"), plus);
    }

    /// SR-001: the byte-level grammar accepts, refuses and reads exactly what
    /// 0.17 did — through `decimal_str` (the crate's decimal parser) and
    /// `Amount::parse`.
    #[test]
    fn grammar_matches_0_17(s in grammar_text()) {
        let want = grammar_oracle(&s);
        match s.parse::<billing::ExactDecimal>() {
            Ok(x) => {
                prop_assert_ne!(&want, &Err("malformed".to_owned()));
                prop_assert_eq!(canonical(&s), canonical(&x.to_string()));
                if let Ok(d) = &want {
                    prop_assert_eq!(x.value().scale(), d.scale());
                }
            }
            Err(_) => prop_assert!(want.is_err()),
        }
        #[cfg(feature = "serde")]
        {
            #[derive(serde::Deserialize)]
            struct W(#[serde(with = "billing::decimal_str")] Decimal);
            let json = serde_json::to_string(&s).unwrap();
            let got = serde_json::from_str::<W>(&json).map(|w| w.0).map_err(|e| e.to_string());
            match (&want, &got) {
                (Ok(a), Ok(b)) => {
                    prop_assert_eq!(a, b);
                    prop_assert_eq!(a.scale(), b.scale());
                }
                (Err(_), Err(_)) => {}
                // 0.18 accepts values 0.17 refused for trailing zeros the
                // mantissa cannot carry: the accepted value must be the
                // written one, digit for digit.
                (Err(t), Ok(b)) if t != "malformed" => {
                    prop_assert_eq!(canonical(&s), canonical(&b.to_string()), "{:?}", s);
                }
                _ => prop_assert!(false, "{s:?}: oracle {want:?}, decimal_str {got:?}"),
            }
        }
        let amount = Amount::<5>::parse(&s);
        match &want {
            Err(t) if t == "malformed" => {
                prop_assert_eq!(tag(&amount.unwrap_err()), "malformed");
            }
            Ok(d) => match (Amount::<5>::from_decimal(*d), &amount) {
                (Ok(a), Ok(b)) => prop_assert_eq!(a, *b),
                (Err(a), Err(b)) => prop_assert_eq!(tag(&a), tag(b)),
                (a, b) => prop_assert!(false, "{s:?}: from_decimal {a:?}, parse {b:?}"),
            },
            // Out of `Decimal`'s reach as written: `Amount::parse` reads by
            // value at its own precision; it must not panic, and a value it
            // accepts is the written one.
            Err(_) => {
                if let Ok(a) = amount {
                    prop_assert_eq!(canonical(&s), canonical(&a.to_string()));
                }
            }
        }
    }
}

/// SR-001 named cases: 0.17's display and grammar, pinned.
#[test]
fn display_and_grammar_pinned_from_0_17() {
    assert_eq!(format!("{:.2}", Price::new(dec!(0.125))), "0.13");
    assert_eq!(format!("{:.4}", Price::new(dec!(0.3))), "0.3000");
    assert_eq!(format!("{:.2}", Price::new(dec!(-0.004))), "0.00");
    assert_eq!(format!("{:.0}", Price::new(dec!(-2.5))), "-3");
    assert_eq!(format!("{}", Price::new(dec!(-0.50))), "-0.50");
    assert_eq!(
        format!("{}", Price::new(Decimal::new(1, 28))),
        "0.0000000000000000000000000001"
    );
    assert_eq!(Percent::new(dec!(19.00)).to_string(), "19 %");
    assert_eq!(format!("{:.1}", Percent::new(dec!(19))), "19.0 %");
    assert_eq!(format!("{:>6}|", Percent::new(dec!(19))), "  19 %|");
    assert_eq!(format!("{:.0}", Percent::new(dec!(7.5))), "8 %");
    let _ = format!("{:.3}", Price::new(Decimal::MAX));
    for (s, ok) in [
        ("1.50000000000000000000000000000", true),
        ("+1", true),
        ("-0.001", true),
        ("007.100", true),
        ("1.", false),
        (".5", false),
        ("1e3", false),
        ("1_000", false),
        ("--1", false),
        ("1.\u{e9}", false),
        // 0.18: trailing zeros the 96-bit mantissa cannot carry are accepted
        // by value (0.17 refused them with ExcessPrecision).
        ("11.0000000000000000000000000000", true),
    ] {
        assert_eq!(Amount::<5>::parse(s).is_ok(), ok, "{s}");
    }
    #[cfg(feature = "serde")]
    {
        #[derive(serde::Deserialize)]
        struct W(#[serde(with = "billing::decimal_str")] Decimal);
        let read = |s: &str| serde_json::from_str::<W>(&format!("{s:?}")).map(|w| w.0);
        let eleven = read("11.0000000000000000000000000000").unwrap();
        assert_eq!((eleven, eleven.scale()), (dec!(11), 1));
        assert_eq!(
            read("79228162514264337593543950335.0").unwrap(),
            Decimal::MAX
        );
        assert_eq!(read("1.50").unwrap().scale(), 2);
        assert!(read("1.0000000000000000000000000000001").is_err());
    }
}
