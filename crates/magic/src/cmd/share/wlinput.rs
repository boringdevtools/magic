//! `--control` for grim targets on Wayland compositors without a RemoteDesktop portal
//! (Hyprland, sway). Pure planning (`tools_reason`, `commands`) plus a thin runner.
//!
//! Hyprland: `hyprctl dispatch movecursor`, buttons/wheel via `ydotool` (needs ydotoold) or
//! `wlrctl`, keys via `wtype`. sway: `swaymsg seat - cursor ...`, keys via `wtype`.

use super::input::{Button, Event, Inject, keysym_name, notches, to_pixels};
use super::wm::{self, Wm};
use anyhow::{Context, Result, bail};
use std::time::{Duration, Instant};

pub type Rect = (i32, i32, u32, u32);

const WHEEL_STEP: f64 = 50.0;
/// wlrctl scroll units per wheel notch.
const WLRCTL_NOTCH: i32 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mouse {
    /// Buttons and wheel through ydotool (Hyprland).
    Ydotool,
    /// Buttons and wheel through wlrctl (Hyprland).
    Wlrctl,
    /// `swaymsg seat - cursor` does everything (sway).
    Sway,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tools {
    pub wm: Wm,
    pub mouse: Mouse,
}

/// Which helper binaries exist for `wm`; `Err(reason)` says what is missing.
pub fn tools_reason(
    wm: Wm,
    have: impl Fn(&str) -> bool,
    ydotool_socket: bool,
) -> Result<Tools, String> {
    let mut missing: Vec<&str> = Vec::new();
    if !have("wtype") {
        missing.push("wtype (keyboard)");
    }
    let mouse = match wm {
        Wm::Sway => Mouse::Sway,
        Wm::Hypr => {
            if have("ydotool") && ydotool_socket {
                Mouse::Ydotool
            } else if have("wlrctl") {
                Mouse::Wlrctl
            } else {
                missing.push("ydotool+ydotoold or wlrctl (mouse)");
                Mouse::Ydotool
            }
        }
    };
    if missing.is_empty() {
        Ok(Tools { wm, mouse })
    } else {
        Err(format!("needs {}", missing.join(" and ")))
    }
}

/// Detect from the real environment.
pub fn detect_tools(wm: Wm) -> Result<Tools, String> {
    let sock = ydotool_socket_exists(
        |k| std::env::var(k).ok(),
        |p| std::path::Path::new(p).exists(),
    );
    tools_reason(wm, on_path, sock)
}

fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// `$YDOTOOL_SOCKET`, `/run/user/$UID/.ydotool_socket` or `/tmp/.ydotool_socket` exists.
pub fn ydotool_socket_exists(
    env: impl Fn(&str) -> Option<String>,
    exists: impl Fn(&str) -> bool,
) -> bool {
    if let Some(s) = env("YDOTOOL_SOCKET").filter(|s| !s.is_empty()) {
        return exists(&s);
    }
    let run = env("XDG_RUNTIME_DIR").filter(|s| !s.is_empty());
    run.is_some_and(|d| exists(&format!("{d}/.ydotool_socket"))) || exists("/tmp/.ydotool_socket")
}

fn cmd(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_string()).collect()
}

fn ydotool_code(b: Button, down: bool) -> String {
    let n = match b {
        Button::Left => 0,
        Button::Right => 1,
        Button::Middle => 2,
        Button::Back => 3,
        Button::Forward => 4,
    };
    format!("0x{:02X}", n | if down { 0x40 } else { 0x80 })
}

fn wlrctl_name(b: Button) -> Option<&'static str> {
    match b {
        Button::Left => Some("left"),
        Button::Right => Some("right"),
        Button::Middle => Some("middle"),
        _ => None,
    }
}

fn move_cmd(t: Tools, (x, y): (i32, i32)) -> Vec<String> {
    let (xs, ys) = (x.to_string(), y.to_string());
    match t.wm {
        Wm::Hypr => cmd(&["hyprctl", "dispatch", "movecursor", &xs, &ys]),
        Wm::Sway => cmd(&["swaymsg", "seat", "-", "cursor", "set", &xs, &ys]),
    }
}

fn sway_button(n: u8, action: &str) -> Vec<String> {
    cmd(&[
        "swaymsg",
        "seat",
        "-",
        "cursor",
        action,
        &format!("button{n}"),
    ])
}

