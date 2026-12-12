//! Doctor lines for `magic doctor` (pure [`palette_lines`] over collected [`Facts`]): the
//! `magic-palette` binary, its runtime libraries with the distro package, layer shell yes/no, and
//! the compositor lines to bind the toggle (Hyprland legacy syntax; the Lua form is unverified, sway).
//!
//! Owner: T1.8 (docs/plans/palette-3-plan.md).

use std::path::{Path, PathBuf};

use crate::cmd::doctor::{Pm, Status, install_cmd};
use crate::cmd::share::wm::Wm;

pub const INSTALL: &str =
    "cargo install --locked --git https://github.com/boringdevtools/magic magic-palette";

/// Runtime libraries `magic-palette` loads on Linux: what, soname, packages (dnf, apt, pacman, brew).
pub const LIBS: &[(&str, &str, [&str; 4])] = &[
    (
        "fontconfig",
        "libfontconfig.so.1",
        ["fontconfig", "libfontconfig1", "fontconfig", ""],
    ),
    (
        "xkbcommon",
        "libxkbcommon.so.0",
        ["libxkbcommon", "libxkbcommon0", "libxkbcommon", ""],
    ),
    (
        "wayland-client",
        "libwayland-client.so.0",
        ["libwayland-client", "libwayland-client0", "wayland", ""],
    ),
];

/// Desktops whose compositor offers `zwlr_layer_shell_v1` (lowercase `XDG_CURRENT_DESKTOP` words).
const LAYER_DESKTOPS: &[&str] = &[
    "hyprland", "sway", "river", "niri", "kde", "wayfire", "labwc", "cosmic", "mango",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub os: String,
    pub binary: Option<PathBuf>,
    /// Sonames found (from `ldconfig -p` or the usual lib dirs).
    pub libs: Vec<String>,
    /// `XDG_CURRENT_DESKTOP`, lowercase.
    pub desktop: String,
    pub wayland: bool,
    pub wm: Option<Wm>,
}

/// Whether `ldconfig -p` output lists `soname`.
pub fn has_soname(ldconfig: &str, soname: &str) -> bool {
    ldconfig
        .lines()
        .any(|l| l.split_whitespace().next() == Some(soname))
}

/// Layer shell on this desktop: `Some(true/false)` on Wayland, `None` elsewhere.
pub fn layer_shell(f: &Facts) -> Option<bool> {
    if !f.wayland {
        return None;
    }
    Some(
        f.wm.is_some()
            || f.desktop
                .split(':')
                .any(|d| LAYER_DESKTOPS.contains(&d.trim())),
    )
}

/// (status, message, fix) for the palette section.
pub fn palette_lines(f: &Facts, pm: Pm) -> Vec<(Status, String, String)> {
    let mut v = Vec::new();
    match &f.binary {
        Some(p) => v.push((
            Status::Ok,
            format!("magic-palette: {}", p.display()),
            String::new(),
        )),
        None => v.push((
            Status::Warn,
            "magic-palette not found (the palette window; `magic palette query` works without it)"
                .to_string(),
            INSTALL.to_string(),
        )),
    }
    if f.os == "linux" {
        for (what, soname, pkgs) in LIBS {
            if f.libs.iter().any(|l| l == soname) {
                v.push((Status::Ok, format!("{what} ({soname})"), String::new()));
            } else {
                v.push((
                    Status::Warn,
                    format!("{what} not found ({soname})"),
                    install_cmd(pm, pkgs)
                        .unwrap_or_else(|| format!("install {what} with your package manager")),
                ));
            }
        }
        let shell = match layer_shell(f) {
            Some(true) => "layer shell: yes (overlay panel)".to_string(),
            Some(false) => format!(
                "layer shell: no ({}): a normal window (winit); bind the toggle in your desktop's shortcut settings",
                if f.desktop.is_empty() {
                    "unknown desktop"
                } else {
                    &f.desktop
                }
            ),
            None => "X11 or no display: a normal window (winit)".to_string(),
        };
        v.push((Status::Ok, shell, String::new()));
    }
    let conf: &[&str] = match f.wm {
        Some(Wm::Hypr) => &[
            "hyprland.conf: bind = SUPER, SPACE, exec, magic palette toggle",
            "hyprland.conf: layerrule = blur, magic-palette",
            "hyprland.conf: windowrulev2 = float, title:^(kaihuman-braindump)$",
            "Lua config: the same as hl.* calls (unverified)",
        ],
        Some(Wm::Sway) => &[
            "sway config: bindsym $mod+space exec magic palette toggle",
            "sway config: for_window [title=\"^kaihuman-braindump$\"] floating enable",
        ],
        None => &[],
    };
    v.extend(
        conf.iter()
            .map(|l| (Status::Ok, l.to_string(), String::new())),
    );
    v
}

const LIB_DIRS: &[&str] = &[
    "/usr/lib64",
    "/usr/lib",
    "/lib64",
    "/lib",
    "/usr/lib/x86_64-linux-gnu",
    "/usr/lib/aarch64-linux-gnu",
    "/lib/x86_64-linux-gnu",
    "/lib/aarch64-linux-gnu",
];

