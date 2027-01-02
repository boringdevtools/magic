//! `type_text`: type or paste text into the window that had focus before the palette (plan
//! palette-7 U9). `plan` is pure (argv lists); `run` copies/spawns. Tools: `wtype` (Wayland, key
//! events), `ydotool` (needs a usable ydotoold socket). No tool = the text is copied instead.

use std::os::unix::net::UnixDatagram;
use std::process::{Command, Stdio};
use std::time::Duration;

use magic_sys::wlinput::{Probe, YdotoolSocket, find_ydotool_socket, ydotool_candidates};

use crate::proto::TypeHow;

use super::FxResult;

pub type Argv = Vec<String>;

/// Wait after the palette hid (unmap + one frame) before the first key.
pub const SETTLE: Duration = Duration::from_millis(60);

/// Which tools can act right now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tools {
    pub wtype: bool,
    /// `ydotool` installed and its socket usable.
    pub ydotool: bool,
}

impl Tools {
    pub fn any(self) -> bool {
        self.wtype || self.ydotool
    }
}

/// `[input] paste_key`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PasteKey {
    #[default]
    CtrlV,
    ShiftInsert,
    /// Terminals, see [`PasteKey::for_program`].
    CtrlShiftV,
}

impl PasteKey {
    /// `None` and `"ctrl+v"` = Ctrl+V; an unknown value is `Err` (a problem line).
    pub fn parse(s: Option<&str>) -> Result<PasteKey, String> {
        match s.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            None | Some("ctrl+v") => Ok(PasteKey::CtrlV),
            Some("shift+insert") => Ok(PasteKey::ShiftInsert),
            Some(_) => Err("palette.toml: input.paste_key: \"ctrl+v\" or \"shift+insert\"".into()),
        }
    }

    /// In a terminal Ctrl+V goes to the program in it, and Ctrl+Shift+V pastes text.
    fn for_program(self, app_id: &str) -> PasteKey {
        const TERMINALS: [&str; 9] = [
            "ghostty",
            "foot",
            "kitty",
            "alacritty",
            "term",
            "konsole",
            "ptyxis",
            "org.gnome.console",
            "com.cospace.scratch",
        ];
        let id = app_id.to_lowercase();
        match self {
            PasteKey::CtrlV if TERMINALS.iter().any(|t| id.contains(t)) => PasteKey::CtrlShiftV,
            key => key,
        }
    }

    /// For the window that had the focus before the palette; only cospace says which one that is.
    fn for_focused(self) -> PasteKey {
        if self != PasteKey::CtrlV || !magic_sys::cospace::detect() {
            return self;
        }
        let state = magic_sys::cospace::state().ok();
        let app_id = state.as_ref().and_then(|s| Some(&s.focused()?.app_id));
        app_id.map_or(self, |id| self.for_program(id))
    }
}

/// The argv lists to run, in order. For `Paste` the caller copies `text` first. `None` = no tool.
/// `wtype -s 500`: every run is a new virtual keyboard whose first key races its keymap.
pub fn plan(how: TypeHow, text: &str, tools: Tools, paste: PasteKey) -> Option<Vec<Argv>> {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Argv>();
    if tools.wtype {
        return Some(vec![match (how, paste) {
            (TypeHow::Type, _) => {
                let mut a = v(&["wtype", "-s", "500", "--"]);
                a.push(text.to_string());
                a
            }
            (TypeHow::Paste, PasteKey::CtrlV) => {
                v(&["wtype", "-s", "500", "-M", "ctrl", "v", "-m", "ctrl"])
            }
            (TypeHow::Paste, PasteKey::ShiftInsert) => v(&[
                "wtype", "-s", "500", "-M", "shift", "-k", "Insert", "-m", "shift",
            ]),
            (TypeHow::Paste, PasteKey::CtrlShiftV) => v(&[
                "wtype", "-s", "500", "-M", "ctrl", "-M", "shift", "v", "-m", "shift", "-m", "ctrl",
            ]),
        }]);
    }
    if tools.ydotool {
        return Some(vec![match (how, paste) {
            (TypeHow::Type, _) => {
                let mut a = v(&["ydotool", "type", "--"]);
                a.push(text.to_string());
                a
            }
            // evdev codes: ctrl 29, v 47, shift 42, insert 110
            (TypeHow::Paste, PasteKey::CtrlV) => {
                v(&["ydotool", "key", "29:1", "47:1", "47:0", "29:0"])
            }
            (TypeHow::Paste, PasteKey::ShiftInsert) => {
                v(&["ydotool", "key", "42:1", "110:1", "110:0", "42:0"])
            }
            (TypeHow::Paste, PasteKey::CtrlShiftV) => v(&[
                "ydotool", "key", "29:1", "42:1", "47:1", "47:0", "42:0", "29:0",
            ]),
        }]);
    }
    None
}

