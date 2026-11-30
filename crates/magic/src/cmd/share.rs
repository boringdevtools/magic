//! `magic share`: share a desktop window or screen in the browser (MJPEG; read-only by
//! default, `--control` lets the browser drive mouse and keyboard).
//!
//! Capture -> JPEG frames -> [`mjpeg::Hub`] -> tiny HTTP server (`/stream` multipart MJPEG).
//! Input: viewer JS -> `POST /input` -> [`input::Inject`] (RemoteDesktop portal or xdotool).
//! Backends: Wayland xdg-desktop-portal + gst-launch-1.0 (feature `portal`), grim (wlroots),
//! X11/macOS/Windows via ffmpeg. State: `$XDG_RUNTIME_DIR/share-sessions`.

mod args;
mod capture;
mod input;
mod mjpeg;
#[cfg(all(target_os = "linux", feature = "portal"))]
mod portal;
mod server;
mod state;
mod wm;

use anyhow::{Context, Result, bail};
use args::{Action, Backend, Opts};
use std::net::{IpAddr, TcpListener, UdpSocket};
use std::sync::Arc;

pub fn run(args: Vec<String>) -> Result<()> {
    match args::parse(&args)? {
        Action::Help => println!("{}", args::USAGE),
        Action::List => list(),
        Action::Kill(id) => kill(&id)?,
        Action::Windows => {
            if let Some(wm) = wm::Wm::detect() {
                for c in wm.clients()? {
                    println!("{}", wm::list_line(&c));
                }
            } else if std::env::var_os("WAYLAND_DISPLAY").is_some()
                && std::env::var_os("DISPLAY").is_none()
            {
                eprintln!(
                    "window list: X11 or Hyprland only; plain `magic share` uses the portal picker"
                );
            } else {
                for w in capture::x11_windows()? {
                    println!("{:>10}  {}x{}  {}", w.id, w.w, w.h, w.title);
                }
            }
        }
        Action::Share(o) => share(o)?,
    }
    Ok(())
}

fn list() {
    let s = state::list(&state::dir(), alive);
    if s.is_empty() {
        println!("no shares running");
    }
    for s in s {
        println!("{:>7}  {}  {}", s.pid, s.url, s.source);
    }
}

fn kill(id: &str) -> Result<()> {
    let dir = state::dir();
    let all = state::list(&dir, alive);
    let targets: Vec<_> = if id == "all" {
        all
    } else {
        let pid: u32 = id.parse().context("--kill takes a pid or `all`")?;
        let t: Vec<_> = all.into_iter().filter(|s| s.pid == pid).collect();
        if t.is_empty() {
            bail!("no share with pid {pid} (see `magic share --list`)");
        }
        t
    };
    for s in targets {
        terminate(s.pid);
        state::remove(&dir, s.pid);
        println!("stopped {} ({})", s.pid, s.source);
    }
    Ok(())
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    use nix::{errno::Errno, sys::signal::kill, unistd::Pid};
    let Ok(p) = i32::try_from(pid) else {
        return false;
    };
    matches!(kill(Pid::from_raw(p), None), Ok(()) | Err(Errno::EPERM))
}

#[cfg(not(unix))]
fn alive(_pid: u32) -> bool {
    true
}

#[cfg(unix)]
fn terminate(pid: u32) {
    use nix::sys::signal::{Signal, kill};
    if let Ok(p) = i32::try_from(pid) {
        let _ = kill(nix::unistd::Pid::from_raw(p), Signal::SIGTERM);
    }
}

#[cfg(not(unix))]
fn terminate(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .status();
}

fn token() -> String {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut b = [0u8; 16];
        if std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut b))
            .is_ok()
        {
            return b.iter().map(|x| format!("{x:02x}")).collect();
        }
    }
    use std::hash::{BuildHasher, RandomState};
    let a = RandomState::new().hash_one(std::process::id());
    let b = RandomState::new().hash_one(std::time::SystemTime::now());
    format!("{a:016x}{b:016x}")
}

/// Host to print in the URL for a bind address.
fn url_host(bind: IpAddr) -> String {
    let ip = if bind.is_unspecified() {
        // Routing lookup only; no packet is sent.
        UdpSocket::bind("0.0.0.0:0")
            .and_then(|s| s.connect("192.0.2.1:9").map(|_| s))
            .and_then(|s| s.local_addr())
            .map(|a| a.ip())
            .unwrap_or(bind)
    } else {
        bind
    };
    match ip {
        IpAddr::V6(v6) => format!("[{v6}]"),
        IpAddr::V4(v4) => v4.to_string(),
    }
}

