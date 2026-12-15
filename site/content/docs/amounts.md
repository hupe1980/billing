+++
title = "Money and rounding"
description = "Choose ExactDecimal for checked arithmetic or Amount for fixed units. Round a ratio once, parse prices and export cents in Rust."
weight = 20
+++

## `Amount<P>`

`Amount<P>` stores money as an `i64` count of `10⁻ᴾ`. The precision is a const
generic, so `Amount<5>` and `Amount<2>` are different types and cannot be added by
accident. `P` defaults to 5, the engine's precision: every amount a `Document`
returns is an `Amount<5>` (written `Amount`) that already fits the document's scale.

| Value | `P` | Raw `i64` |
|---|---|---|
| 0.03456 | 5 | 3 456 |
| 49.99 | 2 | 4 999 |
| −100.00 | 5 | −10 000 000 |

There is no `f64` anywhere. `P ≤ 18` is checked at compile time: every way to obtain
an `Amount<P>` evaluates the bound, so `Amount::<19>::ZERO` does not compile.

### Range

| `P` | Smallest step | `Amount::MAX` |
|---|---|---|
| 2 | 0.01 | 92 233 720 368 547 758.07 |
| 5 | 0.00001 | 92 233 720 368 547.75807 |
| 18 | 10⁻¹⁸ | 9.223372036854775807 |

At `P = 5` that is about 92 trillion units — enough for EUR, not necessarily for IRR,
VND or LBP. Past the range every operation fails with `ErrorKind::Overflow`.

## Parsing and printing

`parse` accepts exactly `[+-]digits[.digits]`: `.` is the only separator, with at
least one digit on each side, no exponent, no spaces, no grouping. Acceptance is by
**value** — trailing zeros past `P` are fine, a non-zero digit past `P` is refused.

```rust
use billing::{Amount, ErrorKind};

assert_eq!(Amount::<2>::parse("1.500")?.to_string(), "1.50");
assert!(matches!(Amount::<2>::parse("1.505").unwrap_err().kind(), ErrorKind::ExcessPrecision { .. }));
// A thousands separator is refused, not misread as a decimal point.
assert!(matches!(Amount::<2>::parse("1,000").unwrap_err().kind(), ErrorKind::Malformed { .. }));
assert!(Amount::<2>::parse(".5").is_err());

// Display: P decimals by default; a precision rounds half away from zero.
let a = Amount::<5>::parse("-1234.56789")?;
assert_eq!(a.to_string(), "-1234.56789");
assert_eq!(format!("{a:.2}"), "-1234.57");
assert_eq!(format!("{:.2}", Amount::<5>::parse("-0.004")?), "0.00"); // no "-0.00"
```

Display rounding is presentation only; reduce emitted or summed amounts with
`AmountScale` or `round_to`.

## No multiplication on `Amount`

There is no `Amount × Decimal` or `Amount ÷ Decimal`: both would hide a rounding.
For a fixed target from 0 through 18 places, use `Amount::from_ratio`.
The factors are multiplied and divided before a single rounding to raw
units. The document scale stays limited to five places. A zero divisor
fails even for a zero numerator. Intermediate and final ranges are checked.

```rust
use billing::{Amount, Decimal, Rounding};
use rust_decimal::dec;

let third = Amount::<8>::from_ratio(&[dec!(1)], &[dec!(3)], Rounding::HalfEven)?;
assert_eq!(third.to_raw(), 33_333_333);
// Just below a half-cent. A Decimal product could round up to the tie.
let factor = dec!(0.01) - Decimal::new(1, 28);
let cents = Amount::<2>::from_ratio(&[dec!(0.50), factor], &[], Rounding::HalfAwayFromZero)?;
assert_eq!(cents, Amount::ZERO);
```

`reduce_ratio` multiplies and divides exactly (a 256-bit intermediate) and rounds
**once**; it never panics, where `Decimal`'s `*` panics on overflow and rounds past
28 digits:

```rust
use billing::{Amount, AmountScale};
use rust_decimal::dec;

// 10.02629 × 19 / 100 = 1.9049951 → 1.90.
let tax: Amount = AmountScale::EN16931.reduce_ratio(&[dec!(10.02629), dec!(19)], &[dec!(100)])?;
assert_eq!(tax, Amount::parse("1.90")?);

// Rounding to five decimals first gives 1.90500, which then rounds to 1.91.
let twice = AmountScale::EN16931.reduce::<5>(dec!(1.90500))?;
assert_eq!(twice, Amount::parse("1.91")?);
```

