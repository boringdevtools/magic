//! `ee sync` (feature onepassword): encrypted files as 1Password Documents
//! titled `ee/<name>` in the `op.vault` vault (2.10). Only ciphertext travels;
//! plain files are reported and never uploaded. `.ee_sync.json` keeps, per
//! name, the item id, the remote version and the local sha256 of the last sync.
//!
//! Conflict copies (`<name>-conflict-<time>.age`) are ordinary encrypted files
//! and sync like any other, so every machine sees them until the user resolves
//! (merges and removes) them. Files whose remote item vanished move to
//! `.trash/` in the store; nothing there is replaced or synced.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use super::Ctx;
use super::crypt;
use super::emit::{EeError, Exit};
use super::key::MasterKey;
use super::keycmd::{self, NoPrompt};
use super::op::{Item, OpClient, OpError, OpSettings, RealOp, op_err};
use super::store::{self, FailPoint, Kind};
use super::unlock::{Prompt, TtyPrompt};

/// Sync state file in the store.
pub const STATE_FILE: &str = ".ee_sync.json";
/// Title prefix of synced items.
const TITLE_PREFIX: &str = "ee/";
/// Local files whose remote item disappeared go here.
const TRASH: &str = ".trash";

/// What the last sync saw for one name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    pub id: String,
    pub version: u64,
    /// sha256 (hex) of the local ciphertext; empty = never matches.
    pub sha: String,
}

/// The remote item of one name now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub id: String,
    pub version: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    /// Upload as a new item.
    Create,
    /// `document edit` after a fresh version check.
    Push,
    /// Download, verify, install.
    Pull,
    /// Both sides differ: remote is installed under a conflict name.
    Conflict,
    /// Local deleted: archive the remote item.
    Archive,
    /// Remote deleted: move the local file to `.trash/`.
    Trash,
    /// Gone on both sides: drop the state entry.
    Forget,
}

impl Action {
    fn word(self) -> &'static str {
        match self {
            Action::None => "unchanged",
            Action::Create => "upload",
            Action::Push => "push",
            Action::Pull => "pull",
            Action::Conflict => "conflict",
            Action::Archive => "archive remote",
            Action::Trash => "move to .trash",
            Action::Forget => "forget",
        }
    }
}

/// The table of 2.10. A side that changed wins over a deletion on the other.
pub fn decide(local: Option<&str>, base: Option<&Base>, remote: Option<&Remote>) -> Action {
    let remote_changed = |b: &Base, r: &Remote| r.id != b.id || r.version != b.version;
    match (local, base, remote) {
        (None, None, None) => Action::None,
        (Some(_), None, None) => Action::Create,
        (None, None, Some(_)) => Action::Pull,
        (Some(_), None, Some(_)) => Action::Conflict,
        (None, Some(_), None) => Action::Forget,
        (Some(l), Some(b), None) if l == b.sha => Action::Trash,
        (Some(_), Some(_), None) => Action::Create,
        (None, Some(b), Some(r)) if remote_changed(b, r) => Action::Pull,
        (None, Some(_), Some(_)) => Action::Archive,
        (Some(l), Some(b), Some(r)) => match (l != b.sha, remote_changed(b, r)) {
            (false, false) => Action::None,
            (true, false) => Action::Push,
            (false, true) => Action::Pull,
            (true, true) => Action::Conflict,
        },
    }
}

/// Local files by sync state (`ee op status`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Same sha as the last sync and a remote id on record.
    pub synced: usize,
    /// Not yet pushed: no state entry, or the sha differs.
    pub pending: usize,
    /// Conflict copies (`<name>-conflict-<time>`), counted apart from the rest.
    pub conflicts: usize,
    /// Plain files: never synced.
    pub plain: usize,
}

