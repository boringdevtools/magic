//! Draft actions (REF formats/business/actions/drafts.ts): `save_draft`, `delete_draft`,
//! `default_vat`, `draft_from_unbilled`, `draft_from_retainer`, `add_months`. All of drafts.ts.
//! Deviation: `add_months` returns its input unchanged when it is not a date (the TS throws a
//! `RangeError`); callers pass validated dates.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7). `_today` is kept for signature parity.

use serde_json::{Value, json};

use crate::formats::business::issue::{Action, ActionOutput, TextChanges, refuse};
use crate::formats::business::paths::draft_path;
use crate::formats::business::records::{
    BusinessProfile, Draft, Line, Project, RecordKind, TimeEntry, key_order,
};
use crate::formats::business::repo::BusinessRepo;
use crate::formats::business::validate::validate_draft;
use crate::formats::business::validate_kit::Res;
use crate::formats::business::yaml::stringify_yaml;

fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("records serialize")
}

/// The one draft writer. It creates `drafts/<id>.yaml` or replaces that draft; a draft that was
/// already issued is refused, so an issued document is never touched from here.
pub fn save_draft(repo: &BusinessRepo, draft: &Draft) -> Action {
    if !repo.clients.iter().any(|c| c.slug == draft.client) {
        return Err(refuse(
            "client",
            format!("unknown client \"{}\"", draft.client),
        ));
    }
    if repo.issued.iter().any(|i| i.doc.draft_id == draft.id) {
        return Err(refuse("id", "This draft was already issued."));
    }
    let checked = validate_draft(&to_value(draft))?;
    Ok(ActionOutput {
        changes: TextChanges::from([(
            draft_path(&draft.id),
            Some(stringify_yaml(
                &to_value(&checked),
                &key_order(RecordKind::Draft),
            )),
        )]),
        message: format!("business: save draft {} for {}", draft.id, draft.client),
    })
}

