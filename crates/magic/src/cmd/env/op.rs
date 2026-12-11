//! 1Password CLI (`op`) runner, argv builders and parsers (feature onepassword).
//!
//! Data (keys, ciphertext) only travels on stdin and stdout, never in argv.
//! `ee key store --op` lives here; `ee sync` builds on [`OpClient`].

use std::fmt;
use std::io::{self, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use age::secrecy::ExposeSecret;
use zeroize::Zeroizing;

use super::Ctx;
use super::emit::{EeError, Exit};
use super::key;
use super::keycmd::{self, NoPrompt};
use super::store;
use super::unlock::{KeyCache, Prompt};

/// Timeout of one `op` call.
pub const OP_TIMEOUT: Duration = Duration::from_secs(30);
/// Default vault of `ee key store --op`.
pub const KEY_VAULT: &str = "Private";
/// Default vault of `ee sync`.
pub const SYNC_VAULT: &str = "magic-ee";
/// Largest stdout accepted (a sealed file plus room for a list).
const OUT_MAX: usize = super::crypt::MAX_LEN + (4 << 20);
/// Largest stderr kept.
const ERR_MAX: usize = 16 << 10;

/// Why an `op` call failed. Texts never carry stdin data.
#[derive(Debug, PartialEq, Eq)]
pub enum OpError {
    /// The binary could not be started.
    Missing(String),
    SignedOut,
    Timeout,
    /// Non-zero exit; first line of stderr.
    Failed(String),
    Io(String),
    /// Output was not what the command promises.
    Parse(String),
}

impl fmt::Display for OpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpError::Missing(m) => write!(f, "cannot run the 1Password CLI: {m}"),
            OpError::SignedOut => write!(
                f,
                "1Password CLI is not signed in: unlock the 1Password app (app integration) or run `eval $(op signin)`; or set OP_SERVICE_ACCOUNT_TOKEN"
            ),
            OpError::Timeout => write!(
                f,
                "1Password CLI timed out after {} s",
                OP_TIMEOUT.as_secs()
            ),
            OpError::Failed(m) => write!(f, "1Password CLI failed: {m}"),
            OpError::Io(m) => write!(f, "1Password CLI: {m}"),
            OpError::Parse(m) => write!(f, "1Password CLI output: {m}"),
        }
    }
}

pub trait OpRunner {
    /// Runs `op <args>`, feeding `stdin`; returns stdout.
    fn run(&self, args: &[String], stdin: Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>, OpError>;
}

/// One document item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub version: u64,
}

fn words(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn with_account(mut v: Vec<String>, account: Option<&str>) -> Vec<String> {
    if let Some(a) = account {
        v.push("--account".into());
        v.push(a.into());
    }
    v
}

/// `document create -`: the body comes on stdin.
pub fn argv_create(title: &str, vault: &str, account: Option<&str>) -> Vec<String> {
    let v = words(&[
        "document", "create", "-", "--title", title, "--vault", vault, "--format", "json",
    ]);
    with_account(v, account)
}

/// `document edit <id> -`: the body comes on stdin.
pub fn argv_edit(id: &str, vault: &str, account: Option<&str>) -> Vec<String> {
    with_account(
        words(&["document", "edit", id, "-", "--vault", vault]),
        account,
    )
}

/// `document get <id>`: the body goes to stdout.
pub fn argv_get(id: &str, vault: &str, account: Option<&str>) -> Vec<String> {
    with_account(words(&["document", "get", id, "--vault", vault]), account)
}

pub fn argv_list(vault: &str, account: Option<&str>) -> Vec<String> {
    with_account(
        words(&["document", "list", "--vault", vault, "--format", "json"]),
        account,
    )
}

/// Archives (never purges) the item.
pub fn argv_delete(id: &str, vault: &str, account: Option<&str>) -> Vec<String> {
    with_account(
        words(&["document", "delete", id, "--archive", "--vault", vault]),
        account,
    )
}

/// Item metadata (version) without the body.
pub fn argv_item(id: &str, vault: &str, account: Option<&str>) -> Vec<String> {
    with_account(
        words(&["item", "get", id, "--vault", vault, "--format", "json"]),
        account,
    )
}

/// The `key_cmd` that reads the stored key back.
pub fn key_cmd(bin: &str, id: &str, vault: &str, account: Option<&str>) -> Vec<String> {
    let mut v = vec![bin.to_string()];
    v.extend(argv_get(id, vault, account));
    v
}

/// `whoami`: succeeds when signed in.
pub fn argv_whoami(account: Option<&str>) -> Vec<String> {
    with_account(words(&["whoami", "--format", "json"]), account)
}

pub fn argv_vault_get(name: &str, account: Option<&str>) -> Vec<String> {
    with_account(words(&["vault", "get", name, "--format", "json"]), account)
}

pub fn argv_vault_create(name: &str, account: Option<&str>) -> Vec<String> {
    with_account(
        words(&["vault", "create", name, "--format", "json"]),
        account,
    )
}

/// A failed `vault get` because the vault does not exist.
pub fn is_missing_vault(e: &OpError) -> bool {
    matches!(e, OpError::Failed(m) if m.contains("isn't a vault"))
}

/// A failed call from its stderr.
pub fn classify_failure(stderr: &str) -> OpError {
    let low = stderr.to_lowercase();
    if low.contains("signed in") || low.contains("session expired") {
        return OpError::SignedOut;
    }
    let first = stderr.lines().map(str::trim).find(|l| !l.is_empty());
    let mut msg = first.unwrap_or("no message").to_string();
    if msg.len() > 300 {
        let mut end = 300;
        while !msg.is_char_boundary(end) {
            end -= 1;
        }
        msg.truncate(end);
    }
    OpError::Failed(msg)
}

fn item_from(v: &serde_json::Value) -> Result<Item, OpError> {
    let o = v
        .as_object()
        .ok_or_else(|| OpError::Parse("item is not an object".into()))?;
    let id = o
        .get("id")
        .or_else(|| o.get("uuid"))
        .and_then(|i| i.as_str())
        .filter(|i| !i.is_empty())
        .ok_or_else(|| OpError::Parse("item has no id".into()))?;
    let title = o.get("title").and_then(|t| t.as_str()).unwrap_or_default();
    let version = o.get("version").and_then(|n| n.as_u64()).unwrap_or(0);
    Ok(Item {
        id: id.into(),
        title: title.into(),
        version,
    })
}

/// Output of `document create` (`uuid`) or `item get` (`id`, `title`, `version`).
pub fn parse_item(json: &[u8]) -> Result<Item, OpError> {
    let v: serde_json::Value =
        serde_json::from_slice(json).map_err(|e| OpError::Parse(e.to_string()))?;
    item_from(&v)
}

/// Output of `document list`; empty output = no items.
pub fn parse_list(json: &[u8]) -> Result<Vec<Item>, OpError> {
    if json.iter().all(u8::is_ascii_whitespace) {
        return Ok(vec![]);
    }
    let v: serde_json::Value =
        serde_json::from_slice(json).map_err(|e| OpError::Parse(e.to_string()))?;
    v.as_array()
        .ok_or_else(|| OpError::Parse("list is not an array".into()))?
        .iter()
        .map(item_from)
        .collect()
}

/// `op` settings from the `op` object of `config.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpSettings {
    /// `op.bin`, default `op` from `PATH`.
    pub bin: String,
    pub account: Option<String>,
    /// `op.vault`: the `ee sync` vault.
    pub vault: String,
    /// `op.key_vault`: the `ee key store --op` vault.
    pub key_vault: String,
    /// `op.auto_sync`: set by `ee op setup`, cleared by `ee op off`.
    pub auto_sync: bool,
    /// `op.pull_interval`: seconds between refreshes before use (0 = off).
    pub pull_interval: u64,
}