/// Whether `name` is a copy made by [`conflict_name`]:
/// `<base>-conflict-<digits>` with an optional `-<digits>`.
pub fn is_conflict_name(name: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let Some(i) = name.rfind("-conflict-") else {
        return false;
    };
    let rest = &name[i + "-conflict-".len()..];
    match rest.split_once('-') {
        Some((a, b)) => digits(a) && digits(b),
        None => digits(rest),
    }
}

/// Counts `(name, local sha)` pairs against the sync state.
pub fn count_status(local: &[(String, String)], state: &State) -> Counts {
    let mut c = Counts::default();
    for (name, sha) in local {
        if is_conflict_name(name) {
            c.conflicts += 1;
        } else if state
            .files
            .get(name)
            .is_some_and(|b| !b.id.is_empty() && b.sha == *sha)
        {
            c.synced += 1;
        } else {
            c.pending += 1;
        }
    }
    c
}

/// Counts of the local encrypted files of `ctx` against `.ee_sync.json`.
pub fn local_counts(ctx: &Ctx, vault: &str) -> Result<Counts, EeError> {
    let state = State::load(&ctx.paths.store, vault)?;
    let mut local = Vec::new();
    for e in ctx.entries.iter().filter(|e| e.kind == Kind::Age) {
        let bytes = fs::read(ctx.paths.store.join(age_file(&e.name)))?;
        local.push((e.name.clone(), sha_hex(&bytes)));
    }
    let mut c = count_status(&local, &state);
    c.plain = ctx.entries.iter().filter(|e| e.kind == Kind::Plain).count();
    Ok(c)
}

/// Contents of `.ee_sync.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub vault: String,
    pub files: BTreeMap<String, Base>,
}

impl State {
    pub fn parse(text: &str) -> Result<State, String> {
        let bad = |m: &str| format!("{STATE_FILE}: {m}");
        let v: serde_json::Value = serde_json::from_str(text).map_err(|e| bad(&e.to_string()))?;
        let o = v.as_object().ok_or_else(|| bad("not an object"))?;
        let vault = o
            .get("vault")
            .and_then(|x| x.as_str())
            .ok_or_else(|| bad("vault must be a string"))?
            .to_string();
        let mut files = BTreeMap::new();
        if let Some(f) = o.get("files").filter(|f| !f.is_null()) {
            let f = f
                .as_object()
                .ok_or_else(|| bad("files must be an object"))?;
            for (name, e) in f {
                let str_of = |k: &str| e.get(k).and_then(|x| x.as_str()).map(str::to_string);
                let (Some(id), Some(version), Some(sha)) = (
                    str_of("id"),
                    e.get("version").and_then(|x| x.as_u64()),
                    str_of("sha256"),
                ) else {
                    return Err(bad(&format!("bad entry for {name:?}")));
                };
                files.insert(name.clone(), Base { id, version, sha });
            }
        }
        Ok(State { vault, files })
    }

    pub fn to_json(&self) -> String {
        let files: serde_json::Map<String, serde_json::Value> = self
            .files
            .iter()
            .map(|(n, b)| {
                let e = serde_json::json!({"id": b.id, "version": b.version, "sha256": b.sha});
                (n.clone(), e)
            })
            .collect();
        let v = serde_json::json!({"vault": self.vault, "files": files});
        let mut s = serde_json::to_string_pretty(&v).unwrap_or_default();
        s.push('\n');
        s
    }

