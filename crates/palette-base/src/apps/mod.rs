//! Built-in mode: apps (F1, `main`, no prefix): launch an installed application.
//!
//! `.desktop` files from `$XDG_DATA_HOME` and `$XDG_DATA_DIRS` (`applications/`, one level of
//! subdirectories) are scanned off-thread on the first query (cold ≈ 300 files: tens of ms, so
//! the first answer arrives late, later ones from the cache); every query re-stats the
//! directories and rescans only when a modification time changed. Desktop actions are item
//! actions, `Terminal=true` goes through `fx/term`, and the spawn order follows the session:
//! uwsm, `hyprctl dispatch exec`, `swaymsg exec`, `systemd-run --user --scope`, plain spawn.

pub mod desktop;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use palette_core::fx::{command_string, shell_quote};
use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, Item, ItemAction, ItemImage, PreviewFormat};

use desktop::{App, exec_argv};

/// How a launched program is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    Uwsm,
    Hypr,
    Sway,
    Systemd,
    Plain,
}

/// The session type from what is installed and running (`uwsm_active` = `uwsm check is-active`
/// succeeded; `hypr` / `sway` = their instance variables are set).
pub fn session(have: &dyn Fn(&str) -> bool, uwsm_active: bool, hypr: bool, sway: bool) -> Session {
    if have("uwsm") && uwsm_active {
        Session::Uwsm
    } else if hypr && have("hyprctl") {
        Session::Hypr
    } else if sway && have("swaymsg") {
        Session::Sway
    } else if have("systemd-run") {
        Session::Systemd
    } else {
        Session::Plain
    }
}

/// The argv that starts `argv` in `session`. Compositor `exec` takes one command string.
pub fn spawn_argv(session: Session, argv: &[String]) -> Vec<String> {
    let s = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    match session {
        Session::Uwsm => [s(&["uwsm", "app", "--"]), argv.to_vec()].concat(),
        Session::Hypr => vec![
            "hyprctl".into(),
            "dispatch".into(),
            "exec".into(),
            command_string_all(argv),
        ],
        Session::Sway => s(&["swaymsg", "exec", "--"])
            .into_iter()
            .chain([command_string_all(argv)])
            .collect(),
        Session::Systemd => [
            s(&["systemd-run", "--user", "--scope", "--quiet", "--"]),
            argv.to_vec(),
        ]
        .concat(),
        Session::Plain => argv.to_vec(),
    }
}

