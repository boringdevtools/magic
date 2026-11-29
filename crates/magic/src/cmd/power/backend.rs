//! Power backends: thin command wrappers over pure output parsers.

use std::process::{Command, Output};

use anyhow::{Context, Result, bail};

use super::{MODES, Mode};

/// PowerProfiles D-Bus services: (destination, object path / interface).
const DBUS: [(&str, &str); 2] = [
    ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
    (
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
    ),
];

pub enum Backend {
    /// `powerprofilesctl` (power-profiles-daemon).
    Ppctl,
    /// `busctl` against a PowerProfiles service (ppd or tuned-ppd).
    Dbus(&'static str, &'static str),
    /// `tuned-adm` (tuned without the ppd shim).
    Tuned,
    /// macOS `pmset` low power mode.
    Pmset,
}

fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

fn out(cmd: &str, args: &[&str]) -> Result<Output> {
    Command::new(cmd)
        .args(args)
        .output()
        .with_context(|| format!("running {cmd}"))
}

fn stdout_ok(cmd: &str, args: &[&str]) -> Result<String> {
    let o = out(cmd, args)?;
    if !o.status.success() {
        bail!(
            "{cmd} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

fn dbus_get(dest: &str, path: &str, prop: &str) -> Result<String> {
    stdout_ok(
        "busctl",
        &["--system", "get-property", dest, path, dest, prop],
    )
}

pub const MISSING: &str = "no power profile backend found\n  install power-profiles-daemon, or on Fedora ≥41 `sudo dnf install tuned-ppd`\n  run `magic doctor` for details";

impl Backend {
    pub fn detect() -> Result<Backend> {
        if cfg!(target_os = "macos") {
            return if on_path("pmset") {
                Ok(Backend::Pmset)
            } else {
                bail!("pmset not found");
            };
        }
        if on_path("powerprofilesctl")
            && out("powerprofilesctl", &["get"]).is_ok_and(|o| o.status.success())
        {
            return Ok(Backend::Ppctl);
        }
        if on_path("busctl") {
            for (d, p) in DBUS {
                if dbus_get(d, p, "ActiveProfile").is_ok() {
                    return Ok(Backend::Dbus(d, p));
                }
            }
        }
        if on_path("tuned-adm") {
            return Ok(Backend::Tuned);
        }
        bail!("{MISSING}")
    }

    pub fn label(&self) -> &'static str {
        match self {
            Backend::Ppctl => "power-profiles-daemon",
            Backend::Dbus(..) => "PowerProfiles D-Bus",
            Backend::Tuned => "tuned",
            Backend::Pmset => "pmset",
        }
    }

    pub fn available(&self) -> Vec<Mode> {
        let listed = match self {
            Backend::Ppctl => stdout_ok("powerprofilesctl", &["list"])
                .map(|s| parse_ppctl_list(&s))
                .unwrap_or_default(),
            Backend::Dbus(d, p) => dbus_get(d, p, "Profiles")
                .map(|s| parse_busctl_profiles(&s))
                .unwrap_or_default(),
            Backend::Tuned => MODES.to_vec(),
            Backend::Pmset => vec![Mode::Saver, Mode::Balanced],
        };
        if listed.is_empty() {
            MODES.to_vec()
        } else {
            listed
        }
    }

    pub fn get(&self) -> Result<Mode> {
        let raw = match self {
            Backend::Ppctl => stdout_ok("powerprofilesctl", &["get"])?,
            Backend::Dbus(d, p) => parse_busctl_string(&dbus_get(d, p, "ActiveProfile")?)
                .context("unexpected busctl output")?,
            Backend::Tuned => {
                let s = stdout_ok("tuned-adm", &["active"])?;
                return parse_tuned_active(&s).context("unknown tuned profile");
            }
            Backend::Pmset => {
                let s = stdout_ok("pmset", &["-g"])?;
                return Ok(parse_pmset(&s));
            }
        };
        Mode::parse(&raw).with_context(|| format!("unknown profile `{}`", raw.trim()))
    }

    pub fn set(&self, m: Mode) -> Result<()> {
        match self {
            Backend::Ppctl => stdout_ok("powerprofilesctl", &["set", m.name()]).map(drop),
            Backend::Dbus(d, p) => stdout_ok(
                "busctl",
                &[
                    "--system",
                    "set-property",
                    d,
                    p,
                    d,
                    "ActiveProfile",
                    "s",
                    m.name(),
                ],
            )
            .map(drop),
            Backend::Tuned => stdout_ok("tuned-adm", &["profile", tuned_profile(m)]).map(drop),
            Backend::Pmset => {
                let v = if m == Mode::Saver { "1" } else { "0" };
                let o = out("pmset", &["-a", "lowpowermode", v])?;
                if !o.status.success() {
                    bail!("pmset needs root: run `sudo pmset -a lowpowermode {v}`");
                }
                Ok(())
            }
        }
    }
}

/// `powerprofilesctl list`: profile lines look like `* balanced:` / `  performance:`.
pub fn parse_ppctl_list(s: &str) -> Vec<Mode> {
    let mut v: Vec<Mode> = s
        .lines()
        .filter_map(|l| l.trim().trim_start_matches('*').trim().strip_suffix(':'))
        .filter_map(Mode::parse)
        .collect();
    v.sort_by_key(|m| MODES.iter().position(|x| x == m));
    v.dedup();
    v
}

/// busctl string property: `s "balanced"`.
pub fn parse_busctl_string(s: &str) -> Option<String> {
    let rest = s.trim().strip_prefix("s ")?;
    Some(rest.trim().trim_matches('"').to_string())
}

/// busctl `Profiles` (aa{sv}): pull every `"Profile" s "<name>"`.
pub fn parse_busctl_profiles(s: &str) -> Vec<Mode> {
    let mut v: Vec<Mode> = s
        .split("\"Profile\" s ")
        .skip(1)
        .filter_map(|rest| rest.split('"').nth(1))
        .filter_map(Mode::parse)
        .collect();
    v.sort_by_key(|m| MODES.iter().position(|x| x == m));
    v.dedup();
    v
}

/// tuned profile name for a mode.
pub fn tuned_profile(m: Mode) -> &'static str {
    match m {
        Mode::Saver => "powersave",
        Mode::Balanced => "balanced",
        Mode::Performance => "throughput-performance",
    }
}

/// `tuned-adm active`: `Current active profile: <name>`.
pub fn parse_tuned_active(s: &str) -> Option<Mode> {
    let name = s
        .lines()
        .find_map(|l| l.strip_prefix("Current active profile:"))?
        .trim()
        .to_ascii_lowercase();
    if name.contains("powersave") || name.contains("battery") {
        Some(Mode::Saver)
    } else if name.contains("performance") || name.contains("latency") {
        Some(Mode::Performance)
    } else if name.contains("balanced") || name.contains("desktop") {
        Some(Mode::Balanced)
    } else {
        None
    }
}

/// `pmset -g`: ` lowpowermode         1` means power-saver.
pub fn parse_pmset(s: &str) -> Mode {
    let on = s.lines().any(|l| {
        let mut w = l.split_whitespace();
        w.next() == Some("lowpowermode") && w.next() == Some("1")
    });
    if on { Mode::Saver } else { Mode::Balanced }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ppctl_list_marks_and_order() {
        let s = "  performance:\n    CpuDriver:\tintel_pstate\n\n* balanced:\n    CpuDriver:\tintel_pstate\n\n  power-saver:\n    Degraded: no\n";
        assert_eq!(parse_ppctl_list(s), MODES.to_vec());
        assert_eq!(
            parse_ppctl_list("* balanced:\n  power-saver:\n"),
            vec![Mode::Saver, Mode::Balanced]
        );
    }

    #[test]
    fn busctl_string_and_profiles() {
        assert_eq!(
            parse_busctl_string("s \"performance\"\n").as_deref(),
            Some("performance")
        );
        assert_eq!(parse_busctl_string("garbage"), None);
        let p = "aa{sv} 2 2 \"Profile\" s \"power-saver\" \"Driver\" s \"placeholder\" 2 \"Profile\" s \"balanced\" \"Driver\" s \"placeholder\"";
        assert_eq!(parse_busctl_profiles(p), vec![Mode::Saver, Mode::Balanced]);
    }

    #[test]
    fn tuned_active_maps_profiles() {
        let a = |n: &str| parse_tuned_active(&format!("Current active profile: {n}\n"));
        assert_eq!(a("balanced"), Some(Mode::Balanced));
        assert_eq!(a("balanced-battery"), Some(Mode::Saver));
        assert_eq!(a("powersave"), Some(Mode::Saver));
        assert_eq!(a("throughput-performance"), Some(Mode::Performance));
        assert_eq!(a("virtual-guest"), None);
        assert_eq!(parse_tuned_active("No current active profile."), None);
        for m in MODES {
            assert_eq!(a(tuned_profile(m)), Some(m));
        }
    }

    #[test]
    fn pmset_lowpowermode() {
        assert_eq!(
            parse_pmset("System-wide power settings:\n lowpowermode         1\n"),
            Mode::Saver
        );
        assert_eq!(parse_pmset(" lowpowermode 0\n"), Mode::Balanced);
        assert_eq!(parse_pmset(""), Mode::Balanced);
    }
}
