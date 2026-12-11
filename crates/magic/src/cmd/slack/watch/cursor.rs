//! Cursor store: `C…` / `C…:ts` -> last seen ts, a JSON map saved atomically (tmp + rename).
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `MAGIC_SLACK_STATE` overrides; else `$XDG_STATE_HOME/magic/slack/cursors.json`,
/// else `~/.local/state/magic/slack/cursors.json`.
pub fn resolve_path(over: Option<&str>, xdg: Option<&str>, home: &Path) -> PathBuf {
    if let Some(o) = over.filter(|s| !s.is_empty()) {
        return PathBuf::from(o);
    }
    let base = match xdg.filter(|s| !s.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => home.join(".local/state"),
    };
    base.join("magic/slack/cursors.json")
}

pub fn default_path() -> Result<PathBuf> {
    let home = crate::tui::util::home()?;
    Ok(resolve_path(
        std::env::var("MAGIC_SLACK_STATE").ok().as_deref(),
        std::env::var("XDG_STATE_HOME").ok().as_deref(),
        &home,
    ))
}

pub struct Cursors {
    path: PathBuf,
    map: BTreeMap<String, String>,
}

impl Cursors {
    /// A missing file is an empty store; a corrupt one is an error.
    pub fn load(path: &Path) -> Result<Self> {
        let map = match std::fs::read_to_string(path) {
            Ok(s) if s.trim().is_empty() => BTreeMap::new(),
            Ok(s) => serde_json::from_str(&s)
                .with_context(|| format!("parse cursors {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        Ok(Self {
            path: path.to_path_buf(),
            map,
        })
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.map.get(key).map(String::as_str)
    }

    pub fn set(&mut self, key: &str, ts: &str) {
        self.map.insert(key.to_string(), ts.to_string());
    }

    pub fn save(&self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        }
        let mut tmp = self.path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.map)?)
            .with_context(|| format!("write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("rename to {}", self.path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_resolution() {
        let h = Path::new("/h");
        assert_eq!(
            resolve_path(Some("/x.json"), Some("/s"), h),
            PathBuf::from("/x.json")
        );
        assert_eq!(
            resolve_path(None, Some("/s"), h),
            PathBuf::from("/s/magic/slack/cursors.json")
        );
        assert_eq!(
            resolve_path(None, None, h),
            PathBuf::from("/h/.local/state/magic/slack/cursors.json")
        );
    }

    #[test]
    fn roundtrip_and_missing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a/b/c.json");
        let mut c = Cursors::load(&p).unwrap();
        assert!(c.get("C1").is_none());
        c.set("C1", "1.000001");
        c.set("C1:2.5", "3.000002");
        c.save().unwrap();
        let c2 = Cursors::load(&p).unwrap();
        assert_eq!(c2.get("C1"), Some("1.000001"));
        assert_eq!(c2.get("C1:2.5"), Some("3.000002"));
        assert!(!p.with_extension("json.tmp").exists());
    }

    #[test]
    fn corrupt_is_error() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.json");
        std::fs::write(&p, "{nope").unwrap();
        assert!(Cursors::load(&p).is_err());
    }
}
