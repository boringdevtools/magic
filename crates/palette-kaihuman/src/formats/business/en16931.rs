//! Plain EN 16931 invoice data (BT = business term, BG = business group), from an issued record
//! (REF formats/business/en16931.ts). Amounts are decimal strings with 2 places; a credit note
//! keeps positive amounts and says so with type code 381. Owner: E1 (docs/plans/kh-cli-plan.md
//! section 7).

use super::money::{Decimal, format_decimal};
use super::records::{Address, Issued, Party, Person};
use super::totals::line_net;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct En16931Address {
    pub street: String,   // BT-35 / BT-50
    pub city: String,     // BT-37 / BT-52
    pub postcode: String, // BT-38 / BT-53
    pub country: String,  // BT-40 / BT-55
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    pub name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct En16931Party {
    pub name: String,                       // BT-27 / BT-44
    pub address: En16931Address,            // BG-5 / BG-8
    pub vat_id: Option<String>,             // BT-31 / BT-48
    pub tax_number: Option<String>,         // BT-32
    pub electronic_address: Option<String>, // BT-34 / BT-49
    pub contact: Option<Contact>,           // BG-6 (seller)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct En16931Line {
    pub id: String,           // BT-126
    pub name: String,         // BT-153
    pub quantity: String,     // BT-129
    pub unit_code: String,    // BT-130
    pub net_amount: String,   // BT-131
    pub unit_price: String,   // BT-146
    pub vat_category: String, // BT-151
    pub vat_rate: String,     // BT-152
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct En16931VatBreakdown {
    pub taxable_amount: String,           // BT-116
    pub tax_amount: String,               // BT-117
    pub category_code: String,            // BT-118
    pub rate: String,                     // BT-119
    pub exemption_reason: Option<String>, // BT-120
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentMeans {
    pub code: String,        // BT-81 ("58")
    pub iban: String,        // BT-84
    pub bic: Option<String>, // BT-86
    pub reference: String,   // BT-83
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct En16931Totals {
    pub line_net_total: String, // BT-106
    pub tax_exclusive: String,  // BT-109
    pub tax: String,            // BT-110
    pub tax_inclusive: String,  // BT-112
    pub payable: String,        // BT-115
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Period {
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct En16931Invoice {
    pub invoice_number: String,                  // BT-1
    pub issue_date: String,                      // BT-2
    pub type_code: String,                       // BT-3: "380" | "381"
    pub currency: String,                        // BT-5
    pub due_date: Option<String>,                // BT-9
    pub buyer_reference: Option<String>,         // BT-10
    pub preceding_invoice: Option<String>,       // BG-3 / BT-25
    pub seller: En16931Party,                    // BG-4
    pub buyer: En16931Party,                     // BG-7
    pub delivery_date: Option<String>,           // BT-72
    pub service_period: Option<Period>,          // BG-14
    pub payment_means: Option<PaymentMeans>,     // BG-16
    pub lines: Vec<En16931Line>,                 // BG-25
    pub vat_breakdown: Vec<En16931VatBreakdown>, // BG-23
    pub totals: En16931Totals,                   // BG-22
    pub notes: Vec<String>,                      // BT-22
}

/// REF money `formatMinor`: minor units as a 2-place decimal (currency unused there too).
pub fn format_minor(minor: i64) -> String {
    format_decimal(Decimal {
        units: i128::from(minor),
        scale: 2,
    })
}

/// TS spreads `...(x ? {k: x} : {})`: an empty string counts as absent.
fn some(s: &Option<String>) -> Option<String> {
    s.clone().filter(|v| !v.is_empty())
}

fn address(a: &Address) -> En16931Address {
    En16931Address {
        street: a.street.clone(),
        city: a.city.clone(),
        postcode: a.postcode.clone(),
        country: a.country.clone(),
    }
}

fn contact(p: &Person) -> Contact {
    Contact {
        name: p.name.clone(),
        email: p.email.clone(),
        phone: p.phone.clone(),
    }
}

fn party(p: &Party) -> En16931Party {
    En16931Party {
        name: p.name.clone(),
        address: address(&p.address),
        vat_id: some(&p.vat_id),
        tax_number: some(&p.tax_number),
        electronic_address: some(&p.electronic_address),
        contact: p.contact.as_ref().map(contact),
    }
}

/// Errors for an offer (no type code) and for amounts `line_net` rejects.
pub fn to_en16931(invoice: &Issued) -> Result<En16931Invoice, String> {
    let Some(type_code) = invoice.type_code else {
        return Err(format!(
            "{} is an offer; EN 16931 covers invoices and credit notes",
            invoice.number
        ));
    };
    // TS `??`: only a missing value falls through; an empty one is then dropped.
    let buyer_reference = some(
        &invoice
            .buyer_reference
            .clone()
            .or_else(|| invoice.buyer.leitweg_id.clone())
            .or_else(|| invoice.buyer.buyer_reference.clone()),
    );
    let mut lines = Vec::new();
    for (i, l) in invoice.lines.iter().enumerate() {
        lines.push(En16931Line {
            id: (i + 1).to_string(),
            name: l.description.clone(),
            quantity: l.quantity.clone(),
            unit_code: l.unit.clone(),
            net_amount: format_minor(line_net(l)?),
            unit_price: format_minor(l.unit_price),
            vat_category: l.vat_category.clone(),
            vat_rate: l.vat_rate.clone(),
        });
    }
    let t = &invoice.totals;
    Ok(En16931Invoice {
        invoice_number: invoice.number.clone(),
        issue_date: invoice.issue_date.clone(),
        type_code: if type_code == 380 { "380" } else { "381" }.to_string(),
        currency: invoice
            .currency
            .clone()
            .unwrap_or_else(|| "EUR".to_string()),
        due_date: some(&invoice.due_date),
        buyer_reference,
        preceding_invoice: some(&invoice.corrects),
        seller: party(&invoice.seller),
        buyer: party(&invoice.buyer),
        delivery_date: some(&invoice.service_date),
        service_period: invoice.service_period.as_ref().map(|p| Period {
            start: p.start.clone(),
            end: p.end.clone(),
        }),
        payment_means: invoice.payment.as_ref().map(|p| PaymentMeans {
            code: p.means_code.clone(),
            iban: p.iban.clone(),
            bic: some(&p.bic),
            reference: p.reference.clone(),
        }),
        lines,
        vat_breakdown: t
            .breakdown
            .iter()
            .map(|b| En16931VatBreakdown {
                taxable_amount: format_minor(b.taxable),
                tax_amount: format_minor(b.tax),
                category_code: b.category.clone(),
                rate: b.rate.clone(),
                exemption_reason: some(&b.exemption_reason),
            })
            .collect(),
        totals: En16931Totals {
            line_net_total: format_minor(t.net),
            tax_exclusive: format_minor(t.net),
            tax: format_minor(t.vat),
            tax_inclusive: format_minor(t.gross),
            payable: format_minor(t.gross),
        },
        notes: some(&invoice.notes)
            .into_iter()
            .chain(invoice.legal_notes.iter().cloned())
            .collect(),
    })
}

#[cfg(test)]
pub(crate) mod fixtures {
    //! The e-invoice fixtures (`tests/fixtures/einvoice/*.issued.json`), REF
    //! `einvoice-fixtures.test-helper.ts`; RE-2026-0001 is rebuilt from the REF test asserts
    //! because the REF fixture repo is not part of the port source.
    use super::super::records::Issued;

    pub const NAMES: [&str; 4] = ["invoice", "reverse-charge", "small-business", "credit-note"];

    pub fn dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/einvoice")
    }

    pub fn issued(name: &str) -> Issued {
        let text = std::fs::read_to_string(dir().join(format!("{name}.issued.json"))).unwrap();
        serde_json::from_str(&text).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::super::records::Issued;
    use super::*;

    fn inv() -> Issued {
        fixtures::issued("RE-2026-0001")
    }

    fn credit() -> Issued {
        let mut c = inv();
        c.payment = None;
        c.due_date = None;
        c.number = "RE-2026-0002".into();
        c.kind = "credit-note".into();
        c.type_code = Some(381);
        c.corrects = Some("RE-2026-0001".into());
        c
    }

    #[test]
    fn maps_header_and_totals() {
        let e = to_en16931(&inv()).unwrap();
        assert_eq!(e.invoice_number, "RE-2026-0001");
        assert_eq!(e.issue_date, "2026-10-26");
        assert_eq!(e.type_code, "380");
        assert_eq!(e.currency, "EUR");
        assert_eq!(e.due_date.as_deref(), Some("2026-11-09"));
        assert_eq!(
            e.totals,
            En16931Totals {
                line_net_total: "842.50".into(),
                tax_exclusive: "842.50".into(),
                tax: "158.88".into(),
                tax_inclusive: "1001.38".into(),
                payable: "1001.38".into(),
            }
        );
        assert_eq!(e.preceding_invoice, None);
    }

    #[test]
    fn maps_payment_means_from_the_invoice() {
        let e = to_en16931(&inv()).unwrap();
        assert_eq!(
            e.payment_means,
            Some(PaymentMeans {
                code: "58".into(),
                iban: "DE89370400440532013000".into(),
                bic: Some("COBADEFFXXX".into()),
                reference: "RE-2026-0001".into(),
            })
        );
    }

    #[test]
    fn maps_lines_with_per_line_rounded_nets() {
        let e = to_en16931(&inv()).unwrap();
        let l = |id: &str, name: &str, q: &str, u: &str, net: &str, price: &str, rate: &str| {
            En16931Line {
                id: id.into(),
                name: name.into(),
                quantity: q.into(),
                unit_code: u.into(),
                net_amount: net.into(),
                unit_price: price.into(),
                vat_category: "S".into(),
                vat_rate: rate.into(),
            }
        };
        assert_eq!(
            e.lines,
            vec![
                l("1", "Dev", "7.5", "HUR", "712.50", "95.00", "19"),
                l("2", "Setup", "1", "C62", "120.00", "120.00", "19"),
                l("3", "Book", "1", "C62", "10.00", "10.00", "7"),
            ]
        );
    }

    #[test]
    fn maps_the_vat_breakdown_parties_and_service_period() {
        let e = to_en16931(&inv()).unwrap();
        let b = |t: &str, x: &str, r: &str| En16931VatBreakdown {
            taxable_amount: t.into(),
            tax_amount: x.into(),
            category_code: "S".into(),
            rate: r.into(),
            exemption_reason: None,
        };
        assert_eq!(
            e.vat_breakdown,
            vec![b("832.50", "158.18", "19"), b("10.00", "0.70", "7")]
        );
        assert_eq!(e.seller.name, "Kai Mustermann");
        assert_eq!(e.seller.vat_id.as_deref(), Some("DE123456789"));
        assert_eq!(
            e.seller.address,
            En16931Address {
                street: "Musterstrasse 1".into(),
                city: "Berlin".into(),
                postcode: "10115".into(),
                country: "DE".into(),
            }
        );
        assert_eq!(e.buyer.name, "Acme GmbH");
        assert_eq!(e.buyer.vat_id.as_deref(), Some("DE987654321"));
        assert_eq!(
            e.service_period,
            Some(Period {
                start: "2026-10-01".into(),
                end: "2026-10-25".into()
            })
        );
    }

    #[test]
    fn keeps_credit_notes_positive_and_points_at_the_corrected_invoice() {
        let c = to_en16931(&credit()).unwrap();
        assert_eq!(c.type_code, "381");
        assert_eq!(c.preceding_invoice.as_deref(), Some("RE-2026-0001"));
        assert_eq!(c.totals.payable, "1001.38");
        assert_eq!(c.payment_means, None);
        assert_eq!(c.due_date, None);
    }

    #[test]
    fn takes_the_buyer_reference_from_the_document_then_the_leitweg_id() {
        let mut a = inv();
        a.buyer_reference = Some("04011000-1234512345-35".into());
        assert_eq!(
            to_en16931(&a).unwrap().buyer_reference.as_deref(),
            Some("04011000-1234512345-35")
        );
        let mut b = inv();
        b.buyer.leitweg_id = Some("991-01234-44".into());
        assert_eq!(
            to_en16931(&b).unwrap().buyer_reference.as_deref(),
            Some("991-01234-44")
        );
        let mut c = inv();
        c.buyer.leitweg_id = Some(String::new());
        c.buyer.buyer_reference = Some("X".into());
        assert_eq!(to_en16931(&c).unwrap().buyer_reference, None);
    }

    #[test]
    fn errors_for_offers() {
        let mut o = inv();
        o.type_code = None;
        assert!(to_en16931(&o).unwrap_err().contains("offer"));
    }
}
