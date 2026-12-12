//! Where kaihuman files live (kh plan section 3). Frozen after T0: the trait, the types and the
//! module list. Backends: GitHub ([`gh`]), a local work tree ([`local`]), memory ([`mem`], tests).
//!
//! Every write names what it was based on ([`Base`]); a backend refuses a stale base with
//! [`KhError::Conflict`]. [`Store::edit`] / [`Store::edit_many`] re-read and re-apply once on a
//! conflict, then give up (exit 4). Ops never call [`Store::commit`] with `Base::Any` for a file
//! they derived from a read.

pub mod cache; // C1: content-addressed blob cache
pub mod gh;
pub mod local;
pub mod mem;

use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::error::KhError;

/// One file of [`Store::tree`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Entry {
    pub path: String,
    pub sha: String,
    pub size: u64,
}

/// One file read: its bytes and the version they are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub bytes: Vec<u8>,
    pub sha: String,
}

impl File {
    /// The content as UTF-8 (`Invalid` otherwise).
    pub fn text(&self) -> Result<&str, KhError> {
        std::str::from_utf8(&self.bytes)
            .map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))
    }
}

/// What a change expects to replace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Base {
    /// Whatever is there (overwrite / delete if present).
    Any,
    /// The path must not exist yet.
    Absent,
    /// The path must still be this version.
    Sha(String),
}

/// One path of a commit: `bytes: None` deletes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub bytes: Option<Vec<u8>>,
    pub base: Base,
}

impl Change {
    pub fn put(path: impl Into<String>, bytes: impl Into<Vec<u8>>, base: Base) -> Self {
        Change {
            path: path.into(),
            bytes: Some(bytes.into()),
            base,
        }
    }

    pub fn delete(path: impl Into<String>, base: Base) -> Self {
        Change {
            path: path.into(),
            bytes: None,
            base,
        }
    }
}

/// What a write did. No `sha` and no `paths`: nothing changed. No `sha` with paths: a local
/// write without `--commit`, or a dry run.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Commit {
    pub sha: Option<String>,
    pub paths: Vec<String>,
}

/// The new content of each path an [`Store::edit_many`] closure wants changed (`None` deletes).
pub type Edits = Vec<(String, Option<Vec<u8>>)>;

/// [`Store::edit`]'s pure rewrite: old content (`None` = missing) -> new content.
pub type EditFn<'a> = &'a dyn Fn(Option<&[u8]>) -> Result<Vec<u8>, KhError>;

/// [`Store::edit_many`]'s pure rewrite: the files read (in `paths` order) -> the changes.
pub type EditManyFn<'a> = &'a dyn Fn(&[Option<File>]) -> Result<Edits, KhError>;

pub trait Store: Send + Sync {
    /// `github`, `local` or `mem`.
    fn kind(&self) -> &'static str;
    /// `owner/name` or the work tree path.
    fn name(&self) -> String;
    /// Every file (no folders), sorted by path.
    fn tree(&self) -> Result<Vec<Entry>, KhError>;
    fn read(&self, path: &str) -> Result<Option<File>, KhError>;
    /// Writes all changes as one commit, or nothing: a stale base = `Conflict`.
    fn commit(&self, changes: &[Change], message: &str) -> Result<Commit, KhError>;

    /// Rewrites one file: `f(old) -> new` (`None` = missing). Conflict: re-read, re-apply once.
    fn edit(&self, path: &str, message: &str, f: EditFn<'_>) -> Result<Commit, KhError> {
        self.edit_many(&[path], message, &|files| {
            let old = files[0].as_ref().map(|f| f.bytes.as_slice());
            Ok(vec![(path.to_string(), Some(f(old)?))])
        })
    }

    /// Reads `paths`, asks `f` for the changes, commits them on the versions read. Paths `f`
    /// returns that were not read must not exist yet (puts) or may be anything (deletes).
    /// Unchanged content is dropped; nothing left = no commit. Conflict: re-read, re-apply once.
    fn edit_many(
        &self,
        paths: &[&str],
        message: &str,
        f: EditManyFn<'_>,
    ) -> Result<Commit, KhError> {
        let mut last = None;
        for _ in 0..2 {
            let files = paths
                .iter()
                .map(|p| self.read(p))
                .collect::<Result<Vec<_>, _>>()?;
            let mut changes = Vec::new();
            for (path, bytes) in f(&files)? {
                let read = paths.iter().position(|p| *p == path).map(|i| &files[i]);
                let base = match (read, &bytes) {
                    (Some(Some(file)), _) => Base::Sha(file.sha.clone()),
                    (Some(None), _) | (None, Some(_)) => Base::Absent,
                    (None, None) => Base::Any,
                };
                let same = matches!((read, &bytes), (Some(Some(file)), Some(b)) if file.bytes == *b)
                    || matches!((read, &bytes), (Some(None), None));
                if !same {
                    changes.push(Change { path, bytes, base });
                }
            }
            if changes.is_empty() {
                return Ok(Commit::default());
            }
            match self.commit(&changes, message) {
                Err(KhError::Conflict(m)) => last = Some(m),
                other => return other,
            }
        }
        Err(KhError::Conflict(format!(
            "{} (changed again after a retry)",
            last.unwrap_or_default()
        )))
    }
}

impl<S: Store + ?Sized> Store for std::sync::Arc<S> {
    fn kind(&self) -> &'static str {
        (**self).kind()
    }
    fn name(&self) -> String {
        (**self).name()
    }
    fn tree(&self) -> Result<Vec<Entry>, KhError> {
        (**self).tree()
    }
    fn read(&self, path: &str) -> Result<Option<File>, KhError> {
        (**self).read(path)
    }
    fn commit(&self, changes: &[Change], message: &str) -> Result<Commit, KhError> {
        (**self).commit(changes, message)
    }
}

