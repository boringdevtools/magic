//! Migration of plain files: every regular non-dot file without a `.age`
//! suffix is encrypted (phase 1, originals untouched); only after a clean
//! phase 1 are the originals overwritten with zeros and removed (phase 2).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::crypt::{self, CryptError};
use super::emit::{EeError, Exit};
use super::key::MasterKey;
use super::store::{self, FailPoint, Paths};
use super::unlock::TtyPrompt;
use super::{Ctx, unlock_keys};

/// Why a file was not encrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    Io(String),
    TooLarge,
    /// The encrypted file's name (plus temp/lock suffixes) would exceed NAME_MAX.
    TooLong,
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Reason::Io(m) => write!(f, "{m}"),
            Reason::TooLarge => write!(f, "too large"),
            Reason::TooLong => write!(
                f,
                "name too long to encrypt (max {} bytes); rename the file, then run `ee migrate` again",
                store::MAX_STORED_NAME
            ),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pub encrypt: Vec<String>,
    pub skip: Vec<(String, Reason)>,
}

/// Candidates are `(name, size or the IO error text)`.
pub fn plan(candidates: &[(String, Result<u64, String>)]) -> Plan {
    let mut p = Plan {
        encrypt: vec![],
        skip: vec![],
    };
    for (name, size) in candidates {
        match size {
            _ if name.len() > store::MAX_STORED_NAME => {
                p.skip.push((name.clone(), Reason::TooLong))
            }
            Err(m) => p.skip.push((name.clone(), Reason::Io(m.clone()))),
            Ok(n) if *n > crypt::MAX_LEN as u64 => p.skip.push((name.clone(), Reason::TooLarge)),
            Ok(_) => p.encrypt.push(name.clone()),
        }
    }
    p
}

/// File name for the encrypted copy of plain `name`. `existing_age_same` is
/// `None` without a `name.age`, else whether it already holds this content.
pub fn target(name: &str, existing_age_same: Option<bool>, now: u64) -> String {
    match existing_age_same {
        None | Some(true) => format!("{name}.age"),
        Some(false) => format!("{name}-plain-{now}.age"),
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

type Candidate = (String, Result<u64, String>);

struct Scan {
    cands: Vec<Candidate>,
    /// Regular files whose name `ee` cannot address (lossy text).
    invalid: Vec<String>,
    /// Files named `*.age` without an age header.
    not_age: Vec<String>,
}

fn has_age_header(path: &Path) -> bool {
    let mut b = [0u8; 21];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut b))
        .is_ok()
        && &b == b"age-encryption.org/v1"
}

/// Regular non-dot files (and symlinks to files) without the age suffix.
fn scan(dir: &Path) -> io::Result<Scan> {
    let mut sc = Scan {
        cands: vec![],
        invalid: vec![],
        not_age: vec![],
    };
    for e in fs::read_dir(dir)? {
        let e = e?;
        let os = e.file_name();
        let lossy = os.to_string_lossy().into_owned();
        if lossy.starts_with('.') || lossy == "config.json" {
            continue;
        }
        let Ok(lt) = e.file_type() else { continue };
        let regular = lt.is_file()
            || (lt.is_symlink() && fs::metadata(e.path()).map(|m| m.is_file()).unwrap_or(true));
        if !regular {
            continue;
        }
        let Some(name) = os.to_str().filter(|n| store::valid_name(n)) else {
            sc.invalid.push(lossy);
            continue;
        };
        if name.ends_with(".age") {
            if !has_age_header(&e.path()) {
                sc.not_age.push(name.to_string());
            }
            continue;
        }
        let size = fs::metadata(e.path())
            .map(|m| m.len())
            .map_err(|e| e.to_string());
        sc.cands.push((name.to_string(), size));
    }
    sc.cands.sort_by(|a, b| a.0.cmp(&b.0));
    sc.invalid.sort();
    sc.not_age.sort();
    Ok(sc)
}