/// Default `op.pull_interval`: one day.
pub const PULL_INTERVAL: u64 = 86400;

impl OpSettings {
    pub fn from_config(v: Option<&serde_json::Value>) -> Result<OpSettings, String> {
        let mut s = OpSettings {
            bin: "op".into(),
            account: None,
            vault: SYNC_VAULT.into(),
            key_vault: KEY_VAULT.into(),
            auto_sync: false,
            pull_interval: PULL_INTERVAL,
        };
        let Some(v) = v else { return Ok(s) };
        let o = v.as_object().ok_or("config.json: op must be an object")?;
        let get = |k: &str| -> Result<Option<String>, String> {
            match o.get(k) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::String(x)) if !x.is_empty() => Ok(Some(x.clone())),
                Some(_) => Err(format!("config.json: op.{k} must be a non-empty string")),
            }
        };
        if let Some(b) = get("bin")? {
            s.bin = b;
        }
        s.account = get("account")?;
        if let Some(x) = get("vault")? {
            s.vault = x;
        }
        if let Some(x) = get("key_vault")? {
            s.key_vault = x;
        }
        match o.get("auto_sync") {
            None | Some(serde_json::Value::Null) => {}
            Some(serde_json::Value::Bool(b)) => s.auto_sync = *b,
            Some(_) => return Err("config.json: op.auto_sync must be true or false".into()),
        }
        match o.get("pull_interval") {
            None | Some(serde_json::Value::Null) => {}
            Some(x) => {
                s.pull_interval = x
                    .as_u64()
                    .ok_or("config.json: op.pull_interval must be a number of seconds (0 = off)")?
            }
        }
        Ok(s)
    }
}

/// The `op` object with `vault`, `auto_sync` and (when given) `account` set;
/// every other key stays.
pub fn merge_op_config(
    old: Option<&serde_json::Value>,
    vault: &str,
    account: Option<&str>,
    auto_sync: bool,
) -> serde_json::Value {
    let mut m = old.and_then(|v| v.as_object().cloned()).unwrap_or_default();
    m.insert("vault".into(), vault.into());
    if let Some(a) = account {
        m.insert("account".into(), a.into());
    }
    m.insert("auto_sync".into(), auto_sync.into());
    serde_json::Value::Object(m)
}

/// Makes sure vault `name` exists; true = created now.
pub fn ensure_vault(
    runner: &dyn OpRunner,
    name: &str,
    account: Option<&str>,
) -> Result<bool, OpError> {
    match runner.run(&argv_vault_get(name, account), None) {
        Ok(_) => Ok(false),
        Err(e) if is_missing_vault(&e) => runner
            .run(&argv_vault_create(name, account), None)
            .map(|_| true),
        Err(e) => Err(e),
    }
}

