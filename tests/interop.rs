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

// ── Mutation-sweep boundaries ───────────────────────────────────────────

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
