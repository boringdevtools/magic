//! Payment action (REF formats/business/actions/payments.ts): `record_payment`. All of
//! payments.ts. Deviation: `Payment` minus `id` is `PaymentInput`.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7).

use serde_json::{Value, to_value};

use crate::formats::business::issue::{Action, ActionOutput, TextChanges, refuse};
use crate::formats::business::jsonl::append_jsonl;
use crate::formats::business::money::format_minor;
use crate::formats::business::paths::payments_path;
use crate::formats::business::records::{Payment, RecordKind, key_order};
use crate::formats::business::repo::BusinessRepo;
use crate::formats::business::validate::validate_payment;

/// A payment before it has an id (`Omit<Payment, 'id'>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentInput {
    pub date: String,
    pub invoice: String,
    pub amount: i64,
    pub method: Option<String>,
    pub ref_: Option<String>,
}

/// `payments_text` is the current text of the payment date's year file, or `None` when it has
/// none. The year comes from `payment.date`: a late December invoice paid in January lands in the
/// new year.
pub fn record_payment(
    repo: &BusinessRepo,
    payments_text: Option<&str>,
    payment: &PaymentInput,
    id: &str,
) -> Action {
    let invoice = repo
        .issued
        .iter()
        .find(|i| i.doc.number == payment.invoice)
        .map(|i| &i.doc);
    // Credit notes reduce what is owed through `corrects`; a payment against one would be
    // counted twice.
    let Some(invoice) = invoice.filter(|i| i.kind == "invoice") else {
        return Err(refuse(
            "invoice",
            format!("unknown invoice \"{}\"", payment.invoice),
        ));
    };
    let full = Payment {
        id: id.to_string(),
        date: payment.date.clone(),
        invoice: payment.invoice.clone(),
        amount: payment.amount,
        method: payment.method.clone(),
        ref_: payment.ref_.clone(),
    };
    let checked = validate_payment(&to_value(&full).unwrap_or_default())?;
    let year: u32 = payment
        .date
        .get(..4)
        .and_then(|y| y.parse().ok())
        .unwrap_or(0);
    let file = payments_path(year);
    let currency = invoice
        .currency
        .clone()
        .or_else(|| repo.profile.as_ref().map(|p| p.currency.clone()))
        .unwrap_or_else(|| "EUR".to_string());
    let Value::Object(body) = to_value(&checked).unwrap_or_default() else {
        unreachable!("records serialize to objects")
    };
    Ok(ActionOutput {
        changes: TextChanges::from([(
            file,
            Some(append_jsonl(
                payments_text.unwrap_or(""),
                &body,
                &key_order(RecordKind::Payment),
            )),
        )]),
        message: format!(
            "business: payment {} {currency} for {}",
            format_minor(payment.amount, &currency),
            payment.invoice
        ),
    })
}

#[cfg(test)]
mod tests {
    use crate::formats::business::check::{CheckInput, Level, check_business_repo};
    use crate::formats::business::paths::{BusinessPath, classify_business_path};
    use crate::formats::business::repo::{LoadedIssued, fixture::fixture_repo, load_business_repo};

    use super::*;

    const ID: &str = "01M5AMBK0038DJQW16BGNTZ49F";

    fn repo() -> BusinessRepo {
        load_business_repo(&fixture_repo(), &[])
    }

    fn pay() -> PaymentInput {
        PaymentInput {
            date: "2027-01-03".into(),
            invoice: "RE-2026-0001".into(),
            amount: 50000,
            method: Some("transfer".into()),
            ref_: None,
        }
    }

    fn path_of(a: Action) -> String {
        a.unwrap_err()[0].path.clone()
    }

    #[test]
    fn appends_to_the_year_file_of_the_payment_date_and_names_the_invoice() {
        let r = record_payment(&repo(), None, &pay(), ID).unwrap();
        assert_eq!(r.changes.keys().collect::<Vec<_>>(), [&payments_path(2027)]);
        assert_eq!(
            classify_business_path(&payments_path(2027)),
            BusinessPath::Payments { year: 2027 }
        );
        assert_eq!(
            r.changes[&payments_path(2027)].as_deref(),
            Some(
                &format!(
                    "{{\"id\":\"{ID}\",\"date\":\"2027-01-03\",\"invoice\":\"RE-2026-0001\",\"amount\":50000,\"method\":\"transfer\"}}\n"
                )[..]
            )
        );
        assert_eq!(r.message, "business: payment 500.00 EUR for RE-2026-0001");
    }

    #[test]
    fn keeps_the_existing_lines_byte_for_byte() {
        let existing = "{\"id\":\"01M5AMBK0038DJQW16BGNTZ49E\",\"date\":\"2026-11-05\",\"invoice\":\"RE-2026-0001\",\"amount\":100138}\n";
        let p = PaymentInput {
            date: "2026-12-01".into(),
            ..pay()
        };
        let r = record_payment(&repo(), Some(existing), &p, ID).unwrap();
        assert!(
            r.changes[&payments_path(2026)]
                .as_deref()
                .unwrap()
                .starts_with(existing)
        );
    }

    #[test]
    fn refuses_an_unknown_invoice_an_offer_and_a_credit_note() {
        let unknown = PaymentInput {
            invoice: "RE-2026-9999".into(),
            ..pay()
        };
        assert_eq!(
            path_of(record_payment(&repo(), None, &unknown, ID)),
            "invoice"
        );
        let offer = PaymentInput {
            invoice: "AN-2026-001".into(),
            ..pay()
        };
        assert_eq!(
            path_of(record_payment(&repo(), None, &offer, ID)),
            "invoice"
        );
        let mut with_credit = repo();
        let mut doc = with_credit
            .issued
            .iter()
            .find(|i| i.doc.number == "RE-2026-0001")
            .unwrap()
            .doc
            .clone();
        doc.number = "GS-2026-0001".into();
        doc.kind = "credit-note".into();
        with_credit.issued.push(LoadedIssued {
            path: "x".into(),
            doc,
        });
        let credit = PaymentInput {
            invoice: "GS-2026-0001".into(),
            ..pay()
        };
        assert_eq!(
            path_of(record_payment(&with_credit, None, &credit, ID)),
            "invoice"
        );
    }

    #[test]
    fn refuses_a_zero_amount_and_a_bad_date() {
        let zero = PaymentInput { amount: 0, ..pay() };
        assert!(record_payment(&repo(), None, &zero, ID).is_err());
        let soon = PaymentInput {
            date: "soon".into(),
            ..pay()
        };
        assert!(record_payment(&repo(), None, &soon, ID).is_err());
    }

    #[test]
    fn produces_a_repository_the_check_accepts() {
        let mut files = fixture_repo();
        let r = record_payment(&repo(), None, &pay(), ID).unwrap();
        for (p, c) in r.changes {
            if let Some(c) = c {
                files.insert(p, c);
            }
        }
        let errors: Vec<_> = check_business_repo(&CheckInput {
            files: &files,
            changes: None,
            symlinks: &[],
            today: "2027-01-10",
        })
        .into_iter()
        .filter(|f| f.level == Level::Error)
        .collect();
        assert_eq!(errors, []);
    }
}
