//! Mode: GitHub pull requests (`pr`), driven by the `gh` CLI (its own sign-in).
//!
//! Config, cache, `gh` calls and the ready/eligible rules live in `palette_core::github`
//! (shared with `magic palette github status`). The cache is shown at once with an age row and
//! synced behind it when older than 5 min (one sync at a time: an in-process flag plus the
//! cache's lock file). Rows: status, "Sync now", "Approve N ready PRs" (confirm lists them),
//! then each watch's PRs under its name. Enter opens the PR; actions approve / sync / approve
//! all; the split preview shows title, author, labels, mergeable state, checks and the body.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use palette_core::github::{
    self as gh, Cache, Config, Entry, Gh, GhCli, Skip, WatchView, n_prs, pr_ref,
};
use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Badge, Effect, Item, ItemAction, PluginMsg, PreviewFormat, Tone};

const ID: &str = "github";
/// What the unconfigured row copies.
pub const EXAMPLE: &str = r#"# ~/.config/magic/github.toml
[[watch]]
name = "review"
repos = ["owner/a", "owner/b"]
labels = ["ready-for-review"]
approve = true
"#;
/// Preview body cut.
const BODY_PREVIEW: usize = 1500;

fn system_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

struct Shared {
    config: PathBuf,
    cache: PathBuf,
    gh: Box<dyn Gh + Send + Sync>,
    now: Box<dyn Fn() -> u64 + Send + Sync>,
    syncing: AtomicBool,
}

/// Clears [`Shared::syncing`] when the thread ends, even by panic.
struct Guard(Arc<Shared>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.syncing.store(false, Ordering::Release);
    }
}

impl Shared {
    fn begin(self: &Arc<Self>) -> Option<Guard> {
        self.syncing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Guard(self.clone()))
    }

    fn sync(&self, cfg: &Config, force: bool) -> Result<Cache, Skip> {
        gh::sync_shared(cfg, self.gh.as_ref(), &self.cache, (self.now)(), force)
    }
}

pub struct Github {
    meta: ModeMeta,
    shared: Arc<Shared>,
}

impl Github {
    /// Everything injected (tests): config file, cache file, `gh`, clock (ms).
    pub fn with(
        meta: ModeMeta,
        config: PathBuf,
        cache: PathBuf,
        gh: Box<dyn Gh + Send + Sync>,
        now: Box<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Github {
            meta,
            shared: Arc::new(Shared {
                config,
                cache,
                gh,
                now,
                syncing: AtomicBool::new(false),
            }),
        }
    }
}

/// Registry constructor.
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Github::with(
        ctx.meta,
        gh::config_path(&ctx.paths.config),
        gh::cache_path(&ctx.paths.cache),
        Box::new(GhCli),
        Box::new(system_now_ms),
    ))
}

// ---- rows (pure) ----

#[derive(Clone, Debug, PartialEq)]
pub enum SyncState {
    Cached,
    Syncing,
    Synced,
    Failed(String),
}

fn row(id: &str, title: impl Into<String>, section: &str) -> Item {
    let mut i = Item::new(format!("{ID}:{id}"), title);
    i.section = Some(section.into());
    i.ephemeral = true;
    i
}

/// `just now`, `12 min ago`, `2h 5m ago`, `3 days ago`.
pub fn age(at: u64, now: u64) -> String {
    let m = now.saturating_sub(at) / 60_000;
    match m {
        0 => "just now".into(),
        1..60 => format!("{m} min ago"),
        60..2880 => format!("{}h {}m ago", m / 60, m % 60),
        _ => format!("{} days ago", m / 1440),
    }
}

fn action(id: &str, title: &str, confirm: Option<String>) -> ItemAction {
    ItemAction {
        id: id.into(),
        title: title.into(),
        confirm,
        ..Default::default()
    }
}

/// The question "approve all" asks: every PR it will approve.
pub fn approve_all_confirm(list: &[(String, gh::Pr)]) -> String {
    let lines: Vec<String> = list
        .iter()
        .map(|(_, p)| format!("{} {}", pr_ref(p), p.title))
        .collect();
    format!("Approve {}: {}?", n_prs(list.len()), lines.join("; "))
}

