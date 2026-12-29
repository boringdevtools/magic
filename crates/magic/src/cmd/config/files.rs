//! Which files belong to the config, where they are in the repository, and which ones stay out.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

/// In the repository, so every computer has the same list.
pub const SETTINGS: &str = "magic-config.toml";
/// Always part of it. `config/` is `~/.config`, `home/` the rest of the home directory.
const BUILT_IN: [&str; 5] = [
    "config/cospace",
    "config/magic",
    "config/eee/favorites",
    LEARNED[0],
    LEARNED[1],
];
/// What `mon` and `au` remember: `state/` is `~/.local/state`, which has nothing else of ours.
pub const LEARNED: [&str; 2] = ["state/magic/monitors.json", "state/magic/audio.json"];
/// Keys and the encrypted `ee` store: other tools look after these.
const NEVER: [&str; 6] = [
    "config/magic/slack/token",
    "config/envvars",
    "home/.ssh",
    "home/.gnupg",
    "home/.local/share/magic",
    "home/.local/state/magic",
];
/// Written by cospace from the theme in use.
const GENERATED: [&str; 1] = ["config/cospace/theme.toml"];
const MIB: u64 = 1024 * 1024;
/// More than this is seldom config, and git keeps every version of it.
pub const MAX_SIZE: u64 = 5 * MIB;
/// Wallpapers seldom change. GitHub warns above this and refuses 100 MiB.
pub const MAX_PICTURE: u64 = 50 * MIB;
const MAX_FILES: usize = 2000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// More files and folders, such as `~/.zshrc`.
    pub paths: Vec<String>,
    /// These stay out.
    pub exclude: Vec<String>,
    /// These look as if they hold a secret, but do not.
    pub allow: Vec<String>,
}

