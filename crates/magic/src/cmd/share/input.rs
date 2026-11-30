//! Interactive mode (`--control`): browser input events -> injection backends.
//!
//! Wire format (POST `/input?k=<key>`, `text/plain`), one event per line:
//! `m x y` move, `d b x y` / `u b x y` button down/up (browser button index),
//! `w dx dy` wheel (pixels), `kd <code> <key>` / `ku <code> <key>` key down/up
//! (`KeyboardEvent.code` / `.key`). `x`/`y` are normalized 0..1 over the shared image.

use anyhow::{Context, Result, bail};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

impl Button {
    /// From `MouseEvent.button`.
    fn from_browser(b: u8) -> Option<Self> {
        Some(match b {
            0 => Self::Left,
            1 => Self::Middle,
            2 => Self::Right,
            3 => Self::Back,
            4 => Self::Forward,
            _ => return None,
        })
    }

    /// X11 / xdotool button number.
    pub fn x11(self) -> u8 {
        match self {
            Self::Left => 1,
            Self::Middle => 2,
            Self::Right => 3,
            Self::Back => 8,
            Self::Forward => 9,
        }
    }

    /// Linux evdev code (BTN_*), as the RemoteDesktop portal wants.
    #[cfg_attr(not(all(target_os = "linux", feature = "portal")), allow(dead_code))]
    pub fn evdev(self) -> i32 {
        match self {
            Self::Left => 0x110,
            Self::Right => 0x111,
            Self::Middle => 0x112,
            Self::Back => 0x113,
            Self::Forward => 0x114,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Move {
        x: f64,
        y: f64,
    },
    Button {
        b: Button,
        down: bool,
        x: f64,
        y: f64,
    },
    Wheel {
        dx: f64,
        dy: f64,
    },
    Key {
        sym: u32,
        down: bool,
    },
}

pub const MAX_BODY: usize = 64 << 10;

/// Parse a batch. Unknown keys/buttons are skipped; malformed lines are errors.
pub fn parse(body: &str) -> Result<Vec<Event>> {
    let mut out = Vec::new();
    for line in body.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        let (op, rest) = line.split_once(' ').unwrap_or((line, ""));
        let nums = |n: usize| -> Result<Vec<f64>> {
            let v: Vec<f64> = rest
                .split(' ')
                .map(str::parse)
                .collect::<Result<_, _>>()
                .with_context(|| format!("bad numbers in {line:?}"))?;
            if v.len() != n || v.iter().any(|x| !x.is_finite()) {
                bail!("bad event {line:?}");
            }
            Ok(v)
        };
        match op {
            "m" => {
                let v = nums(2)?;
                out.push(Event::Move {
                    x: unit(v[0]),
                    y: unit(v[1]),
                });
            }
            "d" | "u" => {
                let v = nums(3)?;
                if let Some(b) = (v[0] >= 0.0 && v[0] < 256.0)
                    .then(|| Button::from_browser(v[0] as u8))
                    .flatten()
                {
                    out.push(Event::Button {
                        b,
                        down: op == "d",
                        x: unit(v[1]),
                        y: unit(v[2]),
                    });
                }
            }
            "w" => {
                let v = nums(2)?;
                out.push(Event::Wheel {
                    dx: v[0].clamp(-10_000.0, 10_000.0),
                    dy: v[1].clamp(-10_000.0, 10_000.0),
                });
            }
            "kd" | "ku" => {
                let (code, key) = rest
                    .split_once(' ')
                    .with_context(|| format!("bad key event {line:?}"))?;
                if let Some(sym) = keysym(key, code) {
                    out.push(Event::Key {
                        sym,
                        down: op == "kd",
                    });
                }
            }
            _ => bail!("unknown event {line:?}"),
        }
    }
    Ok(out)
}

fn unit(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

/// Named browser keys: (`KeyboardEvent.key`, X keysym, keysym name).
const NAMED: &[(&str, u32, &str)] = &[
    ("Enter", 0xff0d, "Return"),
    ("Tab", 0xff09, "Tab"),
    ("Backspace", 0xff08, "BackSpace"),
    ("Escape", 0xff1b, "Escape"),
    ("Delete", 0xffff, "Delete"),
    ("Insert", 0xff63, "Insert"),
    ("Home", 0xff50, "Home"),
    ("End", 0xff57, "End"),
    ("PageUp", 0xff55, "Prior"),
    ("PageDown", 0xff56, "Next"),
    ("ArrowLeft", 0xff51, "Left"),
    ("ArrowUp", 0xff52, "Up"),
    ("ArrowRight", 0xff53, "Right"),
    ("ArrowDown", 0xff54, "Down"),
    ("CapsLock", 0xffe5, "Caps_Lock"),
    ("NumLock", 0xff7f, "Num_Lock"),
    ("ScrollLock", 0xff14, "Scroll_Lock"),
    ("Pause", 0xff13, "Pause"),
    ("PrintScreen", 0xff61, "Print"),
    ("ContextMenu", 0xff67, "Menu"),
    ("AltGraph", 0xfe03, "ISO_Level3_Shift"),
    (" ", 0x20, "space"),
];

/// Modifiers, left/right picked by `KeyboardEvent.code`: (key, left, right, left name, right name).
const MODS: &[(&str, u32, u32, &str, &str)] = &[
    ("Shift", 0xffe1, 0xffe2, "Shift_L", "Shift_R"),
    ("Control", 0xffe3, 0xffe4, "Control_L", "Control_R"),
    ("Alt", 0xffe9, 0xffea, "Alt_L", "Alt_R"),
    ("Meta", 0xffeb, 0xffec, "Super_L", "Super_R"),
    ("OS", 0xffeb, 0xffec, "Super_L", "Super_R"),
];

/// Browser `KeyboardEvent.key` (+ `.code` for side) -> X keysym. `None` for keys to ignore
/// (`Dead`, `Unidentified`, unknown names).
pub fn keysym(key: &str, code: &str) -> Option<u32> {
    if let Some(&(_, s, _)) = NAMED.iter().find(|(k, ..)| *k == key) {
        return Some(s);
    }
    if let Some(&(_, l, r, ..)) = MODS.iter().find(|(k, ..)| *k == key) {
        return Some(if code.ends_with("Right") { r } else { l });
    }
    if let Some(n) = key.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0xffbd + n);
    }
    let mut cs = key.chars();
    let (Some(c), None) = (cs.next(), cs.next()) else {
        return None;
    };
    let cp = u32::from(c);
    Some(match cp {
        0x20..=0x7e | 0xa0..=0xff => cp,
        0..=0x1f | 0x7f..=0x9f => return None,
        _ => 0x0100_0000 | cp,
    })
}

