//! Mode `business`: quick capture for clients, as inline offers in the main search (and in the
//! mode): `todo acme: send draft`, `log acme: called`, `timer acme/website`, `stop timer`.
//!
//! Port of REF `palette/business.ts` (`loadBusinessCapture`) and the backend's
//! `read_business_context` / `read_business_file` / `write_business_file`. Parsing and the file
//! change are `formats::business`' (the console's own actions). The clients are read once and kept
//! for [`TTL_MS`]; nothing is read unless the text starts with `todo`, `log`, `timer` or `stop`.
//! Offers have the id `business:do:<line>`; Enter (action `default`) writes it through the `kh`
//! ops (`ops::business_base`), over the version they read.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use palette_core::proto::Item;

use crate::error::KhError;
use crate::formats::business::actions::capture::{
    Capture, WritingCapture, capture_path, parse_capture,
};
use crate::formats::business::paths::{
    PROFILE_PATH, is_capture_context_path, is_capture_write_path,
};
use crate::formats::business::repo::{BusinessRepo, load_business_repo};
use crate::gh::client::Read;
use crate::gh::paths::CONSOLE_URL;
use crate::ops::{Ctx as OpCtx, Outcome, business_base};
use crate::plugin::{Act, Cx, KMode, Query, Req, item_id};

const MODE: &str = "business";

/// How long the clients read for the first offer stay current.
pub const TTL_MS: u64 = 5 * 60 * 1000;

struct Loaded {
    repo: String,
    at: u64,
    /// `None`: business is not set up (no profile, or no clients).
    business: Option<(BusinessRepo, Vec<String>)>,
}

#[derive(Default)]
pub struct Business {
    loaded: Mutex<Option<Arc<Loaded>>>,
}

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::<Business>::default()
}

/// Whether the line can be a capture at all (so other text never reads the repository).
fn looks_like_capture(text: &str) -> bool {
    let first = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(first.as_str(), "todo" | "log" | "timer" | "stop")
}

fn describe(c: &Capture) -> String {
    match c {
        Capture::Todo { client, text } => format!("Add todo for {client}: {text}"),
        Capture::Log { client, text } => format!("Log for {client}: {text}"),
        Capture::StartTimer { client, project } => match project {
            Some(p) => format!("Start timer for {client}/{p}"),
            None => format!("Start timer for {client}"),
        },
        Capture::StopTimer => "Stop timer (opens form)".into(),
    }
}

fn done_text(c: &Capture) -> String {
    match c {
        Capture::Todo { client, .. } => format!("Todo added for {client}"),
        Capture::Log { client, .. } => format!("Logged for {client}"),
        Capture::StartTimer { client, .. } => format!("Timer started for {client}"),
        Capture::StopTimer => String::new(),
    }
}

/// The capture as `kh client todo|log` / `kh btime timer start` write it.
fn write_capture(o: &OpCtx, w: &WritingCapture) -> Result<Outcome, KhError> {
    match w {
        WritingCapture::Todo { client, text } => business_base::client_todo(o, client, text),
        WritingCapture::Log { client, text } => business_base::client_log(o, client, text),
        WritingCapture::StartTimer { client, project } => {
            business_base::timer_start(o, client, project.as_deref(), None)
        }
    }
}

impl Business {
    fn load(&self, cx: &Cx) -> Result<Arc<Loaded>, String> {
        let gh = cx.gh()?;
        let now = cx.now_ms();
        if let Ok(slot) = self.loaded.lock()
            && let Some(l) = slot.as_ref()
            && l.repo == gh.repo()
            && now.saturating_sub(l.at) < TTL_MS
        {
            return Ok(l.clone());
        }
        let mut paths: Vec<String> = gh
            .tree()?
            .into_iter()
            .filter(|e| e.kind == "blob" && is_capture_context_path(&e.path))
            .map(|e| e.path)
            .collect();
        paths.sort();
        let mut business = None;
        if paths.iter().any(|p| p == PROFILE_PATH) {
            let mut files = BTreeMap::new();
            for path in &paths {
                if let Read::Found { content, .. } = gh.read(path, None)? {
                    files.insert(path.clone(), content);
                }
            }
            let tree: Vec<String> = files.keys().cloned().collect();
            let repo = load_business_repo(&files, &tree);
            let clients: Vec<String> = repo.clients.iter().map(|c| c.slug.clone()).collect();
            if !clients.is_empty() {
                business = Some((repo, clients));
            }
        }
        let loaded = Arc::new(Loaded {
            repo: gh.repo().to_string(),
            at: now,
            business,
        });
        if let Ok(mut slot) = self.loaded.lock() {
            *slot = Some(loaded.clone());
        }
        Ok(loaded)
    }