/// Runs the real binary: no shell, environment inherited minus `MAGIC_EE_KEY*`.
pub struct RealOp {
    pub bin: String,
    pub timeout: Duration,
    /// Own process group (killed as a whole on timeout). Only without a
    /// terminal: a background group cannot prompt on the tty (SIGTTIN).
    pub new_group: bool,
}

impl RealOp {
    /// `op` at `bin` with the default timeout; group mode from the terminal.
    pub fn new(bin: String) -> RealOp {
        RealOp {
            bin,
            timeout: OP_TIMEOUT,
            new_group: own_group(super::keycmd::tty_ok()),
        }
    }
}

/// Whether `op` gets its own process group.
pub fn own_group(tty: bool) -> bool {
    !tty
}

/// Parent pid from a `/proc/<pid>/stat` line (the comm field may hold `)`).
fn stat_ppid(stat: &str) -> Option<i32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// Every descendant of `root` in a `(pid, ppid)` table.
fn descendants(root: i32, procs: &[(i32, i32)]) -> Vec<i32> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::from([root]);
    let mut todo = vec![root];
    while let Some(p) = todo.pop() {
        for &(pid, ppid) in procs {
            if ppid == p && seen.insert(pid) {
                out.push(pid);
                todo.push(pid);
            }
        }
    }
    out
}

/// `(pid, ppid)` of every process (Linux `/proc`; empty elsewhere).
/// `/proc/<pid>/task/*/children` needs CONFIG_PROC_CHILDREN, so read `stat`.
fn proc_table() -> Vec<(i32, i32)> {
    let Ok(rd) = std::fs::read_dir("/proc") else {
        return vec![];
    };
    rd.flatten()
        .filter_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            Some((pid, stat_ppid(&stat)?))
        })
        .collect()
}

/// Appends to a secret buffer without leaving copies behind: a growing `Vec`
/// would realloc and free the old block unzeroed, so a full buffer moves into
/// a fresh `Zeroizing` one and the old one is wiped on drop.
fn append_secret(buf: &mut Zeroizing<Vec<u8>>, data: &[u8], max: usize) {
    if buf.capacity() - buf.len() < data.len() {
        let want = (buf.len() + data.len())
            .max(buf.capacity() * 2)
            .max(64 << 10)
            .min(max.max(buf.len() + data.len()));
        let mut grown = Zeroizing::new(Vec::with_capacity(want));
        grown.extend_from_slice(buf);
        *buf = grown;
    }
    buf.extend_from_slice(data);
}

/// Reads up to `max + 1` bytes (so the caller sees "too large"), then drains.
fn read_capped(mut r: impl Read, max: usize) -> io::Result<Zeroizing<Vec<u8>>> {
    let limit = max + 1;
    let mut buf = Zeroizing::new(Vec::new());
    let mut chunk = Zeroizing::new([0u8; 16 << 10]);
    while buf.len() < limit {
        let room = (limit - buf.len()).min(chunk.len());
        let n = match r.read(&mut chunk[..room]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        append_secret(&mut buf, &chunk[..n], limit);
    }
    // Drain the rest so the child never blocks on a full pipe.
    io::copy(&mut r, &mut io::sink())?;
    Ok(buf)
}

impl OpRunner for RealOp {
    fn run(&self, args: &[String], stdin: Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>, OpError> {
        let deadline = Instant::now() + self.timeout;
        let mut cmd = Command::new(&self.bin);
        cmd.args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if self.new_group {
            cmd.process_group(0);
        }
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("MAGIC_EE_KEY") {
                cmd.env_remove(&k);
            }
        }
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                OpError::Missing(format!("{} not found", self.bin))
            } else {
                OpError::Missing(format!("{}: {e}", self.bin))
            }
        })?;
        if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
            let data = Zeroizing::new(data.to_vec());
            std::thread::spawn(move || {
                // A child that exits early closes the pipe; its status tells.
                let _ = pipe.write_all(&data);
            });
        }
        let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) else {
            kill(&mut child, self.new_group);
            return Err(OpError::Io("no pipes".into()));
        };
        let (otx, orx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = otx.send(read_capped(out, OUT_MAX));
        });
        let (etx, erx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = etx.send(read_capped(err, ERR_MAX));
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(None) => {
                    kill(&mut child, self.new_group);
                    return Err(OpError::Timeout);
                }
                Err(e) => {
                    kill(&mut child, self.new_group);
                    return Err(OpError::Io(format!("wait: {e}")));
                }
            }
        };
        let left = deadline.saturating_duration_since(Instant::now()) + Duration::from_secs(1);
        let out = match orx.recv_timeout(left) {
            Ok(Ok(b)) => b,
            Ok(Err(e)) => return Err(OpError::Io(format!("reading output: {e}"))),
            Err(_) => return Err(OpError::Timeout),
        };
        let err = erx
            .recv_timeout(Duration::from_secs(1))
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        if !status.success() {
            return Err(classify_failure(&String::from_utf8_lossy(&err)));
        }
        if out.len() > OUT_MAX {
            return Err(OpError::Parse(format!(
                "output larger than {} MiB",
                OUT_MAX >> 20
            )));
        }
        Ok(out)
    }
}