/// Keysym name xdotool understands (`XStringToKeysym`).
pub fn keysym_name(sym: u32) -> String {
    if let Some(&(_, _, n)) = NAMED.iter().find(|(_, s, _)| *s == sym) {
        return n.into();
    }
    for &(_, l, r, ln, rn) in MODS {
        if sym == l {
            return ln.into();
        }
        if sym == r {
            return rn.into();
        }
    }
    if (0xffbe..=0xffd5).contains(&sym) {
        return format!("F{}", sym - 0xffbd);
    }
    format!("U{:04X}", sym & 0x00ff_ffff)
}

/// Normalized point -> absolute pixel inside `(x, y, w, h)`.
pub fn to_pixels(nx: f64, ny: f64, (x, y, w, h): (i32, i32, u32, u32)) -> (i32, i32) {
    let px = |n: f64, size: u32| {
        let max = f64::from(size.max(1) - 1);
        (n * f64::from(size)).floor().clamp(0.0, max) as i32
    };
    (x + px(nx, w), y + px(ny, h))
}

/// Accumulate wheel pixels; returns whole notches (`step` px each), keeping the remainder.
pub fn notches(acc: &mut f64, d: f64, step: f64) -> i32 {
    *acc += d;
    let n = (*acc / step).trunc();
    *acc -= n * step;
    n as i32
}

