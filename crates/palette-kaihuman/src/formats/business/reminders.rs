//! Reminders (REF formats/business/reminders.ts): `retention_end`, `next_retainer_date`,
//! `retainers_due`, `contract_dates`, `contract_reminders`, plus `add_days` (private in TS). All of
//! reminders.ts. Deviation: results own clones of projects/contracts instead of sharing them.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7).

use super::actions::drafts::add_months;
use super::jurisdiction::retention_years;
use super::records::{Contract, Project, Retainer};
use super::repo::BusinessRepo;

/// `date` plus `days` (may be negative); an unparsable date is returned unchanged.
pub fn add_days(date: &str, days: i64) -> String {
    let Ok(d) = date.parse::<jiff::civil::Date>() else {
        return date.to_string();
    };
    d.checked_add(jiff::Span::new().days(days))
        .map_or_else(|_| date.to_string(), |r| r.to_string())
}

/// The last day a record dated `date` must be kept: 31 Dec of its year plus the jurisdiction's
/// retention years. Without a profile the longer generic period applies.
pub fn retention_end(repo: &BusinessRepo, date: &str) -> String {
    let year: i32 = date.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0);
    let code = repo.profile.as_ref().map_or("generic", |p| &p.jurisdiction);
    format!("{}-12-31", year + retention_years(code))
}

/// The `next_date` after this period: one or three months on, the day clamped to the month end.
/// A retainer on a month's last day stays on the last day (31 Jan → 28 Feb → 31 Mar).
pub fn next_retainer_date(retainer: &Retainer) -> String {
    let months = if retainer.interval == "monthly" { 1 } else { 3 };
    let date = &retainer.next_date;
    if !add_days(date, 1).ends_with("-01") {
        return add_months(date, months);
    }
    add_days(&add_months(&add_days(date, 1), months), -1)
}

#[derive(Debug, Clone, PartialEq)]
pub struct RetainerDue {
    pub project: Project,
    pub date: String,
    pub has_draft: bool,
    /// The draft that bills the period, when `has_draft`.
    pub draft_id: Option<String>,
}

