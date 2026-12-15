//! Engine: recents. Global list (last [`LIMIT`] things opened or run, listed first in the main
//! search) plus, per mode, the last [`LIMIT`] item ids chosen there (REF `withModeRecent`,
//! `MODE_RECENTS_LIMIT`). One JSON file (`Paths::recents_file`), written atomically (tmp + rename).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Entries kept globally and per mode.
pub const LIMIT: usize = 10;

/// One global recent: replayed as `open_url` when `url` is set, else `action{action, item}` to
/// `mode` (`action` = `"default"` for an item, the action id for a global action).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent {
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    #[serde(default = "default_action")]
    pub action: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

fn default_action() -> String {
    "default".into()
}

impl Recent {
    /// Identity for de-duplication.
    fn key(&self) -> (&str, Option<&str>, &str, Option<&str>) {
        (
            &self.mode,
            self.item.as_deref(),
            &self.action,
            self.url.as_deref(),
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recents {
    #[serde(default)]
    pub global: Vec<Recent>,
    /// Mode id → item ids, newest first.
    #[serde(default)]
    pub modes: BTreeMap<String, Vec<String>>,
    /// Link tool prefix → links opened through it, newest first (REF `rememberModeChoice` keeps
    /// a link mode's query): listed ready to open while the tool's input is empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tools: BTreeMap<String, Vec<Recent>>,
}

/// Newest first, each id once, capped (REF `withModeRecent`). Empty `id` changes nothing.
pub fn with_mode_recent(ids: &[String], id: &str) -> Vec<String> {
    if id.is_empty() {
        return ids.to_vec();
    }
    std::iter::once(id.to_string())
        .chain(ids.iter().filter(|c| *c != id).cloned())
        .take(LIMIT)
        .collect()
}

impl Recents {
    pub fn remember(&mut self, r: Recent) {
        self.global.retain(|x| x.key() != r.key());
        self.global.insert(0, r);
        self.global.truncate(LIMIT);
    }

    pub fn remember_in_mode(&mut self, mode: &str, id: &str) {
        let ids = self.modes.get(mode).map(Vec::as_slice).unwrap_or(&[]);
        let next = with_mode_recent(ids, id);
        self.modes.insert(mode.to_string(), next);
    }

    /// A link opened through tool `prefix` (same item id once, capped).
    pub fn remember_tool(&mut self, prefix: &str, r: Recent) {
        let list = self.tools.entry(prefix.to_string()).or_default();
        list.retain(|x| x.item != r.item);
        list.insert(0, r);
        list.truncate(LIMIT);
    }

    pub fn tool(&self, prefix: &str) -> &[Recent] {
        self.tools.get(prefix).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn mode(&self, mode: &str) -> &[String] {
        self.modes.get(mode).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Missing or unreadable file = no recents (a failure only means there are none to show).
    pub fn load(path: &Path) -> Recents {
        let mut r: Recents = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        r.apply_idmap();
        r
    }

    /// Moved mode ids (`kaihuman.usage` -> `usage`, [`super::idmap`]): global recents and the
    /// per-mode lists are renamed (an existing list under the new id keeps its newer ids first);
    /// the file is rewritten on the next save.
    fn apply_idmap(&mut self) {
        for r in &mut self.global {
            super::idmap::rewrite_recent(r);
        }
        let old: Vec<String> = self
            .modes
            .keys()
            .filter(|k| super::idmap::canonical(k) != k.as_str())
            .cloned()
            .collect();
        for k in old {
            let ids = self.modes.remove(&k).unwrap_or_default();
            let slot = self
                .modes
                .entry(super::idmap::canonical(&k).to_string())
                .or_default();
            for id in ids {
                if !slot.contains(&id) {
                    slot.push(id);
                }
            }
            slot.truncate(LIMIT);
        }
    }

    /// Atomic write: `<file>.tmp` in the same dir, fsync, rename.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = tmp_path(path);
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    }
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn engine_recents_with_mode_recent() {
        assert_eq!(with_mode_recent(&s(&["a", "b"]), "c"), s(&["c", "a", "b"]));
        assert_eq!(with_mode_recent(&s(&["a", "b"]), "b"), s(&["b", "a"]));
        assert_eq!(with_mode_recent(&s(&["a"]), ""), s(&["a"]));
        let many: Vec<String> = (0..10).map(|i| i.to_string()).collect();
        let next = with_mode_recent(&many, "x");
        assert_eq!(next.len(), LIMIT);
        assert_eq!(next[0], "x");
        assert_eq!(next[9], "8");
    }

    #[test]
    fn engine_recents_global_dedup_cap() {
        let mut r = Recents::default();
        for i in 0..12 {
            r.remember(Recent {
                mode: "m".into(),
                item: Some(i.to_string()),
                title: format!("t{i}"),
                ..Recent::default()
            });
        }
        assert_eq!(r.global.len(), LIMIT);
        assert_eq!(r.global[0].title, "t11");
        r.remember(Recent {
            mode: "m".into(),
            item: Some("5".into()),
            title: "again".into(),
            ..Recent::default()
        });
        assert_eq!(r.global.len(), LIMIT);
        assert_eq!(r.global[0].title, "again");
        assert_eq!(
            r.global
                .iter()
                .filter(|x| x.item.as_deref() == Some("5"))
                .count(),
            1
        );
    }

    #[test]
    fn engine_recents_atomic_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("palette/recents.json");
        assert_eq!(Recents::load(&path), Recents::default());
        let mut r = Recents::default();
        r.remember(Recent {
            mode: "kaihuman.bookmarks".into(),
            item: Some("b1".into()),
            title: "Docs".into(),
            url: Some("https://x".into()),
            ..Recent::default()
        });
        r.remember_in_mode("symbols", "arrow");
        r.save(&path).unwrap();
        assert_eq!(Recents::load(&path), r);
        let left: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 1, "no tmp file left: {left:?}");
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(Recents::load(&path), Recents::default());
    }

    #[test]
    fn load_applies_the_idmap() {
        let dir = std::env::temp_dir().join(format!("magic-recents-idmap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("recents.json");
        std::fs::write(
            &f,
            r#"{"global":[{"mode":"kaihuman.usage","title":"Usage"}],"modes":{"kaihuman.usage":["a"],"usage":["b"]}}"#,
        )
        .unwrap();
        let r = Recents::load(&f);
        assert_eq!(r.global[0].mode, "usage");
        assert_eq!(r.mode("usage"), ["b", "a"]);
        assert!(r.mode("kaihuman.usage").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
