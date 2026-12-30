//! Daemon: bind the socket (a live one = another daemon, exit 0), pick the shell, serve socket
//! commands on a thread (queue + shell wake), run the shell loop with [`App`] until `quit`.
//!
//! Owner: T1.7 (docs/plans/palette-3-plan.md).

use std::collections::VecDeque;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Result, bail};
use palette_core::paths::Paths;
use palette_core::settings::Settings;
use palette_core::sock::{self, Bound, Cmd, Reply};

use crate::app::{App, AppConfig, Fx, Queue, Report, Waits, load_edit_file};
use crate::shell::{self, Kind, NullShell, SHELL_ENV, Shell, Wake};

/// Effects through `palette_core::fx`. `run_background` runs on its own thread (the shell thread
/// never waits on a command); with a `rid` the app answers `{code, last_stderr}` from that thread.
/// `secret_set`: built-in modes bring the value from their own masked prompt step; plugins need
/// `permissions.secrets` and the host masked prompt (not wired yet).
pub struct CoreFx {
    /// `palette.toml` `terminal`.
    pub terminal: Option<String>,
    /// `[input] paste_key`.
    pub paste_key: palette_core::fx::type_text::PasteKey,
    pub secrets: Option<Box<dyn palette_core::fx::secret::SecretStore>>,
    /// Installed plugin name -> its `permissions.secrets`.
    pub grants: std::collections::HashMap<String, Vec<String>>,
}

/// `permissions.secrets` of every installed plugin that loads.
fn secret_grants(paths: &Paths) -> std::collections::HashMap<String, Vec<String>> {
    use palette_core::host::registry;
    registry::installed(paths)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| {
            let m = registry::load_manifest(&i.dir).ok()?;
            Some((i.name, m.permissions.secrets))
        })
        .collect()
}

impl Fx for CoreFx {
    fn answers_background(&self) -> bool {
        true
    }

