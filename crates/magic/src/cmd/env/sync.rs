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
///
/// `deleted`: the name is tombstoned (`ee rm`/`ee mv` on this machine), so a
/// missing local file with a remote item is a deliberate delete (Archive);
/// otherwise it is an accident and the remote copy comes back (Pull).
pub fn decide(
    local: Option<&str>,
    base: Option<&Base>,
    remote: Option<&Remote>,
    deleted: bool,
) -> Action {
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
        (None, Some(_), Some(_)) if deleted => Action::Archive,
        (None, Some(_), Some(_)) => Action::Pull,
        (Some(l), Some(b), Some(r)) => match (l != b.sha, remote_changed(b, r)) {
            (false, false) => Action::None,
            (true, false) => Action::Push,
            (false, true) => Action::Pull,
            (true, true) => Action::Conflict,
        },
    }
}

/// The answer to "local file missing, remote item exists".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Restore,
    DeleteRemote,
    Skip,
}

/// Parses a typed answer: `r`estore, `d`elete remote, anything else skips
/// (the safe default; nothing changes).
pub fn missing_choice(input: &str) -> Choice {
    match input.trim().to_ascii_lowercase().as_str() {
        "r" | "restore" => Choice::Restore,
        "d" | "delete" => Choice::DeleteRemote,
        _ => Choice::Skip,
    }
}

/// `ee restore`: the remote always wins. Pull when the remote item exists
/// (whatever the local file or the base says), else nothing to restore.
pub fn decide_restore(
    _local: Option<&str>,
    _base: Option<&Base>,
    remote: Option<&Remote>,
) -> Action {
    if remote.is_some() {
        Action::Pull
    } else {
        Action::None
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

/// Counts `(name, local sha)` pairs against the sync state. Pending is the
/// union of changed local names and the state's `pending` list.
pub fn count_status(local: &[(String, String)], state: &State) -> Counts {
    let mut c = Counts::default();
    let mut pending: BTreeSet<&str> = BTreeSet::new();
    for (name, sha) in local {
        if is_conflict_name(name) {
            c.conflicts += 1;
        } else if !state.pending.contains(name)
            && state
                .files
                .get(name)
                .is_some_and(|b| !b.id.is_empty() && b.sha == *sha)
        {
            c.synced += 1;
        } else {
            pending.insert(name);
        }
    }
    pending.extend(
        state
            .pending
            .iter()
            .map(String::as_str)
            .filter(|n| !is_conflict_name(n)),
    );
    c.pending = pending.len();
    c
}

/// sha256 of every local encrypted file by name. Taken without the per-name
/// locks: a concurrent writer can only make the diff list a name too many or
/// too few, and the next full `ee sync` reconciles either way.
/// Unreadable files are left out.
pub fn snapshot(ctx: &Ctx) -> BTreeMap<String, String> {
    ctx.entries
        .iter()
        .filter(|e| e.kind == Kind::Age)
        .filter_map(|e| {
            let b = fs::read(ctx.paths.store.join(age_file(&e.name))).ok()?;
            Some((e.name.clone(), sha_hex(&b)))
        })
        .collect()
}

/// What a sync would do now, by [`decide`] (`ee op status --remote`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemoteCounts {
    pub pull: usize,
    pub push: usize,
    pub conflicts: usize,
    pub archive: usize,
    pub trash: usize,
    /// Names with several remote items (skipped).
    pub dups: usize,
    /// Plain local files (skipped; not synced).
    pub plain: usize,
}

impl RemoteCounts {
    /// `N to pull, M to push, K conflicts` (+ archive/trash when nonzero).
    pub fn line(&self) -> String {
        let mut s = format!(
            "{} to pull, {} to push, {} conflicts",
            self.pull, self.push, self.conflicts
        );
        if self.archive > 0 {
            s.push_str(&format!(", {} to archive", self.archive));
        }
        if self.trash > 0 {
            s.push_str(&format!(", {} to trash", self.trash));
        }
        if self.dups > 0 {
            s.push_str(&format!(", {} duplicates", self.dups));
        }
        if self.plain > 0 {
            s.push_str(&format!(", {} plain (run ee migrate)", self.plain));
        }
        s
    }
}

/// Runs [`decide`] over every known name; no network, no decrypting.
pub fn remote_counts(
    local_hashes: &BTreeMap<String, String>,
    state: &State,
    remotes: &BTreeMap<String, Remote>,
    skip: &BTreeSet<String>,
) -> RemoteCounts {
    let mut names: BTreeSet<&String> = local_hashes.keys().collect();
    names.extend(state.files.keys());
    names.extend(remotes.keys());
    names.extend(state.deleted.iter());
    let mut c = RemoteCounts::default();
    for n in names
        .into_iter()
        .filter(|n| store::valid_name(n) && !skip.contains(*n))
    {
        let a = decide(
            local_hashes.get(n).map(String::as_str),
            state.files.get(n),
            remotes.get(n),
            state.deleted.contains(n),
        );
        match a {
            Action::Pull => c.pull += 1,
            Action::Create | Action::Push => c.push += 1,
            Action::Conflict => c.conflicts += 1,
            Action::Archive => c.archive += 1,
            Action::Trash => c.trash += 1,
            Action::None | Action::Forget => {}
        }
    }
    c
}

/// One `document list` call, then [`remote_counts`].
fn remote_status(ctx: &Ctx, client: &OpClient, vault: &str) -> Result<RemoteCounts, EeError> {
    let items = client.list().map_err(op_err)?;
    let state = State::load(&ctx.paths.store, vault)?;
    let (remotes, dups) = remote_index(items, &state);
    let plain: BTreeSet<String> = ctx
        .entries
        .iter()
        .filter(|e| e.kind == Kind::Plain)
        .map(|e| e.name.clone())
        .collect();
    let skip: BTreeSet<String> = dups.keys().chain(plain.iter()).cloned().collect();
    let mut c = remote_counts(&snapshot(ctx), &state, &remotes, &skip);
    c.dups = dups.len();
    c.plain = plain.len();
    Ok(c)
}

/// `ee op status --remote`: prints the line from [`remote_status`].
pub fn run_remote_status(ctx: &Ctx) -> Result<(), EeError> {
    let set =
        OpSettings::from_config(ctx.cfg.op.as_ref()).map_err(|m| EeError::new(Exit::Error, m))?;
    let runner = RealOp::new(set.bin.clone());
    let client = OpClient {
        runner: &runner,
        vault: set.vault.clone(),
        account: set.account.clone(),
    };
    let c = remote_status(ctx, &client, &set.vault)?;
    eprintln!("remote: {}", c.line());
    Ok(())
}

/// Names added, removed or changed between two snapshots.
pub fn changed_names(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> BTreeSet<String> {
    before
        .keys()
        .chain(after.keys())
        .filter(|n| before.get(*n) != after.get(*n))
        .cloned()
        .collect()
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
    /// Names an auto-sync could not push yet (missing = none).
    pub pending: BTreeSet<String>,
    /// Names deleted on purpose here (`ee rm`/`ee mv`); the next sync
    /// archives their remote item (missing = none).
    pub deleted: BTreeSet<String>,
    /// Unix seconds of the last refresh list (missing = never).
    pub checked: u64,
}

/// True when a refresh is due: `interval` seconds passed since `checked`
/// (0 = refresh is off).
pub fn due(checked: u64, now: u64, interval: u64) -> bool {
    interval > 0 && now.saturating_sub(checked) >= interval
}

/// What a run may do.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Full,
    /// Refresh before use: only Pull/Trash/Forget/Conflict; never uploads,
    /// archives or creates, and stamps `State::checked`.
    PullOnly,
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
        let mut pending = BTreeSet::new();
        if let Some(p) = o.get("pending").filter(|p| !p.is_null()) {
            for n in p
                .as_array()
                .ok_or_else(|| bad("pending must be an array"))?
            {
                let n = n.as_str().ok_or_else(|| bad("pending must hold strings"))?;
                pending.insert(n.to_string());
            }
        }
        let mut deleted = BTreeSet::new();
        if let Some(p) = o.get("deleted").filter(|p| !p.is_null()) {
            for n in p
                .as_array()
                .ok_or_else(|| bad("deleted must be an array"))?
            {
                let n = n.as_str().ok_or_else(|| bad("deleted must hold strings"))?;
                deleted.insert(n.to_string());
            }
        }
        let checked = match o.get("checked") {
            None | Some(serde_json::Value::Null) => 0,
            Some(c) => c.as_u64().ok_or_else(|| bad("checked must be a number"))?,
        };
        Ok(State {
            vault,
            files,
            pending,
            deleted,
            checked,
        })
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
        let mut v = serde_json::json!({"vault": self.vault, "files": files});
        if !self.pending.is_empty() {
            v["pending"] = serde_json::json!(self.pending);
        }
        if !self.deleted.is_empty() {
            v["deleted"] = serde_json::json!(self.deleted);
        }
        if self.checked > 0 {
            v["checked"] = serde_json::json!(self.checked);
        }
        let mut s = serde_json::to_string_pretty(&v).unwrap_or_default();
        s.push('\n');
        s
    }

    /// Missing or for another vault = empty (every name compares fresh).
    pub(super) fn load(store: &Path, vault: &str) -> Result<State, EeError> {
        let empty = State {
            vault: vault.into(),
            files: BTreeMap::new(),
            pending: BTreeSet::new(),
            deleted: BTreeSet::new(),
            checked: 0,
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
                let next = decide(None, job.base, Some(&r), true);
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
            let to = trash_copy(dir, name, env.now)?;
            fs::remove_file(dir.join(age_file(name)))?;
            let _ = fs::File::open(dir).and_then(|d| d.sync_all());
            eprintln!("  {name}: gone from 1Password; local file moved to {TRASH}/{to}");
            Ok(None)
        }
    }
}

