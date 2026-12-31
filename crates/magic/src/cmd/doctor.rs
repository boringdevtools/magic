//! `magic doctor`: check PATH, alias symlinks, shell integration and optional tool deps.

use super::update::{ALIASES, refresh_links};
use std::io::{IsTerminal, Write};

/// println! that ignores a closed pipe (`magic doctor | head`).
macro_rules! out {
    () => { let _ = writeln!(std::io::stdout()); };
    ($($t:tt)*) => { let _ = writeln!(std::io::stdout(), $($t)*); };
}
use super::share::wlinput::{Probe, YdotoolSocket, detect_socket, socket_problem, uid_gid};
use super::share::wm::Wm;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pm {
    Dnf,
    Apt,
    Pacman,
    Brew,
    Unknown,
}

/// Pick a package manager from os-release `ID`/`ID_LIKE` words (or macOS).
pub fn detect_pm(os: &str, os_release: &str) -> Pm {
    if os == "macos" {
        return Pm::Brew;
    }
    let words: Vec<String> = os_release
        .lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            matches!(k, "ID" | "ID_LIKE").then(|| v.trim_matches('"').to_string())
        })
        .flat_map(|v| v.split_whitespace().map(str::to_string).collect::<Vec<_>>())
        .collect();
    let has = |n: &[&str]| words.iter().any(|w| n.contains(&w.as_str()));
    if has(&["fedora", "rhel", "centos", "rocky", "almalinux"]) {
        Pm::Dnf
    } else if has(&["debian", "ubuntu", "linuxmint", "pop"]) {
        Pm::Apt
    } else if has(&["arch", "manjaro", "endeavouros"]) {
        Pm::Pacman
    } else {
        Pm::Unknown
    }
}

struct Dep {
    /// Any one of these binaries satisfies the dep.
    bins: &'static [&'static str],
    what: &'static str,
    /// (dnf, apt, pacman, brew); empty = not packaged there.
    pkgs: [&'static str; 4],
    linux_only: bool,
}

struct Tool {
    name: &'static str,
    deps: &'static [Dep],
}

const TOOLS: &[Tool] = &[
    Tool {
        name: "drive (encrypted folder sync)",
        deps: &[
            Dep {
                bins: &["rclone"],
                what: "rclone (1.76.0 or newer)",
                pkgs: ["rclone", "rclone", "rclone", "rclone"],
                linux_only: false,
            },
            Dep {
                bins: &["inotifywait"],
                what: "inotifywait (change events; else interval-only)",
                pkgs: ["inotify-tools", "inotify-tools", "inotify-tools", ""],
                linux_only: true,
            },
            Dep {
                bins: &["systemctl"],
                what: "systemctl (drive install)",
                pkgs: ["systemd", "systemd", "systemd", ""],
                linux_only: true,
            },
        ],
    },
    Tool {
        name: "bt (terminal in the browser)",
        deps: &[
            Dep {
                bins: &["ttyd"],
                what: "ttyd",
                pkgs: ["ttyd", "ttyd", "ttyd", "ttyd"],
                linux_only: false,
            },
            Dep {
                bins: &["tmux"],
                what: "tmux",
                pkgs: ["tmux", "tmux", "tmux", "tmux"],
                linux_only: false,
            },
        ],
    },
    Tool {
        name: "share (window/screen in the browser)",
        deps: &[
            Dep {
                bins: &["ffmpeg"],
                what: "ffmpeg (X11 capture)",
                pkgs: ["ffmpeg-free", "ffmpeg", "ffmpeg", "ffmpeg"],
                linux_only: false,
            },
            Dep {
                bins: &["gst-launch-1.0"],
                what: "gst-launch (Wayland portal capture)",
                pkgs: [
                    "gstreamer1 pipewire-gstreamer",
                    "gstreamer1.0-tools gstreamer1.0-pipewire",
                    "gstreamer gst-plugin-pipewire",
                    "",
                ],
                linux_only: true,
            },
            Dep {
                bins: &["pipewire"],
                what: "pipewire",
                pkgs: ["pipewire", "pipewire", "pipewire", ""],
                linux_only: true,
            },
            Dep {
                bins: &[
                    "xdg-desktop-portal",
                    "/usr/libexec/xdg-desktop-portal",
                    "/usr/lib/xdg-desktop-portal",
                ],
                what: "xdg-desktop-portal (plus your desktop's backend)",
                pkgs: [
                    "xdg-desktop-portal",
                    "xdg-desktop-portal",
                    "xdg-desktop-portal",
                    "",
                ],
                linux_only: true,
            },
            Dep {
                bins: &["xdotool"],
                what: "xdotool (--control on X11)",
                pkgs: ["xdotool", "xdotool", "xdotool", "xdotool"],
                linux_only: true,
            },
            Dep {
                bins: &["xwininfo"],
                what: "xwininfo (window picking on X11)",
                pkgs: ["xwininfo", "x11-utils", "xorg-xwininfo", ""],
                linux_only: true,
            },
            Dep {
                bins: &["grim"],
                what: "grim (wlroots screenshots)",
                pkgs: ["grim", "grim", "grim", ""],
                linux_only: true,
            },
        ],
    },
    Tool {
        name: "ss (screenshot)",
        deps: &[
            Dep {
                bins: &["grim"],
                what: "grim (capture)",
                pkgs: ["grim", "grim", "grim", ""],
                linux_only: true,
            },
            Dep {
                bins: &["slurp"],
                what: "slurp (region and window picking)",
                pkgs: ["slurp", "slurp", "slurp", ""],
                linux_only: true,
            },
            Dep {
                bins: &["wl-copy", "xclip"],
                what: "wl-copy (clipboard; xclip on X11)",
                pkgs: ["wl-clipboard", "wl-clipboard", "wl-clipboard", ""],
                linux_only: true,
            },
            Dep {
                bins: &["tesseract"],
                what: "tesseract (`shot text`: letters)",
                pkgs: [
                    "tesseract tesseract-langpack-deu",
                    "tesseract-ocr",
                    "tesseract tesseract-data-eng",
                    "",
                ],
                linux_only: true,
            },
            Dep {
                bins: &["zbarimg"],
                what: "zbarimg (`shot text`: QR codes)",
                pkgs: ["zbar", "zbar-tools", "zbar", ""],
                linux_only: true,
            },
            Dep {
                bins: &["wf-recorder"],
                what: "wf-recorder (`magic record`)",
                pkgs: ["wf-recorder", "wf-recorder", "wf-recorder", ""],
                linux_only: true,
            },
        ],
    },
    Tool {
        name: "bk (backup)",
        deps: &[
            Dep {
                bins: &["7za", "7zz", "7z"],
                what: "7za (archives)",
                pkgs: ["p7zip p7zip-plugins", "p7zip-full", "p7zip", "p7zip"],
                linux_only: false,
            },
            Dep {
                bins: &["rclone"],
                what: "rclone (only for `remote` uploads)",
                pkgs: ["rclone", "rclone", "rclone", "rclone"],
                linux_only: false,
            },
        ],
    },
    Tool {
        name: "sy (sync)",
        deps: &[
            Dep {
                bins: &["rclone", "rsync"],
                what: "rclone or rsync",
                pkgs: ["rclone", "rclone", "rclone", "rclone"],
                linux_only: false,
            },
            Dep {
                bins: &["inotifywait"],
                what: "inotifywait (watch for changes)",
                pkgs: ["inotify-tools", "inotify-tools", "inotify-tools", ""],
                linux_only: true,
            },
        ],
    },
    Tool {
        name: "pp (power profiles)",
        deps: &[Dep {
            bins: &["powerprofilesctl", "tuned-adm"],
            what: "powerprofilesctl or tuned-adm",
            pkgs: [
                "power-profiles-daemon",
                "power-profiles-daemon",
                "power-profiles-daemon",
                "",
            ],
            linux_only: true,
        }],
    },
];

pub fn install_cmd(pm: Pm, pkgs: &[&str; 4]) -> Option<String> {
    let (idx, prefix) = match pm {
        Pm::Dnf => (0, "sudo dnf install"),
        Pm::Apt => (1, "sudo apt install"),
        Pm::Pacman => (2, "sudo pacman -S"),
        Pm::Brew => (3, "brew install"),
        Pm::Unknown => return None,
    };
    (!pkgs[idx].is_empty()).then(|| format!("{prefix} {}", pkgs[idx]))
}

fn find_in(path_var: &str, name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return Path::new(name).exists().then(|| PathBuf::from(name));
    }
    std::env::split_paths(path_var)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn which(name: &str) -> Option<PathBuf> {
    find_in(&std::env::var("PATH").unwrap_or_default(), name)
}

/// rc files that load integration for `shell`, and whether any contains `magic init`.
pub fn rc_candidates(shell: &str, home: &Path) -> Vec<PathBuf> {
    match shell {
        "zsh" => vec![
            home.join(".zshrc"),
            home.join(".zprofile"),
            home.join(".zshenv"),
        ],
        "fish" => vec![home.join(".config/fish/config.fish")],
        _ => vec![
            home.join(".bashrc"),
            home.join(".bash_profile"),
            home.join(".profile"),
        ],
    }
}

