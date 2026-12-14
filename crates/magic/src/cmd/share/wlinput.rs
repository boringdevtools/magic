//! `--control` for grim targets on Wayland compositors without a RemoteDesktop portal
//! (Hyprland, sway). Pure planning (`tools_reason`, `commands`) plus a thin runner.
//!
//! Hyprland: `hyprctl dispatch movecursor`, buttons/wheel via `ydotool` (needs ydotoold) or
//! `wlrctl`, keys via `wtype`. sway: `swaymsg seat - cursor ...`, keys via `wtype`.

use super::input::{Event, Inject};
use super::wm::{self, Wm};
use anyhow::{Context, Result, bail};
use std::time::{Duration, Instant};

pub use magic_sys::wlinput::{
    HyprSyntax, Mouse, Probe, Rect, Reported, Tools, YdotoolSocket, commands_with,
    find_ydotool_socket, hypr_move_coords, move_cmd, resolve_syntax, socket_problem, tools_reason,
    ydotool_candidates,
};

/// Connect to a datagram socket the way the ydotool client does.
pub fn probe_socket(path: &str) -> Probe {
    use std::io::ErrorKind::{ConnectionRefused, NotFound, PermissionDenied};
    let Ok(s) = std::os::unix::net::UnixDatagram::unbound() else {
        return Probe::Absent;
    };
    match s.connect(path) {
        Ok(()) => Probe::Usable,
        Err(e) => match e.kind() {
            PermissionDenied => Probe::Denied,
            ConnectionRefused => Probe::Stale,
            NotFound => Probe::Absent,
            _ if std::path::Path::new(path).exists() => Probe::Stale,
            _ => Probe::Absent,
        },
    }
}

/// (uid, gid) of this process.
pub fn uid_gid() -> Option<(u32, u32)> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata("/proc/self") {
            return Some((m.uid(), m.gid()));
        }
    }
    let id = |f: &str| {
        let o = std::process::Command::new("id").arg(f).output().ok()?;
        String::from_utf8_lossy(&o.stdout)
            .trim()
            .parse::<u32>()
            .ok()
    };
    Some((id("-u")?, id("-g")?))
}

/// Probe the real environment.
pub fn detect_socket() -> YdotoolSocket {
    let cands = ydotool_candidates(|k| std::env::var(k).ok(), uid_gid().map(|i| i.0));
    find_ydotool_socket(&cands, probe_socket)
}

/// Detect from the real environment (the picker and `magic doctor` share this).
pub fn detect_tools(wm: Wm) -> Result<Tools, String> {
    let sock = if on_path("ydotool") {
        detect_socket()
    } else {
        YdotoolSocket::NotUsable { tried: Vec::new() }
    };
    tools_reason(wm, on_path, &sock)
}

pub fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// What region of the layout the shared image covers.
pub enum Area {
    Window(String),
    Monitor(String),
    All,
}

pub struct WlInput {
    tools: Tools,
    area: Area,
    cached: Option<(Instant, Rect)>,
    wheel: (f64, f64),
    held: Vec<&'static str>,
    /// Exported as YDOTOOL_SOCKET to every `ydotool` process.
    socket: Option<String>,
    syntax: HyprSyntax,
    debug: bool,
    reported: Reported,
}

/// Run one command, capturing its output; the inner `Err` carries exit status and output.
fn run_cmd(c: &[String], socket: Option<&str>) -> Result<std::result::Result<(), String>> {
    let mut proc = std::process::Command::new(&c[0]);
    if let ("ydotool", Some(sock)) = (c[0].as_str(), socket) {
        proc.env("YDOTOOL_SOCKET", sock);
    }
    let out = proc
        .args(&c[1..])
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("run {} (missing?)", c[0]))?;
    if out.status.success() {
        return Ok(Ok(()));
    }
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(Err(format!("exited {}: {}", out.status, text.trim())))
}

impl WlInput {
    pub fn new(tools: Tools, area: Area, debug: bool) -> Self {
        Self {
            syntax: HyprSyntax::Legacy,
            debug,
            reported: Reported::default(),
            tools,
            area,
            cached: None,
            wheel: (0.0, 0.0),
            held: Vec::new(),
            socket: match (tools.mouse, detect_socket()) {
                (Mouse::Ydotool, YdotoolSocket::Usable(p)) => Some(p),
                _ => None,
            },
        }
    }

    fn rect(&mut self) -> Result<Rect> {
        if let Some((at, r)) = self.cached
            && at.elapsed() < Duration::from_secs(1)
        {
            return Ok(r);
        }
        let wm = self.tools.wm;
        let r = match &self.area {
            Area::Window(id) => {
                let c = wm
                    .clients()?
                    .into_iter()
                    .find(|c| &c.id == id)
                    .context("shared window is gone")?;
                (c.x, c.y, c.w, c.h)
            }
            Area::Monitor(n) => wm
                .monitors()?
                .iter()
                .find(|m| &m.name == n)
                .map(wm::Monitor::logical_rect)
                .with_context(|| format!("monitor {n} is gone"))?,
            Area::All => wm::bounding_rect(&wm.monitors()?).context("no monitors")?,
        };
        self.cached = Some((Instant::now(), r));
        Ok(r)
    }
}

impl Inject for WlInput {
    fn inject(&mut self, evs: &[Event]) -> Result<()> {
        let rect = self.rect()?;
        let cmds = commands_with(
            self.tools,
            self.syntax,
            evs,
            rect,
            &mut self.wheel,
            &mut self.held,
        );
        for c in cmds {
            let sock = self.socket.clone();
            let mut errs: Vec<(Vec<String>, String)> = Vec::new();
            let ok = if let Some(p) = hypr_move_coords(&c) {
                let (syn, ok) = resolve_syntax(self.syntax, |s| {
                    let argv = move_cmd(self.tools, s, p);
                    match run_cmd(&argv, sock.as_deref()) {
                        Ok(Ok(())) => true,
                        Ok(Err(e)) => {
                            errs.push((argv, e));
                            false
                        }
                        Err(e) => {
                            errs.push((argv, format!("{e:#}")));
                            false
                        }
                    }
                });
                self.syntax = syn;
                ok
            } else {
                match run_cmd(&c, sock.as_deref())? {
                    Ok(()) => true,
                    Err(e) => {
                        errs.push((c.clone(), e));
                        false
                    }
                }
            };
            if self.debug {
                for (argv, e) in &errs {
                    eprintln!("share: debug: {} -> {e}", argv.join(" "));
                }
            }
            if !ok {
                let (argv, e) = errs.swap_remove(0);
                if self.reported.first(&argv[0]) {
                    eprintln!(
                        "share: input: `{}` failed, {e} (later {} failures are not repeated; \
                         --debug shows each)",
                        argv.join(" "),
                        argv[0]
                    );
                }
                bail!("{} failed", argv[0]);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_socket_probe() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s");
        let ps = p.to_str().unwrap();
        assert_eq!(probe_socket(ps), Probe::Absent);
        let sock = std::os::unix::net::UnixDatagram::bind(&p).unwrap();
        assert_eq!(probe_socket(ps), Probe::Usable);
        drop(sock);
        assert_eq!(probe_socket(ps), Probe::Stale);
    }
}