enum Plan {
    #[cfg(all(target_os = "linux", feature = "portal"))]
    Portal,
    Grim,
    GrimWindow(wm::Wm, String),
    /// args, source label, X11 capture region (w, h, x, y)
    Ffmpeg(Vec<String>, String, Option<(u32, u32, i32, i32)>),
}

fn resolve(o: &Opts) -> Result<Backend> {
    if o.backend != Backend::Auto {
        return Ok(o.backend);
    }
    Ok(if cfg!(target_os = "macos") {
        Backend::AvFoundation
    } else if cfg!(windows) {
        Backend::GdiGrab
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        if cfg!(feature = "portal") {
            Backend::Portal
        } else {
            Backend::Grim
        }
    } else if std::env::var_os("DISPLAY").is_some() {
        Backend::X11
    } else {
        bail!("no display found (WAYLAND_DISPLAY/DISPLAY unset); pick --backend")
    })
}

fn plan(o: &Opts, b: Backend) -> Result<Plan> {
    Ok(match b {
        Backend::Portal => {
            #[cfg(all(target_os = "linux", feature = "portal"))]
            {
                Plan::Portal
            }
            #[cfg(not(all(target_os = "linux", feature = "portal")))]
            bail!("portal backend not built (Linux + feature `portal`)")
        }
        Backend::Grim => match (&o.window, wm::Wm::detect()) {
            (Some(q), Some(wm)) => Plan::GrimWindow(wm, q.clone()),
            (Some(_), None) => bail!(
                "grim --window needs Hyprland or sway (HYPRLAND_INSTANCE_SIGNATURE / SWAYSOCK); \
                     use --backend portal for a window"
            ),
            (None, _) => Plan::Grim,
        },
        Backend::X11 => {
            let display = std::env::var("DISPLAY").unwrap_or_else(|_| ":0".into());
            match &o.window {
                Some(q) => {
                    let wins = capture::x11_windows()?;
                    let w = capture::pick_window(&wins, q)?;
                    let region = Some((w.w, w.h, w.x, w.y));
                    Plan::Ffmpeg(
                        capture::x11_args(&display, region, o.fps, o.quality),
                        format!("window: {}", w.title),
                        region,
                    )
                }
                None => Plan::Ffmpeg(
                    capture::x11_args(&display, None, o.fps, o.quality),
                    format!("screen {display}"),
                    None,
                ),
            }
        }
        Backend::GdiGrab => (
            capture::gdigrab_args(o.window.as_deref(), o.fps, o.quality),
            o.window
                .as_ref()
                .map_or("desktop".into(), |t| format!("window: {t}")),
        )
            .into_plan(),
        Backend::AvFoundation => {
            if o.window.is_some() {
                eprintln!("share: macOS backend captures screen 0; --window ignored");
            }
            (
                capture::avfoundation_args(o.fps, o.quality),
                "screen 0".into(),
            )
                .into_plan()
        }
        Backend::Auto => unreachable!("resolved"),
    })
}

trait IntoPlan {
    fn into_plan(self) -> Plan;
}
impl IntoPlan for (Vec<String>, String) {
    fn into_plan(self) -> Plan {
        Plan::Ffmpeg(self.0, self.1, None)
    }
}

