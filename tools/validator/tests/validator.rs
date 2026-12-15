#[allow(dead_code)]
#[path = "../../../examples/cloud_compute.rs"]
mod cloud_compute;
#[allow(dead_code)]
#[path = "../../../examples/cross_border_retail.rs"]
mod cross_border_retail;
#[allow(dead_code)]
#[path = "../../../examples/nebenkosten_split.rs"]
mod nebenkosten_split;
#[allow(dead_code)]
#[path = "../../../examples/saas_billing.rs"]
mod saas_billing;
use billing::Document;
use en16931::{
    Date, Identifier, Invoice,
    invoice::{
        Code, Contact, CreditTransfer, Party, PaymentInstructions, PaymentMeans, PostalAddress,
    },
    profiles,
};
use en16931_formats::Syntax;

fn mapped(doc: &Document) -> Result<Invoice, Box<dyn std::error::Error>> {
    let party = |name: &str, mail: &str| Party {
        name: Some(name.into()),
        electronic_address: Some(Identifier::schemed(mail, "EM")),
        address: PostalAddress {
            line1: Some("Teststrasse 1".into()),
            city: Some("Berlin".into()),
            post_code: Some("10115".into()),
            country: Some(Code::new("DE")),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut seller = party("Test GmbH", "seller@example.test");
    seller.vat_identifier = Some("DE123456789".into());
    seller.contact = Contact {
        name: Some("Invoice Support".into()),
        phone: Some("+49 30 123456".into()),
        email: Some("support@example.test".into()),
    };
    let mut header = Invoice::builder(
        &profiles::XRECHNUNG,
        "TEST-001",
        Date::parse("2026-07-31")?,
        "380",
        doc.currency().code(),
    )
    .seller(seller)
    .buyer(party("Buyer GmbH", "buyer@example.test"))
    .business_process(profiles::PEPPOL_BILLING_PROCESS)
    .buyer_reference("04011000-12345-34")
    .due_in_days(14)
    .build();
    header.buyer.vat_identifier = Some("DE987654321".into());
    header.invoicing_period = Some(en16931::invoice::Period {
        start: Some(Date::parse("2026-07-01")?),
        end: Some(Date::parse("2026-07-31")?),
    });
    header.payment = Some(PaymentInstructions {
        means_code: Some(Code::new("58")),
        means_text: None,
        remittance_information: None,
        means: Some(PaymentMeans::CreditTransfer(vec![CreditTransfer {
            account_identifier: Some("DE02120300000000202051".into()),
            account_name: Some("Test GmbH".into()),
            provider_identifier: None,
        }])),
    });
    Ok(en16931::billing_adapter::from_billing(doc, header)?)
}
#[test]
fn validate_examples() -> Result<(), Box<dyn std::error::Error>> {
    let output = std::env::var_os("VALIDATOR_OUTPUT").map(std::path::PathBuf::from);
    let saas = saas_billing::invoices()?;
    let doc = &saas[0];
    let cloud = cloud_compute::invoices()?;
    let retail = cross_border_retail::invoices()?;
    let flats = nebenkosten_split::invoices()?;
    for (case, doc) in [
        ("saas", doc),
        ("quiet", &saas[1]),
        ("reversal", &doc.negated()),
        ("cloud", &cloud[0]),
        ("export", &retail[0]),
        ("reverse-charge", &retail[1]),
        ("USD", &retail[2]),
        ("USD-credit", &retail[3]),
        ("supplier", &flats[0]),
        ("flat1", &flats[1]),
        ("flat2", &flats[2]),
        ("flat3", &flats[3]),
        ("flat4", &flats[4]),
    ] {
        let inv = mapped(doc)?;
        let report = profiles::XRECHNUNG.validate(&inv);
        assert!(report.is_valid(), "{case} {report}");
        assert_eq!(
            inv.totals.gross_total.into_decimal(),
            doc.tax_inclusive_total().to_decimal()
        );
        assert_eq!(inv.vat_breakdown.len(), doc.vat_groups().len());
        for (g, v) in inv.vat_breakdown.iter().zip(doc.vat_groups()) {
            assert_eq!(
                g.taxable_amount.into_decimal(),
                v.taxable_base().to_decimal()
            );
            assert_eq!(g.tax_amount.into_decimal(), v.tax().to_decimal());
        }
        for syntax in [Syntax::Ubl, Syntax::Cii] {
            let xml = en16931_formats::write_unchecked(&inv, syntax)?;
            assert!(xml.entries.is_empty(), "{case} {:?}", xml.entries);
            let back = en16931_formats::read(xml.xml.as_bytes())?;
            assert!(back.entries.is_empty(), "{case} {:?}", back.entries);
            assert_eq!(inv, back.invoice, "{case} {syntax:?}");
            if case == "saas" {
                let tag = match syntax {
                    Syntax::Ubl => "cbc:TaxInclusiveAmount",
                    Syntax::Cii => "ram:GrandTotalAmount",
                    _ => unreachable!(),
                };
                let mut controls = vec![(
                    "gross",
                    format!(">369.50</{tag}>"),
                    format!(">369.51</{tag}>"),
                    "BR-CO-15",
                )];
                if syntax == Syntax::Ubl {
                    controls.push((
                        "buyer",
                        "<cbc:BuyerReference>04011000-12345-34</cbc:BuyerReference>".into(),
                        String::new(),
                        "BR-DE-15",
                    ));
                }
                for (name, old, new, rule) in controls {
                    assert_eq!(xml.xml.matches(&old).count(), 1);
                    let invalid = xml.xml.replace(&old, &new);
                    let parsed = en16931_formats::read(invalid.as_bytes())?;
                    assert!(parsed.entries.is_empty());
                    let result = profiles::XRECHNUNG.validate(&parsed.invoice);
                    assert!(
                        !result.is_valid() && result.findings().iter().any(|f| f.rule == rule),
                        "{name} {result}"
                    );
                    if let Some(dir) = &output {
                        std::fs::write(dir.join(format!("{name}-{syntax:?}.xml")), invalid)?;
                        std::fs::write(
                            dir.join(format!("{name}-{syntax:?}.txt")),
                            result.to_string(),
                        )?;
                    }
                }
            }
            if let Some(dir) = &output {
                std::fs::write(dir.join(format!("{case}-{syntax:?}.xml")), xml.xml)?;
            }
        }
    }
    Ok(())
}
