//! Clipboard history store (plan palette-7 F3). Pure list logic plus one JSON file
//! (`<state>/clipboard.json`, 0600, written atomically). The watcher (`magic-palette`
//! `shell/clip_watch.rs`) is the main writer; the mode only pins, deletes and clears, always as
//! read-modify-write so the two never overwrite each other's rows for longer than one event.

use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

static UPDATE: Mutex<()> = Mutex::new(());
static TMP_N: AtomicU64 = AtomicU64::new(0);

/// Write `bytes` to a fresh, uniquely named 0600 tmp file beside `path` (`create_new`, so a stale
/// looser file is never reused), then rename over `path`.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_private_with(path, |w| w.write_all(bytes))
}

/// [`write_private`] with the content streamed by `fill` (through a buffer; no whole-file copy
/// in memory).
pub fn write_private_with(
    path: &Path,
    fill: impl FnOnce(&mut dyn Write) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    for _ in 0..16 {
        let n = TMP_N.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let f = match opts.open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let mut w = std::io::BufWriter::new(f);
        let r = fill(&mut w)
            .and_then(|()| w.into_inner().map_err(std::io::IntoInnerError::into_error))
            .and_then(|f| f.sync_all())
            .and_then(|()| std::fs::rename(&tmp, path));
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        return r;
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// Longest text kept (the watcher reads at most this plus one byte and drops the rest).
pub const MAX_TEXT: usize = 64 * 1024;
pub const DEFAULT_MAX: usize = 200;
pub const DEFAULT_DAYS: u32 = 7;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub text: String,
    /// Unix seconds of the last copy.
    pub ts: i64,
    pub pinned: bool,
}

/// Newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Store {
    pub entries: Vec<Entry>,
}

impl Store {
    /// Record a copy: an equal text moves to the front (keeping its pin), else a new entry.
    /// Empty or oversized text is ignored. Then cap and expiry apply.
    pub fn add(&mut self, text: &str, now: i64, max: usize, days: u32) {
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return;
        }
        let pinned = match self.entries.iter().position(|e| e.text == text) {
            Some(i) => self.entries.remove(i).pinned,
            None => false,
        };
        self.entries.insert(
            0,
            Entry {
                text: text.to_string(),
                ts: now,
                pinned,
            },
        );
        self.trim(now, max, days);
    }

    /// Drop unpinned entries older than `days` and unpinned entries beyond `max` (oldest first).
    /// Pinned ones are exempt from both.
    pub fn trim(&mut self, now: i64, max: usize, days: u32) {
        let cutoff = now - i64::from(days) * 86_400;
        self.entries.retain(|e| e.pinned || e.ts >= cutoff);
        let mut kept = 0;
        self.entries.retain(|e| {
            if e.pinned {
                return true;
            }
            kept += 1;
            kept <= max
        });
    }

    pub fn toggle_pin(&mut self, text: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.text == text) {
            e.pinned = !e.pinned;
        }
    }

    pub fn remove(&mut self, text: &str) {
        self.entries.retain(|e| e.text != text);
    }

    /// Clear everything but pinned entries.
    pub fn clear_unpinned(&mut self) {
        self.entries.retain(|e| e.pinned);
    }

    pub fn to_json(&self) -> String {
        let mut out = Vec::new();
        let _ = self.write_json(&mut out);
        String::from_utf8(out).unwrap_or_default()
    }

    /// JSON lines: `{"v":2}`, then one `{"t":…,"ts":…,"p":…}` per entry, newest first. Streamed
    /// (no value tree, no whole-file string); [`Store::record`] rewrites it entry by entry.
    pub fn write_json(&self, w: &mut dyn Write) -> std::io::Result<()> {
        w.write_all(HEADER)?;
        self.entries.iter().try_for_each(|e| write_entry(w, e))
    }

    /// Unreadable or foreign JSON = an empty store (v2 lines, or the v1 `{"items":[…]}` file).
    pub fn from_json(s: &str) -> Store {
        let mut entries = Vec::new();
        each_entry(s.as_bytes(), |e| entries.push(e));
        Store { entries }
    }

    /// Read from the file (buffered), no whole-file string.
    pub fn load(path: &Path) -> Store {
        let mut entries = Vec::new();
        if let Ok(f) = std::fs::File::open(path) {
            each_entry(std::io::BufReader::new(f), |e| entries.push(e));
        }
        Store { entries }
    }

    /// The watcher's write: [`Store::add`] + save without holding the history in memory (two
    /// streamed passes over the file, one entry at a time), so a full history costs the idle
    /// daemon nothing (`perf_idle_rss_full_history`). Same result as `add` (test
    /// `record_streams_like_add`).
    pub fn record(path: &Path, text: &str, now: i64, max: usize, days: u32) -> std::io::Result<()> {
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return Ok(());
        }
        let _g = UPDATE.lock().unwrap_or_else(|e| e.into_inner());
        let open = || std::fs::File::open(path).ok().map(std::io::BufReader::new);
        let mut pinned = false;
        if let Some(r) = open() {
            each_entry(r, |e| pinned |= e.text == text && e.pinned);
        }
        let cutoff = now - i64::from(days) * 86_400;
        write_private_with(path, |w| {
            w.write_all(HEADER)?;
            let first = Entry {
                text: text.to_string(),
                ts: now,
                pinned,
            };
            let mut kept = usize::from(!pinned);
            if pinned || max > 0 {
                write_entry(w, &first)?;
            }
            let mut res = Ok(());
            if let Some(r) = open() {
                each_entry(r, |e| {
                    if res.is_err() || e.text == text {
                        return;
                    }
                    if !e.pinned {
                        if e.ts < cutoff || kept >= max {
                            return;
                        }
                        kept += 1;
                    }
                    res = write_entry(w, &e);
                });
            }
            res
        })
    }

    /// Unique tmp + rename, mode 0600.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_private_with(path, |w| self.write_json(w))
    }

    /// Load, change, save; serialised process-wide (watcher threads and the mode).
    pub fn update(path: &Path, f: impl FnOnce(&mut Store)) -> std::io::Result<()> {
        let _g = UPDATE.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Store::load(path);
        f(&mut s);
        s.save(path)
    }
}

