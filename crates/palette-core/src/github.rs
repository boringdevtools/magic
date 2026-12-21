//! GitHub pull-request watch, shared by the palette mode `github` (`>pr`, palette-base) and
//! `magic palette github status|open` (magic). Everything goes through the `gh` CLI (its own
//! sign-in; no token of ours).
//!
//! Config `$XDG_CONFIG_HOME/magic/github.toml` ([`Config`]): `[[watch]]` entries, each a set of
//! repos plus filters. Cache `$XDG_CACHE_HOME/magic/palette/github.json` ([`Cache`], 0600,
//! atomic): the open PRs per (repo, state) as `gh pr list` returned them, so a config edit that
//! only changes filters needs no call. `gh` runs at most once per [`SYNC_AFTER_MS`] across every
//! process (attempt time in the cache, plus a lock file while a sync runs), unless forced.
//! Pure: config parse/validate, [`parse_pr_list`], [`status`], [`view`], [`approvable`].

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const CONFIG_NAME: &str = "github.toml";
pub const CACHE_NAME: &str = "github.json";
/// A sync younger than this is reused (palette and status bar alike).
pub const SYNC_AFTER_MS: u64 = 5 * 60 * 1000;
/// `gh api user` is asked again after this long.
pub const ME_TTL_MS: u64 = 24 * 3600 * 1000;
/// A lock file older than this belongs to a sync that died.
const LOCK_STALE_MS: u64 = 120_000;
const GH_TIMEOUT: Duration = Duration::from_secs(45);
/// Bodies are cut to this many chars in the cache.
const BODY_MAX: usize = 4000;
/// What `gh pr list --json` is asked for.
pub const PR_FIELDS: &str = "number,title,url,author,assignees,labels,isDraft,mergeable,\
mergeStateStatus,reviewDecision,statusCheckRollup,body,updatedAt,headRefName,latestReviews";

/// `<xdg config>/magic/github.toml`; `palette_config` = `Paths::config` (`…/magic/palette`).
pub fn config_path(palette_config: &Path) -> PathBuf {
    palette_config
        .parent()
        .unwrap_or(palette_config)
        .join(CONFIG_NAME)
}

/// `<xdg cache>/magic/palette/github.json`; `palette_cache` = `Paths::cache`.
pub fn cache_path(palette_cache: &Path) -> PathBuf {
    palette_cache.join(CACHE_NAME)
}

// ---- config ----

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Your login; unset = `gh api user --jq .login`, cached for a day.
    #[serde(default)]
    pub me: Option<String>,
    /// Desktop notification for new approvable PRs (`status --notify`); default on.
    #[serde(default)]
    pub notify: Option<bool>,
    #[serde(default)]
    pub watch: Vec<Watch>,
}

impl Config {
    pub fn notify_on(&self) -> bool {
        self.notify.unwrap_or(true)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    /// Section title.
    pub name: String,
    /// `owner/name`.
    pub repos: Vec<String>,
    /// All must be on the PR (case-insensitive); empty = any.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Only these authors (empty = anyone).
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub exclude_authors: Vec<String>,
    /// `false` hides drafts.
    #[serde(default = "yes")]
    pub draft: bool,
    /// `open` (default), `closed`, `merged` or `all`.
    #[serde(default = "open")]
    pub state: String,
    /// PRs of this watch take part in "approve all".
    #[serde(default)]
    pub approve: bool,
    /// Approve every PR of this watch whatever its state: draft, conflict, unknown mergeable,
    /// failing or pending checks, changes requested and being an assignee are ignored. Only your
    /// own PRs (GitHub refuses those) and ones you approved already are left out. Implies
    /// `approve`.
    #[serde(default)]
    pub force: bool,
}

impl Watch {
    /// Takes part in "approve all" (`approve` or `force`).
    pub fn approves(&self) -> bool {
        self.approve || self.force
    }
}

fn yes() -> bool {
    true
}

fn open() -> String {
    "open".into()
}

fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// A login as `gh` prints it; bots are `app/<name>` (also `name[bot]`).
fn author_ok(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b'[' | b']')
        })
}

