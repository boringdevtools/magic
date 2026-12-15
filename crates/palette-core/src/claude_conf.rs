//! Claude profiles: `$XDG_CONFIG_HOME/magic/claude.toml` ([`ClaudeToml`], read by `>u` and the
//! `>c` launcher) and the older accounts file (`claude-usage.conf`, fallback when `claude.toml`
//! has no profiles), shared by palette-base and `magic palette usage setup|status` (magic). Pure
//! except [`probe`], [`find_conf`], [`load_toml`] and [`chrome_profiles_in`], which read files.
//! Old accounts file: Format: `name = /path/to/claude-dir` per line, `#` comments, `~` for home. The
//! mode needs `<dir>/.credentials.json` with `claudeAiOauth.accessToken` (Linux/Windows
//! `claude` sign-in; macOS keeps the token in the Keychain, so the mode cannot read it there).

use std::path::{Path, PathBuf};

pub const CONF_NAME: &str = "claude-usage.conf";
pub const TOML_NAME: &str = "claude.toml";
/// The command the unconfigured `>u` row names and copies.
pub const SETUP_COMMAND: &str = "magic palette usage setup";

/// Where the accounts file is looked for, first match wins: the magic palette config, then the
/// kaihuman and omarchy files as read-only fallbacks. `config` = `Paths::config`
/// (`<xdg config>/magic/palette`).
/// `claude.toml` comes first: [`find_conf`] reads its profiles as accounts when it has any.
pub fn conf_candidates(config: &Path, omarchy: Option<&Path>) -> Vec<PathBuf> {
    let mut v = vec![toml_path(config), config.join(CONF_NAME)];
    if let Some(xdg) = config.parent().and_then(Path::parent) {
        v.push(xdg.join("kaihuman").join(CONF_NAME));
    }
    v.extend(omarchy.map(Path::to_path_buf));
    v
}

/// The first candidate that reads, with its text in the accounts format. A `claude.toml`
/// counts only with at least one profile (its profiles rendered as `name = dir` lines).
pub fn find_conf(candidates: &[PathBuf]) -> Option<(PathBuf, String)> {
    candidates.iter().find_map(|p| {
        let text = std::fs::read_to_string(p).ok()?;
        if p.extension().is_some_and(|e| e == "toml") {
            let t = parse_toml(&text).ok()?;
            (!t.profiles.is_empty()).then(|| (p.clone(), render(&t.accounts())))
        } else {
            Some((p.clone(), text))
        }
    })
}

/// `$XDG_CONFIG_HOME/magic/claude.toml` for `config` = `Paths::config` (`<xdg>/magic/palette`).
pub fn toml_path(config: &Path) -> PathBuf {
    config
        .parent()
        .map_or_else(|| config.join(TOML_NAME), |m| m.join(TOML_NAME))
}

/// The profiles the launcher uses: `claude.toml`, and when it has no profiles, the accounts of the
/// older files (same chain as [`find_conf`], fields other than the dir unset). No file at all =
/// no profiles (the caller uses the default Claude dir). `Err` = an invalid `claude.toml`.
pub fn effective(config: &Path, omarchy: Option<&Path>) -> Result<ClaudeToml, String> {
    let mut t = match load_toml(&toml_path(config)) {
        Some(r) => r?,
        None => ClaudeToml::default(),
    };
    if t.profiles.is_empty()
        && let Some((_, text)) = find_conf(&conf_candidates(config, omarchy)[1..])
    {
        t.profiles = ClaudeToml::from_accounts(&parse_accounts(&text)).profiles;
    }
    Ok(t)
}

/// `claude.toml`: `[defaults]` + `[[profile]]` tables.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaudeToml {
    #[serde(default)]
    pub defaults: Defaults,
    #[serde(default, rename = "profile")]
    pub profiles: Vec<Profile>,
    /// `[[preset]]`: one Enter starts a defined session (`>c` and the main search). Checked per
    /// preset by [`ClaudeToml::preset_problem`], so one bad preset leaves the others usable.
    #[serde(default, rename = "preset")]
    pub presets: Vec<Preset>,
}