pub fn has_integration(text: &str) -> bool {
    text.lines()
        .any(|l| !l.trim_start().starts_with('#') && l.contains("magic init"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
}

fn pkg_fix(pm: Pm, pkgs: [&str; 4], bin: &str) -> String {
    install_cmd(pm, &pkgs).unwrap_or_else(|| format!("install `{bin}` with your package manager"))
}

/// Minimum rclone for `drive` (bisync fixes).
const DRIVE_RCLONE_MIN: (u64, u64, u64) = (1, 76, 0);

/// Parses the first line of `rclone version` (`rclone v1.60.1-DEV`).
pub fn parse_rclone_version(text: &str) -> Option<(u64, u64, u64)> {
    let v = text
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .strip_prefix('v')?;
    let mut it = v.split('.').map(|p| {
        p.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u64>()
            .ok()
    });
    Some((it.next()??, it.next()??, it.next()??))
}

/// Rows (status, "message: fix") for the `drive` checks.
pub fn drive_lines(
    have: &dyn Fn(&str) -> bool,
    rclone_version: Option<&str>,
    max_user_watches: Option<u64>,
    dirs: Option<u64>,
    pm: Pm,
) -> Vec<(Status, String)> {
    let mut v = Vec::new();
    if !have("rclone") {
        let fix = pkg_fix(pm, ["rclone", "rclone", "rclone", "rclone"], "rclone");
        v.push((
            Status::Warn,
            format!("rclone not found (drive needs 1.76.0 or newer): {fix}"),
        ));
    } else {
        match rclone_version.and_then(parse_rclone_version) {
            Some(x) if x >= DRIVE_RCLONE_MIN => {
                v.push((Status::Ok, format!("rclone {}.{}.{}", x.0, x.1, x.2)));
            }
            Some(x) => v.push((
                Status::Warn,
                format!(
                    "rclone {}.{}.{} is too old, drive needs 1.76.0 or newer: install a current release from rclone.org",
                    x.0, x.1, x.2
                ),
            )),
            None => v.push((Status::Warn, "rclone version unreadable, drive needs 1.76.0 or newer".into())),
        }
    }
    if have("inotifywait") {
        v.push((Status::Ok, "inotifywait".into()));
    } else {
        let fix = pkg_fix(
            pm,
            ["inotify-tools", "inotify-tools", "inotify-tools", ""],
            "inotifywait",
        );
        v.push((
            Status::Warn,
            format!("inotifywait not found, drive runs interval-only: {fix}"),
        ));
    }
    if let (Some(w), Some(d)) = (max_user_watches, dirs) {
        if w < d {
            v.push((
                Status::Warn,
                format!("fs.inotify.max_user_watches {w} is below {d} watched directories: sudo sysctl fs.inotify.max_user_watches={}", (d * 2).max(65536)),
            ));
        } else {
            v.push((
                Status::Ok,
                format!("fs.inotify.max_user_watches {w} for {d} directories"),
            ));
        }
    }
    v
}

/// Rows for `mon` and `au`. `wlr`: a Wayland desktop other than Hyprland.
pub fn device_lines(
    have: &dyn Fn(&str) -> bool,
    installed: &dyn Fn(&str) -> bool,
    wlr: bool,
    pm: Pm,
) -> Vec<(Status, String, String)> {
    let mut v = Vec::new();
    let mut tool = |bin: &str, what: &str, pkgs: [&str; 4]| {
        v.push(if have(bin) {
            (Status::Ok, format!("{bin} ({what})"), String::new())
        } else {
            let msg = format!("{bin} missing: {what}");
            (Status::Warn, msg, pkg_fix(pm, pkgs, bin))
        });
    };
    if wlr {
        tool("wlr-randr", "mon on this desktop", ["wlr-randr"; 4]);
    }
    tool(
        "pactl",
        "au",
        ["pulseaudio-utils", "pulseaudio-utils", "libpulse", ""],
    );
    for (name, what) in [("monitors", "mon"), ("audio", "au")] {
        v.push(if installed(name) {
            let msg = format!("magic-{name}.service (reacts to plugging)");
            (Status::Ok, msg, String::new())
        } else {
            (
                Status::Warn,
                format!("{what} does not react to plugging yet"),
                format!("{what} install"),
            )
        });
    }
    v
}

/// Rows for `media`. `encoders`: the output of `ffmpeg -encoders`.
pub fn media_lines(
    have: &dyn Fn(&str) -> bool,
    encoders: &str,
    pm: Pm,
) -> Vec<(Status, String, String)> {
    use super::media::{Encoder, h264_encoder};
    let mut v = Vec::new();
    let im = ["magick", "convert"].into_iter().find(|b| have(b));
    v.push(match im {
        Some(b) => (Status::Ok, format!("ImageMagick ({b})"), String::new()),
        None => (
            Status::Warn,
            "ImageMagick missing: pictures".into(),
            pkg_fix(
                pm,
                ["ImageMagick", "imagemagick", "imagemagick", "imagemagick"],
                "magick",
            ),
        ),
    });
    if !have("ffmpeg") || !have("ffprobe") {
        v.push((
            Status::Warn,
            "ffmpeg missing: videos".into(),
            pkg_fix(pm, ["ffmpeg-free", "ffmpeg", "ffmpeg", "ffmpeg"], "ffmpeg"),
        ));
        return v;
    }
    let full = if pm == Pm::Dnf {
        "enable RPM Fusion (rpmfusion.org/Configuration), then: sudo dnf swap ffmpeg-free ffmpeg --allowerasing"
    } else {
        "install an ffmpeg with libx264"
    };
    v.push(match h264_encoder(encoders) {
        Some(Encoder::X264) => (Status::Ok, "ffmpeg with x264".into(), String::new()),
        Some(Encoder::OpenH264) => (
            Status::Warn,
            "ffmpeg without x264: videos work, but look a little worse at the same size".into(),
            full.into(),
        ),
        None => (
            Status::Warn,
            "ffmpeg cannot write H.264: no small, trim or convert for videos".into(),
            full.into(),
        ),
    });
    v
}

/// Rows (status, message, fix) for `magic search`.
pub fn search_lines(f: &super::search::Facts, pm: Pm) -> Vec<(Status, String, String)> {
    let row = |ok: bool, good: String, bad: &str, fix: String| {
        if ok {
            (Status::Ok, good, String::new())
        } else {
            (Status::Warn, bad.to_owned(), fix)
        }
    };
    vec![
        row(
            f.claude,
            "claude (writes the answers)".into(),
            "claude not found: pages, but no answers",
            "install Claude Code: https://claude.com/claude-code".into(),
        ),
        row(
            f.account.is_ok(),
            format!(
                "Claude account of a new search: {}",
                f.account.as_deref().unwrap_or_default()
            ),
            f.account.as_ref().err().map_or("", |e| e),
            "a [[profile]] in ~/.config/magic/claude.toml".into(),
        ),
        row(
            f.pdf,
            "pdftotext (reads PDFs)".into(),
            "pdftotext not found: PDFs are not read",
            pkg_fix(
                pm,
                ["poppler-utils", "poppler-utils", "poppler", "poppler"],
                "pdftotext",
            ),
        ),
        row(
            f.origin.is_some(),
            format!(
                "{} searches, kept in {}",
                f.searches,
                f.origin.as_deref().unwrap_or_default()
            ),
            "the searches are only on this computer",
            "magic search init".into(),
        ),
    ]
}

/// Rows (status, message, fix) for the `tx` (transcribe) checks.
pub fn transcribe_lines(
    f: &super::transcribe::Facts,
    have: &dyn Fn(&str) -> bool,
    pm: Pm,
) -> Vec<(Status, String, String)> {
    let mut v = Vec::new();
    let mut row = |ok: bool, good: String, bad: String, fix: String| {
        v.push(if ok {
            (Status::Ok, good, String::new())
        } else {
            (Status::Warn, bad, fix)
        });
    };
    row(
        f.cli_ok,
        format!("whisper-cli ({})", f.whisper_cli.display()),
        format!("whisper-cli not found at {}", f.whisper_cli.display()),
        "build whisper.cpp there (cmake -B build && cmake --build build) or set whisper_dir in transcribe.toml".into(),
    );
    row(
        f.model_ok,
        format!("model ({})", f.model.display()),
        format!("model not found at {}", f.model.display()),
        "download a ggml model (models/download-ggml-model.sh base.en) or set model in transcribe.toml".into(),
    );
    match &f.recorder {
        Ok(r) => row(true, format!("recorder {r}"), String::new(), String::new()),
        Err(e) => row(
            false,
            String::new(),
            e.clone(),
            pkg_fix(
                pm,
                ["pulseaudio-utils", "pulseaudio-utils", "libpulse", ""],
                "parecord",
            ),
        ),
    }
    for (bin, what, pkgs) in [
        (
            "wl-copy",
            "wl-copy (copy the text)",
            ["wl-clipboard", "wl-clipboard", "wl-clipboard", ""],
        ),
        (
            "wtype",
            "wtype (type the text)",
            ["wtype", "wtype", "wtype", ""],
        ),
    ] {
        row(
            have(bin),
            what.into(),
            format!("{bin} not found"),
            pkg_fix(pm, pkgs, bin),
        );
    }
    v
}

/// Rows (status, message, fix) for the `vo` (voice) checks.
pub fn voice_lines(
    f: &super::voice::Facts,
    have: &dyn Fn(&str) -> bool,
    pm: Pm,
) -> Vec<(Status, String, String)> {
    let mut v = Vec::new();
    let mut row = |ok: bool, good: String, bad: String, fix: String| {
        v.push(if ok {
            (Status::Ok, good, String::new())
        } else {
            (Status::Warn, bad, fix)
        });
    };
    row(
        have("uv"),
        "uv".into(),
        "uv not found".into(),
        // Not packaged for apt.
        install_cmd(pm, &["uv", "", "uv", "uv"]).unwrap_or_else(|| {
            "see https://docs.astral.sh/uv/getting-started/installation/".into()
        }),
    );
    row(
        have("ffmpeg"),
        "ffmpeg".into(),
        "ffmpeg not found".into(),
        pkg_fix(pm, ["ffmpeg", "ffmpeg", "ffmpeg", "ffmpeg"], "ffmpeg"),
    );
    match &f.recorder {
        Ok(r) => row(true, format!("recorder {r}"), String::new(), String::new()),
        Err(e) => row(
            false,
            String::new(),
            e.clone(),
            pkg_fix(
                pm,
                ["pulseaudio-utils", "pulseaudio-utils", "libpulse", "ffmpeg"],
                "parecord",
            ),
        ),
    }
    row(
        f.installed,
        "environment and model".into(),
        "environment and model missing or from another version".into(),
        "magic voice setup".into(),
    );
    let (n, name) = (f.voices, &f.default);
    let (bad, fix) = if n == 0 {
        ("no voices".into(), "magic voice add <name> --lang en")
    } else {
        let default = match name.as_str() {
            "" => "none set".into(),
            _ => format!("{name} does not exist"),
        };
        (
            format!("voices: {n}, default: {default}"),
            "set voice in voice.toml to a name from magic voice list",
        )
    };
    row(
        f.default_ok,
        format!("voices: {n}, default: {name}"),
        bad,
        fix.into(),
    );
    v
}

/// What the `drop` checks read. The drop key is never read.
pub struct DropFacts {
    /// Any state file of `magic drop setup` exists.
    pub set_up: bool,
    /// Everything `drop run` needs is there and fits together.
    pub complete: bool,
    /// The certificate's notAfter in Unix seconds; `None` = unreadable.
    pub expires: Option<u64>,
    pub now: u64,
    pub port: u16,
    /// Whether avahi-daemon runs; `None` where `.local` needs no daemon (macOS).
    pub avahi: Option<bool>,
    pub firewalld: bool,
    pub ufw: bool,
    pub qrencode: bool,
}

/// Rows (status, message, fix) for the `drop` checks.
pub fn drop_lines(f: &DropFacts, pm: Pm) -> Vec<(Status, String, String)> {
    let ok = |msg: String| (Status::Ok, msg, String::new());
    let warn = |msg: String, fix: String| (Status::Warn, msg, fix);
    if !f.set_up {
        return vec![ok("not set up (to receive files: magic drop setup)".into())];
    }
    // `setup` replaces a certificate that does not verify, and keeps the key.
    let redo =
        "magic drop setup (with the same --host options), then install the new CA on the phone";
    let mut v = Vec::new();
    v.push(match f.expires.map(|end| end.saturating_sub(f.now)) {
        None => warn("certificate unreadable".into(), redo.into()),
        Some(0) => warn("certificate expired".into(), redo.into()),
        Some(left) if left < 30 * 86_400 => warn(
            format!("certificate expires in {} days", left / 86_400),
            "magic drop setup --force (with the same --host options): new CA to install on the phone, and a new key".into(),
        ),
        Some(left) => ok(format!("certificate expires in {} days", left / 86_400)),
    });
    if !f.complete {
        v.push(warn("setup incomplete".into(), "magic drop setup".into()));
    }
    match f.avahi {
        Some(true) => v.push(ok("avahi-daemon running (.local name)".into())),
        Some(false) => {
            let pkgs = ["avahi", "avahi-daemon", "avahi", ""];
            v.push(warn(
                "avahi-daemon not running, the phone cannot find the .local name".into(),
                format!(
                    "sudo systemctl enable --now avahi-daemon (not installed: {})",
                    pkg_fix(pm, pkgs, "avahi-daemon")
                ),
            ));
        }
        None => {}
    }
    let port = f.port;
    if f.firewalld {
        v.push(ok(format!(
            "firewalld is active; if the phone cannot connect: sudo firewall-cmd --add-port={port}/tcp --permanent && sudo firewall-cmd --reload"
        )));
    }
    if f.ufw {
        v.push(ok(format!(
            "ufw is active; if the phone cannot connect: sudo ufw allow {port}/tcp"
        )));
    }
    v.push(if f.qrencode {
        ok("qrencode (QR code in setup)".into())
    } else {
        warn(
            "qrencode not found (optional: QR code in setup)".into(),
            pkg_fix(pm, ["qrencode"; 4], "qrencode"),
        )
    });
    v
}

/// `ENABLED=yes` in `/etc/ufw/ufw.conf` (the unit is active even when ufw is off).
fn ufw_enabled(conf: &str) -> bool {
    conf.lines().any(|l| l.trim() == "ENABLED=yes")
}

/// The CA, the key hash and a private key that belongs to the certificate.
fn drop_complete(paths: &super::drop::config::Paths) -> bool {
    paths.ca().is_file() && paths.auth().is_file() && super::drop::tls::server_config(paths).is_ok()
}

/// `None` without an absolute `HOME`.
fn drop_facts(have: &dyn Fn(&str) -> bool) -> Option<DropFacts> {
    use super::drop::{config, tls};
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())?;
    // The same fallbacks as `cmd/drop.rs`: relative XDG values are ignored.
    let xdg = |var: &str, fallback: &str| {
        std::env::var_os(var)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(fallback))
    };
    let paths = config::Paths {
        state: xdg("XDG_STATE_HOME", ".local/state").join("magic/drop"),
    };
    let toml = xdg("XDG_CONFIG_HOME", ".config").join("magic/drop.toml");
    let port = config::parse(&std::fs::read_to_string(toml).unwrap_or_default())
        .0
        .port;
    let set_up = [paths.ca(), paths.cert(), paths.auth()]
        .iter()
        .any(|p| p.exists());
    // Nothing to probe before `setup`.
    let linux = set_up && cfg!(target_os = "linux");
    let active = |unit: &str| {
        linux && have("systemctl") && probe("systemctl", &["is-active", unit]).is_some()
    };
    Some(DropFacts {
        set_up,
        complete: drop_complete(&paths),
        expires: tls::expires(&paths).ok(),
        now: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        port,
        // The pid file covers systems without systemd.
        avahi: linux.then(|| active("avahi-daemon") || Path::new("/run/avahi-daemon/pid").exists()),
        firewalld: active("firewalld"),
        ufw: linux && std::fs::read_to_string("/etc/ufw/ufw.conf").is_ok_and(|t| ufw_enabled(&t)),
        qrencode: have("qrencode"),
    })
}