fn digest(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

fn read_bounded(path: &Path) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut buf = Zeroizing::new(Vec::new());
    File::open(path)?
        .take(crypt::MAX_LEN as u64 + 1)
        .read_to_end(&mut buf)?;
    Ok(buf)
}

struct Outcome {
    /// `(name, is symlink, sha256 of the sealed content)` of verified files.
    done: Vec<(String, bool, [u8; 32])>,
    skipped: Vec<(String, Reason)>,
}

/// Phase 1 for one file; returns the encrypted file's name.
fn encrypt_one(dir: &Path, keys: &[MasterKey], name: &str) -> Result<(String, [u8; 32]), Reason> {
    if name.len() > store::MAX_STORED_NAME {
        return Err(Reason::TooLong);
    }
    let _lock = store::lock(dir, name).map_err(|e| Reason::Io(e.to_string()))?;
    let content = read_bounded(&dir.join(name)).map_err(|e| Reason::Io(e.to_string()))?;
    if content.len() > crypt::MAX_LEN {
        return Err(Reason::TooLarge);
    }
    let own = format!("{name}.age");
    let same = if dir.join(&own).exists() {
        Some(
            fs::read(dir.join(&own))
                .ok()
                .and_then(|b| crypt::open(name, &b, keys).ok())
                .is_some_and(|(c, _)| c[..] == content[..]),
        )
    } else {
        None
    };
    let mut t = now_secs();
    let file = loop {
        let f = target(name, same, t);
        if f.len() - ".age".len() > store::MAX_STORED_NAME {
            return Err(Reason::TooLong);
        }
        if f == own || !dir.join(&f).exists() {
            break f;
        }
        t += 1;
    };
    let stem = file.strip_suffix(".age").unwrap_or(&file);
    let _target_lock = if file == own {
        None
    } else {
        Some(store::lock(dir, stem).map_err(|e| Reason::Io(e.to_string()))?)
    };
    if !(file == own && same == Some(true)) {
        let sealed = crypt::seal(stem, &content, &keys[0]).map_err(|e| match e {
            CryptError::TooLarge => Reason::TooLarge,
            e => Reason::Io(EeError::from(e).msg),
        })?;
        store::atomic_write(dir, &file, &sealed, FailPoint::None)
            .map_err(|e| Reason::Io(e.to_string()))?;
    }
    let back = fs::read(dir.join(&file)).map_err(|e| Reason::Io(e.to_string()))?;
    match crypt::open(stem, &back, keys) {
        Ok((c, _)) if c[..] == content[..] => Ok((file, digest(&content))),
        _ => Err(Reason::Io(format!("{file}: read-back check failed"))),
    }
}

fn phase1(
    dir: &Path,
    keys: &[MasterKey],
    names: Vec<String>,
    mut skipped: Vec<(String, Reason)>,
) -> Outcome {
    let mut done = vec![];
    for name in names {
        match encrypt_one(dir, keys, &name) {
            Ok((file, hash)) => {
                eprintln!("encrypted {name} -> {file}");
                let link = fs::symlink_metadata(dir.join(&name)).is_ok_and(|m| m.is_symlink());
                done.push((name, link, hash));
            }
            Err(r) => skipped.push((name, r)),
        }
    }
    Outcome { done, skipped }
}

/// Overwrites the original with zeros (same length), syncs, unlinks. A symlink
/// or a hard-linked file (other names share the data) is only unlinked; a file
/// that cannot be opened for writing is unlinked with a warning.
fn wipe(dir: &Path, name: &str, link: bool) -> io::Result<()> {
    let path = dir.join(name);
    if !link {
        let meta = fs::metadata(&path)?;
        if meta.nlink() > 1 {
            eprintln!("warning: {name} has other hard links; removed without overwriting");
        } else {
            match OpenOptions::new().write(true).open(&path) {
                Ok(mut f) => {
                    let zeros = [0u8; 8192];
                    let mut left = meta.len();
                    while left > 0 {
                        let n = left.min(zeros.len() as u64) as usize;
                        f.write_all(&zeros[..n])?;
                        left -= n as u64;
                    }
                    f.sync_all()?;
                }
                Err(e) => eprintln!("warning: cannot overwrite {name} ({e}); removing it"),
            }
        }
    }
    fs::remove_file(&path)
}

