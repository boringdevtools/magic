//! Timer actions (REF formats/business/actions/time.ts). Ported: `start_timer`. Not ported (no
//! caller in the capture closure): `timerToEntry`, `logTime`, `cancelTimer`.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md). `now` is Unix milliseconds, as in the other
//! formats.

use serde_json::to_value;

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

#[cfg(test)]
mod tests {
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
}