/// Lines (status, message, fix) for the `share --control` checks on Hyprland/sway.
pub fn share_control_lines(
    wm: Wm,
    have: &dyn Fn(&str) -> bool,
    sock: &YdotoolSocket,
    pm: Pm,
    ids: Option<(u32, u32)>,
) -> Vec<(Status, String, String)> {
    let mut v = Vec::new();
    if have("wtype") {
        v.push((Status::Ok, "wtype (keyboard)".to_string(), String::new()));
    } else {
        v.push((
            Status::Warn,
            "wtype not found (keyboard)".to_string(),
            pkg_fix(pm, ["wtype", "wtype", "wtype", ""], "wtype"),
        ));
    }
    if wm == Wm::Sway {
        v.push((
            Status::Ok,
            "mouse: built-in (swaymsg seat - cursor)".to_string(),
            String::new(),
        ));
        return v;
    }
    let (ydotool, wlrctl) = (have("ydotool"), have("wlrctl"));
    let own = ids.map_or("<uid>:<gid>".to_string(), |(u, g)| format!("{u}:{g}"));
    let override_fix = format!(
        "sudo systemctl edit ydotool, add `[Service]` `ExecStart=` `ExecStart=/usr/bin/ydotoold --socket-path=/tmp/.ydotool_socket --socket-own={own}`, then sudo systemctl restart ydotool"
    );
    let socket_fix = |tried: &[(String, Probe)]| {
        if tried.iter().any(|(_, p)| *p == Probe::Denied) {
            override_fix.clone()
        } else {
            format!(
                "sudo systemctl enable --now ydotool (Fedora: then {override_fix}); or per user: add KERNEL==\"uinput\", GROUP=\"input\", MODE=\"0660\", OPTIONS+=\"static_node=uinput\" to /etc/udev/rules.d/80-uinput.rules, sudo usermod -aG input $USER, log in again, run `ydotoold &` (socket in $XDG_RUNTIME_DIR)"
            )
        }
    };
    match sock {
        YdotoolSocket::Usable(p) if ydotool => {
            v.push((
                Status::Ok,
                format!("mouse: ydotool, socket {p}"),
                String::new(),
            ));
            v.push((
                Status::Ok,
                format!(
                    "by hand: export YDOTOOL_SOCKET={p} (magic sets it for its own ydotool calls)"
                ),
                String::new(),
            ));
        }
        _ => {
            let problem = match sock {
                YdotoolSocket::NotUsable { tried } if ydotool => {
                    Some((socket_problem(tried), socket_fix(tried)))
                }
                _ => None,
            };
            if wlrctl {
                v.push((
                    Status::Ok,
                    "mouse: wlrctl (click on release only, no drag)".to_string(),
                    String::new(),
                ));
                if let Some((m, f)) = problem {
                    v.push((
                        Status::Warn,
                        format!("ydotool unusable: {m} (drag needs it)"),
                        f,
                    ));
                } else if !ydotool {
                    v.push((
                        Status::Warn,
                        "ydotool not found (drag support)".to_string(),
                        pkg_fix(pm, ["ydotool", "ydotool", "ydotool", ""], "ydotool"),
                    ));
                }
            } else if let Some((m, f)) = problem {
                v.push((Status::Warn, format!("mouse: {m}, no wlrctl"), f));
            } else {
                v.push((
                    Status::Warn,
                    "mouse: ydotool and wlrctl not found".to_string(),
                    format!(
                        "{} (drag support) or {} (click on release only)",
                        pkg_fix(pm, ["ydotool", "ydotool", "ydotool", ""], "ydotool"),
                        pkg_fix(pm, ["wlrctl", "wlrctl", "wlrctl", ""], "wlrctl")
                    ),
                ));
            }
        }
    }
    v
}

