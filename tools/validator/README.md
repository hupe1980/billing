# Check the invoice examples

Run `just validator` at the repository root with Java 11+, Python 3.10+,
curl and Rust 1.88+. Set `JAVA` to an executable or set `JAVA_HOME` if
Java is outside your path. On Apple Silicon the runner also checks Homebrew.
The root crate retains Rust 1.85 and its existing dependencies.

The first run downloads three pinned archives into `target/validator`.
For offline use, set `VALIDATOR_ARCHIVES` to a directory containing the
three filenames listed in [run.py](run.py) and cache the locked Rust dependencies.
Each run prints its own output directory with synthetic invoices, raw XML
reports, Rust control findings, KoSIT log, Peppol results and `results.json`.
No invoice data leaves the machine.

The published `en16931` 0.13 adapter requires `billing` 0.20. The test-only
[adapter package](adapter.rs) re-exports this checkout so both
sides use the same Rust types and calculations. This checks adapter source
compatibility. An application using crates.io alone needs matching crate versions.
After `just validator` prepares the test manifest under `target/`, inspect the graph with `cargo tree -i billing@0.21.0 --locked --manifest-path tools/validator/Cargo.toml`.

## What passes

Thirteen documents from the four examples round-trip through UBL and CII.
All 26 must match the respective XRechnung scenario. Raising the gross
total by one cent in both syntaxes must trigger BR-CO-15 and BR-CO-16.
Removing the UBL buyer reference must trigger BR-DE-15. Rust reports
fatal findings. KoSIT reports errors and rejects the three controls.
The runner checks the actual document digest, scenario, assessment,
validity and findings for each file.

[KoSIT 1.6.3](https://github.com/itplr-kosit/validator/releases/tag/v1.6.3)
with [configuration 2026-08-31](https://github.com/itplr-kosit/validator-configuration-xrechnung/releases/tag/v2026-08-31)
embeds CEN 1.3.16. The Rust suite uses 1.3.17.
Separately, Saxon-HE 12.9 evaluates the R040 and R120 expressions from
[Peppol 3.1.0](https://github.com/OpenPEPPOL/peppol-bis-invoice-3/releases/tag/3.1.0)
on small synthetic elements. Compare [the expected output](peppol.expected)
with the exact arithmetic tests. For example, 0.03 × (2 ÷ 3) crosses the
tolerance in Saxon due to division precision. These checks cover selected
profiles and operands. They do not certify an invoice for every recipient.
