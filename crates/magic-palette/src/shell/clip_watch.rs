//! Clipboard history writer (plan palette-7 F3, lane D): a thread with its own Wayland
//! connection binds `ext_data_control_manager_v1` (else `zwlr_data_control_manager_v1`) and
//! records every regular-clipboard text or image selection into `palette_base::clipboard::store`.
//!
//! Strictly event driven: the thread sits in `blocking_dispatch` (0 wakeups while idle). Each
//! `selection` event receives the data through a socket pair read on a short-lived worker
//! thread (text: 2 s deadline, at most `MAX_TEXT + 1` bytes; image: 5 s, at most
//! `[clipboard] max_image_mb` + 1 byte, bigger = dropped). [`offer_choice`]: copied files first,
//! then text when the offer has a text type (office apps add a picture of the cells), with its
//! `text/html` if there is one, else the first image type in `IMAGE_MIMES` order. Sets a selection
//! only for [`clip::copy_parts`] (an old entry with its formats). While [`store::paused`], nothing
//! is read. Offers with `x-kde-passwordManagerHint` and the
//! daemon's own secret copies ([`skip_next`]) are skipped. `[clipboard] history = false` = never
//! connects.

use std::fs::File;
use std::io::Read;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use palette_base::clipboard::store::{
    self, DEFAULT_DAYS, DEFAULT_MAX, DEFAULT_MAX_IMAGE_MB, IMAGE_MIMES, MAX_HTML, MAX_TEXT, Store,
};
use palette_base::clipboard::{HTML, URIS, paths_of};
use palette_core::fx::clip::{self, Parts};
use palette_core::paths::Paths;
use palette_core::settings::{ClipboardCfg, Settings};
use smithay_client_toolkit::reexports::client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry, wl_seat},
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1 as ext_dev, ext_data_control_manager_v1 as ext_mgr,
    ext_data_control_offer_v1 as ext_offer, ext_data_control_source_v1 as ext_source,
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1 as wlr_dev, zwlr_data_control_manager_v1 as wlr_mgr,
    zwlr_data_control_offer_v1 as wlr_offer, zwlr_data_control_source_v1 as wlr_source,
};

/// Text MIME types in preference order.
const TEXT_MIMES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "TEXT",
    "STRING",
];
/// KDE/KeePassXC marker for secrets that clipboard managers should not keep.
const SECRET_HINT: &str = "x-kde-passwordManagerHint";
/// Longest a text selection read may take.
const READ_DEADLINE: Duration = Duration::from_secs(2);
/// Longest an image selection read may take.
const IMAGE_DEADLINE: Duration = Duration::from_secs(5);

/// `history = false` = the watcher never connects or binds.
pub fn should_bind(cfg: &ClipboardCfg) -> bool {
    cfg.history != Some(false)
}

/// Settings problem lines (stderr, one each; a bad value falls back to the default).
pub fn problems(cfg: &ClipboardCfg) -> Vec<String> {
    let mut v = Vec::new();
    if cfg.max.is_some_and(|m| !(1..=1000).contains(&m)) {
        v.push("palette.toml: clipboard.max: 1-1000".to_string());
    }
    if cfg.max_image_mb.is_some_and(|m| !(1..=100).contains(&m)) {
        v.push("palette.toml: clipboard.max_image_mb: 1-100".to_string());
    }
    v
}

/// Largest image kept, in bytes (`max_image_mb`, default 10).
pub fn max_image_bytes(cfg: &ClipboardCfg) -> usize {
    cfg.max_image_mb
        .filter(|m| (1..=100).contains(m))
        .unwrap_or(DEFAULT_MAX_IMAGE_MB) as usize
        * 1024
        * 1024
}

/// `(max, days)` from the config, defaults for unset or invalid values.
pub fn limits(cfg: &ClipboardCfg) -> (usize, u32) {
    let max = cfg
        .max
        .filter(|m| (1..=1000).contains(m))
        .map_or(DEFAULT_MAX, |m| m as usize);
    (max, cfg.days.unwrap_or(DEFAULT_DAYS))
}

/// The text MIME type to request from an offer, if it has text.
pub fn offer_mime_choice(mimes: &[String]) -> Option<&str> {
    TEXT_MIMES
        .iter()
        .find_map(|want| mimes.iter().find(|m| m.as_str() == *want))
        .map(String::as_str)
}