/// `owner/name` with GitHub's characters.
pub fn repo_ok(r: &str) -> bool {
    matches!(r.split_once('/'), Some((o, n)) if name_ok(o) && name_ok(n) && !n.contains('/'))
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        c.validate()?;
        Ok(c)
    }

    fn validate(&self) -> Result<(), String> {
        if let Some(me) = &self.me
            && !name_ok(me)
        {
            return Err(format!("me: bad login {me:?}"));
        }
        let mut seen = Vec::new();
        for w in &self.watch {
            let at = format!("watch {:?}", w.name);
            if w.name.trim().is_empty() {
                return Err("watch: name must not be empty".into());
            }
            if seen.contains(&&w.name) {
                return Err(format!("{at}: name used twice"));
            }
            seen.push(&w.name);
            if w.repos.is_empty() {
                return Err(format!("{at}: repos is empty"));
            }
            if let Some(r) = w.repos.iter().find(|r| !repo_ok(r)) {
                return Err(format!("{at}: bad repo {r:?} (want owner/name)"));
            }
            if !["open", "closed", "merged", "all"].contains(&w.state.as_str()) {
                return Err(format!("{at}: state must be open, closed, merged or all"));
            }
            if let Some(l) = w.labels.iter().find(|l| l.trim().is_empty()) {
                return Err(format!("{at}: bad label {l:?}"));
            }
            if let Some(a) = w
                .authors
                .iter()
                .chain(&w.exclude_authors)
                .find(|a| !author_ok(a))
            {
                return Err(format!("{at}: bad author {a:?}"));
            }
        }
        Ok(())
    }

    /// The `gh pr list` calls: one per (repo, state), with the labels every watch on it needs.
    pub fn calls(&self) -> Vec<Call> {
        let mut by: BTreeMap<(String, String), Option<Vec<String>>> = BTreeMap::new();
        for w in &self.watch {
            for r in &w.repos {
                let mine: Vec<String> = w.labels.iter().map(|l| l.to_lowercase()).collect();
                by.entry((r.clone(), w.state.clone()))
                    .and_modify(|common| {
                        if let Some(c) = common {
                            c.retain(|l| mine.contains(l));
                        }
                    })
                    .or_insert(Some(mine));
            }
        }
        by.into_iter()
            .map(|((repo, state), labels)| Call {
                repo,
                state,
                labels: labels.unwrap_or_default(),
            })
            .collect()
    }

    /// Changes whenever [`Config::calls`] would (a cache of other calls is stale).
    pub fn sig(&self) -> String {
        self.calls()
            .iter()
            .map(|c| format!("{}|{}|{}", c.repo, c.state, c.labels.join(",")))
            .collect::<Vec<_>>()
            .join(";")
    }
}

/// `Ok(None)` when the file does not exist.
pub fn load_config(path: &Path) -> Result<Option<Config>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Config::parse(&t)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// One `gh pr list` call.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub repo: String,
    pub state: String,
    pub labels: Vec<String>,
}

impl Call {
    pub fn argv(&self) -> Vec<String> {
        let mut a: Vec<String> = ["pr", "list", "--repo", &self.repo, "--state", &self.state]
            .map(String::from)
            .to_vec();
        for l in &self.labels {
            a.push("--label".into());
            a.push(l.clone());
        }
        a.extend(["--limit", "100", "--json", PR_FIELDS].map(String::from));
        a
    }
}

// ---- pull requests ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Success,
    Skipped,
    Pending,
    Failure,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Pr {
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub author: String,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    pub draft: bool,
    /// `MERGEABLE`, `CONFLICTING` or `UNKNOWN` (GitHub still computing).
    pub mergeable: String,
    pub merge_state: String,
    /// `APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED` or empty.
    pub review_decision: String,
    pub checks: Vec<Check>,
    pub body: String,
    pub updated_at: String,
    pub head: String,
    /// Logins whose latest review is an approval.
    pub approvers: Vec<String>,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn logins(v: &Value, k: &str) -> Vec<String> {
    v.get(k)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|x| s(x, "login"))
        .filter(|l| !l.is_empty())
        .collect()
}

/// A `statusCheckRollup` entry: a CheckRun (`status`, `conclusion`) or a StatusContext (`state`).
pub fn check_of(v: &Value) -> Check {
    let name = [s(v, "name"), s(v, "context")]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or_else(|| "check".into());
    let state = if v.get("state").and_then(Value::as_str).is_some() {
        match s(v, "state").as_str() {
            "SUCCESS" => CheckState::Success,
            "PENDING" | "EXPECTED" => CheckState::Pending,
            _ => CheckState::Failure,
        }
    } else if s(v, "status") != "COMPLETED" {
        CheckState::Pending
    } else {
        match s(v, "conclusion").as_str() {
            "SUCCESS" | "NEUTRAL" => CheckState::Success,
            "SKIPPED" => CheckState::Skipped,
            _ => CheckState::Failure,
        }
    };
    Check { name, state }
}

fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

