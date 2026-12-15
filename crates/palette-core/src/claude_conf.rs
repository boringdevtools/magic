//! Claude usage accounts file (`claude-usage.conf`), shared by the `usage` mode (palette-base) and
//! `magic palette usage setup|status` (magic). Pure except [`probe`] and [`find_conf`], which
//! read files. Format: `name = /path/to/claude-dir` per line, `#` comments, `~` for home. The
//! mode needs `<dir>/.credentials.json` with `claudeAiOauth.accessToken` (Linux/Windows
//! `claude` sign-in; macOS keeps the token in the Keychain, so the mode cannot read it there).

use std::path::{Path, PathBuf};

pub const CONF_NAME: &str = "claude-usage.conf";
/// The command the unconfigured `>u` row names and copies.
pub const SETUP_COMMAND: &str = "magic palette usage setup";

/// Where the accounts file is looked for, first match wins: the magic palette config, then the
/// kaihuman and omarchy files as read-only fallbacks. `config` = `Paths::config`
/// (`<xdg config>/magic/palette`).
pub fn conf_candidates(config: &Path, omarchy: Option<&Path>) -> Vec<PathBuf> {
    let mut v = vec![config.join(CONF_NAME)];
    if let Some(xdg) = config.parent().and_then(Path::parent) {
        v.push(xdg.join("kaihuman").join(CONF_NAME));
    }
    v.extend(omarchy.map(Path::to_path_buf));
    v
}

/// The first candidate that reads, with its text.
pub fn find_conf(candidates: &[PathBuf]) -> Option<(PathBuf, String)> {
    candidates
        .iter()
        .find_map(|p| Some((p.clone(), std::fs::read_to_string(p).ok()?)))
}

pub fn expand_home(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if path == "~" => home.to_path_buf(),
        None => PathBuf::from(path),
    }
}

/// `name = /path/to/.claude` per line, `#` comments, `~` for home. With none, `default = ~/.claude`.
pub fn parse_accounts(text: &str) -> Vec<(String, String)> {
    let accounts: Vec<(String, String)> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(n, p)| (n.trim().to_string(), p.trim().to_string()))
        .filter(|(n, p)| !n.is_empty() && !p.is_empty())
        .collect();
    if accounts.is_empty() {
        vec![("default".into(), "~/.claude".into())]
    } else {
        accounts
    }
}

/// What a Claude config directory holds, as far as the usage mode is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Creds {
    /// The directory does not exist.
    NoDir,
    /// The directory exists, there is no `.credentials.json` in it (never signed in, or the
    /// token lives in the macOS Keychain).
    NoFile,
    /// `.credentials.json` is not JSON or has no `claudeAiOauth.accessToken`.
    NoToken,
    /// Usable.
    Ok,
}

impl Creds {
    pub fn usable(self) -> bool {
        self == Creds::Ok
    }

    /// One short line for `status` and `setup`.
    pub fn describe(self) -> &'static str {
        match self {
            Creds::NoDir => "no such directory",
            Creds::NoFile => "no .credentials.json (run `claude` and sign in)",
            Creds::NoToken => "no OAuth token in .credentials.json (run `claude` and sign in)",
            Creds::Ok => "signed in",
        }
    }
}

/// Look at `<dir>/.credentials.json`; reads it, never prints or keeps the token.
pub fn probe(dir: &Path) -> Creds {
    if !dir.is_dir() {
        return Creds::NoDir;
    }
    let Ok(text) = std::fs::read_to_string(dir.join(".credentials.json")) else {
        return Creds::NoFile;
    };
    let has = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("claudeAiOauth")?
                .get("accessToken")?
                .as_str()
                .map(|t| !t.is_empty())
        })
        .unwrap_or(false);
    if has { Creds::Ok } else { Creds::NoToken }
}

/// Directories Claude Code may use, in the order it picks them: `$CLAUDE_CONFIG_DIR`, `~/.claude`,
/// `$XDG_CONFIG_HOME/claude` (default `~/.config/claude`). Duplicates removed, existence not checked.
pub fn candidate_dirs(
    claude_config_dir: Option<&str>,
    xdg_config: Option<&str>,
    home: &Path,
) -> Vec<PathBuf> {
    let xdg = match xdg_config {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home.join(".config"),
    };
    let mut v: Vec<PathBuf> = Vec::new();
    for d in claude_config_dir
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .chain([home.join(".claude"), xdg.join("claude")])
    {
        if !v.contains(&d) {
            v.push(d);
        }
    }
    v
}

