//! Pure input model for `--control`: buttons, events, keysym tables, pixel mapping.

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
    pub fn from_browser(b: u8) -> Option<Self> {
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

pub fn unit(v: f64) -> f64 {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
