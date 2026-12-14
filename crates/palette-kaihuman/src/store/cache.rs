//! Content-addressed blob cache (kh plan section 3): the bytes of a blob never change under its
//! sha, so a hit is never stale. On disk (`$XDG_CACHE_HOME/kaihuman/kh/blobs/<sha>`) or, for
//! tests and one-shot runs, in memory. A helper around any [`Store`]; the trait is untouched.
//! Owner: C1.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::{Entry, Store};
use crate::error::KhError;

/// Parallel fetches for a backend that answers one request per file.
pub const FETCH_THREADS: usize = 8;

pub type Blob = Arc<Vec<u8>>;

#[derive(Default)]
pub struct BlobCache {
    dir: Option<PathBuf>,
    mem: Mutex<HashMap<String, Blob>>,
}

impl BlobCache {
    /// Memory only (lives as long as the value).
    pub fn memory() -> Self {
        Self::default()
    }

    /// Files in `dir` (created on first write).
    pub fn disk(dir: PathBuf) -> Self {
        BlobCache {
            dir: Some(dir),
            mem: Mutex::default(),
        }
    }

    fn file(&self, sha: &str) -> Option<PathBuf> {
        let ok =
            !sha.is_empty() && sha.len() <= 64 && sha.bytes().all(|b| b.is_ascii_alphanumeric());
        self.dir.as_ref().filter(|_| ok).map(|d| d.join(sha))
    }

    pub fn get(&self, sha: &str) -> Option<Blob> {
        if self.dir.is_some() {
            return std::fs::read(self.file(sha)?).ok().map(Arc::new);
        }
        self.mem.lock().ok()?.get(sha).cloned()
    }

    pub fn put(&self, sha: &str, bytes: Vec<u8>) -> Blob {
        let blob = Arc::new(bytes);
        if self.dir.is_some() {
            // a cache that cannot be written (or a sha that is no file name) is only slower
            if let Some(f) = self.file(sha) {
                let _ = crate::cache::write_atomic(&f, &blob);
            }
        } else if let Ok(mut m) = self.mem.lock() {
            m.insert(sha.to_string(), blob.clone());
        }
        blob
    }

    /// The bytes of `entries` (same order): cache hits first; a GitHub store fetches the misses
    /// with [`FETCH_THREADS`] threads, others one by one. A file gone since the tree = `None`;
    /// any other read error is returned. Misses are stored under the sha the read returned.
    pub fn load(
        &self,
        store: &dyn Store,
        entries: &[&Entry],
    ) -> Result<Vec<Option<Blob>>, KhError> {
        let mut out: Vec<Option<Blob>> = entries.iter().map(|e| self.get(&e.sha)).collect();
        let miss: Vec<usize> = (0..entries.len()).filter(|i| out[*i].is_none()).collect();
        let threads = if store.kind() == "github" {
            FETCH_THREADS.min(miss.len())
        } else {
            1
        };
        let next = AtomicUsize::new(0);
        let done: Mutex<Vec<(usize, Option<Blob>)>> = Mutex::default();
        let failed: Mutex<Option<KhError>> = Mutex::default();
        let work = || {
            loop {
                let n = next.fetch_add(1, Ordering::Relaxed);
                let Some(&i) = miss.get(n) else { break };
                if failed.lock().map(|f| f.is_some()).unwrap_or(true) {
                    break;
                }
                match store.read(&entries[i].path) {
                    Ok(Some(f)) => {
                        let blob = self.put(&f.sha, f.bytes);
                        if let Ok(mut d) = done.lock() {
                            d.push((i, Some(blob)));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        if let Ok(mut f) = failed.lock() {
                            f.get_or_insert(e);
                        }
                    }
                }
            }
        };
        if threads <= 1 {
            work();
        } else {
            std::thread::scope(|s| {
                for _ in 0..threads {
                    s.spawn(work);
                }
            });
        }
        if let Some(e) = failed.into_inner().ok().flatten() {
            return Err(e);
        }
        for (i, b) in done.into_inner().unwrap_or_default() {
            out[i] = b;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::mem::MemStore;

    #[test]
    fn memory_and_disk_round_trip() {
        let m = BlobCache::memory();
        assert!(m.get("abc").is_none());
        m.put("abc", b"x".to_vec());
        assert_eq!(m.get("abc").unwrap().as_slice(), b"x");
        let d = tempfile::tempdir().unwrap();
        let c = BlobCache::disk(d.path().join("blobs"));
        c.put("abc", b"y".to_vec());
        assert_eq!(
            BlobCache::disk(d.path().join("blobs"))
                .get("abc")
                .unwrap()
                .as_slice(),
            b"y"
        );
        // a sha that is not a file name is never a path
        c.put("../evil", b"z".to_vec());
        assert!(c.get("../evil").is_none());
    }

    #[test]
    fn load_reads_misses_once() {
        let s = MemStore::with(&[("a", "1"), ("b", "2")]);
        let tree = s.tree().unwrap();
        let refs: Vec<&Entry> = tree.iter().collect();
        let c = BlobCache::memory();
        let first = c.load(&s, &refs).unwrap();
        assert_eq!(first[1].as_ref().unwrap().as_slice(), b"2");
        s.set("a", b"changed"); // a hit never asks the store again
        let second = c.load(&s, &refs).unwrap();
        assert_eq!(second[0].as_ref().unwrap().as_slice(), b"1");
    }
}
