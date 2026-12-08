//! magic doctor checks for ee secrets. Pure `lines` over collected `Facts`;
//! collecting never unlocks, never prompts and never reads file bodies.
#![allow(dead_code)] // used by doctor.rs only

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use super::store::{self, Config, Kind, Paths};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub level: Level,
    pub text: String,
    pub fix: String,
}

#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub slot_present: bool,
    pub age_files: usize,
    /// Names of plain files (never contents).
    pub plain: Vec<String>,
    pub cfg_keyid: Option<String>,
    pub file_keyid: Option<String>,
    /// `None` = no OS keyring on this build.
    pub keyring_ok: Option<bool>,
    pub cache_ok: bool,
    pub store_mode: Option<u32>,
    /// Files whose mode is open to group/other: (name, mode).
    pub loose_files: Vec<(String, u32)>,
    pub stale_tmp: usize,
    /// Abandoned `magic-ee.*` editor temp dirs (may hold plaintext).
    pub stale_edit: usize,
    pub init_v: Option<String>,
    /// `MAGIC_EE_KEY_FILE` problem (path, reason), if set and insecure.
    pub key_file_problem: Option<(String, String)>,
}

fn line(level: Level, text: &str, fix: &str) -> Line {
    Line {
        level,
        text: text.to_string(),
        fix: fix.to_string(),
    }
}

pub fn lines(f: &Facts) -> Vec<Line> {
    let mut v = Vec::new();
    let any_files = f.age_files + f.plain.len() > 0;
    if !f.slot_present && !any_files {
        v.push(line(Level::Ok, "not set up (run `ee key init`)", ""));
    } else {
        if !f.slot_present && f.age_files > 0 {
            v.push(line(
                Level::Fail,
                "key.age is missing but encrypted files exist",
                "restore key.age or run `ee key import`",
            ));
        }
        if f.slot_present {
            v.push(line(Level::Ok, "key slot key.age present", ""));
        }
        if let (Some(c), Some(k)) = (&f.cfg_keyid, &f.file_keyid)
            && c != k
        {
            v.push(line(
                Level::Fail,
                &format!("key id mismatch: config {c}, .ee_keyid {k}"),
                "run `ee key status`",
            ));
        }
        if !f.plain.is_empty() {
            v.push(line(
                Level::Fail,
                &format!(
                    "{} plain file(s) in the store: {}",
                    f.plain.len(),
                    f.plain.join(", ")
                ),
                "ee migrate",
            ));
        }
    }
    if f.keyring_ok == Some(false) {
        v.push(line(
            Level::Warn,
            "OS keyring unreachable",
            "start a Secret Service (gnome-keyring, KeePassXC) or use `key_cmd`",
        ));
    }
    if !f.cache_ok {
        v.push(line(
            Level::Warn,
            "key cache unavailable (kernel keyring)",
            "every `ee` will ask for the key",
        ));
    }
    if let Some(m) = f.store_mode
        && m & 0o077 != 0
    {
        v.push(line(
            Level::Warn,
            &format!("store directory mode {m:04o}"),
            "chmod 700 ~/.config/envvars",
        ));
    }
    for (n, m) in &f.loose_files {
        v.push(line(
            Level::Warn,
            &format!("{n}: mode {m:04o}"),
            &format!("chmod 600 ~/.config/envvars/'{n}'"),
        ));
    }
    if f.stale_tmp > 0 {
        v.push(line(
            Level::Warn,
            &format!("{} stale temp file(s) in the store", f.stale_tmp),
            "any `ee` command removes them",
        ));
    }
    if f.stale_edit > 0 {
        v.push(line(
            Level::Warn,
            &format!(
                "{} stale ee edit temp dir(s) (may hold plaintext)",
                f.stale_edit
            ),
            "run any `ee` command to wipe them",
        ));
    }
    if let Some((p, why)) = &f.key_file_problem {
        v.push(line(
            Level::Fail,
            &format!("MAGIC_EE_KEY_FILE {p}: {why}"),
            &format!("chmod 600 '{p}'"),
        ));
    }
    match f.init_v.as_deref() {
        Some("2") => v.push(line(Level::Ok, "shell wrapper v2", "")),
        _ => v.push(line(
            Level::Warn,
            "shell wrapper is not v2 (MAGIC_INIT_V)",
            "open a new shell",
        )),
    }
    v
}

