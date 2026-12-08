//! Unlock chain for the master key.
//!
//! Order: environment → kernel-keyring cache → OS keyring → `key_cmd` →
//! passphrase slot `key.age`. No source ever prints a key; reasons and errors
//! never carry key material or command output.
#![allow(dead_code)] // wired up by T6, T7+

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use age::secrecy::SecretString;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use zeroize::Zeroizing;

use super::crypt::{self, CryptError};
use super::key::{self, MasterKey};
use super::store::{Config, Paths};

/// Largest `key_cmd` output accepted.
const KEY_CMD_MAX: usize = 4096;
const KEY_CMD_TIMEOUT: Duration = Duration::from_secs(60);
const PASS_TRIES: usize = 3;

/// What a source found. No `Debug`: it may hold keys.
pub enum Outcome {
    Keys(Vec<MasterKey>),
    /// Not available here; try the next source.
    Skip(String),
    /// Configured but broken (e.g. a malformed `MAGIC_EE_KEY`); end the chain.
    Stop(String),
}

pub trait KeySource {
    fn name(&self) -> &'static str;
    /// Slow sources put their keys into the cache.
    fn fills_cache(&self) -> bool {
        false
    }
    fn get(&self) -> Outcome;
}

pub trait KeyCache {
    fn get(&self, keyid: &str) -> Option<Vec<MasterKey>>;
    fn put(&self, keyid: &str, keys: &[MasterKey], ttl_min: u32);
    fn clear(&self, keyid: &str);
}

pub trait Prompt {
    /// `None`: no tty, or the user cancelled.
    fn secret(&self, label: &str) -> io::Result<Option<SecretString>>;
    fn choose(&self, question: &str, options: &[&str]) -> io::Result<Option<usize>>;
}

/// Why no key was found. Carries source names and reasons only.
pub enum UnlockError {
    Locked {
        tried: Vec<(&'static str, String)>,
    },
    Stopped {
        source: &'static str,
        reason: String,
    },
}

fn named(name: &str, reason: &str) -> String {
    if reason.starts_with(name) {
        reason.to_string()
    } else {
        format!("{name}: {reason}")
    }
}

impl fmt::Display for UnlockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UnlockError::Locked { tried } => {
                let list: Vec<String> = tried.iter().map(|(n, r)| named(n, r)).collect();
                write!(f, "no master key found (tried {})", list.join("; "))
            }
            UnlockError::Stopped { source, reason } => f.write_str(&named(source, reason)),
        }
    }
}

impl fmt::Debug for UnlockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for UnlockError {}

/// Cache first (when the store key id is known), then the chain in order.
pub fn unlock(
    chain: &[&dyn KeySource],
    cache: &dyn KeyCache,
    keyid: Option<&str>,
    ttl_min: u32,
) -> Result<Vec<MasterKey>, UnlockError> {
    if let Some(id) = keyid
        && let Some(keys) = cache.get(id)
        && !keys.is_empty()
    {
        return Ok(keys);
    }
    let mut tried = Vec::new();
    for source in chain {
        match source.get() {
            Outcome::Keys(keys) if !keys.is_empty() => {
                if source.fills_cache() && ttl_min > 0 {
                    let id = keyid.map_or_else(|| keys[0].id(), str::to_owned);
                    cache.put(&id, &keys, ttl_min);
                }
                return Ok(keys);
            }
            Outcome::Keys(_) => tried.push((source.name(), "no key".to_string())),
            Outcome::Skip(reason) => tried.push((source.name(), reason)),
            Outcome::Stop(reason) => {
                return Err(UnlockError::Stopped {
                    source: source.name(),
                    reason,
                });
            }
        }
    }
    Err(UnlockError::Locked { tried })
}

/// A key list from `text`; the reason never quotes the text.
fn parse_keys(text: &str) -> Result<Vec<MasterKey>, String> {
    match key::parse_list(text) {
        Ok(keys) if keys.is_empty() => Err("no key".into()),
        Ok(keys) => Ok(keys),
        Err(e) => Err(format!("not a key list ({e})")),
    }
}

/// A cache that never holds anything (`MAGIC_EE_NO_CACHE=1`, macOS, tests).
pub struct NoCache;