struct Out {
    color: bool,
    required_fail: u32,
    optional_missing: u32,
}

impl Out {
    fn paint(&self, code: &str, s: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }
    fn ok(&self, msg: &str) {
        out!("  {} {msg}", self.paint("32", "✓"));
    }
    fn fail(&self, msg: &str, fix: &str) {
        out!("  {} {msg}", self.paint("31", "✗"));
        if !fix.is_empty() {
            out!("      {} {fix}", self.paint("2", "fix:"));
        }
    }
    fn warn(&self, msg: &str, fix: &str) {
        out!("  {} {msg}", self.paint("33", "!"));
        if !fix.is_empty() {
            out!("      {} {fix}", self.paint("2", "fix:"));
        }
    }
    fn head(&self, s: &str) {
        out!("\n{}", self.paint("1", s));
    }
}

/// Fields of `systemctl --user show xdg-desktop-portal.service` the portal checks read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitShow {
    pub requisite_graphical: bool,
    pub active: String,
    pub result: String,
}

pub fn parse_show(text: &str) -> UnitShow {
    let mut u = UnitShow::default();
    for l in text.lines() {
        let Some((k, v)) = l.split_once('=') else {
            continue;
        };
        match k.trim() {
            "Requisite" => {
                u.requisite_graphical = v
                    .split_whitespace()
                    .any(|w| w == "graphical-session.target")
            }
            "ActiveState" => u.active = v.trim().to_string(),
            "Result" => u.result = v.trim().to_string(),
            _ => {}
        }
    }
    u
}

/// `busctl get-property ... AvailableSourceTypes` output (`u 7`): bit 1 monitor, 2 window.
pub fn parse_sources(text: &str) -> Option<u32> {
    text.trim().strip_prefix("u ")?.trim().parse().ok()
}

/// `busctl --user list` output: is `name` owned by some process (first column)?
pub fn has_bus_name(list: &str, name: &str) -> bool {
    list.lines()
        .any(|l| l.split_whitespace().next() == Some(name))
}

fn conf_value(line: &str) -> Option<(&str, &str)> {
    let l = line.trim();
    if l.is_empty() || l.starts_with('#') {
        return None;
    }
    let (k, v) = l.split_once('=')?;
    let v = v.split(" #").next().unwrap_or(v);
    Some((k.trim(), v.trim()))
}

/// `custom_picker_binary` of xdph.conf (hyprlang; last assignment wins).
pub fn custom_picker(xdph_conf: &str) -> Option<String> {
    xdph_conf
        .lines()
        .filter_map(conf_value)
        .rfind(|(k, _)| *k == "custom_picker_binary")
        .map(|(_, v)| v.to_string())
        .filter(|v| !v.is_empty())
}

/// Does hyprland-portals.conf prefer a backend for RemoteDesktop (xdph has none)?
pub fn remote_desktop_pref(portals_conf: &str) -> bool {
    portals_conf
        .lines()
        .filter_map(conf_value)
        .any(|(k, v)| k.ends_with("RemoteDesktop") && !v.is_empty() && v != "none")
}

/// What `custom_picker_binary` points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerFile {
    Missing,
    NotExecutable,
    Executable,
}

/// Everything the `share (portal)` rows depend on (IO-free, built by `portal_facts`).
#[derive(Debug, Clone, Default)]
pub struct PortalFacts {
    pub target_active: bool,
    pub unit: Option<UnitShow>,
    pub sources: Option<u32>,
    pub backend_on_bus: bool,
    /// Backend is D-Bus activatable (or its .service exists), so idle absence is fine.
    pub backend_activatable: bool,
    pub hypr_session_unit: bool,
    pub omarchy_start: bool,
    /// `custom_picker_binary` and what is at that path (or on PATH).
    pub picker: Option<(String, PickerFile)>,
    /// `grim -h` lists `-T` (toplevel capture); `None` = no grim.
    pub grim_t: Option<bool>,
    pub remote_desktop_pref: bool,
    pub have_systemctl: bool,
    pub have_busctl: bool,
}

fn session_fix(f: &PortalFacts) -> &'static str {
    if f.hypr_session_unit {
        "systemctl --user start hyprland-session.target"
    } else if f.omarchy_start {
        "run omarchy-session-start"
    } else {
        "launch Hyprland via uwsm, or use Hyprland >= 0.57"
    }
}

/// Rows (status, message, fix) for the Hyprland screen-share portal chain.
pub fn share_portal_lines(f: &PortalFacts, pm: Pm) -> Vec<(Status, String, String)> {
    let _ = pm;
    let mut v = Vec::new();
    let warn = |m: &str, fix: &str| (Status::Warn, m.to_string(), fix.to_string());
    let ok = |m: &str| (Status::Ok, m.to_string(), String::new());
    let mut cause_known = false;
    if !f.have_systemctl {
        v.push(warn(
            "systemctl not found: portal session checks skipped",
            "",
        ));
    } else if f.unit.as_ref().is_some_and(|u| u.requisite_graphical) && !f.target_active {
        cause_known = true;
        v.push(warn(
            "graphical-session.target is inactive but xdg-desktop-portal requires it (screen-share portal will not start)",
            session_fix(f),
        ));
    } else if f.target_active {
        v.push(ok("graphical-session.target active"));
    }
    if let Some(u) = f.unit.as_ref().filter(|u| {
        !cause_known
            && (u.active == "failed"
                || (u.active == "inactive" && !matches!(u.result.as_str(), "" | "success")))
    }) {
        let r = if u.result.is_empty() { "-" } else { &u.result };
        v.push(warn(
            &format!("xdg-desktop-portal.service {} (Result={r})", u.active),
            "systemctl --user reset-failed xdg-desktop-portal.service && systemctl --user restart xdg-desktop-portal.service",
        ));
    }
    if !f.have_busctl {
        v.push(warn("busctl not found: portal backend checks skipped", ""));
    } else if !cause_known {
        let unit_failed = f.unit.as_ref().is_some_and(|u| u.active == "failed");
        let backend_ok = f.backend_on_bus || (f.backend_activatable && !unit_failed);
        if f.backend_on_bus {
            v.push(ok("xdg-desktop-portal-hyprland on the session bus"));
        } else if backend_ok {
            v.push(ok(
                "xdg-desktop-portal-hyprland starts on demand (D-Bus activation)",
            ));
        } else {
            v.push(warn(
                "xdg-desktop-portal-hyprland not on the session bus (ScreenCast has no backend)",
                "systemctl --user restart xdg-desktop-portal-hyprland.service xdg-desktop-portal.service",
            ));
        }
        if let Some(s) = f.sources.filter(|_| backend_ok) {
            if s & 2 == 0 {
                v.push(warn(
                    &format!("ScreenCast offers no window source (AvailableSourceTypes={s})"),
                    "check the xdph journal: journalctl --user -u xdg-desktop-portal-hyprland",
                ));
            } else {
                v.push(ok("ScreenCast offers window and monitor sources"));
            }
        }
    }
    match &f.picker {
        Some((p, PickerFile::Missing)) => v.push(warn(
            &format!("custom picker {p} (xdph.conf) not found: a dead picker looks like a cancel"),
            "remove custom_picker_binary from ~/.config/hypr/xdph.conf",
        )),
        Some((p, PickerFile::NotExecutable)) => v.push(warn(
            &format!(
                "custom picker {p} (xdph.conf) is not executable: the share dialog never shows"
            ),
            &format!("chmod +x {p}"),
        )),
        Some((p, PickerFile::Executable)) => v.push(ok(&format!(
            "custom picker {p} (xdph.conf, e.g. magic-palette share-pick via a wrapper)"
        ))),
        None => {}
    }
    match f.grim_t {
        Some(true) => v.push(ok(
            "grim -T: window previews in share-pick (toplevel capture)",
        )),
        Some(false) => v.push(warn(
            "grim has no -T: share-pick shows app monograms instead of window previews",
            "install grim >= 1.5 (toplevel capture)",
        )),
        None => {}
    }
    if f.remote_desktop_pref {
        v.push(warn(
            "hyprland-portals.conf routes RemoteDesktop to hyprland: xdph has none, `share --control` will use grim",
            "remove the RemoteDesktop line from ~/.config/xdg-desktop-portal/hyprland-portals.conf",
        ));
    }
    v
}

