//! Where the plugin keeps things (`$XDG_*/kaihuman`, same dirs as the kaihuman palette) and which
//! repository it works on (`$XDG_CONFIG_HOME/kaihuman/palette.json`). Port of REF `config.rs`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::cache::{read_json, write_json};

/// The code name before October 2026: its XDG directories are moved over when missed.
const OLD_DIR_NAME: &str = "lifosy";
const DIR_NAME: &str = "kaihuman";
/// GitHub's API, overridable for tests (`KAIHUMAN_GITHUB_API`).
pub const DEFAULT_API: &str = "https://api.github.com";

/// Process environment the plugin reads, captured once so tests can build their own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Env {
    pub home: PathBuf,
    pub config_home: PathBuf,
    pub data_home: PathBuf,
    pub cache_home: PathBuf,
    pub state_home: PathBuf,
    /// `KAIHUMAN_GITHUB_API` or [`DEFAULT_API`], without a trailing `/`.
    pub api: String,
    /// `KAIHUMAN_GITHUB_TOKEN` (development and tests; wins over the keyring).
    pub token: Option<String>,
}

fn base(home: &Path, value: Option<std::ffi::OsString>, fallback: &str) -> PathBuf {
    value
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(fallback))
}

impl Env {
    /// From the process environment; also adopts old `lifosy` directories.
    pub fn from_os() -> Self {
        let var = |k: &str| std::env::var_os(k);
        let env = Self::from_vars(&|k| var(k).and_then(|v| v.into_string().ok()));
        env.adopt_old_dirs();
        env
    }

    /// From a lookup function (tests).
    pub fn from_vars(var: &dyn Fn(&str) -> Option<String>) -> Self {
        let home = PathBuf::from(var("HOME").unwrap_or_default());
        let os = |k: &str| var(k).map(std::ffi::OsString::from);
        Env {
            config_home: base(&home, os("XDG_CONFIG_HOME"), ".config"),
            data_home: base(&home, os("XDG_DATA_HOME"), ".local/share"),
            cache_home: base(&home, os("XDG_CACHE_HOME"), ".cache"),
            state_home: base(&home, os("XDG_STATE_HOME"), ".local/state"),
            api: var("KAIHUMAN_GITHUB_API")
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| DEFAULT_API.into())
                .trim_end_matches('/')
                .to_string(),
            token: var("KAIHUMAN_GITHUB_TOKEN").filter(|t| !t.is_empty()),
            home,
        }
    }

    /// Every dir rooted in `root` (tests): `root/{config,data,cache,state}`.
    pub fn under(root: &Path, api: &str) -> Self {
        Env {
            home: root.to_path_buf(),
            config_home: root.join("config"),
            data_home: root.join("data"),
            cache_home: root.join("cache"),
            state_home: root.join("state"),
            api: api.trim_end_matches('/').to_string(),
            token: None,
        }
    }

    fn bases(&self) -> [&PathBuf; 4] {
        [
            &self.config_home,
            &self.data_home,
            &self.cache_home,
            &self.state_home,
        ]
    }

    pub fn adopt_old_dirs(&self) {
        for b in self.bases() {
            let new = b.join(DIR_NAME);
            if let Err(e) = adopt_old_dir(&b.join(OLD_DIR_NAME), &new) {
                eprintln!(
                    "could not move {OLD_DIR_NAME} files to {}: {e}",
                    new.display()
                );
            }
        }
    }

    /// `$XDG_CONFIG_HOME/kaihuman`.
    pub fn config_dir(&self) -> PathBuf {
        self.config_home.join(DIR_NAME)
    }
    /// `$XDG_DATA_HOME/kaihuman`.
    pub fn data_dir(&self) -> PathBuf {
        self.data_home.join(DIR_NAME)
    }
    /// `$XDG_CACHE_HOME/kaihuman`.
    pub fn cache_dir(&self) -> PathBuf {
        self.cache_home.join(DIR_NAME)
    }
    /// `$XDG_STATE_HOME/kaihuman`.
    pub fn state_dir(&self) -> PathBuf {
        self.state_home.join(DIR_NAME)
    }
    /// `palette.json`: the repository choice.
    pub fn settings_file(&self) -> PathBuf {
        self.config_dir().join("palette.json")
    }
    /// A cache file `$XDG_CACHE_HOME/kaihuman/<name>`.
    pub fn cache_file(&self, name: &str) -> PathBuf {
        self.cache_dir().join(name)
    }
    /// A state file `$XDG_STATE_HOME/kaihuman/<name>`.
    pub fn state_file(&self, name: &str) -> PathBuf {
        self.state_dir().join(name)
    }
    /// Braindumps kept on this machine, one dir per `owner/name` below it.
    pub fn braindumps_dir(&self) -> PathBuf {
        self.data_dir().join("braindumps")
    }
    /// Old local dumps.
    pub fn dumps_dir(&self) -> PathBuf {
        self.data_dir().join("dumps")
    }
}

/// Renames `old` to `new` when `old` exists and `new` does not; never merges or overwrites.
pub fn adopt_old_dir(old: &Path, new: &Path) -> std::io::Result<()> {
    if !old.is_dir() || new.exists() {
        return Ok(());
    }
    match std::fs::rename(old, new) {
        Err(_) if new.exists() => Ok(()),
        other => other,
    }
}

/// `palette.json`: the repository in use and the ones "Switch repository…" offers.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Settings {
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub repos: Vec<String>,
    /// When the repository in use last changed (ms): extension and palette agree on the newer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_changed_at: Option<u64>,
}

impl Settings {
    pub fn load(env: &Env) -> Self {
        read_json(&env.settings_file()).unwrap_or_default()
    }