fn common_actions(n: usize, confirm: &str) -> Vec<ItemAction> {
    let mut v = vec![action("sync", "Sync now", None)];
    if n > 0 {
        let mut a = action(
            "approve_all",
            &format!("Approve all ready ({n})"),
            Some(confirm.to_string()),
        );
        a.key = Some("alt+a".into());
        v.push(a);
    }
    v
}

fn pr_row(w: &WatchView, e: &Entry, extra: &[ItemAction]) -> Item {
    let p = &e.pr;
    let st = &e.status;
    let mut i = row(
        &format!("{}:{}", w.name, pr_ref(p)),
        format!("#{} {}", p.number, p.title),
        &w.name,
    );
    let mut flags: Vec<String> = Vec::new();
    if st.mine {
        flags.push("★ mine".into());
    }
    if st.approved_by_me {
        flags.push("✓ approved by you".into());
    }
    flags.push(p.repo.clone());
    flags.push(format!("@{}", p.author));
    if st.ready {
        flags.push("ready".into());
    } else {
        flags.push(st.reasons.join(", "));
    }
    if p.review_decision == "REVIEW_REQUIRED" {
        flags.push("review required".into());
    }
    i.subtitle = Some(flags.join(" · "));
    i.badge = Some(if e.eligible && !st.ready {
        // A `force` watch takes it although it is not ready.
        Badge {
            text: "force approve".into(),
            tone: Tone::Warn,
        }
    } else if st.conflict {
        Badge {
            text: "conflict".into(),
            tone: Tone::Bad,
        }
    } else if st.approved_by_me {
        Badge {
            text: "approved".into(),
            tone: Tone::Info,
        }
    } else if st.ready {
        Badge {
            text: if e.eligible { "approve" } else { "ready" }.into(),
            tone: Tone::Ok,
        }
    } else {
        Badge {
            text: st.reasons.first().cloned().unwrap_or_default(),
            tone: Tone::Warn,
        }
    });
    i.url = Some(p.url.clone());
    i.preview = true;
    let mut acts = Vec::new();
    if (e.eligible || !st.mine) && !st.approved_by_me && p.number > 0 {
        acts.push(action(
            "approve",
            "Approve",
            Some(format!("Approve {} {}?", pr_ref(p), p.title)),
        ));
    }
    acts.extend(extra.iter().cloned());
    i.actions = acts;
    i
}

