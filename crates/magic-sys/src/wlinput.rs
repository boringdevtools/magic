//! Pure planning for `--control` on Hyprland/sway (grim targets): which helper tools are
//! needed, ydotool socket candidates, and the argv lists for a batch of input events.
//! No process spawning or socket IO here; the runner stays in `magic`.

use crate::input::{Button, Event, keysym_name, notches, to_pixels};
use crate::wm::Wm;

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

/// Result of probing one ydotoold socket path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    Usable,
    /// No such file.
    Absent,
    /// Exists but not connectable by us (root-owned 0600).
    Denied,
    /// File exists but nobody listens (ydotoold not running).
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YdotoolSocket {
    Usable(String),
    NotUsable { tried: Vec<(String, Probe)> },
}

/// Socket paths to try, in order, deduped. ydotool itself only knows `$YDOTOOL_SOCKET`,
/// `$XDG_RUNTIME_DIR/.ydotool_socket` and `/tmp/.ydotool_socket`.
pub fn ydotool_candidates(env: impl Fn(&str) -> Option<String>, uid: Option<u32>) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let mut add = |p: String| {
        if !v.contains(&p) {
            v.push(p);
        }
    };
    if let Some(s) = env("YDOTOOL_SOCKET").filter(|s| !s.is_empty()) {
        add(s);
    }
    if let Some(d) = env("XDG_RUNTIME_DIR").filter(|s| !s.is_empty()) {
        add(format!("{}/.ydotool_socket", d.trim_end_matches('/')));
    }
    if let Some(u) = uid {
        add(format!("/run/user/{u}/.ydotool_socket"));
    }
    add("/tmp/.ydotool_socket".to_string());
    v
}

/// First usable candidate wins.
pub fn find_ydotool_socket(cands: &[String], probe: impl Fn(&str) -> Probe) -> YdotoolSocket {
    let mut tried = Vec::new();
    for c in cands {
        match probe(c) {
            Probe::Usable => return YdotoolSocket::Usable(c.clone()),
            p => tried.push((c.clone(), p)),
        }
    }
    YdotoolSocket::NotUsable { tried }
}

/// One-line description of why no socket is usable.
pub fn socket_problem(tried: &[(String, Probe)]) -> String {
    if let Some((p, _)) = tried.iter().find(|(_, p)| *p == Probe::Denied) {
        return format!("ydotoold socket {p} permission denied (root-owned?)");
    }
    if let Some((p, _)) = tried.iter().find(|(_, p)| *p == Probe::Stale) {
        return format!("ydotoold not running (stale socket {p})");
    }
    let list: Vec<&str> = tried.iter().map(|(p, _)| p.as_str()).collect();
    format!("no ydotoold socket (tried {})", list.join(", "))
}

/// Which helper binaries exist for `wm`; `Err(reason)` is one line saying what is missing.
pub fn tools_reason(
    wm: Wm,
    have: impl Fn(&str) -> bool,
    socket: &YdotoolSocket,
) -> Result<Tools, String> {
    let mut missing: Vec<String> = Vec::new();
    if !have("wtype") {
        missing.push("keyboard: wtype not installed".into());
    }
    let mouse = match wm {
        Wm::Sway => Mouse::Sway,
        Wm::Hypr => {
            let usable = matches!(socket, YdotoolSocket::Usable(_));
            if have("ydotool") && usable {
                Mouse::Ydotool
            } else if have("wlrctl") {
                Mouse::Wlrctl
            } else {
                let why = match socket {
                    _ if !have("ydotool") => "ydotool not installed".to_string(),
                    YdotoolSocket::NotUsable { tried } => socket_problem(tried),
                    YdotoolSocket::Usable(_) => String::new(),
                };
                missing.push(format!("mouse: {why} and no wlrctl"));
                Mouse::Ydotool
            }
        }
    };
    if missing.is_empty() {
        Ok(Tools { wm, mouse })
    } else {
        Err(missing.join("; "))
    }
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

/// How `hyprctl dispatch` spells the cursor move: Hyprland with a Lua config evaluates
/// `hl.dispatch(<args>)`, so the legacy `movecursor X Y` is a Lua syntax error (exit 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HyprSyntax {
    Legacy,
    Lua,
}