fn ldconfig() -> String {
    ["ldconfig", "/sbin/ldconfig", "/usr/sbin/ldconfig"]
        .iter()
        .find_map(|c| {
            std::process::Command::new(c)
                .arg("-p")
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
        })
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

impl Facts {
    /// `binary` = `magic-palette` next to `exe`, then on `$PATH`.
    pub fn collect(exe: &Path, which: &dyn Fn(&str) -> Option<PathBuf>) -> Facts {
        let os = std::env::consts::OS.to_string();
        let beside = exe.with_file_name("magic-palette");
        let binary = beside
            .is_file()
            .then_some(beside)
            .or_else(|| which("magic-palette"));
        let mut libs = Vec::new();
        if os == "linux" {
            let ld = ldconfig();
            for (_, soname, _) in LIBS {
                let found = has_soname(&ld, soname)
                    || LIB_DIRS.iter().any(|d| Path::new(d).join(soname).exists());
                if found {
                    libs.push(soname.to_string());
                }
            }
        }
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        Facts {
            os,
            binary,
            libs,
            desktop: var("XDG_CURRENT_DESKTOP").to_lowercase(),
            wayland: !var("WAYLAND_DISPLAY").is_empty(),
            wm: Wm::detect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_libs() -> Vec<String> {
        LIBS.iter().map(|l| l.1.to_string()).collect()
    }

    fn msgs(v: &[(Status, String, String)]) -> Vec<&str> {
        v.iter().map(|x| x.1.as_str()).collect()
    }

    #[test]
    fn palette_doctor_hyprland_all_good() {
        let f = Facts {
            os: "linux".into(),
            binary: Some("/usr/bin/magic-palette".into()),
            libs: all_libs(),
            desktop: "hyprland".into(),
            wayland: true,
            wm: Some(Wm::Hypr),
        };
        let v = palette_lines(&f, Pm::Dnf);
        assert!(v.iter().all(|x| x.0 == Status::Ok), "{v:?}");
        let m = msgs(&v);
        assert!(m.contains(&"layer shell: yes (overlay panel)"));
        assert!(m.contains(&"hyprland.conf: bind = SUPER, SPACE, exec, magic palette toggle"));
        assert!(m.contains(&"hyprland.conf: layerrule = blur, magic-palette"));
        assert!(m.contains(&"hyprland.conf: windowrulev2 = float, title:^(kaihuman-braindump)$"));
    }

    #[test]
    fn palette_doctor_fixes() {
        let f = Facts {
            os: "linux".into(),
            binary: None,
            libs: vec!["libxkbcommon.so.0".into()],
            desktop: "gnome".into(),
            wayland: true,
            wm: None,
        };
        let v = palette_lines(&f, Pm::Apt);
        assert_eq!(v[0].0, Status::Warn);
        assert_eq!(v[0].2, INSTALL);
        let fc = v.iter().find(|x| x.1.starts_with("fontconfig")).unwrap();
        assert_eq!(
            (fc.0, fc.2.as_str()),
            (Status::Warn, "sudo apt install libfontconfig1")
        );
        let wl = v.iter().find(|x| x.1.starts_with("wayland")).unwrap();
        assert_eq!(wl.2, "sudo apt install libwayland-client0");
        assert!(v.iter().any(|x| x.1.starts_with("layer shell: no (gnome)")));
        // sway lines
        let s = Facts {
            wm: Some(Wm::Sway),
            desktop: "sway".into(),
            ..f.clone()
        };
        let m = palette_lines(&s, Pm::Pacman);
        assert!(msgs(&m).contains(&"sway config: bindsym $mod+space exec magic palette toggle"));
        assert!(
            msgs(&m).contains(
                &"sway config: for_window [title=\"^kaihuman-braindump$\"] floating enable"
            )
        );
        let fc = m.iter().find(|x| x.1.starts_with("fontconfig")).unwrap();
        assert_eq!(fc.2, "sudo pacman -S fontconfig");
        // macOS: binary only
        let mac = Facts {
            os: "macos".into(),
            ..Facts::default()
        };
        assert_eq!(palette_lines(&mac, Pm::Brew).len(), 1);
        // X11
        let x = Facts {
            wayland: false,
            ..f
        };
        assert!(
            msgs(&palette_lines(&x, Pm::Apt))
                .iter()
                .any(|m| m.starts_with("X11"))
        );
    }

    #[test]
    fn palette_doctor_ldconfig_parse() {
        let out = "3 libs found in cache `/etc/ld.so.cache'\n\tlibxkbcommon.so.0 (libc6,x86-64) => /lib/x86_64-linux-gnu/libxkbcommon.so.0\n\tlibfontconfig.so.1 (libc6,x86-64) => /x\n";
        assert!(has_soname(out, "libxkbcommon.so.0"));
        assert!(has_soname(out, "libfontconfig.so.1"));
        assert!(!has_soname(out, "libwayland-client.so.0"));
        assert!(!has_soname(out, "libxkbcommon.so"));
    }
}