impl KeyCache for NoCache {
    fn get(&self, _keyid: &str) -> Option<Vec<MasterKey>> {
        None
    }
    fn put(&self, _keyid: &str, _keys: &[MasterKey], _ttl_min: u32) {}
    fn clear(&self, _keyid: &str) {}
}

/// ssh-style check of a key file's fstat data: regular file, ours, no group/other access.
pub fn key_file_ok(mode: u32, uid: u32, euid: u32, is_file: bool) -> Result<(), String> {
    if !is_file {
        return Err("not a regular file".into());
    }
    if uid != euid {
        return Err(format!("owned by uid {uid}, not you"));
    }
    if mode & 0o077 != 0 {
        return Err(format!("permissions {:04o} are too open", mode & 0o777));
    }
    Ok(())
}

/// Opens once (never blocks on a FIFO), checks the handle (no TOCTOU); `Err` is the reason.
pub fn open_key_file(path: &str) -> Result<fs::File, String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| e.to_string())?;
    let m = f.metadata().map_err(|e| e.to_string())?;
    key_file_ok(
        m.mode(),
        m.uid(),
        nix::unistd::geteuid().as_raw(),
        m.file_type().is_file(),
    )
    .map_err(|e| {
        if e.starts_with("permissions") {
            format!("{e}; run chmod 600 {path}")
        } else {
            e
        }
    })?;
    Ok(f)
}

fn read_key_file(path: &str) -> Result<Zeroizing<String>, String> {
    let err = |m: String| format!("MAGIC_EE_KEY_FILE {path}: {m}");
    let mut f = open_key_file(path).map_err(err)?;
    let mut t = Zeroizing::new(String::new());
    f.read_to_string(&mut t).map_err(|e| err(e.to_string()))?;
    Ok(t)
}

type EnvFn = Box<dyn Fn(&str) -> Option<String>>;

/// `MAGIC_EE_KEY_FILE` (wins) or `MAGIC_EE_KEY`: a key list.
pub struct EnvSource {
    env: EnvFn,
}

impl EnvSource {
    pub fn new(env: impl Fn(&str) -> Option<String> + 'static) -> Self {
        EnvSource { env: Box::new(env) }
    }

    /// Reads the process environment.
    pub fn process() -> Self {
        Self::new(|k| std::env::var(k).ok())
    }
}

impl KeySource for EnvSource {
    fn name(&self) -> &'static str {
        "env"
    }
    fn get(&self) -> Outcome {
        let set = |k: &str| (self.env)(k).filter(|v| !v.is_empty()).map(Zeroizing::new);
        let (var, text) = if let Some(path) = set("MAGIC_EE_KEY_FILE") {
            match read_key_file(path.as_str()) {
                Ok(t) => ("MAGIC_EE_KEY_FILE", t),
                Err(e) => return Outcome::Stop(e),
            }
        } else if let Some(v) = set("MAGIC_EE_KEY") {
            ("MAGIC_EE_KEY", v)
        } else {
            return Outcome::Skip("MAGIC_EE_KEY and MAGIC_EE_KEY_FILE not set".into());
        };
        match parse_keys(&text) {
            Ok(keys) => Outcome::Keys(keys),
            Err(r) => Outcome::Stop(format!("bad {var}: {r}")),
        }
    }
}

/// Runs `key_cmd` (argv array, no shell); stdout is a key list.
pub struct KeyCmdSource {
    argv: Vec<String>,
    timeout: Duration,
}