/// Every row for a cache seen through the config.
pub fn rows(cfg: &Config, cache: &Cache, now: u64, state: &SyncState) -> Vec<Item> {
    let views = gh::view(cfg, cache);
    let list = gh::approvable(&views);
    let confirm = approve_all_confirm(&list);
    let extra = common_actions(list.len(), &confirm);
    let a = age(cache.fetched_at, now);
    let mut status = row(
        "status",
        if cache.fetched_at == 0 {
            "PRs not fetched yet".to_string()
        } else if *state == SyncState::Synced {
            format!("PRs synced {a}")
        } else {
            format!("Cached PRs from {a}")
        },
        "GitHub",
    );
    status.subtitle = Some(match state {
        SyncState::Synced => "Synced — cached for the next 5 min".into(),
        SyncState::Syncing => "Syncing in the background…".into(),
        SyncState::Cached => "Fresh — synced again once it is 5 min old".into(),
        SyncState::Failed(why) => format!("Sync failed: {why}"),
    });
    let mins = now.saturating_sub(cache.fetched_at) / 60_000;
    status.badge = Some(Badge {
        text: if cache.fetched_at == 0 {
            "never".into()
        } else {
            a.clone()
        },
        tone: match mins {
            _ if cache.fetched_at == 0 => Tone::Bad,
            0..15 => Tone::Ok,
            15..=60 => Tone::Warn,
            _ => Tone::Bad,
        },
    });
    status.actions = extra.clone();
    let mut out = vec![status];
    let mut sync = row("sync", "Sync now", "GitHub");
    sync.subtitle = Some("Ask gh again, without waiting for the 5 min".into());
    sync.icon = Some("refresh".into());
    sync.actions = extra.clone();
    out.push(sync);
    if !list.is_empty() {
        let mut all = row(
            "approve_all",
            format!("Approve all {} ready", n_prs(list.len())),
            "GitHub",
        );
        all.subtitle = Some(
            list.iter()
                .map(|(_, p)| pr_ref(p))
                .collect::<Vec<_>>()
                .join(", "),
        );
        all.confirm = Some(confirm.clone());
        all.badge = Some(Badge {
            text: list.len().to_string(),
            tone: Tone::Ok,
        });
        all.actions = extra.clone();
        out.push(all);
    } else if !views.is_empty() && !cfg.watch.iter().any(|w| w.approves()) {
        let mut r = row("approve_hint", "Approve all is off", "GitHub");
        r.subtitle =
            Some("Set approve = true on a watch in github.toml to enable approve all".into());
        r.actions = extra.clone();
        out.push(r);
    }
    for w in &views {
        for (n, e) in w.errors.iter().enumerate() {
            let mut r = row(
                &format!("{}:error{n}", w.name),
                format!("Could not list: {e}"),
                &w.name,
            );
            r.badge = Some(Badge {
                text: "error".into(),
                tone: Tone::Bad,
            });
            r.actions = extra.clone();
            out.push(r);
        }
        if w.entries.is_empty() && w.errors.is_empty() {
            let mut r = row(&format!("{}:none", w.name), "No matching PRs", &w.name);
            r.actions = extra.clone();
            out.push(r);
        }
        out.extend(w.entries.iter().map(|e| pr_row(w, e, &extra)));
    }
    out
}

/// The cache marked as syncing, or one placeholder row.
fn waiting(cfg: &Config, c: &Option<Cache>, now: u64) -> Vec<Item> {
    match c {
        Some(c) => rows(cfg, c, now, &SyncState::Syncing),
        None => vec![row("syncing", "Syncing GitHub PRs…", "GitHub")],
    }
}

/// The row shown without a config (or with no `[[watch]]`): Enter copies an example.
pub fn setup_row(path: &std::path::Path) -> Item {
    let mut i = row("setup", "GitHub PRs: no watches yet", "GitHub");
    i.subtitle = Some(format!(
        "Create {} (needs gh, signed in) — Enter copies an example",
        path.display()
    ));
    i.copy = Some(EXAMPLE.into());
    i.icon = Some("settings".into());
    i
}

/// Markdown for the split preview.
pub fn preview_md(e: &Entry) -> String {
    let p = &e.pr;
    let st = &e.status;
    let mut s = format!(
        "## #{} {}\n\n{} · @{} · `{}`\n\n",
        p.number, p.title, p.repo, p.author, p.head
    );
    if st.mine {
        s.push_str("★ yours (author or assignee)\n\n");
    }
    if st.approved_by_me {
        s.push_str("✓ you approved it\n\n");
    }
    if !p.labels.is_empty() {
        s.push_str(&format!("Labels: {}\n\n", p.labels.join(", ")));
    }
    let merge = match p.mergeable.as_str() {
        "MERGEABLE" => "mergeable".to_string(),
        "CONFLICTING" => "merge conflict".into(),
        _ => "mergeable unknown (GitHub is still computing)".into(),
    };
    s.push_str(&format!(
        "Mergeable: {merge}{}\n\n",
        if p.merge_state.is_empty() {
            String::new()
        } else {
            format!(" ({})", p.merge_state.to_lowercase())
        }
    ));
    if !p.review_decision.is_empty() {
        s.push_str(&format!(
            "Review: {}\n\n",
            p.review_decision.to_lowercase().replace('_', " ")
        ));
    }
    s.push_str(&if st.ready {
        "Status: ready\n\n".to_string()
    } else {
        format!("Status: not ready — {}\n\n", st.reasons.join(", "))
    });
    s.push_str(&format!(
        "### Checks ({} passed, {} pending, {} failing)\n\n",
        st.passed, st.pending, st.failed
    ));
    if p.checks.is_empty() {
        s.push_str("No checks.\n");
    }
    for c in &p.checks {
        let mark = match c.state {
            gh::CheckState::Success => "✓",
            gh::CheckState::Skipped => "–",
            gh::CheckState::Pending => "…",
            gh::CheckState::Failure => "✗",
        };
        let word = match c.state {
            gh::CheckState::Success => "success",
            gh::CheckState::Skipped => "skipped",
            gh::CheckState::Pending => "pending",
            gh::CheckState::Failure => "failure",
        };
        s.push_str(&format!("- {mark} {} ({word})\n", c.name));
    }
    let body = p.body.trim();
    if !body.is_empty() {
        let cut: String = body.chars().take(BODY_PREVIEW).collect();
        let more = if cut.len() < body.len() {
            "\n\n…"
        } else {
            ""
        };
        s.push_str(&format!("\n### Description\n\n{cut}{more}\n"));
    }
    s
}

