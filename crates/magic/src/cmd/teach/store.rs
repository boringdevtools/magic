//! Doc files: resolve a name to file + source, sha256, atomic write, list. IO.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

use super::coded;
use super::doc::valid_doc_name;
use super::index::{Lock, lock_key, lock_to_string, parse_config, parse_lock};
use super::paths::Paths;
use super::types::Source;

/// A resolved doc file.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub path: PathBuf,
    pub source: Source,
    pub text: String,
}

/// Docs bigger than this are never read whole (lint caps files at 12 KiB anyway).
const READ_CAP: u64 = 1 << 20;

/// Reads at most [`READ_CAP`] bytes; a longer file is an error (repo files can be anything).
pub fn read_capped(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut buf = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(READ_CAP + 1).read_to_end(&mut buf))
        .with_context(|| path.display().to_string())?;
    if buf.len() as u64 > READ_CAP {
        anyhow::bail!("{}: file too large", path.display());
    }
    Ok(buf)
}

/// Text shown to a human or an agent from an untrusted source: control, bidi and zero-width
/// characters (except `\n`, `\t`) become `\u{..}` escapes.
pub fn escape_controls(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let bad = (c.is_control() && c != '\n' && c != '\t')
            || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}'..='\u{200F}' | '\u{2060}' | '\u{FEFF}' | '\u{061C}');
        if bad {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// Reads a text file; `None` when it does not exist.
pub fn read_opt(path: &Path) -> Result<Option<String>> {
    match fs::metadata(path) {
        Ok(m) if m.len() > READ_CAP => anyhow::bail!("{}: file too large", path.display()),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| path.display().to_string()),
    }
    let bytes = read_capped(path)?;
    String::from_utf8(bytes)
        .map(Some)
        .with_context(|| format!("{}: not UTF-8", path.display()))
}

fn lock_path(paths: &Paths) -> PathBuf {
    paths.data.join("teach").join("lock.toml")
}

/// `<data>/teach/docs/<market>/<tool>.toml`.
pub fn installed_path(paths: &Paths, market: &str, tool: &str) -> PathBuf {
    paths
        .data
        .join("teach")
        .join("docs")
        .join(market)
        .join(format!("{tool}.toml"))
}

/// The lock file; empty when absent.
pub fn read_lock(paths: &Paths) -> Result<Lock> {
    match read_opt(&lock_path(paths))? {
        Some(t) => parse_lock(&t),
        None => Ok(Lock::default()),
    }
}

pub fn write_lock(paths: &Paths, lock: &Lock) -> Result<()> {
    write_atomic(&lock_path(paths), lock_to_string(lock)?.as_bytes(), None)
}

/// Marketplace names from the config, `default` last; used to order installed copies.
fn market_order(paths: &Paths) -> Vec<String> {
    let cfg = read_opt(&paths.config.join("teach.toml"))
        .ok()
        .flatten()
        .and_then(|t| parse_config(&t, true).ok())
        .unwrap_or_default();
    let mut v: Vec<String> = cfg.marketplaces.into_iter().map(|m| m.name).collect();
    v.push("default".into());
    v
}

fn sorted_markets(paths: &Paths, tool: &str, keys: Vec<&String>) -> Vec<String> {
    let order = market_order(paths);
    let mut v: Vec<String> = keys
        .into_iter()
        .filter_map(|k| k.split_once('@'))
        .filter(|(t, _)| *t == tool)
        .map(|(_, m)| m.to_string())
        .collect();
    v.sort();
    v.dedup();
    v.sort_by_key(|m| order.iter().position(|o| o == m).unwrap_or(usize::MAX));
    v
}

/// Markets holding an installed doc of `tool`, in resolution order.
fn installed_doc_markets(paths: &Paths, tool: &str) -> Result<Vec<String>> {
    let lock = read_lock(paths)?;
    Ok(sorted_markets(paths, tool, lock.doc.keys().collect()))
}