    /// Missing or for another vault = empty (every name compares fresh).
    pub(super) fn load(store: &Path, vault: &str) -> Result<State, EeError> {
        let empty = State {
            vault: vault.into(),
            files: BTreeMap::new(),
        };
        match fs::read_to_string(store.join(STATE_FILE)) {
            Ok(t) => {
                let s = State::parse(&t).map_err(|m| EeError::new(Exit::Error, m))?;
                if s.vault == vault {
                    Ok(s)
                } else {
                    eprintln!(
                        "note: last sync used vault {:?}; comparing everything with {vault:?}",
                        s.vault
                    );
                    Ok(empty)
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(empty),
            Err(e) => Err(EeError::from(e)),
        }
    }

    fn save(&self, store: &Path) -> Result<(), EeError> {
        store::write_state(store, STATE_FILE, &self.to_json()).map_err(EeError::from)
    }
}

fn sha_hex(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// One failed name: exit class and message.
struct NameError(Exit, String);

impl From<EeError> for NameError {
    fn from(e: EeError) -> Self {
        NameError(e.code, e.msg)
    }
}

impl From<OpError> for NameError {
    fn from(e: OpError) -> Self {
        NameError(Exit::Error, e.to_string())
    }
}

impl From<io::Error> for NameError {
    fn from(e: io::Error) -> Self {
        NameError(Exit::Error, e.to_string())
    }
}

/// Remote items by name. Titles outside `ee/<valid name>` are ignored; with
/// several items under one title the one the state knows wins, else an error.
fn remote_index(
    items: Vec<Item>,
    state: &State,
) -> (BTreeMap<String, Remote>, BTreeMap<String, String>) {
    let mut by_name: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    for it in items {
        if let Some(n) = it.title.strip_prefix(TITLE_PREFIX)
            && store::valid_name(n)
        {
            by_name.entry(n.to_string()).or_default().push(it);
        }
    }
    let mut ok = BTreeMap::new();
    let mut dup = BTreeMap::new();
    for (name, mut v) in by_name {
        let known = state.files.get(&name).map(|b| b.id.as_str());
        let pick = if v.len() == 1 {
            v.pop()
        } else {
            v.into_iter().find(|i| Some(i.id.as_str()) == known)
        };
        match pick {
            Some(i) => {
                ok.insert(
                    name,
                    Remote {
                        id: i.id,
                        version: i.version,
                    },
                );
            }
            None => {
                let m = format!("several 1Password items titled {TITLE_PREFIX}{name}; keep one");
                dup.insert(name, m);
            }
        }
    }
    (ok, dup)
}

/// What a sync needs from outside: the `op` client and the key list.
struct Env<'a> {
    client: OpClient<'a>,
    unlock: &'a dyn Fn() -> Result<Vec<MasterKey>, EeError>,
    keys: Option<Vec<MasterKey>>,
    now: u64,
    /// Writes the state file; a seam so tests can make the save fail.
    save: &'a dyn Fn(&State, &Path) -> Result<(), EeError>,
}

impl Env<'_> {
    fn keys(&mut self) -> Result<&[MasterKey], EeError> {
        if self.keys.is_none() {
            self.keys = Some((self.unlock)()?);
        }
        Ok(self.keys.as_deref().unwrap_or_default())
    }
}

fn age_file(name: &str) -> String {
    format!("{name}.age")
}

fn integrity(what: &str, e: crypt::CryptError) -> NameError {
    NameError(
        Exit::Integrity,
        format!(
            "{what} does not open with your key ({}); left alone",
            EeError::from(e).msg
        ),
    )
}

/// Opens `bytes` as the file of `name` under our keys.
fn open(
    env: &mut Env,
    name: &str,
    bytes: &[u8],
    what: &str,
) -> Result<zeroize::Zeroizing<Vec<u8>>, NameError> {
    let keys = env.keys().map_err(NameError::from)?;
    crypt::open(name, bytes, keys)
        .map(|(c, _)| c)
        .map_err(|e| integrity(what, e))
}

/// Free `<name>-conflict-<time>` name.
fn conflict_name(dir: &Path, name: &str, now: u64) -> String {
    let base = format!("{name}-conflict-{now}");
    let mut cand = base.clone();
    let mut n = 1;
    while dir.join(age_file(&cand)).exists() || dir.join(&cand).exists() {
        n += 1;
        cand = format!("{base}-{n}");
    }
    cand
}

/// One name's inputs.
struct Job<'a> {
    name: &'a str,
    local: Option<&'a [u8]>,
    base: Option<&'a Base>,
    remote: Option<&'a Remote>,
}

