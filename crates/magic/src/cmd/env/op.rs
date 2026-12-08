//! 1Password CLI (`op`) runner, argv builders and parsers (feature onepassword).
//!
//! Data (keys, ciphertext) only travels on stdin and stdout, never in argv.
//! `ee key store --op` lives here; `ee sync` builds on [`OpClient`].
// The list/edit/get/archive helpers are for `ee sync`, which lands next.
#![allow(dead_code)]

use std::fmt;
use std::io::{self, Read, Write};
use std::os::unix::fs::DirBuilderExt;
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
                "1Password CLI is not signed in (run `op signin` or set OP_SERVICE_ACCOUNT_TOKEN)"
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

pub fn argv_whoami(account: Option<&str>) -> Vec<String> {
    with_account(words(&["whoami", "--format", "json"]), account)
}

/// The `key_cmd` that reads the stored key back.
pub fn key_cmd(bin: &str, id: &str, vault: &str, account: Option<&str>) -> Vec<String> {
    let mut v = vec![bin.to_string()];
    v.extend(argv_get(id, vault, account));
    v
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
}

impl OpSettings {
    pub fn from_config(v: Option<&serde_json::Value>) -> Result<OpSettings, String> {
        let mut s = OpSettings {
            bin: "op".into(),
            account: None,
            vault: SYNC_VAULT.into(),
            key_vault: KEY_VAULT.into(),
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
        Ok(s)
    }
}

/// Runs the real binary: no shell, environment inherited minus `MAGIC_EE_KEY*`.
pub struct RealOp {
    pub bin: String,
    pub timeout: Duration,
}

fn read_capped(mut r: impl Read, max: usize) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut buf = Zeroizing::new(Vec::new());
    r.by_ref().take(max as u64 + 1).read_to_end(&mut buf)?;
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
            kill(&mut child);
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
                    kill(&mut child);
                    return Err(OpError::Timeout);
                }
                Err(e) => {
                    kill(&mut child);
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

fn kill(child: &mut Child) {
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
    let runner = RealOp {
        bin: set.bin.clone(),
        timeout: OP_TIMEOUT,
    };
    let prompt: &dyn Prompt = if keycmd::tty_ok() { prompt } else { &NoPrompt };
    key_store(ctx, prompt, cache, &runner, &set)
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
            argv_whoami(Some("a")),
            s(&["whoami", "--format", "json", "--account", "a"])
        );
        assert_eq!(
            key_cmd("op", "abc", "Private", None),
            s(&["op", "document", "get", "abc", "--vault", "Private"])
        );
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
                key_vault: "k".into()
            }
        );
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
        };
        let t = std::time::Instant::now();
        assert_eq!(r.run(&s(&["5"]), None), Err(OpError::Timeout));
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn real_op_round_trip_through_stub() {
        let dir = tempfile::tempdir().unwrap();
        // The stub reads OP_STUB_DIR; run it through `env` to set it for the child only.
        let r = RealOp {
            bin: "env".into(),
            timeout: OP_TIMEOUT,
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