fn count_stale(dir: &Path, max_age: Duration) -> usize {
    let now = SystemTime::now();
    let Ok(rd) = fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .filter(|e| {
            let n = e.file_name();
            let Some(inner) = n
                .to_str()
                .and_then(|s| s.strip_prefix('.'))
                .and_then(|s| s.strip_suffix(".tmp"))
            else {
                return false;
            };
            let hex_ok = inner
                .rsplit_once('.')
                .is_some_and(|(_, h)| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()));
            hex_ok
                && e.metadata().is_ok_and(|m| {
                    m.is_file()
                        && m.modified()
                            .ok()
                            .and_then(|t| now.duration_since(t).ok())
                            .is_some_and(|d| d > max_age)
                })
        })
        .count()
}

fn mode(p: &Path) -> Option<u32> {
    fs::metadata(p).ok().map(|m| m.permissions().mode() & 0o777)
}

#[cfg(all(feature = "keyring", target_os = "linux"))]
fn keyring_probe() -> Option<bool> {
    let bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|v| !v.is_empty())
        || std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|d| Path::new(&d).join("bus").exists());
    Some(bus)
}
#[cfg(not(all(feature = "keyring", target_os = "linux")))]
fn keyring_probe() -> Option<bool> {
    None
}

#[cfg(target_os = "linux")]
fn cache_probe() -> bool {
    use linux_keyutils::{KeyRing, KeyRingIdentifier};
    KeyRing::from_special_id(KeyRingIdentifier::User, false).is_ok()
}
#[cfg(not(target_os = "linux"))]
fn cache_probe() -> bool {
    true
}

/// Same check as the key source (shared open + fstat). Never reads the body.
fn key_file_problem() -> Option<(String, String)> {
    let p = std::env::var("MAGIC_EE_KEY_FILE")
        .ok()
        .filter(|v| !v.is_empty())?;
    super::unlock::open_key_file(&p).err().map(|e| (p, e))
}