/// Phase 2 for one file under its lock: the original must still be what was
/// sealed, else it is left alone.
fn finish_one(dir: &Path, name: &str, link: bool, hash: &[u8; 32]) -> Result<(), String> {
    let _lock = store::lock(dir, name).map_err(|e| e.to_string())?;
    let now = read_bounded(&dir.join(name)).map_err(|e| e.to_string())?;
    if digest(&now) != *hash {
        return Err("changed since it was encrypted; left in place".into());
    }
    drop(now);
    wipe(dir, name, link).map_err(|e| e.to_string())
}

fn execute(paths: &Paths, keys: &[MasterKey], plan: Plan, keep_plain: bool) -> Result<(), EeError> {
    let dir = &paths.store;
    let out = phase1(dir, keys, plan.encrypt, plan.skip);
    if !out.skipped.is_empty() {
        for (n, r) in &out.skipped {
            eprintln!("skipped {n}: {r}");
        }
        return Err(EeError::new(
            Exit::Error,
            format!(
                "{} file(s) not encrypted; no original was removed (fix and run `ee migrate` again)",
                out.skipped.len()
            ),
        ));
    }
    if !keep_plain {
        let mut failed = 0;
        for (n, link, hash) in &out.done {
            if let Err(e) = finish_one(dir, n, *link, hash) {
                eprintln!("could not remove {n}: {e}");
                failed += 1;
            }
        }
        let _ = File::open(dir).and_then(|d| d.sync_all());
        if failed > 0 {
            return Err(EeError::new(
                Exit::Error,
                format!("{failed} original(s) not removed"),
            ));
        }
    }
    Ok(())
}

const ROTATE_NOTICE: &str = "these values were stored in clear and old copies may survive in backups, snapshots or sync; rotate them";

/// `keep_plain` leaves the originals, so the next run encrypts them again
/// (reusing an identical copy): `--keep-plain` is not idempotent.
pub fn run(ctx: &Ctx, dry_run: bool, keep_plain: bool) -> Result<(), EeError> {
    let dir = &ctx.paths.store;
    let sc = scan(dir).map_err(|e| EeError::new(Exit::Error, e.to_string()))?;
    for n in &sc.not_age {
        eprintln!("warning: {n} is not an age file");
    }
    for n in &sc.invalid {
        eprintln!("error: cannot migrate {n}: invalid name, rename it");
    }
    let invalid = || {
        EeError::new(
            Exit::Error,
            format!(
                "{} file(s) with invalid names not migrated",
                sc.invalid.len()
            ),
        )
    };
    if sc.cands.is_empty() {
        eprintln!("nothing to migrate");
        return if sc.invalid.is_empty() {
            Ok(())
        } else {
            Err(invalid())
        };
    }
    let p = plan(&sc.cands);
    if dry_run {
        for n in &p.encrypt {
            let note = if dir.join(format!("{n}.age")).exists() {
                format!(" ({n}.age exists: reused when identical, else {n}-plain-<time>.age)")
            } else {
                String::new()
            };
            eprintln!("would encrypt {n} -> {n}.age{note}");
        }
        for (n, r) in &p.skip {
            eprintln!("would skip {n}: {r}");
        }
        return if sc.invalid.is_empty() {
            Ok(())
        } else {
            Err(invalid())
        };
    }
    let keys = unlock_keys(ctx, &TtyPrompt)?;
    execute(&ctx.paths, &keys, p, keep_plain)?;
    eprintln!("{ROTATE_NOTICE}");
    if sc.invalid.is_empty() {
        Ok(())
    } else {
        Err(invalid())
    }
}