/// `gh pr list --json PR_FIELDS` output for `repo`.
pub fn parse_pr_list(repo: &str, json: &str) -> Result<Vec<Pr>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("gh answered no JSON: {e}"))?;
    let arr = v.as_array().ok_or("gh answered no list")?;
    Ok(arr
        .iter()
        .map(|p| Pr {
            repo: repo.to_string(),
            number: p.get("number").and_then(Value::as_u64).unwrap_or(0),
            title: s(p, "title"),
            url: s(p, "url"),
            author: p.get("author").map(|a| s(a, "login")).unwrap_or_default(),
            assignees: logins(p, "assignees"),
            labels: p
                .get("labels")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|l| s(l, "name"))
                .collect(),
            draft: p.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
            mergeable: s(p, "mergeable"),
            merge_state: s(p, "mergeStateStatus"),
            review_decision: s(p, "reviewDecision"),
            checks: p
                .get("statusCheckRollup")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(check_of)
                .collect(),
            body: cut(&s(p, "body"), BODY_MAX),
            updated_at: s(p, "updatedAt"),
            head: s(p, "headRefName"),
            approvers: p
                .get("latestReviews")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|r| s(r, "state") == "APPROVED")
                .filter_map(|r| r.get("author").map(|a| s(a, "login")))
                .collect(),
        })
        .filter(|p| p.number > 0)
        .collect())
}

/// What a PR's flags mean. Ready = not draft, `mergeable` MERGEABLE, every check success or
/// skipped (none counts), no CHANGES_REQUESTED. REVIEW_REQUIRED does not block: that is what an
/// approval settles.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub ready: bool,
    pub conflict: bool,
    /// Why it is not ready (empty when ready).
    pub reasons: Vec<String>,
    /// I authored it or am an assignee.
    pub mine: bool,
    /// I authored it (GitHub refuses to let you approve your own PR).
    pub authored: bool,
    pub approved_by_me: bool,
    pub passed: usize,
    pub pending: usize,
    pub failed: usize,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

pub fn status(pr: &Pr, me: Option<&str>) -> Status {
    let count = |f: fn(CheckState) -> bool| pr.checks.iter().filter(|c| f(c.state)).count();
    let passed = count(|s| matches!(s, CheckState::Success | CheckState::Skipped));
    let pending = count(|s| s == CheckState::Pending);
    let failed = count(|s| s == CheckState::Failure);
    let conflict = pr.mergeable == "CONFLICTING";
    let mut reasons = Vec::new();
    if pr.draft {
        reasons.push("draft".to_string());
    }
    match pr.mergeable.as_str() {
        "MERGEABLE" => {}
        "CONFLICTING" => reasons.push("merge conflict".into()),
        _ => reasons.push("mergeable unknown".into()),
    }
    if failed > 0 {
        reasons.push(format!("{failed} failing"));
    }
    if pending > 0 {
        reasons.push(format!("{pending} pending"));
    }
    if pr.review_decision == "CHANGES_REQUESTED" {
        reasons.push("changes requested".into());
    }
    let authored = me.is_some_and(|me| same(&pr.author, me));
    let mine = authored || me.is_some_and(|me| pr.assignees.iter().any(|a| same(a, me)));
    Status {
        ready: reasons.is_empty(),
        conflict,
        reasons,
        mine,
        authored,
        approved_by_me: me.is_some_and(|me| pr.approvers.iter().any(|a| same(a, me))),
        passed,
        pending,
        failed,
    }
}

/// Whether `pr` belongs to `w` (labels, authors, drafts; repo and state come from the call).
pub fn matches(w: &Watch, pr: &Pr) -> bool {
    w.repos.iter().any(|r| same(r, &pr.repo))
        && w.labels
            .iter()
            .all(|l| pr.labels.iter().any(|p| same(p, l)))
        && (w.authors.is_empty() || w.authors.iter().any(|a| same(a, &pr.author)))
        && !w.exclude_authors.iter().any(|a| same(a, &pr.author))
        && (w.draft || !pr.draft)
}

/// Whether "approve all" takes it. A `force` watch skips the ready, conflict and assignee rules.
pub fn eligible(w: &Watch, st: &Status) -> bool {
    if st.authored || st.approved_by_me {
        return false;
    }
    if w.force {
        return true;
    }
    w.approve && st.ready && !st.conflict && !st.mine
}

