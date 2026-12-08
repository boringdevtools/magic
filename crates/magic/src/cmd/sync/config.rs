//! `sync.toml`: parsing, defaults and validation (pure).

use anyhow::{Result, bail};
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Rclone,
    Rsync,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Sync,
    Copy,
    Bisync,
}

/// Seconds as an integer (`5`) or a string with unit (`"5s"`, `"2m"`, `"1h"`).
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum Secs {
    N(u64),
    S(String),
}

fn parse_secs(s: &Secs) -> Result<Duration> {
    let secs = match s {
        Secs::N(n) => *n,
        Secs::S(t) => {
            let t = t.trim();
            let (num, mul) = match t.chars().last() {
                Some('s') => (&t[..t.len() - 1], 1),
                Some('m') => (&t[..t.len() - 1], 60),
                Some('h') => (&t[..t.len() - 1], 3600),
                _ => (t, 1),
            };
            match num.trim().parse::<u64>() {
                Ok(n) => n * mul,
                Err(_) => bail!("bad duration {t:?} (use 5, \"5s\", \"2m\" or \"1h\")"),
            }
        }
    };
    Ok(Duration::from_secs(secs))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawJob {
    name: String,
    source: String,
    dest: String,
    backend: Option<Backend>,
    mode: Option<Mode>,
    #[serde(default)]
    args: Vec<String>,
    events: Option<Vec<String>>,
    delay: Option<Secs>,
    interval: Option<Secs>,
    notify: Option<bool>,
    #[serde(default)]
    dry_run: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    job: Vec<RawJob>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub name: String,
    pub source: String,
    pub dest: String,
    pub backend: Backend,
    pub mode: Mode,
    pub args: Vec<String>,
    pub events: Vec<String>,
    pub delay: Duration,
    pub interval: Duration,
    pub notify: bool,
    pub dry_run: bool,
}

pub const EVENTS: [&str; 4] = ["modify", "delete", "create", "move"];

/// `$XDG_CONFIG_HOME/magic/sync.toml`, else `~/.config/magic/sync.toml`.
pub fn config_path(xdg: Option<&str>, home: &str) -> PathBuf {
    match xdg {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => PathBuf::from(home).join(".config"),
    }
    .join("magic")
    .join("sync.toml")
}

/// Expand a leading `~/` using `home`.
pub fn expand_home(p: &str, home: &str) -> String {
    if p == "~" {
        home.to_string()
    } else if let Some(r) = p.strip_prefix("~/") {
        format!("{}/{r}", home.trim_end_matches('/'))
    } else {
        p.to_string()
    }
}

pub fn parse(text: &str, home: &str) -> Result<Vec<Job>> {
    let raw: RawConfig = toml::from_str(text).map_err(|e| anyhow::anyhow!("sync.toml: {e}"))?;
    let mut jobs: Vec<Job> = Vec::new();
    for r in raw.job {
        let name = r.name.trim().to_string();
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        {
            bail!("job name {name:?}: use letters, digits, - _ . only");
        }
        if jobs.iter().any(|j| j.name == name) {
            bail!("duplicate job name {name:?}");
        }
        if r.source.trim().is_empty() {
            bail!("job {name}: source is empty");
        }
        if r.dest.trim().is_empty() {
            bail!("job {name}: dest is empty (refusing: sync deletes at the destination)");
        }
        let backend = r.backend.unwrap_or(Backend::Rclone);
        let mode = r.mode.unwrap_or(Mode::Sync);
        if backend == Backend::Rsync && mode != Mode::Sync {
            bail!("job {name}: mode applies to rclone only (rsync always mirrors)");
        }
        let events = r
            .events
            .unwrap_or_else(|| EVENTS.iter().map(|s| s.to_string()).collect());
        if events.is_empty() {
            bail!("job {name}: events is empty");
        }
        if let Some(bad) = events.iter().find(|e| !EVENTS.contains(&e.as_str())) {
            bail!(
                "job {name}: unknown event {bad:?} (use {})",
                EVENTS.join(", ")
            );
        }
        let get = |s: &Option<Secs>, d: u64, what: &str| -> Result<Duration> {
            let v = match s {
                Some(s) => parse_secs(s).map_err(|e| anyhow::anyhow!("job {name}: {what}: {e}"))?,
                None => Duration::from_secs(d),
            };
            Ok(v)
        };
        let delay = get(&r.delay, 5, "delay")?;
        let interval = get(&r.interval, 3600, "interval")?;
        if interval.is_zero() {
            bail!("job {name}: interval must be > 0");
        }
        jobs.push(Job {
            source: expand_home(r.source.trim(), home),
            dest: r.dest.trim().to_string(),
            name,
            backend,
            mode,
            args: r.args,
            events,
            delay,
            interval,
            notify: r.notify.unwrap_or(true),
            dry_run: r.dry_run,
        });
    }
    Ok(jobs)
}

pub const EXAMPLE: &str = r##"# magic sync: one-way mirrors SOURCE -> DEST, kept up to date as files change.
#
# !!! WARNING !!!
# A sync makes DEST an exact copy of SOURCE: files that exist only at DEST are
# DELETED. A wrong or swapped dest can destroy data. Try `dry_run = true` or
# `magic sync once <job>` on a scratch folder first.

[[job]]
name = "docs"                 # letters, digits, - _ .
source = "~/Documents"        # local directory (must exist)
dest = "remote:documents"     # rclone remote:path, or a local path
# backend = "rclone"          # "rclone" (default) or "rsync" (rsync -a --delete; dest may be host:path)
# mode = "sync"               # rclone only: "sync" | "copy" (never deletes) | "bisync"
# args = ["--exclude", "*.tmp"]  # extra arguments for the backend
# events = ["modify", "delete", "create", "move"]  # inotifywait events that trigger a sync
# delay = "5s"                # wait after a change so bursts become one sync
# interval = "1h"             # sync at least this often, even without events
# notify = true               # notify-send on start/sync/error
# dry_run = false             # only show what would change
"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn one(extra: &str) -> Result<Job> {
        let t = format!("[[job]]\nname=\"a\"\nsource=\"~/s\"\ndest=\"r:d\"\n{extra}");
        parse(&t, "/h").map(|mut v| v.remove(0))
    }

    #[test]
    fn defaults() {
        let j = one("").unwrap();
        assert_eq!(j.backend, Backend::Rclone);
        assert_eq!(j.mode, Mode::Sync);
        assert_eq!(j.source, "/h/s");
        assert_eq!(j.delay, Duration::from_secs(5));
        assert_eq!(j.interval, Duration::from_secs(3600));
        assert!(j.notify && !j.dry_run);
        assert_eq!(j.events.len(), 4);
    }

    #[test]
    fn durations_and_fields() {
        let j = one("delay=\"2m\"\ninterval=30\nnotify=false\nbackend=\"rsync\"").unwrap();
        assert_eq!(j.delay, Duration::from_secs(120));
        assert_eq!(j.interval, Duration::from_secs(30));
        assert!(!j.notify);
        assert!(one("delay=\"x\"").is_err());
    }

    #[test]
    fn rejects_bad() {
        assert!(one("dest2=1").is_err());
        assert!(one("mode=\"bisync\"\nbackend=\"rsync\"").is_err());
        assert!(one("events=[\"nope\"]").is_err());
        assert!(one("interval=0").is_err());
        let t = "[[job]]\nname=\"a\"\nsource=\"s\"\ndest=\" \"\n";
        assert!(parse(t, "/h").unwrap_err().to_string().contains("dest"));
        let t = "[[job]]\nname=\"a b\"\nsource=\"s\"\ndest=\"d\"\n";
        assert!(parse(t, "/h").is_err());
        let t = "[[job]]\nname=\"a\"\nsource=\"s\"\ndest=\"d\"\n[[job]]\nname=\"a\"\nsource=\"s\"\ndest=\"d\"\n";
        assert!(parse(t, "/h").is_err());
    }

    #[test]
    fn example_parses_and_warns() {
        assert_eq!(parse(EXAMPLE, "/h").unwrap().len(), 1);
        assert!(EXAMPLE.contains("DELETED"));
    }

    #[test]
    fn paths() {
        assert_eq!(
            config_path(Some("/x"), "/h"),
            PathBuf::from("/x/magic/sync.toml")
        );
        assert_eq!(
            config_path(None, "/h"),
            PathBuf::from("/h/.config/magic/sync.toml")
        );
        assert_eq!(expand_home("~", "/h"), "/h");
    }
}