/// Kills the child and its helpers, then reaps it: the whole group when it
/// leads one, else every descendant found in `/proc` (stopped first, so none
/// can fork away while the tree is read).
fn kill(child: &mut Child, new_group: bool) {
    use nix::sys::signal::{Signal, kill as signal, killpg};
    use nix::unistd::Pid;
    if let Ok(pid) = i32::try_from(child.id()) {
        if new_group {
            let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
        } else {
            let _ = signal(Pid::from_raw(pid), Signal::SIGSTOP);
            for d in descendants(pid, &proc_table()) {
                let _ = signal(Pid::from_raw(d), Signal::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Document calls against one vault.
pub struct OpClient<'a> {
    pub runner: &'a dyn OpRunner,
    pub vault: String,
    pub account: Option<String>,
}

impl OpClient<'_> {
    fn acc(&self) -> Option<&str> {
        self.account.as_deref()
    }

    /// New document `title` holding `data`; the item has no version yet (0).
    pub fn create(&self, title: &str, data: &[u8]) -> Result<Item, OpError> {
        let out = self
            .runner
            .run(&argv_create(title, &self.vault, self.acc()), Some(data))?;
        let mut item = parse_item(&out)?;
        if item.title.is_empty() {
            item.title = title.into();
        }
        Ok(item)
    }

    pub fn edit(&self, id: &str, data: &[u8]) -> Result<(), OpError> {
        self.runner
            .run(&argv_edit(id, &self.vault, self.acc()), Some(data))
            .map(drop)
    }

    pub fn get(&self, id: &str) -> Result<Zeroizing<Vec<u8>>, OpError> {
        self.runner
            .run(&argv_get(id, &self.vault, self.acc()), None)
    }

    /// Metadata with the current version.
    pub fn item(&self, id: &str) -> Result<Item, OpError> {
        parse_item(
            &self
                .runner
                .run(&argv_item(id, &self.vault, self.acc()), None)?,
        )
    }

    pub fn list(&self) -> Result<Vec<Item>, OpError> {
        parse_list(&self.runner.run(&argv_list(&self.vault, self.acc()), None)?)
    }

    pub fn archive(&self, id: &str) -> Result<(), OpError> {
        self.runner
            .run(&argv_delete(id, &self.vault, self.acc()), None)
            .map(drop)
    }
}

pub fn op_err(e: OpError) -> EeError {
    EeError::new(Exit::Error, e.to_string())
}

/// `ee key store --op`: saves the key list as a Document and points `key_cmd` at it.
pub fn key_store(
    ctx: &mut Ctx,
    prompt: &dyn Prompt,
    cache: &dyn KeyCache,
    runner: &dyn OpRunner,
    set: &OpSettings,
) -> Result<(), EeError> {
    let keys = keycmd::unlock_keys(ctx, prompt, cache)?;
    let id = ctx.cfg.keyid.clone().unwrap_or_else(|| keys[0].id());
    let text = key::format_list(&keys);
    let client = OpClient {
        runner,
        vault: set.key_vault.clone(),
        account: set.account.clone(),
    };
    let item = client
        .create(
            &format!("magic ee key {id}"),
            text.expose_secret().as_bytes(),
        )
        .map_err(op_err)?;
    let argv = key_cmd(&set.bin, &item.id, &set.key_vault, set.account.as_deref());
    if ctx.cfg.key_cmd.as_ref().is_some_and(|old| *old != argv) {
        eprintln!("warning: replacing the previous key_cmd");
    }
    ctx.cfg.key_cmd = Some(argv);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&ctx.paths.store)
        .and_then(|()| store::write_state(&ctx.paths.store, "config.json", &ctx.cfg.to_json()))
        .map_err(|e| {
            EeError::new(
                Exit::Error,
                format!(
                    "stored the key in 1Password (item {}), but writing config.json failed: {e}",
                    item.id
                ),
            )
        })?;
    eprintln!(
        "stored key {id} in 1Password (vault {}, item {}); key_cmd now reads it",
        set.key_vault, item.id
    );
    Ok(())
}

/// Entry from the dispatch: real `op`, settings from the config.
pub fn run_key_store(
    ctx: &mut Ctx,
    prompt: &dyn Prompt,
    cache: &dyn KeyCache,
) -> Result<(), EeError> {
    let set =
        OpSettings::from_config(ctx.cfg.op.as_ref()).map_err(|m| EeError::new(Exit::Error, m))?;
    let runner = RealOp::new(set.bin.clone());
    let prompt: &dyn Prompt = if keycmd::tty_ok() { prompt } else { &NoPrompt };
    key_store(ctx, prompt, cache, &runner, &set)
}

fn setup_err(e: OpError) -> EeError {
    match e {
        OpError::Missing(m) if m.ends_with("not found") => EeError::new(
            Exit::Error,
            "1Password CLI `op` not found; install it (https://developer.1password.com/docs/cli/get-started/) \
             or set op.bin in config.json",
        ),
        e => op_err(e),
    }
}

fn save_config(ctx: &Ctx) -> Result<(), EeError> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&ctx.paths.store)
        .and_then(|()| store::write_state(&ctx.paths.store, "config.json", &ctx.cfg.to_json()))
        .map_err(|e| EeError::new(Exit::Error, format!("writing config.json failed: {e}")))
}