// ---- cache ----

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RepoPrs {
    pub repo: String,
    pub state: String,
    pub prs: Vec<Pr>,
    /// When these PRs were fetched.
    pub fetched_at: u64,
    /// The last call failed (the PRs are the last good ones).
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Cache {
    pub v: u32,
    /// Newest successful fetch.
    pub fetched_at: u64,
    /// Last sync, answered or not: the next waits [`SYNC_AFTER_MS`] from it.
    pub attempted_at: u64,
    /// [`Config::sig`] of the sync.
    pub sig: String,
    pub me: Option<String>,
    pub me_at: u64,
    pub repos: Vec<RepoPrs>,
}

pub fn read_cache(path: &Path) -> Option<Cache> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Unique `create_new` 0600 temp file + rename.
pub fn write_cache(path: &Path, c: &Cache) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_vec(c).map_err(std::io::Error::other)?;
    let n = N.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{n}.tmp", std::process::id()));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let r = o
        .open(&tmp)
        .and_then(|mut f| f.write_all(&text).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// No cache, an old attempt, or one made for other calls.
pub fn needs_sync(cfg: &Config, cache: Option<&Cache>, now: u64) -> bool {
    cache.is_none_or(|c| now.saturating_sub(c.attempted_at) >= SYNC_AFTER_MS || c.sig != cfg.sig())
}

/// Runs `gh` (tests: a fake).
pub trait Gh {
    fn run(&self, args: &[String]) -> Result<String, String>;
}

/// The `gh` on PATH with a timeout; stderr's last line is the error.
pub struct GhCli;

impl Gh for GhCli {
    fn run(&self, args: &[String]) -> Result<String, String> {
        let mut child = Command::new("gh")
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => {
                    "gh is not installed (https://cli.github.com), then run `gh auth login`"
                        .to_string()
                }
                _ => format!("cannot run gh: {e}"),
            })?;
        let slurp = |r: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut b = Vec::new();
                if let Some(mut r) = r {
                    let _ = r.read_to_end(&mut b);
                }
                String::from_utf8_lossy(&b).into_owned()
            })
        };
        let so = slurp(
            child
                .stdout
                .take()
                .map(|r| Box::new(r) as Box<dyn Read + Send>),
        );
        let se = slurp(
            child
                .stderr
                .take()
                .map(|r| Box::new(r) as Box<dyn Read + Send>),
        );
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if start.elapsed() > GH_TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("gh timed out after {}s", GH_TIMEOUT.as_secs()));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => return Err(format!("gh: {e}")),
            }
        };
        let out = so.join().unwrap_or_default();
        let err = se.join().unwrap_or_default();
        if status.success() {
            Ok(out)
        } else {
            let last = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim();
            Err(if last.is_empty() {
                format!("gh exited with {status}")
            } else {
                format!("gh: {last}")
            })
        }
    }
}

/// One sync: every call, keeping a failed call's last good PRs; `me` from the config, the cache
/// (younger than [`ME_TTL_MS`]) or `gh api user`.
pub fn sync(cfg: &Config, gh: &dyn Gh, prev: Option<&Cache>, now: u64) -> Cache {
    let (me, me_at) = match (&cfg.me, prev) {
        (Some(m), _) => (Some(m.clone()), now),
        (None, Some(p)) if p.me.is_some() && now.saturating_sub(p.me_at) < ME_TTL_MS => {
            (p.me.clone(), p.me_at)
        }
        (None, _) => {
            let args = ["api", "user", "--jq", ".login"].map(String::from);
            match gh.run(&args) {
                Ok(l) if name_ok(l.trim()) => (Some(l.trim().to_string()), now),
                _ => (prev.and_then(|p| p.me.clone()), prev.map_or(0, |p| p.me_at)),
            }
        }
    };
    let repos: Vec<RepoPrs> = cfg
        .calls()
        .into_iter()
        .map(|c| {
            let old = prev.and_then(|p| {
                p.repos
                    .iter()
                    .find(|r| r.repo == c.repo && r.state == c.state)
            });
            match gh.run(&c.argv()).and_then(|o| parse_pr_list(&c.repo, &o)) {
                Ok(prs) => RepoPrs {
                    repo: c.repo,
                    state: c.state,
                    prs,
                    fetched_at: now,
                    error: None,
                },
                Err(e) => RepoPrs {
                    prs: old.map(|o| o.prs.clone()).unwrap_or_default(),
                    fetched_at: old.map_or(0, |o| o.fetched_at),
                    repo: c.repo,
                    state: c.state,
                    error: Some(e),
                },
            }
        })
        .collect();
    let fetched_at = repos
        .iter()
        .filter(|r| r.error.is_none())
        .map(|_| now)
        .max()
        .unwrap_or_else(|| prev.map_or(0, |p| p.fetched_at));
    Cache {
        v: 1,
        fetched_at,
        attempted_at: now,
        sig: cfg.sig(),
        me,
        me_at,
        repos,
    }
}

