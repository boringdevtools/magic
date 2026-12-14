//! Atomic JSON files and repo-stamped TTL caches ("cache first, refresh behind").
//!
//! Port of REF `config.rs` (`read_json`, `write_json`) and the cache pattern of `requests.rs`
//! (`get_bookmarks`, `list_repo_files`): a cache for the current repo answers at once; a stale
//! one is refreshed on a background thread; only a missing or other-repo cache blocks.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// A missing or unreadable file is `None`.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Write then rename (temp name unique per process and call), so a crash or a concurrent writer
/// never leaves half a file.
pub fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    write_atomic(path, text.as_bytes())
}

/// Atomic file write; creates the parent directory.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    }
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("could not write {}: {e}", path.display())
        })
}

/// A value fetched for one repository at `fetched_at` (ms), with the ETag GitHub sent.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Stamped<T> {
    pub repo: String,
    pub fetched_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    pub value: T,
}

impl<T> Stamped<T> {
    pub fn new(repo: &str, fetched_at: u64, etag: Option<String>, value: T) -> Self {
        Stamped {
            repo: repo.to_string(),
            fetched_at,
            etag,
            value,
        }
    }

    pub fn is_for(&self, repo: &str) -> bool {
        self.repo == repo
    }

    /// Older than `ttl_ms` (a clock that went back counts as fresh).
    pub fn is_stale(&self, now_ms: u64, ttl_ms: u64) -> bool {
        now_ms.saturating_sub(self.fetched_at) >= ttl_ms
    }
}

/// How [`cached`] answered.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Source {
    /// Fresh cache.
    Fresh,
    /// Stale cache returned; a refresh runs behind it.
    StaleRefreshing,
    /// Fetched now (no usable cache).
    Fetched,
}

fn refreshing() -> &'static Mutex<HashSet<PathBuf>> {
    static SET: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Cache first. `fetch(known)` gets the cached entry (for `If-None-Match`) and returns the new
/// one; it runs on the caller's thread when nothing usable is cached, else on a background thread
/// when the cache is older than `ttl_ms` (at most one refresh per file at a time). Every fetched
/// value is written to `file`. A background failure is logged to stderr.
pub fn cached<T, F>(
    file: &Path,
    repo: &str,
    now_ms: u64,
    ttl_ms: u64,
    fetch: F,
) -> Result<(Stamped<T>, Source), String>
where
    T: Serialize + DeserializeOwned + Send + Clone + 'static,
    F: FnOnce(Option<Stamped<T>>) -> Result<Stamped<T>, String> + Send + 'static,
{
    let known = read_json::<Stamped<T>>(file).filter(|c| c.is_for(repo));
    match known {
        Some(c) if !c.is_stale(now_ms, ttl_ms) => Ok((c, Source::Fresh)),
        Some(c) => {
            let path = file.to_path_buf();
            let first = refreshing()
                .lock()
                .map(|mut s| s.insert(path.clone()))
                .unwrap_or(false);
            if first {
                let known = c.clone();
                std::thread::spawn(move || {
                    match fetch(Some(known)) {
                        Ok(next) => {
                            if let Err(e) = write_json(&path, &next) {
                                eprintln!("cache {}: {e}", path.display());
                            }
                        }
                        Err(e) => eprintln!("refresh {} failed: {e}", path.display()),
                    }
                    if let Ok(mut s) = refreshing().lock() {
                        s.remove(&path);
                    }
                });
            }
            Ok((c, Source::StaleRefreshing))
        }
        None => {
            let next = fetch(None)?;
            write_json(file, &next)?;
            Ok((next, Source::Fetched))
        }
    }
}

/// Waits (≤ `ms`) until no background refresh of `file` runs (tests).
pub fn wait_refresh(file: &Path, ms: u64) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        let busy = refreshing()
            .lock()
            .map(|s| s.contains(file))
            .unwrap_or(false);
        if !busy {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_files_round_trip_and_create_their_directory() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("nested").join("x.json");
        write_json(&path, &vec![1, 2]).unwrap();
        assert_eq!(read_json::<Vec<i32>>(&path), Some(vec![1, 2]));
        assert_eq!(read_json::<Vec<i32>>(&t.path().join("missing")), None);
        std::fs::write(&path, "{broken").unwrap();
        assert_eq!(read_json::<Vec<i32>>(&path), None);
        // No temp file is left behind.
        let left: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    #[test]
    fn stamps_know_repo_and_age() {
        let s = Stamped::new("o/r", 1_000, None, ());
        assert!(s.is_for("o/r") && !s.is_for("o/x"));
        assert!(!s.is_stale(1_999, 1_000));
        assert!(s.is_stale(2_000, 1_000));
        assert!(!s.is_stale(10, 1_000));
    }

    #[test]
    fn cache_first_then_refresh_behind() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("c.json");
        // Nothing cached: fetch blocks and is written.
        let (v, src) = cached(&f, "o/r", 100, 50, |known: Option<Stamped<u32>>| {
            assert!(known.is_none());
            Ok(Stamped::new("o/r", 100, Some("e1".into()), 1))
        })
        .unwrap();
        assert_eq!((v.value, src), (1, Source::Fetched));
        // Fresh: no fetch.
        let (v, src) = cached(&f, "o/r", 120, 50, |_: Option<Stamped<u32>>| {
            panic!("no fetch")
        })
        .unwrap();
        assert_eq!((v.value, src), (1, Source::Fresh));
        // Stale: old value now, new value written behind; the fetch sees the ETag.
        let (v, src) = cached(&f, "o/r", 200, 50, |known: Option<Stamped<u32>>| {
            assert_eq!(known.unwrap().etag.as_deref(), Some("e1"));
            Ok(Stamped::new("o/r", 200, None, 2))
        })
        .unwrap();
        assert_eq!((v.value, src), (1, Source::StaleRefreshing));
        assert!(wait_refresh(&f, 2_000));
        assert_eq!(read_json::<Stamped<u32>>(&f).unwrap().value, 2);
        // Other repo: blocks again; an error is passed through and nothing written.
        let e = cached(&f, "o/x", 200, 50, |_: Option<Stamped<u32>>| {
            Err("down".to_string())
        })
        .unwrap_err();
        assert_eq!(e, "down");
        assert_eq!(read_json::<Stamped<u32>>(&f).unwrap().repo, "o/r");
    }
}