/// Markets holding an installed doc or overlay of `tool`, in resolution order.
pub fn installed_markets(paths: &Paths, tool: &str) -> Result<Vec<String>> {
    let lock = read_lock(paths)?;
    Ok(sorted_markets(
        paths,
        tool,
        lock.doc.keys().chain(lock.overlay.keys()).collect(),
    ))
}

/// `<data>/teach/overlays/<market>/<tool>.toml`.
pub fn installed_overlay_path(paths: &Paths, market: &str, tool: &str) -> PathBuf {
    paths
        .data
        .join("teach")
        .join("overlays")
        .join(market)
        .join(format!("{tool}.toml"))
}

/// Installed market overlays of `tool` as `(market, path, text)`, in resolution order. Each file's
/// sha256 must equal its lock entry (mismatch or missing file: exit 4).
#[allow(dead_code)] // read by `show` (a later task)
pub fn installed_overlays(paths: &Paths, tool: &str) -> Result<Vec<(String, PathBuf, String)>> {
    let lock = read_lock(paths)?;
    let markets = sorted_markets(paths, tool, lock.overlay.keys().collect());
    let mut out = Vec::new();
    for m in markets {
        let Some(e) = lock.overlay.get(&lock_key(tool, &m)) else {
            continue;
        };
        let path = installed_overlay_path(paths, &m, tool);
        let bytes = match read_capped(&path) {
            Ok(b) => b,
            Err(_) if !path.exists() => {
                return Err(coded(
                    4,
                    format!(
                        "{}: installed overlay is missing (lock entry exists); run `magic teach install {tool}@{m}`",
                        path.display()
                    ),
                ));
            }
            Err(e) => return Err(e),
        };
        if sha256_hex(&bytes) != e.sha256 {
            return Err(coded(
                4,
                format!(
                    "{}: sha256 differs from lock.toml (edited or corrupt); run `magic teach install {tool}@{m}`",
                    path.display()
                ),
            ));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| coded(1, format!("{}: not UTF-8", path.display())))?;
        out.push((m, path, text));
    }
    Ok(out)
}

/// `(tool, market, path)` of every installed doc, sorted.
pub fn list_installed(paths: &Paths) -> Vec<(String, String, PathBuf)> {
    let Ok(lock) = read_lock(paths) else {
        return vec![];
    };
    lock.doc
        .keys()
        .filter_map(|k| k.split_once('@'))
        .map(|(t, m)| (t.to_string(), m.to_string(), installed_path(paths, m, t)))
        .collect()
}

fn local_doc(tool: &str, paths: &Paths) -> Result<Option<Resolved>> {
    let path = paths.local_doc(tool);
    Ok(read_opt(&path)?.map(|text| Resolved {
        path,
        source: Source::Local,
        text,
    }))
}

/// An installed copy; its sha256 must equal the lock entry (exit 4 otherwise).
fn installed_doc(tool: &str, market: &str, paths: &Paths) -> Result<Option<Resolved>> {
    let lock = read_lock(paths)?;
    let Some(e) = lock.doc.get(&lock_key(tool, market)) else {
        return Ok(None);
    };
    let path = installed_path(paths, market, tool);
    let Some(bytes) = (match read_capped(&path) {
        Ok(b) => Some(b),
        Err(_) if !path.exists() => None,
        Err(e) => return Err(e),
    }) else {
        return Err(coded(
            4,
            format!(
                "{}: installed file is missing (lock entry exists)",
                path.display()
            ),
        ));
    };
    if sha256_hex(&bytes) != e.sha256 {
        return Err(coded(
            4,
            format!(
                "{}: sha256 differs from lock.toml (edited or corrupt); run `magic teach install {tool}@{market}`",
                path.display()
            ),
        ));
    }
    let text =
        String::from_utf8(bytes).map_err(|_| coded(1, format!("{}: not UTF-8", path.display())))?;
    Ok(Some(Resolved {
        path,
        source: Source::Market {
            name: market.to_string(),
            commit: e.commit.clone(),
            sha256: e.sha256.clone(),
        },
        text,
    }))
}