/// Commands (program + args) for a batch of events over the logical `rect`. `wheel` carries
/// the sub-notch remainder (h, v) between batches. Only the last move before a non-move
/// event is sent.
pub fn commands(
    t: Tools,
    evs: &[Event],
    rect: Rect,
    wheel: &mut (f64, f64),
    held: &mut Vec<&'static str>,
) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut pending: Option<(i32, i32)> = None;
    let mut last: Option<(i32, i32)> = None;
    let mut flush = |out: &mut Vec<Vec<String>>, pending: &mut Option<(i32, i32)>| {
        if let Some(p) = pending.take()
            && last != Some(p)
        {
            out.push(move_cmd(t, p));
            last = Some(p);
        }
    };
    let mut keys: Vec<String> = Vec::new();
    let mut group_mods: Vec<&'static str> = Vec::new();
    for e in evs {
        if !matches!(e, Event::Key { .. }) {
            emit_keys(&mut out, &mut keys, &group_mods);
        }
        match *e {
            Event::Move { x, y } => pending = Some(to_pixels(x, y, rect)),
            Event::Button { b, down, x, y } => {
                pending = Some(to_pixels(x, y, rect));
                flush(&mut out, &mut pending);
                match t.mouse {
                    Mouse::Ydotool => out.push(cmd(&["ydotool", "click", &ydotool_code(b, down)])),
                    Mouse::Wlrctl => {
                        if let (false, Some(n)) = (down, wlrctl_name(b)) {
                            out.push(cmd(&["wlrctl", "pointer", "click", n]));
                        }
                    }
                    Mouse::Sway => {
                        out.push(sway_button(b.x11(), if down { "press" } else { "release" }))
                    }
                }
            }
            Event::Wheel { dx, dy } => {
                flush(&mut out, &mut pending);
                let v = notches(&mut wheel.1, dy, WHEEL_STEP);
                let h = notches(&mut wheel.0, dx, WHEEL_STEP);
                if v == 0 && h == 0 {
                    continue;
                }
                match t.mouse {
                    // REL_WHEEL: positive is up; browser dy positive is down.
                    Mouse::Ydotool => out.push(cmd(&[
                        "ydotool",
                        "mousemove",
                        "-w",
                        "-x",
                        &h.to_string(),
                        "-y",
                        &(-v).to_string(),
                    ])),
                    Mouse::Wlrctl => out.push(cmd(&[
                        "wlrctl",
                        "pointer",
                        "scroll",
                        &(v * WLRCTL_NOTCH).to_string(),
                        &(h * WLRCTL_NOTCH).to_string(),
                    ])),
                    Mouse::Sway => {
                        for (n, neg, pos) in [(v, 4u8, 5u8), (h, 6, 7)] {
                            let btn = if n < 0 { neg } else { pos };
                            for _ in 0..n.unsigned_abs().min(20) {
                                out.push(sway_button(btn, "press"));
                                out.push(sway_button(btn, "release"));
                            }
                        }
                    }
                }
            }
            Event::Key { sym, down } => {
                if keys.is_empty() {
                    flush(&mut out, &mut pending);
                    group_mods = held.clone();
                }
                keys.push((if down { "-P" } else { "-p" }).into());
                keys.push(keysym_name(sym));
                if let Some(m) = modifier(sym) {
                    held.retain(|h| *h != m);
                    if down {
                        held.push(m);
                    }
                }
            }
        }
    }
    emit_keys(&mut out, &mut keys, &group_mods);
    flush(&mut out, &mut pending);
    out
}

/// wtype modifier name for a modifier keysym.
fn modifier(sym: u32) -> Option<&'static str> {
    Some(match sym {
        0xffe1 | 0xffe2 => "shift",
        0xffe3 | 0xffe4 => "ctrl",
        0xffe9 | 0xffea => "alt",
        0xffeb | 0xffec => "logo",
        0xfe03 => "altgr",
        _ => return None,
    })
}

/// One wtype process per run of key events (each process has its own virtual keyboard, so
/// modifiers held by an earlier process are re-applied with `-M`).
fn emit_keys(out: &mut Vec<Vec<String>>, keys: &mut Vec<String>, mods: &[&str]) {
    if keys.is_empty() {
        return;
    }
    let mut c = vec!["wtype".to_string()];
    for m in mods {
        c.extend(["-M".into(), (*m).into()]);
    }
    c.append(keys);
    for m in mods.iter().rev() {
        c.extend(["-m".into(), (*m).into()]);
    }
    out.push(c);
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
}

