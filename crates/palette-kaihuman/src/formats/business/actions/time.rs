//! Timer actions (REF formats/business/actions/time.ts): `start_timer`, `timer_to_entry`,
//! `log_time`, `cancel_timer`. All of time.ts. Deviation: `TimeEntry` minus `id` is
//! `TimeEntryInput`.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7). `now` is Unix milliseconds, as in the
//! other formats.

use std::collections::BTreeMap;
use std::str::FromStr;

use serde_json::{Value, to_value};

use crate::formats::business::jsonl::append_jsonl;
use crate::formats::business::paths::time_path;
use crate::formats::business::validate::validate_time_entry;
use crate::formats::dates::local_date;

use crate::formats::business::ids::as_slug;
use crate::formats::business::issue::{Action, ActionOutput, TextChanges, refuse};
use crate::formats::business::paths::TIMER_PATH;
use crate::formats::business::records::{RecordKind, RunningTimer, key_order};
use crate::formats::business::repo::BusinessRepo;
use crate::formats::business::validate::validate_timer;
use crate::formats::business::validate_kit::js_trim;
use crate::formats::business::yaml::stringify_yaml;

/// `new Date(ms).toISOString()`: `2026-11-02T08:30:00.000Z`.
pub fn iso_instant(now_ms: i64) -> String {
    jiff::Timestamp::from_millisecond(now_ms)
        .map(|t| t.strftime("%Y-%m-%dT%H:%M:%S.%3fZ").to_string())
        .unwrap_or_default()
}

/// Starts the one running timer; `now_ms` is written as an ISO instant with `Z`.
pub fn start_timer(
    repo: &BusinessRepo,
    client: &str,
    project: Option<&str>,
    note: Option<&str>,
    now_ms: i64,
) -> Action {
    start_timer_unless(repo, repo.timer.as_ref(), client, project, note, now_ms)
}

/// `start_timer` with the running timer given separately: capture re-reads that file fresh, so
/// the timer `repo` still shows may be stale (TS passes `{ ...repo, timer: null }`).
pub fn start_timer_unless(
    repo: &BusinessRepo,
    running: Option<&RunningTimer>,
    client: &str,
    project: Option<&str>,
    note: Option<&str>,
    now_ms: i64,
) -> Action {
    if let Some(t) = running {
        return Err(refuse(
            "timer",
            format!("A timer is already running for {}.", t.client),
        ));
    }
    let typed = client;
    let client = as_slug(typed).filter(|c| repo.clients.iter().any(|x| x.slug == *c));
    let Some(client) = client else {
        return Err(refuse("client", format!("unknown client \"{typed}\"")));
    };
    let mut project_slug = None;
    if let Some(p) = project.filter(|p| !p.is_empty()) {
        let known = as_slug(p).filter(|s| {
            repo.projects
                .iter()
                .any(|x| x.client == client && x.slug == *s)
        });
        match known {
            Some(s) => project_slug = Some(s),
            None => {
                return Err(refuse(
                    "project",
                    format!("unknown project \"{p}\" of client \"{client}\""),
                ));
            }
        }
    }
    let note = note
        .map(js_trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string);
    let timer = RunningTimer {
        client: client.clone(),
        project: project_slug,
        started_at: iso_instant(now_ms),
        note,
    };
    let value = to_value(&timer).unwrap_or_default();
    validate_timer(&value)?;
    let content = stringify_yaml(&value, &key_order(RecordKind::Timer));
    Ok(ActionOutput {
        changes: TextChanges::from([(TIMER_PATH.to_string(), Some(content))]),
        message: format!("business: start timer for {client}"),
    })
}

/// A time entry before it has an id (`Omit<TimeEntry, 'id'>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeEntryInput {
    pub date: String,
    pub minutes: i64,
    pub client: String,
    pub project: Option<String>,
    pub note: String,
    pub invoice: Option<String>,
}

