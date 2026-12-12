//! sha256 of a plugin directory: the canonical file list plus contents.
//!
//! Every regular file under the directory, sorted by its `/`-separated relative path, feeds
//! `<path>\0<x|->\0<len>\0<bytes>` into one sha256 (`x` = owner-executable on unix). A symlink or
//! any other non-regular entry is an error (installs never contain one). Used by the marketplace
//! index (`palette-index.toml` `sha256`), the lock file and the re-check at plugin start.

use std::fs;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

/// Files bigger than this are refused (a plugin dir is code + data, not media).
pub const MAX_FILE: u64 = 64 << 20;
/// More entries than this are refused.
pub const MAX_FILES: usize = 10_000;

fn walk(root: &Path, rel: &str, out: &mut Vec<(String, std::path::PathBuf)>) -> Result<(), String> {
    let dir = if rel.is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel)
    };
    let rd = fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in rd {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        let name = e.file_name();
        let Some(name) = name.to_str() else {
            return Err(format!("{}: file name is not UTF-8", dir.display()));
        };
        let r = if rel.is_empty() {
            name.to_string()
        } else {
            format!("{rel}/{name}")
        };
        let ft = e
            .file_type()
            .map_err(|err| format!("{}: {err}", e.path().display()))?;
        if ft.is_symlink() {
            return Err(format!("{r}: symlink refused"));
        } else if ft.is_dir() {
            walk(root, &r, out)?;
        } else if ft.is_file() {
            out.push((r, e.path()));
        } else {
            return Err(format!("{r}: not a regular file"));
        }
        if out.len() > MAX_FILES {
            return Err(format!("more than {MAX_FILES} files"));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn exec_bit(m: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o100 != 0
}

#[cfg(not(unix))]
fn exec_bit(_m: &fs::Metadata) -> bool {
    false
}

/// The sorted relative file list of `dir` (what [`dir_sha256`] hashes).
pub fn files(dir: &Path) -> Result<Vec<String>, String> {
    let mut v = Vec::new();
    walk(dir, "", &mut v)?;
    let mut names: Vec<String> = v.into_iter().map(|(r, _)| r).collect();
    names.sort();
    Ok(names)
}

/// Lower-case hex sha256 of `dir` (see the module doc).
pub fn dir_sha256(dir: &Path) -> Result<String, String> {
    let mut v = Vec::new();
    walk(dir, "", &mut v)?;
    v.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = Sha256::new();
    for (rel, path) in v {
        let f = fs::File::open(&path).map_err(|e| format!("{rel}: {e}"))?;
        let m = f.metadata().map_err(|e| format!("{rel}: {e}"))?;
        if m.len() > MAX_FILE {
            return Err(format!("{rel}: over {} MiB", MAX_FILE >> 20));
        }
        let mut bytes = Vec::with_capacity(m.len() as usize);
        f.take(MAX_FILE + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("{rel}: {e}"))?;
        h.update(rel.as_bytes());
        h.update(b"\0");
        h.update(if exec_bit(&m) { b"x" } else { b"-" });
        h.update(b"\0");
        h.update(bytes.len().to_string().as_bytes());
        h.update(b"\0");
        h.update(&bytes);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (p, c) in files {
            let p = d.path().join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        }
        d
    }

    #[test]
    fn stable_and_sensitive() {
        let a = mk(&[("plugin.toml", "x"), ("bin/run", "echo")]);
        let b = mk(&[("bin/run", "echo"), ("plugin.toml", "x")]);
        let ha = dir_sha256(a.path()).unwrap();
        assert_eq!(ha.len(), 64);
        assert_eq!(ha, dir_sha256(b.path()).unwrap());
        assert_eq!(files(a.path()).unwrap(), vec!["bin/run", "plugin.toml"]);
        // content, name and split between files all change the hash
        for other in [
            mk(&[("plugin.toml", "y"), ("bin/run", "echo")]),
            mk(&[("plugin.toml", "x"), ("bin/run2", "echo")]),
            mk(&[("plugin.toml", "xb"), ("bin/run", "in/run")]),
            mk(&[("plugin.toml", "x")]),
        ] {
            assert_ne!(ha, dir_sha256(other.path()).unwrap());
        }
        // empty dir hashes to sha256("")
        let e = mk(&[]);
        assert_eq!(
            dir_sha256(e.path()).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[cfg(unix)]
    #[test]
    fn exec_bit_and_symlink() {
        use std::os::unix::fs::PermissionsExt;
        let a = mk(&[("run", "echo")]);
        let h0 = dir_sha256(a.path()).unwrap();
        fs::set_permissions(a.path().join("run"), fs::Permissions::from_mode(0o755)).unwrap();
        assert_ne!(h0, dir_sha256(a.path()).unwrap());
        std::os::unix::fs::symlink("/etc/passwd", a.path().join("ln")).unwrap();
        assert!(dir_sha256(a.path()).unwrap_err().contains("symlink"));
    }
}