/// `ee op setup`: vault, config, key, first sync.
pub fn run_setup(
    ctx: &mut Ctx,
    vault: Option<String>,
    account: Option<String>,
    no_key: bool,
    prompt: &dyn Prompt,
    cache: &dyn KeyCache,
) -> Result<(), EeError> {
    let set =
        OpSettings::from_config(ctx.cfg.op.as_ref()).map_err(|m| EeError::new(Exit::Error, m))?;
    let vault = vault.unwrap_or_else(|| set.vault.clone());
    let account = account.or_else(|| set.account.clone());
    let runner = RealOp::new(set.bin.clone());
    runner
        .run(&argv_whoami(account.as_deref()), None)
        .map_err(setup_err)?;
    let created = ensure_vault(&runner, &vault, account.as_deref()).map_err(setup_err)?;
    eprintln!(
        "vault {vault}: {}",
        if created { "created" } else { "already exists" }
    );
    ctx.cfg.op = Some(merge_op_config(
        ctx.cfg.op.as_ref(),
        &vault,
        account.as_deref(),
        true,
    ));
    save_config(ctx)?;
    eprintln!("config.json: op.vault = {vault}, op.auto_sync = true");
    if !no_key {
        run_key_store(ctx, prompt, cache).map_err(|e| {
            EeError::new(
                e.code,
                format!(
                    "{}\nsetup saved the config; rerun `ee op setup` or `ee key store --op` \
                     once the key can be stored",
                    e.msg
                ),
            )
        })?;
    }
    super::sync::run(ctx, false, true)
}

/// `ee op status`: config, vault reachability, local counts.
pub fn run_status(ctx: &Ctx, remote: bool) -> Result<(), EeError> {
    if ctx.cfg.op.is_none() {
        return Err(EeError::new(
            Exit::Error,
            "1Password sync is not set up; run `ee op setup`",
        ));
    }
    if remote {
        return super::sync::run_remote_status(ctx);
    }
    let set =
        OpSettings::from_config(ctx.cfg.op.as_ref()).map_err(|m| EeError::new(Exit::Error, m))?;
    eprintln!("vault: {}", set.vault);
    eprintln!("account: {}", set.account.as_deref().unwrap_or("(default)"));
    eprintln!("auto_sync: {}", set.auto_sync);
    let counts = super::sync::local_counts(ctx, &set.vault)?;
    eprintln!(
        "files: {} synced, {} pending, {} conflicts",
        counts.synced, counts.pending, counts.conflicts
    );
    if counts.plain > 0 {
        eprintln!("plain (not synced, run ee migrate): {}", counts.plain);
    }
    super::sync::remind(ctx);
    let runner = RealOp::new(set.bin.clone());
    match runner.run(&argv_vault_get(&set.vault, set.account.as_deref()), None) {
        Ok(_) => {
            eprintln!("vault reachable: yes");
            Ok(())
        }
        Err(e) => {
            eprintln!("vault reachable: no");
            Err(setup_err(e))
        }
    }
}

/// `ee op off`: auto_sync = false, everything else stays.
pub fn run_off(ctx: &mut Ctx) -> Result<(), EeError> {
    let Some(old) = ctx.cfg.op.as_ref().and_then(|v| v.as_object()) else {
        eprintln!("1Password sync is not set up; nothing to turn off");
        return Ok(());
    };
    let mut m = old.clone();
    m.insert("auto_sync".into(), false.into());
    ctx.cfg.op = Some(serde_json::Value::Object(m));
    save_config(ctx)?;
    eprintln!("op.auto_sync = false; `ee sync` still works by hand");
    Ok(())
}

#[cfg(test)]
pub(super) mod fake {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use zeroize::Zeroizing;

    use super::{OpError, OpRunner};

    /// One recorded call: argv and stdin.
    pub type Call = (Vec<String>, Option<Vec<u8>>);

    /// Records every call and answers from a script (default: empty output).
    #[derive(Default)]
    pub struct FakeOp {
        pub calls: RefCell<Vec<Call>>,
        pub replies: RefCell<VecDeque<Result<Vec<u8>, OpError>>>,
    }

    impl FakeOp {
        pub fn reply(self, r: Result<&[u8], OpError>) -> Self {
            self.replies.borrow_mut().push_back(r.map(<[u8]>::to_vec));
            self
        }
    }

