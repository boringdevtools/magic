//! Argument parsing for `magic share`.

use anyhow::{Context, Result, bail};

pub const USAGE: &str = "\
usage: magic share [options]          share a window/screen in the browser (read-only)
       magic share --control [opts]   same, but the browser can use it (mouse + keyboard)
       magic share --list             list running shares
       magic share --kill <pid|all>   stop shares
       magic share --windows          list capturable windows (X11, Hyprland)

options:
  -w, --window <title>   window whose title/class contains <title> (X11/Windows; Wayland uses the picker;
                           Hyprland/sway + --backend grim follow the window; \"\" = active window)
  -s, --screen           share a whole screen
  -c, --control          interactive: viewers with the URL get mouse/keyboard (alias --present)
                           Wayland: RemoteDesktop portal; X11: xdotool; macOS/Windows: unsupported
  -b, --backend <name>   auto|portal|x11|grim|avfoundation|gdigrab (default auto)
      --fps <n>          frames per second (default 10)
  -q, --quality <1-100>  JPEG quality (default 70)
  -p, --port <n>         HTTP port (default 0 = pick a free one)
      --bind <addr>      bind address (default 127.0.0.1; 0.0.0.0 shares on LAN)
      --no-open          do not open the browser
      --debug            print the capture command, negotiated caps (gst -v) and frame sizes
  -h, --help             this help

Troubleshooting a black picture (Wayland portal, e.g. Fedora GNOME/KDE):
  - packages: xdg-desktop-portal plus -gnome or -kde, pipewire-gstreamer,
    gstreamer1-plugins-base + -good (jpegenc); `magic doctor` checks the binaries
  - `magic share --debug`: look for pipewiresrc errors and the caps after it
  - MAGIC_SHARE_GST_CAPS='video/x-raw,format=BGRx' magic share   (force a pixel format)
  - share a whole screen (--screen) instead of a window; minimised windows send no frames
  - test PipeWire alone: gst-launch-1.0 pipewiresrc ! videoconvert ! autovideosink
  - X11 apps only: --backend x11 (XWayland); wlroots (sway/Hyprland): --backend grim";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Auto,
    Portal,
    X11,
    Grim,
    AvFoundation,
    GdiGrab,
}

impl Backend {
    fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "auto" => Self::Auto,
            "portal" | "wayland" => Self::Portal,
            "x11" => Self::X11,
            "grim" => Self::Grim,
            "avfoundation" | "macos" => Self::AvFoundation,
            "gdigrab" | "windows" => Self::GdiGrab,
            _ => bail!("unknown backend {s:?}"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opts {
    pub window: Option<String>,
    pub screen: bool,
    pub control: bool,
    pub backend: Backend,
    pub fps: u32,
    pub quality: u8,
    pub port: u16,
    pub bind: String,
    pub open: bool,
    pub debug: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            window: None,
            screen: false,
            control: false,
            backend: Backend::Auto,
            fps: 10,
            quality: 70,
            port: 0,
            bind: "127.0.0.1".into(),
            open: true,
            debug: false,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Help,
    List,
    Kill(String),
    Windows,
    Share(Opts),
}

pub fn parse(args: &[String]) -> Result<Action> {
    let mut o = Opts::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        let mut val = |name: &str| -> Result<String> {
            match inline.clone() {
                Some(v) => Ok(v),
                None => it
                    .next()
                    .cloned()
                    .with_context(|| format!("{name} needs a value")),
            }
        };
        match flag {
            "-h" | "--help" | "help" => return Ok(Action::Help),
            "-l" | "--list" | "list" => return Ok(Action::List),
            "--windows" => return Ok(Action::Windows),
            "-k" | "--kill" | "kill" => return Ok(Action::Kill(val("--kill")?)),
            "-w" | "--window" => o.window = Some(val("--window")?),
            "-s" | "--screen" => o.screen = true,
            "-c" | "--control" | "--present" => o.control = true,
            "-b" | "--backend" => o.backend = Backend::parse(&val("--backend")?)?,
            "--fps" => {
                o.fps = val("--fps")?.parse().context("--fps: not a number")?;
                if !(1..=60).contains(&o.fps) {
                    bail!("--fps must be 1..=60");
                }
            }
            "-q" | "--quality" => {
                o.quality = val("--quality")?
                    .parse()
                    .context("--quality: not a number")?;
                if !(1..=100).contains(&o.quality) {
                    bail!("--quality must be 1..=100");
                }
            }
            "-p" | "--port" => o.port = val("--port")?.parse().context("--port: not a port")?,
            "--bind" => o.bind = val("--bind")?,
            "--lan" => o.bind = "0.0.0.0".into(),
            "--no-open" => o.open = false,
            "--debug" => o.debug = true,
            other if !other.starts_with('-') && o.window.is_none() => {
                o.window = Some(other.to_string())
            }
            other => bail!("unknown argument {other:?}\n\n{USAGE}"),
        }
    }
    if o.screen && o.window.is_some() {
        bail!("--screen and --window are exclusive");
    }
    Ok(Action::Share(o))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Action> {
        parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn defaults() {
        assert_eq!(p(&[]).unwrap(), Action::Share(Opts::default()));
    }

    #[test]
    fn flags() {
        let Action::Share(o) = p(&[
            "--window",
            "Fire fox",
            "--fps=5",
            "-p",
            "8080",
            "--bind",
            "0.0.0.0",
            "-b",
            "x11",
            "-q",
            "50",
            "--no-open",
        ])
        .unwrap() else {
            panic!()
        };
        assert_eq!(o.window.as_deref(), Some("Fire fox"));
        assert_eq!((o.fps, o.port, o.quality), (5, 8080, 50));
        assert_eq!(o.bind, "0.0.0.0");
        assert_eq!(o.backend, Backend::X11);
        assert!(!o.open);
        assert!(!o.control);
        assert!(!o.debug);
        let Action::Share(o) = p(&["--debug"]).unwrap() else {
            panic!()
        };
        assert!(o.debug);
        for f in ["--control", "--present", "-c"] {
            let Action::Share(o) = p(&[f]).unwrap() else {
                panic!()
            };
            assert!(o.control, "{f}");
        }
    }

    #[test]
    fn positional_window_and_actions() {
        let Action::Share(o) = p(&["term"]).unwrap() else {
            panic!()
        };
        assert_eq!(o.window.as_deref(), Some("term"));
        assert_eq!(p(&["--list"]).unwrap(), Action::List);
        assert_eq!(p(&["--kill", "all"]).unwrap(), Action::Kill("all".into()));
        assert_eq!(p(&["-h"]).unwrap(), Action::Help);
    }

    #[test]
    fn errors() {
        assert!(p(&["--fps", "0"]).is_err());
        assert!(p(&["--fps"]).is_err());
        assert!(p(&["--port", "99999"]).is_err());
        assert!(p(&["--backend", "nope"]).is_err());
        assert!(p(&["--bogus"]).is_err());
        assert!(p(&["-s", "-w", "x"]).is_err());
    }
}
