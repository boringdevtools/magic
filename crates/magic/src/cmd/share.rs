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
mod picker;
#[cfg(all(target_os = "linux", feature = "portal"))]
mod portal;
mod server;
mod state;
pub(crate) mod wlinput;
pub use magic_sys::wm;

use anyhow::{Context, Result, anyhow, bail};
use args::{Action, Backend, Opts};
use std::io::IsTerminal;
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
                for m in wm.monitors()? {
                    println!("{}", wm::monitor_line(&m));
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
        Action::Share(o) => {
            if let Some(o) = pick_target(o)? {
                share(o)?;
            }
        }
    }
    Ok(())
}

/// Run the picker when it applies; `None` = cancelled.
fn pick_target(mut o: Opts) -> Result<Option<Opts>> {
    let tty = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    if !picker::should_pick(&o, tty, tty) {
        return Ok(Some(o));
    }
    let Some(wm) = wm::Wm::detect() else {
        if o.pick {
            bail!("--pick needs Hyprland or sway (HYPRLAND_INSTANCE_SIGNATURE / SWAYSOCK)");
        }
        return Ok(Some(o));
    };
    let portal = cfg!(all(target_os = "linux", feature = "portal"))
        && std::env::var_os("WAYLAND_DISPLAY").is_some();
    let listed = wm.clients().and_then(|c| Ok((c, wm.monitors()?)));
    let (clients, monitors) = match listed {
        Ok(l) => l,
        Err(e) if o.pick => return Err(e.into()),
        Err(e) => {
            eprintln!("share: picker unavailable ({e}); using the default target");
            return Ok(Some(o));
        }
    };
    let items = picker::build_items(clients, monitors, portal);
    let st = picker::State::new(
        items,
        o.control,
        wlinput::detect_tools(wm).err(),
        (!portal).then(|| "portal not available".to_string()),
    );
    Ok(picker::run(st)?.map(|(item, control)| {
        picker::apply(&item, control, &mut o);
        o
    }))
}

/// Injector for grim targets on Hyprland/sway; `None` when the plan is not a grim one.
fn grim_injector(
    plan: &Plan,
    follower: Option<&wm::Follower>,
    debug: bool,
) -> Result<Option<Box<dyn input::Inject>>> {
    let (wm, area) = match plan {
        Plan::GrimWindow(wm, _, _) => (
            Some(*wm),
            wlinput::Area::Window(follower.map(|f| f.id().to_string()).unwrap_or_default()),
        ),
        Plan::GrimOutput(n) => (wm::Wm::detect(), wlinput::Area::Monitor(n.clone())),
        Plan::Grim => (wm::Wm::detect(), wlinput::Area::All),
        _ => return Ok(None),
    };
    let Some(wm) = wm else {
        return Ok(None);
    };
    let tools = wlinput::detect_tools(wm).map_err(|r| anyhow!("--control with grim: {r}"))?;
    Ok(Some(Box::new(wlinput::WlInput::new(tools, area, debug))))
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
    GrimOutput(String),
    /// compositor, title query, exact client id (picker)
    GrimWindow(wm::Wm, String, Option<String>),
    /// args, source label, X11 capture region (w, h, x, y)
    Ffmpeg(Vec<String>, String, Option<(u32, u32, i32, i32)>),
}