    impl OpRunner for FakeOp {
        fn run(
            &self,
            args: &[String],
            stdin: Option<&[u8]>,
        ) -> Result<Zeroizing<Vec<u8>>, OpError> {
            self.calls
                .borrow_mut()
                .push((args.to_vec(), stdin.map(<[u8]>::to_vec)));
            match self.replies.borrow_mut().pop_front() {
                Some(r) => r.map(Zeroizing::new),
                None => Ok(Zeroizing::new(Vec::new())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::fake::FakeOp;
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn argv_builders_are_exact() {
        assert_eq!(
            argv_create("ee/prod", "magic-ee", None),
            s(&[
                "document", "create", "-", "--title", "ee/prod", "--vault", "magic-ee", "--format",
                "json"
            ])
        );
        assert_eq!(
            argv_edit("abc", "V", Some("my.1password.com")),
            s(&[
                "document",
                "edit",
                "abc",
                "-",
                "--vault",
                "V",
                "--account",
                "my.1password.com"
            ])
        );
        assert_eq!(
            argv_get("abc", "Private", None),
            s(&["document", "get", "abc", "--vault", "Private"])
        );
        assert_eq!(
            argv_list("V", None),
            s(&["document", "list", "--vault", "V", "--format", "json"])
        );
        assert_eq!(
            argv_delete("abc", "V", None),
            s(&["document", "delete", "abc", "--archive", "--vault", "V"])
        );
        assert_eq!(
            argv_item("abc", "V", None),
            s(&["item", "get", "abc", "--vault", "V", "--format", "json"])
        );
        assert_eq!(
            key_cmd("op", "abc", "Private", None),
            s(&["op", "document", "get", "abc", "--vault", "Private"])
        );
    }

    #[test]
    fn setup_argv_builders_are_exact() {
        assert_eq!(argv_whoami(None), s(&["whoami", "--format", "json"]));
        assert_eq!(
            argv_whoami(Some("a")),
            s(&["whoami", "--format", "json", "--account", "a"])
        );
        assert_eq!(
            argv_vault_get("V", None),
            s(&["vault", "get", "V", "--format", "json"])
        );
        assert_eq!(
            argv_vault_create("V", Some("a")),
            s(&["vault", "create", "V", "--format", "json", "--account", "a"])
        );
    }

    #[test]
    fn missing_vault_detected() {
        let e = classify_failure("[ERROR] 2026/01/01 \"V\" isn't a vault in this account.\n");
        assert!(is_missing_vault(&e));
        assert!(!is_missing_vault(&OpError::SignedOut));
        assert!(!is_missing_vault(&OpError::Failed("boom".into())));
    }

    #[test]
    fn merged_config_keeps_other_keys() {
        let old = serde_json::json!({"bin": "/x/op", "key_vault": "K", "vault": "old"});
        let m = merge_op_config(Some(&old), "V", Some("acc"), true);
        assert_eq!(
            m,
            serde_json::json!({"bin": "/x/op", "key_vault": "K", "vault": "V",
                "account": "acc", "auto_sync": true})
        );
        // no account given: an existing one stays
        let old = serde_json::json!({"account": "keep"});
        let m = merge_op_config(Some(&old), "V", None, true);
        assert_eq!(m["account"], "keep");
        let m = merge_op_config(None, "V", None, true);
        assert_eq!(m, serde_json::json!({"vault": "V", "auto_sync": true}));
        // a non-object is replaced
        let m = merge_op_config(Some(&serde_json::json!(3)), "V", None, false);
        assert_eq!(m, serde_json::json!({"vault": "V", "auto_sync": false}));
    }

    #[test]
    fn ensure_vault_creates_only_when_missing() {
        let fake = FakeOp::default()
            .reply(Err(OpError::Failed(
                "\"V\" isn't a vault in this account".into(),
            )))
            .reply(Ok(b"{}"));
        assert_eq!(ensure_vault(&fake, "V", None), Ok(true));
        let calls = fake.calls.borrow();
        assert_eq!(calls[0].0, argv_vault_get("V", None));
        assert_eq!(calls[1].0, argv_vault_create("V", None));
        drop(calls);
        let fake = FakeOp::default().reply(Ok(b"{}"));
        assert_eq!(ensure_vault(&fake, "V", None), Ok(false));
        assert_eq!(fake.calls.borrow().len(), 1);
        let fake = FakeOp::default().reply(Err(OpError::SignedOut));
        assert_eq!(ensure_vault(&fake, "V", None), Err(OpError::SignedOut));
        assert_eq!(fake.calls.borrow().len(), 1);
    }

    #[test]
    fn data_goes_to_stdin_not_argv() {
        let fake = FakeOp::default().reply(Ok(br#"{"uuid":"i1","vaultUuid":"V"}"#));
        let c = OpClient {
            runner: &fake,
            vault: "V".into(),
            account: None,
        };
        let item = c.create("ee/prod", b"SECRET_DATA").unwrap();
        assert_eq!(item.id, "i1");
        c.edit("i1", b"SECRET_DATA2").unwrap();
        let calls = fake.calls.borrow();
        assert_eq!(calls.len(), 2);
        for (argv, stdin) in calls.iter() {
            assert!(argv.iter().all(|a| !a.contains("SECRET_DATA")), "{argv:?}");
            assert!(stdin.as_deref().unwrap().starts_with(b"SECRET_DATA"));
        }
        assert_eq!(calls[1].0, argv_edit("i1", "V", None));
    }

    #[test]
    fn client_get_list_item_archive() {
        let fake = FakeOp::default()
            .reply(Ok(b"cipher"))
            .reply(Ok(br#"[{"id":"a","title":"ee/x","version":3}]"#))
            .reply(Ok(br#"{"id":"a","title":"ee/x","version":4}"#))
            .reply(Ok(b""));
        let c = OpClient {
            runner: &fake,
            vault: "V".into(),
            account: Some("acc".into()),
        };
        assert_eq!(&**c.get("a").unwrap(), b"cipher");
        assert_eq!(c.list().unwrap()[0].version, 3);
        assert_eq!(c.item("a").unwrap().version, 4);
        c.archive("a").unwrap();
        let calls = fake.calls.borrow();
        assert_eq!(calls[0].0, argv_get("a", "V", Some("acc")));
        assert_eq!(calls[1].0, argv_list("V", Some("acc")));
        assert_eq!(calls[2].0, argv_item("a", "V", Some("acc")));
        assert_eq!(calls[3].0, argv_delete("a", "V", Some("acc")));
        assert!(calls.iter().all(|(_, i)| i.is_none()));
    }

    #[test]
    fn parse_item_forms() {
        let created = br#"{"uuid":"u1","createdAt":"x","updatedAt":"y","vaultUuid":"v"}"#;
        assert_eq!(
            parse_item(created).unwrap(),
            Item {
                id: "u1".into(),
                title: String::new(),
                version: 0
            }
        );
        let item = br#"{"id":"i1","title":"ee/a\"b","version":7,"vault":{"id":"v"}}"#;
        assert_eq!(
            parse_item(item).unwrap(),
            Item {
                id: "i1".into(),
                title: "ee/a\"b".into(),
                version: 7
            }
        );
        assert!(matches!(parse_item(b"nope"), Err(OpError::Parse(_))));
        assert!(matches!(parse_item(b"{}"), Err(OpError::Parse(_))));
        assert!(matches!(
            parse_item(br#"{"id":""}"#),
            Err(OpError::Parse(_))
        ));
        assert!(matches!(parse_item(b"[]"), Err(OpError::Parse(_))));
    }

    // UNVERIFIED fixtures: shapes taken from the 1Password CLI v2 docs, not real `op` output.
    #[test]
    fn parse_list_document_fixture() {
        let json = br#"[
 {"id":"abc123","title":"ee/work","version":3,"vault":{"id":"v1","name":"magic-ee"},
  "last_edited_by":"u1","created_at":"2025-01-02T03:04:05Z","updated_at":"2025-02-03T04:05:06Z",
  "additional_information":"x","extra":{"k":[1,2]}},
 {"id":"def456","title":"ee/home.env","version":12,"vault":{"id":"v1","name":"magic-ee"},
  "last_edited_by":"u2","created_at":"2025-01-02T03:04:05Z","updated_at":"2025-02-03T04:05:06Z"}
]"#;
        let l = parse_list(json).unwrap();
        assert_eq!(
            l,
            vec![
                Item {
                    id: "abc123".into(),
                    title: "ee/work".into(),
                    version: 3
                },
                Item {
                    id: "def456".into(),
                    title: "ee/home.env".into(),
                    version: 12
                },
            ]
        );
    }

    #[test]
    fn parse_create_document_fixture() {
        let json = br#"{"uuid":"newid1","createdAt":"2025-01-02T03:04:05Z","updatedAt":"2025-01-02T03:04:05Z","vaultUuid":"v1"}"#;
        let it = parse_item(json).unwrap();
        assert_eq!(it.id, "newid1");
        assert_eq!(it.version, 0);
        // `document edit` prints no JSON: not parseable as an item.
        assert!(parse_item(b"").is_err());
    }

    #[test]
    fn parse_list_forms() {
        assert_eq!(parse_list(b"[]").unwrap(), vec![]);
        assert_eq!(parse_list(b"").unwrap(), vec![]);
        let l = parse_list(br#"[{"id":"a","title":"ee/x","version":1},{"id":"b","version":2}]"#)
            .unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[1].title, "");
        assert!(matches!(parse_list(b"{}"), Err(OpError::Parse(_))));
        assert!(matches!(
            parse_list(br#"[{"x":1}]"#),
            Err(OpError::Parse(_))
        ));
    }

    #[test]
    fn failures_classified() {
        assert_eq!(
            classify_failure(
                "[ERROR] 2026/01/01 You are not currently signed in. Please run `op signin`\n"
            ),
            OpError::SignedOut
        );
        assert_eq!(
            classify_failure("[ERROR] session expired, sign in to create a new session"),
            OpError::SignedOut
        );
        assert_eq!(
            classify_failure("[ERROR] \"x\" isn't an item\nmore\n"),
            OpError::Failed("[ERROR] \"x\" isn't an item".into())
        );
        assert_eq!(classify_failure(""), OpError::Failed("no message".into()));
        assert!(OpError::SignedOut.to_string().contains("signed in"));
    }

    #[test]
    fn settings_from_config() {
        let d = OpSettings::from_config(None).unwrap();
        assert_eq!(d.bin, "op");
        assert_eq!(d.account, None);
        assert_eq!(d.vault, SYNC_VAULT);
        assert_eq!(d.key_vault, KEY_VAULT);
        let v = serde_json::json!({"bin": "/x/op", "account": "a", "vault": "v", "key_vault": "k"});
        let c = OpSettings::from_config(Some(&v)).unwrap();
        assert_eq!(
            c,
            OpSettings {
                bin: "/x/op".into(),
                account: Some("a".into()),
                vault: "v".into(),
                key_vault: "k".into(),
                auto_sync: false,
                pull_interval: PULL_INTERVAL,
            }
        );
        assert!(!d.auto_sync);
        assert_eq!(d.pull_interval, 86400);
        let v = serde_json::json!({"pull_interval": 0});
        assert_eq!(OpSettings::from_config(Some(&v)).unwrap().pull_interval, 0);
        let v = serde_json::json!({"pull_interval": "x"});
        assert!(OpSettings::from_config(Some(&v)).is_err());
        let v = serde_json::json!({"auto_sync": true});
        assert!(OpSettings::from_config(Some(&v)).unwrap().auto_sync);
        let v = serde_json::json!({"auto_sync": null});
        assert!(!OpSettings::from_config(Some(&v)).unwrap().auto_sync);
        assert!(OpSettings::from_config(Some(&serde_json::json!({"auto_sync": "yes"}))).is_err());
        assert!(OpSettings::from_config(Some(&serde_json::json!({"auto_sync": 1}))).is_err());
        assert!(OpSettings::from_config(Some(&serde_json::json!({"vault": 1}))).is_err());
        assert!(OpSettings::from_config(Some(&serde_json::json!({"vault": ""}))).is_err());
        assert!(OpSettings::from_config(Some(&serde_json::json!([1]))).is_err());
    }

    fn stub() -> String {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/it/bin/op")
            .display()
            .to_string()
    }

    #[test]
    fn real_op_missing_binary() {
        let r = RealOp {
            bin: "/nonexistent/op-binary".into(),
            timeout: OP_TIMEOUT,
            new_group: false,
        };
        assert!(matches!(
            r.run(&s(&["whoami"]), None),
            Err(OpError::Missing(_))
        ));
    }

    #[test]
    fn real_op_times_out() {
        let r = RealOp {
            bin: "sleep".into(),
            timeout: Duration::from_millis(200),
            new_group: false,
        };
        let t = std::time::Instant::now();
        assert_eq!(r.run(&s(&["5"]), None), Err(OpError::Timeout));
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn read_capped_reads_all_and_caps() {
        let data: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let got = read_capped(&data[..], 1 << 20).unwrap();
        assert_eq!(&got[..], &data[..]);
        assert!(got.capacity() <= (1 << 20) + 1);
        let got = read_capped(&data[..], 100).unwrap();
        assert_eq!(&got[..], &data[..101]);
        assert!(read_capped(&b""[..], 10).unwrap().is_empty());
    }

    /// State of a process from /proc: None = gone.
    fn proc_state(pid: &str) -> Option<char> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        stat.rsplit(')').next()?.trim().chars().next()
    }

    /// A timed-out op takes its helpers with it, in either group mode.
    #[cfg(target_os = "linux")]
    fn timeout_kills_descendants(new_group: bool) {
        let dir = tempfile::tempdir().unwrap();
        let pidf = dir.path().join("pid");
        let r = RealOp {
            bin: "sh".into(),
            timeout: Duration::from_millis(300),
            new_group,
        };
        // a grandchild of a grandchild: sh -> sh -> sleep
        let script = r#"sh -c 'sleep 30 & echo $! >"$1"; wait' sh "$1" & wait"#;
        let args = s(&["-c", script, "sh", pidf.to_str().unwrap()]);
        assert_eq!(r.run(&args, None), Err(OpError::Timeout));
        let pid = std::fs::read_to_string(&pidf).unwrap();
        let pid = pid.trim();
        let t = std::time::Instant::now();
        while matches!(proc_state(pid), Some(c) if c != 'Z') && t.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let st = proc_state(pid);
        assert!(st.is_none() || st == Some('Z'), "descendant still {st:?}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn real_op_timeout_kills_the_process_group() {
        timeout_kills_descendants(true);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn real_op_timeout_kills_descendants_in_our_group() {
        timeout_kills_descendants(false);
    }

    #[test]
    fn own_group_only_without_a_terminal() {
        // with a tty op may prompt on it, which needs ee's (foreground) group
        assert!(!own_group(true));
        assert!(own_group(false));
    }

    #[test]
    fn descendants_of_a_tree() {
        // (pid, ppid)
        let procs = [
            (10, 1),
            (11, 10),
            (12, 11),
            (13, 10),
            (20, 1),
            (21, 20),
            (14, 13),
        ];
        let mut d = descendants(10, &procs);
        d.sort_unstable();
        assert_eq!(d, vec![11, 12, 13, 14]);
        assert!(descendants(99, &procs).is_empty());
        // a cycle cannot loop forever
        assert_eq!(descendants(1, &[(2, 3), (3, 2), (4, 1)]), vec![4]);
    }

    #[test]
    fn ppid_from_stat() {
        assert_eq!(stat_ppid("42 (sh) S 7 42 42 0"), Some(7));
        assert_eq!(stat_ppid("43 (a b) c)) R 9 1"), Some(9));
        assert_eq!(stat_ppid("garbage"), None);
    }

    #[test]
    fn real_op_round_trip_through_stub() {
        let dir = tempfile::tempdir().unwrap();
        // The stub reads OP_STUB_DIR; run it through `env` to set it for the child only.
        let r = RealOp {
            bin: "env".into(),
            timeout: OP_TIMEOUT,
            new_group: false,
        };
        let pre = |args: Vec<String>| {
            let mut v = vec![format!("OP_STUB_DIR={}", dir.path().display()), stub()];
            v.extend(args);
            v
        };
        let out = r
            .run(&pre(argv_create("ee/t", "V", None)), Some(b"payload\n"))
            .unwrap();
        let item = parse_item(&out).unwrap();
        let got = r.run(&pre(argv_get(&item.id, "V", None)), None).unwrap();
        assert_eq!(&**got, b"payload\n");
        let err = r.run(&pre(argv_get("nope", "V", None)), None).unwrap_err();
        assert!(matches!(err, OpError::Failed(m) if m.contains("isn't an item")));
    }
}