/// Why [`sync_shared`] returned no fresh cache.
#[derive(Debug, Clone, PartialEq)]
pub enum Skip {
    /// Another process is syncing right now.
    Busy,
    Io(String),
}

fn mtime_age_ms(p: &Path) -> Option<u64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(m.elapsed().map_or(0, |d| d.as_millis() as u64))
}

struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn lock(cache: &Path) -> Result<Lock, Skip> {
    let p = cache.with_extension("lock");
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Skip::Io(e.to_string()))?;
    }
    for _ in 0..2 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
        {
            Ok(mut f) => {
                let _ = writeln!(f, "{}", std::process::id());
                return Ok(Lock(p));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if mtime_age_ms(&p).is_some_and(|a| a < LOCK_STALE_MS) {
                    return Err(Skip::Busy);
                }
                let _ = std::fs::remove_file(&p);
            }
            Err(e) => return Err(Skip::Io(e.to_string())),
        }
    }
    Err(Skip::Busy)
}

/// Sync under the cross-process lock and store the result. Without `force`, a cache another
/// process made fresh meanwhile is returned as it is (no `gh` call).
pub fn sync_shared(
    cfg: &Config,
    gh: &dyn Gh,
    cache_file: &Path,
    now: u64,
    force: bool,
) -> Result<Cache, Skip> {
    let _lock = lock(cache_file)?;
    let prev = read_cache(cache_file);
    if !force && !needs_sync(cfg, prev.as_ref(), now) {
        return Ok(prev.expect("needs_sync is true without a cache"));
    }
    let c = sync(cfg, gh, prev.as_ref(), now);
    write_cache(cache_file, &c).map_err(|e| Skip::Io(format!("{}: {e}", cache_file.display())))?;
    Ok(c)
}

/// `gh pr review <n> --repo R --approve`.
pub fn approve(gh: &dyn Gh, repo: &str, number: u64) -> Result<(), String> {
    let args = [
        "pr".to_string(),
        "review".into(),
        number.to_string(),
        "--repo".into(),
        repo.into(),
        "--approve".into(),
    ];
    gh.run(&args).map(|_| ())
}

// ---- view ----

/// One PR in one watch.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub pr: Pr,
    pub status: Status,
    /// Taken by "approve all".
    pub eligible: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WatchView {
    pub name: String,
    pub approve: bool,
    /// Newest update first.
    pub entries: Vec<Entry>,
    /// Failed calls of this watch's repos (`repo: error`).
    pub errors: Vec<String>,
}

/// The cache seen through the config. Without a known `me`, nothing is eligible (it could be
/// your own PR).
pub fn view(cfg: &Config, cache: &Cache) -> Vec<WatchView> {
    let me = cfg.me.as_deref().or(cache.me.as_deref());
    cfg.watch
        .iter()
        .map(|w| {
            let mut entries: Vec<Entry> = cache
                .repos
                .iter()
                .filter(|r| r.state == w.state && w.repos.iter().any(|x| same(x, &r.repo)))
                .flat_map(|r| &r.prs)
                .filter(|p| matches(w, p))
                .map(|p| {
                    let st = status(p, me);
                    Entry {
                        eligible: me.is_some() && eligible(w, &st),
                        pr: p.clone(),
                        status: st,
                    }
                })
                .collect();
            entries.sort_by(|a, b| b.pr.updated_at.cmp(&a.pr.updated_at));
            let errors = cache
                .repos
                .iter()
                .filter(|r| r.state == w.state && w.repos.iter().any(|x| same(x, &r.repo)))
                .filter_map(|r| r.error.as_ref().map(|e| format!("{}: {e}", r.repo)))
                .collect();
            WatchView {
                name: w.name.clone(),
                approve: w.approves(),
                entries,
                errors,
            }
        })
        .collect()
}

/// Every eligible PR once (the first watch naming it), with that watch's name.
pub fn approvable(views: &[WatchView]) -> Vec<(String, Pr)> {
    let mut out: Vec<(String, Pr)> = Vec::new();
    for v in views {
        for e in v.entries.iter().filter(|e| e.eligible) {
            if !out
                .iter()
                .any(|(_, p)| p.repo == e.pr.repo && p.number == e.pr.number)
            {
                out.push((v.name.clone(), e.pr.clone()));
            }
        }
    }
    out
}

/// `<cache dir>/github-notified.json`: keys of the PRs already notified while eligible.
pub fn notified_path(cache_file: &Path) -> PathBuf {
    cache_file.with_file_name("github-notified.json")
}

