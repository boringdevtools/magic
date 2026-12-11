//! Teach paths (teach-2-eval.md 2.5). Pure: built from the env values passed in.

use std::path::{Path, PathBuf};

/// Base dirs, each already ending in `magic` (`$XDG_CONFIG_HOME/magic`, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
}

fn base(xdg: Option<&str>, home: &Path, rel: &str) -> PathBuf {
    match xdg {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home.join(rel),
    }
    .join("magic")
}

impl Paths {
    /// Unset or empty `XDG_*` = `~/.config`, `~/.local/share`, `~/.local/state`, `~/.cache`.
    pub fn from(
        config: Option<&str>,
        data: Option<&str>,
        state: Option<&str>,
        cache: Option<&str>,
        home: &Path,
    ) -> Paths {
        Paths {
            config: base(config, home, ".config"),
            data: base(data, home, ".local/share"),
            state: base(state, home, ".local/state"),
            cache: base(cache, home, ".cache"),
        }
    }

    pub fn from_env() -> Paths {
        let var = |k: &str| std::env::var(k).ok();
        let home = var("HOME")
            .filter(|h| !h.is_empty())
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        Paths::from(
            var("XDG_CONFIG_HOME").as_deref(),
            var("XDG_DATA_HOME").as_deref(),
            var("XDG_STATE_HOME").as_deref(),
            var("XDG_CACHE_HOME").as_deref(),
            &home,
        )
    }

    pub fn local_docs_dir(&self) -> PathBuf {
        self.config.join("teach").join("docs")
    }

    pub fn local_doc(&self, tool: &str) -> PathBuf {
        self.local_docs_dir().join(format!("{tool}.toml"))
    }

    pub fn user_overlays_dir(&self) -> PathBuf {
        self.config.join("teach").join("overlays")
    }

    pub fn user_overlay(&self, tool: &str) -> PathBuf {
        self.user_overlays_dir().join(format!("{tool}.toml"))
    }

    // Used by trust.rs (T5, `teach trust`).
    #[allow(dead_code)]
    pub fn trust_file(&self) -> PathBuf {
        self.state.join("teach").join("trust.toml")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_set() {
        let p = Paths::from(
            Some("/c"),
            Some("/d"),
            Some("/s"),
            Some("/k"),
            Path::new("/h"),
        );
        assert_eq!(p.config, Path::new("/c/magic"));
        assert_eq!(p.data, Path::new("/d/magic"));
        assert_eq!(p.state, Path::new("/s/magic"));
        assert_eq!(p.cache, Path::new("/k/magic"));
    }

    #[test]
    fn xdg_unset_or_empty() {
        let p = Paths::from(None, Some(""), None, Some(""), Path::new("/h"));
        assert_eq!(p.config, Path::new("/h/.config/magic"));
        assert_eq!(p.data, Path::new("/h/.local/share/magic"));
        assert_eq!(p.state, Path::new("/h/.local/state/magic"));
        assert_eq!(p.cache, Path::new("/h/.cache/magic"));
    }

    #[test]
    fn file_helpers() {
        let p = Paths::from(Some("/c"), None, Some("/s"), None, Path::new("/h"));
        assert_eq!(p.local_doc("x"), Path::new("/c/magic/teach/docs/x.toml"));
        assert_eq!(
            p.user_overlay("x"),
            Path::new("/c/magic/teach/overlays/x.toml")
        );
        assert_eq!(p.trust_file(), Path::new("/s/magic/teach/trust.toml"));
    }
}
