//! Offer actions (REF formats/business/actions/offers.ts): `decide_offer`,
//! `offer_to_invoice_draft`, `convert_offer`. All of offers.ts. `now_ms` is Unix milliseconds;
//! the status day is the local calendar day, as in TS.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7).

use serde_json::{Value, to_value};

use crate::formats::business::issue::{Action, ActionOutput, TextChanges, refuse};
use crate::formats::business::jsonl::append_jsonl;
use crate::formats::business::paths::{EVENTS_PATH, client_dir};
use crate::formats::business::records::{DocEvent, Draft, Issued, RecordKind, key_order};
use crate::formats::business::repo::BusinessRepo;
use crate::formats::business::status::{OfferStatus, derive_offer_status};
use crate::formats::business::validate::validate_event;
use crate::formats::business::yaml::stringify_yaml;
use crate::formats::dates::local_date;

use super::drafts::save_draft;
use super::time::iso_instant;

fn refuse_offer(message: impl Into<String>) -> Action {
    Err(refuse("offer", message))
}

/// A won offer makes the client active; a past or lost client keeps its stage (a decision is not
/// a reactivation).
const BECOMES_ACTIVE: [&str; 3] = ["lead", "contacted", "offer-sent"];

fn find_offer<'a>(repo: &'a BusinessRepo, number: &str) -> Option<&'a Issued> {
    repo.issued
        .iter()
        .map(|i| &i.doc)
        .find(|d| d.number == number && d.kind == "offer")
}

/// `events_text` is the current text of `events.jsonl`, or `None` when there is none. One decision
/// per offer: a later change of mind is a new offer, so the history stays readable.
pub fn decide_offer(
    repo: &BusinessRepo,
    events_text: Option<&str>,
    offer: &str,
    decision: &str,
    now_ms: i64,
    id: &str,
    tz: &jiff::tz::TimeZone,
) -> Action {
    let Some(doc) = find_offer(repo, offer) else {
        return refuse_offer(format!("unknown offer \"{offer}\""));
    };
    let today = local_date(
        jiff::Timestamp::from_millisecond(now_ms)
            .unwrap_or_default()
            .to_zoned(tz.clone())
            .date(),
    );
    let all: Vec<Issued> = repo.issued.iter().map(|i| i.doc.clone()).collect();
    match derive_offer_status(doc, &repo.events, &all, &today) {
        OfferStatus::Superseded => {
            return refuse_offer(format!("{offer} was replaced by a newer offer."));
        }
        OfferStatus::Accepted => return refuse_offer(format!("{offer} was already accepted.")),
        OfferStatus::Declined => return refuse_offer(format!("{offer} was already declined.")),
        _ => {}
    }
    let event = DocEvent {
        id: id.to_string(),
        at: iso_instant(now_ms),
        doc: offer.to_string(),
        type_: decision.to_string(),
        note: None,
    };
    let checked = validate_event(&to_value(&event).unwrap_or_default())?;
    let Value::Object(body) = to_value(&checked).unwrap_or_default() else {
        unreachable!("records serialize to objects")
    };
    let mut changes = TextChanges::from([(
        EVENTS_PATH.to_string(),
        Some(append_jsonl(
            events_text.unwrap_or(""),
            &body,
            &key_order(RecordKind::Event),
        )),
    )]);
    // An invalid client.yaml is not in `repo.clients`: the decision is still recorded, the stage
    // is left for the user to fix.
    let client = repo.clients.iter().find(|c| c.slug == doc.client);
    if let Some(client) = client
        && decision == "accepted"
        && BECOMES_ACTIVE.contains(&client.stage.as_str())
    {
        let mut body = to_value(client).unwrap_or_default();
        if let Value::Object(m) = &mut body {
            m.remove("slug");
            m.insert("stage".into(), Value::from("active"));
        }
        changes.insert(
            format!("{}/client.yaml", client_dir(&client.slug)),
            Some(stringify_yaml(&body, &key_order(RecordKind::Client))),
        );
    }
    Ok(ActionOutput {
        changes,
        message: format!("business: {decision} {offer}"),
    })
}