/// A defined `>c` session. `repo`: local = a directory (`~` allowed); cloud = `owner/name` or a
/// github.com url. `prompt` + the typed text (one space between) is the initial prompt.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub name: String,
    pub title: Option<String>,
    /// A `[[profile]]` name; None = as the launcher does without a choice (the only profile, or
    /// Claude's default dir).
    pub profile: Option<String>,
    /// `local` | `cloud`.
    #[serde(rename = "where")]
    pub place: Option<String>,
    pub repo: Option<String>,
    /// Local only; else the profile's model, then `[defaults] model`.
    pub model: Option<String>,
    pub prompt: Option<String>,
    /// Nothing typed: ask for the text in a prompt step (else start at once).
    #[serde(default)]
    pub ask_text: bool,
    /// Cloud: overrides the profile's `chrome_profile`.
    pub chrome_profile: Option<String>,
}

impl Preset {
    pub fn cloud(&self) -> bool {
        self.place.as_deref() == Some("cloud")
    }

    /// `prompt` and `text` joined by one space (either may be empty).
    pub fn full_prompt(&self, text: &str) -> String {
        join_prompt(self.prompt.as_deref().unwrap_or_default(), text)
    }
}

/// `pre` and `text`, trimmed, joined by one space (either may be empty).
pub fn join_prompt(pre: &str, text: &str) -> String {
    let (pre, text) = (pre.trim(), text.trim());
    match (pre.is_empty(), text.is_empty()) {
        (true, _) => text.to_string(),
        (false, true) => pre.to_string(),
        (false, false) => format!("{pre} {text}"),
    }
}

/// Values a profile falls back to.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Defaults {
    /// Model for local sessions (`--model`), e.g. `opus`.
    pub model: Option<String>,
    /// Browser for `chrome_profile` (default: first of [`CHROME_BINS`] on PATH).
    pub chrome_bin: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// `[A-Za-z0-9_-]+`, unique.
    pub name: String,
    /// Claude config dir (`CLAUDE_CONFIG_DIR`), `~` allowed.
    pub config_dir: String,
    /// Chrome profile directory name (`Default`, `Profile 1`) for cloud sessions.
    pub chrome_profile: Option<String>,
    pub model: Option<String>,
    pub chrome_bin: Option<String>,
}

/// Browsers tried for `--profile-directory`, in order.
pub const CHROME_BINS: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
];

fn name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Parse and check `claude.toml` (names valid and unique, `config_dir` non-empty).
pub fn parse_toml(text: &str) -> Result<ClaudeToml, String> {
    let t: ClaudeToml = toml::from_str(text).map_err(|e| e.message().to_string())?;
    let mut seen: Vec<&str> = Vec::new();
    for p in &t.profiles {
        if !name_ok(&p.name) {
            return Err(format!(
                "profile name {:?}: use letters, digits, - _",
                p.name
            ));
        }
        if seen.contains(&p.name.as_str()) {
            return Err(format!("profile {:?} is listed twice", p.name));
        }
        if p.config_dir.trim().is_empty() {
            return Err(format!("profile {:?}: empty config_dir", p.name));
        }
        seen.push(&p.name);
    }
    Ok(t)
}

/// `None` = no file; `Some(Err)` = unreadable or invalid (message names the file).
pub fn load_toml(path: &Path) -> Option<Result<ClaudeToml, String>> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(parse_toml(&text).map_err(|e| format!("{}: {e}", path.display())))
}

impl ClaudeToml {
    /// `(name, config_dir)` pairs, the accounts `>u` shows.
    pub fn accounts(&self) -> Vec<(String, String)> {
        self.profiles
            .iter()
            .map(|p| (p.name.clone(), p.config_dir.clone()))
            .collect()
    }

    /// What is wrong with preset `p` (None = usable). Checks the name (and that it is the first
    /// preset with it), `where`, `repo`, `profile` (against `self.profiles`, so call it on the
    /// [`effective`] file) and model on a cloud preset.
    pub fn preset_problem(&self, p: &Preset) -> Option<String> {
        let n = &p.name;
        if !name_ok(n) {
            return Some(format!("preset name {n:?}: use letters, digits, - _"));
        }
        if !self
            .presets
            .iter()
            .find(|x| x.name == *n)
            .is_some_and(|x| std::ptr::eq(x, p))
        {
            return Some(format!("preset {n:?} is listed twice"));
        }
        match p.place.as_deref() {
            Some("local" | "cloud") => {}
            Some(w) => return Some(format!("preset {n:?}: where = {w:?}, use local or cloud")),
            None => return Some(format!("preset {n:?}: missing where (local or cloud)")),
        }
        if p.repo.as_deref().is_none_or(|r| r.trim().is_empty()) {
            return Some(format!("preset {n:?}: missing repo"));
        }
        if let Some(pr) = &p.profile
            && self.profile(pr).is_none()
        {
            return Some(format!("preset {n:?}: unknown profile {pr:?}"));
        }
        if p.cloud() && p.model.is_some() {
            return Some(format!("preset {n:?}: model is for local presets only"));
        }
        None
    }

