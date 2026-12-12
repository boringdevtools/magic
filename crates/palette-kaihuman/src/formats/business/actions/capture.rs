//! Client targets for quick capture: `todo acme: send draft`, `log acme: called`,
//! `timer acme/website`, `stop timer` (REF formats/business/actions/capture.ts). Parsing and the
//! file change are shared with the console, so a capture here writes what the console would.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md). `now` is Unix milliseconds.

use crate::formats::business::ids::as_slug;
use crate::formats::business::paths::{TIMER_PATH, client_dir};
use crate::formats::business::repo::BusinessRepo;
use crate::formats::business::validate_kit::{Issue, is_js_space, js_trim};

use super::clients::{add_client_log, add_client_todo};
use super::time::start_timer_unless;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capture {
    Todo {
        client: String,
        text: String,
    },
    Log {
        client: String,
        text: String,
    },
    StartTimer {
        client: String,
        project: Option<String>,
    },
    StopTimer,
}

/// A capture that writes a file; stopping a timer only opens the console's form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WritingCapture {
    Todo {
        client: String,
        text: String,
    },
    Log {
        client: String,
        text: String,
    },
    StartTimer {
        client: String,
        project: Option<String>,
    },
}

impl Capture {
    /// `None` for `StopTimer`.
    pub fn writing(&self) -> Option<WritingCapture> {
        match self.clone() {
            Capture::Todo { client, text } => Some(WritingCapture::Todo { client, text }),
            Capture::Log { client, text } => Some(WritingCapture::Log { client, text }),
            Capture::StartTimer { client, project } => {
                Some(WritingCapture::StartTimer { client, project })
            }
            Capture::StopTimer => None,
        }
    }
}

impl WritingCapture {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Todo { .. } => "todo",
            Self::Log { .. } => "log",
            Self::StartTimer { .. } => "start-timer",
        }
    }

    pub fn client(&self) -> &str {
        match self {
            Self::Todo { client, .. }
            | Self::Log { client, .. }
            | Self::StartTimer { client, .. } => client,
        }
    }
}

/// An exact slug wins; otherwise the prefix must name exactly one client.
fn resolve_client(typed: &str, clients: &[String]) -> Option<String> {
    if let Some(exact) = clients.iter().find(|c| c.as_str() == typed) {
        return as_slug(exact);
    }
    let mut starts = clients.iter().filter(|c| c.starts_with(typed));
    match (starts.next(), starts.next()) {
        (Some(only), None) => as_slug(only),
        _ => None,
    }
}

/// The leading run of `[a-z0-9-]` (case-insensitive) of `s`, and the rest.
fn slug_chars(s: &str) -> (&str, &str) {
    let n = s
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .count();
    s.split_at(n)
}

/// `word` (case-insensitive) followed by at least one whitespace; the text after that run.
fn after_word<'a>(q: &'a str, word: &str) -> Option<&'a str> {
    let head = q.get(..word.len())?;
    if !head.eq_ignore_ascii_case(word) {
        return None;
    }
    let rest = &q[word.len()..];
    let trimmed = rest.trim_start_matches(is_js_space);
    (trimmed.len() < rest.len()).then_some(trimmed)
}

/// `^(todo|log)\s+([a-z0-9-]+):\s*(.+)$` (flags `is`): kind, client, text.
fn with_text(q: &str) -> Option<(&'static str, String, String)> {
    let (kind, rest) = ["todo", "log"]
        .into_iter()
        .find_map(|w| after_word(q, w).map(|r| (w, r)))?;
    let (client, rest) = slug_chars(rest);
    let rest = rest.strip_prefix(':')?;
    if client.is_empty() {
        return None;
    }
    // `\s*(.+)`: the text group needs at least one character, whitespace included.
    let text = rest.trim_start_matches(is_js_space);
    let text = if text.is_empty() { rest } else { text };
    (!text.is_empty()).then(|| (kind, client.to_ascii_lowercase(), text.to_string()))
}