    pub fn save(&self, env: &Env) -> Result<(), String> {
        write_json(&env.settings_file(), self)
    }

    pub fn repo(&self) -> Option<String> {
        self.repo.clone()
    }

    /// Makes `repo` current and remembers it; `changed_at` only when it differs.
    pub fn use_repo(&mut self, repo: &str, changed_at: u64) {
        if !self.repos.iter().any(|known| known == repo) {
            self.repos.push(repo.to_string());
        }
        if self.repo.as_deref() != Some(repo) {
            self.repo_changed_at = Some(changed_at);
        }
        self.repo = Some(repo.to_string());
    }

    /// Everything the switcher lists, current one first if not already known.
    pub fn known_repos(&self) -> Vec<String> {
        let mut repos = self.repos.clone();
        if let Some(current) = self.repo().filter(|c| !repos.contains(c)) {
            repos.insert(0, current);
        }
        repos
    }
}

/// `owner/name`, each part non-empty and free of anything that would change the API path.
pub fn is_repo_name(value: &str) -> bool {
    let valid = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && part != "."
            && part != ".."
    };
    matches!(value.split_once('/'), Some((o, n)) if valid(o) && valid(n))
}

/// Shown wherever a repository is needed and none has been picked yet.
pub const NO_REPO: &str = "No repository selected: log in with the kaihuman console, or run \
                           `magic palette plugin run kaihuman -- login --repo owner/name`";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_owner_slash_name_only() {
        assert!(is_repo_name("kaihuman-hq/kaihuman"));
        assert!(is_repo_name("a-b/c_d.e"));
        for bad in ["kaihuman", "a/b/c", "/b", "a/", "a/..", "a b/c", "a/b?x=1"] {
            assert!(!is_repo_name(bad), "{bad} should be rejected");
        }
    }

    #[test]
    fn switching_remembers_repos_once_and_lists_the_current_one() {
        let mut s = Settings::default();
        assert_eq!(s.repo(), None);
        assert!(s.known_repos().is_empty());
        s.use_repo("o/a", 1);
        s.use_repo("o/b", 2);
        s.use_repo("o/a", 3);
        assert_eq!(s.repo().as_deref(), Some("o/a"));
        assert_eq!(s.repo_changed_at, Some(3));
        s.use_repo("o/a", 4);
        assert_eq!(s.repo_changed_at, Some(3));
        assert_eq!(s.known_repos(), vec!["o/a".to_string(), "o/b".to_string()]);
        let only = Settings {
            repo: Some("x/y".into()),
            ..Settings::default()
        };
        assert_eq!(only.known_repos(), vec!["x/y".to_string()]);
    }

    #[test]
    fn settings_round_trip_in_the_kaihuman_config_dir() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::under(t.path(), DEFAULT_API);
        let s = Settings {
            repo: Some("o/r".into()),
            repos: vec!["o/r".into()],
            repo_changed_at: Some(7),
        };
        s.save(&env).unwrap();
        assert!(t.path().join("config/kaihuman/palette.json").is_file());
        assert_eq!(Settings::load(&env), s);
        // The file kaihuman wrote (camel case was never used here: snake case fields).
        let text = std::fs::read_to_string(env.settings_file()).unwrap();
        assert!(text.contains("\"repo_changed_at\": 7"), "{text}");
    }

    #[test]
    fn env_follows_xdg_and_falls_back_to_home() {
        let vars = |k: &str| match k {
            "HOME" => Some("/h".to_string()),
            "XDG_CONFIG_HOME" => Some("/c".to_string()),
            "XDG_DATA_HOME" => Some("relative".to_string()),
            "KAIHUMAN_GITHUB_API" => Some("http://127.0.0.1:9/".to_string()),
            "KAIHUMAN_GITHUB_TOKEN" => Some(String::new()),
            _ => None,
        };
        let env = Env::from_vars(&vars);
        assert_eq!(env.config_dir(), PathBuf::from("/c/kaihuman"));
        assert_eq!(env.data_dir(), PathBuf::from("/h/.local/share/kaihuman"));
        assert_eq!(env.cache_dir(), PathBuf::from("/h/.cache/kaihuman"));
        assert_eq!(env.state_dir(), PathBuf::from("/h/.local/state/kaihuman"));
        assert_eq!(env.api, "http://127.0.0.1:9");
        assert_eq!(env.token, None);
        let none = Env::from_vars(&|k| (k == "HOME").then(|| "/h".to_string()));
        assert_eq!(none.api, DEFAULT_API);
    }

    #[test]
    fn an_old_directory_is_taken_over_only_when_the_new_one_is_missing() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path();
        let (old, new) = (base.join("lifosy"), base.join("kaihuman"));
        std::fs::create_dir_all(old.join("dumps")).unwrap();
        std::fs::write(old.join("dumps/1.txt"), "kept").unwrap();
        adopt_old_dir(&old, &new).unwrap();
        assert!(!old.exists());
        assert_eq!(
            std::fs::read_to_string(new.join("dumps/1.txt")).unwrap(),
            "kept"
        );
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("palette.json"), "old").unwrap();
        adopt_old_dir(&old, &new).unwrap();
        assert!(old.join("palette.json").exists());
        assert!(!new.join("palette.json").exists());
        adopt_old_dir(&base.join("missing"), &base.join("other")).unwrap();
        assert!(!base.join("other").exists());
    }

    #[test]
    fn env_adopts_every_old_xdg_dir() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::under(t.path(), DEFAULT_API);
        std::fs::create_dir_all(t.path().join("cache/lifosy")).unwrap();
        std::fs::write(t.path().join("cache/lifosy/bookmarks.json"), "{}").unwrap();
        env.adopt_old_dirs();
        assert!(env.cache_file("bookmarks.json").is_file());
    }
}
