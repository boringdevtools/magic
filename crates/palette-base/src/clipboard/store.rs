//! Clipboard history store (plan palette-7 F3). Pure list logic plus one JSON file
//! (`<state>/clipboard.json`, 0600, written atomically). The watcher (`magic-palette`
//! `shell/clip_watch.rs`) is the main writer; the mode only pins, deletes and clears, always as
//! read-modify-write so the two never overwrite each other's rows for longer than one event.
//!
//! Image copies keep their bytes in `<state>/clipboard/<sha256>.<ext>` (dir 0700, files 0600);
//! the JSON line holds only the metadata. The formatted version of a text copy (`text/html`) is
//! such a file too, so listing the history never reads it. Every rewrite removes blob files no
//! entry names. Copied files are an entry whose text is their paths, one per line.

use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

static UPDATE: Mutex<()> = Mutex::new(());
/// sha256 of an image the daemon itself just put on the clipboard (Enter / copy of a history
/// image): its echo is not recorded again (no reorder, as with text pastes).
static SKIP_IMAGE: Mutex<Option<String>> = Mutex::new(None);

/// The next image selection with this sha256 is not recorded.
pub fn skip_next_image(hash: &str) {
    *SKIP_IMAGE.lock().unwrap_or_else(|e| e.into_inner()) = Some(hash.to_string());
}

/// True (and the mark cleared) when `hash` is the one [`skip_next_image`] announced.
fn take_skip_image(hash: &str) -> bool {
    let mut g = SKIP_IMAGE.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_deref() == Some(hash) {
        *g = None;
        true
    } else {
        false
    }
}

/// The store file is readable or absent. Any other open error (EMFILE, EACCES) must not turn
/// into an empty rewrite that also drops every blob.
fn readable(path: &Path) -> std::io::Result<()> {
    match std::fs::File::open(path) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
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
pub const MAX_TEXT: usize = 1024 * 1024;
/// Longest `text/html` kept beside a text; a longer one is dropped, the text stays.
pub const MAX_HTML: usize = 1024 * 1024;
pub const DEFAULT_MAX: usize = 200;
pub const DEFAULT_DAYS: u32 = 7;

pub const DEFAULT_MAX_IMAGE_MB: u32 = 10;

/// Image MIME types the watcher takes, in preference order, with the blob file extension.
/// Only formats the preview can decode (the `image` features already in the build).
pub const IMAGE_MIMES: [(&str, &str); 4] = [
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/webp", "webp"),
    ("image/gif", "gif"),
];

/// Blob file extension for an image MIME type.
pub fn image_ext(mime: &str) -> Option<&'static str> {
    IMAGE_MIMES
        .iter()
        .find(|(m, _)| *m == mime)
        .map(|(_, e)| *e)
}

/// An image copy: metadata only, the bytes live in [`blob_path`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Img {
    /// sha256 of the bytes, lowercase hex (64 chars).
    pub hash: String,
    pub mime: String,
    pub w: u32,
    pub h: u32,
    /// Bytes.
    pub size: u64,
}

impl Img {
    /// Metadata for `bytes` offered as `mime` (`None`: not a known image MIME type). The
    /// dimensions come from the header only (0 when it cannot be read).
    pub fn of(bytes: &[u8], mime: &str) -> Option<Img> {
        image_ext(mime)?;
        let (w, h) = imagesize::blob_size(bytes)
            .map(|s| (s.width as u32, s.height as u32))
            .unwrap_or((0, 0));
        Some(Img {
            hash: sha256(bytes),
            mime: mime.to_string(),
            w,
            h,
            size: bytes.len() as u64,
        })
    }

    pub fn file_name(&self) -> String {
        format!("{}.{}", self.hash, image_ext(&self.mime).unwrap_or("img"))
    }
}

/// `<dir of the store file>/clipboard`: where image blobs live.
pub fn blob_dir(store: &Path) -> std::path::PathBuf {
    store.with_file_name("clipboard")
}

pub fn blob_path(store: &Path, img: &Img) -> std::path::PathBuf {
    blob_dir(store).join(img.file_name())
}

