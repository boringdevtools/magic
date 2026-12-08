//! Store: names, discovery, config, atomic writes, locks.
#![allow(dead_code)] // wired up by later tasks (T5, T7+)

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use nix::fcntl::{Flock, FlockArg};

/// Store and state locations.
pub struct Paths {
    /// `~/.config/envvars`
    pub store: PathBuf,
    /// `${XDG_DATA_HOME:-~/.local/share}/magic/ee`
    pub data: PathBuf,
}

impl Paths {
    pub fn from_env() -> Option<Paths> {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)?;
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        Some(Paths {
            store: home.join(".config/envvars"),
            data: data_home.join("magic/ee"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Age,
    Plain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
}

/// A stored name: any file name that is non-empty, at most 255 bytes, free of
/// `/`, NUL and newline, and not starting with `.`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.bytes().any(|b| matches!(b, b'/' | 0 | b'\n'))
}

/// Longest stored name: the longest derived file is the temp file
/// `.<name>.age.<16 hex>.tmp` (name + 26 bytes), which must fit NAME_MAX (255).
pub const MAX_STORED_NAME: usize = 255 - (1 + ".age".len() + 1 + 16 + ".tmp".len());

/// A target of `ee new` / `ee mv`: valid, short enough for its derived
/// files (age, temp, lock) and not a reserved word.
pub fn new_target_name(name: &str) -> bool {
    valid_name(name) && name.len() <= MAX_STORED_NAME && !super::cli::WORDS.contains(&name)
}

fn is_state_file(file: &str) -> bool {
    file == "config.json"
}

/// Classify directory file names. Returns sorted entries and warnings.
pub fn classify(files: &[&str]) -> (Vec<Entry>, Vec<String>) {
    let mut entries: Vec<Entry> = Vec::new();
    let mut warnings = Vec::new();
    let mut ages = std::collections::BTreeSet::new();
    for f in files {
        if f.starts_with('.') || is_state_file(f) {
            continue;
        }
        if let Some(stem) = f.strip_suffix(".age")
            && valid_name(stem)
        {
            ages.insert(stem.to_string());
        }
    }
    for f in files {
        if f.starts_with('.') || is_state_file(f) || !valid_name(f) {
            continue;
        }
        if let Some(stem) = f.strip_suffix(".age")
            && valid_name(stem)
        {
            entries.push(Entry {
                name: stem.to_string(),
                kind: Kind::Age,
            });
            continue;
        }
        if ages.contains(*f) {
            warnings.push(format!("plain file `{f}` is shadowed by `{f}.age`"));
            continue;
        }
        entries.push(Entry {
            name: (*f).to_string(),
            kind: Kind::Plain,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    (entries, warnings)
}

/// List the store directory (names only, never bodies).
pub fn list(dir: &Path) -> io::Result<(Vec<Entry>, Vec<String>)> {
    let mut names = Vec::new();
    for e in fs::read_dir(dir)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            continue;
        }
        if let Ok(n) = e.file_name().into_string() {
            names.push(n);
        }
    }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    Ok(classify(&refs))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub keyid: Option<String>,
    pub cache_ttl_min: u32,
    pub key_cmd: Option<Vec<String>>,
    pub op: Option<serde_json::Value>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            keyid: None,
            cache_ttl_min: 480,
            key_cmd: None,
            op: None,
        }
    }
}

impl Config {
    /// Parse `config.json`; unknown fields are dropped.
    pub fn parse(text: &str) -> Result<Config, String> {
        let v: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("config.json: {e}"))?;
        let obj = v.as_object().ok_or("config.json: not an object")?;
        let mut c = Config::default();
        if let Some(k) = obj.get("keyid").filter(|k| !k.is_null()) {
            c.keyid = Some(
                k.as_str()
                    .ok_or("config.json: keyid must be a string")?
                    .to_string(),
            );
        }
        if let Some(t) = obj.get("cache_ttl_min").filter(|t| !t.is_null()) {
            let n = t.as_u64().and_then(|n| u32::try_from(n).ok());
            c.cache_ttl_min =
                n.ok_or("config.json: cache_ttl_min must be a non-negative integer")?;
        }
        if let Some(k) = obj.get("key_cmd").filter(|k| !k.is_null()) {
            let bad = "config.json: key_cmd must be an array of strings";
            let arr = k.as_array().ok_or(bad)?;
            let mut out = Vec::new();
            for s in arr {
                out.push(s.as_str().ok_or(bad)?.to_string());
            }
            c.key_cmd = Some(out);
        }
        c.op = obj.get("op").filter(|o| !o.is_null()).cloned();
        Ok(c)
    }

