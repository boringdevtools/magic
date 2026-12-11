//! Helpers shared by the long-running tools (`sync`, `drive`): PATH lookup, durations,
//! systemd user units, desktop notifications.

use anyhow::Result;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

/// First `bin` found on `$PATH`.
pub(crate) fn which(bin: &str) -> Option<PathBuf> {
    let p = std::env::var_os("PATH")?;
    std::env::split_paths(&p)
        .map(|d| d.join(bin))
        .find(|f| f.is_file())
}

pub(crate) fn have(bin: &str) -> bool {
    which(bin).is_some()
}

/// `5`, `"5s"`, `"2m"` or `"1h"` as a duration.
pub(crate) fn parse_secs(t: &str) -> Result<Duration> {
    let t = t.trim();
    let (num, mul) = match t.chars().last() {
        Some('s') => (&t[..t.len() - 1], 1),
        Some('m') => (&t[..t.len() - 1], 60),
        Some('h') => (&t[..t.len() - 1], 3600),
        _ => (t, 1),
    };
    match num.trim().parse::<u64>() {
        Ok(n) => Ok(Duration::from_secs(n * mul)),
        Err(_) => anyhow::bail!("bad duration {t:?} (use 5, \"5s\", \"2m\" or \"1h\")"),
    }
}

/// Expand a leading `~/` using `home`.
pub(crate) fn expand_home(p: &str, home: &str) -> String {
    if p == "~" {
        home.to_string()
    } else if let Some(r) = p.strip_prefix("~/") {
        format!("{}/{r}", home.trim_end_matches('/'))
    } else {
        p.to_string()
    }
}

/// `systemctl --user <args>`; true on exit 0.
pub(crate) fn systemctl(args: &[&str]) -> Result<bool> {
    Ok(Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()?
        .success())
}

pub(crate) fn unit_dir() -> PathBuf {
    let base = match std::env::var("XDG_CONFIG_HOME") {
        Ok(x) if !x.is_empty() => PathBuf::from(x),
        _ => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"),
    };
    base.join("systemd/user")
}

/// True if `loginctl show-user -p Linger` output says lingering is on.
pub(crate) fn linger_enabled(out: &str) -> bool {
    out.lines().any(|l| l.trim() == "Linger=yes")
}

/// `magic-<tool>@<job>.service`.
pub(crate) fn unit_name(tool: &str, job: &str) -> String {
    format!("magic-{tool}@{job}.service")
}

/// Template unit for `magic <tool> run %i`; `%i` is the job name.
pub(crate) fn unit_text(exe: &str, tool: &str) -> String {
    format!(
        "[Unit]\nDescription=magic {tool} job %i\nAfter=network-online.target\n\n[Service]\nExecStart=\"{exe}\" {tool} run %i\nRestart=on-failure\nRestartSec=30\n\n[Install]\nWantedBy=default.target\n"
    )
}

/// `notify-send "magic <tool>" <msg>` if available.
pub(crate) fn notify(tool: &str, msg: &str) {
    if have("notify-send") {
        let _ = Command::new("notify-send")
            .args([&format!("magic {tool}"), msg])
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secs() {
        assert_eq!(parse_secs("5").unwrap(), Duration::from_secs(5));
        assert_eq!(parse_secs(" 2m ").unwrap(), Duration::from_secs(120));
        assert_eq!(parse_secs("1h").unwrap(), Duration::from_secs(3600));
        assert!(parse_secs("x").is_err());
    }

    #[test]
    fn home() {
        assert_eq!(expand_home("~", "/h"), "/h");
        assert_eq!(expand_home("~/a", "/h/"), "/h/a");
        assert_eq!(expand_home("/a", "/h"), "/a");
    }

    #[test]
    fn linger() {
        assert!(linger_enabled("Linger=yes\n"));
        assert!(!linger_enabled("Linger=no\n"));
    }

    #[test]
    fn units() {
        assert_eq!(unit_name("sync", "x"), "magic-sync@x.service");
        assert_eq!(
            unit_text("/x", "sync"),
            "[Unit]\nDescription=magic sync job %i\nAfter=network-online.target\n\n[Service]\nExecStart=\"/x\" sync run %i\nRestart=on-failure\nRestartSec=30\n\n[Install]\nWantedBy=default.target\n"
        );
    }
}