/// Copies are not kept until the user says so again.
pub fn paused(store: &Path) -> bool {
    pause_file(store).exists()
}

pub fn set_paused(store: &Path, on: bool) -> std::io::Result<()> {
    let file = pause_file(store);
    if on {
        return write_private(&file, b"");
    }
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn pause_file(store: &Path) -> std::path::PathBuf {
    store.with_file_name("clipboard.paused")
}

pub fn html_path(store: &Path, hash: &str) -> std::path::PathBuf {
    blob_dir(store).join(format!("{hash}.html"))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    /// Empty for an image entry.
    pub text: String,
    /// Unix seconds of the last copy.
    pub ts: i64,
    pub pinned: bool,
    /// The user's own name for it; searched and shown instead of the text.
    pub name: Option<String>,
    /// sha256 of the `text/html` of the same copy, see [`html_path`].
    pub html: Option<String>,
    /// `text` is paths of copied files, one per line.
    pub files: bool,
    pub img: Option<Img>,
}

impl Entry {
    pub fn text(text: &str, ts: i64) -> Entry {
        Entry {
            text: text.to_string(),
            ts,
            ..Entry::default()
        }
    }

    /// The blob files this entry needs.
    fn blobs(&self) -> impl Iterator<Item = String> {
        let html = self.html.as_ref().map(|h| format!("{h}.html"));
        self.img
            .as_ref()
            .map(Img::file_name)
            .into_iter()
            .chain(html)
    }

    /// What the user gave an earlier copy of the same thing stays with it.
    fn inherit(&mut self, old: &Entry) {
        self.pinned |= old.pinned;
        if self.name.is_none() {
            self.name.clone_from(&old.name);
        }
    }

    /// Identity for dedupe, pin and delete: the text, or `\0img:<sha256>` for an image.
    pub fn key(&self) -> std::borrow::Cow<'_, str> {
        match &self.img {
            Some(i) => format!("\0img:{}", i.hash).into(),
            None => self.text.as_str().into(),
        }
    }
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
        self.add_entry(Entry::text(text, now), now, max, days);
    }

    /// [`Store::add`] for any entry (an image: its blob must already exist).
    pub fn add_entry(&mut self, mut e: Entry, now: i64, max: usize, days: u32) {
        let key = e.key().into_owned();
        if let Some(i) = self.entries.iter().position(|x| x.key() == key) {
            e.inherit(&self.entries.remove(i));
        }
        self.entries.insert(0, e);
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

    /// `key` = [`Entry::key`] (the text for a text entry).
    pub fn toggle_pin(&mut self, key: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.key() == key) {
            e.pinned = !e.pinned;
        }
    }

    /// An empty `name` takes the name away. A named entry is pinned: it is meant to stay.
    pub fn rename(&mut self, key: &str, name: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.key() == key) {
            let name = name.trim();
            e.name = (!name.is_empty()).then(|| name.to_string());
            e.pinned |= e.name.is_some();
        }
    }

    /// `text` instead of the entry `old` (none = a new entry), as the newest one.
    pub fn rewrite(&mut self, old: Option<&str>, text: &str, now: i64, max: usize, days: u32) {
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return;
        }
        let mut e = Entry::text(text, now);
        if let Some(i) = old.and_then(|k| self.entries.iter().position(|x| x.key() == k)) {
            e.inherit(&self.entries.remove(i));
        }
        self.add_entry(e, now, max, days);
    }

    pub fn remove(&mut self, key: &str) {
        self.entries.retain(|e| e.key() != key);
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
        record_locked(path, Entry::text(text, now), now, max, days)
    }

    /// [`Store::record`] of a text that also came as `text/html`.
    pub fn record_html(
        path: &Path,
        text: &str,
        html: &[u8],
        now: i64,
        max: usize,
        days: u32,
    ) -> std::io::Result<()> {
        if html.is_empty() || html.len() > MAX_HTML {
            return Store::record(path, text, now, max, days);
        }
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return Ok(());
        }
        let _g = UPDATE.lock().unwrap_or_else(|e| e.into_inner());
        let hash = sha256(html);
        write_blob(path, &html_path(path, &hash), html)?;
        let mut e = Entry::text(text, now);
        e.html = Some(hash);
        record_locked(path, e, now, max, days)
    }

    /// Copied files, as their absolute paths.
    pub fn record_files(
        path: &Path,
        files: &[String],
        now: i64,
        max: usize,
        days: u32,
    ) -> std::io::Result<()> {
        let text = files.join("\n");
        if text.is_empty() || text.len() > MAX_TEXT {
            return Ok(());
        }
        let _g = UPDATE.lock().unwrap_or_else(|e| e.into_inner());
        let mut e = Entry::text(&text, now);
        e.files = true;
        record_locked(path, e, now, max, days)
    }

    /// The watcher's image write: the blob file (`create_new` 0600 in a 0700 dir, kept when the
    /// same bytes are already there), then [`Store::record`]'s streamed rewrite. `None` from
    /// [`Img::of`] (not an image type) or empty bytes = nothing recorded.
    pub fn record_image(
        path: &Path,
        bytes: &[u8],
        mime: &str,
        now: i64,
        max: usize,
        days: u32,
    ) -> std::io::Result<Option<Img>> {
        let Some(img) = Img::of(bytes, mime).filter(|_| !bytes.is_empty()) else {
            return Ok(None);
        };
        if take_skip_image(&img.hash) {
            return Ok(None);
        }
        let _g = UPDATE.lock().unwrap_or_else(|e| e.into_inner());
        write_blob(path, &blob_path(path, &img), bytes)?;
        let e = Entry {
            ts: now,
            img: Some(img.clone()),
            ..Entry::default()
        };
        record_locked(path, e, now, max, days)?;
        Ok(Some(img))
    }

    /// Unique tmp + rename, mode 0600.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_private_with(path, |w| self.write_json(w))
    }

    /// Load, change, save; serialised process-wide (watcher threads and the mode).
    pub fn update(path: &Path, f: impl FnOnce(&mut Store)) -> std::io::Result<()> {
        let _g = UPDATE.lock().unwrap_or_else(|e| e.into_inner());
        readable(path)?;
        let mut s = Store::load(path);
        f(&mut s);
        s.save(path)?;
        gc_blobs(path, s.entries.iter().flat_map(Entry::blobs));
        Ok(())
    }
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    let hash = sha2::Sha256::digest(bytes);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// Unless the same bytes are there already: the name is their hash.
pub(super) fn write_blob(store: &Path, blob: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = blob_dir(store);
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    if std::fs::metadata(blob).map(|m| m.len()).ok() != Some(bytes.len() as u64) {
        write_private(blob, bytes)?;
    }
    Ok(())
}

