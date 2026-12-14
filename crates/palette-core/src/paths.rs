//! Palette paths. Pure: built from the env values passed in ([`Env`]); `from_env` reads them.
//!
//! Base dirs end in `magic/palette` (`$XDG_CONFIG_HOME/magic/palette`, …). Socket:
//! `$XDG_RUNTIME_DIR/magic/palette.sock`, else `/tmp/magic-<uid>/palette.sock` (dir 0700, T1.3).

use std::path::{Path, PathBuf};

use crate::proto::Dirs;

/// The env values paths depend on (unset and empty are the same).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Env {
    pub home: Option<String>,
    pub config: Option<String>,
    pub data: Option<String>,
    pub state: Option<String>,
    pub cache: Option<String>,
    pub runtime: Option<String>,
    pub uid: u32,
}

impl Env {
    pub fn from_env() -> Env {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Env {
            home: var("HOME"),
            config: var("XDG_CONFIG_HOME"),
            data: var("XDG_DATA_HOME"),
            state: var("XDG_STATE_HOME"),
            cache: var("XDG_CACHE_HOME"),
            runtime: var("XDG_RUNTIME_DIR"),
            uid: uid(),
        }
    }
}

#[cfg(unix)]
fn uid() -> u32 {
    nix::unistd::getuid().as_raw()
}

#[cfg(not(unix))]
fn uid() -> u32 {
    0
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
    /// Directory holding the socket.
    pub runtime: PathBuf,
}

fn base(xdg: Option<&str>, home: &Path, rel: &str) -> PathBuf {
    match xdg {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home.join(rel),
    }
    .join("magic")
    .join("palette")
}

impl Paths {
    /// Unset or empty `XDG_*` = `~/.config`, `~/.local/share`, `~/.local/state`, `~/.cache`.
    pub fn from(env: &Env) -> Paths {
        let home = env
            .home
            .as_deref()
            .filter(|h| !h.is_empty())
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        let runtime = match env.runtime.as_deref() {
            Some(r) if !r.is_empty() => PathBuf::from(r).join("magic"),
            _ => std::env::temp_dir().join(format!("magic-{}", env.uid)),
        };
        Paths {
            config: base(env.config.as_deref(), &home, ".config"),
            data: base(env.data.as_deref(), &home, ".local/share"),
            state: base(env.state.as_deref(), &home, ".local/state"),
            cache: base(env.cache.as_deref(), &home, ".cache"),
            runtime,
        }
    }

    pub fn from_env() -> Paths {
        Paths::from(&Env::from_env())
    }

    /// `palette.toml` (T1.2).
    pub fn settings_file(&self) -> PathBuf {
        self.config.join("palette.toml")
    }

    pub fn socket(&self) -> PathBuf {
        self.runtime.join("palette.sock")
    }

    /// Recents (T1.1), written atomically.
    pub fn recents_file(&self) -> PathBuf {
        self.state.join("recents.json")
    }

    /// Daemon log (plugin stderr goes here).
    pub fn log_file(&self) -> PathBuf {
        self.state.join("daemon.log")
    }

    /// Marketplace clones (T3.2).
    pub fn market_src(&self, market: &str) -> PathBuf {
        self.cache.join("src").join(market)
    }

    /// Installed plugin dir (T3.2): `<data>/plugins/<market>/<name>`.
    pub fn plugin_install(&self, market: &str, name: &str) -> PathBuf {
        self.data.join("plugins").join(market).join(name)
    }

    /// Lock file (url, commit, sha256 per plugin, T3.2).
    pub fn lock_file(&self) -> PathBuf {
        self.data.join("lock.toml")
    }

    /// Per-plugin dirs announced in `hello.dirs`.
    pub fn plugin_dirs(&self, name: &str) -> Dirs {
        let d = |p: &Path| p.join("plugins").join(name).to_string_lossy().into_owned();
        Dirs {
            config: d(&self.config),
            data: d(&self.data),
            state: d(&self.state),
            cache: d(&self.cache),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_set() {
        let env = Env {
            home: Some("/h".into()),
            config: Some("/c".into()),
            data: Some("/d".into()),
            state: Some("/s".into()),
            cache: Some("/k".into()),
            runtime: Some("/run/user/7".into()),
            uid: 7,
        };
        let p = Paths::from(&env);
        assert_eq!(
            p.settings_file(),
            PathBuf::from("/c/magic/palette/palette.toml")
        );
        assert_eq!(p.socket(), PathBuf::from("/run/user/7/magic/palette.sock"));
        assert_eq!(
            p.recents_file(),
            PathBuf::from("/s/magic/palette/recents.json")
        );
        assert_eq!(
            p.plugin_install("default", "kaihuman"),
            PathBuf::from("/d/magic/palette/plugins/default/kaihuman")
        );
        assert_eq!(
            p.plugin_dirs("kaihuman").cache,
            "/k/magic/palette/plugins/kaihuman"
        );
    }

    #[test]
    fn xdg_unset_or_empty() {
        let env = Env {
            home: Some("/h".into()),
            config: Some(String::new()),
            uid: 1000,
            ..Env::default()
        };
        let p = Paths::from(&env);
        assert_eq!(p.config, PathBuf::from("/h/.config/magic/palette"));
        assert_eq!(p.data, PathBuf::from("/h/.local/share/magic/palette"));
        assert_eq!(p.state, PathBuf::from("/h/.local/state/magic/palette"));
        assert_eq!(p.cache, PathBuf::from("/h/.cache/magic/palette"));
        assert_eq!(
            p.socket(),
            std::env::temp_dir().join("magic-1000/palette.sock")
        );
    }
}
