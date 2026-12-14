//! Local backend: plain files under a work tree root. Never pulls or pushes. With `git_commit`
//! (`--commit` / `KH_COMMIT=1`) each commit also runs `git add` + `git commit` on its paths
//! (hooks off, fixed argv, paths after `--`). Bases are checked file by file before writing;
//! not atomic against another process writing at the same moment.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::{Change, Commit, Entry, File, Store, base_holds, check_changes, content_sha};
use crate::error::KhError;

pub struct LocalStore {
    root: PathBuf,
    git_commit: bool,
}

impl LocalStore {
    pub fn new(root: impl Into<PathBuf>, git_commit: bool) -> Self {
        LocalStore {
            root: root.into(),
            git_commit,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The work tree that holds `start` and has a `.kh/` folder next to its `.git`.
    pub fn discover(start: &Path) -> Option<PathBuf> {
        start
            .ancestors()
            .find(|d| d.join(".git").exists())
            .filter(|d| d.join(".kh").is_dir())
            .map(Path::to_path_buf)
    }

    fn walk(&self, dir: &Path, out: &mut Vec<Entry>) -> Result<(), KhError> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let ft = e.file_type()?;
            if ft.is_dir() {
                if e.file_name() != ".git" {
                    self.walk(&p, out)?;
                }
            } else if ft.is_file() && !e.file_name().to_string_lossy().ends_with(".kh-tmp") {
                let rel = p
                    .strip_prefix(&self.root)
                    .map_err(|e| KhError::Other(e.to_string()))?;
                let Some(rel) = rel.to_str() else { continue };
                let bytes = std::fs::read(&p)?;
                out.push(Entry {
                    path: rel.replace(std::path::MAIN_SEPARATOR, "/"),
                    sha: content_sha(&bytes),
                    size: bytes.len() as u64,
                });
            }
        }
        Ok(())
    }