fn share(o: Opts) -> Result<()> {
    let backend = resolve(&o)?;
    let plan = plan(&o, backend)?;

    // Portal picker first, so the URL is printed once something is selected.
    #[cfg(all(target_os = "linux", feature = "portal"))]
    let mut cast = match plan {
        Plan::Portal => {
            if o.window.is_some() {
                eprintln!("share: Wayland: choose the window in the portal picker");
            }
            eprintln!("share: waiting for the screen-share picker...");
            let c = portal::open(o.window.is_none(), !o.screen, o.control)?;
            Some(c)
        }
        _ => None,
    };

    let control: server::Control = if o.control {
        #[cfg(all(target_os = "linux", feature = "portal"))]
        let portal_input = cast.as_mut().and_then(|c| c.input.take());
        #[cfg(not(all(target_os = "linux", feature = "portal")))]
        let portal_input: Option<input::Xdo> = None;
        let inj: Box<dyn input::Inject> = match (&plan, portal_input) {
            (_, Some(i)) => Box::new(i),
            (Plan::Ffmpeg(_, _, region), None) if backend == Backend::X11 => {
                Box::new(input::Xdo::new(*region)?)
            }
            _ => bail!(
                "--control is not supported with the {backend:?} backend \
                 (use Wayland with --backend portal, or X11)"
            ),
        };
        Some(Arc::new(std::sync::Mutex::new(inj)))
    } else {
        None
    };

    let bind: IpAddr = o.bind.parse().context("--bind: not an IP address")?;
    let listener =
        TcpListener::bind((bind, o.port)).with_context(|| format!("bind {}:{}", o.bind, o.port))?;
    let port = listener.local_addr()?.port();
    if !bind.is_loopback() {
        if o.control {
            eprintln!(
                "share: WARNING!!! bound to {bind} with --control: anyone on the network with \
                 the URL (key) can CONTROL this desktop (mouse + keyboard), over plain HTTP"
            );
        } else {
            eprintln!(
                "share: WARNING bound to {bind}: anyone on the network with the URL (key) can watch"
            );
        }
    }
    let key = token();
    let url = format!("http://{}:{port}/?k={key}", url_host(bind));

    let source = match &plan {
        #[cfg(all(target_os = "linux", feature = "portal"))]
        Plan::Portal => match cast.as_ref().and_then(|c| c.size) {
            Some((w, h)) => format!("portal {w}x{h}"),
            None => "portal".into(),
        },
        Plan::Grim => "screen (grim)".into(),
        Plan::GrimWindow(_, q) => format!("window: {q} (grim)"),
        Plan::Ffmpeg(_, s, _) => s.clone(),
    };

    let hub = Arc::new(mjpeg::Hub::default());
    {
        let (hub, title, key) = (hub.clone(), source.clone(), key.clone());
        std::thread::spawn(move || server::serve(listener, hub, title, key, control));
    }

    let dir = state::dir();
    let pid = std::process::id();
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    state::write(
        &dir,
        &state::Session {
            pid,
            url: url.clone(),
            source: if o.control {
                format!("{source} [control]")
            } else {
                source.clone()
            },
            started,
        },
    )?;
    println!("{url}");
    eprintln!(
        "share: {source} ({}, {} fps); Ctrl-C or `magic share --kill {pid}` to stop",
        if o.control {
            "INTERACTIVE"
        } else {
            "read-only"
        },
        o.fps
    );
    if o.open {
        open_browser(&url);
    }

    let res = match plan {
        #[cfg(all(target_os = "linux", feature = "portal"))]
        Plan::Portal => {
            let c = cast.as_ref().context("portal session")?;
            let caps = std::env::var("MAGIC_SHARE_GST_CAPS").unwrap_or_default();
            capture::pump_child(
                "gst-launch-1.0",
                &capture::gst_args(c.raw_fd(), c.node, o.fps, o.quality, &caps, o.debug),
                &hub,
                c.size
                    .map(|(w, h)| u64::try_from(i64::from(w) * i64::from(h)).unwrap_or(0)),
                o.debug,
            )
        }
        Plan::Grim => capture::pump_grim(None, o.fps, o.quality, &hub),
        Plan::GrimWindow(wm, q) => {
            capture::pump_grim(Some(wm::Follower::new(wm, &q)?), o.fps, o.quality, &hub)
        }
        Plan::Ffmpeg(a, _, _) => capture::pump_child("ffmpeg", &a, &hub, None, o.debug),
    };
    hub.close();
    state::remove(&dir, pid);
    res
}

fn open_browser(url: &str) {
    let (prog, pre): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(windows) {
        ("cmd", &["/C", "start", ""])
    } else {
        ("xdg-open", &[])
    };
    let _ = std::process::Command::new(prog)
        .args(pre)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_differ() {
        let (a, b) = (token(), token());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }

    #[test]
    fn hosts() {
        assert_eq!(url_host("127.0.0.1".parse().unwrap()), "127.0.0.1");
        assert_eq!(url_host("::1".parse().unwrap()), "[::1]");
    }

    #[test]
    fn explicit_backend_kept() {
        let o = Opts {
            backend: Backend::Grim,
            ..Opts::default()
        };
        assert_eq!(resolve(&o).unwrap(), Backend::Grim);
        let o = Opts {
            backend: Backend::Grim,
            window: Some("x".into()),
            ..Opts::default()
        };
        assert!(plan(&o, Backend::Grim).is_err());
    }

    #[test]
    fn control_unsupported_backend() {
        let o = Opts {
            backend: Backend::GdiGrab,
            control: true,
            ..Opts::default()
        };
        let e = share(o).unwrap_err().to_string();
        assert!(e.contains("--control is not supported"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn self_is_alive() {
        assert!(alive(std::process::id()));
        assert!(!alive(u32::MAX));
    }
}
