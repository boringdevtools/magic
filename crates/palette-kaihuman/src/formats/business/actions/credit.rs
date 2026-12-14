//! Credit notes (REF formats/business/actions/credit.ts): `credit_note_draft`, `credit_invoice`.
//!
//! Owner: kh D2.

use crate::formats::business::issue::{Action, refuse};
use crate::formats::business::records::{Draft, Issued};
use crate::formats::business::repo::BusinessRepo;
use crate::formats::business::status::{InvoiceState, derive_invoice_status};

use super::drafts::save_draft;

fn refuse_invoice(message: impl Into<String>) -> Action {
    Err(refuse("invoice", message))
}

/// The credit note draft for an invoice: its lines (editable before issuing), `corrects` set, no
/// time entries, because the time stays billed on the original invoice.
pub fn credit_note_draft(invoice: &Issued, id: &str) -> Draft {
    let buyer_reference = invoice
        .buyer_reference
        .clone()
        .filter(|r| !r.is_empty())
        .or_else(|| {
            invoice
                .buyer
                .buyer_reference
                .clone()
                .filter(|r| !r.is_empty())
        });
    Draft {
        id: id.to_string(),
        kind: "credit-note".to_string(),
        client: invoice.client.clone(),
        project: invoice.project.clone().filter(|p| !p.is_empty()),
        currency: invoice.currency.clone().filter(|c| !c.is_empty()),
        language: invoice.language.clone().filter(|l| !l.is_empty()),
        service_period: invoice.service_period.clone(),
        service_date: invoice.service_date.clone().filter(|d| !d.is_empty()),
        lines: invoice.lines.clone(),
        notes: None,
        payment_terms_days: None,
        valid_until: None,
        from_offer: None,
        supersedes: None,
        corrects: Some(invoice.number.clone()),
        buyer_reference,
        time_entries: None,
        from_retainer: None,
    }
}

/// Saves a credit note draft for `number`; refuses a fully credited invoice and a second open
/// draft.
pub fn credit_invoice(repo: &BusinessRepo, number: &str, id: &str, today: &str) -> Action {
    let Some(invoice) = repo
        .issued
        .iter()
        .map(|i| &i.doc)
        .find(|d| d.number == number)
        .filter(|d| d.kind == "invoice")
    else {
        return refuse_invoice(format!("unknown invoice \"{number}\""));
    };
    let credit_notes: Vec<Issued> = repo
        .issued
        .iter()
        .filter(|i| i.doc.kind == "credit-note")
        .map(|i| i.doc.clone())
        .collect();
    let status = derive_invoice_status(invoice, &repo.payments, &credit_notes, &repo.events, today);
    if status.state == InvoiceState::Credited {
        return refuse_invoice(format!("{number} is already fully credited."));
    }
    if repo
        .drafts
        .iter()
        .any(|d| d.kind == "credit-note" && d.corrects.as_deref() == Some(number))
    {
        return refuse_invoice(format!("A credit note draft for {number} already exists."));
    }
    save_draft(repo, &credit_note_draft(invoice, id))
}

#[cfg(test)]
mod tests {
    use serde_json::to_value;

    use crate::formats::business::issue::{ActionOutput, IssueContext, issue};
    use crate::formats::business::repo::{LoadedIssued, fixture::fixture_repo, load_business_repo};
    use crate::formats::business::validate::validate_draft;
    use crate::formats::business::yaml::parse_yaml;

    use super::*;

    const ID: &str = "01M5AMBK0038DJQW16BGNTZ49H";

    fn repo() -> BusinessRepo {
        load_business_repo(&fixture_repo(), &[])
    }

    fn invoice() -> Issued {
        repo()
            .issued
            .into_iter()
            .find(|i| i.doc.number == "RE-2026-0001")
            .unwrap()
            .doc
    }

    fn credit_note(gross: i64, number: &str) -> Issued {
        let inv = invoice();
        let mut totals = inv.totals.clone();
        totals.gross = gross;
        Issued {
            number: number.into(),
            kind: "credit-note".into(),
            type_code: Some(381),
            corrects: Some(inv.number.clone()),
            totals,
            ..inv
        }
    }

    fn with_issued(base: &BusinessRepo, docs: Vec<Issued>) -> BusinessRepo {
        let mut r = base.clone();
        r.issued.extend(docs.into_iter().map(|doc| LoadedIssued {
            path: format!("x/{}.yaml", doc.number),
            doc,
        }));
        r
    }

    fn issues(a: Action) -> Vec<(String, String)> {
        a.unwrap_err()
            .into_iter()
            .map(|i| (i.path, i.message))
            .collect()
    }