    /// Refuses `rel` when an existing component below the root (folders and the file) is a
    /// symlink: it could lead out of the root.
    fn refuse_symlinks(&self, rel: &str) -> Result<(), KhError> {
        let mut cur = self.root.clone();
        for part in rel.split('/') {
            cur.push(part);
            match std::fs::symlink_metadata(&cur) {
                Ok(m) if m.file_type().is_symlink() => {
                    return Err(KhError::Usage(format!(
                        "{rel}: refusing to follow a symlink ({part})"
                    )));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), KhError> {
        use std::io::Write;
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("f");
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let tmp = path.with_file_name(format!(
            ".{name}.{}-{}-{nanos}.kh-tmp",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        if let Err(e) = f.write_all(bytes) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        drop(f);
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            KhError::from(e)
        })
    }

    /// Removes `path` and then its parents while they are empty (git keeps no empty folders).
    fn remove(&self, path: &Path) -> Result<(), KhError> {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        let mut dir = path.parent();
        while let Some(d) = dir {
            if d == self.root || std::fs::remove_dir(d).is_err() {
                break;
            }
            dir = d.parent();
        }
        Ok(())
    }

    /// `git add` + `git commit` of the paths git sees as changed (porcelain status); none
    /// (same bytes as HEAD, ignored, untracked and deleted) = no commit, `None`.
    fn git_commit_paths(&self, paths: &[String], message: &str) -> Result<Option<String>, KhError> {
        let status = self.git(
            &["status", "--porcelain", "-z", "--untracked-files=all", "--"],
            paths,
        )?;
        let mut changed: Vec<String> = Vec::new();
        let mut entries = status.split('\0');
        while let Some(e) = entries.next() {
            // renames/copies are followed by one more entry: the original path
            if matches!(e.as_bytes().get(..2), Some(x) if x.contains(&b'R') || x.contains(&b'C')) {
                entries.next();
            }
            if let Some(p) = e
                .get(3..)
                .filter(|p| !p.is_empty() && paths.iter().any(|q| q == p))
            {
                changed.push(p.to_string());
            }
        }
        if changed.is_empty() {
            return Ok(None);
        }
        self.git(&["add", "-A", "--"], &changed)?;
        self.git(&["commit", "-q", "-m", message, "--"], &changed)?;
        Ok(Some(self.git(&["rev-parse", "HEAD"], &[])?))
    }

    fn git(&self, args: &[&str], paths: &[String]) -> Result<String, KhError> {
        let out = Command::new("git")
            .arg("-c")
            .arg("core.hooksPath=/dev/null")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .args(paths)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .map_err(|e| KhError::Other(format!("could not run git: {e}")))?;
        if !out.status.success() {
            return Err(KhError::Other(format!(
                "git {} failed: {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }
}

impl Store for LocalStore {
    fn kind(&self) -> &'static str {
        "local"
    }

    fn name(&self) -> String {
        self.root.display().to_string()
    }

    fn tree(&self) -> Result<Vec<Entry>, KhError> {
        let mut out = Vec::new();
        self.walk(&self.root, &mut out)?;
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    fn read(&self, path: &str) -> Result<Option<File>, KhError> {
        super::check_path(path).map_err(|_| KhError::Usage(format!("bad path {path:?}")))?;
        self.refuse_symlinks(path)?;
        match std::fs::read(self.root.join(path)) {
            Ok(bytes) => Ok(Some(File {
                sha: content_sha(&bytes),
                bytes,
            })),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn commit(&self, changes: &[Change], message: &str) -> Result<Commit, KhError> {
        check_changes(changes)?;
        for c in changes {
            let cur = self.read(&c.path)?.map(|f| f.sha);
            if !base_holds(&c.base, cur.as_deref()) {
                return Err(KhError::Conflict(format!(
                    "{} changed since it was read",
                    c.path
                )));
            }
        }
        for c in changes {
            self.refuse_symlinks(&c.path)?;
        }
        for c in changes {
            let full = self.root.join(&c.path);
            match &c.bytes {
                Some(b) => self.write_atomic(&full, b)?,
                None => self.remove(&full)?,
            }
        }
        let paths: Vec<String> = changes.iter().map(|c| c.path.clone()).collect();
        let sha = if self.git_commit {
            self.git_commit_paths(&paths, message)?
        } else {
            None
        };
        Ok(Commit { sha, paths })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Base;

    #[test]
    fn writes_reads_lists_and_removes() {
        let d = tempfile::tempdir().unwrap();
        let s = LocalStore::new(d.path(), false);
        std::fs::create_dir_all(d.path().join(".git")).unwrap();
        std::fs::write(d.path().join(".git/HEAD"), "x").unwrap();
        s.edit("a/b/c.md", "m", &|_| Ok(b"hi".to_vec())).unwrap();
        let tree = s.tree().unwrap();
        assert_eq!(tree.len(), 1, "skips .git: {tree:?}");
        assert_eq!((tree[0].path.as_str(), tree[0].size), ("a/b/c.md", 2));
        let f = s.read("a/b/c.md").unwrap().unwrap();
        assert_eq!(f.sha, content_sha(b"hi"));
        let stale = Change::put("a/b/c.md", "x", Base::Absent);
        assert_eq!(s.commit(&[stale], "m").unwrap_err().code(), "conflict");
        s.commit(&[Change::delete("a/b/c.md", Base::Sha(f.sha))], "m")
            .unwrap();
        assert!(!d.path().join("a").exists(), "empty folders go too");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_out_of_the_root_are_refused() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.md"), "s").unwrap();
        let d = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), d.path().join("link")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.md"), d.path().join("f.md"))
            .unwrap();
        let s = LocalStore::new(d.path(), false);
        for p in ["link/secret.md", "f.md"] {
            let e = s.read(p).unwrap_err();
            assert!(e.to_string().contains(p), "{e}");
            assert!(s.commit(&[Change::put(p, "x", Base::Any)], "m").is_err());
        }
        assert_eq!(
            std::fs::read_to_string(outside.path().join("secret.md")).unwrap(),
            "s"
        );
        assert!(s.read("new.md").unwrap().is_none());
    }

    #[test]
    fn porcelain_parsing_survives_renames_and_multibyte() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(d.path())
                .args(args)
                .output()
                .unwrap()
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "t"]);
        run(&["config", "commit.gpgsign", "false"]);
        std::fs::write(d.path().join("old.md"), "same content here\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "i"]);
        std::fs::rename(d.path().join("old.md"), d.path().join("ü.md")).unwrap();
        run(&["add", "-A"]);
        let s = LocalStore::new(d.path(), true);
        let c = s
            .commit(&[Change::put("é.md", "1", Base::Absent)], "m")
            .unwrap();
        assert!(c.sha.is_some());
    }

    #[test]
    fn discover_needs_git_and_kh() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("x/y");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir(d.path().join(".git")).unwrap();
        assert_eq!(LocalStore::discover(&sub), None);
        std::fs::create_dir(d.path().join(".kh")).unwrap();
        assert_eq!(LocalStore::discover(&sub).as_deref(), Some(d.path()));
    }

    #[test]
    fn git_commit_records_one_commit() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(d.path())
                .args(args)
                .output()
                .unwrap()
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "t"]);
        run(&["config", "commit.gpgsign", "false"]);
        let s = LocalStore::new(d.path(), true);
        let c = s
            .commit(
                &[
                    Change::put("a.md", "1", Base::Absent),
                    Change::put("b.md", "2", Base::Absent),
                ],
                "kh: two",
            )
            .unwrap();
        assert_eq!(c.sha.as_deref().map(str::len), Some(40));
        let log = run(&["log", "--format=%s", "--name-only"]);
        let log = String::from_utf8_lossy(&log.stdout);
        assert_eq!(log.trim(), "kh: two\n\na.md\nb.md");
        // same bytes again, and deleting a file git never saw: no commit, no error
        std::fs::write(d.path().join("loose.md"), "x").unwrap();
        let none = s
            .commit(
                &[
                    Change::put("a.md", "1", Base::Any),
                    Change::delete("loose.md", Base::Any),
                ],
                "kh: noop",
            )
            .unwrap();
        assert_eq!(none.sha, None);
    }
}