    pub fn to_json(&self) -> String {
        let mut m = serde_json::Map::new();
        if let Some(k) = &self.keyid {
            m.insert("keyid".into(), k.clone().into());
        }
        m.insert("cache_ttl_min".into(), self.cache_ttl_min.into());
        if let Some(k) = &self.key_cmd {
            m.insert("key_cmd".into(), k.clone().into());
        }
        if let Some(o) = &self.op {
            m.insert("op".into(), o.clone());
        }
        let mut s = serde_json::to_string_pretty(&serde_json::Value::Object(m)).unwrap_or_default();
        s.push('\n');
        s
    }

    /// Missing file = default.
    pub fn load(store: &Path) -> Result<Config, String> {
        match fs::read_to_string(store.join("config.json")) {
            Ok(t) => Config::parse(&t),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("config.json: {e}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailPoint {
    None,
    AfterWrite,
    AfterSync,
    AfterRename,
}

fn rand_u64() -> u64 {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).expect("system randomness");
    u64::from_le_bytes(b)
}

fn crash(msg: &'static str) -> io::Error {
    io::Error::other(msg)
}

/// Write `bytes` to `dir/file` atomically (temp file, fsync, rename, dir fsync), mode 0600.
pub fn atomic_write(dir: &Path, file: &str, bytes: &[u8], fail: FailPoint) -> io::Result<()> {
    let tmp = dir.join(format!(".{file}.{:016x}.tmp", rand_u64()));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let r = (|| {
        f.write_all(bytes)?;
        if fail == FailPoint::AfterWrite {
            return Err(crash("fail point: after write"));
        }
        f.sync_all()?;
        if fail == FailPoint::AfterSync {
            return Err(crash("fail point: after sync"));
        }
        fs::rename(&tmp, dir.join(file))?;
        if fail == FailPoint::AfterRename {
            return Err(crash("fail point: after rename"));
        }
        File::open(dir)?.sync_all()
    })();
    // A fail point imitates a crash: no cleanup.
    if r.is_err() && fail == FailPoint::None {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// State files: `.ee_history`, `.ee_counts`, `.ee_keyid`, `.ee_migrate_asked`, `config.json`.
pub fn write_state(dir: &Path, file: &str, text: &str) -> io::Result<()> {
    atomic_write(dir, file, text.as_bytes(), FailPoint::None)
}

/// Remove `.<file>.<16 hex>.tmp` files older than `max_age`. Returns the count removed.
pub fn sweep_tmp(dir: &Path, max_age: Duration) -> io::Result<usize> {
    let now = SystemTime::now();
    let mut n = 0;
    for e in fs::read_dir(dir)? {
        let e = e?;
        let Some(name) = e.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Some(inner) = name.strip_prefix('.').and_then(|s| s.strip_suffix(".tmp")) else {
            continue;
        };
        let Some((_, hex)) = inner.rsplit_once('.') else {
            continue;
        };
        if hex.len() != 16 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let Ok(meta) = e.metadata() else {
            continue; // vanished mid-scan
        };
        let old = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|d| d > max_age);
        if meta.is_file() && old && fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    Ok(n)
}

#[derive(Debug)]
pub enum LockError {
    Busy,
    Io(io::Error),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::Busy => write!(f, "busy: another ee is writing this file"),
            LockError::Io(e) => write!(f, "lock: {e}"),
        }
    }
}

/// Exclusive lock on `.<name>.lock`; released on drop.
pub struct Lock(#[allow(dead_code)] Flock<File>);

pub fn lock(dir: &Path, name: &str) -> Result<Lock, LockError> {
    let f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join(format!(".{name}.lock")))
        .map_err(LockError::Io)?;
    match Flock::lock(f, FlockArg::LockExclusiveNonblock) {
        Ok(l) => Ok(Lock(l)),
        Err((_, nix::errno::Errno::EAGAIN)) => Err(LockError::Busy),
        Err((_, e)) => Err(LockError::Io(e.into())),
    }
}

/// Create the store dir if needed and force mode 0700.
pub fn ensure_store_mode(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mode = fs::metadata(dir)?.permissions().mode() & 0o777;
    if mode != 0o700 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn valid_name_rules() {
        for ok in ["prod", "a.b-c_d", "a b", "ls", &"x".repeat(255)] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", ".hidden", &"x".repeat(256), "a/b", "a\nb", "a\0b"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn new_target_name_refuses_words() {
        for w in crate::cmd::env::cli::WORDS {
            assert!(!new_target_name(w), "{w}");
        }
        assert!(new_target_name("prod"));
        assert_eq!(MAX_STORED_NAME, 229);
        assert!(new_target_name(&"x".repeat(MAX_STORED_NAME)));
        assert!(!new_target_name(&"x".repeat(MAX_STORED_NAME + 1)));
        assert!(valid_name(&"x".repeat(255)));
        assert!(!new_target_name(".x"));
    }

    #[test]
    fn classify_files() {
        let (e, w) = classify(&[
            "prod.age",
            "prod",
            "dev.env",
            ".ee_history",
            ".prod.age.1f.tmp",
            ".prod.lock",
            "bad name",
            "config.json",
        ]);
        let got: Vec<(&str, Kind)> = e.iter().map(|e| (e.name.as_str(), e.kind)).collect();
        assert_eq!(
            got,
            [
                ("bad name", Kind::Plain),
                ("dev.env", Kind::Plain),
                ("prod", Kind::Age)
            ]
        );
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("`prod`"));
    }

    #[test]
    fn list_reads_names_only() {
        let d = tmp();
        fs::write(d.path().join("a.age"), "x").unwrap();
        fs::write(d.path().join("b"), "x").unwrap();
        fs::create_dir(d.path().join("sub")).unwrap();
        let (e, w) = list(d.path()).unwrap();
        assert_eq!(e.len(), 2);
        assert!(w.is_empty());
    }

    #[test]
    fn config_round_trip() {
        let c = Config {
            keyid: Some("f2766e98".into()),
            cache_ttl_min: 60,
            key_cmd: Some(vec!["pass".into(), "show ee".into()]),
            op: Some(serde_json::json!({"vault": "v"})),
        };
        assert_eq!(Config::parse(&c.to_json()).unwrap(), c);
    }

    #[test]
    fn config_missing() {
        let d = tmp();
        let c = Config::load(d.path()).unwrap();
        assert_eq!(c, Config::default());
        assert_eq!(c.cache_ttl_min, 480);
    }

    #[test]
    fn config_unknown_field_kept_out() {
        let c = Config::parse(r#"{"keyid":"a","zzz":1}"#).unwrap();
        assert!(!c.to_json().contains("zzz"));
    }

    #[test]
    fn config_bad_key_cmd() {
        assert!(Config::parse(r#"{"key_cmd":"pass show"}"#).is_err());
        assert!(Config::parse(r#"{"key_cmd":["a",1]}"#).is_err());
    }

    #[test]
    fn atomic_write_modes() {
        let d = tmp();
        atomic_write(d.path(), "x.age", b"hello", FailPoint::None).unwrap();
        let p = d.path().join("x.age");
        assert_eq!(fs::read(&p).unwrap(), b"hello");
        // Tests run as root; the mode bits are still ours to set and read.
        assert_eq!(mode(&p), 0o600);
        let left: Vec<_> = fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    #[test]
    fn atomic_write_fail_points() {
        for (fp, new_expected) in [
            (FailPoint::AfterWrite, false),
            (FailPoint::AfterSync, false),
            (FailPoint::AfterRename, true),
        ] {
            let d = tmp();
            atomic_write(d.path(), "x.age", b"old", FailPoint::None).unwrap();
            assert!(atomic_write(d.path(), "x.age", b"new", fp).is_err());
            let got = fs::read(d.path().join("x.age")).unwrap();
            assert_eq!(
                got,
                if new_expected {
                    &b"new"[..]
                } else {
                    &b"old"[..]
                },
                "{fp:?}"
            );
        }
    }

    #[test]
    fn sweep_removes_old_tmp() {
        let d = tmp();
        let old = d.path().join(".x.age.00000000000000ab.tmp");
        let new = d.path().join(".x.age.00000000000000cd.tmp");
        let other = d.path().join(".x.age.zz.tmp");
        for p in [&old, &new, &other] {
            fs::write(p, "t").unwrap();
        }
        let f = OpenOptions::new().write(true).open(&old).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(2 * 3600))
            .unwrap();
        assert_eq!(sweep_tmp(d.path(), Duration::from_secs(3600)).unwrap(), 1);
        assert!(!old.exists());
        assert!(new.exists());
        assert!(other.exists());
    }

    #[test]
    fn lock_is_exclusive() {
        let d = tmp();
        let l = lock(d.path(), "prod").unwrap();
        assert!(matches!(lock(d.path(), "prod"), Err(LockError::Busy)));
        assert!(lock(d.path(), "other").is_ok());
        drop(l);
        assert!(lock(d.path(), "prod").is_ok());
        assert_eq!(mode(&d.path().join(".prod.lock")), 0o600);
    }

    #[test]
    fn ensure_store_mode_fixes() {
        let d = tmp();
        let s = d.path().join("store");
        fs::create_dir(&s).unwrap();
        fs::set_permissions(&s, fs::Permissions::from_mode(0o755)).unwrap();
        ensure_store_mode(&s).unwrap();
        assert_eq!(mode(&s), 0o700);
    }
}