/// Hard-links the local file of `name` into `.trash/` under a free name and
/// returns that name. Never replaces an older trashed copy; the original stays.
fn trash_copy(dir: &Path, name: &str, now: u64) -> io::Result<String> {
    let trash = dir.join(TRASH);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&trash)?;
    let from = dir.join(age_file(name));
    let mut n = 1;
    let to = loop {
        let to = if n == 1 {
            format!("{name}-{now}.age")
        } else {
            format!("{name}-{now}-{n}.age")
        };
        match fs::hard_link(&from, trash.join(&to)) {
            Ok(()) => break to,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    };
    let _ = fs::File::open(&trash).and_then(|d| d.sync_all());
    Ok(to)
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

/// Remote names whose id or version differ from the state entry, or that the
/// state does not know: another machine changed or added them.
fn remote_stale(remotes: &BTreeMap<String, Remote>, state: &State) -> Vec<String> {
    remotes
        .iter()
        .filter(|(n, r)| {
            state
                .files
                .get(*n)
                .is_none_or(|b| b.id != r.id || b.version != r.version)
        })
        .map(|(n, _)| n.clone())
        .collect()
}

#[derive(Default)]
struct Outcome {
    failed: Vec<(String, NameError)>,
    done: usize,
}

/// `only` limits the run to those names (auto-sync); failures of such a run
/// are added to the state's `pending` list.
fn sync(
    ctx: &Ctx,
    env: &mut Env,
    vault: &str,
    dry_run: bool,
    only: Option<&BTreeSet<String>>,
    ask: &dyn Fn(&str) -> Choice,
) -> Result<Outcome, EeError> {
    sync_mode(ctx, env, vault, dry_run, only, ask, Mode::Full)
}

fn sync_mode(
    ctx: &Ctx,
    env: &mut Env,
    vault: &str,
    dry_run: bool,
    only: Option<&BTreeSet<String>>,
    ask: &dyn Fn(&str) -> Choice,
    mode: Mode,
) -> Result<Outcome, EeError> {
    let pull_only = mode == Mode::PullOnly;
    let dir = &ctx.paths.store;
    let items = match env.client.list() {
        Ok(i) => i,
        Err(e) => {
            // Nothing was synced: every wanted name stays pending.
            if let Some(o) = only {
                record_pending(ctx, vault, o);
            }
            return Err(op_err(e));
        }
    };
    let mut state = State::load(dir, vault)?;
    let (remotes, dups) = remote_index(items, &state);
    let mut out = Outcome::default();

    let mut names: BTreeSet<String> = match only {
        // Targeted run: the changed names and everything still pending; the
        // names another machine changed come last (see `stale` below).
        Some(o) => o.union(&state.pending).cloned().collect(),
        None => {
            let mut names: BTreeSet<String> = ctx
                .entries
                .iter()
                .filter(|e| e.kind == Kind::Age)
                .map(|e| e.name.clone())
                .collect();
            names.extend(remotes.keys().cloned());
            names.extend(state.files.keys().cloned());
            names.extend(dups.keys().cloned());
            names.extend(state.pending.iter().cloned());
            names.extend(state.deleted.iter().cloned());
            for e in ctx.entries.iter().filter(|e| e.kind == Kind::Plain) {
                names.remove(&e.name);
                if pull_only {
                    continue;
                }
                let msg = "plain, run `ee migrate`; not synced".to_string();
                out.failed
                    .push((e.name.clone(), NameError(Exit::Error, msg)));
            }
            names
        }
    };
    names.retain(|n| store::valid_name(n));
    // Targeted run: names another machine changed (known from the list already
    // fetched), handled after the run's own names. A locked key skips them.
    let stale: BTreeSet<String> = if only.is_some() {
        remote_stale(&remotes, &state)
            .into_iter()
            .filter(|n| !names.contains(n) && store::valid_name(n))
            .collect()
    } else {
        BTreeSet::new()
    };
    let mut warned_locked = false;
    // Failed names of a targeted run stay pending until a sync gets them through.
    let save = env.save;
    let fail = |out: &mut Outcome, state: &mut State, name: String, e: NameError| {
        if only.is_some() && state.pending.insert(name.clone()) {
            // Best effort: the failure itself is reported anyway.
            let _ = save(state, dir);
        }
        out.failed.push((name, e));
    };

    let names: Vec<String> = names.into_iter().chain(stale.iter().cloned()).collect();
    for (i, name) in names.iter().enumerate() {
        let name = name.clone();
        if let Some(m) = dups.get(&name) {
            if pull_only {
                continue;
            }
            fail(
                &mut out,
                &mut state,
                name,
                NameError(Exit::Error, m.clone()),
            );
            continue;
        }
        let _lock = if dry_run {
            None
        } else {
            match store::lock(dir, &name) {
                Ok(l) => Some(l),
                Err(e) => {
                    let e = NameError(Exit::Error, e.to_string());
                    fail(&mut out, &mut state, name, e);
                    continue;
                }
            }
        };
        let local = match fs::read(dir.join(age_file(&name))) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                fail(&mut out, &mut state, name, e.into());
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
        let tomb = state.deleted.contains(&name);
        let mut action = decide(sha.as_deref(), job.base, job.remote, tomb);
        // A tombstone has nothing left to do without a remote item, or once the
        // file exists again.
        let stale_tomb = tomb && (job.remote.is_none() || local.is_some());
        let accident = local.is_none() && base.is_some() && job.remote.is_some() && !tomb;
        if accident && only.is_none() && !dry_run {
            match ask(&name) {
                Choice::Restore => {}
                Choice::DeleteRemote => action = Action::Archive,
                Choice::Skip => {
                    eprintln!("skip {name}");
                    continue;
                }
            }
        }
        if pull_only
            && !matches!(
                action,
                Action::Pull | Action::Trash | Action::Forget | Action::Conflict
            )
        {
            continue;
        }
        if action != Action::None {
            eprintln!("{} {name}", action.word());
        }
        if dry_run {
            continue;
        }
        if action == Action::None && !state.pending.contains(&name) && !stale_tomb {
            continue;
        }
        match act(env, dir, &job, action) {
            Ok(next) => {
                let was_pending = state.pending.remove(&name);
                // Done (archived, restored or nothing left): the tombstone has served.
                let cleared = state.deleted.remove(&name);
                if next != base || was_pending || cleared {
                    match next {
                        Some(b) => state.files.insert(name.clone(), b),
                        None => state.files.remove(&name),
                    };
                    // The change itself happened; a later save may still
                    // record it. Until then the next sync re-compares.
                    if let Err(e) = (env.save)(&state, dir) {
                        let msg = format!("done, but {STATE_FILE} not saved: {}", e.msg);
                        fail(&mut out, &mut state, name, NameError(Exit::Error, msg));
                        continue;
                    }
                }
                out.done += 1;
            }
            // Without a key no other name can sync either.
            Err(NameError(Exit::Locked, m)) => {
                // A pull of another machine's change is not the command's job:
                // skip it quietly, it is not pending.
                if stale.contains(&name) {
                    if !warned_locked {
                        warned_locked = true;
                        eprintln!("ee: key locked; remote changes not pulled ({m})");
                    }
                    continue;
                }
                // Without a key no other name can sync either; the own names not
                // yet synced (this one and the rest) stay pending.
                if only.is_some() {
                    state
                        .pending
                        .extend(names[i..].iter().filter(|n| !stale.contains(*n)).cloned());
                    let _ = save(&state, dir);
                }
                return Err(EeError::new(Exit::Locked, m));
            }
            Err(e) => fail(&mut out, &mut state, name, e),
        }
    }
    if only.is_none() && !dry_run {
        // A full run listed the vault: the next refresh is due one interval from now.
        state.checked = env.now;
        let _ = (env.save)(&state, dir);
    }
    Ok(out)
}

/// Forced remote -> local for one name: downloads and verifies the remote
/// copy, moves an existing different local file to `.trash/`, installs it.
fn restore_one(env: &mut Env, dir: &Path, job: &Job) -> Result<Base, NameError> {
    let r = job.remote.ok_or_else(inconsistent)?;
    let data = env.client.get(&r.id)?;
    open(env, job.name, &data, "remote copy")?;
    if job.local.is_some_and(|l| l != data.as_slice()) {
        let to = trash_copy(dir, job.name, env.now)?;
        eprintln!("  {}: local file kept as {TRASH}/{to}", job.name);
    }
    store::atomic_write(dir, &age_file(job.name), &data, FailPoint::None)?;
    Ok(Base {
        id: r.id.clone(),
        version: r.version,
        sha: sha_hex(&data),
    })
}

/// `ee restore`: `only` = one name (must exist remotely), else every remote item.
fn restore_with(
    ctx: &Ctx,
    env: &mut Env,
    vault: &str,
    only: Option<&str>,
) -> Result<Outcome, EeError> {
    let dir = &ctx.paths.store;
    let items = env.client.list().map_err(op_err)?;
    let mut state = State::load(dir, vault)?;
    let (remotes, dups) = remote_index(items, &state);
    let mut out = Outcome::default();
    let names: Vec<String> = match only {
        Some(n) => vec![n.to_string()],
        None => remotes.keys().chain(dups.keys()).cloned().collect(),
    };
    for name in names {
        let fail = |out: &mut Outcome, m: String| {
            out.failed.push((name.clone(), NameError(Exit::Error, m)));
        };
        if let Some(m) = dups.get(&name) {
            fail(&mut out, m.clone());
            continue;
        }
        let _lock = match store::lock(dir, &name) {
            Ok(l) => l,
            Err(e) => {
                fail(&mut out, e.to_string());
                continue;
            }
        };
        let local = match fs::read(dir.join(age_file(&name))) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                fail(&mut out, e.to_string());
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
        if decide_restore(sha.as_deref(), job.base, job.remote) != Action::Pull {
            fail(&mut out, "not on 1Password; nothing to restore".into());
            continue;
        }
        eprintln!("restore {name}");
        match restore_one(env, dir, &job) {
            Ok(b) => {
                state.files.insert(name.clone(), b);
                state.pending.remove(&name);
                if let Err(e) = (env.save)(&state, dir) {
                    let m = format!("done, but {STATE_FILE} not saved: {}", e.msg);
                    fail(&mut out, m);
                    continue;
                }
                out.done += 1;
            }
            Err(NameError(Exit::Locked, m)) => return Err(EeError::new(Exit::Locked, m)),
            Err(e) => out.failed.push((name.clone(), e)),
        }
    }
    Ok(out)
}

pub fn restore(ctx: &Ctx, only: Option<&str>) -> Result<(), EeError> {
    let (out, set) = with_env(ctx, true, |env, set| {
        restore_with(ctx, env, &set.vault, only).map(|o| (o, set.clone()))
    })?;
    for (name, NameError(_, msg)) in &out.failed {
        eprintln!("ee restore: {name}: {msg}");
    }
    match out.failed.iter().map(|(_, e)| e.0).max_by_key(|c| c.code()) {
        None => {
            eprintln!(
                "restored {} file(s) from 1Password vault {}",
                out.done, set.vault
            );
            Ok(())
        }
        Some(code) => Err(EeError::new(
            code,
            format!("{} name(s) not restored", out.failed.len()),
        )),
    }
}

/// Runs `f` with an `Env` on the real `op`.
fn with_env<T>(
    ctx: &Ctx,
    interactive: bool,
    f: impl FnOnce(&mut Env, &OpSettings) -> Result<T, EeError>,
) -> Result<T, EeError> {
    let set =
        OpSettings::from_config(ctx.cfg.op.as_ref()).map_err(|m| EeError::new(Exit::Error, m))?;
    let runner = RealOp::new(set.bin.clone());
    let tty = TtyPrompt;
    let prompt: &dyn Prompt = if interactive && keycmd::tty_ok() {
        &tty
    } else {
        &NoPrompt
    };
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
    f(&mut env, &set)
}

/// Auto-sync after a store change: pushes only `names`. Best effort: one
/// warning on any failure, and the names stay in the state's `pending` list.
/// Returns true when it warned.
pub fn auto(ctx: &Ctx, names: &BTreeSet<String>) -> bool {
    if names.is_empty() {
        return false;
    }
    // Never prompts: a command that must not hang or ask twice. A locked key
    // is a failure like any other (warning, names pending).
    let r = with_env(ctx, false, |env, set| {
        sync(ctx, env, &set.vault, false, Some(names), &|_| {
            Choice::Restore
        })
    });
    let msg = match r {
        Ok(out) => match out.failed.into_iter().next() {
            Some((n, NameError(_, m))) => format!("{n}: {m}"),
            None => return false,
        },
        Err(e) => e.msg,
    };
    let line = msg.lines().next().unwrap_or_default();
    eprintln!("warning: 1Password sync failed: {line}; run `ee sync`");
    true
}

/// Refresh before use (`exec`, `decrypt`, `ls`): at most once per
/// `op.pull_interval`, one `list`, then only pulls (see `Mode::PullOnly`).
/// Never prompts, never fails the command: one warning and the local copy is
/// used. Returns true when local files changed (the caller reloads).
pub fn refresh(ctx: &Ctx) -> bool {
    let disabled = std::env::var("MAGIC_EE_NO_REFRESH").is_ok_and(|v| v == "1");
    // Only with op sync switched on (`ee op setup`; `ee op off` and manual-only
    // stores skip it).
    let on = ctx.cfg.op.is_some()
        && OpSettings::from_config(ctx.cfg.op.as_ref()).is_ok_and(|s| s.auto_sync);
    if disabled || !on {
        return false;
    }
    let r = with_env(ctx, false, |env, set| refresh_with(ctx, env, set));
    match r {
        Ok(changed) => changed,
        Err(e) => {
            let line = e.msg.lines().next().unwrap_or_default();
            eprintln!("warning: 1Password refresh failed: {line}; using the local copy");
            false
        }
    }
}

fn refresh_with(ctx: &Ctx, env: &mut Env, set: &OpSettings) -> Result<bool, EeError> {
    if set.pull_interval == 0 {
        return Ok(false);
    }
    let state = State::load(&ctx.paths.store, &set.vault)?;
    if !due(state.checked, env.now, set.pull_interval) {
        return Ok(false);
    }
    // Cheap no-prompt key check first: locked = no `op` call, no warning, no
    // stamp (the next call retries). The unlocked keys are reused by the sync;
    // exec/decrypt unlock again, which the key cache makes cheap.
    match (env.unlock)() {
        Ok(k) => env.keys = Some(k),
        Err(_) => return Ok(false),
    }
    let out = match sync_mode(
        ctx,
        env,
        &set.vault,
        false,
        None,
        &|_| Choice::Restore,
        Mode::PullOnly,
    ) {
        Ok(o) => o,
        Err(e) => {
            // Offline or `op` failing: look again only after one interval.
            let mut st = State::load(&ctx.paths.store, &set.vault)?;
            st.checked = env.now;
            let _ = (env.save)(&st, &ctx.paths.store);
            return Err(e);
        }
    };
    if let Some((n, NameError(_, m))) = out.failed.first() {
        let line = m.lines().next().unwrap_or_default();
        eprintln!("warning: 1Password refresh: {n}: {line}; using the local copy");
    }
    Ok(out.done > 0)
}

/// Number of names in the local state's `pending` list when auto-sync is on.
/// Reads `.ee_sync.json` only; never calls `op`.
pub fn pending_count(ctx: &Ctx) -> usize {
    let Ok(set) = super::op::OpSettings::from_config(ctx.cfg.op.as_ref()) else {
        return 0;
    };
    if ctx.cfg.op.is_none() || !set.auto_sync {
        return 0;
    }
    State::load(&ctx.paths.store, &set.vault).map_or(0, |s| s.pending.len())
}

/// One stderr line when files wait for a sync.
pub fn remind(ctx: &Ctx) {
    let n = pending_count(ctx);
    if n > 0 {
        eprintln!("{n} file(s) not in 1Password yet; run `ee sync`");
    }
}

fn record_pending(ctx: &Ctx, vault: &str, names: &BTreeSet<String>) {
    let dir = &ctx.paths.store;
    if let Ok(mut st) = State::load(dir, vault) {
        st.pending.extend(names.iter().cloned());
        let _ = st.save(dir);
    }
}

/// Asks on the tty what to do with a name missing locally; `--yes` or no
/// tty restores.
fn ask_tty(name: &str) -> Choice {
    let q = format!("{name}: missing locally but in 1Password");
    let opts = ["restore from 1Password", "delete remote", "skip"];
    match TtyPrompt.choose(&q, &opts) {
        Ok(Some(0)) => missing_choice("r"),
        Ok(Some(1)) => missing_choice("d"),
        _ => missing_choice("s"),
    }
}

/// Records a deliberate delete (`ee rm`, source of `ee mv`) when the store
/// has a sync state file; the next sync archives the remote item. Best effort.
pub fn tombstone(ctx: &Ctx, name: &str) {
    if !ctx.paths.store.join(STATE_FILE).exists() {
        return;
    }
    let Ok(set) = OpSettings::from_config(ctx.cfg.op.as_ref()) else {
        return;
    };
    let dir = &ctx.paths.store;
    let r = State::load(dir, &set.vault).and_then(|mut st| {
        st.deleted.insert(name.to_string());
        st.save(dir)
    });
    if let Err(e) = r {
        eprintln!("warning: could not record the delete of {name}: {}", e.msg);
    }
}

pub fn run(ctx: &Ctx, dry_run: bool, yes: bool) -> Result<(), EeError> {
    let ask: &dyn Fn(&str) -> Choice = if yes || !keycmd::tty_ok() {
        &|_| Choice::Restore
    } else {
        &ask_tty
    };
    let (out, set) = with_env(ctx, true, |env, set| {
        sync(ctx, env, &set.vault, dry_run, None, ask).map(|o| (o, set.clone()))
    })?;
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
        let decide =
            |l: Option<&str>, b: Option<&Base>, r: Option<&Remote>| super::decide(l, b, r, false);
        let base = b("aa", 3);
        // the five rows of 2.10
        assert_eq!(decide(Some("bb"), Some(&base), Some(&r(3))), Action::Push);
        assert_eq!(decide(Some("aa"), Some(&base), Some(&r(4))), Action::Pull);
        assert_eq!(
            decide(Some("bb"), Some(&base), Some(&r(4))),
            Action::Conflict
        );
        assert_eq!(decide(None, Some(&base), Some(&r(3))), Action::Pull);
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
            pending: BTreeSet::new(),
            deleted: BTreeSet::new(),
            checked: 0,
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
        // the pending list adds names (even removed ones) without double counting
        let mut sp = st.clone();
        sp.pending.insert("a".into());
        sp.pending.insert("gone".into());
        sp.pending.insert("c".into());
        let c = count_status(&local, &sp);
        assert_eq!((c.synced, c.pending), (0, 5)); // a, b, c, x-conflict-y, gone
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
    fn changed_names_diff() {
        let m = |v: &[(&str, &str)]| -> BTreeMap<String, String> {
            v.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };
        let before = m(&[("a", "1"), ("b", "2"), ("c", "3")]);
        let after = m(&[("a", "1"), ("b", "9"), ("d", "4")]);
        let want: BTreeSet<String> = ["b", "c", "d"].iter().map(|s| s.to_string()).collect();
        assert_eq!(changed_names(&before, &after), want);
        assert!(changed_names(&before, &before).is_empty());
    }

    #[test]
    fn state_round_trip() {
        let mut s = State {
            vault: "magic-ee".into(),
            files: BTreeMap::new(),
            pending: BTreeSet::new(),
            deleted: BTreeSet::new(),
            checked: 0,
        };
        s.files.insert("prod".into(), b("ab12", 7));
        s.files.insert("a b\"c".into(), b("", 0));
        let back = State::parse(&s.to_json()).unwrap();
        assert_eq!(back, s);
        assert!(State::parse("[]").is_err());
        assert!(State::parse(r#"{"vault":"v","files":{"x":{"id":1}}}"#).is_err());
        assert!(State::parse("nope").is_err());
        assert_eq!(State::parse(r#"{"vault":"v"}"#).unwrap().files.len(), 0);
        // pending: backward compatible, round-trips, omitted when empty
        assert!(State::parse(r#"{"vault":"v"}"#).unwrap().pending.is_empty());
        assert!(!s.to_json().contains("pending"));
        s.pending.insert("x".into());
        s.pending.insert("a b".into());
        assert_eq!(State::parse(&s.to_json()).unwrap(), s);
        assert!(State::parse(r#"{"vault":"v","pending":"x"}"#).is_err());
        assert!(State::parse(r#"{"vault":"v","pending":[1]}"#).is_err());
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
                ("document", "delete") => {
                    m.remove(arg(2));
                    vec![]
                }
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
            sync(&self.ctx, &mut env, "V", false, None, &|_| Choice::Restore)
                .unwrap_or_else(|e| panic!("{}", e.msg))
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

    #[test]
    fn decide_restore_remote_wins() {
        let base = b("aa", 3);
        for local in [None, Some("aa"), Some("zz")] {
            for bs in [None, Some(&base)] {
                assert_eq!(decide_restore(local, bs, Some(&r(3))), Action::Pull);
                assert_eq!(decide_restore(local, bs, None), Action::None);
            }
        }
    }

    fn restore_fixture(local: Option<&[u8]>) -> (Fixture, Vault) {
        let mut f = fixture(&[("prod", b"export A=1\n")]);
        let vault = Vault::default();
        assert!(f.sync(&vault, &real).failed.is_empty());
        let mut st = State::load(&f.ctx.paths.store, "V").unwrap();
        st.pending.insert("prod".into());
        st.save(&f.ctx.paths.store).unwrap();
        let p = f.ctx.paths.store.join(age_file("prod"));
        match local {
            Some(b) => fs::write(&p, b).unwrap(),
            None => fs::remove_file(&p).unwrap(),
        }
        (f, vault)
    }

    impl Fixture {
        fn restore(&mut self, vault: &Vault, only: Option<&str>) -> Outcome {
            let unlock = || Ok(vec![MasterKey::from_bytes([7; 32])]);
            let mut env = Env {
                client: OpClient {
                    runner: vault,
                    vault: "V".into(),
                    account: None,
                },
                unlock: &unlock,
                keys: None,
                now: 2000,
                save: &real,
            };
            restore_with(&self.ctx, &mut env, "V", only).unwrap_or_else(|e| panic!("{}", e.msg))
        }
    }

    #[test]
    fn restore_deleted_local_file() {
        let (mut f, vault) = restore_fixture(None);
        let out = f.restore(&vault, Some("prod"));
        assert!(out.failed.is_empty() && out.done == 1);
        assert_eq!(f.open("prod"), b"export A=1\n");
        assert!(!f.ctx.paths.store.join(TRASH).exists());
        // remote untouched, state consistent: a sync now does nothing
        assert_eq!(vault.0.borrow()["id1"].2, 1);
        let out = f.sync(&vault, &real);
        assert!(out.failed.is_empty() && out.done == 0);
    }

    #[test]
    fn restore_corrupt_local_file_goes_to_trash() {
        let (mut f, vault) = restore_fixture(Some(b"garbage"));
        let out = f.restore(&vault, None);
        assert!(out.failed.is_empty() && out.done == 1);
        assert_eq!(f.open("prod"), b"export A=1\n");
        let t = fs::read(f.ctx.paths.store.join(TRASH).join("prod-2000.age")).unwrap();
        assert_eq!(t, b"garbage");
        let text = fs::read_to_string(f.ctx.paths.store.join(STATE_FILE)).unwrap();
        let base = &State::parse(&text).unwrap().files["prod"];
        assert_eq!((base.id.as_str(), base.version), ("id1", 1));
        assert!(State::parse(&text).unwrap().pending.is_empty());
        let out = f.sync(&vault, &real);
        assert!(out.failed.is_empty() && out.done == 0);
    }

    #[test]
    fn restore_locked_key_changes_nothing() {
        let (mut f, vault) = restore_fixture(Some(b"garbage"));
        let unlock = || Err(EeError::new(Exit::Locked, "locked"));
        let mut env = Env {
            client: OpClient {
                runner: &vault,
                vault: "V".into(),
                account: None,
            },
            unlock: &unlock,
            keys: None,
            now: 2000,
            save: &real,
        };
        let e = restore_with(&f.ctx, &mut env, "V", None).err().unwrap();
        assert_eq!(e.code.code(), 3);
        let p = f.ctx.paths.store.join(age_file("prod"));
        assert_eq!(fs::read(p).unwrap(), b"garbage");
        assert!(!f.ctx.paths.store.join(TRASH).exists());
        f.ctx.entries.clear();
    }

    #[test]
    fn restore_unknown_name_fails() {
        let (mut f, vault) = restore_fixture(None);
        let out = f.restore(&vault, Some("nope"));
        assert_eq!(out.done, 0);
        assert!(out.failed[0].1.1.contains("not on 1Password"));
    }

    #[test]
    fn decide_tombstone() {
        let base = b("aa", 3);
        assert_eq!(
            decide(None, Some(&base), Some(&r(3)), true),
            Action::Archive
        );
        assert_eq!(decide(None, Some(&base), Some(&r(3)), false), Action::Pull);
        // a remote change beats the tombstone; other rows ignore it
        assert_eq!(decide(None, Some(&base), Some(&r(4)), true), Action::Pull);
        assert_eq!(decide(None, Some(&base), None, true), Action::Forget);
        assert_eq!(
            decide(Some("aa"), Some(&base), Some(&r(3)), true),
            Action::None
        );
    }

    #[test]
    fn missing_choice_parse() {
        assert_eq!(missing_choice("r"), Choice::Restore);
        assert_eq!(missing_choice(" D\n"), Choice::DeleteRemote);
        assert_eq!(missing_choice("s"), Choice::Skip);
        assert_eq!(missing_choice(""), Choice::Skip);
        assert_eq!(missing_choice("x"), Choice::Skip);
    }

    #[test]
    fn state_deleted_round_trip() {
        let mut s = State::parse(r#"{"vault":"v"}"#).unwrap();
        assert!(s.deleted.is_empty());
        assert!(!s.to_json().contains("deleted"));
        s.deleted.insert("old".into());
        assert_eq!(State::parse(&s.to_json()).unwrap(), s);
        assert!(State::parse(r#"{"vault":"v","deleted":"x"}"#).is_err());
    }

    #[test]
    fn manual_delete_restores_on_full_sync() {
        let (mut f, vault) = restore_fixture(None);
        let out = f.sync(&vault, &real);
        assert!(out.failed.is_empty() && out.done == 1);
        assert_eq!(f.open("prod"), b"export A=1\n");
        assert_eq!(vault.0.borrow().len(), 1);
    }

    #[test]
    fn full_sync_choice_delete_and_skip() {
        let (mut f, vault) = restore_fixture(None);
        let run = |f: &mut Fixture, c: Choice| {
            f.ctx.entries = store::list(&f.ctx.paths.store).unwrap().0;
            let unlock = || Ok(vec![MasterKey::from_bytes([7; 32])]);
            let mut env = Env {
                client: OpClient {
                    runner: &vault,
                    vault: "V".into(),
                    account: None,
                },
                unlock: &unlock,
                keys: None,
                now: 1000,
                save: &real,
            };
            sync(&f.ctx, &mut env, "V", false, None, &|_| c).unwrap_or_else(|e| panic!("{}", e.msg))
        };
        run(&mut f, Choice::Skip);
        assert!(f.files().is_empty() && vault.0.borrow().len() == 1);
        run(&mut f, Choice::DeleteRemote);
        assert!(f.files().is_empty() && vault.0.borrow().is_empty());
        assert!(
            State::load(&f.ctx.paths.store, "V")
                .unwrap()
                .files
                .is_empty()
        );
    }

    #[test]
    fn rm_tombstone_archives_and_clears() {
        let (mut f, vault) = restore_fixture(None);
        let mut st = State::load(&f.ctx.paths.store, "V").unwrap();
        st.deleted.insert("prod".into());
        st.save(&f.ctx.paths.store).unwrap();
        let only: BTreeSet<String> = ["prod".to_string()].into();
        f.ctx.entries = store::list(&f.ctx.paths.store).unwrap().0;
        let unlock = || Ok(vec![MasterKey::from_bytes([7; 32])]);
        let mut env = Env {
            client: OpClient {
                runner: &vault,
                vault: "V".into(),
                account: None,
            },
            unlock: &unlock,
            keys: None,
            now: 1000,
            save: &real,
        };
        let out = sync(&f.ctx, &mut env, "V", false, Some(&only), &|_| {
            Choice::Restore
        })
        .unwrap_or_else(|e| panic!("{}", e.msg));
        assert!(out.failed.is_empty());
        assert!(f.files().is_empty());
        assert!(vault.0.borrow().is_empty());
        let st = State::load(&f.ctx.paths.store, "V").unwrap();
        assert!(st.deleted.is_empty() && st.files.is_empty() && st.pending.is_empty());
    }

    #[test]
    fn failed_archive_keeps_tombstone_and_pending() {
        struct FailDelete(Vault);
        impl OpRunner for FailDelete {
            fn run(
                &self,
                a: &[String],
                stdin: Option<&[u8]>,
            ) -> Result<zeroize::Zeroizing<Vec<u8>>, OpError> {
                if a.get(1).map(String::as_str) == Some("delete") {
                    return Err(OpError::Failed("boom".into()));
                }
                self.0.run(a, stdin)
            }
        }
        let (mut f, vault) = restore_fixture(None);
        let mut st = State::load(&f.ctx.paths.store, "V").unwrap();
        st.deleted.insert("prod".into());
        st.save(&f.ctx.paths.store).unwrap();
        let fail = FailDelete(vault);
        let only: BTreeSet<String> = ["prod".to_string()].into();
        f.ctx.entries = store::list(&f.ctx.paths.store).unwrap().0;
        let unlock = || Ok(vec![MasterKey::from_bytes([7; 32])]);
        let mut env = Env {
            client: OpClient {
                runner: &fail,
                vault: "V".into(),
                account: None,
            },
            unlock: &unlock,
            keys: None,
            now: 1000,
            save: &real,
        };
        let out = sync(&f.ctx, &mut env, "V", false, Some(&only), &|_| {
            Choice::Restore
        })
        .unwrap_or_else(|e| panic!("{}", e.msg));
        assert_eq!(out.failed.len(), 1);
        let st = State::load(&f.ctx.paths.store, "V").unwrap();
        assert!(st.deleted.contains("prod") && st.pending.contains("prod"));
    }

    #[test]
    fn remote_counts_over_vault() {
        let mut f = fixture(&[("a", b"1"), ("b", b"2"), ("c", b"3"), ("d", b"4")]);
        let vault = Vault::default();
        f.sync(&vault, &|s, d| State::save(s, d));
        let remote_status_of = |f: &Fixture| {
            let client = OpClient {
                runner: &vault,
                vault: "V".into(),
                account: None,
            };
            remote_status(&f.ctx, &client, "V").unwrap()
        };
        assert_eq!(remote_status_of(&f), RemoteCounts::default());
        // push: local change
        let sealed = crypt::seal("a", b"new", &f.key).unwrap();
        fs::write(f.ctx.paths.store.join(age_file("a")), sealed).unwrap();
        // pull: remote change
        let id = vault
            .0
            .borrow()
            .iter()
            .find(|(_, d)| d.0 == "ee/b")
            .map(|(i, _)| i.clone())
            .unwrap();
        vault.0.borrow_mut().get_mut(&id).unwrap().2 += 1;
        // conflict: both
        let sealed = crypt::seal("c", b"new", &f.key).unwrap();
        fs::write(f.ctx.paths.store.join(age_file("c")), sealed).unwrap();
        let id = vault
            .0
            .borrow()
            .iter()
            .find(|(_, d)| d.0 == "ee/c")
            .map(|(i, _)| i.clone())
            .unwrap();
        vault.0.borrow_mut().get_mut(&id).unwrap().2 += 1;
        f.ctx.entries = store::list(&f.ctx.paths.store).unwrap().0;
        let c = remote_status_of(&f);
        assert_eq!((c.pull, c.push, c.conflicts), (1, 1, 1));
        assert_eq!(c.line(), "1 to pull, 1 to push, 1 conflicts");
    }

    #[test]
    fn remote_counts_pure_tombstone() {
        let mut st = State::default();
        st.files.insert("gone".into(), b("x", 1));
        st.deleted.insert("gone".into());
        let mut r = BTreeMap::new();
        r.insert(
            "gone".to_string(),
            Remote {
                id: "i1".into(),
                version: 1,
            },
        );
        let c = remote_counts(&BTreeMap::new(), &st, &r, &BTreeSet::new());
        assert_eq!((c.archive, c.pull), (1, 0));
        assert!(c.line().ends_with(", 1 to archive"));
    }

    #[test]
    fn remote_status_dups_and_plain_skipped() {
        let mut f = fixture(&[("a", b"1")]);
        fs::write(f.ctx.paths.store.join("p"), b"X=1\n").unwrap();
        let vault = Vault::default();
        {
            let mut m = vault.0.borrow_mut();
            m.insert("i1".into(), ("ee/d".into(), vec![1], 1));
            m.insert("i2".into(), ("ee/d".into(), vec![2], 1));
            m.insert("i3".into(), ("ee/p".into(), vec![3], 1));
        }
        f.ctx.entries = store::list(&f.ctx.paths.store).unwrap().0;
        let client = OpClient {
            runner: &vault,
            vault: "V".into(),
            account: None,
        };
        let c = remote_status(&f.ctx, &client, "V").unwrap();
        assert_eq!((c.pull, c.push, c.dups, c.plain), (0, 1, 1, 1));
        assert_eq!(
            c.line(),
            "0 to pull, 1 to push, 0 conflicts, 1 duplicates, 1 plain (run ee migrate)"
        );
    }

    #[test]
    fn remote_status_one_list_call() {
        let f = fixture(&[("a", b"1")]);
        let vault = Vault::default();
        let spy = Spy {
            inner: &vault,
            gets: RefCell::new(0),
            fail_get: true,
        };
        struct Count<'a>(&'a Spy<'a>, RefCell<Vec<Vec<String>>>);
        impl OpRunner for Count<'_> {
            fn run(
                &self,
                a: &[String],
                s: Option<&[u8]>,
            ) -> Result<zeroize::Zeroizing<Vec<u8>>, OpError> {
                self.1.borrow_mut().push(a.to_vec());
                self.0.run(a, s)
            }
        }
        let rec = Count(&spy, RefCell::new(vec![]));
        let client = OpClient {
            runner: &rec,
            vault: "V".into(),
            account: None,
        };
        let mut f = f;
        f.ctx.entries = store::list(&f.ctx.paths.store).unwrap().0;
        let c = remote_status(&f.ctx, &client, "V").unwrap();
        assert_eq!(c.push, 1);
        let calls = rec.1.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(&calls[0][..2], ["document", "list"]);
    }

    #[test]
    fn remote_stale_diff() {
        let mut st = State::default();
        st.files.insert("same".into(), b("x", 2));
        st.files.insert("newer".into(), b("x", 2));
        st.files.insert("other".into(), b("x", 2));
        let rem = |id: &str, v: u64| Remote {
            id: id.into(),
            version: v,
        };
        let mut r = BTreeMap::new();
        r.insert("same".to_string(), rem("i1", 2));
        r.insert("newer".to_string(), rem("i1", 3));
        r.insert("other".to_string(), rem("id2", 2));
        r.insert("fresh".to_string(), rem("i1", 1));
        let mut got = remote_stale(&r, &st);
        got.sort();
        assert_eq!(got, ["fresh", "newer", "other"]);
    }

    /// Counts `document get` calls; optionally fails them.
    struct Spy<'a> {
        inner: &'a Vault,
        gets: RefCell<usize>,
        fail_get: bool,
    }
    impl OpRunner for Spy<'_> {
        fn run(
            &self,
            a: &[String],
            stdin: Option<&[u8]>,
        ) -> Result<zeroize::Zeroizing<Vec<u8>>, OpError> {
            if a.get(1).map(String::as_str) == Some("get") && a.first().unwrap() == "document" {
                *self.gets.borrow_mut() += 1;
                if self.fail_get {
                    return Err(OpError::Failed("offline".into()));
                }
            }
            self.inner.run(a, stdin)
        }
    }

    /// Targeted sync of `names` through `spy`.
    fn targeted(f: &Fixture, spy: &Spy, names: &[&str]) -> Outcome {
        let only: BTreeSet<String> = names.iter().map(|s| s.to_string()).collect();
        let unlock = || Ok(vec![MasterKey::from_bytes([7; 32])]);
        let mut env = Env {
            client: OpClient {
                runner: spy,
                vault: "V".into(),
                account: None,
            },
            unlock: &unlock,
            keys: None,
            now: 3000,
            save: &real,
        };
        sync(&f.ctx, &mut env, "V", false, Some(&only), &|_| {
            panic!("never prompts")
        })
        .unwrap_or_else(|e| panic!("{}", e.msg))
    }

    /// Two synced names; another machine pushed `a` as v4.
    fn pushed_elsewhere() -> (Fixture, Vault) {
        let mut f = fixture(&[("a", b"A=1\n"), ("b", b"B=1\n")]);
        let vault = Vault::default();
        assert!(f.sync(&vault, &real).failed.is_empty());
        let sealed = crypt::seal("a", b"A=4\n", &f.key).unwrap();
        for (t, d, v) in vault.0.borrow_mut().values_mut() {
            if t == "ee/a" {
                *d = sealed.clone();
                *v = 4;
            }
        }
        (f, vault)
    }

    #[test]
    fn targeted_sync_pulls_other_machines_change() {
        let (f, vault) = pushed_elsewhere();
        fs::write(
            f.ctx.paths.store.join(age_file("b")),
            crypt::seal("b", b"B=2\n", &f.key).unwrap(),
        )
        .unwrap();
        let spy = Spy {
            inner: &vault,
            gets: RefCell::new(0),
            fail_get: false,
        };
        let out = targeted(&f, &spy, &["b"]);
        assert!(out.failed.is_empty());
        assert_eq!(f.open("a"), b"A=4\n");
        assert_eq!(f.open("b"), b"B=2\n");
        assert_eq!(*spy.gets.borrow(), 1);
        let st = State::load(&f.ctx.paths.store, "V").unwrap();
        assert_eq!(st.files["a"].version, 4);
    }

    #[test]
    fn targeted_sync_failing_pull_goes_pending() {
        let (f, vault) = pushed_elsewhere();
        let spy = Spy {
            inner: &vault,
            gets: RefCell::new(0),
            fail_get: true,
        };
        let out = targeted(&f, &spy, &["b"]);
        assert_eq!(out.failed.len(), 1);
        assert_eq!(out.failed[0].0, "a");
        assert_eq!(f.open("a"), b"A=1\n");
        let st = State::load(&f.ctx.paths.store, "V").unwrap();
        assert!(st.pending.contains("a"));
    }

    #[test]
    fn targeted_sync_unchanged_remotes_make_no_get() {
        let mut f = fixture(&[("a", b"A=1\n"), ("b", b"B=1\n")]);
        let vault = Vault::default();
        assert!(f.sync(&vault, &real).failed.is_empty());
        let spy = Spy {
            inner: &vault,
            gets: RefCell::new(0),
            fail_get: false,
        };
        let out = targeted(&f, &spy, &["b"]);
        assert!(out.failed.is_empty());
        assert_eq!(*spy.gets.borrow(), 0);
    }

    #[test]
    fn locked_key_stale_pull_skipped_and_rm_still_archives() {
        let (f, vault) = pushed_elsewhere();
        // `ee rm b`: tombstone, file gone.
        let mut st = State::load(&f.ctx.paths.store, "V").unwrap();
        st.deleted.insert("b".into());
        st.save(&f.ctx.paths.store).unwrap();
        fs::remove_file(f.ctx.paths.store.join(age_file("b"))).unwrap();
        let spy = Spy {
            inner: &vault,
            gets: RefCell::new(0),
            fail_get: false,
        };
        let only: BTreeSet<String> = ["b".to_string()].into();
        let locked = || Err(EeError::new(Exit::Locked, "locked"));
        let mut env = Env {
            client: OpClient {
                runner: &spy,
                vault: "V".into(),
                account: None,
            },
            unlock: &locked,
            keys: None,
            now: 3000,
            save: &real,
        };
        let out = sync(&f.ctx, &mut env, "V", false, Some(&only), &|_| {
            panic!("never prompts")
        })
        .unwrap_or_else(|e| panic!("{}", e.msg));
        assert!(out.failed.is_empty());
        assert!(vault.0.borrow().values().all(|(t, _, _)| t != "ee/b"));
        let st = State::load(&f.ctx.paths.store, "V").unwrap();
        assert!(st.pending.is_empty() && st.deleted.is_empty());
    }

    // ---- refresh before use

    #[test]
    fn due_table() {
        assert!(!due(0, 100, 0));
        assert!(due(0, 100, 50));
        assert!(!due(80, 100, 50));
        assert!(due(50, 100, 50));
        assert!(!due(200, 100, 50));
    }

    #[test]
    fn state_checked_back_compat() {
        let s = State::parse(r#"{"vault":"v"}"#).unwrap();
        assert_eq!(s.checked, 0);
        assert!(!s.to_json().contains("checked"));
        let t = State::parse(r#"{"vault":"v","checked":1234}"#).unwrap();
        assert_eq!(t.checked, 1234);
        assert_eq!(State::parse(&t.to_json()).unwrap(), t);
        assert!(State::parse(r#"{"vault":"v","checked":"x"}"#).is_err());
    }

    /// Logs every call as "<a0> <a1>".
    struct Log<'a> {
        inner: &'a Vault,
        calls: RefCell<Vec<String>>,
    }
    impl OpRunner for Log<'_> {
        fn run(
            &self,
            a: &[String],
            stdin: Option<&[u8]>,
        ) -> Result<zeroize::Zeroizing<Vec<u8>>, OpError> {
            self.calls.borrow_mut().push(a[..2].join(" "));
            self.inner.run(a, stdin)
        }
    }

    fn log_of(vault: &Vault) -> Log<'_> {
        Log {
            inner: vault,
            calls: RefCell::new(vec![]),
        }
    }

    fn settings(interval: u64) -> OpSettings {
        let mut s = OpSettings::from_config(None).unwrap();
        s.vault = "V".into();
        s.pull_interval = interval;
        s
    }

    fn refresh_in(
        f: &Fixture,
        log: &Log,
        now: u64,
        interval: u64,
        unlock: &dyn Fn() -> Result<Vec<MasterKey>, EeError>,
    ) -> Result<bool, EeError> {
        let mut env = Env {
            client: OpClient {
                runner: log,
                vault: "V".into(),
                account: None,
            },
            unlock,
            keys: None,
            now,
            save: &real,
        };
        refresh_with(&f.ctx, &mut env, &settings(interval))
    }

    fn ok_keys() -> Result<Vec<MasterKey>, EeError> {
        Ok(vec![MasterKey::from_bytes([7; 32])])
    }

    fn put(f: &Fixture, name: &str, body: &[u8]) {
        let sealed = crypt::seal(name, body, &f.key).unwrap();
        fs::write(f.ctx.paths.store.join(age_file(name)), sealed).unwrap();
    }

    fn remote_set(vault: &Vault, f: &Fixture, name: &str, body: &[u8], v: u64) {
        let sealed = crypt::seal(name, body, &f.key).unwrap();
        let title = format!("ee/{name}");
        for (t, d, ver) in vault.0.borrow_mut().values_mut() {
            if *t == title {
                *d = sealed.clone();
                *ver = v;
            }
        }
    }

    #[test]
    fn refresh_pull_only_never_pushes_archives_or_creates() {
        let mut f = fixture(&[("a", b"A=1\n"), ("b", b"B=1\n"), ("c", b"C=1\n")]);
        let vault = Vault::default();
        assert!(f.sync(&vault, &real).failed.is_empty());
        // push candidate, archive candidate (tombstone), create candidate, remote change
        put(&f, "a", b"A=2\n");
        fs::remove_file(f.ctx.paths.store.join(age_file("c"))).unwrap();
        let mut st = State::load(&f.ctx.paths.store, "V").unwrap();
        st.deleted.insert("c".into());
        st.save(&f.ctx.paths.store).unwrap();
        put(&f, "d", b"D=1\n");
        remote_set(&vault, &f, "b", b"B=9\n", 5);
        f.ctx.entries = store::list(&f.ctx.paths.store).unwrap().0;
        let log = log_of(&vault);
        assert!(refresh_in(&f, &log, 5000, 100, &ok_keys).unwrap());
        assert_eq!(log.calls.borrow().join(","), "document list,document get");
        assert_eq!(f.open("b"), b"B=9\n");
        assert_eq!(f.open("a"), b"A=2\n");
        let st = State::load(&f.ctx.paths.store, "V").unwrap();
        assert_eq!(st.checked, 5000);
        assert!(st.deleted.contains("c"));
        assert_eq!(vault.0.borrow().len(), 3);
    }

    /// Syncs through a recording runner; returns the calls as "<a0> <a1>".
    fn counted(f: &mut Fixture, vault: &Vault, only: Option<&[&str]>) -> Vec<String> {
        f.ctx.entries = store::list(&f.ctx.paths.store).unwrap().0;
        let log = log_of(vault);
        let only: Option<BTreeSet<String>> =
            only.map(|n| n.iter().map(|s| s.to_string()).collect());
        let unlock = || Ok(vec![MasterKey::from_bytes([7; 32])]);
        let mut env = Env {
            client: OpClient {
                runner: &log,
                vault: "V".into(),
                account: None,
            },
            unlock: &unlock,
            keys: None,
            now: 4000,
            save: &real,
        };
        let out = sync(&f.ctx, &mut env, "V", false, only.as_ref(), &|_| {
            Choice::Restore
        })
        .unwrap_or_else(|e| panic!("{}", e.msg));
        assert!(out.failed.is_empty());
        drop(env);
        log.calls.into_inner()
    }

    #[test]
    fn op_call_counts_per_scenario() {
        let mut f = fixture(&[("a", b"A=1\n"), ("b", b"B=1\n"), ("c", b"C=1\n")]);
        let vault = Vault::default();
        assert!(f.sync(&vault, &real).failed.is_empty());
        let list = "document list";

        // no change: exactly the list; targeted with unchanged remotes too
        assert_eq!(counted(&mut f, &vault, None), [list]);
        assert_eq!(counted(&mut f, &vault, Some(&["a"])), [list]);

        // Create: list + create + item get
        put(&f, "d", b"D=1\n");
        assert_eq!(
            counted(&mut f, &vault, None),
            [list, "document create", "item get"]
        );

        // Push: list + item get (guard) + edit + item get
        put(&f, "a", b"A=2\n");
        assert_eq!(
            counted(&mut f, &vault, None),
            [list, "item get", "document edit", "item get"]
        );

        // Pull: list + get
        remote_set(&vault, &f, "b", b"B=9\n", 9);
        assert_eq!(counted(&mut f, &vault, None), [list, "document get"]);

        // Archive: list + item get + delete
        fs::remove_file(f.ctx.paths.store.join(age_file("c"))).unwrap();
        let mut st = State::load(&f.ctx.paths.store, "V").unwrap();
        st.deleted.insert("c".into());
        st.save(&f.ctx.paths.store).unwrap();
        assert_eq!(
            counted(&mut f, &vault, None),
            [list, "item get", "document delete"]
        );

        // Trash: remote gone, local unchanged -> list only
        vault.0.borrow_mut().retain(|_, (t, _, _)| t != "ee/d");
        assert_eq!(counted(&mut f, &vault, None), [list]);
        assert!(!f.files().contains(&age_file("d")));

        // Forget: local gone and remote gone -> list only
        fs::remove_file(f.ctx.paths.store.join(age_file("b"))).unwrap();
        vault.0.borrow_mut().retain(|_, (t, _, _)| t != "ee/b");
        assert_eq!(counted(&mut f, &vault, None), [list]);
    }

    #[test]
    fn refresh_conflict_saves_copy_and_keeps_local() {
        let mut f = fixture(&[("a", b"A=1\n")]);
        let vault = Vault::default();
        assert!(f.sync(&vault, &real).failed.is_empty());
        put(&f, "a", b"A=local\n");
        remote_set(&vault, &f, "a", b"A=remote\n", 4);
        f.ctx.entries = store::list(&f.ctx.paths.store).unwrap().0;
        let log = log_of(&vault);
        refresh_in(&f, &log, 5000, 100, &ok_keys).unwrap();
        assert_eq!(f.open("a"), b"A=local\n");
        let copies: Vec<String> = f
            .files()
            .into_iter()
            .filter(|n| n.contains("-conflict-"))
            .collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(f.open(copies[0].trim_end_matches(".age")), b"A=remote\n");
        let calls = log.calls.borrow().join(",");
        assert!(
            !calls.contains("edit") && !calls.contains("create"),
            "{calls}"
        );
    }

    #[test]
    fn refresh_not_due_and_interval_zero_make_no_calls() {
        let mut f = fixture(&[("a", b"A=1\n")]);
        let vault = Vault::default();
        assert!(f.sync(&vault, &real).failed.is_empty());
        let log = log_of(&vault);
        assert!(!refresh_in(&f, &log, 5000, 100, &ok_keys).unwrap());
        assert_eq!(log.calls.borrow().len(), 1);
        assert!(!refresh_in(&f, &log, 5050, 100, &ok_keys).unwrap());
        assert!(!refresh_in(&f, &log, 99999, 0, &ok_keys).unwrap());
        assert_eq!(log.calls.borrow().len(), 1);
        assert!(!refresh_in(&f, &log, 5100, 100, &ok_keys).unwrap());
        assert_eq!(log.calls.borrow().len(), 2);
    }

    #[test]
    fn refresh_locked_is_quiet_makes_no_calls_and_stays_due() {
        let (f, vault) = pushed_elsewhere();
        let log = log_of(&vault);
        let locked = || Err(EeError::new(Exit::Locked, "locked"));
        assert!(!refresh_in(&f, &log, 5000, 100, &locked).unwrap());
        assert!(log.calls.borrow().is_empty());
        assert_eq!(f.open("a"), b"A=1\n");
        // the setup sync stamped 1000; the skipped refresh did not move it
        assert_eq!(State::load(&f.ctx.paths.store, "V").unwrap().checked, 1000);
    }

    struct Down;
    impl OpRunner for Down {
        fn run(
            &self,
            _: &[String],
            _: Option<&[u8]>,
        ) -> Result<zeroize::Zeroizing<Vec<u8>>, OpError> {
            Err(OpError::Failed("offline".into()))
        }
    }

    #[test]
    fn refresh_offline_errors_once_per_interval() {
        let (f, _vault) = pushed_elsewhere();
        let mut env = Env {
            client: OpClient {
                runner: &Down,
                vault: "V".into(),
                account: None,
            },
            unlock: &ok_keys,
            keys: None,
            now: 5000,
            save: &real,
        };
        assert!(refresh_with(&f.ctx, &mut env, &settings(100)).is_err());
        assert_eq!(State::load(&f.ctx.paths.store, "V").unwrap().checked, 5000);
        env.now = 5050;
        assert!(!refresh_with(&f.ctx, &mut env, &settings(100)).unwrap());
    }

    #[test]
    fn refresh_public_needs_op_auto_sync() {
        let mut f = fixture(&[("a", b"A=1\n")]);
        assert!(!refresh(&f.ctx));
        f.ctx.cfg.op = Some(serde_json::json!({"bin": "/nonexistent/op", "auto_sync": false}));
        assert!(!refresh(&f.ctx));
        assert!(!f.ctx.paths.store.join(STATE_FILE).exists());
    }

    #[test]
    fn stale_tombstone_is_dropped() {
        let mut f = fixture(&[]);
        let vault = Vault::default();
        let mut st = State::load(&f.ctx.paths.store, "V").unwrap();
        st.deleted.insert("ghost".into());
        st.save(&f.ctx.paths.store).unwrap();
        assert!(f.sync(&vault, &real).failed.is_empty());
        assert!(
            State::load(&f.ctx.paths.store, "V")
                .unwrap()
                .deleted
                .is_empty()
        );
    }
}