/// `<watch>:<owner/name>#<n>` from a row id.
fn find<'a>(views: &'a [WatchView], item: &str) -> Option<&'a Entry> {
    let rest = item.strip_prefix(&format!("{ID}:"))?;
    let (watch, r) = rest.rsplit_once(':')?;
    views
        .iter()
        .find(|w| w.name == watch)?
        .entries
        .iter()
        .find(|e| pr_ref(&e.pr) == r)
}

fn refresh(sink: &Sink) {
    sink.send(PluginMsg::Effect {
        rid: None,
        effect: Effect::Refresh { mode: ID.into() },
    });
}

impl Github {
    fn load(&self) -> Result<Option<Config>, String> {
        gh::load_config(&self.shared.config).map(|c| c.filter(|c| !c.watch.is_empty()))
    }

    /// Approve `list` (then force-sync), answering with a toast or the failures.
    fn approve(&self, cfg: Config, list: Vec<gh::Pr>, sink: Sink) {
        let sh = self.shared.clone();
        std::thread::spawn(move || {
            let mut failed = Vec::new();
            for p in &list {
                if let Err(e) = gh::approve(sh.gh.as_ref(), &p.repo, p.number) {
                    failed.push(format!("{}: {e}", pr_ref(p)));
                }
            }
            let _ = sh.sync(&cfg, true);
            let ok = list.len() - failed.len();
            if failed.is_empty() {
                sink.done(Some(format!("Approved {}", n_prs(ok))));
            } else {
                refresh(&sink);
                sink.error(format!(
                    "Approved {}, {} failed: {}",
                    n_prs(ok),
                    failed.len(),
                    failed.join("; ")
                ));
            }
        });
    }
}

