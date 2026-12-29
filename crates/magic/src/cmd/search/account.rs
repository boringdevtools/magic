//! Which Claude account a search uses. A new search takes the one of the cospace profile in use;
//! after that its file names the account, so that it stays with it. An account that is named but
//! not there is an error: a private search must not go to the account of the company instead.

use super::config::Config;
use super::note;
use super::store::{Entry, Store};
use palette_core::claude_conf::{self, ClaudeToml, expand_home};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Account {
    /// Of `claude.toml`; empty for the usual one, or one of the environment without a name.
    pub name: String,
    /// `None` = as Claude Code starts by itself.
    dir: Option<PathBuf>,
    /// Who said so.
    pub by: &'static str,
}

impl Account {
    pub fn apply(&self, cmd: &mut Command) {
        let Some(dir) = &self.dir else { return };
        // With the variable Claude Code looks for its settings elsewhere, also for this folder.
        if *dir == palette_core::fx::home().join(".claude") {
            cmd.env_remove("CLAUDE_CONFIG_DIR");
        } else {
            cmd.env("CLAUDE_CONFIG_DIR", dir);
        }
    }

    /// `personal (/home/a/.claude-personal)`
    pub fn text(&self) -> String {
        let usual = || palette_core::fx::home().join(".claude");
        let dir = self.dir.clone().unwrap_or_else(usual);
        let name = if self.name.is_empty() {
            "the usual one"
        } else {
            &self.name
        };
        format!("{name} ({})", dir.display())
    }

    /// Who is signed in, as Claude Code says it.
    pub fn signed_in(&self) -> Option<String> {
        let out = super::claude::command(self)
            .args(["auth", "status"])
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        if v["loggedIn"] == false {
            return Some("not signed in".into());
        }
        let said = ["email", "orgName"].iter().filter_map(|k| v[*k].as_str());
        Some(said.collect::<Vec<_>>().join(", ")).filter(|s| !s.is_empty())
    }
}

fn toml() -> Result<ClaudeToml, String> {
    let palette = palette_core::paths::Paths::from_env().config;
    claude_conf::load_toml(&claude_conf::toml_path(&palette)).unwrap_or_else(|| Ok(<_>::default()))
}

fn named(name: &str, by: &'static str, t: &ClaudeToml, home: &Path) -> Result<Account, String> {
    let p = t.profile(name).ok_or_else(|| {
        format!("{by} says account {name:?}, but claude.toml has no such [[profile]]")
    })?;
    Ok(Account {
        name: name.into(),
        dir: Some(expand_home(&p.config_dir, home)),
        by,
    })
}

/// For a new search.
fn choose(
    set: Option<&Path>,
    config: &str,
    active: impl FnOnce() -> Result<Option<String>, String>,
    toml: impl FnOnce() -> Result<ClaudeToml, String>,
    home: &Path,
) -> Result<Account, String> {
    if let Some(dir) = set {
        let t = toml().unwrap_or_default();
        let known = |p: &&claude_conf::Profile| expand_home(&p.config_dir, home) == dir;
        return Ok(Account {
            name: t
                .profiles
                .iter()
                .find(known)
                .map_or_else(String::new, |p| p.name.clone()),
            dir: Some(dir.into()),
            by: "CLAUDE_CONFIG_DIR",
        });
    }
    if !config.is_empty() {
        return named(config, "search.toml", &toml()?, home);
    }
    let usual = Account {
        by: "no cospace profile with an account in claude.toml",
        ..Account::default()
    };
    let Some(active) = active()? else {
        return Ok(usual);
    };
    let t = toml()?;
    if t.profile(&active).is_none() {
        return Ok(usual);
    }
    named(&active, "the cospace profile", &t, home)
}

fn active() -> Result<Option<String>, String> {
    if !magic_sys::cospace::detect() {
        return Ok(None);
    }
    let s = magic_sys::cospace::state().map_err(|e| format!("no answer which profile: {e}"))?;
    Ok(s.profile().map(str::to_owned))
}

pub fn now(c: &Config) -> Result<Account, String> {
    let set = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty());
    let set = set.map(PathBuf::from);
    choose(
        set.as_deref(),
        &c.profile,
        active,
        toml,
        &palette_core::fx::home(),
    )
}

/// Of a search that is there. One without an account keeps the one that it gets now.
pub fn of(store: &Store, e: &Entry, c: &Config) -> Result<Account, String> {
    if !e.note.account.is_empty() {
        let home = palette_core::fx::home();
        return named(&e.note.account, "the search", &toml()?, &home);
    }
    // One without a name is only known here.
    let file = store.cache_of(&e.slug).join("account");
    if let Ok(dir) = std::fs::read_to_string(&file) {
        return Ok(Account {
            dir: Some(dir.into()),
            by: "the search",
            ..Account::default()
        });
    }
    let a = now(c)?;
    if let (true, Some(dir)) = (a.name.is_empty(), &a.dir) {
        _ = std::fs::write(&file, dir.to_string_lossy().as_bytes());
    }
    if !a.name.is_empty() {
        store
            .edit(&e.slug, |t| note::set_account(t, &a.name))
            .map_err(|e| e.to_string())?;
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two() -> Result<ClaudeToml, String> {
        claude_conf::parse_toml(
            "[[profile]]\nname = \"work\"\nconfig_dir = \"~/.claude\"\n[[profile]]\nname = \"personal\"\nconfig_dir = \"~/.claude-personal\"\n",
        )
    }

    #[test]
    fn a_new_search_takes_the_account_of_the_profile() {
        let home = Path::new("/h");
        let on = |p: &'static str| move || Ok(Some(p.to_owned()));
        let a = choose(None, "", on("personal"), two, home).unwrap();
        assert_eq!(a.name, "personal");
        assert_eq!(a.dir.as_deref(), Some(Path::new("/h/.claude-personal")));
        assert_eq!(
            choose(None, "", on("work"), two, home).unwrap().name,
            "work"
        );
        for a in [
            choose(None, "", on("music"), two, home),
            choose(None, "", || Ok(None), two, home),
        ] {
            let a = a.unwrap();
            assert!(a.name.is_empty() && a.dir.is_none());
        }
        // The config, then the variable of the terminal, go before the profile.
        let a = choose(None, "work", on("personal"), two, home).unwrap();
        assert_eq!(a.name, "work");
        let dir = Path::new("/h/.claude-personal");
        let a = choose(Some(dir), "work", on("work"), two, home).unwrap();
        assert_eq!((a.name.as_str(), a.dir.as_deref()), ("personal", Some(dir)));
        let a = choose(Some(Path::new("/x")), "", on("work"), two, home).unwrap();
        assert!(a.name.is_empty() && a.dir.is_some());
    }

    #[test]
    fn never_another_account_in_silence() {
        let home = Path::new("/h");
        let none = || Ok(None);
        assert!(choose(None, "gone", none, two, home).is_err());
        let personal = || Ok(Some("personal".to_owned()));
        assert!(choose(None, "", personal, || Err("broken".into()), home).is_err());
        assert!(choose(None, "", || Err("no cospace".into()), two, home).is_err());
    }
}