fn inconsistent() -> NameError {
    NameError(Exit::Error, "internal: inconsistent sync state".into())
}

/// Runs one action; returns the new state entry (None = drop it).
fn act(env: &mut Env, dir: &Path, job: &Job, action: Action) -> Result<Option<Base>, NameError> {
    let name = job.name;
    let title = format!("{TITLE_PREFIX}{name}");
    match action {
        Action::None => Ok(job.base.cloned()),
        Action::Forget => Ok(None),
        Action::Create => {
            let bytes = job.local.ok_or_else(inconsistent)?;
            open(env, name, bytes, "local file")?;
            let item = env.client.create(&title, bytes)?;
            let version = env.client.item(&item.id)?.version;
            Ok(Some(Base {
                id: item.id,
                version,
                sha: sha_hex(bytes),
            }))
        }
        Action::Push => {
            let bytes = job.local.ok_or_else(inconsistent)?;
            let r = job.remote.ok_or_else(inconsistent)?;
            open(env, name, bytes, "local file")?;
            let fresh = env.client.item(&r.id)?;
            if fresh.version != r.version {
                // Changed since the list: no blind overwrite.
                let r = Remote {
                    id: r.id.clone(),
                    version: fresh.version,
                };
                return conflict(env, dir, job, &r);
            }
            env.client.edit(&r.id, bytes)?;
            let version = env.client.item(&r.id)?.version;
            Ok(Some(Base {
                id: r.id.clone(),
                version,
                sha: sha_hex(bytes),
            }))
        }
        Action::Pull => {
            let r = job.remote.ok_or_else(inconsistent)?;
            let data = env.client.get(&r.id)?;
            open(env, name, &data, "remote copy")?;
            store::atomic_write(dir, &age_file(name), &data, FailPoint::None)?;
            Ok(Some(Base {
                id: r.id.clone(),
                version: r.version,
                sha: sha_hex(&data),
            }))
        }
        Action::Conflict => {
            let r = job.remote.ok_or_else(inconsistent)?;
            conflict(env, dir, job, r)
        }
        Action::Archive => {
            let b = job.base.ok_or_else(inconsistent)?;
            // Fresh check: an edit since the list wins over our deletion.
            let fresh = env.client.item(&b.id)?;
            if fresh.version != b.version {
                let r = Remote {
                    id: b.id.clone(),
                    version: fresh.version,
                };
                let next = decide(None, job.base, Some(&r));
                eprintln!("  {name}: changed in 1Password meanwhile; {}", next.word());
                let job = Job {
                    remote: Some(&r),
                    ..*job
                };
                return act(env, dir, &job, next);
            }
            env.client.archive(&b.id)?;
            Ok(None)
        }
        Action::Trash => {
            let trash = dir.join(TRASH);
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&trash)?;
            let from = dir.join(age_file(name));
            // hard_link never replaces: an older trashed copy stays.
            let mut n = 1;
            let to = loop {
                let to = if n == 1 {
                    format!("{name}-{}.age", env.now)
                } else {
                    format!("{name}-{}-{n}.age", env.now)
                };
                match fs::hard_link(&from, trash.join(&to)) {
                    Ok(()) => break to,
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
                    Err(e) => return Err(e.into()),
                }
            };
            fs::remove_file(&from)?;
            let _ = fs::File::open(&trash).and_then(|d| d.sync_all());
            let _ = fs::File::open(dir).and_then(|d| d.sync_all());
            eprintln!("  {name}: gone from 1Password; local file moved to {TRASH}/{to}");
            Ok(None)
        }
    }
}