fn on_path(name: &str, path: &str) -> bool {
    std::env::split_paths(path).any(|d| d.join(name).is_file())
}

fn probe(p: &str) -> Probe {
    if !std::path::Path::new(p).exists() {
        return Probe::Absent;
    }
    let Ok(s) = UnixDatagram::unbound() else {
        return Probe::Stale;
    };
    match s.connect(p) {
        Ok(()) => Probe::Usable,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Probe::Denied,
        Err(_) => Probe::Stale,
    }
}

/// The usable ydotool socket, if any (candidates as in `magic share --control`).
pub fn ydotool_socket() -> Option<String> {
    let cands = ydotool_candidates(
        |k| std::env::var(k).ok(),
        Some(nix::unistd::getuid().as_raw()),
    );
    match find_ydotool_socket(&cands, probe) {
        YdotoolSocket::Usable(p) => Some(p),
        YdotoolSocket::NotUsable { .. } => None,
    }
}

/// Detect tools on `$PATH` (wtype needs a Wayland session).
pub fn detect() -> Tools {
    let path = std::env::var("PATH").unwrap_or_default();
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    Tools {
        wtype: wayland && on_path("wtype", &path),
        ydotool: on_path("ydotool", &path) && ydotool_socket().is_some(),
    }
}

/// True when `run` will copy `text` to the clipboard (Paste, or no tool: the fallback). The daemon
/// marks such copies so the clipboard history never records them.
pub fn will_copy(how: TypeHow, text: &str, tools: Tools, paste: PasteKey) -> bool {
    how == TypeHow::Paste || plan(how, text, tools, paste).is_none()
}

/// Result value for the plugin: `{"typed":true}` or `{"typed":false,"copied":true}`.
pub fn run(how: TypeHow, text: &str, paste: PasteKey) -> FxResult<serde_json::Value> {
    let paste = match how {
        TypeHow::Paste => paste.for_focused(),
        TypeHow::Type => paste,
    };
    run_with(how, text, paste, detect(), super::clip::copy)
}

/// Paste a copy in all its formats: the program takes the one it likes best.
pub fn paste_parts(
    parts: super::clip::Parts,
    text: &str,
    paste: PasteKey,
) -> FxResult<serde_json::Value> {
    let copy = |t: &str| super::clip::copy_parts(parts.clone(), t);
    run_with(TypeHow::Paste, text, paste.for_focused(), detect(), copy)
}

/// Paste `file` as `mime` (an image from the clipboard history): copy it, then the paste key,
/// like [`TypeHow::Paste`], and with Ctrl+V in a terminal too: there the program in it takes the
/// picture (Claude Code), the terminal cannot. No key tool = only copied (`{"typed":false,"copied":true}`).
pub fn paste_file(
    file: &std::path::Path,
    mime: &str,
    paste: PasteKey,
) -> FxResult<serde_json::Value> {
    run_with(TypeHow::Paste, "", paste, detect(), |_| {
        super::clip::copy_file(file, mime)
    })
}

/// `run` with injectable tools and copier. The copy happens now; the key events run on a thread
/// after [`SETTLE`] so the host can hide first.
pub fn run_with(
    how: TypeHow,
    text: &str,
    paste: PasteKey,
    tools: Tools,
    copy: impl Fn(&str) -> FxResult<()>,
) -> FxResult<serde_json::Value> {
    let Some(argvs) = plan(how, text, tools, paste) else {
        copy(text)?;
        return Ok(serde_json::json!({"typed": false, "copied": true}));
    };
    if how == TypeHow::Paste {
        copy(text)?;
    }
    let sock = tools.ydotool.then(ydotool_socket).flatten();
    std::thread::spawn(move || {
        std::thread::sleep(SETTLE);
        for a in argvs {
            let mut c = Command::new(&a[0]);
            c.args(&a[1..])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if let Some(s) = &sock {
                c.env("YDOTOOL_SOCKET", s);
            }
            if let Some(l) = utf8_ctype(|k| std::env::var(k).ok()) {
                c.env("LC_CTYPE", l);
            }
            let _ = c.status();
        }
    });
    Ok(serde_json::json!({"typed": true}))
}

