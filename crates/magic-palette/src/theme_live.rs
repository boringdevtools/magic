//! Theme glue for the daemon: `palette.toml` `theme` → [`Theme`] (problems on stderr), the system
//! dark/light probe for `theme = "auto"`, and the watcher that asks for a `reload` when
//! `palette.toml` or the colors of cospace change (or, with `auto`, when the system scheme flips). Owner: L2 theming.
//!
//! The watcher polls (mtime + length, 1 s; the scheme every 30 s and only with `auto`) only
//! while the palette is visible ([`Gate`]); a hidden daemon has no timer at all (0 wakeups),
//! and every show checks once at once. No inotify dependency, nothing on the shell thread.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use palette_core::settings::Settings;
use palette_core::sock::{Cmd, Request};
use palette_core::theme::{self, ThemeSetting};

use crate::app::Queue;
use crate::shell::Wake;
use crate::ui::theme::Theme;

/// Forces the scheme `auto` sees (`dark`/`light`); tests and the mock set it.
pub const SCHEME_ENV: &str = "MAGIC_PALETTE_COLOR_SCHEME";

fn output(argv: &[&str]) -> Option<String> {
    let out = Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `Some(true)` = the desktop prefers dark. See [`theme::scheme_from`] for the sources.
pub fn system_dark() -> Option<bool> {
    let env = std::env::var(SCHEME_ENV).ok();
    if let Some(d) = theme::scheme_from(env.as_deref(), None, None, None) {
        return Some(d);
    }
    let gs = if cfg!(target_os = "linux") {
        output(&[
            "gsettings",
            "get",
            "org.gnome.desktop.interface",
            "color-scheme",
        ])
    } else {
        None
    };
    let gtk = std::env::var("GTK_THEME").ok();
    let apple = if cfg!(target_os = "macos") {
        // Exits 1 in light mode (the key is unset): that is "light", not "unknown".
        Some(output(&["defaults", "read", "-g", "AppleInterfaceStyle"]).unwrap_or_default())
    } else {
        None
    };
    theme::scheme_from(None, gs.as_deref(), gtk.as_deref(), apple.as_deref())
}

/// What `cospace theme` writes: `$XDG_STATE_HOME/cospace/theme/colors.json`.
fn desktop_colors() -> PathBuf {
    let own = palette_core::paths::Paths::from_env().state;
    let state = own.ancestors().nth(2).unwrap_or(&own);
    state.join("cospace/theme/colors.json")
}

/// The theme for `setting`; problems go to stderr once per call.
pub fn resolve(setting: Option<&ThemeSetting>) -> Theme {
    let desktop = || theme::cospace_colors(&std::fs::read_to_string(desktop_colors()).ok()?);
    let (t, problems) = Theme::from_setting_in(setting, system_dark, desktop);
    for p in problems {
        eprintln!("magic-palette: palette.toml: {p}");
    }
    t
}

/// `palette.toml` from disk (missing = defaults; broken = `None`, keep what runs).
pub fn read_settings(path: &Path) -> Option<Settings> {
    match std::fs::read_to_string(path) {
        Err(_) => Some(Settings::new()),
        Ok(t) => match Settings::parse(&t) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("magic-palette: palette.toml: {e:#} (theme unchanged)");
                None
            }
        },
    }
}

type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// What the watcher decides on one tick (pure; tested).
pub fn should_reload(
    prev: (Stamp, Stamp),
    now: (Stamp, Stamp),
    scheme_was: Option<bool>,
    scheme: Option<bool>,
) -> bool {
    prev != now || scheme_was != scheme
}

/// Visibility switch for the watcher: it blocks (no timeout) while closed.
#[derive(Default)]
pub struct Gate {
    open: Mutex<bool>,
    cv: Condvar,
}

impl Gate {
    /// Open on show, close on hide; opening wakes the watcher for an immediate check.
    pub fn set(&self, open: bool) {
        let mut o = self.open.lock().unwrap();
        if *o != open {
            *o = open;
            self.cv.notify_all();
        }
    }

    /// Block until open, then up to `tick` more (or until closed/reopened). Returns at once
    /// with `true` when it had to wait for opening (the caller checks right away).
    fn wait(&self, tick: Duration) -> bool {
        let mut o = self.open.lock().unwrap();
        if !*o {
            while !*o {
                o = self.cv.wait(o).unwrap();
            }
            return true;
        }
        let _ = self.cv.wait_timeout(o, tick).unwrap();
        false
    }
}

/// Poll `path` while `gate` is open; on a change queue `reload` and wake the shell. Runs for
/// the daemon's life; the returned gate starts closed (hidden).
pub fn watch(path: PathBuf, queue: Queue, waker: Arc<dyn Wake>) -> Arc<Gate> {
    let gate = Arc::new(Gate::default());
    let g = gate.clone();
    std::thread::spawn(move || {
        let is_auto = |p: &Path| {
            read_settings(p)
                .and_then(|s| s.theme)
                .is_some_and(|t| t.is_auto())
        };
        // Watched whatever the theme is: a reload that changes nothing keeps the document.
        let colors = desktop_colors();
        let stamps = || (stamp(&path), stamp(&colors));
        let mut last = stamps();
        let mut auto = is_auto(&path);
        let mut scheme = if auto { system_dark() } else { None };
        let mut asked = Instant::now();
        loop {
            g.wait(Duration::from_secs(1));
            let now = stamps();
            let mut next_scheme = scheme;
            if now != last {
                auto = is_auto(&path);
                next_scheme = if auto { system_dark() } else { None };
                asked = Instant::now();
            } else if auto && asked.elapsed() >= Duration::from_secs(30) {
                next_scheme = system_dark();
                asked = Instant::now();
            }
            if should_reload(last, now, scheme, next_scheme) {
                last = now;
                scheme = next_scheme;
                queue.lock().unwrap().push_back(Request {
                    cmd: Cmd::Reload,
                    sent_at_ms: palette_core::sock::now_ms(),
                });
                waker.wake();
            }
        }
    });
    gate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_decision() {
        let t = SystemTime::UNIX_EPOCH;
        let one = Some((t, 1));
        let a = (one, one);
        assert!(!should_reload(a, a, None, None));
        assert!(should_reload(a, (Some((t, 2)), one), None, None));
        assert!(should_reload(a, (None, one), None, None), "file removed");
        assert!(should_reload(a, (one, None), None, None), "other colors");
        assert!(
            should_reload(a, a, Some(true), Some(false)),
            "scheme flipped"
        );
    }

    #[test]
    fn gate_blocks_while_closed() {
        let g = Arc::new(Gate::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let g2 = g.clone();
        std::thread::spawn(move || {
            let opened = g2.wait(Duration::from_millis(10));
            tx.send(opened).unwrap();
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "closed = blocked"
        );
        g.set(true);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(true));
        let t = Instant::now();
        assert!(!g.wait(Duration::from_millis(20)), "open = tick");
        assert!(t.elapsed() >= Duration::from_millis(15));
    }

    #[test]
    fn read_settings_missing_broken() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("palette.toml");
        assert_eq!(read_settings(&p), Some(Settings::new()));
        std::fs::write(&p, "theme = [").unwrap();
        assert_eq!(read_settings(&p), None);
        std::fs::write(&p, "theme = \"midnight\"").unwrap();
        let s = read_settings(&p).unwrap();
        assert_eq!(resolve(s.theme.as_ref()).name, "midnight");
    }
}