Inside a document every leaf — line net, allowance, charge, group tax — is reduced
this way, from its exact value.

## Exact arithmetic on your own decimals {#exact}

Use `ExactDecimal` for a chain of calculations before settlement. It occupies
the same space as `Decimal` and carries its full 96-bit magnitude and scale
from 0 to 28. Each checked operation returns another exact value or fails.
A quantity of 2 × 10⁻²⁸ at €0.50 gives exactly €10⁻²⁸. Halving that result
would need a 29th decimal place.

```rust
use billing::{Amount, AmountScale, ErrorKind, ExactDecimal};

let quantity: ExactDecimal = "0.0000000000000000000000000002".parse()?;
let half: ExactDecimal = "0.50".parse()?;
let net = quantity.checked_mul(half)?;
assert_eq!(net.to_string(), "0.0000000000000000000000000001");
assert!(matches!(net.checked_mul(half).unwrap_err().kind(),
    ErrorKind::ExcessPrecision { .. }));
assert!(Amount::<18>::try_from(net).is_err());

let old: ExactDecimal = "3.00".parse()?;
let new = old.checked_add("1.005".parse()?)?;
let delta = new.checked_sub(old)?;
assert!(Amount::<2>::try_from(delta).is_err());
let cents = AmountScale::EN16931.reduce::<2>(delta.value())?;
assert_eq!(cents.to_string(), "1.01");
```

With `serde`, an `ExactDecimal` field accepts only decimal strings. Written
scale survives when it fits, so `"1.50"` stays `"1.50"`. Extra trailing
zeros can be discarded to fit. Parse the original text directly when precision
matters. `ExactDecimal::from(decimal)` preserves the value it receives and
cannot recover digits lost earlier. `ExactDecimal::from(amount)` preserves
the fixed scale of an existing amount.

For one operation on plain decimals, `billing::exact` applies the same checks.
A plain `Decimal` can round even when its own `checked_*` method succeeds.

```rust
use billing::{Decimal, ErrorKind, exact};
use rust_decimal::dec;

// quantity × unit price − already billed, every step exact or an error.
let net = exact::mul(dec!(3.5), dec!(12.40))?;
let adjustment = exact::sub(net, dec!(40.00))?;
assert_eq!(adjustment, dec!(3.400));

// Decimal would answer Decimal::MAX here; the exact difference needs 30 digits.
let err = exact::sub(Decimal::MAX, dec!(0.1)).unwrap_err();
assert!(matches!(err.kind(), ErrorKind::ExcessPrecision { .. }));
// Decimal would answer 0 here (1e-28 × 0.5 needs 29 decimals).
assert!(exact::mul(Decimal::new(1, 28), dec!(0.5)).is_err());
```

| Outcome | When |
|---|---|
| `Ok(x)` | `x` is the exact result, and `Decimal`'s own `checked_*` answer, scale included (`2.50 × 4 = 10.00`) |
| `Err(Overflow)` | outside ±`Decimal::MAX` |
| `Err(ExcessPrecision { value, decimals })` | in range, but too many digits; `value` is what `Decimal` would have rounded to |