impl KeyCmdSource {
    pub fn new(argv: Vec<String>) -> Self {
        KeyCmdSource {
            argv,
            timeout: KEY_CMD_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

impl KeySource for KeyCmdSource {
    fn name(&self) -> &'static str {
        "key_cmd"
    }
    fn fills_cache(&self) -> bool {
        true
    }
    fn get(&self) -> Outcome {
        match self.run() {
            Ok(keys) => Outcome::Keys(keys),
            Err(r) => Outcome::Skip(r),
        }
    }
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

impl KeyCmdSource {
    fn run(&self) -> Result<Vec<MasterKey>, String> {
        let (prog, args) = self.argv.split_first().ok_or("empty command")?;
        let deadline = Instant::now() + self.timeout;
        let mut child = Command::new(prog)
            .args(args)
            .env_remove("MAGIC_EE_KEY")
            .env_remove("MAGIC_EE_KEY_FILE")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("cannot run {prog}: {e}"))?;
        let Some(mut out) = child.stdout.take() else {
            kill(&mut child);
            return Err("no stdout".into());
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Zeroizing::new(Vec::with_capacity(KEY_CMD_MAX + 1));
            let r = (&mut out)
                .take(KEY_CMD_MAX as u64 + 1)
                .read_to_end(&mut buf);
            let _ = tx.send(r.map(|_| buf));
        });
        let timed_out = || format!("timed out after {} ms", self.timeout.as_millis());
        let buf = match rx.recv_timeout(self.timeout) {
            Ok(Ok(buf)) => buf,
            Ok(Err(e)) => {
                kill(&mut child);
                return Err(format!("reading output: {e}"));
            }
            Err(_) => {
                kill(&mut child);
                return Err(timed_out());
            }
        };
        if buf.len() > KEY_CMD_MAX {
            kill(&mut child);
            return Err(format!("output larger than {KEY_CMD_MAX} bytes"));
        }
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(None) => {
                    kill(&mut child);
                    return Err(timed_out());
                }
                Err(e) => {
                    kill(&mut child);
                    return Err(format!("wait: {e}"));
                }
            }
        };
        if !status.success() {
            return Err(format!("{prog} failed ({status})"));
        }
        let text = std::str::from_utf8(&buf).map_err(|_| "output is not a key list")?;
        parse_keys(text).map_err(|_| "output is not a key list".to_string())
    }
}

/// The passphrase slot `key.age`, unlocked with a prompted passphrase.
pub struct PassphraseSource<'a> {
    slot: PathBuf,
    prompt: &'a dyn Prompt,
}

impl<'a> PassphraseSource<'a> {
    pub fn new(slot: PathBuf, prompt: &'a dyn Prompt) -> Self {
        PassphraseSource { slot, prompt }
    }
}

impl KeySource for PassphraseSource<'_> {
    fn name(&self) -> &'static str {
        "passphrase"
    }
    fn fills_cache(&self) -> bool {
        true
    }
    fn get(&self) -> Outcome {
        let file = match fs::read(&self.slot) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Outcome::Skip("no key.age".into());
            }
            Err(e) => return Outcome::Skip(format!("key.age: {e}")),
        };
        for i in 0..PASS_TRIES {
            let label = if i == 0 {
                "ee passphrase: "
            } else {
                "wrong passphrase, try again: "
            };
            let pass = match self.prompt.secret(label) {
                Ok(Some(p)) => p,
                Ok(None) => return Outcome::Skip("no tty or cancelled".into()),
                Err(e) => return Outcome::Skip(format!("tty: {e}")),
            };
            match crypt::open_slot(&file, &pass) {
                Ok(keys) if !keys.is_empty() => return Outcome::Keys(keys),
                Ok(_) => return Outcome::Skip("key.age holds no key".into()),
                Err(CryptError::Decrypt) => {}
                Err(e) => return Outcome::Skip(format!("key.age: {e}")),
            }
        }
        Outcome::Skip(format!("wrong passphrase ({PASS_TRIES} tries)"))
    }
}

/// Why a file did not open, with key ids when they tell more.
pub fn explain(err: &CryptError, store_id: &str, my_id: &str) -> String {
    match err {
        CryptError::Decrypt if store_id != my_id => {
            format!("wrong key: the store uses key {store_id}, the unlocked key is {my_id}")
        }
        CryptError::Decrypt => {
            format!("cannot decrypt with the store key {my_id}: the file was modified or damaged")
        }
        other => other.to_string(),
    }
}

/// Raw mode on the terminal, restored on drop.
struct Raw;

impl Raw {
    fn on() -> io::Result<Raw> {
        enable_raw_mode()?;
        Ok(Raw)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
    }
}

fn open_tty() -> Option<fs::File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()
}

fn is_cancel(k: &ratatui::crossterm::event::KeyEvent) -> bool {
    k.code == KeyCode::Esc || crate::tui::is_ctrl(k, 'c')
}

/// Reads from `/dev/tty` in raw mode, no echo.
pub struct TtyPrompt;