    fn forget(&self) {
        if let Ok(mut slot) = self.loaded.lock() {
            *slot = None;
        }
    }
}

impl KMode for Business {
    fn query(&self, cx: &Cx, req: &Req, q: &Query) -> Result<(), String> {
        let line = q.text.trim();
        if !looks_like_capture(line) {
            req.items(Vec::new(), false);
            return Ok(());
        }
        let loaded = self.load(cx)?;
        let capture = loaded
            .business
            .as_ref()
            .and_then(|(_, clients)| parse_capture(line, clients));
        let Some(capture) = capture else {
            req.items(Vec::new(), false);
            return Ok(());
        };
        let title = describe(&capture);
        let item = match capture.writing() {
            None => {
                let mut item = Item::new(item_id(MODE, "stop-timer"), title);
                item.subtitle =
                    Some("The console’s time form, filled from the running timer".into());
                item.url = Some(format!("{CONSOLE_URL}/business/time/new?from=timer"));
                item
            }
            Some(w) => {
                let mut item = Item::new(item_id(MODE, &format!("do:{line}")), title);
                item.subtitle = Some(capture_path(&w));
                item
            }
        };
        req.items(vec![item], false);
        Ok(())
    }

    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        let line = act
            .item
            .as_deref()
            .and_then(|i| i.strip_prefix("do:"))
            .ok_or_else(|| format!("unknown action {}", act.action))?;
        let loaded = self.load(cx)?;
        let (_, clients) = loaded
            .business
            .as_ref()
            .ok_or("Business is not set up in this repository")?;
        let capture = parse_capture(line, clients).ok_or("That is not a capture any more")?;
        let writing = capture
            .writing()
            .ok_or("Nothing to write for this capture")?;
        let path = capture_path(&writing);
        if !is_capture_write_path(&path) {
            return Err(format!("Refusing to write {path}"));
        }
        super::run_op(cx, |o| write_capture(o, &writing))?;
        self.forget();
        req.done(Some(done_text(&capture)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::business::actions::capture::build_capture;
    use crate::formats::business::repo::fixture::fixture_repo;
    use crate::store::mem::MemStore;

    fn mem() -> MemStore {
        let m = MemStore::new();
        for (p, c) in fixture_repo() {
            m.set(&p, c.as_bytes());
        }
        m
    }

    /// `kh` and the palette write the same file for a capture (the ops are the truth).
    #[test]
    fn captures_write_what_the_old_builder_built() {
        let now = "2026-11-02T10:00:00+00:00[UTC]"
            .parse::<jiff::Zoned>()
            .unwrap();
        let ms = now.timestamp().as_millisecond();
        let clients = vec!["acme-gmbh".to_string()];
        for line in ["todo acme-gmbh: send draft", "log acme-gmbh: called"] {
            let w = parse_capture(line, &clients).unwrap().writing().unwrap();
            let path = capture_path(&w);
            let s = mem();
            let before = s.text(&path);
            let repo = load_business_repo(
                &fixture_repo().into_iter().collect(),
                &fixture_repo().into_keys().collect::<Vec<_>>(),
            );
            let want = build_capture(&repo, &w, before.as_deref(), ms).unwrap();
            let out = write_capture(&OpCtx::new(&s, now.clone()), &w).unwrap();
            assert_eq!(out.path.as_deref(), Some(path.as_str()), "{line}");
            let got = s.text(&path).unwrap();
            let strip = |t: &str| {
                t.lines()
                    .map(|l| l.split("::id::").next().unwrap().to_string())
                    .collect::<Vec<_>>()
            };
            assert_eq!(strip(&got), strip(&want.content), "{line}");
        }
    }

    #[test]
    fn only_capture_words_read_the_repository() {
        for yes in [
            "todo acme: x",
            "LOG a: b",
            "timer acme",
            "stop timer",
            "  todo",
        ] {
            assert!(looks_like_capture(yes), "{yes}");
        }
        for no in ["", "weather", "todos", "stopwatch"] {
            assert!(!looks_like_capture(no), "{no}");
        }
    }

    #[test]
    fn describes_every_capture() {
        let c = |client: &str| client.to_string();
        assert_eq!(
            describe(&Capture::Todo {
                client: c("a"),
                text: c("t")
            }),
            "Add todo for a: t"
        );
        assert_eq!(
            describe(&Capture::Log {
                client: c("a"),
                text: c("t")
            }),
            "Log for a: t"
        );
        assert_eq!(
            describe(&Capture::StartTimer {
                client: c("a"),
                project: Some(c("web"))
            }),
            "Start timer for a/web"
        );
        assert_eq!(
            describe(&Capture::StartTimer {
                client: c("a"),
                project: None
            }),
            "Start timer for a"
        );
        assert_eq!(describe(&Capture::StopTimer), "Stop timer (opens form)");
    }
}