/// Encrypts just `name` (same two phases), for "encrypt <name> now?".
pub fn one(ctx: &Ctx, name: &str) -> Result<(), EeError> {
    let keys = unlock_keys(ctx, &TtyPrompt)?;
    one_with(&ctx.paths, &keys, name)
}

fn one_with(paths: &Paths, keys: &[MasterKey], name: &str) -> Result<(), EeError> {
    let size = fs::metadata(paths.store.join(name))
        .map(|m| m.len())
        .map_err(|e| e.to_string());
    let p = plan(&[(name.to_string(), size)]);
    execute(paths, keys, p, false)?;
    eprintln!("{ROTATE_NOTICE}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> MasterKey {
        MasterKey::from_bytes([7; 32])
    }

    fn paths(d: &Path) -> Paths {
        Paths {
            store: d.to_path_buf(),
            data: d.join("data"),
        }
    }

    #[test]
    fn plan_too_long_name() {
        let long = "x".repeat(store::MAX_STORED_NAME + 1);
        let ok = "y".repeat(store::MAX_STORED_NAME);
        let p = plan(&[(long.clone(), Ok(1)), (ok.clone(), Ok(1))]);
        assert_eq!(p.skip, vec![(long, Reason::TooLong)]);
        assert_eq!(p.encrypt, vec![ok]);
    }

    #[test]
    fn plan_reasons() {
        let big = crypt::MAX_LEN as u64 + 1;
        let p = plan(&[
            ("a".into(), Ok(3)),
            ("b".into(), Ok(big)),
            ("c".into(), Err("denied".into())),
        ]);
        assert_eq!(p.encrypt, vec!["a"]);
        assert_eq!(
            p.skip,
            vec![
                ("b".to_string(), Reason::TooLarge),
                ("c".to_string(), Reason::Io("denied".into()))
            ]
        );
    }

    #[test]
    fn target_names() {
        assert_eq!(target("x", None, 5), "x.age");
        assert_eq!(target("x", Some(true), 5), "x.age");
        assert_eq!(target("x", Some(false), 5), "x-plain-5.age");
    }

    #[test]
    fn one_file_only() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), "A=1\n").unwrap();
        fs::write(d.path().join("b"), "B=2\n").unwrap();
        one_with(&paths(d.path()), &[key()], "a").unwrap();
        assert!(!d.path().join("a").exists());
        assert!(d.path().join("b").exists());
        assert!(!d.path().join("b.age").exists());
        let bytes = fs::read(d.path().join("a.age")).unwrap();
        let (c, _) = crypt::open("a", &bytes, &[key()]).unwrap();
        assert_eq!(&c[..], b"A=1\n");
    }

    #[test]
    fn changed_original_is_not_wiped() {
        let d = tempfile::tempdir().unwrap();
        let h = digest(b"A=1\n");
        fs::write(d.path().join("a"), "A=2\n").unwrap();
        assert!(finish_one(d.path(), "a", false, &h).is_err());
        assert_eq!(fs::read(d.path().join("a")).unwrap(), b"A=2\n");
        fs::write(d.path().join("a"), "A=1\n").unwrap();
        finish_one(d.path(), "a", false, &h).unwrap();
        assert!(!d.path().join("a").exists());
    }

    #[test]
    fn one_missing_file_errors() {
        let d = tempfile::tempdir().unwrap();
        assert!(one_with(&paths(d.path()), &[key()], "nope").is_err());
    }

    #[test]
    fn symlink_target_is_not_wiped() {
        let d = tempfile::tempdir().unwrap();
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("real"), "R=1\n").unwrap();
        std::os::unix::fs::symlink(t.path().join("real"), d.path().join("l")).unwrap();
        one_with(&paths(d.path()), &[key()], "l").unwrap();
        assert!(fs::symlink_metadata(d.path().join("l")).is_err());
        assert_eq!(fs::read(t.path().join("real")).unwrap(), b"R=1\n");
        assert!(d.path().join("l.age").exists());
    }
}