/// Refuses paths no store may write: empty, absolute, `.`/`..` segments, backslashes, NUL,
/// `.git/**`, `.github/workflows/**` (the token has no `workflow` scope).
pub fn check_path(path: &str) -> Result<(), KhError> {
    let bad = |why: &str| Err(KhError::Usage(format!("cannot write {path:?}: {why}")));
    if path.is_empty() || path.contains('\0') || path.contains('\\') {
        return bad("not a repository path");
    }
    if path
        .split('/')
        .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return bad("not a repository path");
    }
    if path == ".git" || path.starts_with(".git/") {
        return bad("inside .git");
    }
    if path.starts_with(".github/workflows/") {
        return bad("workflow files need a token with the workflow scope");
    }
    Ok(())
}

/// [`check_path`] for every change, and no path twice.
pub fn check_changes(changes: &[Change]) -> Result<(), KhError> {
    let mut seen = std::collections::BTreeSet::new();
    for c in changes {
        check_path(&c.path)?;
        if !seen.insert(c.path.as_str()) {
            return Err(KhError::Usage(format!(
                "{} changed twice in one commit",
                c.path
            )));
        }
    }
    Ok(())
}

/// The version id of local and memory files: git's blob framing (`blob <len>\0`), hashed with
/// SHA-256, first 40 hex digits. Not a git sha (no SHA-1 dependency); stable and content-only.
pub fn content_sha(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(format!("blob {}\0", bytes.len()).as_bytes());
    h.update(bytes);
    h.finalize()
        .iter()
        .take(20)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Whether `base` holds for the current version `current` (`None` = missing).
pub fn base_holds(base: &Base, current: Option<&str>) -> bool {
    match base {
        Base::Any => true,
        Base::Absent => current.is_none(),
        Base::Sha(s) => current == Some(s.as_str()),
    }
}

/// `--dry-run`: reads pass through, commits are recorded and not written.
pub struct DryRun {
    inner: Box<dyn Store>,
    seen: Mutex<Vec<Change>>,
}

impl DryRun {
    pub fn new(inner: Box<dyn Store>) -> Self {
        DryRun {
            inner,
            seen: Mutex::new(Vec::new()),
        }
    }

    /// Every change a commit would have written, in order.
    pub fn changes(&self) -> Vec<Change> {
        self.seen.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Store for DryRun {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }
    fn name(&self) -> String {
        self.inner.name()
    }
    fn tree(&self) -> Result<Vec<Entry>, KhError> {
        self.inner.tree()
    }
    fn read(&self, path: &str) -> Result<Option<File>, KhError> {
        self.inner.read(path)
    }
    fn commit(&self, changes: &[Change], _message: &str) -> Result<Commit, KhError> {
        check_changes(changes)?;
        for c in changes {
            let cur = self.inner.read(&c.path)?.map(|f| f.sha);
            if !base_holds(&c.base, cur.as_deref()) {
                return Err(KhError::Conflict(format!(
                    "{} changed since it was read",
                    c.path
                )));
            }
        }
        if let Ok(mut s) = self.seen.lock() {
            s.extend(changes.iter().cloned());
        }
        Ok(Commit {
            sha: None,
            paths: changes.iter().map(|c| c.path.clone()).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_paths_outside_the_content() {
        for p in [
            "",
            "/a",
            "a//b",
            "a/../b",
            "./a",
            "a\\b",
            ".git",
            ".git/config",
            ".github/workflows/ci.yml",
        ] {
            assert_eq!(check_path(p).unwrap_err().code(), "usage", "{p:?}");
        }
        for p in ["a.md", ".kh/raw/x.md", ".github/CODEOWNERS", ".gitignore"] {
            assert!(check_path(p).is_ok(), "{p:?}");
        }
        let twice = [
            Change::delete("a", Base::Any),
            Change::delete("a", Base::Any),
        ];
        assert!(check_changes(&twice).is_err());
    }

    #[test]
    fn content_sha_is_stable_and_framed() {
        assert_eq!(content_sha(b"").len(), 40);
        assert_ne!(content_sha(b"a"), content_sha(b"b"));
        assert_eq!(content_sha(b"x"), content_sha(b"x"));
    }

    #[test]
    fn dry_run_checks_bases_and_writes_nothing() {
        let mem = std::sync::Arc::new(mem::MemStore::with(&[("a", "1")]));
        let dry = DryRun::new(Box::new(mem.clone()));
        let c = dry.edit("a", "m", &|_| Ok(b"2".to_vec())).unwrap();
        assert_eq!((c.sha, c.paths), (None, vec!["a".to_string()]));
        assert_eq!(mem.text("a").unwrap(), "1");
        assert_eq!(dry.changes()[0].bytes.as_deref(), Some(&b"2"[..]));
        let stale = Change::put("a", "3", Base::Absent);
        assert_eq!(dry.commit(&[stale], "m").unwrap_err().code(), "conflict");
    }

    #[test]
    fn bases() {
        assert!(base_holds(&Base::Any, None));
        assert!(base_holds(&Base::Absent, None));
        assert!(!base_holds(&Base::Absent, Some("a")));
        assert!(base_holds(&Base::Sha("a".into()), Some("a")));
        assert!(!base_holds(&Base::Sha("a".into()), None));
    }
}