/// [`Store::record`] under the lock: `first` to the front, the rest streamed, then blob GC.
fn record_locked(
    path: &Path,
    mut first: Entry,
    now: i64,
    max: usize,
    days: u32,
) -> std::io::Result<()> {
    readable(path)?;
    let key = first.key().into_owned();
    let open = || std::fs::File::open(path).ok().map(std::io::BufReader::new);
    if let Some(r) = open() {
        each_entry(r, |e| {
            if e.key() == key {
                first.inherit(&e);
            }
        });
    }
    let cutoff = now - i64::from(days) * 86_400;
    let mut blobs: Vec<String> = Vec::new();
    write_private_with(path, |w| {
        w.write_all(HEADER)?;
        let mut kept = usize::from(!first.pinned);
        if first.pinned || max > 0 {
            write_entry(w, &first)?;
            blobs.extend(first.blobs());
        }
        let mut res = Ok(());
        if let Some(r) = open() {
            each_entry(r, |e| {
                if res.is_err() || e.key() == key {
                    return;
                }
                if !e.pinned {
                    if e.ts < cutoff || kept >= max {
                        return;
                    }
                    kept += 1;
                }
                res = write_entry(w, &e);
                blobs.extend(e.blobs());
            });
        }
        res
    })?;
    gc_blobs(path, blobs.into_iter());
    Ok(())
}