/// `^timer\s+([a-z0-9-]+)(?:\/([a-z0-9-]+))?$` (flag `i`).
fn timer(q: &str) -> Option<(String, Option<String>)> {
    let rest = after_word(q, "timer")?;
    let (client, rest) = slug_chars(rest);
    if client.is_empty() {
        return None;
    }
    let project = match rest {
        "" => None,
        r => {
            let r = r.strip_prefix('/')?;
            let (p, tail) = slug_chars(r);
            if p.is_empty() || !tail.is_empty() {
                return None;
            }
            Some(p.to_ascii_lowercase())
        }
    };
    Some((client.to_ascii_lowercase(), project))
}

/// `^stop\s+timer$` (flag `i`).
fn is_stop(q: &str) -> bool {
    after_word(q, "stop").is_some_and(|r| r.eq_ignore_ascii_case("timer"))
}

/// Reads a palette or quick-capture line such as `todo acme: send draft`, `log acme-gmbh:
/// called`, `timer acme/website` or `stop timer`. `None` when it is none of these or the client
/// is unknown or ambiguous, so the caller shows no result instead of guessing.
pub fn parse_capture(query: &str, clients: &[String]) -> Option<Capture> {
    let q = js_trim(query);
    if is_stop(q) {
        return Some(Capture::StopTimer);
    }
    if let Some((kind, typed, text)) = with_text(q) {
        let client = resolve_client(&typed, clients);
        let text = js_trim(&text).to_string();
        return match client {
            Some(client) if !text.is_empty() => Some(if kind == "todo" {
                Capture::Todo { client, text }
            } else {
                Capture::Log { client, text }
            }),
            _ => None,
        };
    }
    if let Some((typed, project)) = timer(q) {
        let client = resolve_client(&typed, clients)?;
        let project = match project {
            Some(p) => Some(as_slug(&p)?),
            None => None,
        };
        return Some(Capture::StartTimer { client, project });
    }
    None
}

pub use crate::formats::business::paths::{is_capture_context_path, is_capture_write_path};

/// The one file a capture changes.
pub fn capture_path(capture: &WritingCapture) -> String {
    match capture {
        WritingCapture::StartTimer { .. } => TIMER_PATH.to_string(),
        WritingCapture::Todo { client, .. } => format!("{}/todos.todos.md", client_dir(client)),
        WritingCapture::Log { client, .. } => format!("{}/log.actionlog.md", client_dir(client)),
    }
}

/// The built change of a capture: its one file, new content and commit message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltCapture {
    pub path: String,
    pub content: String,
    pub message: String,
}

/// The capture as its one file change, built by the same actions the console uses. `existing` is
/// that file's current text, or `None` when it is not there; for the timer it is read fresh, so
/// a timer started since `repo` was loaded is refused too.
pub fn build_capture(
    repo: &BusinessRepo,
    capture: &WritingCapture,
    existing: Option<&str>,
    now_ms: i64,
) -> Result<BuiltCapture, Vec<Issue>> {
    let path = capture_path(capture);
    if matches!(capture, WritingCapture::StartTimer { .. }) && existing.is_some() {
        return Err(vec![Issue::new("timer", "A timer is already running.")]);
    }
    let built = match capture {
        // `existing` is `None` here, so a timer `repo` still shows has been stopped since it
        // loaded.
        WritingCapture::StartTimer { client, project } => {
            start_timer_unless(repo, None, client, project.as_deref(), None, now_ms)?
        }
        WritingCapture::Todo { client, text } => {
            add_client_todo(repo, existing, client, text, now_ms)?
        }
        WritingCapture::Log { client, text } => {
            add_client_log(repo, existing, client, text, now_ms)?
        }
    };
    match built.changes.get(&path) {
        Some(Some(content)) => Ok(BuiltCapture {
            path,
            content: content.clone(),
            message: built.message,
        }),
        _ => Err(vec![Issue::new("", format!("{path} was not built"))]),
    }
}

#[cfg(test)]
mod tests {
    use crate::formats::business::repo::{fixture::fixture_repo, load_business_repo};