/// Both sides changed: equal content is adopted, else the remote content is
/// re-sealed as `<name>-conflict-<time>`; the local file stays and the next
/// sync uploads it unless the user changes it.
fn conflict(env: &mut Env, dir: &Path, job: &Job, r: &Remote) -> Result<Option<Base>, NameError> {
    let name = job.name;
    let local = job.local.ok_or_else(inconsistent)?;
    let data = env.client.get(&r.id)?;
    let theirs = open(env, name, &data, "remote copy")?;
    let mine = open(env, name, local, "local file")?;
    if theirs[..] == mine[..] {
        return Ok(Some(Base {
            id: r.id.clone(),
            version: r.version,
            sha: sha_hex(local),
        }));
    }
    let target = conflict_name(dir, name, env.now);
    let _lock = store::lock(dir, &target).map_err(|e| NameError(Exit::Error, e.to_string()))?;
    let keys = env.keys().map_err(NameError::from)?;
    let sealed = crypt::seal(&target, &theirs, &keys[0]).map_err(EeError::from)?;
    store::atomic_write(dir, &age_file(&target), &sealed, FailPoint::None)?;
    eprintln!(
        "  {name}: changed on both sides; remote version saved as {target}, local kept \
         (the next `ee sync` uploads the local one unless you change it)"
    );
    Ok(Some(Base {
        id: r.id.clone(),
        version: r.version,
        sha: job.base.map(|b| b.sha.clone()).unwrap_or_default(),
    }))
}

#[derive(Default)]
struct Outcome {
    failed: Vec<(String, NameError)>,
    done: usize,
}

fn sync(ctx: &Ctx, env: &mut Env, vault: &str, dry_run: bool) -> Result<Outcome, EeError> {
    let dir = &ctx.paths.store;
    let items = env.client.list().map_err(op_err)?;
    let mut state = State::load(dir, vault)?;
    let (remotes, dups) = remote_index(items, &state);
    let mut out = Outcome::default();

    let mut names: BTreeSet<String> = ctx
        .entries
        .iter()
        .filter(|e| e.kind == Kind::Age)
        .map(|e| e.name.clone())
        .collect();
    names.extend(remotes.keys().cloned());
    names.extend(state.files.keys().cloned());
    names.extend(dups.keys().cloned());
    for e in ctx.entries.iter().filter(|e| e.kind == Kind::Plain) {
        names.remove(&e.name);
        let msg = "plain, run `ee migrate`; not synced".to_string();
        out.failed
            .push((e.name.clone(), NameError(Exit::Error, msg)));
    }

    for name in names {
        if let Some(m) = dups.get(&name) {
            out.failed.push((name, NameError(Exit::Error, m.clone())));
            continue;
        }
        let _lock = if dry_run {
            None
        } else {
            match store::lock(dir, &name) {
                Ok(l) => Some(l),
                Err(e) => {
                    out.failed
                        .push((name, NameError(Exit::Error, e.to_string())));
                    continue;
                }
            }
        };
        let local = match fs::read(dir.join(age_file(&name))) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                out.failed.push((name, e.into()));
                continue;
            }
        };
        let sha = local.as_deref().map(sha_hex);
        let base = state.files.get(&name).cloned();
        let job = Job {
            name: &name,
            local: local.as_deref(),
            base: base.as_ref(),
            remote: remotes.get(&name),
        };
        let action = decide(sha.as_deref(), job.base, job.remote);
        if action != Action::None {
            eprintln!("{} {name}", action.word());
        }
        if dry_run || action == Action::None {
            continue;
        }
        match act(env, dir, &job, action) {
            Ok(next) => {
                if next != base {
                    match next {
                        Some(b) => state.files.insert(name.clone(), b),
                        None => state.files.remove(&name),
                    };
                    // The change itself happened; a later save may still
                    // record it. Until then the next sync re-compares.
                    if let Err(e) = (env.save)(&state, dir) {
                        let msg = format!("done, but {STATE_FILE} not saved: {}", e.msg);
                        out.failed.push((name, NameError(Exit::Error, msg)));
                        continue;
                    }
                }
                out.done += 1;
            }
            // Without a key no other name can sync either.
            Err(NameError(Exit::Locked, m)) => return Err(EeError::new(Exit::Locked, m)),
            Err(e) => out.failed.push((name, e)),
        }
    }
    Ok(out)
}

