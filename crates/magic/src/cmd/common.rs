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

/// Unit for `magic <tool> watch`, started with `target` and stopped with it.
pub(crate) fn watch_unit(exe: &std::path::Path, tool: &str, target: &str) -> Result<String> {
    use super::drop::unit::{plain, quoted};
    let exe = plain(exe)?;
    if exe.contains(['"', '\'', '\\']) {
        anyhow::bail!("systemd cannot run a program from this path, move magic: {exe:?}");
    }
    Ok(format!(
        "[Unit]\nDescription=magic {tool}: react when devices come and go\nPartOf={target}\nAfter={target}\n\n[Service]\nExecStart=:{} {tool} watch\nRestart=on-failure\nRestartSec=5\n\n[Install]\nWantedBy={target}\n",
        quoted(exe)
    ))
}

fn watch_unit_name(tool: &str) -> String {
    format!("magic-{tool}.service")
}

pub(crate) fn watch_installed(tool: &str) -> bool {
    unit_dir().join(watch_unit_name(tool)).exists()
}

/// Writes, enables and (re)starts `magic-<tool>.service`.
pub(crate) fn install_watch(tool: &str, target: &str) -> Result<()> {
    if !have("systemctl") {
        anyhow::bail!("no systemd here: start `magic {tool} watch` with your desktop instead");
    }
    let (name, dir) = (watch_unit_name(tool), unit_dir());
    let text = watch_unit(&std::env::current_exe()?, tool, target)?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(&name), text)?;
    systemctl(&["daemon-reload"])?;
    if !systemctl(&["enable", &name])? {
        anyhow::bail!("systemctl --user enable {name} failed");
    }
    if !systemctl(&["is-active", "--quiet", target])? {
        println!(
            "installed {name}, but {target} is not running in this session.\nStart `magic {tool} watch` with your desktop instead (autostart)."
        );
        return Ok(());
    }
    if !systemctl(&["restart", &name])? {
        anyhow::bail!("{name} did not start: journalctl --user -u {name}");
    }
    println!("{name} is running and starts at login");
    Ok(())
}

pub(crate) fn uninstall_watch(tool: &str) -> Result<()> {
    let (name, dir) = (watch_unit_name(tool), unit_dir());
    let file = dir.join(&name);
    if !file.exists() {
        println!("{name} is not installed");
        return Ok(());
    }
    systemctl(&["disable", "--now", &name])?;
    std::fs::remove_file(file)?;
    systemctl(&["daemon-reload"])?;
    println!("removed {name}");
    Ok(())
}

/// `$XDG_STATE_HOME/magic/<file>`.
pub(crate) fn state_file(file: &str) -> PathBuf {
    let base = match std::env::var("XDG_STATE_HOME") {
        Ok(x) if !x.is_empty() => PathBuf::from(x),
        _ => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state"),
    };
    base.join("magic").join(file)
}

/// A JSON state file; the default if it is missing, an error if it is broken.
pub(crate) fn read_state<T: serde::de::DeserializeOwned + Default>(file: &str) -> Result<T> {
    use anyhow::Context;
    let p = state_file(file);
    match std::fs::read_to_string(&p) {
        Ok(t) => serde_json::from_str(&t)
            .with_context(|| format!("{} is damaged (delete it to start over)", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e).with_context(|| p.display().to_string()),
    }
}

pub(crate) fn write_state<T: serde::Serialize>(file: &str, v: &T) -> Result<()> {
    let text = serde_json::to_string_pretty(v)?;
    super::teach::store::write_atomic(&state_file(file), text.as_bytes(), Some(0o600))
}

/// Ends the program with 2, as clap does for a wrong command line.
pub(crate) fn usage_error(tool: &str, msg: &str) -> ! {
    eprintln!("{tool}: {msg}");
    std::process::exit(2);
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
    fn watch_units() {
        let t = watch_unit("/a b/magic".as_ref(), "audio", "default.target").unwrap();
        assert!(t.contains("ExecStart=:\"/a b/magic\" audio watch\n"), "{t}");
        assert!(t.contains("PartOf=default.target\n") && t.ends_with("WantedBy=default.target\n"));
        assert!(watch_unit("/a\"b".as_ref(), "audio", "x").is_err());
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