/// `~/…` when `dir` is under `home`, else the path as is.
pub fn tilde(dir: &Path, home: &Path) -> String {
    match dir.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => dir.display().to_string(),
    }
}

/// Account names for `dirs`: `default` for the first, then the directory name without leading
/// dots (`claude`, `claude-work`), made unique with `-2`, `-3`; only `[a-z0-9_-]`.
pub fn account_names(dirs: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, d) in dirs.iter().enumerate() {
        let base = if i == 0 {
            "default".to_string()
        } else {
            let raw = d
                .file_name()
                .map(|n| n.to_string_lossy().trim_start_matches('.').to_lowercase())
                .unwrap_or_default();
            let clean: String = raw
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '-'
                    }
                })
                .collect();
            if clean.is_empty() {
                "account".into()
            } else {
                clean
            }
        };
        let mut name = base.clone();
        let mut n = 2;
        while out.contains(&name) {
            name = format!("{base}-{n}");
            n += 1;
        }
        out.push(name);
    }
    out
}

/// The file text for `accounts` (`(name, dir)` pairs, `~` already applied by the caller).
pub fn render(accounts: &[(String, String)]) -> String {
    let mut s = String::from(
        "# Claude usage accounts for the palette (`>u`): name = claude config dir.\n\
         # Written by `magic palette usage setup`; one account per line.\n",
    );
    for (n, p) in accounts {
        s.push_str(&format!("{n} = {p}\n"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_in_claude_order_without_duplicates() {
        let home = Path::new("/h");
        assert_eq!(
            candidate_dirs(Some("/x/c"), None, home),
            [
                PathBuf::from("/x/c"),
                "/h/.claude".into(),
                "/h/.config/claude".into()
            ]
        );
        // The env dir equal to a default is listed once, at the front.
        assert_eq!(
            candidate_dirs(Some("/h/.claude"), Some("/cfg"), home),
            [PathBuf::from("/h/.claude"), "/cfg/claude".into()]
        );
        assert_eq!(candidate_dirs(Some(""), Some(""), home).len(), 2);
    }

    #[test]
    fn names_are_unique_and_clean() {
        let dirs: Vec<PathBuf> = ["/h/.claude", "/h/.config/claude", "/a/Claude", "/b/.claude"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(
            account_names(&dirs),
            ["default", "claude", "claude-2", "claude-3"]
        );
        assert_eq!(account_names(&[PathBuf::from("/")]), ["default"]);
        assert_eq!(
            account_names(&[PathBuf::from("/a"), PathBuf::from("/")]),
            ["default", "account"]
        );
    }

    #[test]
    fn tilde_only_under_home() {
        let h = Path::new("/home/u");
        assert_eq!(tilde(Path::new("/home/u/.claude"), h), "~/.claude");
        assert_eq!(tilde(Path::new("/home/u"), h), "~");
        assert_eq!(tilde(Path::new("/opt/c"), h), "/opt/c");
    }

    #[test]
    fn render_round_trips_through_parse() {
        let a = vec![
            ("default".to_string(), "~/.claude".to_string()),
            ("work".to_string(), "/opt/c w".to_string()),
        ];
        assert_eq!(parse_accounts(&render(&a)), a);
        assert_eq!(
            parse_accounts("# only comments"),
            [("default".to_string(), "~/.claude".to_string())]
        );
    }

    #[test]
    fn probe_reports_what_is_missing() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        assert_eq!(probe(&d.join("nope")), Creds::NoDir);
        assert_eq!(probe(d), Creds::NoFile);
        let f = d.join(".credentials.json");
        std::fs::write(&f, "not json").unwrap();
        assert_eq!(probe(d), Creds::NoToken);
        std::fs::write(&f, r#"{"claudeAiOauth":{"accessToken":""}}"#).unwrap();
        assert_eq!(probe(d), Creds::NoToken);
        std::fs::write(&f, r#"{"claudeAiOauth":{"accessToken":"x"}}"#).unwrap();
        assert!(probe(d).usable());
    }

    #[test]
    fn conf_lookup_order() {
        let t = tempfile::tempdir().unwrap();
        let config = t.path().join("magic/palette");
        let o = t.path().join("o.conf");
        let c = conf_candidates(&config, Some(&o));
        assert_eq!(c[0], config.join(CONF_NAME));
        assert_eq!(c[1], t.path().join("kaihuman").join(CONF_NAME));
        assert_eq!(c[2], o);
        assert!(find_conf(&c).is_none());
        std::fs::write(&o, "x = ~/x").unwrap();
        assert_eq!(find_conf(&c).unwrap().0, o);
    }
}