#[cfg(all(target_os = "linux", feature = "portal"))]
pub fn have_bin(name: &str) -> bool {
    which(name).is_some()
}

/// First warning of the portal rows (for the `share` fallback message).
#[cfg(all(target_os = "linux", feature = "portal"))]
pub fn first_portal_warn() -> Option<String> {
    if Wm::detect() != Some(Wm::Hypr) {
        return None;
    }
    let have = |b: &str| which(b).is_some();
    share_portal_lines(&portal_facts(&have), detect_pm(std::env::consts::OS, ""))
        .into_iter()
        .find(|r| r.0 == Status::Warn)
        .map(|r| r.1)
}

/// Runs `cmd args` with a 5 s limit; stdout on success.
fn probe(cmd: &str, args: &[&str]) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut c = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut out = c.stdout.take()?;
    let t = std::thread::spawn(move || {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut out, &mut s)
            .ok()
            .map(|_| s)
    });
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let status = loop {
        match c.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if std::time::Instant::now() < end => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            _ => {
                let _ = c.kill();
                let _ = c.wait();
                return None;
            }
        }
    };
    let s = t.join().ok()??;
    status.success().then_some(s)
}

/// What is at a `custom_picker_binary` path.
fn picker_file(p: &Path) -> PickerFile {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(p) {
        Ok(m) if m.is_file() && m.permissions().mode() & 0o111 != 0 => PickerFile::Executable,
        Ok(m) if m.is_file() => PickerFile::NotExecutable,
        _ => PickerFile::Missing,
    }
}

fn portal_facts(have: &dyn Fn(&str) -> bool) -> PortalFacts {
    let (have_systemctl, have_busctl) = (have("systemctl"), have("busctl"));
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let read = |p: &str| std::fs::read_to_string(home.join(p)).unwrap_or_default();
    let sd = |a: &[&str]| probe("systemctl", &[&["--user"], a].concat());
    let picker = custom_picker(&read(".config/hypr/xdph.conf")).map(|p| {
        let st = if p.contains('/') {
            picker_file(Path::new(&p))
        } else if have(&p) {
            PickerFile::Executable
        } else {
            PickerFile::Missing
        };
        (p, st)
    });
    let grim_t = have("grim").then(|| {
        std::process::Command::new("grim")
            .arg("-h")
            .stdin(std::process::Stdio::null())
            .output()
            .is_ok_and(|o| {
                magic_sys::wm::grim_help_has_t(&format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                ))
            })
    });
    let bus = |a: &[&str]| probe("busctl", &[&["--user"], a].concat());
    PortalFacts {
        target_active: have_systemctl && sd(&["is-active", "graphical-session.target"]).is_some(),
        unit: have_systemctl
            .then(|| {
                sd(&[
                    "show",
                    "xdg-desktop-portal.service",
                    "-p",
                    "Requisite,ActiveState,Result",
                ])
            })
            .flatten()
            .map(|t| parse_show(&t)),
        sources: have_busctl
            .then(|| {
                bus(&[
                    "get-property",
                    "org.freedesktop.portal.Desktop",
                    "/org/freedesktop/portal/desktop",
                    "org.freedesktop.portal.ScreenCast",
                    "AvailableSourceTypes",
                ])
            })
            .flatten()
            .and_then(|t| parse_sources(&t)),
        backend_on_bus: have_busctl
            && bus(&["list", "--acquired"])
                .is_some_and(|t| has_bus_name(&t, "org.freedesktop.impl.portal.desktop.hyprland")),
        backend_activatable: have_busctl
            && (bus(&["list", "--activatable"]).is_some_and(|t| {
                has_bus_name(&t, "org.freedesktop.impl.portal.desktop.hyprland")
            }) || std::fs::metadata("/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.hyprland.service").is_ok()),
        hypr_session_unit: have_systemctl
            && sd(&["cat", "hyprland-session.target"]).is_some(),
        omarchy_start: have("omarchy-session-start"),
        picker,
        grim_t,
        remote_desktop_pref: remote_desktop_pref(&read(
            ".config/xdg-desktop-portal/hyprland-portals.conf",
        )),
        have_systemctl,
        have_busctl,
    }
}