impl Facts {
    /// Reads names, modes, config and `MAGIC_INIT_V`. Never unlocks or prompts.
    pub fn collect(paths: &Paths) -> Facts {
        let (entries, _) = store::list(&paths.store).unwrap_or_default();
        let cfg = Config::load(&paths.store).unwrap_or_default();
        let mut loose = Vec::new();
        if let Ok(rd) = fs::read_dir(&paths.store) {
            for e in rd.flatten() {
                let (Some(n), Ok(m)) = (e.file_name().to_str().map(str::to_string), e.metadata())
                else {
                    continue;
                };
                if m.is_file() && m.permissions().mode() & 0o077 != 0 {
                    loose.push((n, m.permissions().mode() & 0o777));
                }
            }
        }
        loose.sort();
        let max_age = Duration::from_secs(3600);
        Facts {
            slot_present: paths.data.join("key.age").is_file(),
            age_files: entries.iter().filter(|e| e.kind == Kind::Age).count(),
            plain: entries
                .iter()
                .filter(|e| e.kind == Kind::Plain)
                .map(|e| e.name.clone())
                .collect(),
            cfg_keyid: cfg.keyid,
            file_keyid: fs::read_to_string(paths.store.join(".ee_keyid"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            keyring_ok: keyring_probe(),
            cache_ok: cache_probe(),
            store_mode: mode(&paths.store),
            loose_files: loose,
            stale_tmp: count_stale(&paths.store, max_age) + count_stale(&paths.data, max_age),
            stale_edit: super::edit::temp_bases()
                .iter()
                .map(|b| super::edit::stale_dirs(b).len())
                .sum(),
            init_v: std::env::var("MAGIC_INIT_V").ok(),
            key_file_problem: key_file_problem(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy() -> Facts {
        Facts {
            slot_present: true,
            age_files: 2,
            cfg_keyid: Some("f2766e98".into()),
            file_keyid: Some("f2766e98".into()),
            keyring_ok: Some(true),
            cache_ok: true,
            store_mode: Some(0o700),
            init_v: Some("2".into()),
            ..Facts::default()
        }
    }

    fn has(v: &[Line], l: Level, needle: &str) -> bool {
        v.iter().any(|x| x.level == l && x.text.contains(needle))
    }

    #[test]
    fn healthy_is_all_ok() {
        assert!(lines(&healthy()).iter().all(|l| l.level == Level::Ok));
    }

    #[test]
    fn empty_store_not_set_up() {
        let f = Facts {
            cache_ok: true,
            init_v: Some("2".into()),
            ..Facts::default()
        };
        let v = lines(&f);
        assert!(has(&v, Level::Ok, "ee key init"));
        assert!(v.iter().all(|l| l.level == Level::Ok));
    }

    #[test]
    fn slot_missing_with_files_fails() {
        let f = Facts {
            slot_present: false,
            ..healthy()
        };
        assert!(has(&lines(&f), Level::Fail, "key.age is missing"));
    }

    #[test]
    fn keyid_mismatch_fails() {
        let f = Facts {
            file_keyid: Some("deadbeef".into()),
            ..healthy()
        };
        assert!(has(&lines(&f), Level::Fail, "key id mismatch"));
    }

    #[test]
    fn keyring_and_cache_warn() {
        let f = Facts {
            keyring_ok: Some(false),
            cache_ok: false,
            ..healthy()
        };
        let v = lines(&f);
        assert!(has(&v, Level::Warn, "keyring unreachable"));
        assert!(has(&v, Level::Warn, "cache unavailable"));
    }

    #[test]
    fn plain_files_fail_with_migrate() {
        let f = Facts {
            plain: vec!["a".into(), "b".into()],
            ..healthy()
        };
        let v = lines(&f);
        let l = v.iter().find(|l| l.level == Level::Fail).unwrap();
        assert!(l.text.contains("2 plain") && l.text.contains("a, b"));
        assert_eq!(l.fix, "ee migrate");
    }

    #[test]
    fn plain_only_store_still_fails() {
        let f = Facts {
            plain: vec!["a".into()],
            cache_ok: true,
            init_v: Some("2".into()),
            ..Facts::default()
        };
        assert!(has(&lines(&f), Level::Fail, "1 plain"));
    }

    #[test]
    fn modes_warn_with_chmod() {
        let f = Facts {
            store_mode: Some(0o755),
            loose_files: vec![("prod.age".into(), 0o644)],
            ..healthy()
        };
        let v = lines(&f);
        assert!(has(&v, Level::Warn, "0755") && has(&v, Level::Warn, "0644"));
        assert!(
            v.iter()
                .filter(|l| l.level == Level::Warn)
                .all(|l| l.fix.contains("chmod"))
        );
    }

    #[test]
    fn stale_edit_warns() {
        let f = Facts {
            stale_edit: 2,
            ..Facts::default()
        };
        assert!(has(&lines(&f), Level::Warn, "stale ee edit temp"));
    }

    #[test]
    fn stale_tmp_warns() {
        let f = Facts {
            stale_tmp: 1,
            ..healthy()
        };
        assert!(has(&lines(&f), Level::Warn, "stale temp"));
    }

    #[test]
    fn loose_key_file_fails() {
        let f = Facts {
            key_file_problem: Some(("/k".into(), "permissions 0644 are too open".into())),
            ..healthy()
        };
        let v = lines(&f);
        assert!(has(&v, Level::Fail, "MAGIC_EE_KEY_FILE /k"));
        assert!(v.iter().any(|l| l.fix == "chmod 600 '/k'"));
    }

    #[test]
    fn init_v() {
        let f = Facts {
            init_v: None,
            ..healthy()
        };
        let v = lines(&f);
        assert!(
            has(&v, Level::Warn, "MAGIC_INIT_V") && v.iter().any(|l| l.fix.contains("new shell"))
        );
        assert!(has(&lines(&healthy()), Level::Ok, "wrapper v2"));
    }

    #[test]
    fn collect_reads_names_not_bodies() {
        let d = tempfile::tempdir().unwrap();
        let store = d.path().join("s");
        let data = d.path().join("d");
        fs::create_dir_all(&store).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(store.join("old"), "EE_TEST_PLAINTEXT_MARKER").unwrap();
        fs::write(store.join("p.age"), "x").unwrap();
        fs::write(store.join(".ee_keyid"), "abcd1234\n").unwrap();
        let f = Facts::collect(&Paths { store, data });
        assert_eq!(f.plain, vec!["old".to_string()]);
        assert_eq!(f.age_files, 1);
        assert!(!f.slot_present);
        assert_eq!(f.file_keyid.as_deref(), Some("abcd1234"));
        let all: String = lines(&f)
            .iter()
            .map(|l| format!("{}{}", l.text, l.fix))
            .collect();
        assert!(!all.contains("EE_TEST_PLAINTEXT_MARKER"));
    }
}
