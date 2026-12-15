+++
title = "Documentation"
description = "Calculate invoice totals, rate usage, split costs and handle VAT in Rust. Each guide includes tested examples."
sort_by = "weight"
template = "section.html"
page_template = "page.html"
insert_anchor_links = "left"
+++

## Where to start

- **Evaluating:** [Getting started](getting-started/), then
  [EN 16931 and scope](e-invoicing/).
- **Rating usage:** [Metering](metering/), [Pricing](pricing/),
  [Allowances, charges and levies](tax-and-discounts/).
- **Emitting EN 16931** (XRechnung, Peppol BIS, ZUGFeRD, Factur-X):
  [The totals chain](totals/), [VAT](vat-breakdown/), [Errors](errors/).
- **Upgrading:** the [CHANGELOG](https://github.com/hupe1980/billing/blob/main/CHANGELOG.md) (old → new per release).

Every rule id cited here exists in the pinned CEN, Peppol or KoSIT Schematron and is
hash-locked in `citations.lock`. This is not legal or tax advice.