There is no `exact::div`: a quotient is rarely exact. Divide with
[`Rounding::ratio`](#ratio), or with `reduce_ratio` (above) when the quotient is the amount.

## Overflow is visible, never silent

| Operation | On overflow |
|---|---|
| `+`, `-`, `+=`, `-=`, unary `-`, `Sum` | **panics** |
| `checked_add`, `checked_sub`, `checked_neg`, `checked_abs`, `checked_sum` | `Err(Overflow)` |
| `parse`, `from_decimal`, `from_decimal_rounded`, `round_to`, `round_to_increment`, `rescale`, `exact`, `split` | `Err`, never a panic |
| `AmountScale::reduce`, `reduce_ratio`, `round`, `decimal`, `minor_units` | `Err`, never a panic |
| `ExactDecimal` checked operations and `exact::add`, `exact::sub`, `exact::mul` | `Err`, never a panic, never a rounded value |
| `Rounding::ratio` | `Err(Overflow)` only when the result does not fit |

Use the `checked_*` family for anything fed by untrusted input.

## `Rounding`: four modes, all sign-symmetric {#rounding}

```rust
use billing::{Amount, Rounding};
use rust_decimal::dec;

let r = |x, m| Amount::<2>::from_decimal_rounded(x, m).map(|a| a.to_string());
assert_eq!(r(dec!(2.345), Rounding::HalfAwayFromZero)?, "2.35"); // commercial; EN 16931
assert_eq!(r(dec!(2.345), Rounding::HalfEven)?, "2.34");         // banker's
assert_eq!(r(dec!(2.341), Rounding::AwayFromZero)?, "2.35");
assert_eq!(r(dec!(2.349), Rounding::TowardZero)?, "2.34");

// round(−x) == −round(x) for every mode.
assert_eq!(r(dec!(-2.345), Rounding::HalfAwayFromZero)?, "-2.35");
assert_eq!(r(dec!(-2.341), Rounding::AwayFromZero)?, "-2.35");
```

There is no floor or ceiling: with a sign-symmetric mode a credit rounds exactly like
the mirrored debit, which is what makes [`Document::negated`](../corrections/) exact.
`Rounding::round(x, dp)` applies a mode to a bare `Decimal` with the engine's own
arithmetic.

### `Rounding::ratio`: a quotient as a `Decimal` {#ratio}

`mode.ratio(&num, &den)` is `Π num / Π den`, rounded **once** by the mode to a
`Decimal`. It returns the exact quotient when a `Decimal` holds it. Otherwise it
returns the representable neighbour the mode picks, at full precision. Factors cancel
before they are multiplied, so only the result can overflow:

```rust
use billing::{Decimal, Rounding};
use rust_decimal::dec;

// 16 of 31 days of a monthly fee, kept at full precision for later sums.
assert_eq!(Rounding::HalfEven.ratio(&[dec!(-31.00), dec!(16)], &[dec!(31)])?, dec!(-16));
assert_eq!(Rounding::HalfEven.ratio(&[dec!(1)], &[dec!(31)])?, dec!(0.0322580645161290322580645161));
assert_eq!(Rounding::HalfEven.ratio(&[Decimal::MAX, dec!(31)], &[dec!(31)])?, Decimal::MAX);
```

Rounding that result to cents later is a second rounding. When the quotient *is* the
amount, `reduce_ratio` rounds it once.

## `AmountScale`

An `AmountScale` is a document's interchange scale: how many decimals derived amounts
carry (0 to 5) and how they are rounded. It belongs to the *format*, not the currency.

```rust
use billing::{Amount, AmountScale, ErrorKind, Rounding};
use rust_decimal::dec;

assert_eq!(AmountScale::EN16931, AmountScale::new(2, Rounding::HalfAwayFromZero)?);

let whole_yen = AmountScale::new(0, Rounding::HalfAwayFromZero)?;
assert_eq!(whole_yen.reduce::<5>(dec!(1234.5))?, Amount::parse("1235")?);

// More decimals than the engine's precision is refused.
assert_eq!(AmountScale::new(6, Rounding::HalfEven).unwrap_err().kind(), &ErrorKind::ScaleMismatch);
```

## Taking amounts out {#export}

A document's amounts are `Amount<5>` values that fit its scale. Take them out through
the scale, so what you render, hash or pay is what the document states:

```rust
use billing::{Amount, AmountScale};
use rust_decimal::dec;

let s = AmountScale::EN16931;
let total = Amount::<5>::parse("97.47")?;
assert_eq!(s.decimal(total)?.to_string(), "97.47"); // exactly the scale's decimals
assert_eq!(s.minor_units(total)?, 9747);             // cents
assert!(s.decimal(Amount::<5>::parse("97.471")?).is_err()); // never rounded on the way out

// Your own derived value, rounded as the document rounds.
assert_eq!(s.round(dec!(-2.345))?.to_string(), "-2.35");
```

The text of `decimal` is canonical (`-` for negatives, the scale's decimals, no `+` or
exponent), so it is the form to hash.

## Narrowing an `Amount`

| You want | Use | If it does not fit |
|---|---|---|
| fewer decimals, same type | `round_to(decimals, rounding)` | rounds |
| another precision, rounding | `rescale::<Q>(rounding)` | rounds |
| another precision, exactly | `exact::<Q>()` | `Err(ExcessPrecision)` |
| to a cash increment | `round_to_increment(increment, rounding)` | rounds |
| to know | `fits(decimals)` | `false` |

```rust
use billing::{Amount, Rounding};

let a = Amount::<5>::parse("10.03456")?;
assert_eq!(a.round_to(2, Rounding::HalfEven)?.to_string(), "10.03000");
assert_eq!(a.rescale::<2>(Rounding::HalfAwayFromZero)?.to_string(), "10.03");
assert!(a.exact::<2>().is_err());
assert!(!a.fits(2));

let five = Amount::<5>::parse("0.05")?;
assert_eq!(a.round_to_increment(five, Rounding::HalfAwayFromZero)?.to_string(), "10.05000");
assert_eq!((-a).round_to_increment(five, Rounding::HalfAwayFromZero)?.to_string(), "-10.05000");
```

Splitting an amount exactly — `Amount::split` and the free `split` — is on
[Splitting](../allocation/).

## `Price`, `UnitPrice`, `Quantity`, `Percent`

A **price is not money.** 0.123456 EUR/kWh is a lawful item net price (BT-146); it
becomes money only when multiplied by a quantity and reduced once. So `Price` wraps an
exact `Decimal` of any precision.

| Type | Business terms | Notes |
|---|---|---|
| `Price` | BT-146 | exact `Decimal`; must be ≥ 0 where it is used (`BR-27`) |
| `UnitPrice` | BT-146, BT-149, BT-150 | a `Price` per base quantity (default 1) in an optional unit |
| `Quantity` | BT-129, BT-130 | signed value and a unit code; **the sign is the direction** |
| `Percent` | BT-96, BT-119, BT-138 … | `Percent::new(dec!(19))` is 19 %; every percentage input takes one, a bare `Decimal` does not compile |

```rust
use billing::{Line, Price, Quantity, UnitPrice};
use rust_decimal::dec;

// 12.00 per 100 kg, 250 kg delivered: 250 × 12 / 100 = 30.
let per_100kg = UnitPrice::new(Price::new(dec!(12))).with_base_quantity(dec!(100)).with_unit("KGM");
let line = Line::new("gravel", Quantity::new(dec!(250), "KGM"), per_100kg);
assert_eq!(line.exact_net()?.value(), dec!(30));

// A refund is a negative quantity at a non-negative price.
let refund = Line::fixed("refund", dec!(-50));
assert_eq!(refund.quantity().value(), dec!(-1));
assert_eq!(refund.price().price().value(), dec!(50));
```

Constructors are infallible; the EN 16931 checks on them — price ≥ 0 (`BR-27`), base
quantity > 0 (`PEPPOL-EN16931-R121`), price unit = quantity unit
(`PEPPOL-EN16931-R130`) — run inside `build()` and come back with the line's
[location](../errors/).

## `Currency`

A `Currency` is three ASCII letters, stored uppercase. The ISO 4217 code list
(`BR-CL-04`) is the format layer's check. There is no `Default`.

```rust
use billing::Currency;

assert_eq!(Currency::new("pln")?.code(), "PLN");
assert!(Currency::new("EURO").is_err());
const NOK: Currency = Currency::of(*b"NOK").unwrap(); // a bad code fails to compile
assert_eq!(NOK.to_string(), "NOK");
```

## Serialisation

With the `serde` feature, `Amount`, `ExactDecimal`, `Price` and every `Decimal` field of the crate
serialise as decimal **strings** in the `parse` grammar; JSON numbers are refused.
Derived reports (`VatGroup`, `CreditApplication`) serialise but do not deserialise.

For your own `Decimal` fields, `#[serde(with = "billing::decimal_str")]` (and
`billing::decimal_str::option`) applies the same rule. A bare `Decimal` follows
`rust_decimal`'s serde, which accepts JSON numbers.

```rust
use billing::Amount;

let a: Amount = serde_json::from_str("\"12.50\"")?;
assert_eq!(serde_json::to_string(&a)?, "\"12.50000\"");
assert!(serde_json::from_str::<Amount>("12.5").is_err());
```
