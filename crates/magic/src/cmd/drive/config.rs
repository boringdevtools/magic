//! `drive.toml`: parsing, defaults, validation, `append_drive`. Pure. Plan: drive-3-plan.md "Formats".

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[allow(dead_code)] // for docs and a later `drive config --example`
pub const EXAMPLE: &str = r#"# $XDG_CONFIG_HOME/magic/drive.toml (written by `magic drive init`, never overwritten)
# host = "laptop"        # default: the machine's host name
# lease_ttl = "10m"
# min_gap = "60s"
# debounce = "10s"

[[drive]]
name = "docs"                  # [a-z0-9_]{1,32}, also the ee file `drive-docs`
local = "~/Drive"
remote = "box:drive/docs"      # plain rclone remote; magic wraps it in crypt
mirrors = ["b2:my-bucket/docs"]  # or { remote = "dropbox:Drive", encrypt = false } = plain mirror
encrypt = true                 # false = no crypt (mirrors then plain too)
interval = "15m"
mirror_interval = "1h"
max_delete = 25                # percent
trash_days = 30
name_encoding = "base32"       # base64 only on case-sensitive remotes
exclude = ["*.partial", "*~", ".~lock.*#", ".DS_Store"]
args = []                      # extra rclone flags
"#;

pub const DEFAULT_EXCLUDE: [&str; 4] = ["*.partial", "*~", ".~lock.*#", ".DS_Store"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameEncoding {
    Base32,
    Base64,
}

impl NameEncoding {
    pub fn as_str(self) -> &'static str {
        match self {
            NameEncoding::Base32 => "base32",
            NameEncoding::Base64 => "base64",
        }
    }
}

/// A mirror: `encrypt` is its own (default: the drive's; `true` needs a drive with `encrypt = true`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mirror {
    pub remote: String,
    pub encrypt: bool,
}

/// One validated drive. Durations are seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    pub name: String,
    pub local: PathBuf,
    pub remote: String,
    pub mirrors: Vec<Mirror>,
    pub encrypt: bool,
    pub interval: u64,
    pub mirror_interval: u64,
    pub max_delete: u8,
    pub trash_days: u32,
    pub name_encoding: NameEncoding,
    pub exclude: Vec<String>,
    pub args: Vec<String>,
}