/// Something that turns events into real input.
pub trait Inject: Send {
    fn inject(&mut self, evs: &[Event]) -> Result<()>;
}

/// X11 via `xdotool` (one chained invocation per batch).
pub struct Xdo {
    region: (i32, i32, u32, u32),
    wheel: (f64, f64),
}

const WHEEL_STEP: f64 = 50.0;

impl Xdo {
    /// `region` = (w, h, x, y) of the capture, or the whole display.
    pub fn new(region: Option<(u32, u32, i32, i32)>) -> Result<Self> {
        let region = match region {
            Some((w, h, x, y)) => (x.max(0), y.max(0), w, h),
            None => {
                let out = std::process::Command::new("xdotool")
                    .arg("getdisplaygeometry")
                    .output()
                    .context("run xdotool (missing? run `magic doctor`)")?;
                if !out.status.success() {
                    bail!(
                        "xdotool failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
                let s = String::from_utf8_lossy(&out.stdout);
                let mut it = s.split_whitespace().map(str::parse::<u32>);
                match (it.next(), it.next()) {
                    (Some(Ok(w)), Some(Ok(h))) => (0, 0, w, h),
                    _ => bail!("xdotool getdisplaygeometry: unexpected {s:?}"),
                }
            }
        };
        Ok(Self {
            region,
            wheel: (0.0, 0.0),
        })
    }

    pub fn args(&mut self, evs: &[Event]) -> Vec<String> {
        let mut a: Vec<String> = Vec::new();
        let mv = |a: &mut Vec<String>, x, y| {
            let (px, py) = to_pixels(x, y, self.region);
            a.extend(["mousemove".into(), px.to_string(), py.to_string()]);
        };
        for e in evs {
            match *e {
                Event::Move { x, y } => mv(&mut a, x, y),
                Event::Button { b, down, x, y } => {
                    mv(&mut a, x, y);
                    a.push(if down { "mousedown" } else { "mouseup" }.into());
                    a.push(b.x11().to_string());
                }
                Event::Wheel { dx, dy } => {
                    let v = notches(&mut self.wheel.1, dy, WHEEL_STEP);
                    let h = notches(&mut self.wheel.0, dx, WHEEL_STEP);
                    for (n, neg, pos) in [(v, 4, 5), (h, 6, 7)] {
                        if n != 0 {
                            let btn: u8 = if n < 0 { neg } else { pos };
                            a.extend([
                                "click".into(),
                                "--repeat".into(),
                                n.unsigned_abs().min(20).to_string(),
                                btn.to_string(),
                            ]);
                        }
                    }
                }
                Event::Key { sym, down } => {
                    a.push(if down { "keydown" } else { "keyup" }.into());
                    a.push(keysym_name(sym));
                }
            }
        }
        a
    }
}

impl Inject for Xdo {
    fn inject(&mut self, evs: &[Event]) -> Result<()> {
        let a = self.args(evs);
        if a.is_empty() {
            return Ok(());
        }
        let st = std::process::Command::new("xdotool")
            .args(&a)
            .stdin(std::process::Stdio::null())
            .status()
            .context("run xdotool (missing? run `magic doctor`)")?;
        if !st.success() {
            bail!("xdotool exited {st}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_batch() {
        let e = parse(
            "m 0.5 0.25\nd 0 0.1 0.2\r\nu 2 2 -1\nw 0 -120\nkd ShiftLeft Shift\nku Space  \n\n",
        )
        .unwrap();
        assert_eq!(
            e,
            vec![
                Event::Move { x: 0.5, y: 0.25 },
                Event::Button {
                    b: Button::Left,
                    down: true,
                    x: 0.1,
                    y: 0.2
                },
                Event::Button {
                    b: Button::Right,
                    down: false,
                    x: 1.0,
                    y: 0.0
                },
                Event::Wheel {
                    dx: 0.0,
                    dy: -120.0
                },
                Event::Key {
                    sym: 0xffe1,
                    down: true
                },
                Event::Key {
                    sym: 0x20,
                    down: false
                },
            ]
        );
    }

    #[test]
    fn parse_skips_and_rejects() {
        assert_eq!(
            parse("d 9 0 0\nkd Foo Dead\nkd X Unidentified").unwrap(),
            vec![]
        );
        for bad in [
            "m 1", "m a b", "m 1 2 3", "z", "kd", "m NaN 0", "d -1 0", "w inf 0",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn key_mapping() {
        assert_eq!(keysym("a", "KeyA"), Some(0x61));
        assert_eq!(keysym("A", "KeyA"), Some(0x41));
        assert_eq!(keysym("!", "Digit1"), Some(0x21));
        assert_eq!(keysym("é", "KeyE"), Some(0xe9));
        assert_eq!(keysym("€", "KeyE"), Some(0x0100_20ac));
        assert_eq!(keysym("Enter", "NumpadEnter"), Some(0xff0d));
        assert_eq!(keysym("Control", "ControlRight"), Some(0xffe4));
        assert_eq!(keysym("Alt", "AltLeft"), Some(0xffe9));
        assert_eq!(keysym("Meta", "MetaLeft"), Some(0xffeb));
        assert_eq!(keysym("F1", "F1"), Some(0xffbe));
        assert_eq!(keysym("F12", "F12"), Some(0xffc9));
        assert_eq!(keysym("F25", "F25"), None);
        assert_eq!(keysym("ArrowDown", "ArrowDown"), Some(0xff54));
        assert_eq!(keysym("Dead", "Quote"), None);
        assert_eq!(keysym("\u{7}", ""), None);
        assert_eq!(keysym("ab", ""), None);
    }

    #[test]
    fn key_names() {
        assert_eq!(keysym_name(0xff0d), "Return");
        assert_eq!(keysym_name(0xffe2), "Shift_R");
        assert_eq!(keysym_name(0xffc9), "F12");
        assert_eq!(keysym_name(0x61), "U0061");
        assert_eq!(keysym_name(0x20), "space");
        assert_eq!(keysym_name(0x0100_20ac), "U20AC");
    }

    #[test]
    fn coords() {
        let r = (10, 20, 800, 600);
        assert_eq!(to_pixels(0.0, 0.0, r), (10, 20));
        assert_eq!(to_pixels(0.5, 0.5, r), (410, 320));
        assert_eq!(to_pixels(1.0, 1.0, r), (809, 619));
        assert_eq!(to_pixels(0.5, 0.5, (0, 0, 0, 0)), (0, 0));
    }

    #[test]
    fn wheel_notches() {
        let mut acc = 0.0;
        assert_eq!(notches(&mut acc, 30.0, 50.0), 0);
        assert_eq!(notches(&mut acc, 30.0, 50.0), 1);
        assert!((acc - 10.0).abs() < 1e-9);
        assert_eq!(notches(&mut acc, -120.0, 50.0), -2);
    }

    #[test]
    fn xdotool_args() {
        let mut x = Xdo {
            region: (100, 50, 200, 100),
            wheel: (0.0, 0.0),
        };
        let evs = parse("m 0.5 0.5\nd 0 0 0\nu 0 0 0\nw 0 120\nw -60 0\nkd ControlLeft Control\nkd KeyC c\nku KeyC c\nku ControlLeft Control").unwrap();
        assert_eq!(
            x.args(&evs).join(" "),
            "mousemove 200 100 mousemove 100 50 mousedown 1 mousemove 100 50 mouseup 1 \
             click --repeat 2 5 click --repeat 1 6 \
             keydown Control_L keydown U0063 keyup U0063 keyup Control_L"
        );
        assert!(x.args(&[]).is_empty());
    }
}