/// Remove blob files (`<64 hex>.<ext>`) that no kept entry names. Other files are left alone.
fn gc_blobs(path: &Path, kept: impl Iterator<Item = String>) {
    let names: std::collections::HashSet<String> = kept.collect();
    let Ok(rd) = std::fs::read_dir(blob_dir(path)) else {
        return;
    };
    for f in rd.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        let ours = name.split_once('.').is_some_and(|(h, _)| is_hash(h));
        if ours && !names.contains(&name) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

const HEADER: &[u8] = b"{\"v\":2}\n";

fn write_entry(w: &mut dyn Write, e: &Entry) -> std::io::Result<()> {
    if let Some(i) = &e.img {
        w.write_all(b"{\"i\":")?;
        let v = serde_json::json!({"h": i.hash, "m": i.mime, "w": i.w, "ht": i.h, "b": i.size});
        serde_json::to_writer(&mut *w, &v)?;
    } else {
        w.write_all(b"{\"t\":")?;
        serde_json::to_writer(&mut *w, &e.text)?;
    }
    if let Some(name) = &e.name {
        w.write_all(b",\"n\":")?;
        serde_json::to_writer(&mut *w, name)?;
    }
    if let Some(html) = &e.html {
        write!(w, ",\"h\":\"{html}\"")?;
    }
    if e.files {
        w.write_all(b",\"f\":true")?;
    }
    writeln!(w, ",\"ts\":{},\"p\":{}}}", e.ts, e.pinned)
}

/// A file name in the blob folder, so nothing else may stand in the store.
fn is_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The entry in one JSON object (`t` moved out, not copied).
fn entry(mut e: Value) -> Option<Entry> {
    let (ts, pinned) = (
        e["ts"].as_i64().unwrap_or(0),
        e["p"].as_bool().unwrap_or(false),
    );
    let name = e["n"].as_str().map(str::to_string);
    if let Some(i) = e.get("i") {
        let hash = i["h"].as_str().filter(|h| is_hash(h))?;
        let mime = i["m"].as_str()?;
        image_ext(mime)?;
        let n = |k: &str| i[k].as_u64().unwrap_or(0);
        return Some(Entry {
            ts,
            pinned,
            name,
            img: Some(Img {
                hash: hash.to_ascii_lowercase(),
                mime: mime.to_string(),
                w: n("w") as u32,
                h: n("ht") as u32,
                size: n("b"),
            }),
            ..Entry::default()
        });
    }
    let html = e["h"].as_str().filter(|h| is_hash(h)).map(str::to_string);
    let files = e["f"] == true;
    let Value::String(text) = e.get_mut("t")?.take() else {
        return None;
    };
    Some(Entry {
        text,
        ts,
        pinned,
        name,
        html,
        files,
        img: None,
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
pub(crate) mod tests {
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
    fn names_html_and_files_survive() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.json");
        let html = |s: &Store| html_path(&p, s.entries[0].html.as_ref().unwrap());
        Store::record_html(&p, "bold", b"<b>bold</b>", 1, 9, 7).unwrap();
        Store::update(&p, |s| s.rename("bold", " my name ")).unwrap();
        let s = Store::load(&p);
        assert_eq!(s.entries[0].name.as_deref(), Some("my name"));
        assert!(s.entries[0].pinned, "a name keeps it");
        let first = html(&s);
        assert_eq!(std::fs::read(&first).unwrap(), b"<b>bold</b>");
        // Copied again with another format: name and pin stay, the old file goes.
        Store::record_html(&p, "bold", b"<i>bold</i>", 2, 9, 7).unwrap();
        let s = Store::load(&p);
        assert_eq!(s.entries.len(), 1);
        assert_eq!(s.entries[0].name.as_deref(), Some("my name"));
        assert!(s.entries[0].pinned && html(&s).exists() && !first.exists());
        // As plain text it has no format any more.
        Store::record(&p, "bold", 3, 9, 7).unwrap();
        assert_eq!(Store::load(&p).entries[0].html, None);
        assert!(blobs(&p).is_empty());
        let big = vec![b'x'; MAX_HTML + 1];
        Store::record_html(&p, "big", &big, 4, 9, 7).unwrap();
        assert_eq!(Store::load(&p).entries[0].html, None, "too long");

        let files = ["/a b/ü.pdf".to_string(), "/c".to_string()];
        Store::record_files(&p, &files, 5, 9, 7).unwrap();
        let e = &Store::load(&p).entries[0];
        assert!(e.files && e.text == "/a b/ü.pdf\n/c");
        // A name can be taken away; the pin is the user's.
        Store::update(&p, |s| s.rename("bold", "")).unwrap();
        let s = Store::load(&p);
        let bold = s.entries.iter().find(|e| e.text == "bold").unwrap();
        assert!(bold.name.is_none() && bold.pinned);
    }

    #[test]
    fn rewrite_replaces_and_keeps_name_and_pin() {
        let mut s = Store::default();
        s.add("one", 1, 9, 7);
        s.add("two", 2, 9, 7);
        s.rename("one", "first");
        s.rewrite(Some("one"), "one!", 3, 9, 7);
        let all: Vec<_> = s.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(all, ["one!", "two"]);
        assert!(s.entries[0].pinned && s.entries[0].name.as_deref() == Some("first"));
        s.rewrite(None, "new", 4, 9, 7);
        s.rewrite(Some("two"), "  ", 5, 9, 7);
        assert_eq!(s.entries.len(), 3, "an empty text changes nothing");
        // Into a text that is there already: one entry.
        s.rewrite(Some("new"), "two", 6, 9, 7);
        let all: Vec<_> = s.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(all, ["two", "one!"]);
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

    /// A PNG header only (signature + IHDR): enough for the size parser.
    pub(crate) fn png(w: u32, h: u32, tag: u8) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend([8, 6, 0, 0, 0, 0, 0, 0, tag]);
        b
    }

    #[test]
    fn image_header_dimensions() {
        let i = Img::of(&png(1920, 1080, 0), "image/png").unwrap();
        assert_eq!((i.w, i.h, i.size, i.hash.len()), (1920, 1080, 33, 64));
        assert_eq!(i.file_name(), format!("{}.png", i.hash));
        // JPEG: SOI, then a SOF0 segment with height 600, width 800
        let jpg = [
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x02, 0x58, 0x03, 0x20, 0x03, 0x01, 0x22,
            0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01,
        ];
        let j = Img::of(&jpg, "image/jpeg").unwrap();
        assert_eq!((j.w, j.h), (800, 600));
        let gif = b"GIF89a\x40\x01\xf0\x00\x00\x00\x00";
        let g = Img::of(gif, "image/gif").unwrap();
        assert_eq!((g.w, g.h), (320, 240));
        // garbage = 0x0, an unknown type = none
        assert_eq!(
            Img::of(b"nope", "image/png").map(|i| (i.w, i.h)),
            Some((0, 0))
        );
        assert!(Img::of(&png(1, 1, 0), "text/plain").is_none());
        assert_eq!(image_ext("image/webp"), Some("webp"));
        assert_eq!(
            image_ext("image/tiff"),
            None,
            "not decodable by the preview"
        );
    }

    fn blobs(p: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(blob_dir(p))
            .map(|rd| {
                rd.flatten()
                    .map(|f| f.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    #[test]
    fn image_record_dedupe_caps_and_blob_cleanup() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("clipboard.json");
        let (a, b, c) = (png(10, 10, 1), png(20, 20, 2), png(30, 30, 3));
        let ia = Store::record_image(&p, &a, "image/png", 1, 3, 7)
            .unwrap()
            .unwrap();
        Store::record(&p, "text", 2, 3, 7).unwrap();
        Store::record_image(&p, &b, "image/png", 3, 3, 7).unwrap();
        // same bytes again: one entry, moved to the front, one blob
        Store::record_image(&p, &a, "image/png", 4, 3, 7).unwrap();
        let s = Store::load(&p);
        assert_eq!(s.entries.len(), 3);
        assert_eq!(s.entries[0].img.as_ref(), Some(&ia));
        assert_eq!(s.entries[0].ts, 4);
        assert_eq!(blobs(&p).len(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&blob_dir(&p)), 0o700);
            assert_eq!(mode(&blob_path(&p, &ia)), 0o600);
        }
        // pin survives a re-copy; the cap drops the oldest unpinned image and its blob
        Store::update(&p, |s| s.toggle_pin(&format!("\0img:{}", ia.hash))).unwrap();
        Store::record_image(&p, &a, "image/png", 5, 3, 7).unwrap();
        assert!(Store::load(&p).entries[0].pinned);
        Store::record(&p, "t2", 6, 2, 7).unwrap();
        Store::record_image(&p, &c, "image/png", 7, 2, 7).unwrap();
        let keys: Vec<_> = Store::load(&p)
            .entries
            .iter()
            .map(|e| (e.img.is_some(), e.text.clone()))
            .collect();
        assert_eq!(
            keys,
            [
                (true, String::new()),
                (false, "t2".into()),
                (true, String::new())
            ]
        );
        assert_eq!(blobs(&p).len(), 2, "b's blob removed with its entry");
        assert!(blob_path(&p, &ia).exists(), "pinned blob kept");
        // expiry removes old unpinned images too
        Store::record(&p, "late", 7 + 8 * 86_400, 2, 7).unwrap();
        assert_eq!(blobs(&p), [ia.file_name()]);
        // delete and clear remove blobs; unrelated files stay
        std::fs::write(blob_dir(&p).join("notes.txt"), "x").unwrap();
        Store::update(&p, |s| s.remove(&format!("\0img:{}", ia.hash))).unwrap();
        assert_eq!(blobs(&p), ["notes.txt"]);
        Store::record_image(&p, &b, "image/png", 9 * 86_400, 2, 7).unwrap();
        Store::update(&p, Store::clear_unpinned).unwrap();
        assert_eq!(blobs(&p), ["notes.txt"]);
        // the daemon's own copy of a history image is not recorded again
        skip_next_image(&Img::of(&c, "image/png").unwrap().hash);
        assert!(
            Store::record_image(&p, &c, "image/png", 1, 2, 7)
                .unwrap()
                .is_none()
        );
        // not an image type / empty = nothing
        assert!(
            Store::record_image(&p, &a, "text/plain", 1, 2, 7)
                .unwrap()
                .is_none()
        );
        assert!(
            Store::record_image(&p, b"", "image/png", 1, 2, 7)
                .unwrap()
                .is_none()
        );
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_store_keeps_blobs() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.json");
        Store::record_image(&p, &png(3, 3, 9), "image/png", 1, 5, 7).unwrap();
        // a 0000 file: opening fails with EACCES (unless root, which bypasses modes)
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
        let denied = std::fs::File::open(&p).is_err(); // root bypasses modes
        if denied {
            assert!(Store::update(&p, Store::clear_unpinned).is_err());
            assert!(Store::record(&p, "x", 2, 5, 7).is_err());
            assert_eq!(blobs(&p).len(), 1);
        }
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(readable(&d.path().join("none")).ok(), Some(()));
    }

    #[test]
    fn image_entries_roundtrip_and_add_matches_record() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.json");
        let mut want = Store::default();
        for (n, ts) in [(1u8, 1), (2, 2), (1, 3)] {
            let bytes = png(5, 5, n);
            Store::record_image(&p, &bytes, "image/png", ts, 5, 7).unwrap();
            let e = Entry {
                ts,
                img: Img::of(&bytes, "image/png"),
                ..Entry::default()
            };
            want.add_entry(e, ts, 5, 7);
            Store::record(&p, "same text", ts, 5, 7).unwrap();
            want.add("same text", ts, 5, 7);
        }
        assert_eq!(Store::load(&p), want);
        assert_eq!(Store::from_json(&want.to_json()), want);
        // a text equal to an image key never collides with it in practice: keys differ
        assert_ne!(want.entries[0].key(), want.entries[1].key());
        // broken image lines are skipped
        let bad = "{\"v\":2}\n{\"i\":{\"h\":\"../x\",\"m\":\"image/png\"},\"ts\":1,\"p\":false}\n";
        assert!(Store::from_json(bad).entries.is_empty());
    }
}