    use super::*;

    fn clients() -> Vec<String> {
        ["acme-gmbh", "beta-ag", "acorn-co"]
            .map(String::from)
            .to_vec()
    }

    fn todo(client: &str, text: &str) -> Option<Capture> {
        Some(Capture::Todo {
            client: client.into(),
            text: text.into(),
        })
    }

    fn timer_of(client: &str, project: Option<&str>) -> Option<Capture> {
        Some(Capture::StartTimer {
            client: client.into(),
            project: project.map(Into::into),
        })
    }

    #[test]
    fn reads_a_todo_and_a_log_for_an_exact_slug() {
        assert_eq!(
            parse_capture("todo acme-gmbh: send draft", &clients()),
            todo("acme-gmbh", "send draft")
        );
        assert_eq!(
            parse_capture("log beta-ag: call with Jana", &clients()),
            Some(Capture::Log {
                client: "beta-ag".into(),
                text: "call with Jana".into()
            })
        );
    }

    #[test]
    fn accepts_a_unique_prefix_and_returns_the_full_slug() {
        assert_eq!(
            parse_capture("todo acme: send draft", &clients()),
            todo("acme-gmbh", "send draft")
        );
        assert_eq!(
            parse_capture("timer be", &clients()),
            timer_of("beta-ag", None)
        );
    }

    #[test]
    fn prefers_an_exact_slug_over_longer_slugs_that_start_with_it() {
        let both = ["acme".to_string(), "acme-gmbh".to_string()];
        assert_eq!(parse_capture("todo acme: x", &both), todo("acme", "x"));
    }

    #[test]
    fn refuses_an_ambiguous_prefix_an_unknown_client_and_missing_text() {
        for q in [
            "todo ac: send draft",
            "todo zeta: send draft",
            "timer zeta",
            "todo acme-gmbh:",
            "log acme-gmbh:   ",
            "todo acme-gmbh send draft",
        ] {
            assert_eq!(parse_capture(q, &clients()), None, "{q}");
        }
    }

    #[test]
    fn starts_a_timer_with_an_optional_project() {
        assert_eq!(
            parse_capture("timer acme-gmbh", &clients()),
            timer_of("acme-gmbh", None)
        );
        assert_eq!(
            parse_capture("timer acme/website", &clients()),
            timer_of("acme-gmbh", Some("website"))
        );
        assert_eq!(parse_capture("timer acme-gmbh/", &clients()), None);
        assert_eq!(
            parse_capture("timer acme/w", &clients()),
            None,
            "a project slug has 2+ characters"
        );
    }

    #[test]
    fn stops_the_timer() {
        assert_eq!(
            parse_capture("stop timer", &clients()),
            Some(Capture::StopTimer)
        );
        assert_eq!(
            parse_capture("  Stop   Timer ", &[]),
            Some(Capture::StopTimer)
        );
    }

    #[test]
    fn ignores_anything_else() {
        for q in [
            "",
            "todo",
            "timers acme-gmbh",
            "open file",
            "stop timers",
            "stop",
        ] {
            assert_eq!(parse_capture(q, &clients()), None, "{q:?}");
        }
    }

    #[test]
    fn keywords_and_clients_are_case_insensitive_and_text_keeps_its_case() {
        assert_eq!(
            parse_capture("TODO Acme: Send Draft", &clients()),
            todo("acme-gmbh", "Send Draft")
        );
        assert_eq!(
            parse_capture("Log   acme:\tcalled\nJana", &clients()),
            Some(Capture::Log {
                client: "acme-gmbh".into(),
                text: "called\nJana".into(),
            })
        );
    }

    #[test]
    fn reads_only_the_profile_clients_projects_and_the_timer_for_context() {
        for p in [
            ".kh/business/business.yaml",
            ".kh/business/clients/acme-gmbh/client.yaml",
            ".kh/business/clients/acme-gmbh/projects/website.yaml",
            TIMER_PATH,
        ] {
            assert!(is_capture_context_path(p), "{p}");
        }
        assert!(!is_capture_context_path(
            ".kh/business/clients/acme-gmbh/notes.md"
        ));
        assert!(!is_capture_context_path(".kh/business/time/2026-11.jsonl"));
    }