fn resolve(o: &Opts) -> Result<Backend> {
    if o.output.is_some() {
        return match o.backend {
            Backend::Auto | Backend::Grim => Ok(Backend::Grim),
            b => bail!("--output uses grim (Wayland); it cannot be combined with --backend {b:?}"),
        };
    }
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
        Backend::Grim => match (&o.window, &o.output, wm::Wm::detect()) {
            (Some(q), _, Some(wm)) => Plan::GrimWindow(wm, q.clone(), o.target_id.clone()),
            (Some(_), _, None) => bail!(
                "grim --window needs Hyprland or sway (HYPRLAND_INSTANCE_SIGNATURE / SWAYSOCK); \
                     use --backend portal for a window"
            ),
            (None, Some(n), _) => Plan::GrimOutput(n.clone()),
            (None, None, _) => Plan::Grim,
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

/// Auto picked the portal and it failed for a reason other than a cancel, on a compositor
/// where grim works: capture with grim instead.
#[cfg(all(target_os = "linux", feature = "portal"))]
fn fallback(requested: Backend, f: portal::Failure, wm: Option<wm::Wm>, have_grim: bool) -> bool {
    requested == Backend::Auto && f == portal::Failure::Unavailable && wm.is_some() && have_grim
}

#[cfg(all(target_os = "linux", feature = "portal"))]
fn portal_error(e: anyhow::Error, f: portal::Failure) -> anyhow::Error {
    let hint = match f {
        portal::Failure::Cancelled => "no picker window? run magic doctor",
        portal::Failure::Unavailable => "run magic doctor",
    };
    e.context(hint)
}

fn share(o: Opts) -> Result<()> {
    let backend = resolve(&o)?;
    #[allow(unused_mut)]
    let mut plan = plan(&o, backend)?;

    // Portal picker first, so the URL is printed once something is selected.
    #[cfg(all(target_os = "linux", feature = "portal"))]
    let mut cast = match plan {
        Plan::Portal => {
            if o.window.is_some() {
                eprintln!("share: Wayland: choose the window in the portal picker");
            }
            eprintln!("share: waiting for the screen-share picker...");
            match portal::open(o.window.is_none(), !o.screen, o.control) {
                Ok(c) => Some(c),
                Err(e) => {
                    let f = portal::failure_of(&e);
                    let have_grim = super::doctor::have_bin("grim");
                    if !fallback(o.backend, f, wm::Wm::detect(), have_grim) {
                        return Err(portal_error(e, f));
                    }
                    eprintln!(
                        "share: portal unavailable ({}); using grim. Details: magic doctor",
                        super::doctor::first_portal_warn().unwrap_or_else(|| format!("{e:#}"))
                    );
                    plan = match self::plan(&o, Backend::Grim) {
                        Ok(p) => p,
                        Err(g) => return Err(e.context(format!("grim fallback failed too: {g:#}"))),
                    };
                    None
                }
            }
        }
        _ => None,
    };

    let mut follower = match &plan {
        Plan::GrimWindow(wm, _, Some(id)) => Some(wm::Follower::by_id(*wm, id)?),
        Plan::GrimWindow(wm, q, None) => Some(wm::Follower::new(*wm, q)?),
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
            _ => match grim_injector(&plan, follower.as_ref(), o.debug)? {
                Some(i) => i,
                None => bail!(
                    "--control is not supported with the {backend:?} backend \
                     (use Wayland with --backend portal, or X11; grim needs Hyprland or sway)"
                ),
            },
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
        Plan::GrimOutput(n) => format!("monitor: {n} (grim)"),
        Plan::GrimWindow(_, q, _) => format!("window: {q} (grim)"),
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
        Plan::Grim => capture::pump_grim(None, None, o.fps, o.quality, &hub),
        Plan::GrimOutput(n) => capture::pump_grim(None, Some(&n), o.fps, o.quality, &hub),
        Plan::GrimWindow(..) => capture::pump_grim(follower.take(), None, o.fps, o.quality, &hub),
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

    #[cfg(all(target_os = "linux", feature = "portal"))]
    #[test]
    fn fallback_table() {
        use portal::Failure::{Cancelled, Unavailable};
        let h = Some(wm::Wm::Hypr);
        assert!(fallback(Backend::Auto, Unavailable, h, true));
        assert!(!fallback(Backend::Portal, Unavailable, h, true));
        assert!(!fallback(Backend::Auto, Cancelled, h, true));
        assert!(!fallback(Backend::Auto, Unavailable, None, true));
        assert!(!fallback(Backend::Auto, Unavailable, h, false));
    }

    #[test]
    fn wm_reexport_compiles() {
        let w: crate::cmd::share::wm::Wm = crate::cmd::share::wm::Wm::Sway;
        let t = crate::cmd::share::wlinput::tools_reason(
            w,
            |_| true,
            &crate::cmd::share::wlinput::YdotoolSocket::NotUsable { tried: vec![] },
        );
        assert!(t.is_ok());
    }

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
    fn output_implies_grim() {
        let o = Opts {
            output: Some("DP-1".into()),
            ..Opts::default()
        };
        assert_eq!(resolve(&o).unwrap(), Backend::Grim);
        assert!(matches!(
            plan(&o, Backend::Grim).unwrap(),
            Plan::GrimOutput(n) if n == "DP-1"
        ));
        let o = Opts {
            backend: Backend::X11,
            ..o
        };
        assert!(resolve(&o).unwrap_err().to_string().contains("--output"));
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