/// What to request from an offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick<'a> {
    /// Files, if the list names nothing else.
    Files,
    Text(&'a str),
    Image(&'a str),
}

/// Files, then text when the offer has a text type, else the preferred image type, else nothing.
pub fn offer_choice(mimes: &[String]) -> Option<Pick<'_>> {
    if mimes.iter().any(|m| m == URIS) {
        return Some(Pick::Files);
    }
    if let Some(t) = offer_mime_choice(mimes) {
        return Some(Pick::Text(t));
    }
    IMAGE_MIMES
        .iter()
        .find_map(|(want, _)| mimes.iter().find(|m| m.as_str() == *want))
        .map(|m| Pick::Image(m.as_str()))
}

/// Reads at most `max + 1` bytes: `None` when empty, bigger than `max` or on a read error.
pub fn read_bytes_capped(r: impl Read, max: usize) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    r.take(max as u64 + 1).read_to_end(&mut buf).ok()?;
    (!buf.is_empty() && buf.len() <= max).then_some(buf)
}

/// The offer is marked as a password manager secret.
pub fn is_secret(mimes: &[String]) -> bool {
    mimes.iter().any(|m| m == SECRET_HINT)
}

/// Reads at most `MAX_TEXT + 1` bytes: `None` for more than [`MAX_TEXT`], invalid UTF-8 or a
/// read error (timeout included).
pub fn read_capped(r: impl Read) -> Option<String> {
    let mut buf = Vec::new();
    r.take(MAX_TEXT as u64 + 1).read_to_end(&mut buf).ok()?;
    if buf.len() > MAX_TEXT {
        return None;
    }
    String::from_utf8(buf).ok()
}

static SKIP: Mutex<Option<String>> = Mutex::new(None);

/// The next selection with exactly `text` is not recorded (the daemon's own secret copies).
pub fn skip_next(text: &str) {
    *SKIP.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.to_string());
}

/// True (and the mark cleared) when `text` is the one [`skip_next`] announced.
fn take_skip(text: &str) -> bool {
    let mut g = SKIP.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_deref() == Some(text) {
        *g = None;
        true
    } else {
        false
    }
}

/// Record `text`, with its `text/html` if it has one, unless it is a skipped own copy.
fn record(path: &Path, text: &str, html: Option<&[u8]>, max: usize, days: u32) {
    if take_skip(text) {
        return;
    }
    let done = match html {
        Some(html) => Store::record_html(path, text, html, now(), max, days),
        None => Store::record(path, text, now(), max, days),
    };
    if let Err(e) = done {
        eprintln!("magic-palette: clipboard history: {e}");
    }
}

