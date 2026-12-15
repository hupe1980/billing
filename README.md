# billing

[![Crates.io](https://img.shields.io/crates/v/billing.svg)](https://crates.io/crates/billing)
[![Docs.rs](https://img.shields.io/docsrs/billing)](https://docs.rs/billing)
[![CI](https://github.com/hupe1980/billing/actions/workflows/ci.yml/badge.svg)](https://github.com/hupe1980/billing/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![MSRV](https://img.shields.io/badge/rustc-1.85+-orange.svg)](https://blog.rust-lang.org/2025/02/20/Rust-1.85.0.html)

**[Guide](https://hupe1980.github.io/billing) · [API reference](https://docs.rs/billing) · [Changelog](https://github.com/hupe1980/billing/blob/main/CHANGELOG.md)**

`billing` is a Rust library for EN 16931 invoice arithmetic. Rate usage, apply
discounts and calculate VAT and the amount due. Each total sums amounts
rounded at the document scale. The crate supports `no_std` with `alloc`.

## Install

```toml
[dependencies]
billing = "0.21"
# billing = { version = "0.21", features = ["serde"] }
rust_decimal = { version = "1.43", features = ["macros"] } # for `dec!`
```

## Quick start

```rust
use billing::{Adjust, AdjustmentKind, AmountScale, Currency, Document, Percent, Price, Tariff, Tier, Tiers, Vat};
use rust_decimal::dec;

let tiers = Tiers::new([Tier::up_to(dec!(100), Price::new(dec!(0.30))), Tier::above(Price::new(dec!(0.25)))])?;
let pieces = Tariff::Graduated(tiers).rate(dec!(150))?; // 100 × 0.30 + 50 × 0.25
let doc = Document::builder(Currency::EUR, AmountScale::EN16931)
    .default_vat(Vat::standard(Percent::new(dec!(19)))?)
    .lines(pieces.into_iter().flat_map(|p| p.into_lines("energy", "KWH")))
    .apportion(AdjustmentKind::Allowance, "10 % loyalty", Adjust::Percent(Percent::new(dec!(10))))
    .build()?;
let s = doc.scale();
assert_eq!(s.decimal(doc.vat_total())?.to_string(), "7.27");
assert_eq!(s.decimal(doc.payable())?.to_string(), "45.52"); // exactly as emitted
assert_eq!(s.minor_units(doc.payable())?, 4552);              // cents, for a payment API
# Ok::<(), billing::Error>(())
```

150 kWh rate to 42.50; the 10 % allowance (4.25) lowers the VAT base, so VAT is
38.25 × 19 % = 7.2675, rounded once to 7.27.

## Which amount should I use?

| Goal | API | Result |
|---|---|---|
| `97.47`, to render or hash | `scale.decimal(amount)` | exact or refused |
| `9747` cents | `scale.minor_units(amount)` | exact or refused |
| your value rounded like the document | `scale.round(x)` | once, to exactly the scale |
| exact line or tariff piece before settlement | `line.exact_net()?` or `piece.exact_net()?` | checked `ExactDecimal` |
| display a repeating net | `line.preview_net()?` or `piece.preview_net()?` | rounded `Decimal` |
| settle at a fixed precision | `Amount::<8>::from_ratio(&[a, b], &[c], mode)?` | one rounding at 8 places |
| amount × factor ÷ divisor | `scale.reduce_ratio(&[a, b], &[c])` | exact, once, never panics |
| your own `a × b ÷ c` as a `Decimal` | `Rounding::HalfEven.ratio(&[a, b], &[c])` | rounded once, by the named mode |
| the VAT of one base | `vat.tax(base, scale)` | BR-CO-17 |
| the net of each line of a gross bill | `split_gross_lines(&gross, &vat, scale)` | Σ = the group's net, exactly |
| quantities, rates and adjustments at wire precision | `ExactDecimal` | checked arithmetic keeps the full decimal range |
| your own `a + b`, `a − b`, `a × b` | `exact::add` / `sub` / `mul` | exact or refused, never rounded to fit |

## Keep every digit until settlement

Use `ExactDecimal` when quantities and rates arrive as decimal strings. Its
`checked_add`, `checked_sub` and `checked_mul` return another `ExactDecimal`
or an error. A plain `Decimal` can silently round to fit its 96-bit coefficient
or 28 fractional places, even with `checked_*`.

```rust
use billing::{Amount, ExactDecimal};

let quantity: ExactDecimal = "0.0000000000000000000000000002".parse()?;
let net = quantity.checked_mul("0.50".parse()?)?;
assert_eq!(net.to_string(), "0.0000000000000000000000000001");
assert!(Amount::<18>::try_from(net).is_err()); // too small for fixed units
assert!(net.checked_mul("0.50".parse()?).is_err()); // needs a 29th place
# Ok::<(), billing::Error>(())
```

For one operation on existing decimals, use `billing::exact`. For division,
choose a rounding mode with `Rounding::ratio` or settle directly with
`AmountScale::reduce_ratio`.

## Derived once, per VAT group

A `Document` is built from inputs only; nothing derived can be set by hand. VAT is an
attribute of each line and adjustment. Members are grouped by (category, rate), and
each group's tax is `round(base × rate / 100)`, once. A discount across mixed rates
lowers each group's base:

```rust
use billing::{Adjust, AdjustmentKind, AmountScale, Currency, Document, Line, Percent, Vat};
use rust_decimal::dec;

let doc = Document::builder(Currency::EUR, AmountScale::EN16931)
    .default_vat(Vat::standard(Percent::new(dec!(19)))?)
    .line(Line::fixed("full rate", dec!(400)))
    .line(Line::fixed("reduced rate", dec!(100)).with_vat(Vat::standard(Percent::new(dec!(7)))?))
    .apportion(AdjustmentKind::Allowance, "10 % discount", Adjust::Percent(Percent::new(dec!(10))))
    .build()?;
assert_eq!(doc.vat_groups().len(), 2);
assert_eq!(doc.scale().decimal(doc.vat_total())?.to_string(), "74.70"); // 360 × 19 % + 90 × 7 %
assert_eq!(doc.negated().payable(), -doc.payable()); // a credit note is the exact negative
# Ok::<(), billing::Error>(())
```

A price is never negative (BR-27): a refund is a line with a negative quantity.
Builder call order never changes the result.

## Splitting exactly

`split` is a largest-remainder partition on integers; `Document::split` turns one
document into complete shares that add up to the parent exactly:

```rust
use billing::{Amount, AmountScale, Currency, Document, Line, Percent, Vat, split};
use rust_decimal::dec;

assert_eq!(split(dec!(100.00), &[dec!(1); 3], 2)?, [dec!(33.34), dec!(33.33), dec!(33.33)]);

let water = Document::builder(Currency::EUR, AmountScale::EN16931)
    .default_vat(Vat::standard(Percent::new(dec!(19)))?)
    .line(Line::fixed("water", dec!(47.10)))
    .build()?;
let shares = water.split(&[dec!(40), dec!(35), dec!(25)])?;
assert_eq!(shares.iter().map(Document::tax_inclusive_total).sum::<Amount>(), water.tax_inclusive_total());
# Ok::<(), billing::Error>(())
```

## Guides

- [Meter usage](https://hupe1980.github.io/billing/docs/metering/) and [price tariffs](https://hupe1980.github.io/billing/docs/pricing/).
- [Calculate VAT](https://hupe1980.github.io/billing/docs/vat-breakdown/), [split gross prices](https://hupe1980.github.io/billing/docs/gross-pricing/) and [apply discounts](https://hupe1980.github.io/billing/docs/tax-and-discounts/).
- [Allocate costs](https://hupe1980.github.io/billing/docs/allocation/), [correct invoices](https://hupe1980.github.io/billing/docs/corrections/) and [settle payments](https://hupe1980.github.io/billing/docs/settlement/).

## How are totals checked?

`Document::builder` derives totals from inputs. VAT rounds once per group.
All four rounding modes treat credits symmetrically. Splits conserve the
original amount with deterministic ties.

For stated line nets, `Document::price_inconsistent` reports differences
above 0.02 using exact arithmetic. A profile validator can round repeating
division differently. See [EN 16931 coverage](https://hupe1980.github.io/billing/docs/e-invoicing/)
and the [XRechnung example checks](https://github.com/hupe1980/billing/tree/main/tools/validator).

Supply invoice headers and code lists separately. See
[`en16931`](https://crates.io/crates/en16931) for invoice rules and
[`en16931-formats`](https://crates.io/crates/en16931-formats) for UBL and CII.

## MSRV, `no_std` and features

- **MSRV** Rust 1.85 (edition 2024).
- **`#![no_std]`** with `alloc`; no I/O.
- **WebAssembly**: ≈ 30 KB to parse, add and print amounts, ≈ 20 KB to split a gross
  price (`opt-level = "z"`, fat LTO); budgets held in CI by `just size`.
- **Features**: `serde` (off by default). Amounts and decimals serialise as strings;
  JSON numbers are refused. A `Document` serialises its inputs only; derived reports
  (`VatGroup`, `CreditApplication`) serialise but never deserialise. For your own
  `Decimal` fields use `#[serde(with = "billing::decimal_str")]`: a bare `Decimal`
  follows `rust_decimal`'s serde, which accepts JSON numbers.
- **Dependencies**: `rust_decimal` ≥ 1.43 and optional `serde` ≥ 1.0.220.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/hupe1980/billing/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/hupe1980/billing/blob/main/LICENSE-MIT) at your option.