pub fn run(args: Vec<String>) -> anyhow::Result<()> {
    let fix = args.iter().any(|a| a == "--fix");
    if args.iter().any(|a| a == "-h" || a == "--help") {
        out!(
            "Usage: magic doctor [--fix]\n\nChecks PATH, alias symlinks ({}),\nshell integration and optional tool dependencies. Exits 1 if a required check fails.\n--fix creates missing alias symlinks.",
            super::update::ALIASES.join(" ")
        );
        return Ok(());
    }
    if let Some(bad) = args.iter().find(|a| *a != "--fix") {
        anyhow::bail!("unknown argument '{bad}' (try: magic doctor --help)");
    }
    let mut o = Out {
        color: std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
        required_fail: 0,
        optional_missing: 0,
    };
    let exe = std::env::current_exe().and_then(|p| p.canonicalize())?;
    out!("magic {}  ({})", env!("CARGO_PKG_VERSION"), exe.display());

    // PATH + aliases
    o.head("Install");
    let in_path = which("magic");
    let bin_dir = in_path
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .or_else(|| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    match &in_path {
        Some(p) => o.ok(&format!("magic on PATH: {}", p.display())),
        None => {
            o.required_fail += 1;
            o.fail(
                "magic is not on PATH",
                &format!(
                    "add to your shell rc: export PATH=\"{}:$PATH\"",
                    bin_dir.display()
                ),
            );
        }
    }
    let missing: Vec<&str> = ALIASES
        .iter()
        .copied()
        .filter(|a| !bin_dir.join(a).exists())
        .collect();
    if missing.is_empty() {
        o.ok(&format!("aliases present: {}", ALIASES.join(" ")));
    } else if fix && !refresh_links(&bin_dir).is_empty() {
        o.ok(&format!(
            "created aliases in {}: {}",
            bin_dir.display(),
            missing.join(" ")
        ));
    } else {
        o.required_fail += 1;
        o.fail(
            &format!(
                "missing aliases in {}: {}",
                bin_dir.display(),
                missing.join(" ")
            ),
            "run: magic doctor --fix   (or: magic update)",
        );
    }

    // shell integration
    o.head("Shell");
    let shell = std::env::var("SHELL").unwrap_or_default();
    let sh = shell.rsplit('/').next().unwrap_or("bash");
    let sh = if matches!(sh, "zsh" | "fish") {
        sh
    } else {
        "bash"
    };
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let found = rc_candidates(sh, &home)
        .into_iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| has_integration(&t)));
    match found {
        Some(p) => o.ok(&format!("{sh}: `magic init` found in {}", p.display())),
        None => {
            o.required_fail += 1;
            let line = if sh == "fish" {
                "magic init fish | source".to_string()
            } else {
                format!("eval \"$(magic init {sh})\"")
            };
            o.fail(
                &format!("{sh}: ee/eee need shell integration (not found in rc files)"),
                &format!("add to your rc file: {line}   then open a new shell"),
            );
        }
    }

    // deps
    let os = std::env::consts::OS;
    let rel = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let pm = detect_pm(os, &rel);
    if pm == Pm::Unknown {
        out!("\n(unknown distro: install the packages named below with your package manager)");
    }
    for t in TOOLS {
        o.head(t.name);
        for d in t.deps.iter().filter(|d| !(d.linux_only && os != "linux")) {
            if let Some(p) = d.bins.iter().find_map(|b| which(b)) {
                o.ok(&format!("{}: {}", d.what, p.display()));
            } else {
                o.optional_missing += 1;
                let fix = install_cmd(pm, &d.pkgs).unwrap_or_else(|| {
                    format!("install `{}` with your package manager", d.bins[0])
                });
                o.warn(&format!("{} not found", d.what), &fix);
            }
        }
    }

    {
        o.head("drive (versions and limits)");
        let have = |b: &str| which(b).is_some();
        let ver = which("rclone").and_then(|p| {
            let out = std::process::Command::new(p).arg("version").output().ok()?;
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        });
        let watches = std::fs::read_to_string("/proc/sys/fs/inotify/max_user_watches")
            .ok()
            .and_then(|t| t.trim().parse().ok());
        // dirs: None until drive.toml is readable from here (private module).
        for (st, msg) in drive_lines(&have, ver.as_deref(), watches, None, pm) {
            // Presence of the binaries is already listed by TOOLS above.
            if msg.starts_with("rclone not found") || msg.starts_with("inotifywait") {
                continue;
            }
            match st {
                Status::Ok => o.ok(&msg),
                Status::Warn => {
                    o.optional_missing += 1;
                    o.warn(&msg, "");
                }
            }
        }
    }

    {
        let have = |b: &str| which(b).is_some();
        if let Some(f) = drop_facts(&have) {
            o.head("drop (files from an iPhone)");
            for (st, msg, fix) in drop_lines(&f, pm) {
                match st {
                    Status::Ok => o.ok(&msg),
                    Status::Warn => {
                        o.optional_missing += 1;
                        o.warn(&msg, &fix);
                    }
                }
            }
        }
    }

    if cfg!(target_os = "linux") {
        o.head("mon, au (monitors, sound)");
        let set = |k| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        let unit = |n: &str| super::common::watch_installed(n);
        let wlr = set("WAYLAND_DISPLAY") && !set("HYPRLAND_INSTANCE_SIGNATURE");
        for (st, msg, fix) in device_lines(&|b| which(b).is_some(), &unit, wlr, pm) {
            match st {
                Status::Ok => o.ok(&msg),
                Status::Warn => {
                    o.optional_missing += 1;
                    o.warn(&msg, &fix);
                }
            }
        }
    }

    {
        o.head("media (pictures and videos)");
        let encoders = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        for (st, msg, fix) in media_lines(&|b| which(b).is_some(), &encoders, pm) {
            match st {
                Status::Ok => o.ok(&msg),
                Status::Warn => {
                    o.optional_missing += 1;
                    o.warn(&msg, &fix);
                }
            }
        }
    }

    if cfg!(target_os = "linux")
        && let Some(r) = super::app::check()
    {
        o.head("app (web apps)");
        match r {
            Ok(n) => o.ok(&format!("Chrome has the list ({n} apps)")),
            Err((msg, fix)) => {
                o.optional_missing += 1;
                o.warn(&msg, &fix);
            }
        }
    }

    if cfg!(target_os = "linux")
        && let Some(f) = super::transcribe::facts()
    {
        {
            o.head("tx (transcribe)");
            let have = |b: &str| which(b).is_some();
            for (st, msg, fix) in transcribe_lines(&f, &have, pm) {
                match st {
                    Status::Ok => o.ok(&msg),
                    Status::Warn => {
                        o.optional_missing += 1;
                        o.warn(&msg, &fix);
                    }
                }
            }
        }
    }

    if let Some(f) = super::search::facts() {
        o.head("search");
        for (st, msg, fix) in search_lines(&f, pm) {
            match st {
                Status::Ok => o.ok(&msg),
                Status::Warn => {
                    o.optional_missing += 1;
                    o.warn(&msg, &fix);
                }
            }
        }
    }

    if let Some(f) = super::voice::facts() {
        o.head("vo (voice)");
        let have = |b: &str| which(b).is_some();
        for (st, msg, fix) in voice_lines(&f, &have, pm) {
            match st {
                Status::Ok => o.ok(&msg),
                Status::Warn => {
                    o.optional_missing += 1;
                    o.warn(&msg, &fix);
                }
            }
        }
    }

    if let Some(wm) = Wm::detect() {
        o.head("share --control (Wayland)");
        let have = |b: &str| which(b).is_some();
        let sock = if have("ydotool") {
            detect_socket()
        } else {
            YdotoolSocket::NotUsable { tried: Vec::new() }
        };
        for (st, msg, fix) in share_control_lines(wm, &have, &sock, pm, uid_gid()) {
            match st {
                Status::Ok => o.ok(&msg),
                Status::Warn => {
                    o.optional_missing += 1;
                    o.warn(&msg, &fix);
                }
            }
        }
    }

    if cfg!(target_os = "linux") && Wm::detect() == Some(Wm::Hypr) {
        o.head("share (portal)");
        let have = |b: &str| which(b).is_some();
        for (st, msg, fix) in share_portal_lines(&portal_facts(&have), pm) {
            match st {
                Status::Ok => o.ok(&msg),
                Status::Warn => {
                    o.optional_missing += 1;
                    o.warn(&msg, &fix);
                }
            }
        }
    }

    o.head("palette");
    let palette = super::palette::doctor::Facts::collect(&exe, &which);
    for (st, msg, fix) in super::palette::doctor::palette_lines(&palette, pm) {
        match st {
            Status::Ok => o.ok(&msg),
            Status::Warn => {
                o.optional_missing += 1;
                o.warn(&msg, &fix);
            }
        }
    }

    {
        let (st, msg, fix) =
            super::palette::usage::doctor_line(&palette_core::paths::Paths::from_env());
        match st {
            Status::Ok => o.ok(&msg),
            Status::Warn => {
                o.optional_missing += 1;
                o.warn(&msg, &fix);
            }
        }
    }

    if let Some(paths) = super::env::store::Paths::from_env() {
        use super::env::diag::{Facts, Level, lines};
        o.head("ee secrets");
        for l in lines(&Facts::collect(&paths)) {
            match l.level {
                Level::Ok => o.ok(&l.text),
                Level::Warn => {
                    o.optional_missing += 1;
                    o.warn(&l.text, &l.fix);
                }
                // Printed as an error; the exit code stays unchanged.
                Level::Fail => o.fail(&l.text, &l.fix),
            }
        }
    }

    out!();
    if o.required_fail > 0 {
        out!(
            "{}",
            o.paint(
                "31",
                &format!("{} required check(s) failed.", o.required_fail)
            )
        );
        std::process::exit(1);
    }
    if o.optional_missing > 0 {
        out!(
            "{}",
            o.paint("33", &format!("Core setup OK. {} optional dependency(ies) missing: only the tool that needs each is affected.", o.optional_missing))
        );
    } else {
        out!("{}", o.paint("32", "All good."));
    }
    super::update::maybe_hint();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pm_detect() {
        assert_eq!(detect_pm("linux", "ID=fedora\nVERSION=40"), Pm::Dnf);
        assert_eq!(detect_pm("linux", "ID=ubuntu\nID_LIKE=debian"), Pm::Apt);
        assert_eq!(
            detect_pm("linux", "ID=pop\nID_LIKE=\"ubuntu debian\""),
            Pm::Apt
        );
        assert_eq!(detect_pm("linux", "ID=cachyos\nID_LIKE=arch"), Pm::Pacman);
        assert_eq!(detect_pm("linux", "ID=nixos"), Pm::Unknown);
        assert_eq!(detect_pm("macos", ""), Pm::Brew);
    }

    #[test]
    fn install_cmds() {
        let p = ["ttyd", "ttyd", "ttyd", "ttyd"];
        assert_eq!(install_cmd(Pm::Dnf, &p).unwrap(), "sudo dnf install ttyd");
        assert_eq!(install_cmd(Pm::Brew, &p).unwrap(), "brew install ttyd");
        assert_eq!(install_cmd(Pm::Unknown, &p), None);
        assert_eq!(install_cmd(Pm::Brew, &["a", "b", "c", ""]), None);
    }

    #[test]
    fn integration_detect() {
        assert!(has_integration("export X=1\neval \"$(magic init bash)\"\n"));
        assert!(has_integration("magic init fish | source"));
        assert!(!has_integration("# eval \"$(magic init bash)\"\n"));
        assert!(!has_integration("alias foo=bar"));
    }

    fn lines(wm: Wm, bins: &[&str], sock: YdotoolSocket, pm: Pm) -> Vec<(Status, String, String)> {
        share_control_lines(wm, &|b| bins.contains(&b), &sock, pm, Some((1000, 1001)))
    }

    fn not_usable(p: Probe) -> YdotoolSocket {
        YdotoolSocket::NotUsable {
            tried: vec![("/tmp/.ydotool_socket".into(), p)],
        }
    }

    fn good() -> PortalFacts {
        PortalFacts {
            target_active: true,
            unit: Some(parse_show(
                "Requisite=graphical-session.target\nActiveState=active\nResult=success",
            )),
            sources: Some(7),
            backend_on_bus: true,
            backend_activatable: false,
            hypr_session_unit: false,
            omarchy_start: false,
            picker: None,
            grim_t: None,
            remote_desktop_pref: false,
            have_systemctl: true,
            have_busctl: true,
        }
    }

    #[test]
    fn portal_parsers() {
        let u = parse_show(
            "Requisite=graphical-session.target\nActiveState=failed\nResult=dependency\n",
        );
        assert!(u.requisite_graphical);
        assert_eq!(
            (u.active.as_str(), u.result.as_str()),
            ("failed", "dependency")
        );
        assert!(!parse_show("Requisite=\nActiveState=active").requisite_graphical);
        assert_eq!(parse_sources("u 7\n"), Some(7));
        assert_eq!(parse_sources("u 1"), Some(1));
        assert_eq!(parse_sources("garbage"), None);
        assert_eq!(parse_sources(""), None);
        let l = "NAME PID\norg.freedesktop.impl.portal.desktop.hyprland 12 x\n";
        assert!(has_bus_name(
            l,
            "org.freedesktop.impl.portal.desktop.hyprland"
        ));
        assert!(!has_bus_name(l, "org.freedesktop.impl.portal.desktop"));
        assert_eq!(
            custom_picker("screencopy {\n# custom_picker_binary = /x\n}"),
            None
        );
        assert_eq!(
            custom_picker(
                "custom_picker_binary = /a\n  custom_picker_binary=/usr/local/bin/p # c\n"
            ),
            Some("/usr/local/bin/p".into())
        );
        assert!(remote_desktop_pref("[preferred]\nRemoteDesktop=hyprland"));
        assert!(remote_desktop_pref(
            "org.freedesktop.impl.portal.RemoteDesktop = hyprland"
        ));
        assert!(!remote_desktop_pref(
            "[preferred]\n# RemoteDesktop=hyprland\nScreenCast=hyprland"
        ));
    }

    #[test]
    fn picker_file_states() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("pick");
        assert_eq!(picker_file(&p), PickerFile::Missing);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(picker_file(&p), PickerFile::NotExecutable);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(picker_file(&p), PickerFile::Executable);
        assert_eq!(picker_file(d.path()), PickerFile::Missing);
    }

    #[test]
    fn share_portal_all_good() {
        let l = share_portal_lines(&good(), Pm::Dnf);
        assert!(!l.is_empty() && l.iter().all(|(s, ..)| *s == Status::Ok));
    }

    #[test]
    fn share_portal_fixes() {
        let mut f = good();
        f.target_active = false;
        f.unit = Some(parse_show(
            "Requisite=graphical-session.target\nActiveState=failed\nResult=dependency",
        ));
        f.backend_on_bus = false;
        let l = share_portal_lines(&f, Pm::Dnf);
        assert_eq!(l.len(), 1, "one cause, no repeated ScreenCast row: {l:?}");
        assert!(l[0].1.contains("graphical-session.target"));
        assert!(l[0].2.contains("uwsm"));
        // idle portal unit is normal; only failed (or non-success result) warns
        let mut f = good();
        f.unit = Some(parse_show(
            "Requisite=graphical-session.target\nActiveState=inactive\nResult=success",
        ));
        assert!(
            share_portal_lines(&f, Pm::Dnf)
                .iter()
                .all(|r| r.0 == Status::Ok)
        );
        f.unit = Some(parse_show("ActiveState=inactive\nResult=exit-code"));
        assert!(
            share_portal_lines(&f, Pm::Dnf)
                .iter()
                .any(|r| r.1.contains("xdg-desktop-portal.service"))
        );
        // D-Bus activatable backend is fine and sources are still checked
        let mut f = good();
        f.backend_on_bus = false;
        f.backend_activatable = true;
        assert!(
            share_portal_lines(&f, Pm::Dnf)
                .iter()
                .all(|r| r.0 == Status::Ok)
        );
        f.sources = Some(1);
        assert!(
            share_portal_lines(&f, Pm::Dnf)
                .iter()
                .any(|r| r.1.contains("no window source"))
        );
        // target inactive without Requisite: no warning
        let mut f = good();
        f.target_active = false;
        f.unit = Some(parse_show("ActiveState=active\nResult=success"));
        assert!(
            share_portal_lines(&f, Pm::Dnf)
                .iter()
                .all(|r| r.0 == Status::Ok)
        );
        // fix text variants
        let mut f = good();
        f.target_active = false;
        let fix = |f: &PortalFacts| share_portal_lines(f, Pm::Dnf)[0].2.clone();
        assert!(fix(&f).contains("uwsm") && fix(&f).contains("0.57"));
        f.omarchy_start = true;
        assert!(fix(&f).contains("omarchy-session-start"));
        f.hypr_session_unit = true;
        assert!(fix(&f).contains("systemctl --user start hyprland-session.target"));
        let mut f = good();
        f.sources = Some(1);
        assert!(
            share_portal_lines(&f, Pm::Dnf)
                .iter()
                .any(|r| r.0 == Status::Warn && r.1.contains("no window source"))
        );
        let mut f = good();
        f.backend_on_bus = false;
        assert!(
            share_portal_lines(&f, Pm::Dnf)
                .iter()
                .any(|r| r.1.contains("not on the session bus"))
        );
        let mut f = good();
        f.picker = Some(("/x/p".into(), PickerFile::Missing));
        assert!(
            share_portal_lines(&f, Pm::Dnf)
                .iter()
                .any(|r| r.0 == Status::Warn && r.1.contains("not found"))
        );
        f.picker = Some(("/x/p".into(), PickerFile::NotExecutable));
        let l = share_portal_lines(&f, Pm::Dnf);
        let r = l.iter().find(|r| r.1.contains("not executable")).unwrap();
        assert_eq!((r.0, r.2.as_str()), (Status::Warn, "chmod +x /x/p"));
        f.picker = Some(("/x/p".into(), PickerFile::Executable));
        assert!(
            share_portal_lines(&f, Pm::Dnf)
                .iter()
                .any(|r| r.0 == Status::Ok && r.1.contains("custom picker /x/p"))
        );
        // grim -T: previews in share-pick (and `share --window` without covering windows)
        let mut f = good();
        f.grim_t = Some(false);
        let l = share_portal_lines(&f, Pm::Dnf);
        let r = l.iter().find(|r| r.1.contains("grim")).unwrap();
        assert_eq!(r.0, Status::Warn);
        assert!(r.1.contains("-T") && r.2.contains("1.5"));
        f.grim_t = Some(true);
        assert!(
            share_portal_lines(&f, Pm::Dnf)
                .iter()
                .any(|r| r.0 == Status::Ok && r.1.contains("grim -T"))
        );
        let mut f = good();
        f.remote_desktop_pref = true;
        assert!(
            share_portal_lines(&f, Pm::Dnf)
                .iter()
                .any(|r| r.1.contains("RemoteDesktop"))
        );
        let f = PortalFacts {
            have_systemctl: false,
            have_busctl: false,
            ..good()
        };
        let l = share_portal_lines(&f, Pm::Dnf);
        assert_eq!(l.iter().filter(|r| r.1.contains("not found")).count(), 2);
    }

    #[test]
    fn share_control_all_good() {
        let l = lines(
            Wm::Hypr,
            &["wtype", "ydotool"],
            YdotoolSocket::Usable("/run/user/1000/.ydotool_socket".into()),
            Pm::Dnf,
        );
        assert!(l.iter().all(|(s, ..)| *s == Status::Ok));
        assert!(l[1].1.contains("/run/user/1000/.ydotool_socket"));
        assert!(l[2].1.contains("export YDOTOOL_SOCKET="));
        let l = lines(Wm::Sway, &["wtype"], not_usable(Probe::Absent), Pm::Dnf);
        assert!(l.iter().all(|(s, ..)| *s == Status::Ok));
    }

    #[test]
    fn share_control_fixes() {
        let l = lines(Wm::Sway, &[], not_usable(Probe::Absent), Pm::Dnf);
        assert_eq!(l[0].0, Status::Warn);
        assert_eq!(l[0].2, "sudo dnf install wtype");
        let l = lines(Wm::Hypr, &["wtype"], not_usable(Probe::Absent), Pm::Dnf);
        assert_eq!(l[1].0, Status::Warn);
        assert_eq!(
            l[1].2,
            "sudo dnf install ydotool (drag support) or sudo dnf install wlrctl (click on release only)"
        );
        let l = lines(
            Wm::Hypr,
            &["wtype", "ydotool"],
            not_usable(Probe::Denied),
            Pm::Dnf,
        );
        assert!(l[1].1.contains("permission denied"));
        assert!(l[1].2.contains("--socket-own=1000:1001"));
        assert!(l[1].2.contains("sudo systemctl restart ydotool"));
        let l = lines(
            Wm::Hypr,
            &["wtype", "ydotool"],
            not_usable(Probe::Stale),
            Pm::Dnf,
        );
        assert!(l[1].2.contains("sudo systemctl enable --now ydotool"));
        assert!(l[1].2.contains("80-uinput.rules"));
        // wlrctl works but ydotool is unusable: ok mouse line plus a warning
        let l = lines(
            Wm::Hypr,
            &["wtype", "ydotool", "wlrctl"],
            not_usable(Probe::Denied),
            Pm::Dnf,
        );
        assert_eq!(l[1].0, Status::Ok);
        assert_eq!(l[2].0, Status::Warn);
    }

    #[test]
    fn transcribe_rows() {
        use super::super::transcribe::Facts;
        let good = Facts {
            whisper_cli: "/w/whisper-cli".into(),
            cli_ok: true,
            model: "/w/m.bin".into(),
            model_ok: true,
            recorder: Ok("parecord"),
        };
        let l = transcribe_lines(&good, &|_| true, Pm::Dnf);
        assert_eq!(l.len(), 5);
        assert!(l.iter().all(|r| r.0 == Status::Ok));
        let bad = Facts {
            cli_ok: false,
            model_ok: false,
            recorder: Err("no recorder found".into()),
            ..good
        };
        let l = transcribe_lines(&bad, &|_| false, Pm::Dnf);
        assert!(l.iter().all(|r| r.0 == Status::Warn));
        assert!(l[0].1.contains("/w/whisper-cli"));
        assert!(l[2].2.contains("sudo dnf install pulseaudio-utils"));
        assert!(l[3].2.contains("wl-clipboard"));
    }

    #[test]
    fn search_rows() {
        use super::super::search::Facts;
        let f = |ok: bool| Facts {
            claude: ok,
            account: if ok {
                Ok("work".into())
            } else {
                Err("none".into())
            },
            pdf: ok,
            origin: ok.then(|| "git@x:a/b".into()),
            searches: 3,
        };
        let good = search_lines(&f(true), Pm::Dnf);
        assert!(good.iter().all(|r| r.0 == Status::Ok));
        assert!(good[3].1.contains("3 searches"));
        let bad = search_lines(&f(false), Pm::Dnf);
        assert!(bad.iter().all(|r| r.0 == Status::Warn && !r.2.is_empty()));
        assert!(bad[2].2.contains("dnf install poppler-utils"));
    }

    #[test]
    fn voice_rows() {
        use super::super::voice::Facts;
        let good = Facts {
            installed: true,
            recorder: Ok("parecord".into()),
            voices: 2,
            default: "me".into(),
            default_ok: true,
        };
        let l = voice_lines(&good, &|_| true, Pm::Dnf);
        assert_eq!(l.len(), 5);
        assert!(l.iter().all(|r| r.0 == Status::Ok));
        assert_eq!(l[4].1, "voices: 2, default: me");
        let bad = Facts {
            installed: false,
            recorder: Err("no recorder found".into()),
            voices: 0,
            default: String::new(),
            default_ok: false,
        };
        let l = voice_lines(&bad, &|_| false, Pm::Dnf);
        assert!(l.iter().all(|r| r.0 == Status::Warn));
        assert!(l[0].2.contains("sudo dnf install uv"));
        assert!(l[1].2.contains("ffmpeg"));
        assert!(l[2].2.contains("pulseaudio-utils"));
        assert_eq!(l[3].2, "magic voice setup");
        assert!(l[4].2.starts_with("magic voice add <name>"));
        let l = voice_lines(&bad, &|_| false, Pm::Apt);
        assert!(l[0].2.contains("https://docs.astral.sh/uv/"));
        // The default was removed by hand.
        let gone = Facts {
            default_ok: false,
            ..good
        };
        let l = voice_lines(&gone, &|_| true, Pm::Dnf);
        assert_eq!(l[4].0, Status::Warn);
        assert!(l[4].1.contains("me does not exist") && l[4].2.contains("voice.toml"));
    }

    fn facts() -> DropFacts {
        DropFacts {
            set_up: true,
            complete: true,
            expires: Some(1000 + 800 * 86_400),
            now: 1000,
            port: 53318,
            avahi: Some(true),
            firewalld: false,
            ufw: false,
            qrencode: true,
        }
    }

    #[test]
    fn drop_complete_needs_a_matching_private_key() {
        use super::super::drop::{config::Paths, tls};
        let t = tempfile::tempdir().unwrap();
        let make = |dir: &str| {
            let p = Paths {
                state: t.path().join(dir),
            };
            tls::create(&p, &["box.local".to_string()]).unwrap();
            std::fs::write(p.auth(), "x\n").unwrap();
            p
        };
        let (p, other) = (make("a"), make("b"));
        assert!(drop_complete(&p));
        std::fs::copy(other.key(), p.key()).unwrap();
        assert!(!drop_complete(&p));
        std::fs::remove_file(p.key()).unwrap();
        assert!(!drop_complete(&p));
    }

    #[test]
    fn drop_not_set_up_is_one_line_without_warnings() {
        let f = DropFacts {
            set_up: false,
            complete: false,
            expires: None,
            avahi: Some(false),
            firewalld: true,
            qrencode: false,
            ..facts()
        };
        let l = drop_lines(&f, Pm::Dnf);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].0, Status::Ok);
        assert!(l[0].1.contains("magic drop setup"));
    }

    #[test]
    fn drop_all_good() {
        let l = drop_lines(&facts(), Pm::Dnf);
        assert!(l.iter().all(|r| r.0 == Status::Ok), "{l:?}");
        assert!(l[0].1.contains("800 days"));
        // macOS: no avahi row.
        let mac = DropFacts {
            avahi: None,
            ..facts()
        };
        assert_eq!(drop_lines(&mac, Pm::Brew).len(), l.len() - 1);
    }

    #[test]
    fn drop_certificate_rows() {
        let row = |expires| {
            let f = DropFacts { expires, ..facts() };
            drop_lines(&f, Pm::Dnf).remove(0)
        };
        assert_eq!(row(Some(1000 + 30 * 86_400)).0, Status::Ok);
        // Still valid, so plain `setup` would keep it.
        let soon = row(Some(1000 + 29 * 86_400));
        assert_eq!(soon.0, Status::Warn);
        assert!(soon.1.contains("29 days"));
        assert!(soon.2.contains("magic drop setup --force"));
        // `setup` replaces these by itself and keeps the key.
        for (r, word) in [(row(Some(1000)), "expired"), (row(None), "unreadable")] {
            assert_eq!(r.0, Status::Warn);
            assert!(r.1.contains(word), "{r:?}");
            assert!(r.2.contains("magic drop setup") && !r.2.contains("--force"));
        }
        let f = DropFacts {
            complete: false,
            ..facts()
        };
        let l = drop_lines(&f, Pm::Dnf);
        assert!(
            l.iter()
                .any(|r| r.0 == Status::Warn && r.1.contains("incomplete"))
        );
    }

    #[test]
    fn drop_avahi_firewall_qrencode() {
        let f = DropFacts {
            avahi: Some(false),
            firewalld: true,
            ufw: true,
            port: 9000,
            qrencode: false,
            ..facts()
        };
        let l = drop_lines(&f, Pm::Apt);
        let find = |w: &str| l.iter().find(|r| r.1.contains(w)).unwrap();
        let avahi = find("avahi");
        assert_eq!(avahi.0, Status::Warn);
        assert!(avahi.2.contains("sudo systemctl enable --now avahi-daemon"));
        assert!(avahi.2.contains("sudo apt install avahi-daemon"));
        // Hints: whether the port is open cannot be read without root.
        let fw = find("firewalld");
        assert_eq!(fw.0, Status::Ok);
        assert!(fw.1.contains(
            "sudo firewall-cmd --add-port=9000/tcp --permanent && sudo firewall-cmd --reload"
        ));
        assert!(find("ufw is").1.contains("sudo ufw allow 9000/tcp"));
        let qr = find("qrencode");
        assert_eq!(qr.0, Status::Warn);
        assert!(qr.2.contains("sudo apt install qrencode"));
    }

    #[test]
    fn ufw_enabled_flag() {
        assert!(ufw_enabled("# c\nENABLED=yes\nLOGLEVEL=low\n"));
        assert!(!ufw_enabled("ENABLED=no\n"));
        assert!(!ufw_enabled(""));
    }

    #[test]
    fn path_lookup() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("tool"), b"").unwrap();
        let p = d.path().to_str().unwrap();
        assert!(find_in(p, "tool").is_some());
        assert!(find_in(p, "nope").is_none());
    }

    fn dl(bins: &[&str], v: Option<&str>, w: Option<u64>, d: Option<u64>) -> Vec<(Status, String)> {
        drive_lines(&|b| bins.contains(&b), v, w, d, Pm::Dnf)
    }

    #[test]
    fn rclone_versions() {
        assert_eq!(
            parse_rclone_version("rclone v1.60.1-DEV\n- os/arch"),
            Some((1, 60, 1))
        );
        assert_eq!(parse_rclone_version("rclone v1.76.0"), Some((1, 76, 0)));
        assert_eq!(parse_rclone_version("nonsense"), None);
    }

    #[test]
    fn drive_all_good() {
        let l = dl(
            &["rclone", "inotifywait"],
            Some("rclone v1.76.0"),
            Some(65536),
            Some(100),
        );
        assert!(l.iter().all(|(s, _)| *s == Status::Ok), "{l:?}");
        assert!(!l.is_empty());
    }

    #[test]
    fn device_rows() {
        let v = device_lines(&|b| b == "pactl", &|n| n == "audio", true, Pm::Dnf);
        let warn: Vec<_> = v.iter().filter(|r| r.0 == Status::Warn).collect();
        assert_eq!(v.len(), 4);
        assert!(warn[0].1.starts_with("wlr-randr missing") && warn[0].2.contains("dnf"));
        assert_eq!(warn[1].2, "mon install");
        assert_eq!(warn.len(), 2);
    }

    #[test]
    fn media_rows() {
        let all = |_: &str| true;
        let v = media_lines(&all, " V....D libx264 x", Pm::Dnf);
        assert!(v.iter().all(|r| r.0 == Status::Ok), "{v:?}");
        // Fedora's own ffmpeg.
        let v = media_lines(&all, " V....D libopenh264 x", Pm::Dnf);
        assert_eq!(v[1].0, Status::Warn);
        assert!(v[1].2.contains("dnf swap ffmpeg-free ffmpeg"));
        let v = media_lines(&|_| false, "", Pm::Apt);
        assert_eq!(v[0].2, "sudo apt install imagemagick");
        assert_eq!(v[1].2, "sudo apt install ffmpeg");
    }

    #[test]
    fn drive_rows() {
        let l = dl(&["inotifywait"], None, None, None);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].0, Status::Warn);
        assert!(l[0].1.contains("rclone not found"));
        let l = dl(
            &["rclone", "inotifywait"],
            Some("rclone v1.60.1-DEV"),
            None,
            None,
        );
        assert!(
            l.iter()
                .any(|(s, m)| *s == Status::Warn && m.contains("1.76.0"))
        );
        let l = dl(&["rclone"], Some("rclone v1.76.0"), None, None);
        assert!(
            l.iter()
                .any(|(s, m)| *s == Status::Warn && m.contains("interval-only"))
        );
        let l = dl(
            &["rclone", "inotifywait"],
            Some("rclone v1.76.0"),
            Some(8192),
            Some(9000),
        );
        assert!(
            l.iter()
                .any(|(s, m)| *s == Status::Warn && m.contains("sysctl"))
        );
    }
}