impl Prompt for TtyPrompt {
    fn secret(&self, label: &str) -> io::Result<Option<SecretString>> {
        let Some(mut tty) = open_tty() else {
            return Ok(None);
        };
        tty.write_all(label.as_bytes())?;
        tty.flush()?;
        let mut text = Zeroizing::new(String::with_capacity(256));
        let answer = {
            let _raw = Raw::on()?;
            loop {
                let Some(k) = crate::tui::read_key()? else {
                    continue;
                };
                if is_cancel(&k) {
                    break None;
                }
                match k.code {
                    KeyCode::Enter => break Some(SecretString::from(std::mem::take(&mut *text))),
                    KeyCode::Backspace => {
                        text.pop();
                    }
                    KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                        text.push(c);
                    }
                    _ => {}
                }
            }
        };
        tty.write_all(b"\r\n")?;
        Ok(answer)
    }

    fn choose(&self, question: &str, options: &[&str]) -> io::Result<Option<usize>> {
        let Some(mut tty) = open_tty() else {
            return Ok(None);
        };
        let mut text = format!("{question}\r\n");
        for (i, o) in options.iter().enumerate() {
            text.push_str(&format!("  {}) {o}\r\n", i + 1));
        }
        tty.write_all(text.as_bytes())?;
        tty.flush()?;
        let answer = {
            let _raw = Raw::on()?;
            loop {
                let Some(k) = crate::tui::read_key()? else {
                    continue;
                };
                if is_cancel(&k) {
                    break None;
                }
                if let KeyCode::Char(c) = k.code
                    && let Some(n) = c.to_digit(10)
                    && (1..=options.len()).contains(&(n as usize))
                {
                    break Some(n as usize - 1);
                }
            }
        };
        tty.write_all(b"\r\n")?;
        Ok(answer)
    }
}

/// umask 077, no core dumps, not dumpable (Linux). Errors are ignored.
pub fn harden() {
    use nix::sys::resource::{Resource, setrlimit};
    use nix::sys::stat::{Mode, umask};
    let _ = umask(Mode::from_bits_truncate(0o077));
    let _ = setrlimit(Resource::RLIMIT_CORE, 0, 0);
    #[cfg(target_os = "linux")]
    let _ = nix::sys::prctl::set_dumpable(false);
}

/// True when the switch `name` is set to `1`.
fn switch(name: &str) -> bool {
    switch_in(&|k| std::env::var(k).ok(), name)
}

/// `switch` over an environment closure (tests).
fn switch_in(env: &dyn Fn(&str) -> Option<String>, name: &str) -> bool {
    env(name).is_some_and(|v| v == "1")
}

/// The cache for `unlock`: the kernel keyring (Linux) unless `MAGIC_EE_NO_CACHE=1`;
/// a hit refreshes the entry to `ttl_min` (the store's `cache_ttl_min`).
pub fn default_cache(ttl_min: u32) -> Box<dyn KeyCache> {
    if !switch("MAGIC_EE_NO_CACHE") {
        return super::keyring::cache(ttl_min);
    }
    Box::new(NoCache)
}

/// env, keyring (unless `MAGIC_EE_NO_KEYRING=1`), `key_cmd`, passphrase.
pub fn default_chain<'a>(
    paths: &Paths,
    cfg: &Config,
    prompt: &'a dyn Prompt,
) -> Vec<Box<dyn KeySource + 'a>> {
    chain_with(paths, cfg, prompt, &|k| std::env::var(k).ok())
}

/// `default_chain` with the switches read from `env`.
fn chain_with<'a>(
    paths: &Paths,
    cfg: &Config,
    prompt: &'a dyn Prompt,
    env: &dyn Fn(&str) -> Option<String>,
) -> Vec<Box<dyn KeySource + 'a>> {
    let mut chain: Vec<Box<dyn KeySource + 'a>> = vec![Box::new(EnvSource::process())];
    if !switch_in(env, "MAGIC_EE_NO_KEYRING") {
        chain.extend(super::keyring::sources(cfg.keyid.as_deref()));
    }
    if let Some(argv) = cfg.key_cmd.clone().filter(|a| !a.is_empty()) {
        chain.push(Box::new(KeyCmdSource::new(argv)));
    }
    chain.push(Box::new(PassphraseSource::new(
        paths.data.join("key.age"),
        prompt,
    )));
    chain
}