impl Drive {
    /// A drive with all defaults (what `init` writes).
    pub fn new(name: &str, local: &Path, remote: &str) -> Drive {
        Drive {
            name: name.into(),
            local: local.into(),
            remote: remote.into(),
            mirrors: vec![],
            encrypt: true,
            interval: 900,
            mirror_interval: 3600,
            max_delete: 25,
            trash_days: 30,
            name_encoding: NameEncoding::Base32,
            exclude: DEFAULT_EXCLUDE.iter().map(|s| s.to_string()).collect(),
            args: vec![],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub host: Option<String>,
    pub lease_ttl: u64,
    pub min_gap: u64,
    pub debounce: u64,
    pub drives: Vec<Drive>,
}

impl Config {
    pub fn drive(&self, name: &str) -> Option<&Drive> {
        self.drives.iter().find(|d| d.name == name)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Secs {
    N(u64),
    S(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    host: Option<String>,
    lease_ttl: Option<Secs>,
    min_gap: Option<Secs>,
    debounce: Option<Secs>,
    #[serde(default)]
    drive: Vec<RawDrive>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawMirror {
    Remote(String),
    Table(RawMirrorTable),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMirrorTable {
    remote: String,
    encrypt: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDrive {
    name: String,
    local: String,
    remote: String,
    #[serde(default)]
    mirrors: Vec<RawMirror>,
    encrypt: Option<bool>,
    interval: Option<Secs>,
    mirror_interval: Option<Secs>,
    max_delete: Option<u64>,
    trash_days: Option<u32>,
    name_encoding: Option<String>,
    exclude: Option<Vec<String>>,
    #[serde(default)]
    args: Vec<String>,
}

fn secs(s: &Secs) -> Result<u64, String> {
    match s {
        Secs::N(n) => Ok(*n),
        Secs::S(t) => crate::cmd::common::parse_secs(t)
            .map(|d| d.as_secs())
            .map_err(|e| e.to_string()),
    }
}

fn dur(v: &Option<Secs>, default: u64, ctx: &str) -> Result<u64, String> {
    match v {
        None => Ok(default),
        Some(s) => secs(s).map_err(|e| format!("{ctx}: {e}")),
    }
}

fn expand_home(p: &str, home: &Path) -> PathBuf {
    if p == "~" {
        home.to_path_buf()
    } else if let Some(r) = p.strip_prefix("~/") {
        home.join(r)
    } else {
        PathBuf::from(p)
    }
}

pub fn valid_name(n: &str) -> bool {
    (1..=32).contains(&n.len())
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub fn parse(text: &str, home: &Path) -> Result<Config, String> {
    let raw: RawFile = toml::from_str(text).map_err(|e| e.to_string())?;
    let lease_ttl = dur(&raw.lease_ttl, 600, "lease_ttl")?;
    let min_gap = dur(&raw.min_gap, 60, "min_gap")?;
    let debounce = dur(&raw.debounce, 10, "debounce")?;
    let mut drives: Vec<Drive> = Vec::new();
    for (i, r) in raw.drive.into_iter().enumerate() {
        let name = r.name.clone();
        let who = if name.is_empty() {
            format!("drive #{}", i + 1)
        } else {
            format!("drive {name}")
        };
        if !valid_name(&name) {
            return Err(format!("{who}: name must match [a-z0-9_]{{1,32}}"));
        }
        if drives.iter().any(|d| d.name == name) {
            return Err(format!("{who}: name is not unique"));
        }
        let local = expand_home(r.local.trim(), home);
        if !local.is_absolute() {
            return Err(format!(
                "{who}: local must be an absolute path (or start with ~)"
            ));
        }
        let remote = r.remote.trim().to_string();
        if !remote.contains(':') {
            return Err(format!(
                "{who}: remote must contain ':' (rclone remote:path)"
            ));
        }
        let drive_encrypt = r.encrypt.unwrap_or(true);
        let mut seen = vec![remote.clone()];
        let mut mirrors = Vec::new();
        for m in &r.mirrors {
            let (m, enc) = match m {
                RawMirror::Remote(s) => (s.trim().to_string(), None),
                RawMirror::Table(t) => (t.remote.trim().to_string(), t.encrypt),
            };
            if enc == Some(true) && !drive_encrypt {
                return Err(format!(
                    "{who}: mirrors: {m:?} has encrypt = true but the drive has encrypt = false"
                ));
            }
            if !m.contains(':') {
                return Err(format!("{who}: mirrors: {m:?} must contain ':'"));
            }
            if seen.contains(&m) {
                return Err(format!(
                    "{who}: mirrors: {m:?} duplicates the remote or another mirror"
                ));
            }
            seen.push(m.clone());
            mirrors.push(Mirror {
                remote: m,
                encrypt: enc.unwrap_or(drive_encrypt),
            });
        }
        let max_delete = r.max_delete.unwrap_or(25);
        if !(1..=100).contains(&max_delete) {
            return Err(format!("{who}: max_delete must be 1..=100"));
        }
        let interval = dur(&r.interval, 900, &format!("{who}: interval"))?;
        if interval < 60 {
            return Err(format!("{who}: interval must be at least 60s"));
        }
        let mirror_interval = dur(&r.mirror_interval, 3600, &format!("{who}: mirror_interval"))?;
        let name_encoding = match r.name_encoding.as_deref() {
            None | Some("base32") => NameEncoding::Base32,
            Some("base64") => NameEncoding::Base64,
            Some(o) => {
                return Err(format!(
                    "{who}: name_encoding must be base32 or base64, got {o:?}"
                ));
            }
        };
        drives.push(Drive {
            name,
            local,
            remote,
            mirrors,
            encrypt: drive_encrypt,
            interval,
            mirror_interval,
            max_delete: max_delete as u8,
            trash_days: r.trash_days.unwrap_or(30),
            name_encoding,
            exclude: r
                .exclude
                .unwrap_or_else(|| DEFAULT_EXCLUDE.iter().map(|s| s.to_string()).collect()),
            args: r.args,
        });
    }
    Ok(Config {
        host: raw.host,
        lease_ttl,
        min_gap,
        debounce,
        drives,
    })
}

fn q(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

fn qlist(v: &[String]) -> String {
    let items: Vec<String> = v.iter().map(|s| q(s)).collect();
    format!("[{}]", items.join(", "))
}

fn qmirrors(d: &Drive) -> String {
    let items: Vec<String> = d
        .mirrors
        .iter()
        .map(|m| {
            if m.encrypt == d.encrypt {
                q(&m.remote)
            } else {
                format!("{{ remote = {}, encrypt = {} }}", q(&m.remote), m.encrypt)
            }
        })
        .collect();
    format!("[{}]", items.join(", "))
}

fn dur_text(s: u64) -> String {
    if s > 0 && s.is_multiple_of(3600) {
        format!("{}h", s / 3600)
    } else if s > 0 && s.is_multiple_of(60) {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}

/// `text` plus a `[[drive]]` block for `d` (all keys written out).
pub fn append_drive(text: &str, d: &Drive) -> String {
    let mut out = text.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str("[[drive]]\n");
    out.push_str(&format!("name = {}\n", q(&d.name)));
    out.push_str(&format!("local = {}\n", q(&d.local.to_string_lossy())));
    out.push_str(&format!("remote = {}\n", q(&d.remote)));
    out.push_str(&format!("mirrors = {}\n", qmirrors(d)));
    out.push_str(&format!("encrypt = {}\n", d.encrypt));
    out.push_str(&format!("interval = {}\n", q(&dur_text(d.interval))));
    out.push_str(&format!(
        "mirror_interval = {}\n",
        q(&dur_text(d.mirror_interval))
    ));
    out.push_str(&format!("max_delete = {}\n", d.max_delete));
    out.push_str(&format!("trash_days = {}\n", d.trash_days));
    out.push_str(&format!(
        "name_encoding = {}\n",
        q(d.name_encoding.as_str())
    ));
    out.push_str(&format!("exclude = {}\n", qlist(&d.exclude)));
    out.push_str(&format!("args = {}\n", qlist(&d.args)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> PathBuf {
        PathBuf::from("/home/u")
    }

    fn err(text: &str) -> String {
        parse(text, &home()).unwrap_err()
    }

    fn mirror(remote: &str, encrypt: bool) -> Mirror {
        Mirror {
            remote: remote.into(),
            encrypt,
        }
    }

    const MIN: &str = "[[drive]]\nname = \"docs\"\nlocal = \"~/Drive\"\nremote = \"box:d\"\n";

    #[test]
    fn defaults() {
        let c = parse(MIN, &home()).unwrap();
        assert_eq!((c.lease_ttl, c.min_gap, c.debounce), (600, 60, 10));
        assert_eq!(c.host, None);
        let d = c.drive("docs").unwrap();
        assert_eq!(*d, Drive::new("docs", Path::new("/home/u/Drive"), "box:d"));
        assert!(d.encrypt && d.mirrors.is_empty() && d.args.is_empty());
        assert_eq!((d.interval, d.mirror_interval), (900, 3600));
        assert_eq!((d.max_delete, d.trash_days), (25, 30));
        assert_eq!(d.name_encoding, NameEncoding::Base32);
        assert_eq!(d.exclude, DEFAULT_EXCLUDE);
        assert!(parse("", &home()).unwrap().drives.is_empty());
    }

    #[test]
    fn example_parses() {
        let c = parse(EXAMPLE, &home()).unwrap();
        assert_eq!(c.drives.len(), 1);
        assert_eq!(c.drives[0].mirrors, [mirror("b2:my-bucket/docs", true)]);
    }

    #[test]
    fn file_level_and_overrides() {
        let t = format!(
            "host = \"box1\"\nlease_ttl = \"20m\"\nmin_gap = 30\ndebounce = \"5s\"\n{MIN}interval = \"2h\"\nmax_delete = 100\nname_encoding = \"base64\"\nencrypt = false\nexclude = []\nargs = [\"--fast-list\"]\ntrash_days = 7\nmirror_interval = 90\n"
        );
        let c = parse(&t, &home()).unwrap();
        assert_eq!(c.host.as_deref(), Some("box1"));
        assert_eq!((c.lease_ttl, c.min_gap, c.debounce), (1200, 30, 5));
        let d = &c.drives[0];
        assert_eq!(
            (d.interval, d.mirror_interval, d.max_delete),
            (7200, 90, 100)
        );
        assert_eq!(d.name_encoding, NameEncoding::Base64);
        assert!(!d.encrypt && d.exclude.is_empty());
        assert_eq!(d.args, ["--fast-list"]);
        assert_eq!(d.trash_days, 7);
    }

    #[test]
    fn validation() {
        let with = |k: &str, v: &str| format!("{MIN}{k} = {v}\n");
        let bad_name = MIN.replace("docs", "Docs");
        assert!(err(&bad_name).contains("name"));
        let long = MIN.replace("docs", &"a".repeat(33));
        assert!(err(&long).contains("name"));
        assert!(err(&MIN.replace("\"docs\"", "\"\"")).contains("name"));
        let dup = format!("{MIN}{MIN}");
        assert!(err(&dup).contains("drive docs") && err(&dup).contains("unique"));
        let rel = MIN.replace("~/Drive", "Drive");
        assert!(err(&rel).contains("drive docs") && err(&rel).contains("local"));
        let nor = MIN.replace("box:d", "box");
        assert!(err(&nor).contains("remote"));
        assert!(err(&with("mirrors", "[\"b2\"]")).contains("mirrors"));
        assert!(err(&with("mirrors", "[\"box:d\"]")).contains("mirrors"));
        assert!(err(&with("mirrors", "[\"a:b\", \"a:b\"]")).contains("mirrors"));
        assert!(err(&with("max_delete", "0")).contains("max_delete"));
        assert!(err(&with("max_delete", "101")).contains("max_delete"));
        assert!(err(&with("interval", "\"59s\"")).contains("interval"));
        assert!(err(&with("interval", "\"soon\"")).contains("interval"));
        assert!(err(&with("name_encoding", "\"hex\"")).contains("name_encoding"));
        assert!(err(&with("bogus", "1")).contains("bogus"));
        assert!(!err("host = 1\n").is_empty());
        assert!(err("lease_ttl = \"x\"\n").contains("lease_ttl"));
        assert!(!err("[[drive]]\nname = \"a\"\n").is_empty());
    }

    #[test]
    fn mirror_tables_and_inheritance() {
        let t = format!(
            "{MIN}mirrors = [\"a:x\", {{ remote = \"dropbox:D\", encrypt = false }}, {{ remote = \"b:y\" }}]\n"
        );
        let d = parse(&t, &home()).unwrap().drives.remove(0);
        assert_eq!(
            d.mirrors,
            [
                mirror("a:x", true),
                mirror("dropbox:D", false),
                mirror("b:y", true)
            ]
        );
        // drive without crypt: string mirrors are plain too
        let t = format!(
            "{MIN}encrypt = false\nmirrors = [\"a:x\", {{ remote = \"b:y\", encrypt = false }}]\n"
        );
        let d = parse(&t, &home()).unwrap().drives.remove(0);
        assert!(d.mirrors.iter().all(|m| !m.encrypt));
    }

    #[test]
    fn encrypted_mirror_of_plain_drive_is_error() {
        let t =
            format!("{MIN}encrypt = false\nmirrors = [{{ remote = \"a:x\", encrypt = true }}]\n");
        let e = err(&t);
        assert!(e.contains("drive docs") && e.contains("encrypt"), "{e}");
        let t = format!("{MIN}mirrors = [{{ remote = \"a:x\", bogus = 1 }}]\n");
        assert!(!err(&t).is_empty());
        let t = format!("{MIN}mirrors = [{{ remote = \"nocolon\" }}]\n");
        assert!(err(&t).contains("mirrors"));
        let t = format!("{MIN}mirrors = [\"a:x\", {{ remote = \"a:x\", encrypt = false }}]\n");
        assert!(err(&t).contains("duplicates"));
    }

    #[test]
    fn append_round_trip() {
        let mut d = Drive::new("notes_2", Path::new("/data/n \"q\""), "box:n");
        d.mirrors = vec![mirror("b2:x", false), mirror("dropbox:D", true)];
        d.encrypt = true;
        d.interval = 120;
        d.mirror_interval = 7200;
        d.max_delete = 5;
        d.trash_days = 3;
        d.name_encoding = NameEncoding::Base64;
        d.exclude = vec!["*.tmp".into()];
        d.args = vec!["--x".into()];
        let t1 = append_drive("host = \"h\"", &d);
        let c = parse(&t1, &home()).unwrap();
        assert_eq!(c.drives, [d.clone()]);
        let d2 = Drive::new("docs", Path::new("/d"), "r:p");
        let t2 = append_drive(&t1, &d2);
        let c = parse(&t2, &home()).unwrap();
        assert_eq!(c.drives, [d, d2]);
        assert_eq!(c.host.as_deref(), Some("h"));
        let c = parse(
            &append_drive("", &Drive::new("a", Path::new("/a"), "r:p")),
            &home(),
        );
        assert_eq!(c.unwrap().drives.len(), 1);
    }
}