/// `repo#n@updatedAt`: a new push (new `updatedAt`) notifies again.
fn notify_key(p: &Pr) -> String {
    format!("{}@{}", pr_ref(p), p.updated_at)
}

/// The eligible PRs not notified yet; the stored set becomes the current eligible set (a PR that
/// leaves and re-enters notifies again). Best effort on the file.
pub fn take_unnotified(file: &Path, eligible: &[Pr]) -> Vec<Pr> {
    let old: Vec<String> = std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let now: Vec<String> = eligible.iter().map(notify_key).collect();
    if old != now
        && let Ok(t) = serde_json::to_string(&now)
    {
        if let Some(d) = file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(file, t);
    }
    eligible
        .iter()
        .filter(|p| !old.contains(&notify_key(p)))
        .cloned()
        .collect()
}

/// Title and body (up to 5 `repo#n title` lines) of the notification.
pub fn notify_text(new: &[Pr]) -> (String, String) {
    let title = format!("{} ready to approve", n_prs(new.len()));
    let mut lines: Vec<String> = new
        .iter()
        .take(5)
        .map(|p| format!("{} {}", pr_ref(p), p.title))
        .collect();
    if new.len() > 5 {
        lines.push(format!("… and {} more", new.len() - 5));
    }
    (title, lines.join("\n"))
}

/// argv of the notifier for `os` (empty = none).
pub fn notify_argv(os: &str, title: &str, body: &str) -> Vec<String> {
    match os {
        "macos" | "windows" => crate::fx::notify::notify_argv(os, title, body),
        // critical: the notification stays until dismissed (mako, dunst, GNOME), so a PR to
        // approve is not missed while away from the screen.
        _ => [
            "notify-send",
            "-u",
            "critical",
            "-a",
            "magic",
            "-i",
            "github",
            title,
            body,
        ]
        .map(String::from)
        .to_vec(),
    }
}