/// Always shell-quoted words (a single word is not shell text here).
fn command_string_all(argv: &[String]) -> String {
    argv.iter()
        .map(|a| shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ")
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

fn detect_session() -> Session {
    let uwsm = on_path("uwsm")
        && std::process::Command::new("uwsm")
            .args(["check", "is-active"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
    let set = |k| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    session(
        &|n| on_path(n),
        uwsm,
        set("HYPRLAND_INSTANCE_SIGNATURE"),
        set("SWAYSOCK"),
    )
}

/// The effect that launches `app` (or its desktop action `action`).
pub fn launch(app: &App, action: Option<usize>, session: Session) -> Result<Effect, String> {
    let exec = match action {
        Some(i) => &app.actions.get(i).ok_or("unknown action")?.exec,
        None => &app.exec,
    };
    let argv = exec_argv(exec);
    if argv.is_empty() {
        return Err(format!("{} has no command to run", app.name));
    }
    if app.terminal {
        return Ok(Effect::RunTerminal { argv });
    }
    Ok(Effect::RunBackground {
        argv: spawn_argv(session, &argv),
        notify: false,
    })
}

/// Application directories, highest priority first.
pub fn data_dirs(data_home: Option<&str>, data_dirs: Option<&str>, home: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    v.push(match data_home.filter(|s| !s.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => home.join(".local/share"),
    });
    let sys = data_dirs
        .filter(|s| !s.is_empty())
        .unwrap_or("/usr/local/share:/usr/share");
    v.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
    v.into_iter().map(|d| d.join("applications")).collect()
}

/// Every shown application below `dirs` (first directory wins per id), sorted by name, and the
/// modification time of each directory visited.
pub fn scan(
    dirs: &[PathBuf],
    desktops: &[String],
) -> (Vec<App>, Vec<(PathBuf, Option<SystemTime>)>) {
    let mut apps: Vec<App> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut stamps = Vec::new();
    for dir in dirs {
        let mut stack = vec![(dir.clone(), String::new())];
        while let Some((d, prefix)) = stack.pop() {
            stamps.push((d.clone(), mtime(&d)));
            let Ok(rd) = std::fs::read_dir(&d) else {
                continue;
            };
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let name = e.file_name().to_string_lossy().into_owned();
                let path = e.path();
                if path.is_dir() {
                    stack.push((path, format!("{prefix}{name}-")));
                } else if name.ends_with(".desktop") {
                    let id = format!("{prefix}{name}");
                    if seen.contains(&id) {
                        continue;
                    }
                    seen.push(id.clone());
                    if let Ok(text) = std::fs::read_to_string(&path)
                        && let Some(app) =
                            desktop::parse(&id, &path.to_string_lossy(), &text, desktops)
                    {
                        apps.push(app);
                    }
                }
            }
        }
    }
    apps.sort_by_cached_key(|a| a.name.to_lowercase());
    (apps, stamps)
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// The scanned list, rescanned only when a directory's mtime moved.
pub struct Cache {
    dirs: Vec<PathBuf>,
    desktops: Vec<String>,
    apps: Arc<Vec<App>>,
    stamps: Vec<(PathBuf, Option<SystemTime>)>,
    scanned: bool,
    /// Number of scans (tests).
    pub scans: usize,
}

impl Cache {
    pub fn new(dirs: Vec<PathBuf>, desktops: Vec<String>) -> Cache {
        Cache {
            dirs,
            desktops,
            apps: Arc::new(Vec::new()),
            stamps: Vec::new(),
            scanned: false,
            scans: 0,
        }
    }

    fn stale(&self) -> bool {
        !self.scanned || self.stamps.iter().any(|(p, t)| mtime(p) != *t)
    }

    /// Rescan when stale; the current list either way.
    pub fn get(&mut self) -> Arc<Vec<App>> {
        if self.stale() {
            let (apps, stamps) = scan(&self.dirs, &self.desktops);
            self.apps = Arc::new(apps);
            self.stamps = stamps;
            self.scanned = true;
            self.scans += 1;
        }
        self.apps.clone()
    }
}

fn item(a: &App) -> Item {
    Item {
        subtitle: (!a.comment.is_empty()).then(|| a.comment.clone()),
        icon: a.icon.clone(),
        image: a.icon.as_ref().map(|n| ItemImage {
            name: Some(n.clone()),
            path: None,
        }),
        preview: true,
        actions: a
            .actions
            .iter()
            .enumerate()
            .map(|(i, x)| ItemAction {
                id: format!("a{i}"),
                title: x.name.clone(),
                ..Default::default()
            })
            .collect(),
        ..Item::new(&a.id, &a.name)
    }
}

struct Apps {
    meta: ModeMeta,
    cache: Arc<Mutex<Cache>>,
}

/// Cold scan cost: ~300 `.desktop` files parse in < 30 ms (`perf_apps_cold_300`), which is why
/// the scan runs on a thread and the first answer may come after a short wait.
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    let var = |k| std::env::var(k).ok();
    let home = PathBuf::from(var("HOME").unwrap_or_default());
    let dirs = data_dirs(
        var("XDG_DATA_HOME").as_deref(),
        var("XDG_DATA_DIRS").as_deref(),
        &home,
    );
    let desktops = var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .map(String::from)
        .collect();
    Box::new(Apps::with_cache(ctx.meta, Cache::new(dirs, desktops)))
}

impl Apps {
    fn with_cache(meta: ModeMeta, cache: Cache) -> Apps {
        Apps {
            meta,
            cache: Arc::new(Mutex::new(cache)),
        }
    }

    fn find(&self, id: &str) -> Option<App> {
        let apps = self.cache.lock().ok()?.get();
        apps.iter().find(|a| a.id == id).cloned()
    }
}

impl Mode for Apps {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, _q: &Query, sink: Sink) {
        let cache = self.cache.clone();
        std::thread::spawn(move || {
            let apps = match cache.lock() {
                Ok(mut c) => c.get(),
                Err(_) => return sink.error("apps: scan failed"),
            };
            sink.items(apps.iter().map(item).collect());
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some(app) = a.item.as_deref().and_then(|i| self.find(i)) else {
            return sink.error("that application is gone; the list was refreshed");
        };
        let idx = a.action.strip_prefix('a').and_then(|n| n.parse().ok());
        match launch(&app, idx, detect_session()) {
            Ok(e) => {
                sink.effect(e);
                sink.done(None);
            }
            Err(e) => sink.error(e),
        }
    }

    fn preview(&mut self, id: &str, sink: Sink) {
        let Some(app) = self.find(id) else {
            return sink.done(None);
        };
        let mut kv = vec![("Exec".to_string(), command_string(&exec_argv(&app.exec)))];
        kv.push(("File".into(), app.path.clone()));
        if app.terminal {
            kv.push(("Terminal".into(), "yes".into()));
        }
        sink.preview(id, Some(app.name), PreviewFormat::Kv, "", kv);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(a: &[&str]) -> Vec<String> {
        a.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn spawn_argv_per_session() {
        let a = s(&["my app", "--x"]);
        assert_eq!(
            spawn_argv(Session::Uwsm, &a),
            s(&["uwsm", "app", "--", "my app", "--x"])
        );
        assert_eq!(
            spawn_argv(Session::Hypr, &a),
            s(&["hyprctl", "dispatch", "exec", "'my app' --x"])
        );
        assert_eq!(
            spawn_argv(Session::Sway, &a),
            s(&["swaymsg", "exec", "--", "'my app' --x"])
        );
        assert_eq!(
            spawn_argv(Session::Systemd, &a),
            s(&[
                "systemd-run",
                "--user",
                "--scope",
                "--quiet",
                "--",
                "my app",
                "--x"
            ])
        );
        assert_eq!(spawn_argv(Session::Plain, &a), a);
        let have = |names: &'static [&'static str]| move |n: &str| names.contains(&n);
        assert_eq!(
            session(&have(&["uwsm", "hyprctl"]), true, true, false),
            Session::Uwsm
        );
        assert_eq!(
            session(&have(&["uwsm", "hyprctl"]), false, true, false),
            Session::Hypr
        );
        assert_eq!(
            session(&have(&["swaymsg"]), false, false, true),
            Session::Sway
        );
        assert_eq!(
            session(&have(&["systemd-run"]), false, false, false),
            Session::Systemd
        );
        assert_eq!(session(&have(&[]), false, false, false), Session::Plain);
    }

    fn write(dir: &Path, name: &str, body: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), body).unwrap();
    }

    const FOO: &str = "[Desktop Entry]\nType=Application\nName=Foo\nExec=foo %U\nTerminal=true\n";

    #[test]
    fn rescan_only_on_mtime_change() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("applications");
        write(&dir, "foo.desktop", FOO);
        let mut c = Cache::new(vec![dir.clone()], vec![]);
        assert_eq!(c.get().len(), 1);
        c.get();
        c.get();
        assert_eq!(c.scans, 1);
        // a new file changes the directory's mtime (set it explicitly: coarse clocks)
        write(&dir, "bar.desktop", &FOO.replace("Foo", "Bar"));
        let f = std::fs::File::open(&dir).unwrap();
        f.set_modified(SystemTime::now() + std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(c.get().len(), 2);
        assert_eq!(c.scans, 2);
    }

    #[test]
    fn scan_first_dir_wins_and_subdirs() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        write(&a, "foo.desktop", FOO);
        write(&b, "foo.desktop", &FOO.replace("Foo", "Other"));
        write(&b.join("kde"), "x.desktop", &FOO.replace("Foo", "X"));
        let (apps, _) = scan(&[a, b], &[]);
        let ids: Vec<(&str, &str)> = apps
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str()))
            .collect();
        assert_eq!(ids, [("foo.desktop", "Foo"), ("kde-x.desktop", "X")]);
    }

    #[test]
    fn launch_terminal_and_gui() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "foo.desktop", FOO);
        let (apps, _) = scan(&[t.path().to_path_buf()], &[]);
        assert_eq!(
            launch(&apps[0], None, Session::Plain),
            Ok(Effect::RunTerminal { argv: s(&["foo"]) })
        );
        let gui = App {
            terminal: false,
            ..apps[0].clone()
        };
        assert_eq!(
            launch(&gui, None, Session::Systemd),
            Ok(Effect::RunBackground {
                argv: s(&["systemd-run", "--user", "--scope", "--quiet", "--", "foo"]),
                notify: false
            })
        );
    }

    #[test]
    fn data_dirs_order() {
        let d = data_dirs(None, Some("/a:/b"), Path::new("/h"));
        assert_eq!(
            d,
            [
                PathBuf::from("/h/.local/share/applications"),
                "/a/applications".into(),
                "/b/applications".into()
            ]
        );
    }

    #[test]
    fn apps_cold_cost_doc() {
        // The cost note is part of the contract (plan palette-7 F1): keep it on `new`.
        assert!(include_str!("mod.rs").contains("Cold scan cost"));
    }
}
