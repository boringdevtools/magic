//! Theme glue for the daemon: `palette.toml` `theme` → [`Theme`] (problems on stderr), the system
//! dark/light probe for `theme = "auto"`, and the watcher that asks for a `reload` when
//! `palette.toml` changes (or, with `auto`, when the system scheme flips). Owner: L2 theming.
//!
//! The watcher polls (mtime + length, 500 ms; the scheme every 5 s and only with `auto`): no
//! inotify dependency, and nothing runs on the shell thread, so toggle → frame is unaffected.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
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

/// The theme for `setting`; problems go to stderr once per call.
pub fn resolve(setting: Option<&ThemeSetting>) -> Theme {
    let (t, problems) = Theme::from_setting(setting, system_dark);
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
    prev: Stamp,
    now: Stamp,
    scheme_was: Option<bool>,
    scheme: Option<bool>,
) -> bool {
    prev != now || scheme_was != scheme
}

/// Poll `path`; on a change queue `reload` and wake the shell. Runs for the daemon's life.
pub fn watch(path: PathBuf, queue: Queue, waker: Arc<dyn Wake>) {
    std::thread::spawn(move || {
        let is_auto = |p: &Path| {
            read_settings(p)
                .and_then(|s| s.theme)
                .is_some_and(|t| t.is_auto())
        };
        let mut last = stamp(&path);
        let mut auto = is_auto(&path);
        let mut scheme = if auto { system_dark() } else { None };
        let mut asked = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let now = stamp(&path);
            let mut next_scheme = scheme;
            if now != last {
                auto = is_auto(&path);
                next_scheme = if auto { system_dark() } else { None };
                asked = Instant::now();
            } else if auto && asked.elapsed() >= Duration::from_secs(5) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_decision() {
        let t = SystemTime::UNIX_EPOCH;
        let a = Some((t, 1));
        assert!(!should_reload(a, a, None, None));
        assert!(should_reload(a, Some((t, 2)), None, None));
        assert!(should_reload(a, None, None, None), "file removed");
        assert!(
            should_reload(a, a, Some(true), Some(false)),
            "scheme flipped"
        );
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
