//! In-memory store for op and search tests. `interfere` simulates another writer: the next
//! commits each first apply one queued foreign write (so their bases go stale).

use std::collections::BTreeMap;
use std::sync::Mutex;

use super::{Change, Commit, Entry, File, Store, base_holds, check_changes, content_sha};
use crate::error::KhError;

#[derive(Default)]
struct State {
    files: BTreeMap<String, Vec<u8>>,
    foreign: Vec<(String, Vec<u8>)>,
    log: Vec<(String, Vec<String>)>,
}

#[derive(Default)]
pub struct MemStore(Mutex<State>);

impl MemStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// A store holding `files` (path, text).
    pub fn with(files: &[(&str, &str)]) -> Self {
        let s = Self::new();
        for (p, c) in files {
            s.set(p, c.as_bytes());
        }
        s
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Writes a file directly (no commit, no log).
    pub fn set(&self, path: &str, bytes: &[u8]) {
        self.state().files.insert(path.into(), bytes.to_vec());
    }

    pub fn get(&self, path: &str) -> Option<Vec<u8>> {
        self.state().files.get(path).cloned()
    }

    pub fn text(&self, path: &str) -> Option<String> {
        self.get(path)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// Queues a foreign write applied right before the next commit (one per commit).
    pub fn interfere(&self, path: &str, bytes: &[u8]) {
        self.state().foreign.push((path.into(), bytes.to_vec()));
    }

    /// Every successful commit: message and paths.
    pub fn commits(&self) -> Vec<(String, Vec<String>)> {
        self.state().log.clone()
    }
}

impl Store for MemStore {
    fn kind(&self) -> &'static str {
        "mem"
    }

    fn name(&self) -> String {
        "mem".into()
    }

    fn tree(&self) -> Result<Vec<Entry>, KhError> {
        Ok(self
            .state()
            .files
            .iter()
            .map(|(p, b)| Entry {
                path: p.clone(),
                sha: content_sha(b),
                size: b.len() as u64,
            })
            .collect())
    }

    fn read(&self, path: &str) -> Result<Option<File>, KhError> {
        Ok(self.state().files.get(path).map(|b| File {
            bytes: b.clone(),
            sha: content_sha(b),
        }))
    }

    fn commit(&self, changes: &[Change], message: &str) -> Result<Commit, KhError> {
        check_changes(changes)?;
        let mut st = self.state();
        if !st.foreign.is_empty() {
            let (p, b) = st.foreign.remove(0);
            st.files.insert(p, b);
        }
        for c in changes {
            let cur = st.files.get(&c.path).map(|b| content_sha(b));
            if !base_holds(&c.base, cur.as_deref()) {
                return Err(KhError::Conflict(format!(
                    "{} changed since it was read",
                    c.path
                )));
            }
        }
        for c in changes {
            match &c.bytes {
                Some(b) => {
                    st.files.insert(c.path.clone(), b.clone());
                }
                None => {
                    st.files.remove(&c.path);
                }
            }
        }
        let paths: Vec<String> = changes.iter().map(|c| c.path.clone()).collect();
        st.log.push((message.into(), paths.clone()));
        let sha = format!("mem{}", st.log.len());
        Ok(Commit {
            sha: Some(sha),
            paths,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Base;

    fn append(old: Option<&[u8]>) -> Result<Vec<u8>, KhError> {
        let mut v = old.unwrap_or_default().to_vec();
        v.extend_from_slice(b"+");
        Ok(v)
    }

    #[test]
    fn edit_creates_and_changes() {
        let s = MemStore::new();
        let c = s.edit("a.md", "m", &append).unwrap();
        assert_eq!(c.paths, ["a.md"]);
        s.edit("a.md", "m", &append).unwrap();
        assert_eq!(s.text("a.md").unwrap(), "++");
        assert_eq!(s.commits().len(), 2);
    }

    #[test]
    fn unchanged_content_makes_no_commit() {
        let s = MemStore::with(&[("a", "x")]);
        let c = s.edit("a", "m", &|o| Ok(o.unwrap().to_vec())).unwrap();
        assert_eq!(c, Commit::default());
        assert!(s.commits().is_empty());
    }

    #[test]
    fn conflict_reapplies_once_on_fresh_content() {
        let s = MemStore::with(&[("a", "x")]);
        s.interfere("a", b"y");
        s.edit("a", "m", &append).unwrap();
        assert_eq!(s.text("a").unwrap(), "y+");
    }

    #[test]
    fn conflict_twice_gives_up() {
        let s = MemStore::with(&[("a", "x")]);
        s.interfere("a", b"y");
        s.interfere("a", b"z");
        let e = s.edit("a", "m", &append).unwrap_err();
        assert_eq!(e.exit_code(), 4);
        assert_eq!(s.text("a").unwrap(), "z");
    }

    #[test]
    fn edit_many_is_one_commit_and_new_paths_must_be_absent() {
        let s = MemStore::with(&[("a", "1"), ("b", "2")]);
        let c = s
            .edit_many(&["a"], "mv", &|f| {
                let body = f[0].as_ref().unwrap().bytes.clone();
                Ok(vec![("a".into(), None), ("c".into(), Some(body))])
            })
            .unwrap();
        assert_eq!(c.paths, ["a", "c"]);
        assert_eq!(s.commits().len(), 1);
        assert_eq!((s.get("a"), s.text("c")), (None, Some("1".into())));
        // target exists: never overwritten silently
        let e = s
            .edit_many(&["c"], "mv", &|_| {
                Ok(vec![("c".into(), None), ("b".into(), Some(b"1".to_vec()))])
            })
            .unwrap_err();
        assert_eq!(e.code(), "conflict");
        assert_eq!(s.text("b").unwrap(), "2");
    }

    #[test]
    fn commit_checks_bases() {
        let s = MemStore::with(&[("a", "1")]);
        let stale = Change::put("a", "2", Base::Sha("nope".into()));
        assert_eq!(s.commit(&[stale], "m").unwrap_err().code(), "conflict");
        let ok = Change::put("a", "2", Base::Any);
        assert!(s.commit(&[ok], "m").is_ok());
        let bad = Change::put(".git/x", "2", Base::Any);
        assert_eq!(s.commit(&[bad], "m").unwrap_err().code(), "usage");
    }
}