    /// Usable presets in file order, and one problem line per other preset.
    pub fn presets_checked(&self) -> (Vec<&Preset>, Vec<String>) {
        let mut ok = Vec::new();
        let mut bad = Vec::new();
        for p in &self.presets {
            match self.preset_problem(p) {
                None => ok.push(p),
                Some(e) => bad.push(e),
            }
        }
        (ok, bad)
    }

    pub fn profile(&self, name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name == name)
    }

    /// The profile's model, else `[defaults] model`.
    pub fn model_of(&self, p: &Profile) -> Option<String> {
        p.model.clone().or_else(|| self.defaults.model.clone())
    }

    pub fn chrome_bin_of(&self, p: &Profile) -> Option<String> {
        p.chrome_bin
            .clone()
            .or_else(|| self.defaults.chrome_bin.clone())
    }

    /// From the old accounts file: one profile per account, nothing else set.
    pub fn from_accounts(accounts: &[(String, String)]) -> ClaudeToml {
        ClaudeToml {
            defaults: Defaults::default(),
            presets: Vec::new(),
            profiles: accounts
                .iter()
                .map(|(n, d)| Profile {
                    name: n.clone(),
                    config_dir: d.clone(),
                    ..Profile::default()
                })
                .collect(),
        }
    }

    /// `accounts` replace the profile list; a profile with the same name keeps its other fields.
    pub fn with_accounts(&self, accounts: &[(String, String)]) -> ClaudeToml {
        let mut out = ClaudeToml::from_accounts(accounts);
        out.defaults = self.defaults.clone();
        out.presets = self.presets.clone();
        for p in &mut out.profiles {
            if let Some(old) = self.profile(&p.name) {
                let dir = std::mem::take(&mut p.config_dir);
                *p = Profile {
                    config_dir: dir,
                    ..old.clone()
                };
            }
        }
        out
    }
}

fn q(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

/// The file text for `t` (round-trips through [`parse_toml`]).
pub fn render_toml(t: &ClaudeToml) -> String {
    let mut s = String::from(
        "# Claude profiles for magic (palette `>u` usage, `>c` sessions).\n\
         # [[profile]] name, config_dir (CLAUDE_CONFIG_DIR), chrome_profile?, model?, chrome_bin?\n",
    );
    let d = &t.defaults;
    if d.model.is_some() || d.chrome_bin.is_some() {
        s.push_str("\n[defaults]\n");
        if let Some(m) = &d.model {
            s.push_str(&format!("model = {}\n", q(m)));
        }
        if let Some(b) = &d.chrome_bin {
            s.push_str(&format!("chrome_bin = {}\n", q(b)));
        }
    }
    for p in &t.profiles {
        s.push_str(&format!(
            "\n[[profile]]\nname = {}\nconfig_dir = {}\n",
            q(&p.name),
            q(&p.config_dir)
        ));
        for (k, v) in [
            ("chrome_profile", &p.chrome_profile),
            ("model", &p.model),
            ("chrome_bin", &p.chrome_bin),
        ] {
            if let Some(v) = v {
                s.push_str(&format!("{k} = {}\n", q(v)));
            }
        }
    }
    for p in &t.presets {
        s.push_str(&format!("\n[[preset]]\nname = {}\n", q(&p.name)));
        for (k, v) in [
            ("title", &p.title),
            ("profile", &p.profile),
            ("where", &p.place),
            ("repo", &p.repo),
            ("model", &p.model),
            ("prompt", &p.prompt),
            ("chrome_profile", &p.chrome_profile),
        ] {
            if let Some(v) = v {
                s.push_str(&format!("{k} = {}\n", q(v)));
            }
        }
        if p.ask_text {
            s.push_str("ask_text = true\n");
        }
    }
    s
}

/// Chrome's `Local State` files to read profile names from (google-chrome, then chromium).
pub fn chrome_local_states(xdg_config: Option<&str>, home: &Path) -> Vec<PathBuf> {
    let xdg = match xdg_config {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home.join(".config"),
    };
    let mut v: Vec<PathBuf> = ["google-chrome", "chromium"]
        .iter()
        .map(|b| xdg.join(b).join("Local State"))
        .collect();
    v.push(home.join("Library/Application Support/Google/Chrome/Local State"));
    v
}

/// `(directory, display name)` from a `Local State` JSON (`profile.info_cache`), sorted by
/// directory. The directory is what `chrome_profile` wants.
pub fn chrome_profiles(local_state: &str) -> Vec<(String, String)> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(local_state) else {
        return Vec::new();
    };
    let Some(cache) = v
        .get("profile")
        .and_then(|p| p.get("info_cache"))
        .and_then(|c| c.as_object())
    else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = cache
        .iter()
        .map(|(dir, info)| {
            let name = info
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or_default();
            (dir.clone(), name.to_string())
        })
        .collect();
    out.sort();
    out
}

