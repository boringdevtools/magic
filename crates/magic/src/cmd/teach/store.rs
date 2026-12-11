//! Doc files: resolve a name to file + source, sha256, atomic write, list. IO.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

use super::doc::valid_doc_name;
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

/// Reads a text file; `None` when it does not exist.
pub fn read_opt(path: &Path) -> Result<Option<String>> {
    match fs::metadata(path) {
        Ok(m) if m.len() > READ_CAP => anyhow::bail!("{}: file too large", path.display()),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| path.display().to_string()),
    }
    fs::read_to_string(path)
        .map(Some)
        .with_context(|| path.display().to_string())
}

/// S1: local docs only (`market` other than `local` = not found).
pub fn resolve(tool: &str, market: Option<&str>, paths: &Paths) -> Result<Option<Resolved>> {
    if !valid_doc_name(tool) || !matches!(market, None | Some("local")) {
        return Ok(None);
    }
    let path = paths.local_doc(tool);
    Ok(read_opt(&path)?.map(|text| Resolved {
        path,
        source: Source::Local,
        text,
    }))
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

// Used by S2 (install, lock) and trust.
#[allow(dead_code)]
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// tmp file in the same dir + rename; `mode` applied before the rename.
// Used by S2 (install, lock.toml) and S3 (`teach new`), and by trust.
#[allow(dead_code)]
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