#[cfg(test)]
mod tests {
    use super::*;
    use age::secrecy::ExposeSecret;
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, VecDeque};

    const TEST_KEY: &str = "EEK1A4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DUXMDP";
    const MARKER: &str = "EE_TEST_PLAINTEXT_MARKER";

    fn k(b: u8) -> MasterKey {
        MasterKey::from_bytes([b; 32])
    }

    fn is_key(keys: &[MasterKey], b: u8) -> bool {
        keys.len() == 1 && keys[0].ct_eq(&k(b))
    }

    enum Fake {
        Keys(u8),
        Skip(&'static str),
        Stop(&'static str),
    }

    struct FakeSource {
        name: &'static str,
        outcome: Fake,
        cache: bool,
        calls: Cell<u32>,
    }

    impl FakeSource {
        fn new(name: &'static str, outcome: Fake) -> Self {
            FakeSource {
                name,
                outcome,
                cache: false,
                calls: Cell::new(0),
            }
        }
        fn slow(mut self) -> Self {
            self.cache = true;
            self
        }
    }

    impl KeySource for FakeSource {
        fn name(&self) -> &'static str {
            self.name
        }
        fn fills_cache(&self) -> bool {
            self.cache
        }
        fn get(&self) -> Outcome {
            self.calls.set(self.calls.get() + 1);
            match self.outcome {
                Fake::Keys(b) => Outcome::Keys(vec![k(b)]),
                Fake::Skip(r) => Outcome::Skip(r.into()),
                Fake::Stop(r) => Outcome::Stop(r.into()),
            }
        }
    }

    #[derive(Default)]
    struct MemCache(RefCell<HashMap<String, SecretString>>);

    impl KeyCache for MemCache {
        fn get(&self, keyid: &str) -> Option<Vec<MasterKey>> {
            let m = self.0.borrow();
            key::parse_list(m.get(keyid)?.expose_secret()).ok()
        }
        fn put(&self, keyid: &str, keys: &[MasterKey], _ttl_min: u32) {
            self.0
                .borrow_mut()
                .insert(keyid.into(), key::format_list(keys));
        }
        fn clear(&self, keyid: &str) {
            self.0.borrow_mut().remove(keyid);
        }
    }

    struct FakePrompt {
        answers: RefCell<VecDeque<String>>,
    }

    impl FakePrompt {
        fn new(answers: &[&str]) -> Self {
            FakePrompt {
                answers: RefCell::new(answers.iter().map(|s| s.to_string()).collect()),
            }
        }
        fn none() -> Self {
            Self::new(&[])
        }
    }

    impl Prompt for FakePrompt {
        fn secret(&self, _label: &str) -> io::Result<Option<SecretString>> {
            Ok(self
                .answers
                .borrow_mut()
                .pop_front()
                .map(SecretString::from))
        }
        fn choose(&self, _q: &str, _o: &[&str]) -> io::Result<Option<usize>> {
            Ok(None)
        }
    }

    fn skip_reason(o: Outcome) -> String {
        match o {
            Outcome::Skip(r) => r,
            Outcome::Keys(_) => panic!("expected Skip, got Keys"),
            Outcome::Stop(r) => panic!("expected Skip, got Stop({r})"),
        }
    }

    #[test]
    fn first_hit_wins() {
        let a = FakeSource::new("a", Fake::Skip("nope"));
        let b = FakeSource::new("b", Fake::Keys(7));
        let c = FakeSource::new("c", Fake::Keys(8));
        let keys = unlock(&[&a, &b, &c], &NoCache, None, 10).ok().unwrap();
        assert!(is_key(&keys, 7));
        assert_eq!((a.calls.get(), b.calls.get(), c.calls.get()), (1, 1, 0));
    }

    #[test]
    fn skip_reasons_collected() {
        let a = FakeSource::new("a", Fake::Skip("r1"));
        let b = FakeSource::new("b", Fake::Skip("r2"));
        match unlock(&[&a, &b], &NoCache, None, 10) {
            Err(UnlockError::Locked { tried }) => assert_eq!(
                tried,
                vec![("a", "r1".to_string()), ("b", "r2".to_string())]
            ),
            _ => panic!("expected Locked"),
        }
    }

    #[test]
    fn stop_ends_chain() {
        let a = FakeSource::new("env", Fake::Stop("bad MAGIC_EE_KEY"));
        let b = FakeSource::new("b", Fake::Keys(7));
        let Err(err) = unlock(&[&a, &b], &NoCache, None, 10) else {
            panic!("expected Err");
        };
        assert!(matches!(err, UnlockError::Stopped { source: "env", .. }));
        assert!(err.to_string().contains("bad MAGIC_EE_KEY"));
        assert_eq!(b.calls.get(), 0);
    }

    #[test]
    fn cache_filled_only_by_slow_sources() {
        let cache = MemCache::default();
        let env = FakeSource::new("env", Fake::Keys(7));
        assert!(unlock(&[&env], &cache, Some("f2766e98"), 10).is_ok());
        assert!(cache.0.borrow().is_empty());
        let slow = FakeSource::new("slow", Fake::Keys(7)).slow();
        assert!(unlock(&[&slow], &cache, Some("f2766e98"), 10).is_ok());
        assert!(is_key(&cache.get("f2766e98").unwrap(), 7));
    }

    #[test]
    fn cache_hit_first() {
        let cache = MemCache::default();
        cache.put("f2766e98", &[k(7)], 10);
        let a = FakeSource::new("a", Fake::Keys(8));
        let keys = unlock(&[&a], &cache, Some("f2766e98"), 10).ok().unwrap();
        assert!(is_key(&keys, 7));
        assert_eq!(a.calls.get(), 0);
    }

    fn env_of(pairs: &[(&str, &str)]) -> EnvSource {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        EnvSource::new(move |k| m.get(k).cloned())
    }

    #[test]
    fn env_source() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("key");
        fs::write(&file, format!("{TEST_KEY}\n")).unwrap();
        fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let other = k(8).to_text();
        let src = env_of(&[
            ("MAGIC_EE_KEY_FILE", file.to_str().unwrap()),
            ("MAGIC_EE_KEY", other.expose_secret()),
        ]);
        match src.get() {
            Outcome::Keys(keys) => assert!(is_key(&keys, 7)),
            _ => panic!("expected Keys"),
        }
        let src = env_of(&[("MAGIC_EE_KEY", other.expose_secret())]);
        assert!(matches!(src.get(), Outcome::Keys(keys) if is_key(&keys, 8)));

        let bad = format!("{MARKER}x");
        match env_of(&[("MAGIC_EE_KEY", &bad)]).get() {
            Outcome::Stop(r) => assert!(!r.contains(MARKER), "{r}"),
            _ => panic!("expected Stop"),
        }
        assert!(matches!(env_of(&[]).get(), Outcome::Skip(_)));
        assert!(!env_of(&[]).fills_cache());
    }

    #[test]
    fn key_file_check() {
        assert!(key_file_ok(0o100600, 5, 5, true).is_ok());
        assert!(key_file_ok(0o100400, 5, 5, true).is_ok());
        assert!(
            key_file_ok(0o100644, 5, 5, true)
                .unwrap_err()
                .contains("0644")
        );
        assert!(key_file_ok(0o100660, 5, 5, true).is_err());
        assert!(
            key_file_ok(0o100600, 6, 5, true)
                .unwrap_err()
                .contains("uid 6")
        );
        assert!(
            key_file_ok(0o600, 5, 5, false)
                .unwrap_err()
                .contains("regular")
        );
    }

    #[test]
    fn open_key_file_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("key");
        fs::write(&file, format!("{TEST_KEY}\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        match env_of(&[("MAGIC_EE_KEY_FILE", file.to_str().unwrap())]).get() {
            Outcome::Stop(r) => assert!(r.contains("0644") && r.contains("chmod 600"), "{r}"),
            _ => panic!("expected Stop"),
        }
    }

    #[test]
    fn fifo_key_file_stops_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("fifo");
        nix::unistd::mkfifo(&f, nix::sys::stat::Mode::from_bits_truncate(0o600)).unwrap();
        match env_of(&[("MAGIC_EE_KEY_FILE", f.to_str().unwrap())]).get() {
            Outcome::Stop(r) => assert!(r.contains("not a regular file"), "{r}"),
            _ => panic!("expected Stop"),
        }
    }

    fn cmd(argv: &[&str]) -> KeyCmdSource {
        KeyCmdSource::new(argv.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn key_cmd_source() {
        let ok = cmd(&["sh", "-c", "printf '%s' \"$0\"", TEST_KEY]);
        assert!(matches!(ok.get(), Outcome::Keys(keys) if is_key(&keys, 7)));
        assert!(ok.fills_cache());

        skip_reason(cmd(&["sh", "-c", "head -c 5000 /dev/zero | tr '\\0' A"]).get());
        skip_reason(cmd(&["sh", "-c", "printf '%s' \"$0\"; exit 1", TEST_KEY]).get());
        skip_reason(cmd(&["/nonexistent/key-cmd"]).get());

        let start = Instant::now();
        let slow = cmd(&["sleep", "5"]).with_timeout(Duration::from_millis(200));
        skip_reason(slow.get());
        assert!(start.elapsed() < Duration::from_secs(2), "child not killed");

        let r = skip_reason(cmd(&["sh", "-c", "printf '%s' \"$0\"", MARKER]).get());
        assert!(!r.contains(MARKER), "{r}");
    }

    #[test]
    fn passphrase_source() {
        let dir = tempfile::tempdir().unwrap();
        let slot = dir.path().join("key.age");
        let sealed = crypt::seal_slot(&[k(7)], &SecretString::from("right pass".to_string()));
        fs::write(&slot, sealed.unwrap()).unwrap();

        let p = FakePrompt::new(&["wrong", "wrong", "right pass"]);
        let src = PassphraseSource::new(slot.clone(), &p);
        assert!(src.fills_cache());
        assert!(matches!(src.get(), Outcome::Keys(keys) if is_key(&keys, 7)));

        let p = FakePrompt::new(&["wrong", "wrong", "wrong", "right pass"]);
        skip_reason(PassphraseSource::new(slot.clone(), &p).get());
        assert_eq!(p.answers.borrow().len(), 1);

        let p = FakePrompt::none();
        let r = skip_reason(PassphraseSource::new(slot, &p).get());
        assert!(r.contains("no tty"), "{r}");

        let p = FakePrompt::new(&["right pass"]);
        skip_reason(PassphraseSource::new(dir.path().join("missing.age"), &p).get());
        assert_eq!(p.answers.borrow().len(), 1);
    }

    #[test]
    fn keyid_mismatch_message() {
        let t = explain(&CryptError::Decrypt, "aaaaaaaa", "f2766e98");
        assert!(t.contains("aaaaaaaa") && t.contains("f2766e98"), "{t}");
        let t = explain(&CryptError::Decrypt, "f2766e98", "f2766e98");
        assert!(t.contains("modified or damaged"), "{t}");
    }

    #[test]
    fn default_chain_order() {
        let paths = Paths {
            store: PathBuf::from("/nonexistent/store"),
            data: PathBuf::from("/nonexistent/data"),
        };
        let cfg = Config {
            key_cmd: Some(vec!["true".into()]),
            ..Config::default()
        };
        let p = FakePrompt::none();
        let no_kr = |k: &str| (k == "MAGIC_EE_NO_KEYRING").then(|| "1".to_string());
        let names: Vec<_> = chain_with(&paths, &cfg, &p, &no_kr)
            .iter()
            .map(|s| s.name())
            .collect();
        assert_eq!(names, ["env", "key_cmd", "passphrase"]);
        let names: Vec<_> = chain_with(&paths, &Config::default(), &p, &no_kr)
            .iter()
            .map(|s| s.name())
            .collect();
        assert_eq!(names, ["env", "passphrase"]);
    }

    #[test]
    fn default_chain_keyring_switch() {
        let paths = Paths {
            store: PathBuf::from("/nonexistent/store"),
            data: PathBuf::from("/nonexistent/data"),
        };
        let p = FakePrompt::none();
        // Building the chain touches no keyring; only `get` would.
        let names: Vec<_> = chain_with(&paths, &Config::default(), &p, &|_| None)
            .iter()
            .map(|s| s.name())
            .collect();
        let with_os = super::super::keyring::os_store().is_some();
        let want: &[&str] = if with_os {
            &["env", "keyring", "passphrase"]
        } else {
            &["env", "passphrase"]
        };
        assert_eq!(names, want);
    }

    #[test]
    fn switches_need_exactly_one() {
        let env = |k: &str| match k {
            "MAGIC_EE_NO_CACHE" => Some("1".to_string()),
            "MAGIC_EE_NO_KEYRING" => Some("yes".to_string()),
            _ => None,
        };
        assert!(switch_in(&env, "MAGIC_EE_NO_CACHE"));
        assert!(!switch_in(&env, "MAGIC_EE_NO_KEYRING"));
        assert!(!switch_in(&env, "MAGIC_EE_OTHER"));
    }
}
