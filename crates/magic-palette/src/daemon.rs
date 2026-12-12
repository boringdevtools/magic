//! Daemon: bind the socket (a live one = another daemon, exit 0), pick the shell, serve socket
//! commands on a thread (queue + shell wake), run the shell loop with [`App`] until `quit`.
//!
//! Owner: T1.7 (docs/plans/palette-3-plan.md).

use std::collections::VecDeque;
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Mutex};

use anyhow::{Result, bail};
use palette_core::paths::Paths;
use palette_core::settings::Settings;
use palette_core::sock::{self, Bound, Reply};

use crate::app::{App, AppConfig, Fx, Queue, Report};
use crate::shell::{self, Kind, NullShell, SHELL_ENV, Shell};

/// Effects until `palette_core::fx` (T1.9) lands: open, copy, notify; the rest report an error.
pub struct SpawnFx;

impl Fx for SpawnFx {
    fn run(
        &mut self,
        _mode: &str,
        effect: &palette_core::proto::Effect,
    ) -> Result<Option<serde_json::Value>, String> {
        use palette_core::proto::Effect as E;
        use std::io::Write;
        use std::process::{Command, Stdio};
        let spawn = |argv: &[&str], input: Option<&str>| -> Result<(), String> {
            let mut c = Command::new(argv[0]);
            c.args(&argv[1..])
                .stdin(if input.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let mut child = c.spawn().map_err(|e| format!("{}: {e}", argv[0]))?;
            if let (Some(i), Some(mut s)) = (input, child.stdin.take()) {
                s.write_all(i.as_bytes()).map_err(|e| e.to_string())?;
            }
            // Reaped by a detached thread; the daemon never waits on effects.
            std::thread::spawn(move || child.wait());
            Ok(())
        };
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        match effect {
            E::OpenUrl { url } => spawn(&[opener, url], None).map(|_| None),
            E::Copy { text, .. } => {
                let tries: &[&[&str]] = &[
                    &["wl-copy"],
                    &["xclip", "-selection", "clipboard"],
                    &["pbcopy"],
                ];
                tries
                    .iter()
                    .find_map(|a| spawn(a, Some(text)).ok())
                    .map(|_| None)
                    .ok_or_else(|| "no clipboard tool (wl-copy, xclip, pbcopy)".to_string())
            }
            E::Notify { title, body } => spawn(&["notify-send", title, body], None).map(|_| None),
            other => Err(format!("{} is not available yet", other.name())),
        }
    }
}

/// Options from argv.
pub struct Options {
    pub debug: bool,
}

fn settings(paths: &Paths) -> Settings {
    std::fs::read_to_string(paths.settings_file())
        .ok()
        .map(|t| {
            Settings::parse(&t).unwrap_or_else(|e| {
                eprintln!("magic-palette: palette.toml: {e:#} (using defaults)");
                Settings::new()
            })
        })
        .unwrap_or_default()
}

/// `magic-palette daemon`: exit code.
pub fn run(opts: Options) -> Result<i32> {
    let paths = Paths::from_env();
    let listener = match sock::bind(&paths.socket())? {
        Bound::AlreadyRunning => {
            eprintln!("magic-palette: a daemon already runs");
            return Ok(0);
        }
        Bound::Listener(l) => l,
    };
    let cfg = AppConfig {
        settings: settings(&paths),
        paths: paths.clone(),
        fx: Box::new(SpawnFx),
        plugins: true,
        exe: std::env::current_exe().ok(),
        debug: opts.debug,
    };
    let over = std::env::var(SHELL_ENV).ok();
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let mut sh: Box<dyn Shell> = match shell::choose(over.as_deref(), wayland, wayland) {
        Err(e) => bail!(e),
        Ok(Kind::Null) => Box::new(NullShell::default()),
        #[cfg(target_os = "linux")]
        Ok(Kind::Layer) => match shell::layer::LayerShell::connect() {
            Ok(l) => Box::new(l),
            Err(e) if over.is_none() => {
                // No `zwlr_layer_shell_v1` (GNOME): the winit window.
                if opts.debug {
                    eprintln!("magic-palette: layer shell: {e:#}; using winit");
                }
                winit()?
            }
            Err(e) => return Err(e),
        },
        Ok(_) => winit()?,
    };
    let result = serve(sh.as_mut(), listener, cfg);
    let _ = std::fs::remove_file(paths.socket());
    result.map(|_| 0)
}

fn winit() -> Result<Box<dyn Shell>> {
    // T1.6 owns the winit shell; until it lands only the layer shell runs.
    bail!("the winit shell is not available yet; run on a layer-shell compositor (Hyprland, sway)")
}

/// Socket thread + shell loop; returns what the app measured.
pub fn serve(shell: &mut dyn Shell, listener: UnixListener, cfg: AppConfig) -> Result<Report> {
    let queue: Queue = Arc::new(Mutex::new(VecDeque::new()));
    let waker = shell.waker();
    {
        let (queue, waker) = (queue.clone(), waker.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let _ = sock::handle(stream, |req| {
                    queue.lock().unwrap().push_back(req);
                    waker.wake();
                    Reply::Ok
                });
            }
        });
    }
    let mut app = App::new(cfg, waker, queue)?;
    let r = shell.run(&mut app);
    app.shutdown();
    r.map(|_| app.report.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{RecordFx, key};
    use crate::shell::{Handler, ShellEvent, Surface};
    use palette_core::paths::Env;
    use palette_core::proto::Effect;
    use palette_core::sock::Cmd;
    use std::time::Duration;

    fn paths(tmp: &tempfile::TempDir) -> Paths {
        let p = |s: &str| Some(tmp.path().join(s).to_string_lossy().into_owned());
        Paths::from(&Env {
            home: p("home"),
            config: p("config"),
            data: p("data"),
            state: p("state"),
            cache: p("cache"),
            runtime: p("run"),
            uid: 0,
        })
    }

    fn cfg(paths: &Paths, fx: RecordFx) -> AppConfig {
        AppConfig {
            paths: paths.clone(),
            settings: Settings::new(),
            fx: Box::new(fx),
            plugins: false,
            exe: None,
            debug: false,
        }
    }

    #[test]
    fn daemon_null_shell_over_the_socket() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(&tmp);
        let sockp = p.socket();
        let Bound::Listener(l) = sock::bind(&sockp).unwrap() else {
            panic!("bind");
        };
        // second bind: already running
        assert!(matches!(sock::bind(&sockp).unwrap(), Bound::AlreadyRunning));
        let p2 = p.clone();
        let t = std::thread::spawn(move || {
            let mut sh = NullShell::default();
            let rep = serve(&mut sh, l, cfg(&p2, RecordFx::default())).unwrap();
            (sh.frames.clone(), sh.visible(), rep)
        });
        let send = |c: Cmd| sock::send(&sockp, &c).unwrap();
        // cold toggle, hide, warm toggle
        assert_eq!(send(Cmd::Toggle), Reply::Ok);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(send(Cmd::Toggle), Reply::Ok);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(send(Cmd::Show), Reply::Ok);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(send(Cmd::Quit), Reply::Ok);
        let (frames, visible, rep) = t.join().unwrap();
        assert!(visible, "show after the second toggle");
        assert!(frames.iter().all(|f| *f == Surface::Palette));
        assert!(frames.len() >= 2, "{frames:?}");
        assert_eq!(rep.show_ms.len(), 2, "{rep:?}");
        eprintln!(
            "toggle → frame: cold {:?} / warm {:?} (local), {:?} ms (socket)",
            rep.show_local[0], rep.show_local[1], rep.show_ms
        );
        if !cfg!(debug_assertions) {
            assert!(rep.show_local[1] <= Duration::from_millis(30), "{rep:?}");
            assert!(rep.show_local[0] <= Duration::from_millis(150), "{rep:?}");
        }
    }

    fn app(p: &Paths, fx: RecordFx) -> (App, NullShell) {
        let sh = NullShell::default();
        let a = App::new(cfg(p, fx), sh.waker(), Queue::default()).unwrap();
        (a, sh)
    }

    fn show(a: &mut App, sh: &mut NullShell) {
        a.enqueue(Cmd::Show);
        a.event(sh, ShellEvent::Wake);
    }

    #[test]
    fn daemon_keys_to_document_and_effects() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(&tmp);
        let fx = RecordFx::default();
        let (mut a, mut sh) = app(&p, fx.clone());
        show(&mut a, &mut sh);
        assert!(sh.visible() && a.is_open());
        a.event(&mut sh, ShellEvent::Text(">k".into()));
        a.event(&mut sh, ShellEvent::Text("12*7".into()));
        // Modes may answer from a thread: the relay wakes the shell; here we pump by hand.
        let t = std::time::Instant::now();
        while !a.snapshot().rows.iter().any(|r| r.title == "84") {
            assert!(
                t.elapsed() < Duration::from_secs(5),
                "{:?}",
                a.snapshot().rows
            );
            std::thread::sleep(Duration::from_millis(5));
            a.event(&mut sh, ShellEvent::Wake);
        }
        assert_eq!(a.snapshot().prefix, "k");
        a.event(&mut sh, key("enter"));
        let done = fx.0.lock().unwrap().clone();
        assert_eq!(
            done,
            vec![(
                "convert".to_string(),
                Effect::Copy {
                    text: "84".into(),
                    keep: false
                }
            )]
        );
        assert!(!sh.visible() && !a.is_open(), "copy hides");
        // document stays resolved while hidden; the next show starts on the main search
        show(&mut a, &mut sh);
        assert_eq!(a.snapshot().prefix, "");
        // Esc at the top hides; Outside hides
        a.event(&mut sh, key("esc"));
        assert!(!sh.visible());
        show(&mut a, &mut sh);
        a.event(&mut sh, ShellEvent::Outside);
        assert!(!sh.visible() && !a.is_open());
    }

    #[test]
    fn daemon_frames_only_on_change() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(&tmp);
        let (mut a, mut sh) = app(&p, RecordFx::default());
        show(&mut a, &mut sh);
        let n = sh.frames.len();
        a.event(&mut sh, ShellEvent::Wake);
        assert_eq!(sh.frames.len(), n, "no change, no frame");
        a.event(&mut sh, ShellEvent::Text("x".into()));
        assert!(sh.frames.len() > n);
    }
}
