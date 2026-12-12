//! CSV for a German Steuerberater (REF formats/business/csv.ts): UTF-8 with BOM, `;`, CRLF,
//! decimal comma. Ported: `csv_table`, `csv_amount`, `expenses_csv`, `invoice_csv_rows`,
//! `invoices_csv`, `payments_csv`, `vat_csv`.
//!
//! Owner: kh D2. Cells are strings (numbers are written by the caller). Deviation: the row sort
//! compares bytes where TS uses `localeCompare` (same for ISO dates and document numbers).

use super::records::{Expense, Issued, Payment};
use super::repo::BusinessRepo;
use super::status::derive_invoice_status;
use super::vat::{VatBasis, VatSummary};

fn field(text: &str) -> String {
    if text.contains([';', '"', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// A free-text field that a spreadsheet would run as a formula gets a leading `'`. Applied to
/// text fields only, so negative amounts (`-10,00`) stay numbers.
fn text(value: Option<&str>) -> String {
    let v = value.unwrap_or("");
    if v.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{v}")
    } else {
        v.to_string()
    }
}

pub fn csv_table(rows: &[Vec<String>]) -> String {
    let body: String = rows
        .iter()
        .map(|r| {
            format!(
                "{}\r\n",
                r.iter().map(|c| field(c)).collect::<Vec<_>>().join(";")
            )
        })
        .collect();
    format!("\u{feff}{body}")
}

/// Minor units as `1234,56`: no thousands separator, `-` for negatives.
pub fn csv_amount(minor: i64) -> String {
    let digits = format!("{:0>3}", minor.unsigned_abs());
    let cut = digits.len() - 2;
    format!(
        "{}{},{}",
        if minor < 0 { "-" } else { "" },
        &digits[..cut],
        &digits[cut..]
    )
}

fn csv_rate(rate: &str) -> String {
    rate.replacen('.', ",", 1)
}

fn row(cells: &[&str]) -> Vec<String> {
    cells.iter().map(|c| (*c).to_string()).collect()
}

pub fn expenses_csv(expenses: &[Expense]) -> String {
    let mut rows = vec![row(&[
        "Datum",
        "Lieferant",
        "Beschreibung",
        "Kategorie",
        "Netto",
        "USt-Satz",
        "USt",
        "Brutto",
        "Kunde",
        "Projekt",
        "Beleg",
    ])];
    for e in expenses {
        rows.push(vec![
            e.date.clone(),
            text(Some(&e.supplier)),
            text(Some(&e.description)),
            text(Some(&e.category)),
            csv_amount(e.net),
            csv_rate(&e.vat_rate),
            csv_amount(e.vat),
            csv_amount(e.gross),
            text(e.client.as_deref()),
            text(e.project.as_deref()),
            text(e.receipt.as_deref()),
        ]);
    }
    csv_table(&rows)
}

fn doc_type(kind: &str) -> &'static str {
    match kind {
        "invoice" => "Rechnung",
        "credit-note" => "Rechnungskorrektur",
        _ => "Angebot",
    }
}

/// `paid` and `open` come from `derive_invoice_status`, so the CSV never re-derives status.
#[derive(Debug, Clone, PartialEq)]
pub struct InvoiceCsvRow {
    pub issued: Issued,
    pub paid: i64,
    pub open: i64,
}

/// Invoices and credit notes issued in `year`, by issue date then number; credit notes are
/// never open.
pub fn invoice_csv_rows(repo: &BusinessRepo, year: i64) -> Vec<InvoiceCsvRow> {
    let prefix = format!("{year}-");
    let mut docs: Vec<&Issued> = repo
        .issued
        .iter()
        .map(|l| &l.doc)
        .filter(|d| d.kind != "offer" && d.issue_date.starts_with(&prefix))
        .collect();
    docs.sort_by(|a, b| {
        a.issue_date
            .cmp(&b.issue_date)
            .then_with(|| a.number.cmp(&b.number))
    });
    let credit_notes: Vec<Issued> = repo
        .issued
        .iter()
        .map(|l| &l.doc)
        .filter(|d| d.kind == "credit-note")
        .cloned()
        .collect();
    docs.into_iter()
        .map(|issued| {
            // `today` only decides overdue/sent states; paid and open do not depend on it.
            let status = derive_invoice_status(
                issued,
                &repo.payments,
                &credit_notes,
                &[],
                &issued.issue_date,
            );
            InvoiceCsvRow {
                issued: issued.clone(),
                paid: status.paid,
                open: if issued.kind == "credit-note" {
                    0
                } else {
                    status.open
                },
            }
        })
        .collect()
}

/// Credit notes are written negative and never open.
pub fn invoices_csv(rows: &[InvoiceCsvRow]) -> String {
    let mut out = vec![row(&[
        "Nummer", "Typ", "Datum", "Kunde", "Netto", "USt", "Brutto", "Bezahlt", "Offen",
    ])];
    for InvoiceCsvRow {
        issued: d,
        paid,
        open,
    } in rows
    {
        let credit = d.kind == "credit-note";
        let sign = if credit { -1 } else { 1 };
        out.push(vec![
            d.number.clone(),
            doc_type(&d.kind).to_string(),
            d.issue_date.clone(),
            text(Some(&d.buyer.name)),
            csv_amount(sign * d.totals.net),
            csv_amount(sign * d.totals.vat),
            csv_amount(sign * d.totals.gross),
            csv_amount(*paid),
            csv_amount(if credit { 0 } else { *open }),
        ]);
    }
    csv_table(&out)
}

pub fn payments_csv(payments: &[Payment]) -> String {
    let mut rows = vec![row(&["Datum", "Rechnung", "Betrag", "Methode", "Referenz"])];
    for p in payments {
        rows.push(vec![
            p.date.clone(),
            p.invoice.clone(),
            csv_amount(p.amount),
            text(p.method.as_deref()),
            text(p.ref_.as_deref()),
        ]);
    }
    csv_table(&rows)
}

/// Small-business periods keep their row with zeros, so a year's file has every period.
pub fn vat_csv(summaries: &[VatSummary]) -> String {
    let mut rows = vec![row(&[
        "Zeitraum",
        "Basis",
        "Umsatzsteuer",
        "Vorsteuer",
        "Reverse-Charge netto",
        "Zahllast",
    ])];
    for s in summaries {
        rows.push(match s {
            VatSummary::Applicable {
                period,
                basis,
                output_tax,
                input_tax,
                reverse_charge_net,
                payable,
                ..
            } => vec![
                period.clone(),
                match basis {
                    VatBasis::Accrual => "Soll",
                    VatBasis::Cash => "Ist",
                }
                .to_string(),
                csv_amount(*output_tax),
                csv_amount(*input_tax),
                csv_amount(*reverse_charge_net),
                csv_amount(*payable),
            ],
            VatSummary::NotApplicable { period } => {
                let mut r = vec![period.clone(), "Kleinunternehmer".to_string()];
                r.extend(std::iter::repeat_n(csv_amount(0), 4));
                r
            }
        });
    }
    csv_table(&rows)
}

#[cfg(test)]
mod tests {
    use crate::formats::business::records::Totals;
    use crate::formats::business::repo::{LoadedIssued, fixture::fixture_repo, load_business_repo};

    use super::*;

    const BOM: &str = "\u{feff}";

    fn lines(csv: &str) -> Vec<String> {
        csv.strip_prefix(BOM)
            .unwrap()
            .split("\r\n")
            .map(String::from)
            .collect()
    }

    /// The TS fixture invoice: 2026-10-26, net 84250, vat 15888, gross 100138, buyer Acme GmbH.
    fn inv() -> Issued {
        let mut d = load_business_repo(&fixture_repo(), &[])
            .issued
            .into_iter()
            .find(|l| l.doc.number == "RE-2026-0001")
            .unwrap()
            .doc;
        d.totals = Totals {
            net: 84250,
            vat: 15888,
            gross: 100138,
            breakdown: vec![],
        };
        d
    }

    fn credit_note(totals: Totals) -> Issued {
        Issued {
            number: "RE-2026-0002".into(),
            kind: "credit-note".into(),
            type_code: Some(381),
            issue_date: "2026-11-01".into(),
            corrects: Some(inv().number),
            totals,
            ..inv()
        }
    }

    fn expense(date: &str) -> Expense {
        Expense {
            id: "01M55FJ500NTZ49EKRX27CHPV0".into(),
            date: date.into(),
            supplier: "X".into(),
            description: "Y".into(),
            category: "z".into(),
            net: 100,
            vat: 8,
            gross: 108,
            vat_rate: "7.5".into(),
            client: None,
            project: None,
            receipt: None,
        }
    }

    fn rows(r: &[&[&str]]) -> Vec<Vec<String>> {
        r.iter().map(|x| row(x)).collect()
    }

    #[test]
    fn csv_table_writes_a_bom_semicolons_crlf_and_quotes_only_where_needed() {
        assert_eq!(
            csv_table(&rows(&[&["a;b", "x\"y"], &["1"]])),
            format!("{BOM}\"a;b\";\"x\"\"y\"\r\n1\r\n")
        );
        assert_eq!(
            csv_table(&rows(&[&["line\nbreak", "cr\r", "plain", "-3"]])),
            format!("{BOM}\"line\nbreak\";\"cr\r\";plain;-3\r\n")
        );
    }

    #[test]
    fn csv_amount_uses_a_decimal_comma_and_a_minus_sign() {
        for (n, s) in [
            (-50, "-0,50"),
            (123456, "1234,56"),
            (0, "0,00"),
            (-123456789, "-1234567,89"),
            (5, "0,05"),
            (100000000, "1000000,00"),
        ] {
            assert_eq!(csv_amount(n), s);
        }
    }

    #[test]
    fn expenses_write_the_header_and_one_row() {
        let csv = expenses_csv(&[Expense {
            id: "01M55FJ500NTZ49EKRX27CHPV0".into(),
            date: "2026-10-05".into(),
            supplier: "Bahn; DB".into(),
            description: "Ticket".into(),
            category: "travel".into(),
            net: 9346,
            vat: 654,
            gross: 10000,
            vat_rate: "7".into(),
            client: Some("acme-gmbh".into()),
            project: None,
            receipt: Some("01M55FJ500NTZ49EKRX27CHPV0.pdf".into()),
        }]);
        assert!(csv.starts_with(BOM));
        assert_eq!(
            lines(&csv),
            [
                "Datum;Lieferant;Beschreibung;Kategorie;Netto;USt-Satz;USt;Brutto;Kunde;Projekt;Beleg",
                "2026-10-05;\"Bahn; DB\";Ticket;travel;93,46;7;6,54;100,00;acme-gmbh;;01M55FJ500NTZ49EKRX27CHPV0.pdf",
                "",
            ]
        );
    }

    #[test]
    fn expenses_write_decimal_rates_with_a_comma() {
        assert_eq!(
            lines(&expenses_csv(&[expense("2026-10-05")]))[1],
            "2026-10-05;X;Y;z;1,00;7,5;0,08;1,08;;;"
        );
    }

    #[test]
    fn invoices_write_invoices_and_credit_notes_credit_notes_negative() {
        let cn = credit_note(Totals {
            net: 1000,
            vat: 190,
            gross: 1190,
            breakdown: vec![],
        });
        let csv = invoices_csv(&[
            InvoiceCsvRow {
                issued: inv(),
                paid: 50000,
                open: 49948,
            },
            InvoiceCsvRow {
                issued: cn,
                paid: 0,
                open: 0,
            },
        ]);
        assert_eq!(
            lines(&csv),
            [
                "Nummer;Typ;Datum;Kunde;Netto;USt;Brutto;Bezahlt;Offen",
                "RE-2026-0001;Rechnung;2026-10-26;Acme GmbH;842,50;158,88;1001,38;500,00;499,48",
                "RE-2026-0002;Rechnungskorrektur;2026-11-01;Acme GmbH;-10,00;-1,90;-11,90;0,00;0,00",
                "",
            ]
        );
    }

    fn payment(date: &str, invoice: &str, amount: i64) -> Payment {
        Payment {
            id: "01M5KA3Q00W16BGNTZ49EKRX28".into(),
            date: date.into(),
            invoice: invoice.into(),
            amount,
            method: None,
            ref_: None,
        }
    }

    #[test]
    fn payments_write_the_header_and_rows() {
        let csv = payments_csv(&[
            Payment {
                method: Some("bank".into()),
                ref_: Some("RE-2026-0001".into()),
                ..payment("2026-11-02", "RE-2026-0001", 100138)
            },
            payment("2026-11-03", "RE-2026-0002", 5),
        ]);
        assert_eq!(
            lines(&csv),
            [
                "Datum;Rechnung;Betrag;Methode;Referenz",
                "2026-11-02;RE-2026-0001;1001,38;bank;RE-2026-0001",
                "2026-11-03;RE-2026-0002;0,05;;",
                "",
            ]
        );
    }

    #[test]
    fn vat_writes_soll_ist_summaries_and_zeros_for_small_business() {
        let applicable = |period: &str, basis, o, i, r, p| VatSummary::Applicable {
            period: period.into(),
            basis,
            output: vec![],
            output_tax: o,
            input_tax: i,
            reverse_charge_net: r,
            payable: p,
        };
        let csv = vat_csv(&[
            applicable("2026-Q4", VatBasis::Accrual, 17408, 1900, 30000, 15508),
            applicable("2026-11", VatBasis::Cash, 100, 300, 0, -200),
            VatSummary::NotApplicable {
                period: "2026".into(),
            },
        ]);
        assert_eq!(
            lines(&csv),
            [
                "Zeitraum;Basis;Umsatzsteuer;Vorsteuer;Reverse-Charge netto;Zahllast",
                "2026-Q4;Soll;174,08;19,00;300,00;155,08",
                "2026-11;Ist;1,00;3,00;0,00;-2,00",
                "2026;Kleinunternehmer;0,00;0,00;0,00;0,00",
                "",
            ]
        );
    }

    #[test]
    fn invoice_csv_rows_take_paid_and_open_from_the_derived_status() {
        let cn = credit_note(Totals {
            net: 10000,
            vat: 1900,
            gross: 11900,
            breakdown: vec![],
        });
        let offer = Issued {
            number: "AN-2026-001".into(),
            kind: "offer".into(),
            type_code: None,
            ..inv()
        };
        let old = Issued {
            number: "RE-2025-0009".into(),
            issue_date: "2025-12-30".into(),
            ..inv()
        };
        let repo = BusinessRepo {
            issued: [cn, offer, old, inv()]
                .into_iter()
                .map(|doc| LoadedIssued {
                    path: doc.number.clone(),
                    doc,
                })
                .collect(),
            payments: vec![payment("2026-11-02", "RE-2026-0001", 50000)],
            ..BusinessRepo::default()
        };
        let r = invoice_csv_rows(&repo, 2026);
        let got: Vec<_> = r
            .iter()
            .map(|r| (r.issued.number.as_str(), r.paid, r.open))
            .collect();
        assert_eq!(
            got,
            [
                ("RE-2026-0001", 50000, 100138 - 50000 - 11900),
                ("RE-2026-0002", 0, 0)
            ]
        );
        assert_eq!(
            lines(&invoices_csv(&r))[1],
            "RE-2026-0001;Rechnung;2026-10-26;Acme GmbH;842,50;158,88;1001,38;500,00;382,38"
        );
    }

    #[test]
    fn formula_injection_prefixes_text_fields_with_an_apostrophe() {
        let csv = expenses_csv(&[Expense {
            date: "2026-10-03".into(),
            supplier: "=HYPERLINK(\"x\")".into(),
            description: "-1+cmd".into(),
            category: "@sum".into(),
            net: -1000,
            vat: 0,
            gross: -1000,
            vat_rate: "0".into(),
            client: Some("\tacme".into()),
            project: Some("\rweb".into()),
            receipt: Some("01M55FJ500NTZ49EKRX27CHPV0.pdf".into()),
            ..expense("2026-10-03")
        }]);
        assert_eq!(
            lines(&csv)[1],
            "2026-10-03;\"'=HYPERLINK(\"\"x\"\")\";'-1+cmd;'@sum;-10,00;0;0,00;-10,00;'\tacme;\"'\rweb\";01M55FJ500NTZ49EKRX27CHPV0.pdf"
        );
    }

    #[test]
    fn guards_client_names_payment_methods_and_references_but_not_amounts() {
        let d = Issued {
            buyer: crate::formats::business::records::Party {
                name: "=cmd".into(),
                ..inv().buyer
            },
            ..inv()
        };
        let inv_csv = invoices_csv(&[InvoiceCsvRow {
            issued: d,
            paid: 0,
            open: 1,
        }]);
        assert_eq!(lines(&inv_csv)[1].split(';').nth(3), Some("'=cmd"));
        let pay = payments_csv(&[Payment {
            method: Some("+bank".into()),
            ref_: Some("@ref".into()),
            ..payment("2026-11-02", "RE-2026-0001", -5)
        }]);
        assert_eq!(lines(&pay)[1], "2026-11-02;RE-2026-0001;-0,05;'+bank;'@ref");
    }

    #[test]
    fn csv_table_itself_is_unchanged() {
        assert_eq!(csv_table(&rows(&[&["=a"]])), format!("{BOM}=a\r\n"));
    }
}