impl Mode for Github {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, _q: &Query, sink: Sink) {
        let cfg = match self.load() {
            Err(e) => {
                let mut r = row("config", "github.toml has a problem", "GitHub");
                r.subtitle = Some(e);
                r.badge = Some(Badge {
                    text: "error".into(),
                    tone: Tone::Bad,
                });
                return sink.items(vec![r]);
            }
            Ok(None) => return sink.items(vec![setup_row(&self.shared.config)]),
            Ok(Some(c)) => c,
        };
        let sh = self.shared.clone();
        let now = (sh.now)();
        let cached = gh::read_cache(&sh.cache);
        if let Some(c) = cached
            .as_ref()
            .filter(|c| !gh::needs_sync(&cfg, Some(c), now))
        {
            return sink.items(rows(&cfg, c, now, &SyncState::Cached));
        }
        let Some(guard) = sh.begin() else {
            return sink.items(waiting(&cfg, &cached, now));
        };
        sink.more(waiting(&cfg, &cached, now), true);
        std::thread::spawn(move || {
            let res = sh.sync(&cfg, false);
            drop(guard);
            let now = (sh.now)();
            let items = match res {
                Ok(c) if c.repos.iter().all(|r| r.error.is_some()) && !c.repos.is_empty() => {
                    let why = c.repos[0].error.clone().unwrap_or_default();
                    rows(&cfg, &c, now, &SyncState::Failed(why))
                }
                Ok(c) => rows(&cfg, &c, now, &SyncState::Synced),
                // Another process holds the lock: show what there is, it fills the cache.
                Err(Skip::Busy) => waiting(&cfg, &gh::read_cache(&sh.cache), now),
                Err(Skip::Io(e)) => match gh::read_cache(&sh.cache) {
                    Some(c) => rows(&cfg, &c, now, &SyncState::Failed(e)),
                    None => vec![row("error", format!("Sync failed: {e}"), "GitHub")],
                },
            };
            sink.items(items);
        });
    }

    fn preview(&mut self, item: &str, sink: Sink) {
        let (Ok(Some(cfg)), Some(c)) = (self.load(), gh::read_cache(&self.shared.cache)) else {
            return sink.done(None);
        };
        match find(&gh::view(&cfg, &c), item) {
            Some(e) => sink.preview(item, None, PreviewFormat::Md, preview_md(e), Vec::new()),
            None => sink.done(None),
        }
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Ok(Some(cfg)) = self.load() else {
            return sink.done(None);
        };
        let item = a.item.as_deref().unwrap_or("");
        let views = gh::read_cache(&self.shared.cache)
            .map(|c| gh::view(&cfg, &c))
            .unwrap_or_default();
        let what = match (a.action.as_str(), item) {
            ("default", "github:sync" | "github:status") | ("sync", _) => "sync",
            ("default", "github:approve_all") | ("approve_all", _) => "approve_all",
            (act, _) => act,
        };
        match what {
            "sync" => {
                let Some(guard) = self.shared.begin() else {
                    return sink.error("A sync is already running");
                };
                let sh = self.shared.clone();
                std::thread::spawn(move || {
                    let r = sh.sync(&cfg, true);
                    drop(guard);
                    match r {
                        Ok(c) => {
                            let n = gh::approvable(&gh::view(&cfg, &c)).len();
                            sink.done(Some(format!("Synced: {} to approve", n_prs(n))));
                        }
                        Err(Skip::Busy) => sink.error("A sync is already running"),
                        Err(Skip::Io(e)) => sink.error(format!("Sync failed: {e}")),
                    }
                });
            }
            "approve_all" => {
                let list: Vec<gh::Pr> =
                    gh::approvable(&views).into_iter().map(|(_, p)| p).collect();
                if list.is_empty() {
                    return sink.done(Some("Nothing to approve".into()));
                }
                self.approve(cfg, list, sink);
            }
            "approve" => match find(&views, item) {
                Some(e) => self.approve(cfg, vec![e.pr.clone()], sink),
                None => sink.error("That PR is no longer listed"),
            },
            _ => match find(&views, item) {
                Some(e) => {
                    sink.effect(Effect::OpenUrl {
                        url: e.pr.url.clone(),
                    });
                    sink.done(None);
                }
                None => sink.done(None),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::mpsc::Receiver;

    const CFG: &str = r#"
[[watch]]
name = "review"
repos = ["o/a"]
labels = ["ready-for-review"]
approve = true
"#;

    fn pr(n: u64, author: &str, mergeable: &str) -> String {
        format!(
            r#"{{"number":{n},"title":"PR {n}","url":"https://github.com/o/a/pull/{n}",
            "author":{{"login":"{author}"}},"assignees":[],"labels":[{{"name":"ready-for-review"}}],
            "isDraft":false,"mergeable":"{mergeable}","mergeStateStatus":"CLEAN",
            "reviewDecision":"REVIEW_REQUIRED","statusCheckRollup":[
            {{"name":"test","status":"COMPLETED","conclusion":"SUCCESS"}},
            {{"name":"lint","status":"COMPLETED","conclusion":"FAILURE"}}],
            "body":"Fixes **x**","updatedAt":"2026-12-0{n}T00:00:00Z","headRefName":"f{n}",
            "latestReviews":[]}}"#
        )
    }

    struct Fake(Arc<Mutex<Vec<String>>>);

    impl Gh for Fake {
        fn run(&self, args: &[String]) -> Result<String, String> {
            let line = args.join(" ");
            self.0.lock().unwrap().push(line.clone());
            if line.starts_with("api user") {
                return Ok("me".into());
            }
            if line.starts_with("pr review 2") {
                return Err("gh: no permission".into());
            }
            let ok = pr(1, "bob", "MERGEABLE")
                .replace(r#""conclusion":"FAILURE""#, r#""conclusion":"SKIPPED""#);
            let ok2 = pr(2, "carol", "MERGEABLE")
                .replace(r#""conclusion":"FAILURE""#, r#""conclusion":"SKIPPED""#);
            Ok(format!(
                "[{ok},{ok2},{},{}]",
                pr(3, "me", "MERGEABLE"),
                pr(4, "dave", "CONFLICTING")
            ))
        }
    }

    fn mode(dir: &std::path::Path, now: u64) -> (Github, Arc<Mutex<Vec<String>>>) {
        std::fs::write(dir.join("github.toml"), CFG).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let m = Github::with(
            palette_core::modes::meta(ID, "pr", "GitHub", ""),
            dir.join("github.toml"),
            dir.join("cache/github.json"),
            Box::new(Fake(log.clone())),
            Box::new(move || now),
        );
        (m, log)
    }

    fn drain(rx: &Receiver<palette_core::modes::Answer>) -> Vec<PluginMsg> {
        let mut out = Vec::new();
        while let Ok(a) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
            let last = matches!(
                a.msg,
                PluginMsg::Items { more: false, .. }
                    | PluginMsg::Done { .. }
                    | PluginMsg::Error { .. }
                    | PluginMsg::Preview { .. }
            );
            out.push(a.msg);
            if last {
                break;
            }
        }
        out
    }

    fn items(m: &mut Github) -> Vec<Item> {
        let (sink, rx) = Sink::pair(1, ID);
        m.query(&Query::default(), sink);
        match drain(&rx).pop() {
            Some(PluginMsg::Items { items, .. }) => items,
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn rows_flags_and_approve_all() {
        let d = tempfile::tempdir().unwrap();
        let (mut m, log) = mode(d.path(), 1_000_000);
        let r = items(&mut m);
        let titles: Vec<&str> = r.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "PRs synced just now",
                "Sync now",
                "Approve all 2 PRs ready",
                "#4 PR 4",
                "#3 PR 3",
                "#2 PR 2",
                "#1 PR 1"
            ]
        );
        for i in [&r[0], &r[1], &r[2], &r[3], &r[6]] {
            let a = i.actions.iter().find(|a| a.id == "approve_all").unwrap();
            assert_eq!(a.title, "Approve all ready (2)", "{}", i.title);
            assert_eq!(a.key.as_deref(), Some("alt+a"));
            assert!(a.confirm.as_deref().unwrap().contains("o/a#1 PR 1"));
        }
        let all = &r[2];
        assert_eq!(
            all.confirm.as_deref(),
            Some("Approve 2 PRs: o/a#2 PR 2; o/a#1 PR 1?")
        );
        assert_eq!(r[3].badge.as_ref().unwrap().text, "conflict");
        assert!(r[4].subtitle.as_deref().unwrap().starts_with("★ mine"));
        assert!(
            r[4].actions.iter().all(|a| a.id != "approve"),
            "no approving your own"
        );
        assert_eq!(r[6].badge.as_ref().unwrap().text, "approve");
        assert!(r[6].preview && r[6].url.is_some());
        let n = log.lock().unwrap().len();
        // Second query: fresh cache, no gh call.
        items(&mut m);
        assert_eq!(log.lock().unwrap().len(), n);

        // Preview.
        let (sink, rx) = Sink::pair(2, ID);
        m.preview(&r[3].id, sink);
        match drain(&rx).pop() {
            Some(PluginMsg::Preview { text, .. }) => {
                assert!(text.contains("## #4 PR 4"), "{text}");
                assert!(text.contains("Mergeable: merge conflict"));
                assert!(text.contains("- ✗ lint (failure)"), "{text}");
                assert!(text.contains("Fixes **x**"));
            }
            o => panic!("{o:?}"),
        }

        // Approve all: #2 fails, #1 passes, then a forced sync.
        let (sink, rx) = Sink::pair(3, ID);
        m.action(
            &ActionReq {
                id: 3,
                action: "default".into(),
                item: Some("github:approve_all".into()),
                ..Default::default()
            },
            sink,
        );
        let msgs = drain(&rx);
        match msgs.last() {
            Some(PluginMsg::Error { message, .. }) => {
                assert_eq!(message, "Approved 1 PR, 1 failed: o/a#2: gh: no permission")
            }
            o => panic!("{o:?}"),
        }
        let l = log.lock().unwrap();
        assert!(l.contains(&"pr review 2 --repo o/a --approve".to_string()));
        assert!(l.contains(&"pr review 1 --repo o/a --approve".to_string()));
        assert!(
            l.last().unwrap().starts_with("pr list"),
            "force-synced after"
        );
    }

    #[test]
    fn enter_opens_and_setup_without_config() {
        let d = tempfile::tempdir().unwrap();
        let (mut m, _) = mode(d.path(), 1_000_000);
        let r = items(&mut m);
        let (sink, rx) = Sink::pair(4, ID);
        m.action(
            &ActionReq {
                id: 4,
                action: "default".into(),
                item: Some(r[6].id.clone()),
                ..Default::default()
            },
            sink,
        );
        let msgs = drain(&rx);
        assert!(msgs.iter().any(|m| matches!(m, PluginMsg::Effect { effect: Effect::OpenUrl { url }, .. } if url == "https://github.com/o/a/pull/1")));
        std::fs::remove_file(d.path().join("github.toml")).unwrap();
        let r = items(&mut m);
        assert_eq!(r[0].id, "github:setup");
        assert_eq!(r[0].copy.as_deref(), Some(EXAMPLE));
    }

    #[test]
    fn force_watch_offers_prs_that_are_not_ready() {
        let d = tempfile::tempdir().unwrap();
        let (mut m, _) = mode(d.path(), 1_000_000);
        std::fs::write(
            d.path().join("github.toml"),
            CFG.replace("approve = true", "force = true"),
        )
        .unwrap();
        let r = items(&mut m);
        let all = r.iter().find(|i| i.id == "github:approve_all").unwrap();
        // #4 has a conflict and a failing check, #3 is mine (authored): never.
        assert_eq!(all.title, "Approve all 3 PRs ready");
        assert!(all.confirm.as_deref().unwrap().contains("o/a#4 PR 4"));
        let p4 = r.iter().find(|i| i.title == "#4 PR 4").unwrap();
        let b = p4.badge.as_ref().unwrap();
        assert_eq!((b.text.as_str(), b.tone), ("force approve", Tone::Warn));
        assert!(p4.actions.iter().any(|a| a.id == "approve"));
        let p3 = r.iter().find(|i| i.title == "#3 PR 3").unwrap();
        assert!(p3.actions.iter().all(|a| a.id != "approve"));
    }

    #[test]
    fn hint_when_no_watch_approves() {
        let d = tempfile::tempdir().unwrap();
        let (mut m, _) = mode(d.path(), 1_000_000);
        let t = std::fs::read_to_string(d.path().join("github.toml")).unwrap();
        std::fs::write(
            d.path().join("github.toml"),
            t.replace("approve = true", ""),
        )
        .unwrap();
        let r = items(&mut m);
        let h = r.iter().find(|i| i.id == "github:approve_hint").unwrap();
        assert!(h.subtitle.as_deref().unwrap().contains("approve = true"));
        assert!(r.iter().all(|i| i.id != "github:approve_all"));
    }

    #[test]
    fn age_words() {
        assert_eq!(age(0, 59_000), "just now");
        assert_eq!(age(0, 12 * 60_000), "12 min ago");
        assert_eq!(age(0, 125 * 60_000), "2h 5m ago");
        assert_eq!(age(0, 3 * 1440 * 60_000), "3 days ago");
    }
}