/// Bare name: `local`, then installed markets in resolution order. `tool@local` and
/// `tool@<market>` pick one. No network.
pub fn resolve(tool: &str, market: Option<&str>, paths: &Paths) -> Result<Option<Resolved>> {
    if !valid_doc_name(tool) {
        return Ok(None);
    }
    match market {
        Some("local") => local_doc(tool, paths),
        Some(m) => installed_doc(tool, m, paths),
        None => {
            let markets = installed_doc_markets(paths, tool)?;
            if let Some(r) = local_doc(tool, paths)? {
                if let Some(m) = markets.first() {
                    eprintln!("note: {tool} is in local and {m}; showing local (use {tool}@{m})");
                }
                return Ok(Some(r));
            }
            for m in markets {
                if let Some(r) = installed_doc(tool, &m, paths)? {
                    return Ok(Some(r));
                }
            }
            Ok(None)
        }
    }
}

/// `(name, path)` of every `*.toml` in `dir`, sorted by name.
fn toml_files(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = fs::read_dir(dir) else {
        return vec![];
    };
    let mut v: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_name()?.to_str()?.strip_suffix(".toml")?.to_string();
            p.is_file().then_some((stem, p))
        })
        .collect();
    v.sort();
    v
}

/// Local docs, sorted by name.
pub fn list(paths: &Paths) -> Vec<(String, PathBuf)> {
    toml_files(&paths.local_docs_dir())
}

/// User overlays, sorted by name.
pub fn list_overlays(paths: &Paths) -> Vec<(String, PathBuf)> {
    toml_files(&paths.user_overlays_dir())
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// Names sharing a prefix with `tool` or within edit distance 2.
pub fn near<'a>(tool: &str, names: &'a [String]) -> Vec<&'a str> {
    names
        .iter()
        .filter(|n| {
            n.as_str() != tool
                && (n.starts_with(tool) || tool.starts_with(n.as_str()) || distance(tool, n) <= 2)
        })
        .map(String::as_str)
        .collect()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// tmp file in the same dir + rename; `mode` applied before the rename.
pub fn write_atomic(path: &Path, bytes: &[u8], mode: Option<u32>) -> Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty());
    let dir = dir.unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir).with_context(|| dir.display().to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    if let Some(m) = mode {
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(m))?;
    }
    tmp.persist(path)
        .map_err(|e| e.error)
        .with_context(|| path.display().to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn atomic_write_mode_and_replace() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a/b/x.toml");
        write_atomic(&f, b"one", Some(0o600)).unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"one");
        assert_eq!(
            fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        write_atomic(&f, b"two", Some(0o644)).unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"two");
        assert_eq!(
            fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o644
        );
        let n = fs::read_dir(f.parent().unwrap()).unwrap().count();
        assert_eq!(n, 1, "no tmp file left");
    }

    #[test]
    fn resolve_local_only() {
        let d = tempfile::tempdir().unwrap();
        let p = Paths::from(d.path().to_str(), None, None, None, d.path());
        write_atomic(&p.local_doc("abc"), b"x", None).unwrap();
        assert!(resolve("abc", None, &p).unwrap().is_some());
        assert!(resolve("abc", Some("local"), &p).unwrap().is_some());
        assert!(resolve("abc", Some("other"), &p).unwrap().is_none());
        assert!(resolve("nope", None, &p).unwrap().is_none());
        assert!(resolve("../abc", None, &p).unwrap().is_none());
        assert_eq!(list(&p).len(), 1);
    }

    #[test]
    fn near_names() {
        let names: Vec<String> = ["auth0", "auth", "gh", "authx0", "zzzzzz"]
            .map(String::from)
            .to_vec();
        assert_eq!(near("auth1", &names), vec!["auth0", "auth", "authx0"]);
        assert_eq!(near("g", &names), vec!["gh"]);
        assert!(near("kubectl", &names).is_empty());
    }
}