/// The entry a stopped timer becomes: dated on the local day it started (a run past midnight
/// stays on its start day) and clamped to 1...1440 minutes, so a forgotten timer can be fixed in
/// the form. An unparsable `started_at` counts as started `now` (the TS yields NaN).
pub fn timer_to_entry(
    timer: &RunningTimer,
    now_ms: i64,
    tz: &jiff::tz::TimeZone,
) -> TimeEntryInput {
    let started = jiff::Timestamp::from_str(&timer.started_at)
        .unwrap_or_else(|_| jiff::Timestamp::from_millisecond(now_ms).unwrap_or_default());
    let diff = (now_ms - started.as_millisecond()) as f64 / 60000.0;
    let minutes = ((diff + 0.5).floor() as i64).clamp(1, 1440);
    TimeEntryInput {
        date: local_date(started.to_zoned(tz.clone()).date()),
        minutes,
        client: timer.client.clone(),
        project: timer.project.clone(),
        note: timer.note.clone().unwrap_or_default(),
        invoice: None,
    }
}

/// Appends the entry to its month file; `stop_timer` deletes the running timer in the same
/// change set. `time_files` maps month-file paths to their current text.
pub fn log_time(
    repo: &BusinessRepo,
    time_files: &BTreeMap<String, String>,
    entry: &TimeEntryInput,
    id: &str,
    stop_timer: bool,
) -> Action {
    if !repo.clients.iter().any(|c| c.slug == entry.client) {
        return Err(refuse(
            "client",
            format!("unknown client \"{}\"", entry.client),
        ));
    }
    if let Some(p) = entry.project.as_deref().filter(|p| !p.is_empty())
        && !repo
            .projects
            .iter()
            .any(|x| x.client == entry.client && x.slug == p)
    {
        return Err(refuse(
            "project",
            format!("unknown project \"{p}\" of client \"{}\"", entry.client),
        ));
    }
    let full = crate::formats::business::records::TimeEntry {
        id: id.to_string(),
        date: entry.date.clone(),
        minutes: entry.minutes,
        client: entry.client.clone(),
        project: entry.project.clone(),
        note: js_trim(&entry.note).to_string(),
        invoice: entry.invoice.clone(),
    };
    let checked = validate_time_entry(&to_value(&full).unwrap_or_default())?;
    let file = time_path(entry.date.get(..7).unwrap_or(&entry.date));
    let Value::Object(body) = to_value(&checked).unwrap_or_default() else {
        unreachable!("records serialize to objects")
    };
    let text = append_jsonl(
        time_files.get(&file).map_or("", String::as_str),
        &body,
        &key_order(RecordKind::Time),
    );
    let mut changes = TextChanges::from([(file, Some(text))]);
    if stop_timer {
        changes.insert(TIMER_PATH.to_string(), None);
    }
    let tenths = (entry.minutes as f64 / 6.0 + 0.5).floor() / 10.0;
    Ok(ActionOutput {
        changes,
        message: format!(
            "business: log {:.1} h for {}",
            tenths.max(0.1),
            entry.client
        ),
    })
}