/// Profiles of the first `Local State` that reads, with its path.
pub fn chrome_profiles_in(files: &[PathBuf]) -> Option<(PathBuf, Vec<(String, String)>)> {
    files.iter().find_map(|f| {
        let text = std::fs::read_to_string(f).ok()?;
        Some((f.clone(), chrome_profiles(&text)))
    })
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
        assert_eq!(c[0], t.path().join("magic").join(TOML_NAME));
        assert_eq!(c[1], config.join(CONF_NAME));
        assert_eq!(c[2], t.path().join("kaihuman").join(CONF_NAME));
        assert_eq!(c[3], o);
        assert!(find_conf(&c).is_none());
        std::fs::write(&o, "x = ~/x").unwrap();
        assert_eq!(find_conf(&c).unwrap().0, o);
        // claude.toml without profiles is skipped, with one it wins.
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(&c[0], "[defaults]\nmodel = \"opus\"\n").unwrap();
        assert_eq!(find_conf(&c).unwrap().0, o);
        std::fs::write(
            &c[0],
            "[[profile]]\nname = \"w\"\nconfig_dir = \"~/.claude-w\"\n",
        )
        .unwrap();
        let (p, text) = find_conf(&c).unwrap();
        assert_eq!(p, c[0]);
        assert_eq!(parse_accounts(&text), [("w".into(), "~/.claude-w".into())]);
    }

    #[test]
    fn toml_parse_render_and_checks() {
        let text = r#"
[defaults]
model = "sonnet"
chrome_bin = "chromium"

[[profile]]
name = "work"
config_dir = "~/.claude-work"
chrome_profile = "Profile 1"
model = "opus"

[[profile]]
name = "home"
config_dir = "~/.claude"
"#;
        let t = parse_toml(text).unwrap();
        assert_eq!(t.profiles.len(), 2);
        assert_eq!(t.model_of(&t.profiles[0]).as_deref(), Some("opus"));
        assert_eq!(t.model_of(&t.profiles[1]).as_deref(), Some("sonnet"));
        assert_eq!(t.chrome_bin_of(&t.profiles[1]).as_deref(), Some("chromium"));
        assert_eq!(parse_toml(&render_toml(&t)).unwrap(), t);
        assert_eq!(parse_toml("").unwrap(), ClaudeToml::default());
        for bad in [
            "[[profile]]\nname = \"a b\"\nconfig_dir = \"x\"",
            "[[profile]]\nname = \"a\"\nconfig_dir = \"x\"\n[[profile]]\nname = \"a\"\nconfig_dir = \"y\"",
            "[[profile]]\nname = \"a\"\nconfig_dir = \" \"",
            "[[profile]]\nname = \"a\"\nconfig_dir = \"x\"\ncolor = 1",
        ] {
            assert!(parse_toml(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn presets_parse_check_and_render() {
        let text = r#"
[[profile]]
name = "work"
config_dir = "~/.claude-work"

[[preset]]
name = "demo"
title = "Demo skill"
profile = "work"
where = "local"
repo = "~/src/demo"
model = "opus"
prompt = "/my-demo-skill"
ask_text = true

[[preset]]
name = "web"
where = "cloud"
repo = "o/r"
chrome_profile = "Profile 2"

[[preset]]
name = "ghost"
profile = "nope"
where = "local"
repo = "/x"

[[preset]]
name = "cm"
where = "cloud"
repo = "o/r"
model = "opus"

[[preset]]
name = "norepo"
where = "local"

[[preset]]
name = "demo"
where = "local"
repo = "/y"
"#;
        let t = parse_toml(text).unwrap();
        assert_eq!(t.presets.len(), 6);
        let (ok, bad) = t.presets_checked();
        let names: Vec<&str> = ok.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["demo", "web"]);
        assert_eq!(
            bad,
            [
                "preset \"ghost\": unknown profile \"nope\"",
                "preset \"cm\": model is for local presets only",
                "preset \"norepo\": missing repo",
                "preset \"demo\" is listed twice",
            ]
        );
        assert!(ok[0].ask_text && !ok[0].cloud() && ok[1].cloud());
        assert_eq!(ok[0].full_prompt(" fix it "), "/my-demo-skill fix it");
        assert_eq!(ok[0].full_prompt(""), "/my-demo-skill");
        assert_eq!(ok[1].full_prompt("x"), "x");
        assert_eq!(parse_toml(&render_toml(&t)).unwrap(), t);
        // usage setup keeps presets
        assert_eq!(t.with_accounts(&[]).presets, t.presets);
        assert!(parse_toml("[[preset]]\nname = \"a\"\ncolor = 1").is_err());
        let w = parse_toml("[[preset]]\nname = \"a\"\nwhere = \"moon\"\nrepo = \"x\"").unwrap();
        assert!(w.presets_checked().1[0].contains("use local or cloud"));
    }

    #[test]
    fn accounts_convert_and_merge() {
        let acc = vec![
            ("default".to_string(), "~/.claude".to_string()),
            ("w".to_string(), "/opt/c w".to_string()),
        ];
        let t = ClaudeToml::from_accounts(&acc);
        assert_eq!(t.accounts(), acc);
        let mut old = t.clone();
        old.profiles[1].chrome_profile = Some("Profile 2".into());
        old.defaults.model = Some("opus".into());
        let merged = old.with_accounts(&[("w".into(), "/new".into())]);
        assert_eq!(merged.profiles.len(), 1);
        assert_eq!(merged.profiles[0].config_dir, "/new");
        assert_eq!(
            merged.profiles[0].chrome_profile.as_deref(),
            Some("Profile 2")
        );
        assert_eq!(merged.defaults.model.as_deref(), Some("opus"));
    }

    #[test]
    fn effective_profiles_fall_back_to_the_old_file() {
        let t = tempfile::tempdir().unwrap();
        let config = t.path().join("magic/palette");
        assert!(effective(&config, None).unwrap().profiles.is_empty());
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join(CONF_NAME), "a = ~/a\n").unwrap();
        std::fs::write(toml_path(&config), "[defaults]\nmodel = \"opus\"\n").unwrap();
        let e = effective(&config, None).unwrap();
        assert_eq!(e.accounts(), [("a".to_string(), "~/a".to_string())]);
        assert_eq!(e.defaults.model.as_deref(), Some("opus"));
        std::fs::write(
            toml_path(&config),
            "[[profile]]\nname = \"b\"\nconfig_dir = \"~/b\"\n",
        )
        .unwrap();
        assert_eq!(effective(&config, None).unwrap().profiles[0].name, "b");
        std::fs::write(toml_path(&config), "nope = [").unwrap();
        assert!(effective(&config, None).is_err());
    }

    #[test]
    fn chrome_profile_names() {
        let ls =
            r#"{"profile":{"info_cache":{"Profile 1":{"name":"Work"},"Default":{"name":"Me"}}}}"#;
        assert_eq!(
            chrome_profiles(ls),
            [
                ("Default".to_string(), "Me".to_string()),
                ("Profile 1".into(), "Work".into())
            ]
        );
        assert!(chrome_profiles("{}").is_empty());
        assert!(chrome_profiles("nope").is_empty());
        let h = Path::new("/h");
        assert_eq!(
            chrome_local_states(None, h)[0],
            PathBuf::from("/h/.config/google-chrome/Local State")
        );
    }
}