    fn run(
        &mut self,
        mode: &str,
        effect: &palette_core::proto::Effect,
    ) -> Result<Option<serde_json::Value>, String> {
        use palette_core::fx::{bg, clip, notify, open, save, secret, term};
        use palette_core::proto::Effect as E;
        let plugin = mode.split('.').next().unwrap_or(mode);
        match effect {
            E::OpenUrl { url } => open::open_url(url).map(|_| None),
            E::Copy { text, secret, .. } => {
                #[cfg(target_os = "linux")]
                if *secret {
                    crate::shell::clip_watch::skip_next(text);
                }
                let copy = if *secret {
                    clip::copy_secret
                } else {
                    clip::copy
                };
                copy(text).map(|_| None)
            }
            E::Notify { title, body } => {
                notify::notify(title, body);
                Ok(None)
            }
            E::RunTerminal { argv } => {
                term::run_terminal(argv, self.terminal.as_deref()).map(|_| None)
            }
            E::RunBackground { argv, .. } if crate::mock::active() => {
                // `--mock`: sample commands (scp, docker prune…) must not run for real.
                crate::mock::log_effect("run_background", argv);
                notify::notify("Mock: not run", &argv.join(" "));
                Ok(None)
            }
            E::RunBackground { argv, notify } => {
                let (argv, n) = (argv.clone(), *notify);
                std::thread::spawn(move || bg::run_background(&argv, n));
                Ok(None)
            }
            E::SecretGet { name } => {
                let store = self.secrets.as_deref().ok_or("no OS keyring")?;
                secret::secret_get(store, plugin, name).map(|v| v.map(serde_json::Value::String))
            }
            E::SecretSet { name, value, .. } => {
                let store = self.secrets.as_deref().ok_or("no OS keyring")?;
                let granted = self.grants.get(plugin).map_or(&[][..], Vec::as_slice);
                secret::secret_set_for(store, mode, name, value.as_deref(), granted)
                    .map(|_| Some(serde_json::Value::Bool(true)))
            }
            E::SaveAs { suggested, text } => save::save_as(suggested, text)
                .map(|p| Some(serde_json::Value::String(p.display().to_string()))),
            E::TypeText { text, how } => {
                #[cfg(target_os = "linux")]
                if palette_core::fx::type_text::will_copy(
                    *how,
                    text,
                    palette_core::fx::type_text::detect(),
                    self.paste_key,
                ) {
                    crate::shell::clip_watch::skip_next(text);
                }
                palette_core::fx::type_text::run(*how, text, self.paste_key).map(Some)
            }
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
    let settings = settings(&paths);
    let fx = CoreFx {
        terminal: settings.terminal.clone(),
        paste_key: palette_core::fx::type_text::PasteKey::parse(
            settings.input.paste_key.as_deref(),
        )
        .unwrap_or_default(),
        // `--mock`: never the OS keyring (in-memory store).
        secrets: if crate::mock::active() {
            Some(Box::new(palette_core::fx::secret::MemStore::default()))
        } else {
            palette_core::fx::secret::os_store()
        },
        grants: secret_grants(&paths),
    };
    let cfg = AppConfig {
        settings,
        paths: paths.clone(),
        fx: Box::new(fx),
        plugins: true,
        exe: std::env::current_exe().ok(),
        debug: opts.debug,
    };
    let over = std::env::var(SHELL_ENV).ok();
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    #[cfg(target_os = "linux")]
    let mut layer_stats = None;
    let mut sh: Box<dyn Shell> = match shell::choose(over.as_deref(), wayland, wayland) {
        Err(e) => bail!(e),
        Ok(Kind::Null) => Box::new(NullShell::default()),
        #[cfg(target_os = "linux")]
        Ok(Kind::Layer) => match shell::layer::LayerShell::connect() {
            Ok(l) => {
                layer_stats = Some(l.stats());
                Box::new(l)
            }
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
    #[cfg(target_os = "linux")]
    if opts.debug
        && let Some(st) = layer_stats
        && let Ok(st) = st.lock()
    {
        eprintln!("magic-palette: {}", editor_timings(&st));
    }
    let _ = std::fs::remove_file(paths.socket());
    result.map(|_| 0)
}

fn winit() -> Result<Box<dyn Shell>> {
    Ok(Box::new(shell::winit::WinitShell::new(false)?))
}

/// Queue one socket request for the shell thread. `edit`: the file is checked here so the
/// client gets the reason (too large, not UTF-8); with `wait` the reply comes when the editor
/// window of that file closes.
fn request(
    req: sock::Request,
    queue: &Queue,
    waker: &dyn Wake,
    waits: &Waits,
    inflight: &AtomicUsize,
) -> Reply {
    let mut rx = None;
    if let Cmd::Edit { path, wait, .. } = &req.cmd {
        let p = std::path::PathBuf::from(path);
        if let Err(e) = load_edit_file(&p) {
            return Reply::Err(e);
        }
        if *wait {
            let (tx, r) = std::sync::mpsc::channel();
            waits
                .lock()
                .unwrap()
                .entry((p, req.sent_at_ms))
                .or_default()
                .push(tx);
            rx = Some(r);
        }
    }
    queue.lock().unwrap().push_back(req);
    waker.wake();
    match rx {
        // Not counted while it waits for the window: the shell may quit meanwhile.
        Some(rx) => {
            inflight.fetch_sub(1, Ordering::SeqCst);
            let r = rx
                .recv()
                .unwrap_or_else(|_| Reply::Err("the palette daemon quit".into()));
            inflight.fetch_add(1, Ordering::SeqCst);
            r
        }
        None => Reply::Ok,
    }
}

/// After the shell loop: let connection threads write their replies (`quit` itself, a request
/// queued just before it) before the process exits; at most 1 s.
fn drain(inflight: &AtomicUsize) {
    let t = std::time::Instant::now();
    while inflight.load(Ordering::SeqCst) > 0 && t.elapsed() < std::time::Duration::from_secs(1) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// `daemon --debug` exit line: editor open → frame and key → paint (p50/p95/max, ms).
#[cfg(target_os = "linux")]
fn editor_timings(st: &shell::layer::Stats) -> String {
    let q = |v: &[std::time::Duration]| {
        let mut ms: Vec<f64> = v.iter().map(|d| d.as_secs_f64() * 1e3).collect();
        ms.sort_by(f64::total_cmp);
        let at = |p: f64| ms[((ms.len() - 1) as f64 * p).round() as usize];
        if ms.is_empty() {
            "n=0".to_string()
        } else {
            format!(
                "n={} p50={:.1} p95={:.1} max={:.1}",
                ms.len(),
                at(0.5),
                at(0.95),
                at(1.0)
            )
        }
    };
    format!(
        "editor timings: open→frame {} | key→paint {}",
        q(&st.top_open_to_frame),
        q(&st.top_key_to_paint)
    )
}

/// Socket thread + shell loop; returns what the app measured.
pub fn serve(shell: &mut dyn Shell, listener: UnixListener, cfg: AppConfig) -> Result<Report> {
    let queue: Queue = Arc::new(Mutex::new(VecDeque::new()));
    let waits = Waits::default();
    let waker = shell.waker();
    let inflight = Arc::new(AtomicUsize::new(0));
    {
        let (queue, waker, waits) = (queue.clone(), waker.clone(), waits.clone());
        let inflight = inflight.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                // One thread per connection: `edit --wait` holds its connection until the
                // window closes.
                let (queue, waker, waits) = (queue.clone(), waker.clone(), waits.clone());
                let inflight = inflight.clone();
                inflight.fetch_add(1, Ordering::SeqCst);
                std::thread::spawn(move || {
                    let _ = sock::handle(stream, |req| {
                        request(req, &queue, &*waker, &waits, &inflight)
                    });
                    inflight.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
    }
    let debug = cfg.debug;
    let gate = crate::theme_live::watch(cfg.paths.settings_file(), queue.clone(), waker.clone());
    let mut app = App::new(cfg, waker, queue)?;
    app.set_waits(waits);
    app.set_theme_gate(gate);
    app.prewarm();
    if debug {
        eprintln!("magic-palette: ready");
    }
    let r = shell.run(&mut app);
    app.shutdown();
    let report = app.report.clone();
    // Dropping the app drops `waits`: `edit --wait` clients get "the palette daemon quit".
    drop(app);
    drain(&inflight);
    r.map(|_| report)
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

    #[test]
    fn daemon_drain_waits_for_replies_in_flight() {
        let n = Arc::new(AtomicUsize::new(1));
        let n2 = n.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            n2.fetch_sub(1, Ordering::SeqCst);
        });
        let t = std::time::Instant::now();
        drain(&n);
        assert!(
            t.elapsed() >= Duration::from_millis(50),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(n.load(Ordering::SeqCst), 0);
        // capped: a stuck connection does not hold the exit
        let stuck = AtomicUsize::new(1);
        let t = std::time::Instant::now();
        drain(&stuck);
        assert!(t.elapsed() < Duration::from_secs(2));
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
        // The action answers from the mode's thread too ("Convert · 84…" while in flight).
        let t = std::time::Instant::now();
        while fx.0.lock().unwrap().is_empty() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
            a.event(&mut sh, ShellEvent::Wake);
        }
        let done = fx.0.lock().unwrap().clone();
        assert_eq!(
            done,
            vec![(
                "convert".to_string(),
                Effect::Copy {
                    text: "84".into(),
                    keep: false,
                    secret: false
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

    /// One request line, reply read without a timeout (as `magic palette edit --wait` does).
    fn send_line(sockp: &std::path::Path, cmd: &Cmd) -> Reply {
        use std::io::{BufRead, BufReader, Write};
        let mut s = std::os::unix::net::UnixStream::connect(sockp).unwrap();
        s.write_all(cmd.line(sock::now_ms()).as_bytes()).unwrap();
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).unwrap();
        Reply::parse(&line)
    }

    #[test]
    fn daemon_edit_file_wait_and_refusal() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(&tmp);
        let sockp = p.socket();
        let Bound::Listener(l) = sock::bind(&sockp).unwrap() else {
            panic!("bind");
        };
        let p2 = p.clone();
        let t = std::thread::spawn(move || {
            let mut sh = NullShell::default();
            serve(&mut sh, l, cfg(&p2, RecordFx::default())).unwrap();
            sh.toplevel().cloned()
        });
        let edit = |f: &std::path::Path, wait: bool| Cmd::Edit {
            path: f.display().to_string(),
            title: None,
            wait,
        };
        let bin = tmp.path().join("bin");
        std::fs::write(&bin, [0xff, 0x00]).unwrap();
        match send_line(&sockp, &edit(&bin, true)) {
            Reply::Err(e) => assert!(e.contains("not UTF-8"), "{e}"),
            r => panic!("{r:?}"),
        }
        // `--wait` blocks until that window closes: here another `edit` replaces it.
        let a = tmp.path().join("a.txt");
        let (sp, ap) = (sockp.clone(), a.clone());
        let waiter = std::thread::spawn(move || send_line(&sp, &edit(&ap, true)));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!waiter.is_finished(), "edit --wait returned early");
        let b = tmp.path().join("b.txt");
        assert_eq!(send_line(&sockp, &edit(&b, false)), Reply::Ok);
        assert_eq!(waiter.join().unwrap(), Reply::Ok);
        assert_eq!(sock::send(&sockp, &Cmd::Quit).unwrap(), Reply::Ok);
        let top = t.join().unwrap().expect("b.txt still open");
        assert_eq!(top.title, "b.txt");
    }
}