/// The invoice draft for an accepted offer; the user reviews it before it is issued.
pub fn offer_to_invoice_draft(offer: &Issued, id: &str) -> Draft {
    let buyer_reference = offer
        .buyer_reference
        .as_ref()
        .or(offer.buyer.buyer_reference.as_ref())
        .filter(|s| !s.is_empty());
    Draft {
        id: id.to_string(),
        kind: "invoice".to_string(),
        client: offer.client.clone(),
        project: offer.project.clone().filter(|s| !s.is_empty()),
        currency: offer.currency.clone().filter(|s| !s.is_empty()),
        language: offer.language.clone().filter(|s| !s.is_empty()),
        service_period: None,
        service_date: None,
        lines: offer.lines.clone(),
        notes: None,
        payment_terms_days: None,
        valid_until: None,
        from_offer: Some(offer.number.clone()),
        supersedes: None,
        corrects: None,
        buyer_reference: buyer_reference.cloned(),
        time_entries: None,
        from_retainer: None,
    }
}

/// Draft and save in one (no `accepted` event: converting is allowed from any open or accepted
/// offer). Refuses a declined or superseded offer, and a second invoice for the same offer,
/// whether that invoice is still a draft or already issued.
pub fn convert_offer(repo: &BusinessRepo, offer: &str, id: &str) -> Action {
    let Some(doc) = find_offer(repo, offer) else {
        return refuse_offer(format!("unknown offer \"{offer}\""));
    };
    if repo
        .issued
        .iter()
        .any(|i| i.doc.supersedes.as_deref() == Some(offer))
    {
        return refuse_offer(format!("{offer} was replaced by a newer offer."));
    }
    if repo
        .events
        .iter()
        .any(|e| e.doc == offer && e.type_ == "declined")
    {
        return refuse_offer(format!("{offer} was declined."));
    }
    if let Some(invoiced) = repo
        .issued
        .iter()
        .find(|i| i.doc.from_offer.as_deref() == Some(offer))
    {
        return refuse_offer(format!(
            "{offer} was already invoiced as {}.",
            invoiced.doc.number
        ));
    }
    if repo
        .drafts
        .iter()
        .any(|d| d.from_offer.as_deref() == Some(offer))
    {
        return refuse_offer(format!("An invoice draft for {offer} already exists."));
    }
    save_draft(repo, &offer_to_invoice_draft(doc, id))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::formats::business::repo::{LoadedIssued, fixture::fixture_repo, load_business_repo};
    use crate::formats::business::validate::validate_draft;
    use crate::formats::business::yaml::parse_yaml;

    use super::*;

    const ID: &str = "01M5AMBK0038DJQW16BGNTZ49F";
    const DRAFT_ID: &str = "01M5AMBK0038DJQW16BGNTZ49G";
    const CLIENT: &str = ".kh/business/clients/acme-gmbh/client.yaml";
    const DECLINED: &str = "{\"id\":\"01M5D6RA00AFMSY38DJQW16BGN\",\"at\":\"2026-10-30T09:30:00Z\",\"doc\":\"AN-2026-001\",\"type\":\"declined\"}\n";

    fn now() -> i64 {
        "2026-11-02T10:30:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond()
    }

    fn files_with_stage(stage: &str) -> BTreeMap<String, String> {
        let mut files = fixture_repo();
        let text = files[CLIENT]
            .lines()
            .map(|l| {
                if l.starts_with("stage: ") {
                    format!("stage: {stage}")
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        files.insert(CLIENT.into(), text);
        files
    }

    fn with_stage(stage: &str) -> BusinessRepo {
        load_business_repo(&files_with_stage(stage), &[])
    }

    fn offer(repo: &BusinessRepo) -> Issued {
        find_offer(repo, "AN-2026-001").unwrap().clone()
    }

    fn decide(repo: &BusinessRepo, text: Option<&str>, decision: &str) -> Action {
        decide_offer(
            repo,
            text,
            "AN-2026-001",
            decision,
            now(),
            ID,
            &jiff::tz::TimeZone::system(),
        )
    }

    fn add_issued(repo: &mut BusinessRepo, doc: Issued) {
        repo.issued.push(LoadedIssued {
            path: "x".into(),
            doc,
        });
    }

    #[test]
    fn accepted_appends_an_event_and_moves_offer_sent_to_active() {
        let v = decide(&with_stage("offer-sent"), Some(""), "accepted").unwrap();
        assert_eq!(
            v.changes[EVENTS_PATH].as_deref(),
            Some(
                &format!(
                    "{{\"id\":\"{ID}\",\"at\":\"2026-11-02T10:30:00.000Z\",\"doc\":\"AN-2026-001\",\"type\":\"accepted\"}}\n"
                )[..]
            )
        );
        let client = parse_yaml(v.changes[CLIENT].as_deref().unwrap()).unwrap();
        assert_eq!(client["stage"], "active");
        assert_eq!(client["name"], "Acme GmbH");
        assert_eq!(v.message, "business: accepted AN-2026-001");
    }

    #[test]
    fn lead_and_contacted_become_active_others_stay() {
        for stage in ["lead", "contacted"] {
            let v = decide(&with_stage(stage), Some(""), "accepted").unwrap();
            assert!(
                v.changes[CLIENT]
                    .as_deref()
                    .unwrap()
                    .contains("stage: active")
            );
        }
        for stage in ["past", "active", "lost"] {
            let v = decide(&with_stage(stage), Some(""), "accepted").unwrap();
            assert_eq!(
                v.changes.keys().collect::<Vec<_>>(),
                [EVENTS_PATH],
                "{stage}"
            );
        }
    }

    #[test]
    fn declined_appends_only_the_event() {
        let v = decide(&with_stage("offer-sent"), None, "declined").unwrap();
        assert_eq!(v.changes.keys().collect::<Vec<_>>(), [EVENTS_PATH]);
        assert!(
            v.changes[EVENTS_PATH]
                .as_deref()
                .unwrap()
                .contains("\"type\":\"declined\"")
        );
    }

    #[test]
    fn keeps_existing_event_lines_byte_for_byte() {
        let text = "{\"id\":\"01M5D6RA00AFMSY38DJQW16BGN\",\"at\":\"2026-10-26T09:30:00Z\",\"doc\":\"RE-2026-0001\",\"type\":\"sent\"}\n";
        let v = decide(&with_stage("lead"), Some(text), "declined").unwrap();
        assert!(v.changes[EVENTS_PATH].as_deref().unwrap().starts_with(text));
    }

    #[test]
    fn refuses_a_second_decision_even_the_opposite_one() {
        let mut files = files_with_stage("offer-sent");
        files.insert(".kh/business/events.jsonl".into(), DECLINED.into());
        let repo = load_business_repo(&files, &[]);
        let e = decide(&repo, None, "accepted").unwrap_err();
        assert_eq!(e[0].path, "offer");
    }

    #[test]
    fn refuses_a_superseded_offer() {
        let mut repo = with_stage("offer-sent");
        let o = offer(&repo);
        add_issued(
            &mut repo,
            Issued {
                number: "AN-2026-002".into(),
                supersedes: Some(o.number.clone()),
                ..o
            },
        );
        assert_eq!(
            decide(&repo, None, "accepted").unwrap_err()[0].path,
            "offer"
        );
    }

    #[test]
    fn refuses_an_unknown_number_and_an_invoice() {
        let repo = with_stage("lead");
        for n in ["AN-2026-099", "RE-2026-0001"] {
            assert!(
                decide_offer(
                    &repo,
                    None,
                    n,
                    "accepted",
                    now(),
                    ID,
                    &jiff::tz::TimeZone::system()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn invoice_draft_copies_client_project_lines_currency_and_buyer_reference() {
        let repo = with_stage("active");
        let o = Issued {
            project: Some("website".into()),
            currency: Some("EUR".into()),
            buyer_reference: Some("PO-7".into()),
            ..offer(&repo)
        };
        let d = offer_to_invoice_draft(&o, DRAFT_ID);
        assert_eq!(
            (d.id.as_str(), d.kind.as_str(), d.client.as_str()),
            (DRAFT_ID, "invoice", "acme-gmbh")
        );
        assert_eq!(d.project.as_deref(), Some("website"));
        assert_eq!(d.currency.as_deref(), Some("EUR"));
        assert_eq!(d.buyer_reference.as_deref(), Some("PO-7"));
        assert_eq!(d.from_offer.as_deref(), Some("AN-2026-001"));
        assert_eq!(d.lines, o.lines);
        assert!(validate_draft(&to_value(&d).unwrap()).is_ok());
        assert_eq!((d.valid_until, d.supersedes), (None, None));
    }

    #[test]
    fn saves_through_save_draft() {
        let repo = with_stage("active");
        let d = offer_to_invoice_draft(&offer(&repo), DRAFT_ID);
        let v = save_draft(&repo, &d).unwrap();
        let path = format!(".kh/business/drafts/{DRAFT_ID}.yaml");
        assert_eq!(v.changes.keys().collect::<Vec<_>>(), [&path]);
        assert_eq!(
            v.message,
            format!("business: save draft {DRAFT_ID} for acme-gmbh")
        );
        assert!(
            v.changes[&path]
                .as_deref()
                .unwrap()
                .contains("from_offer: AN-2026-001")
        );
    }

    #[test]
    fn save_draft_refuses_unknown_client_invalid_and_issued() {
        let repo = with_stage("active");
        let d = offer_to_invoice_draft(&offer(&repo), DRAFT_ID);
        let nobody = Draft {
            client: "nobody".into(),
            ..d.clone()
        };
        assert!(save_draft(&repo, &nobody).is_err());
        let empty = Draft {
            lines: vec![],
            ..d.clone()
        };
        assert!(save_draft(&repo, &empty).is_err());
        let issued = Draft {
            id: offer(&repo).draft_id,
            ..d
        };
        assert!(save_draft(&repo, &issued).is_err());
    }

    #[test]
    fn save_draft_replaces_an_existing_draft() {
        let repo = with_stage("active");
        let existing = Draft {
            notes: Some("changed".into()),
            ..repo.drafts[0].clone()
        };
        let v = save_draft(&repo, &existing).unwrap();
        let path = format!(".kh/business/drafts/{}.yaml", existing.id);
        assert!(
            v.changes[&path]
                .as_deref()
                .unwrap()
                .contains("notes: changed")
        );
    }

    #[test]
    fn the_client_rewrite_keeps_every_optional_field_and_changes_only_the_stage() {
        let full = "name: Full AG
address:
  street: A 1
  postcode: \"10115\"
  city: Berlin
  country: DE
vat_id: DE123456789
buyer_reference: BR-1
leitweg_id: 991-01234-56
electronic_address: bill@full.example
contacts:
  - name: Ann
    email: ann@full.example
    phone: \"+49 30 1234\"
    role: CFO
  - name: Bob
payment_terms_days: 21
language: en
currency: CHF
stage: lead
tags:
  - vip
  - berlin
";
        let mut files = fixture_repo();
        files.insert(CLIENT.into(), full.into());
        let repo = load_business_repo(&files, &[]);
        let before = repo.clients.iter().find(|c| c.slug == "acme-gmbh").unwrap();
        let v = decide(&repo, None, "accepted").unwrap();
        let after = parse_yaml(v.changes[CLIENT].as_deref().unwrap()).unwrap();
        let mut original = to_value(before).unwrap();
        original.as_object_mut().unwrap().remove("slug");
        original["stage"] = "active".into();
        assert_eq!(after, original);
        assert_eq!(original["currency"], "CHF");
        assert_eq!(original["tags"], serde_json::json!(["vip", "berlin"]));
    }

    #[test]
    fn convert_saves_the_draft() {
        assert!(convert_offer(&with_stage("active"), "AN-2026-001", DRAFT_ID).is_ok());
    }

    #[test]
    fn convert_refuses_a_superseded_offer() {
        let mut repo = with_stage("active");
        let o = offer(&repo);
        add_issued(
            &mut repo,
            Issued {
                number: "AN-2026-002".into(),
                supersedes: Some(o.number.clone()),
                ..o
            },
        );
        assert_eq!(
            convert_offer(&repo, "AN-2026-001", DRAFT_ID).unwrap_err()[0].path,
            "offer"
        );
    }

    #[test]
    fn convert_refuses_an_offer_already_invoiced() {
        let mut repo = with_stage("active");
        let invoice = repo
            .issued
            .iter()
            .find(|i| i.doc.kind == "invoice")
            .unwrap()
            .doc
            .clone();
        add_issued(
            &mut repo,
            Issued {
                number: "RE-2026-0009".into(),
                from_offer: Some("AN-2026-001".into()),
                ..invoice
            },
        );
        assert_eq!(
            convert_offer(&repo, "AN-2026-001", ID).unwrap_err(),
            refuse("offer", "AN-2026-001 was already invoiced as RE-2026-0009.")
        );
    }

    #[test]
    fn convert_refuses_a_declined_offer() {
        let mut files = files_with_stage("active");
        files.insert(".kh/business/events.jsonl".into(), DECLINED.into());
        let repo = load_business_repo(&files, &[]);
        assert_eq!(
            convert_offer(&repo, "AN-2026-001", ID).unwrap_err(),
            refuse("offer", "AN-2026-001 was declined.")
        );
    }

    #[test]
    fn convert_refuses_a_second_draft_for_the_same_offer() {
        let mut repo = with_stage("active");
        let d = offer_to_invoice_draft(&offer(&repo), DRAFT_ID);
        repo.drafts.push(d);
        assert_eq!(
            convert_offer(&repo, "AN-2026-001", ID).unwrap_err(),
            refuse("offer", "An invoice draft for AN-2026-001 already exists.")
        );
    }
}