impl HyprSyntax {
    pub fn other(self) -> Self {
        match self {
            Self::Legacy => Self::Lua,
            Self::Lua => Self::Legacy,
        }
    }
}

pub fn move_cmd(t: Tools, syn: HyprSyntax, (x, y): (i32, i32)) -> Vec<String> {
    let (xs, ys) = (x.to_string(), y.to_string());
    match t.wm {
        Wm::Hypr => match syn {
            HyprSyntax::Legacy => cmd(&["hyprctl", "dispatch", "movecursor", &xs, &ys]),
            HyprSyntax::Lua => cmd(&[
                "hyprctl",
                "dispatch",
                &format!("hl.dsp.cursor.move({{ x = {x}, y = {y} }})"),
            ]),
        },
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

/// Coordinates of a Hyprland move command in either syntax.
pub fn hypr_move_coords(argv: &[String]) -> Option<(i32, i32)> {
    if argv.first().map(String::as_str) != Some("hyprctl") || argv.get(1)? != "dispatch" {
        return None;
    }
    let rest = argv[2..].join(" ");
    if !(rest.starts_with("movecursor ") || rest.starts_with("hl.dsp.cursor.move(")) {
        return None;
    }
    let n: Vec<i32> = rest
        .split(|c: char| !(c.is_ascii_digit() || c == '-'))
        .filter_map(|t| t.parse().ok())
        .collect();
    match n.as_slice() {
        [.., x, y] => Some((*x, *y)),
        _ => None,
    }
}

/// Which syntax to use after trying `cur` first: runs `attempt` with `cur`, then (on failure)
/// with the other syntax. Returns the syntax to remember and whether any attempt worked.
pub fn resolve_syntax(
    cur: HyprSyntax,
    mut attempt: impl FnMut(HyprSyntax) -> bool,
) -> (HyprSyntax, bool) {
    if attempt(cur) {
        (cur, true)
    } else if attempt(cur.other()) {
        (cur.other(), true)
    } else {
        (cur, false)
    }
}

/// Remembers which command names already had their failure reported.
#[derive(Default)]
pub struct Reported(Vec<String>);

impl Reported {
    /// True the first time `name` is seen.
    pub fn first(&mut self, name: &str) -> bool {
        if self.0.iter().any(|n| n == name) {
            false
        } else {
            self.0.push(name.to_string());
            true
        }
    }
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
    commands_with(t, HyprSyntax::Legacy, evs, rect, wheel, held)
}

pub fn commands_with(
    t: Tools,
    syn: HyprSyntax,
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
            out.push(move_cmd(t, syn, p));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(wm: Wm, bins: &[&str], sock: bool) -> Result<Tools, String> {
        let s = if sock {
            YdotoolSocket::Usable("/tmp/.ydotool_socket".into())
        } else {
            YdotoolSocket::NotUsable {
                tried: vec![
                    ("/run/user/1000/.ydotool_socket".into(), Probe::Absent),
                    ("/tmp/.ydotool_socket".into(), Probe::Absent),
                ],
            }
        };
        tools_reason(wm, |b| bins.contains(&b), &s)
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
            "keyboard: wtype not installed; mouse: ydotool not installed and no wlrctl"
        );
        assert_eq!(
            tools(Wm::Hypr, &["wtype", "ydotool"], false).unwrap_err(),
            "mouse: no ydotoold socket (tried /run/user/1000/.ydotool_socket, /tmp/.ydotool_socket) and no wlrctl"
        );
        assert_eq!(
            tools(Wm::Sway, &[], true).unwrap_err(),
            "keyboard: wtype not installed"
        );
        let denied = YdotoolSocket::NotUsable {
            tried: vec![("/tmp/.ydotool_socket".into(), Probe::Denied)],
        };
        assert_eq!(
            tools_reason(Wm::Hypr, |_| true, &denied).unwrap().mouse,
            Mouse::Wlrctl
        );
        assert_eq!(
            tools_reason(Wm::Hypr, |b| b != "wlrctl", &denied).unwrap_err(),
            "mouse: ydotoold socket /tmp/.ydotool_socket permission denied (root-owned?) and no wlrctl"
        );
        let stale = YdotoolSocket::NotUsable {
            tried: vec![("/tmp/s".into(), Probe::Stale)],
        };
        assert_eq!(
            tools_reason(Wm::Hypr, |b| b != "wlrctl", &stale).unwrap_err(),
            "mouse: ydotoold not running (stale socket /tmp/s) and no wlrctl"
        );
    }

    #[test]
    fn candidates() {
        let env = |k: &str| match k {
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".to_string()),
            "YDOTOOL_SOCKET" => Some("/x/s".to_string()),
            _ => None,
        };
        assert_eq!(
            ydotool_candidates(env, Some(1000)),
            [
                "/x/s",
                "/run/user/1000/.ydotool_socket",
                "/tmp/.ydotool_socket"
            ]
        );
        assert_eq!(
            ydotool_candidates(|_| None, Some(1000)),
            ["/run/user/1000/.ydotool_socket", "/tmp/.ydotool_socket"]
        );
        assert_eq!(ydotool_candidates(|_| None, None), ["/tmp/.ydotool_socket"]);
        let c = vec!["/a".to_string(), "/b".to_string()];
        assert_eq!(
            find_ydotool_socket(&c, |p| if p == "/b" {
                Probe::Usable
            } else {
                Probe::Denied
            }),
            YdotoolSocket::Usable("/b".into())
        );
        assert_eq!(
            find_ydotool_socket(&c, |_| Probe::Absent),
            YdotoolSocket::NotUsable {
                tried: vec![("/a".into(), Probe::Absent), ("/b".into(), Probe::Absent)]
            }
        );
    }

    #[test]
    fn move_cmd_syntaxes() {
        let h = t(Wm::Hypr, Mouse::Ydotool);
        assert_eq!(
            move_cmd(h, HyprSyntax::Legacy, (-5, 7)).join(" "),
            "hyprctl dispatch movecursor -5 7"
        );
        let lua = move_cmd(h, HyprSyntax::Lua, (-5, 7));
        assert_eq!(lua.len(), 3);
        assert_eq!(lua[2], "hl.dsp.cursor.move({ x = -5, y = 7 })");
        assert_eq!(hypr_move_coords(&lua), Some((-5, 7)));
        assert_eq!(
            hypr_move_coords(&move_cmd(h, HyprSyntax::Legacy, (-5, -7))),
            Some((-5, -7))
        );
        assert_eq!(hypr_move_coords(&cmd(&["ydotool", "click", "0x40"])), None);
        let evs = [Event::Move { x: 0.0, y: 0.0 }];
        let c = commands_with(
            h,
            HyprSyntax::Lua,
            &evs,
            (100, 50, 200, 100),
            &mut (0.0, 0.0),
            &mut Vec::new(),
        );
        assert_eq!(c[0][2], "hl.dsp.cursor.move({ x = 100, y = 50 })");
    }

    #[test]
    fn syntax_fallback_and_caching() {
        use HyprSyntax::{Legacy, Lua};
        let mut tried = Vec::new();
        assert_eq!(
            resolve_syntax(Legacy, |s| {
                tried.push(s);
                true
            }),
            (Legacy, true)
        );
        assert_eq!(tried, [Legacy]);
        // legacy fails, lua works: remembered, next call tries lua first
        let (s, ok) = resolve_syntax(Legacy, |s| s == Lua);
        assert_eq!((s, ok), (Lua, true));
        let mut tried = Vec::new();
        resolve_syntax(s, |x| {
            tried.push(x);
            true
        });
        assert_eq!(tried, [Lua]);
        assert_eq!(resolve_syntax(Lua, |s| s == Legacy), (Legacy, true));
        assert_eq!(resolve_syntax(Lua, |_| false), (Lua, false));
    }

    #[test]
    fn reports_each_command_once() {
        let mut r = Reported::default();
        assert!(r.first("hyprctl"));
        assert!(!r.first("hyprctl"));
        assert!(r.first("ydotool"));
    }

    #[test]
    fn mapping_is_normalized_against_logical_rect() {
        // A `grim -T` frame may be physical-sized (2x); viewer coords are normalized, so the
        // cursor target depends only on the logical rect, not the frame size.
        assert_eq!(to_pixels(0.5, 0.5, (100, 50, 200, 100)), (200, 100));
        assert_eq!(to_pixels(1.0, 1.0, (-1920, 0, 1000, 700)), (-921, 699));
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