/// `LC_CTYPE` to give the key tool when the daemon's locale is not UTF-8 (a bare systemd unit or
/// `env -i`): wtype rejects non-ASCII text under the C locale ("Failed to deencode input argv").
/// `None` = the effective locale (`LC_ALL` > `LC_CTYPE` > `LANG`) is UTF-8 already.
pub fn utf8_ctype(var: impl Fn(&str) -> Option<String>) -> Option<&'static str> {
    let eff = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|k| var(k).filter(|v| !v.is_empty()))
        .unwrap_or_default()
        .to_ascii_lowercase();
    if eff.contains("utf-8") || eff.contains("utf8") {
        None
    } else {
        Some("C.UTF-8")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: Tools = Tools {
        wtype: true,
        ydotool: false,
    };
    const Y: Tools = Tools {
        wtype: false,
        ydotool: true,
    };

    #[test]
    fn key_tool_gets_utf8_ctype_under_c_locale() {
        fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
            move |k| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        }
        assert_eq!(utf8_ctype(env(&[])), Some("C.UTF-8"));
        assert_eq!(utf8_ctype(env(&[("LANG", "C")])), Some("C.UTF-8"));
        assert_eq!(utf8_ctype(env(&[("LANG", "de_DE.UTF-8")])), None);
        assert_eq!(utf8_ctype(env(&[("LC_ALL", "en_US.utf8")])), None);
        // LC_ALL wins over a UTF-8 LANG
        let posix = env(&[("LC_ALL", "POSIX"), ("LANG", "en_US.UTF-8")]);
        assert_eq!(utf8_ctype(posix), Some("C.UTF-8"));
    }

    #[test]
    fn type_plan_wtype() {
        let p = plan(TypeHow::Type, "😀 -x", W, PasteKey::CtrlV).unwrap();
        assert_eq!(p, [["wtype", "-s", "500", "--", "😀 -x"]]);
    }

    #[test]
    fn type_plan_ydotool_socket() {
        // wtype wins when both exist; ydotool only counts with a usable socket.
        let both = Tools {
            wtype: true,
            ydotool: true,
        };
        assert_eq!(
            plan(TypeHow::Type, "a", both, PasteKey::CtrlV).unwrap()[0][0],
            "wtype"
        );
        assert_eq!(
            plan(TypeHow::Type, "a", Y, PasteKey::CtrlV).unwrap(),
            [["ydotool", "type", "--", "a"]]
        );
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s");
        assert_eq!(probe(p.to_str().unwrap()), Probe::Absent);
        let _l = UnixDatagram::bind(&p).unwrap();
        assert_eq!(probe(p.to_str().unwrap()), Probe::Usable);
    }

    #[test]
    fn paste_plan_ctrl_v_and_shift_insert() {
        let c = plan(TypeHow::Paste, "x", W, PasteKey::CtrlV).unwrap();
        assert_eq!(c[0].join(" "), "wtype -s 500 -M ctrl v -m ctrl");
        let s = plan(TypeHow::Paste, "x", W, PasteKey::ShiftInsert).unwrap();
        assert_eq!(s[0].join(" "), "wtype -s 500 -M shift -k Insert -m shift");
        let y = plan(TypeHow::Paste, "x", Y, PasteKey::ShiftInsert).unwrap();
        assert_eq!(y[0].join(" "), "ydotool key 42:1 110:1 110:0 42:0");
        assert_eq!(PasteKey::parse(None), Ok(PasteKey::CtrlV));
        assert_eq!(
            PasteKey::parse(Some("Shift+Insert")),
            Ok(PasteKey::ShiftInsert)
        );
        assert!(PasteKey::parse(Some("alt+v")).is_err());
    }

    #[test]
    fn terminals_paste_with_ctrl_shift_v() {
        for id in ["com.mitchellh.ghostty", "foot", "org.wezfurlong.wezterm"] {
            assert_eq!(PasteKey::CtrlV.for_program(id), PasteKey::CtrlShiftV);
            let set = PasteKey::ShiftInsert;
            assert_eq!(set.for_program(id), set, "what the user chose stays");
        }
        for id in ["google-chrome", "code", ""] {
            assert_eq!(PasteKey::CtrlV.for_program(id), PasteKey::CtrlV);
        }
        let p = plan(TypeHow::Paste, "x", W, PasteKey::CtrlShiftV).unwrap();
        let want = "wtype -s 500 -M ctrl -M shift v -m shift -m ctrl";
        assert_eq!(p[0].join(" "), want);
    }

    #[test]
    fn no_tool_copies_and_toasts() {
        let copied = std::cell::RefCell::new(String::new());
        let v = run_with(
            TypeHow::Type,
            "hi",
            PasteKey::CtrlV,
            Tools::default(),
            |t| {
                *copied.borrow_mut() = t.into();
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(v, serde_json::json!({"typed": false, "copied": true}));
        assert_eq!(*copied.borrow(), "hi");
    }

    #[test]
    fn type_text_copy_fallback_not_recorded() {
        let none = Tools::default();
        // No tool: any how copies. Paste copies even with a tool. Typing with a tool does not.
        assert!(will_copy(TypeHow::Type, "a", none, PasteKey::CtrlV));
        assert!(will_copy(TypeHow::Paste, "a", W, PasteKey::CtrlV));
        assert!(!will_copy(TypeHow::Type, "a", W, PasteKey::CtrlV));
    }

    #[test]
    fn cap_absent_without_tool() {
        assert!(!Tools::default().any());
        assert!(W.any() && Y.any());
        assert!(plan(TypeHow::Type, "a", Tools::default(), PasteKey::CtrlV).is_none());
    }
}