pub fn run(ctx: &Ctx, dry_run: bool) -> Result<(), EeError> {
    let set =
        OpSettings::from_config(ctx.cfg.op.as_ref()).map_err(|m| EeError::new(Exit::Error, m))?;
    let runner = RealOp::new(set.bin.clone());
    let tty = TtyPrompt;
    let prompt: &dyn Prompt = if keycmd::tty_ok() { &tty } else { &NoPrompt };
    let unlock = || super::unlock_keys(ctx, prompt);
    let mut env = Env {
        client: OpClient {
            runner: &runner,
            vault: set.vault.clone(),
            account: set.account.clone(),
        },
        unlock: &unlock,
        keys: None,
        now: now_secs(),
        save: &State::save,
    };
    let out = sync(ctx, &mut env, &set.vault, dry_run)?;
    for (name, NameError(_, msg)) in &out.failed {
        eprintln!("ee sync: {name}: {msg}");
    }
    if dry_run {
        eprintln!("dry run: nothing changed");
    }
    match out.failed.iter().map(|(_, e)| e.0).max_by_key(|c| c.code()) {
        None => {
            if !dry_run {
                eprintln!(
                    "synced with 1Password vault {} ({} changed)",
                    set.vault, out.done
                );
            }
            Ok(())
        }
        Some(code) => Err(EeError::new(
            code,
            format!("{} name(s) not synced", out.failed.len()),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(sha: &str, version: u64) -> Base {
        Base {
            id: "i1".into(),
            version,
            sha: sha.into(),
        }
    }

    fn r(version: u64) -> Remote {
        Remote {
            id: "i1".into(),
            version,
        }
    }

    #[test]
    fn decide_table() {
        let base = b("aa", 3);
        // the five rows of 2.10
        assert_eq!(decide(Some("bb"), Some(&base), Some(&r(3))), Action::Push);
        assert_eq!(decide(Some("aa"), Some(&base), Some(&r(4))), Action::Pull);
        assert_eq!(
            decide(Some("bb"), Some(&base), Some(&r(4))),
            Action::Conflict
        );
        assert_eq!(decide(None, Some(&base), Some(&r(3))), Action::Archive);
        assert_eq!(decide(Some("aa"), Some(&base), None), Action::Trash);
        // and the rest
        assert_eq!(decide(Some("aa"), None, None), Action::Create);
        assert_eq!(decide(None, None, Some(&r(1))), Action::Pull);
        assert_eq!(decide(Some("aa"), Some(&base), Some(&r(3))), Action::None);
        assert_eq!(decide(None, Some(&base), None), Action::Forget);
        assert_eq!(decide(None, None, None), Action::None);
        // no shared history: compare before anything is overwritten
        assert_eq!(decide(Some("aa"), None, Some(&r(1))), Action::Conflict);
        // a change beats a deletion on the other side
        assert_eq!(decide(None, Some(&base), Some(&r(4))), Action::Pull);
        assert_eq!(decide(Some("bb"), Some(&base), None), Action::Create);
        // another item under the same title counts as a remote change
        let other = Remote {
            id: "i2".into(),
            version: 3,
        };
        assert_eq!(decide(Some("aa"), Some(&base), Some(&other)), Action::Pull);
    }

    #[test]
    fn status_counts() {
        let mut st = State {
            vault: "V".into(),
            files: BTreeMap::new(),
        };
        st.files.insert("a".into(), b("aa", 1));
        st.files.insert("b".into(), b("old", 1));
        let l = |n: &str, h: &str| (n.to_string(), h.to_string());
        let local = [
            l("a", "aa"),
            l("b", "new"),
            l("c", "cc"),
            l("a-conflict-12", "aa"),
            l("a-conflict-12-2", "aa"),
            l("x-conflict-y", "xx"),
        ];
        assert_eq!(
            count_status(&local, &st),
            Counts {
                synced: 1,
                pending: 3,
                conflicts: 2,
                plain: 0
            }
        );
        assert_eq!(count_status(&[], &st), Counts::default());
        // an entry without an id never counts as synced
        st.files.insert(
            "d".into(),
            Base {
                id: String::new(),
                version: 0,
                sha: "dd".into(),
            },
        );
        assert_eq!(count_status(&[l("d", "dd")], &st).pending, 1);
    }

    #[test]
    fn state_round_trip() {
        let mut s = State {
            vault: "magic-ee".into(),
            files: BTreeMap::new(),
        };
        s.files.insert("prod".into(), b("ab12", 7));
        s.files.insert("a b\"c".into(), b("", 0));
        let back = State::parse(&s.to_json()).unwrap();
        assert_eq!(back, s);
        assert!(State::parse("[]").is_err());
        assert!(State::parse(r#"{"vault":"v","files":{"x":{"id":1}}}"#).is_err());
        assert!(State::parse("nope").is_err());
        assert_eq!(State::parse(r#"{"vault":"v"}"#).unwrap().files.len(), 0);
    }

    // ---- state save failure (fault injection through `Env::save`)

    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;

    use super::super::emit::Wrap;
    use super::super::op::OpRunner;
    use super::super::store::Config;

    /// title, data, version.
    type Doc = (String, Vec<u8>, u64);

    /// A tiny in-memory vault by id.
    #[derive(Default)]
    struct Vault(RefCell<BTreeMap<String, Doc>>);

    impl OpRunner for Vault {
        fn run(
            &self,
            a: &[String],
            stdin: Option<&[u8]>,
        ) -> Result<zeroize::Zeroizing<Vec<u8>>, OpError> {
            let mut m = self.0.borrow_mut();
            let arg = |i: usize| a.get(i).map_or("", String::as_str);
            let item = |id: &str, t: &str, v: u64| {
                format!(r#"{{"id":"{id}","title":"{t}","version":{v}}}"#)
            };
            let out = match (arg(0), arg(1)) {
                ("document", "list") => {
                    let items: Vec<String> =
                        m.iter().map(|(id, (t, _, v))| item(id, t, *v)).collect();
                    format!("[{}]", items.join(",")).into_bytes()
                }
                ("document", "create") => {
                    let id = format!("id{}", m.len() + 1);
                    let at = a.iter().position(|x| x == "--title").unwrap() + 1;
                    let title = a[at].clone();
                    let out = item(&id, &title, 1).into_bytes();
                    m.insert(id, (title, stdin.unwrap().to_vec(), 1));
                    out
                }
                ("document", "edit") => {
                    let e = m.get_mut(arg(2)).unwrap();
                    e.1 = stdin.unwrap().to_vec();
                    e.2 += 1;
                    vec![]
                }
                ("document", "get") => m[arg(2)].1.clone(),
                ("item", "get") => {
                    let (t, _, v) = &m[arg(2)];
                    item(arg(2), t, *v).into_bytes()
                }
                _ => vec![],
            };
            Ok(zeroize::Zeroizing::new(out))
        }
    }

    struct Fixture {
        _t: tempfile::TempDir,
        ctx: Ctx,
        key: MasterKey,
    }

    fn fixture(files: &[(&str, &[u8])]) -> Fixture {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("store");
        fs::create_dir(&store).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
        let key = MasterKey::from_bytes([7; 32]);
        for (n, c) in files {
            let sealed = crypt::seal(n, c, &key).unwrap();
            fs::write(store.join(age_file(n)), sealed).unwrap();
        }
        Fixture {
            ctx: Ctx {
                paths: store::Paths {
                    store,
                    data: t.path().join("data"),
                },
                cfg: Config::default(),
                entries: vec![],
                wrap: Wrap::V2,
            },
            _t: t,
            key,
        }
    }

    type Save = dyn Fn(&State, &Path) -> Result<(), EeError>;

    impl Fixture {
        fn sync(&mut self, vault: &Vault, save: &Save) -> Outcome {
            self.ctx.entries = store::list(&self.ctx.paths.store).unwrap().0;
            let unlock = || Ok(vec![MasterKey::from_bytes([7; 32])]);
            let mut env = Env {
                client: OpClient {
                    runner: vault,
                    vault: "V".into(),
                    account: None,
                },
                unlock: &unlock,
                keys: None,
                now: 1000,
                save,
            };
            sync(&self.ctx, &mut env, "V", false).unwrap_or_else(|e| panic!("{}", e.msg))
        }

        fn open(&self, name: &str) -> Vec<u8> {
            let b = fs::read(self.ctx.paths.store.join(age_file(name))).unwrap();
            let (c, _) = crypt::open(name, &b, std::slice::from_ref(&self.key)).unwrap();
            c.to_vec()
        }

        fn files(&self) -> Vec<String> {
            let mut v: Vec<String> = fs::read_dir(&self.ctx.paths.store)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".age"))
                .collect();
            v.sort();
            v
        }
    }

    fn failing(_: &State, _: &Path) -> Result<(), EeError> {
        Err(EeError::new(Exit::Error, "disk full"))
    }

    fn real(s: &State, d: &Path) -> Result<(), EeError> {
        s.save(d)
    }

    fn assert_save_failed(out: &Outcome) {
        assert_eq!(out.done, 0);
        assert_eq!(out.failed.len(), 1);
        let NameError(code, msg) = &out.failed[0].1;
        assert_eq!(*code, Exit::Error);
        assert!(
            msg.contains("not saved") && msg.contains("disk full"),
            "{msg}"
        );
    }

    #[test]
    fn failed_state_save_after_push_reports_and_converges() {
        let mut f = fixture(&[("prod", b"export A=1\n")]);
        let vault = Vault::default();
        assert_save_failed(&f.sync(&vault, &failing));
        // uploaded, nothing recorded; the local file is intact and opens
        assert_eq!(vault.0.borrow().len(), 1);
        assert!(!f.ctx.paths.store.join(STATE_FILE).exists());
        assert_eq!(f.open("prod"), b"export A=1\n");
        // re-run: equal content is adopted; no conflict copy, no second item
        let out = f.sync(&vault, &real);
        assert!(out.failed.is_empty());
        assert_eq!(f.files(), ["prod.age"]);
        assert_eq!(vault.0.borrow().len(), 1);
        assert_eq!(f.open("prod"), b"export A=1\n");
        let text = fs::read_to_string(f.ctx.paths.store.join(STATE_FILE)).unwrap();
        assert_eq!(State::parse(&text).unwrap().files["prod"].id, "id1");
        // and it is stable now
        let out = f.sync(&vault, &real);
        assert!(out.failed.is_empty() && out.done == 0);
    }

    #[test]
    fn failed_state_save_after_pull_reports_and_converges() {
        let mut f = fixture(&[]);
        let vault = Vault::default();
        let remote = crypt::seal("prod", b"export B=2\n", &f.key).unwrap();
        vault
            .0
            .borrow_mut()
            .insert("r1".into(), ("ee/prod".into(), remote, 4));
        assert_save_failed(&f.sync(&vault, &failing));
        assert_eq!(f.open("prod"), b"export B=2\n");
        let out = f.sync(&vault, &real);
        assert!(out.failed.is_empty());
        assert_eq!(f.files(), ["prod.age"]);
        assert_eq!(f.open("prod"), b"export B=2\n");
        assert_eq!(vault.0.borrow()["r1"].2, 4);
    }
}