/// Runs the notifier with every stream closed; absent or failing = silent. Returns whether it ran.
pub fn send_notification(argv: &[String]) -> bool {
    let Some((prog, args)) = argv.split_first() else {
        return false;
    };
    std::process::Command::new(prog)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// `owner/a#12`.
pub fn pr_ref(p: &Pr) -> String {
    format!("{}#{}", p.repo, p.number)
}

/// `{n} PR(s)`.
pub fn n_prs(n: usize) -> String {
    format!("{n} PR{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const CFG: &str = r#"
        [[watch]]
        name = "review"
        repos = ["o/a", "o/b"]
        labels = ["ready-for-review"]
        approve = true

        [[watch]]
        name = "mine"
        repos = ["o/a"]
        authors = ["me"]
    "#;

    pub fn pr_json(n: u64, extra: &str) -> String {
        format!(
            r#"{{"number":{n},"title":"PR {n}","url":"https://github.com/o/a/pull/{n}",
            "author":{{"login":"bob"}},"assignees":[],"labels":[{{"name":"ready-for-review"}}],
            "isDraft":false,"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN",
            "reviewDecision":"REVIEW_REQUIRED","statusCheckRollup":[
            {{"__typename":"CheckRun","name":"test","status":"COMPLETED","conclusion":"SUCCESS"}}],
            "body":"b","updatedAt":"2026-12-0{n}T00:00:00Z","headRefName":"f{n}",
            "latestReviews":[]{extra}}}"#
        )
    }

    #[test]
    fn config_parses_validates_and_batches_calls() {
        let c = Config::parse(CFG).unwrap();
        assert_eq!(c.watch[0].state, "open");
        assert!(
            Config::parse("[[watch]]\nname=\"d\"\nrepos=[\"o/a\"]\nauthors=[\"app/renovate\"]")
                .is_ok()
        );
        assert!(c.watch[1].draft && !c.watch[1].approve);
        let calls = c.calls();
        assert_eq!(calls.len(), 2, "one call per repo");
        // o/a is shared by a labelled and an unlabelled watch: no server-side label filter.
        assert_eq!(calls[0].repo, "o/a");
        assert!(calls[0].labels.is_empty());
        assert_eq!(calls[1].labels, ["ready-for-review"]);
        let argv = calls[1].argv().join(" ");
        assert!(argv.starts_with(
            "pr list --repo o/b --state open --label ready-for-review --limit 100 --json number,"
        ));
        for bad in [
            "[[watch]]\nname=\"x\"\nrepos=[\"nope\"]",
            "[[watch]]\nname=\"x\"\nrepos=[]",
            "[[watch]]\nname=\"x\"\nrepos=[\"o/a\"]\nstate=\"weird\"",
            "[[watch]]\nname=\"x\"\nrepos=[\"o/a\"]\n[[watch]]\nname=\"x\"\nrepos=[\"o/b\"]",
            "[[watch]]\nname=\"x\"\nrepos=[\"o/a\"]\ncolour=1",
            "[[watch]]\nname=\"x\"\nrepos=[\"o/a\"]\nauthors=[\"a b\"]",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn checks_from_check_runs_and_status_contexts() {
        let c = |j: &str| check_of(&serde_json::from_str(j).unwrap()).state;
        assert_eq!(
            c(r#"{"name":"a","status":"IN_PROGRESS","conclusion":""}"#),
            CheckState::Pending
        );
        assert_eq!(
            c(r#"{"name":"a","status":"COMPLETED","conclusion":"SKIPPED"}"#),
            CheckState::Skipped
        );
        assert_eq!(
            c(r#"{"name":"a","status":"COMPLETED","conclusion":"FAILURE"}"#),
            CheckState::Failure
        );
        assert_eq!(
            c(r#"{"context":"ci/x","state":"PENDING"}"#),
            CheckState::Pending
        );
        assert_eq!(
            c(r#"{"context":"ci/x","state":"SUCCESS"}"#),
            CheckState::Success
        );
        assert_eq!(
            check_of(&serde_json::json!({"context":"ci/x","state":"ERROR"})).name,
            "ci/x"
        );
    }

    #[test]
    fn status_ready_conflict_mine_approved() {
        let p = |extra: &str| {
            parse_pr_list("o/a", &format!("[{}]", pr_json(1, extra)))
                .unwrap()
                .remove(0)
        };
        let st = status(&p(""), Some("me"));
        assert!(st.ready && !st.mine && !st.approved_by_me && !st.conflict);
        let mut c = p("");
        c.mergeable = "CONFLICTING".into();
        let st = status(&c, Some("me"));
        assert!(st.conflict && !st.ready);
        assert_eq!(st.reasons, ["merge conflict"]);
        let mut u = p("");
        u.mergeable = "UNKNOWN".into();
        u.draft = true;
        u.checks[0].state = CheckState::Pending;
        let st = status(&u, None);
        assert_eq!(st.reasons, ["draft", "mergeable unknown", "1 pending"]);
        assert!(!st.conflict);
        let mut m = p(r#","x":1"#);
        m.assignees = vec!["ME".into()];
        m.approvers = vec!["me".into()];
        let st = status(&m, Some("me"));
        assert!(st.mine && st.approved_by_me);
        let a = parse_pr_list(
            "o/a",
            &format!("[{}]", pr_json(2, "").replace(r#""latestReviews":[]"#,
                r#""latestReviews":[{"author":{"login":"me"},"state":"APPROVED"},{"author":{"login":"x"},"state":"COMMENTED"}]"#)),
        )
        .unwrap();
        assert_eq!(a[0].approvers, ["me"]);
        let mut cr = p("");
        cr.review_decision = "CHANGES_REQUESTED".into();
        assert!(!status(&cr, None).ready);
    }

    struct Fake {
        calls: RefCell<Vec<String>>,
        fail: Option<&'static str>,
    }

    impl Gh for Fake {
        fn run(&self, args: &[String]) -> Result<String, String> {
            let line = args.join(" ");
            self.calls.borrow_mut().push(line.clone());
            if let Some(f) = self.fail
                && line.contains(f)
            {
                return Err("gh: boom".into());
            }
            Ok(if line.starts_with("api user") {
                "me\n".into()
            } else if line.contains("--repo o/a") {
                let mine = pr_json(3, "").replace(r#""login":"bob""#, r#""login":"me""#);
                let draft = pr_json(4, "").replace(r#""isDraft":false"#, r#""isDraft":true"#);
                let bare = pr_json(5, "").replace(r#"[{"name":"ready-for-review"}]"#, "[]");
                format!("[{},{mine},{draft},{bare}]", pr_json(1, ""))
            } else if line.contains("--repo o/b") {
                format!("[{}]", pr_json(2, "").replace("MERGEABLE", "CONFLICTING"))
            } else {
                String::new()
            })
        }
    }

    #[test]
    fn sync_view_and_approvable() {
        let cfg = Config::parse(CFG).unwrap();
        let gh = Fake {
            calls: RefCell::new(vec![]),
            fail: None,
        };
        let c = sync(&cfg, &gh, None, 1000);
        assert_eq!(gh.calls.borrow().len(), 3, "user + one per repo");
        assert_eq!(c.me.as_deref(), Some("me"));
        let v = view(&cfg, &c);
        let nums = |w: &WatchView| w.entries.iter().map(|e| e.pr.number).collect::<Vec<_>>();
        // review: labelled ones in o/a and o/b, newest first; #5 lacks the label.
        assert_eq!(nums(&v[0]), [4, 3, 2, 1]);
        assert_eq!(nums(&v[1]), [3]);
        let ok: Vec<u64> = approvable(&v).iter().map(|(_, p)| p.number).collect();
        // #4 draft, #3 mine, #2 conflict.
        assert_eq!(ok, [1]);
        // me cached: the next sync skips `gh api user`.
        let c2 = sync(&cfg, &gh, Some(&c), 2000);
        assert_eq!(gh.calls.borrow().len(), 5);
        assert_eq!(c2.me_at, 1000);
        // A failing repo keeps its last PRs and says why.
        let bad = Fake {
            calls: RefCell::new(vec![]),
            fail: Some("o/b"),
        };
        let c3 = sync(&cfg, &bad, Some(&c2), 3000);
        let v3 = view(&cfg, &c3);
        assert_eq!(v3[0].entries.len(), 4);
        assert_eq!(v3[0].errors, ["o/b: gh: boom"]);
        // Unknown me: nothing eligible.
        let mut c4 = c3.clone();
        c4.me = None;
        assert!(approvable(&view(&cfg, &c4)).is_empty());
    }

    #[test]
    fn force_watch_approves_whatever_the_state() {
        let forced = CFG.replace("approve = true", "force = true");
        let cfg = Config::parse(&forced).unwrap();
        assert!(cfg.watch[0].force && !cfg.watch[0].approve && cfg.watch[0].approves());
        let gh = Fake {
            calls: RefCell::new(vec![]),
            fail: None,
        };
        let mut c = sync(&cfg, &gh, None, 1000);
        // #1 also fails CI and has me as an assignee.
        let p1 = &mut c.repos.iter_mut().find(|r| r.repo == "o/a").unwrap().prs[0];
        assert_eq!(p1.number, 1);
        p1.checks[0].state = CheckState::Failure;
        p1.assignees = vec!["me".into()];
        let v = view(&cfg, &c);
        assert!(v[0].approve);
        let ok: Vec<u64> = approvable(&v).iter().map(|(_, p)| p.number).collect();
        // #4 draft, #2 conflict and #1 failing/assigned are taken; #3 is mine (authored).
        assert_eq!(ok, [4, 2, 1]);
        // Approved by me already: left out.
        let mut c2 = c.clone();
        c2.repos.iter_mut().for_each(|r| {
            r.prs
                .iter_mut()
                .for_each(|p| p.approvers = vec!["me".into()])
        });
        assert!(approvable(&view(&cfg, &c2)).is_empty());
        // The same PRs without force: only the clean one, and #1 now fails.
        let plain = Config::parse(CFG).unwrap();
        assert!(approvable(&view(&plain, &c)).is_empty());
    }

    #[test]
    fn sync_shared_respects_the_window_lock_and_force() {
        let d = tempfile::tempdir().unwrap();
        let f = cache_path(d.path());
        let cfg = Config::parse(CFG).unwrap();
        let gh = Fake {
            calls: RefCell::new(vec![]),
            fail: None,
        };
        sync_shared(&cfg, &gh, &f, 1000, false).unwrap();
        let n = gh.calls.borrow().len();
        sync_shared(&cfg, &gh, &f, 1000 + SYNC_AFTER_MS - 1, false).unwrap();
        assert_eq!(gh.calls.borrow().len(), n, "fresh cache: no gh call");
        sync_shared(&cfg, &gh, &f, 2000, true).unwrap();
        assert!(gh.calls.borrow().len() > n, "force syncs");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _held = lock(&f).unwrap();
        assert_eq!(sync_shared(&cfg, &gh, &f, 9_999_999, true), Err(Skip::Busy));
        // A changed config needs a sync even when fresh.
        let other = Config::parse("[[watch]]\nname=\"x\"\nrepos=[\"o/c\"]").unwrap();
        assert!(needs_sync(&other, read_cache(&f).as_ref(), 2001));
        assert!(!needs_sync(&cfg, read_cache(&f).as_ref(), 2001));
    }

    #[test]
    fn paths_and_words() {
        let p = config_path(Path::new("/x/.config/magic/palette"));
        assert_eq!(p, Path::new("/x/.config/magic/github.toml"));
        assert_eq!(n_prs(1), "1 PR");
        assert_eq!(n_prs(3), "3 PRs");
        assert_eq!(cut("héllo", 2), "hé…");
    }
}