/// Retainers of active projects whose `next_date` is at most `window_days` away, overdue ones
/// included, by date (the TS default window is 14). `has_draft`: a draft already bills that period.
pub fn retainers_due(repo: &BusinessRepo, today: &str, window_days: i64) -> Vec<RetainerDue> {
    let until = add_days(today, window_days);
    let mut out: Vec<RetainerDue> = repo
        .projects
        .iter()
        .filter_map(|project| {
            let date = &project.retainer.as_ref()?.next_date;
            // Paused and done projects are not billed.
            if project.status != "active" || *date > until {
                return None;
            }
            let draft = repo.drafts.iter().find(|d| {
                d.client == project.client
                    && d.project.as_ref() == Some(&project.slug)
                    && d.from_retainer.as_ref() == Some(date)
            });
            Some(RetainerDue {
                project: project.clone(),
                date: date.clone(),
                has_draft: draft.is_some(),
                draft_id: draft.map(|d| d.id.clone()),
            })
        })
        .collect();
    out.sort_by(|a, b| a.date.cmp(&b.date));
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractWhat {
    Renewal,
    Notice,
    End,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractDate {
    pub date: String,
    pub what: ContractWhat,
}

/// Every reminder date of a contract; notice is due `notice_period_days` before the renewal,
/// else the end.
pub fn contract_dates(c: &Contract) -> Vec<ContractDate> {
    let mut out = Vec::new();
    if let Some(r) = &c.renewal_date {
        out.push(ContractDate {
            date: r.clone(),
            what: ContractWhat::Renewal,
        });
    }
    if let (Some(until), Some(days)) = (
        c.renewal_date.as_ref().or(c.end.as_ref()),
        c.notice_period_days,
    ) {
        out.push(ContractDate {
            date: add_days(until, -days),
            what: ContractWhat::Notice,
        });
    }
    if let Some(end) = &c.end {
        out.push(ContractDate {
            date: end.clone(),
            what: ContractWhat::End,
        });
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContractReminder {
    pub contract: Contract,
    pub date: String,
    pub what: ContractWhat,
}

/// Contract dates from `today` to `today + window_days`, both included, by date (TS default 60).
pub fn contract_reminders(
    repo: &BusinessRepo,
    today: &str,
    window_days: i64,
) -> Vec<ContractReminder> {
    let until = add_days(today, window_days);
    let mut out: Vec<ContractReminder> = repo
        .contracts
        .iter()
        .flat_map(|c| {
            contract_dates(c).into_iter().map(|d| ContractReminder {
                contract: c.clone(),
                date: d.date,
                what: d.what,
            })
        })
        .filter(|d| d.date.as_str() >= today && d.date <= until)
        .collect();
    out.sort_by(|a, b| a.date.cmp(&b.date));
    out
}

#[cfg(test)]
mod tests {
    use crate::formats::business::records::Draft;
    use crate::formats::business::repo::{fixture::fixture_repo, load_business_repo};

    use super::*;

    fn base() -> BusinessRepo {
        load_business_repo(&fixture_repo(), &[])
    }

    fn retainer(next_date: &str, interval: &str) -> Retainer {
        Retainer {
            amount: 1000,
            interval: interval.into(),
            next_date: next_date.into(),
            description: "Care".into(),
        }
    }

    fn monthly(d: &str) -> Retainer {
        retainer(d, "monthly")
    }

    #[test]
    fn next_date_adds_months_clamped_to_the_month_end() {
        assert_eq!(next_retainer_date(&monthly("2026-01-31")), "2026-02-28");
        assert_eq!(next_retainer_date(&monthly("2026-12-01")), "2027-01-01");
        assert_eq!(
            next_retainer_date(&retainer("2026-11-30", "quarterly")),
            "2027-02-28"
        );
        assert_eq!(
            next_retainer_date(&retainer("2026-10-01", "quarterly")),
            "2027-01-01"
        );
        assert_eq!(next_retainer_date(&monthly("2026-02-27")), "2026-03-27");
    }

    #[test]
    fn next_date_keeps_a_month_end_retainer_on_the_month_end() {
        assert_eq!(next_retainer_date(&monthly("2026-02-28")), "2026-03-31");
        assert_eq!(next_retainer_date(&monthly("2026-04-30")), "2026-05-31");
        assert_eq!(
            next_retainer_date(&retainer("2026-04-30", "quarterly")),
            "2026-07-31"
        );
        assert_eq!(next_retainer_date(&monthly("2028-02-29")), "2028-03-31");
    }

    fn project(slug: &str, next_date: Option<&str>, status: &str) -> Project {
        Project {
            slug: slug.into(),
            client: "acme-gmbh".into(),
            name: slug.into(),
            status: status.into(),
            rate: None,
            fixed_price: None,
            budget_minutes: None,
            budget_amount: None,
            retainer: next_date.map(monthly),
        }
    }

    fn draft(p: &str, from_retainer: Option<&str>) -> Draft {
        Draft {
            id: "01M5AMBK0038DJQW16BGNTZ49F".into(),
            kind: "invoice".into(),
            client: "acme-gmbh".into(),
            project: Some(p.into()),
            currency: None,
            language: None,
            service_period: None,
            service_date: None,
            lines: vec![],
            notes: None,
            payment_terms_days: None,
            valid_until: None,
            from_offer: None,
            supersedes: None,
            corrects: None,
            buyer_reference: None,
            time_entries: None,
            from_retainer: from_retainer.map(Into::into),
        }
    }

    fn due_repo() -> BusinessRepo {
        BusinessRepo {
            projects: vec![
                project("late", Some("2026-12-16"), "active"),
                project("edge", Some("2026-11-16"), "active"),
                project("past", Some("2026-10-01"), "active"),
                project("none", None, "active"),
                project("paused", Some("2026-11-03"), "paused"),
                project("done", Some("2026-11-03"), "done"),
            ],
            drafts: vec![
                draft("edge", Some("2026-11-16")),
                draft("past", Some("2026-09-01")),
                draft("late", None),
            ],
            ..base()
        }
    }

    #[test]
    fn names_the_draft_that_bills_the_period() {
        let due = retainers_due(&due_repo(), "2026-11-02", 14);
        assert_eq!(due[0].draft_id, None);
        assert_eq!(
            due[1].draft_id.as_deref(),
            Some("01M5AMBK0038DJQW16BGNTZ49F")
        );
    }

    #[test]
    fn lists_active_retainers_in_the_window_sorted_overdue_included() {
        let slugs = |today, window| {
            retainers_due(&due_repo(), today, window)
                .iter()
                .map(|r| (r.project.slug.clone(), r.date.clone(), r.has_draft))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            slugs("2026-11-02", 14),
            [
                ("past".into(), "2026-10-01".into(), false),
                ("edge".into(), "2026-11-16".into(), true)
            ]
        );
        assert_eq!(slugs("2026-11-01", 14).len(), 1);
        let long: Vec<_> = slugs("2026-11-02", 60).into_iter().map(|t| t.0).collect();
        assert_eq!(long, ["past", "edge", "late"]);
    }

    fn contract(renewal: Option<&str>, notice: Option<i64>, end: Option<&str>) -> Contract {
        Contract {
            id: "01M5AMBK0038DJQW16BGNTZ49F".into(),
            client: "acme-gmbh".into(),
            kind: "service".into(),
            title: "Service".into(),
            start: "2026-01-01".into(),
            end: end.map(Into::into),
            notice_period_days: notice,
            renewal_date: renewal.map(Into::into),
            file: None,
        }
    }

    fn cd(date: &str, what: ContractWhat) -> ContractDate {
        ContractDate {
            date: date.into(),
            what,
        }
    }

    #[test]
    fn gives_notice_before_renewal_the_renewal_and_the_end() {
        let c = contract(Some("2026-12-31"), Some(30), Some("2027-06-30"));
        assert_eq!(
            contract_dates(&c),
            [
                cd("2026-12-31", ContractWhat::Renewal),
                cd("2026-12-01", ContractWhat::Notice),
                cd("2027-06-30", ContractWhat::End)
            ]
        );
        let repo = BusinessRepo {
            contracts: vec![c.clone()],
            ..base()
        };
        let got = contract_reminders(&repo, "2026-11-02", 60);
        assert_eq!(
            got,
            [
                ContractReminder {
                    contract: c.clone(),
                    date: "2026-12-01".into(),
                    what: ContractWhat::Notice
                },
                ContractReminder {
                    contract: c,
                    date: "2026-12-31".into(),
                    what: ContractWhat::Renewal
                }
            ]
        );
        let whats = |today| {
            contract_reminders(&repo, today, 60)
                .into_iter()
                .map(|r| r.what)
                .collect::<Vec<_>>()
        };
        assert_eq!(whats("2026-12-02"), [ContractWhat::Renewal]);
        assert_eq!(whats("2027-05-01"), [ContractWhat::End]);
    }

    #[test]
    fn counts_notice_from_the_end_without_a_renewal_date() {
        let c = contract(None, Some(30), Some("2026-12-31"));
        let repo = BusinessRepo {
            contracts: vec![c],
            ..base()
        };
        let got: Vec<_> = contract_reminders(&repo, "2026-11-02", 60)
            .into_iter()
            .map(|r| (r.date, r.what))
            .collect();
        assert_eq!(
            got,
            [
                ("2026-12-01".into(), ContractWhat::Notice),
                ("2026-12-31".into(), ContractWhat::End)
            ]
        );
    }

    #[test]
    fn retention_ends_on_31_dec_plus_the_retention_years() {
        assert_eq!(retention_end(&base(), "2026-03-04"), "2034-12-31");
        let none = BusinessRepo {
            profile: None,
            ..base()
        };
        assert_eq!(retention_end(&none, "2026-03-04"), "2036-12-31");
    }
}
