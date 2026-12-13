//! Clipboard history writer (plan palette-7 F3, lane D): a thread with its own Wayland
//! connection binds `ext_data_control_manager_v1` (else `zwlr_data_control_manager_v1`) and
//! records every regular-clipboard text selection into `palette_base::clipboard::store`.
//!
//! Strictly event driven: the thread sits in `blocking_dispatch` (0 wakeups while idle). Each
//! `selection` event receives the text through a socket pair read on a short-lived worker
//! thread (2 s deadline, at most `MAX_TEXT + 1` bytes). Never sets a selection. Offers with
//! `x-kde-passwordManagerHint` and the daemon's own secret copies ([`skip_next`]) are skipped.
//! `[clipboard] history = false` = never connects.

use std::io::Read;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use palette_base::clipboard::store::{DEFAULT_DAYS, DEFAULT_MAX, MAX_TEXT, Store};
use palette_core::paths::Paths;
use palette_core::settings::{ClipboardCfg, Settings};
use smithay_client_toolkit::reexports::client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry, wl_seat},
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1 as ext_dev, ext_data_control_manager_v1 as ext_mgr,
    ext_data_control_offer_v1 as ext_offer,
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1 as wlr_dev, zwlr_data_control_manager_v1 as wlr_mgr,
    zwlr_data_control_offer_v1 as wlr_offer,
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
/// Longest a selection read may take.
const READ_DEADLINE: Duration = Duration::from_secs(2);

/// `history = false` = the watcher never connects or binds.
pub fn should_bind(cfg: &ClipboardCfg) -> bool {
    cfg.history != Some(false)
}

/// Settings problem lines (stderr, one each; a bad value falls back to the default).
pub fn problems(cfg: &ClipboardCfg) -> Vec<String> {
    match cfg.max {
        Some(m) if !(1..=1000).contains(&m) => {
            vec!["palette.toml: clipboard.max: 1-1000".to_string()]
        }
        _ => Vec::new(),
    }
}

/// `(max, days)` from the config, defaults for unset or invalid values.
pub fn limits(cfg: &ClipboardCfg) -> (usize, u32) {
    let max = cfg
        .max
        .filter(|m| (1..=1000).contains(m))
        .map_or(DEFAULT_MAX, |m| m as usize);
    (max, cfg.days.unwrap_or(DEFAULT_DAYS))
}

/// The MIME type to request from an offer, if it has text.
pub fn offer_mime_choice(mimes: &[String]) -> Option<&str> {
    TEXT_MIMES
        .iter()
        .find_map(|want| mimes.iter().find(|m| m.as_str() == *want))
        .map(String::as_str)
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

/// Serialises store updates of concurrent readers.
static WRITE: Mutex<()> = Mutex::new(());

/// Record `text` unless it is a skipped own secret copy.
fn record(path: &Path, text: &str, max: usize, days: u32) {
    if take_skip(text) {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let _g = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = Store::update(path, |s| s.add(text, now, max, days)) {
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
    if !should_bind(&cfg) {
        return;
    }
    let (max, days) = limits(&cfg);
    let file = paths.state.join("clipboard.json");
    let _ = std::thread::Builder::new()
        .name("clip-watch".into())
        .spawn(move || {
            if let Err(e) = run(file, max, days) {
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
}

impl W {
    /// A new regular selection: request text on a socket pair, read it on a worker thread.
    fn selection(&self, mimes: &[String], receive: impl FnOnce(&str, std::os::fd::BorrowedFd)) {
        if is_secret(mimes) {
            return;
        }
        let Some(mime) = offer_mime_choice(mimes) else {
            return;
        };
        let Ok((ours, theirs)) = UnixStream::pair() else {
            return;
        };
        receive(mime, theirs.as_fd());
        let _ = self.conn.flush();
        drop(theirs);
        let (file, max, days) = (self.file.clone(), self.max, self.days);
        let _ = std::thread::Builder::new()
            .name("clip-read".into())
            .spawn(move || {
                let r = Deadline {
                    sock: ours,
                    deadline: Instant::now() + READ_DEADLINE,
                };
                if let Some(text) = read_capped(r) {
                    record(&file, &text, max, days);
                }
            });
    }
}

fn run(file: PathBuf, max: usize, days: u32) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("Wayland: {e}"))?;
    let (globals, mut queue) =
        registry_queue_init::<W>(&conn).map_err(|e| format!("Wayland registry: {e}"))?;
    let qh: QueueHandle<W> = queue.handle();
    let seat: wl_seat::WlSeat = globals
        .bind(&qh, 1..=1, ())
        .map_err(|_| "no wl_seat".to_string())?;
    if let Ok(m) = globals.bind::<ext_mgr::ExtDataControlManagerV1, _, _>(&qh, 1..=1, ()) {
        m.get_data_device(&seat, &qh, ());
    } else if let Ok(m) = globals.bind::<wlr_mgr::ZwlrDataControlManagerV1, _, _>(&qh, 1..=2, ()) {
        m.get_data_device(&seat, &qh, ());
    } else {
        return Err("the compositor has no ext/wlr data-control".into());
    }
    let mut w = W {
        conn,
        file,
        max,
        days,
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
    ($mgr:ident :: $Mgr:ident, $dev:ident :: $Dev:ident, $offer:ident :: $Offer:ident) => {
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
    ext_offer::ExtDataControlOfferV1
);
family!(
    wlr_mgr::ZwlrDataControlManagerV1,
    wlr_dev::ZwlrDataControlDeviceV1,
    wlr_offer::ZwlrDataControlOfferV1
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
    fn secret_hint_skipped() {
        assert!(is_secret(&v(&["text/plain", "x-kde-passwordManagerHint"])));
        assert!(!is_secret(&v(&["text/plain", "UTF8_STRING"])));
    }

    #[test]
    fn read_stops_at_64k_plus_1() {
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
        record(&f, "hunter2-own-secret", 200, 7);
        assert!(Store::load(&f).entries.is_empty());
        // The mark is used up: the same text copied later by someone else is kept.
        record(&f, "hunter2-own-secret", 200, 7);
        record(&f, "plain", 200, 7);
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
