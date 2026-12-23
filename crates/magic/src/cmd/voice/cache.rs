//! The chunk cache (`<cache>/chunks/<key>.wav`) and the remembered takes (`<cache>/takes.json`).
//! Safe for two runs at once: every writer has its own `.part` file and renames it into place.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::cmd::teach::store::{sha256_hex, write_atomic};

/// `sample_hash` and `worker_hash` of [`Input`]: sha256 of the file's bytes.
pub fn file_hash(bytes: &[u8]) -> String {
    sha256_hex(bytes)
}

/// Size the chunk cache is pruned to.
pub const LIMIT: u64 = 1_000_000_000;

const TAKES: &str = "takes.json";
const DAY: Duration = Duration::from_secs(24 * 3600);
/// Chunks used this recently may belong to a running `say`.
const HOUR: Duration = Duration::from_secs(3600);

/// Everything besides the seed that decides how a chunk sounds.
#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    pub model_rev: &'a str,
    pub worker_hash: &'a str,
    /// Hash of the voice sample, so a re-added voice misses the cache.
    pub sample_hash: &'a str,
    pub guidance: f64,
    pub lang: &'a str,
    pub speed: f64,
    pub text: &'a str,
}

fn hash(input: &Input, seed: Option<u32>) -> String {
    let guidance = input.guidance.to_string();
    let speed = input.speed.to_string();
    let seed = seed.map_or_else(String::new, |s| s.to_string());
    let mut h = Sha256::new();
    for field in [
        input.model_rev,
        input.worker_hash,
        input.sample_hash,
        &guidance,
        input.lang,
        &speed,
        &seed,
        input.text,
    ] {
        // Length-prefixed, so that no text can move between neighboring fields.
        h.update((field.len() as u64).to_le_bytes());
        h.update(field);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn private_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // It may have existed with another mode.
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// `None` when the file is already gone.
fn present<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Name of the cached audio of one chunk (sha256).
pub fn key(input: &Input, seed: u32) -> String {
    hash(input, Some(seed))
}

/// Like [`key`] without the seed: what `takes.json` is indexed by. The seed of a chunk is 1 +
/// its take.
pub fn take_key(input: &Input) -> String {
    hash(input, None)
}

/// Take number per [`take_key`]; chunks that were never redone are absent (take 0).
pub fn takes(cache: &Path) -> io::Result<BTreeMap<String, u32>> {
    match fs::read(cache.join(TAKES)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
            let path = cache.join(TAKES);
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {e}", path.display()),
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

/// Remember `take`, which was rendered; never goes back to an earlier one.
pub fn remember(cache: &Path, take_key: &str, take: u32) -> io::Result<()> {
    private_dir(cache)?;
    // Held until the file is dropped, so that no concurrent run's take gets lost.
    let lock = File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(cache.join("takes.lock"))?;
    lock.lock()?;
    let mut all = takes(cache)?;
    let known = all.entry(take_key.to_string()).or_insert(0);
    *known = (*known).max(take);
    let json = serde_json::to_vec(&all)?;
    write_atomic(&cache.join(TAKES), &json, Some(0o600)).map_err(io::Error::other)
}

/// Create the cache and its chunk directory, both 0700.
pub fn chunks_dir(cache: &Path) -> io::Result<PathBuf> {
    let chunks = cache.join("chunks");
    private_dir(cache)?;
    private_dir(&chunks)?;
    Ok(chunks)
}

pub fn chunk_path(chunks: &Path, key: &str) -> PathBuf {
    chunks.join(format!("{key}.wav"))
}

/// A file for one writer to fill, then [`publish`] as `chunk`.
pub fn part_path(chunk: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut name = chunk.as_os_str().to_owned();
    name.push(format!(".{}.{n}.part", std::process::id()));
    name.into()
}

/// Make `part` private and rename it into place.
pub fn publish(part: &Path, chunk: &Path) -> io::Result<()> {
    fs::set_permissions(part, fs::Permissions::from_mode(0o600))?;
    // Else a crash could leave an empty file under the final name.
    File::open(part)?.sync_all()?;
    fs::rename(part, chunk)
}

/// Whether `chunk` is cached; marks it as used, so that no [`prune`] removes it under a run.
pub fn hit(chunk: &Path) -> io::Result<bool> {
    let Some(file) = present(File::options().write(true).open(chunk))? else {
        return Ok(false);
    };
    file.set_modified(SystemTime::now())?;
    Ok(true)
}

/// Remove `.say-*` work directories older than a day, left behind by a killed run.
pub fn sweep(cache: &Path, now: SystemTime) -> io::Result<()> {
    for entry in fs::read_dir(cache)? {
        let entry = entry?;
        if !entry.file_name().as_encoded_bytes().starts_with(b".say-") {
            continue;
        }
        let Some(meta) = present(entry.metadata())? else {
            continue;
        };
        let old = now
            .duration_since(meta.modified()?)
            .is_ok_and(|age| age > DAY);
        if meta.is_dir() && old {
            present(fs::remove_dir_all(entry.path()))?;
        }
    }
    Ok(())
}

/// Remove the oldest chunks until at most `limit` bytes remain, and `.part` files older than a
/// day. Chunks used in the last hour stay, even above the limit.
pub fn prune(chunks: &Path, limit: u64, now: SystemTime) -> io::Result<()> {
    let mut chunks_by_age = Vec::new();
    let mut total = 0;
    for entry in fs::read_dir(chunks)? {
        let entry = entry?;
        // Another run may remove or rename files while we look.
        let Some(meta) = present(entry.metadata())? else {
            continue;
        };
        let path = entry.path();
        let modified = meta.modified()?;
        match path.extension().and_then(|e| e.to_str()) {
            Some("part") if now.duration_since(modified).is_ok_and(|age| age > DAY) => {
                present(fs::remove_file(&path))?;
            }
            Some("wav") => {
                total += meta.len();
                chunks_by_age.push((modified, path, meta.len()));
            }
            _ => {}
        }
    }
    chunks_by_age.sort();
    for (modified, path, len) in chunks_by_age {
        // Sorted by age, so all that follow are recent too.
        let recent = now.duration_since(modified).map_or(true, |age| age < HOUR);
        if total <= limit || recent {
            break;
        }
        present(fs::remove_file(&path))?;
        total -= len;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: Input = Input {
        model_rev: "m",
        worker_hash: "w",
        sample_hash: "s",
        guidance: 2.0,
        lang: "en_us",
        speed: 1.0,
        text: "Hello.",
    };

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn key_changes_with_every_input() {
        let base = key(&INPUT, 1);
        assert_eq!(base.len(), 64);
        assert_eq!(base, key(&INPUT, 1));
        let i = INPUT;
        let others = [
            key(
                &Input {
                    model_rev: "x",
                    ..i
                },
                1,
            ),
            key(
                &Input {
                    worker_hash: "x",
                    ..i
                },
                1,
            ),
            key(
                &Input {
                    sample_hash: "x",
                    ..i
                },
                1,
            ),
            key(&Input { guidance: 2.5, ..i }, 1),
            key(&Input { lang: "de", ..i }, 1),
            key(&Input { speed: 1.1, ..i }, 1),
            key(
                &Input {
                    text: "Hello!",
                    ..i
                },
                1,
            ),
            key(&i, 2),
            take_key(&i),
        ];
        for (n, other) in others.iter().enumerate() {
            assert_ne!(&base, other, "{n}");
        }
        // Text moving between neighboring fields is a different key.
        let a = Input {
            model_rev: "ab",
            worker_hash: "c",
            ..i
        };
        let b = Input {
            model_rev: "a",
            worker_hash: "bc",
            ..i
        };
        assert_ne!(key(&a, 1), key(&b, 1));
    }

    #[test]
    fn take_changes_only_that_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("voice");
        let other = Input {
            text: "Bye.",
            ..INPUT
        };
        let (a, b) = (take_key(&INPUT), take_key(&other));
        assert!(takes(&cache).unwrap().is_empty());
        remember(&cache, &a, 1).unwrap();
        remember(&cache, &a, 2).unwrap();
        // A second run that rendered the same or an earlier take does not move it.
        remember(&cache, &a, 2).unwrap();
        remember(&cache, &a, 1).unwrap();
        let t = takes(&cache).unwrap();
        assert_eq!((t.get(&a), t.get(&b)), (Some(&2), None));
        assert_eq!(mode(&cache), 0o700);
        assert_eq!(mode(&cache.join("takes.json")), 0o600);
        // A broken file is reported, not overwritten.
        fs::write(cache.join("takes.json"), "{").unwrap();
        assert!(takes(&cache).is_err());
        assert!(remember(&cache, &a, 3).is_err());
        assert_eq!(fs::read_to_string(cache.join("takes.json")).unwrap(), "{");
    }

    #[test]
    fn parts_are_unique_and_published_privately() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("magic/voice");
        fs::create_dir_all(cache.join("chunks")).unwrap();
        fs::set_permissions(cache.join("chunks"), fs::Permissions::from_mode(0o755)).unwrap();
        let chunks = chunks_dir(&cache).unwrap();
        assert_eq!((mode(&cache), mode(&chunks)), (0o700, 0o700));
        let chunk = chunk_path(&chunks, "k");
        assert_eq!(chunk, chunks.join("k.wav"));
        let (a, b) = (part_path(&chunk), part_path(&chunk));
        assert_ne!(a, b);
        assert_eq!(a.parent(), Some(chunks.as_path()));
        let name = a.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with("k.wav.") && name.ends_with(".part"),
            "{name}"
        );
        assert!(name.contains(&std::process::id().to_string()), "{name}");
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        publish(&a, &chunk).unwrap();
        publish(&b, &chunk).unwrap();
        assert_eq!(fs::read(&chunk).unwrap(), b"b");
        assert_eq!(mode(&chunk), 0o600);
        assert!(!a.exists() && !b.exists());
    }

    #[test]
    fn old_work_directories_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        for name in [".say-old", ".say-new", "chunks"] {
            fs::create_dir(dir.path().join(name)).unwrap();
            fs::write(dir.path().join(name).join("x"), "x").unwrap();
        }
        for name in [".say-old", "chunks"] {
            File::open(dir.path().join(name))
                .unwrap()
                .set_modified(now - DAY * 2)
                .unwrap();
        }
        sweep(dir.path(), now).unwrap();
        assert!(!dir.path().join(".say-old").exists());
        assert!(dir.path().join(".say-new").exists());
        assert!(dir.path().join("chunks/x").exists());
    }

    #[test]
    fn prune_oldest_first() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let hour = Duration::from_secs(3600);
        let add = |name: &str, age: u32| {
            let p = dir.path().join(name);
            fs::write(&p, [0; 10]).unwrap();
            File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(now - hour * age)
                .unwrap();
        };
        add("new.wav", 2);
        // Used within the last hour (perhaps by another run): kept.
        add("used.wav", 200);
        assert!(hit(&dir.path().join("used.wav")).unwrap());
        assert!(!hit(&dir.path().join("gone.wav")).unwrap());
        assert!(!dir.path().join("gone.wav").exists());
        add("old.wav", 100);
        add("mid.wav", 50);
        add("stale.wav.1.0.part", 25);
        add("live.wav.2.0.part", 23);
        let names = || {
            let mut n: Vec<_> = fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            n.sort();
            n
        };
        let now = SystemTime::now();
        prune(dir.path(), 40, now).unwrap();
        assert_eq!(
            names(),
            [
                "live.wav.2.0.part",
                "mid.wav",
                "new.wav",
                "old.wav",
                "used.wav"
            ]
        );
        prune(dir.path(), 30, now).unwrap();
        assert_eq!(
            names(),
            ["live.wav.2.0.part", "mid.wav", "new.wav", "used.wav"]
        );
        prune(dir.path(), 0, now).unwrap();
        assert_eq!(names(), ["live.wav.2.0.part", "used.wav"]);
    }
}