    #[test]
    fn writes_only_a_client_todo_list_a_client_log_and_the_timer() {
        for p in [
            ".kh/business/clients/acme-gmbh/todos.todos.md",
            ".kh/business/clients/acme-gmbh/log.actionlog.md",
            TIMER_PATH,
        ] {
            assert!(is_capture_write_path(p), "{p}");
        }
        for p in [
            ".kh/business/clients/acme-gmbh/client.yaml",
            ".kh/business/clients/../todos.todos.md",
            "work/inbox.todos.md",
        ] {
            assert!(!is_capture_write_path(p), "{p}");
        }
    }

    fn repo() -> BusinessRepo {
        load_business_repo(&fixture_repo(), &[])
    }

    /// 2026-11-03T09:00:00Z
    const NOW: i64 = 1_793_696_400_000;

    fn writing(c: Capture) -> WritingCapture {
        c.writing().expect("a writing capture")
    }

    #[test]
    fn build_appends_a_todo_to_the_client_list_and_keeps_the_existing_text() {
        let capture = writing(parse_capture("todo acme-gmbh: send draft", &clients()).unwrap());
        let built = build_capture(&repo(), &capture, Some("# Acme\n"), NOW).unwrap();
        assert_eq!(built.path, ".kh/business/clients/acme-gmbh/todos.todos.md");
        assert_eq!(built.message, "business: todo for acme-gmbh");
        assert!(built.content.starts_with("# Acme\n"), "{}", built.content);
        assert!(built.content.contains("send draft"));
    }

    #[test]
    fn build_starts_a_log_file_and_the_timer_as_the_console_does() {
        let log = WritingCapture::Log {
            client: "acme-gmbh".into(),
            text: "called Jana".into(),
        };
        let built = build_capture(&repo(), &log, None, NOW).unwrap();
        assert_eq!(
            built.path,
            ".kh/business/clients/acme-gmbh/log.actionlog.md"
        );
        assert!(built.content.contains("called Jana"));
        let timer = WritingCapture::StartTimer {
            client: "acme-gmbh".into(),
            project: Some("website".into()),
        };
        let built = build_capture(&repo(), &timer, None, NOW).unwrap();
        assert_eq!(built.path, TIMER_PATH);
        assert_eq!(built.message, "business: start timer for acme-gmbh");
        assert_eq!(
            built.content,
            "client: acme-gmbh\nproject: website\nstarted_at: 2026-11-03T09:00:00.000Z\n"
        );
    }

    #[test]
    fn build_refuses_a_running_timer_an_unknown_project_and_an_unknown_client() {
        let start = |project: Option<&str>| WritingCapture::StartTimer {
            client: "acme-gmbh".into(),
            project: project.map(Into::into),
        };
        let running = build_capture(&repo(), &start(None), Some("client: acme-gmbh\n"), NOW);
        assert_eq!(
            running.unwrap_err()[0].message,
            "A timer is already running."
        );
        assert!(build_capture(&repo(), &start(Some("nope")), None, NOW).is_err());
        let todo = WritingCapture::Todo {
            client: "zeta".into(),
            text: "x".into(),
        };
        assert!(build_capture(&repo(), &todo, None, NOW).is_err());
    }

    #[test]
    fn build_ignores_a_timer_the_repo_still_shows_when_the_file_is_gone() {
        let mut stale = repo();
        stale.timer = Some(crate::formats::business::records::RunningTimer {
            client: "acme-gmbh".into(),
            project: None,
            started_at: "2026-11-03T08:00:00Z".into(),
            note: None,
        });
        let start = WritingCapture::StartTimer {
            client: "acme-gmbh".into(),
            project: None,
        };
        assert!(build_capture(&stale, &start, None, NOW).is_ok());
    }
}