    fn invoice_issue(message: &str) -> Vec<(String, String)> {
        vec![("invoice".into(), message.into())]
    }

    #[test]
    fn draft_is_a_credit_note_correcting_the_invoice_with_its_lines_and_no_time_entries() {
        let inv = invoice();
        let d = credit_note_draft(&inv, ID);
        assert_eq!(d.id, ID);
        assert_eq!(d.kind, "credit-note");
        assert_eq!(d.client, inv.client);
        assert_eq!(d.project, inv.project);
        assert_eq!(d.corrects.as_deref(), Some("RE-2026-0001"));
        assert_eq!(d.service_period, inv.service_period);
        assert_eq!(d.lines, inv.lines);
        assert_eq!(d.time_entries, None);
    }

    #[test]
    fn draft_validates() {
        let d = credit_note_draft(&invoice(), ID);
        assert!(validate_draft(&to_value(&d).unwrap()).is_ok());
    }

    #[test]
    fn draft_issues_as_the_next_number_of_the_invoice_series_with_type_code_381() {
        let r = repo();
        let client = r.clients.iter().find(|c| c.slug == "acme-gmbh").unwrap();
        let ms = jiff::civil::date(2026, 11, 2)
            .at(9, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond();
        // The Rust fixture invoice has no service period (the TS one has), and the de rules
        // refuse a document without one, so the draft gets the fixture draft's October period.
        let draft = Draft {
            service_period: r.drafts[0].service_period.clone(),
            ..credit_note_draft(&invoice(), ID)
        };
        let out = issue(&IssueContext {
            draft,
            profile: r.profile.clone().unwrap(),
            client: client.clone(),
            existing_numbers: vec!["RE-2026-0001".into(), "RE-2026-0042".into()],
            credit_note_numbers: vec![],
            issue_date: "2026-11-02".into(),
            time_files: Default::default(),
            client_log: None,
            now_ms: ms,
            tz: jiff::tz::TimeZone::system(),
            project: None,
        })
        .unwrap();
        assert_eq!(out.document.number, "RE-2026-0043");
        assert_eq!(out.document.type_code, Some(381));
        assert_eq!(out.document.corrects.as_deref(), Some("RE-2026-0001"));
    }

    #[test]
    fn saves_the_credit_note_draft() {
        let ActionOutput { changes, message } =
            credit_invoice(&repo(), "RE-2026-0001", ID, "2026-11-02").unwrap();
        let path = format!(".kh/business/drafts/{ID}.yaml");
        assert_eq!(changes.keys().collect::<Vec<_>>(), [&path]);
        let saved = parse_yaml(changes[&path].as_deref().unwrap()).unwrap();
        assert_eq!(saved["corrects"], "RE-2026-0001");
        assert_eq!(message, format!("business: save draft {ID} for acme-gmbh"));
    }

    #[test]
    fn allows_a_credit_note_for_a_partly_credited_invoice() {
        let r = with_issued(&repo(), vec![credit_note(100, "RE-2026-0002")]);
        assert!(credit_invoice(&r, "RE-2026-0001", ID, "2026-11-02").is_ok());
    }

    #[test]
    fn refuses_an_invoice_that_is_already_fully_credited() {
        let gross = invoice().totals.gross;
        let r = with_issued(&repo(), vec![credit_note(gross, "RE-2026-0002")]);
        assert_eq!(
            issues(credit_invoice(&r, "RE-2026-0001", ID, "2026-11-02")),
            invoice_issue("RE-2026-0001 is already fully credited.")
        );
    }

    #[test]
    fn refuses_an_unknown_number_and_a_credit_note() {
        assert_eq!(
            issues(credit_invoice(&repo(), "RE-2026-0099", ID, "2026-11-02")),
            invoice_issue("unknown invoice \"RE-2026-0099\"")
        );
        let r = with_issued(&repo(), vec![credit_note(100, "RE-2026-0002")]);
        assert_eq!(
            issues(credit_invoice(&r, "RE-2026-0002", ID, "2026-11-02")),
            invoice_issue("unknown invoice \"RE-2026-0002\"")
        );
    }

    #[test]
    fn refuses_a_second_credit_note_draft_for_the_same_invoice() {
        let mut drafted = repo();
        drafted.drafts.push(credit_note_draft(&invoice(), ID));
        assert_eq!(
            issues(credit_invoice(
                &drafted,
                "RE-2026-0001",
                "01M5AMBK0038DJQW16BGNTZ49J",
                "2026-11-02"
            )),
            invoice_issue("A credit note draft for RE-2026-0001 already exists.")
        );
    }
}