impl WlInput {
    pub fn new(tools: Tools, area: Area) -> Self {
        Self {
            tools,
            area,
            cached: None,
            wheel: (0.0, 0.0),
            held: Vec::new(),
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
        for c in commands(self.tools, evs, rect, &mut self.wheel, &mut self.held) {
            let st = std::process::Command::new(&c[0])
                .args(&c[1..])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .status()
                .with_context(|| format!("run {} (missing?)", c[0]))?;
            if !st.success() {
                bail!("{} exited {st}", c[0]);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(wm: Wm, bins: &[&str], sock: bool) -> Result<Tools, String> {
        tools_reason(wm, |b| bins.contains(&b), sock)
    }

    fn t(wm: Wm, mouse: Mouse) -> Tools {
        Tools { wm, mouse }
    }

    fn run(t: Tools, evs: &[Event]) -> Vec<String> {
        commands(
            t,
            evs,
            (100, 50, 200, 100),
            &mut (0.0, 0.0),
            &mut Vec::new(),
        )
        .iter()
        .map(|c| c.join(" "))
        .collect()
    }

    fn btn(b: Button, down: bool) -> Event {
        Event::Button {
            b,
            down,
            x: 0.5,
            y: 0.5,
        }
    }

    #[test]
    fn tool_selection() {
        assert_eq!(
            tools(Wm::Hypr, &["wtype", "ydotool"], true).unwrap().mouse,
            Mouse::Ydotool
        );
        // ydotool without its daemon falls back to wlrctl
        assert_eq!(
            tools(Wm::Hypr, &["wtype", "ydotool", "wlrctl"], false)
                .unwrap()
                .mouse,
            Mouse::Wlrctl
        );
        assert_eq!(
            tools(Wm::Hypr, &["wtype", "wlrctl"], false).unwrap().mouse,
            Mouse::Wlrctl
        );
        assert_eq!(
            tools(Wm::Sway, &["wtype"], false).unwrap().mouse,
            Mouse::Sway
        );
    }

    #[test]
    fn tool_reasons() {
        assert_eq!(
            tools(Wm::Hypr, &[], false).unwrap_err(),
            "needs wtype (keyboard) and ydotool+ydotoold or wlrctl (mouse)"
        );
        assert_eq!(
            tools(Wm::Hypr, &["ydotool"], false).unwrap_err(),
            "needs wtype (keyboard) and ydotool+ydotoold or wlrctl (mouse)"
        );
        assert_eq!(
            tools(Wm::Hypr, &["wtype", "ydotool"], false).unwrap_err(),
            "needs ydotool+ydotoold or wlrctl (mouse)"
        );
        assert_eq!(
            tools(Wm::Sway, &[], true).unwrap_err(),
            "needs wtype (keyboard)"
        );
    }

    #[test]
    fn socket_lookup() {
        let env = |k: &str| match k {
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".to_string()),
            _ => None,
        };
        assert!(ydotool_socket_exists(env, |p| p == "/run/user/1000/.ydotool_socket"));
        assert!(ydotool_socket_exists(env, |p| p == "/tmp/.ydotool_socket"));
        assert!(!ydotool_socket_exists(env, |_| false));
        let env2 = |k: &str| (k == "YDOTOOL_SOCKET").then(|| "/x/s".to_string());
        assert!(ydotool_socket_exists(env2, |p| p == "/x/s"));
        assert!(!ydotool_socket_exists(env2, |p| p == "/tmp/.ydotool_socket"));
    }

    #[test]
    fn batches_moves() {
        let evs = [
            Event::Move { x: 0.0, y: 0.0 },
            Event::Move { x: 0.5, y: 0.5 },
            Event::Move { x: 1.0, y: 1.0 },
        ];
        assert_eq!(
            run(t(Wm::Hypr, Mouse::Ydotool), &evs),
            ["hyprctl dispatch movecursor 299 149"]
        );
        let evs = [
            Event::Move { x: 0.0, y: 0.0 },
            Event::Move { x: 0.5, y: 0.5 },
            Event::Key {
                sym: 0x61,
                down: true,
            },
            Event::Move { x: 0.0, y: 0.0 },
        ];
        assert_eq!(
            run(t(Wm::Sway, Mouse::Sway), &evs),
            [
                "swaymsg seat - cursor set 200 100",
                "wtype -P U0061",
                "swaymsg seat - cursor set 100 50"
            ]
        );
    }

    #[test]
    fn ydotool_buttons_and_wheel() {
        let m = t(Wm::Hypr, Mouse::Ydotool);
        assert_eq!(
            run(m, &[btn(Button::Left, true), btn(Button::Left, false)]),
            [
                "hyprctl dispatch movecursor 200 100",
                "ydotool click 0x40",
                "ydotool click 0x80"
            ]
        );
        assert_eq!(run(m, &[btn(Button::Right, true)])[1], "ydotool click 0x41");
        assert_eq!(
            run(m, &[btn(Button::Middle, false)])[1],
            "ydotool click 0x82"
        );
        assert_eq!(
            run(m, &[Event::Wheel { dx: 0.0, dy: 120.0 }]),
            ["ydotool mousemove -w -x 0 -y -2"]
        );
        assert!(run(m, &[Event::Wheel { dx: 0.0, dy: 10.0 }]).is_empty());
    }

    #[test]
    fn wlrctl_clicks_on_up_only() {
        let m = t(Wm::Hypr, Mouse::Wlrctl);
        assert_eq!(
            run(m, &[btn(Button::Left, true), btn(Button::Left, false)]),
            [
                "hyprctl dispatch movecursor 200 100",
                "wlrctl pointer click left"
            ]
        );
        assert_eq!(run(m, &[btn(Button::Back, false)]).len(), 1);
        assert_eq!(
            run(
                m,
                &[Event::Wheel {
                    dx: -50.0,
                    dy: 100.0
                }]
            ),
            ["wlrctl pointer scroll 30 -15"]
        );
    }

    #[test]
    fn sway_buttons_and_wheel() {
        let m = t(Wm::Sway, Mouse::Sway);
        assert_eq!(
            run(m, &[btn(Button::Left, true), btn(Button::Right, false)]),
            [
                "swaymsg seat - cursor set 200 100",
                "swaymsg seat - cursor press button1",
                "swaymsg seat - cursor release button3"
            ]
        );
        assert_eq!(
            run(
                m,
                &[Event::Wheel {
                    dx: 0.0,
                    dy: -100.0
                }]
            ),
            [
                "swaymsg seat - cursor press button4",
                "swaymsg seat - cursor release button4",
                "swaymsg seat - cursor press button4",
                "swaymsg seat - cursor release button4"
            ]
        );
        assert_eq!(
            run(m, &[Event::Wheel { dx: 50.0, dy: 0.0 }])[0],
            "swaymsg seat - cursor press button7"
        );
    }

    #[test]
    fn keys_and_wheel_remainder() {
        let m = t(Wm::Hypr, Mouse::Ydotool);
        assert_eq!(
            run(
                m,
                &[
                    Event::Key {
                        sym: 0xffe3,
                        down: true
                    },
                    Event::Key {
                        sym: 0xff0d,
                        down: false
                    }
                ]
            ),
            ["wtype -P Control_L -p Return"]
        );
        // Ctrl+C in one batch is one process; Ctrl stays held across batches
        let (mut acc, mut held) = ((0.0, 0.0), Vec::new());
        let k = |sym, down| Event::Key { sym, down };
        let r = |evs: &[Event], acc: &mut (f64, f64), held: &mut Vec<&'static str>| {
            commands(m, evs, (0, 0, 10, 10), acc, held)
                .iter()
                .map(|c| c.join(" "))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            r(
                &[k(0xffe3, true), k(0x63, true), k(0x63, false)],
                &mut acc,
                &mut held
            ),
            ["wtype -P Control_L -P U0063 -p U0063"]
        );
        assert_eq!(
            r(
                &[k(0x76, true), k(0x76, false), k(0xffe3, false)],
                &mut acc,
                &mut held
            ),
            ["wtype -M ctrl -P U0076 -p U0076 -p Control_L -m ctrl"]
        );
        assert!(held.is_empty());
        assert_eq!(r(&[k(0x61, true)], &mut acc, &mut held), ["wtype -P U0061"]);
        // a mouse event splits key runs
        assert_eq!(
            r(
                &[
                    k(0x61, true),
                    Event::Wheel { dx: 0.0, dy: 100.0 },
                    k(0x61, false)
                ],
                &mut acc,
                &mut held
            )
            .len(),
            3
        );
        let mut acc = (0.0, 0.0);
        let w = [Event::Wheel { dx: 0.0, dy: 30.0 }];
        assert!(commands(m, &w, (0, 0, 10, 10), &mut acc, &mut Vec::new()).is_empty());
        assert_eq!(
            commands(m, &w, (0, 0, 10, 10), &mut acc, &mut Vec::new()).len(),
            1
        );
    }
}