fn record_files(path: &Path, files: &[String], max: usize, days: u32) {
    if take_skip(&files.join("\n")) {
        return;
    }
    if let Err(e) = Store::record_files(path, files, now(), max, days) {
        eprintln!("magic-palette: clipboard history: {e}");
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn record_image(path: &Path, bytes: &[u8], mime: &str, max: usize, days: u32) {
    if let Err(e) = Store::record_image(path, bytes, mime, now(), max, days) {
        eprintln!("magic-palette: clipboard history: {e}");
    }
}

/// A reader that gives up once `deadline` has passed.
struct Deadline {
    sock: UnixStream,
    deadline: Instant,
}

impl Read for Deadline {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.sock.set_read_timeout(Some(left))?;
        self.sock.read(buf)
    }
}

/// Start the watcher thread (layer shell, after connect). Loads `palette.toml` itself.
pub fn spawn() {
    let paths = Paths::from_env();
    let cfg = std::fs::read_to_string(paths.settings_file())
        .ok()
        .and_then(|t| Settings::parse(&t).ok())
        .map(|s| s.clipboard)
        .unwrap_or_default();
    for p in problems(&cfg) {
        eprintln!("{p}");
    }
    // The mock (`magic palette demo`) shows its seeded history and never records the real one.
    if !should_bind(&cfg) || crate::mock::active() {
        return;
    }
    let (max, days) = limits(&cfg);
    let max_image = max_image_bytes(&cfg);
    let file = paths.state.join("clipboard.json");
    let _ = std::thread::Builder::new()
        .name("clip-watch".into())
        .spawn(move || {
            let end = run(file, max, days, max_image);
            clip::set_offer(None);
            if let Err(e) = end {
                eprintln!("magic-palette: clipboard history off: {e}");
            }
        });
}

/// MIME types of one offer.
#[derive(Default)]
struct Mimes(Mutex<Vec<String>>);

impl Mimes {
    fn push(&self, m: String) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(m);
    }
    fn get(&self) -> Vec<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

struct W {
    conn: Connection,
    file: PathBuf,
    max: usize,
    days: u32,
    max_image: usize,
}

impl W {
    /// A new regular selection: request each format on a socket pair of its own, read them on a
    /// worker thread.
    fn selection(&self, mimes: &[String], mut receive: impl FnMut(&str, std::os::fd::BorrowedFd)) {
        if is_secret(mimes) || store::paused(&self.file) {
            return;
        }
        let Some(pick) = offer_choice(mimes) else {
            return;
        };
        let mut ask = |mime: &str| {
            let (ours, theirs) = UnixStream::pair().ok()?;
            receive(mime, theirs.as_fd());
            Some(ours)
        };
        let (file, max, days, max_image) = (self.file.clone(), self.max, self.days, self.max_image);
        let until = |wait: Duration| {
            let deadline = Instant::now() + wait;
            move |sock: UnixStream| Deadline { sock, deadline }
        };
        let read: Box<dyn FnOnce() + Send> = if let Pick::Image(mime) = pick {
            let (sock, mime) = (ask(mime), mime.to_string());
            Box::new(move || {
                let open = until(IMAGE_DEADLINE);
                if let Some(bytes) = sock.and_then(|s| read_bytes_capped(open(s), max_image)) {
                    record_image(&file, &bytes, &mime, max, days);
                }
            })
        } else {
            // In the order in which they are read: a program may send one after the other.
            let uris = (pick == Pick::Files).then(|| ask(URIS)).flatten();
            let text = offer_mime_choice(mimes).and_then(&mut ask);
            let html = mimes.iter().any(|m| m == HTML) && text.is_some();
            let html = html.then(|| ask(HTML)).flatten();
            Box::new(move || {
                let open = until(READ_DEADLINE);
                let uris = uris.and_then(|s| read_capped(open(s)));
                if let Some(files) = uris.and_then(|u| paths_of(&u)) {
                    return record_files(&file, &files, max, days);
                }
                if let Some(text) = text.and_then(|s| read_capped(open(s))) {
                    let html = html.and_then(|s| read_bytes_capped(open(s), MAX_HTML));
                    record(&file, &text, html.as_deref(), max, days);
                }
            })
        };
        let _ = self.conn.flush();
        let name = std::thread::Builder::new().name("clip-read".into());
        let _ = name.spawn(read);
    }
}

/// Lets [`clip::copy_parts`] put a copy with several formats on the clipboard. It comes back as a
/// selection, which is not recorded.
macro_rules! offer_through {
    ($conn:ident, $qh:ident, $mgr:ident, $dev:ident) => {
        let (conn, qh) = ($conn.clone(), $qh.clone());
        clip::set_offer(Some(Box::new(move |parts: Parts| {
            let text = parts.iter().find(|p| TEXT_MIMES.contains(&p.0.as_str()));
            if let Some(text) = text.and_then(|p| std::str::from_utf8(&p.1).ok()) {
                skip_next(text);
            }
            let mimes: Vec<String> = parts.iter().map(|p| p.0.clone()).collect();
            let source = $mgr.create_data_source(&qh, std::sync::Arc::new(parts));
            for mime in mimes {
                source.offer(mime);
            }
            $dev.set_selection(Some(&source));
            conn.flush().map_err(|e| format!("Wayland: {e}"))
        })));
    };
}

fn run(file: PathBuf, max: usize, days: u32, max_image: usize) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("Wayland: {e}"))?;
    let (globals, mut queue) =
        registry_queue_init::<W>(&conn).map_err(|e| format!("Wayland registry: {e}"))?;
    let qh: QueueHandle<W> = queue.handle();
    let seat: wl_seat::WlSeat = globals
        .bind(&qh, 1..=1, ())
        .map_err(|_| "no wl_seat".to_string())?;
    if let Ok(m) = globals.bind::<ext_mgr::ExtDataControlManagerV1, _, _>(&qh, 1..=1, ()) {
        let dev = m.get_data_device(&seat, &qh, ());
        offer_through!(conn, qh, m, dev);
    } else if let Ok(m) = globals.bind::<wlr_mgr::ZwlrDataControlManagerV1, _, _>(&qh, 1..=2, ()) {
        let dev = m.get_data_device(&seat, &qh, ());
        offer_through!(conn, qh, m, dev);
    } else {
        return Err("the compositor has no ext/wlr data-control".into());
    }
    let mut w = W {
        conn,
        file,
        max,
        days,
        max_image,
    };
    loop {
        queue
            .blocking_dispatch(&mut w)
            .map_err(|e| format!("Wayland: {e}"))?;
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for W {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for W {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Manager, device and offer dispatch for one protocol family (ext and wlr are identical).
macro_rules! family {
    ($mgr:ident :: $Mgr:ident, $dev:ident :: $Dev:ident, $offer:ident :: $Offer:ident,
     $source:ident :: $Source:ident) => {
        impl Dispatch<$source::$Source, std::sync::Arc<Parts>> for W {
            fn event(
                _: &mut Self,
                source: &$source::$Source,
                ev: $source::Event,
                parts: &std::sync::Arc<Parts>,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match ev {
                    $source::Event::Send { mime_type, fd } => {
                        let parts = parts.clone();
                        // The other program may take its time to read.
                        std::thread::spawn(move || {
                            if let Some(p) = parts.iter().find(|p| p.0 == mime_type) {
                                let _ = std::io::Write::write_all(&mut File::from(fd), &p.1);
                            }
                        });
                    }
                    $source::Event::Cancelled => source.destroy(),
                    _ => {}
                }
            }
        }

        impl Dispatch<$mgr::$Mgr, ()> for W {
            fn event(
                _: &mut Self,
                _: &$mgr::$Mgr,
                _: $mgr::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        impl Dispatch<$offer::$Offer, Mimes> for W {
            fn event(
                _: &mut Self,
                _: &$offer::$Offer,
                ev: $offer::Event,
                data: &Mimes,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let $offer::Event::Offer { mime_type } = ev {
                    data.push(mime_type);
                }
            }
        }

        impl Dispatch<$dev::$Dev, ()> for W {
            fn event(
                w: &mut Self,
                dev: &$dev::$Dev,
                ev: $dev::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match ev {
                    $dev::Event::Selection { id: Some(offer) } => {
                        let mimes = offer.data::<Mimes>().map(Mimes::get).unwrap_or_default();
                        w.selection(&mimes, |mime, fd| offer.receive(mime.to_string(), fd));
                        offer.destroy();
                    }
                    $dev::Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
                    $dev::Event::Finished => dev.destroy(),
                    _ => {}
                }
            }

            event_created_child!(W, $dev::$Dev, [
                $dev::EVT_DATA_OFFER_OPCODE => ($offer::$Offer, Mimes::default()),
            ]);
        }
    };
}

family!(
    ext_mgr::ExtDataControlManagerV1,
    ext_dev::ExtDataControlDeviceV1,
    ext_offer::ExtDataControlOfferV1,
    ext_source::ExtDataControlSourceV1
);
family!(
    wlr_mgr::ZwlrDataControlManagerV1,
    wlr_dev::ZwlrDataControlDeviceV1,
    wlr_offer::ZwlrDataControlOfferV1,
    wlr_source::ZwlrDataControlSourceV1
);

#[cfg(test)]
mod tests {
    use super::*;

    fn v(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn offer_mime_choice() {
        let f = super::offer_mime_choice;
        assert_eq!(
            f(&v(&["STRING", "text/plain", "text/plain;charset=utf-8"])),
            Some("text/plain;charset=utf-8")
        );
        assert_eq!(f(&v(&["TEXT", "UTF8_STRING"])), Some("UTF8_STRING"));
        assert_eq!(f(&v(&["image/png", "STRING"])), Some("STRING"));
        assert_eq!(f(&v(&["image/png", "text/html"])), None);
        assert_eq!(f(&[]), None);
    }

    #[test]
    fn offer_choice_text_then_image() {
        let f = super::offer_choice;
        assert_eq!(f(&v(&["image/png"])), Some(Pick::Image("image/png")));
        // png preferred over the other image types, whatever the offer order
        assert_eq!(
            f(&v(&["image/bmp", "image/jpeg", "image/png", "text/html"])),
            Some(Pick::Image("image/png"))
        );
        assert_eq!(
            f(&v(&["image/gif", "image/webp"])),
            Some(Pick::Image("image/webp"))
        );
        // a picture of copied text (office apps): the text wins
        assert_eq!(
            f(&v(&["image/png", "text/plain;charset=utf-8"])),
            Some(Pick::Text("text/plain;charset=utf-8"))
        );
        assert_eq!(f(&v(&["image/x-unknown", "text/html"])), None);
        let files = v(&["text/plain", "text/uri-list", "image/png"]);
        assert_eq!(f(&files), Some(Pick::Files));
        assert_eq!(f(&[]), None);
    }

    #[test]
    fn image_read_is_capped() {
        assert_eq!(
            read_bytes_capped(&b"abc"[..], 3).as_deref(),
            Some(&b"abc"[..])
        );
        assert_eq!(read_bytes_capped(&b"abcd"[..], 3), None, "over the cap");
        assert_eq!(read_bytes_capped(&b""[..], 3), None, "empty");
        let mut counted = Counting(std::io::repeat(1), 0);
        assert_eq!(read_bytes_capped(&mut counted, 1000), None);
        assert_eq!(counted.1, 1001);
        let cfg = |m| ClipboardCfg {
            max_image_mb: m,
            ..Default::default()
        };
        assert_eq!(max_image_bytes(&cfg(None)), 10 << 20);
        assert_eq!(max_image_bytes(&cfg(Some(2))), 2 << 20);
        assert_eq!(max_image_bytes(&cfg(Some(0))), 10 << 20);
        assert_eq!(
            problems(&cfg(Some(101))),
            ["palette.toml: clipboard.max_image_mb: 1-100"]
        );
    }

    #[test]
    fn image_selection_recorded_from_a_socket() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("clipboard.json");
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(64u32.to_be_bytes());
        png.extend(32u32.to_be_bytes());
        png.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        std::io::Write::write_all(&mut theirs, &png).unwrap();
        drop(theirs);
        let r = Deadline {
            sock: ours,
            deadline: Instant::now() + IMAGE_DEADLINE,
        };
        let bytes = read_bytes_capped(r, 1 << 20).unwrap();
        record_image(&f, &bytes, "image/png", 200, 7);
        let e = &Store::load(&f).entries[0];
        let i = e.img.as_ref().unwrap();
        assert_eq!((i.w, i.h, i.mime.as_str()), (64, 32, "image/png"));
        assert!(palette_base::clipboard::store::blob_path(&f, i).exists());
    }

    #[test]
    fn secret_hint_skipped() {
        assert!(is_secret(&v(&["text/plain", "x-kde-passwordManagerHint"])));
        assert!(!is_secret(&v(&["text/plain", "UTF8_STRING"])));
    }

    #[test]
    fn read_stops_after_the_longest_text() {
        assert_eq!(
            read_capped(&b"hello"[..]).as_deref(),
            Some("hello"),
            "small"
        );
        let exact = vec![b'a'; MAX_TEXT];
        assert_eq!(read_capped(&exact[..]).map(|s| s.len()), Some(MAX_TEXT));
        // A source that never ends: the read stops after MAX_TEXT + 1 bytes and drops all.
        let endless = std::io::repeat(b'a');
        let mut counted = Counting(endless, 0);
        assert_eq!(read_capped(&mut counted), None);
        assert_eq!(counted.1, MAX_TEXT + 1);
        assert_eq!(read_capped(&[0xff, 0xfe][..]), None, "invalid UTF-8");
    }

    struct Counting<R>(R, usize);

    impl<R: Read> Read for Counting<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1 += n;
            Ok(n)
        }
    }

    #[test]
    fn read_times_out_on_a_silent_source() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let t = Instant::now();
        let r = Deadline {
            sock: ours,
            deadline: Instant::now() + Duration::from_millis(100),
        };
        assert_eq!(read_capped(r), None);
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn own_secret_copy_skipped() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("clipboard.json");
        skip_next("hunter2-own-secret");
        record(&f, "hunter2-own-secret", None, 200, 7);
        assert!(Store::load(&f).entries.is_empty());
        // The mark is used up: the same text copied later by someone else is kept.
        record(&f, "hunter2-own-secret", None, 200, 7);
        record(&f, "plain", None, 200, 7);
        let texts: Vec<String> = Store::load(&f)
            .entries
            .into_iter()
            .map(|e| e.text)
            .collect();
        assert_eq!(texts, ["plain", "hunter2-own-secret"]);
    }

    #[test]
    fn history_false_never_binds() {
        let off = ClipboardCfg {
            history: Some(false),
            ..Default::default()
        };
        assert!(!should_bind(&off));
        assert!(should_bind(&ClipboardCfg::default()));
        assert!(should_bind(&ClipboardCfg {
            history: Some(true),
            ..Default::default()
        }));
    }

    #[test]
    fn max_problems_and_limits() {
        let cfg = |max| ClipboardCfg {
            max,
            days: Some(3),
            ..Default::default()
        };
        assert_eq!(
            problems(&cfg(Some(0))),
            ["palette.toml: clipboard.max: 1-1000"]
        );
        assert_eq!(problems(&cfg(Some(1001))).len(), 1);
        assert!(problems(&cfg(Some(1000))).is_empty());
        assert!(problems(&cfg(None)).is_empty());
        assert_eq!(limits(&cfg(Some(5))), (5, 3));
        assert_eq!(limits(&cfg(Some(0))), (DEFAULT_MAX, 3));
        assert_eq!(
            limits(&ClipboardCfg::default()),
            (DEFAULT_MAX, DEFAULT_DAYS)
        );
    }
}