impl Settings {
    pub fn load(repo: &Path) -> Result<Settings> {
        let file = repo.join(SETTINGS);
        match std::fs::read_to_string(&file) {
            Ok(text) => toml::from_str(&text).with_context(|| file.display().to_string()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(e).with_context(|| file.display().to_string()),
        }
    }

    pub fn save(&self, repo: &Path) -> Result<()> {
        let text = format!(
            "# What `magic config` keeps besides the settings of cospace and magic.\n{}",
            toml::to_string(self)?
        );
        std::fs::write(repo.join(SETTINGS), text)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub bytes: Vec<u8>,
    pub exec: bool,
}

/// What a computer has now.
#[derive(Debug, Default)]
pub struct Scan {
    pub files: BTreeMap<String, File>,
    /// Not taken, and why.
    pub held: BTreeMap<String, &'static str>,
}

/// The folders that the repository mirrors.
#[derive(Debug, Clone)]
pub struct Places {
    pub home: PathBuf,
    pub config: PathBuf,
    pub state: PathBuf,
}

/// `path` is `root` or in it.
fn within(path: &str, root: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn leftover(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with('~')
        || [".new", ".mine", ".old", ".bak", ".orig", ".swp", ".tmp"]
            .iter()
            .any(|end| name.ends_with(end))
}

impl Places {
    /// The name in the repository of an absolute path.
    pub fn to_repo(&self, path: &Path) -> Option<String> {
        let learned = |name: &&&str| self.to_home(name).is_some_and(|p| p == path);
        if let Some(name) = LEARNED.iter().find(learned) {
            return Some((*name).to_owned());
        }
        let (top, rest) = match path.strip_prefix(&self.config) {
            Ok(rest) => ("config", rest),
            Err(_) => ("home", path.strip_prefix(&self.home).ok()?),
        };
        let mut out = top.to_owned();
        for part in rest.components() {
            let Component::Normal(part) = part else {
                return None;
            };
            out.push('/');
            out.push_str(part.to_str()?);
        }
        Some(out)
    }

    pub fn to_home(&self, name: &str) -> Option<PathBuf> {
        let (top, rest) = name.split_once('/')?;
        let plain = |c: Component| matches!(c, Component::Normal(_));
        if rest.is_empty() || !Path::new(rest).components().all(plain) {
            return None;
        }
        match top {
            "config" => Some(self.config.join(rest)),
            "home" => Some(self.home.join(rest)),
            "state" if LEARNED.contains(&name) => Some(self.state.join(rest)),
            _ => None,
        }
    }

    /// As people write it: `~/.config/cospace/cospace.toml`.
    pub fn shown(&self, name: &str) -> String {
        match self.to_home(name) {
            Some(path) => match path.strip_prefix(&self.home) {
                Ok(rest) => format!("~/{}", rest.display()),
                Err(_) => path.display().to_string(),
            },
            None => name.to_owned(),
        }
    }

    fn named(&self, written: &str) -> Option<String> {
        let home = self.home.to_str()?;
        self.to_repo(Path::new(&crate::cmd::common::expand_home(written, home)))
    }

    /// The name of a path on the command line; an error if it cannot be part of the config.
    pub fn argument(&self, arg: &str, cwd: &Path) -> Result<String> {
        let mut path = PathBuf::new();
        for part in cwd.join(arg).components() {
            match part {
                Component::ParentDir => _ = path.pop(),
                Component::CurDir => {}
                part => path.push(part),
            }
        }
        match self.to_repo(&path) {
            Some(name) if name.contains('/') => Ok(name),
            _ => bail!("{arg} is not a file or folder in {}", self.home.display()),
        }
    }

    pub fn roots(&self, settings: &Settings) -> Vec<String> {
        let own = settings.paths.iter().filter_map(|p| self.named(p));
        BUILT_IN
            .iter()
            .map(|s| (*s).to_owned())
            .chain(own)
            .collect()
    }

    fn excluded(&self, settings: &Settings, name: &str) -> bool {
        NEVER.iter().any(|no| within(name, no))
            || GENERATED.contains(&name)
            || leftover(name)
            || name.split('/').any(|part| part == ".git")
            || settings
                .exclude
                .iter()
                .filter_map(|p| self.named(p))
                .any(|no| within(name, &no))
    }

    /// Whether this file is part of the config.
    pub fn managed(&self, settings: &Settings, name: &str) -> bool {
        self.roots(settings).iter().any(|root| within(name, root)) && !self.excluded(settings, name)
    }

    /// `add` refuses these.
    pub fn forbidden(name: &str) -> bool {
        NEVER.iter().any(|no| within(name, no) || within(no, name))
    }

    pub fn scan(&self, settings: &Settings) -> Result<Scan> {
        let mut scan = Scan::default();
        for root in self.roots(settings) {
            if let Some(path) = self.to_home(&root) {
                self.walk(settings, &root, &path, true, &mut scan)?;
            }
        }
        Ok(scan)
    }

    fn walk(
        &self,
        settings: &Settings,
        name: &str,
        path: &Path,
        root: bool,
        scan: &mut Scan,
    ) -> Result<()> {
        if self.excluded(settings, name) || scan.files.contains_key(name) {
            return Ok(());
        }
        let whole = || path.display().to_string();
        let meta = match std::fs::metadata(path) {
            Ok(meta) => meta,
            // A link to nothing counts as a file that is not there.
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e).with_context(whole),
        };
        if meta.is_dir() {
            // Only a root may be a link to a folder: others could lead out, or round in circles.
            if !root && path.is_symlink() {
                scan.held.insert(name.to_owned(), "a link to a folder");
                return Ok(());
            }
            for entry in std::fs::read_dir(path).with_context(whole)? {
                let entry = entry?;
                match entry.file_name().to_str() {
                    Some(file) => {
                        self.walk(
                            settings,
                            &format!("{name}/{file}"),
                            &entry.path(),
                            false,
                            scan,
                        )?;
                    }
                    None => eprintln!("magic config: left out {}", entry.path().display()),
                }
            }
            return Ok(());
        }
        if !meta.is_file() {
            return Ok(());
        }
        let large = meta.len() > MAX_SIZE;
        if large {
            let picture = picture(path).with_context(whole)?;
            let why = match picture {
                true if meta.len() <= MAX_PICTURE => None,
                true => Some("a picture larger than 50 MiB"),
                false => Some("larger than 5 MiB"),
            };
            if let Some(why) = why {
                scan.held.insert(name.to_owned(), why);
                return Ok(());
            }
        }
        let bytes = std::fs::read(path).with_context(whole)?;
        let allowed = settings.allow.iter().filter_map(|p| self.named(p));
        // What is large here is a picture.
        if !large && secret(&bytes) && !allowed.into_iter().any(|a| a == name) {
            scan.held
                .insert(name.to_owned(), "looks like it holds a secret");
            return Ok(());
        }
        if scan.files.len() >= MAX_FILES {
            bail!("more than {MAX_FILES} files: `magic config remove` a folder that is no config");
        }
        let exec = meta.permissions().mode() & 0o100 != 0;
        scan.files.insert(name.to_owned(), File { bytes, exec });
        Ok(())
    }
}

/// By what is in it: a name can be wrong.
pub fn picture(path: &Path) -> std::io::Result<bool> {
    let mut head = Vec::new();
    std::fs::File::open(path)?.take(12).read_to_end(&mut head)?;
    let riff = head.starts_with(b"RIFF") && head.ends_with(b"WEBP");
    // AVIF, HEIC and films have the same box.
    let iso = head.get(4..8) == Some(b"ftyp");
    let known: [&[u8]; 4] = [b"\x89PNG\r\n\x1a\n", b"\xff\xd8\xff", b"GIF8", b"\xff\x0a"];
    Ok(riff || iso || known.iter().any(|k| head.starts_with(k)))
}

/// Only a rail: it knows common tokens, and long values with a telling name.
pub fn secret(bytes: &[u8]) -> bool {
    const TOKENS: [&str; 15] = [
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "xapp-",
        "sk-ant-",
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
        "github_pat_",
        "glpat-",
        "EEK1",
        "AKIA",
        "-----BEGIN ",
    ];
    let text = String::from_utf8_lossy(bytes);
    // Beside the name of a token there is its value, not a sentence about it.
    let long = |rest: &str| {
        rest.chars()
            .take_while(|c| c.is_ascii_alphanumeric() || "-_".contains(*c))
            .count()
            >= 12
    };
    let token = |t: &&str| {
        text.match_indices(*t).any(|(at, _)| {
            let rest = &text[at + t.len()..];
            if t.starts_with('-') {
                rest.lines()
                    .next()
                    .is_some_and(|l| l.contains("PRIVATE KEY"))
            } else {
                long(rest)
            }
        })
    };
    TOKENS.iter().any(token) || text.lines().any(assigns_secret)
}

fn assigns_secret(line: &str) -> bool {
    let line = line.trim();
    if line.starts_with('#') || line.starts_with("//") {
        return false;
    }
    let Some(at) = line.find(['=', ':']) else {
        return false;
    };
    let key = line[..at].to_lowercase();
    let key = key.trim().trim_matches(['"', '\'']);
    let telling = [
        "token", "secret", "password", "passwd", "api_key", "apikey", "api-key",
    ]
    .iter()
    .any(|w| key.contains(w))
        || key.ends_with("auth");
    let value = line[at + 1..].trim().trim_end_matches([',', ';']);
    let value = value.trim_matches(['"', '\'']);
    telling
        && value.len() >= 16
        && !value.contains(char::is_whitespace)
        // Where it is, not what it is.
        && !value.starts_with(['$', '~', '/', '`'])
        && !value.contains("://")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> Places {
        Places {
            home: "/h".into(),
            config: "/h/.config".into(),
            state: "/h/.local/state".into(),
        }
    }

    #[test]
    fn names_go_there_and_back() {
        let p = places();
        for (path, name) in [
            ("/h/.config/cospace/a.toml", "config/cospace/a.toml"),
            ("/h/.zshrc", "home/.zshrc"),
            ("/h/.local/state/magic/audio.json", "state/magic/audio.json"),
        ] {
            assert_eq!(p.to_repo(Path::new(path)).as_deref(), Some(name));
            assert_eq!(p.to_home(name).unwrap(), Path::new(path));
        }
        assert_eq!(p.to_repo(Path::new("/etc/passwd")), None);
        for bad in [
            "home/../x",
            "config//etc/x/../..",
            "other/x",
            "home/",
            "state/magic/palette/usage.json",
            "README.md",
        ] {
            assert_eq!(p.to_home(bad), None, "{bad}");
        }
        assert_eq!(p.shown("config/cospace/a.toml"), "~/.config/cospace/a.toml");
    }

    #[test]
    fn what_belongs_to_it() {
        let p = places();
        let s = Settings {
            paths: vec!["~/.zshrc".into()],
            exclude: vec!["~/.config/magic/sync.toml".into()],
            allow: vec![],
        };
        for yes in [
            "config/cospace/profiles.toml",
            "config/magic/claude.toml",
            "home/.zshrc",
        ] {
            assert!(p.managed(&s, yes), "{yes}");
        }
        for no in [
            "config/cospace/theme.toml",
            "config/cospace/cospace.toml.new",
            "config/cospace/.git/config",
            "config/cospacex/a",
            "config/magic/sync.toml",
            "config/magic/slack/token",
            "config/envvars/a.age",
            "home/.zshrc.local",
            "README.md",
        ] {
            assert!(!p.managed(&s, no), "{no}");
        }
        assert!(Places::forbidden("home/.ssh/config") && Places::forbidden("home/.local/share"));
        assert!(!Places::forbidden("home/.zshrc"));
    }

    #[test]
    fn arguments() {
        let p = places();
        let cwd = Path::new("/h/x");
        assert_eq!(p.argument("../.zshrc", cwd).unwrap(), "home/.zshrc");
        assert!(p.argument("/etc/hosts", cwd).is_err() && p.argument("..", cwd).is_err());
    }

    #[test]
    fn secrets() {
        for yes in [
            "token = \"abcdefghij0123456789\"",
            "export GITHUB_TOKEN=abcdefghij0123456789",
            "  \"api_key\": \"abcdefghij0123456789\",",
            "x xoxp-123456789012-abc",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
        ] {
            assert!(secret(yes.as_bytes()), "{yes}");
        }
        for no in [
            "password_env = \"ZIP_PASS\"",
            "token = \"$(ee get github-token-for-work)\"",
            "# token = \"abcdefghij0123456789\"",
            "\"super+ctrl+p\" = \"spawn 1password\"",
            "app_id = \"1password|signal|thunderbird\"",
            "secret_file = \"~/.local/share/some/long/file\"",
            "tokens such as ghp_ or xoxp- are secret",
        ] {
            assert!(!secret(no.as_bytes()), "{no}");
        }
    }
}