/// Integer `value / divisor` rounded half up, as a decimal string with 2 places; no floats touch
/// quantities.
fn two_places(value: i64, divisor: i64) -> String {
    // A booked minute is never billed as nothing: the smallest quantity is 0.01.
    let hundredths = i64::from(value > 0).max((value * 200 + divisor).div_euclid(divisor * 2));
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

/// Small-business sellers charge no VAT: category E at 0 (what the `de` rules require);
/// otherwise S at the profile rate. Returns `(vat_category, vat_rate)`.
pub fn default_vat(profile: &BusinessProfile) -> (String, String) {
    if profile.vat_regime == "small-business" {
        ("E".to_string(), "0".to_string())
    } else {
        ("S".to_string(), profile.default_vat_rate.clone())
    }
}

const WITHOUT_RATE: &str = "Time without rate — set a price";

/// What `draft_from_unbilled` may narrow to.
#[derive(Debug, Clone, Default)]
pub struct UnbilledOpts {
    pub project: Option<String>,
    pub entry_ids: Option<Vec<String>>,
}

fn sum_minutes(list: &[&TimeEntry]) -> i64 {
    list.iter().map(|e| e.minutes).sum()
}

/// An invoice draft from unbilled time (entries with no `invoice`): one line per project that has
/// a rate (hours for `hour`, minutes/480 days for `day`), and one zero-price line for the rest.
pub fn draft_from_unbilled(
    repo: &BusinessRepo,
    client: &str,
    opts: &UnbilledOpts,
    id: &str,
    _today: &str,
) -> Res<Draft> {
    // Time already in a draft is not offered again, unless the caller names the entries.
    let drafted: Vec<&String> = repo
        .drafts
        .iter()
        .flat_map(|d| d.time_entries.iter().flatten())
        .collect();
    let unbilled: Vec<&TimeEntry> = repo
        .time
        .iter()
        .filter(|t| {
            t.client == client
                && t.invoice.is_none()
                && opts
                    .project
                    .as_ref()
                    .is_none_or(|p| t.project.as_ref() == Some(p))
                && opts
                    .entry_ids
                    .as_ref()
                    .is_none_or(|ids| ids.contains(&t.id))
        })
        .collect();
    let entries: Vec<&TimeEntry> = if opts.entry_ids.is_some() {
        unbilled.clone()
    } else {
        unbilled
            .iter()
            .copied()
            .filter(|t| !drafted.contains(&&t.id))
            .collect()
    };
    if entries.is_empty() {
        return Err(refuse(
            "time_entries",
            if unbilled.is_empty() {
                "There is no unbilled time to invoice."
            } else {
                "All unbilled time is already in a draft."
            },
        ));
    }
    let Some(profile) = &repo.profile else {
        return Err(refuse("profile", "Set up the business profile first."));
    };
    let (vat_category, vat_rate) = default_vat(profile);
    let project_of = |slug: Option<&String>| {
        repo.projects
            .iter()
            .find(|p| p.client == client && Some(&p.slug) == slug)
    };

    let mut by_project: Vec<(String, Vec<&TimeEntry>)> = Vec::new();
    let mut unrated: Vec<&TimeEntry> = Vec::new();
    for e in &entries {
        match project_of(e.project.as_ref()).filter(|p| p.rate.is_some()) {
            None => unrated.push(e),
            Some(p) => match by_project.iter_mut().find(|(s, _)| *s == p.slug) {
                Some((_, list)) => list.push(e),
                None => by_project.push((p.slug.clone(), vec![e])),
            },
        }
    }
    let mut lines: Vec<Line> = Vec::new();
    for (slug, list) in &by_project {
        let Some(project) = project_of(Some(slug)) else {
            continue;
        };
        let Some(rate) = &project.rate else { continue };
        let daily = rate.per_ == "day";
        lines.push(Line {
            description: project.name.clone(),
            quantity: two_places(sum_minutes(list), if daily { 480 } else { 60 }),
            unit: if daily { "DAY" } else { "HUR" }.to_string(),
            unit_price: rate.amount,
            vat_category: vat_category.clone(),
            vat_rate: vat_rate.clone(),
        });
    }
    if !unrated.is_empty() {
        lines.push(Line {
            description: WITHOUT_RATE.to_string(),
            quantity: two_places(sum_minutes(&unrated), 60),
            unit: "HUR".to_string(),
            unit_price: 0,
            vat_category,
            vat_rate,
        });
    }
    let mut dates: Vec<&String> = entries.iter().map(|e| &e.date).collect();
    dates.sort();
    let mut projects: Vec<Option<&String>> = Vec::new();
    for e in &entries {
        if !projects.contains(&e.project.as_ref()) {
            projects.push(e.project.as_ref());
        }
    }
    let mut raw = json!({
        "id": id,
        "kind": "invoice",
        "client": client,
        "service_period": { "start": dates[0], "end": dates[dates.len() - 1] },
        "lines": to_value(&lines),
        "time_entries": entries.iter().map(|e| &e.id).collect::<Vec<_>>(),
    });
    if let [Some(only)] = projects.as_slice() {
        raw["project"] = json!(only);
    }
    validate_draft(&raw)
}

fn civil(date: &str) -> Option<jiff::civil::Date> {
    date.parse().ok()
}

/// `date` plus whole months, the day clamped to the target month's length (31 Nov-30 → 28 Feb).
pub fn add_months(date: &str, months: i32) -> String {
    let Some(d) = civil(date) else {
        return date.to_string();
    };
    let total = i32::from(d.year()) * 12 + i32::from(d.month()) - 1 + months;
    let (y, m) = (total.div_euclid(12), total.rem_euclid(12) + 1);
    let first = jiff::civil::date(y as i16, m as i8, 1);
    let day = d.day().min(first.days_in_month());
    first
        .with()
        .day(day)
        .build()
        .map_or_else(|_| date.to_string(), |r| r.to_string())
}

/// The invoice draft for the retainer period that starts at `next_date`. Monthly: up to the last
/// day of that month. Quarterly: up to the day before `next_date` plus three months.
pub fn draft_from_retainer(
    repo: &BusinessRepo,
    project: &Project,
    id: &str,
    _today: &str,
) -> Res<Draft> {
    let Some(retainer) = &project.retainer else {
        return Err(refuse(
            "retainer",
            format!("{} has no retainer.", project.name),
        ));
    };
    let Some(profile) = &repo.profile else {
        return Err(refuse("profile", "Set up the business profile first."));
    };
    let start = &retainer.next_date;
    let end = if retainer.interval == "monthly" {
        civil(start).map(|d| d.last_of_month().to_string())
    } else {
        civil(&add_months(start, 3)).and_then(|d| d.yesterday().ok().map(|y| y.to_string()))
    };
    let Some(end) = end else {
        return Err(refuse("retainer", "next_date is not a date."));
    };
    let (vat_category, vat_rate) = default_vat(profile);
    validate_draft(&json!({
        "id": id,
        "kind": "invoice",
        "client": project.client,
        "project": project.slug,
        "service_period": { "start": start, "end": end },
        "from_retainer": start,
        "lines": [{
            "description": retainer.description,
            "quantity": "1",
            "unit": "C62",
            "unit_price": retainer.amount,
            "vat_category": vat_category,
            "vat_rate": vat_rate,
        }],
    }))
}

/// Removes `drafts/<id>.yaml`. An issued draft is refused: issuing already removes it, and a
/// stale view must not resurrect the question.
pub fn delete_draft(repo: &BusinessRepo, id: &str) -> Action {
    if repo.issued.iter().any(|i| i.doc.draft_id == id) {
        return Err(refuse("id", "This draft was already issued."));
    }
    let Some(draft) = repo.drafts.iter().find(|d| d.id == id) else {
        return Err(refuse("id", "This draft does not exist any more."));
    };
    Ok(ActionOutput {
        changes: TextChanges::from([(draft_path(id), None)]),
        message: format!("business: delete draft {id} for {}", draft.client),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::formats::business::records::Retainer;
    use crate::formats::business::repo::{fixture::fixture_repo, load_business_repo};
    use crate::formats::business::yaml::parse_yaml;

    use super::*;

    const ID: &str = "01M5AMBK0038DJQW16BGNTZ49F";
    const E1: &str = "01M5AMBK0038DJQW16BGNTZ4A1";
    const E2: &str = "01M5AMBK0038DJQW16BGNTZ4A2";
    const E3: &str = "01M5AMBK0038DJQW16BGNTZ4A3";
    const CLIENT: &str = "acme-gmbh";
    const TODAY: &str = "2026-11-02";
    const DEV: &str =
        "client: acme-gmbh\nname: Dev days\nstatus: active\nrate:\n  per: day\n  amount: 80000\n";
    const DEV_PATH: &str = ".kh/business/clients/acme-gmbh/projects/dev.yaml";

    fn entry(id: &str, date: &str, minutes: i64, project: Option<&str>) -> String {
        let mut v = json!({"id": id, "date": date, "minutes": minutes, "client": CLIENT});
        if let Some(p) = project {
            v["project"] = json!(p);
        }
        v["note"] = json!("x");
        format!("{v}\n")
    }

    fn files_with(lines: &str, edit: impl FnOnce(&mut BTreeMap<String, String>)) -> BusinessRepo {
        let mut files = fixture_repo();
        files.insert(".kh/business/time/2026-11.jsonl".into(), lines.into());
        edit(&mut files);
        load_business_repo(&files, &[])
    }

    fn with_time(lines: &str) -> BusinessRepo {
        files_with(lines, |_| {})
    }

    fn unbilled(repo: &BusinessRepo) -> Res<Draft> {
        draft_from_unbilled(repo, CLIENT, &UnbilledOpts::default(), ID, TODAY)
    }

    fn ok<T>(r: Res<T>) -> T {
        r.unwrap_or_else(|i| panic!("expected ok: {i:?}"))
    }

    fn small_business(m: &mut BTreeMap<String, String>) {
        let key = ".kh/business/business.yaml";
        let t = m[key].replace("vat_regime: regular", "vat_regime: small-business");
        m.insert(key.into(), t);
    }

    fn set_dev(m: &mut BTreeMap<String, String>) {
        m.insert(DEV_PATH.into(), DEV.into());
    }

    #[test]
    fn makes_one_hourly_line_per_project() {
        let repo = with_time(
            &(entry(E1, "2026-11-03", 90, Some("website"))
                + &entry(E2, "2026-11-01", 30, Some("website"))),
        );
        let d = ok(unbilled(&repo));
        assert_eq!(
            d.lines,
            [Line {
                description: "Website relaunch".into(),
                quantity: "2.00".into(),
                unit: "HUR".into(),
                unit_price: 9500,
                vat_category: "S".into(),
                vat_rate: "19".into(),
            }]
        );
        assert_eq!(d.time_entries, Some(vec![E1.into(), E2.into()]));
        assert_eq!(
            (d.id.as_str(), d.kind.as_str(), d.client.as_str()),
            (ID, "invoice", CLIENT)
        );
        assert_eq!(d.project.as_deref(), Some("website"));
        let sp = d.service_period.unwrap();
        assert_eq!(
            (sp.start.as_str(), sp.end.as_str()),
            ("2026-11-01", "2026-11-03")
        );
    }

    #[test]
    fn leaves_out_billed_entries() {
        let d = ok(unbilled(&with_time(&entry(
            E1,
            "2026-11-03",
            60,
            Some("website"),
        ))));
        assert_eq!(d.time_entries, Some(vec![E1.into()]));
    }

    #[test]
    fn puts_unrated_entries_in_one_zero_price_line() {
        let repo = with_time(
            &(entry(E1, "2026-11-03", 60, None) + &entry(E2, "2026-11-04", 30, Some("nope"))),
        );
        let d = ok(unbilled(&repo));
        assert_eq!(
            d.lines,
            [Line {
                description: "Time without rate — set a price".into(),
                quantity: "1.50".into(),
                unit: "HUR".into(),
                unit_price: 0,
                vat_category: "S".into(),
                vat_rate: "19".into(),
            }]
        );
    }

    #[test]
    fn rounds_hours_half_up_from_integer_minutes() {
        let one = |m| {
            ok(unbilled(&with_time(&entry(
                E1,
                "2026-11-03",
                m,
                Some("website"),
            ))))
            .lines[0]
                .quantity
                .clone()
        };
        assert_eq!(
            [one(120), one(90), one(100), one(1), one(7)],
            ["2.00", "1.50", "1.67", "0.02", "0.12"]
        );
    }

    #[test]
    fn uses_day_and_minutes_over_480_for_day_rates() {
        let repo = files_with(
            &(entry(E1, "2026-11-03", 480, Some("dev"))
                + &entry(E2, "2026-11-04", 240, Some("dev"))),
            set_dev,
        );
        let l = &ok(unbilled(&repo)).lines[0];
        assert_eq!(
            (
                l.description.as_str(),
                l.quantity.as_str(),
                l.unit.as_str(),
                l.unit_price
            ),
            ("Dev days", "1.50", "DAY", 80000)
        );
        let rounded = files_with(&entry(E1, "2026-11-03", 100, Some("dev")), set_dev);
        assert_eq!(ok(unbilled(&rounded)).lines[0].quantity, "0.21");
    }

    #[test]
    fn narrows_to_a_project_or_chosen_entries() {
        let repo = with_time(
            &(entry(E1, "2026-11-03", 60, Some("website"))
                + &entry(E2, "2026-11-04", 30, None)
                + &entry(E3, "2026-11-05", 30, None)),
        );
        let by_project = UnbilledOpts {
            project: Some("website".into()),
            entry_ids: None,
        };
        let d = ok(draft_from_unbilled(&repo, CLIENT, &by_project, ID, TODAY));
        assert_eq!(d.time_entries, Some(vec![E1.into()]));
        let chosen = UnbilledOpts {
            project: None,
            entry_ids: Some(vec![E2.into(), E3.into()]),
        };
        let d = ok(draft_from_unbilled(&repo, CLIENT, &chosen, ID, TODAY));
        assert_eq!(d.time_entries, Some(vec![E2.into(), E3.into()]));
    }

    #[test]
    fn refuses_when_nothing_is_unbilled() {
        let repo = load_business_repo(&fixture_repo(), &[]);
        let issues = unbilled(&repo).unwrap_err();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "time_entries");
    }

    const TWO: fn() -> String = || {
        entry(E1, "2026-11-03", 60, Some("website")) + &entry(E2, "2026-11-04", 30, Some("website"))
    };

    fn draft_with(ids: &[&str]) -> impl FnOnce(&mut BTreeMap<String, String>) {
        let list: Vec<String> = ids.iter().map(|i| format!("  - {i}")).collect();
        let text = format!(
            "id: 01M5AMBK0038DJQW16BGNTZ4B1\nkind: invoice\nclient: acme-gmbh\nlines:\n  - description: x\n    quantity: \"1\"\n    unit: C62\n    unit_price: 100\n    vat_category: S\n    vat_rate: \"19\"\ntime_entries:\n{}\n",
            list.join("\n")
        );
        move |m| {
            m.insert(
                ".kh/business/drafts/01M5AMBK0038DJQW16BGNTZ4B1.yaml".into(),
                text,
            );
        }
    }

    #[test]
    fn leaves_out_entries_already_in_a_draft() {
        let d = ok(unbilled(&files_with(&TWO(), draft_with(&[E1]))));
        assert_eq!(d.time_entries, Some(vec![E2.into()]));
    }

    #[test]
    fn refuses_when_all_unbilled_time_is_in_drafts() {
        let issues = unbilled(&files_with(&TWO(), draft_with(&[E1, E2]))).unwrap_err();
        assert_eq!(
            issues,
            refuse("time_entries", "All unbilled time is already in a draft.")
        );
    }

    #[test]
    fn takes_named_entries_even_when_in_a_draft() {
        let repo = files_with(&TWO(), draft_with(&[E1]));
        let opts = UnbilledOpts {
            project: None,
            entry_ids: Some(vec![E1.into()]),
        };
        let d = ok(draft_from_unbilled(&repo, CLIENT, &opts, ID, TODAY));
        assert_eq!(d.time_entries, Some(vec![E1.into()]));
    }

    #[test]
    fn unbilled_uses_e_at_0_for_small_business() {
        let d = ok(unbilled(&files_with(&TWO(), small_business)));
        assert_eq!(
            (
                d.lines[0].vat_category.as_str(),
                d.lines[0].vat_rate.as_str()
            ),
            ("E", "0")
        );
    }

    #[test]
    fn bills_at_least_one_hundredth_for_a_one_minute_day_entry() {
        let repo = files_with(&entry(E1, "2026-11-03", 1, Some("dev")), set_dev);
        assert_eq!(ok(unbilled(&repo)).lines[0].quantity, "0.01");
    }

    fn project(retainer: Option<Retainer>) -> Project {
        Project {
            slug: "hosting".into(),
            client: CLIENT.into(),
            name: "Hosting".into(),
            status: "active".into(),
            rate: None,
            fixed_price: None,
            budget_minutes: None,
            budget_amount: None,
            retainer,
        }
    }

    fn retainer(interval: &str, next_date: &str) -> Retainer {
        Retainer {
            amount: 120000,
            interval: interval.into(),
            next_date: next_date.into(),
            description: "Hosting".into(),
        }
    }

    fn from_retainer(interval: &str, next_date: &str) -> Draft {
        let repo = load_business_repo(&fixture_repo(), &[]);
        ok(draft_from_retainer(
            &repo,
            &project(Some(retainer(interval, next_date))),
            ID,
            TODAY,
        ))
    }

    fn period(d: &Draft) -> (String, String) {
        let p = d.service_period.clone().unwrap();
        (p.start, p.end)
    }

    #[test]
    fn builds_one_line_and_the_monthly_period() {
        let d = from_retainer("monthly", "2026-12-01");
        assert_eq!(
            d.lines,
            [Line {
                description: "Hosting".into(),
                quantity: "1".into(),
                unit: "C62".into(),
                unit_price: 120000,
                vat_category: "S".into(),
                vat_rate: "19".into(),
            }]
        );
        assert_eq!(period(&d), ("2026-12-01".into(), "2026-12-31".into()));
        assert_eq!(d.kind, "invoice");
        assert_eq!(d.project.as_deref(), Some("hosting"));
        assert_eq!(d.from_retainer.as_deref(), Some("2026-12-01"));
    }

    #[test]
    fn monthly_ends_on_the_last_day_leap_years_included() {
        assert_eq!(
            period(&from_retainer("monthly", "2028-02-01")).1,
            "2028-02-29"
        );
        assert_eq!(
            period(&from_retainer("monthly", "2026-11-15")),
            ("2026-11-15".into(), "2026-11-30".into())
        );
    }

    #[test]
    fn quarterly_ends_the_day_before_next_date_plus_three_months() {
        assert_eq!(
            period(&from_retainer("quarterly", "2026-12-01")),
            ("2026-12-01".into(), "2027-02-28".into())
        );
        assert_eq!(
            period(&from_retainer("quarterly", "2026-10-01")).1,
            "2026-12-31"
        );
        assert_eq!(
            period(&from_retainer("quarterly", "2026-11-30")).1,
            "2027-02-27"
        );
    }

    #[test]
    fn add_months_clamps_the_day() {
        assert_eq!(add_months("2026-11-30", 3), "2027-02-28");
        assert_eq!(add_months("2026-01-31", 1), "2026-02-28");
        assert_eq!(add_months("2026-12-15", 1), "2027-01-15");
        assert_eq!(add_months("2026-03-31", -1), "2026-02-28");
    }

    #[test]
    fn refuses_a_project_without_a_retainer() {
        let repo = load_business_repo(&fixture_repo(), &[]);
        assert_eq!(
            draft_from_retainer(&repo, &project(None), ID, TODAY).unwrap_err(),
            refuse("retainer", "Hosting has no retainer.")
        );
    }

    #[test]
    fn retainer_uses_e_at_0_for_small_business() {
        let mut files = fixture_repo();
        small_business(&mut files);
        let repo = load_business_repo(&files, &[]);
        let p = project(Some(Retainer {
            amount: 5000,
            interval: "monthly".into(),
            next_date: "2026-12-01".into(),
            description: "H".into(),
        }));
        let d = ok(draft_from_retainer(&repo, &p, ID, TODAY));
        assert_eq!(
            (
                d.lines[0].vat_category.as_str(),
                d.lines[0].vat_rate.as_str()
            ),
            ("E", "0")
        );
    }

    #[test]
    fn default_vat_is_s_at_the_profile_rate_or_e_at_0() {
        let repo = load_business_repo(&fixture_repo(), &[]);
        let mut p = repo.profile.unwrap();
        assert_eq!(default_vat(&p), ("S".into(), "19".into()));
        p.vat_regime = "small-business".into();
        assert_eq!(default_vat(&p), ("E".into(), "0".into()));
    }

    #[test]
    fn save_draft_writes_yaml_that_validates() {
        let repo = load_business_repo(&fixture_repo(), &[]);
        let d = ok(draft_from_retainer(
            &repo,
            &project(Some(Retainer {
                amount: 5000,
                interval: "monthly".into(),
                next_date: "2026-12-01".into(),
                description: "Hosting".into(),
            })),
            ID,
            TODAY,
        ));
        let v = save_draft(&repo, &d).unwrap();
        let text = v.changes[&draft_path(ID)].clone().unwrap();
        assert_eq!(validate_draft(&parse_yaml(&text).unwrap()), Ok(d));
        assert_eq!(v.message, format!("business: save draft {ID} for {CLIENT}"));
    }

    #[test]
    fn save_draft_replaces_an_existing_draft() {
        let repo = load_business_repo(&fixture_repo(), &[]);
        let existing = Draft {
            notes: Some("changed".into()),
            ..repo.drafts[0].clone()
        };
        let v = save_draft(&repo, &existing).unwrap();
        assert_eq!(
            v.changes.keys().collect::<Vec<_>>(),
            [&draft_path(&existing.id)]
        );
        assert!(
            v.changes[&draft_path(&existing.id)]
                .as_deref()
                .unwrap()
                .contains("notes: changed")
        );
    }

    #[test]
    fn save_draft_refuses_unknown_clients_and_issued_drafts() {
        let repo = load_business_repo(&fixture_repo(), &[]);
        let nobody = Draft {
            client: "nobody".into(),
            ..repo.drafts[0].clone()
        };
        assert_eq!(
            save_draft(&repo, &nobody).unwrap_err(),
            refuse("client", "unknown client \"nobody\"")
        );
        let issued = Draft {
            id: repo.issued[0].doc.draft_id.clone(),
            ..repo.drafts[0].clone()
        };
        assert_eq!(
            save_draft(&repo, &issued).unwrap_err(),
            refuse("id", "This draft was already issued.")
        );
    }

    #[test]
    fn deletes_by_setting_the_path_to_none_for_a_known_unissued_draft() {
        let repo = load_business_repo(&fixture_repo(), &[]);
        let id = repo.drafts[0].id.clone();
        assert_eq!(
            delete_draft(&repo, &id).unwrap().changes,
            TextChanges::from([(draft_path(&id), None)])
        );
        assert_eq!(
            delete_draft(&repo, ID).unwrap_err(),
            refuse("id", "This draft does not exist any more.")
        );
        let issued = repo.issued[0].doc.draft_id.clone();
        assert_eq!(
            delete_draft(&repo, &issued).unwrap_err(),
            refuse("id", "This draft was already issued.")
        );
    }
}
