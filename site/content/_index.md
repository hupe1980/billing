+++
title = "billing — EN 16931 invoice arithmetic for Rust"
description = "Calculate EN 16931 invoice totals, VAT and usage charges in Rust with fixed-point money, checked decimals and explicit rounding. Supports no_std."
template = "index.html"
sort_by = "weight"
+++

<section class="hero">
<div class="wrap">

<p class="eyebrow">Rust · no_std · zero I/O · no <code>unsafe</code></p>

# EN 16931 invoice arithmetic for Rust

**billing** calculates line totals, VAT and the amount due from quantities,
prices and adjustments. Use it for metered services, tiered tariffs and
invoices that need to reconcile to the cent.

<p class="cta">
<a class="btn btn-primary" href="docs/getting-started/">Get started</a>
<a class="btn" href="https://docs.rs/billing" rel="noopener">API reference</a>
<a class="btn btn-ghost" href="https://github.com/hupe1980/billing" rel="noopener">GitHub</a>
</p>

<p class="install"><code>cargo add billing</code></p>

</div>
</section>

<section class="wrap split-section">
<div class="split">
<div>

## When should I round an invoice?

Round each line net before summing it. With half-away rounding to cents,
three lines of 0.005 each contribute 0.01. The invoice total is **0.03**.
Rounding the combined 0.015 instead gives 0.02 and breaks `BR-CO-10`.

[How the precision model works →](docs/e-invoicing/)

</div>
<div>

```rust
use billing::{Amount, AmountScale, Currency, Document, Line, Percent, Price, Quantity, UnitPrice, Vat};
use rust_decimal::dec;

// 1234.567 kWh × 0.28901 EUR/kWh = 356.80220867 EUR before rounding.
let doc = Document::builder(Currency::EUR, AmountScale::EN16931)
    .default_vat(Vat::standard(Percent::new(dec!(19)))?)
    .line(Line::new(
        "Energy",
        Quantity::new(dec!(1234.567), "KWH"),
        UnitPrice::new(Price::new(dec!(0.28901))),
    ))
    .build()?;

assert_eq!(doc.line_net(0), Amount::parse("356.80")?); // BT-131, rounded once
assert_eq!(doc.vat_total(), Amount::parse("67.79")?);  // BT-110: 356.80 × 19 %
assert_eq!(doc.payable(), Amount::parse("424.59")?);   // BT-115
```

</div>
</div>
</section>

<section class="band">
<div class="wrap">

## Money, tariffs and VAT

<div class="grid">
<article>

### Fixed-point money

Use `ExactDecimal` to check intermediate results and `Amount<P>` to store
fixed units. `Amount::from_ratio` rounds directly to the chosen precision.

[Money and rounding →](docs/amounts/)

</article>
<article>

### Metering and tariffs

Price fractional usage, volume tiers and packages. Bill increments across
periods or calculate a 95th percentile from readings.

[Pricing →](docs/pricing/)

</article>
<article>

### VAT breakdown

Group taxable lines and adjustments by VAT treatment. Calculate tax once
per group and sum it for the invoice.

[VAT →](docs/vat-breakdown/)

</article>
<article>

### Gross prices

`split_gross` turns a shelf price into net and tax once; the halves re-add
exactly. `split_gross_lines` gives every line of a gross bill its net, discounts
included.

[Gross prices →](docs/gross-pricing/)

</article>
<article>

### Exact splitting

Largest remainder in integer arithmetic, down to `Document::split`. No cent is
created or lost.

[Splitting →](docs/allocation/)

</article>
<article>

### Corrections and settlement

`negated`, `concat`, minimum and maximum bounds, advances, customer credits, cash
rounding, Skonto and late-payment interest.

[Settlement →](docs/settlement/)

</article>
</div>
</div>
</section>

<section class="wrap">

## How do I check an invoice amount?

Use `exact_net()` for a checked calculation, `preview_net()` for display
and `Document::line_net(i)` for the amount billed. If a calculation fails,
inspect `Error::kind()` and the optional input location and rule ID.

[How the calculations are tested →](docs/design/)

</section>

<section class="band">
<div class="wrap narrow">

## Does billing generate invoice XML?

No. Use [`en16931`](https://crates.io/crates/en16931) for the invoice model
and [`en16931-formats`](https://crates.io/crates/en16931-formats) for UBL and CII.

[Where this crate stops →](docs/e-invoicing/)

</div>
</section>