pub fn cancel_timer(_repo: &BusinessRepo) -> Action {
    Ok(ActionOutput {
        changes: TextChanges::from([(TIMER_PATH.to_string(), None)]),
        message: "business: cancel timer".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use crate::formats::business::check::{CheckInput, Level, check_business_repo};
    use crate::formats::business::paths::TIMER_PATH;
    use crate::formats::business::repo::{fixture::fixture_repo, load_business_repo};

    use super::*;

    /// 2026-11-02T09:30:00+01:00
    fn now() -> i64 {
        "2026-11-02T09:30:00+01:00"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond()
    }

    fn repo() -> BusinessRepo {
        load_business_repo(&fixture_repo(), &[])
    }

    #[test]
    fn iso_instant_is_to_iso_string() {
        assert_eq!(iso_instant(now()), "2026-11-02T08:30:00.000Z");
        assert_eq!(iso_instant(1), "1970-01-01T00:00:00.001Z");
    }

    #[test]
    fn writes_running_yaml_and_a_message() {
        let r = start_timer(&repo(), "acme-gmbh", Some("website"), Some(" Docs "), now()).unwrap();
        assert_eq!(r.message, "business: start timer for acme-gmbh");
        assert_eq!(
            r.changes[TIMER_PATH].as_deref(),
            Some(
                "client: acme-gmbh\nproject: website\nstarted_at: 2026-11-02T08:30:00.000Z\nnote: Docs\n"
            )
        );
    }

    #[test]
    fn refuses_while_a_timer_runs() {
        let mut busy = repo();
        busy.timer = Some(RunningTimer {
            client: "acme-gmbh".into(),
            project: None,
            started_at: "2026-11-02T23:30:00+01:00".into(),
            note: None,
        });
        let issues = start_timer(&busy, "acme-gmbh", None, None, now()).unwrap_err();
        assert_eq!(
            (issues[0].path.as_str(), issues[0].message.as_str()),
            ("timer", "A timer is already running for acme-gmbh.")
        );
    }

    #[test]
    fn refuses_an_unknown_client_or_project() {
        let r = repo();
        let issues = start_timer(&r, "nobody", None, None, now()).unwrap_err();
        assert_eq!(
            (issues[0].path.as_str(), issues[0].message.as_str()),
            ("client", "unknown client \"nobody\"")
        );
        let issues = start_timer(&r, "acme-gmbh", Some("nope"), None, now()).unwrap_err();
        assert_eq!(
            (issues[0].path.as_str(), issues[0].message.as_str()),
            (
                "project",
                "unknown project \"nope\" of client \"acme-gmbh\""
            )
        );
    }

    #[test]
    fn leaves_out_a_blank_note() {
        let r = start_timer(&repo(), "acme-gmbh", None, Some("   "), now()).unwrap();
        assert_eq!(
            r.changes[TIMER_PATH].as_deref(),
            Some("client: acme-gmbh\nstarted_at: 2026-11-02T08:30:00.000Z\n")
        );
    }

    const ULID0: &str = "01M581YW00W16BGNTZ49EKRX28";
    const MONTH: &str = ".kh/business/time/2026-11.jsonl";

    fn ms(s: &str) -> i64 {
        s.parse::<jiff::Timestamp>().unwrap().as_millisecond()
    }

    fn timer() -> RunningTimer {
        RunningTimer {
            client: "acme-gmbh".into(),
            project: None,
            started_at: "2026-11-02T23:30:00+01:00".into(),
            note: None,
        }
    }

    #[test]
    fn timer_to_entry_dates_on_the_start_day_in_local_time() {
        let t = timer();
        let e = timer_to_entry(
            &t,
            ms("2026-11-03T01:00:00+01:00"),
            &jiff::tz::TimeZone::system(),
        );
        let want = local_date(
            jiff::Timestamp::from_str(&t.started_at)
                .unwrap()
                .to_zoned(jiff::tz::TimeZone::system())
                .date(),
        );
        assert_eq!((e.date, e.minutes), (want, 90));
    }

    #[test]
    fn timer_to_entry_clamps_to_1_and_1440() {
        let t = timer();
        let m = |at| timer_to_entry(&t, ms(at), &jiff::tz::TimeZone::system()).minutes;
        assert_eq!(m("2026-11-05T09:00:00+01:00"), 1440);
        assert_eq!(m("2026-11-02T23:30:10+01:00"), 1);
        assert_eq!(m("2026-11-02T23:00:00+01:00"), 1);
    }

    #[test]
    fn timer_to_entry_carries_project_and_note() {
        let t = RunningTimer {
            project: Some("website".into()),
            note: Some("x".into()),
            ..timer()
        };
        let e = timer_to_entry(&t, now(), &jiff::tz::TimeZone::system());
        assert_eq!(
            (e.project.as_deref(), e.note.as_str()),
            (Some("website"), "x")
        );
        assert_eq!(
            timer_to_entry(&timer(), now(), &jiff::tz::TimeZone::system()).note,
            ""
        );
    }

    fn entry() -> TimeEntryInput {
        TimeEntryInput {
            date: "2026-11-02".into(),
            minutes: 90,
            client: "acme-gmbh".into(),
            project: None,
            note: "x".into(),
            invoice: None,
        }
    }

    const EXISTING: &str = "{\"id\":\"01M581YW00W16BGNTZ49EKRX27\",\"date\":\"2026-11-01\",\"minutes\":60,\"client\":\"acme-gmbh\",\"note\":\"y\"}";

    #[test]
    fn log_time_appends_keeps_the_old_text_and_stops_the_timer() {
        let mut busy = repo();
        busy.timer = Some(timer());
        let files = BTreeMap::from([(MONTH.to_string(), format!("{EXISTING}\n"))]);
        let r = log_time(&busy, &files, &entry(), ULID0, true).unwrap();
        assert_eq!(r.changes[TIMER_PATH], None);
        let text = r.changes[MONTH].clone().unwrap();
        assert!(text.starts_with(&format!("{EXISTING}\n")));
        assert!(text.ends_with(&format!(
            "{{\"id\":\"{ULID0}\",\"date\":\"2026-11-02\",\"minutes\":90,\"client\":\"acme-gmbh\",\"note\":\"x\"}}\n"
        )));
        assert_eq!(r.message, "business: log 1.5 h for acme-gmbh");
    }

    #[test]
    fn log_time_creates_the_month_file_and_leaves_the_timer_alone() {
        let r = log_time(&repo(), &BTreeMap::new(), &entry(), ULID0, false).unwrap();
        assert_eq!(r.changes.keys().collect::<Vec<_>>(), [MONTH]);
    }

    #[test]
    fn log_time_refuses_unknown_client_or_project() {
        let path = |e: TimeEntryInput| {
            log_time(&repo(), &BTreeMap::new(), &e, ULID0, false).unwrap_err()[0]
                .path
                .clone()
        };
        let nobody = TimeEntryInput {
            client: "nobody".into(),
            ..entry()
        };
        assert_eq!(path(nobody), "client");
        let nope = TimeEntryInput {
            project: Some("nope".into()),
            ..entry()
        };
        assert_eq!(path(nope), "project");
    }

    #[test]
    fn log_time_trims_the_note_and_never_says_0_0_h() {
        let e = TimeEntryInput {
            minutes: 1,
            note: "  x ".into(),
            ..entry()
        };
        let r = log_time(&repo(), &BTreeMap::new(), &e, ULID0, false).unwrap();
        assert!(
            r.changes[MONTH]
                .as_deref()
                .unwrap()
                .contains("\"note\":\"x\"")
        );
        assert_eq!(r.message, "business: log 0.1 h for acme-gmbh");
        let blank = TimeEntryInput {
            note: "   ".into(),
            ..entry()
        };
        assert!(log_time(&repo(), &BTreeMap::new(), &blank, ULID0, false).is_err());
    }

    #[test]
    fn log_time_refuses_an_invalid_entry() {
        let zero = TimeEntryInput {
            minutes: 0,
            ..entry()
        };
        assert!(log_time(&repo(), &BTreeMap::new(), &zero, ULID0, false).is_err());
        let empty = TimeEntryInput {
            note: String::new(),
            ..entry()
        };
        assert!(log_time(&repo(), &BTreeMap::new(), &empty, ULID0, false).is_err());
    }

    #[test]
    fn cancel_timer_deletes_the_timer_file() {
        let r = cancel_timer(&repo()).unwrap();
        assert_eq!(
            r.changes,
            TextChanges::from([(TIMER_PATH.to_string(), None)])
        );
    }

    #[test]
    fn running_timer_file_loads_and_reports_a_timer_without_offset() {
        let mut files = fixture_repo();
        files.insert(
            TIMER_PATH.into(),
            "client: acme-gmbh\nstarted_at: 2026-11-02T09:00:00+01:00\n".into(),
        );
        let loaded = load_business_repo(&files, &[]);
        assert_eq!(
            loaded.timer.as_ref().map(|t| t.started_at.as_str()),
            Some("2026-11-02T09:00:00+01:00")
        );
        assert!(loaded.findings.is_empty());
        files.insert(
            TIMER_PATH.into(),
            "client: acme-gmbh\nstarted_at: 2026-11-02T09:00:00\n".into(),
        );
        let loaded = load_business_repo(&files, &[]);
        assert!(loaded.timer.is_none());
        assert!(loaded.findings.iter().any(|f| f.file == TIMER_PATH));
    }

    #[test]
    fn check_unknown_client_or_project_is_an_error_at_the_timer_file() {
        let run = |text: &str| {
            let mut files = fixture_repo();
            files.insert(TIMER_PATH.into(), text.into());
            check_business_repo(&CheckInput {
                files: &files,
                changes: None,
                symlinks: &[],
                today: "2026-11-02",
            })
            .into_iter()
            .filter(|f| f.level == Level::Error)
            .map(|f| (f.file, f.path))
            .collect::<Vec<_>>()
        };
        assert_eq!(
            run("client: acme-gmbh\nstarted_at: 2026-11-02T09:00:00Z\n"),
            []
        );
        assert_eq!(
            run("client: nobody\nstarted_at: 2026-11-02T09:00:00Z\n"),
            [(TIMER_PATH.to_string(), "client".to_string())]
        );
        assert_eq!(
            run("client: acme-gmbh\nproject: nope\nstarted_at: 2026-11-02T09:00:00Z\n"),
            [(TIMER_PATH.to_string(), "project".to_string())]
        );
    }
}