const HEADER: &[u8] = b"{\"v\":2}\n";

fn write_entry(w: &mut dyn Write, e: &Entry) -> std::io::Result<()> {
    w.write_all(b"{\"t\":")?;
    serde_json::to_writer(&mut *w, &e.text)?;
    writeln!(w, ",\"ts\":{},\"p\":{}}}", e.ts, e.pinned)
}

/// The entry in one JSON object (`t` moved out, not copied).
fn entry(mut e: Value) -> Option<Entry> {
    let Value::String(text) = e.get_mut("t")?.take() else {
        return None;
    };
    Some(Entry {
        text,
        ts: e["ts"].as_i64().unwrap_or(0),
        pinned: e["p"].as_bool().unwrap_or(false),
    })
}

/// Every entry of a store file in order, one at a time; stops at the first broken value.
fn each_entry(r: impl std::io::Read, mut f: impl FnMut(Entry)) {
    for (i, v) in serde_json::Deserializer::from_reader(r)
        .into_iter::<Value>()
        .enumerate()
    {
        let Ok(mut v) = v else { return };
        if i == 0 {
            // v1: one object holding every entry
            if let Some(Value::Array(items)) = v.get_mut("items").map(Value::take) {
                items.into_iter().filter_map(entry).for_each(&mut f);
                return;
            }
            if v.get("v").is_some() {
                continue;
            }
        }
        if let Some(e) = entry(v) {
            f(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_store_streamed_json_roundtrip() {
        let mut s = Store::default();
        s.add("quote \" back \\ nl\n tab\t ü 😀 \u{1}", 5, 10, 7);
        s.add("plain", 6, 10, 7);
        s.toggle_pin("plain");
        let j = s.to_json();
        for l in j.lines() {
            serde_json::from_str::<Value>(l).expect("one JSON value per line");
        }
        assert_eq!(j.lines().count(), 3);
        assert_eq!(Store::from_json(&j), s);
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.json");
        s.save(&p).unwrap();
        assert_eq!(Store::load(&p), s);
        assert_eq!(Store::from_json("{\"items\":7}"), Store::default());
        // v1 files still load
        let v1 = r#"{"v":1,"items":[{"t":"old","ts":3,"p":true}]}"#;
        assert_eq!(Store::from_json(v1).entries[0].text, "old");
        assert!(Store::from_json(v1).entries[0].pinned);
    }

    #[test]
    fn record_streams_like_add() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.json");
        let mut want = Store::default();
        let steps: &[(&str, i64)] = &[
            ("a", 1),
            ("b", 2),
            ("c", 3),
            ("a", 4),
            ("  ", 5),
            ("d", 200_000),
            ("b", 200_001),
            ("e", 200_002),
            ("f", 200_003),
        ];
        for (i, (t, now)) in steps.iter().enumerate() {
            if i == 2 {
                want.toggle_pin("b");
                Store::update(&p, |s| s.toggle_pin("b")).unwrap();
            }
            want.add(t, *now, 3, 1);
            Store::record(&p, t, *now, 3, 1).unwrap();
            assert_eq!(Store::load(&p), want, "after {t:?}");
        }
        // an oversized text is ignored, a v1 file is rewritten as v2
        Store::record(&p, &"x".repeat(MAX_TEXT + 1), 9, 3, 1).unwrap();
        assert_eq!(Store::load(&p), want);
        std::fs::write(&p, r#"{"v":1,"items":[{"t":"old","ts":200000,"p":false}]}"#).unwrap();
        Store::record(&p, "new", 200_001, 3, 1).unwrap();
        let t: Vec<_> = Store::load(&p)
            .entries
            .into_iter()
            .map(|e| e.text)
            .collect();
        assert_eq!(t, ["new", "old"]);
        assert!(
            std::fs::read_to_string(&p)
                .unwrap()
                .starts_with("{\"v\":2}\n")
        );
    }

    #[test]
    fn clip_store_dedupe_moves_front() {
        let mut s = Store::default();
        s.add("a", 1, 10, 7);
        s.add("b", 2, 10, 7);
        s.toggle_pin("a");
        s.add("a", 3, 10, 7);
        let t: Vec<_> = s.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(t, ["a", "b"]);
        assert!(s.entries[0].pinned && s.entries[0].ts == 3);
    }

    #[test]
    fn clip_store_cap_and_expiry() {
        let mut s = Store::default();
        for i in 0..5 {
            s.add(&format!("x{i}"), 100 + i, 3, 7);
        }
        assert_eq!(s.entries.len(), 3);
        assert_eq!(s.entries[0].text, "x4");
        // 8 days later a new copy expires the rest.
        s.add("new", 100 + 8 * 86_400, 3, 7);
        assert_eq!(s.entries.len(), 1);
    }

    #[test]
    fn pinned_exempt() {
        let mut s = Store::default();
        s.add("keep", 1, 1, 1);
        s.toggle_pin("keep");
        s.add("b", 2, 1, 1);
        s.add("c", 3, 1, 1);
        s.add("d", 10 * 86_400, 1, 1);
        let t: Vec<_> = s.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(t, ["d", "keep"]);
        s.clear_unpinned();
        assert_eq!(s.entries.len(), 1);
    }

    #[test]
    fn clip_store_keeps_4k_in_memory() {
        let big = "é".repeat(2048); // 4096 bytes
        let mut s = Store::default();
        s.add(&big, 1, 10, 7);
        assert_eq!(s.entries[0].text, big);
        assert_eq!(Store::from_json(&s.to_json()), s);
        s.add(&"x".repeat(MAX_TEXT + 1), 2, 10, 7);
        assert_eq!(s.entries.len(), 1, "over 64 KiB ignored");
        s.add("   ", 2, 10, 7);
        assert_eq!(s.entries.len(), 1, "blank ignored");
    }

    #[test]
    fn clip_store_concurrent_updates_keep_all() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("clipboard.json");
        let hs: Vec<_> = (0..8)
            .map(|t| {
                let p = p.clone();
                std::thread::spawn(move || {
                    for i in 0..10 {
                        Store::update(&p, |s| s.add(&format!("t{t}-{i}"), 1, 1000, 7)).unwrap();
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        assert_eq!(Store::load(&p).entries.len(), 80);
    }

    #[cfg(unix)]
    #[test]
    fn clip_file_is_0600_with_stale_tmp() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("clipboard.json");
        let stale = d.path().join("clipboard.json.tmp");
        std::fs::write(&stale, "x").unwrap();
        std::fs::set_permissions(&stale, std::fs::Permissions::from_mode(0o644)).unwrap();
        Store::update(&p, |s| s.add("a", 1, 10, 7)).unwrap();
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn clip_file_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s/clipboard.json");
        Store::update(&p, |s| s.add("secret-ish", 1, 10, 7)).unwrap();
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(Store::load(&p).entries.len(), 1);
        assert_eq!(Store::load(&d.path().join("none")).entries.len(), 0);
    }
}
